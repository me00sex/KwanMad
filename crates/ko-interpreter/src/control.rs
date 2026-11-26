//! Control-flow markers used to escape from nested evaluations.

use crate::value::Value;

#[derive(Debug, Clone)]
pub enum ControlFlow {
    None,
    Return(Option<Value>),
    Break(Option<Value>),
    Continue,
    /// throw expr — try/catch 경계에서 회수되고, 없으면 런타임 오류로
    /// 표면화된다(P2 예외 시스템).
    Throw(Value),
}
