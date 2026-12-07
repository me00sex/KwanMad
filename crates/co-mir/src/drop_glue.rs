//! Drop glue insertion for MIR.
//!
//! Walks each function's CFG and inserts `Statement::Drop` markers for owned
//! locals at scope exit points:
//!
//! - return blocks receive markers only for locals definitely initialized
//!   and still owned on every incoming path,
//! - path-specific moves and branch joins are handled conservatively,
//! - non-return exits and uncertain/partial initialization are skipped until
//!   scope-aware cleanup information exists,
//! - primitive types are omitted because dropping them is a no-op.
//!
//! The pass is idempotent: it skips functions that already contain explicit
//! `Statement::Drop` statements (they were annotated by a prior run or by
//! hand), to avoid double-drop markers.

use crate::{BlockId, LocalId, MirFunction, Operand, Rvalue, Statement, Terminator};
use co_type::TypeId;
use std::collections::{HashMap, HashSet, VecDeque};

/// Insert drop markers only where a local is definitely initialized and owned
/// on every path reaching a return. Other exits and uncertain states are left
/// untouched until scope-aware cleanup metadata is available.
pub fn insert_drop_glue(f: &mut MirFunction) -> usize {
    if f.blocks.iter().any(|block| {
        block
            .statements
            .iter()
            .any(|stmt| matches!(stmt, Statement::Drop { .. }))
    }) {
        return 0;
    }
    let Some(&entry_index) = f
        .blocks
        .iter()
        .position(|block| block.id == f.entry)
        .as_ref()
    else {
        return 0;
    };
    let indices: HashMap<BlockId, usize> = f
        .blocks
        .iter()
        .enumerate()
        .map(|(i, block)| (block.id, i))
        .collect();
    let params: HashSet<LocalId> = f.params.iter().map(|param| param.id).collect();
    let types: HashMap<LocalId, TypeId> = f
        .locals
        .iter()
        .map(|local| (local.id, local.type_id))
        .collect();
    let mut ambiguous_ownership = HashSet::new();
    let mut borrowed_locals = HashSet::new();
    let mut escaping_locals = HashSet::new();
    let mut copied_locals = HashSet::new();
    let mut moved_locals = HashSet::new();
    for block in &f.blocks {
        for stmt in &block.statements {
            // Assign는 dst 지역도 함께 추적하고, StoreGlobal은 rvalue만
            // 분석한다(전역은 지역 소유권 추적 대상이 아니다).
            let (dst, rvalue) = match stmt {
                Statement::Assign { dst, rvalue, .. } => (Some(dst), rvalue),
                Statement::StoreGlobal { rvalue, .. } => (None, rvalue),
                _ => continue,
            };
            {
                if let Rvalue::Ref { place, .. } = rvalue {
                    borrowed_locals.insert(place.local);
                }
                let mut moved = HashSet::new();
                collect_moves(rvalue, &mut moved);
                moved_locals.extend(moved);
                if let Rvalue::Use(Operand::Move(place)) = rvalue {
                    escaping_locals.insert(place.local);
                }
                if let Some(dst) = dst {
                    if !dst.projections.is_empty() {
                        ambiguous_ownership.insert(dst.local);
                    }
                }
                let mut copied = HashSet::new();
                let mut moved_from = HashSet::new();
                collect_nonprimitive_copies(rvalue, &types, &mut copied);
                collect_moves(rvalue, &mut moved_from);
                copied.retain(|local| !moved_from.contains(local));
                copied_locals.extend(copied.iter().copied());
                if let Some(dst) = dst {
                    if !copied.is_empty()
                        && !types
                            .get(&dst.local)
                            .copied()
                            .map(is_primitive)
                            .unwrap_or(true)
                    {
                        ambiguous_ownership.insert(dst.local);
                    }
                }
                ambiguous_ownership.extend(copied);
            }
        }
        if let Terminator::Return {
            value: Some(Operand::Copy(place)),
            ..
        } = &block.terminator
        {
            escaping_locals.insert(place.local);
            if !types
                .get(&place.local)
                .copied()
                .map(is_primitive)
                .unwrap_or(true)
            {
                copied_locals.insert(place.local);
            }
        }
        if let Terminator::Return {
            value: Some(Operand::Move(place)),
            ..
        } = &block.terminator
        {
            escaping_locals.insert(place.local);
            moved_locals.insert(place.local);
        }
        if let Terminator::Call { func, args, .. } = &block.terminator {
            for operand in std::iter::once(func).chain(args) {
                match operand {
                    Operand::Copy(place)
                        if !types
                            .get(&place.local)
                            .copied()
                            .map(is_primitive)
                            .unwrap_or(true) =>
                    {
                        ambiguous_ownership.insert(place.local);
                        copied_locals.insert(place.local);
                    }
                    Operand::Move(place) => {
                        moved_locals.insert(place.local);
                        escaping_locals.insert(place.local);
                    }
                    _ => {}
                }
            }
        }
        if let Terminator::Call { destination, .. } = &block.terminator {
            if !destination.projections.is_empty() {
                ambiguous_ownership.insert(destination.local);
            }
        }
    }
    let cyclic_blocks = find_cyclic_blocks(f, &indices);
    let mut loop_written_locals = HashSet::new();
    for block in &f.blocks {
        if cyclic_blocks.contains(&block.id) {
            for stmt in &block.statements {
                if let Statement::Assign { dst, .. } = stmt {
                    loop_written_locals.insert(dst.local);
                }
            }
            if let Terminator::Call { destination, .. } = &block.terminator {
                loop_written_locals.insert(destination.local);
            }
            // IterNext의 elem도 매 반복 쓰이는 목적지 — done edge에서
            // 미초기화로 모델링해도 has_next를 도는 한 덮어쓰기가
            // 발생하므로 보수적으로 loop-written에 포함한다.
            if let Terminator::IterNext { elem, .. } = &block.terminator {
                if elem.projections.is_empty() {
                    loop_written_locals.insert(elem.local);
                }
            }
        }
    }
    let mut overwritten_locals = HashSet::new();
    let mut incoming: Vec<Option<HashSet<LocalId>>> = vec![None; f.blocks.len()];
    incoming[entry_index] = Some(params.clone());
    let mut queue = VecDeque::from([entry_index]);

    while let Some(index) = queue.pop_front() {
        let Some(mut state) = incoming[index].clone() else {
            continue;
        };
        transfer_block(&f.blocks[index], &mut state, &mut overwritten_locals);
        for successor in f.blocks[index].terminator.successors() {
            let Some(&successor_index) = indices.get(&successor) else {
                continue;
            };
            // IterNext의 elem은 has_next(본문 진입) 경로에서만 쓰인다 —
            // done(소진/0회 반복) 경로에서는 미기록이므로 그 edge의
            // 상태에서는 초기화 집합에서 제외한다.
            let mut edge_state = state.clone();
            if let Terminator::IterNext { elem, done, .. } = &f.blocks[index].terminator {
                if successor == *done && elem.projections.is_empty() {
                    edge_state.remove(&elem.local);
                }
            }
            let changed = match &mut incoming[successor_index] {
                None => {
                    incoming[successor_index] = Some(edge_state);
                    true
                }
                Some(previous) => {
                    let intersection: HashSet<_> =
                        previous.intersection(&edge_state).copied().collect();
                    if intersection != *previous {
                        *previous = intersection;
                        true
                    } else {
                        false
                    }
                }
            };
            if changed {
                queue.push_back(successor_index);
            }
        }
    }

    let mut inserted = 0;
    for (index, block) in f.blocks.iter_mut().enumerate() {
        if !matches!(block.terminator, Terminator::Return { .. }) {
            continue;
        }
        let Some(mut initialized) = incoming[index].clone() else {
            continue;
        };
        let mut locally_overwritten = HashSet::new();
        transfer_block(block, &mut initialized, &mut locally_overwritten);
        let drop_ids: Vec<_> = f
            .locals
            .iter()
            .rev()
            .filter_map(|local| {
                (initialized.contains(&local.id)
                    && !params.contains(&local.id)
                    && !ambiguous_ownership.contains(&local.id)
                    && !(copied_locals.contains(&local.id) && !moved_locals.contains(&local.id))
                    && !borrowed_locals.contains(&local.id)
                    && !escaping_locals.contains(&local.id)
                    && !loop_written_locals.contains(&local.id)
                    && !overwritten_locals.contains(&local.id)
                    && !locally_overwritten.contains(&local.id)
                    && !is_primitive(local.type_id)
                    && local.type_id != TypeId::ERROR
                    && local.type_id != TypeId::NEVER)
                    .then_some(local.id)
            })
            .collect();
        for id in drop_ids {
            block.statements.push(Statement::Drop {
                place: crate::Place::local(id),
                span: block.span,
            });
            inserted += 1;
        }
    }
    inserted
}

fn transfer_block(
    block: &crate::BasicBlock,
    state: &mut HashSet<LocalId>,
    overwritten: &mut HashSet<LocalId>,
) {
    for stmt in &block.statements {
        match stmt {
            Statement::Assign { dst, rvalue, .. } => {
                let mut moved = HashSet::new();
                collect_moves(rvalue, &mut moved);
                for id in moved {
                    state.remove(&id);
                }
                if dst.projections.is_empty() {
                    if state.contains(&dst.local) {
                        overwritten.insert(dst.local);
                    }
                    state.insert(dst.local);
                } else {
                    // Partial writes cannot prove whole-local initialization.
                    state.remove(&dst.local);
                }
            }
            Statement::StoreGlobal { rvalue, .. } => {
                // 전역 저장도 move된 지역은 초기화 상태에서 빠진다 —
                // dst 지역 갱신은 없다.
                let mut moved = HashSet::new();
                collect_moves(rvalue, &mut moved);
                for id in moved {
                    state.remove(&id);
                }
            }
            Statement::Drop { place, .. } => {
                state.remove(&place.local);
            }
            Statement::StorageLive(local, _) | Statement::StorageDead(local, _) => {
                state.remove(local);
            }
            Statement::Nop(_) => {}
        }
    }
    match &block.terminator {
        Terminator::Call {
            func,
            args,
            destination,
            ..
        } => {
            if let Operand::Move(place) = func {
                state.remove(&place.local);
            }
            for arg in args {
                if let Operand::Move(place) = arg {
                    state.remove(&place.local);
                }
            }
            if destination.projections.is_empty() {
                if state.contains(&destination.local) {
                    overwritten.insert(destination.local);
                }
                state.insert(destination.local);
            } else {
                state.remove(&destination.local);
            }
        }
        Terminator::SwitchInt { value, .. } => {
            if let Operand::Move(place) = value {
                state.remove(&place.local);
            }
        }
        Terminator::Branch { condition, .. } => {
            if let Operand::Move(place) = condition {
                state.remove(&place.local);
            }
        }
        Terminator::Return { value, .. } => {
            // The return operand escapes the function; omit a local drop even
            // when the current HIR lowering represents it as a Copy.
            if let Some(Operand::Copy(place) | Operand::Move(place)) = value {
                state.remove(&place.local);
            }
        }
        Terminator::Throw { value, .. } => {
            // The thrown value escapes like a return operand.
            if let Operand::Copy(place) | Operand::Move(place) = value {
                state.remove(&place.local);
            }
        }
        Terminator::IterNext { iter, elem, .. } => {
            if let Operand::Move(place) = iter {
                state.remove(&place.local);
            }
            if elem.projections.is_empty() {
                if state.contains(&elem.local) {
                    overwritten.insert(elem.local);
                }
                state.insert(elem.local);
            } else {
                state.remove(&elem.local);
            }
        }
        Terminator::Goto { .. } | Terminator::Unreachable(_) => {}
    }
}

fn find_cyclic_blocks(f: &MirFunction, indices: &HashMap<BlockId, usize>) -> HashSet<BlockId> {
    let mut cyclic = HashSet::new();
    for block in &f.blocks {
        let mut pending = block.terminator.successors();
        let mut visited = HashSet::new();
        while let Some(candidate) = pending.pop() {
            if candidate == block.id {
                cyclic.insert(block.id);
                break;
            }
            if !visited.insert(candidate) {
                continue;
            }
            if let Some(&index) = indices.get(&candidate) {
                pending.extend(f.blocks[index].terminator.successors());
            }
        }
    }
    cyclic
}

fn collect_moves(rv: &Rvalue, moved: &mut HashSet<LocalId>) {
    match rv {
        Rvalue::Use(operand) => collect_operand_moves(operand, moved),
        Rvalue::BinaryOp { lhs, rhs, .. } => {
            collect_operand_moves(lhs, moved);
            collect_operand_moves(rhs, moved);
        }
        Rvalue::UnaryOp { operand, .. } | Rvalue::Cast { operand, .. } => {
            collect_operand_moves(operand, moved)
        }
        Rvalue::Aggregate { operands, .. } => {
            for operand in operands {
                collect_operand_moves(operand, moved);
            }
        }
        Rvalue::Closure { captures, .. } => {
            for c in captures {
                collect_operand_moves(&c.operand, moved);
            }
        }
        Rvalue::Ref { .. }
        | Rvalue::Discriminant(_)
        | Rvalue::IsVariant { .. }
        | Rvalue::Len(_) => {}
    }
}

fn collect_operand_moves(operand: &Operand, moved: &mut HashSet<LocalId>) {
    if let Operand::Move(place) = operand {
        moved.insert(place.local);
    }
}

fn collect_nonprimitive_copies(
    rv: &Rvalue,
    types: &HashMap<LocalId, TypeId>,
    copied: &mut HashSet<LocalId>,
) {
    let mut inspect = |operand: &Operand| {
        if let Operand::Copy(place) = operand {
            if !types
                .get(&place.local)
                .copied()
                .map(is_primitive)
                .unwrap_or(true)
            {
                copied.insert(place.local);
            }
        }
    };
    match rv {
        Rvalue::Use(operand) => inspect(operand),
        Rvalue::BinaryOp { lhs, rhs, .. } => {
            inspect(lhs);
            inspect(rhs);
        }
        Rvalue::UnaryOp { operand, .. } | Rvalue::Cast { operand, .. } => inspect(operand),
        Rvalue::Aggregate { operands, .. } => {
            for operand in operands {
                inspect(operand);
            }
        }
        Rvalue::Closure { captures, .. } => {
            for c in captures {
                inspect(&c.operand);
            }
        }
        Rvalue::Ref { .. } => {}
        Rvalue::Discriminant(_) | Rvalue::IsVariant { .. } | Rvalue::Len(_) => {}
    }
}

fn is_primitive(ty: TypeId) -> bool {
    matches!(
        ty,
        TypeId::BOOL
            | TypeId::INT8
            | TypeId::INT16
            | TypeId::INT32
            | TypeId::INT64
            | TypeId::UINT8
            | TypeId::UINT16
            | TypeId::UINT32
            | TypeId::UINT64
            | TypeId::FLOAT32
            | TypeId::FLOAT64
            | TypeId::CHAR
            | TypeId::UNIT
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BasicBlock, Constant, Local, MirFunction, Operand, Place, Rvalue, Statement, Terminator,
    };
    use co_span::Span;
    use co_symbol::SymbolId;
    use co_type::TypeId;

    fn sp() -> Span {
        Span::zero()
    }

    #[test]
    fn drops_inserted_before_return_for_owned_locals() {
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        // _1: param, _2: String local, _3: int local.
        f.params.push(Local::new(LocalId(1), TypeId::STRING));
        f.locals.push(Local::new(LocalId(1), TypeId::STRING));
        f.locals.push(Local::new(LocalId(2), TypeId::STRING));
        f.locals.push(Local::new(LocalId(3), TypeId::INT64));

        let mut bb = BasicBlock::new(crate::BlockId(0));
        bb.push(Statement::Assign {
            dst: Place::local(LocalId(2)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::str("hi"))),
            span: sp(),
        });
        bb.push(Statement::Assign {
            dst: Place::local(LocalId(3)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::int(1, TypeId::INT64))),
            span: sp(),
        });
        bb.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(bb);

        let n = insert_drop_glue(&mut f);
        assert_eq!(n, 1, "only the initialized String local gets a drop");
        let last = f.blocks[0].statements.last().unwrap();
        match last {
            Statement::Drop { place, .. } => assert_eq!(place.local, LocalId(2)),
            other => panic!("expected Drop, got {:?}", other),
        }
    }

    #[test]
    fn moved_locals_are_not_dropped() {
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(1), TypeId::STRING));
        f.locals.push(Local::new(LocalId(2), TypeId::STRING));

        let mut bb = BasicBlock::new(crate::BlockId(0));
        bb.push(Statement::Assign {
            dst: Place::local(LocalId(2)),
            rvalue: Rvalue::Use(Operand::Move(Place::local(LocalId(1)))),
            span: sp(),
        });
        bb.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(bb);

        let n = insert_drop_glue(&mut f);
        assert_eq!(n, 1, "moved _1 skipped; _2 (still owned) dropped");
        match f.blocks[0].statements.last().unwrap() {
            Statement::Drop { place, .. } => assert_eq!(place.local, LocalId(2)),
            other => panic!("expected Drop, got {:?}", other),
        }
    }

    #[test]
    fn goto_blocks_get_no_drops() {
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(1), TypeId::STRING));
        let mut bb = BasicBlock::new(crate::BlockId(0));
        bb.push(Statement::Assign {
            dst: Place::local(LocalId(1)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::str("ready"))),
            span: sp(),
        });
        bb.set_terminator(Terminator::Goto {
            target: crate::BlockId(1),
            span: sp(),
        });
        f.blocks.push(bb);
        let mut bb1 = BasicBlock::new(crate::BlockId(1));
        bb1.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(bb1);

        let n = insert_drop_glue(&mut f);
        assert_eq!(n, 1, "only the returning block receives drop glue");
        assert!(matches!(
            f.blocks[0].statements.as_slice(),
            [Statement::Assign { .. }]
        ));
        assert!(matches!(f.blocks[1].statements[0], Statement::Drop { .. }));
    }

    #[test]
    fn nonprimitive_return_operand_is_transferred_not_dropped() {
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::STRING, sp());
        f.locals.push(Local::new(LocalId(0), TypeId::STRING));
        let mut bb = BasicBlock::new(crate::BlockId(0));
        bb.push(Statement::Assign {
            dst: Place::local(LocalId(0)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::str("returned"))),
            span: sp(),
        });
        bb.set_terminator(Terminator::Return {
            value: Some(Operand::Copy(Place::local(LocalId(0)))),
            span: sp(),
        });
        f.blocks.push(bb);

        assert_eq!(insert_drop_glue(&mut f), 0);
    }

    #[test]
    fn call_argument_is_not_dropped_after_possible_escape() {
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(0), TypeId::STRING));
        f.locals.push(Local::new(LocalId(1), TypeId::INT64));
        let mut bb = BasicBlock::new(crate::BlockId(0));
        bb.push(Statement::Assign {
            dst: Place::local(LocalId(0)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::str("possibly escaped"))),
            span: sp(),
        });
        bb.set_terminator(Terminator::Call {
            func: Operand::Constant(Constant::Function(SymbolId::INVALID)),
            args: vec![Operand::Copy(Place::local(LocalId(0)))],
            destination: Place::local(LocalId(1)),
            target: crate::BlockId(1),
            span: sp(),
        });
        f.blocks.push(bb);
        let mut ret = BasicBlock::new(crate::BlockId(1));
        ret.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(ret);

        assert_eq!(insert_drop_glue(&mut f), 0);
        assert!(f.blocks.iter().all(|block| block.statements.iter().all(|statement| !matches!(statement, Statement::Drop { place, .. } if place.local == LocalId(0)))));
    }

    #[test]
    fn borrowed_local_is_not_dropped_without_lifetime_information() {
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(0), TypeId::STRING));
        f.locals.push(Local::new(LocalId(1), TypeId::new(700)));
        let mut bb = BasicBlock::new(crate::BlockId(0));
        bb.push(Statement::Assign {
            dst: Place::local(LocalId(1)),
            rvalue: Rvalue::Ref {
                place: Place::local(LocalId(0)),
                mutable: false,
            },
            span: sp(),
        });
        bb.set_terminator(Terminator::Return {
            value: Some(Operand::Copy(Place::local(LocalId(1)))),
            span: sp(),
        });
        f.blocks.push(bb);

        assert_eq!(insert_drop_glue(&mut f), 0);
        assert!(f.blocks[0]
            .statements
            .iter()
            .all(|stmt| !matches!(stmt, Statement::Drop { .. })));
    }

    #[test]
    fn copy_then_move_transfers_ownership_to_one_destination() {
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(0), TypeId::STRING));
        f.locals.push(Local::new(LocalId(1), TypeId::STRING));
        let mut bb = BasicBlock::new(crate::BlockId(0));
        bb.push(Statement::Assign {
            dst: Place::local(LocalId(0)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::str("owned"))),
            span: sp(),
        });
        bb.push(Statement::Assign {
            dst: Place::local(LocalId(1)),
            rvalue: Rvalue::Use(Operand::Copy(Place::local(LocalId(0)))),
            span: sp(),
        });
        bb.push(Statement::Assign {
            dst: Place::local(LocalId(1)),
            rvalue: Rvalue::Use(Operand::Move(Place::local(LocalId(0)))),
            span: sp(),
        });
        bb.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(bb);

        assert_eq!(insert_drop_glue(&mut f), 0);
        assert!(f.blocks[0]
            .statements
            .iter()
            .all(|stmt| !matches!(stmt, Statement::Drop { .. })));
    }

    #[test]
    fn ambiguous_nonprimitive_copy_is_not_dropped() {
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(0), TypeId::STRING));
        f.locals.push(Local::new(LocalId(1), TypeId::STRING));
        let mut bb = BasicBlock::new(crate::BlockId(0));
        bb.push(Statement::Assign {
            dst: Place::local(LocalId(0)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::str("source"))),
            span: sp(),
        });
        bb.push(Statement::Assign {
            dst: Place::local(LocalId(1)),
            rvalue: Rvalue::Use(Operand::Copy(Place::local(LocalId(0)))),
            span: sp(),
        });
        bb.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(bb);

        assert_eq!(insert_drop_glue(&mut f), 0);
        assert!(f.blocks[0]
            .statements
            .iter()
            .all(|stmt| !matches!(stmt, Statement::Drop { .. })));
    }

    #[test]
    fn local_assigned_in_loop_is_not_dropped_without_iteration_liveness() {
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(0), TypeId::STRING));
        let mut header = BasicBlock::new(crate::BlockId(0));
        header.set_terminator(Terminator::Branch {
            condition: Operand::Constant(Constant::bool_(true)),
            true_block: crate::BlockId(1),
            false_block: crate::BlockId(2),
            span: sp(),
        });
        f.blocks.push(header);
        let mut body = BasicBlock::new(crate::BlockId(1));
        body.push(Statement::Assign {
            dst: Place::local(LocalId(0)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::str("iteration"))),
            span: sp(),
        });
        body.set_terminator(Terminator::Goto {
            target: crate::BlockId(0),
            span: sp(),
        });
        f.blocks.push(body);
        let mut exit = BasicBlock::new(crate::BlockId(2));
        exit.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(exit);

        assert_eq!(insert_drop_glue(&mut f), 0);
        assert!(f.blocks[2].statements.is_empty());
    }

    #[test]
    fn uninitialized_local_is_never_dropped() {
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(0), TypeId::STRING));
        let mut bb = BasicBlock::new(crate::BlockId(0));
        bb.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(bb);

        assert_eq!(insert_drop_glue(&mut f), 0);
        assert!(f.blocks[0].statements.is_empty());
    }

    #[test]
    fn branch_only_initialization_is_not_dropped_at_join() {
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(0), TypeId::BOOL));
        f.locals.push(Local::new(LocalId(1), TypeId::STRING));

        let mut entry = BasicBlock::new(crate::BlockId(0));
        entry.set_terminator(Terminator::Branch {
            condition: Operand::Constant(Constant::bool_(true)),
            true_block: crate::BlockId(1),
            false_block: crate::BlockId(2),
            span: sp(),
        });
        f.blocks.push(entry);

        let mut initialized = BasicBlock::new(crate::BlockId(1));
        initialized.push(Statement::Assign {
            dst: Place::local(LocalId(1)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::str("maybe"))),
            span: sp(),
        });
        initialized.set_terminator(Terminator::Goto {
            target: crate::BlockId(3),
            span: sp(),
        });
        f.blocks.push(initialized);

        let mut uninitialized = BasicBlock::new(crate::BlockId(2));
        uninitialized.set_terminator(Terminator::Goto {
            target: crate::BlockId(3),
            span: sp(),
        });
        f.blocks.push(uninitialized);

        let mut join = BasicBlock::new(crate::BlockId(3));
        join.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(join);

        assert_eq!(insert_drop_glue(&mut f), 0);
        assert!(f.blocks[3].statements.is_empty());
    }

    #[test]
    fn a_move_on_one_branch_prevents_drop_at_join() {
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(0), TypeId::BOOL));
        f.locals.push(Local::new(LocalId(1), TypeId::STRING));
        f.locals.push(Local::new(LocalId(2), TypeId::STRING));

        let mut entry = BasicBlock::new(crate::BlockId(0));
        entry.push(Statement::Assign {
            dst: Place::local(LocalId(1)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::str("owned"))),
            span: sp(),
        });
        entry.set_terminator(Terminator::Branch {
            condition: Operand::Constant(Constant::bool_(true)),
            true_block: crate::BlockId(1),
            false_block: crate::BlockId(2),
            span: sp(),
        });
        f.blocks.push(entry);

        let mut moved = BasicBlock::new(crate::BlockId(1));
        moved.push(Statement::Assign {
            dst: Place::local(LocalId(2)),
            rvalue: Rvalue::Use(Operand::Move(Place::local(LocalId(1)))),
            span: sp(),
        });
        moved.set_terminator(Terminator::Goto {
            target: crate::BlockId(3),
            span: sp(),
        });
        f.blocks.push(moved);

        let mut kept = BasicBlock::new(crate::BlockId(2));
        kept.set_terminator(Terminator::Goto {
            target: crate::BlockId(3),
            span: sp(),
        });
        f.blocks.push(kept);

        let mut join = BasicBlock::new(crate::BlockId(3));
        join.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(join);

        assert_eq!(insert_drop_glue(&mut f), 0);
        assert!(f.blocks[3].statements.is_empty());
    }

    #[test]
    fn idempotent_second_run_inserts_nothing() {
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(1), TypeId::STRING));
        let mut bb = BasicBlock::new(crate::BlockId(0));
        bb.push(Statement::Assign {
            dst: Place::local(LocalId(1)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::str("ready"))),
            span: sp(),
        });
        bb.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(bb);

        assert_eq!(insert_drop_glue(&mut f), 1);
        assert_eq!(insert_drop_glue(&mut f), 0, "second run must be a no-op");
    }

    #[test]
    fn iter_next_elem_is_initialized_only_on_has_next_edge() {
        // IterNext의 elem은 has_next(본문) 경로에서만 쓰인다 —
        // done(소진/0회) 경로의 Return에서는 미기록이므로 Drop을
        // 삽입하면 안 된다.
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(1), TypeId::STRING));

        let mut head = BasicBlock::new(crate::BlockId(0));
        head.set_terminator(Terminator::IterNext {
            iter: Operand::Constant(Constant::int(0, TypeId::INT64)),
            elem: Place::local(LocalId(1)),
            has_next: crate::BlockId(1),
            done: crate::BlockId(2),
            span: sp(),
        });
        f.blocks.push(head);

        let mut body = BasicBlock::new(crate::BlockId(1));
        body.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(body);

        let mut done = BasicBlock::new(crate::BlockId(2));
        done.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(done);

        assert_eq!(insert_drop_glue(&mut f), 1, "only has_next path drops elem");
        assert!(matches!(
            f.blocks[1].statements.last(),
            Some(Statement::Drop { place, .. }) if place.local == LocalId(1)
        ));
        assert!(
            f.blocks[2].statements.is_empty(),
            "done path must not drop the never-written elem"
        );
    }
}
