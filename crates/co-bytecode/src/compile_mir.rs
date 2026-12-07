//! MIR → bytecode lowering.
//!
//! Compiles a [`co_mir::MirProgram`] into an executable [`Module`], giving
//! the MIR pipeline a real execution path (`co run --backend mir`). The
//! module layout mirrors [`crate::compile`]: function index 0 is the
//! synthetic `<main>` script body (Option/Result prelude, enum type
//! registration, global initializers, `main` tail-call); MIR functions
//! occupy indices 1..=N in `MirProgram::functions` order.
//!
//! Notable lowering rules:
//! - MIR locals map to fixed frame slots (`local i` → slot `i - k` where
//!   `k = capture_params`); capture parameters are *not* slots — they are
//!   the closure's leading upvalues (`LoadUpvalue`/`StoreUpvalue`).
//! - `Rvalue::Closure` emits `MakeClosure` with inline upvalue descriptors.
//!   `ByValue` captures are first copied into hidden slots so the closure
//!   sees a snapshot; `ByRef`/`ByMutRef` captures alias the source slot
//!   (or the enclosing upvalue for nested lambdas).
//! - `Terminator::Call` with `Constant::Method` lowers to `MethodCall` /
//!   `MethodCallRV` (receiver = `args[0]`); `Constant::FuncRef` /
//!   `Constant::Function` / local operands become a normal `Call`.
//! - try/catch uses the VM handler stack: each maximal region of blocks
//!   sharing `block.handler == Some(h)` gets one `PushHandler` at its
//!   entry blocks and `PopHandler`s on every CFG edge that leaves the
//!   region. The catch landing pushes the thrown value; a stub stores it
//!   into `TryHandler::catch_local` (or pops it) before jumping to
//!   `handler_block`.
//! - `Terminator::IterNext` expands to the same channel/index state
//!   machine the AST backend emits for `for x in it`, using hidden slots.
//!
//! Known v1 gaps (fail closed with [`CompileError::Unsupported`]):
//! `Rvalue::Len`/`Discriminant` (unused by the current lowering),
//! `Operand::Constant(Constant::Method)` in value position, and residual
//! `Projection::Deref` places (only reachable through `&`-alias temps,
//! which `resolve_place` absorbs).

use std::collections::{HashMap, HashSet};

use co_mir::{
    AggregateKind, BasicBlock, BinOp as MirBinOp, BlockId, Constant as MirConst, MirFunction,
    MirProgram, Operand, Place, Projection, Rvalue, Statement, Terminator, UnOp as MirUnOp,
};
use co_span::Span;
use co_symbol::{SymbolId, SymbolTable};

use crate::chunk::Chunk;
use crate::compile::{builtin_id, CompileError};
use crate::const_pool::Constant as PoolConst;
use crate::module::{FunctionProto, Module};
use crate::opcode::Opcode as Op;

const ENTRY_NAMES: [&str; 3] = ["main", "메인", "メイン"];

/// Compile a MIR program into a runnable module.
///
/// `aliases` maps localized builtin names to canonical names (same role as
/// [`crate::compile::compile_program_with_aliases`]).
pub fn compile_mir_program(
    mir: &MirProgram,
    symbols: &SymbolTable,
    aliases: HashMap<String, String>,
) -> Result<Module, CompileError> {
    let compiler = MirCompiler::new(mir, symbols, aliases);
    compiler.compile()
}

struct MirCompiler<'a> {
    mir: &'a MirProgram,
    symbols: &'a SymbolTable,
    aliases: HashMap<String, String>,
    module: Module,
    /// Callable name → `MirProgram::functions` index (top-level fns by
    /// symbol name, impl methods by `Type::method` export name).
    callable: HashMap<String, u32>,
}

impl<'a> MirCompiler<'a> {
    fn new(
        mir: &'a MirProgram,
        symbols: &'a SymbolTable,
        aliases: HashMap<String, String>,
    ) -> Self {
        let mut callable = HashMap::new();
        for (i, f) in mir.functions.iter().enumerate() {
            if let Some(name) = &f.export_name {
                callable.insert(name.clone(), i as u32);
            } else if f.name != SymbolId::INVALID {
                callable.insert(symbols.resolve(f.name).to_string(), i as u32);
            }
        }
        Self {
            mir,
            symbols,
            aliases,
            module: Module::new(),
            callable,
        }
    }

    fn compile(mut self) -> Result<Module, CompileError> {
        // 1. Script placeholder (index 0).
        let script_idx =
            self.module
                .add_function(FunctionProto::new("<main>", 0), vec![], Span::zero());
        debug_assert_eq!(script_idx, 0);

        // 2. Pre-register MIR function prototypes so `MakeClosure`/
        //    `FuncRef` indices resolve. Module index = mir index + 1.
        let mut mir_indices = Vec::with_capacity(self.mir.functions.len());
        for f in &self.mir.functions {
            let name = f
                .export_name
                .clone()
                .or_else(|| {
                    (f.name != SymbolId::INVALID).then(|| self.symbols.resolve(f.name).to_string())
                })
                .unwrap_or_else(|| "<lambda>".to_string());
            // 캡처-우선 규약: 선행 capture_params는 스택 인자가 아니라
            // upvalue로 전달되므로 프로토타입 arity에서 제외한다.
            let arity = f.params.len().saturating_sub(f.capture_params as usize) as u8;
            let mut proto = FunctionProto::new(name, arity);
            proto.is_async = f.is_async;
            let idx = self.module.add_function(proto, vec![], f.span);
            mir_indices.push(idx);
        }

        // 3. Compile each MIR function body.
        for (i, f) in self.mir.functions.iter().enumerate() {
            let state = FnState::new(f, self.mir)?;
            let mut emitter = FnEmitter {
                mir_fn: f,
                symbols: self.symbols,
                aliases: &self.aliases,
                module: &mut self.module,
                callable: &self.callable,
                state,
                cur_handler: None,
            };
            emitter.emit_function()?;
            let state = emitter.state;
            let idx = mir_indices[i] as usize;
            self.module.functions[idx].chunk = state.chunk;
            self.module.functions[idx].slot_count = state.slot_count;
        }

        // 4. Script body: prelude + globals + main tail-call.
        let script_chunk = {
            let mut emitter = ScriptEmitter {
                mir: self.mir,
                symbols: self.symbols,
                module: &mut self.module,
                callable: &self.callable,
                chunk: Chunk::new(),
            };
            emitter.emit()?;
            emitter.chunk
        };
        self.module.functions[script_idx as usize].chunk = script_chunk;

        Ok(self.module)
    }
}

// ---------------------------------------------------------------------------
// Per-function emission state
// ---------------------------------------------------------------------------

struct FnState {
    chunk: Chunk,
    /// local index → frame slot. `None` = capture param (upvalue `Some(i)`).
    slot_of: Vec<Option<u16>>,
    /// next free hidden (scratch/iterator) slot — absolute frame slot.
    hidden_next: u16,
    block_ip: HashMap<BlockId, usize>,
    /// forward `Jump` patches: (operand pos, target block)
    fwd_jumps: Vec<(usize, BlockId)>,
    /// `PushHandler` patches: (operand pos, handler index)
    handler_pushes: Vec<(usize, u32)>,
    /// conditional-edge stubs needed because `JumpIfFalse` is forward-only
    /// or the false edge must pop handlers: (succ, pops) → stub BlockId
    edge_stubs: HashMap<(BlockId, u32), BlockId>,
    /// stub ips recorded when stubs are emitted at the end
    stub_ips: HashMap<BlockId, usize>,
    /// `JumpIfFalse` patches whose target may be a stub:
    /// (operand pos, succ, pops)
    jf_patches: Vec<(usize, BlockId, u32)>,
    /// handler idx → ancestor chain incl. self, outermost → innermost
    handler_chain: Vec<Vec<u32>>,
    /// entry blocks per handler idx (blocks that must `PushHandler`)
    handler_entries: HashMap<u32, Vec<BlockId>>,
    /// `Assign dst = Ref{place}` aliases — the temp local transparently
    /// forwards loads/stores to `place` (there is no reference value in
    /// the VM; refs exist only to feed closure captures).
    ref_alias: HashMap<u32, Place>,
    /// IterNext 블록별 예약 상태 슬롯 [ST, IDX, LEN, ITER] — 진입 시
    /// ST만 0으로 초기화하면 나머지는 init 경로가 먼저 쓴다.
    iternext_slots: HashMap<BlockId, [u16; 4]>,
    slot_count: u16,
}

impl FnState {
    fn new(f: &MirFunction, _mir: &MirProgram) -> Result<Self, CompileError> {
        let k = f.capture_params as usize;
        let nlocals = f.locals.len();
        if k > nlocals {
            return Err(CompileError::Unsupported(
                "capture_params exceeds local count".into(),
            ));
        }
        let slot_base = nlocals - k;
        if slot_base > u16::MAX as usize {
            return Err(CompileError::TooManyLocals);
        }
        let mut slot_of = Vec::with_capacity(nlocals);
        for i in 0..nlocals {
            if i < k {
                slot_of.push(None); // capture param → upvalue i
            } else {
                slot_of.push(Some((i - k) as u16));
            }
        }

        // ---- handler chain analysis ----
        let handler_parent: Vec<Option<u32>> = f
            .handlers
            .iter()
            .map(|h| f.block(h.handler_block).and_then(|b| b.handler))
            .collect();
        let mut handler_chain: Vec<Vec<u32>> = vec![Vec::new(); f.handlers.len()];
        for (h, slot) in handler_chain.iter_mut().enumerate() {
            let mut chain = Vec::new();
            let mut cur = Some(h as u32);
            let mut seen = HashSet::new();
            while let Some(x) = cur {
                if !seen.insert(x) {
                    return Err(CompileError::Unsupported(
                        "cyclic try-handler nesting".into(),
                    ));
                }
                chain.push(x);
                cur = handler_parent[x as usize];
            }
            chain.reverse(); // outermost → innermost (incl. self)
            *slot = chain;
        }
        let chain_of = |h: Option<u32>| -> &[u32] {
            match h {
                Some(x) => &handler_chain[x as usize],
                None => &[],
            }
        };

        // predecessors over normal CFG edges (Throw has none)
        let mut preds: HashMap<BlockId, Vec<BlockId>> = HashMap::new();
        for b in &f.blocks {
            for s in b.terminator.successors() {
                preds.entry(s).or_default().push(b.id);
            }
        }

        // entry blocks: a block is protected by *every* handler in
        // chain_of(b.handler) — `b.handler` is only the innermost, so
        // nested regions (try inside try/finally) protect outer handlers
        // through the chain. Block b is an entry for h iff some normal
        // predecessor's chain lacks h. Mixed inside/outside
        // predecessors would need a conditional push — fail closed.
        let mut handler_entries: HashMap<u32, Vec<BlockId>> = HashMap::new();
        for b in &f.blocks {
            let has_preds = preds.get(&b.id).is_some_and(|v| !v.is_empty());
            for &h in chain_of(b.handler) {
                // No normal predecessors: the function entry block counts
                // as "outside" every region (execution starts with an
                // empty handler stack); handler landing blocks and dead
                // blocks are reached by Throw unwind — the VM has already
                // installed exactly chain_of(landing.handler), so they
                // are never entries.
                if !has_preds && b.id != f.entry {
                    continue;
                }
                let mut outside = !has_preds;
                let mut inside = false;
                for p in preds.get(&b.id).into_iter().flatten() {
                    if chain_of(p_block_handler(f, *p)).contains(&h) {
                        inside = true;
                    } else {
                        outside = true;
                    }
                }
                if outside && inside {
                    return Err(CompileError::Unsupported(format!(
                        "block {} is both inside and outside try region {}",
                        b.id, h
                    )));
                }
                if outside {
                    handler_entries.entry(h).or_default().push(b.id);
                }
            }
        }

        // IterNext 상태 슬롯은 함수 진입 시 한 번만 초기화해야 하므로
        // 블록당 4개(ST/IDX/LEN/ITER)를 여기서 미리 예약한다. 프레임
        // 슬롯의 초기값은 Nil이라 ST==0 검사가 성립하지 않는다 —
        // entry 블록 앞부분에서 Int(0)을 써줘야 첫 순회가 init 경로를 탄다.
        let mut iternext_slots: HashMap<BlockId, [u16; 4]> = HashMap::new();
        let mut next_hidden = slot_base as u16;
        for b in &f.blocks {
            if matches!(b.terminator, Terminator::IterNext { .. }) {
                if next_hidden.checked_add(4).is_none() {
                    return Err(CompileError::TooManyLocals);
                }
                iternext_slots.insert(
                    b.id,
                    [
                        next_hidden,
                        next_hidden + 1,
                        next_hidden + 2,
                        next_hidden + 3,
                    ],
                );
                next_hidden += 4;
            }
        }

        // ---- ref aliases (Rvalue::Ref temps) ----
        let mut ref_alias = HashMap::new();
        for b in &f.blocks {
            for s in &b.statements {
                if let Statement::Assign {
                    dst,
                    rvalue: Rvalue::Ref { place, .. },
                    ..
                } = s
                {
                    if dst.projections.is_empty() {
                        ref_alias.insert(dst.local.0, place.clone());
                    }
                }
            }
        }

        Ok(Self {
            chunk: Chunk::new(),
            slot_of,
            hidden_next: next_hidden,
            block_ip: HashMap::new(),
            fwd_jumps: Vec::new(),
            handler_pushes: Vec::new(),
            edge_stubs: HashMap::new(),
            stub_ips: HashMap::new(),
            jf_patches: Vec::new(),
            handler_chain,
            handler_entries,
            ref_alias,
            iternext_slots,
            slot_count: 0,
        })
    }

    fn alloc_hidden(&mut self) -> Result<u16, CompileError> {
        if self.hidden_next == u16::MAX {
            return Err(CompileError::TooManyLocals);
        }
        let s = self.hidden_next;
        self.hidden_next += 1;
        Ok(s)
    }
}

fn p_block_handler(f: &MirFunction, id: BlockId) -> Option<u32> {
    f.block(id).and_then(|b| b.handler)
}

// ---------------------------------------------------------------------------
// Function body emission
// ---------------------------------------------------------------------------

struct FnEmitter<'m, 'a> {
    mir_fn: &'m MirFunction,
    symbols: &'a SymbolTable,
    aliases: &'a HashMap<String, String>,
    module: &'a mut Module,
    callable: &'a HashMap<String, u32>,
    state: FnState,
    /// handler of the block currently being emitted
    cur_handler: Option<u32>,
}

impl<'m, 'a> FnEmitter<'m, 'a> {
    fn emit_function(&mut self) -> Result<(), CompileError> {
        let f = self.mir_fn;
        // Emission order: entry block first (proto starts at ip 0), then the
        // rest in declaration order.
        let mut order: Vec<&BasicBlock> = Vec::with_capacity(f.blocks.len());
        if let Some(entry) = f.block(f.entry) {
            order.push(entry);
        }
        for b in &f.blocks {
            if b.id != f.entry {
                order.push(b);
            }
        }

        for b in order {
            let ip = self.state.chunk.current_offset();
            self.state.block_ip.insert(b.id, ip);
            self.cur_handler = b.handler;
            // Region entries → install handlers, outermost first so the
            // VM stack top is the innermost. A block can be the entry of
            // several nested regions at once (e.g. first block of a
            // try/catch inside try/finally enters both). The stub
            // (emitted at the end) stores the thrown value into
            // catch_local then jumps to handler_block.
            let entry_chain = self.chain_of(b.handler).to_vec();
            for &h in &entry_chain {
                if self
                    .state
                    .handler_entries
                    .get(&h)
                    .is_some_and(|v| v.contains(&b.id))
                {
                    self.emit_op(Op::PushHandler);
                    let at = self.here();
                    self.emit_u16(0);
                    self.state.handler_pushes.push((at, h));
                }
            }
            if b.id == f.entry {
                // IterNext ST 슬롯을 Int(0)으로 — 프레임 슬롯 초기값은
                // Nil이라 명시 저장이 없으면 첫 순회가 init 경로를 타지
                // 못한다. IDX/LEN/ITER는 init 경로가 먼저 쓰므로 ST만.
                let st_inits: Vec<u16> = self.state.iternext_slots.values().map(|s| s[0]).collect();
                for st in st_inits {
                    let zero = self.add_const(PoolConst::Int(0))?;
                    self.emit_op(Op::LoadConst);
                    self.emit_u16(zero);
                    self.emit_op(Op::StoreLocal);
                    self.emit_u16(st);
                }
            }
            for stmt in &b.statements {
                self.emit_statement(stmt)?;
            }
            self.emit_terminator(b.id, &b.terminator)?;
        }

        self.emit_handler_stubs()?;
        self.emit_edge_stubs()?;
        self.resolve_patches()?;
        self.state.slot_count = self.state.hidden_next;
        Ok(())
    }

    // ----- chunk helpers -----

    fn emit_op(&mut self, op: Op) {
        self.state.chunk.write_op(op, Span::zero());
    }

    fn emit_u16(&mut self, v: u16) {
        self.state.chunk.write_u16(v, Span::zero());
    }

    fn emit_u8(&mut self, v: u8) {
        self.state.chunk.write_u8(v, Span::zero());
    }

    fn here(&self) -> usize {
        self.state.chunk.current_offset()
    }

    fn patch_u16_at(&mut self, at: usize, v: u16) {
        self.state.chunk.patch_u16(at, v);
    }

    /// Emit `Jump`/`Loop` to `target_ip` (a known byte offset). Forward uses
    /// `Jump`, backward uses `Loop`.
    fn jump_to_ip(&mut self, target_ip: usize) -> Result<(), CompileError> {
        let here = self.here();
        if target_ip > here {
            self.emit_op(Op::Jump);
            let at = self.here();
            let offset = target_ip
                .checked_sub(at + 2)
                .ok_or(CompileError::JumpOutOfRange)?;
            if offset > u16::MAX as usize {
                return Err(CompileError::JumpOutOfRange);
            }
            self.emit_u16(offset as u16);
        } else {
            // backward (or self) — Loop operand = bytes back from next_ip
            self.emit_op(Op::Loop);
            let at = self.here();
            let offset = (at + 2)
                .checked_sub(target_ip)
                .ok_or(CompileError::JumpOutOfRange)?;
            if offset > u16::MAX as usize {
                return Err(CompileError::JumpOutOfRange);
            }
            self.emit_u16(offset as u16);
        }
        Ok(())
    }

    /// Unconditional jump to a MIR block: forward → placeholder patch,
    /// backward → `Loop` inline.
    fn jump_to_block(&mut self, target: BlockId) -> Result<(), CompileError> {
        match self.state.block_ip.get(&target).copied() {
            Some(ip) => self.jump_to_ip(ip),
            None => {
                self.emit_op(Op::Jump);
                let at = self.here();
                self.emit_u16(0);
                self.state.fwd_jumps.push((at, target));
                Ok(())
            }
        }
    }

    /// `PopHandler` × n then jump — for unconditional CFG edges leaving
    /// try regions.
    fn edge_jump(
        &mut self,
        from_handler: Option<u32>,
        target: BlockId,
    ) -> Result<(), CompileError> {
        let pops = self.exit_pops(from_handler, self.block_handler(target))?;
        for _ in 0..pops {
            self.emit_op(Op::PopHandler);
        }
        self.jump_to_block(target)
    }

    /// `JumpIfFalse` to `target` — forward-only opcode, so backward or
    /// handler-popping edges go through an end-of-function stub.
    fn jf_to_block(
        &mut self,
        from_handler: Option<u32>,
        target: BlockId,
    ) -> Result<(), CompileError> {
        let pops = self.exit_pops(from_handler, self.block_handler(target))?;
        let backward = self
            .state
            .block_ip
            .get(&target)
            .is_some_and(|&ip| ip <= self.here());
        self.emit_op(Op::JumpIfFalse);
        let at = self.here();
        self.emit_u16(0);
        self.state
            .jf_patches
            .push((at, target, pops | (backward as u32) << 31));
        Ok(())
    }

    fn block_handler(&self, b: BlockId) -> Option<u32> {
        self.mir_fn.block(b).and_then(|x| x.handler)
    }

    /// Number of `PopHandler`s required on an edge `from → to`.
    /// `chain(to)` must be a prefix of `chain(from)` (target same-or-outer);
    /// entering a deeper region is handled by that region's entry
    /// `PushHandler`, so pops = 0.
    fn exit_pops(&self, from: Option<u32>, to: Option<u32>) -> Result<u32, CompileError> {
        let cf = self.chain_of(from);
        let ct = self.chain_of(to);
        // ct prefix of cf → pops = |cf| - |ct|
        if ct.len() <= cf.len() && cf[..ct.len()] == ct[..] {
            return Ok((cf.len() - ct.len()) as u32);
        }
        // cf prefix of ct → entering deeper region → 0 pops
        if cf.len() <= ct.len() && ct[..cf.len()] == cf[..] {
            return Ok(0);
        }
        Err(CompileError::Unsupported(format!(
            "irreducible try-region edge ({} -> {})",
            from.map(|h| h.to_string()).unwrap_or_else(|| "none".into()),
            to.map(|h| h.to_string()).unwrap_or_else(|| "none".into()),
        )))
    }

    fn chain_of(&self, h: Option<u32>) -> &[u32] {
        match h {
            Some(x) => &self.state.handler_chain[x as usize],
            None => &[],
        }
    }

    // ----- statements -----

    fn emit_statement(&mut self, stmt: &Statement) -> Result<(), CompileError> {
        match stmt {
            Statement::Assign { dst, rvalue, .. } => {
                // `tmp = &place` — no runtime value; record the alias so
                // capture operands resolve to the real place.
                if let Rvalue::Ref { place, .. } = rvalue {
                    if dst.projections.is_empty() {
                        self.state.ref_alias.insert(dst.local.0, place.clone());
                        return Ok(());
                    }
                }
                self.emit_rvalue(rvalue)?;
                self.store_place(dst)
            }
            Statement::StoreGlobal {
                name,
                projections,
                rvalue,
                ..
            } => {
                self.emit_rvalue(rvalue)?;
                if projections.is_empty() {
                    let name = self.symbols.resolve(*name).to_string();
                    let name_idx = self.intern_str(&name)?;
                    self.emit_op(Op::DefineGlobal);
                    self.emit_u16(name_idx);
                    return Ok(());
                }
                // 프로젝션된 전역 저장(`L[i] = v`, `S.f = v`) — LoadGlobal은
                // 핸들을 그대로 push하므로(복제 없음) SetIndex가 전역
                // 객체를 제자리 변경해 전역에 그대로 반영된다.
                let (last, obj_part) = projections.split_last().expect("non-empty");
                let tmp = self.state.alloc_hidden()?;
                self.emit_op(Op::StoreLocal);
                self.emit_u16(tmp);
                let gname = self.symbols.resolve(*name).to_string();
                let gidx = self.intern_str(&gname)?;
                self.emit_op(Op::LoadGlobal);
                self.emit_u16(gidx);
                self.emit_read_projections(obj_part)?;
                self.emit_store_key(last, obj_part)?;
                self.emit_op(Op::LoadLocal);
                self.emit_u16(tmp);
                self.emit_op(Op::SetIndex);
                Ok(())
            }
            // Drop/StorageLive/StorageDead/Nop — no bytecode effect.
            _ => Ok(()),
        }
    }

    // ----- rvalues / operands -----

    fn emit_rvalue(&mut self, rv: &Rvalue) -> Result<(), CompileError> {
        match rv {
            Rvalue::Use(op) => self.emit_operand(op),
            Rvalue::BinaryOp { op, lhs, rhs } => {
                self.emit_operand(lhs)?;
                self.emit_operand(rhs)?;
                let op = match op {
                    MirBinOp::Add => Op::Add,
                    MirBinOp::Sub => Op::Sub,
                    MirBinOp::Mul => Op::Mul,
                    MirBinOp::Div => Op::Div,
                    MirBinOp::Rem => Op::Rem,
                    MirBinOp::BitAnd => Op::BitAnd,
                    MirBinOp::BitOr => Op::BitOr,
                    MirBinOp::BitXor => Op::BitXor,
                    MirBinOp::Shl => Op::Shl,
                    MirBinOp::Shr => Op::Shr,
                    MirBinOp::Eq => Op::Eq,
                    MirBinOp::Ne => Op::Ne,
                    MirBinOp::Lt => Op::Lt,
                    MirBinOp::Le => Op::Le,
                    MirBinOp::Gt => Op::Gt,
                    MirBinOp::Ge => Op::Ge,
                    // && / || are lowered via CFG (lower_short_circuit);
                    // reaching here would be a lowering bug.
                    MirBinOp::And | MirBinOp::Or => {
                        return Err(CompileError::Unsupported(
                            "logical And/Or rvalue reached bytecode lowering".into(),
                        ))
                    }
                };
                self.emit_op(op);
                Ok(())
            }
            Rvalue::UnaryOp { op, operand } => {
                self.emit_operand(operand)?;
                self.emit_op(match op {
                    MirUnOp::Neg => Op::Neg,
                    MirUnOp::Not => Op::Not,
                    MirUnOp::BitNot => Op::BitNot,
                });
                Ok(())
            }
            Rvalue::Aggregate { kind, operands } => self.emit_aggregate(kind, operands),
            Rvalue::Cast { operand, .. } => {
                // No MIR lowering currently emits Cast; pass the value
                // through unchanged rather than failing on dead variants.
                self.emit_operand(operand)
            }
            Rvalue::Ref { .. } => Err(CompileError::Unsupported(
                "reference rvalue in operand position (only capture temps use it)".into(),
            )),
            Rvalue::Discriminant(_) | Rvalue::Len(_) => Err(CompileError::Unsupported(
                "Discriminant/Len rvalue is not produced by MIR lowering".into(),
            )),
            Rvalue::IsVariant {
                place,
                variant,
                arity,
            } => {
                // CheckVariant reads a frame *slot*, so materialize the
                // place into a hidden slot first.
                self.load_place(place)?;
                let slot = self.state.alloc_hidden()?;
                self.emit_op(Op::StoreLocal);
                self.emit_u16(slot);
                self.emit_op(Op::CheckVariant);
                self.emit_u16(slot);
                let vidx = self.intern_str(self.symbols.resolve(*variant))?;
                self.emit_u16(vidx);
                self.emit_u8(*arity);
                Ok(())
            }
            Rvalue::Closure { function, captures } => self.emit_closure(*function, captures),
        }
    }

    fn emit_operand(&mut self, op: &Operand) -> Result<(), CompileError> {
        match op {
            Operand::Copy(p) | Operand::Move(p) => self.load_place(p),
            Operand::Constant(c) => self.emit_mir_constant(c),
        }
    }

    fn emit_mir_constant(&mut self, c: &MirConst) -> Result<(), CompileError> {
        match c {
            MirConst::Int { value, .. } => {
                let idx = self.add_const(PoolConst::Int(*value))?;
                self.emit_op(Op::LoadConst);
                self.emit_u16(idx);
                Ok(())
            }
            MirConst::Float { value, .. } => {
                let idx = self.add_const(PoolConst::Float(*value))?;
                self.emit_op(Op::LoadConst);
                self.emit_u16(idx);
                Ok(())
            }
            MirConst::Str(s) => {
                let idx = self.add_const(PoolConst::Str(s.clone()))?;
                self.emit_op(Op::LoadConst);
                self.emit_u16(idx);
                Ok(())
            }
            MirConst::Char(ch) => {
                let idx = self.add_const(PoolConst::Char(*ch))?;
                self.emit_op(Op::LoadConst);
                self.emit_u16(idx);
                Ok(())
            }
            MirConst::Bool(b) => {
                self.emit_op(if *b { Op::LoadTrue } else { Op::LoadFalse });
                Ok(())
            }
            MirConst::Unit | MirConst::Null => {
                self.emit_op(Op::LoadNil);
                Ok(())
            }
            MirConst::FuncRef(idx) => {
                // mir fn index → module index (+1 for script entry)
                self.emit_op(Op::MakeClosure);
                self.emit_u16(*idx as u16 + 1);
                self.emit_u8(0);
                Ok(())
            }
            MirConst::Function(sym) | MirConst::Symbol(sym) => self.emit_name_load(*sym),
            MirConst::Method(_) => Err(CompileError::Unsupported(
                "Constant::Method in value position".into(),
            )),
        }
    }

    /// Load a name that MIR left symbolic: user fn → closure, localized
    /// builtin alias → GetBuiltin, otherwise LoadGlobal (which falls back
    /// to canonical builtins and reports undefined names at runtime).
    fn emit_name_load(&mut self, sym: SymbolId) -> Result<(), CompileError> {
        if sym == SymbolId::INVALID {
            return Err(CompileError::Unsupported("invalid symbol reference".into()));
        }
        let name = self.symbols.resolve(sym).to_string();
        if let Some(&idx) = self.callable.get(&name) {
            self.emit_op(Op::MakeClosure);
            self.emit_u16(idx as u16 + 1);
            self.emit_u8(0);
            return Ok(());
        }
        let canonical = self.aliases.get(&name).map(String::as_str).unwrap_or(&name);
        if canonical != name {
            if let Some(bid) = builtin_id(canonical) {
                self.emit_op(Op::GetBuiltin);
                self.emit_u8(bid);
                return Ok(());
            }
        }
        let name_idx = self.intern_str(&name)?;
        self.emit_op(Op::LoadGlobal);
        self.emit_u16(name_idx);
        Ok(())
    }

    /// `place` → value on stack. Follows `&`-alias locals transparently.
    fn load_place(&mut self, place: &Place) -> Result<(), CompileError> {
        let place = self.resolve_place(place);
        let local = place.local.0 as usize;
        if local < self.state.slot_of.len() {
            match self.state.slot_of[local] {
                Some(slot) => {
                    self.emit_op(Op::LoadLocal);
                    self.emit_u16(slot);
                }
                None => {
                    // capture param → upvalue with the same index
                    self.emit_op(Op::LoadUpvalue);
                    self.emit_u16(local as u16);
                }
            }
        } else {
            return Err(CompileError::Unsupported(format!(
                "place local _{} out of range",
                place.local.0
            )));
        }
        // projections
        self.emit_read_projections(&place.projections)
    }

    /// 스택 탑 객체에 읽기 프로젝션(Field/Index/Downcast)을 순서대로 적용해
    /// 값을 스택에 push한다. `load_place`와 전역 프로젝션 저장
    /// (`StoreGlobal`의 중간 경로)이 공유한다.
    fn emit_read_projections(&mut self, projections: &[Projection]) -> Result<(), CompileError> {
        let mut in_downcast = false;
        for proj in projections {
            match proj {
                Projection::Field(name) => {
                    let mut key = self.symbols.resolve(*name).to_string();
                    // positional enum fields are `_N` symbols; the VM's
                    // GetField wants the bare digit (`e.0` parity).
                    if in_downcast {
                        if let Some(rest) = key.strip_prefix('_') {
                            if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                                key = rest.to_string();
                            }
                        }
                    }
                    in_downcast = false;
                    let idx = self.intern_str(&key)?;
                    self.emit_op(Op::LoadConst);
                    self.emit_u16(idx);
                    self.emit_op(Op::GetField);
                }
                Projection::Index(idx_op) => {
                    self.emit_operand(idx_op)?;
                    self.emit_op(Op::GetIndex);
                }
                Projection::Downcast(_) => {
                    in_downcast = true;
                }
                Projection::Deref => {
                    return Err(CompileError::Unsupported("place deref projection".into()))
                }
            }
        }
        Ok(())
    }

    /// Owned version of alias resolution (map stores `Place` values).
    /// `&place` 임시 지역은 실제 place의 별칭이다 — 프로젝션이 붙은
    /// 접근(`*r`, `r[i]`)도 별칭 대상에 이어 붙이고, 선두 `Deref`는
    /// 별칭 자체가 이미 피연산자 위치를 가리키므로 흡수한다.
    fn resolve_place(&self, place: &Place) -> Place {
        if let Some(target) = self.state.ref_alias.get(&place.local.0) {
            let mut resolved = self.resolve_place(target);
            let mut projections = place.projections.iter().peekable();
            if matches!(projections.peek(), Some(Projection::Deref)) {
                projections.next();
            }
            resolved.projections.extend(projections.cloned());
            return resolved;
        }
        place.clone()
    }

    /// Store top-of-stack into `place`.
    fn store_place(&mut self, place: &Place) -> Result<(), CompileError> {
        let place = self.resolve_place(place);
        if place.projections.is_empty() {
            let local = place.local.0 as usize;
            let slot = self.state.slot_of.get(local).copied().ok_or_else(|| {
                CompileError::Unsupported(format!("place local _{} out of range", place.local.0))
            })?;
            match slot {
                Some(slot) => {
                    self.emit_op(Op::StoreLocal);
                    self.emit_u16(slot);
                }
                None => {
                    self.emit_op(Op::StoreUpvalue);
                    self.emit_u16(local as u16);
                }
            }
            return Ok(());
        }

        // Projected store: [obj, key, value] → SetIndex.
        // Stash the value, rebuild the object, emit the key, restore value.
        let (last, obj_part) = place.projections.split_last().expect("non-empty");
        let obj_place = Place {
            local: place.local,
            projections: obj_part.to_vec(),
        };
        let tmp = self.state.alloc_hidden()?;
        self.emit_op(Op::StoreLocal);
        self.emit_u16(tmp);
        self.load_place(&obj_place)?;
        self.emit_store_key(last, obj_part)?;
        self.emit_op(Op::LoadLocal);
        self.emit_u16(tmp);
        self.emit_op(Op::SetIndex);
        Ok(())
    }

    /// 마지막 프로젝션의 키를 스택에 push — Field는 obj_part의 downcast
    /// 상태를 감안한 intern 문자열 상수, Index는 인덱스 operand.
    /// `store_place`와 전역 프로젝션 저장(`StoreGlobal`)이 공유한다.
    fn emit_store_key(
        &mut self,
        last: &Projection,
        obj_part: &[Projection],
    ) -> Result<(), CompileError> {
        match last {
            Projection::Field(name) => {
                // Recompute downcast state over the object part.
                let mut in_downcast = false;
                for p in obj_part {
                    match p {
                        Projection::Downcast(_) => in_downcast = true,
                        Projection::Field(_) | Projection::Index(_) => in_downcast = false,
                        Projection::Deref => {}
                    }
                }
                let mut key = self.symbols.resolve(*name).to_string();
                if in_downcast {
                    if let Some(rest) = key.strip_prefix('_') {
                        if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                            key = rest.to_string();
                        }
                    }
                }
                let idx = self.intern_str(&key)?;
                self.emit_op(Op::LoadConst);
                self.emit_u16(idx);
            }
            Projection::Index(idx_op) => {
                self.emit_operand(idx_op)?;
            }
            Projection::Deref | Projection::Downcast(_) => {
                return Err(CompileError::Unsupported(
                    "store through deref/downcast projection".into(),
                ))
            }
        }
        Ok(())
    }

    // ----- aggregates -----

    fn emit_aggregate(
        &mut self,
        kind: &AggregateKind,
        operands: &[Operand],
    ) -> Result<(), CompileError> {
        match kind {
            AggregateKind::Tuple => {
                for op in operands {
                    self.emit_operand(op)?;
                }
                self.emit_op(Op::NewTuple);
                self.emit_u16(operands.len() as u16);
            }
            AggregateKind::Array | AggregateKind::List => {
                for op in operands {
                    self.emit_operand(op)?;
                }
                self.emit_op(Op::NewList);
                self.emit_u16(operands.len() as u16);
            }
            AggregateKind::Map => {
                for op in operands {
                    self.emit_operand(op)?;
                }
                self.emit_op(Op::NewMap);
                self.emit_u16((operands.len() / 2) as u16);
            }
            AggregateKind::Range => {
                // operands = [start, end, inclusive-bool]; missing bound = Null
                let inclusive = match operands.get(2) {
                    Some(Operand::Constant(MirConst::Bool(b))) => *b as u8,
                    _ => {
                        return Err(CompileError::Unsupported(
                            "range aggregate without inclusive flag".into(),
                        ))
                    }
                };
                match operands.first() {
                    Some(Operand::Constant(MirConst::Null)) | None => {
                        let zero = self.add_const(PoolConst::Int(0))?;
                        self.emit_op(Op::LoadConst);
                        self.emit_u16(zero);
                    }
                    Some(op) => self.emit_operand(op)?,
                }
                match operands.get(1) {
                    Some(Operand::Constant(MirConst::Null)) | None => {
                        return Err(CompileError::Unsupported(
                            "open-ended ranges are not supported by the bytecode backend".into(),
                        ))
                    }
                    Some(op) => self.emit_operand(op)?,
                }
                self.emit_op(Op::NewRange);
                self.emit_u8(inclusive);
            }
            AggregateKind::Struct(name) => {
                // operands interleave Constant::Symbol(field) and value.
                let mut field_names: Vec<String> = Vec::new();
                let mut i = 0;
                while i < operands.len() {
                    match &operands[i] {
                        Operand::Constant(MirConst::Symbol(field)) => {
                            field_names.push(self.symbols.resolve(*field).to_string());
                            i += 1;
                            if i >= operands.len() {
                                return Err(CompileError::Unsupported(
                                    "struct aggregate missing field value".into(),
                                ));
                            }
                            self.emit_operand(&operands[i])?;
                            i += 1;
                        }
                        _ => {
                            return Err(CompileError::Unsupported(
                                "struct aggregate operand is not a field name".into(),
                            ))
                        }
                    }
                }
                let type_name = self.symbols.resolve(*name).to_string();
                let type_idx = self.intern_str(&type_name)?;
                self.emit_op(Op::MakeStruct);
                self.emit_u16(type_idx);
                self.emit_u8(field_names.len() as u8);
                for fname in &field_names {
                    let fidx = self.intern_str(fname)?;
                    self.emit_u16(fidx);
                }
            }
            AggregateKind::Enum { type_name, variant } => {
                // `Type::Variant` — enum type map lookup then optional
                // constructor call. materialize_none at GetIndex turns
                // 0-arity ctors into variant values automatically.
                let tname = self.symbols.resolve(*type_name).to_string();
                let vname = self.symbols.resolve(*variant).to_string();
                let tidx = self.intern_str(&tname)?;
                self.emit_op(Op::LoadGlobal);
                self.emit_u16(tidx);
                let vidx = self.intern_str(&vname)?;
                self.emit_op(Op::LoadConst);
                self.emit_u16(vidx);
                self.emit_op(Op::GetIndex);
                if !operands.is_empty() {
                    for op in operands {
                        self.emit_operand(op)?;
                    }
                    self.emit_op(Op::Call);
                    self.emit_u8(operands.len() as u8);
                }
            }
        }
        Ok(())
    }

    // ----- closures -----

    fn emit_closure(
        &mut self,
        function: u32,
        captures: &[co_mir::ClosureCapture],
    ) -> Result<(), CompileError> {
        if captures.len() > u8::MAX as usize {
            return Err(CompileError::TooManyUpvalues);
        }
        let mut descs: Vec<(u8, u16)> = Vec::with_capacity(captures.len());
        for cap in captures {
            use co_mir::CaptureKind;
            let shared = match cap.kind {
                CaptureKind::ByValue => false,
                CaptureKind::ByRef | CaptureKind::ByMutRef => true,
            };
            // Try to alias the source slot for shared captures.
            let mut desc = None;
            if shared {
                if let Some(place) = self.operand_local_place(&cap.operand) {
                    let local = place.local.0 as usize;
                    if local < self.state.slot_of.len() {
                        match self.state.slot_of[local] {
                            // capture param of the enclosing fn → propagate
                            // the enclosing upvalue (kind 0)
                            None => desc = Some((0u8, local as u16)),
                            Some(slot) => desc = Some((1u8, slot)),
                        }
                    }
                }
            }
            match desc {
                Some(d) => descs.push(d),
                None => {
                    // ByValue snapshot or non-place operand → hidden slot.
                    self.emit_operand(&cap.operand)?;
                    let slot = self.state.alloc_hidden()?;
                    self.emit_op(Op::StoreLocal);
                    self.emit_u16(slot);
                    descs.push((1u8, slot));
                }
            }
        }
        self.emit_op(Op::MakeClosure);
        self.emit_u16(function as u16 + 1);
        self.emit_u8(descs.len() as u8);
        for (kind, idx) in descs {
            self.emit_u8(kind);
            self.emit_u16(idx);
        }
        Ok(())
    }

    /// If `op` is a bare local place (possibly through a `&` alias),
    /// return the resolved place.
    fn operand_local_place(&self, op: &Operand) -> Option<Place> {
        match op {
            Operand::Copy(p) | Operand::Move(p) if p.projections.is_empty() => {
                Some(self.resolve_place(p))
            }
            _ => None,
        }
    }

    // ----- terminators -----

    fn emit_terminator(&mut self, block: BlockId, term: &Terminator) -> Result<(), CompileError> {
        let from_handler = self.cur_block_handler();
        match term {
            Terminator::Return { value, .. } => {
                match value {
                    Some(op) => self.emit_operand(op)?,
                    None => self.emit_op(Op::LoadNil),
                }
                self.emit_op(Op::Return);
            }
            Terminator::Goto { target, .. } => {
                self.edge_jump(from_handler, *target)?;
            }
            Terminator::Branch {
                condition,
                true_block,
                false_block,
                ..
            } => {
                self.emit_operand(condition)?;
                // false edge via JumpIfFalse (forward-only → stub if needed)
                self.jf_to_block(from_handler, *false_block)?;
                // true edge: unconditional → inline pops + jump
                self.edge_jump(from_handler, *true_block)?;
            }
            Terminator::SwitchInt {
                value,
                branches,
                default,
                ..
            } => {
                self.emit_operand(value)?;
                let scratch = self.state.alloc_hidden()?;
                self.emit_op(Op::StoreLocal);
                self.emit_u16(scratch);
                for (v, target) in branches {
                    self.emit_op(Op::LoadLocal);
                    self.emit_u16(scratch);
                    let cidx = self.add_const(PoolConst::Int(*v))?;
                    self.emit_op(Op::LoadConst);
                    self.emit_u16(cidx);
                    self.emit_op(Op::Eq);
                    self.emit_op(Op::JumpIfFalse);
                    let at = self.here();
                    self.emit_u16(0);
                    self.edge_jump(from_handler, *target)?;
                    // JF falls through to the next check — patch to here
                    let here = self.here();
                    let offset = here
                        .checked_sub(at + 2)
                        .ok_or(CompileError::JumpOutOfRange)?;
                    if offset > u16::MAX as usize {
                        return Err(CompileError::JumpOutOfRange);
                    }
                    self.patch_u16_at(at, offset as u16);
                }
                self.edge_jump(from_handler, *default)?;
            }
            Terminator::Call {
                func,
                args,
                destination,
                target,
                ..
            } => {
                self.emit_call(func, args, destination)?;
                // pops happen *after* the call returns, on the edge out
                self.edge_jump(from_handler, *target)?;
            }
            Terminator::Throw { value, .. } => {
                self.emit_operand(value)?;
                self.emit_op(Op::Throw);
            }
            Terminator::IterNext {
                iter,
                elem,
                has_next,
                done,
                ..
            } => {
                self.emit_iternext(block, iter, elem, *has_next, *done, from_handler)?;
            }
            Terminator::Unreachable(_) => {
                let idx = self.intern_str("unreachable code")?;
                self.emit_op(Op::RuntimeError);
                self.emit_u16(idx);
            }
        }
        Ok(())
    }

    fn cur_block_handler(&self) -> Option<u32> {
        self.cur_handler
    }

    /// `func(args)` — dispatches Method vs normal Call.
    fn emit_call(
        &mut self,
        func: &Operand,
        args: &[Operand],
        destination: &Place,
    ) -> Result<(), CompileError> {
        if let Operand::Constant(MirConst::Method(name)) = func {
            if args.is_empty() {
                return Err(CompileError::Unsupported(
                    "method call without receiver".into(),
                ));
            }
            // receiver = args[0]; MethodCall vs RV mirrors the AST rule:
            // single-segment Path receivers (local/upvalue/global) mutate
            // in place, everything else is rvalue semantics.
            let rvalue = !self.is_path_operand(&args[0]);
            self.emit_operand(&args[0])?;
            for a in &args[1..] {
                self.emit_operand(a)?;
            }
            let name_idx = self.intern_str(self.symbols.resolve(*name))?;
            self.emit_op(if rvalue {
                Op::MethodCallRV
            } else {
                Op::MethodCall
            });
            self.emit_u16(name_idx);
            self.emit_u8((args.len() - 1) as u8);
        } else {
            self.emit_operand(func)?;
            if args.len() > u8::MAX as usize {
                return Err(CompileError::Unsupported("too many call arguments".into()));
            }
            for a in args {
                self.emit_operand(a)?;
            }
            self.emit_op(Op::Call);
            self.emit_u8(args.len() as u8);
        }
        self.store_place(destination)
    }

    /// Path-receiver check: bare local place with a *named* local, or a
    /// global (`Constant::Symbol`) — mirrors `Expr::Path` 1-segment.
    fn is_path_operand(&self, op: &Operand) -> bool {
        match op {
            Operand::Copy(p) | Operand::Move(p) => {
                p.projections.is_empty()
                    && self
                        .mir_fn
                        .locals
                        .get(p.local.0 as usize)
                        .is_some_and(|l| l.name.is_some())
            }
            Operand::Constant(MirConst::Symbol(_)) => true,
            _ => false,
        }
    }

    // ----- for-in -----

    /// `IterNext` → channel/index state machine. State slots are
    /// pre-reserved per block ([ST, IDX, LEN, ITER]); ST is initialized
    /// to Int(0) once at function entry so the first iteration takes the
    /// init path (frame slots otherwise start as Nil).
    fn emit_iternext(
        &mut self,
        block: BlockId,
        iter: &Operand,
        elem: &Place,
        has_next: BlockId,
        done: BlockId,
        from_handler: Option<u32>,
    ) -> Result<(), CompileError> {
        let [st_slot, idx_slot, len_slot, iter_slot] = *self
            .state
            .iternext_slots
            .get(&block)
            .ok_or_else(|| CompileError::Unsupported("iternext slots missing".into()))?;

        // iter → ITER slot (re-evaluated each entry; ST guards re-init)
        self.emit_operand(iter)?;
        self.emit_op(Op::StoreLocal);
        self.emit_u16(iter_slot);

        // if ST == 0 → init
        self.emit_op(Op::LoadLocal);
        self.emit_u16(st_slot);
        let zero = self.add_const(PoolConst::Int(0))?;
        self.emit_op(Op::LoadConst);
        self.emit_u16(zero);
        self.emit_op(Op::Eq);
        self.emit_op(Op::JumpIfFalse);
        let jf_have = self.here();
        self.emit_u16(0);

        // channel?
        self.emit_op(Op::LoadLocal);
        self.emit_u16(iter_slot);
        self.emit_op(Op::IsChannel);
        self.emit_op(Op::JumpIfFalse);
        let jf_seq = self.here();
        self.emit_u16(0);
        // channel path: ST=2, jump to dispatch
        let two = self.add_const(PoolConst::Int(2))?;
        self.emit_op(Op::LoadConst);
        self.emit_u16(two);
        self.emit_op(Op::StoreLocal);
        self.emit_u16(st_slot);
        self.emit_op(Op::Jump);
        let jmp_dispatch = self.here();
        self.emit_u16(0);

        // seq path label
        let seq_ip = self.here();
        self.patch_u16_at(jf_seq, (seq_ip - (jf_seq + 2)) as u16);
        let one = self.add_const(PoolConst::Int(1))?;
        let zero2 = self.add_const(PoolConst::Int(0))?;
        self.emit_op(Op::LoadLocal);
        self.emit_u16(iter_slot);
        self.emit_op(Op::IterLen);
        self.emit_op(Op::StoreLocal);
        self.emit_u16(len_slot);
        self.emit_op(Op::LoadConst);
        self.emit_u16(zero2);
        self.emit_op(Op::StoreLocal);
        self.emit_u16(idx_slot);
        self.emit_op(Op::LoadConst);
        self.emit_u16(one);
        self.emit_op(Op::StoreLocal);
        self.emit_u16(st_slot);

        // dispatch label
        let dispatch_ip = self.here();
        self.patch_u16_at(jmp_dispatch, (dispatch_ip - (jmp_dispatch + 2)) as u16);
        // ST==0 falls through to dispatch too
        let have_ip = self.here();
        self.patch_u16_at(jf_have, (have_ip - (jf_have + 2)) as u16);

        // ST == 2 → channel path
        self.emit_op(Op::LoadLocal);
        self.emit_u16(st_slot);
        self.emit_op(Op::LoadConst);
        self.emit_u16(two);
        self.emit_op(Op::Eq);
        self.emit_op(Op::JumpIfFalse);
        let jf_idxpath = self.here();
        self.emit_u16(0);

        // channel iteration: [channel] → ChanIterNext → [val, has]
        self.emit_op(Op::LoadLocal);
        self.emit_u16(iter_slot);
        self.emit_op(Op::ChanIterNext);
        self.emit_op(Op::JumpIfFalse);
        let jf_chan_done = self.here();
        self.emit_u16(0);
        // has_next: val on stack → elem, then edge to has_next
        self.store_place(elem)?;
        self.edge_jump(from_handler, has_next)?;

        let chan_done_ip = self.here();
        self.patch_u16_at(jf_chan_done, (chan_done_ip - (jf_chan_done + 2)) as u16);
        self.emit_op(Op::Pop); // discard val placeholder
        self.edge_jump(from_handler, done)?;

        // index path
        let idxpath_ip = self.here();
        self.patch_u16_at(jf_idxpath, (idxpath_ip - (jf_idxpath + 2)) as u16);
        self.emit_op(Op::LoadLocal);
        self.emit_u16(idx_slot);
        self.emit_op(Op::LoadLocal);
        self.emit_u16(len_slot);
        self.emit_op(Op::Lt);
        self.emit_op(Op::JumpIfFalse);
        let jf_idx_done = self.here();
        self.emit_u16(0);
        self.emit_op(Op::LoadLocal);
        self.emit_u16(iter_slot);
        self.emit_op(Op::LoadLocal);
        self.emit_u16(idx_slot);
        self.emit_op(Op::IterGet);
        self.store_place(elem)?;
        // idx += 1
        self.emit_op(Op::LoadLocal);
        self.emit_u16(idx_slot);
        let one2 = self.add_const(PoolConst::Int(1))?;
        self.emit_op(Op::LoadConst);
        self.emit_u16(one2);
        self.emit_op(Op::Add);
        self.emit_op(Op::StoreLocal);
        self.emit_u16(idx_slot);
        self.edge_jump(from_handler, has_next)?;

        let idx_done_ip = self.here();
        self.patch_u16_at(jf_idx_done, (idx_done_ip - (jf_idx_done + 2)) as u16);
        self.edge_jump(from_handler, done)?;
        Ok(())
    }

    // ----- handler stubs & patch resolution -----

    /// Emit per-handler landing stubs at the end of the chunk: store the
    /// thrown value into `catch_local` (or pop it), then jump to
    /// `handler_block`. Stubs are always forward targets of `PushHandler`.
    fn emit_handler_stubs(&mut self) -> Result<(), CompileError> {
        for (h, handler) in self.mir_fn.handlers.iter().enumerate() {
            let stub_ip = self.here();
            self.state.stub_ips.insert(BlockId(h as u32), stub_ip);
            match handler.catch_local {
                Some(local) => {
                    let idx = local.0 as usize;
                    let slot = self.state.slot_of.get(idx).copied();
                    match slot {
                        Some(Some(slot)) => {
                            self.emit_op(Op::StoreLocal);
                            self.emit_u16(slot);
                        }
                        Some(None) => {
                            // catch binding that is a capture param —
                            // shouldn't happen (fresh locals), fail safe
                            self.emit_op(Op::Pop);
                        }
                        None => {
                            return Err(CompileError::Unsupported(
                                "catch local out of range".into(),
                            ))
                        }
                    }
                }
                None => self.emit_op(Op::Pop),
            }
            if let Some(target) = self.state.block_ip.get(&handler.handler_block).copied() {
                self.jump_to_ip(target)?;
            } else {
                return Err(CompileError::Unsupported(
                    "handler block was not emitted".into(),
                ));
            }
        }
        Ok(())
    }

    /// Emit `JumpIfFalse` edge stubs: PopHandler×pops then jump to succ.
    /// Only needed when the false edge pops handlers or is backward.
    fn emit_edge_stubs(&mut self) -> Result<(), CompileError> {
        // Collect unique (succ,pops) pairs from jf_patches that need stubs.
        let mut needed: Vec<(BlockId, u32)> = Vec::new();
        for &(_, succ, packed) in &self.state.jf_patches {
            let pops = packed & 0x7FFF_FFFF;
            let backward = packed >> 31 != 0;
            if (pops > 0 || backward) && !needed.contains(&(succ, pops)) {
                needed.push((succ, pops));
            }
        }
        for (succ, pops) in needed {
            if self.state.edge_stubs.contains_key(&(succ, pops)) {
                continue;
            }
            let stub_id = BlockId(0xFFFF_FF00u32.wrapping_add(self.state.edge_stubs.len() as u32));
            let stub_ip = self.here();
            self.state.stub_ips.insert(stub_id, stub_ip);
            for _ in 0..pops {
                self.emit_op(Op::PopHandler);
            }
            if let Some(&target_ip) = self.state.block_ip.get(&succ) {
                self.jump_to_ip(target_ip)?;
            } else {
                return Err(CompileError::Unsupported(
                    "edge stub target block missing".into(),
                ));
            }
            self.state.edge_stubs.insert((succ, pops), stub_id);
        }
        Ok(())
    }

    fn resolve_patches(&mut self) -> Result<(), CompileError> {
        // forward Jumps
        let fwd = std::mem::take(&mut self.state.fwd_jumps);
        for (at, target) in fwd {
            let Some(&tip) = self.state.block_ip.get(&target) else {
                return Err(CompileError::Unsupported("jump to unemitted block".into()));
            };
            let offset = tip
                .checked_sub(at + 2)
                .ok_or(CompileError::JumpOutOfRange)?;
            if offset > u16::MAX as usize {
                return Err(CompileError::JumpOutOfRange);
            }
            self.patch_u16_at(at, offset as u16);
        }
        // PushHandler → stub ip
        let pushes = std::mem::take(&mut self.state.handler_pushes);
        for (at, h) in pushes {
            let Some(&tip) = self.state.stub_ips.get(&BlockId(h)) else {
                return Err(CompileError::Unsupported("missing handler stub".into()));
            };
            let offset = tip
                .checked_sub(at + 2)
                .ok_or(CompileError::JumpOutOfRange)?;
            if offset > u16::MAX as usize {
                return Err(CompileError::JumpOutOfRange);
            }
            self.patch_u16_at(at, offset as u16);
        }
        // JumpIfFalse → direct or stub
        let jfs = std::mem::take(&mut self.state.jf_patches);
        for (at, succ, packed) in jfs {
            let pops = packed & 0x7FFF_FFFF;
            let backward = packed >> 31 != 0;
            let target_ip = if pops > 0 || backward {
                let stub_id = self
                    .state
                    .edge_stubs
                    .get(&(succ, pops))
                    .copied()
                    .ok_or_else(|| CompileError::Unsupported("missing edge stub".into()))?;
                *self
                    .state
                    .stub_ips
                    .get(&stub_id)
                    .ok_or_else(|| CompileError::Unsupported("missing stub ip".into()))?
            } else {
                *self
                    .state
                    .block_ip
                    .get(&succ)
                    .ok_or_else(|| CompileError::Unsupported("jf target missing".into()))?
            };
            let offset = target_ip
                .checked_sub(at + 2)
                .ok_or(CompileError::JumpOutOfRange)?;
            if offset > u16::MAX as usize {
                return Err(CompileError::JumpOutOfRange);
            }
            self.patch_u16_at(at, offset as u16);
        }
        Ok(())
    }

    // ----- const pool -----

    fn add_const(&mut self, c: PoolConst) -> Result<u16, CompileError> {
        self.module
            .pool
            .try_add(c)
            .ok_or(CompileError::TooManyConstants)
    }

    fn intern_str(&mut self, s: &str) -> Result<u16, CompileError> {
        self.add_const(PoolConst::Str(s.to_string()))
    }
}

// cur_handler needs to be a field — patch the struct
impl<'m, 'a> FnEmitter<'m, 'a> {
    // placeholder — see struct field below
}

// ---------------------------------------------------------------------------
// Script (<main>) emission
// ---------------------------------------------------------------------------

struct ScriptEmitter<'m, 'a> {
    mir: &'m MirProgram,
    symbols: &'a SymbolTable,
    module: &'a mut Module,
    callable: &'a HashMap<String, u32>,
    chunk: Chunk,
}

impl<'m, 'a> ScriptEmitter<'m, 'a> {
    fn emit(&mut self) -> Result<(), CompileError> {
        // Option/Result prelude — identical to the AST backend.
        for (ty, variants) in [
            ("Option", [("Some", 1u8), ("None", 0u8)]),
            ("Result", [("Ok", 1u8), ("Err", 1u8)]),
        ] {
            let ty_idx = self.intern_str(ty)?;
            self.chunk.write_op(Op::NewEnumType, Span::zero());
            self.chunk.write_u16(ty_idx, Span::zero());
            self.chunk.write_u8(variants.len() as u8, Span::zero());
            for (v, arity) in variants {
                let vidx = self.intern_str(v)?;
                self.chunk.write_u16(vidx, Span::zero());
                self.chunk.write_u8(arity, Span::zero());
            }
            for (v, _) in variants {
                let vidx = self.intern_str(v)?;
                self.chunk.write_op(Op::Dup, Span::zero());
                self.chunk.write_op(Op::LoadConst, Span::zero());
                self.chunk.write_u16(vidx, Span::zero());
                self.chunk.write_op(Op::GetIndex, Span::zero());
                self.chunk.write_op(Op::DefineGlobal, Span::zero());
                self.chunk.write_u16(vidx, Span::zero());
            }
            self.chunk.write_op(Op::DefineGlobal, Span::zero());
            self.chunk.write_u16(ty_idx, Span::zero());
        }

        // User enum types.
        for e in &self.mir.enums {
            let type_idx = self.intern_str(self.symbols.resolve(e.name))?;
            self.chunk.write_op(Op::NewEnumType, Span::zero());
            self.chunk.write_u16(type_idx, Span::zero());
            self.chunk.write_u8(e.variants.len() as u8, Span::zero());
            for v in &e.variants {
                let vidx = self.intern_str(self.symbols.resolve(v.name))?;
                self.chunk.write_u16(vidx, Span::zero());
                self.chunk.write_u8(v.fields.len() as u8, Span::zero());
            }
            self.chunk.write_op(Op::DefineGlobal, Span::zero());
            self.chunk.write_u16(type_idx, Span::zero());
        }

        // Globals — 합성 `<global_init>` 함수가 모든 전역을 선언 순서대로
        // StoreGlobal(DefineGlobal)로 초기화한다. 리터럴/계산 초기화와
        // 아이템 순서 의미론 모두 AST 백엔드와 동일하다.
        if let Some(init) = self.mir.global_init {
            self.chunk.write_op(Op::MakeClosure, Span::zero());
            self.chunk.write_u16(init as u16 + 1, Span::zero());
            self.chunk.write_u8(0, Span::zero());
            self.chunk.write_op(Op::Call, Span::zero());
            self.chunk.write_u8(0, Span::zero());
            self.chunk.write_op(Op::Pop, Span::zero());
        }

        // Tail-call main/메인/メイン.
        let mut has_main = false;
        for name in ENTRY_NAMES {
            if let Some(&idx) = self.callable.get(name) {
                has_main = true;
                self.chunk.write_op(Op::MakeClosure, Span::zero());
                self.chunk.write_u16(idx as u16 + 1, Span::zero());
                self.chunk.write_u8(0, Span::zero());
                self.chunk.write_op(Op::Call, Span::zero());
                self.chunk.write_u8(0, Span::zero());
                break;
            }
        }
        if !has_main {
            self.chunk.write_op(Op::LoadNil, Span::zero());
        }
        self.chunk.write_op(Op::Return, Span::zero());
        Ok(())
    }

    fn add_const(&mut self, c: PoolConst) -> Result<u16, CompileError> {
        self.module
            .pool
            .try_add(c)
            .ok_or(CompileError::TooManyConstants)
    }

    fn intern_str(&mut self, s: &str) -> Result<u16, CompileError> {
        self.add_const(PoolConst::Str(s.to_string()))
    }
}
