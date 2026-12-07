//! 메서드 디스패치·상위함수 빌트인 회귀 테스트(P2). 문자열/리스트/맵
//! 메서드와 map/filter/reduce가 인터프리터에서 실동작하는지 검증한다.

use co_interpreter::Value;
use co_symbol::SymbolTable;
use co_udl::LanguageProfile;

fn run(src: &str) -> Result<Value, RuntimeError2> {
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

use co_interpreter::RuntimeError as RuntimeError2;

fn run_main(src: &str) -> Value {
    run(src).expect("program should run")
}

#[test]
fn string_methods_work() {
    let v = run_main(
        "fn main() -> Int {\n    let s = \"Hello\";\n    let up = s.upper();\n    if up == \"HELLO\" {\n        return 1;\n    }\n    return 0;\n}\n",
    );
    assert_eq!(v, Value::Int(1));
}

#[test]
fn string_split_join_and_len() {
    let v = run_main(
        "fn main() -> Int {\n    let parts = \"a,b,c\".split(\",\");\n    return len(parts) + len(parts.join(\"-\"));\n}\n",
    );
    // len(parts)=3, join="a-b-c" 길이 5 → 8
    assert_eq!(v, Value::Int(8));
}

#[test]
fn string_find_replace_starts_with() {
    let v = run_main(
        "fn main() -> Int {\n    let s = \"banana\";\n    let f = s.find(\"na\");\n    let r = s.replace(\"na\", \"NA\");\n    let st = if s.starts_with(\"ban\") { 1 } else { 0 };\n    return f + len(r) + st;\n}\n",
    );
    // find("na")=2, r="baNANA" 길이 6, st=1 → 9
    assert_eq!(v, Value::Int(9));
}

#[test]
fn literal_receiver_method_call_parses() {
    // 리터럴 수신자 — parse_nud postfix 적용 전에는 파싱 불가였다.
    let v = run_main("fn main() -> Int {\n    return \"ab\".upper().len();\n}\n");
    assert_eq!(v, Value::Int(2));
}

#[test]
fn list_methods_contains_index_of_reverse_sort() {
    let v = run_main(
        "fn main() -> Int {\n    let xs = [3, 1, 2];\n    let c = if xs.contains(2) { 1 } else { 0 };\n    let i = xs.index_of(3);\n    let rev = xs.reverse();\n    let sorted = xs.sort();\n    return c + i + rev[0] + sorted[0];\n}\n",
    );
    // c=1, i=0(3은 인덱스 0), rev[0]=2, sorted[0]=1 → 4
    assert_eq!(v, Value::Int(4));
}

#[test]
fn list_push_mutates_via_method() {
    // Path 수신자 메서드 변형 — 원본 갱신(인덱스 대입과 동일 규칙).
    let v = run_main(
        "fn main() -> Int {\n    let mut xs = [1];\n    xs.push(2);\n    xs.push(3);\n    return len(xs);\n}\n",
    );
    assert_eq!(v, Value::Int(3));
}

#[test]
fn map_methods_keys_has_remove() {
    let v = run_main(
        "fn main() -> Int {\n    let mut m = {\"a\": 1, \"b\": 2};\n    let ks = m.keys();\n    let has = if m.has(\"a\") { 1 } else { 0 };\n    m.remove(\"a\");\n    return len(ks) + has + m.len();\n}\n",
    );
    // keys=2, has=1, remove 후 len=1 → 4
    assert_eq!(v, Value::Int(4));
}

#[test]
fn map_field_call_falls_back_to_closure() {
    // 메서드가 아닌 필드-콜러블 호출(맵에 담긴 함수)은 기존 의미론 유지.
    let v = run_main("fn main() -> Int {\n    let m = {\"f\": 5};\n    return m[\"f\"];\n}\n");
    assert_eq!(v, Value::Int(5));
}

#[test]
fn higher_order_map_filter_reduce() {
    let v = run_main(
        "fn double(x: Int) -> Int {\n    return x * 2;\n}\n\nfn is_even(x: Int) -> Bool {\n    return x % 2 == 0;\n}\n\nfn add(a: Int, b: Int) -> Int {\n    return a + b;\n}\n\nfn main() -> Int {\n    let xs = [1, 2, 3, 4];\n    let doubled = map(xs, double);\n    let evens = filter(xs, is_even);\n    let total = reduce(xs, add, 0);\n    return len(doubled) + len(evens) + total;\n}\n",
    );
    // doubled=4, evens=2, total=10 → 16
    assert_eq!(v, Value::Int(16));
}

#[test]
fn unknown_method_falls_back_then_errors() {
    // 존재하지 않는 메서드는 UnknownMethod → 필드 폴백 → 오류.
    let err = run("fn main() -> Int {\n    let s = \"x\";\n    return s.nope();\n}\n");
    assert!(err.is_err());
}
