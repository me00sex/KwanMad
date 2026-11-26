//! Runtime errors.

use thiserror::Error;

use crate::control::ControlFlow;

#[derive(Debug, Error)]
pub enum RuntimeError {
    /// 식 위치의 break/continue/return이 제어 흐름 채널로 전파될 때 쓰인다.
    /// 루프 본문과 함수 경계에서 회수하며, 여기까지 도달하면 실제 오류다.
    /// 과거에는 `__break:` 문자열을 Other에 실어 보내 아무도 회수하지
    /// 않는 크래시 원인이었다(C2).
    #[error("uncaught control flow (break/continue/return escaped its context)")]
    Control(ControlFlow),

    #[error("undefined variable: {0}")]
    UndefinedVariable(String),

    #[error("type mismatch: expected {expected}, got {found}")]
    TypeMismatch { expected: String, found: String },

    #[error("division by zero")]
    DivisionByZero,

    #[error("index out of bounds: index {index}, size {size}")]
    IndexOutOfBounds { index: isize, size: usize },

    #[error("key not found: {key}")]
    KeyNotFound { key: String },

    #[error("invalid conversion from {from} to {to}")]
    InvalidConversion { from: String, to: String },

    #[error("invalid operation: {0}")]
    InvalidOperation(String),

    #[error("non-exhaustive match")]
    NonExhaustiveMatch,

    #[error("cannot break/continue outside of a loop")]
    InvalidControlFlow,

    #[error("wrong number of arguments: expected {expected}, got {got}")]
    WrongArity { expected: usize, got: usize },

    #[error("call of non-function value of type {0}")]
    NotAFunction(String),

    /// 메서드 디스패치 실패 마커 — 수신자 타입에 해당 메서드가 없을 때
    /// Call 경로가 필드-콜러블 폴백(맵 핸들러 등)으로 넘어가는 데 쓴다.
    #[error("no method '{method}' on {type_name}")]
    UnknownMethod { type_name: String, method: String },

    /// throw된 값이 try/catch 없이 최상위까지 전파됐을 때의 최종 표면.
    /// Value는 Display 트레이트를 구현하지 않아 thiserror 보간 대신
    /// 던지는 시점에 display 문자열로 변환해 담는다.
    #[error("uncaught thrown value: {0}")]
    ThrownError(String),

    #[error("io error: {0}")]
    Io(String),

    #[error("stack overflow")]
    StackOverflow,

    /// 디버거 중단점 훅이 발화해 평가가 일시 정지할 때 사용한다.
    /// 소스 바이트 오프셋을 담아 디버거가 정지 줄을 복원할 수 있게 한다.
    #[error("debug break at offset {0}")]
    DebugBreak(u32),

    #[error("{0}")]
    Other(String),
}
