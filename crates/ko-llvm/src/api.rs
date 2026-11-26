//! 공개 진입점 — HIR 프로그램을 LLVM IR 텍스트로 컴파일하는
//! `emit_program*` 함수들과 try/throw 프리스캔.

use ko_hir::{Expression as HExpr, Program as HProgram};
use ko_symbol::SymbolTable;

use crate::emitter::Emitter;
use crate::{Result, TargetTriple};

/// Compile a HIR program to LLVM IR text for the host target.
pub fn emit_program(hir: &HProgram, symbols: &SymbolTable) -> Result<String> {
    emit_program_for(hir, symbols, TargetTriple::Host)
}

/// Compile a HIR program to LLVM IR text for the wasm32-wasi target.
///
/// Output uses WASI `fd_write` (iovec layout) instead of libc printf, and
/// defines `_start` as the entry point. Emit with:
///   llc -mtriple=wasm32-unknown-wasi -filetype=obj
/// then link with wasm-ld (`rust-lld -flavor wasm --entry=_start ...`).
pub fn emit_program_wasm(hir: &HProgram, symbols: &SymbolTable) -> Result<String> {
    emit_program_for(hir, symbols, TargetTriple::Wasm32)
}

/// Compile a HIR program to LLVM IR text for an explicit target triple.
///
/// The triple is embedded into the module (`target triple = "..."`) so that
/// `llc` (without `-mtriple`) and downstream tools pick the right machine;
/// cross-compilation passes the same value to `llc -mtriple=...`.
/// 프리스캔 — 프로그램에 try/throw가 하나라도 있는지. 예외 전역·전파
/// 체크를 게이트해 쓰지 않는 프로그램의 IR을 보호한다(T5).
pub(crate) fn program_uses_try(hir: &HProgram) -> bool {
    use ko_hir::Statement as HStmt;
    fn expr(e: &HExpr) -> bool {
        match e {
            HExpr::Try { .. } | HExpr::Throw { .. } => true,
            _ => ko_hir::desugar::expr_children(e).into_iter().any(expr),
        }
    }
    fn stmt(s: &HStmt) -> bool {
        match s {
            HStmt::Let { value, .. } | HStmt::Expr { expr: value, .. } => expr(value),
            HStmt::Assign { target, value, .. } => expr(target) || expr(value),
            HStmt::Return { value, .. } => value.as_ref().is_some_and(expr),
            HStmt::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => expr(condition) || block(then_branch) || else_branch.as_ref().is_some_and(block),
            HStmt::While {
                condition, body, ..
            } => expr(condition) || block(body),
            HStmt::For { iterator, body, .. } => expr(iterator) || block(body),
            HStmt::Loop { body, .. } | HStmt::Block { block: body, .. } => block(body),
            HStmt::Match {
                scrutinee, arms, ..
            } => {
                expr(scrutinee)
                    || arms
                        .iter()
                        .any(|arm| expr(&arm.body) || arm.guard.as_ref().is_some_and(expr))
            }
            HStmt::Break { .. } | HStmt::Continue { .. } => false,
        }
    }
    fn block(b: &ko_hir::Block) -> bool {
        b.statements.iter().any(stmt) || b.expr.as_ref().is_some_and(|e| expr(e))
    }
    hir.functions.iter().any(|f| block(&f.body))
}

pub fn emit_program_for(
    hir: &HProgram,
    symbols: &SymbolTable,
    triple: TargetTriple,
) -> Result<String> {
    Emitter::new(symbols, triple).emit_program_inner(hir)
}

/// `emit_program_for`에 TypeTable을 추가로 넘기는 변형 — named TypeId를
/// 타입명 심볼로 해석해 `let q = f()`의 구조체 타입 추적(미해석 메서드
/// 호출 해석)에 사용한다. types 없이 호출하면 해당 추적만 꺼진다.
pub fn emit_program_for_types(
    hir: &HProgram,
    symbols: &SymbolTable,
    triple: TargetTriple,
    types: &ko_type::TypeTable,
) -> Result<String> {
    Emitter::with_types(symbols, triple, Some(types)).emit_program_inner(hir)
}

/// `emit_program_for_types`에 UDL 현지화 빌트인 별칭을 추가로 넘기는
/// 변형 — `정렬`/`출력후` 같은 프로파일 이름이 canonical builtin으로
/// 해석된다(interp `add_builtin_alias`, VM `compile_program_with_aliases`와
/// 동일 규약). types 없이 쓰는 `emit_program_for` 경로는
/// [`emit_program_for_with_aliases`]를 사용한다.
pub fn emit_program_for_types_with_aliases(
    hir: &HProgram,
    symbols: &SymbolTable,
    triple: TargetTriple,
    types: &ko_type::TypeTable,
    aliases: std::collections::HashMap<String, String>,
) -> Result<String> {
    let mut emitter = Emitter::with_types(symbols, triple, Some(types));
    emitter.set_builtin_aliases(aliases);
    emitter.emit_program_inner(hir)
}

/// types 테이블 없이 builtin 별칭만 주입하는 `emit_program_for` 변형 —
/// wasm 경로용.
pub fn emit_program_for_with_aliases(
    hir: &HProgram,
    symbols: &SymbolTable,
    triple: TargetTriple,
    aliases: std::collections::HashMap<String, String>,
) -> Result<String> {
    let mut emitter = Emitter::new(symbols, triple);
    emitter.set_builtin_aliases(aliases);
    emitter.emit_program_inner(hir)
}
