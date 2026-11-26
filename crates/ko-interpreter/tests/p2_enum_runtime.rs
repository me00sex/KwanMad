//! enum 런타임 회귀 테스트(P2-8: 생성·매치·필드 접근).

fn run(src: &str) -> Result<ko_interpreter::Value, ko_interpreter::RuntimeError> {
    let mut symbols = ko_symbol::SymbolTable::new();
    let tokens = ko_lexer::tokenize(
        src,
        ko_source::FileId::new(0),
        &ko_udl::LanguageProfile::english_rust(),
        &mut symbols,
    );
    let parser = ko_parser::Parser::new();
    let program = parser
        .parse_program(
            &tokens.0,
            &ko_udl::LanguageProfile::english_rust(),
            &mut symbols,
        )
        .expect("parse should succeed");
    let mut interp = ko_interpreter::Interpreter::with_symbols(symbols);
    let mut env = interp.create_environment();
    interp.exec_program(&program, &mut env)?;
    interp.call_entry("main", &mut env)
}

/// 필드 없는 enum 변형 생성 — `Color::Green`
#[test]
fn enum_unit_variant_creation() {
    let v = run("enum Color { Red, Green, Blue }\n\
         fn main() -> Int {\n\
             let c = Color::Green;\n\
             return 0;\n\
         }\n")
    .unwrap();
    assert_eq!(v, ko_interpreter::Value::Int(0));
}

/// 필드 있는 enum 변형 생성 — `Color::Rgb(255, 0, 0)`
#[test]
fn enum_tuple_variant_creation() {
    let v = run("enum Color { Rgb(Int, Int, Int) }\n\
         fn main() -> Int {\n\
             let c = Color::Rgb(255, 0, 0);\n\
             return 0;\n\
         }\n")
    .unwrap();
    assert_eq!(v, ko_interpreter::Value::Int(0));
}

/// match에서 enum 변형 패턴 매칭 — `Color::Green`을 패턴으로 사용
#[test]
fn enum_match_unit_variant() {
    let v = run("enum Color { Red, Green, Blue }\n\
         fn describe(c: Color) -> Int {\n\
             match c {\n\
                 Color::Red => { return 1; }\n\
                 Color::Green => { return 2; }\n\
                 Color::Blue => { return 3; }\n\
             }\n\
         }\n\
         fn main() -> Int {\n\
             return describe(Color::Green);\n\
         }\n")
    .unwrap();
    assert_eq!(v, ko_interpreter::Value::Int(2));
}

/// match에서 필드 바인딩이 있는 enum 변형 매칭
#[test]
fn enum_match_tuple_variant_with_binding() {
    let v = run("enum Color { Rgb(Int, Int, Int) }\n\
         fn red_value(c: Color) -> Int {\n\
             match c {\n\
                 Color::Rgb(r, g, b) => { return r; }\n\
             }\n\
         }\n\
         fn main() -> Int {\n\
             return red_value(Color::Rgb(42, 0, 0));\n\
         }\n")
    .unwrap();
    assert_eq!(v, ko_interpreter::Value::Int(42));
}

/// enum 변형 필드에 인덱스로 접근 — `color.0`
#[test]
fn enum_field_access_by_index() {
    let v = run("enum Point { XY(Int, Int) }\n\
         fn main() -> Int {\n\
             let p = Point::XY(10, 20);\n\
             return p.0 + p.1;\n\
         }\n")
    .unwrap();
    assert_eq!(v, ko_interpreter::Value::Int(30));
}

/// enum 변형의 `.len()` 메서드
#[test]
fn enum_variant_len_method() {
    let v = run("enum Triplet { T(Int, Int, Int) }\n\
         fn main() -> Int {\n\
             let t = Triplet::T(1, 2, 3);\n\
             return t.len();\n\
         }\n")
    .unwrap();
    assert_eq!(v, ko_interpreter::Value::Int(3));
}

/// enum 변형의 `.get(idx)` 메서드
#[test]
fn enum_variant_get_method() {
    let v = run("enum Pair { P(Int, Int) }\n\
         fn main() -> Int {\n\
             let p = Pair::P(10, 20);\n\
             return p.get(1);\n\
         }\n")
    .unwrap();
    assert_eq!(v, ko_interpreter::Value::Int(20));
}

/// 필드 없는 enum 변형의 `.len()`은 0
#[test]
fn enum_unit_variant_len_is_zero() {
    let v = run("enum Dir { North, South }\n\
         fn main() -> Int {\n\
             return Dir::North.len();\n\
         }\n")
    .unwrap();
    assert_eq!(v, ko_interpreter::Value::Int(0));
}
