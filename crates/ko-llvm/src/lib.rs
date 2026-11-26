//! KO Lang LLVM 백엔드
//!
//! HIR을 텍스트 LLVM IR(.ll)로 방출한다. 방출된 IR은:
//! - `opt -passes=verify`로 검증 가능
//! - `lli`로 JIT 실행(개발 실행 루프)
//! - `llc -filetype=obj`로 오브젝트화 후 clang/lld-link/link.exe로
//!   네이티브 바이너리 링크 가능
//!
//! 모듈 구성:
//! - [`types`] — IR 값 표현(VTy/IrValue)과 코드젠 상태 타입
//! - [`runtime`] — `%ko.*` 런타임 IR 텍스트 상수들
//! - [`emitter`] — HIR→IR 코드 생성기(핵심, 가장 큰 모듈)
//! - [`api`] — `emit_program*` 공개 진입점
//! - [`native`] — 네이티브 빌트인(print/println) 디스패치
//! - [`util`] — 이스케이프/포맷/클로저 타입 유틸
//! - `target` — 타겟 트리플/최적화 수준

pub mod target;

mod api;
mod emitter;
mod native;
mod runtime;
#[cfg(test)]
mod tests;
mod types;
mod util;

pub use api::{
    emit_program, emit_program_for, emit_program_for_types, emit_program_for_types_with_aliases,
    emit_program_for_with_aliases, emit_program_wasm,
};
pub use native::{native_builtin, NativeFn};
pub use target::{OptLevel, TargetTriple};
pub use types::VTy;

#[derive(Debug, thiserror::Error)]
pub enum LlvmError {
    #[error("unsupported construct in LLVM backend: {0}")]
    Unsupported(String),
    #[error("unknown function: {0}")]
    UnknownFunction(String),
    #[error("wrong argument count for {name}: expected {expected}, got {got}")]
    WrongArity {
        name: String,
        expected: usize,
        got: usize,
    },
    #[error("type error: {0}")]
    Type(String),
}

pub type Result<T> = std::result::Result<T, LlvmError>;
