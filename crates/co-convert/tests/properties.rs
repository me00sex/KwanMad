//! co-convert 프로퍼티 테스트 — 외부 포맷 파서의 강건성과 계약 검증.
//!
//! 외부 데이터(JSON/CSV)와 근사 변환(Python/Rust)은 "예상치 못한 입력에서
//! 패닉하지 않는다"가 1차 계약이고, 유효 JSON은 항상 성공하는 게 2차 계약이다.
//! 문법 정확성은 src 단위 테스트가 담당한다.

use co_convert::{csv_to_co, json_to_co, python_to_co, rust_to_co};

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(256))]

    /// 임의 입력 4종 — 파니 금지, 반환은 Ok/Err뿐.
    #[test]
    fn converters_never_panic_on_arbitrary_text(s in ".*") {
        let _ = json_to_co(&s);
        let _ = csv_to_co(&s, true);
        let _ = python_to_co(&s);
        let _ = rust_to_co(&s);
    }

    /// 전 유니코드 혼합 — 제어문자·서로게이트 인접·이모지에서도 패닉 금지.
    #[test]
    fn converters_never_panic_on_full_unicode(
        chars in proptest::collection::vec(proptest::arbitrary::any::<char>(), 0..64),
    ) {
        let s: String = chars.into_iter().collect();
        let _ = json_to_co(&s);
        let _ = csv_to_co(&s, false);
        let _ = python_to_co(&s);
        let _ = rust_to_co(&s);
    }

    /// 유효 JSON은 항상 변환 성공 + 결과가 실제 Co 표현식으로 파싱된다.
    /// (단순 괄호 균형 검사는 문자열 내부의 `{`를 오탐한다 — 실제
    /// 파서를 쓰는 것이 정확한 계약이다.)
    #[test]
    fn valid_json_always_converts(v in json_value()) {
        let text = serde_json::to_string(&v).unwrap();
        let out = json_to_co(&text)
            .unwrap_or_else(|e| panic!("valid JSON rejected: {e} — input: {text}"));
        let parsed = co_parse_expr(&out)
            .unwrap_or_else(|e| panic!("output is not valid Co: {e} — output: {out}"));
        let _ = parsed;
    }

    /// CSV — 쉼표·따옴표·개행이 없는 단순 셀은 행 수가 보존된다.
    /// (변환기는 빈 줄을 행으로 세지 않는다 — 셀은 1자 이상.)
    #[test]
    fn simple_csv_preserves_row_count(
        rows in proptest::collection::vec(
            proptest::collection::vec("[a-z0-9 ]{1,10}", 1..4),
            1..8,
        ),
        header in proptest::arbitrary::any::<bool>(),
    ) {
        let text: String = rows
            .iter()
            .map(|r| r.join(","))
            .collect::<Vec<_>>()
            .join("\n");
        let out = csv_to_co(&text, header)
            .unwrap_or_else(|e| panic!("simple CSV rejected: {e} — input: {text}"));
        let (body, headers) = out;
        // header=true면 첫 행이 헤더로 소비된다 — 본문 행 수는 그만큼 줄어든다.
        // 행 카운트는 내부 `[` 개수 - 1(바깥 래퍼). 셀 문자셋에 괄호가 없으므로
        // 정확하다(`[]` 빈 본문은 1-1=0).
        let expected = rows.len() - usize::from(header);
        let actual = body.matches('[').count() - 1;
        prop_assert_eq!(actual, expected, "row count drift");
        if header {
            prop_assert!(headers.is_some(), "header requested but absent");
        }
    }
}

/// Co 표현식 파싱 — 생성 리터럴이 실제로 유효한 KO인지 검증한다.
fn co_parse_expr(src: &str) -> Result<co_ast::Expr, String> {
    let profile = co_udl::LanguageProfile::english_rust();
    let (tokens, errors) = co_lexer::tokenize_lexed(src, co_source::FileId::new(0), &profile);
    if !errors.is_empty() {
        return Err(format!("lexer errors: {:?}", errors.first()));
    }
    let mut symbols = co_symbol::SymbolTable::new();
    let tokens: Vec<co_token::Token> = tokens
        .into_iter()
        .map(|t| t.to_token(&mut symbols))
        .collect();
    co_parser::Parser::new()
        .parse_expr_source(&tokens, &profile, &mut symbols)
        .map_err(|e| e.to_string())
}

/// 재귀 JSON 값 생성 전략 — 중첩 객체/배열 포함.
fn json_value() -> impl proptest::strategy::Strategy<Value = serde_json::Value> {
    use proptest::prelude::*;
    let leaf = prop_oneof![
        proptest::arbitrary::any::<i64>().prop_map(serde_json::Value::from),
        "[^\"]{0,12}".prop_map(serde_json::Value::from),
        proptest::arbitrary::any::<bool>().prop_map(serde_json::Value::from),
        Just(serde_json::Value::Null),
    ];
    leaf.prop_recursive(3, 12, 6, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..6).prop_map(serde_json::Value::from),
            proptest::collection::hash_map("[a-zA-Z_]{1,8}", inner, 0..6)
                .prop_map(|m| serde_json::Value::Object(m.into_iter().collect())),
        ]
    })
}

use proptest::prelude::*;
