//! SSA (Static Single Assignment) conversion for MIR.
//!
//! # Approach
//!
//! This is a **per-block SSA conversion with documented limitations**, not a
//! full pruned-SSA transformation with dominance-frontier φ placement:
//!
//! - Within a single basic block, every re-assignment of a local creates a
//!   fresh SSA *version* (a new `Local` appended to the function's local
//!   list) and all uses later in that block are rewritten to the newest
//!   version.
//! - At block boundaries no φ nodes are inserted: uses of a local that is
//!   not assigned earlier in the block keep referencing the original
//!   (entry) version.
//!
//! **Limitation:** for values produced in one block and consumed in another
//! (loops, branches), the consumer sees the original version, which may be
//! stale for re-assigned locals. Full φ placement at join points requires a
//! dominator-tree computation over the CFG and a `Statement::Phi` variant;
//! both are future work. The conversion is semantics-preserving for
//! straight-line blocks and is intended as value-tracking infrastructure
//! for later optimization passes.
//!
//! Parameters (`params`) are never versioned — they are the function's
//! calling convention. Locals that are only ever assigned once are reused
//! as their own SSA version (no fresh local is allocated).

use crate::{Local, LocalId, MirFunction, Operand, Place, Rvalue, Statement, Terminator};

/// Convert a function into per-block SSA form (see module docs).
///
/// Returns the number of fresh SSA versions created.
pub fn to_ssa(f: &mut MirFunction) -> u32 {
    let param_ids: Vec<LocalId> = f.params.iter().map(|p| p.id).collect();
    let mut next_local = f
        .locals
        .iter()
        .map(|l| l.id.0)
        .max()
        .map(|m| m + 1)
        .unwrap_or(0);
    // Pre-computed local metadata (type, name) — keyed by original id. New
    // SSA versions inherit the metadata of the local they version.
    let meta: std::collections::HashMap<u32, (co_type::TypeId, Option<co_symbol::SymbolId>)> = f
        .locals
        .iter()
        .map(|l| (l.id.0, (l.type_id, l.name)))
        .collect();
    let mut created = 0u32;

    for block in &mut f.blocks {
        // version[original] = newest SSA version in this block.
        let mut version: std::collections::HashMap<u32, LocalId> = std::collections::HashMap::new();
        // Locals assigned earlier in this block: a local's *first* assignment
        // keeps the original id (the local is its own first SSA version).
        let mut assigned_here: std::collections::HashSet<u32> = std::collections::HashSet::new();

        for stmt in &mut block.statements {
            match stmt {
                Statement::Assign { dst, rvalue, span } => {
                    rewrite_rvalue(rvalue, &version);
                    match dst {
                        Place { local, projections } if projections.is_empty() => {
                            if param_ids.contains(local) {
                                // Never version parameters.
                                continue;
                            }
                            let orig = *local;
                            if !assigned_here.contains(&orig.0) {
                                // First assignment in this block.
                                assigned_here.insert(orig.0);
                                continue;
                            }
                            // Re-assignment: create a fresh SSA version.
                            let (src_ty, src_name) = meta
                                .get(&orig.0)
                                .copied()
                                .unwrap_or((co_type::TypeId::ERROR, None));
                            let mut new_local = Local::new(LocalId(next_local), src_ty);
                            new_local.mutable = true;
                            new_local.name = src_name;
                            let vid = LocalId(next_local);
                            next_local += 1;
                            created += 1;
                            f.locals.push(new_local);
                            version.insert(orig.0, vid);
                            assigned_here.insert(vid.0);
                            *local = vid;
                        }
                        _ => {
                            // Projected stores (field/index writes) do not
                            // rebind the local itself.
                            rewrite_place(dst, &version);
                        }
                    }
                    let _ = span;
                }
                Statement::StoreGlobal { rvalue, .. } => {
                    // 전역은 SSA 지역이 아니므로 dst 버저닝 없이
                    // rvalue의 지역 참조만 새 버전으로 재작성한다.
                    rewrite_rvalue(rvalue, &version);
                }
                Statement::Drop { place, .. } => rewrite_place(place, &version),
                Statement::StorageLive(id, _) | Statement::StorageDead(id, _) => {
                    if let Some(v) = version.get(&id.0) {
                        *id = *v;
                    }
                }
                Statement::Nop(_) => {}
            }
        }

        rewrite_terminator(&mut block.terminator, &version);
    }

    created
}

fn rewrite_rvalue(rv: &mut Rvalue, version: &std::collections::HashMap<u32, LocalId>) {
    match rv {
        Rvalue::Use(op) => rewrite_operand(op, version),
        Rvalue::BinaryOp { lhs, rhs, .. } => {
            rewrite_operand(lhs, version);
            rewrite_operand(rhs, version);
        }
        Rvalue::UnaryOp { operand, .. } => rewrite_operand(operand, version),
        Rvalue::Aggregate { operands, .. } => {
            for op in operands {
                rewrite_operand(op, version);
            }
        }
        Rvalue::Cast { operand, .. } => rewrite_operand(operand, version),
        Rvalue::Ref { place, .. }
        | Rvalue::Discriminant(place)
        | Rvalue::IsVariant { place, .. }
        | Rvalue::Len(place) => rewrite_place(place, version),
        Rvalue::Closure { captures, .. } => {
            for c in captures {
                rewrite_operand(&mut c.operand, version);
            }
        }
    }
}

fn rewrite_terminator(term: &mut Terminator, version: &std::collections::HashMap<u32, LocalId>) {
    match term {
        Terminator::Return { value, .. } => {
            if let Some(value) = value {
                rewrite_operand(value, version);
            }
        }
        Terminator::Goto { .. } | Terminator::Unreachable(_) => {}
        Terminator::Throw { value, .. } => rewrite_operand(value, version),
        Terminator::SwitchInt { value, .. } => rewrite_operand(value, version),
        Terminator::Branch { condition, .. } => rewrite_operand(condition, version),
        Terminator::Call {
            func,
            args,
            destination,
            ..
        } => {
            rewrite_operand(func, version);
            for a in args {
                rewrite_operand(a, version);
            }
            // Call destination is treated like an assignment target: version
            // it if it is a bare local (the caller of this pass handles
            // re-assignments through Statement::Assign; a Call always
            // produces a fresh value).
            if destination.projections.is_empty() && !version.is_empty() {
                rewrite_place(destination, version);
            }
        }
        Terminator::IterNext { iter, elem, .. } => {
            rewrite_operand(iter, version);
            if elem.projections.is_empty() && !version.is_empty() {
                rewrite_place(elem, version);
            }
        }
    }
}

fn rewrite_operand(op: &mut Operand, version: &std::collections::HashMap<u32, LocalId>) {
    if let Operand::Copy(place) | Operand::Move(place) = op {
        rewrite_place(place, version);
    }
}

fn rewrite_place(place: &mut Place, version: &std::collections::HashMap<u32, LocalId>) {
    if let Some(v) = version.get(&place.local.0) {
        place.local = *v;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BasicBlock, BinOp, Constant, MirFunction, Operand, Place, Rvalue, Statement, Terminator,
    };
    use co_span::Span;
    use co_symbol::SymbolId;
    use co_type::TypeId;

    fn sp() -> Span {
        Span::zero()
    }

    fn ty() -> TypeId {
        TypeId::INT64
    }

    /// Build:
    /// bb0: _1 = 1; _1 = _1 + 1; _2 = _1 * 2; goto bb1
    /// bb1: _3 = _1 + 1; return
    fn sample_function() -> MirFunction {
        let mut f = MirFunction::new(SymbolId::INVALID, ty(), sp());
        let l1 = crate::Local::new(LocalId(1), ty()).with_name(SymbolId(9));
        let l2 = crate::Local::new(LocalId(2), ty());
        let l3 = crate::Local::new(LocalId(3), ty());
        f.locals.push(l1.clone());
        f.locals.push(l2.clone());
        f.locals.push(l3.clone());
        f.params.clear();

        let mut bb0 = BasicBlock::new(crate::BlockId(0));
        bb0.push(Statement::Assign {
            dst: Place::local(LocalId(1)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::int(1, ty()))),
            span: sp(),
        });
        bb0.push(Statement::Assign {
            dst: Place::local(LocalId(1)),
            rvalue: Rvalue::BinaryOp {
                op: BinOp::Add,
                lhs: Operand::Copy(Place::local(LocalId(1))),
                rhs: Operand::Constant(Constant::int(1, ty())),
            },
            span: sp(),
        });
        bb0.push(Statement::Assign {
            dst: Place::local(LocalId(2)),
            rvalue: Rvalue::BinaryOp {
                op: BinOp::Mul,
                lhs: Operand::Copy(Place::local(LocalId(1))),
                rhs: Operand::Constant(Constant::int(2, ty())),
            },
            span: sp(),
        });
        bb0.set_terminator(Terminator::Goto {
            target: crate::BlockId(1),
            span: sp(),
        });

        let mut bb1 = BasicBlock::new(crate::BlockId(1));
        bb1.push(Statement::Assign {
            dst: Place::local(LocalId(3)),
            rvalue: Rvalue::BinaryOp {
                op: BinOp::Add,
                lhs: Operand::Copy(Place::local(LocalId(1))),
                rhs: Operand::Constant(Constant::int(1, ty())),
            },
            span: sp(),
        });
        bb1.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });

        f.blocks.push(bb0);
        f.blocks.push(bb1);
        f
    }

    #[test]
    fn reassignment_creates_version_and_rewrites_uses_in_block() {
        let mut f = sample_function();
        let created = to_ssa(&mut f);
        // One fresh version for the second assignment to _1 (first assignment
        // keeps the original id; _2 and _3 are single-assignment locals).
        assert_eq!(created, 1);

        let bb0 = &f.blocks[0];
        // Second assign's destination must be the new version (id 4).
        match &bb0.statements[1] {
            Statement::Assign { dst, rvalue, .. } => {
                assert_eq!(
                    dst.local.0, 4,
                    "fresh version id appended after existing locals"
                );
                match rvalue {
                    Rvalue::BinaryOp {
                        lhs: Operand::Copy(p),
                        ..
                    } => {
                        // The use of _1 inside the rhs of the same statement
                        // still refers to the previous (first) version — the
                        // original _1, since the first assignment kept its id.
                        assert_eq!(p.local.0, 1);
                    }
                    other => panic!("unexpected rvalue: {:?}", other),
                }
            }
            other => panic!("unexpected statement: {:?}", other),
        }
        // The multiply in the same block must use the new version.
        match &bb0.statements[2] {
            Statement::Assign {
                rvalue:
                    Rvalue::BinaryOp {
                        lhs: Operand::Copy(p),
                        ..
                    },
                ..
            } => {
                assert_eq!(
                    p.local.0, 4,
                    "use after re-assignment rewritten to SSA version"
                );
            }
            other => panic!("unexpected statement: {:?}", other),
        }
        // bb1 (no in-block assignment) keeps referring to the original local.
        let bb1 = &f.blocks[1];
        match &bb1.statements[0] {
            Statement::Assign {
                rvalue:
                    Rvalue::BinaryOp {
                        lhs: Operand::Copy(p),
                        ..
                    },
                ..
            } => {
                assert_eq!(
                    p.local.0, 1,
                    "cross-block use keeps entry version (documented limitation)"
                );
            }
            other => panic!("unexpected statement: {:?}", other),
        }
        // The versioned local was appended with the same name.
        let v = f
            .locals
            .iter()
            .find(|l| l.id.0 == 4)
            .expect("version local");
        assert_eq!(v.name, Some(SymbolId(9)));
    }

    #[test]
    fn params_are_never_versioned() {
        let mut f = sample_function();
        // Make local 1 a parameter.
        f.params.push(crate::Local::new(LocalId(1), ty()));
        let created = to_ssa(&mut f);
        assert_eq!(created, 0, "parameter assignments are not versioned");
        let bb0 = &f.blocks[0];
        match &bb0.statements[1] {
            Statement::Assign { dst, .. } => assert_eq!(dst.local.0, 1),
            other => panic!("unexpected statement: {:?}", other),
        }
    }

    #[test]
    fn terminator_operands_are_rewritten() {
        let mut f = MirFunction::new(SymbolId::INVALID, ty(), sp());
        f.locals.push(crate::Local::new(LocalId(0), ty()));
        let mut bb = BasicBlock::new(crate::BlockId(0));
        bb.push(Statement::Assign {
            dst: Place::local(LocalId(0)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::bool_(true))),
            span: sp(),
        });
        // Second assignment creates a version used by the branch condition.
        bb.push(Statement::Assign {
            dst: Place::local(LocalId(0)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::bool_(false))),
            span: sp(),
        });
        bb.set_terminator(Terminator::Branch {
            condition: Operand::Copy(Place::local(LocalId(0))),
            true_block: crate::BlockId(1),
            false_block: crate::BlockId(2),
            span: sp(),
        });
        f.blocks.push(bb);

        let created = to_ssa(&mut f);
        assert_eq!(
            created, 1,
            "second assignment versions; the first keeps the original id"
        );
        match &f.blocks[0].terminator {
            Terminator::Branch {
                condition: Operand::Copy(p),
                ..
            } => {
                assert_eq!(p.local.0, 1, "terminator condition uses newest SSA version");
            }
            other => panic!("unexpected terminator: {:?}", other),
        }
    }
}
