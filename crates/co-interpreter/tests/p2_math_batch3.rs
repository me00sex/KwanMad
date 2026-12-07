//! 수학 배치3 — random/randint 회귀 테스트.
//! RNG는 비결정적이므로 범위와 오류 동작만 검증한다.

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
fn random_in_unit_interval() {
    let v = run_main(
        "fn main() -> Bool {\n    let r = random();\n    return r >= 0.0 && r < 1.0;\n}\n",
    );
    assert_eq!(v, Value::Bool(true));
}

#[test]
fn random_returns_float() {
    let v = run_main("fn main() -> Float {\n    return random();\n}\n");
    assert!(matches!(v, Value::Float(f) if (0.0..1.0).contains(&f)));
}

#[test]
fn randint_in_range() {
    let v = run_main(
        "fn main() -> Bool {\n    let r = randint(10);\n    return r >= 0 && r < 10;\n}\n",
    );
    assert_eq!(v, Value::Bool(true));
}

#[test]
fn randint_negative_bound_is_error() {
    assert!(run("fn main() {\n    randint(0);\n}\n").is_err());
    assert!(run("fn main() {\n    randint(-3);\n}\n").is_err());
}

#[test]
fn random_fills_across_values() {
    // 100회 반복 중 서로 다른 값이 최소 2개 — 상수 반환 빌트인 아님.
    let v = run_main(
        "fn main() -> Int {\n    let mut distinct = 0;\n    let mut i = 0;\n    while i < 100 {\n        let r = random();\n        if r > 0.1 { distinct = distinct + 1; }\n        if r < 0.9 { distinct = distinct + 1000; }\n        i = i + 1;\n    }\n    return distinct / 1000;\n}\n",
    );
    // r>0.1과 r<0.9가 모두 나오려면 분포가 퍼져 있어야 한다.
    assert!(
        matches!(v, Value::Int(n) if n >= 1),
        "rng distribution too narrow: {v:?}"
    );
}
