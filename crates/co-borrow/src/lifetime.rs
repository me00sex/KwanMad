//! Lifetime (region) inference over MIR.
//!
//! # Approach (documented)
//!
//! A *region* is the set of CFG points at which a reference value is still
//! live. The inference is a standard **backward liveness fixpoint** restricted
//! to reference values:
//!
//! 1. Every `Rvalue::Ref { place, .. }` *generates* the pair
//!    `(ref_local, lender_local)` (the borrow) at that program point.
//! 2. An assignment overwriting `ref_local` (or a `Drop` of it) *kills* the
//!    pair's liveness.
//! 3. Liveness flows backwards through the CFG: `in[b] = gen[b] ∪ (out[b] −
//!    kill[b])`, `out[b] = ∪ in[succ(b)]`, iterated to a fixpoint.
//!
//! The result is one [`Region`] per borrow site, spanning from the borrow to
//! the last point where the reference can still be used (which may cross
//! basic blocks through loops/branches).
//!
//! Two checks run on top of the regions:
//! - **Borrow outlives owner**: if the lender local is overwritten by an
//!   assignment at a point where the borrow region is still live (the lender
//!   is re-assigned inside a block that is part of the region's liveness
//!   reach), a `BorrowOutlivesOwner` error is emitted.
//! - **Multiple live mutable borrows**: if two `Ref { mutable: true }`
//!   regions for the same lender overlap, a `MutableAlias` error is emitted.
//!
//! Limitations: regions are value-liveness based (not lexical scopes);
//! `Deref` projections are treated conservatively as uses of the whole
//! local; no two-phase-borrow or NLL exception handling.

use crate::BorrowError;
use co_mir::{BlockId, LocalId, MirFunction, Rvalue, Statement};
use co_span::Span;
use co_symbol::SymbolTable;
use std::collections::{HashMap, HashSet};

/// One inferred region: a borrow of `lender` held by `ref_local`, live over
/// the listed CFG points.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    /// The local holding the reference value.
    pub ref_local: LocalId,
    /// The local being borrowed.
    pub lender: LocalId,
    /// `true` for `&mut` borrows.
    pub mutable: bool,
    /// Block and statement index where the borrow is created.
    pub start: (BlockId, usize),
    /// Block and statement index of the last point where the reference is
    /// live (`None` = live to the end of the CFG / escaping the function).
    pub end: Option<(BlockId, usize)>,
    /// Blocks the region spans.
    pub blocks: HashSet<u32>,
}

/// Result of lifetime inference over one function.
#[derive(Clone, Debug, Default)]
pub struct LifetimeInference {
    /// Regions inferred from borrow sites, in creation order.
    pub regions: Vec<Region>,
    /// Violations found (borrow outlives owner, mutable aliasing).
    pub errors: Vec<BorrowError>,
}

impl LifetimeInference {
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }
}

/// Run lifetime inference over a MIR function.
///
/// `symbols` is optional; when given, error messages use the variable's
/// source name instead of the MIR local id.
pub fn infer(f: &MirFunction, symbols: Option<&SymbolTable>) -> LifetimeInference {
    let param_ids: HashSet<u32> = f.params.iter().map(|p| p.id.0).collect();

    // ---- collect per-block events --------------------------------------
    // (ref_local, lender, mutable) generated at (block, idx)
    type GenEvents = Vec<HashMap<usize, Vec<(u32, u32, bool, Span)>>>;
    let mut gens: GenEvents = Vec::new();
    // ref_local killed at (block, idx) (overwritten or dropped)
    let mut kills: Vec<HashMap<usize, Vec<u32>>> = Vec::new();
    // lender overwrites at (block, idx)
    let mut overwrites: Vec<HashMap<usize, u32>> = Vec::new();
    let mut successors: Vec<Vec<BlockId>> = Vec::new();

    for block in &f.blocks {
        let mut g: HashMap<usize, Vec<(u32, u32, bool, Span)>> = HashMap::new();
        let mut k: HashMap<usize, Vec<u32>> = HashMap::new();
        let mut o: HashMap<usize, u32> = HashMap::new();
        for (idx, stmt) in block.statements.iter().enumerate() {
            match stmt {
                Statement::Assign { dst, rvalue, span } => {
                    if let Rvalue::Ref { place, mutable } = rvalue {
                        g.entry(idx).or_default().push((
                            dst.local.0,
                            place.local.0,
                            *mutable,
                            *span,
                        ));
                    }
                    if dst.projections.is_empty() {
                        // Overwriting the ref local kills its liveness;
                        // overwriting any local marks a lender overwrite.
                        k.entry(idx).or_default().push(dst.local.0);
                        o.entry(idx).or_insert(dst.local.0);
                    }
                }
                Statement::StoreGlobal {
                    rvalue: Rvalue::Ref { place, mutable },
                    span,
                    ..
                } => {
                    // 전역에 새는 borrow — ref local이 없으므로 sentinel
                    // id(u32::MAX)로 기록한다. kill 대상이 아니라 borrow가
                    // 함수 끝까지 live로 취급돼 보수적으로 region이
                    // 넓어진다.
                    g.entry(idx)
                        .or_default()
                        .push((u32::MAX, place.local.0, *mutable, *span));
                }
                Statement::StoreGlobal { .. } => {}
                Statement::Drop { place, .. } => {
                    k.entry(idx).or_default().push(place.local.0);
                }
                _ => {}
            }
        }
        gens.push(g);
        kills.push(k);
        overwrites.push(o);
        successors.push(block.terminator.successors());
    }

    // ---- backward liveness fixpoint ------------------------------------
    // live[b] = set of (ref, lender, mutable) live at block *entry*.
    let n = f.blocks.len();
    let mut live_in: Vec<HashSet<(u32, u32, bool)>> = vec![HashSet::new(); n];
    let mut live_out: Vec<HashSet<(u32, u32, bool)>> = vec![HashSet::new(); n];

    let mut changed = true;
    let mut iterations = 0;
    while changed && iterations <= n + 2 {
        changed = false;
        iterations += 1;
        for b in (0..n).rev() {
            // out = union of successors' in
            let mut out: HashSet<(u32, u32, bool)> = HashSet::new();
            for succ in &successors[b] {
                if let Some(s) = block_index(f, *succ) {
                    out.extend(live_in[s].iter().copied());
                }
            }
            // Walk the block backwards: in = out adjusted by gen/kill.
            let mut cur = out.clone();
            let last_idx = f.blocks[b].statements.len();
            for idx in (0..last_idx).rev() {
                for r in kills[b].get(&idx).into_iter().flatten() {
                    cur.retain(|(refl, _, _)| refl != r);
                }
                for (refl, lender, m, _) in gens[b].get(&idx).into_iter().flatten() {
                    cur.insert((*refl, *lender, *m));
                }
            }
            if cur != live_in[b] || out != live_out[b] {
                live_in[b] = cur;
                live_out[b] = out;
                changed = true;
            }
        }
    }

    // ---- build regions ---------------------------------------------------
    let mut inf = LifetimeInference::default();
    for (b, block) in f.blocks.iter().enumerate() {
        for (idx, stmt) in block.statements.iter().enumerate() {
            // Assign의 ref 지역은 dst local이 추적 키고, StoreGlobal은
            // 지역이 없으므로 sentinel id를 쓴다(kill되지 않아 끝까지 live).
            let borrow = match stmt {
                Statement::Assign {
                    dst,
                    rvalue: Rvalue::Ref { place, mutable },
                    ..
                } => Some((dst.local, place, *mutable)),
                Statement::StoreGlobal {
                    rvalue: Rvalue::Ref { place, mutable },
                    ..
                } => Some((LocalId(u32::MAX), place, *mutable)),
                _ => None,
            };
            if let Some((ref_local, place, mutable)) = borrow {
                // Determine how far this borrow is live: walk forward from
                // (b, idx) within the block; if still live at the block end
                // (present in live_out[b]), the region escapes the block.
                let lender = place.local;
                let key = (ref_local.0, lender.0, mutable);
                let mut end: Option<(BlockId, usize)> = None;
                let mut blocks_spanned: HashSet<u32> = HashSet::new();
                blocks_spanned.insert(block.id.0);
                let mut last = idx;
                // Scan the remainder of this block for the last kill point.
                let mut killed = false;
                for j in (idx + 1)..block.statements.len() {
                    if kills[b]
                        .get(&j)
                        .into_iter()
                        .flatten()
                        .any(|r| *r == ref_local.0)
                    {
                        killed = true;
                        last = j;
                        break;
                    }
                    if gens[b]
                        .get(&j)
                        .into_iter()
                        .flatten()
                        .any(|(r, _, _, _)| *r == ref_local.0)
                    {
                        // re-borrow of the same ref local — previous region dead
                        killed = true;
                        last = j;
                        break;
                    }
                }
                if killed {
                    end = Some((block.id, last));
                } else if live_out[b].contains(&key) {
                    // Live across block boundaries: region escapes; record
                    // successor blocks transitively (bounded by fixpoint
                    // sets that still contain the key).
                    let mut queue: Vec<usize> = successors[b]
                        .iter()
                        .filter_map(|s| block_index(f, *s))
                        .collect();
                    let mut seen: HashSet<usize> = HashSet::new();
                    while let Some(s) = queue.pop() {
                        if !seen.insert(s) {
                            continue;
                        }
                        blocks_spanned.insert(f.blocks[s].id.0);
                        if live_in[s].contains(&key) {
                            end = Some((f.blocks[s].id, f.blocks[s].statements.len()));
                            for succ in &successors[s] {
                                if let Some(si) = block_index(f, *succ) {
                                    if live_in[si].contains(&key) {
                                        queue.push(si);
                                    }
                                }
                            }
                        }
                    }
                }
                inf.regions.push(Region {
                    ref_local,
                    lender,
                    mutable,
                    start: (block.id, idx),
                    end,
                    blocks: blocks_spanned,
                });
            }
        }
    }

    // ---- checks ----------------------------------------------------------
    let name_of = |id: LocalId| -> String {
        match (
            f.locals.iter().find(|l| l.id == id).and_then(|l| l.name),
            symbols,
        ) {
            (Some(sym), Some(table)) => table.resolve(sym).to_string(),
            (Some(_), None) | (None, _) => format!("_{}", id.0),
        }
    };

    // Borrow outlives owner: lender overwritten at a point inside the
    // region's live span. Conservative check: for every overwrite of the
    // lender in a block belonging to (or reached while live for) the region
    // and occurring after the borrow start.
    for r in &inf.regions {
        for (b, over) in overwrites.iter().enumerate() {
            for (idx, lender) in over {
                if *lender != r.lender.0 || param_ids.contains(lender) {
                    continue;
                }
                let bid = f.blocks[b].id;
                let in_span = if bid == r.start.0 {
                    *idx > r.start.1
                } else {
                    r.blocks.contains(&bid.0)
                };
                if in_span {
                    inf.errors.push(BorrowError::BorrowOutlivesOwner {
                        name: name_of(r.lender),
                        span: f.blocks[b].statements[*idx].span(),
                    });
                    break;
                }
            }
        }
    }

    // Mutable aliasing: overlapping mutable regions on the same lender.
    // region의 blocks/starts/ends로 실제 생존 구간이 겹치는지 확인한다 —
    // 순차적 재대여(앞 대여가 먼저 죽은 경우)는 에러가 아니다.
    for i in 0..inf.regions.len() {
        for j in (i + 1)..inf.regions.len() {
            let (a, b2) = (&inf.regions[i], &inf.regions[j]);
            if a.mutable && b2.mutable && a.lender == b2.lender && regions_overlap(f, a, b2) {
                inf.errors.push(BorrowError::MutableAlias {
                    name: name_of(a.lender),
                    span: f.blocks[block_index(f, b2.start.0).unwrap_or(0)]
                        .statements
                        .get(b2.start.1)
                        .map(|s| s.span())
                        .unwrap_or(Span::zero()),
                });
            }
        }
    }

    inf
}

/// 두 region의 생존 구간이 CFG 상에서 겹치는지 근사 판정한다.
///
/// 공통 블록마다 `[lo, hi]` 구간을 계산해 하나라도 교차하면 겹침으로 본다.
/// `end == None`(함수 끝까지 생존)이거나 end가 다른 블록이면 보수적으로
/// 블록 끝까지 산 것으로 취급한다 — CFG 순서를 모르는 이상 과소 판정보다
/// 과대 판정이 안전하다(이전 구현은 중첩 여부를 아예 검사하지 않았다).
fn regions_overlap(f: &MirFunction, a: &Region, b: &Region) -> bool {
    for bid in a.blocks.intersection(&b.blocks) {
        let Some(bi) = block_index(f, BlockId(*bid)) else {
            continue;
        };
        let block_len = f.blocks[bi].statements.len();
        let interval = |r: &Region| -> (usize, usize) {
            let lo = if r.start.0 .0 == *bid { r.start.1 } else { 0 };
            let hi = match r.end {
                Some((eb, ei)) if eb.0 == *bid => ei,
                // end가 없거나 다른 블록 — 이 블록에서는 끝까지 산다.
                _ => block_len,
            };
            (lo, hi)
        };
        let (a_lo, a_hi) = interval(a);
        let (b_lo, b_hi) = interval(b);
        if a_lo <= b_hi && b_lo <= a_hi {
            return true;
        }
    }
    false
}

fn block_index(f: &MirFunction, id: BlockId) -> Option<usize> {
    f.blocks.iter().position(|b| b.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use co_mir::{BasicBlock, Constant, Local, MirFunction, Operand, Terminator};
    use co_span::Span;
    use co_symbol::SymbolId;
    use co_type::TypeId;

    fn sp() -> Span {
        Span::zero()
    }

    fn ref_stmt(dst: u32, lender: u32, mutable: bool) -> Statement {
        Statement::Assign {
            dst: co_mir::Place::local(LocalId(dst)),
            rvalue: Rvalue::Ref {
                place: co_mir::Place::local(LocalId(lender)),
                mutable,
            },
            span: sp(),
        }
    }

    #[test]
    fn simple_borrow_creates_region() {
        // _1 = &mut _0; _2 = 1; return
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(0), TypeId::STRING));
        f.locals.push(Local::new(LocalId(1), TypeId::STRING));
        let mut bb = BasicBlock::new(co_mir::BlockId(0));
        bb.push(ref_stmt(1, 0, true));
        bb.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(bb);

        let inf = infer(&f, None);
        assert_eq!(inf.regions.len(), 1);
        let r = &inf.regions[0];
        assert_eq!(r.ref_local, LocalId(1));
        assert_eq!(r.lender, LocalId(0));
        assert!(r.mutable);
        assert!(
            !inf.has_errors(),
            "single mutable borrow is fine: {:?}",
            inf.errors
        );
    }

    #[test]
    fn two_mutable_borrows_same_lender_is_alias_error() {
        // _1 = &mut _0; _2 = &mut _0; return
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(0), TypeId::STRING));
        f.locals.push(Local::new(LocalId(1), TypeId::STRING));
        f.locals.push(Local::new(LocalId(2), TypeId::STRING));
        let mut bb = BasicBlock::new(co_mir::BlockId(0));
        bb.push(ref_stmt(1, 0, true));
        bb.push(ref_stmt(2, 0, true));
        bb.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(bb);

        let inf = infer(&f, None);
        assert!(
            inf.errors
                .iter()
                .any(|e| matches!(e, BorrowError::MutableAlias { .. })),
            "expected MutableAlias, got {:?}",
            inf.errors
        );
    }

    #[test]
    fn two_mutable_borrows_different_lenders_ok() {
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(0), TypeId::STRING));
        f.locals.push(Local::new(LocalId(1), TypeId::STRING));
        f.locals.push(Local::new(LocalId(2), TypeId::STRING));
        f.locals.push(Local::new(LocalId(3), TypeId::STRING));
        let mut bb = BasicBlock::new(co_mir::BlockId(0));
        bb.push(ref_stmt(1, 0, true));
        bb.push(ref_stmt(2, 1, true));
        bb.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(bb);

        let inf = infer(&f, None);
        assert!(
            !inf.has_errors(),
            "distinct lenders are fine: {:?}",
            inf.errors
        );
    }

    #[test]
    fn kill_ends_region() {
        // _1 = &mut _0; _1 = copy 0 (overwritten → region ends); return
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(0), TypeId::STRING));
        f.locals.push(Local::new(LocalId(1), TypeId::STRING));
        let mut bb = BasicBlock::new(co_mir::BlockId(0));
        bb.push(ref_stmt(1, 0, false));
        bb.push(Statement::Assign {
            dst: co_mir::Place::local(LocalId(1)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::int(0, TypeId::INT64))),
            span: sp(),
        });
        bb.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(bb);

        let inf = infer(&f, None);
        assert_eq!(inf.regions.len(), 1);
        assert!(
            inf.regions[0].end.is_some(),
            "region ends at the kill point"
        );
    }

    #[test]
    fn sequential_mut_reborrow_is_not_alias() {
        // _1 = &mut _0; _1 = 0 (첫 대여 소멸); _2 = &mut _0 — 순차 재대여는
        // 생존 구간이 겹치지 않으므로 MutableAlias가 아니어야 한다.
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(0), TypeId::STRING));
        f.locals.push(Local::new(LocalId(1), TypeId::STRING));
        f.locals.push(Local::new(LocalId(2), TypeId::STRING));
        let mut bb = BasicBlock::new(co_mir::BlockId(0));
        bb.push(ref_stmt(1, 0, true));
        bb.push(Statement::Assign {
            dst: co_mir::Place::local(LocalId(1)),
            rvalue: Rvalue::Use(Operand::Constant(Constant::int(0, TypeId::INT64))),
            span: sp(),
        });
        bb.push(ref_stmt(2, 0, true));
        bb.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(bb);

        let inf = infer(&f, None);
        assert!(
            !inf.errors
                .iter()
                .any(|e| matches!(e, BorrowError::MutableAlias { .. })),
            "sequential reborrow must not alias: {:?}",
            inf.errors
        );
    }

    #[test]
    fn lender_reassigned_while_borrowed_is_outlives_error() {
        // _1 = &mut _0; _0 = move _2 (lender overwritten while borrowed)
        let mut f = MirFunction::new(SymbolId::INVALID, TypeId::UNIT, sp());
        f.locals.push(Local::new(LocalId(0), TypeId::STRING));
        f.locals.push(Local::new(LocalId(1), TypeId::STRING));
        f.locals.push(Local::new(LocalId(2), TypeId::STRING));
        let mut bb = BasicBlock::new(co_mir::BlockId(0));
        bb.push(ref_stmt(1, 0, false));
        bb.push(Statement::Assign {
            dst: co_mir::Place::local(LocalId(0)),
            rvalue: Rvalue::Use(Operand::Move(co_mir::Place::local(LocalId(2)))),
            span: sp(),
        });
        bb.set_terminator(Terminator::Return {
            value: None,
            span: sp(),
        });
        f.blocks.push(bb);

        let inf = infer(&f, None);
        assert!(
            inf.errors
                .iter()
                .any(|e| matches!(e, BorrowError::BorrowOutlivesOwner { .. })),
            "expected BorrowOutlivesOwner, got {:?}",
            inf.errors
        );
    }
}
