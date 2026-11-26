//! 네이티브 빌트인 디스패치 — `print`/`println`(및 한국어/일본어
//! 별칭)을 `NativeFn` 열거형으로 매핑한다. 나머지 빌트인은
//! `emitter`의 런타임 호출 경로가 처리한다.

/// 네이티브 빌트인 — `print`/`println` 두 가지. `self`를 값으로
/// 받는 메서드와 `==` 비교를 쓰므로 Copy/PartialEq가 필요하다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeFn {
    Print,
    Println,
}

impl NativeFn {
    pub(crate) fn name(self) -> &'static str {
        match self {
            NativeFn::Print => "print",
            NativeFn::Println => "println",
        }
    }

    pub(crate) fn is_println(self) -> bool {
        self == NativeFn::Println
    }
}

/// Map a source-level builtin name to a native function.
/// Mirrors the UDL builtin mapping (print/println and CJK aliases).
pub fn native_builtin(name: &str) -> Option<NativeFn> {
    match name {
        "print" | "출력" | "表示" => Some(NativeFn::Print),
        "println" | "출력후" | "표시" => Some(NativeFn::Println),
        _ => None,
    }
}
