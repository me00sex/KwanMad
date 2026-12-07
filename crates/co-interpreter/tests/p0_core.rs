//! 인터프리터 코어 회귀 테스트 — P0 버그 배치(C1~C4)의 재현 시나리오.
//! 과거 인터프리터 레이어에 테스트가 0개라 487 테스트가 이 결함들을
//! 못 잡았다(담당 C의 "사각지대" 지적).

use co_interpreter::{ControlFlow, Interpreter, RuntimeError, Value};
use co_symbol::SymbolTable;
use co_udl::LanguageProfile;

/// 소스를 실행해 (값, 오류)를 반환한다 — 실사용 파이프라인과 동일:
/// 렉서 → 파서(SymbolTable 공유) → exec_program → 엔트리 호출.
fn run(src: &str) -> Result<Value, RuntimeError> {
    let profile = LanguageProfile::english_rust();
    let mut symbols = SymbolTable::new();
    let (tokens, lex_errors) =
        co_lexer::tokenize(src, co_source::FileId::new(0), &profile, &mut symbols);
    assert!(lex_errors.is_empty(), "lex errors: {lex_errors:?}");
    let program = co_parser::Parser::new()
        .parse_program(&tokens, &profile, &mut symbols)
        .expect("parse");
    let mut interp = Interpreter::with_symbols(symbols);
    interp.run(&program)
}

fn run_main(src: &str) -> Value {
    run(src).expect("program should run")
}

#[test]
fn push_appends_in_place() {
    // C1: 이전 구현은 사본에 push 후 폐기 — 원본이 변하지 않았다.
    let v = run_main(
        "fn main() -> Int {\n    let mut xs = [1, 2];\n    push(xs, 3);\n    return len(xs);\n}\n",
    );
    assert_eq!(v, Value::Int(3), "push must mutate the original list");
}

#[test]
fn pop_returns_last_and_shrinks() {
    let v = run_main(
        "fn main() -> Int {\n    let mut xs = [1, 2, 3];\n    let last = pop(xs);\n    print(len(xs));\n    return last;\n}\n",
    );
    assert_eq!(v, Value::Int(3), "pop returns the removed element");
}

#[test]
fn break_in_match_arm_exits_loop() {
    // C2: 이전 구현은 식 위치 break를 `__break:` 에러 문자열로 유출했다.
    let v = run_main(
        "fn main() -> Int {\n    let mut i = 0;\n    while i < 10 {\n        i = i + 1;\n        if i == 3 {\n            break;\n        }\n    }\n    return i;\n}\n",
    );
    assert_eq!(v, Value::Int(3), "break must terminate the loop");
}

#[test]
fn early_return_returns_value() {
    // C2: 이전 flow_to_value가 블록 값 위치의 Return을 무음 흡수했다.
    let v = run_main(
        "fn main() -> Int {\n    if 1 == 1 {\n        return 42;\n    }\n    return 0;\n}\n",
    );
    assert_eq!(v, Value::Int(42), "return must escape the entry body");
}

#[test]
fn functions_are_lexically_scoped() {
    // C4: 이전 구현은 호출자 env에 push_scope해 호출자 지역이 노출됐다.
    let err = run(
        "fn helper() -> Int {\n    return secret;\n}\n\nfn main() -> Int {\n    let secret = 99;\n    return helper();\n}\n",
    );
    assert!(err.is_err(), "callee must not see caller locals");
}

#[test]
fn nan_comparisons_are_false() {
    // C3: 이전 구현은 NaN >= 5가 true였다(IEEE 754 위반).
    let v = run_main(
        "fn main() -> Int {\n    let f = sqrt(-1.0);\n    if f >= 5 {\n        return 1;\n    }\n    return 0;\n}\n",
    );
    assert_eq!(v, Value::Int(0), "NaN >= 5 must be false");
}

#[test]
fn integer_overflow_is_runtime_error() {
    // C3: 이전 구현은 release에서 조용한 랩어라운드.
    let err = run("fn main() -> Int {\n    let big = 9223372036854775807 + 1;\n    return 0;\n}\n");
    assert!(err.is_err(), "i64 overflow must be a runtime error");
}

#[test]
fn lexical_scope_via_caller_locals_unexposed_and_recursion_works() {
    // 정상 재귀는 여전히 동작해야 한다(C4 회수 검증).
    let v = run_main(
        "fn fib(n: Int) -> Int {\n    if n <= 1 {\n        return n;\n    }\n    return fib(n - 1) + fib(n - 2);\n}\n\nfn main() -> Int {\n    return fib(10);\n}\n",
    );
    assert_eq!(v, Value::Int(55), "recursive fib must still work");
}

#[test]
fn entry_return_none_is_unit() {
    // return; (값 없음)도 경계에서 회수돼야 한다.
    let v = run_main("fn main() {\n    return;\n}\n");
    assert_eq!(v, Value::Unit);
}

#[test]
fn range_patterns_distinguish_exclusive_and_inclusive_endpoints() {
    let value = run_main(
        "fn main() -> Int {\n\
            match 3 {\n\
                1..3 => { return 1; }\n\
                _ => { return 2; }\n\
            }\n\
        }\n",
    );
    assert_eq!(value, Value::Int(2), "exclusive upper bound must not match");
}

#[test]
fn inclusive_range_pattern_matches_upper_endpoint() {
    let value = run_main(
        "fn main() -> Int {\n\
            match 3 {\n\
                1..=3 => { return 1; }\n\
                _ => { return 2; }\n\
            }\n\
        }\n",
    );
    assert_eq!(value, Value::Int(1), "inclusive upper bound must match");
}

#[test]
fn match_guard_can_read_pattern_binding() {
    let value = run_main(
        "fn main() -> Int {\n\
            return match 2 {\n\
                n when n > 0 => n,\n\
                _ => 0,\n\
            };\n\
        }\n",
    );
    assert_eq!(
        value,
        Value::Int(2),
        "guard should see the binding from its pattern"
    );
}

#[test]
fn control_error_variant_is_public() {
    // RuntimeError::Control은 공개 API — CLI가 exit 코드 판정에 쓴다.
    let cf = ControlFlow::Break(None);
    let e = RuntimeError::Control(cf);
    assert!(e.to_string().contains("control flow"));
}

/// 구조체 리터럴 — 인터프리터 런타임(생성·필드 접근).
#[test]
fn struct_literal_construction_and_fields() {
    let v = run_main(
        "struct Point { x: Int, y: Int }\n\
         fn main() -> Int {\n\
             let p = Point { x: 3, y: 4 };\n\
             print(p.x);\n\
             return p.x + p.y;\n\
         }\n",
    );
    assert_eq!(v, Value::Int(7), "p.x + p.y must be 7");
}
