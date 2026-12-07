//! 람다/파이프 파싱 회귀 테스트(P2-3, A3). `|x| ...` 람다와 `|>` 파이프가
//! 렉서→파서→인터프리터 전 경로에서 실동작하는지 검증한다.

use co_interpreter::Value;
use co_symbol::SymbolTable;
use co_udl::LanguageProfile;

fn run(src: &str) -> Result<Value, co_interpreter::RuntimeError> {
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
fn lambda_expression_body_calls() {
    // `|x| x * 2` — 단일 식 본문 람다가 값으로 만들어지고 호출된다.
    let v = run_main("fn main() -> Int {\n    let f = |x| x * 2;\n    return f(21);\n}\n");
    assert_eq!(v, Value::Int(42));
}

#[test]
fn lambda_typed_params_and_block_body() {
    // `|x: Int| { ... }` — 타입 어노테이션 매개변수 + 블록 본문(마지막 식 값).
    let v = run_main(
        "fn main() -> Int {\n    let f = |x: Int| { let y = x + 1; y * 10 };\n    return f(3);\n}\n",
    );
    assert_eq!(v, Value::Int(40));
}

#[test]
fn zero_arg_lambda() {
    // `|| expr` — 무인자 람다. `||`는 LOR 토큰 하나로 렉싱된다.
    let v = run_main("fn main() -> Int {\n    let f = || 7;\n    return f();\n}\n");
    assert_eq!(v, Value::Int(7));
}

#[test]
fn lambda_captures_environment() {
    // 클로저 캡처 — 람다 정의 시점 환경의 n을 본문에서 본다.
    let v = run_main(
        "fn main() -> Int {\n    let n = 10;\n    let addn = |x| x + n;\n    return addn(5);\n}\n",
    );
    assert_eq!(v, Value::Int(15));
}

#[test]
fn lambda_multi_params() {
    // 복수 매개변수 `|a, b| a + b`.
    let v =
        run_main("fn main() -> Int {\n    let add = |a, b| a + b;\n    return add(20, 22);\n}\n");
    assert_eq!(v, Value::Int(42));
}

#[test]
fn pipe_into_call() {
    // `x |> f()` → `f(x)`.
    let v = run_main(
        "fn twice(x: Int) -> Int {\n    return x * 2;\n}\n\nfn main() -> Int {\n    return 5 |> twice();\n}\n",
    );
    assert_eq!(v, Value::Int(10));
}

#[test]
fn pipe_chain_folds_left() {
    // 좌결합 체인: (10 |> twice()) |> twice() = 40.
    let v = run_main(
        "fn twice(x: Int) -> Int {\n    return x * 2;\n}\n\nfn main() -> Int {\n    return 10 |> twice() |> twice();\n}\n",
    );
    assert_eq!(v, Value::Int(40));
}

#[test]
fn pipe_preserves_call_arguments() {
    // `x |> add(3)` → `add(x, 3)` — 우변 호출의 기존 인자가 보존된다.
    let v = run_main(
        "fn add(a: Int, b: Int) -> Int {\n    return a + b;\n}\n\nfn main() -> Int {\n    return 5 |> add(3);\n}\n",
    );
    assert_eq!(v, Value::Int(8));
}

#[test]
fn pipe_bare_function_rhs() {
    // `x |> f` — 우변이 호출이 아니면 단일 인자 호출로 접는다.
    let v = run_main(
        "fn twice(x: Int) -> Int {\n    return x * 2;\n}\n\nfn main() -> Int {\n    let t = twice;\n    return 5 |> t;\n}\n",
    );
    assert_eq!(v, Value::Int(10));
}

#[test]
fn pipe_into_lambda() {
    // 파이프와 람다의 결합: `5 |> (|x| x + 1)()`은 아니고,
    // 람다를 let에 담아 우변으로 쓰는 형태.
    let v = run_main("fn main() -> Int {\n    let inc = |x| x + 1;\n    return 5 |> inc;\n}\n");
    assert_eq!(v, Value::Int(6));
}

#[test]
fn lambda_body_stops_before_bitor() {
    // 단일 식 본문은 비트 OR 위에서 멈춘다 — `|x| x + 1` 뒤의 `| b`가
    // 본문에 흡수되지 않고 (람다 호출) | b로 접힌다.
    let v = run_main(
        "fn main() -> Int {\n    let a = 2;\n    let b = 4;\n    let f = |x| x + 1;\n    return f(a) | b;\n}\n",
    );
    // f(2) = 3, 3 | 4 = 7
    assert_eq!(v, Value::Int(7));
}

#[test]
fn bitor_still_parses_as_before() {
    // 람다 지원이 infix 비트 OR를 훼손하지 않는지 확인.
    let v = run_main("fn main() -> Int {\n    return 6 | 3;\n}\n");
    assert_eq!(v, Value::Int(7));
}
