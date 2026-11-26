//! KO Lang CLI library — commands, toolchain, and evaluation pipeline.
//!
//! `ko` binary: run / check / build (c, llvm, wasm) / test / lint / fmt /
//! repl / ast / new / lsp / udl / doctor / add / remove.

use ko_ast::{Block, Expr, LitKind, Program};
use ko_source::FileId;
use ko_span::Span;
use ko_symbol::SymbolTable;
use ko_udl::LanguageProfile;

use std::fmt;
use std::fs;
use std::io::{self, BufRead, Write as _};
use std::path::{Path, PathBuf};

pub mod pipeline;
pub mod project;
mod symremap;

pub use project::{
    add_dependency, doctor, publish_project, remove_dependency, unyank_package, yank_package,
};

/// `ko lock` — ko.dokdo를 스냅샷해 ko.dokdo.lock을 기록한다
/// (ko-package의 잠금 파일 슬라이스 — 매니페스트 해시로 변경 감지).
/// 레거시 `ko.dokgo` 매니페스트도 폴백으로 받는다.
pub fn lock_project(offline: bool) -> Result<(), CliError> {
    let manifest = Path::new("ko.dokdo");
    let manifest = if manifest.exists() {
        manifest.to_path_buf()
    } else {
        Path::new("ko.dokgo").to_path_buf()
    };
    // 잠금 파일명은 매니페스트 파일명을 따른다(ko.dokdo→ko.dokdo.lock,
    // 레거시 ko.dokgo→ko.dokgo.lock).
    let lock_name = format!("{}.lock", manifest.file_name().unwrap().to_string_lossy());
    if !manifest.exists() {
        return Err(CliError::ProjectCreation(
            "ko.dokdo not found — run `ko new <project>` first".to_string(),
        ));
    }
    let content = std::fs::read_to_string(&manifest).map_err(|e| CliError::ReadFile {
        path: manifest.display().to_string(),
        source: e,
    })?;
    let lock = ko_package::LockFile::from_dokdo(&content)
        .map_err(|e| CliError::ProjectCreation(format!("invalid manifest: {e}")))?;

    // 레지스트리가 설정돼 있으면 재귀 resolver로 lock v2(해석된 그래프)를
    // 기록한다. 없으면 매니페스트 스냅샷(v1)만 기록한다.
    let manifest_url = ko_package::registry_http::registry_url_from_manifest(&content);
    let manifest_mirrors = ko_package::registry_http::registry_mirrors_from_manifest(&content);
    let mut http = manifest_url
        .and_then(|u| ko_package::registry_http::RegistryPool::open(u, &manifest_mirrors).ok())
        .or_else(ko_package::registry_http::RegistryPool::from_env);
    if offline || ko_package::registry_http::offline_env() {
        if let Some(reg) = http.as_mut() {
            reg.set_offline(true);
        }
    }
    // [registry] trusted-keys가 있으면 index 서명 검증 활성화.
    let policy = ko_package::sign::policy_from_manifest(&content);
    if let (true, Some(reg)) = (policy.is_active(), http.as_mut()) {
        reg.set_policy(policy);
    }
    let resolved = if let Some(reg) = http {
        ko_package::resolve::resolve_tree(
            &ko_package::resolve::PoolSource(&reg),
            &lock.dependencies,
        )
        .map(Some)
        .map_err(|e| CliError::ProjectCreation(format!("dependency resolution failed: {e}")))?
    } else if let Some(local) = ko_package::registry::LocalRegistry::from_env() {
        ko_package::resolve::resolve_tree(
            &ko_package::resolve::LocalSource(&local),
            &lock.dependencies,
        )
        .map(Some)
        .map_err(|e| CliError::ProjectCreation(format!("dependency resolution failed: {e}")))?
    } else {
        None
    };

    let (out, summary) = match resolved {
        Some(graph) => {
            let v3 = ko_package::resolve::LockV3 {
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
    std::fs::write(lock_path, &out).map_err(|e| CliError::WriteFile {
        path: lock_path.display().to_string(),
        source: e,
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
    Parse(ko_parser::ParseError),
    Interpreter(String),
    Other(String),
    ProjectCreation(String),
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
            CliError::Parse(e) => write!(f, "parse error: {}", e),
            CliError::Interpreter(e) => write!(f, "interpreter error: {}", e),
            CliError::Other(e) => write!(f, "{}", e),
            CliError::ProjectCreation(e) => write!(f, "project creation failed: {}", e),
        }
    }
}

impl std::error::Error for CliError {}

impl From<ko_parser::ParseError> for CliError {
    fn from(e: ko_parser::ParseError) -> Self {
        CliError::Parse(e)
    }
}

/// Formatted multi-line error report (used by main for non-zero exits).
pub struct ErrorFormatter<'a> {
    err: &'a CliError,
}

impl<'a> ErrorFormatter<'a> {
    pub fn new(err: &'a CliError) -> Self {
        Self { err }
    }
}

impl fmt::Display for ErrorFormatter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.err {
            CliError::Lexer { message, location } => {
                writeln!(f, "error: lexer error: {}", message)?;
                writeln!(f, "  --> {}", location)
            }
            other => write!(f, "error: {}", other),
        }
    }
}

// ---------------------------------------------------------------------------
// Profile & source utilities
// ---------------------------------------------------------------------------

/// Resolve a profile by name. `None` → English Rust (default).
/// Accepts builtin names (case-insensitive) and `.dokdo` paths.
pub fn resolve_profile(profile_name: Option<&str>) -> LanguageProfile {
    match profile_name {
        None => LanguageProfile::english_rust(),
        Some(n) => resolve_profile_by_name(n),
    }
}

fn resolve_profile_by_name(n: &str) -> LanguageProfile {
    let lower = n.to_lowercase();
    // English Canonical Core 위에 합성되는 5가지 내장 조합 + .dokdo 로딩.
    let builtin = match lower.as_str() {
        "english" | "english-rust" | "englishrust" | "en" | "rust" | "" => {
            Some(LanguageProfile::english_rust())
        }
        "korean" | "korean-rust" | "koreanrust" | "ko" => Some(LanguageProfile::korean_rust()),
        "korean-python" | "koreanpython" | "kp" => {
            // python 인덴트 구문 + 한국어 자연어 조합.
            let mut p = LanguageProfile::english_python();
            p.natural = LanguageProfile::korean_rust().natural;
            p.name = "KoreanPython".to_string();
            Some(p)
        }
        "english-python" | "englishpython" | "ep" => Some(LanguageProfile::english_python()),
        "japanese" | "japanese-c" | "japanesec" | "ja" => Some(LanguageProfile::japanese_c()),
        // 인덴트 기반 언어 스타일 별칭 — python 레이아웃으로 파싱.
        "haskell" | "python" | "py" => Some(LanguageProfile::english_python()),
        _ => None,
    };
    if let Some(p) = builtin {
        return p;
    }
    // .dokdo / spanish-kotlin 등 나머지 프로파일 경로
    if lower == "spanish" || lower == "spanish-kotlin" || lower == "es" {
        let path = PathBuf::from("profiles").join("spanish-kotlin.dokdo");
        if path.exists() {
            if let Ok(p) = load_profile_file(&path) {
                return p;
            }
        }
        eprintln!("warning: profiles/spanish-kotlin.dokdo not found, falling back to English Rust");
        return LanguageProfile::english_rust();
    }
    // UDL Designer profiles: an explicit .dokdo path, or
    // profiles/<name>.dokdo relative to the working directory.
    let candidate = if n.ends_with(".dokdo") || n.contains('/') || n.contains('\\') {
        PathBuf::from(n)
    } else {
        PathBuf::from("profiles").join(format!("{n}.dokdo"))
    };
    match load_profile_file(&candidate) {
        Ok(p) => p,
        Err(_) => {
            eprintln!("warning: unknown profile '{n}', falling back to English Rust");
            LanguageProfile::english_rust()
        }
    }
}

/// Load a `.dokdo` UDL profile from disk.
pub fn load_profile_file(path: &Path) -> Result<LanguageProfile, CliError> {
    let source = std::fs::read_to_string(path).map_err(|e| CliError::ReadFile {
        path: path.display().to_string(),
        source: e,
    })?;
    ko_udl::LanguageProfile::from_toml_str(&source)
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
    let source_lines: Vec<&str> = source.lines().collect();
    if source_lines.is_empty() {
        return format!("{}:1:1", file_id.index());
    }

    let start = span.start as usize;
    if start >= source.len() {
        return format!("{}:?:?", file_id.index());
    }

    let mut line = 0usize;
    let mut col = 0usize;
    let mut offset = 0usize;
    for l in &source_lines {
        let line_len = l.len() + 1; // +1 for newline
        if offset + line_len > start {
            col = start - offset;
            break;
        }
        offset += line_len;
        line += 1;
    }
    format!("{}:{}:{}", file_id.index(), line + 1, col + 1)
}

pub fn format_lexer_error(source: &str, err: &ko_lexer::LexerError, file_id: FileId) -> String {
    let loc = format_location(source, file_id, err.span);
    format!("{}: lexer error: {}", loc, err.message)
}

// ---------------------------------------------------------------------------
// Lexing & parsing helpers
// ---------------------------------------------------------------------------

fn tokenize_source(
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
        ko_udl::BlockStyle::EndKeyword { .. } => {
            converted = ko_udl::grammar::LayoutProcessor::to_brace_form(
                source,
                &ko_udl::grammar::GrammarProfile::from(profile),
            );
            converted.as_str()
        }
        _ => source,
    };

    let mut symbols = SymbolTable::new();
    let (tokens, lexer_errors) = ko_lexer::tokenize(source, file_id, profile, &mut symbols);

    if !lexer_errors.is_empty() {
        for err in &lexer_errors {
            eprintln!("{}", format_lexer_error(source, err, file_id));
        }
        return Err(CliError::Lexer {
            message: format!("{} lexer error(s)", lexer_errors.len()),
            location: format_location(source, file_id, lexer_errors[0].span),
        });
    }

    Ok((tokens, vec![]))
}

// Type aliases to avoid circular import issues in the fn signature above.
type Token2 = ko_token::Token;
type LexerError2 = ko_lexer::LexerError;

fn parse_tokens_with_symbols(
    tokens: &[Token2],
    profile: &LanguageProfile,
) -> Result<(Program, SymbolTable), CliError> {
    let parser = Parser::with_config(ParserConfig {
        block: if profile.syntax.indent_based {
            ko_parser::BlockKind::Indent
        } else {
            ko_parser::BlockKind::Brace
        },
        recover: true,
    });

    let mut symbols = SymbolTable::new();
    let program = parser
        .parse_program(tokens, profile, &mut symbols)
        .map_err(CliError::from)?;
    Ok((program, symbols))
}

// ---------------------------------------------------------------------------
// Module loading (`use` declarations)
// ---------------------------------------------------------------------------

/// Parse `path` and recursively inline every `use`d module.
///
/// Modules are sibling `.ko` files: `use foo::bar` resolves `foo/bar.ko` or
/// `foo/bar/mod.ko` relative to the importing file. If no such file exists,
/// the last segment is treated as a single-item import from the parent
/// module (`use foo::bar` → `foo.ko`/`foo/mod.ko`, item `bar` only).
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
    ko_ast::lambda_check::validate_lambda_captures(&program, &loader.symbols, &extra_globals)
        .map_err(CliError::Other)?;
    Ok((program, loader.symbols))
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
    merged: std::collections::HashMap<PathBuf, (Vec<ko_ast::Item>, Vec<String>)>,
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
        let (tokens, _) = tokenize_source(&source, file_id, self.profile)?;
        let parser = Parser::with_config(ParserConfig {
            block: if self.profile.syntax.indent_based {
                ko_parser::BlockKind::Indent
            } else {
                ko_parser::BlockKind::Brace
            },
            recover: true,
        });
        let mut program = parser
            .parse_program(&tokens, self.profile, &mut self.symbols)
            .map_err(CliError::from)?;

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
        let uses: Vec<ko_ast::Use> = program
            .items
            .iter()
            .filter_map(|item| match item {
                ko_ast::Item::Use(u) => Some(u.clone()),
                _ => None,
            })
            .collect();
        program
            .items
            .retain(|item| !matches!(item, ko_ast::Item::Use(_)));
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
        let mut origins = vec![self_tag; program.items.len()];
        let own_len = program.items.len();
        // 임포트 리라이트 맵 — 이 파일의 참조 위치 SymbolId → 가져온
        // 아이템의 (리네임된) 선언 SymbolId. 멀티버전 인스턴스에서
        // 가져온 이름은 `inst::item`으로 리네임돼 있으므로 임포터의
        // 평문 참조를 그 심볼로 돌려야 한다. 평문 이름 항등 매핑도
        // 넣어둔다 — 바인더와 겹치지 않는 한 무해하다.
        let mut import_map: std::collections::HashMap<ko_symbol::SymbolId, ko_symbol::SymbolId> =
            std::collections::HashMap::new();

        for u in uses {
            let (module_path, item_filter) = self.resolve_use(path, &u)?;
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
                if expose && in_program {
                    if let (Some(sym), Some(eff_name)) = (name_sym, eff.clone()) {
                        if own_effective.contains(&eff_name) {
                            return Err(CliError::Other(format!(
                                "ambiguous symbol '{}' — defined in this file \
                                 and provided by {}",
                                eff_name,
                                origin.trim_start_matches("inst:")
                            )));
                        }
                        let plain = self.symbols.intern(&eff_name);
                        match import_map.get(&plain) {
                            Some(&prev) if prev != sym => {
                                return Err(CliError::Other(format!(
                                    "ambiguous symbol '{}' — provided by multiple \
                                     package instances",
                                    eff_name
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
        u: &ko_ast::Use,
    ) -> Result<(PathBuf, Option<String>), CliError> {
        if u.alias.is_some() {
            return Err(CliError::Other(
                "`use ... as alias` is not supported yet — import without an alias".to_string(),
            ));
        }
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
        for cand in [full.with_extension("ko"), full.join("mod.ko")] {
            if cand.is_file() {
                return Ok((cand, None));
            }
        }

        // 2) Parent path as module + last segment as single item.
        if segs.len() >= 2 {
            let module_segs = &segs[..segs.len() - 1];
            let module_path = joined(module_segs);
            for cand in [module_path.with_extension("ko"), module_path.join("mod.ko")] {
                if cand.is_file() {
                    return Ok((cand, Some(segs.last().expect("non-empty").clone())));
                }
            }
        }

        // 3) 벤더 패키지 — `<project>/vendor/` 아래에서 해결한다.
        // `ko add`가 KO_REGISTRY에서 설치한 패키지가 여기 놓인다.
        if let Some(vendor) = self.vendor_root(from) {
            // dep 바인딩 맵(vendor/.ko-deps) — 다중 버전 설치의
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
            // 버전 경로 우선 — dep 이름의 매니페스트 철자(ko-math)와
            // `use` 식별자(ko_math) 두 형태를 시도한다.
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
            // 패키지 디렉터리는 매니페스트 이름 그대로(`ko-math`)지만 `use`
            // 경로는 식별자만 허용하므로 `ko_math` → `ko-math` 폴백을 둔다.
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
                    "module '{}' not found (looked for {}.ko, {}/mod.ko relative to {}, vendor/)",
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
                    pkg.join("lib.ko"),
                    pkg.join("mod.ko"),
                    pkg.join("src/lib.ko"),
                    pkg.join("src/mod.ko"),
                    pkg.join(format!("{}.ko", segs[0])),
                    // `ko new` 바이너리 프로젝트(src/main.ko)도 publish/install 후
                    // 그대로 import 가능하도록 최종 폴백으로 둔다.
                    pkg.join("main.ko"),
                    pkg.join("src/main.ko"),
                ] {
                    if cand.is_file() {
                        return Ok((cand, None));
                    }
                }
            } else {
                // `use foo::bar[::baz]` — 패키지 내부 모듈/아이템.
                let rest = &segs[1..];
                let module_path = pkg.join(rest.join("/"));
                for cand in [module_path.with_extension("ko"), module_path.join("mod.ko")] {
                    if cand.is_file() {
                        return Ok((cand, None));
                    }
                }
                if rest.len() >= 2 {
                    let parent = pkg.join(rest[..rest.len() - 1].join("/"));
                    for cand in [parent.with_extension("ko"), parent.join("mod.ko")] {
                        if cand.is_file() {
                            return Ok((cand, Some(rest.last().expect("non-empty").clone())));
                        }
                    }
                }
                // `use foo::bar` — foo의 진입점에서 bar만 가져오는 형태.
                for entry in [
                    pkg.join("lib.ko"),
                    pkg.join("mod.ko"),
                    pkg.join("src/lib.ko"),
                    pkg.join("src/mod.ko"),
                    pkg.join("main.ko"),
                    pkg.join("src/main.ko"),
                ] {
                    if entry.is_file() {
                        return Ok((entry, Some(rest[0].clone())));
                    }
                }
            }
        }

        Err(CliError::Other(format!(
            "module '{}' not found (looked for {}.ko, {}/mod.ko relative to {}, vendor/)",
            segs.join("::"),
            segs.join("/"),
            segs.join("/"),
            base.display()
        )))
    }

    /// `from` 파일이 속한 프로젝트의 `vendor/` 디렉터리.
    /// `ko.dokdo`(또는 레거시 `ko.dokgo`)를 가진 조상을 위로 탐색한다.
    fn vendor_root(&self, from: &Path) -> Option<PathBuf> {
        let mut dir = from.parent()?.to_path_buf();
        loop {
            if dir.join("ko.dokdo").is_file() || dir.join("ko.dokgo").is_file() {
                let vendor = dir.join("vendor");
                // vendor/가 없는 매니페스트( vendor 패키지 자체의 ko.dokdo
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
    fn item_key(&self, item: &ko_ast::Item) -> Option<String> {
        if let ko_ast::Item::Impl(i) = item {
            let ty = self.symbols.resolve(i.type_name);
            let tr = i.trait_name.map(|t| self.symbols.resolve(t).to_string());
            return Some(format!("impl:{}:{}", tr.unwrap_or_default(), ty));
        }
        self.item_name(item)
    }

    fn item_name(&self, item: &ko_ast::Item) -> Option<String> {
        let id = match item {
            ko_ast::Item::Function(f) => f.name,
            ko_ast::Item::Struct(s) => s.name,
            ko_ast::Item::Enum(e) => e.name,
            ko_ast::Item::Trait(t) => t.name,
            ko_ast::Item::TypeAlias(a) => a.name,
            ko_ast::Item::Const(c) => c.name,
            ko_ast::Item::Static(s) => s.name,
            ko_ast::Item::Impl(_) | ko_ast::Item::Use(_) => return None,
        };
        Some(self.symbols.resolve(id).to_string())
    }
}

/// Parse tokens without needing the symbol table — kept for CLI tooling
/// experiments (ast/udl dumps); not on the hot path.
#[allow(dead_code)]
fn parse_tokens(tokens: &[Token2], profile: &LanguageProfile) -> Result<Program, CliError> {
    parse_tokens_with_symbols(tokens, profile).map(|(p, _)| p)
}

use ko_parser::{Parser, ParserConfig};

/// Locate the LLVM toolchain (llc/lli) — native backend builds.
pub fn find_llvm_bin() -> Option<PathBuf> {
    const CANDIDATES: [&str; 4] = [
        r"C:\LLVM22\bin",
        r"C:\LLVM\bin",
        r"C:\Program Files\LLVM\bin",
        r"C:\Program Files (x86)\LLVM\bin",
    ];
    for c in CANDIDATES {
        let p = PathBuf::from(c);
        if p.join("llc.exe").exists() {
            return Some(p);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Interpreter pipeline
// ---------------------------------------------------------------------------

/// 엔트리 포인트 존재 검사 — 실행 없이 main/test_* 유무만 확인한다.
/// `ko build`처럼 프로그램을 실행하지 않는 경로가 공유한다.
fn check_entry_point(program: &Program, symbols: &SymbolTable) -> Result<(), CliError> {
    if program.items.is_empty() {
        return Ok(());
    }

    // Entry point check.
    let has_main = program.items.iter().any(|item| {
        if let ko_ast::Item::Function(f) = item {
            let name = symbols.resolve(f.name);
            name == "main" || name == "메인" || name == "メイン"
        } else {
            false
        }
    });

    if !has_main {
        // main이 없어도 파일이 테스트 모음이면 올바른 안내를 준다 —
        // "no functions found"는 혼란스럽다(test_demo.ko 사례).
        let has_tests = program.items.iter().any(|item| {
            matches!(item, ko_ast::Item::Function(f)
                if symbols.resolve(f.name).starts_with("test_"))
        });
        return Err(CliError::Interpreter(
            if has_tests {
                "no main function found — this file only contains test functions; \
             run them with `ko test <file>`"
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
    profile: &ko_udl::LanguageProfile,
) -> Result<(), CliError> {
    check_entry_point(program, &symbols)?;

    #[cfg(feature = "interpreter")]
    {
        // 런타임 오류는 경고가 아니라 실패다 — exit 0으로 위장하면
        // `ko run`의 반환 코드를 신뢰할 수 없게 된다(버그 D4 재발 방지).
        // 인터프리터 오류는 그대로 상위로 전파해 non-zero exit을 보장한다.
        try_run_with_interpreter(program, symbols, profile).map_err(CliError::Interpreter)?;
    }

    #[cfg(not(feature = "interpreter"))]
    let _ = symbols;

    Ok(())
}

#[cfg(feature = "interpreter")]
fn try_run_with_interpreter(
    program: &Program,
    symbols: ko_symbol::SymbolTable,
    profile: &ko_udl::LanguageProfile,
) -> Result<(), String> {
    let mut interp = build_interpreter(symbols, profile);
    interp
        .run(program)
        .map(|_| ())
        .map_err(|e| format!("runtime error: {}", e))
}

/// Build an interpreter with builtins registered and localized aliases
/// (출력 → print, 表示 → println, ...) from the profile's function table.
#[cfg(feature = "interpreter")]
fn build_interpreter(
    symbols: ko_symbol::SymbolTable,
    profile: &ko_udl::LanguageProfile,
) -> ko_interpreter::Interpreter {
    let mut interp = ko_interpreter::Interpreter::with_symbols(symbols);
    for (localized_name, builtin) in &profile.natural.functions {
        let canonical = builtin_runtime_name(*builtin);
        interp.add_builtin_alias(localized_name, canonical);
    }
    interp.set_auto_declare(profile.syntax.indent_based);
    interp
}

/// Run a KO Lang file immediately via the LLVM JIT (lli).
pub fn run_file_llvm(path: &Path, profile_name: Option<&str>) -> Result<(), CliError> {
    run_file_llvm_with(
        path,
        profile_name,
        ko_llvm::OptLevel::O0,
        ko_llvm::TargetTriple::Host,
    )
}

/// Run a KO Lang file via lli with explicit optimization and target.
pub fn run_file_llvm_with(
    path: &Path,
    profile_name: Option<&str>,
    opt: ko_llvm::OptLevel,
    triple: ko_llvm::TargetTriple,
) -> Result<(), CliError> {
    if matches!(triple, ko_llvm::TargetTriple::Wasm32) {
        return Err(CliError::Other(
            "wasm32 target cannot be run through lli; use `ko build --backend wasm`".to_string(),
        ));
    }
    let ir = emit_llvm_for_file(path, profile_name, triple)?;

    let temp_dir = std::env::temp_dir().join("ko-build");
    fs::create_dir_all(&temp_dir).map_err(|e| CliError::WriteFile {
        path: temp_dir.display().to_string(),
        source: e,
    })?;
    let ll_path = temp_dir.join(format!(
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
        CliError::Other("LLVM toolchain not found (expected C:\\LLVM22\\bin)".to_string())
    })?;
    let status = std::process::Command::new(bin.join("lli.exe"))
        .arg(opt.flag())
        .arg(&ll_path)
        .status()
        .map_err(|e| CliError::Other(format!("failed to run lli: {}", e)))?;
    if !status.success() {
        return Err(CliError::Other(format!(
            "program exited with code {}",
            status.code().unwrap_or(-1)
        )));
    }
    Ok(())
}

/// Parse a KO Lang file and emit LLVM IR text for the given target triple.
fn emit_llvm_for_file(
    path: &Path,
    profile_name: Option<&str>,
    triple: ko_llvm::TargetTriple,
) -> Result<String, CliError> {
    let profile = resolve_profile(profile_name);
    let (program, symbols) = load_program(path, &profile)?;

    let mut pipeline = pipeline::Pipeline::with_symbols(symbols.clone());
    let hir = pipeline.lower_ast(&program);
    // desugar가 Option/Result 등 새 심볼을 intern할 수 있으므로 파이프라인의
    // (갱신된) 테이블을 넘긴다 — 원본 `symbols`는 id 범위가 좁아 패닉한다.
    ko_llvm::emit_program_for_types_with_aliases(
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

pub fn run_optimization_level(release: bool) -> ko_llvm::OptLevel {
    if release {
        ko_llvm::OptLevel::O2
    } else {
        ko_llvm::OptLevel::O0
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
        "llvm" | "native" => "llvm",
        other => {
            return Err(CliError::Other(format!(
                "unknown backend: {other} (expected tree, bytecode, or llvm)"
            )))
        }
    };
    if release {
        return run_file_llvm_with(
            path,
            profile_name,
            run_optimization_level(true),
            ko_llvm::TargetTriple::Host,
        );
    }
    if backend == "llvm" || backend == "native" {
        return run_file_llvm(path, profile_name);
    }
    if backend == "bytecode" {
        return run_file_bytecode(path, profile_name);
    }
    let profile = resolve_profile(profile_name);
    let (program, symbols) = load_program(path, &profile)?;
    interpret_program(&program, symbols, &profile)?;
    println!(
        "Program ran successfully ({} item(s) executed).",
        program.items.len()
    );
    Ok(())
}

/// Run a KO Lang file on the bytecode VM (ko-vm) — ko-bytecode로 컴파일한
/// 뒤 ko-vm 스택 머신에서 실행한다(KO_LANG_REVIEW_2026-09-02.md B-1).
/// 프레임이 힙에 쌓이므로 깊은 재귀에서도 네이티브 스택 크래시가 없다.
pub fn run_file_bytecode(path: &Path, profile_name: Option<&str>) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name);
    let (program, symbols) = load_program(path, &profile)?;
    // interpret_program과 동일한 진입점 검사 — main 없는 파일을 VM이
    // 조용히 "성공"시키면 interp/LLVM의 명시 오류와 발산한다
    // (test_demo.ko처럼 test_*만 있는 파일 포함).
    let has_main = program.items.iter().any(|item| {
        if let ko_ast::Item::Function(f) = item {
            let name = symbols.resolve(f.name);
            name == "main" || name == "메인" || name == "メイン"
        } else {
            false
        }
    });
    if !has_main {
        let has_tests = program.items.iter().any(|item| {
            matches!(item, ko_ast::Item::Function(f)
                if symbols.resolve(f.name).starts_with("test_"))
        });
        return Err(CliError::Interpreter(
            if has_tests {
                "no main function found — this file only contains test functions; \
             run them with `ko test <file>`"
            } else {
                "no main function found — define `fn main()` to run this file"
            }
            .to_string(),
        ));
    }
    // UDL 현지화 빌트인 별칭(출력→print 등) — 인터프리터의
    // add_builtin_alias와 동일하게 VM 경로에도 주입해야 `출력()`이
    // "undefined variable"이 아니라 빌트인으로 해석된다.
    let aliases = builtin_alias_map(&profile);
    let module = ko_bytecode::compile_program_with_aliases(&program, &symbols, aliases)
        .map_err(|e| CliError::Interpreter(format!("bytecode compile error: {e}")))?;
    let mut vm = ko_vm::Vm::new(&module);
    let res = vm.run();
    // 오류로 종료돼도 실행 중 출력은 보존한다.
    print!("{}", vm.take_output());
    res.map_err(|e| CliError::Interpreter(format!("runtime error: {e}")))?;
    println!(
        "Program ran successfully ({} item(s) executed).",
        program.items.len()
    );
    Ok(())
}

/// UDL 프로파일의 현지화 빌트인 이름 → canonical 이름 맵.
/// 세 백엔드(interp `add_builtin_alias`, VM `compile_program_with_aliases`,
/// LLVM emitter `set_builtin_aliases`)가 공유하는 동일 규약.
fn builtin_alias_map(
    profile: &ko_udl::LanguageProfile,
) -> std::collections::HashMap<String, String> {
    profile
        .natural
        .functions
        .iter()
        .map(|(localized, bid)| (localized.clone(), builtin_runtime_name(*bid).to_string()))
        .collect()
}

fn builtin_runtime_name(builtin: ko_udl::BuiltinId) -> &'static str {
    match builtin {
        ko_udl::BuiltinId::ToInt => "int",
        ko_udl::BuiltinId::ToFloat => "float",
        ko_udl::BuiltinId::ToString => "str",
        ko_udl::BuiltinId::ToBool => "bool",
        other => ko_udl::profile_file::builtin_to_canonical(other),
    }
}

fn builtin_type_signature(builtin: ko_udl::BuiltinId) -> (Option<usize>, ko_type::TypeId) {
    use ko_type::TypeId as T;
    use ko_udl::BuiltinId as B;
    match builtin {
        B::Print | B::Println => (Some(1), T::UNIT),
        B::Input => (Some(0), T::STRING),
        B::Len => (Some(1), T::INT64),
        B::Range => (None, T::ERROR),
        B::ToInt | B::Abs => (Some(1), T::INT64),
        B::Min | B::Max | B::Pow => (Some(2), T::INT64),
        B::ToFloat | B::Sqrt => (Some(1), T::FLOAT64),
        B::ToString => (Some(1), T::STRING),
        B::Join => (Some(2), T::STRING),
        B::ToBool => (Some(1), T::BOOL),
        B::Append | B::Contains | B::Split => (Some(2), T::ERROR),
        B::Pop | B::Sort | B::Reverse => (Some(1), T::ERROR),
        B::Map | B::Filter => (Some(2), T::ERROR),
        B::Reduce => (Some(3), T::ERROR),
    }
}

pub fn check_file(path: &Path, profile_name: Option<&str>) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name);
    let (program, symbols) = load_program(path, &profile)?;

    // Type check over the canonical AST (shares the parser's symbol table).
    let mut checker = ko_typecheck::TypeChecker::with_symbols(symbols.clone());
    checker.register_std_builtins();
    // Localized builtin aliases (출력/表示/... → print) and type aliases
    // (정수 → Int64, 整数 → Int64, ...) from the UDL profile.
    for (localized, builtin_id) in &profile.natural.functions {
        let name = builtin_runtime_name(*builtin_id);
        let (arity, ret) = builtin_type_signature(*builtin_id);
        let ret = if ret == ko_type::TypeId::ERROR {
            checker.types.error()
        } else {
            ret
        };
        checker.add_builtin(localized, arity, ret);
        checker.add_builtin(name, arity, ret);
    }
    for (localized, ct) in &profile.natural.types {
        let tid = match ct {
            ko_udl::CanonicalType::Unit => ko_type::TypeId::UNIT,
            ko_udl::CanonicalType::Int8 => ko_type::TypeId::INT8,
            ko_udl::CanonicalType::Int16 => ko_type::TypeId::INT16,
            ko_udl::CanonicalType::Int32 => ko_type::TypeId::INT32,
            ko_udl::CanonicalType::Int64 => ko_type::TypeId::INT64,
            ko_udl::CanonicalType::UInt8 => ko_type::TypeId::UINT8,
            ko_udl::CanonicalType::UInt16 => ko_type::TypeId::UINT16,
            ko_udl::CanonicalType::UInt32 => ko_type::TypeId::UINT32,
            ko_udl::CanonicalType::UInt64 => ko_type::TypeId::UINT64,
            ko_udl::CanonicalType::Float32 => ko_type::TypeId::FLOAT32,
            ko_udl::CanonicalType::Float64 => ko_type::TypeId::FLOAT64,
            ko_udl::CanonicalType::Char => ko_type::TypeId::CHAR,
            ko_udl::CanonicalType::String | ko_udl::CanonicalType::Bytes => ko_type::TypeId::STRING,
            _ => continue,
        };
        checker.add_type_alias(localized, tid);
    }
    checker.auto_declare = profile.syntax.indent_based;
    checker.check_program(&program);
    let errors = checker.take_errors();

    // 이름 해석 통합(P3-1): ko-semantic Resolver는 typecheck가
    // 안 잡는 중복 정의/미정의 타입을 보고한다. UDL 지역화 빌트인/
    // 타입 이름은 externals로 등록해 오탐을 막는다.

    let mut resolver = ko_semantic::Resolver::new();
    for (localized, _) in &profile.natural.functions {
        resolver.externals.insert(localized.clone());
    }
    for (localized, _) in &profile.natural.types {
        resolver.externals.insert(localized.clone());
    }
    // Option/Result constructors — built-in enum variants that
    // resolve as function calls.
    resolver.externals.insert("Some".to_string());
    resolver.externals.insert("None".to_string());
    resolver.externals.insert("Ok".to_string());
    resolver.externals.insert("Err".to_string());
    resolver.auto_declare = profile.syntax.indent_based; // indent 프로파일(Python 식) 나키드 대입 허용(스코프 규칙 상충 해소).
    let semantic_errors = resolver.resolve(&program, &symbols);
    if !semantic_errors.is_empty() {
        for e in &semantic_errors {
            eprintln!("{}: semantic error: {}", path.display(), e);
        }
        return Err(CliError::Other("semantic analysis failed".to_string()));
    }

    // import 경고화(C8): 단일 파일 모드에서 `use`는 기록만 되고 모듈 해석이
    // 없다 — 조용히 무시되면 임포트가 동작한다고 오해할 수 있으므로 명시적
    // 경고를 낸다(타입 오류와 달리 실패로 이어지지 않는다).
    for item in &program.items {
        if let ko_ast::Item::Use(u) = item {
            let use_path = u
                .path
                .segments
                .iter()
                .map(|s| symbols.resolve(s.name).to_string())
                .collect::<Vec<_>>()
                .join("::");
            eprintln!(
                "{}: warning: `use {}` is recorded but not resolved (single-file mode; module system pending)",
                path.display(),
                use_path
            );
        }
    }

    if !errors.is_empty() {
        for err in &errors {
            eprintln!("{}: type error: {}", path.display(), err);
        }
        return Err(CliError::Other("type check failed".to_string()));
    }

    println!(
        "{}: OK (no errors, {} item(s) parsed, types check)",
        path.display(),
        program.items.len()
    );
    Ok(())
}

pub fn ast_file(path: &Path, profile_name: Option<&str>, normalize: bool) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name);
    let (program, symbols) = load_program(path, &profile)?;

    // --normalize: 사용자 식별자를 첫 등장 순서대로 u1, u2, ...로 치환해
    // 다른 UDL로 쓴 동일 알고리즘의 AST 덤프가 일치하도록 한다(Phase 3).
    let mut renamer = IdentRenamer {
        map: std::collections::HashMap::new(),
        next: 0,
        profile: &profile,
    };
    for item in &program.items {
        dump_item(item, &symbols, normalize, &mut renamer, 0);
    }
    Ok(())
}

/// 사용자 식별자를 첫 등장 순서대로 u1, u2, ...로 치환하는 정규화 맵.
struct IdentRenamer<'a> {
    map: std::collections::HashMap<ko_symbol::SymbolId, String>,
    next: u32,
    profile: &'a LanguageProfile,
}

impl<'a> IdentRenamer<'a> {
    fn rename(&mut self, id: ko_symbol::SymbolId, symbols: &SymbolTable) -> String {
        if id == ko_symbol::SymbolId::INVALID {
            return "_".to_string();
        }
        if let Some(n) = self.map.get(&id) {
            return n.clone();
        }
        let raw = symbols.resolve(id).to_string();
        // 현지화 빌트인(출력→print, 表示→println 등)은 normalize 시
        // canonical 영어 이름으로 치환한다 — 다른 UDL로 쓴 동일 알고리즘의
        // 덤프가 일치해야 하기 때문(Phase 3 동형성 기준).
        let canonical = self.canonical_builtin_name(&raw);
        if let Some(c) = canonical {
            self.map.insert(id, c.clone());
            return c;
        }
        self.next += 1;
        let name = format!("u{}", self.next);
        self.map.insert(id, name.clone());
        name
    }

    /// 현지화 이름을 canonical 영어 빌트인 이름으로 변환한다.
    /// 이미 canonical이면 그대로 반환, 빌트인이 아니면 None.
    fn canonical_builtin_name(&self, raw: &str) -> Option<String> {
        // 빌트인 함수: profile.natural.functions는 현지화이름→BuiltinId.
        if let Some(bid) = self.profile.natural.functions.get(raw) {
            return Some(
                match bid {
                    ko_udl::BuiltinId::Print => "print",
                    ko_udl::BuiltinId::Println => "println",
                    ko_udl::BuiltinId::Input => "input",
                    ko_udl::BuiltinId::Len => "len",
                    ko_udl::BuiltinId::Range => "range",
                    ko_udl::BuiltinId::ToInt => "int",
                    ko_udl::BuiltinId::ToFloat => "float",
                    ko_udl::BuiltinId::ToString => "str",
                    ko_udl::BuiltinId::ToBool => "bool",
                    ko_udl::BuiltinId::Abs => "abs",
                    ko_udl::BuiltinId::Min => "min",
                    ko_udl::BuiltinId::Max => "max",
                    ko_udl::BuiltinId::Sqrt => "sqrt",
                    ko_udl::BuiltinId::Pow => "pow",
                    ko_udl::BuiltinId::Append => "append",
                    ko_udl::BuiltinId::Pop => "pop",
                    ko_udl::BuiltinId::Contains => "contains",
                    ko_udl::BuiltinId::Split => "split",
                    ko_udl::BuiltinId::Join => "join",
                    ko_udl::BuiltinId::Sort => "sort",
                    ko_udl::BuiltinId::Reverse => "reverse",
                    ko_udl::BuiltinId::Map => "map",
                    ko_udl::BuiltinId::Filter => "filter",
                    ko_udl::BuiltinId::Reduce => "reduce",
                }
                .to_string(),
            );
        }
        // 영어 canonical 이름 그대로인 경우도 처리.
        let is_canonical = matches!(
            raw,
            "print"
                | "println"
                | "input"
                | "len"
                | "range"
                | "int"
                | "float"
                | "str"
                | "bool"
                | "abs"
                | "min"
                | "max"
                | "sqrt"
                | "pow"
                | "push"
                | "pop"
                | "get"
                | "contains"
                | "assert"
                | "split"
                | "join"
                | "sort"
                | "reverse"
                | "append"
                | "map"
                | "filter"
                | "reduce"
        );
        if is_canonical {
            return Some(raw.to_string());
        }
        None
    }
}

fn dump_item(
    item: &ko_ast::Item,
    symbols: &SymbolTable,
    normalize: bool,
    renamer: &mut IdentRenamer,
    depth: usize,
) {
    let pad = "  ".repeat(depth);
    let name_of = |id: ko_symbol::SymbolId, renamer: &mut IdentRenamer| -> String {
        if normalize {
            renamer.rename(id, symbols)
        } else {
            symbols.resolve(id).to_string()
        }
    };
    match item {
        ko_ast::Item::Function(f) => {
            let name = name_of(f.name, renamer);
            println!("{}fn {}", pad, name);
            for p in &f.params {
                let pname = name_of(p.name, renamer);
                println!("{}  param: {}", pad, pname);
            }
            dump_block(&f.body, symbols, normalize, renamer, depth + 1);
        }
        ko_ast::Item::Struct(s) => {
            let name = name_of(s.name, renamer);
            println!("{}struct {}", pad, name);
        }
        ko_ast::Item::Enum(e) => {
            let name = name_of(e.name, renamer);
            println!("{}enum {}", pad, name);
        }
        ko_ast::Item::Use(u) => {
            let path: Vec<String> = u
                .path
                .segments
                .iter()
                .map(|s| symbols.resolve(s.name).to_string())
                .collect();
            println!("{}use {}", pad, path.join("::"));
        }
        other => println!("{}{:?}", pad, std::mem::discriminant(other)),
    }
}

fn dump_block(
    block: &Block,
    symbols: &SymbolTable,
    normalize: bool,
    renamer: &mut IdentRenamer,
    depth: usize,
) {
    let pad = "  ".repeat(depth);
    for stmt in &block.stmts {
        match stmt {
            ko_ast::Stmt::Let(ls) => {
                let name = if normalize {
                    renamer.rename(ls.name, symbols)
                } else {
                    symbols.resolve(ls.name).to_string()
                };
                println!("{}let {}", pad, name);
                dump_expr(&ls.value, symbols, normalize, renamer, depth);
            }
            ko_ast::Stmt::Expr(e) => dump_expr(e, symbols, normalize, renamer, depth),
            ko_ast::Stmt::Return(Some(e)) => {
                println!("{}return", pad);
                dump_expr(e, symbols, normalize, renamer, depth);
            }
            ko_ast::Stmt::Return(None) => println!("{}return", pad),
            ko_ast::Stmt::Break => println!("{}break", pad),
            ko_ast::Stmt::Continue => println!("{}continue", pad),
            ko_ast::Stmt::If(s) => {
                println!("{}if", pad);
                dump_expr(&s.condition, symbols, normalize, renamer, depth);
                dump_block(&s.then_branch, symbols, normalize, renamer, depth + 1);
            }
            ko_ast::Stmt::While(s) => {
                println!("{}while", pad);
                dump_expr(&s.condition, symbols, normalize, renamer, depth);
                dump_block(&s.body, symbols, normalize, renamer, depth + 1);
            }
            ko_ast::Stmt::For(s) => {
                let name = if normalize {
                    renamer.rename(s.variable, symbols)
                } else {
                    symbols.resolve(s.variable).to_string()
                };
                println!("{}for {}", pad, name);
                dump_expr(&s.iterable, symbols, normalize, renamer, depth);
                dump_block(&s.body, symbols, normalize, renamer, depth + 1);
            }
            _ => {}
        }
    }
}

fn dump_expr(
    expr: &Expr,
    symbols: &SymbolTable,
    normalize: bool,
    renamer: &mut IdentRenamer,
    depth: usize,
) {
    let pad = "  ".repeat(depth + 1);
    match expr {
        Expr::Literal(l) => match &l.value {
            LitKind::Int(i) => println!("{}int {}", pad, i),
            LitKind::Float(f) => println!("{}float {}", pad, f),
            LitKind::Str(s) => println!("{}str \"{}\"", pad, s),
            LitKind::Char(c) => println!("{}char '{}'", pad, c),
            LitKind::Bool(b) => println!("{}bool {}", pad, b),
            LitKind::Unit => println!("{}unit", pad),
        },
        Expr::Path(p) => {
            for seg in &p.segments {
                let name = if normalize {
                    renamer.rename(seg.name, symbols)
                } else {
                    symbols.resolve(seg.name).to_string()
                };
                println!("{}var {}", pad, name);
            }
        }
        Expr::Binary { left, op, right } => {
            println!("{}binop {:?}", pad, op);
            dump_expr(left, symbols, normalize, renamer, depth + 1);
            dump_expr(right, symbols, normalize, renamer, depth + 1);
        }
        Expr::Unary { op, operand } => {
            println!("{}unop {:?}", pad, op);
            dump_expr(operand, symbols, normalize, renamer, depth + 1);
        }
        Expr::Call { func, args } => {
            println!("{}call", pad);
            dump_expr(func, symbols, normalize, renamer, depth + 1);
            for a in args {
                dump_expr(a, symbols, normalize, renamer, depth + 1);
            }
        }
        Expr::If(i) => {
            println!("{}if", pad);
            dump_expr(&i.condition, symbols, normalize, renamer, depth + 1);
            dump_block(&i.then_branch, symbols, normalize, renamer, depth + 1);
        }
        Expr::While(w) => {
            println!("{}while", pad);
            dump_expr(&w.condition, symbols, normalize, renamer, depth + 1);
            dump_block(&w.body, symbols, normalize, renamer, depth + 1);
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// fmt / lint
// ---------------------------------------------------------------------------

pub fn fmt_file(
    path: PathBuf,
    check: bool,
    write: bool,
    profile_name: Option<&str>,
) -> Result<bool, CliError> {
    if path.is_dir() {
        let files = collect_files(&path, "ko");
        let mut changed = false;
        for file in files {
            if fmt_file(file, check, write, profile_name)? {
                changed = true;
            }
        }
        return Ok(changed);
    }

    let profile = resolve_profile(profile_name);
    let (file_id, _, source) = read_source(&path)?;
    let (tokens, _) = tokenize_source(&source, file_id, &profile)?;
    let (program, symbols) = parse_tokens_with_symbols(&tokens, &profile)?;

    let fmt = ko_fmt::Formatter::from_profile(&profile, &symbols);
    let formatted = fmt.format(&program);

    if check {
        if formatted != source {
            println!("{}: not formatted", path.display());
            return Ok(true);
        }
        println!("{}: formatted correctly", path.display());
        return Ok(false);
    }

    if write {
        fs::write(&path, &formatted).map_err(|e| CliError::WriteFile {
            path: path.display().to_string(),
            source: e,
        })?;
        println!("{}: formatted", path.display());
        return Ok(true);
    }

    print!("{}", formatted);
    Ok(false)
}

pub fn lint_file(path: &Path, profile_name: Option<&str>) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name);
    // Root file's source is kept for diagnostic locations; imported module
    // items report spans against this file (approximation — modules have
    // their own sources).
    let (file_id, _, source) = read_source(path)?;
    let (program, symbols) = load_program(path, &profile)?;

    let mut diagnostics = ko_lint::Linter::new().run(&program, &symbols);

    // 소유권 분석(ko-borrow) — MIR로 하강해 use-after-move 검사.
    {
        let mut pl = pipeline::Pipeline::with_symbols(symbols.clone());
        let hir = pl.lower_ast(&program);
        let mir = pl
            .lower_hir(&hir)
            .map_err(|error| CliError::Other(error.to_string()))?;
        let mut borrow_diags: Vec<(String, ko_span::Span)> = Vec::new();
        for f in &mir.functions {
            let analysis = ko_borrow::moves::analyze(f, Some(&symbols));
            for err in &analysis.errors {
                match err {
                    ko_borrow::BorrowError::UseAfterMove { name, span } => {
                        borrow_diags.push((format!("use of moved value: `{name}`"), *span));
                    }
                    ko_borrow::BorrowError::MoveOutWhileBorrowed { name, span } => {
                        borrow_diags
                            .push((format!("cannot move `{name}` while it is borrowed"), *span));
                    }
                    ko_borrow::BorrowError::MutableAlias { name, span } => {
                        borrow_diags
                            .push((format!("mutable alias of `{name}` is not allowed"), *span));
                    }
                    _ => {}
                }
            }
        }
        diagnostics.extend(ko_lint::Linter::from_diagnostics(
            ko_lint::PassThroughRule::BorrowAfterMove,
            borrow_diags,
        ));
    }

    let mut errors = 0usize;
    for d in &diagnostics {
        let loc = format_location(&source, file_id, d.span);
        let sev = match d.severity {
            ko_lint::Severity::Error => "error",
            ko_lint::Severity::Warning => "warning",
        };
        eprintln!("{}: {} [{}]: {}", loc, sev, d.id, d.message);
        if d.severity == ko_lint::Severity::Error {
            errors += 1;
        }
    }

    if diagnostics.is_empty() {
        println!("{}: no issues found", path.display());
    } else {
        println!(
            "{}: {} issue(s) ({} error(s))",
            path.display(),
            diagnostics.len(),
            errors
        );
    }

    if errors > 0 {
        return Err(CliError::Other(format!(
            "{}: {} lint error(s)",
            path.display(),
            errors
        )));
    }
    Ok(())
}

pub fn lint_directory(path: &Path, profile_name: Option<&str>) -> Result<(), CliError> {
    let files = collect_files(path, "ko");
    if files.is_empty() {
        println!("No .ko files found in {}", path.display());
        return Ok(());
    }

    println!("Linting {} file(s)...\n", files.len());
    let mut total_errors = 0;

    for file in &files {
        if let Err(e) = lint_file(file, profile_name) {
            eprintln!("error in {}: {}", file.display(), e);
            total_errors += 1;
        }
    }

    println!("\nLinting complete. {} file(s) checked.", files.len());
    if total_errors > 0 {
        eprintln!("{} file(s) had errors.", total_errors);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// test
// ---------------------------------------------------------------------------

pub fn test_file(
    path: &Path,
    verbose: bool,
    profile_name: Option<&str>,
    filter: Option<&str>,
) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name);
    let (program, symbols) = load_program(path, &profile)?;

    let test_names: Vec<String> = program
        .items
        .iter()
        .filter_map(|item| match item {
            ko_ast::Item::Function(f) => {
                let name = symbols.resolve(f.name).to_string();
                let is_test = name.starts_with("test") && filter.map_or(true, |f| name.contains(f));
                is_test.then_some(name)
            }
            _ => None,
        })
        .collect();

    if test_names.is_empty() {
        println!(
            "{}: no tests found (name functions `test_*` to include them)",
            path.display()
        );
        return Ok(());
    }
    if verbose {
        eprintln!(
            "  profile: {}, items: {}, tests: {}",
            profile_name.unwrap_or("default"),
            program.items.len(),
            test_names.len()
        );
    }
    println!(
        "running {} test(s) in {} ...",
        test_names.len(),
        path.display()
    );

    let mut passed = 0usize;
    let mut failed = 0usize;

    #[cfg(feature = "interpreter")]
    {
        let mut interp = build_interpreter(symbols, &profile);
        let mut env = interp.create_environment();
        if let Err(e) = interp.exec_program(&program, &mut env) {
            return Err(CliError::Interpreter(format!(
                "failed to set up {}: {}",
                path.display(),
                e
            )));
        }

        for name in &test_names {
            let t0 = std::time::Instant::now();
            match interp.call_entry(name, &mut env) {
                Ok(_) => {
                    if verbose {
                        println!("  test {} ... ok ({:.2?})", name, t0.elapsed());
                    } else {
                        println!("  test {} ... ok", name);
                    }
                    passed += 1;
                }
                Err(e) => {
                    if verbose {
                        println!("  test {} ... FAILED ({:.2?})", name, t0.elapsed());
                    } else {
                        println!("  test {} ... FAILED", name);
                    }
                    println!("    {}", e);
                    failed += 1;
                }
            }
        }
    }

    #[cfg(not(feature = "interpreter"))]
    {
        let _ = (verbose, filter);
        println!("  (interpreter feature disabled — cannot run tests)");
        return Ok(());
    }

    println!(
        "test result: {} passed, {} failed, 0 ignored\n",
        passed, failed
    );

    if failed > 0 {
        return Err(CliError::Other(format!(
            "{} test(s) failed in {}",
            failed,
            path.display()
        )));
    }
    Ok(())
}

pub fn test_directory(
    path: &Path,
    verbose: bool,
    profile_name: Option<&str>,
    filter: Option<&str>,
) -> Result<(), CliError> {
    let files = collect_files(path, "ko");
    if files.is_empty() {
        println!("No .ko files found in {}", path.display());
        return Ok(());
    }

    let testable: Vec<&PathBuf> = files
        .iter()
        .filter(|f| {
            f.file_name()
                .map(|n| n.to_string_lossy().starts_with("test_"))
                .unwrap_or(false)
        })
        .collect();

    if testable.is_empty() {
        println!(
            "No test files found in {} (files named `test_*.ko` are treated as test suites)",
            path.display()
        );
        return Ok(());
    }

    println!("running {} test file(s)...\n", testable.len());
    let mut suites_failed = 0usize;
    for file in &testable {
        if let Err(e) = test_file(file, verbose, profile_name, filter) {
            eprintln!("error in {}: {}", file.display(), e);
            suites_failed += 1;
        }
    }

    println!("{} test file(s) run.", testable.len());
    if suites_failed > 0 {
        return Err(CliError::Other(format!(
            "{} test file(s) failed",
            suites_failed
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// build (c / llvm / wasm)
// ---------------------------------------------------------------------------

pub fn build_file(
    path: &Path,
    output: Option<&str>,
    _target: Option<&str>,
    optimize: u8,
    profile_name: Option<&str>,
    backend: &str,
) -> Result<(), CliError> {
    // 빌드 백엔드 검증 — run_file과 동일하게 미지원 이름의 무음
    // 폴백(C 백엔드로 실행)을 막는다.
    let backend = match backend {
        "c" | "c-lang" => "c",
        "llvm" | "native" => "llvm",
        "wasm" => "wasm",
        other => {
            return Err(CliError::Other(format!(
                "unknown build backend: {other} (expected c, llvm, or wasm)"
            )))
        }
    };
    if backend == "llvm" {
        return build_file_llvm_with_opt(
            path,
            output,
            profile_name,
            ko_llvm::OptLevel::from_u8(optimize),
        );
    }
    if backend == "wasm" {
        return build_file_wasm(path, output, profile_name);
    }

    // C backend (default): Parse + emit C + compile with cc.
    // 빌드는 프로그램을 실행하지 않는다 — 실행하면 print 등 부수효과가
    // 빌드 중 발생하고 무한 루프가 빌드를 멈춘다. 엔트리 검사만 수행.
    let profile = resolve_profile(profile_name);
    let (program, symbols) = load_program(path, &profile)?;

    check_entry_point(&program, &symbols)?;

    let c_code = c_emit_program(&program, &symbols).map_err(CliError::Other)?;
    let temp_dir = std::env::temp_dir().join("ko-build");
    fs::create_dir_all(&temp_dir).map_err(|e| CliError::WriteFile {
        path: temp_dir.display().to_string(),
        source: e,
    })?;
    let c_path = temp_dir.join(format!(
        "{}.c",
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("output")
    ));
    fs::write(&c_path, &c_code).map_err(|e| CliError::WriteFile {
        path: c_path.display().to_string(),
        source: e,
    })?;

    let out_name: String = output.map(String::from).unwrap_or_else(|| {
        format!(
            "{}.exe",
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("output")
        )
    });
    let cc = ["cl.exe", "clang.exe", "gcc.exe"]
        .iter()
        .find(|cc| {
            std::process::Command::new(cc)
                .arg("--version")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        })
        .ok_or_else(|| CliError::Other("C compiler not found (cl.exe/clang/gcc)".to_string()))?;
    let status = std::process::Command::new(*cc)
        .args([&c_path.to_string_lossy(), "-o", out_name.as_str()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| CliError::Other(format!("C compiler failed: {}", e)))?;
    if !status.success() {
        return Err(CliError::Other("C compilation failed".to_string()));
    }
    println!("Native binary: {}", out_name);
    println!("Run with: .\\{}", out_name);
    Ok(())
}

fn build_file_llvm_with_opt(
    path: &Path,
    output: Option<&str>,
    profile_name: Option<&str>,
    opt: ko_llvm::OptLevel,
) -> Result<(), CliError> {
    let opt_level_flag = match opt {
        ko_llvm::OptLevel::O0 => "0",
        ko_llvm::OptLevel::O1 => "1",
        ko_llvm::OptLevel::O2 => "2",
        ko_llvm::OptLevel::O3 => "3",
    };
    let ir = emit_llvm_for_file(path, profile_name, ko_llvm::TargetTriple::Host)?;

    let temp_dir = std::env::temp_dir().join("ko-build");
    fs::create_dir_all(&temp_dir).map_err(|e| CliError::WriteFile {
        path: temp_dir.display().to_string(),
        source: e,
    })?;
    let ll_path = temp_dir.join(format!(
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
        CliError::Other("LLVM toolchain not found (expected C:\\LLVM22\\bin)".to_string())
    })?;
    let obj_path = temp_dir.join(format!(
        "{}.obj",
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("output")
    ));
    let llc_status = std::process::Command::new(bin.join("llc.exe"))
        .args([
            "-filetype=obj",
            &format!("-O={}", opt_level_flag),
            ll_path.to_string_lossy().as_ref(),
            "-o",
            obj_path.to_string_lossy().as_ref(),
        ])
        .status()
        .map_err(|e| CliError::Other(format!("failed to run llc: {}", e)))?;
    if !llc_status.success() {
        return Err(CliError::Other("llc compilation failed".to_string()));
    }

    // Link with MSVC static CRT.
    let out_name = output.map(String::from).unwrap_or_else(|| {
        format!(
            "{}.exe",
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("output")
        )
    });
    // MSVC link.exe를 vswhere로 탐색 — PATH의 `link`가 Git coreutils의
    // link(하드링크 도구)일 수 있어 이름만으로는 신뢰할 수 없다.
    // LIB 경로(MSVC lib + Windows SDK ucrt/um)도 함께 전달한다.
    let (link_exe, libpaths) =
        find_msvc_link().unwrap_or_else(|| (PathBuf::from("link.exe"), Vec::new()));
    let mut link_args: Vec<String> = vec![
        obj_path.to_string_lossy().as_ref().to_string(),
        "/NOLOGO".to_string(),
        format!("/OUT:{}", out_name),
    ];
    for lp in &libpaths {
        link_args.push(format!("/LIBPATH:{}", lp.display()));
    }
    link_args.extend([
        "libcmt.lib".to_string(),
        "libucrt.lib".to_string(),
        "libvcruntime.lib".to_string(),
        // ko-llvm 런타임의 ftoa가 쓰는 _snprintf는 UCRT의 legacy 정의에
        // 있다 — 이 lib이 없으면 LNK2019(unresolved _snprintf)로 링크 실패.
        "legacy_stdio_definitions.lib".to_string(),
        "kernel32.lib".to_string(),
        "/SUBSYSTEM:CONSOLE".to_string(),
        // 스택 예약 — link.exe 기본값 1MB는 깊은 재귀에서 ko:check_stack
        // 가드(8MB 임계)가 발동하기 전에 스택이 소진돼 크래시한다.
        // 32MB 예약으로 가드가 먼저 "stack overflow"로 종료하게 한다.
        "/STACK:33554432,1048576".to_string(),
    ]);
    let link_out = std::process::Command::new(&link_exe)
        .args(&link_args)
        .output()
        .map_err(|e| CliError::Other(format!("linker not found: {}", e)))?;
    if !link_out.status.success() {
        let stderr = String::from_utf8_lossy(&link_out.stderr);
        let stdout = String::from_utf8_lossy(&link_out.stdout);
        return Err(CliError::Other(format!(
            "linking failed\n{}{}",
            stdout,
            if stderr.is_empty() {
                String::new()
            } else {
                format!("\n{}", stderr)
            }
        )));
    }
    println!("Native binary: {}", out_name);
    Ok(())
}

/// MSVC link.exe와 LIB 검색 경로를 찾는다 — vswhere로 최신 VC Tools
/// 설치를 조회하고 MSVC lib + Windows SDK(ucrt/um) lib 디렉터리를
/// 수집한다. 실패 시 None.
fn find_msvc_link() -> Option<(PathBuf, Vec<PathBuf>)> {
    let vswhere =
        Path::new(r"C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe");
    if !vswhere.exists() {
        return None;
    }
    let out = std::process::Command::new(vswhere)
        .args([
            "-latest",
            "-products",
            "*",
            "-requires",
            "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            "-property",
            "installationPath",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let inst = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if inst.is_empty() {
        return None;
    }
    let inst = PathBuf::from(inst);
    let msvc_dir = inst.join("VC").join("Tools").join("MSVC");
    let mut vers: Vec<PathBuf> = fs::read_dir(&msvc_dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    vers.sort();
    let ver = vers.last()?.clone();
    let link = ver.join("bin").join("Hostx64").join("x64").join("link.exe");
    if !link.exists() {
        return None;
    }
    let mut libpaths = vec![ver.join("lib").join("x64")];
    // Windows SDK — 최신 버전의 ucrt/um lib (kernel32.lib 등).
    let sdk_lib = Path::new(r"C:\Program Files (x86)\Windows Kits\10\Lib");
    if let Ok(rd) = fs::read_dir(sdk_lib) {
        let mut sdks: Vec<PathBuf> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        sdks.sort();
        if let Some(sdk) = sdks.last() {
            for sub in ["ucrt", "um"] {
                let p = sdk.join(sub).join("x64");
                if p.is_dir() {
                    libpaths.push(p);
                }
            }
        }
    }
    Some((link, libpaths))
}

fn build_file_wasm(
    path: &Path,
    output: Option<&str>,
    profile_name: Option<&str>,
) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name);
    let (program, symbols) = load_program(path, &profile)?;

    let mut pipeline = pipeline::Pipeline::with_symbols(symbols.clone());
    let hir = pipeline.lower_ast(&program);
    let ir = ko_llvm::emit_program_for_with_aliases(
        &hir,
        &pipeline.symbols,
        ko_llvm::TargetTriple::Wasm32,
        builtin_alias_map(&profile),
    )
    .map_err(|e| CliError::Other(format!("WASM backend: {}", e)))?;

    let temp_dir = std::env::temp_dir().join("ko-build");
    fs::create_dir_all(&temp_dir).map_err(|e| CliError::WriteFile {
        path: temp_dir.display().to_string(),
        source: e,
    })?;
    let ll_path = temp_dir.join(format!(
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
        CliError::Other("LLVM toolchain not found (expected C:\\LLVM22\\bin)".to_string())
    })?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let out_name = output.unwrap_or(stem);
    // `-o foo.wasm`이 `foo.wasm.wasm`으로 이중 확장되지 않게 한다.
    let wasm_path = PathBuf::from(format!(
        "{}.wasm",
        out_name.strip_suffix(".wasm").unwrap_or(out_name)
    ));
    let obj_path = temp_dir.join(format!("{}.obj", stem));

    // llc → wasm object file.
    let llc_status = std::process::Command::new(bin.join("llc.exe"))
        .args([
            "-mtriple=wasm32-unknown-wasi",
            "-filetype=obj",
            ll_path.to_string_lossy().as_ref(),
            "-o",
            obj_path.to_string_lossy().as_ref(),
        ])
        .status()
        .map_err(|e| CliError::Other(format!("failed to run llc: {}", e)))?;
    if !llc_status.success() {
        return Err(CliError::Other("llc wasm compilation failed".to_string()));
    }

    // rust-lld → wasm module.
    let lld = find_rust_lld()
        .ok_or_else(|| CliError::Other("rust-lld not found — install via rustup".to_string()))?;
    let link_status = std::process::Command::new(&lld)
        .args([
            "-flavor",
            "wasm",
            "--entry=_start",
            "--export=_start",
            "--export-memory",
            "--allow-undefined",
            "--no-demangle",
            obj_path.to_string_lossy().as_ref(),
            "-o",
            wasm_path.to_string_lossy().as_ref(),
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .status()
        .map_err(|e| CliError::Other(format!("rust-lld failed: {}", e)))?;
    if !link_status.success() {
        return Err(CliError::Other("wasm linking failed".to_string()));
    }

    // WASI fd_write shim — 기본 임포트. f64 나머지(`%`)는 wasm에 명령어가
    // 없어 LLVM이 `env.fmod` libcall을 임포트로 남기므로 JS `%`(fmod와
    // 동일한 truncated 의미론)로 공급한다. `ko:imul`의 i128 오버플로
    // 체크는 wasm에서 `env.__multi3(out, a_lo, a_hi, b_lo, b_hi)` libcall로
    // 내려가 128비트 곱 하위 128비트를 out에 기록한다 — BigInt로 동일하게
    // 구현한다. `inst`는 인스턴스화 후 할당.
    let wasm_bytes = fs::read(&wasm_path).map_err(|e| CliError::ReadFile {
        path: wasm_path.display().to_string(),
        source: e,
    })?;
    let wasm_b64 = base64_encode(&wasm_bytes);
    let shim_js = r#"let inst=null;function fd_write(fd,iovs,iovsLen,nwritten){const mem=new DataView(inst.exports.memory.buffer);let written=0;const chunks=[];for(let i=0;i<iovsLen;i++){const p=mem.getUint32(iovs+i*8,true),l=mem.getUint32(iovs+i*8+4,true);chunks.push(new Uint8Array(inst.exports.memory.buffer,p,l));written+=l;}emit(Buffer.concat(chunks.map(c=>Buffer.from(c))));mem.setUint32(nwritten,written,true);return 0;}function fmod(a,b){return a%b;}function __multi3(out,a,b,c,d){const mem=new DataView(inst.exports.memory.buffer);const M=(1n<<64n)-1n;const A=(BigInt.asUintN(64,b)<<64n)|BigInt.asUintN(64,a);const B=(BigInt.asUintN(64,d)<<64n)|BigInt.asUintN(64,c);const P=(A*B)&((1n<<128n)-1n);mem.setBigUint64(out,P&M,true);mem.setBigUint64(out+8,(P>>64n)&M,true);}"#;

    // Node runner script.
    let runner = format!("{}_run.js", out_name);
    let js = format!(
        r#"'use strict';const{{readFile}}=require('fs/promises');function emit(b){{if(process.env.KO_WASM_STDOUT==='stderr')process.stderr.write(b);else process.stdout.write(b);}}{shim}(async()=>{{const b=await readFile('{}');const m=new WebAssembly.Module(b);inst=new WebAssembly.Instance(m,{{wasi_snapshot_preview1:{{fd_write}},env:{{fmod,__multi3}}}});inst.exports._start();}})().catch(e=>{{console.error(e);process.exit(1);}});
"#,
        wasm_path.display(),
        shim = shim_js,
    );
    fs::write(&runner, js).map_err(|e| CliError::WriteFile {
        path: runner.clone(),
        source: e,
    })?;

    // Self-contained browser demo — wasm embedded as base64, output goes to
    // the <pre> element (open the file directly, no server needed).
    let demo = format!("{}_demo.html", out_name);
    let html = format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>KO wasm demo</title></head>
<body><h3>KO Lang wasm output</h3><pre id="out"></pre>
<script>
const out=document.getElementById('out');
function emit(chunks){{const n=chunks.reduce((a,c)=>a+c.length,0),r=new Uint8Array(n);let o=0;for(const c of chunks){{r.set(c,o);o+=c.length;}}out.textContent+=new TextDecoder().decode(r);}}
{shim}(async()=>{{const bin=Uint8Array.from(atob("{b64}"),c=>c.charCodeAt(0));const m=new WebAssembly.Module(bin);inst=new WebAssembly.Instance(m,{{wasi_snapshot_preview1:{{fd_write}},env:{{fmod,__multi3}}}});inst.exports._start();}})().catch(e=>{{out.textContent='error: '+e;console.error(e);}});
</script></body></html>
"#,
        shim = shim_js.replace(
            "emit(Buffer.concat(chunks.map(c=>Buffer.from(c))))",
            "emit(chunks)"
        ),
        b64 = wasm_b64
    );
    fs::write(&demo, &html).map_err(|e| CliError::WriteFile {
        path: demo.clone(),
        source: e,
    })?;

    println!("=== KO Lang -> WebAssembly (wasm32-wasi) ===");
    println!("Source: {}", path.display());
    println!("Module: {}", wasm_path.display());
    println!("Node runner: {} (run with: node {})", runner, runner);
    println!("Browser demo: {}", demo);
    Ok(())
}

fn base64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        s.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    s
}

fn find_rust_lld() -> Option<PathBuf> {
    // 1순위: rustup 툴체인 bin의 rust-lld.
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        let rustup = PathBuf::from(&home).join(".rustup").join("toolchains");
        if let Ok(rd) = fs::read_dir(&rustup) {
            for entry in rd.filter_map(|e| e.ok()) {
                let lld = entry.path().join("bin").join("rust-lld.exe");
                if lld.exists() {
                    return Some(lld);
                }
            }
        }
    }
    // 2순위: PATH의 wasm-ld (wasi-sdk 등) — llc가 wasm obj를 만들 수 있을 때
    // 대체 링커로 동작한다.
    for name in ["wasm-ld.exe", "lld.exe"] {
        if let Ok(output) = std::process::Command::new("where").arg(name).output() {
            if output.status.success() {
                if let Ok(text) = String::from_utf8(output.stdout) {
                    let first = text.lines().next().unwrap_or("").trim().to_string();
                    if !first.is_empty() && Path::new(&first).exists() {
                        return Some(PathBuf::from(first));
                    }
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// C backend (CEmitter)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NameKind {
    Param,
    Local,
    Func,
}

struct CEmitter<'a> {
    sym_map_param: std::collections::HashMap<ko_symbol::SymbolId, String>,
    sym_map_local: std::collections::HashMap<ko_symbol::SymbolId, String>,
    symbols: &'a ko_symbol::SymbolTable,
    counter: u32,
}

impl<'a> CEmitter<'a> {
    fn resolve_for(&mut self, id: ko_symbol::SymbolId, kind: NameKind) -> String {
        let raw = self.symbols.resolve(id).to_string();
        let prefix = match kind {
            NameKind::Param => "arg_",
            NameKind::Local => "var_",
            NameKind::Func => "ko_",
        };
        let base = if raw.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !raw.is_empty()
        {
            raw
        } else {
            let mut s = String::from("s_");
            for c in raw.chars().take(18) {
                if c.is_ascii_alphanumeric() {
                    s.push(c);
                } else {
                    s.push('_');
                }
            }
            s
        };
        let mut name = format!("{}{}", prefix, base);
        // Uniqueness
        loop {
            let conflict = self.sym_map_param.values().any(|v| *v == name)
                || self.sym_map_local.values().any(|v| *v == name)
                || name == "main";
            if !conflict {
                break;
            }
            self.counter += 1;
            name = format!("{}_{}", name, self.counter);
        }
        name
    }

    fn resolve_any(&mut self, id: ko_symbol::SymbolId) -> String {
        if let Some(n) = self.sym_map_param.get(&id) {
            return n.clone();
        }
        if let Some(n) = self.sym_map_local.get(&id) {
            return n.clone();
        }
        self.resolve_for(id, NameKind::Func)
    }

    fn c_type(ty: &ko_ast::Type) -> String {
        use ko_ast::Type as T;
        match ty {
            T::Unit => "void".to_string(),
            T::Bool => "int".to_string(),
            T::Int8 | T::Int16 | T::Int32 | T::Int64 => "i64".to_string(),
            T::UInt8 | T::UInt16 | T::UInt32 | T::UInt64 => "u64".to_string(),
            T::Float32 | T::Float64 => "f64".to_string(),
            T::String => "char*".to_string(),
            T::Char => "i64".to_string(),
            _ => "i64".to_string(),
        }
    }

    fn emit(&mut self, program: &ko_ast::Program) -> Result<String, String> {
        let mut out = String::new();
        out.push_str("#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n\n");
        out.push_str(
            "typedef long long i64;\ntypedef unsigned long long u64;\ntypedef double f64;\n\n",
        );

        // Forward decls
        for item in &program.items {
            if let ko_ast::Item::Function(f) = item {
                if f.is_async {
                    return Err(format!(
                        "C backend: async fn `{}` is not supported (use --backend llvm or wasm)",
                        self.symbols.resolve(f.name)
                    ));
                }
                let fn_c = self.resolve_for(f.name, NameKind::Func);
                out.push_str(&format!("i64 {}(", fn_c));
                for (i, p) in f.params.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&Self::c_type(&p.ty));
                    out.push_str(&format!(" {}", self.resolve_for(p.name, NameKind::Param)));
                }
                out.push_str(");\n");
            }
        }
        out.push('\n');

        for item in &program.items {
            if let ko_ast::Item::Function(f) = item {
                let fn_c = self.resolve_for(f.name, NameKind::Func);
                out.push_str(&format!("i64 {}(", fn_c));
                for (i, p) in f.params.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&Self::c_type(&p.ty));
                    out.push_str(&format!(" {}", self.resolve_for(p.name, NameKind::Param)));
                }
                out.push_str(") {\n");
                for stmt in &f.body.stmts {
                    self.emit_stmt(&mut out, stmt, 1)?;
                }
                out.push_str("    return 0;\n}\n\n");
            }
        }
        out.push_str("int main(void) {\n");
        for item in &program.items {
            if let ko_ast::Item::Function(f) = item {
                let name = self.symbols.resolve(f.name);
                if name == "main" || name == "메인" || name == "メイン" {
                    out.push_str(&format!(
                        "    (void){}();\n",
                        self.resolve_for(f.name, NameKind::Func)
                    ));
                }
            }
        }
        out.push_str("    return 0;\n}\n");
        Ok(out)
    }

    fn emit_stmt(
        &mut self,
        out: &mut String,
        stmt: &ko_ast::Stmt,
        indent: usize,
    ) -> Result<(), String> {
        use ko_ast::Expr as E;
        use ko_ast::Stmt as S;
        let pad = "    ".repeat(indent);
        match stmt {
            S::Let(s) => {
                out.push_str(&format!(
                    "{}i64 {} = ",
                    pad,
                    self.resolve_for(s.name, NameKind::Local)
                ));
                self.emit_expr(out, &s.value)?;
                out.push_str(";\n");
            }
            S::Expr(e) => match &**e {
                E::Assign { target, value } => {
                    if let E::Path(p) = &**target {
                        if let Some(seg) = p.segments.first() {
                            out.push_str(&format!("{}{} = ", pad, self.resolve_any(seg.name)));
                            self.emit_expr(out, value)?;
                            out.push_str(";\n");
                            return Ok(());
                        }
                    }
                    return Err(
                        "C backend: index assignment targets are not supported yet".to_string()
                    );
                }
                _ => {
                    out.push_str(&pad);
                    self.emit_expr(out, e)?;
                    out.push_str(";\n");
                }
            },
            S::Return(e) => {
                out.push_str(&pad);
                if let Some(e) = e {
                    out.push_str("return ");
                    self.emit_expr(out, e)?;
                    out.push_str(";\n");
                } else {
                    out.push_str("return;\n");
                }
            }
            S::If(s) => {
                out.push_str(&format!("{}if (", pad));
                self.emit_expr(out, &s.condition)?;
                out.push_str(") {\n");
                for stmt in &s.then_branch.stmts {
                    self.emit_stmt(out, stmt, indent + 1)?;
                }
                out.push_str(&format!("{}}} ", pad));
                if let Some(else_b) = &s.else_branch {
                    match else_b {
                        ko_ast::StmtOrBlock::Block(b) => {
                            out.push_str("else {\n");
                            for stmt in &b.stmts {
                                self.emit_stmt(out, stmt, indent + 1)?;
                            }
                            out.push_str(&format!("{}}}\n", pad));
                        }
                        ko_ast::StmtOrBlock::Stmt(st) => {
                            out.push_str("else ");
                            self.emit_stmt(out, st, indent)?;
                        }
                    }
                } else {
                    out.push('\n');
                }
            }
            S::While(s) => {
                out.push_str(&format!("{}while (", pad));
                self.emit_expr(out, &s.condition)?;
                out.push_str(") {\n");
                for stmt in &s.body.stmts {
                    self.emit_stmt(out, stmt, indent + 1)?;
                }
                out.push_str(&format!("{}}}\n", pad));
            }
            S::Loop(s) => {
                out.push_str(&format!("{}for (;;) {{\n", pad));
                for stmt in &s.body.stmts {
                    self.emit_stmt(out, stmt, indent + 1)?;
                }
                out.push_str(&format!("{}}}\n", pad));
            }
            S::Break => out.push_str(&format!("{}break;\n", pad)),
            S::Continue => out.push_str(&format!("{}continue;\n", pad)),
            _ => {
                return Err(
                    "C backend: this statement type is not supported yet (use --backend llvm)"
                        .to_string(),
                );
            }
        }
        Ok(())
    }

    fn emit_expr(&mut self, out: &mut String, expr: &ko_ast::Expr) -> Result<(), String> {
        use ko_ast::Expr as E;
        match expr {
            E::Literal(l) => match &l.value {
                ko_ast::LitKind::Int(i) => out.push_str(&i.to_string()),
                ko_ast::LitKind::Float(f) => out.push_str(&f.to_string()),
                ko_ast::LitKind::Str(s) => out.push_str(&format!("\"{}\"", s)),
                ko_ast::LitKind::Char(c) => out.push_str(&format!("'{}'", c)),
                ko_ast::LitKind::Bool(b) => out.push_str(if *b { "1" } else { "0" }),
                ko_ast::LitKind::Unit => out.push_str("0"),
            },
            E::Path(p) => {
                if let Some(seg) = p.segments.first() {
                    out.push_str(&self.resolve_any(seg.name));
                } else {
                    return Err("C backend: empty path expression".to_string());
                }
            }
            E::Binary { left, op, right } => {
                out.push('(');
                self.emit_expr(out, left)?;
                use ko_ast::BinOp as B;
                let op_s = match op {
                    B::Add => " + ", B::Sub => " - ", B::Mul => " * ", B::Div => " / ", B::Rem => " % ",
                    B::And => " && ", B::Or => " || ",
                    B::Eq => " == ", B::Ne => " != ", B::Lt => " < ", B::Gt => " > ", B::Le => " <= ", B::Ge => " >= ",
                    B::BitAnd => " & ", B::BitOr => " | ", B::BitXor => " ^ ",
                    B::Shl => " << ", B::Shr => " >> ",
                    _ => return Err(format!("C backend: binary operator `{:?}` is not supported yet (use --backend llvm)", op)),
                };
                out.push_str(op_s);
                self.emit_expr(out, right)?;
                out.push(')');
            }
            E::Unary { op, operand } => {
                use ko_ast::UnOp as U;
                let op_s = match op {
                    U::Neg => "-",
                    U::Not => "!",
                    U::BitNot => "~",
                };
                out.push_str(op_s);
                out.push('(');
                self.emit_expr(out, operand)?;
                out.push(')');
            }
            E::Call { func, args } => {
                if let E::Path(p) = &**func {
                    if let Some(seg) = p.segments.first() {
                        let raw_name = self.symbols.resolve(seg.name).to_string();
                        if raw_name == "print"
                            || raw_name == "println"
                            || raw_name == "출력"
                            || raw_name == "표시"
                            || raw_name == "表示"
                        {
                            for (i, a) in args.iter().enumerate() {
                                if i > 0 {
                                    out.push_str("; printf(\" \"); ");
                                }
                                let a_ref: &ko_ast::Expr = &**a;
                                if let E::Literal(l) = a_ref {
                                    if let ko_ast::LitKind::Str(s) = &l.value {
                                        out.push_str(&format!("printf(\"%s\", \"{}\")", s));
                                    } else {
                                        out.push_str("printf(\"%lld\", ");
                                        self.emit_expr(out, a_ref)?;
                                        out.push_str(")");
                                    }
                                } else {
                                    out.push_str("printf(\"%lld\", ");
                                    self.emit_expr(out, a_ref)?;
                                    out.push_str(")");
                                }
                            }
                            if raw_name == "println" || raw_name == "출력" || raw_name == "표시"
                            {
                                out.push_str("; printf(\"\\n\")");
                            }
                            return Ok(());
                        }
                        let fn_name = self.resolve_any(seg.name);
                        out.push_str(&format!("{}(", fn_name));
                    }
                } else {
                    out.push('(');
                    self.emit_expr(out, func)?;
                    out.push_str(")(");
                }
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    self.emit_expr(out, &**a)?;
                }
                out.push(')');
            }
            E::Await { .. } => {
                return Err(
                    "C backend: `await` requires the async runtime (use --backend llvm or wasm)"
                        .to_string(),
                );
            }
            other => {
                return Err(format!(
                    "C backend: expression `{:?}` is not supported yet (use --backend llvm for collections/closures)",
                    std::mem::discriminant(other)
                ));
            }
        }
        Ok(())
    }
}

fn c_emit_program(
    program: &ko_ast::Program,
    symbols: &ko_symbol::SymbolTable,
) -> Result<String, String> {
    let mut emitter = CEmitter {
        sym_map_param: std::collections::HashMap::new(),
        sym_map_local: std::collections::HashMap::new(),
        symbols,
        counter: 0,
    };
    emitter.emit(program)
}

// ---------------------------------------------------------------------------
// new_project
// ---------------------------------------------------------------------------

pub fn new_project(name: &str, _template: &str) -> Result<(), CliError> {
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
        let main_ko = r#"// KO Lang project entry point.
fn main() -> Int {
    print("Hello from KO Lang!");
    return 0;
}
"#;
        fs::write(src_dir.join("main.ko"), main_ko)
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
    fs::write(project_dir.join("ko.dokdo"), dokdo)
        .map_err(|e| CliError::ProjectCreation(e.to_string()))?;

    println!(
        "Created KO Lang project '{}' at {}",
        name,
        project_dir.display()
    );
    println!("\nTo get started:");
    println!("  cd {}", name);
    println!("  ko run src/main.ko");
    Ok(())
}

// ---------------------------------------------------------------------------
// REPL
// ---------------------------------------------------------------------------

pub fn repl(profile_name: Option<&str>) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name);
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
        "KO Lang REPL v{} [{}]",
        env!("CARGO_PKG_VERSION"),
        profile.name
    );
    println!("Type `.help` for commands, `.quit` to exit.\n");

    let stdin = io::stdin();
    loop {
        print!("ko> ");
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
        let (tokens, lexer_errors) = ko_lexer::tokenize(trimmed, file_id, &profile, &mut symbols);
        if !lexer_errors.is_empty() {
            for err in &lexer_errors {
                eprintln!("lexer error: {}", err.message);
            }
            continue;
        }

        let parser = Parser::new();
        #[cfg(feature = "interpreter")]
        {
            let parsed_expr = parser.parse_expr_source(&tokens, &profile, &mut symbols);
            let parsed_stmt = if parsed_expr.is_err() {
                parser
                    .parse_stmt_source(&tokens, &profile, &mut symbols)
                    .ok()
            } else {
                None
            };
            let parsed_program = if parsed_expr.is_err() && parsed_stmt.is_none() {
                parser.parse_program(&tokens, &profile, &mut symbols).ok()
            } else {
                None
            };
            *interp.symbols_mut() = symbols.clone();

            if let Ok(expr) = parsed_expr {
                match interp.eval_expr(&expr, &mut env) {
                    Ok(value) => {
                        if value != ko_interpreter::Value::Unit {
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
            eprintln!("parse error: input is not a valid expression or program");
        }
        #[cfg(not(feature = "interpreter"))]
        {
            match parser.parse_program(&tokens, &profile, &mut symbols) {
                Ok(program) => println!("Parsed {} item(s).", program.items.len()),
                Err(e) => eprintln!("parse error: {}", e),
            }
        }
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// udl_list / udl_new
// ---------------------------------------------------------------------------

/// Dump the MIR (Mid-level IR) of a file — makes the otherwise-discarded
/// Pipeline HIR→MIR lowering observable (KO_LANG_REVIEW_2026-09-02.md C-4).
pub fn mir_file(path: &Path, profile_name: Option<&str>) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name);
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
    println!("Builtin natural languages (11):");
    for name in [
        "english-rust",
        "english-python",
        "korean-rust",
        "korean-python",
        "japanese-c",
        "spanish-kotlin",
    ] {
        println!("  {}", name);
    }
    println!("\n11 natural language profiles via built-in constructors");
    println!("Custom profiles: profiles/<name>.dokdo (use `ko udl new` to scaffold)");

    let profiles_dir = Path::new("profiles");
    if profiles_dir.is_dir() {
        let files = collect_files(profiles_dir, "dokdo");
        if !files.is_empty() {
            println!("\nProject .dokdo profiles:");
            for f in &files {
                println!("  {}", f.display());
            }
        }
    }
    Ok(())
}

pub fn udl_new(name: &str) -> Result<(), CliError> {
    let dir = Path::new("profiles");
    fs::create_dir_all(dir).map_err(|e| CliError::WriteFile {
        path: dir.display().to_string(),
        source: e,
    })?;
    let path = dir.join(format!("{}.dokdo", name));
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
    let p = ko_udl::LanguageProfile::from_toml_str(&toml)
        .map_err(|e| CliError::Other(format!("scaffold validation failed: {e}")))?;
    let _ = p.to_toml_string();
    fs::write(&path, &toml).map_err(|e| CliError::WriteFile {
        path: path.display().to_string(),
        source: e,
    })?;
    println!("Created profile: {}", path.display());
    Ok(())
}
