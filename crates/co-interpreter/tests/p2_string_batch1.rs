//! 문자열 배치1 — char_at/substring(=sub 별칭) 회귀 테스트.
//! 규약: char 기반 인덱스, char_at은 리스트 음수 인덱스와 동일 규칙,
//! substring은 sub와 동일 (start, end) 배타적 구간.

use co_interpreter::RuntimeError as RE;
use co_interpreter::Value;
use co_symbol::SymbolTable;
use co_udl::LanguageProfile;

fn run(src: &str) -> Result<Value, RE> {
    let profile = LanguageProfile::english_rust();
    let mut symbols = SymbolTable::new();
    let (tokens, lex_errors) =
        co_lexer::tokenize(src, co_source::FileId::new(0), &profile, &mut symbols);
    assert!(lex_errors.is_empty(), "lex errors: {lex_errors:?}");
    let program = co_parser::Parser::new()
        .parse_program(&tokens, &profile, &mut symbols)
        .expect("parse");
    let mut interp = co_interpreter::Interpreter::with_symbols(symbols);
    interp.run(&program)
}

fn run_main(src: &str) -> Value {
    run(src).expect("program should run")
}

#[test]
fn char_at_method_basic() {
    let v = run_main("fn main() -> Str {\n    let s = \"한글abc\";\n    return s.char_at(0);\n}\n");
    assert_eq!(v, Value::String("한".into()));
}

#[test]
fn char_at_function_basic() {
    let v = run_main("fn main() -> Str {\n    return char_at(\"한글abc\", 2);\n}\n");
    // 인덱스 2 = 'a' — byte 인덱스였다면 한글 2바이트 안쪽이므로 다른 값.
    assert_eq!(v, Value::String("a".into()));
}

#[test]
fn char_at_negative_index() {
    let v = run_main("fn main() -> Str {\n    return \"한글\".char_at(-1);\n}\n");
    assert_eq!(v, Value::String("글".into()));
}

#[test]
fn char_at_out_of_bounds_is_error() {
    assert!(run("fn main() -> Str {\n    return \"한글\".char_at(2);\n}\n").is_err());
}

#[test]
fn substring_is_sub_alias() {
    let v = run_main(
        "fn main() -> Str {\n    let s = \"안녕하세요\";\n    return substring(s, 1, 3);\n}\n",
    );
    // sub 규약: (start, end) 배타적 — 인덱스 1..3 = "녕하"
    assert_eq!(v, Value::String("녕하".into()));
}

#[test]
fn substring_method_alias() {
    let v = run_main("fn main() -> Str {\n    return \"안녕하세요\".substring(2, 5);\n}\n");
    assert_eq!(v, Value::String("하세요".into()));
}
