//! C 백엔드 직접 테스트 — 파서→`emit_c_program`으로 생성 C의 불변식을
//! 검증한다. C 컴파일러 실행 없이 생성 텍스트의 구조적 계약만 본다
//! (컴파일/실행 parity는 co-cli 통합 테스트가 담당).

use std::collections::HashMap;

/// Co 소스 → 생성 C. 파서/렉서를 거친 실제 파이프라인으로 만든다.
fn emit_c(source: &str) -> String {
    let profile = co_udl::LanguageProfile::english_rust();
    let file_id = co_source::FileId::new(0);
    let (lexer_tokens, lexer_errors) = co_lexer::tokenize_lexed(source, file_id, &profile);
    assert!(lexer_errors.is_empty(), "lexer errors: {lexer_errors:?}");
    let mut symbols = co_symbol::SymbolTable::new();
    let tokens: Vec<co_parser::SpannedToken> = lexer_tokens
        .into_iter()
        .map(|t| {
            let span = t.span;
            let tok = t.to_token(&mut symbols);
            co_parser::SpannedToken {
                kind: tok.kind,
                text: tok.text,
                span,
            }
        })
        .collect();
    let parser = co_parser::Parser::with_config(co_parser::ParserConfig {
        block: co_parser::BlockKind::Brace,
        recover: true,
    });
    let program = parser
        .parse_program_spanned(tokens, &profile, &mut symbols)
        .unwrap_or_else(|e| panic!("parse failed: {e}"));
    let aliases: HashMap<String, String> = HashMap::new();
    co_cbackend::emit_c_program(&program, &symbols, &aliases)
        .unwrap_or_else(|e| panic!("emit failed: {e}"))
}

#[test]
fn generated_c_has_runtime_prelude_and_main() {
    let c = emit_c("fn main() -> Int {\n    let x: Int = 2 + 3;\n    return x;\n}\n");
    assert!(c.contains("#include <stdio.h>"), "missing prelude includes");
    assert!(c.contains("typedef long long i64;"), "missing i64 typedef");
    assert!(c.contains("int main("), "no main: {c}");
    // 닫는 중괄호 균형 — 생성 C가 항상 컴파일 가능한 1차 방어선.
    assert_eq!(
        c.matches('{').count(),
        c.matches('}').count(),
        "unbalanced braces in generated C"
    );
}

#[test]
fn string_literals_never_leak_raw_quotes_or_newlines() {
    let c = emit_c(
        "fn main() -> Int {\n    print(\"quote\\\" and newline\\n and backslash\\\\\");\n    return 0;\n}\n",
    );
    // c_string은 `"`/`\`/제어문자를 이스케이프한다 — 벗겨진 원문이
    // 생성 C로 새면 컴파일이 깨진다.
    assert!(c.contains("\\\""), "escaped quote missing: {c}");
    assert!(c.contains("\\n"), "escaped newline missing: {c}");
    assert!(c.contains("\\\\"), "escaped backslash missing: {c}");
}

#[test]
fn multibyte_string_literal_survives_roundtrip() {
    let c = emit_c("fn main() -> Int {\n    print(\"한글 🎉 test\");\n    return 0;\n}\n");
    assert!(c.contains("한글 🎉 test"), "multibyte literal lost: {c}");
    // 멀티바이트 바이트열이 이스케이프 시퀀스와 결합해 잘리지 않는다.
    assert_eq!(
        c.matches('{').count(),
        c.matches('}').count(),
        "unbalanced braces with multibyte literal"
    );
}

#[test]
fn division_goes_through_checked_runtime_helper() {
    let c = emit_c("fn main() -> Int {\n    print(1 / 2);\n    return 0;\n}\n");
    // 0 나눗셈이 C 직접 연산(SIGFPE)이 아니라 런타임 헬퍼로 검사된다.
    assert!(
        c.contains("co_idiv"),
        "division bypassed checked helper: {c}"
    );
}
