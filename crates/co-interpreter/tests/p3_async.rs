//! async/await P0 회귀 테스트 — 세그먼트 desugar + 태스크 스케줄러.
//! `await`는 최상위 문장에서 Task를 만들고, 세그먼트 함수 체인이
//! suspend/resume을 표현한다. 비-Task 값의 await는 eager로 즉시 반환.

use co_interpreter::{Interpreter, RuntimeError, Value};
use co_symbol::SymbolTable;
use co_udl::LanguageProfile;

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
fn async_fn_returns_task_value() {
    // async fn 호출 자체는 Task를 반환 — 본문은 아직 실행되지 않는다.
    let v = run_main(
        "async fn f() -> Int {\n    return 1;\n}\nfn main() -> Int {\n    let t = f();\n    return await t;\n}\n",
    );
    assert_eq!(v, Value::Int(1));
}

#[test]
fn await_completes_async_chain() {
    let v = run_main(
        "async fn a() -> Int {\n    return 20;\n}\nasync fn b() -> Int {\n    let x = await a();\n    let y = await a();\n    return x + y;\n}\nfn main() -> Int {\n    return await b();\n}\n",
    );
    assert_eq!(v, Value::Int(40));
}

#[test]
fn await_carries_locals_across_segments() {
    // await 이전에 바인딩된 let들이 후속 세그먼트로 전달되어야 한다.
    let v = run_main(
        "async fn f() -> Int {\n    let base = 100;\n    let x = await g();\n    let y = x + base;\n    let z = await g();\n    return y + z + base;\n}\nasync fn g() -> Int {\n    return 1;\n}\nfn main() -> Int {\n    return await f();\n}\n",
    );
    // x=1, y=101, z=1 → 101+1+100 = 202
    assert_eq!(v, Value::Int(202));
}

#[test]
fn recursive_async_fn() {
    let v = run_main(
        "async fn countdown(n: Int) -> Int {\n    if n == 0 {\n        return 0;\n    }\n    let r = await countdown(n - 1);\n    return r + 1;\n}\nfn main() -> Int {\n    return await countdown(5);\n}\n",
    );
    assert_eq!(v, Value::Int(5));
}

#[test]
fn return_await_form() {
    let v = run_main(
        "async fn inner() -> Int {\n    return 7;\n}\nasync fn outer() -> Int {\n    return await inner();\n}\nfn main() -> Int {\n    return await outer();\n}\n",
    );
    assert_eq!(v, Value::Int(7));
}

#[test]
fn await_non_task_is_eager() {
    // Task가 아닌 값의 await는 즉시 평가 — 기존 eager 동작과 호환.
    let v = run_main("fn main() -> Int {\n    let x = await 99;\n    return x;\n}\n");
    assert_eq!(v, Value::Int(99));
}

#[test]
fn await_inside_control_flow_drives_inline() {
    // 최상위가 아닌 await(if 내부)는 desugar 대상이 아니지만
    // await_value가 Task를 인라인으로 완료까지 구동한다.
    let v = run_main(
        "async fn one() -> Int {\n    return 1;\n}\nfn main() -> Int {\n    if true {\n        return await one();\n    }\n    return 0;\n}\n",
    );
    assert_eq!(v, Value::Int(1));
}

#[test]
fn async_fn_error_propagates() {
    let res = run(
        "async fn fail() -> Int {\n    throw \"boom\";\n    return 0;\n}\nfn main() -> Int {\n    return await fail();\n}\n",
    );
    assert!(res.is_err(), "task error should propagate, got {res:?}");
}

#[test]
fn async_main_is_driven_to_completion() {
    let v = run_main(
        "async fn helper() -> Int {\n    return 42;\n}\nasync fn main() -> Int {\n    let x = await helper();\n    return x;\n}\n",
    );
    assert_eq!(v, Value::Int(42));
}

#[test]
fn independent_tasks_interleave() {
    // await되지 않은 태스크도 스케줄러가 round-robin으로 진행한다.
    // a는 b를 기다리는 동안 c가 실행될 수 있어야 한다.
    let v = run_main(
        "async fn b() -> Int {\n    return 10;\n}\nasync fn a() -> Int {\n    let v = await b();\n    return v + 1;\n}\nasync fn c() -> Int {\n    let v = await b();\n    return v + 2;\n}\nfn main() -> Int {\n    let ta = a();\n    let tc = c();\n    return (await ta) + (await tc);\n}\n",
    );
    // a=11, c=12 → 23 (인터리빙 여부와 무관하게 결과는 동일해야 함)
    assert_eq!(v, Value::Int(23));
}

#[test]
fn unawaited_tasks_are_drained() {
    // await 없는 async 호출은 main 종료 후 drain에서 실행된다.
    // (print 부수효과는 검증 불가 — 결과값으로는 드러나지 않으므로
    //  여기서는 drain이 에러 없이 완료됨을 확인한다.)
    let v = run_main(
        "async fn bg() -> Int {\n    return 5;\n}\nfn main() -> Int {\n    bg();\n    return 1;\n}\n",
    );
    assert_eq!(v, Value::Int(1));
}

#[test]
fn for_in_over_channel_stream() {
    // for x in stream(f) — 생산 태스크가 send/close하면 소비 루프가
    // 블로킹 recv로 순회하고 닫힘+소진 시 종료한다.
    let v = run_main(
        "async fn produce(ch) -> Int {\n    send(ch, 1);\n    send(ch, 2);\n    send(ch, 3);\n    close(ch);\n    return 0;\n}\nfn main() -> Int {\n    let sum = 0;\n    for x in stream(produce) {\n        sum = sum + x;\n    }\n    return sum;\n}\n",
    );
    assert_eq!(v, Value::Int(6));
}

#[test]
fn for_in_over_plain_channel_with_break_continue() {
    // 미리 채워진 채널 + break/continue 제어 흐름.
    let v = run_main(
        "fn main() -> Int {\n    let ch = channel();\n    send(ch, 1);\n    send(ch, 2);\n    send(ch, 3);\n    send(ch, 4);\n    close(ch);\n    let sum = 0;\n    for x in ch {\n        if x == 2 {\n            continue;\n        }\n        if x == 4 {\n            break;\n        }\n        sum = sum + x;\n    }\n    return sum;\n}\n",
    );
    // 1 + 3 = 4 (2는 continue, 4는 break로 미포함)
    assert_eq!(v, Value::Int(4));
}

#[test]
fn for_in_channel_empty_closed_is_zero_iterations() {
    let v = run_main(
        "fn main() -> Int {\n    let ch = channel();\n    close(ch);\n    let n = 0;\n    for x in ch {\n        n = n + 1;\n    }\n    return n;\n}\n",
    );
    assert_eq!(v, Value::Int(0));
}

#[test]
fn for_in_channel_unclosed_deadlocks() {
    // 닫지 않은 빈 채널 + 실행할 태스크 없음 → 데드락 오류
    // (무한 블록 대신 명시 오류 — await recv와 동일 의미론).
    let res = run(
        "fn main() -> Int {\n    let ch = channel();\n    for x in ch {\n    }\n    return 0;\n}\n",
    );
    assert!(res.is_err(), "expected deadlock error, got {res:?}");
}
