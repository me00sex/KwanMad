//! Use-after-move and mutable-aliasing detection over MIR.
//!
//! # Approach (documented)
//!
//! A **forward dataflow analysis** tracks the ownership state of every local:
//!
//! - `Owned` — the value is live and may be used,
//! - `Moved` — ownership was transferred by `Operand::Move` (or the value was
//!   dropped); any subsequent `Copy`/`Move` use is a use-after-move error,
//! - `MaybeMoved` on CFG merge points — one path moved the value and the
//!   other did not. A use at a `MaybeMoved` point is reported (conservative)
//!   unless the block is re-assigned first.
//!
//! The analysis is a standard worklist algorithm over the CFG with a join
//! operator: `Owned ⊓ Moved = Moved` for definite-use reporting is *not*
//! used; instead we keep the lattice `Top(Owned) < MaybeMoved < Bottom(Moved)`
//! and only report errors on definite `Moved` states, to keep the MVP free
//! of false positives on conditional moves.
//!
//! Mutable aliasing is checked by tracking active mutable borrows: a
//! `Rvalue::Ref { mutable: true }` opens a loan on the lender local; the
//! loan closes when the ref local is overwritten, dropped, or the lender is
//! moved. Opening a second mutable loan on a lender that already has an
//! active mutable loan is a `MutableAlias` error.

use crate::BorrowError;
use ko_mir::{BasicBlock, BlockId, LocalId, MirFunction, Operand, Rvalue, Statement, Terminator};
use ko_span::Span;
use ko_symbol::SymbolTable;
use std::collections::{HashMap, HashSet};

/// Ownership lattice used by the MIR move analysis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveState {
    /// The value is owned and usable.
    Owned,
    /// One path in the CFG moved the value (joined state).
    MaybeMoved,
    /// The value was definitely moved (or dropped).
    Moved,
}

impl MoveState {
    fn join(self, other: MoveState) -> MoveState {
        match (self, other) {
            (MoveState::Moved, _) | (_, MoveState::Moved) => MoveState::Moved,
            (MoveState::MaybeMoved, _) | (_, MoveState::MaybeMoved) => MoveState::MaybeMoved,
            (a, b) if a == b => a,
            _ => MoveState::MaybeMoved,
        }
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

    // Mutable loans: lender -> count of active mutable borrows, with the
    // span of the borrow that opened it (for error reporting).
    let mut active_mut_loans: HashMap<u32, Span> = HashMap::new();

    // Worklist over (block index, entry state).
    let mut entry_states: Vec<Option<HashMap<u32, MoveState>>> = vec![None; f.blocks.len()];
    let entry_id = f.entry;
    if let Some(e) = index_of(entry_id) {
        entry_states[e] = Some(HashMap::new());
    } else if !f.blocks.is_empty() {
        entry_states[0] = Some(HashMap::new());
    }
    let mut worklist: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    for (i, s) in entry_states.iter().enumerate() {
        if s.is_some() {
            worklist.push_back(i);
        }
    }

    let mut visited: HashSet<usize> = HashSet::new();
    while let Some(bi) = worklist.pop_front() {
        if !visited.insert(bi) && entry_states[bi].iter().all(|m| m.is_empty()) {
            // Already processed with an empty entry state.
        }
        let mut states = entry_states[bi].clone().unwrap_or_default();
        let block: &BasicBlock = &f.blocks[bi];

        for stmt in &block.statements {
            match stmt {
                Statement::Assign { dst, rvalue, span } => {
                    // Check uses first (state as of before the assignment).
                    check_rvalue(rvalue, &states, &name_of, &mut errors, stmt.span());
                    match rvalue {
                        Rvalue::Ref { place, mutable } => {
                            if *mutable {
                                if let Some(_prev) = active_mut_loans.insert(place.local.0, *span) {
                                    // A mutable loan is already active on this
                                    // lender → aliasing violation.
                                    errors.push(BorrowError::MutableAlias {
                                        name: name_of(place.local),
                                        span: *span,
                                    });
                                }
                            }
                            // The ref local itself becomes owned.
                            states.insert(dst.local.0, MoveState::Owned);
                        }
                        Rvalue::Use(Operand::Move(p)) => {
                            // Moving `p` closes any mutable loan on it and
                            // marks it moved.
                            active_mut_loans.remove(&p.local.0);
                            states.insert(p.local.0, MoveState::Moved);
                            states.insert(dst.local.0, MoveState::Owned);
                        }
                        _ => {
                            states.insert(dst.local.0, MoveState::Owned);
                        }
                    }
                    // Overwriting the ref local closes its loan.
                    if !matches!(rvalue, Rvalue::Ref { .. }) {
                        active_mut_loans.remove(&dst.local.0);
                    }
                    let _ = span;
                }
                Statement::Drop { place, .. } => {
                    active_mut_loans.remove(&place.local.0);
                    states.insert(place.local.0, MoveState::Moved);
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
                check_operand(
                    func,
                    &states,
                    &name_of,
                    &mut errors,
                    block.terminator.span(),
                );
                for a in args {
                    check_operand(a, &states, &name_of, &mut errors, block.terminator.span());
                    if let Operand::Move(p) = a {
                        active_mut_loans.remove(&p.local.0);
                        states.insert(p.local.0, MoveState::Moved);
                    }
                }
                states.insert(destination.local.0, MoveState::Owned);
            }
            Terminator::SwitchInt { value, .. } => {
                check_operand(
                    value,
                    &states,
                    &name_of,
                    &mut errors,
                    block.terminator.span(),
                );
            }
            Terminator::Branch { condition, .. } => {
                check_operand(
                    condition,
                    &states,
                    &name_of,
                    &mut errors,
                    block.terminator.span(),
                );
            }
            Terminator::Return { value, .. } => {
                if let Some(value) = value {
                    check_operand(
                        value,
                        &states,
                        &name_of,
                        &mut errors,
                        block.terminator.span(),
                    );
                    if let Operand::Move(place) = value {
                        active_mut_loans.remove(&place.local.0);
                        states.insert(place.local.0, MoveState::Moved);
                    }
                }
            }
            Terminator::Throw { value, .. } => {
                check_operand(
                    value,
                    &states,
                    &name_of,
                    &mut errors,
                    block.terminator.span(),
                );
                if let Operand::Move(place) = value {
                    active_mut_loans.remove(&place.local.0);
                    states.insert(place.local.0, MoveState::Moved);
                }
            }
            Terminator::IterNext { iter, elem, .. } => {
                check_operand(
                    iter,
                    &states,
                    &name_of,
                    &mut errors,
                    block.terminator.span(),
                );
                if let Operand::Move(p) = iter {
                    active_mut_loans.remove(&p.local.0);
                    states.insert(p.local.0, MoveState::Moved);
                }
                // elem은 매 반복 덮어쓰이는 쓰기 대상 — Call destination와
                // 동일하게 Owned로 표시한다.
                states.insert(elem.local.0, MoveState::Owned);
            }
            Terminator::Goto { .. } | Terminator::Unreachable(_) => {}
        }

        // Propagate to successors.
        for succ in block.terminator.successors() {
            if let Some(si) = index_of(succ) {
                let incoming = entry_states[si].clone();
                let merged = match &incoming {
                    None => states.clone(),
                    Some(prev) => {
                        let mut m = prev.clone();
                        for (k, v) in &states {
                            let e = m.entry(*k).or_insert(*v);
                            *e = e.join(*v);
                        }
                        m
                    }
                };
                // Only revisit if the state changed (or first visit).
                let changed = incoming.as_ref() != Some(&merged);
                entry_states[si] = Some(merged);
                if changed || !visited.contains(&si) {
                    worklist.push_back(si);
                }
            }
        }
    }

    MoveAnalysis { errors }
}

fn check_rvalue(
    rv: &Rvalue,
    states: &HashMap<u32, MoveState>,
    name_of: &dyn Fn(LocalId) -> String,
    errors: &mut Vec<BorrowError>,
    span: Span,
) {
    match rv {
        Rvalue::Use(op) => check_operand(op, states, name_of, errors, span),
        Rvalue::BinaryOp { lhs, rhs, .. } => {
            check_operand(lhs, states, name_of, errors, span);
            check_operand(rhs, states, name_of, errors, span);
        }
        Rvalue::UnaryOp { operand, .. } => check_operand(operand, states, name_of, errors, span),
        Rvalue::Aggregate { operands, .. } => {
            for op in operands {
                check_operand(op, states, name_of, errors, span);
            }
        }
        Rvalue::Cast { operand, .. } => check_operand(operand, states, name_of, errors, span),
        Rvalue::Ref { place, .. } => {
            check_place_read(place, states, name_of, errors, span);
        }
        Rvalue::Discriminant(place) | Rvalue::Len(place) => {
            check_place_read(place, states, name_of, errors, span);
        }
        Rvalue::Closure { captures, .. } => {
            for c in captures {
                check_operand(&c.operand, states, name_of, errors, span);
            }
        }
    }
}

fn check_operand(
    op: &Operand,
    states: &HashMap<u32, MoveState>,
    name_of: &dyn Fn(LocalId) -> String,
    errors: &mut Vec<BorrowError>,
    span: Span,
) {
    if let Operand::Copy(p) | Operand::Move(p) = op {
        check_place_read(p, states, name_of, errors, span);
    }
}

fn check_place_read(
    place: &ko_mir::Place,
    states: &HashMap<u32, MoveState>,
    name_of: &dyn Fn(LocalId) -> String,
    errors: &mut Vec<BorrowError>,
    span: Span,
) {
    match states.get(&place.local.0) {
        Some(MoveState::Moved) => errors.push(BorrowError::UseAfterMove {
            name: name_of(place.local),
            span,
        }),
        _ => {}
    }
}
