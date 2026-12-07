//! 컬렉션 배치2 — concat/mean/remove_at 회귀 테스트.
//! concat: List+List / String+String. mean: 빈 리스트 오류. remove_at: 음수 인덱스.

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
fn concat_lists() {
    let v = run_main(
        "fn main() -> Int {\n    let a = [1, 2];\n    let b = [3];\n    let c = concat(a, b);\n    return len(c) * 10 + c[2];\n}\n",
    );
    // len=3, c[2]=3 → 33. 원본 불변 확인 포함(len(a)는 테스트에서 별도 확인)
    assert_eq!(v, Value::Int(33));
}

#[test]
fn concat_does_not_mutate_source() {
    let v = run_main(
        "fn main() -> Int {\n    let a = [1];\n    let c = concat(a, [2]);\n    return len(c) * 10 + len(a);\n}\n",
    );
    assert_eq!(v, Value::Int(21));
}

#[test]
fn concat_strings() {
    let v = run_main("fn main() -> Str {\n    return concat(\"한\", \"글\");\n}\n");
    assert_eq!(v, Value::String("한글".into()));
}

#[test]
fn concat_type_mismatch_is_error() {
    assert!(run("fn main() {\n    concat([1], \"a\");\n}\n").is_err());
}

#[test]
fn mean_ints_and_floats() {
    let v = run_main("fn main() -> Float {\n    return mean([1, 2, 3]);\n}\n");
    assert_eq!(v, Value::Float(2.0));
    let v = run_main("fn main() -> Float {\n    return mean([1.5, 2.5]);\n}\n");
    assert_eq!(v, Value::Float(2.0));
}

#[test]
fn mean_empty_is_error() {
    assert!(run("fn main() {\n    mean([]);\n}\n").is_err());
}

#[test]
fn remove_at_basic() {
    let v = run_main(
        "fn main() -> Int {\n    let xs = [10, 20, 30];\n    let ys = remove_at(xs, 1);\n    return len(ys) * 100 + ys[1];\n}\n",
    );
    // len=2, ys[1]=30 → 230
    assert_eq!(v, Value::Int(230));
}

#[test]
fn remove_at_negative_index() {
    let v = run_main(
        "fn main() -> Int {\n    let ys = remove_at([10, 20, 30], -1);\n    return ys[0] * 10 + ys[1];\n}\n",
    );
    // [10, 20] → 10*10+20 = 120
    assert_eq!(v, Value::Int(120));
}

#[test]
fn remove_at_oob_is_error() {
    assert!(run("fn main() {\n    remove_at([1], 5);\n}\n").is_err());
}

#[test]
fn method_form_concat_mean_remove_at() {
    // 메서드 형태 통일 — xs.concat(o) / xs.mean() / xs.remove_at(i).
    let v = run_main(
        "fn main() -> Int {\n    let c = [1, 2].concat([3]);\n    return c[2] * 10 + len(c);\n}\n",
    );
    // c = [1,2,3] → c[2]=3, len=3 → 33
    assert_eq!(v, Value::Int(33));
    let v = run_main("fn main() -> Float {\n    return [2, 4].mean();\n}\n");
    assert_eq!(v, Value::Float(3.0));
    let v = run_main(
        "fn main() -> Int {\n    let ys = [10, 20, 30].remove_at(-1);\n    return ys[0] * 10 + ys[1];\n}\n",
    );
    // [10, 20] → 10*10+20 = 120
    assert_eq!(v, Value::Int(120));
}
