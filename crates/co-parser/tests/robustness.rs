//! 파서 강건성 프로퍼티 테스트 — 임의 입력(유니코드·제어문자 포함)에서
//! 렉서/파서가 **절대 패닉하지 않는다**는 불변식을 검증한다.
//!
//! 문법 정확성은 src 단위 테스트와 co-cli 통합 테스트가 담당하고, 여기서는
//! "어떤 바이트열을 넣어도 Ok 또는 Err로 정직하게 반환된다"만 본다.
//! fuzzing의 in-process 하위집합 — 실제 fuzz target(cargo-fuzz) 도입 전까지
//! CI에서 매 커밋마다 이 불변식을 지킨다.

use co_parser::{Parser, ParserConfig};
use co_source::FileId;
use co_udl::LanguageProfile;

/// 렉싱+파싱 — 패닉하면 프로퍼티 실패.
fn tokenize_and_parse(src: &str) {
    let profile = LanguageProfile::english_rust();
    let (tokens, errors) = co_lexer::tokenize_lexed(src, FileId::new(0), &profile);
    let _ = errors; // 렉서 오류는 진단 대상이지 패닉이 아니다.
    let mut symbols = co_symbol::SymbolTable::new();
    let tokens: Vec<SpannedToken> = tokens
        .into_iter()
        .map(|t| {
            let span = t.span;
            let tok = t.to_token(&mut symbols);
            SpannedToken {
                kind: tok.kind,
                text: tok.text,
                span,
            }
        })
        .collect();
    let parser = Parser::with_config(ParserConfig {
        block: BlockKind::Brace,
        recover: true,
    });
    let _ = parser.parse_program_spanned(tokens, &profile, &mut symbols);
}

use co_parser::{BlockKind, SpannedToken};

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(256))]

    /// 임의 문자열 — 렉서/파서 패닉 금지.
    #[test]
    fn parse_never_panics_on_arbitrary_text(src in ".*") {
        tokenize_and_parse(&src);
    }

    /// 전 유니코드 문자(제어문자·한글·이모지 포함) 혼합 — 멀티바이트
    /// 경계 처리가 패닉하지 않는지.
    #[test]
    fn parse_never_panics_on_full_unicode(
        chars in proptest::collection::vec(proptest::arbitrary::any::<char>(), 0..64),
    ) {
        let src: String = chars.into_iter().collect();
        tokenize_and_parse(&src);
    }

    /// 문자열 리터럴 컨텍스트에 이스케이프/제어문자 주입 — 렉서의
    /// 문자열 스캐너가 닫히지 않은 따옴표·NUL·개행에서 패닉하지 않는지.
    #[test]
    fn parse_never_panics_on_string_literal_abuse(
        inner in proptest::collection::vec(
            proptest::prop_oneof![
                proptest::arbitrary::any::<char>(),
                Just('"'),
                Just('\\'),
                Just('\n'),
                Just('\0'),
            ],
            0..48,
        ),
    ) {
        let body: String = inner.into_iter().collect();
        let src = format!("fn f() -> Str {{\n    let s = \"{body}\";\n    return s;\n}}\n");
        tokenize_and_parse(&src);
    }
}

use proptest::prelude::*;
