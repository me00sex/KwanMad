//! Garbage-collected heap for the KO Lang VM.
//!
//! Mark-sweep collector over an index-addressed object arena. Handles are
//! plain `u32` indices — no raw pointers (KO Lang design principle #2).
//!
//! GC strategy (`KO_Lang_제작계획.md` §4.2 "GC (mark-sweep, generational 옵션)"):
//! - mark-sweep is the collector;
//! - the `generational` flag tunes *scheduling*: minor collections run at a
//!   smaller allocation threshold (256) instead of the default (1024). It is
//!   a write-barrier-free heuristic, not a separate nursery — documented
//!   honestly here rather than pretending to be a true generational GC.

use std::collections::HashMap;

use crate::value::{Obj, UpvalState, Value, WaitTarget};

const DEFAULT_THRESHOLD: usize = 1024;
const MINOR_THRESHOLD: usize = 256;

#[derive(Default, Debug)]
pub struct Heap {
    slots: Vec<Option<Obj>>,
    free: Vec<u32>,
    live: usize,
    /// Allocations since the last collection (GC trigger counter).
    pub allocs_since_gc: usize,
    threshold: usize,
    generational: bool,
}

impl Heap {
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            live: 0,
            allocs_since_gc: 0,
            threshold: DEFAULT_THRESHOLD,
            generational: false,
        }
    }

    /// Allocate an object, reusing a freed slot when available.
    pub fn alloc(&mut self, obj: Obj) -> u32 {
        self.allocs_since_gc += 1;
        self.live += 1;
        if let Some(idx) = self.free.pop() {
            self.slots[idx as usize] = Some(obj);
            idx
        } else {
            self.slots.push(Some(obj));
            (self.slots.len() - 1) as u32
        }
    }

    pub fn get(&self, idx: u32) -> &Obj {
        self.slots[idx as usize]
            .as_ref()
            .unwrap_or_else(|| panic!("dangling heap handle {idx}"))
    }

    pub fn get_mut(&mut self, idx: u32) -> &mut Obj {
        self.slots[idx as usize]
            .as_mut()
            .unwrap_or_else(|| panic!("dangling heap handle {idx}"))
    }

    /// Number of live (non-free) objects.
    pub fn live_count(&self) -> usize {
        self.live
    }

    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    pub fn threshold(&self) -> usize {
        self.threshold
    }

    pub fn generational(&self) -> bool {
        self.generational
    }

    /// Enable generational scheduling (smaller minor-GC threshold).
    pub fn set_generational(&mut self, on: bool) {
        self.generational = on;
        self.threshold = if on {
            MINOR_THRESHOLD
        } else {
            DEFAULT_THRESHOLD
        };
    }

    /// Run a mark-sweep collection.
    ///
    /// `roots` are reachable values (stack, globals), `upvalue_roots` are
    /// heap indices of open upvalues (their `Closed` payloads are traced;
    /// `Open` ones point at the rooted stack).
    pub fn collect(&mut self, roots: &[Value], upvalue_roots: &[u32]) {
        let mut marked = vec![false; self.slots.len()];
        let mut work: Vec<u32> = Vec::new();

        for v in roots {
            Self::push_value_root(v, &mut work);
        }
        for &idx in upvalue_roots {
            work.push(idx);
        }

        while let Some(idx) = work.pop() {
            let slot_idx = idx as usize;
            if slot_idx >= marked.len() || marked[slot_idx] {
                continue;
            }
            let Some(obj) = self.slots[slot_idx].as_ref() else {
                continue;
            };
            marked[slot_idx] = true;
            match obj {
                Obj::Str(_) => {}
                Obj::List(vals) | Obj::Tuple(vals) => {
                    for v in vals {
                        Self::push_value_root(v, &mut work);
                    }
                }
                Obj::Map(pairs) => {
                    for (k, v) in pairs {
                        Self::push_value_root(k, &mut work);
                        Self::push_value_root(v, &mut work);
                    }
                }
                Obj::Closure { upvalues, .. } => {
                    for &u in upvalues {
                        work.push(u);
                    }
                }
                Obj::EnumVariant { fields, .. } => {
                    for v in fields {
                        Self::push_value_root(v, &mut work);
                    }
                }
                Obj::Struct { fields, .. } => {
                    for (_, v) in fields {
                        Self::push_value_root(v, &mut work);
                    }
                }
                Obj::EnumCtor { .. } => {}
                Obj::Task(t) => {
                    if let Some(c) = &t.cont {
                        Self::push_value_root(c, &mut work);
                    }
                    for v in &t.args {
                        Self::push_value_root(v, &mut work);
                    }
                    match &t.waiting_on {
                        Some(WaitTarget::Task(w)) => work.push(*w),
                        Some(WaitTarget::Chan(c)) => work.push(*c),
                        None => {}
                    }
                    match &t.result {
                        Some(Ok(v)) => Self::push_value_root(v, &mut work),
                        // Err의 thrown은 throw된 원본 Value — 힙 객체일 수
                        // 있어 mark하지 않으면 sweep 후 await 재throw가
                        // dangling heap handle로 패닉한다.
                        Some(Err(e)) => {
                            if let Some(v) = &e.thrown {
                                Self::push_value_root(v, &mut work);
                            }
                        }
                        None => {}
                    }
                }
                Obj::Suspend { on, cont, args } => {
                    work.push(*on);
                    Self::push_value_root(cont, &mut work);
                    for v in args {
                        Self::push_value_root(v, &mut work);
                    }
                }
                Obj::SuspendChan { ch, cont, args } => {
                    work.push(*ch);
                    Self::push_value_root(cont, &mut work);
                    for v in args {
                        Self::push_value_root(v, &mut work);
                    }
                }
                Obj::Channel { queue, .. } => {
                    for v in queue {
                        Self::push_value_root(v, &mut work);
                    }
                }
                Obj::Upvalue(UpvalState::Closed(v)) => {
                    Self::push_value_root(v, &mut work);
                }
                Obj::Upvalue(UpvalState::Open(_)) => {}
            }
        }

        // Sweep.
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if slot.is_some() && !marked[i] {
                *slot = None;
                self.free.push(i as u32);
                self.live -= 1;
            }
        }
        self.allocs_since_gc = 0;
    }

    fn push_value_root(v: &Value, work: &mut Vec<u32>) {
        match v {
            Value::Str(i)
            | Value::List(i)
            | Value::Map(i)
            | Value::Tuple(i)
            | Value::Closure(i)
            | Value::EnumCtor(i)
            | Value::EnumVariant(i)
            | Value::Struct(i)
            | Value::Task(i)
            | Value::Suspend(i)
            | Value::Channel(i)
            | Value::ChanWait(i)
            | Value::SuspendChan(i) => work.push(*i),
            _ => {}
        }
    }

    /// Debug helper: snapshot of live object kinds keyed by handle.
    pub fn debug_live_kinds(&self) -> HashMap<u32, &'static str> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.as_ref().map(|o| (i as u32, o.kind())))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alloc_reuses_free_slots() {
        let mut heap = Heap::new();
        let a = heap.alloc(Obj::Str("a".into()));
        let b = heap.alloc(Obj::Str("b".into()));
        assert_eq!(heap.live_count(), 2);
        // Free `a` via a collection with only `b` rooted.
        heap.collect(&[Value::Str(b)], &[]);
        assert_eq!(heap.live_count(), 1);
        let c = heap.alloc(Obj::Str("c".into()));
        assert_eq!(c, a, "freed slot reused");
    }

    #[test]
    fn traces_nested_structures() {
        let mut heap = Heap::new();
        let inner = heap.alloc(Obj::Str("inner".into()));
        let list = heap.alloc(Obj::List(vec![Value::Str(inner), Value::Int(1)]));
        heap.collect(&[Value::List(list)], &[]);
        assert_eq!(heap.live_count(), 2, "list keeps its element alive");
    }

    #[test]
    fn generational_tunes_threshold() {
        let mut heap = Heap::new();
        assert_eq!(heap.threshold(), DEFAULT_THRESHOLD);
        heap.set_generational(true);
        assert_eq!(heap.threshold(), MINOR_THRESHOLD);
        assert!(heap.generational());
    }

    #[test]
    fn task_error_thrown_value_survives_gc() {
        use crate::value::{TaskError, TaskState};
        let mut heap = Heap::new();
        let thrown = heap.alloc(Obj::List(vec![Value::Int(1), Value::Int(2)]));
        let mut state = TaskState::new(Value::Int(0), vec![]);
        state.result = Some(Err(TaskError {
            message: "boom".into(),
            thrown: Some(Value::List(thrown)),
        }));
        let task = heap.alloc(Obj::Task(state));
        // 태스크만 루트 — Err.thrown의 리스트가 mark되지 않으면 sweep돼
        // 이후 await 재throw가 dangling heap handle로 패닉한다(실제 크래시
        // 재현: async failer throw [1,2,3] + GC 유발 할당 + await).
        heap.collect(&[Value::Task(task)], &[]);
        assert_eq!(heap.live_count(), 2, "thrown heap value must stay live");
        let Obj::Task(t) = heap.get(task) else {
            panic!("expected task")
        };
        let Some(Err(e)) = &t.result else {
            panic!("expected Err result")
        };
        assert!(matches!(e.thrown, Some(Value::List(i)) if i == thrown));
    }
}
