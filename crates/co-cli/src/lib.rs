//! Co lang CLI library — commands, toolchain, and evaluation pipeline.

//!

//! `co` binary: run / check / build (c, llvm, wasm) / test / lint / fmt /

//! repl / ast / new / lsp / udl / doctor / add / remove.

use co_ast::{Block, Expr, LitKind, Program};

use co_source::FileId;

use co_span::Span;

use co_symbol::SymbolTable;

use co_udl::LanguageProfile;

use std::fmt;

use std::fs;

use std::io::{self, BufRead, Write as _};

use std::path::{Path, PathBuf};

use std::sync::atomic::{AtomicU64, Ordering};

pub mod ai;

mod cmd_ast;

mod cmd_build;

mod cmd_fmtlint;

mod cmd_test;

pub mod diag;

pub mod pipeline;

pub mod project;

mod symremap;

pub mod toolchain;

pub use cmd_ast::ast_file;

pub use cmd_build::build_file;

pub use cmd_fmtlint::{fmt_file, lint_directory, lint_file};

pub use cmd_test::{test_directory, test_file};

use diag::{format_parse_error, line_col};

use toolchain::{find_rust_lld, link_llvm_native};

pub use diag::ErrorFormatter;

pub use toolchain::{find_c_compiler, find_llvm_bin, llvm_tool};

pub use project::{
    add_dependency, doctor, publish_project, remove_dependency, unyank_package, yank_package,
};

/// 실행/빌드마다 고유한 임시 디렉터리. 같은 파일 이름으로 동시에

/// 실행해도 서로의 `.ll`/`.obj`/`.c`를 덮어쓰지 않고, Drop에서 하위

/// 파일까지 정리한다. 이전에는 전역 `%TEMP%/co-build`를 공유해 병렬

/// 테스트나 동시 실행이 산출물을 섞었다.

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn create(tag: &str) -> Result<Self, CliError> {
        static SEQ: AtomicU64 = AtomicU64::new(0);

        let base = std::env::temp_dir();

        loop {
            let n = SEQ.fetch_add(1, Ordering::Relaxed);

            let path = base.join(format!("co-{tag}-{}-{n}", std::process::id()));

            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),

                // 이전 프로세스가 같은 PID/카운터를 남겼거나 경합한 경우.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,

                Err(e) => {
                    return Err(CliError::WriteFile {
                        path: path.display().to_string(),

                        source: e,
                    })
                }
            }
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// `co lock` — co.dokdo를 스냅샷해 co.dokdo.lock을 기록한다

/// (co-package의 잠금 파일 슬라이스 — 매니페스트 해시로 변경 감지).

/// 레거시 `co.dokgo` 매니페스트도 폴백으로 받는다.

pub fn lock_project(offline: bool) -> Result<(), CliError> {
    let manifest = Path::new("co.dokdo");

    let manifest = if manifest.exists() {
        manifest.to_path_buf()
    } else {
        Path::new("co.dokgo").to_path_buf()
    };

    // 잠금 파일명은 매니페스트 파일명을 따른다(co.dokdo→co.dokdo.lock,

    // 레거시 co.dokgo→co.dokgo.lock).

    let lock_name = format!("{}.lock", manifest.file_name().unwrap().to_string_lossy());

    if !manifest.exists() {
        return Err(CliError::ProjectCreation(
            "co.dokdo not found — run `co new <project>` first".to_string(),
        ));
    }

    let content = std::fs::read_to_string(&manifest).map_err(|e| CliError::ReadFile {
        path: manifest.display().to_string(),

        source: e,
    })?;

    let lock = co_package::LockFile::from_dokdo(&content)
        .map_err(|e| CliError::ProjectCreation(format!("invalid manifest: {e}")))?;

    // 레지스트리가 설정돼 있으면 재귀 resolver로 lock v2(해석된 그래프)를

    // 기록한다. 없으면 매니페스트 스냅샷(v1)만 기록한다.

    let manifest_url = co_package::registry_http::registry_url_from_manifest(&content);

    let manifest_mirrors = co_package::registry_http::registry_mirrors_from_manifest(&content);

    let mut http = manifest_url
        .and_then(|u| co_package::registry_http::RegistryPool::open(u, &manifest_mirrors).ok())
        .or_else(co_package::registry_http::RegistryPool::from_env);

    if offline || co_package::registry_http::offline_env() {
        if let Some(reg) = http.as_mut() {
            reg.set_offline(true);
        }
    }

    // [registry] trusted-keys가 있으면 index 서명 검증 활성화.

    let policy = co_package::sign::policy_from_manifest(&content);

    let sig_active = policy.is_active();

    if let (true, Some(reg)) = (sig_active, http.as_mut()) {
        reg.set_policy(policy);
    }

    // 서명 정책이 켜져 있는데 HTTP 레지스트리가 없으면 local 레지스트리

    // 폴백은 서명을 검증할 수 없다 — 미검증 패키지 해석을 거부한다(fail-closed).

    if sig_active && http.is_none() && !lock.dependencies.is_empty() {
        return Err(CliError::ProjectCreation(


            "registry signature policy is configured but no HTTP registry is available; refusing unverified resolution".into(),


        ));
    }

    let resolved = if let Some(reg) = http {
        co_package::resolve::resolve_tree(
            &co_package::resolve::PoolSource(&reg),
            &lock.dependencies,
        )
        .map(Some)
        .map_err(|e| CliError::ProjectCreation(format!("dependency resolution failed: {e}")))?
    } else if let Some(local) = co_package::registry::LocalRegistry::from_env() {
        co_package::resolve::resolve_tree(
            &co_package::resolve::LocalSource(&local),
            &lock.dependencies,
        )
        .map(Some)
        .map_err(|e| CliError::ProjectCreation(format!("dependency resolution failed: {e}")))?
    } else {
        None
    };

    let (out, summary) = match resolved {
        Some(graph) => {
            let v3 = co_package::resolve::LockV3 {
                manifest_hash: lock.manifest_hash,

                packages: graph.packages,
            };

            (
                v3.to_toml(),
                format!("{} package(s) resolved", v3.packages.len()),
            )
        }

        None => (
            lock.to_toml(),
            format!("{} dependency(ies)", lock.dependencies.len()),
        ),
    };

    let lock_path = Path::new(&lock_name);

    // lock 파일은 의존 해결의 기준 — 부분 기록 상태를 남기지 않도록 원자적 쓰기.

    co_package::registry_http::atomic_write(lock_path, out.as_bytes()).map_err(|e| {
        CliError::WriteFile {
            path: lock_path.display().to_string(),

            source: e,
        }
    })?;

    println!(
        "Locked {} to {} (manifest hash {:#018x})",
        summary, lock_name, lock.manifest_hash
    );

    Ok(())
}

// ---------------------------------------------------------------------------

// Errors

// ---------------------------------------------------------------------------

#[derive(Debug)]

pub enum CliError {
    ReadFile {
        path: String,

        source: std::io::Error,
    },

    WriteFile {
        path: String,

        source: std::io::Error,
    },

    Lexer {
        message: String,

        location: String,
    },

    /// 사전 포맷된 파서 오류 보고 — `format_parse_error` 결과를 그대로

    /// 사용자에게 보여준다. 디버그 덤프 대신 경로·줄·컬럼과 메시지가 나간다.
    Parse {
        path: String,

        report: String,
    },

    Interpreter(String),

    /// 프로그램이 스스로 고른 프로세스 종료 코드. CLI는 진단을 덧붙이지

    /// 않고 이 코드로 즉시 종료한다(`main()`의 Int 반환값, 네이티브 exe).
    ProgramExit(i32),

    Other(String),

    ProjectCreation(String),

    /// Unsupported UDL profile (e.g. Japanese/Chinese).
    UnsupportedProfile(String),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CliError::ReadFile { path, source } => {
                write!(f, "cannot read file '{}': {}", path, source)
            }

            CliError::WriteFile { path, source } => {
                write!(f, "cannot write file '{}': {}", path, source)
            }

            CliError::Lexer { message, location } => {
                write!(f, "lexer error: {} ({})", message, location)
            }

            CliError::Parse { path, report } => {
                write!(f, "parse error in {path}: {report}")
            }

            CliError::Interpreter(e) => write!(f, "interpreter error: {}", e),

            CliError::ProgramExit(code) => write!(f, "program exited with code {code}"),

            CliError::Other(e) => write!(f, "{}", e),

            CliError::ProjectCreation(e) => write!(f, "project creation failed: {}", e),

            CliError::UnsupportedProfile(e) => write!(f, "{}", e),
        }
    }
}

impl std::error::Error for CliError {}

// ---------------------------------------------------------------------------

// Profile & source utilities

// ---------------------------------------------------------------------------

/// Resolve a profile by name. `None` → English Rust (default).

/// Accepts builtin names (case-insensitive) and `.dokdoprofile` paths.

pub fn resolve_profile(profile_name: Option<&str>) -> Result<LanguageProfile, CliError> {
    match profile_name {
        None => Ok(LanguageProfile::english_rust()),

        Some(n) => resolve_profile_by_name(n),
    }
}

fn resolve_profile_by_name(n: &str) -> Result<LanguageProfile, CliError> {
    let lower = n.to_lowercase();

    // Japanese/Chinese are not supported — explicit rejection with a clear

    // message instead of a silent fallback.

    const UNSUPPORTED: &[&str] = &[
        "japanese",
        "japanese-c",
        "japanesec",
        "ja",
        "ja-jp",
        "chinese",
        "zh",
        "zh-cn",
        "zh-hans",
        "zh-hant",
        "chinese-c",
    ];

    if UNSUPPORTED.contains(&lower.as_str()) {
        return Err(CliError::UnsupportedProfile(format!(


            "profile '{n}' is not supported: Japanese and Chinese are not available in Co lang. Use 'english-rust', 'korean-rust', or a .dokdoprofile"


        )));
    }

    // English Canonical Core 위에 합성되는 5가지 내장 조합 + .dokdoprofile 로딩.

    let builtin = match lower.as_str() {
        "english" | "english-rust" | "englishrust" | "en" | "rust" | "" => {
            Some(LanguageProfile::english_rust())
        }

        "korean" | "korean-rust" | "koreanrust" | "co" => Some(LanguageProfile::korean_rust()),

        "korean-python" | "koreanpython" | "kp" => {
            // python 인덴트 구문 + 한국어 자연어 조합.

            let mut p = LanguageProfile::english_python();

            p.natural = LanguageProfile::korean_rust().natural;

            p.name = "KoreanPython".to_string();

            Some(p)
        }

        "english-python" | "englishpython" | "ep" => Some(LanguageProfile::english_python()),

        // 인덴트 기반 언어 스타일 별칭 — python 레이아웃으로 파싱.
        "haskell" | "python" | "py" => Some(LanguageProfile::english_python()),

        _ => None,
    };

    if let Some(p) = builtin {
        return Ok(p);
    }

    // .dokdoprofile / spanish-kotlin 등 나머지 프로파일 경로

    if lower == "spanish" || lower == "spanish-kotlin" || lower == "es" {
        let path = PathBuf::from("profiles").join("spanish-kotlin.dokdoprofile");

        if path.exists() {
            if let Ok(p) = load_profile_file(&path) {
                return Ok(p);
            }
        }

        eprintln!(
            "warning: profiles/spanish-kotlin.dokdoprofile not found, falling back to English Rust"
        );

        return Ok(LanguageProfile::english_rust());
    }

    // UDL Designer profiles: an explicit .dokdoprofile path, or

    // profiles/<name>.dokdoprofile relative to the working directory.

    let candidate = if n.ends_with(".dokdoprofile") || n.contains('/') || n.contains('\\') {
        PathBuf::from(n)
    } else {
        PathBuf::from("profiles").join(format!("{n}.dokdoprofile"))
    };

    match load_profile_file(&candidate) {
        Ok(p) => Ok(p),

        Err(_) => {
            eprintln!("warning: unknown profile '{n}', falling back to English Rust");

            Ok(LanguageProfile::english_rust())
        }
    }
}

/// Load a `.dokdoprofile` UDL profile from disk.

pub fn load_profile_file(path: &Path) -> Result<LanguageProfile, CliError> {
    let source = std::fs::read_to_string(path).map_err(|e| CliError::ReadFile {
        path: path.display().to_string(),

        source: e,
    })?;

    co_udl::LanguageProfile::from_toml_str(&source)
        .map_err(|e| CliError::Other(format!("failed to parse {}: {}", path.display(), e)))
}

pub fn read_source(path: &Path) -> Result<(FileId, std::sync::Arc<str>, String), CliError> {
    let path_str = path.display().to_string();

    let source = fs::read_to_string(path).map_err(|e| CliError::ReadFile {
        path: path_str.clone(),

        source: e,
    })?;

    let file_id = FileId::new(0);

    Ok((file_id, std::sync::Arc::from(source.clone()), source))
}

pub fn format_location(source: &str, file_id: FileId, span: Span) -> String {
    let start = span.start as usize;

    if source.is_empty() || start >= source.len() {
        return format!("{}:1:1", file_id.index());
    }

    let (line, col) = line_col(source, start);

    format!("{}:{line}:{col}", file_id.index())
}

// ---------------------------------------------------------------------------

// Lexing & parsing helpers

// ---------------------------------------------------------------------------

fn tokenize_source(
    path: &Path,

    source: &str,

    file_id: FileId,

    profile: &LanguageProfile,
) -> Result<(Vec<Token2>, Vec<LexerError2>), CliError> {
    // EndKeyword 레이아웃 소스(begin..end 등)는 렉싱 전에 brace 형태로

    // 변환한다 — 파서는 Brace|Indent만 소비하고 LayoutProcessor가

    // 파이프라인에 연결되지 않아 delphi/vb 스타일 소스가 파싱 불능이었다

    // (A 보고서 ①번). Brace/Indent 소스는 그대로 통과한다.

    let converted;

    let source = match &profile.syntax.block {
        co_udl::BlockStyle::EndKeyword { .. } => {
            converted = co_udl::grammar::LayoutProcessor::to_brace_form(
                source,
                &co_udl::grammar::GrammarProfile::from(profile),
            );

            converted.as_str()
        }

        _ => source,
    };

    // `tokenize_lexed` + SpannedToken — 렉서의 실제 바이트 span을 보존한다.

    // 예전 `co_lexer::tokenize`(Token)는 span을 버려서 파서가 만드는

    // AST/오류 span이 모두 0이었고, 파서 오류 보고가 항상 1행 1열을

    // 가리켰다. LSP/co-debug가 이미 쓰던 span 보존 경로를 CLI도 쓴다.

    let (lexer_tokens, lexer_errors) = co_lexer::tokenize_lexed(source, file_id, profile);

    if !lexer_errors.is_empty() {
        for err in &lexer_errors {
            let (line, col) = line_col(source, (err.span.start as usize).min(source.len()));

            eprintln!(
                "{}:{line}:{col}: lexer error: {}",
                path.display(),
                err.message
            );
        }

        let (line, col) = line_col(
            source,
            (lexer_errors[0].span.start as usize).min(source.len()),
        );

        return Err(CliError::Lexer {
            message: format!("{} lexer error(s)", lexer_errors.len()),

            location: format!("{}:{line}:{col}", path.display()),
        });
    }

    let mut symbols = SymbolTable::new();

    let tokens: Vec<Token2> = lexer_tokens
        .into_iter()
        .map(|t| {
            let span = t.span;

            let tok = t.to_token(&mut symbols);

            co_parser::SpannedToken {
                kind: tok.kind,

                text: tok.text,

                span,
            }
        })
        .collect();

    Ok((tokens, vec![]))
}

// Type aliases to avoid circular import issues in the fn signature above.

type Token2 = co_parser::SpannedToken;

type LexerError2 = co_lexer::LexerError;

fn parse_tokens_with_symbols(
    path: &Path,

    source: &str,

    tokens: &[Token2],

    profile: &LanguageProfile,
) -> Result<(Program, SymbolTable), CliError> {
    let parser = Parser::with_config(ParserConfig {
        block: if profile.syntax.indent_based {
            co_parser::BlockKind::Indent
        } else {
            co_parser::BlockKind::Brace
        },

        recover: true,
    });

    let mut symbols = SymbolTable::new();

    let program = parser
        .parse_program_spanned(tokens.to_vec(), profile, &mut symbols)
        .map_err(|e| CliError::Parse {
            path: path.display().to_string(),

            report: format_parse_error(path, source, &e),
        })?;

    Ok((program, symbols))
}

// ---------------------------------------------------------------------------

// Module loading (`use` declarations)

// ---------------------------------------------------------------------------

/// Parse `path` and recursively inline every `use`d module.

///

/// Modules are sibling `.dokdo` files: `use foo::bar` resolves `foo/bar.dokdo` or

/// `foo/bar/mod.dokdo` relative to the importing file. If no such file exists,

/// the last segment is treated as a single-item import from the parent

/// module (`use foo::bar` → `foo.dokdo`/`foo/mod.dokdo`, item `bar` only).

/// All files share one [`SymbolTable`] so merged `SymbolId`s stay valid.

/// `use ... as alias` is rejected — there is no namespace to alias into.

pub fn load_program(
    path: &Path,

    profile: &LanguageProfile,
) -> Result<(Program, SymbolTable), CliError> {
    let mut loader = ModuleLoader {
        profile,

        symbols: SymbolTable::new(),

        loading: std::collections::HashSet::new(),

        merged: std::collections::HashMap::new(),
    };

    let (program, _origins) = loader.load_file(path)?;

    // 람다 캡처 정적 검증 — "람다보다 먼저 바인딩된 이름만 캡처 가능"

    // 규칙을 세 백엔드 공통으로 강제한다. LLVM의 컴파일 타임 거부와

    // 인터프리터/VM의 런타임 발산(상호 재귀 let-람다 등)을 하나의

    // 명시 오류로 수렴시킨다. UDL 현지화 빌트인 별칭(출력/ 등)은

    // 전역으로 허용한다.

    let extra_globals: std::collections::HashSet<String> =
        profile.natural.functions.keys().cloned().collect();

    co_ast::lambda_check::validate_lambda_captures(&program, &loader.symbols, &extra_globals)
        .map_err(CliError::Other)?;

    Ok((program, loader.symbols))
}

/// Reject GUI programs on backends that cannot execute them.

///

/// `gui_*` builtins are implemented by the tree interpreter and the bytecode

/// VM only; LLVM, WASM and the C transpiler would otherwise fail deep in

/// codegen with "undefined variable" or a compiler error. Detect the use in

/// the AST and report the supported backends directly.

fn reject_gui_on_backend(
    path: &Path,

    program: &Program,

    symbols: &SymbolTable,

    backend: &str,
) -> Result<(), CliError> {
    let Some((name, _span)) = find_gui_builtin(program, symbols) else {
        return Ok(());
    };

    Err(CliError::Other(format!(
        "GUI builtin `{name}` is not supported by the {backend} backend\n\


         help: run GUI programs with `co run {} --backend tree` or \


         `co run {} --backend bytecode` (Win32 GUI is interpreter/VM only)",
        path.display(),
        path.display()
    )))
}

fn find_gui_builtin(program: &Program, symbols: &SymbolTable) -> Option<(String, Span)> {
    program
        .items
        .iter()
        .find_map(|item| item_gui_builtin(item, symbols))
}

fn item_gui_builtin(item: &co_ast::Item, symbols: &SymbolTable) -> Option<(String, Span)> {
    match item {
        co_ast::Item::Function(function) => block_gui_builtin(&function.body, symbols),

        co_ast::Item::Impl(item) => item
            .items
            .iter()
            .find_map(|item| item_gui_builtin(item, symbols)),

        co_ast::Item::Trait(item) => item.items.iter().find_map(|item| match item {
            co_ast::TraitItem::Function { sig, .. } => block_gui_builtin(&sig.body, symbols),

            co_ast::TraitItem::Constant { value, .. } => expr_gui_builtin(value, symbols),
        }),

        co_ast::Item::Const(item) => expr_gui_builtin(&item.value, symbols),

        co_ast::Item::Static(item) => item
            .value
            .as_deref()
            .and_then(|value| expr_gui_builtin(value, symbols)),

        _ => None,
    }
}

fn block_gui_builtin(block: &Block, symbols: &SymbolTable) -> Option<(String, Span)> {
    block
        .stmts
        .iter()
        .find_map(|stmt| stmt_gui_builtin(stmt, symbols))
}

fn stmt_gui_builtin(stmt: &co_ast::Stmt, symbols: &SymbolTable) -> Option<(String, Span)> {
    match stmt {
        co_ast::Stmt::Let(stmt) => expr_gui_builtin(&stmt.value, symbols),

        co_ast::Stmt::Expr(expr) => expr_gui_builtin(expr, symbols),

        co_ast::Stmt::Return(expr) => expr
            .as_deref()
            .and_then(|expr| expr_gui_builtin(expr, symbols)),

        co_ast::Stmt::While(stmt) => expr_gui_builtin(&stmt.condition, symbols)
            .or_else(|| block_gui_builtin(&stmt.body, symbols)),

        co_ast::Stmt::For(stmt) => expr_gui_builtin(&stmt.iterable, symbols)
            .or_else(|| block_gui_builtin(&stmt.body, symbols)),

        co_ast::Stmt::Loop(stmt) => block_gui_builtin(&stmt.body, symbols),

        co_ast::Stmt::If(stmt) => expr_gui_builtin(&stmt.condition, symbols)
            .or_else(|| block_gui_builtin(&stmt.then_branch, symbols))
            .or_else(|| match &stmt.else_branch {
                Some(co_ast::StmtOrBlock::Stmt(stmt)) => stmt_gui_builtin(stmt, symbols),

                Some(co_ast::StmtOrBlock::Block(block)) => block_gui_builtin(block, symbols),

                None => None,
            }),

        co_ast::Stmt::Match(stmt) => expr_gui_builtin(&stmt.expr, symbols)
            .or_else(|| match_arms_gui_builtin(&stmt.arms, symbols)),

        co_ast::Stmt::Break | co_ast::Stmt::Continue => None,
    }
}

fn match_arms_gui_builtin(
    arms: &[co_ast::MatchArm],

    symbols: &SymbolTable,
) -> Option<(String, Span)> {
    arms.iter().find_map(|arm| {
        pat_gui_builtin(&arm.pattern, symbols)
            .or_else(|| expr_gui_builtin(&arm.body, symbols))
            .or_else(|| {
                arm.guard
                    .as_deref()
                    .and_then(|guard| expr_gui_builtin(guard, symbols))
            })
    })
}

fn pat_gui_builtin(pat: &co_ast::Pat, symbols: &SymbolTable) -> Option<(String, Span)> {
    match pat {
        co_ast::Pat::Lit(expr) => expr_gui_builtin(expr, symbols),

        co_ast::Pat::Ident { inner, .. } => inner
            .as_deref()
            .and_then(|inner| pat_gui_builtin(inner, symbols)),

        co_ast::Pat::Tuple(pats) | co_ast::Pat::Or(pats) => {
            pats.iter().find_map(|pat| pat_gui_builtin(pat, symbols))
        }

        co_ast::Pat::TupleStruct { fields, .. } => {
            fields.iter().find_map(|pat| pat_gui_builtin(pat, symbols))
        }

        co_ast::Pat::Range { lo, hi, .. } => {
            expr_gui_builtin(lo, symbols).or_else(|| expr_gui_builtin(hi, symbols))
        }

        co_ast::Pat::Wild | co_ast::Pat::Rest => None,
    }
}

fn expr_gui_builtin(expr: &Expr, symbols: &SymbolTable) -> Option<(String, Span)> {
    match expr {
        Expr::Literal(_) | Expr::Continue | Expr::Error => None,

        Expr::Path(path) => path_gui_builtin(path, symbols),

        Expr::Binary { left, right, .. } => {
            expr_gui_builtin(left, symbols).or_else(|| expr_gui_builtin(right, symbols))
        }

        Expr::Unary { operand, .. } => expr_gui_builtin(operand, symbols),

        Expr::Call { func, args } => expr_gui_builtin(func, symbols)
            .or_else(|| args.iter().find_map(|arg| expr_gui_builtin(arg, symbols))),

        Expr::MethodCall { object, args, .. } => expr_gui_builtin(object, symbols)
            .or_else(|| args.iter().find_map(|arg| expr_gui_builtin(arg, symbols))),

        Expr::Index { object, index } => {
            expr_gui_builtin(object, symbols).or_else(|| expr_gui_builtin(index, symbols))
        }

        Expr::Field { object, .. } => expr_gui_builtin(object, symbols),

        Expr::Range { start, end, .. } => start
            .as_deref()
            .and_then(|expr| expr_gui_builtin(expr, symbols))
            .or_else(|| {
                end.as_deref()
                    .and_then(|expr| expr_gui_builtin(expr, symbols))
            }),

        Expr::Assign { target, value } | Expr::AssignOp { target, value, .. } => {
            expr_gui_builtin(target, symbols).or_else(|| expr_gui_builtin(value, symbols))
        }

        Expr::Block(block) => block_gui_builtin(block, symbols),

        Expr::If(expr) => expr_gui_builtin(&expr.condition, symbols)
            .or_else(|| block_gui_builtin(&expr.then_branch, symbols))
            .or_else(|| {
                expr.else_branch
                    .as_deref()
                    .and_then(|branch| expr_gui_builtin(branch, symbols))
            }),

        Expr::Match(expr) => expr_gui_builtin(&expr.expr, symbols)
            .or_else(|| match_arms_gui_builtin(&expr.arms, symbols)),

        Expr::Loop(expr) => block_gui_builtin(&expr.body, symbols),

        Expr::While(expr) => expr_gui_builtin(&expr.condition, symbols)
            .or_else(|| block_gui_builtin(&expr.body, symbols)),

        Expr::For(expr) => expr_gui_builtin(&expr.iterable, symbols)
            .or_else(|| block_gui_builtin(&expr.body, symbols)),

        Expr::Break(expr) | Expr::Return(expr) => expr
            .as_deref()
            .and_then(|expr| expr_gui_builtin(expr, symbols)),

        Expr::CallBlock { call, body } => {
            expr_gui_builtin(call, symbols).or_else(|| block_gui_builtin(body, symbols))
        }

        Expr::Pipe { left, right } => {
            expr_gui_builtin(left, symbols).or_else(|| expr_gui_builtin(right, symbols))
        }

        Expr::Try {
            body,

            catch_pat,

            handler,

            finally,
            ..
        } => block_gui_builtin(body, symbols)
            .or_else(|| {
                catch_pat
                    .as_ref()
                    .and_then(|pat| pat_gui_builtin(pat, symbols))
            })
            .or_else(|| {
                handler
                    .as_ref()
                    .and_then(|block| block_gui_builtin(block, symbols))
            })
            .or_else(|| {
                finally
                    .as_ref()
                    .and_then(|block| block_gui_builtin(block, symbols))
            }),

        Expr::Throw { value, .. } | Expr::Await { expr: value, .. } => {
            expr_gui_builtin(value, symbols)
        }

        Expr::Array(items) | Expr::Tuple(items) => items
            .iter()
            .find_map(|item| expr_gui_builtin(item, symbols)),

        Expr::Map(entries) => entries.iter().find_map(|(key, value)| {
            expr_gui_builtin(key, symbols).or_else(|| expr_gui_builtin(value, symbols))
        }),

        Expr::StructLiteral { fields, .. } => fields
            .iter()
            .find_map(|(_, value)| expr_gui_builtin(value, symbols)),

        Expr::Lambda(lambda) => block_gui_builtin(&lambda.body, symbols),

        Expr::Paren(expr) => expr_gui_builtin(expr, symbols),
    }
}

fn path_gui_builtin(path: &co_ast::Path, symbols: &SymbolTable) -> Option<(String, Span)> {
    let [segment] = path.segments.as_slice() else {
        return None;
    };

    let name = symbols.resolve(segment.name);

    co_gui::is_gui_builtin(name).then(|| (name.to_string(), path.span))
}

struct ModuleLoader<'a> {
    profile: &'a LanguageProfile,

    symbols: SymbolTable,

    /// Canonical paths currently on the import stack (cycle detection).
    loading: std::collections::HashSet<PathBuf>,

    /// Merged items per canonical path (own items + transitive imports)

    /// plus a parallel origin tag per item — `inst:name@version` for

    /// versioned vendor instances, `file:<path>` otherwise. Used to turn

    /// silent flat-namespace collisions between package instances into

    /// an explicit error.
    merged: std::collections::HashMap<PathBuf, (Vec<co_ast::Item>, Vec<String>)>,
}

impl<'a> ModuleLoader<'a> {
    /// Load one file, resolve its `use` items, and return a program whose

    /// `items` contain the file's own items followed by every imported

    /// module's items (with `Use` items consumed).

    fn load_file(&mut self, path: &Path) -> Result<(Program, Vec<String>), CliError> {
        let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());

        if let Some((items, origins)) = self.merged.get(&canon) {
            return Ok((
                Program {
                    items: items.clone(),
                },
                origins.clone(),
            ));
        }

        if !self.loading.insert(canon.clone()) {
            return Err(CliError::Other(format!(
                "circular module import involving {}",
                path.display()
            )));
        }

        let (file_id, _arc_source, source) = read_source(path)?;

        let (tokens, _) = tokenize_source(path, &source, file_id, self.profile)?;

        let parser = Parser::with_config(ParserConfig {
            block: if self.profile.syntax.indent_based {
                co_parser::BlockKind::Indent
            } else {
                co_parser::BlockKind::Brace
            },

            recover: true,
        });

        let mut program = parser
            .parse_program_spanned(tokens, self.profile, &mut self.symbols)
            .map_err(|e| CliError::Parse {
                path: path.display().to_string(),

                report: format_parse_error(path, &source, &e),
            })?;

        // 멀티버전 인스턴스 자기 리네임 — dep 맵에 같은 패키지 이름의

        // 인스턴스가 2개 이상 설치됐으면 이 파일의 최상위 아이템 이름을

        // `name@version::`으로 리네임하고 파일 내부 참조 위치를 같은

        // 매핑으로 재작성한다. 그래야 c@1의 `c_ver`와 c@2의 `c_ver`가

        // 플랫 네임스페이스에서 `c@1.0.0::c_ver`/`c@2.0.0::c_ver`로

        // 공존한다. 단일 인스턴스 패키지와 프로젝트 파일은 그대로다.

        if let Some(inst) = self.instance_multi(&canon) {
            let mut own_map = std::collections::HashMap::new();

            for item in &mut program.items {
                if let Some(slot) = symremap::item_name_slot(item) {
                    let plain = self.symbols.resolve(*slot).to_string();

                    let mangled = self.symbols.intern(&format!("{inst}::{plain}"));

                    own_map.insert(*slot, mangled);

                    *slot = mangled;
                }
            }

            // 파일 내 바인더(let/for/람다/매치/제네릭 파라미터)와 이름이

            // 겹치는 심볼은 리라이트하지 않는다 — 지역 바인딩이 전역

            // 참조를 가리는 섀도잉을 지역 분석 없이 구분할 수 없어

            // 보수적으로 제외한다(남은 참조는 평문 이름으로 남아 호출

            // 시점에 명시 오류가 된다).

            let bound = symremap::bound_names(&program.items);

            let map: std::collections::HashMap<_, _> = own_map
                .into_iter()
                .filter(|(k, _)| !bound.contains(k))
                .collect();

            symremap::remap_items(&mut program.items, &map, &mut self.symbols);
        }

        // Collect `use` declarations first (they borrow `program`), then

        // resolve each one — module loading may recurse.

        let uses: Vec<co_ast::Use> = program
            .items
            .iter()
            .filter_map(|item| match item {
                co_ast::Item::Use(u) => Some(u.clone()),

                _ => None,
            })
            .collect();

        program
            .items
            .retain(|item| !matches!(item, co_ast::Item::Use(_)));

        // 플랫 네임스페이스 중복 제거는 **대상 프로그램 단위**로 한다.

        // 전역 집합으로 중복을 걸러내면 중첩 모듈이 `use`로 가져온 아이템이

        // 재수출될 때 이미 등록된 것으로 오인돼 최종 프로그램에서 유실된다

        // (예: a가 `use c::f` 후 `use a`로 f를 호출 — f가 어디에도 정의되지

        // 않음). 각 프로그램의 기존 아이템과 이번에 추가한 아이템만 보면

        // 재수출은 정상 전파되고, 같은 이름 충돌은 최종 병합 지점에서

        // 기존과 동일하게 첫 번째만 남는다.

        // `emitted`는 **실제 선언 이름**(인스턴스 리네임 반영)→origin

        // 태그 맵 — 같은 인스턴스의 같은 이름 재임포트만 제거하고,

        // `c@1.0.0::c_ver`와 `c@2.0.0::c_ver`처럼 리네임으로 구분되는

        // 이름은 공존시킨다. 임포터에게 보이는 이름의 모호성은

        // import_map 구축 단계에서 별도로 판정한다.

        let self_tag = self.instance_tag(&canon);

        let mut emitted: std::collections::HashMap<String, String> = program
            .items
            .iter()
            .filter_map(|item| self.item_key(item).map(|k| (k, self_tag.clone())))
            .collect();

        // 자기 아이템의 유효 이름 집합 — 임포트가 이 이름을 다시

        // 제공하면 로컬 선언과 충돌하므로 명시 오류로 바꾼다

        // (단일 인스턴스의 평문 이름은 위 dedup에서 이미 걸러진다).

        let own_effective: std::collections::HashSet<String> = program
            .items
            .iter()
            .filter_map(|item| {
                self.item_key(item)
                    .map(|k| self.effective_key(&k, &self_tag))
            })
            .collect();

        let mut origins = vec![self_tag.clone(); program.items.len()];

        let own_len = program.items.len();

        // 임포트 리라이트 맵 — 이 파일의 참조 위치 SymbolId → 가져온

        // 아이템의 (리네임된) 선언 SymbolId. 멀티버전 인스턴스에서

        // 가져온 이름은 `inst::item`으로 리네임돼 있으므로 임포터의

        // 평문 참조를 그 심볼로 돌려야 한다. 평문 이름 항등 매핑도

        // 넣어둔다 — 바인더와 겹치지 않는 한 무해하다.

        let mut import_map: std::collections::HashMap<co_symbol::SymbolId, co_symbol::SymbolId> =
            std::collections::HashMap::new();

        for u in uses {
            let (module_path, item_filter) = self.resolve_use(path, &u)?;

            // `use path::item as alias` only renames a single item. A whole

            // module alias would need a namespace in the flat symbol table;

            // reject it instead of silently importing under the plain name.

            let alias = u.alias.map(|sym| self.symbols.resolve(sym).to_string());

            if alias.is_some() && item_filter.is_none() {
                return Err(CliError::Other(format!(
                    "`use ... as alias` applies to a single item — write \


                     `use {}::item as alias`",
                    u.path
                        .segments
                        .iter()
                        .map(|s| self.symbols.resolve(s.name).to_string())
                        .collect::<Vec<_>>()
                        .join("::")
                )));
            }

            let (module_program, module_origins) = self.load_file(&module_path)?;

            // 모듈 자신의 아이템 판정 — origin이 모듈 파일의 인스턴스

            // 태그와 같으면 own. `use pkg`(필터 없음)는 own 아이템만

            // 임포터에게 노출한다 — 패키지 내부의 `use`는 비공개

            // 임포트라 재수출하지 않는다(Rust와 동일 의미론). 전이적

            // 임포트 아이템도 참조 해결을 위해 프로그램에는 밀어 넣되

            // 리라이트 맵에는 올리지 않는다.

            let module_tag = {
                let mc = module_path
                    .canonicalize()
                    .unwrap_or_else(|_| module_path.clone());

                self.instance_tag(&mc)
            };

            let mut matched = item_filter.is_none();

            for (item, origin) in module_program.items.into_iter().zip(module_origins) {
                let is_own = origin == module_tag;

                let key = self.item_key(&item);

                // 필터 매칭은 own/전이 무관하게 유효 이름으로 판정 —

                // `use a::f`가 a의 전이적 임포트 f에도 도달하는 기존

                // 동작을 유지한다.

                let eff = key.as_deref().map(|k| self.effective_key(k, &origin));

                if let Some(name) = &item_filter {
                    if eff.as_deref() != Some(name.as_str()) {
                        // 비매칭 아이템도 전이 의존 해결을 위해 밀어

                        // 넣는다 — 단, 리라이트 맵/노출 판정에서는

                        // 제외한다.

                        if let Some(k) = &key {
                            match emitted.get(k) {
                                Some(prev) if prev != &origin => {
                                    if prev.starts_with("inst:") && origin.starts_with("inst:") {
                                        return Err(CliError::Other(format!(
                                            "ambiguous symbol '{}' — provided by {} and {} \


                                             (two package instances export the same name)",
                                            k,
                                            prev.trim_start_matches("inst:"),
                                            origin.trim_start_matches("inst:")
                                        )));
                                    }
                                }

                                Some(_) => continue,

                                None => {
                                    emitted.insert(k.clone(), origin.clone());

                                    program.items.push(item);

                                    origins.push(origin);

                                    continue;
                                }
                            }
                        } else {
                            program.items.push(item);

                            origins.push(origin);
                        }

                        continue;
                    }

                    matched = true;
                }

                // 노출 판정: 필터 있는 use는 매칭 아이템만, bare use는

                // 모듈 own 아이템만 리라이트 맵에 올린다 — 전이적 임포트는

                // 참조 해결용으로만 존재하고 임포터의 평문 이름을 점유하지

                // 않는다.

                let expose = match &item_filter {
                    Some(_) => true,

                    None => is_own,
                };

                // Flat namespace: skip items already emitted by an earlier

                // import. Nameless items (impl blocks) key by signature.

                // 리라이트 맵 등록은 **실제로 프로그램에 들어가는**

                // 아이템에만 한다 — dedup으로 건너뛴 아이템은 같은

                // 이름의 다른 아이템(로컬 선언 등)이 이미 점유 중이라

                // 맵에 올리면 존재하지 않는 선언을 가리키게 된다.

                let Some(k) = key else {
                    program.items.push(item);

                    origins.push(origin);

                    continue;
                };

                let name_sym = symremap::item_name(&item);

                // `in_program`: 이 아이템(또는 동일 아이템)이 최종

                // 프로그램에 존재하는지 — dedup skip이어도 동일

                // origin의 재임포트면 이미 들어와 있다.

                let mut in_program = false;

                match emitted.get(&k) {
                    Some(prev) if prev != &origin => {
                        if prev.starts_with("inst:") && origin.starts_with("inst:") {
                            return Err(CliError::Other(format!(
                                "ambiguous symbol '{}' — provided by {} and {} \


                                 (two package instances export the same name)",
                                k,
                                prev.trim_start_matches("inst:"),
                                origin.trim_start_matches("inst:")
                            )));
                        }
                    }

                    Some(_) => in_program = true,

                    None => {
                        emitted.insert(k.clone(), origin.clone());

                        program.items.push(item);

                        origins.push(origin.clone());

                        in_program = true;
                    }
                }

                // An aliased import can still bind when the item's original

                // name collides with a local declaration only if that

                // declaration is the item itself — otherwise the flat

                // namespace skips the module item and the alias would point

                // at a declaration absent from the merged program.

                if alias.is_some() && !in_program {
                    match emitted.get(&k) {
                        Some(prev) if prev == &self_tag => {
                            return Err(CliError::Other(format!(
                                "cannot import '{}' as '{}' — the original name is \


                                 already defined in this file",
                                eff.as_deref().unwrap_or(&k),
                                alias.as_deref().unwrap_or("")
                            )));
                        }

                        Some(prev) if prev != &origin => in_program = true,

                        _ => {}
                    }
                }

                if expose && in_program {
                    if let (Some(sym), Some(eff_name)) = (name_sym, eff.as_deref()) {
                        let exposed_name = alias.as_deref().unwrap_or(eff_name);

                        if own_effective.contains(exposed_name) {
                            return Err(CliError::Other(format!(
                                "ambiguous symbol '{}' — defined in this file \


                                 and provided by {}",
                                exposed_name,
                                origin.trim_start_matches("inst:")
                            )));
                        }

                        let plain = self.symbols.intern(exposed_name);

                        match import_map.get(&plain) {
                            Some(&prev) if prev != sym => {
                                return Err(CliError::Other(format!(
                                    "ambiguous symbol '{}' — provided by multiple \


                                     package instances",
                                    exposed_name
                                )));
                            }

                            Some(_) => {}

                            None => {
                                import_map.insert(plain, sym);
                            }
                        }
                    }
                }
            }

            if !matched {
                return Err(CliError::Other(format!(
                    "module '{}' has no item '{}'",
                    module_path.display(),
                    item_filter.expect("filter")
                )));
            }
        }

        // 임포터 자신의 아이템(앞쪽 own_len개)의 참조 위치를 임포트된

        // 선언 심볼로 재작성한다. 이미 밀어 넣은 임포트 아이템은 각자

        // 정의 파일에서 리네임이 끝난 상태라 건드리지 않는다.

        let bound = symremap::bound_names(&program.items[..own_len]);

        let map: std::collections::HashMap<_, _> = import_map
            .into_iter()
            .filter(|(k, _)| !bound.contains(k))
            .collect();

        symremap::remap_items(&mut program.items[..own_len], &map, &mut self.symbols);

        self.loading.remove(&canon);

        let items = std::mem::take(&mut program.items);

        self.merged.insert(canon, (items.clone(), origins.clone()));

        Ok((Program { items }, origins))
    }

    /// 아이템의 정의 출처 태그 — `vendor/<name>/<version>/` 아래 파일이

    /// dep 맵에 등록된 인스턴스(`name@version`)면 `inst:` 태그, 아니면

    /// `file:` 태그. 두 `inst:` 태그가 다르면 플랫 네임스페이스에서

    /// 같은 이름의 심볼이 실제로 충돌한다.

    fn instance_tag(&self, canon: &Path) -> String {
        if let Some(vendor) = self.vendor_root(canon) {
            if let Some(b) = crate::project::load_dep_bindings(&vendor) {
                if let Ok(rel) = canon.strip_prefix(&vendor) {
                    let comps: Vec<String> = rel
                        .components()
                        .filter_map(|c| c.as_os_str().to_str().map(str::to_string))
                        .collect();

                    if comps.len() >= 2 {
                        let key = format!("{}@{}", comps[0], comps[1]);

                        if b.insts.contains_key(&key) {
                            return format!("inst:{key}");
                        }
                    }
                }
            }
        }

        format!("file:{}", canon.display())
    }

    /// 이 파일이 속한 vendor 인스턴스가 **다중 버전**(같은 패키지

    /// 이름의 인스턴스가 dep 맵에 2개 이상)이면 `name@version` 키를

    /// 반환한다. 자기 아이템 리네임(`symremap`) 적용 여부 판정용.

    fn instance_multi(&self, canon: &Path) -> Option<String> {
        let vendor = self.vendor_root(canon)?;

        let b = crate::project::load_dep_bindings(&vendor)?;

        let rel = canon.strip_prefix(&vendor).ok()?;

        let comps: Vec<String> = rel
            .components()
            .filter_map(|c| c.as_os_str().to_str().map(str::to_string))
            .collect();

        if comps.len() < 2 {
            return None;
        }

        let key = format!("{}@{}", comps[0], comps[1]);

        if !b.insts.contains_key(&key) {
            return None;
        }

        // 같은 패키지 이름의 인스턴스가 2개 이상인지 — 인스턴스 키는

        // `name@version` 형태라 마지막 `@` 앞이 패키지 이름이다.

        let multi = b
            .insts
            .keys()
            .filter(|k| k.rsplit_once('@').map(|(n, _)| n) == Some(comps[0].as_str()))
            .count()
            >= 2;

        multi.then_some(key)
    }

    /// 아이템 키에서 인스턴스 접두어(`name@version::`)를 제거한

    /// **유효 이름** — 임포터 입장에서 보이는 이름. 멀티버전

    /// 네임스페이스 도입 후 실제 선언은 `inst::item`이지만 `use`

    /// 필터·중복 판정·참조 리라이트는 이 유효 이름 기준으로 한다.

    fn effective_key(&self, key: &str, origin: &str) -> String {
        if let Some(inst) = origin.strip_prefix("inst:") {
            let prefix = format!("{inst}::");

            if let Some(rest) = key.strip_prefix(&prefix) {
                return rest.to_string();
            }
        }

        key.to_string()
    }

    /// Map a `use` path to (module file, optional single-item filter).

    fn resolve_use(
        &mut self,

        from: &Path,

        u: &co_ast::Use,
    ) -> Result<(PathBuf, Option<String>), CliError> {
        let segs: Vec<String> = u
            .path
            .segments
            .iter()
            .map(|s| self.symbols.resolve(s.name).to_string())
            .collect();

        if segs.is_empty()
            || segs
                .iter()
                .any(|s| s.is_empty() || s.contains("..") || s.contains('/') || s.contains('\\'))
        {
            return Err(CliError::Other(format!(
                "invalid module path in `use` at {}",
                from.display()
            )));
        }

        let base = from.parent().unwrap_or_else(|| Path::new("."));

        let joined = |segs: &[String]| base.join(segs.join("/"));

        // 1) Whole path as a module file.

        let full = joined(&segs);

        for cand in [full.with_extension("dokdo"), full.join("mod.dokdo")] {
            if cand.is_file() {
                return Ok((cand, None));
            }
        }

        // 2) Parent path as module + last segment as single item.

        if segs.len() >= 2 {
            let module_segs = &segs[..segs.len() - 1];

            let module_path = joined(module_segs);

            for cand in [
                module_path.with_extension("dokdo"),
                module_path.join("mod.dokdo"),
            ] {
                if cand.is_file() {
                    return Ok((cand, Some(segs.last().expect("non-empty").clone())));
                }
            }
        }

        // 3) 벤더 패키지 — `<project>/vendor/` 아래에서 해결한다.

        // `co add`가 CO_REGISTRY에서 설치한 패키지가 여기 놓인다.

        if let Some(vendor) = self.vendor_root(from) {
            // dep 바인딩 맵(vendor/.co-deps) — 다중 버전 설치의

            // 임포터별 버전 컨텍스트. 프로젝트 파일은 [root],

            // vendor/<name>/<version>/ 아래 파일은 해당 인스턴스

            // 섹션을 쓴다. 맵이 없거나 컨텍스트 불일치면 flat 조회.

            let bindings = crate::project::load_dep_bindings(&vendor);

            // Some(None)=root 컨텍스트, Some(Some(key))=인스턴스,

            // None=맵 미사용(vendor 내부 비인스턴스 경로).

            let dep_ctx: Option<Option<String>> = match from.strip_prefix(&vendor) {
                Ok(rel) => {
                    let comps: Vec<String> = rel
                        .components()
                        .filter_map(|c| c.as_os_str().to_str().map(str::to_string))
                        .collect();

                    if comps.len() >= 2 {
                        let key = format!("{}@{}", comps[0], comps[1]);

                        bindings
                            .as_ref()
                            .filter(|b| b.insts.contains_key(&key))
                            .map(|_| Some(key))
                    } else {
                        None
                    }
                }

                Err(_) => Some(None),
            };

            // 버전 경로 우선 — dep 이름의 매니페스트 철자(co-math)와

            // `use` 식별자(co_math) 두 형태를 시도한다.

            let mut pkg: Option<std::path::PathBuf> = None;

            if let (Some(b), Some(ctx)) = (&bindings, &dep_ctx) {
                for cand in [segs[0].clone(), segs[0].replace('_', "-")] {
                    if let Some(ver) = b.lookup(ctx.as_deref(), &cand) {
                        let d = vendor.join(&cand).join(ver);

                        if d.is_dir() {
                            pkg = Some(d);

                            break;
                        }
                    }
                }
            }

            // 패키지 디렉터리는 매니페스트 이름 그대로(`co-math`)지만 `use`

            // 경로는 식별자만 허용하므로 `co_math` → `co-math` 폴백을 둔다.

            let pkg = pkg.or_else(|| {
                let direct = vendor.join(&segs[0]);

                if direct.is_dir() {
                    Some(direct)
                } else {
                    let d = vendor.join(segs[0].replace('_', "-"));

                    d.is_dir().then_some(d)
                }
            });

            let pkg = match pkg {


                Some(p) => p,


                None => {


                    return Err(CliError::Other(format!(


                    "module '{}' not found (looked for {}.dokdo, {}/mod.dokdo relative to {}, vendor/)",


                    segs.join("::"),


                    segs.join("/"),


                    segs.join("/"),


                    base.display()


                )))


                }


            };

            if segs.len() == 1 {
                // `use foo;` — 패키지 진입점 후보.

                for cand in [
                    pkg.join("lib.dokdo"),
                    pkg.join("mod.dokdo"),
                    pkg.join("src/lib.dokdo"),
                    pkg.join("src/mod.dokdo"),
                    pkg.join(format!("{}.dokdo", segs[0])),
                    // `co new` 바이너리 프로젝트(src/main.dokdo)도 publish/install 후

                    // 그대로 import 가능하도록 최종 폴백으로 둔다.
                    pkg.join("main.dokdo"),
                    pkg.join("src/main.dokdo"),
                ] {
                    if cand.is_file() {
                        return Ok((cand, None));
                    }
                }
            } else {
                // `use foo::bar[::baz]` — 패키지 내부 모듈/아이템.

                let rest = &segs[1..];

                let module_path = pkg.join(rest.join("/"));

                for cand in [
                    module_path.with_extension("dokdo"),
                    module_path.join("mod.dokdo"),
                ] {
                    if cand.is_file() {
                        return Ok((cand, None));
                    }
                }

                if rest.len() >= 2 {
                    let parent = pkg.join(rest[..rest.len() - 1].join("/"));

                    for cand in [parent.with_extension("dokdo"), parent.join("mod.dokdo")] {
                        if cand.is_file() {
                            return Ok((cand, Some(rest.last().expect("non-empty").clone())));
                        }
                    }
                }

                // `use foo::bar` — foo의 진입점에서 bar만 가져오는 형태.

                for entry in [
                    pkg.join("lib.dokdo"),
                    pkg.join("mod.dokdo"),
                    pkg.join("src/lib.dokdo"),
                    pkg.join("src/mod.dokdo"),
                    pkg.join("main.dokdo"),
                    pkg.join("src/main.dokdo"),
                ] {
                    if entry.is_file() {
                        return Ok((entry, Some(rest[0].clone())));
                    }
                }
            }
        }

        Err(CliError::Other(format!(
            "module '{}' not found (looked for {}.dokdo, {}/mod.dokdo relative to {}, vendor/)",
            segs.join("::"),
            segs.join("/"),
            segs.join("/"),
            base.display()
        )))
    }

    /// `from` 파일이 속한 프로젝트의 `vendor/` 디렉터리.

    /// `co.dokdo`(또는 레거시 `co.dokgo`)를 가진 조상을 위로 탐색한다.

    fn vendor_root(&self, from: &Path) -> Option<PathBuf> {
        let mut dir = from.parent()?.to_path_buf();

        loop {
            if dir.join("co.dokdo").is_file() || dir.join("co.dokgo").is_file() {
                let vendor = dir.join("vendor");

                // vendor/가 없는 매니페스트( vendor 패키지 자체의 co.dokdo

                // 등)는 프로젝트가 아니므로 계속 위로 탐색한다.

                if vendor.is_dir() {
                    return Some(vendor);
                }
            }

            if !dir.pop() {
                return None;
            }
        }
    }

    /// Dedup key for an item in the flat namespace. `Impl` blocks have no

    /// single name, so they key by `impl:<trait>:<type>`; `Use` never

    /// reaches here (consumed during loading).

    fn item_key(&self, item: &co_ast::Item) -> Option<String> {
        if let co_ast::Item::Impl(i) = item {
            let ty = self.symbols.resolve(i.type_name);

            let tr = i.trait_name.map(|t| self.symbols.resolve(t).to_string());

            return Some(format!("impl:{}:{}", tr.unwrap_or_default(), ty));
        }

        self.item_name(item)
    }

    fn item_name(&self, item: &co_ast::Item) -> Option<String> {
        let id = match item {
            co_ast::Item::Function(f) => f.name,

            co_ast::Item::Struct(s) => s.name,

            co_ast::Item::Enum(e) => e.name,

            co_ast::Item::Trait(t) => t.name,

            co_ast::Item::TypeAlias(a) => a.name,

            co_ast::Item::Const(c) => c.name,

            co_ast::Item::Static(s) => s.name,

            co_ast::Item::Impl(_) | co_ast::Item::Use(_) => return None,
        };

        Some(self.symbols.resolve(id).to_string())
    }
}

use co_parser::{Parser, ParserConfig};

/// 엔트리 포인트 존재 검사 — 실행 없이 main/test_* 유무만 확인한다.

/// `co build`처럼 프로그램을 실행하지 않는 경로가 공유한다.

fn check_entry_point(program: &Program, symbols: &SymbolTable) -> Result<(), CliError> {
    if program.items.is_empty() {
        return Ok(());
    }

    // Entry point check.

    let has_main = program.items.iter().any(|item| {
        if let co_ast::Item::Function(f) = item {
            let name = symbols.resolve(f.name);

            name == "main" || name == "메인" || name == "メイン"
        } else {
            false
        }
    });

    if !has_main {
        // main이 없어도 파일이 테스트 모음이면 올바른 안내를 준다 —

        // "no functions found"는 혼란스럽다(test_demo.dokdo 사례).

        let has_tests = program.items.iter().any(|item| {
            matches!(item, co_ast::Item::Function(f)


                if symbols.resolve(f.name).starts_with("test_"))
        });

        return Err(CliError::Interpreter(
            if has_tests {
                "no main function found — this file only contains test functions; \


             run them with `co test <file>`"
            } else {
                "no main function found — define `fn main()` to run this file"
            }
            .to_string(),
        ));
    }

    Ok(())
}

fn interpret_program(
    program: &Program,

    symbols: SymbolTable,

    profile: &co_udl::LanguageProfile,
) -> Result<i32, CliError> {
    check_entry_point(program, &symbols)?;

    #[cfg(feature = "interpreter")]
    {
        // 런타임 오류는 경고가 아니라 실패다 — exit 0으로 위장하면

        // `co run`의 반환 코드를 신뢰할 수 없게 된다(버그 D4 재발 방지).

        // 인터프리터 오류는 그대로 상위로 전파해 non-zero exit을 보장한다.

        try_run_with_interpreter(program, symbols, profile).map_err(CliError::Interpreter)
    }

    #[cfg(not(feature = "interpreter"))]
    {
        let _ = symbols;

        Ok(0)
    }
}

/// `main()`의 Int 반환값을 프로세스 종료 코드로 쓴다. Unit/기타 값은 0.

#[cfg(feature = "interpreter")]

fn try_run_with_interpreter(
    program: &Program,

    symbols: co_symbol::SymbolTable,

    profile: &co_udl::LanguageProfile,
) -> Result<i32, String> {
    let mut interp = build_interpreter(symbols, profile);

    let value = interp
        .run(program)
        .map_err(|e| format!("runtime error: {}", e))?;

    Ok(match value {
        co_interpreter::Value::Int(n) => n as i32,

        _ => 0,
    })
}

/// Build an interpreter with builtins registered and localized aliases

/// (출력 → print, 表示 → println, ...) from the profile's function table.

#[cfg(feature = "interpreter")]

fn build_interpreter(
    symbols: co_symbol::SymbolTable,

    profile: &co_udl::LanguageProfile,
) -> co_interpreter::Interpreter {
    let mut interp = co_interpreter::Interpreter::with_symbols(symbols);

    for (localized_name, builtin) in &profile.natural.functions {
        let canonical = builtin_runtime_name(*builtin);

        interp.add_builtin_alias(localized_name, canonical);
    }

    interp.set_auto_declare(profile.syntax.indent_based);

    interp
}

/// Run a Co lang file immediately via the LLVM JIT (lli).

pub fn run_file_llvm(path: &Path, profile_name: Option<&str>) -> Result<(), CliError> {
    run_file_llvm_with(
        path,
        profile_name,
        co_llvm::OptLevel::O0,
        co_llvm::TargetTriple::Host,
    )
}

/// Run a Co lang file via lli with explicit optimization and target.

pub fn run_file_llvm_with(
    path: &Path,

    profile_name: Option<&str>,

    opt: co_llvm::OptLevel,

    triple: co_llvm::TargetTriple,
) -> Result<(), CliError> {
    if matches!(triple, co_llvm::TargetTriple::Wasm32) {
        return Err(CliError::Other(
            "wasm32 target cannot be run through lli; use `co build --backend wasm`".to_string(),
        ));
    }

    let ir = emit_llvm_for_file(path, profile_name, triple)?;

    let temp_dir = TempDir::create("run")?;

    let ll_path = temp_dir.path().join(format!(
        "{}.ll",
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("output")
    ));

    fs::write(&ll_path, &ir).map_err(|e| CliError::WriteFile {
        path: ll_path.display().to_string(),

        source: e,
    })?;

    let bin = find_llvm_bin().ok_or_else(|| {
        CliError::Other(
            "LLVM toolchain not found (set CO_LLVM_BIN or add llc/lli to PATH)".to_string(),
        )
    })?;

    let lli = llvm_tool(&bin, "lli").ok_or_else(|| {
        CliError::Other(format!("LLVM toolchain at {} has no lli", bin.display()))
    })?;

    let status = std::process::Command::new(lli)
        .arg(opt.flag())
        .arg(&ll_path)
        .status()
        .map_err(|e| CliError::Other(format!("failed to run lli: {}", e)))?;

    if !status.success() {
        return Err(CliError::ProgramExit(status.code().unwrap_or(1)));
    }

    Ok(())
}

/// Parse a Co lang file and emit LLVM IR text for the given target triple.

fn emit_llvm_for_file(
    path: &Path,

    profile_name: Option<&str>,

    triple: co_llvm::TargetTriple,
) -> Result<String, CliError> {
    let profile = resolve_profile(profile_name)?;

    let (program, symbols) = load_program(path, &profile)?;

    warn_program_diagnostics(path, &program, &symbols, &profile);

    reject_gui_on_backend(path, &program, &symbols, "LLVM")?;

    // 빈 파일은 진입점 검사에서 허용된다(인터프리터/VM과 동일 계약).

    // LLVM 백엔드는 main을 만들지 못하므로 최소 IR을 직접 돌려준다.

    if program.items.is_empty() {
        return Ok(match triple {
            co_llvm::TargetTriple::Wasm32 => {
                "define void @_start() {\nentry:\n  ret void\n}\n".to_string()
            }

            _ => "define i32 @main() {\nentry:\n  ret i32 0\n}\n".to_string(),
        });
    }

    let mut pipeline = pipeline::Pipeline::with_symbols(symbols.clone());

    let hir = pipeline.lower_ast(&program);

    // desugar가 Option/Result 등 새 심볼을 intern할 수 있으므로 파이프라인의

    // (갱신된) 테이블을 넘긴다 — 원본 `symbols`는 id 범위가 좁아 패닉한다.

    co_llvm::emit_program_for_types_with_aliases(
        &hir,
        &pipeline.symbols,
        triple,
        &pipeline.types,
        builtin_alias_map(&profile),
    )
    .map_err(|e| CliError::Other(format!("LLVM backend: {}", e)))
}

// ---------------------------------------------------------------------------

// collect_files

// ---------------------------------------------------------------------------

pub fn collect_files(root: &Path, ext: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();

    if root.is_dir() {
        let entries = match fs::read_dir(root) {
            Ok(rd) => rd,

            Err(_) => return files,
        };

        for entry in entries.filter_map(|e| e.ok()) {
            let p = entry.path();

            if p.is_dir() {
                files.extend(collect_files(&p, ext));
            } else if let Some(e) = p.extension() {
                if e == ext {
                    files.push(p);
                }
            }
        }
    } else if let Some(e) = root.extension() {
        if e == ext {
            files.push(root.to_path_buf());
        }
    }

    files.sort();

    files
}

// ---------------------------------------------------------------------------

// run / check / ast

// ---------------------------------------------------------------------------

pub fn run_optimization_level(release: bool) -> co_llvm::OptLevel {
    if release {
        co_llvm::OptLevel::O2
    } else {
        co_llvm::OptLevel::O0
    }
}

pub fn run_file(
    path: &Path,

    backend: &str,

    profile_name: Option<&str>,

    release: bool,
) -> Result<(), CliError> {
    // 백엔드 이름 정규화 — 과거에는 인식 못한 이름이 조용히 tree

    // 인터프리터로 폴백해 "vm"으로 실행한 테스트가 인터프리터를 두 번

    // 돌리는 함정이 있었다. 별칭만 받고 나머지는 명시 오류.

    let backend = match backend {
        "tree" | "interp" => "tree",

        "vm" | "bytecode" => "bytecode",

        "mir" => "mir",

        "llvm" | "native" => "llvm",

        other => {
            return Err(CliError::Other(format!(
                "unknown backend: {other} (expected tree, bytecode, mir, or llvm)"
            )))
        }
    };

    if release {
        return run_file_llvm_with(
            path,
            profile_name,
            run_optimization_level(true),
            co_llvm::TargetTriple::Host,
        );
    }

    if backend == "mir" {
        return run_file_mir(path, profile_name);
    }

    if backend == "llvm" || backend == "native" {
        return run_file_llvm(path, profile_name);
    }

    if backend == "bytecode" {
        return run_file_bytecode(path, profile_name);
    }

    let profile = resolve_profile(profile_name)?;

    let (program, symbols) = load_program(path, &profile)?;

    warn_program_diagnostics(path, &program, &symbols, &profile);

    let code = interpret_program(&program, symbols, &profile)?;

    if code != 0 {
        return Err(CliError::ProgramExit(code));
    }

    Ok(())
}

/// Run a Co lang file on the bytecode VM (co-vm) — co-bytecode로 컴파일한

/// 뒤 co-vm 스택 머신에서 실행한다(CO_LANG_REVIEW_2026-09-02.md B-1).

/// 프레임이 힙에 쌓이므로 깊은 재귀에서도 네이티브 스택 크래시가 없다.

pub fn run_file_bytecode(path: &Path, profile_name: Option<&str>) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name)?;

    let (program, symbols) = load_program(path, &profile)?;

    warn_program_diagnostics(path, &program, &symbols, &profile);

    // interpret_program과 동일한 진입점 검사 — main 없는 파일을 VM이

    // 조용히 "성공"시키면 interp/LLVM의 명시 오류와 발산한다

    // (test_demo.dokdo처럼 test_*만 있는 파일 포함).

    check_entry_point(&program, &symbols)?;

    // UDL 현지화 빌트인 별칭(출력→print 등) — 인터프리터의

    // add_builtin_alias와 동일하게 VM 경로에도 주입해야 `출력()`이

    // "undefined variable"이 아니라 빌트인으로 해석된다.

    let aliases = builtin_alias_map(&profile);

    let module = co_bytecode::compile_program_with_aliases(&program, &symbols, aliases)
        .map_err(|e| CliError::Interpreter(format!("bytecode compile error: {e}")))?;

    let mut vm = co_vm::Vm::new(&module);

    let res = vm.run();

    // 오류로 종료돼도 실행 중 출력은 보존한다.

    print!("{}", vm.take_output());

    let value = res.map_err(|e| CliError::Interpreter(format!("runtime error: {e}")))?;

    if let co_vm::Value::Int(code) = value {
        if code != 0 {
            return Err(CliError::ProgramExit(code as i32));
        }
    }

    Ok(())
}

/// Run a Co lang file through the MIR backend: AST → HIR → MIR

/// (`Pipeline::lower_hir`, drop glue 포함) → co-bytecode의 MIR lowering

/// (`compile_mir_program`) → co-vm 스택 머신. bytecode 백엔드와 동일한

/// VM 위에서 실행되므로 실행 의미론은 bytecode 경로를 따른다.

pub fn run_file_mir(path: &Path, profile_name: Option<&str>) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name)?;

    let (program, symbols) = load_program(path, &profile)?;

    warn_program_diagnostics(path, &program, &symbols, &profile);

    check_entry_point(&program, &symbols)?;

    let mut pipeline = pipeline::Pipeline::with_symbols(symbols);

    let hir = pipeline.lower_ast(&program);

    let mir = pipeline
        .lower_hir(&hir)
        .map_err(|e| CliError::Other(format!("mir lowering error: {e}")))?;

    let aliases = builtin_alias_map(&profile);

    let module = co_bytecode::compile_mir_program(&mir, &pipeline.symbols, aliases)
        .map_err(|e| CliError::Interpreter(format!("mir compile error: {e}")))?;

    if std::env::var_os("CO_MIR_DEBUG").is_some() {
        eprintln!("{}", co_bytecode::disassemble_module(&module));
    }

    let mut vm = co_vm::Vm::new(&module);

    let res = vm.run();

    print!("{}", vm.take_output());

    let value = res.map_err(|e| CliError::Interpreter(format!("runtime error: {e}")))?;

    if let co_vm::Value::Int(code) = value {
        if code != 0 {
            return Err(CliError::ProgramExit(code as i32));
        }
    }

    Ok(())
}

/// UDL 프로파일의 현지화 빌트인 이름 → canonical 이름 맵.

/// 세 백엔드(interp `add_builtin_alias`, VM `compile_program_with_aliases`,

/// LLVM emitter `set_builtin_aliases`)가 공유하는 동일 규약.

fn builtin_alias_map(
    profile: &co_udl::LanguageProfile,
) -> std::collections::HashMap<String, String> {
    profile
        .natural
        .functions
        .iter()
        .map(|(localized, bid)| (localized.clone(), builtin_runtime_name(*bid).to_string()))
        .collect()
}

fn builtin_runtime_name(builtin: co_udl::BuiltinId) -> &'static str {
    match builtin {
        co_udl::BuiltinId::ToInt => "int",

        co_udl::BuiltinId::ToFloat => "float",

        co_udl::BuiltinId::ToString => "str",

        co_udl::BuiltinId::ToBool => "bool",

        other => co_udl::profile_file::builtin_to_canonical(other),
    }
}

fn builtin_type_signature(builtin: co_udl::BuiltinId) -> (Option<usize>, co_type::TypeId) {
    use co_type::TypeId as T;

    use co_udl::BuiltinId as B;

    match builtin {
        B::Print | B::Println => (Some(1), T::UNIT),

        B::Input => (Some(0), T::STRING),

        B::Len => (Some(1), T::INT64),

        B::Range => (None, T::ERROR),

        B::ToInt => (Some(1), T::INT64),

        // abs/min/max는 입력에 따라 Int/Float를 반환하는 동적 빌트인 —

        // co-typecheck의 std 테이블과 동일하게 unknown으로 둔다.
        B::Abs => (Some(1), T::ERROR),

        B::Min | B::Max => (Some(2), T::ERROR),

        B::Pow => (Some(2), T::FLOAT64),

        B::ToFloat | B::Sqrt => (Some(1), T::FLOAT64),
        B::Floor => (Some(1), T::FLOAT64),
        B::Ceil => (Some(1), T::FLOAT64),
        B::Round => (Some(1), T::FLOAT64),
        B::Trunc => (Some(1), T::FLOAT64),
        B::Exp => (Some(1), T::FLOAT64),
        B::Ln => (Some(1), T::FLOAT64),
        B::Log2 => (Some(1), T::FLOAT64),
        B::Log10 => (Some(1), T::FLOAT64),
        B::Sin => (Some(1), T::FLOAT64),
        B::Cos => (Some(1), T::FLOAT64),

        B::ToString => (Some(1), T::STRING),

        B::Join => (Some(2), T::STRING),

        B::ToBool => (Some(1), T::BOOL),

        B::Append | B::Contains | B::Split => (Some(2), T::ERROR),

        B::Pop | B::Reverse => (Some(1), T::ERROR),

        // sort(list[, cmp]) — 선택 비교자 인자.
        B::Sort => (None, T::ERROR),

        B::Map | B::Filter => (Some(2), T::ERROR),

        B::Reduce => (Some(3), T::ERROR),

        // 문자열 배치 1 (P2 stdlib) — sub 규약과 동일 (start, end) 배타적
        B::Upper | B::Lower | B::Trim => (Some(1), T::STRING),

        B::Replace | B::Substring => (Some(3), T::STRING),

        B::StartsWith | B::EndsWith => (Some(2), T::BOOL),

        B::IndexOf => (Some(2), T::INT64),

        B::CharAt => (Some(2), T::STRING),

        B::Repeat => (Some(2), T::STRING),

        // 컬렉션 배치2 — concat는 List/Str 동적, mean은 Float, remove_at은 동적.
        B::Concat => (Some(2), T::ERROR),

        B::Mean => (Some(1), T::FLOAT64),

        B::RemoveAt => (Some(2), T::ERROR),

        // 수학 배치3 — random은 Float [0,1), randint는 Int [0,n).
        B::Random => (Some(0), T::FLOAT64),

        B::RandInt => (Some(1), T::INT64),

        // 파일 IO 20종 — co-typecheck std 테이블과 동일 시그니처.
        B::ReadFile => (Some(1), T::STRING),

        B::WriteFile | B::AppendFile => (Some(2), T::UNIT),

        B::FileExists => (Some(1), T::BOOL),

        B::RemoveFile => (Some(1), T::UNIT),

        B::FileSize => (Some(1), T::INT64),

        B::ReadLines => (Some(1), T::ERROR),

        B::WriteLines | B::CopyFile => (Some(2), T::UNIT),

        B::ListDir => (Some(1), T::ERROR),

        B::MakeDir | B::RemoveDir => (Some(1), T::UNIT),

        B::RenameFile => (Some(2), T::UNIT),

        B::CurrentDir => (Some(0), T::STRING),

        B::PathJoin => (Some(2), T::STRING),

        B::BaseName | B::DirName => (Some(1), T::STRING),

        B::IsLink | B::IsDir | B::IsFile => (Some(1), T::BOOL),
    }
}

/// 타입체커 + co-semantic Resolver 진단 모음.

struct ProgramDiagnostics {
    /// 시맨틱 오류 발생 여부 — true이면 타입 오류는 수집하지 않는다

    /// (check_file의 기존 조기 반환 의미론 유지).
    semantic_failed: bool,

    /// `"{path}: {kind} error: {msg}"` 형식으로 이미 포맷된 줄들.
    messages: Vec<String>,
}

/// `co check`와 컴파일 경로(run/build)가 공유하는 진단 파이프라인.

/// 타입체크는 canonical AST 위에서, 이름 해석은 co-semantic Resolver로

/// 수행한다 — 후자는 typecheck가 안 잡는 중복 정의/미정의 타입을 보고한다.

fn diagnose_program(
    path: &Path,

    program: &Program,

    symbols: &SymbolTable,

    profile: &LanguageProfile,
) -> ProgramDiagnostics {
    // Type check over the canonical AST (shares the parser's symbol table).

    let mut checker = co_typecheck::TypeChecker::with_symbols(symbols.clone());

    checker.register_std_builtins();

    // Localized builtin aliases (출력/表示/... → print) and type aliases

    // (정수 → Int64, 整数 → Int64, ...) from the UDL profile.

    for (localized, builtin_id) in &profile.natural.functions {
        let name = builtin_runtime_name(*builtin_id);

        let (arity, ret) = builtin_type_signature(*builtin_id);

        let ret = if ret == co_type::TypeId::ERROR {
            checker.types.error()
        } else {
            ret
        };

        checker.add_builtin(localized, arity, ret);

        checker.add_builtin(name, arity, ret);
    }

    for (localized, ct) in &profile.natural.types {
        let tid = match ct {
            co_udl::CanonicalType::Unit => co_type::TypeId::UNIT,

            co_udl::CanonicalType::Int8 => co_type::TypeId::INT8,

            co_udl::CanonicalType::Int16 => co_type::TypeId::INT16,

            co_udl::CanonicalType::Int32 => co_type::TypeId::INT32,

            co_udl::CanonicalType::Int64 => co_type::TypeId::INT64,

            co_udl::CanonicalType::UInt8 => co_type::TypeId::UINT8,

            co_udl::CanonicalType::UInt16 => co_type::TypeId::UINT16,

            co_udl::CanonicalType::UInt32 => co_type::TypeId::UINT32,

            co_udl::CanonicalType::UInt64 => co_type::TypeId::UINT64,

            co_udl::CanonicalType::Float32 => co_type::TypeId::FLOAT32,

            co_udl::CanonicalType::Float64 => co_type::TypeId::FLOAT64,

            co_udl::CanonicalType::Char => co_type::TypeId::CHAR,

            co_udl::CanonicalType::String | co_udl::CanonicalType::Bytes => co_type::TypeId::STRING,

            _ => continue,
        };

        checker.add_type_alias(localized, tid);
    }

    checker.auto_declare = profile.syntax.indent_based;

    checker.check_program(program);

    let type_errors = checker.take_errors();

    // 이름 해석 통합(P3-1): co-semantic Resolver는 typecheck가

    // 안 잡는 중복 정의/미정의 타입을 보고한다. UDL 지역화 빌트인/

    // 타입 이름은 externals로 등록해 오탐을 막는다.

    let mut resolver = co_semantic::Resolver::new();

    for localized in profile.natural.functions.keys() {
        resolver.externals.insert(localized.clone());
    }

    for localized in profile.natural.types.keys() {
        resolver.externals.insert(localized.clone());
    }

    // Option/Result constructors — built-in enum variants that

    // resolve as function calls.

    resolver.externals.insert("Some".to_string());

    resolver.externals.insert("None".to_string());

    resolver.externals.insert("Ok".to_string());

    resolver.externals.insert("Err".to_string());

    // async/채널 빌트인 — co-typecheck register_std_builtins와 동기화.

    // 채널 타입이 타입 시스템에 없어 시그니처는 unknown이지만 이름 해석은

    // externals로 통과시켜야 `co check`가 채널 프로그램을 거부하지 않는다.

    for name in [
        "channel",
        "send",
        "recv",
        "try_recv",
        "close",
        "is_closed",
        "stream",
        "spawn",
        "cancel",
        "is_done",
        "select",
    ] {
        resolver.externals.insert(name.to_string());
    }

    resolver.auto_declare = profile.syntax.indent_based; // indent 프로파일(Python 식) 나키드 대입 허용(스코프 규칙 상충 해소).

    let semantic_errors = resolver.resolve(program, symbols);

    if !semantic_errors.is_empty() {
        return ProgramDiagnostics {
            semantic_failed: true,

            messages: semantic_errors
                .iter()
                .map(|e| format!("{}: semantic error: {}", path.display(), e))
                .collect(),
        };
    }

    // `use` 아이템은 load_program의 ModuleLoader가 이미 소비한다 —

    // 여기까지 Item::Use가 도달하는 경로는 없다.

    ProgramDiagnostics {
        semantic_failed: false,

        messages: type_errors
            .iter()
            .map(|err| format!("{}: type error: {}", path.display(), err))
            .collect(),
    }
}

/// 컴파일 경로(run/build)에서 타입/시맨틱 진단을 경고로 표면화한다.

/// `co check`는 같은 진단을 오류로 보고하므로 두 명령의 괴리를 줄인다.

///

/// 기본 활성 — co-semantic/co-typecheck의 오탐이 정리된 뒤에는 잔여

/// 경고가 거의 전부 실질 진단이다. `CO_TYPECHECK_WARN=0`으로 끌 수 있다.

fn warn_program_diagnostics(
    path: &Path,

    program: &Program,

    symbols: &SymbolTable,

    profile: &LanguageProfile,
) {
    if std::env::var("CO_TYPECHECK_WARN").as_deref() == Ok("0") {
        return;
    }

    for message in diagnose_program(path, program, symbols, profile).messages {
        eprintln!("warning: {message}");
    }
}

pub fn check_file(path: &Path, profile_name: Option<&str>) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name)?;

    let (program, symbols) = load_program(path, &profile)?;

    let diagnostics = diagnose_program(path, &program, &symbols, &profile);

    if !diagnostics.messages.is_empty() {
        for message in &diagnostics.messages {
            eprintln!("{message}");
        }

        return Err(CliError::Other(
            if diagnostics.semantic_failed {
                "semantic analysis failed"
            } else {
                "type check failed"
            }
            .to_string(),
        ));
    }

    println!(
        "{}: OK (no errors, {} item(s) parsed, types check)",
        path.display(),
        program.items.len()
    );

    Ok(())
}

pub fn new_project(name: &str, _template: &str) -> Result<(), CliError> {
    // 프로젝트명은 디렉터리 경로이자 co.dokdo의 TOML 문자열 — 경로 탈출과

    // 매니페스트 인젝션을 막기 위해 문자셋을 제한한다.

    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains("..")
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(CliError::ProjectCreation(format!(
            "invalid project name '{name}' (allowed: ASCII letters, digits, '-', '_', '.')"
        )));
    }

    let project_dir = PathBuf::from(name);

    if project_dir.exists() {
        return Err(CliError::ProjectCreation(format!(
            "directory '{}' already exists",
            name
        )));
    }

    fs::create_dir_all(project_dir.join("src"))
        .map_err(|e| CliError::ProjectCreation(e.to_string()))?;

    let src_dir = project_dir.join("src");

    {
        let main_co = r#"// Co lang project entry point.


fn main() -> Int {


    print("Hello from Co lang!");


    return 0;


}


"#;

        fs::write(src_dir.join("main.dokdo"), main_co)
            .map_err(|e| CliError::ProjectCreation(e.to_string()))?;
    }

    let dokdo = format!(
        r#"[package]


name = "{}"


version = "0.1.0"


edition = "2024"


language = "EnglishRust"





[dependencies]


"#,
        name
    );

    fs::write(project_dir.join("co.dokdo"), dokdo)
        .map_err(|e| CliError::ProjectCreation(e.to_string()))?;

    println!(
        "Created Co lang project '{}' at {}",
        name,
        project_dir.display()
    );

    println!("\nTo get started:");

    println!("  cd {}", name);

    println!("  co run src/main.dokdo");

    Ok(())
}

// ---------------------------------------------------------------------------

// REPL

// ---------------------------------------------------------------------------

pub fn repl(profile_name: Option<&str>) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name)?;

    let mut symbols = SymbolTable::new();

    #[cfg(feature = "interpreter")]
    let mut interp = build_interpreter(symbols.clone(), &profile);

    #[cfg(feature = "interpreter")]
    let mut env = interp.create_environment();

    #[cfg(feature = "interpreter")]
    {
        symbols = interp.symbols().clone();
    }

    #[cfg(not(feature = "interpreter"))]
    let _ = &mut symbols;

    println!(
        "Co lang REPL v{} [{}]",
        env!("CARGO_PKG_VERSION"),
        profile.name
    );

    println!("Type `.help` for commands, `.quit` to exit.\n");

    let stdin = io::stdin();

    loop {
        print!("co> ");

        io::stdout().flush().ok();

        let mut input = String::new();

        match stdin.lock().read_line(&mut input) {
            Ok(0) => break,

            Ok(_) => {}

            Err(e) => {
                eprintln!("read error: {}", e);

                break;
            }
        }

        let trimmed = input.trim();

        if trimmed.is_empty() {
            continue;
        }

        if trimmed == ".quit" || trimmed == ".exit" {
            println!("Goodbye!");

            break;
        }

        if trimmed == ".help" {
            println!("  .quit, .exit   - Exit the REPL");

            println!("  .help          - Show this help");

            continue;
        }

        if trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }

        let file_id = FileId::new(0);

        // REPL도 span 보존 토큰화 — 실패 보고가 실제 위치를 가리킨다.

        let (lexer_tokens, lexer_errors) = co_lexer::tokenize_lexed(trimmed, file_id, &profile);

        let tokens: Vec<co_parser::SpannedToken> = lexer_tokens
            .into_iter()
            .map(|t| co_parser::SpannedToken {
                kind: t.kind,

                text: t.text,

                span: t.span,
            })
            .collect();

        if !lexer_errors.is_empty() {
            for err in &lexer_errors {
                eprintln!("lexer error: {}", err.message);
            }

            continue;
        }

        let parser = Parser::new();

        // 표현식/문 시도는 span 없는 Token API를 쓴다 — 위치 표시가

        // 필요한 실패 보고는 아래 parse_program_spanned 경로가 담당한다.

        let plain_tokens: Vec<co_token::Token> = tokens
            .iter()
            .map(|t| co_token::Token::new(t.kind.clone(), t.text.clone()))
            .collect();

        #[cfg(feature = "interpreter")]
        {
            let parsed_expr = parser.parse_expr_source(&plain_tokens, &profile, &mut symbols);

            let parsed_stmt = if parsed_expr.is_err() {
                parser
                    .parse_stmt_source(&plain_tokens, &profile, &mut symbols)
                    .ok()
            } else {
                None
            };

            let parsed_program = if parsed_expr.is_err() && parsed_stmt.is_none() {
                parser
                    .parse_program_spanned(tokens.clone(), &profile, &mut symbols)
                    .ok()
            } else {
                None
            };

            // 전부 실패하면 무엇이 잘못됐는지 알려줘야 한다 — 실제 파서

            // 오류를 보고하고, 파서가 회복해 아이템을 냈다면 첫 진단만

            // 안내로 덧붙인다.

            let parse_failure =
                if parsed_expr.is_err() && parsed_stmt.is_none() && parsed_program.is_none() {
                    Some(parser.parse_program_spanned(tokens.clone(), &profile, &mut symbols))
                } else {
                    None
                };

            *interp.symbols_mut() = symbols.clone();

            if let Ok(expr) = parsed_expr {
                match interp.eval_expr(&expr, &mut env) {
                    Ok(value) => {
                        if value != co_interpreter::Value::Unit {
                            println!("{}", value.display());
                        }
                    }

                    Err(e) => eprintln!("runtime error: {}", e),
                }

                continue;
            }

            if let Some(stmt) = parsed_stmt {
                if let Err(e) = interp.exec_stmt(&stmt, &mut env) {
                    eprintln!("runtime error: {}", e);
                }

                continue;
            }

            if let Some(program) = parsed_program {
                if let Err(e) = interp.exec_program(&program, &mut env) {
                    eprintln!("runtime error: {}", e);
                } else if program.items.is_empty() {
                    println!("(nothing to evaluate)");
                }

                continue;
            }

            match parse_failure {
                Some(Err(e)) => eprintln!(
                    "parse error in (repl): {}",
                    format_parse_error(Path::new("(repl)"), &input, &e)
                ),

                _ => eprintln!("parse error: input is not a valid expression or program"),
            }
        }

        #[cfg(not(feature = "interpreter"))]
        {
            match parser.parse_program(&tokens, &profile, &mut symbols) {
                Ok(program) => println!("Parsed {} item(s).", program.items.len()),

                Err(e) => eprintln!(
                    "parse error in (repl): {}",
                    format_parse_error(Path::new("(repl)"), &input, &e)
                ),
            }
        }
    }

    Ok(())
}

// ---------------------------------------------------------------------------

// udl_list / udl_new

// ---------------------------------------------------------------------------

/// Dump the MIR (Mid-level IR) of a file — makes the otherwise-discarded

/// Pipeline HIR→MIR lowering observable (CO_LANG_REVIEW_2026-09-02.md C-4).

pub fn mir_file(path: &Path, profile_name: Option<&str>) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name)?;

    let (program, symbols) = load_program(path, &profile)?;

    let mut pipeline = pipeline::Pipeline::with_symbols(symbols);

    let hir = pipeline.lower_ast(&program);

    let mir = pipeline
        .lower_hir(&hir)
        .map_err(|error| CliError::Other(error.to_string()))?;

    println!("// MIR: {} functions", mir.functions.len());

    println!("{mir:#?}");

    Ok(())
}

pub fn udl_list() -> Result<(), CliError> {
    println!("Builtin natural languages (5):");

    for name in [
        "english-rust",
        "english-python",
        "korean-rust",
        "korean-python",
        "spanish-kotlin",
    ] {
        println!("  {}", name);
    }

    println!("\n11 natural language profiles via built-in constructors");

    println!("Custom profiles: profiles/<name>.dokdoprofile (use `co udl new` to scaffold)");

    let profiles_dir = Path::new("profiles");

    if profiles_dir.is_dir() {
        let files = collect_files(profiles_dir, "dokdo");

        if !files.is_empty() {
            println!("\nProject .dokdoprofile profiles:");

            for f in &files {
                println!("  {}", f.display());
            }
        }
    }

    Ok(())
}

pub fn udl_new(name: &str) -> Result<(), CliError> {
    // name은 profiles/<name>.dokdoprofile 경로에 그대로 들어가므로 경로

    // 구분자/`..`를 배제한다.

    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(CliError::Other(format!(
            "invalid profile name '{name}' (use ASCII letters, digits, '-' or '_')"
        )));
    }

    let dir = Path::new("profiles");

    fs::create_dir_all(dir).map_err(|e| CliError::WriteFile {
        path: dir.display().to_string(),

        source: e,
    })?;

    let path = dir.join(format!("{}.dokdoprofile", name));

    if path.exists() {
        return Err(CliError::Other(format!(
            "{} already exists",
            path.display()
        )));
    }

    // Scaffold a minimal profile with English Core seeded.

    let toml = format!(


        "[profile]\nname = \"{}\"\nlocale = \"en-US\"\n\n[syntax]\nblock = \"brace\"\nfunction = \"rust\"\nvariable = \"let\"\nreturn_type = \"after\"\nindent_based = false\nstring_interpolation = true\nterminator = \"required\"\n",


        name


    );

    // Verify it round-trips.

    let p = co_udl::LanguageProfile::from_toml_str(&toml)
        .map_err(|e| CliError::Other(format!("scaffold validation failed: {e}")))?;

    let _ = p.to_toml_string();

    fs::write(&path, &toml).map_err(|e| CliError::WriteFile {
        path: path.display().to_string(),

        source: e,
    })?;

    println!("Created profile: {}", path.display());

    Ok(())
}
