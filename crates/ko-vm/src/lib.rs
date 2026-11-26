//! KO Lang VM
//!
//! Stack-based bytecode virtual machine: call frames, heap with mark-sweep
//! GC, closures, and panic/recover-style exception handling. Implemented per
//! KO_Lang_제작계획.md §4.2 Step 2.5.2.
//!
//! **현재 상태 (2026-09-01)**: 힙(mark-sweep GC)·값 모델·오류 계층은
//! 실구현돼 있으나 바이트코드 실행 루프(fetch/dispatch)는 아직 없다 —
//! opcode는 ko-bytecode에, 컴파일러도 완성돼 있어 실행 루프가 다음 과제다
//! (IMPROVEMENT_PLAN.md P3). 이전에는 이 문서 주석만 존재해 아래 모듈들이
//! 컴파일조차 되지 않았다(E 보고서 A-9).

pub mod error;
pub mod heap;
pub mod interpreter;
pub mod value;

pub use error::VmError;
pub use heap::Heap;
pub use interpreter::Vm;
pub use value::{Obj, Value};
