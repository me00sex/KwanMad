//! 코드젠 보조 유틸 — LLVM 식별자/문자열 이스케이프, float 포맷,
//! 클로저 구조체 타입 문자열, 클로저 매직 상수.

use crate::types::ClosureCaptureInfo;

/// 클로저 객체의 LLVM 구조체 타입 문자열을 만든다 —
/// `{ ptr, <capture 타입들...> }` 형태. 0번 필드는 합성 함수 포인터,
/// 이후 필드가 캡처 목록 순서대로 배치된다.
pub(crate) fn closure_struct_type(captures: &[ClosureCaptureInfo]) -> String {
    // { magic, arity, fn ptr, captures... } — magic은 간접 호출 시
    // "not a function"을 구분하는 태그, arity는 인자 수 검증용,
    // fn ptr은 field 2.
    let mut s = String::from("{ i64, i64, ptr");
    for c in captures {
        s.push_str(", ");
        s.push_str(c.storage_ty.ir());
    }
    s.push_str(" }");
    s
}

/// 클로저 객체 magic — i64 값으로 흐르는 클로저 핸들의 유효성을
/// 간접 호출 시 검증한다.
pub(crate) const CLOSURE_MAGIC: i64 = 0xC105ED;
/// LLVM 따옴표 레이블 안에 넣을 식별자를 이스케이프한다 —
/// `@"ko:func.name"` 같은 이름에 특수문자가 있으면 LLVM이 거부하므로
/// 허용 문자만 남기고 나머지를 `_`로 치환한다.
pub(crate) fn escape_ident(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'$' || b == b'-' {
            out.push(b as char);
        } else {
            out.push_str(&format!("\\{:02X}", b));
        }
    }
    out
}

/// Rust 문자열을 LLVM `c"..."` 리터럴 본문으로 이스케이프한다 —
/// NUL 종료자는 호출자가 붙인다. 제어문자/비ASCII는 `\XX` 헥스 이스케이프로.
pub(crate) fn escape_bytes(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\22"),
            b'\n' => out.push_str("\\0A"),
            b'\r' => out.push_str("\\0D"),
            b'\t' => out.push_str("\\09"),
            0x20..=0x7E => out.push(b as char),
            _ => out.push_str(&format!("\\{:02X}", b)),
        }
    }
    out
}

/// f64를 LLVM IR이 받는 형식으로 포맷한다 — 지수 표기(`1.0e+300` 등)를
/// 허용해 `double 0x...` 대신 읽기 쉬운 형태로 IR에 심는다.
pub(crate) fn format_float(f: f64) -> String {
    if f.is_finite() {
        // LLVM IR float 상수는 반드시 '.' 또는 지수/exponent 형태여야 한다 —
        // `{:e}`의 "2e0"처럼 점이 없는 형태는 `double 2e0`로 파싱돼
        // 정수형 상수 오류가 된다. Display로 짧은 10진을 만들고
        // 정수형이면 ".0"을 붙인다.
        let s = format!("{}", f);
        if s.contains('.') || s.contains('e') || s.contains('E') {
            s
        } else {
            format!("{s}.0")
        }
    } else if f.is_nan() {
        "0x7FF8000000000000".to_string()
    } else if f > 0.0 {
        "0x7FF0000000000000".to_string()
    } else {
        "0xFFF0000000000000".to_string()
    }
}
