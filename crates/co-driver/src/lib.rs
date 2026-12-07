//! Shared source-string evaluation driver.
//!
//! `co-ffi`, `co-jni`, and `co-wasm` all evaluate Co source strings through
//! the same pipeline: tokenize → parse (program, with REPL-style bare
//! expression/statement fallback) → interpreter with profile aliases and
//! output-capturing print builtins. This crate owns that pipeline so the
//! three hosts differ only in their ABI/error formatting, not in semantics.
//!
//! Output capture is a thread-local buffer: `install_capture_builtins`
//! replaces the environment's `print`/`println` (and profile-localized
//! aliases) with builtins that append to it. Hosts call
//! [`capture_clear`] before evaluation and [`capture_take`] afterwards.

use std::cell::RefCell;

use co_ast::{Expr, Program, Stmt};
use co_interpreter::{Environment, Interpreter, RuntimeError, Value};
use co_lexer::LexerError;
use co_parser::{BlockKind, Parser, ParserConfig};
use co_source::FileId;
use co_symbol::{SymbolId, SymbolTable};
use co_udl::{BuiltinId, LanguageProfile};

/// Entry-point names tried after `exec_program`, in order
/// (mirrors `Interpreter::run`).
pub const ENTRY_NAMES: [&str; 3] = ["main", "메인", "メイン"];

// ---------------------------------------------------------------------------
// Preparation: source + profile → executable stage
// ---------------------------------------------------------------------------

/// What `prepare_source` produced.
pub enum Stage {
    /// A parsed program with at least one item.
    Program(Program),
    /// REPL-style bare expression. `empty_program` is `true` when the
    /// program parsed successfully but had zero items, `false` when
    /// `parse_program` itself failed — hosts historically differ in whether
    /// this distinction affects builtin aliases and result display.
    BareExpr { expr: Expr, empty_program: bool },
    /// REPL-style bare statement (same `empty_program` semantics as above).
    BareStmt { stmt: Stmt, empty_program: bool },
    /// Lexer produced errors; nothing was parsed.
    LexFailed(Vec<LexerError>),
    /// Neither a program nor a bare expression/statement parsed.
    ///
    /// `program_error` is `true` when `parse_program` itself failed (input is
    /// not a program/expression/statement) and `false` when the program parsed
    /// but had zero items and no bare fallback matched.
    ParseFailed { program_error: bool },
}

/// Result of [`prepare_source`]: the executable stage plus everything the
/// interpreter needs (symbol table with pre-interned ids, localized print
/// aliases, entry-point ids).
pub struct Prepared {
    pub stage: Stage,
    pub symbols: SymbolTable,
    pub print_id: SymbolId,
    pub println_id: SymbolId,
    /// `(SymbolId, is_println)` for profile-localized print/println aliases.
    pub localized: Vec<(SymbolId, bool)>,
    pub entry_ids: Vec<SymbolId>,
}

/// Tokenize and parse `source`, resolving REPL-style bare input.
///
/// Interns `print`/`println`/entry-point names and localized print aliases
/// into the symbol table *before* it is handed to the interpreter.
pub fn prepare_source(source: &str, file_id: FileId, profile: &LanguageProfile) -> Prepared {
    let mut symbols = SymbolTable::new();
    let (tokens, lexer_errors) = co_lexer::tokenize(source, file_id, profile, &mut symbols);

    let print_id = symbols.intern("print");
    let println_id = symbols.intern("println");
    let entry_ids: Vec<SymbolId> = ENTRY_NAMES.iter().map(|e| symbols.intern(e)).collect();
    // Localized print/println aliases from the profile's [functions] table.
    let mut localized: Vec<(SymbolId, bool)> = Vec::new();
    for (text, builtin) in &profile.natural.functions {
        match builtin {
            BuiltinId::Print => localized.push((symbols.intern(text), false)),
            BuiltinId::Println => localized.push((symbols.intern(text), true)),
            _ => {}
        }
    }

    let stage = if !lexer_errors.is_empty() {
        Stage::LexFailed(lexer_errors)
    } else {
        let parser = Parser::with_config(ParserConfig {
            block: if profile.syntax.indent_based {
                BlockKind::Indent
            } else {
                BlockKind::Brace
            },
            recover: true,
        });

        match parser.parse_program(&tokens, profile, &mut symbols) {
            Ok(program) if !program.items.is_empty() => Stage::Program(program),
            Ok(_) => {
                // Empty program → REPL-style single expression/statement.
                if let Ok(expr) = parser.parse_expr_source(&tokens, profile, &mut symbols) {
                    Stage::BareExpr {
                        expr,
                        empty_program: true,
                    }
                } else if let Ok(stmt) = parser.parse_stmt_source(&tokens, profile, &mut symbols) {
                    Stage::BareStmt {
                        stmt,
                        empty_program: true,
                    }
                } else {
                    Stage::ParseFailed {
                        program_error: false,
                    }
                }
            }
            Err(_) => {
                // Program parse failed → REPL-style fallback (the parser's
                // ExpectedItem promotion makes Err a normal path here).
                if let Ok(expr) = parser.parse_expr_source(&tokens, profile, &mut symbols) {
                    Stage::BareExpr {
                        expr,
                        empty_program: false,
                    }
                } else if let Ok(stmt) = parser.parse_stmt_source(&tokens, profile, &mut symbols) {
                    Stage::BareStmt {
                        stmt,
                        empty_program: false,
                    }
                } else {
                    Stage::ParseFailed {
                        program_error: true,
                    }
                }
            }
        }
    };

    Prepared {
        stage,
        symbols,
        print_id,
        println_id,
        localized,
        entry_ids,
    }
}

// ---------------------------------------------------------------------------
// Execution: prepared stage → interpreter run
// ---------------------------------------------------------------------------

/// Run a [`Prepared`] stage to completion.
///
/// * Bare expression/statement: returns `Ok(Some(value))` — the host decides
///   whether to append `value.display()` to the captured output (hosts skip
///   `Value::Unit`).
/// * Program: executes items then invokes the first entry point
///   (`main`/`메인`/`メイン`) with no parameters; returns `Ok(None)` — entry
///   return values are discarded (matches co-cli: `return 0` must not append
///   "0" to the output).
///
/// Must only be called with an executable stage (`Program`, `BareExpr`,
/// `BareStmt`); calling it on `LexFailed`/`ParseFailed` panics.
/// `bare_aliases` controls whether bare REPL input gets the profile's
/// builtin-alias table. Programs always get it; bare input historically
/// differed per host (co-ffi never, co-wasm/co-jni only for the
/// empty-program origin).
pub fn execute(
    prep: Prepared,
    profile: &LanguageProfile,
    bare_aliases: bool,
) -> Result<Option<Value>, RuntimeError> {
    let Prepared {
        stage,
        symbols,
        print_id,
        println_id,
        localized,
        ..
    } = prep;

    let is_bare = matches!(stage, Stage::BareExpr { .. } | Stage::BareStmt { .. });
    let mut interp = Interpreter::with_symbols(symbols);
    if !is_bare || bare_aliases {
        add_profile_aliases(&mut interp, profile);
    }
    interp.set_auto_declare(profile.syntax.indent_based);

    let mut env = interp.create_environment();
    install_capture_builtins(&mut env, print_id, println_id, &localized);

    match stage {
        Stage::BareExpr { expr, .. } => interp.eval_expr(&expr, &mut env).map(Some),
        Stage::BareStmt { stmt, .. } => interp.exec_stmt(&stmt, &mut env).map(Some),
        Stage::Program(program) => {
            interp.exec_program(&program, &mut env)?;
            // Interpreter::run()과 동일한 엔트리 의미론 — async main의
            // Task await, sync main의 Task 결과 await, drain_tasks,
            // Return/Throw 회수를 invoke_entry가 공유한다.
            interp.invoke_entry(&mut env)?;
            Ok(None)
        }
        Stage::LexFailed(_) | Stage::ParseFailed { .. } => {
            unreachable!("execute called on a non-executable stage")
        }
    }
}

/// Register profile-localized builtin aliases (출력 → print, 表示 → println,
/// ...) on the interpreter. Shared by the program path here and co-cli's
/// `build_interpreter`.
pub fn add_profile_aliases(interp: &mut Interpreter, profile: &LanguageProfile) {
    for (localized_name, builtin) in &profile.natural.functions {
        let canonical = match builtin {
            BuiltinId::Print => "print",
            BuiltinId::Println => "println",
            BuiltinId::Input => "input",
            BuiltinId::Len => "len",
            BuiltinId::ToInt => "int",
            BuiltinId::ToFloat => "float",
            BuiltinId::ToString => "str",
            BuiltinId::ToBool => "bool",
            BuiltinId::Abs => "abs",
            BuiltinId::Min => "min",
            BuiltinId::Max => "max",
            BuiltinId::Sqrt => "sqrt",
            BuiltinId::Pow => "pow",
            BuiltinId::Floor => "floor",
            BuiltinId::Ceil => "ceil",
            BuiltinId::Round => "round",
            BuiltinId::Trunc => "trunc",
            BuiltinId::Exp => "exp",
            BuiltinId::Ln => "ln",
            BuiltinId::Log2 => "log2",
            BuiltinId::Log10 => "log10",
            BuiltinId::Sin => "sin",
            BuiltinId::Cos => "cos",
            _ => continue,
        };
        interp.add_builtin_alias(localized_name, canonical);
    }
    // 파일 IO 20종 — 컬렉션/수학과 달리 별칭만으로 존재하는 빌트인
    // (canonical = 파일 전용 기능). 인터프리터·VM·LLVM·C 전 백엔드의
    // 이름 테이블과 동일한 캐노니컬 이름.
    for (localized_name, builtin) in &profile.natural.functions {
        let canonical = match builtin {
            BuiltinId::ReadFile => "read_file",
            BuiltinId::WriteFile => "write_file",
            BuiltinId::AppendFile => "append_file",
            BuiltinId::RemoveFile => "remove_file",
            BuiltinId::FileExists => "file_exists",
            BuiltinId::FileSize => "file_size",
            BuiltinId::ReadLines => "read_lines",
            BuiltinId::WriteLines => "write_lines",
            BuiltinId::CopyFile => "copy_file",
            BuiltinId::ListDir => "list_dir",
            BuiltinId::MakeDir => "make_dir",
            BuiltinId::RemoveDir => "remove_dir",
            BuiltinId::RenameFile => "rename_file",
            BuiltinId::CurrentDir => "current_dir",
            BuiltinId::PathJoin => "path_join",
            BuiltinId::BaseName => "base_name",
            BuiltinId::DirName => "dir_name",
            BuiltinId::IsLink => "is_link",
            BuiltinId::IsDir => "is_dir",
            BuiltinId::IsFile => "is_file",
            _ => continue,
        };
        interp.add_builtin_alias(localized_name, canonical);
    }
}

// ---------------------------------------------------------------------------
// Output capture builtins
// ---------------------------------------------------------------------------

thread_local! {
    static CAPTURED: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Take the captured output, leaving the buffer empty.
pub fn capture_take() -> String {
    CAPTURED.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

/// Clear the captured output without taking it.
pub fn capture_clear() {
    CAPTURED.with(|c| c.borrow_mut().clear());
}

fn capture_append(args: &[Value]) {
    CAPTURED.with(|c| {
        let mut buf = c.borrow_mut();
        for arg in args {
            buf.push_str(&arg.display());
        }
    });
}

/// Append a bare value's display form to the captured output (used by hosts
/// for non-`Unit` REPL results).
pub fn capture_append_value(value: &Value) {
    CAPTURED.with(|c| c.borrow_mut().push_str(&value.display()));
}

fn builtin_print_capture(args: Vec<Value>) -> Result<Value, RuntimeError> {
    capture_append(&args);
    Ok(Value::Unit)
}

fn builtin_println_capture(args: Vec<Value>) -> Result<Value, RuntimeError> {
    capture_append(&args);
    CAPTURED.with(|c| c.borrow_mut().push('\n'));
    Ok(Value::Unit)
}

/// Override the environment's global `print`/`println` builtins (and any
/// localized aliases declared in the profile) with the capture
/// implementations above.
pub fn install_capture_builtins(
    env: &mut Environment,
    print_id: SymbolId,
    println_id: SymbolId,
    localized: &[(SymbolId, bool)],
) {
    env.insert_builtin(
        print_id,
        Value::BuiltinFunction {
            name: "print",
            arity: 1,
            func: builtin_print_capture,
        },
    );
    env.insert_builtin(
        println_id,
        Value::BuiltinFunction {
            name: "println",
            arity: 1,
            func: builtin_println_capture,
        },
    );
    for (id, is_println) in localized {
        let value = if *is_println {
            Value::BuiltinFunction {
                name: "println",
                arity: 1,
                func: builtin_println_capture,
            }
        } else {
            Value::BuiltinFunction {
                name: "print",
                arity: 1,
                func: builtin_print_capture,
            }
        };
        env.insert_builtin(*id, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use co_udl::LanguageProfile;

    fn profile() -> LanguageProfile {
        LanguageProfile::english_rust()
    }

    #[test]
    fn program_with_main_runs_entry() {
        let prep = prepare_source("fn main() { print(\"hi\"); }", FileId::new(0), &profile());
        assert!(matches!(prep.stage, Stage::Program(_)));
        let result = execute(prep, &profile(), false).unwrap();
        assert!(result.is_none());
        assert_eq!(capture_take(), "hi");
    }

    #[test]
    fn bare_expression_is_returned_for_display() {
        let prep = prepare_source("1 + 2", FileId::new(0), &profile());
        assert!(matches!(prep.stage, Stage::BareExpr { .. }));
        let value = execute(prep, &profile(), false).unwrap().unwrap();
        assert!(!matches!(value, Value::Unit));
        capture_clear();
    }

    #[test]
    fn lex_error_surfaces_as_lex_failed() {
        let prep = prepare_source("\"unterminated", FileId::new(0), &profile());
        assert!(matches!(prep.stage, Stage::LexFailed(_)));
    }

    #[test]
    fn empty_program_without_bare_is_parse_failed() {
        // Whitespace/comment-only input parses to an empty program and has
        // no bare expression/statement fallback.
        let prep = prepare_source("// nothing here\n", FileId::new(0), &profile());
        assert!(matches!(
            prep.stage,
            Stage::ParseFailed {
                program_error: false
            }
        ));
    }
}
