//! Function prototypes and bytecode modules.

use co_span::Span;

use crate::chunk::Chunk;
use crate::const_pool::{ConstPool, Constant};

/// A compiled function prototype (shared by plain functions and closures).
#[derive(Debug, Clone)]
pub struct FunctionProto {
    pub name: String,
    pub arity: u8,
    /// 로컬+스크래치 슬롯 총수 — VM이 프레임 진입 시 슬롯 영역을 사전
    /// 할당해 임시값과 겹침을 막는다(compile.rs FnState.slot_count).
    pub slot_count: u16,
    /// `async fn` — 호출 시 본문을 실행하지 않고 Task 값을 반환한다.
    pub is_async: bool,
    pub chunk: Chunk,
}

impl FunctionProto {
    pub fn new(name: impl Into<String>, arity: u8) -> Self {
        Self {
            name: name.into(),
            arity,
            slot_count: 0,
            is_async: false,
            chunk: Chunk::new(),
        }
    }
}

/// How an upvalue captures its variable in the *enclosing* frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpvalueDesc {
    /// Capture a local slot of the enclosing frame (frame-relative index).
    Local(u16),
    /// Capture an upvalue of the enclosing closure.
    Upvalue(u16),
}

/// A compiled module: everything the VM needs to run one program unit.
#[derive(Default, Debug, Clone)]
pub struct Module {
    pub pool: ConstPool,
    /// Function prototypes; index 0 is the module entry (script body).
    pub functions: Vec<FunctionProto>,
    /// Upvalue capture descriptors per function (parallel to `functions`).
    pub upvalues: Vec<Vec<UpvalueDesc>>,
    /// Source spans of function declarations (diagnostics).
    pub fn_spans: Vec<Span>,
}

impl Module {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a constant, returning its index.
    pub fn add_const(&mut self, c: Constant) -> u16 {
        self.pool.add(c)
    }

    /// Add a function prototype; returns its function index.
    pub fn add_function(
        &mut self,
        proto: FunctionProto,
        upvalues: Vec<UpvalueDesc>,
        span: Span,
    ) -> u16 {
        self.functions.push(proto);
        self.upvalues.push(upvalues);
        self.fn_spans.push(span);
        (self.functions.len() - 1) as u16
    }

    pub fn function(&self, idx: u16) -> &FunctionProto {
        &self.functions[idx as usize]
    }

    pub fn upvalue_descs(&self, idx: u16) -> &[UpvalueDesc] {
        &self.upvalues[idx as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_and_fetch_functions() {
        let mut m = Module::new();
        let idx = m.add_function(FunctionProto::new("main", 0), vec![], Span::zero());
        assert_eq!(idx, 0);
        assert_eq!(m.function(idx).name, "main");
        assert_eq!(m.upvalue_descs(idx).len(), 0);
    }
}
