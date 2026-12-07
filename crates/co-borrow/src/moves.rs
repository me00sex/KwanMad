//! Use-after-move and mutable-aliasing detection over MIR.
//!
//! # Approach (documented)
//!
//! A **forward dataflow analysis** tracks the ownership state of every local:
//!
//! - `Owned` — the value is live and may be used,
//! - `Moved` — ownership was transferred by `Operand::Move` (or the value was
//!   dropped) on *every* incoming CFG path; any subsequent use is a
//!   use-after-move error,
//! - `MaybeMoved` — the value was moved on some but not all incoming paths
//!   (or a predecessor was itself `MaybeMoved`). Uses are reported
//!   conservatively, matching Rust's "may be moved" diagnostics.
//!
//! The analysis is a standard worklist algorithm over the CFG. The join
//! operator is a proper lattice join: `Moved ⊔ Owned = MaybeMoved`, so a
//! conditional move does not masquerade as a definite move.
//!
//! Mutable aliasing is checked with the same machinery: a
//! `Rvalue::Ref { mutable: true }` opens a loan `(ref_local, lender)`; the
//! loan is part of the per-block flow state, so it is killed when the ref
//! local is overwritten or dropped, when the lender is moved or dropped,
//! and it merges (union) at CFG joins. Opening a second mutable loan on a
//! lender that already has an active mutable loan is a `MutableAlias`
//! error. Because loans live in the flow state, loops and branches cannot
//! leak loans across unrelated paths or re-report them on worklist
//! revisits.

use crate::BorrowError;
use co_mir::{BasicBlock, BlockId, LocalId, MirFunction, Operand, Rvalue, Statement, Terminator};
use co_span::Span;
use co_symbol::SymbolTable;
use std::collections::{HashMap, HashSet};

/// Ownership lattice used by the MIR move analysis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveState {
    /// The value is owned and usable on every incoming path.
    Owned,
    /// The value may have been moved on some incoming path.
    MaybeMoved,
    /// The value was moved (or dropped) on every incoming path.
    Moved,
}

impl MoveState {
    /// Lattice join for CFG merges: the result is `Moved` only when *all*
    /// inputs are `Moved`, `Owned` only when all are `Owned`, and
    /// `MaybeMoved` otherwise.
    fn join(self, other: MoveState) -> MoveState {
        match (self, other) {
            (MoveState::Moved, MoveState::Moved) => MoveState::Moved,
            (MoveState::Owned, MoveState::Owned) => MoveState::Owned,
            _ => MoveState::MaybeMoved,
        }
    }
}

/// Per-block flow state: local move states plus active mutable loans.
#[derive(Clone, Debug, Default, PartialEq)]
struct FlowState {
    /// local id -> ownership state (absent = never moved, i.e. Owned).
    moves: HashMap<u32, MoveState>,
    /// Active mutable loans as `(ref_local, lender)` pairs.
    mut_loans: HashSet<(u32, u32)>,
}

impl FlowState {
    /// Merge a successor's outgoing state into a predecessor's entry state.
    /// Moves join pointwise; loans union (a loan live on any path is
    /// conservatively live after the merge).
    fn join_into(&mut self, other: &FlowState) {
        for (k, v) in &other.moves {
            let e = self.moves.entry(*k).or_insert(MoveState::Owned);
            *e = e.join(*v);
        }
        // Keys present only in `self` keep their state — they were live
        // before the branch and `other` never contradicted them... except a
        // path that moved the local *before* this block also propagates the
        // key, so absence here genuinely means "not moved on that path".
        // To stay conservative, a key absent from `other` must be treated
        // as Owned on that path:
        for k in self.moves.keys().copied().collect::<Vec<_>>() {
            if !other.moves.contains_key(&k) {
                let e = self.moves.get_mut(&k).unwrap();
                *e = e.join(MoveState::Owned);
            }
        }
        self.mut_loans.extend(other.mut_loans.iter().copied());
    }
}

/// Result of the move/alias analysis for one function.
#[derive(Clone, Debug, Default)]
pub struct MoveAnalysis {
    pub errors: Vec<BorrowError>,
}

impl MoveAnalysis {
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }
}

/// Analyze a MIR function for use-after-move and mutable aliasing.
pub fn analyze(f: &MirFunction, symbols: Option<&SymbolTable>) -> MoveAnalysis {
    let mut errors = Vec::new();
    let name_of = |id: LocalId| -> String {
        match (
            f.locals.iter().find(|l| l.id == id).and_then(|l| l.name),
            symbols,
        ) {
            (Some(sym), Some(table)) => table.resolve(sym).to_string(),
            _ => format!("_{}", id.0),
        }
    };

    let index_of = |id: BlockId| -> Option<usize> { f.blocks.iter().position(|b| b.id == id) };

    // Worklist over (block index, entry state).
    let mut entry_states: Vec<Option<FlowState>> = vec![None; f.blocks.len()];
    let entry_id = f.entry;
    if let Some(e) = index_of(entry_id) {
        entry_states[e] = Some(FlowState::default());
    } else if !f.blocks.is_empty() {
        entry_states[0] = Some(FlowState::default());
    }
    let mut worklist: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    for (i, s) in entry_states.iter().enumerate() {
        if s.is_some() {
            worklist.push_back(i);
        }
    }

    let mut visited: HashSet<usize> = HashSet::new();
    while let Some(bi) = worklist.pop_front() {
        visited.insert(bi);
        let mut state = entry_states[bi].clone().unwrap_or_default();
        let block: &BasicBlock = &f.blocks[bi];

        for stmt in &block.statements {
            match stmt {
                Statement::Assign { dst, rvalue, span } => {
                    // Check uses first (state as of before the assignment).
                    check_rvalue(rvalue, &state, &name_of, &mut errors, stmt.span());

                    // dst 로컬 덮어쓰기 — 이전 ref 값이 들고 있던 대여는
                    // 소멸한다(프로젝션 없는 전체 대입만). move 효과보다
                    // 먼저 죽여야 `x = move r`의 대여 이전이 지워지지 않는다.
                    if dst.projections.is_empty() {
                        state.mut_loans.retain(|&(r, _)| r != dst.local.0);
                    }

                    // Move effects inside the rvalue. `x = move y` moves the
                    // ref loan to `x`; moves consumed by aggregates/calls
                    // simply kill the loan.
                    let into_dst = matches!(rvalue, Rvalue::Use(Operand::Move(_)));
                    for place in move_places(rvalue) {
                        apply_move(&mut state, place, into_dst.then_some(dst.local));
                    }

                    if let Rvalue::Ref { place, mutable } = rvalue {
                        if *mutable {
                            // 기존 활성 뮤터블 대여가 같은 lender를
                            // 가리키면 에일리어스 위반.
                            if state
                                .mut_loans
                                .iter()
                                .any(|&(_, lender)| lender == place.local.0)
                            {
                                errors.push(BorrowError::MutableAlias {
                                    name: name_of(place.local),
                                    span: *span,
                                });
                            }
                            state.mut_loans.insert((dst.local.0, place.local.0));
                        }
                    }

                    state.moves.insert(dst.local.0, MoveState::Owned);
                }
                Statement::StoreGlobal { rvalue, span, .. } => {
                    // 전역 대입 — dst 지역이 없으므로 대여 이전·
                    // move 효과·-use 검사만 rvalue에 적용한다.
                    check_rvalue(rvalue, &state, &name_of, &mut errors, stmt.span());
                    for place in move_places(rvalue) {
                        apply_move(&mut state, place, None);
                    }
                    if let Rvalue::Ref { place, mutable } = rvalue {
                        if *mutable {
                            if state
                                .mut_loans
                                .iter()
                                .any(|&(_, lender)| lender == place.local.0)
                            {
                                errors.push(BorrowError::MutableAlias {
                                    name: name_of(place.local),
                                    span: *span,
                                });
                            }
                            // 전역은 local id가 없다 — sentinel로 기록해
                            // 이후 같은 lender의 뮤터블 대여가 계속
                            // 에일리어스로 잡히게 한다(보수적).
                            state.mut_loans.insert((u32::MAX, place.local.0));
                        }
                    }
                }
                Statement::Drop { place, .. } => {
                    apply_move(&mut state, place.local, None);
                }
                Statement::StorageLive(..) | Statement::StorageDead(..) | Statement::Nop(_) => {}
            }
        }

        match &block.terminator {
            Terminator::Call {
                func,
                args,
                destination,
                ..
            } => {
                check_operand(func, &state, &name_of, &mut errors, block.terminator.span());
                for place in move_places_in_operand(func) {
                    apply_move(&mut state, place, None);
                }
                for a in args {
                    check_operand(a, &state, &name_of, &mut errors, block.terminator.span());
                    for place in move_places_in_operand(a) {
                        apply_move(&mut state, place, None);
                    }
                }
                state.moves.insert(destination.local.0, MoveState::Owned);
            }
            Terminator::SwitchInt { value, .. } => {
                check_operand(
                    value,
                    &state,
                    &name_of,
                    &mut errors,
                    block.terminator.span(),
                );
                for place in move_places_in_operand(value) {
                    apply_move(&mut state, place, None);
                }
            }
            Terminator::Branch { condition, .. } => {
                check_operand(
                    condition,
                    &state,
                    &name_of,
                    &mut errors,
                    block.terminator.span(),
                );
                for place in move_places_in_operand(condition) {
                    apply_move(&mut state, place, None);
                }
            }
            Terminator::Return { value, .. } => {
                if let Some(value) = value {
                    check_operand(
                        value,
                        &state,
                        &name_of,
                        &mut errors,
                        block.terminator.span(),
                    );
                    for place in move_places_in_operand(value) {
                        apply_move(&mut state, place, None);
                    }
                }
            }
            Terminator::Throw { value, .. } => {
                check_operand(
                    value,
                    &state,
                    &name_of,
                    &mut errors,
                    block.terminator.span(),
                );
                for place in move_places_in_operand(value) {
                    apply_move(&mut state, place, None);
                }
            }
            Terminator::IterNext { iter, elem, .. } => {
                check_operand(iter, &state, &name_of, &mut errors, block.terminator.span());
                for place in move_places_in_operand(iter) {
                    apply_move(&mut state, place, None);
                }
                // elem은 매 반복 덮어쓰이는 쓰기 대상 — Call destination와
                // 동일하게 Owned로 표시한다.
                state.moves.insert(elem.local.0, MoveState::Owned);
            }
            Terminator::Goto { .. } | Terminator::Unreachable(_) => {}
        }

        // Propagate to successors.
        for succ in block.terminator.successors() {
            if let Some(si) = index_of(succ) {
                match &mut entry_states[si] {
                    None => {
                        entry_states[si] = Some(state.clone());
                        worklist.push_back(si);
                    }
                    Some(prev) => {
                        let before = prev.clone();
                        prev.join_into(&state);
                        if *prev != before || !visited.contains(&si) {
                            worklist.push_back(si);
                        }
                    }
                }
            }
        }
    }

    MoveAnalysis { errors }
}

/// rvalue 안의 모든 `Operand::Move` 피연산자 local을 수집한다.
fn move_places(rv: &Rvalue) -> Vec<LocalId> {
    let mut out = Vec::new();
    match rv {
        Rvalue::Use(op) => out.extend(move_places_in_operand(op)),
        Rvalue::BinaryOp { lhs, rhs, .. } => {
            out.extend(move_places_in_operand(lhs));
            out.extend(move_places_in_operand(rhs));
        }
        Rvalue::UnaryOp { operand, .. } => out.extend(move_places_in_operand(operand)),
        Rvalue::Aggregate { operands, .. } => {
            for op in operands {
                out.extend(move_places_in_operand(op));
            }
        }
        Rvalue::Cast { operand, .. } => out.extend(move_places_in_operand(operand)),
        Rvalue::Closure { captures, .. } => {
            for c in captures {
                out.extend(move_places_in_operand(&c.operand));
            }
        }
        Rvalue::Ref { .. }
        | Rvalue::Discriminant(_)
        | Rvalue::IsVariant { .. }
        | Rvalue::Len(_) => {}
    }
    out
}

fn move_places_in_operand(op: &Operand) -> Vec<LocalId> {
    match op {
        Operand::Move(p) => vec![p.local],
        _ => Vec::new(),
    }
}

/// `p`가 move됐을 때의 상태 갱신: 이동된 local은 Moved, 그를 lender로
/// 하는 뮤터블 대여는 소멸, `p`가 들고 있던 ref 대여는 `into`로 이전.
fn apply_move(state: &mut FlowState, place: LocalId, into: Option<LocalId>) {
    state.moves.insert(place.0, MoveState::Moved);
    // lender가 move되면 그를 가리키는 &mut 대여는 더 이상 유효하지 않다.
    state.mut_loans.retain(|&(_, lender)| lender != place.0);
    // move된 local이 ref를 담고 있었다면 대여를 새 소유 local로 옮긴다.
    let carried: Vec<u32> = state
        .mut_loans
        .iter()
        .filter(|&&(r, _)| r == place.0)
        .map(|&(r, l)| {
            let _ = r;
            l
        })
        .collect();
    if !carried.is_empty() {
        state.mut_loans.retain(|&(r, _)| r != place.0);
        if let Some(dst) = into {
            for lender in carried {
                state.mut_loans.insert((dst.0, lender));
            }
        }
        // into가 없으면(집계/호출 인자 소비) 대여는 소멸한 채로 둔다.
    }
}

fn check_rvalue(
    rv: &Rvalue,
    state: &FlowState,
    name_of: &dyn Fn(LocalId) -> String,
    errors: &mut Vec<BorrowError>,
    span: Span,
) {
    match rv {
        Rvalue::Use(op) => check_operand(op, state, name_of, errors, span),
        Rvalue::BinaryOp { lhs, rhs, .. } => {
            check_operand(lhs, state, name_of, errors, span);
            check_operand(rhs, state, name_of, errors, span);
        }
        Rvalue::UnaryOp { operand, .. } => check_operand(operand, state, name_of, errors, span),
        Rvalue::Aggregate { operands, .. } => {
            for op in operands {
                check_operand(op, state, name_of, errors, span);
            }
        }
        Rvalue::Cast { operand, .. } => check_operand(operand, state, name_of, errors, span),
        Rvalue::Ref { place, .. } => {
            check_place_read(place, state, name_of, errors, span);
        }
        Rvalue::Discriminant(place) | Rvalue::Len(place) => {
            check_place_read(place, state, name_of, errors, span);
        }
        Rvalue::IsVariant { place, .. } => {
            check_place_read(place, state, name_of, errors, span);
        }
        Rvalue::Closure { captures, .. } => {
            for c in captures {
                check_operand(&c.operand, state, name_of, errors, span);
            }
        }
    }
}

fn check_operand(
    op: &Operand,
    state: &FlowState,
    name_of: &dyn Fn(LocalId) -> String,
    errors: &mut Vec<BorrowError>,
    span: Span,
) {
    if let Operand::Copy(p) | Operand::Move(p) = op {
        check_place_read(p, state, name_of, errors, span);
    }
}

fn check_place_read(
    place: &co_mir::Place,
    state: &FlowState,
    name_of: &dyn Fn(LocalId) -> String,
    errors: &mut Vec<BorrowError>,
    span: Span,
) {
    match state.moves.get(&place.local.0) {
        Some(MoveState::Moved) | Some(MoveState::MaybeMoved) => {
            errors.push(BorrowError::UseAfterMove {
                name: name_of(place.local),
                span,
            })
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use co_mir::{BasicBlock, Constant, Local, Place, Terminator};
    use co_span::Span;
    use co_type::TypeId;

    fn sp() -> Span {
        Span::zero()
    }

    fn func_with_locals(n: u32) -> MirFunction {
        let mut f = MirFunction::new(co_symbol::SymbolId::INVALID, TypeId::UNIT, sp());
        for i in 0..n {
            f.locals.push(Local::new(LocalId(i), TypeId::STRING));
        }
        f
    }

    fn assign(dst: u32, rvalue: Rvalue) -> Statement {
        Statement::Assign {
            dst: Place::local(LocalId(dst)),
            rvalue,
            span: sp(),
        }
    }

    fn ref_stmt(dst: u32, lender: u32, mutable: bool) -> Statement {
        assign(
            dst,
            Rvalue::Ref {
                place: Place::local(LocalId(lender)),
                mutable,
            },
        )
    }

    fn const_stmt(dst: u32) -> Statement {
        assign(
            dst,
            Rvalue::Use(Operand::Constant(Constant::int(0, TypeId::INT64))),
        )
    }

    fn move_stmt(dst: u32, src: u32) -> Statement {
        assign(dst, Rvalue::Use(Operand::Move(Place::local(LocalId(src)))))
    }

    fn copy_stmt(dst: u32, src: u32) -> Statement {
        assign(dst, Rvalue::Use(Operand::Copy(Place::local(LocalId(src)))))
    }

    fn ret() -> Terminator {
        Terminator::Return {
            value: None,
            span: sp(),
        }
    }

    fn block(id: u32) -> BasicBlock {
        BasicBlock::new(BlockId(id))
    }

    #[test]
    fn sequential_mut_reborrow_after_overwrite_is_ok() {
        // _1 = &mut _0; _1 = 0 (ref 소멸 → 대여 종료); _2 = &mut _0 — 정상.
        let mut f = func_with_locals(3);
        let mut bb = block(0);
        bb.push(ref_stmt(1, 0, true));
        bb.push(const_stmt(1));
        bb.push(ref_stmt(2, 0, true));
        bb.set_terminator(ret());
        f.blocks.push(bb);

        let a = analyze(&f, None);
        assert!(
            !a.errors
                .iter()
                .any(|e| matches!(e, BorrowError::MutableAlias { .. })),
            "sequential reborrow must not alias: {:?}",
            a.errors
        );
    }

    #[test]
    fn two_live_mut_borrows_same_lender_is_alias() {
        // _1 = &mut _0; _2 = &mut _0 — 둘 다 생존 → 에일리어스.
        let mut f = func_with_locals(3);
        let mut bb = block(0);
        bb.push(ref_stmt(1, 0, true));
        bb.push(ref_stmt(2, 0, true));
        bb.set_terminator(ret());
        f.blocks.push(bb);

        let a = analyze(&f, None);
        assert!(
            a.errors
                .iter()
                .any(|e| matches!(e, BorrowError::MutableAlias { .. })),
            "expected MutableAlias, got {:?}",
            a.errors
        );
    }

    #[test]
    fn mut_borrow_in_loop_does_not_false_positive_on_revisit() {
        // b0 → b1; b1: _1 = &mut _0; _2 = copy _1; branch → b1 | b2
        // 매 반복 ref local이 대입으로 갱신되므로 대여는 매번 닫힌다.
        let mut f = func_with_locals(4);
        let mut b0 = block(0);
        b0.set_terminator(Terminator::Goto {
            target: BlockId(1),
            span: sp(),
        });
        let mut b1 = block(1);
        b1.push(ref_stmt(1, 0, true));
        b1.push(copy_stmt(2, 1));
        b1.set_terminator(Terminator::Branch {
            condition: Operand::Constant(Constant::bool_(true)),
            true_block: BlockId(1),
            false_block: BlockId(2),
            span: sp(),
        });
        let mut b2 = block(2);
        b2.set_terminator(ret());
        f.blocks.push(b0);
        f.blocks.push(b1);
        f.blocks.push(b2);

        let a = analyze(&f, None);
        assert!(
            !a.errors
                .iter()
                .any(|e| matches!(e, BorrowError::MutableAlias { .. })),
            "loop reborrow must not alias: {:?}",
            a.errors
        );
    }

    #[test]
    fn conditional_move_flags_use_after_merge() {
        // b0 → branch b1 | b2; b1: _5 = move _0; b2: (없음); b3: _6 = copy _0
        // 한 경로만 move → MaybeMoved → 보수적으로 use-after-move.
        let mut f = func_with_locals(7);
        let mut b0 = block(0);
        b0.set_terminator(Terminator::Branch {
            condition: Operand::Constant(Constant::bool_(true)),
            true_block: BlockId(1),
            false_block: BlockId(2),
            span: sp(),
        });
        let mut b1 = block(1);
        b1.push(move_stmt(5, 0));
        b1.set_terminator(Terminator::Goto {
            target: BlockId(3),
            span: sp(),
        });
        let mut b2 = block(2);
        b2.set_terminator(Terminator::Goto {
            target: BlockId(3),
            span: sp(),
        });
        let mut b3 = block(3);
        b3.push(copy_stmt(6, 0));
        b3.set_terminator(ret());
        f.blocks.push(b0);
        f.blocks.push(b1);
        f.blocks.push(b2);
        f.blocks.push(b3);

        let a = analyze(&f, None);
        assert!(
            a.errors
                .iter()
                .any(|e| matches!(e, BorrowError::UseAfterMove { .. })),
            "conditional move must flag later use: {:?}",
            a.errors
        );
    }

    #[test]
    fn no_move_anywhere_is_clean() {
        // 동일 CFG에서 move 없이 copy만 — 오류 없어야 한다.
        let mut f = func_with_locals(7);
        let mut b0 = block(0);
        b0.set_terminator(Terminator::Branch {
            condition: Operand::Constant(Constant::bool_(true)),
            true_block: BlockId(1),
            false_block: BlockId(2),
            span: sp(),
        });
        let mut b1 = block(1);
        b1.push(copy_stmt(5, 0));
        b1.set_terminator(Terminator::Goto {
            target: BlockId(3),
            span: sp(),
        });
        let mut b2 = block(2);
        b2.set_terminator(Terminator::Goto {
            target: BlockId(3),
            span: sp(),
        });
        let mut b3 = block(3);
        b3.push(copy_stmt(6, 0));
        b3.set_terminator(ret());
        f.blocks.push(b0);
        f.blocks.push(b1);
        f.blocks.push(b2);
        f.blocks.push(b3);

        let a = analyze(&f, None);
        assert!(
            !a.has_errors(),
            "copy-only CFG must be clean: {:?}",
            a.errors
        );
    }
}
