//! try/catch/throw 회귀 테스트(P2 예외 시스템).

use ko_interpreter::RuntimeError as RE;
use ko_interpreter::Value;
use ko_symbol::SymbolTable;
use ko_udl::LanguageProfile;

fn run(src: &str) -> Result<Value, RE> {
    // 내부 실행 로직 — 실패 사례 검증에도 재사용한다.
    let profile = LanguageProfile::english_rust();
    let mut symbols = SymbolTable::new();
    let (tokens, lex_errors) =
        ko_lexer::tokenize(src, ko_source::FileId::new(0), &profile, &mut symbols);
    assert!(lex_errors.is_empty(), "lex errors: {lex_errors:?}");
    let program = ko_parser::Parser::new()
        .parse_program(&tokens, &profile, &mut symbols)
        .expect("parse");
    let mut interp = ko_interpreter::Interpreter::with_symbols(symbols);
    interp.run(&program)
}

fn run_main(src: &str) -> Value {
    run(src).expect("program should run")
}

#[test]
fn runtime_error_is_caught() {
    // 1/0 같은 런타임 오류도 catch된다(오류 메시지가 e로 바인딩).
    let v = run_main(
        "fn main() -> Int {\n    try {\n        let x = 1 / 0;\n        return 1;\n    } catch e {\n        return 2;\n    }\n}\n",
    );
    assert_eq!(v, Value::Int(2));
}

#[test]
fn thrown_value_travels_and_is_caught() {
    // throw 값이 함수 경계를 넘어 catch 패턴에 바인딩된다.
    let v = run_main(
        "fn risky() -> Int {\n    throw 42;\n}\n\nfn main() -> Int {\n    try {\n        risky();\n        return 0;\n    } catch e {\n        return e;\n    }\n}\n",
    );
    assert_eq!(v, Value::Int(42));
}

#[test]
fn try_value_is_body_value_when_no_throw() {
    // throw가 없으면 try 식의 값은 본문 마지막 값이다.
    let v = run_main(
        "fn main() -> Int {\n    return try {\n        7\n    } catch e {\n        0\n    };\n}\n",
    );
    assert_eq!(v, Value::Int(7));
}

#[test]
fn uncaught_throw_is_runtime_error() {
    let err = run("fn main() -> Int {\n    throw \"boom\";\n}\n");
    assert!(err.is_err(), "uncaught throw must be an error");
    assert!(err.unwrap_err().to_string().contains("uncaught"));
}

#[test]
fn catch_without_binding_catches_too() {
    let v = run_main(
        "fn main() -> Int {\n    try {\n        throw 9;\n        return 1;\n    } catch {\n        return 2;\n    }\n}\n",
    );
    assert_eq!(v, Value::Int(2));
}
#[test]
fn catch_literal_pattern_filters_and_mismatch_propagates() {
    // 매칭되는 리터럴 패턴은 잡고, 불일치 패턴은 예외를 재전파한다.
    let v = run_main(
        "fn main() -> Int {\n    try {\n        throw 42;\n    } catch 42 {\n        return 1;\n    }\n}\n",
    );
    assert_eq!(v, Value::Int(1));

    let err = run(
        "fn main() -> Int {\n    try {\n        throw 7;\n    } catch 1 | 2 {\n        return 1;\n    }\n}\n",
    );
    assert!(
        err.is_err(),
        "non-matching catch pattern must propagate the throw"
    );
}
