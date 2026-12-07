//! HIR → MIR lowering
//!
//! Builds a control-flow graph (basic blocks + terminators) from HIR.

use co_hir::{
    BinOp as HBinOp, Block as HBlock, CaptureKind, EnumDef, Expression as HExpr,
    Function as HFunction, FunctionId, ImplDef, Literal, MatchArm, Param, Pattern,
    Program as HProgram, Statement as HStmt, UnOp as HUnOp,
};
use co_span::Span;
use co_symbol::{SymbolId, SymbolTable};
use co_type::{TypeData, TypeId, TypeTable};
use std::collections::HashMap;

use crate::{
    AggregateKind, BasicBlock, BinOp, BlockId, ClosureCapture, Constant, Local, LocalId,
    MirFunction, MirLowerError, MirProgram, Operand, Place, Projection, Rvalue, Statement,
    Terminator, UnOp,
};

pub struct MirBuilder<'a> {
    pub symbols: &'a SymbolTable,
    pub next_local: u32,
    pub next_block: u32,
    pub locals: Vec<Local>,
    pub blocks: Vec<BasicBlock>,
    pub current_block_stmts: Vec<Statement>,
    current_return_type: TypeId,
    current_block: Option<BlockId>,
    bindings: Vec<HashMap<SymbolId, LocalId>>,
    loop_stack: Vec<LoopContext>,
    /// Enum definitions for constructor-pattern lowering (discriminant
    /// index + variant field names). Populated by `lower_program`.
    enum_defs: Vec<EnumDef>,
    /// Impl blocks for resolved method-call lowering. Populated by
    /// `lower_program`.
    impls: Vec<ImplDef>,
    /// Global names visible to function bodies — reads become symbolic
    /// `Constant::Symbol` operands, bare writes become `StoreGlobal`,
    /// projected writes (`L[i] = v`) materialize into a temp local.
    globals: HashMap<SymbolId, TypeId>,
    /// Pattern-binding locals for the match arm currently being lowered.
    /// Stack because arm bodies may contain nested matches.
    arm_bindings: Vec<HashMap<SymbolId, LocalId>>,
    /// try/catch 핸들러 테이블 — `lower_function`이 `MirFunction`으로 옮긴다.
    handlers: Vec<crate::TryHandler>,
    /// 현재 블록들을 감싸는 핸들러 인덱스 스택(내부=뒤). `finish_current`가
    /// 각 블록에 스탬프한다.
    handler_stack: Vec<u32>,
    /// 열린 try-finally 컨텍스트 — 비예외 급격한 종료(return/break/
    /// continue)가 finally 블록을 인라인 실행하도록 보관한다.
    finally_stack: Vec<FinallyCtx>,
    /// 람다 합성 함수 대기열 — `(serial, HFunction, capture 수)`.
    /// `lower_function` 종료 시점에 비워 `extra_functions`로 옮긴다.
    pending_lambdas: Vec<(u32, HFunction, usize)>,
    /// 람다로 생성된 합성 `MirFunction`들 — `(serial, fn)` 쌍으로 쌓이며
    /// `lower_program`이 serial 순으로 정렬해 `program.functions` 뒤에
    /// 붙인다(중첩 람다는 완료 순서가 큐 순서와 다를 수 있다).
    extra_functions: Vec<(u32, MirFunction)>,
    /// `program.functions`의 최상위 함수 수 — `Rvalue::Closure.function`
    /// 인덱스의 기준점. `lower_program`이 설정한다.
    top_level_count: usize,
    /// 큐에 들어간 람다의 일련번호 — 최종 함수 인덱스 = top_level_count + serial.
    lambda_serial: u32,
    /// 최상위 함수 이름 → `MirProgram::functions` 인덱스. impl 메서드는
    /// 이름이 중복될 수 있어 여기 넣지 않는다(호출은 `FuncRef` 인덱스).
    fn_name_to_index: HashMap<SymbolId, u32>,
    /// `prog.functions.len()` — impl 메서드의 전역 함수 인덱스 계산 기준.
    fn_count: usize,
    /// impl 타깃 TypeId → `Type::method` linkage 이름 해석용 타입 테이블.
    /// `Pipeline::lower_hir`이 주입한다(없으면 export_name 없이 둔다).
    types: Option<&'a TypeTable>,
}

#[derive(Clone, Copy)]
struct LoopContext {
    break_target: BlockId,
    continue_target: BlockId,
    saw_break: bool,
    /// 루프 진입 시점의 finally_stack 깊이 — 루프 안에서 열린 try의
    /// finally만 break/continue 언와인드가 실행한다.
    finally_depth: usize,
}

/// 열린 try-finally의 컴파일타임 컨텍스트. break/continue/return 같은
/// 비예외 급격한 종료가 이 블록을 트램펄린 블록으로 인라인 실행한다.
struct FinallyCtx {
    /// finally 블록이 try 진입 시점의 스코프에서 이름을 해석하도록
    /// bindings를 이 깊이로 절단한다.
    scope_mark: usize,
    /// 이 try의 핸들러가 push되기 전 handler_stack 깊이 — finally
    /// 트램펄린 블록은 바깥 핸들러만 보이도록 스탬프돼야 한다.
    handler_depth: usize,
    finally: HBlock,
}

impl<'a> MirBuilder<'a> {
    pub fn new(symbols: &'a SymbolTable) -> Self {
        Self {
            symbols,
            next_local: 0,
            next_block: 0,
            locals: Vec::new(),
            blocks: Vec::new(),
            current_block_stmts: Vec::new(),
            current_return_type: TypeId::UNIT,
            current_block: None,
            bindings: Vec::new(),
            loop_stack: Vec::new(),
            enum_defs: Vec::new(),
            impls: Vec::new(),
            globals: HashMap::new(),
            arm_bindings: Vec::new(),
            handlers: Vec::new(),
            handler_stack: Vec::new(),
            finally_stack: Vec::new(),
            pending_lambdas: Vec::new(),
            extra_functions: Vec::new(),
            top_level_count: 0,
            lambda_serial: 0,
            fn_name_to_index: HashMap::new(),
            fn_count: 0,
            types: None,
        }
    }

    /// 타입 테이블 주입 — impl 메서드의 `Type::method` linkage 이름을
    /// `ImplDef.target`(TypeId)에서 해석하는 데 쓴다.
    pub fn with_types(mut self, types: &'a TypeTable) -> Self {
        self.types = Some(types);
        self
    }

    fn fresh_local(&mut self, ty: TypeId, name: Option<co_symbol::SymbolId>) -> LocalId {
        let id = LocalId(self.next_local);
        self.next_local += 1;
        let mut local = Local::new(id, ty);
        if let Some(n) = name {
            local = local.with_name(n);
        }
        self.locals.push(local);
        id
    }

    fn fresh_block(&mut self) -> BlockId {
        let id = BlockId(self.next_block);
        self.next_block += 1;
        id
    }

    fn start_block(&mut self, id: BlockId) {
        self.current_block = Some(id);
        self.current_block_stmts.clear();
    }

    fn push_scope(&mut self) {
        self.bindings.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.bindings.pop();
    }

    fn bind_local(&mut self, name: SymbolId, local: LocalId) {
        self.bindings.last_mut().expect("scope").insert(name, local);
    }

    fn finish_current(&mut self, term: Terminator, span: Span) -> BlockId {
        let id = self.current_block.take().expect("active MIR block");
        let mut bb = BasicBlock::new(id);
        bb.span = span;
        bb.handler = self.handler_stack.last().copied();
        bb.statements.append(&mut self.current_block_stmts);
        bb.set_terminator(term);
        self.blocks.push(bb);
        id
    }

    /// finally_stack[from..]을 팝하며 각 try의 finally 블록을 별도
    /// 트램펄린 블록으로 lowering한다(안쪽→바깥쪽 순서). 각 트램펄린은
    /// finally 본문을 실행한 뒤 다음 블록으로 Goto한다 — 호출부는 체인
    /// 마지막에 최종 터미네이터(Return/Goto)를 방출한다. 팝된 ctx는
    /// restore_finally로 복원한다. finally 안의 중첩 exit은 남은
    /// (바깥) ctx만 보고 재귀적으로 언와인드된다.
    fn emit_finally_chain(
        &mut self,
        from: usize,
        span: Span,
    ) -> Result<Vec<FinallyCtx>, MirLowerError> {
        let mut saved = Vec::new();
        let mut popped_handlers: Vec<u32> = Vec::new();
        while self.finally_stack.len() > from {
            let ctx = self.finally_stack.pop().expect("len checked");
            let bb = self.fresh_block();
            self.finish_current(Terminator::Goto { target: bb, span }, span);
            self.start_block(bb);
            // finally 본문의 throw는 이 try의 핸들러가 아니라 바깥
            // 핸들러로 가야 하므로 스택을 try 진입 깊이로 절단한다.
            while self.handler_stack.len() > ctx.handler_depth {
                popped_handlers.push(self.handler_stack.pop().expect("len checked"));
            }
            // finally는 try 진입 스코프에서 이름을 해석한다 — 본문 안쪽
            // 스코프의 바인딩이 새지 않게 절단 후 복원한다.
            let extra = self.bindings.split_off(ctx.scope_mark);
            let _ = self.lower_block(&ctx.finally, None)?;
            self.bindings.extend(extra);
            saved.push(ctx);
            if self.current_block.is_none() {
                break; // finally가 diverge — 나머지 체인은 도달 불가
            }
        }
        // 핸들러 스택 복원 — 언와인드 중 pop한 내부 핸들러들을 원래
        // 순서로 되돌린다(체인 블록들의 스탬프는 이미 기록됐다).
        for h in popped_handlers.into_iter().rev() {
            self.handler_stack.push(h);
        }
        Ok(saved)
    }

    /// emit_finally_chain이 팝한 ctx를 원래 순서(바깥→안쪽)로 복원한다.
    fn restore_finally(&mut self, saved: Vec<FinallyCtx>) {
        for ctx in saved.into_iter().rev() {
            self.finally_stack.push(ctx);
        }
    }

    pub fn lower_program(&mut self, prog: &HProgram) -> Result<MirProgram, MirLowerError> {
        // Struct/enum/trait declarations and generic-instantiation records
        // are type-level metadata: they emit no MIR code, so they are carried
        // implicitly (enum defs feed pattern lowering) rather than rejected.
        self.enum_defs = prog.enums.clone();
        self.impls = prog.impls.clone();
        self.globals = prog.globals.iter().map(|g| (g.name, g.type_id)).collect();

        let mut globals = Vec::new();
        for g in &prog.globals {
            // `initializer`는 리터럴 상수만 기록한다(메타데이터/덤프용).
            // 실제 초기화 코드는 아래 합성 `<global_init>` 함수가 모든
            // 전역에 대해 선언 순서대로 생성한다 — 계산된 초기화
            // (`static L = [1,2]`, `static M = f()`)도 지원된다.
            let initializer = match g.value.as_ref() {
                Some(HExpr::Literal { value, .. }) => Some(match value {
                    Literal::Int(i) => Constant::int(*i, g.type_id),
                    Literal::Float(f) => Constant::float(*f, g.type_id),
                    Literal::Str(s) => Constant::str(s.clone()),
                    Literal::Char(c) => Constant::Char(*c),
                    Literal::Bool(b) => Constant::bool_(*b),
                    Literal::Unit => Constant::Unit,
                }),
                _ => None,
            };
            let mut global = crate::MirGlobal::new(g.name, g.type_id, g.span);
            global.initializer = initializer;
            if g.mutable {
                global = global.mutable();
            }
            globals.push(global);
        }

        // Impl-block methods are functions too: they are reachable through
        // method calls, so they must appear in the MIR function list.
        // 최상위 함수는 이름→인덱스 맵을 채우고, impl 메서드는
        // `Type::method` linkage 이름을 export_name에 기록한다 —
        // VM의 MethodCall 폴백이 proto.name으로 조회하기 때문.
        self.fn_count = prog.functions.len();
        self.fn_name_to_index.clear();
        for (i, f) in prog.functions.iter().enumerate() {
            self.fn_name_to_index.insert(f.name, i as u32);
        }
        let top_level_count = prog
            .functions
            .iter()
            .chain(prog.impls.iter().flat_map(|i| i.methods.iter()))
            .count();
        self.top_level_count = top_level_count;
        let mut functions = Vec::new();
        for f in &prog.functions {
            functions.push(self.lower_function(f)?);
        }
        for imp in &prog.impls {
            let ty_name = self.impl_target_name(imp.target);
            for m in &imp.methods {
                let mut mf = self.lower_function(m)?;
                mf.export_name = Some(format!("{}::{}", ty_name, self.symbols.resolve(m.name)));
                functions.push(mf);
            }
        }
        // 람다 합성 함수는 최상위 함수들 뒤에 serial 순서대로 붙는다 —
        // `Rvalue::Closure.function` 인덱스가 이 배치를 가리킨다.
        // 전역 초기화 함수도 여기서 lowering한다 — 내부 람다가
        // pending_lambdas를 거쳐 extra_functions에 합류하도록
        // extra 수집보다 먼저 lower_function을 호출해야 한다.
        let mut init_fn = None;
        if !prog.globals.is_empty() {
            init_fn = Some(self.lower_global_init(prog)?);
        }
        let mut extra = std::mem::take(&mut self.extra_functions);
        extra.sort_by_key(|(serial, _)| *serial);
        functions.extend(extra.into_iter().map(|(_, f)| f));
        // init 함수는 모든 람다 뒤에 둔다 — `Rvalue::Closure.function`
        // 인덱스(top_level_count + serial)가 람다만 가리키므로 그 뒤에
        // 배치해야 충돌하지 않는다.
        let global_init = init_fn.map(|mf| {
            let index = functions.len() as u32;
            functions.push(mf);
            index
        });
        Ok(MirProgram {
            functions,
            globals,
            enums: prog.enums.clone(),
            global_init,
        })
    }

    /// 전역 초기화 합성 함수 — 모든 `prog.globals`에 대해
    /// `name = <init expr>` 대입문을 선언 순서대로 나열한 본문을 만들고
    /// 일반 함수처럼 lowering한다. 각 대입은 `StoreGlobal`로 내리고,
    /// 초기화 식은 임의의 HIR 표현식(호출/람다/집합체 포함)을 쓸 수 있다.
    /// 값이 없는 전역은 Unit 리터럴을 대입한다(bytecode 백엔드의
    /// LoadNil 상당 — `Constant::Unit`은 LoadNil로 방출된다).
    fn lower_global_init(&mut self, prog: &HProgram) -> Result<MirFunction, MirLowerError> {
        let span = prog
            .globals
            .first()
            .map(|g| g.span)
            .unwrap_or_else(Span::zero);
        let statements = prog
            .globals
            .iter()
            .map(|g| {
                let value = g.value.clone().unwrap_or(HExpr::Literal {
                    value: Literal::Unit,
                    type_id: TypeId::UNIT,
                    span: g.span,
                });
                HStmt::Assign {
                    target: HExpr::Var {
                        name: g.name,
                        type_id: g.type_id,
                        span: g.span,
                    },
                    value,
                    span: g.span,
                }
            })
            .collect();
        let body = HBlock::with_statements(span, statements);
        let function = HFunction::new(
            FunctionId::INVALID,
            SymbolId::INVALID,
            Vec::new(),
            TypeId::UNIT,
            body,
            span,
        );
        self.lower_function(&function)
    }

    /// impl 타깃 TypeId의 linkage 이름 — `Type::method`의 `Type` 부분.
    /// 구조체/enum 등 Named·Generic 타입에서 이름을 취하고, 해석
    /// 불가(types 미주입·비명명 타입)면 `?`로 둔다 — 호출 측은
    /// 어차피 FuncRef 인덱스로 직접 연결된다.
    ///
    /// HIR lower의 의사 TypeId 규약(`TypeId(900_000 + type_name_sym)`,
    /// co-hir lower.rs `resolve_type_name`, LLVM emitter와 동일 규약)은
    /// TypeTable에 없으므로 심볼 id로 역산해 이름을 취한다. 그 외에도
    /// ERROR(u32::MAX) 등 테이블 범위 밖 id는 `?`로 둔다 — get()은
    /// 범위 검사가 없으므로 호출 전 반드시 걸러야 한다.
    fn impl_target_name(&self, target: TypeId) -> String {
        if target.0 >= 900_000 {
            return self
                .symbols
                .resolve(SymbolId(target.0.wrapping_sub(900_000)))
                .to_string();
        }
        let Some(types) = self.types else {
            return "?".to_string();
        };
        if target.0 as usize >= types.type_count() {
            return "?".to_string();
        }
        match &types.get(target).data {
            TypeData::Named { name, .. } | TypeData::Generic { name, .. } => name.clone(),
            _ => "?".to_string(),
        }
    }

    /// impl 메서드의 `MirProgram::functions` 인덱스 — `prog.functions`
    /// 뒤에 impl 블록 순서대로 methods가 이어지는 배치를 따른다.
    fn impl_method_index(&self, impl_index: usize, method_index: usize) -> Option<u32> {
        let mut base = self.fn_count;
        for (i, imp) in self.impls.iter().enumerate() {
            if i == impl_index {
                return Some((base + method_index) as u32);
            }
            base += imp.methods.len();
        }
        None
    }

    pub fn lower_function(&mut self, f: &HFunction) -> Result<MirFunction, MirLowerError> {
        self.next_local = 0;
        self.next_block = 0;
        self.current_return_type = f.return_type;
        self.locals.clear();
        self.blocks.clear();
        self.current_block_stmts.clear();
        self.current_block = None;
        self.bindings.clear();
        self.loop_stack.clear();
        self.arm_bindings.clear();
        self.handlers.clear();
        self.handler_stack.clear();

        self.push_scope();
        let mut params = Vec::new();
        for p in &f.params {
            let id = self.fresh_local(p.type_id, Some(p.name));
            self.bind_local(p.name, id);
            params.push(self.locals.last().unwrap().clone());
        }

        let entry = self.fresh_block();
        self.start_block(entry);

        if let Some(expr) = f.body.expr.as_deref() {
            if expr.type_id() != f.return_type
                && expr.type_id() != TypeId::ERROR
                && f.return_type != TypeId::ERROR
            {
                return Err(MirLowerError::new(
                    expr.span(),
                    "function trailing expression type does not match its return type",
                ));
            }
        }
        let trailing = self.lower_block(&f.body, None)?;
        if self.current_block.is_some() {
            let value = match trailing {
                Some(value) => Some(value),
                None if f.return_type == TypeId::UNIT => None,
                None => {
                    return Err(MirLowerError::new(
                        f.body.span,
                        "non-Unit function can reach its end without returning a value",
                    ))
                }
            };
            self.finish_current(
                Terminator::Return {
                    value,
                    span: f.body.span,
                },
                f.body.span,
            );
        }

        self.pop_scope();
        let result = MirFunction {
            name: f.name,
            params,
            locals: self.locals.clone(),
            blocks: self.blocks.clone(),
            entry,
            return_type: f.return_type,
            span: f.span,
            handlers: self.handlers.clone(),
            is_async: f.is_async,
            capture_params: 0,
            export_name: None,
        };

        // 이 함수 안에서 발견된 람다 합성 함수를 큐 순서대로 lowering한다.
        // 합성 함수 안의 중첩 람다는 재귀 호출이 같은 방식으로 비운다.
        while !self.pending_lambdas.is_empty() {
            let (serial, lf, capture_count) = self.pending_lambdas.remove(0);
            let mut mf = self.lower_function(&lf)?;
            mf.capture_params = capture_count as u32;
            self.extra_functions.push((serial, mf));
        }
        Ok(result)
    }

    fn lower_stmt(&mut self, stmt: &HStmt) -> Result<(), MirLowerError> {
        match stmt {
            HStmt::Let {
                name,
                type_id,
                value,
                span,
            } => {
                let ty = type_id.unwrap_or(value.type_id());
                let rval = self.lower_statement_value(value)?;
                let dst = self.fresh_local(ty, Some(*name));
                self.bind_local(*name, dst);
                self.current_block_stmts.push(Statement::Assign {
                    dst: Place::local(dst),
                    rvalue: rval,
                    span: *span,
                });
            }
            HStmt::Assign {
                target,
                value,
                span,
            } => {
                if let Some((name, projections)) = self.global_store_place(target)? {
                    let rvalue = self.lower_statement_value(value)?;
                    self.current_block_stmts.push(Statement::StoreGlobal {
                        name,
                        projections,
                        rvalue,
                        span: *span,
                    });
                } else {
                    let place = self.lower_place(target).map_err(|mut error| {
                        error.span = target.span();
                        error
                    })?;
                    let rvalue = self.lower_statement_value(value)?;
                    self.current_block_stmts.push(Statement::Assign {
                        dst: place,
                        rvalue,
                        span: *span,
                    });
                }
            }
            HStmt::Expr { expr, span } => {
                if is_assign_expr(expr) {
                    let _ = self.lower_assign_expr(expr)?;
                } else {
                    let _ = self.lower_expr(expr)?;
                }
                let _ = span;
            }
            HStmt::Return { value, span } => {
                if let Some(value) = value {
                    if value.type_id() != self.current_return_type
                        && self.current_return_type != TypeId::ERROR
                        && value.type_id() != TypeId::ERROR
                    {
                        return Err(MirLowerError::new(
                            value.span(),
                            "return value type does not match the function return type",
                        ));
                    }
                } else if self.current_return_type != TypeId::UNIT {
                    return Err(MirLowerError::new(
                        *span,
                        "non-Unit function cannot return without a value",
                    ));
                }
                let value = value.as_ref().map(|v| self.lower_expr(v)).transpose()?;
                if self.finally_stack.is_empty() {
                    self.finish_current(Terminator::Return { value, span: *span }, *span);
                } else {
                    // try-finally 안 — 반환값을 보존하고 모든 finally를
                    // 안쪽→바깥쪽 순서로 실행한 뒤 Return한다.
                    let ret_local = self.fresh_local(self.current_return_type, None);
                    self.assign_branch_value(ret_local, value, self.current_return_type, *span)?;
                    let saved = self.emit_finally_chain(0, *span)?;
                    if self.current_block.is_some() {
                        self.finish_current(
                            Terminator::Return {
                                value: Some(Operand::Copy(Place::local(ret_local))),
                                span: *span,
                            },
                            *span,
                        );
                    }
                    self.restore_finally(saved);
                }
            }
            HStmt::Break { span, .. } => {
                let Some(c) = self.loop_stack.last_mut() else {
                    return Err(MirLowerError::new(*span, "break used outside a loop"));
                };
                c.saw_break = true;
                let target = c.break_target;
                let from = c.finally_depth;
                if self.finally_stack.len() > from {
                    let saved = self.emit_finally_chain(from, *span)?;
                    if self.current_block.is_some() {
                        self.finish_current(
                            Terminator::Goto {
                                target,
                                span: *span,
                            },
                            *span,
                        );
                    }
                    self.restore_finally(saved);
                } else {
                    self.finish_current(
                        Terminator::Goto {
                            target,
                            span: *span,
                        },
                        *span,
                    );
                }
            }
            HStmt::Continue { span } => {
                let Some((target, from)) = self
                    .loop_stack
                    .last()
                    .map(|c| (c.continue_target, c.finally_depth))
                else {
                    return Err(MirLowerError::new(*span, "continue used outside a loop"));
                };
                if self.finally_stack.len() > from {
                    let saved = self.emit_finally_chain(from, *span)?;
                    if self.current_block.is_some() {
                        self.finish_current(
                            Terminator::Goto {
                                target,
                                span: *span,
                            },
                            *span,
                        );
                    }
                    self.restore_finally(saved);
                } else {
                    self.finish_current(
                        Terminator::Goto {
                            target,
                            span: *span,
                        },
                        *span,
                    );
                }
            }
            HStmt::Block { block, .. } => {
                let _ = self.lower_block(block, None)?;
            }
            HStmt::If {
                condition,
                then_branch,
                else_branch,
                span,
            } => {
                let cond_op = self.lower_expr(condition)?;
                let then_bb = self.fresh_block();
                let else_bb = self.fresh_block();
                let join_bb = self.fresh_block();
                self.finish_current(
                    Terminator::Branch {
                        condition: cond_op,
                        true_block: then_bb,
                        false_block: else_bb,
                        span: *span,
                    },
                    *span,
                );

                self.start_block(then_bb);
                self.lower_block(then_branch, None)?;
                let then_falls_through = self.current_block.is_some();
                if then_falls_through {
                    self.finish_current(
                        Terminator::Goto {
                            target: join_bb,
                            span: then_branch.span,
                        },
                        then_branch.span,
                    );
                }

                self.start_block(else_bb);
                if let Some(else_branch) = else_branch {
                    self.lower_block(else_branch, None)?;
                }
                let else_falls_through = self.current_block.is_some();
                if else_falls_through {
                    self.finish_current(
                        Terminator::Goto {
                            target: join_bb,
                            span: *span,
                        },
                        *span,
                    );
                }

                if then_falls_through || else_falls_through {
                    self.start_block(join_bb);
                } else {
                    self.current_block = None;
                }
            }
            HStmt::While {
                condition,
                body,
                span,
            } => {
                let loop_bb = self.fresh_block();
                let body_bb = self.fresh_block();
                let exit_bb = self.fresh_block();

                let goto = Terminator::Goto {
                    target: loop_bb,
                    span: *span,
                };
                self.finish_current(goto, *span);
                self.start_block(loop_bb);
                let cond_op = self.lower_expr(condition)?;
                self.finish_current(
                    Terminator::Branch {
                        condition: cond_op,
                        true_block: body_bb,
                        false_block: exit_bb,
                        span: *span,
                    },
                    *span,
                );

                self.start_block(body_bb);
                self.loop_stack.push(LoopContext {
                    break_target: exit_bb,
                    continue_target: loop_bb,
                    saw_break: false,
                    finally_depth: self.finally_stack.len(),
                });
                let _ = self.lower_block(body, None)?;
                self.loop_stack.pop();
                if self.current_block.is_some() {
                    self.finish_current(
                        Terminator::Goto {
                            target: loop_bb,
                            span: *span,
                        },
                        *span,
                    );
                }

                self.start_block(exit_bb);
            }
            HStmt::Loop { body, span } => {
                let body_bb = self.fresh_block();
                let exit_bb = self.fresh_block();

                let goto = Terminator::Goto {
                    target: body_bb,
                    span: *span,
                };
                self.finish_current(goto, *span);

                self.start_block(body_bb);
                self.loop_stack.push(LoopContext {
                    break_target: exit_bb,
                    continue_target: body_bb,
                    saw_break: false,
                    finally_depth: self.finally_stack.len(),
                });
                let _ = self.lower_block(body, None)?;
                let context = self.loop_stack.pop().expect("loop context");
                if self.current_block.is_some() {
                    self.finish_current(
                        Terminator::Goto {
                            target: body_bb,
                            span: *span,
                        },
                        *span,
                    );
                }
                if context.saw_break {
                    self.start_block(exit_bb);
                } else {
                    self.current_block = None;
                }
            }
            HStmt::Match {
                scrutinee,
                arms,
                span,
            } => {
                self.lower_match(scrutinee, arms, false, TypeId::UNIT, *span)?;
            }
            HStmt::For {
                variable,
                iterator,
                body,
                span,
            } => {
                // 컬렉션 for-in — 이터러블을 한 번 평가해 지역에 고정하고
                // IterNext 프리미티브가 소진까지 원소를 꺼낸다. 인터프리터의
                // iter_to_vec 스냅샷 의미론상 원본 바인딩은 소비하지 않으므로
                // Move 피연산자는 Copy로 강등한다.
                let iter_op = self.lower_expr(iterator)?;
                let iter_op = match iter_op {
                    Operand::Move(p) => Operand::Copy(p),
                    other => other,
                };
                let iter_local = self.fresh_local(iterator.type_id(), None);
                self.current_block_stmts.push(Statement::Assign {
                    dst: Place::local(iter_local),
                    rvalue: Rvalue::Use(iter_op),
                    span: *span,
                });

                let loop_bb = self.fresh_block();
                let body_bb = self.fresh_block();
                let exit_bb = self.fresh_block();
                self.finish_current(
                    Terminator::Goto {
                        target: loop_bb,
                        span: *span,
                    },
                    *span,
                );

                self.start_block(loop_bb);
                let elem = self.fresh_local(TypeId::ERROR, Some(*variable));
                self.push_scope();
                self.bind_local(*variable, elem);
                self.finish_current(
                    Terminator::IterNext {
                        iter: Operand::Copy(Place::local(iter_local)),
                        elem: Place::local(elem),
                        has_next: body_bb,
                        done: exit_bb,
                        span: *span,
                    },
                    *span,
                );

                self.start_block(body_bb);
                self.loop_stack.push(LoopContext {
                    break_target: exit_bb,
                    continue_target: loop_bb,
                    saw_break: false,
                    finally_depth: self.finally_stack.len(),
                });
                let _ = self.lower_block(body, None)?;
                self.loop_stack.pop();
                if self.current_block.is_some() {
                    self.finish_current(
                        Terminator::Goto {
                            target: loop_bb,
                            span: *span,
                        },
                        *span,
                    );
                }
                self.pop_scope();

                self.start_block(exit_bb);
            }
        }
        Ok(())
    }

    fn lower_block(
        &mut self,
        block: &HBlock,
        _result: Option<LocalId>,
    ) -> Result<Option<Operand>, MirLowerError> {
        self.push_scope();
        let result = (|| {
            // 인터프리터 eval_block과 동일한 블록 값 규약: 마지막
            // Expr 문의 값이 블록 값이다(HIR은 `expr` 필드를 쓰지 않고
            // 모든 내용을 statements에 담는다). 대입 식은 별도 경로로
            // 내려야 place 규약이 유지된다.
            let mut tail_value: Option<Operand> = None;
            for stmt in &block.statements {
                if self.current_block.is_none() {
                    break;
                }
                if let HStmt::Expr { expr, .. } = stmt {
                    tail_value = Some(if is_assign_expr(expr) {
                        self.lower_assign_expr(expr)?
                    } else {
                        self.lower_expr(expr)?
                    });
                } else {
                    self.lower_stmt(stmt)?;
                }
            }
            // `expr` 필드는 명시적 꼬리 표현(테스트/수동 HIR이 사용) —
            // statements의 마지막 Expr 값보다 우선한다.
            if self.current_block.is_some() {
                if let Some(expr) = block.expr.as_deref() {
                    tail_value = Some(self.lower_expr(expr)?);
                }
                Ok(tail_value)
            } else {
                Ok(None)
            }
        })();
        self.pop_scope();
        result
    }

    fn lower_statement_value(&mut self, expr: &HExpr) -> Result<Rvalue, MirLowerError> {
        match expr {
            // Short-circuit operators, assignments and ranges need CFG
            // edges or produce values through `lower_expr`; route them there.
            HExpr::Binary { op, .. }
                if matches!(op, HBinOp::And | HBinOp::Or)
                    || op.is_assignment()
                    || matches!(op, HBinOp::Range | HBinOp::RangeInclusive) =>
            {
                Ok(Rvalue::Use(self.lower_expr(expr)?))
            }
            HExpr::Literal { .. } | HExpr::Var { .. } | HExpr::Unary { .. } => {
                self.lower_rvalue(expr)
            }
            HExpr::Binary { .. } if !contains_call(expr) => self.lower_rvalue(expr),
            _ => Ok(Rvalue::Use(self.lower_expr(expr)?)),
        }
    }

    fn lower_rvalue(&mut self, expr: &HExpr) -> Result<Rvalue, MirLowerError> {
        match expr {
            HExpr::Literal { value, type_id, .. } => {
                let c = match value {
                    co_hir::Literal::Int(i) => Constant::int(*i, *type_id),
                    co_hir::Literal::Float(f) => Constant::float(*f, *type_id),
                    co_hir::Literal::Str(s) => Constant::str(s.clone()),
                    co_hir::Literal::Char(c) => Constant::Char(*c),
                    co_hir::Literal::Bool(b) => Constant::bool_(*b),
                    co_hir::Literal::Unit => Constant::Unit,
                };
                Ok(Rvalue::Use(Operand::Constant(c)))
            }
            HExpr::Var { name, span, .. } => Ok(Rvalue::Use(self.var_operand(*name, *span)?)),
            HExpr::Binary {
                op,
                lhs,
                rhs,
                type_id,
                span,
            } => {
                if matches!(op, HBinOp::And | HBinOp::Or) {
                    return Err(MirLowerError::new(
                        *span,
                        "short-circuit logical operators must be lowered through `lower_expr`",
                    ));
                }
                if matches!(op, HBinOp::Range | HBinOp::RangeInclusive) {
                    let l = self.lower_expr(lhs)?;
                    let r = self.lower_expr(rhs)?;
                    let inclusive =
                        Operand::Constant(Constant::bool_(matches!(op, HBinOp::RangeInclusive)));
                    return Ok(Rvalue::Aggregate {
                        kind: AggregateKind::Range,
                        operands: vec![l, r, inclusive],
                    });
                }
                if contains_call(expr) {
                    let lhs = self.lower_expr(lhs)?;
                    let rhs = self.lower_expr(rhs)?;
                    let mb = match op {
                        HBinOp::Add => BinOp::Add,
                        HBinOp::Sub => BinOp::Sub,
                        HBinOp::Mul => BinOp::Mul,
                        HBinOp::Div => BinOp::Div,
                        HBinOp::Rem => BinOp::Rem,
                        HBinOp::BitAnd => BinOp::BitAnd,
                        HBinOp::BitOr => BinOp::BitOr,
                        HBinOp::BitXor => BinOp::BitXor,
                        HBinOp::Shl => BinOp::Shl,
                        HBinOp::Shr => BinOp::Shr,
                        HBinOp::Eq => BinOp::Eq,
                        HBinOp::Ne => BinOp::Ne,
                        HBinOp::Lt => BinOp::Lt,
                        HBinOp::Gt => BinOp::Gt,
                        HBinOp::Le => BinOp::Le,
                        HBinOp::Ge => BinOp::Ge,
                        // `mod` shares `BinOp::Rem` — LLVM lowers both to `srem`.
                        HBinOp::Mod => BinOp::Rem,
                        _ => {
                            return Err(MirLowerError::new(
                                *span,
                                format!("unsupported binary operator {op:?}"),
                            ))
                        }
                    };
                    let dst = self.fresh_local(*type_id, None);
                    self.current_block_stmts.push(Statement::Assign {
                        dst: Place::local(dst),
                        rvalue: Rvalue::BinaryOp { op: mb, lhs, rhs },
                        span: *span,
                    });
                    return Ok(Rvalue::Use(Operand::Copy(Place::local(dst))));
                }
                let mb = match op {
                    HBinOp::Add => BinOp::Add,
                    HBinOp::Sub => BinOp::Sub,
                    HBinOp::Mul => BinOp::Mul,
                    HBinOp::Div => BinOp::Div,
                    HBinOp::And => BinOp::And,
                    HBinOp::Or => BinOp::Or,
                    HBinOp::BitAnd => BinOp::BitAnd,
                    HBinOp::BitOr => BinOp::BitOr,
                    HBinOp::BitXor => BinOp::BitXor,
                    HBinOp::Shl => BinOp::Shl,
                    HBinOp::Shr => BinOp::Shr,
                    HBinOp::Eq => BinOp::Eq,
                    HBinOp::Ne => BinOp::Ne,
                    HBinOp::Lt => BinOp::Lt,
                    HBinOp::Gt => BinOp::Gt,
                    HBinOp::Le => BinOp::Le,
                    HBinOp::Ge => BinOp::Ge,
                    HBinOp::Mod | HBinOp::Rem => BinOp::Rem,
                    _ => {
                        return Err(MirLowerError::new(
                            *span,
                            format!("unsupported binary operator {op:?}"),
                        ))
                    }
                };
                let l = self.lower_expr(lhs)?;
                let r = self.lower_expr(rhs)?;
                let _ = type_id;
                Ok(Rvalue::BinaryOp {
                    op: mb,
                    lhs: l,
                    rhs: r,
                })
            }
            HExpr::Unary {
                op, operand, span, ..
            } => {
                match op {
                    HUnOp::Ref | HUnOp::RefMut => {
                        let place = self.lower_place(operand).map_err(|mut e| {
                            e.span = *span;
                            e
                        })?;
                        return Ok(Rvalue::Ref {
                            place,
                            mutable: matches!(op, HUnOp::RefMut),
                        });
                    }
                    HUnOp::Deref => {
                        let inner = self.lower_expr(operand)?;
                        let place = match inner {
                            Operand::Copy(p) | Operand::Move(p) => p,
                            _ => {
                                return Err(MirLowerError::new(
                                    *span,
                                    "cannot dereference a non-place operand",
                                ))
                            }
                        };
                        return Ok(Rvalue::Use(Operand::Copy(place.deref())));
                    }
                    _ => {}
                }
                let u = match op {
                    HUnOp::Neg => UnOp::Neg,
                    HUnOp::Not => UnOp::Not,
                    HUnOp::BitNot => UnOp::BitNot,
                    _ => unreachable!("ref/deref handled above"),
                };
                let inner = self.lower_expr(operand)?;
                Ok(Rvalue::UnaryOp {
                    op: u,
                    operand: inner,
                })
            }
            other => Err(MirLowerError::new(
                other.span(),
                format!(
                    "expression lowering is not implemented for {}",
                    expression_kind(other)
                ),
            )),
        }
    }

    fn lower_expr(&mut self, expr: &HExpr) -> Result<Operand, MirLowerError> {
        match expr {
            HExpr::Literal { value, type_id, .. } => {
                let c = match value {
                    co_hir::Literal::Int(i) => Constant::int(*i, *type_id),
                    co_hir::Literal::Float(f) => Constant::float(*f, *type_id),
                    co_hir::Literal::Str(s) => Constant::str(s.clone()),
                    co_hir::Literal::Char(c) => Constant::Char(*c),
                    co_hir::Literal::Bool(b) => Constant::bool_(*b),
                    co_hir::Literal::Unit => Constant::Unit,
                };
                Ok(Operand::Constant(c))
            }
            HExpr::Var { name, span, .. } => self.var_operand(*name, *span),
            HExpr::Field { .. } | HExpr::Index { .. } => {
                let place = self.lower_place(expr)?;
                if !place.projections.is_empty() {
                    let temp = self.fresh_local(expr.type_id(), None);
                    self.current_block_stmts.push(Statement::Assign {
                        dst: Place::local(temp),
                        rvalue: Rvalue::Use(Operand::Copy(place)),
                        span: expr.span(),
                    });
                    Ok(Operand::Copy(Place::local(temp)))
                } else {
                    Ok(Operand::Copy(place))
                }
            }
            HExpr::Tuple {
                elements,
                type_id,
                span,
            } => {
                let mut operands = Vec::with_capacity(elements.len());
                for element in elements {
                    operands.push(self.lower_expr(element)?);
                }
                self.lower_aggregate(AggregateKind::Tuple, operands, *type_id, *span)
            }
            HExpr::Array {
                elements,
                type_id,
                span,
            } => {
                let mut operands = Vec::with_capacity(elements.len());
                for element in elements {
                    operands.push(self.lower_expr(element)?);
                }
                self.lower_aggregate(AggregateKind::Array, operands, *type_id, *span)
            }
            HExpr::Block {
                block,
                type_id,
                span,
            } => {
                let value = self.lower_block(block, None)?;
                match value {
                    Some(value) => Ok(value),
                    // 블록이 diverge하면(Throw/Return 등) 값은 관측되지
                    // 않으므로 Unit을 돌려준다 — 타입 검사도 의미 없다.
                    None if self.current_block.is_none() => Ok(Operand::Constant(Constant::Unit)),
                    None if *type_id == TypeId::UNIT || *type_id == TypeId::ERROR => {
                        Ok(Operand::Constant(Constant::Unit))
                    }
                    None => Err(MirLowerError::new(
                        *span,
                        "non-Unit block expression has no trailing value",
                    )),
                }
            }
            HExpr::If {
                condition,
                then_branch,
                else_branch,
                type_id,
                span,
            } => self.lower_if_expression(
                condition,
                then_branch,
                else_branch.as_ref(),
                *type_id,
                *span,
            ),
            HExpr::Map {
                entries,
                type_id,
                span,
            } => {
                let mut operands = Vec::with_capacity(entries.len() * 2);
                for (key, value) in entries {
                    operands.push(self.lower_expr(key)?);
                    operands.push(self.lower_expr(value)?);
                }
                self.lower_aggregate(AggregateKind::Map, operands, *type_id, *span)
            }
            HExpr::StructLiteral {
                name,
                fields,
                type_id,
                span,
            } => {
                let mut operands = Vec::with_capacity(fields.len() * 2);
                for (field, value) in fields {
                    operands.push(Operand::Constant(Constant::Symbol(*field)));
                    operands.push(self.lower_expr(value)?);
                }
                self.lower_aggregate(AggregateKind::Struct(*name), operands, *type_id, *span)
            }
            HExpr::Call {
                func,
                args,
                type_id,
                span,
            } => {
                let callee = self.lower_callee(func)?;
                let mut lowered_args = Vec::with_capacity(args.len());
                for arg in args {
                    lowered_args.push(self.lower_expr(arg)?);
                }
                let args = lowered_args;
                let destination = self.fresh_local(*type_id, None);
                let target = self.fresh_block();
                self.finish_current(
                    Terminator::Call {
                        func: callee,
                        args,
                        destination: Place::local(destination),
                        target,
                        span: *span,
                    },
                    *span,
                );
                self.start_block(target);
                Ok(Operand::Copy(Place::local(destination)))
            }
            HExpr::Binary {
                op,
                lhs,
                rhs,
                type_id,
                span,
            } if matches!(op, HBinOp::And | HBinOp::Or) => {
                self.lower_short_circuit(*op, lhs, rhs, *type_id, *span)
            }
            HExpr::Binary {
                op, lhs, rhs, span, ..
            } if op.is_assignment() => self.lower_assign_expr_parts(*op, lhs, rhs, *span),
            HExpr::Match {
                scrutinee,
                arms,
                type_id,
                span,
            } => match self.lower_match(scrutinee, arms, true, *type_id, *span)? {
                Some(operand) => Ok(operand),
                None => Err(MirLowerError::new(
                    *span,
                    "match expression produced no value",
                )),
            },
            HExpr::Method {
                receiver,
                method,
                args,
                resolved_impl,
                type_id,
                span,
            } => self.lower_method_call(receiver, *method, args, *resolved_impl, *type_id, *span),
            HExpr::Range {
                start,
                end,
                inclusive,
                type_id,
                span,
            } => {
                let start_op = match start {
                    Some(e) => self.lower_expr(e)?,
                    None => Operand::Constant(Constant::Null),
                };
                let end_op = match end {
                    Some(e) => self.lower_expr(e)?,
                    None => Operand::Constant(Constant::Null),
                };
                self.lower_aggregate(
                    AggregateKind::Range,
                    vec![
                        start_op,
                        end_op,
                        Operand::Constant(Constant::bool_(*inclusive)),
                    ],
                    *type_id,
                    *span,
                )
            }
            HExpr::Throw { value, span, .. } => {
                let thrown = self.lower_expr(value)?;
                if self.current_block.is_some() {
                    self.finish_current(
                        Terminator::Throw {
                            value: thrown,
                            span: *span,
                        },
                        *span,
                    );
                }
                // Diverging: the operand is never observed; Unit keeps the
                // type simple for callers that still expect a value.
                Ok(Operand::Constant(Constant::Unit))
            }
            HExpr::Try {
                body,
                catch_pat,
                handler,
                finally,
                type_id,
                span,
            } => self.lower_try(
                body,
                catch_pat.as_ref(),
                handler.as_ref(),
                finally.as_ref(),
                *type_id,
                *span,
            ),
            HExpr::EnumConstruct {
                type_name,
                variant,
                args,
                type_id,
                span,
                ..
            } => {
                let mut operands = Vec::with_capacity(args.len());
                for arg in args {
                    operands.push(self.lower_expr(arg)?);
                }
                self.lower_aggregate(
                    AggregateKind::Enum {
                        type_name: *type_name,
                        variant: *variant,
                    },
                    operands,
                    *type_id,
                    *span,
                )
            }
            HExpr::Lambda {
                params,
                body,
                captures,
                type_id,
                span,
            } => self.lower_lambda(params, body, captures, *type_id, *span),
            other => {
                let dst = self.fresh_local(other.type_id(), None);
                let rvalue = self.lower_rvalue(other)?;
                self.current_block_stmts.push(Statement::Assign {
                    dst: Place::local(dst),
                    rvalue,
                    span: other.span(),
                });
                Ok(Operand::Copy(Place::local(dst)))
            }
        }
    }

    /// 람다 → 클로저: 본문을 캡처-우선 합성 `HFunction`으로 큐에 넣고
    /// `Rvalue::Closure`로 캡처 피연산자를 모아 임시 지역에 담는다.
    /// 합성 함수의 파라미터 순서 = 캡처(HIR 순서) ++ 람다 파라미터 —
    /// 호출자는 클로저 값을 호출할 때 캡처를 먼저 넘기는 규약이다.
    fn lower_lambda(
        &mut self,
        params: &[(SymbolId, TypeId)],
        body: &HBlock,
        captures: &[co_hir::Capture],
        type_id: TypeId,
        span: Span,
    ) -> Result<Operand, MirLowerError> {
        // 전역 캡처는 합성 함수의 캡처 파라미터에서 제외한다 — 전역은
        // place가 없으므로 ByRef 캡처가 성립하지 않고, 값 스냅샷으로
        // 내리면 `static` 갱신이 호출 시점에 반영되지 않아 인터프리터의
        // 동적 전역 조회와 발산한다. 캡처 목록에서 빼면 합성 본문의
        // Var 참조가 `var_operand`의 globals 경로로 내려가 호출 시점에
        // 전역을 읽는다(live read — tree/bytecode와 동일 의미론).
        let local_captures: Vec<&co_hir::Capture> = captures
            .iter()
            .filter(|c| !self.globals.contains_key(&c.name))
            .collect();
        let mut fparams = Vec::with_capacity(local_captures.len() + params.len());
        for c in &local_captures {
            // 캡처 타입은 HIR이 기록하지 않는다 — ERROR로 두면
            // 타입 검사를 건너뛰는 기존 규약을 따른다.
            fparams.push(Param::new(c.name, TypeId::ERROR, span));
        }
        for (name, ty) in params {
            fparams.push(Param::new(*name, *ty, span));
        }
        let synthetic = HFunction::new(
            FunctionId::INVALID,
            SymbolId::INVALID,
            fparams,
            // 람다 반환 타입은 함수 타입 안에 중첩돼 있어 여기서는 알 수
            // 없다 — 본문 꼬리 값 규약이 반환을 결정한다.
            TypeId::ERROR,
            body.clone(),
            span,
        );
        let index = self.top_level_count as u32 + self.lambda_serial;
        self.pending_lambdas
            .push((self.lambda_serial, synthetic, local_captures.len()));
        self.lambda_serial += 1;

        // 캡처 피연산자 — ByRef/ByMutRef는 `Rvalue::Ref` 임시 지역을 거쳐
        // 참조 값을 넘긴다(호출 규약상 캡처는 파라미터로 전달된다).
        let mut capture_ops = Vec::with_capacity(local_captures.len());
        for c in &local_captures {
            let var = HExpr::Var {
                name: c.name,
                type_id: TypeId::ERROR,
                span,
            };
            let operand = match c.kind {
                CaptureKind::ByValue => self.lower_expr(&var)?,
                CaptureKind::ByRef | CaptureKind::ByMutRef => {
                    let place = self.lower_place(&var)?;
                    let tmp = self.fresh_local(TypeId::ERROR, None);
                    self.current_block_stmts.push(Statement::Assign {
                        dst: Place::local(tmp),
                        rvalue: Rvalue::Ref {
                            place,
                            mutable: c.kind == CaptureKind::ByMutRef,
                        },
                        span,
                    });
                    Operand::Copy(Place::local(tmp))
                }
            };
            capture_ops.push(ClosureCapture {
                operand,
                kind: c.kind,
            });
        }

        let dst = self.fresh_local(type_id, None);
        self.current_block_stmts.push(Statement::Assign {
            dst: Place::local(dst),
            rvalue: Rvalue::Closure {
                function: index,
                captures: capture_ops,
            },
            span,
        });
        Ok(Operand::Copy(Place::local(dst)))
    }

    fn lower_if_expression(
        &mut self,
        condition: &HExpr,
        then_branch: &HBlock,
        else_branch: Option<&HBlock>,
        type_id: TypeId,
        span: Span,
    ) -> Result<Operand, MirLowerError> {
        let condition = self.lower_expr(condition)?;
        let then_block = self.fresh_block();
        let else_block = self.fresh_block();
        let join_block = self.fresh_block();
        let destination = self.fresh_local(type_id, None);
        self.finish_current(
            Terminator::Branch {
                condition,
                true_block: then_block,
                false_block: else_block,
                span,
            },
            span,
        );

        self.start_block(then_block);
        if let Some(expr) = then_branch.expr.as_deref() {
            if expr.type_id() != type_id
                && expr.type_id() != TypeId::ERROR
                && type_id != TypeId::ERROR
            {
                return Err(MirLowerError::new(
                    expr.span(),
                    "if-expression branch type does not match its result type",
                ));
            }
        }
        let then_value = self.lower_block(then_branch, None)?;
        let then_falls_through = self.current_block.is_some();
        if then_falls_through {
            self.assign_branch_value(destination, then_value, type_id, then_branch.span)?;
            self.finish_current(
                Terminator::Goto {
                    target: join_block,
                    span: then_branch.span,
                },
                then_branch.span,
            );
        }

        self.start_block(else_block);
        if let Some(expr) = else_branch.and_then(|block| block.expr.as_deref()) {
            if expr.type_id() != type_id
                && expr.type_id() != TypeId::ERROR
                && type_id != TypeId::ERROR
            {
                return Err(MirLowerError::new(
                    expr.span(),
                    "if-expression branch type does not match its result type",
                ));
            }
        }
        let else_value = if let Some(block) = else_branch {
            self.lower_block(block, None)?
        } else {
            None
        };
        let else_falls_through = self.current_block.is_some();
        if else_falls_through {
            self.assign_branch_value(destination, else_value, type_id, span)?;
            self.finish_current(
                Terminator::Goto {
                    target: join_block,
                    span,
                },
                span,
            );
        }

        if then_falls_through || else_falls_through {
            self.start_block(join_block);
            Ok(Operand::Copy(Place::local(destination)))
        } else {
            self.current_block = None;
            Err(MirLowerError::new(
                span,
                "if expression has no reachable value-producing branch",
            ))
        }
    }

    /// `try { body } [catch pat { handler }] [finally { fin }]` —
    /// finally가 없으면 body 블록들을 새 핸들러로 보호하고 handler
    /// 블록은 `TryHandler::handler_block`으로만 진입한다(일반 엣지
    /// 없음 — `Throw` 터미네이터가 unwind해 도달). catch 바인딩은
    /// 핸들러 진입 시 던져진 값을 담는 지역으로 표현한다.
    /// finally가 있으면 `try { try{body}catch{handler} } finally {F}`로
    /// 디슈거한다: 바깥 핸들러는 "던져진 값 보존 → F 실행 → 재전파"
    /// 트램펄린이고, 정상 완료·return·break·continue 경로는
    /// `finally_stack` 언와인드(emit_finally_chain)가 F를 인라인
    /// 실행한다 — 바이트코드 백엔드와 동일 구조.
    fn lower_try(
        &mut self,
        body: &HBlock,
        catch_pat: Option<&Pattern>,
        handler: Option<&HBlock>,
        finally: Option<&HBlock>,
        type_id: TypeId,
        span: Span,
    ) -> Result<Operand, MirLowerError> {
        let Some(f) = finally else {
            let Some(handler) = handler else {
                // try{} 단독 — 보호할 것이 없으므로 본문만 내린다.
                return Ok(self
                    .lower_block(body, None)?
                    .unwrap_or(Operand::Constant(Constant::Unit)));
            };
            return self.lower_try_catch(body, catch_pat, handler, type_id, span);
        };

        // --- try-finally 경로 ---
        let fin_handler_bb = self.fresh_block();
        let fin_local = self.fresh_local(TypeId::ERROR, None);
        let handler_idx = self.handlers.len() as u32;
        let handler_depth = self.handler_stack.len();
        let join_bb = self.fresh_block();
        let destination = self.fresh_local(type_id, None);
        self.handlers.push(crate::TryHandler {
            handler_block: fin_handler_bb,
            catch_local: Some(fin_local),
            span,
        });
        self.handler_stack.push(handler_idx);
        self.finally_stack.push(FinallyCtx {
            scope_mark: self.bindings.len(),
            handler_depth,
            finally: f.clone(),
        });

        // 보호 영역 — catch가 있으면 내부 try-catch(자체 핸들러를 push),
        // 없으면 본문. 내부 catch의 Throw/재전파는 이 핸들러로 unwind된다.
        let region_value = match handler {
            Some(h) => self.lower_try_catch(body, catch_pat, h, type_id, span)?,
            None => self
                .lower_block(body, None)?
                .unwrap_or(Operand::Constant(Constant::Unit)),
        };
        let region_falls = self.current_block.is_some();
        self.handler_stack.pop();
        self.finally_stack.pop();

        if region_falls {
            // 정상 완료 — 값을 보존하고 finally를 실행한 뒤 join으로.
            self.assign_branch_value(destination, Some(region_value), type_id, span)?;
            let _ = self.lower_block(f, None)?;
            if self.current_block.is_some() {
                self.finish_current(
                    Terminator::Goto {
                        target: join_bb,
                        span,
                    },
                    span,
                );
            }
        }

        // 예외 경로 — finally 실행 후 던져진 값을 재전파한다.
        self.start_block(fin_handler_bb);
        let _ = self.lower_block(f, None)?;
        if self.current_block.is_some() {
            self.finish_current(
                Terminator::Throw {
                    value: Operand::Copy(Place::local(fin_local)),
                    span,
                },
                span,
            );
        }

        if region_falls {
            self.start_block(join_bb);
            Ok(Operand::Copy(Place::local(destination)))
        } else if type_id == TypeId::UNIT || type_id == TypeId::ERROR {
            // 보호 영역의 모든 정상 경로가 발산(return/throw/break) —
            // 예외 트램펄린(fin_handler_bb)은 이미 방출됐다. 값이
            // 도달 불가이므로 Unit을 돌려주고 현재 블록은 None으로
            // 둔다(호출부는 current_block=None을 보고 후속 문을 건너뜀).
            self.current_block = None;
            Ok(Operand::Constant(Constant::Unit))
        } else {
            self.current_block = None;
            Err(MirLowerError::new(
                span,
                "try/finally expression cannot complete normally",
            ))
        }
    }

    /// try/catch 본체 — `lower_try`의 finally 없는 경로.
    fn lower_try_catch(
        &mut self,
        body: &HBlock,
        catch_pat: Option<&Pattern>,
        handler: &HBlock,
        type_id: TypeId,
        span: Span,
    ) -> Result<Operand, MirLowerError> {
        // catch 패턴: Wild/없음은 바인딩 없음, Binding은 직접 바인딩,
        // 복합 패턴은 핸들러 진입에서 lower_pattern으로 테스트하고
        // 불일치 시 Terminator::Throw로 바깥 핸들러에 재전파한다.
        let (catch_local, catch_name, complex_pat) = match catch_pat {
            None | Some(Pattern::Wild(_)) => (None, None, None),
            Some(Pattern::Binding {
                name,
                span: pat_span,
            }) => {
                let local = self.fresh_local(type_id, Some(*name));
                (Some(local), Some((*name, *pat_span)), None)
            }
            Some(pat) => {
                let local = self.fresh_local(TypeId::ERROR, None);
                (Some(local), None, Some(pat.clone()))
            }
        };

        let handler_idx = self.handlers.len() as u32;
        let handler_block = self.fresh_block();
        let join_block = self.fresh_block();
        let destination = self.fresh_local(type_id, None);
        self.handlers.push(crate::TryHandler {
            handler_block,
            catch_local,
            span,
        });
        self.handler_stack.push(handler_idx);

        // body — 값이 떨어지면 join으로.
        let body_value = self.lower_block(body, None)?;
        let body_falls = self.current_block.is_some();
        if body_falls {
            self.assign_branch_value(destination, body_value, type_id, body.span)?;
            self.finish_current(
                Terminator::Goto {
                    target: join_block,
                    span: body.span,
                },
                body.span,
            );
        }
        self.handler_stack.pop();

        // handler — 던져진 값은 catch_local에 도착해 있다고 가정하고,
        // 바인딩 이름을 그 지역에 연결한다. 핸들러 본문 안의 throw는
        // 바깥 핸들러 소속이므로 스택은 이미 pop된 상태여야 한다.
        self.start_block(handler_block);
        self.push_scope();
        if let Some((name, _)) = catch_name {
            if let Some(local) = catch_local {
                self.bind_local(name, local);
            }
        }
        // 복합 catch 패턴 — 핸들러 진입에서 패턴을 테스트한다. 성공하면
        // pass 블록에서 바인딩이 채워진 채 핸들러 본문으로, 실패하면
        // 예외 값을 다시 던져(Throw) 바깥 핸들러로 전파한다 — 인터프리터의
        // match_pattern 실패와 LLVM 백엔드의 exc.fail 재전파와 동일 의미.
        if let Some(pat) = &complex_pat {
            let scrut = Place::local(catch_local.expect("complex catch local"));
            let pass_bb = self.fresh_block();
            let fail_bb = self.fresh_block();
            self.arm_bindings.push(HashMap::new());
            let mut names = Vec::new();
            collect_pattern_bindings(pat, &mut names);
            for name in names {
                if self
                    .arm_bindings
                    .last()
                    .expect("arm bindings")
                    .contains_key(&name)
                {
                    continue;
                }
                let local = self.fresh_local(TypeId::ERROR, Some(name));
                self.bind_local(name, local);
                self.arm_bindings
                    .last_mut()
                    .expect("arm bindings")
                    .insert(name, local);
            }
            self.lower_pattern(&scrut, pat, pass_bb, fail_bb)?;
            self.arm_bindings.pop();
            self.start_block(fail_bb);
            self.finish_current(
                Terminator::Throw {
                    value: Operand::Copy(scrut),
                    span,
                },
                span,
            );
            self.start_block(pass_bb);
        }
        if let Some(expr) = handler.expr.as_deref() {
            if expr.type_id() != type_id
                && expr.type_id() != TypeId::ERROR
                && type_id != TypeId::ERROR
            {
                self.pop_scope();
                return Err(MirLowerError::new(
                    expr.span(),
                    "try/catch branch type does not match its result type",
                ));
            }
        }
        let handler_value = self.lower_block(handler, None)?;
        self.pop_scope();
        let handler_falls = self.current_block.is_some();
        if handler_falls {
            self.assign_branch_value(destination, handler_value, type_id, handler.span)?;
            self.finish_current(
                Terminator::Goto {
                    target: join_block,
                    span: handler.span,
                },
                handler.span,
            );
        }

        if body_falls || handler_falls {
            self.start_block(join_block);
            Ok(Operand::Copy(Place::local(destination)))
        } else if type_id == TypeId::UNIT || type_id == TypeId::ERROR {
            // body/handler 양쪽 모두 발산 — try가 값을 만들 수 없지만
            // 문장 위치(Unit/미타입)에서는 유효한 형태다. join은 도달
            // 불가이므로 생략하고 Unit을 돌려준다.
            self.current_block = None;
            Ok(Operand::Constant(Constant::Unit))
        } else {
            self.current_block = None;
            Err(MirLowerError::new(
                span,
                "try expression can neither complete normally nor via its handler",
            ))
        }
    }

    fn assign_branch_value(
        &mut self,
        destination: LocalId,
        value: Option<Operand>,
        type_id: TypeId,
        span: Span,
    ) -> Result<(), MirLowerError> {
        let operand = match value {
            Some(value) => value,
            // type_id==ERROR는 미타입검사 합성 타입 — Unit으로 완화해
            // 타입 없는 다이브/빈 블록을 거부하지 않는다.
            None if type_id == TypeId::UNIT || type_id == TypeId::ERROR => {
                Operand::Constant(Constant::Unit)
            }
            None => {
                return Err(MirLowerError::new(
                    span,
                    "non-Unit if-expression branch has no trailing value",
                ))
            }
        };
        self.current_block_stmts.push(Statement::Assign {
            dst: Place::local(destination),
            rvalue: Rvalue::Use(operand),
            span,
        });
        Ok(())
    }

    fn lower_aggregate(
        &mut self,
        kind: AggregateKind,
        operands: Vec<Operand>,
        type_id: TypeId,
        span: Span,
    ) -> Result<Operand, MirLowerError> {
        let dst = self.fresh_local(type_id, None);
        self.current_block_stmts.push(Statement::Assign {
            dst: Place::local(dst),
            rvalue: Rvalue::Aggregate { kind, operands },
            span,
        });
        Ok(Operand::Copy(Place::local(dst)))
    }

    fn lower_place(&mut self, expr: &HExpr) -> Result<Place, MirLowerError> {
        match expr {
            HExpr::Var {
                name,
                type_id,
                span,
            } => {
                if let Some(local) = self.find_local(*name) {
                    return Ok(Place::local(local));
                }
                if self.globals.contains_key(name) {
                    // 프로젝션이 붙는 전역 쓰기(`L[0] = 9`, `S.f = 1`) —
                    // 집합체는 힙 객체라 전역 값을 임시 지역에 올려
                    // 프로젝션을 쓰면 원본에도 반영된다. 맨 앞 bare
                    // 전역(`G = v`)은 호출부가 StoreGlobal로 가로채므로
                    // 여기 도달하지 않는다.
                    let tmp = self.fresh_local(*type_id, None);
                    self.current_block_stmts.push(Statement::Assign {
                        dst: Place::local(tmp),
                        rvalue: Rvalue::Use(Operand::Constant(Constant::Symbol(*name))),
                        span: *span,
                    });
                    return Ok(Place::local(tmp));
                }
                Err(MirLowerError::new(
                    *span,
                    format!("unbound HIR local with symbol id {}", name.0),
                ))
            }
            HExpr::Field {
                object,
                field,
                span,
                ..
            } => {
                if contains_call(object) {
                    return Err(MirLowerError::new(
                        *span,
                        "field access on a call result is not supported as an assignment place",
                    ));
                }
                Ok(self.lower_place_base(object)?.field(*field))
            }
            HExpr::Index {
                object,
                index,
                span,
                ..
            } => {
                if contains_call(object) {
                    return Err(MirLowerError::new(
                        *span,
                        "index assignment on a call result is not supported as a place",
                    ));
                }
                let base = self.lower_place_base(object)?;
                let index = self.lower_expr(index)?;
                Ok(base.index(index))
            }
            _ => Err(MirLowerError::new(
                expr.span(),
                format!(
                    "{} is not a supported assignment place",
                    expression_kind(expr)
                ),
            )),
        }
    }

    fn lower_place_base(&mut self, expr: &HExpr) -> Result<Place, MirLowerError> {
        match expr {
            HExpr::Var { .. } => self.lower_place(expr),
            HExpr::Field { object, field, .. } => Ok(self.lower_place_base(object)?.field(*field)),
            HExpr::Index { object, index, .. } => {
                let base = self.lower_place_base(object)?;
                let index = self.lower_expr(index)?;
                Ok(base.index(index))
            }
            _ => Err(MirLowerError::new(
                expr.span(),
                "field/index assignment requires a variable-based place",
            )),
        }
    }

    fn lower_callee(&mut self, func: &HExpr) -> Result<Operand, MirLowerError> {
        match func {
            HExpr::Var { name, .. } => match self.find_local(*name) {
                Some(local) => Ok(Operand::Copy(Place::local(local))),
                // 최상위 함수로 확인되면 함수 인덱스를 직접 기록한다 —
                // 백엔드가 이름 조회 없이 정확한 proto를 연결할 수 있다.
                // 전역/빌트인 이름은 Constant::Function으로 남겨
                // 런타임 이름 해석(LoadGlobal 폴백 incl. builtin)에 맡긴다.
                None => match self.fn_name_to_index.get(name) {
                    Some(&idx) => Ok(Operand::Constant(Constant::FuncRef(idx))),
                    None => Ok(Operand::Constant(Constant::Function(*name))),
                },
            },
            _ => self.lower_expr(func),
        }
    }

    /// `a && b` / `a || b` — short-circuit via CFG: the rhs only evaluates
    /// on the path where it can matter, and the result lands in a fresh
    /// bool local joined from both sides.
    fn lower_short_circuit(
        &mut self,
        op: HBinOp,
        lhs: &HExpr,
        rhs: &HExpr,
        type_id: TypeId,
        span: Span,
    ) -> Result<Operand, MirLowerError> {
        let lhs_op = self.lower_expr(lhs)?;
        if self.current_block.is_none() {
            // lhs diverged (e.g. throw) — the whole expression is unreachable.
            return Ok(Operand::Constant(Constant::Unit));
        }
        let eval_bb = self.fresh_block();
        let const_bb = self.fresh_block();
        let join_bb = self.fresh_block();
        let dst = self.fresh_local(type_id, None);
        // && : lhs true → eval rhs; lhs false → const false.
        // || : lhs true → const true;  lhs false → eval rhs.
        let (eval_is_true, const_value) = match op {
            HBinOp::And => (true, false),
            HBinOp::Or => (false, true),
            _ => unreachable!("only And/Or reach here"),
        };
        self.finish_current(
            Terminator::Branch {
                condition: lhs_op,
                true_block: if eval_is_true { eval_bb } else { const_bb },
                false_block: if eval_is_true { const_bb } else { eval_bb },
                span,
            },
            span,
        );

        self.start_block(eval_bb);
        let rhs_op = self.lower_expr(rhs)?;
        if self.current_block.is_some() {
            self.current_block_stmts.push(Statement::Assign {
                dst: Place::local(dst),
                rvalue: Rvalue::Use(rhs_op),
                span,
            });
            self.finish_current(
                Terminator::Goto {
                    target: join_bb,
                    span,
                },
                span,
            );
        }

        self.start_block(const_bb);
        self.current_block_stmts.push(Statement::Assign {
            dst: Place::local(dst),
            rvalue: Rvalue::Use(Operand::Constant(Constant::bool_(const_value))),
            span,
        });
        self.finish_current(
            Terminator::Goto {
                target: join_bb,
                span,
            },
            span,
        );

        self.start_block(join_bb);
        Ok(Operand::Copy(Place::local(dst)))
    }

    /// `x = v` / `x += v` / ... as an expression — evaluates to the assigned
    /// value (Unit for compound ops, matching the tree interpreter).
    fn lower_assign_expr(&mut self, expr: &HExpr) -> Result<Operand, MirLowerError> {
        let HExpr::Binary {
            op, lhs, rhs, span, ..
        } = expr
        else {
            return Err(MirLowerError::new(
                expr.span(),
                "not an assignment expression",
            ));
        };
        self.lower_assign_expr_parts(*op, lhs, rhs, *span)
    }

    fn lower_assign_expr_parts(
        &mut self,
        op: HBinOp,
        lhs: &HExpr,
        rhs: &HExpr,
        span: Span,
    ) -> Result<Operand, MirLowerError> {
        // 복합 대입 + 프로젝션된 전역 대상(`L[i] += v`) — writeback
        // 경로. `global_store_place`가 인덱스 식을 미리 lowering하면
        // 재귀 lowering에서 중복 평가되므로 뼈대 검사만 하는
        // `global_root`로 먼저 판별한다.
        if !matches!(op, HBinOp::Assign) && !matches!(lhs, HExpr::Var { .. }) {
            if let Some(name) = self.global_root(lhs) {
                return self.lower_global_compound_writeback(op, name, lhs, rhs, span);
            }
        }
        // 전역 대입(`G = v`, `L[i] = v`, `G += v`, ...)은 Place가 없으므로
        // StoreGlobal로 내린다 — 지역 섀도잉은 find_local이 먼저 잡으므로
        // 여기 오지 않는다.
        if let Some((name, projections)) = self.global_store_place(lhs)? {
            return self.lower_global_assign_expr(op, name, projections, rhs, span);
        }
        let place = self.lower_place(lhs).map_err(|mut e| {
            e.span = lhs.span();
            e
        })?;
        match op {
            HBinOp::Assign => {
                let rvalue = self.lower_statement_value(rhs)?;
                if self.current_block.is_some() {
                    self.current_block_stmts.push(Statement::Assign {
                        dst: place.clone(),
                        rvalue,
                        span,
                    });
                }
                Ok(Operand::Copy(place))
            }
            HBinOp::AddAssign
            | HBinOp::SubAssign
            | HBinOp::MulAssign
            | HBinOp::DivAssign
            | HBinOp::RemAssign => {
                let bin = match op {
                    HBinOp::AddAssign => BinOp::Add,
                    HBinOp::SubAssign => BinOp::Sub,
                    HBinOp::MulAssign => BinOp::Mul,
                    HBinOp::DivAssign => BinOp::Div,
                    HBinOp::RemAssign => BinOp::Rem,
                    _ => unreachable!(),
                };
                let rhs_op = self.lower_expr(rhs)?;
                let current = Operand::Copy(place.clone());
                let dst = self.fresh_local(rhs.type_id(), None);
                self.current_block_stmts.push(Statement::Assign {
                    dst: Place::local(dst),
                    rvalue: Rvalue::BinaryOp {
                        op: bin,
                        lhs: current,
                        rhs: rhs_op,
                    },
                    span,
                });
                self.current_block_stmts.push(Statement::Assign {
                    dst: place.clone(),
                    rvalue: Rvalue::Use(Operand::Copy(Place::local(dst))),
                    span,
                });
                Ok(Operand::Constant(Constant::Unit))
            }
            _ => Err(MirLowerError::new(
                span,
                format!("unsupported assignment operator {op:?}"),
            )),
        }
    }

    /// `expr`이 전역 변수(프로젝션 포함) 대상이면 `(name, projections)`을
    /// 반환한다. 체인 끝이 지역에 묶이지 않은 전역 Var일 때만 Some —
    /// 지역이 같은 이름을 섀도잉하면 `find_local`이 먼저 잡아 None이다.
    /// Index 프로젝션의 인덱스 식은 여기서 한 번만 lowering한다 —
    /// `lower_place`와 같은 평가 순서(장소 먼저, 값 나중)를 유지한다.
    fn global_store_place(
        &mut self,
        expr: &HExpr,
    ) -> Result<Option<(SymbolId, Vec<Projection>)>, MirLowerError> {
        match expr {
            HExpr::Var { name, .. } => {
                if self.find_local(*name).is_none() && self.globals.contains_key(name) {
                    Ok(Some((*name, Vec::new())))
                } else {
                    Ok(None)
                }
            }
            HExpr::Field { object, field, .. } => {
                let Some((name, mut projections)) = self.global_store_place(object)? else {
                    return Ok(None);
                };
                projections.push(Projection::Field(*field));
                Ok(Some((name, projections)))
            }
            HExpr::Index { object, index, .. } => {
                let Some((name, mut projections)) = self.global_store_place(object)? else {
                    return Ok(None);
                };
                let idx = self.lower_expr(index)?;
                projections.push(Projection::Index(idx));
                Ok(Some((name, projections)))
            }
            _ => Ok(None),
        }
    }

    /// 대입 대상 expr의 루트가 전역 변수면 그 심볼 — 프로젝션과 인덱스
    /// 식은 lowering하지 않고 뼈대만 검사한다(복합 대입 writeback 경로용).
    fn global_root(&self, expr: &HExpr) -> Option<SymbolId> {
        match expr {
            HExpr::Var { name, .. } => (self.find_local(*name).is_none()
                && self.globals.contains_key(name))
            .then_some(*name),
            HExpr::Field { object, .. } | HExpr::Index { object, .. } => self.global_root(object),
            _ => None,
        }
    }

    /// 프로젝션된 전역 복합 대입(`L[i] += v`) — 전역을 지역에 복제해
    /// (`StoreLocal`의 깊은 복사 = Co 값 의미론) 일반 지역 대입으로 내린
    /// 뒤 `DefineGlobal`로 되써넣는다. 인덱스 식은 재귀 lowering 안에서
    /// 정확히 한 번 평가된다.
    fn lower_global_compound_writeback(
        &mut self,
        op: HBinOp,
        name: SymbolId,
        lhs: &HExpr,
        rhs: &HExpr,
        span: Span,
    ) -> Result<Operand, MirLowerError> {
        let ty = self.globals.get(&name).copied().unwrap_or(TypeId::ERROR);
        let tmp = self.fresh_local(ty, None);
        self.current_block_stmts.push(Statement::Assign {
            dst: Place::local(tmp),
            rvalue: Rvalue::Use(Operand::Constant(Constant::Symbol(name))),
            span,
        });
        // 이름을 임시 지역에 섀도잉해 재귀 lowering이 `L[i]`를
        // `tmp[i]` 지역 place로 해석하게 한다.
        self.push_scope();
        self.bind_local(name, tmp);
        let result = self.lower_assign_expr_parts(op, lhs, rhs, span);
        self.pop_scope();
        let result = result?;
        self.current_block_stmts.push(Statement::StoreGlobal {
            name,
            projections: Vec::new(),
            rvalue: Rvalue::Use(Operand::Copy(Place::local(tmp))),
            span,
        });
        Ok(result)
    }

    /// 전역 대상의 대입 표현식(`G = v`, `L[i] = v`, `G += v`, ...) —
    /// `StoreGlobal`로 내리고, 표현식 값은 대입된 값(단순 대입) 또는
    /// Unit(복합 대입)로 지역 대입 경로와 같은 규약을 따른다.
    /// 복합 대입의 `projections`는 항상 비어 있다 — 프로젝션된 복합
    /// 대입은 `lower_assign_expr_parts`가 writeback 경로로 먼저 보낸다.
    fn lower_global_assign_expr(
        &mut self,
        op: HBinOp,
        name: SymbolId,
        projections: Vec<Projection>,
        rhs: &HExpr,
        span: Span,
    ) -> Result<Operand, MirLowerError> {
        match op {
            HBinOp::Assign => {
                let rvalue = self.lower_statement_value(rhs)?;
                // 대입 표현식의 값은 대입된 값 — rvalue가 단순 operand가
                // 아니면 임시 지역에 한 번만 평가해 재사용한다.
                let result = match &rvalue {
                    Rvalue::Use(op) => op.clone(),
                    _ => {
                        let tmp = self.fresh_local(rhs.type_id(), None);
                        self.current_block_stmts.push(Statement::Assign {
                            dst: Place::local(tmp),
                            rvalue: rvalue.clone(),
                            span,
                        });
                        Operand::Copy(Place::local(tmp))
                    }
                };
                self.current_block_stmts.push(Statement::StoreGlobal {
                    name,
                    projections,
                    rvalue,
                    span,
                });
                Ok(result)
            }
            HBinOp::AddAssign
            | HBinOp::SubAssign
            | HBinOp::MulAssign
            | HBinOp::DivAssign
            | HBinOp::RemAssign => {
                debug_assert!(projections.is_empty());
                let bin = match op {
                    HBinOp::AddAssign => BinOp::Add,
                    HBinOp::SubAssign => BinOp::Sub,
                    HBinOp::MulAssign => BinOp::Mul,
                    HBinOp::DivAssign => BinOp::Div,
                    HBinOp::RemAssign => BinOp::Rem,
                    _ => unreachable!(),
                };
                let rhs_op = self.lower_expr(rhs)?;
                self.current_block_stmts.push(Statement::StoreGlobal {
                    name,
                    projections,
                    rvalue: Rvalue::BinaryOp {
                        op: bin,
                        // 좌변은 대입 시점의 전역 값 — Constant::Symbol이
                        // LoadGlobal로 방출돼 지역 경로와 같은 live-read다.
                        lhs: Operand::Constant(Constant::Symbol(name)),
                        rhs: rhs_op,
                    },
                    span,
                });
                Ok(Operand::Constant(Constant::Unit))
            }
            _ => Err(MirLowerError::new(
                span,
                format!("unsupported assignment operator {op:?}"),
            )),
        }
    }

    /// `match scrutinee { arms }` — compiles each arm's pattern into test
    /// blocks; bindings are pre-allocated per arm so or-pattern
    /// alternatives share the same locals. Non-exhaustive matches end in
    /// `Unreachable` (the typechecker is responsible for exhaustiveness).
    ///
    /// Returns the result operand for match *expressions* (`want_value`),
    /// `None` for match statements.
    fn lower_match(
        &mut self,
        scrutinee: &HExpr,
        arms: &[MatchArm],
        want_value: bool,
        type_id: TypeId,
        span: Span,
    ) -> Result<Option<Operand>, MirLowerError> {
        let scrut_op = self.lower_expr(scrutinee)?;
        let scrut_ty = scrutinee.type_id();
        let scrut_place = match scrut_op {
            Operand::Copy(place) => place,
            other => {
                let tmp = self.fresh_local(scrut_ty, None);
                self.current_block_stmts.push(Statement::Assign {
                    dst: Place::local(tmp),
                    rvalue: Rvalue::Use(other),
                    span,
                });
                Place::local(tmp)
            }
        };
        if self.current_block.is_none() {
            // Scrutinee diverged — the match is unreachable.
            return Ok(if want_value {
                Some(Operand::Constant(Constant::Unit))
            } else {
                None
            });
        }

        let join_bb = self.fresh_block();
        let default_bb = self.fresh_block();
        let dest = if want_value {
            Some(self.fresh_local(type_id, None))
        } else {
            None
        };
        let mut pending_entry: Option<BlockId> = None;

        for (i, arm) in arms.iter().enumerate() {
            let fail_bb = if i + 1 == arms.len() {
                default_bb
            } else {
                self.fresh_block()
            };
            let body_bb = self.fresh_block();
            // With a guard, pattern success enters the guard block which
            // branches to the body or to the next arm.
            let pass_bb = if arm.guard.is_some() {
                self.fresh_block()
            } else {
                body_bb
            };

            if let Some(entry) = pending_entry {
                self.start_block(entry);
            }

            self.push_scope();
            self.arm_bindings.push(HashMap::new());
            let mut names = Vec::new();
            collect_pattern_bindings(&arm.pattern, &mut names);
            for name in names {
                if self
                    .arm_bindings
                    .last()
                    .expect("arm bindings")
                    .contains_key(&name)
                {
                    continue;
                }
                let local = self.fresh_local(TypeId::ERROR, Some(name));
                self.bind_local(name, local);
                self.arm_bindings
                    .last_mut()
                    .expect("arm bindings")
                    .insert(name, local);
            }

            if want_value {
                let bt = arm.body.type_id();
                if bt != type_id && bt != TypeId::ERROR && type_id != TypeId::ERROR {
                    return Err(MirLowerError::new(
                        arm.body.span(),
                        "match arm type does not match the match result type",
                    ));
                }
            }

            self.lower_pattern(&scrut_place, &arm.pattern, pass_bb, fail_bb)?;

            if let Some(guard) = &arm.guard {
                self.start_block(pass_bb);
                let cond = self.lower_expr(guard)?;
                self.finish_current(
                    Terminator::Branch {
                        condition: cond,
                        true_block: body_bb,
                        false_block: fail_bb,
                        span: arm.span,
                    },
                    arm.span,
                );
            }

            self.start_block(body_bb);
            let value = self.lower_expr(&arm.body)?;
            if let Some(d) = dest {
                self.current_block_stmts.push(Statement::Assign {
                    dst: Place::local(d),
                    rvalue: Rvalue::Use(value),
                    span: arm.span,
                });
            }
            if self.current_block.is_some() {
                self.finish_current(
                    Terminator::Goto {
                        target: join_bb,
                        span: arm.span,
                    },
                    arm.span,
                );
            }

            self.arm_bindings.pop();
            self.pop_scope();
            pending_entry = Some(fail_bb);
        }

        self.start_block(default_bb);
        self.finish_current(Terminator::Unreachable(span), span);
        self.start_block(join_bb);
        Ok(dest.map(|d| Operand::Copy(Place::local(d))))
    }

    /// Emit the test chain for `pat` against `place`: on match, control
    /// reaches `pass`; on mismatch it reaches `fail`. Always terminates the
    /// current block.
    fn lower_pattern(
        &mut self,
        place: &Place,
        pat: &Pattern,
        pass: BlockId,
        fail: BlockId,
    ) -> Result<(), MirLowerError> {
        match pat {
            Pattern::Wild(_) | Pattern::Rest(_) => {
                self.finish_current(
                    Terminator::Goto {
                        target: pass,
                        span: pat.span(),
                    },
                    pat.span(),
                );
            }
            Pattern::Binding { name, .. } => {
                let local = self
                    .arm_bindings
                    .last()
                    .and_then(|m| m.get(name).copied())
                    .ok_or_else(|| {
                        MirLowerError::new(pat.span(), "pattern binding was not pre-registered")
                    })?;
                self.current_block_stmts.push(Statement::Assign {
                    dst: Place::local(local),
                    rvalue: Rvalue::Use(Operand::Copy(place.clone())),
                    span: pat.span(),
                });
                self.finish_current(
                    Terminator::Goto {
                        target: pass,
                        span: pat.span(),
                    },
                    pat.span(),
                );
            }
            Pattern::Lit(lit, lit_span) => {
                let tmp = self.fresh_local(TypeId::BOOL, None);
                self.current_block_stmts.push(Statement::Assign {
                    dst: Place::local(tmp),
                    rvalue: Rvalue::BinaryOp {
                        op: BinOp::Eq,
                        lhs: Operand::Copy(place.clone()),
                        rhs: Operand::Constant(literal_constant(lit)),
                    },
                    span: *lit_span,
                });
                self.finish_current(
                    Terminator::Branch {
                        condition: Operand::Copy(Place::local(tmp)),
                        true_block: pass,
                        false_block: fail,
                        span: *lit_span,
                    },
                    *lit_span,
                );
            }
            Pattern::Or(alts, span) => {
                for (i, alt) in alts.iter().enumerate() {
                    let alt_fail = if i + 1 == alts.len() {
                        fail
                    } else {
                        self.fresh_block()
                    };
                    self.lower_pattern(place, alt, pass, alt_fail)?;
                    if i + 1 < alts.len() {
                        self.start_block(alt_fail);
                    }
                }
                let _ = span;
            }
            Pattern::Tuple(subs, _) => {
                let items: Vec<(Place, &Pattern)> = subs
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        (
                            place
                                .clone()
                                .index(Operand::Constant(Constant::int(i as i64, TypeId::INT64))),
                            p,
                        )
                    })
                    .collect();
                self.lower_pattern_seq(items, pass, fail)?;
            }
            Pattern::Constructor { name, fields, span } => {
                self.lower_constructor_pattern(place, *name, fields, pass, fail, *span)?;
            }
            Pattern::Range {
                lo,
                hi,
                inclusive,
                span,
            } => {
                // Bounds are evaluated eagerly before the comparisons; they
                // are expected to be side-effect-free literals/variables.
                let lo_op = self.lower_expr(lo)?;
                let hi_op = self.lower_expr(hi)?;
                if self.current_block.is_none() {
                    return Ok(());
                }
                let ge = self.fresh_local(TypeId::BOOL, None);
                self.current_block_stmts.push(Statement::Assign {
                    dst: Place::local(ge),
                    rvalue: Rvalue::BinaryOp {
                        op: BinOp::Ge,
                        lhs: Operand::Copy(place.clone()),
                        rhs: lo_op,
                    },
                    span: *span,
                });
                let mid = self.fresh_block();
                self.finish_current(
                    Terminator::Branch {
                        condition: Operand::Copy(Place::local(ge)),
                        true_block: mid,
                        false_block: fail,
                        span: *span,
                    },
                    *span,
                );
                self.start_block(mid);
                let cmp = if *inclusive { BinOp::Le } else { BinOp::Lt };
                let le = self.fresh_local(TypeId::BOOL, None);
                self.current_block_stmts.push(Statement::Assign {
                    dst: Place::local(le),
                    rvalue: Rvalue::BinaryOp {
                        op: cmp,
                        lhs: Operand::Copy(place.clone()),
                        rhs: hi_op,
                    },
                    span: *span,
                });
                self.finish_current(
                    Terminator::Branch {
                        condition: Operand::Copy(Place::local(le)),
                        true_block: pass,
                        false_block: fail,
                        span: *span,
                    },
                    *span,
                );
            }
        }
        Ok(())
    }

    /// Sequential sub-pattern tests: each element is tested in order; any
    /// failure jumps to `fail`, the last success reaches `pass`.
    fn lower_pattern_seq(
        &mut self,
        items: Vec<(Place, &Pattern)>,
        pass: BlockId,
        fail: BlockId,
    ) -> Result<(), MirLowerError> {
        if items.is_empty() {
            self.finish_current(
                Terminator::Goto {
                    target: pass,
                    span: Span::zero(),
                },
                Span::zero(),
            );
            return Ok(());
        }
        let n = items.len();
        for (i, (sub_place, sub_pat)) in items.into_iter().enumerate() {
            let sub_pass = if i + 1 == n { pass } else { self.fresh_block() };
            self.lower_pattern(&sub_place, sub_pat, sub_pass, fail)?;
            if i + 1 < n {
                self.start_block(sub_pass);
            }
        }
        Ok(())
    }

    /// `Variant(p0, p1, ...)` — tests the enum discriminant, then binds/tests
    /// each positional field through a `Downcast` + `Field` projection.
    fn lower_constructor_pattern(
        &mut self,
        place: &Place,
        name: SymbolId,
        fields: &[Pattern],
        pass: BlockId,
        fail: BlockId,
        span: Span,
    ) -> Result<(), MirLowerError> {
        let Some((enum_idx, variant_index)) =
            self.enum_defs.iter().enumerate().find_map(|(ei, e)| {
                e.variants
                    .iter()
                    .position(|v| v.name == name)
                    .map(|vi| (ei, vi))
            })
        else {
            return Err(MirLowerError::new(
                span,
                "constructor pattern does not name a known enum variant",
            ));
        };
        // Clone the field names up front so `self` stays mutable below.
        let field_names: Vec<SymbolId> = self.enum_defs[enum_idx].variants[variant_index]
            .fields
            .iter()
            .map(|(n, _)| *n)
            .collect();

        // 변형 검사는 IsVariant rvalue 하나로 내린다 — Discriminant+
        // 정수 비교 조합은 백엔드가 변형 "이름"을 복구할 수 없어
        // CheckVariant 상당 opcode로 직접 내릴 수 없었다.
        let check_tmp = self.fresh_local(TypeId::BOOL, None);
        self.current_block_stmts.push(Statement::Assign {
            dst: Place::local(check_tmp),
            rvalue: Rvalue::IsVariant {
                place: place.clone(),
                variant: name,
                arity: fields.len() as u8,
            },
            span,
        });
        let fields_bb = self.fresh_block();
        self.finish_current(
            Terminator::Branch {
                condition: Operand::Copy(Place::local(check_tmp)),
                true_block: fields_bb,
                false_block: fail,
                span,
            },
            span,
        );

        self.start_block(fields_bb);
        let mut items = Vec::with_capacity(fields.len());
        for (i, field_pat) in fields.iter().enumerate() {
            let Some(field_name) = field_names.get(i) else {
                return Err(MirLowerError::new(
                    field_pat.span(),
                    "constructor pattern has more fields than the variant declares",
                ));
            };
            let sub_place = place.clone().downcast(name).field(*field_name);
            items.push((sub_place, field_pat));
        }
        self.lower_pattern_seq(items, pass, fail)
    }

    /// `receiver.method(args)` — only lowered when HIR trait resolution
    /// attached a `MethodTarget`; the receiver becomes the first argument
    /// (self-by-value convention, matching how impl methods are declared).
    fn lower_method_call(
        &mut self,
        receiver: &HExpr,
        method: SymbolId,
        args: &[HExpr],
        resolved_impl: Option<co_hir::desugar::MethodTarget>,
        type_id: TypeId,
        span: Span,
    ) -> Result<Operand, MirLowerError> {
        // impl 미해석 호출 = 빌트인 메서드(len/push/map/unwrap 등) —
        // `Constant::Method`로 표시해 백엔드가 MethodCall opcode로
        // 내리고, 일반 함수 Call(인자=수신자+args의 가짜 호출)과
        // 구분한다. 수신자+인자의 operand 흐름은 impl 호출과 동일하게
        // 보존돼 borrow 분석이 실제 사용 패턴을 본다.
        let Some(target) = resolved_impl else {
            let callee = Operand::Constant(Constant::Method(method));
            let mut lowered_args = Vec::with_capacity(args.len() + 1);
            lowered_args.push(self.lower_expr(receiver)?);
            for arg in args {
                lowered_args.push(self.lower_expr(arg)?);
            }
            let destination = self.fresh_local(type_id, None);
            let target_bb = self.fresh_block();
            self.finish_current(
                Terminator::Call {
                    func: callee,
                    args: lowered_args,
                    destination: Place::local(destination),
                    target: target_bb,
                    span,
                },
                span,
            );
            self.start_block(target_bb);
            return Ok(Operand::Copy(Place::local(destination)));
        };
        let impl_def = self.impls.get(target.impl_index).ok_or_else(|| {
            MirLowerError::new(
                span,
                "resolved method target references a missing impl block",
            )
        })?;
        let func = impl_def.methods.get(target.method_index).ok_or_else(|| {
            MirLowerError::new(span, "resolved method target references a missing method")
        })?;

        // impl 메서드 직접 연결 — `Type::method` 이름 중복을 피해
        // MirProgram::functions 인덱스를 FuncRef로 기록한다.
        let callee = match self.impl_method_index(target.impl_index, target.method_index) {
            Some(idx) => Operand::Constant(Constant::FuncRef(idx)),
            None => Operand::Constant(Constant::Function(func.name)),
        };
        let mut lowered_args = Vec::with_capacity(args.len() + 1);
        lowered_args.push(self.lower_expr(receiver)?);
        for arg in args {
            lowered_args.push(self.lower_expr(arg)?);
        }
        let destination = self.fresh_local(type_id, None);
        let target_bb = self.fresh_block();
        self.finish_current(
            Terminator::Call {
                func: callee,
                args: lowered_args,
                destination: Place::local(destination),
                target: target_bb,
                span,
            },
            span,
        );
        self.start_block(target_bb);
        let _ = method;
        Ok(Operand::Copy(Place::local(destination)))
    }

    fn find_local(&self, name: SymbolId) -> Option<LocalId> {
        self.bindings
            .iter()
            .rev()
            .find_map(|scope| scope.get(&name).copied())
    }

    /// Read a variable: local binding first, then a global (emitted as a
    /// symbolic `Constant::Symbol` operand — the backend turns it into a
    /// named-global load). Writes are handled separately: bare targets
    /// become `Statement::StoreGlobal`, projected targets materialize
    /// the global into a temp local in `lower_place`.
    fn var_operand(&self, name: SymbolId, span: Span) -> Result<Operand, MirLowerError> {
        if let Some(local) = self.find_local(name) {
            return Ok(Operand::Copy(Place::local(local)));
        }
        if self.globals.contains_key(&name) {
            return Ok(Operand::Constant(Constant::Symbol(name)));
        }
        Err(MirLowerError::new(
            span,
            format!("unbound HIR local with symbol id {}", name.0),
        ))
    }
}

/// `x = v`, `x += v`, ... — HIR represents compound assignment as a
/// `Binary` expression with an assignment operator.
fn is_assign_expr(expr: &HExpr) -> bool {
    matches!(expr, HExpr::Binary { op, .. } if op.is_assignment())
}

/// Collect every `Pattern::Binding` name in a pattern (dedup happens in
/// the caller). Or-pattern alternatives share names by definition.
fn collect_pattern_bindings(pat: &Pattern, out: &mut Vec<SymbolId>) {
    match pat {
        Pattern::Binding { name, .. } => out.push(*name),
        Pattern::Tuple(subs, _) | Pattern::Or(subs, _) => {
            for p in subs {
                collect_pattern_bindings(p, out);
            }
        }
        Pattern::Constructor { fields, .. } => {
            for p in fields {
                collect_pattern_bindings(p, out);
            }
        }
        Pattern::Wild(_) | Pattern::Lit(_, _) | Pattern::Rest(_) | Pattern::Range { .. } => {}
    }
}

fn literal_constant(lit: &Literal) -> Constant {
    match lit {
        Literal::Int(i) => Constant::int(*i, TypeId::INT64),
        Literal::Float(f) => Constant::float(*f, TypeId::FLOAT64),
        Literal::Str(s) => Constant::str(s.clone()),
        Literal::Char(c) => Constant::Char(*c),
        Literal::Bool(b) => Constant::bool_(*b),
        Literal::Unit => Constant::Unit,
    }
}

fn contains_call(expr: &HExpr) -> bool {
    match expr {
        HExpr::Call { .. } | HExpr::Method { .. } => true,
        HExpr::Binary { lhs, rhs, .. } => contains_call(lhs) || contains_call(rhs),
        HExpr::Unary { operand, .. } => contains_call(operand),
        HExpr::Tuple { elements, .. } | HExpr::Array { elements, .. } => {
            elements.iter().any(contains_call)
        }
        HExpr::Map { entries, .. } => entries
            .iter()
            .any(|(key, value)| contains_call(key) || contains_call(value)),
        HExpr::StructLiteral { fields, .. } => fields.iter().any(|(_, value)| contains_call(value)),
        HExpr::EnumConstruct { args, .. } => args.iter().any(contains_call),
        HExpr::Field { object, .. } => contains_call(object),
        HExpr::Index { object, index, .. } => contains_call(object) || contains_call(index),
        HExpr::Block { block, .. } => block_contains_call(block),
        HExpr::Match {
            scrutinee, arms, ..
        } => {
            contains_call(scrutinee)
                || arms
                    .iter()
                    .any(|a| contains_call(&a.body) || a.guard.as_ref().is_some_and(contains_call))
        }
        HExpr::Lambda { body, .. } => block_contains_call(body),
        HExpr::Try {
            body,
            handler,
            finally,
            ..
        } => {
            block_contains_call(body)
                || handler.as_ref().is_some_and(block_contains_call)
                || finally.as_ref().is_some_and(block_contains_call)
        }
        HExpr::Throw { value, .. } => contains_call(value),
        HExpr::Range { start, end, .. } => {
            start.as_deref().is_some_and(contains_call) || end.as_deref().is_some_and(contains_call)
        }
        HExpr::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            contains_call(condition)
                || block_contains_call(then_branch)
                || else_branch.as_ref().is_some_and(block_contains_call)
        }
        _ => false,
    }
}

fn block_contains_call(block: &HBlock) -> bool {
    block.statements.iter().any(statement_contains_call)
        || block.expr.as_deref().is_some_and(contains_call)
}

fn statement_contains_call(stmt: &HStmt) -> bool {
    match stmt {
        HStmt::Let { value, .. } => contains_call(value),
        HStmt::Assign { target, value, .. } => contains_call(target) || contains_call(value),
        HStmt::Expr { expr, .. } => contains_call(expr),
        HStmt::Return { value, .. } => value.as_ref().is_some_and(contains_call),
        HStmt::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            contains_call(condition)
                || block_contains_call(then_branch)
                || else_branch.as_ref().is_some_and(block_contains_call)
        }
        HStmt::While {
            condition, body, ..
        } => contains_call(condition) || block_contains_call(body),
        HStmt::For { iterator, body, .. } => contains_call(iterator) || block_contains_call(body),
        HStmt::Loop { body, .. } | HStmt::Block { block: body, .. } => block_contains_call(body),
        HStmt::Match {
            scrutinee, arms, ..
        } => {
            contains_call(scrutinee)
                || arms
                    .iter()
                    .any(|a| contains_call(&a.body) || a.guard.as_ref().is_some_and(contains_call))
        }
        HStmt::Break { .. } | HStmt::Continue { .. } => false,
    }
}

fn expression_kind(expr: &HExpr) -> &'static str {
    match expr {
        HExpr::Literal { .. } => "literal",
        HExpr::Var { .. } => "variable",
        HExpr::Binary { .. } => "binary expression",
        HExpr::Unary { .. } => "unary expression",
        HExpr::Call { .. } => "call",
        HExpr::Method { .. } => "method call",
        HExpr::Field { .. } => "field access",
        HExpr::Index { .. } => "index access",
        HExpr::Tuple { .. } => "tuple",
        HExpr::Array { .. } => "array",
        HExpr::Map { .. } => "map",
        HExpr::If { .. } => "if expression",
        HExpr::Match { .. } => "match expression",
        HExpr::Block { .. } => "block expression",
        HExpr::Lambda { .. } => "lambda",
        HExpr::Range { .. } => "range",
        HExpr::Try { .. } => "try expression",
        HExpr::Throw { .. } => "throw expression",
        HExpr::StructLiteral { .. } => "struct literal",
        HExpr::EnumConstruct { .. } => "enum constructor",
        HExpr::Error(_) => "error expression",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use co_hir::{FunctionId, Literal, Param};

    fn span() -> Span {
        Span::zero()
    }

    fn function_with_return(
        name: SymbolId,
        value: Option<HExpr>,
        return_type: TypeId,
    ) -> HFunction {
        HFunction::new(
            FunctionId::new(0),
            name,
            Vec::new(),
            return_type,
            HBlock::with_statements(
                span(),
                vec![HStmt::Return {
                    value,
                    span: span(),
                }],
            ),
            span(),
        )
    }

    #[test]
    fn return_value_is_preserved() {
        let mut symbols = SymbolTable::new();
        let name = symbols.intern("main");
        let mut builder = MirBuilder::new(&symbols);
        let value = HExpr::Literal {
            value: Literal::Int(42),
            type_id: TypeId::INT64,
            span: span(),
        };
        let function = function_with_return(name, Some(value), TypeId::INT64);

        let mir = builder.lower_function(&function).expect("lower function");
        assert_eq!(mir.block(mir.entry).expect("entry block").id, mir.entry);
        assert!(mir.blocks.iter().any(|block| matches!(
            &block.terminator,
            Terminator::Return {
                value: Some(Operand::Constant(Constant::Int { value: 42, .. })),
                ..
            }
        )));
    }

    #[test]
    fn scalar_bindings_assignment_and_binary_return_are_preserved() {
        let mut symbols = SymbolTable::new();
        let x = symbols.intern("x");
        let name = symbols.intern("main");
        let value = |n| HExpr::Literal {
            value: Literal::Int(n),
            type_id: TypeId::INT64,
            span: span(),
        };
        let var = |name| HExpr::Var {
            name,
            type_id: TypeId::INT64,
            span: span(),
        };
        let function = HFunction::new(
            FunctionId::new(1),
            name,
            Vec::new(),
            TypeId::INT64,
            HBlock::with_statements(
                span(),
                vec![
                    HStmt::Let {
                        name: x,
                        type_id: Some(TypeId::INT64),
                        value: value(1),
                        span: span(),
                    },
                    HStmt::Assign {
                        target: var(x),
                        value: HExpr::Binary {
                            op: HBinOp::Add,
                            lhs: Box::new(var(x)),
                            rhs: Box::new(value(2)),
                            type_id: TypeId::INT64,
                            span: span(),
                        },
                        span: span(),
                    },
                    HStmt::Return {
                        value: Some(var(x)),
                        span: span(),
                    },
                ],
            ),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder
            .lower_function(&function)
            .expect("lower scalar function");
        let entry = mir.block(mir.entry).expect("entry block");
        assert!(matches!(
            &entry.statements[0],
            Statement::Assign { dst, rvalue: Rvalue::Use(Operand::Constant(Constant::Int { value: 1, .. })), .. }
                if dst.local == LocalId(0)
        ));
        assert!(matches!(
            &entry.statements[1],
            Statement::Assign { dst, rvalue: Rvalue::BinaryOp { op: BinOp::Add, lhs: Operand::Copy(lhs), rhs: Operand::Constant(Constant::Int { value: 2, .. }) }, .. }
                if dst.local == LocalId(0) && lhs.local == LocalId(0)
        ));
        assert!(matches!(
            &entry.terminator,
            Terminator::Return { value: Some(Operand::Copy(place)), .. } if place.local == LocalId(0)
        ));
    }

    #[test]
    fn call_result_has_destination_and_continuation() {
        let mut symbols = SymbolTable::new();
        let callee = symbols.intern("callee");
        let main = symbols.intern("main");
        let call = HExpr::Call {
            func: Box::new(HExpr::Var {
                name: callee,
                type_id: TypeId::INT64,
                span: span(),
            }),
            args: vec![HExpr::Literal {
                value: Literal::Int(7),
                type_id: TypeId::INT64,
                span: span(),
            }],
            type_id: TypeId::INT64,
            span: span(),
        };
        let function = HFunction::new(
            FunctionId::new(2),
            main,
            vec![Param::new(callee, TypeId::ERROR, span())],
            TypeId::INT64,
            HBlock::with_statements(
                span(),
                vec![HStmt::Return {
                    value: Some(call),
                    span: span(),
                }],
            ),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);
        let mir = builder.lower_function(&function).expect("lower call");

        let (destination, target) = mir
            .blocks
            .iter()
            .find_map(|block| match &block.terminator {
                Terminator::Call {
                    func: Operand::Copy(func),
                    args,
                    destination,
                    target,
                    ..
                } if func.local == LocalId(0) && args.len() == 1 => {
                    Some((destination.local, *target))
                }
                _ => None,
            })
            .expect("call terminator");
        assert_ne!(destination, LocalId(0));
        assert!(matches!(
            &mir.block(target).expect("call continuation").terminator,
            Terminator::Return { value: Some(Operand::Copy(place)), .. } if place.local == destination
        ));
    }

    #[test]
    fn struct_literal_preserves_field_names_and_values() {
        let mut symbols = SymbolTable::new();
        let type_name = symbols.intern("Point");
        let x = symbols.intern("x");
        let y = symbols.intern("y");
        let main = symbols.intern("main");
        let expr = HExpr::StructLiteral {
            name: type_name,
            fields: vec![
                (
                    x,
                    HExpr::Literal {
                        value: Literal::Int(2),
                        type_id: TypeId::INT64,
                        span: span(),
                    },
                ),
                (
                    y,
                    HExpr::Literal {
                        value: Literal::Int(3),
                        type_id: TypeId::INT64,
                        span: span(),
                    },
                ),
            ],
            type_id: TypeId::new(920),
            span: span(),
        };
        let function = HFunction::new(
            FunctionId::new(14),
            main,
            Vec::new(),
            TypeId::UNIT,
            HBlock::with_statements(span(), vec![HStmt::Expr { expr, span: span() }]),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder
            .lower_function(&function)
            .expect("lower struct literal");
        assert!(mir.blocks.iter().flat_map(|block| &block.statements).any(|statement| matches!(
            statement,
            Statement::Assign { rvalue: Rvalue::Aggregate { kind: AggregateKind::Struct(name), operands }, .. }
                if *name == type_name && matches!(operands.as_slice(), [
                    Operand::Constant(Constant::Symbol(field_x)), Operand::Constant(Constant::Int { value: 2, .. }),
                    Operand::Constant(Constant::Symbol(field_y)), Operand::Constant(Constant::Int { value: 3, .. })
                ] if *field_x == x && *field_y == y)
        )));
    }

    #[test]
    fn enum_construct_preserves_type_variant_and_fields() {
        let mut symbols = SymbolTable::new();
        let type_name = symbols.intern("Color");
        let variant = symbols.intern("Rgb");
        let main = symbols.intern("main");
        let expr = HExpr::EnumConstruct {
            type_name,
            variant,
            args: vec![
                HExpr::Literal {
                    value: Literal::Int(1),
                    type_id: TypeId::INT64,
                    span: span(),
                },
                HExpr::Literal {
                    value: Literal::Int(2),
                    type_id: TypeId::INT64,
                    span: span(),
                },
            ],
            type_id: TypeId::new(930),
            bare: false,
            span: span(),
        };
        let function = HFunction::new(
            FunctionId::new(15),
            main,
            Vec::new(),
            TypeId::UNIT,
            HBlock::with_statements(span(), vec![HStmt::Expr { expr, span: span() }]),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder
            .lower_function(&function)
            .expect("lower enum construct");
        assert!(mir
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .any(|statement| matches!(
            statement,
            Statement::Assign { rvalue: Rvalue::Aggregate {
                kind: AggregateKind::Enum { type_name: t, variant: v },
                operands,
            }, .. } if *t == type_name && *v == variant
                && matches!(operands.as_slice(), [
                    Operand::Constant(Constant::Int { value: 1, .. }),
                    Operand::Constant(Constant::Int { value: 2, .. })
                ]))));
    }

    #[test]
    fn aggregate_literals_preserve_element_order_and_type() {
        let mut symbols = SymbolTable::new();
        let tuple_name = symbols.intern("pair");
        let array_name = symbols.intern("items");
        let main = symbols.intern("main");
        let int = |value| HExpr::Literal {
            value: Literal::Int(value),
            type_id: TypeId::INT64,
            span: span(),
        };
        let function = HFunction::new(
            FunctionId::new(9),
            main,
            Vec::new(),
            TypeId::UNIT,
            HBlock::with_statements(
                span(),
                vec![
                    HStmt::Let {
                        name: tuple_name,
                        type_id: Some(TypeId::new(900)),
                        value: HExpr::Tuple {
                            elements: vec![int(1), int(2)],
                            type_id: TypeId::new(900),
                            span: span(),
                        },
                        span: span(),
                    },
                    HStmt::Let {
                        name: array_name,
                        type_id: Some(TypeId::new(901)),
                        value: HExpr::Array {
                            elements: vec![int(3), int(4)],
                            type_id: TypeId::new(901),
                            span: span(),
                        },
                        span: span(),
                    },
                ],
            ),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder.lower_function(&function).expect("lower aggregates");
        let aggregates: Vec<_> = mir
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .filter_map(|statement| match statement {
                Statement::Assign {
                    dst,
                    rvalue: Rvalue::Aggregate { kind, operands },
                    ..
                } => Some((dst.local, kind, operands)),
                _ => None,
            })
            .collect();
        assert_eq!(aggregates.len(), 2);
        assert!(matches!(aggregates[0].1, AggregateKind::Tuple));
        assert!(matches!(
            aggregates[0].2.as_slice(),
            [
                Operand::Constant(Constant::Int { value: 1, .. }),
                Operand::Constant(Constant::Int { value: 2, .. })
            ]
        ));
        assert!(matches!(aggregates[1].1, AggregateKind::Array));
        assert_eq!(
            mir.locals[aggregates[0].0 .0 as usize].type_id,
            TypeId::new(900)
        );
        assert_eq!(
            mir.locals[aggregates[1].0 .0 as usize].type_id,
            TypeId::new(901)
        );
    }

    #[test]
    fn if_expression_writes_both_values_to_a_shared_join_local() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let if_expr = HExpr::If {
            condition: Box::new(HExpr::Literal {
                value: Literal::Bool(true),
                type_id: TypeId::BOOL,
                span: span(),
            }),
            then_branch: HBlock::with_expr(
                span(),
                Vec::new(),
                HExpr::Literal {
                    value: Literal::Int(11),
                    type_id: TypeId::INT64,
                    span: span(),
                },
            ),
            else_branch: Some(HBlock::with_expr(
                span(),
                Vec::new(),
                HExpr::Literal {
                    value: Literal::Int(12),
                    type_id: TypeId::INT64,
                    span: span(),
                },
            )),
            type_id: TypeId::INT64,
            span: span(),
        };
        let function = HFunction::new(
            FunctionId::new(13),
            main,
            Vec::new(),
            TypeId::INT64,
            HBlock::with_statements(
                span(),
                vec![HStmt::Return {
                    value: Some(if_expr),
                    span: span(),
                }],
            ),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder
            .lower_function(&function)
            .expect("lower if expression");
        let (true_block, false_block) = mir
            .blocks
            .iter()
            .find_map(|block| match block.terminator {
                Terminator::Branch {
                    true_block,
                    false_block,
                    ..
                } => Some((true_block, false_block)),
                _ => None,
            })
            .expect("if expression branch");
        let writes = [true_block, false_block].map(|id| {
            mir.block(id)
                .unwrap()
                .statements
                .iter()
                .find_map(|statement| match statement {
                    Statement::Assign {
                        dst,
                        rvalue: Rvalue::Use(Operand::Constant(Constant::Int { value, .. })),
                        ..
                    } => Some((dst.local, *value)),
                    _ => None,
                })
                .expect("branch result assignment")
        });
        assert_eq!(writes[0].0, writes[1].0);
        assert_eq!(writes.map(|(_, value)| value), [11, 12]);
        let join = mir
            .blocks
            .iter()
            .find(|block| matches!(block.terminator, Terminator::Return { .. }))
            .unwrap();
        assert!(
            matches!(join.terminator, Terminator::Return { value: Some(Operand::Copy(ref place)), .. } if place.local == writes[0].0)
        );
    }

    #[test]
    fn projected_assignment_keeps_field_and_index_place() {
        let mut symbols = SymbolTable::new();
        let field = symbols.intern("field");
        let main = symbols.intern("main");
        let param = symbols.intern("param");
        let base_expr = || HExpr::Var {
            name: param,
            type_id: TypeId::new(910),
            span: span(),
        };
        let function = HFunction::new(
            FunctionId::new(10),
            main,
            vec![Param::new(param, TypeId::new(910), span())],
            TypeId::UNIT,
            HBlock::with_statements(
                span(),
                vec![
                    HStmt::Assign {
                        target: HExpr::Field {
                            object: Box::new(base_expr()),
                            field,
                            type_id: TypeId::INT64,
                            span: span(),
                        },
                        value: HExpr::Literal {
                            value: Literal::Int(8),
                            type_id: TypeId::INT64,
                            span: span(),
                        },
                        span: span(),
                    },
                    HStmt::Assign {
                        target: HExpr::Index {
                            object: Box::new(base_expr()),
                            index: Box::new(HExpr::Literal {
                                value: Literal::Int(1),
                                type_id: TypeId::INT64,
                                span: span(),
                            }),
                            type_id: TypeId::INT64,
                            span: span(),
                        },
                        value: HExpr::Literal {
                            value: Literal::Int(9),
                            type_id: TypeId::INT64,
                            span: span(),
                        },
                        span: span(),
                    },
                ],
            ),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder
            .lower_function(&function)
            .expect("lower projected assignments");
        let assignments: Vec<_> = mir
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .filter_map(|statement| match statement {
                Statement::Assign { dst, .. } if !dst.projections.is_empty() => Some(dst),
                _ => None,
            })
            .collect();
        assert_eq!(assignments.len(), 2);
        assert!(
            matches!(assignments[0].projections.as_slice(), [crate::Projection::Field(name)] if *name == field)
        );
        assert!(matches!(
            assignments[1].projections.as_slice(),
            [crate::Projection::Index(Operand::Constant(Constant::Int {
                value: 1,
                ..
            }))]
        ));
    }

    #[test]
    fn call_in_let_initializer_preserves_result() {
        let mut symbols = SymbolTable::new();
        let callee = symbols.intern("callee");
        let result = symbols.intern("result");
        let main = symbols.intern("main");
        let call = HExpr::Call {
            func: Box::new(HExpr::Var {
                name: callee,
                type_id: TypeId::ERROR,
                span: span(),
            }),
            args: Vec::new(),
            type_id: TypeId::INT64,
            span: span(),
        };
        let function = HFunction::new(
            FunctionId::new(7),
            main,
            Vec::new(),
            TypeId::INT64,
            HBlock::with_statements(
                span(),
                vec![
                    HStmt::Let {
                        name: result,
                        type_id: Some(TypeId::INT64),
                        value: call,
                        span: span(),
                    },
                    HStmt::Return {
                        value: Some(HExpr::Var {
                            name: result,
                            type_id: TypeId::INT64,
                            span: span(),
                        }),
                        span: span(),
                    },
                ],
            ),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder
            .lower_function(&function)
            .expect("lower call in let initializer");
        let (destination, target) = mir
            .blocks
            .iter()
            .find_map(|block| match &block.terminator {
                Terminator::Call {
                    destination,
                    target,
                    ..
                } => Some((destination.local, *target)),
                _ => None,
            })
            .expect("call terminator");
        let continuation = mir.block(target).expect("call continuation");
        assert!(matches!(
            mir.block(mir.entry).unwrap().terminator,
            Terminator::Call { func: Operand::Constant(Constant::Function(name)), .. } if name == callee
        ));
        assert!(continuation.statements.iter().any(|statement| matches!(
            statement,
            Statement::Assign { dst, rvalue: Rvalue::Use(Operand::Copy(source)), .. }
                if dst.local == LocalId(1) && source.local == destination
        )));
        assert!(matches!(
            continuation.terminator,
            Terminator::Return { value: Some(Operand::Copy(ref place)), .. } if place.local == LocalId(1)
        ));
    }

    #[test]
    fn while_has_header_body_backedge_and_exit() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let function = HFunction::new(
            FunctionId::new(8),
            main,
            Vec::new(),
            TypeId::UNIT,
            HBlock::with_statements(
                span(),
                vec![HStmt::While {
                    condition: HExpr::Literal {
                        value: Literal::Bool(true),
                        type_id: TypeId::BOOL,
                        span: span(),
                    },
                    body: HBlock::with_statements(span(), vec![HStmt::Continue { span: span() }]),
                    span: span(),
                }],
            ),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder.lower_function(&function).expect("lower while loop");
        let (header, body, exit) = mir
            .blocks
            .iter()
            .find_map(|block| match block.terminator {
                Terminator::Branch {
                    true_block,
                    false_block,
                    ..
                } => Some((block.id, true_block, false_block)),
                _ => None,
            })
            .expect("while condition branch");
        assert!(matches!(mir.block(mir.entry).unwrap().terminator,
            Terminator::Goto { target, .. } if target == header));
        assert!(matches!(mir.block(body).unwrap().terminator,
            Terminator::Goto { target, .. } if target == header));
        assert!(matches!(
            mir.block(exit).unwrap().terminator,
            Terminator::Return { .. }
        ));
        assert!(mir
            .blocks
            .iter()
            .all(|block| !matches!(block.terminator, Terminator::Unreachable(_))));
    }

    #[test]
    fn if_branches_join_and_each_block_is_terminated() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let function = HFunction::new(
            FunctionId::new(4),
            main,
            Vec::new(),
            TypeId::UNIT,
            HBlock::with_statements(
                span(),
                vec![HStmt::If {
                    condition: HExpr::Literal {
                        value: Literal::Bool(true),
                        type_id: TypeId::BOOL,
                        span: span(),
                    },
                    then_branch: HBlock::new(span()),
                    else_branch: Some(HBlock::new(span())),
                    span: span(),
                }],
            ),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder
            .lower_function(&function)
            .expect("lower if function");
        let branch = mir
            .blocks
            .iter()
            .find_map(|block| match block.terminator {
                Terminator::Branch {
                    true_block,
                    false_block,
                    ..
                } => Some((true_block, false_block)),
                _ => None,
            })
            .expect("branch terminator");
        assert_ne!(branch.0, branch.1);
        assert!(mir
            .blocks
            .iter()
            .all(|block| !matches!(block.terminator, Terminator::Unreachable(_))));
        let join = mir
            .blocks
            .iter()
            .find(|block| matches!(block.terminator, Terminator::Return { .. }))
            .expect("function return join");
        assert!(mir.blocks.iter().filter(|block| block.id == branch.0 || block.id == branch.1).all(|block|
            matches!(block.terminator, Terminator::Goto { target, .. } if target == join.id)
        ));
    }

    #[test]
    fn loop_control_targets_nearest_loop() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let inner = HStmt::Loop {
            body: HBlock::with_statements(
                span(),
                vec![HStmt::Break {
                    value: None,
                    span: span(),
                }],
            ),
            span: span(),
        };
        let outer = HStmt::Loop {
            body: HBlock::with_statements(span(), vec![inner, HStmt::Continue { span: span() }]),
            span: span(),
        };
        let function = HFunction::new(
            FunctionId::new(5),
            main,
            Vec::new(),
            TypeId::UNIT,
            HBlock::with_statements(span(), vec![outer]),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder
            .lower_function(&function)
            .expect("lower nested loops");
        let inner_break_target = mir
            .blocks
            .iter()
            .find_map(|block| match block.terminator {
                Terminator::Goto { target, .. } if block.span == span() && block.id.0 > 2 => {
                    Some(target)
                }
                _ => None,
            })
            .expect("inner break edge");
        let outer_continue_target = mir
            .blocks
            .iter()
            .filter_map(|block| match block.terminator {
                Terminator::Goto { target, .. } if target != inner_break_target => Some(target),
                _ => None,
            })
            .next_back()
            .expect("outer continue/backedge");
        assert!(mir.block(inner_break_target).is_some());
        assert!(mir.block(outer_continue_target).is_some());
        assert!(mir
            .blocks
            .iter()
            .all(|block| !matches!(block.terminator, Terminator::Unreachable(_))));
    }

    #[test]
    fn return_type_mismatch_is_a_span_aware_lowering_error() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let value = HExpr::Literal {
            value: Literal::Bool(true),
            type_id: TypeId::BOOL,
            span: Span::new(14, 18),
        };
        let function = HFunction::new(
            FunctionId::new(17),
            main,
            Vec::new(),
            TypeId::INT64,
            HBlock::with_statements(
                span(),
                vec![HStmt::Return {
                    value: Some(value),
                    span: span(),
                }],
            ),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let error = builder
            .lower_function(&function)
            .expect_err("mismatched return types fail closed");
        assert_eq!(error.span, Span::new(14, 18));
        assert!(error.message.contains("return value type"));
    }

    #[test]
    fn non_unit_function_without_return_is_a_lowering_error() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let function = HFunction::new(
            FunctionId::new(15),
            main,
            Vec::new(),
            TypeId::INT64,
            HBlock::new(Span::new(3, 9)),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let error = builder
            .lower_function(&function)
            .expect_err("missing return must not become Unit");
        assert_eq!(error.span, Span::new(3, 9));
        assert!(error.message.contains("without returning"));
    }

    #[test]
    fn range_expression_lowers_to_range_aggregate() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let range = HExpr::Range {
            start: None,
            end: None,
            inclusive: false,
            type_id: TypeId::new(999),
            span: Span::new(10, 20),
        };
        let function = HFunction::new(
            FunctionId::new(11),
            main,
            Vec::new(),
            TypeId::new(999),
            HBlock::with_statements(
                span(),
                vec![HStmt::Return {
                    value: Some(range),
                    span: span(),
                }],
            ),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder
            .lower_function(&function)
            .expect("range lowers to an aggregate");
        assert!(mir
            .blocks
            .iter()
            .flat_map(|b| &b.statements)
            .any(|s| matches!(
                s,
                Statement::Assign {
                    rvalue: Rvalue::Aggregate { kind: AggregateKind::Range, operands },
                    span,
                    ..
                } if *span == Span::new(10, 20)
                    && matches!(operands.as_slice(), [
                        Operand::Constant(Constant::Null),
                        Operand::Constant(Constant::Null),
                        Operand::Constant(Constant::Bool(false)),
                    ])
            )));
    }

    #[test]
    fn if_with_two_returning_arms_has_no_phantom_join() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let value = |number| HExpr::Literal {
            value: Literal::Int(number),
            type_id: TypeId::INT64,
            span: span(),
        };
        let returning_block = |number| {
            HBlock::with_statements(
                span(),
                vec![HStmt::Return {
                    value: Some(value(number)),
                    span: span(),
                }],
            )
        };
        let function = HFunction::new(
            FunctionId::new(12),
            main,
            Vec::new(),
            TypeId::INT64,
            HBlock::with_statements(
                span(),
                vec![HStmt::If {
                    condition: HExpr::Literal {
                        value: Literal::Bool(true),
                        type_id: TypeId::BOOL,
                        span: span(),
                    },
                    then_branch: returning_block(1),
                    else_branch: Some(returning_block(2)),
                    span: span(),
                }],
            ),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder
            .lower_function(&function)
            .expect("lower returning branches");
        assert_eq!(
            mir.blocks.len(),
            3,
            "entry plus two return arms; no continuation block"
        );
        assert!(mir
            .blocks
            .iter()
            .all(|block| !matches!(block.terminator, Terminator::Unreachable(_))));
        assert!(
            mir.blocks
                .iter()
                .filter(|block| matches!(block.terminator, Terminator::Return { .. }))
                .count()
                == 2
        );
        for block in &mir.blocks {
            for successor in block.terminator.successors() {
                assert!(
                    mir.block(successor).is_some(),
                    "dangling edge to {successor}"
                );
            }
        }
    }

    #[test]
    fn match_with_no_arms_lowers_to_unreachable_default() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let function = HFunction::new(
            FunctionId::new(16),
            main,
            Vec::new(),
            TypeId::UNIT,
            HBlock::with_statements(
                span(),
                vec![HStmt::Match {
                    scrutinee: HExpr::Literal {
                        value: Literal::Int(1),
                        type_id: TypeId::INT64,
                        span: span(),
                    },
                    arms: Vec::new(),
                    span: Span::new(30, 40),
                }],
            ),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder
            .lower_function(&function)
            .expect("empty match lowers");
        assert!(mir
            .blocks
            .iter()
            .any(|b| matches!(b.terminator, Terminator::Unreachable(s) if s == Span::new(30, 40))));
    }

    #[test]
    fn match_literal_arm_branches_and_binds_wildcard() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let arm = MatchArm::new(
            Pattern::Lit(Literal::Int(7), span()),
            HExpr::Literal {
                value: Literal::Int(1),
                type_id: TypeId::INT64,
                span: span(),
            },
            span(),
        );
        let wildcard = MatchArm::new(
            Pattern::Wild(span()),
            HExpr::Literal {
                value: Literal::Int(2),
                type_id: TypeId::INT64,
                span: span(),
            },
            span(),
        );
        let function = HFunction::new(
            FunctionId::new(17),
            main,
            Vec::new(),
            TypeId::UNIT,
            HBlock::with_statements(
                span(),
                vec![HStmt::Match {
                    scrutinee: HExpr::Literal {
                        value: Literal::Int(7),
                        type_id: TypeId::INT64,
                        span: span(),
                    },
                    arms: vec![arm, wildcard],
                    span: span(),
                }],
            ),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder.lower_function(&function).expect("match lowers");
        // First arm's literal test produces an Eq + Branch.
        assert!(mir
            .blocks
            .iter()
            .any(|b| b.statements.iter().any(|s| matches!(
                s,
                Statement::Assign {
                    rvalue: Rvalue::BinaryOp { op: BinOp::Eq, .. },
                    ..
                }
            ))));
        assert!(mir
            .blocks
            .iter()
            .any(|b| matches!(b.terminator, Terminator::Branch { .. })));
        // Second (wildcard) arm is irrefutable: a direct Goto to its body.
        assert!(mir
            .blocks
            .iter()
            .any(|b| matches!(b.terminator, Terminator::Goto { .. })));
    }

    #[test]
    fn break_outside_loop_is_a_lowering_error() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let function = HFunction::new(
            FunctionId::new(6),
            main,
            Vec::new(),
            TypeId::UNIT,
            HBlock::with_statements(
                span(),
                vec![HStmt::Break {
                    value: None,
                    span: Span::new(2, 3),
                }],
            ),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let error = builder
            .lower_function(&function)
            .expect_err("break outside loop");
        assert_eq!(error.span, Span::new(2, 3));
        assert!(error.message.contains("outside a loop"));
    }

    #[test]
    fn lexical_shadowing_restores_outer_binding() {
        let mut symbols = SymbolTable::new();
        let outer_name = symbols.intern("x");
        let main = symbols.intern("main");
        let outer_var = || HExpr::Var {
            name: outer_name,
            type_id: TypeId::INT64,
            span: span(),
        };
        let inner = HBlock::with_statements(
            span(),
            vec![HStmt::Let {
                name: outer_name,
                type_id: Some(TypeId::INT64),
                value: HExpr::Literal {
                    value: Literal::Int(2),
                    type_id: TypeId::INT64,
                    span: span(),
                },
                span: span(),
            }],
        );
        let function = HFunction::new(
            FunctionId::new(3),
            main,
            Vec::new(),
            TypeId::INT64,
            HBlock::with_statements(
                span(),
                vec![
                    HStmt::Let {
                        name: outer_name,
                        type_id: Some(TypeId::INT64),
                        value: HExpr::Literal {
                            value: Literal::Int(1),
                            type_id: TypeId::INT64,
                            span: span(),
                        },
                        span: span(),
                    },
                    HStmt::Block {
                        block: inner,
                        span: span(),
                    },
                    HStmt::Return {
                        value: Some(outer_var()),
                        span: span(),
                    },
                ],
            ),
            span(),
        );
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder
            .lower_function(&function)
            .expect("lower shadowed function");
        let return_value = mir
            .blocks
            .iter()
            .find_map(|block| match &block.terminator {
                Terminator::Return {
                    value: Some(Operand::Copy(place)),
                    ..
                } => Some(place.local),
                _ => None,
            })
            .expect("return local");
        assert_eq!(return_value, LocalId(0));
        assert_eq!(mir.locals.len(), 2);
    }

    #[test]
    fn empty_function_gets_valid_unit_return() {
        let mut symbols = SymbolTable::new();
        let name = symbols.intern("empty");
        let mut builder = MirBuilder::new(&symbols);
        let function = HFunction::new(
            FunctionId::new(0),
            name,
            Vec::new(),
            TypeId::UNIT,
            HBlock::new(span()),
            span(),
        );

        let mir = builder.lower_function(&function).expect("lower function");
        assert!(mir.block(mir.entry).is_some());
        assert!(mir
            .blocks
            .iter()
            .any(|block| matches!(&block.terminator, Terminator::Return { value: None, .. })));
    }

    #[test]
    fn try_expression_records_handler_and_catch_binding() {
        let mut symbols = SymbolTable::new();
        let name = symbols.intern("f");
        let err_name = symbols.intern("e");
        let int = |n| HExpr::Literal {
            value: Literal::Int(n),
            type_id: TypeId::INT64,
            span: span(),
        };
        let try_expr = HExpr::Try {
            body: HBlock::with_expr(
                span(),
                vec![HStmt::Expr {
                    expr: int(1),
                    span: span(),
                }],
                int(2),
            ),
            catch_pat: Some(Pattern::Binding {
                name: err_name,
                span: span(),
            }),
            handler: Some(HBlock::with_expr(
                span(),
                vec![],
                HExpr::Var {
                    name: err_name,
                    type_id: TypeId::ERROR,
                    span: span(),
                },
            )),
            finally: None,
            type_id: TypeId::INT64,
            span: span(),
        };
        let function = function_with_return(name, Some(try_expr), TypeId::INT64);
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder.lower_function(&function).expect("lower try");
        assert_eq!(mir.handlers.len(), 1, "one try handler expected");
        let handler = &mir.handlers[0];
        assert!(
            handler.catch_local.is_some(),
            "catch binding local expected"
        );
        let hb = mir.block(handler.handler_block).expect("handler block");
        // 핸들러 블록은 바깥 핸들러(None)를 갖는다 — 자기 자신을 가리키면
        // unwind가 무한 루프가 된다.
        assert_eq!(hb.handler, None);
        // try body 안의 블록은 핸들러 0으로 스탬프된다.
        assert!(mir.blocks.iter().any(|b| b.handler == Some(0)));
        // 핸들러가 참조하는 e는 catch_local에 바인딩돼 있다.
        let catch_local = handler.catch_local.unwrap();
        assert!(mir.blocks.iter().any(|b| b.statements.iter().any(|s| matches!(
            s,
            Statement::Assign { rvalue: Rvalue::Use(Operand::Copy(p)), .. } if p.local == catch_local
        ))));
    }

    #[test]
    fn try_expression_with_literal_catch_lowers_pattern_test_and_rethrow() {
        let mut symbols = SymbolTable::new();
        let name = symbols.intern("f");
        let int = |n| HExpr::Literal {
            value: Literal::Int(n),
            type_id: TypeId::INT64,
            span: span(),
        };
        let try_expr = HExpr::Try {
            body: HBlock::with_expr(
                span(),
                vec![HStmt::Expr {
                    expr: int(1),
                    span: span(),
                }],
                int(2),
            ),
            catch_pat: Some(Pattern::Lit(Literal::Int(42), span())),
            handler: Some(HBlock::with_expr(span(), vec![], int(3))),
            finally: None,
            type_id: TypeId::INT64,
            span: span(),
        };
        let function = function_with_return(name, Some(try_expr), TypeId::INT64);
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder
            .lower_function(&function)
            .expect("lower complex catch");
        assert_eq!(mir.handlers.len(), 1);
        // 패턴 불일치 경로는 Throw terminator로 재전파한다.
        assert!(mir
            .blocks
            .iter()
            .any(|b| matches!(b.terminator, Terminator::Throw { .. })));
        // 패턴 테스트(BinaryOp Eq)는 핸들러 블록에서 발생한다.
        let hb = mir
            .block(mir.handlers[0].handler_block)
            .expect("handler block");
        assert!(mir
            .blocks
            .iter()
            .any(|b| b.statements.iter().any(|s| matches!(
                s,
                Statement::Assign {
                    rvalue: Rvalue::BinaryOp { op: BinOp::Eq, .. },
                    ..
                }
            ))));
        let _ = hb;
    }

    #[test]
    fn if_expression_with_diverging_branch_lowers() {
        let mut symbols = SymbolTable::new();
        let name = symbols.intern("f");
        let int = |n| HExpr::Literal {
            value: Literal::Int(n),
            type_id: TypeId::INT64,
            span: span(),
        };
        let thrown = HExpr::Throw {
            value: Box::new(int(0)),
            type_id: TypeId::ERROR,
            span: span(),
        };
        let if_expr = HExpr::If {
            condition: Box::new(HExpr::Literal {
                value: Literal::Bool(true),
                type_id: TypeId::BOOL,
                span: span(),
            }),
            then_branch: HBlock::with_expr(span(), vec![], int(1)),
            else_branch: Some(HBlock::with_statements(
                span(),
                vec![HStmt::Expr {
                    expr: thrown,
                    span: span(),
                }],
            )),
            type_id: TypeId::INT64,
            span: span(),
        };
        let function = function_with_return(name, Some(if_expr), TypeId::INT64);
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder
            .lower_function(&function)
            .expect("diverging if-expression should lower");
        // else 블록은 Throw로 끝나고 join은 then 경로에서만 도달한다.
        assert!(mir
            .blocks
            .iter()
            .any(|b| matches!(b.terminator, Terminator::Throw { .. })));
        assert!(mir.blocks.iter().any(|b| matches!(
            b.terminator,
            Terminator::Return {
                value: Some(Operand::Copy(_)),
                ..
            }
        )));
    }

    #[test]
    fn block_value_is_last_expression_statement() {
        let mut symbols = SymbolTable::new();
        let name = symbols.intern("f");
        let x = symbols.intern("x");
        // { 41; let y = 1; 42 } — 인터프리터 규약상 블록 값은 마지막
        // Expr 문의 값(42)이다.
        let block = HBlock::with_statements(
            span(),
            vec![
                HStmt::Expr {
                    expr: HExpr::Literal {
                        value: Literal::Int(41),
                        type_id: TypeId::INT64,
                        span: span(),
                    },
                    span: span(),
                },
                HStmt::Let {
                    name: x,
                    type_id: Some(TypeId::INT64),
                    value: HExpr::Literal {
                        value: Literal::Int(1),
                        type_id: TypeId::INT64,
                        span: span(),
                    },
                    span: span(),
                },
                HStmt::Expr {
                    expr: HExpr::Literal {
                        value: Literal::Int(42),
                        type_id: TypeId::INT64,
                        span: span(),
                    },
                    span: span(),
                },
            ],
        );
        let expr_block = HExpr::Block {
            block,
            type_id: TypeId::INT64,
            span: span(),
        };
        let function = function_with_return(name, Some(expr_block), TypeId::INT64);
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder.lower_function(&function).expect("block value");
        // 리터럴은 Constant 피연산자로 곧장 반환된다 — 42가 Return 값이어야 한다.
        assert!(mir.blocks.iter().any(|b| matches!(
            &b.terminator,
            Terminator::Return {
                value: Some(Operand::Constant(Constant::Int { value: 42, .. })),
                ..
            }
        )));
    }

    fn lambda_expr(
        params: Vec<(SymbolId, TypeId)>,
        body: HBlock,
        captures: Vec<co_hir::Capture>,
    ) -> HExpr {
        HExpr::Lambda {
            params,
            body,
            captures,
            type_id: TypeId::ERROR,
            span: span(),
        }
    }

    fn int_lit(n: i64) -> HExpr {
        HExpr::Literal {
            value: Literal::Int(n),
            type_id: TypeId::INT64,
            span: span(),
        }
    }

    fn var_expr(name: SymbolId) -> HExpr {
        HExpr::Var {
            name,
            type_id: TypeId::INT64,
            span: span(),
        }
    }

    fn tail_block(expr: HExpr) -> HBlock {
        HBlock::with_statements(span(), vec![HStmt::Expr { expr, span: span() }])
    }

    #[test]
    fn lambda_without_captures_lowers_to_closure_and_synthetic_function() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let f = symbols.intern("f");
        let function = HFunction::new(
            FunctionId::new(0),
            main,
            Vec::new(),
            TypeId::UNIT,
            HBlock::with_statements(
                span(),
                vec![
                    HStmt::Let {
                        name: f,
                        type_id: None,
                        value: lambda_expr(Vec::new(), tail_block(int_lit(42)), Vec::new()),
                        span: span(),
                    },
                    HStmt::Return {
                        value: None,
                        span: span(),
                    },
                ],
            ),
            span(),
        );
        let mut prog = HProgram::new();
        prog.functions.push(function);
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder.lower_program(&prog).expect("lower lambda program");
        assert_eq!(mir.functions.len(), 2, "top-level fn + synthetic lambda fn");

        // 합성 함수는 캡처/파라미터 없이 본문 값 42를 반환한다.
        let synthetic = &mir.functions[1];
        assert!(synthetic.params.is_empty());
        assert!(synthetic.blocks.iter().any(|b| matches!(
            &b.terminator,
            Terminator::Return {
                value: Some(Operand::Constant(Constant::Int { value: 42, .. })),
                ..
            }
        )));

        // 생성 지점은 Rvalue::Closure{function: 1}이고 캡처는 비어 있다.
        let main_fn = &mir.functions[0];
        assert!(main_fn
            .blocks
            .iter()
            .any(|b| b.statements.iter().any(|s| matches!(
                s,
                Statement::Assign {
                    rvalue: Rvalue::Closure { function: 1, captures },
                    ..
                } if captures.is_empty()
            ))));
    }

    #[test]
    fn lambda_capture_by_value_becomes_leading_param() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let x = symbols.intern("x");
        let a = symbols.intern("a");
        let f = symbols.intern("f");
        let function = HFunction::new(
            FunctionId::new(0),
            main,
            Vec::new(),
            TypeId::UNIT,
            HBlock::with_statements(
                span(),
                vec![
                    HStmt::Let {
                        name: x,
                        type_id: Some(TypeId::INT64),
                        value: int_lit(7),
                        span: span(),
                    },
                    HStmt::Let {
                        name: f,
                        type_id: None,
                        value: lambda_expr(
                            vec![(a, TypeId::INT64)],
                            tail_block(var_expr(x)),
                            vec![co_hir::Capture {
                                name: x,
                                kind: CaptureKind::ByValue,
                            }],
                        ),
                        span: span(),
                    },
                    HStmt::Return {
                        value: None,
                        span: span(),
                    },
                ],
            ),
            span(),
        );
        let mut prog = HProgram::new();
        prog.functions.push(function);
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder
            .lower_program(&prog)
            .expect("lower capturing lambda");
        let synthetic = &mir.functions[1];
        // 파라미터 = 캡처 x(지역0) ++ 람다 파라미터 a(지역1).
        assert_eq!(synthetic.params.len(), 2);
        assert_eq!(synthetic.params[0].name, Some(x));
        assert_eq!(synthetic.params[1].name, Some(a));
        // 본문의 `x`는 캡처 파라미터(지역0)를 읽어 반환한다.
        assert!(synthetic.blocks.iter().any(|b| matches!(
            &b.terminator,
            Terminator::Return { value: Some(Operand::Copy(p)), .. } if p.local == LocalId(0)
        )));

        // 생성 지점의 캡처 피연산자는 x의 지역을 가리키는 Copy다.
        let main_fn = &mir.functions[0];
        assert!(main_fn
            .blocks
            .iter()
            .any(|b| b.statements.iter().any(|s| matches!(
                s,
                Statement::Assign {
                    rvalue: Rvalue::Closure { function: 1, captures },
                    ..
                } if captures.len() == 1
                    && captures[0].kind == CaptureKind::ByValue
                    && matches!(&captures[0].operand, Operand::Copy(p) if p.local == LocalId(0))
            ))));
    }

    #[test]
    fn lambda_capture_by_ref_materializes_ref_temp() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let x = symbols.intern("x");
        let f = symbols.intern("f");
        let function = HFunction::new(
            FunctionId::new(0),
            main,
            Vec::new(),
            TypeId::UNIT,
            HBlock::with_statements(
                span(),
                vec![
                    HStmt::Let {
                        name: x,
                        type_id: Some(TypeId::INT64),
                        value: int_lit(3),
                        span: span(),
                    },
                    HStmt::Let {
                        name: f,
                        type_id: None,
                        value: lambda_expr(
                            Vec::new(),
                            tail_block(var_expr(x)),
                            vec![co_hir::Capture {
                                name: x,
                                kind: CaptureKind::ByRef,
                            }],
                        ),
                        span: span(),
                    },
                    HStmt::Return {
                        value: None,
                        span: span(),
                    },
                ],
            ),
            span(),
        );
        let mut prog = HProgram::new();
        prog.functions.push(function);
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder.lower_program(&prog).expect("lower by-ref lambda");
        let main_fn = &mir.functions[0];
        // ByRef 캡처는 Rvalue::Ref 임시 지역을 거친다.
        assert!(main_fn
            .blocks
            .iter()
            .any(|b| b.statements.iter().any(|s| matches!(
                s,
                Statement::Assign { rvalue: Rvalue::Ref { place, mutable: false }, .. }
                    if place.local == LocalId(0)
            ))));
        assert!(main_fn
            .blocks
            .iter()
            .any(|b| b.statements.iter().any(|s| matches!(
                s,
                Statement::Assign {
                    rvalue: Rvalue::Closure { function: 1, captures },
                    ..
                } if captures.len() == 1 && captures[0].kind == CaptureKind::ByRef
            ))));
    }

    #[test]
    fn nested_lambda_gets_sequential_function_index() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let x = symbols.intern("x");
        let f = symbols.intern("f");
        // 바깥 람다 본문 안에 안쪽 람다가 있다 — 둘 다 합성 함수
        // 인덱스가 순차적으로 배정돼야 한다.
        let inner = lambda_expr(Vec::new(), tail_block(int_lit(9)), Vec::new());
        let function = HFunction::new(
            FunctionId::new(0),
            main,
            Vec::new(),
            TypeId::UNIT,
            HBlock::with_statements(
                span(),
                vec![
                    HStmt::Let {
                        name: x,
                        type_id: Some(TypeId::INT64),
                        value: int_lit(1),
                        span: span(),
                    },
                    HStmt::Let {
                        name: f,
                        type_id: None,
                        value: lambda_expr(
                            Vec::new(),
                            tail_block(inner),
                            vec![co_hir::Capture {
                                name: x,
                                kind: CaptureKind::ByValue,
                            }],
                        ),
                        span: span(),
                    },
                    HStmt::Return {
                        value: None,
                        span: span(),
                    },
                ],
            ),
            span(),
        );
        let mut prog = HProgram::new();
        prog.functions.push(function);
        let mut builder = MirBuilder::new(&symbols);

        let mir = builder.lower_program(&prog).expect("lower nested lambdas");
        assert_eq!(mir.functions.len(), 3, "main + outer lambda + inner lambda");
        // 바깥 합성 함수(인덱스1) 안에 Rvalue::Closure{function: 2}가 있어야 한다.
        let outer = &mir.functions[1];
        assert!(outer
            .blocks
            .iter()
            .any(|b| b.statements.iter().any(|s| matches!(
                s,
                Statement::Assign {
                    rvalue: Rvalue::Closure { function: 2, .. },
                    ..
                }
            ))));
    }

    #[test]
    fn error_expression_fails_closed_with_diagnostic() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let function = HFunction::new(
            FunctionId::new(0),
            main,
            Vec::new(),
            TypeId::UNIT,
            HBlock::with_statements(
                span(),
                vec![HStmt::Expr {
                    expr: HExpr::Error(span()),
                    span: span(),
                }],
            ),
            span(),
        );
        let mut prog = HProgram::new();
        prog.functions.push(function);
        let mut builder = MirBuilder::new(&symbols);

        let error = builder
            .lower_program(&prog)
            .expect_err("HIR error expression must not lower");
        assert_eq!(
            error.message,
            "expression lowering is not implemented for error expression"
        );
    }

    #[test]
    fn unsupported_hir_variants_return_span_errors() {
        let mut symbols = SymbolTable::new();
        let main = symbols.intern("main");
        let x = symbols.intern("x");
        let outside = Span::new(10, 20);

        let cases: Vec<(&str, HStmt)> = vec![
            (
                "expression statement",
                HStmt::Expr {
                    expr: HExpr::Error(outside),
                    span: outside,
                },
            ),
            (
                "let initializer",
                HStmt::Let {
                    name: x,
                    type_id: Some(TypeId::INT64),
                    value: HExpr::Error(outside),
                    span: outside,
                },
            ),
            (
                "return value",
                HStmt::Return {
                    value: Some(HExpr::Error(outside)),
                    span: outside,
                },
            ),
            (
                "call argument",
                HStmt::Expr {
                    expr: HExpr::Call {
                        func: Box::new(var_expr(main)),
                        args: vec![HExpr::Error(outside)],
                        type_id: TypeId::UNIT,
                        span: outside,
                    },
                    span: outside,
                },
            ),
        ];

        for (position, stmt) in cases {
            let function = HFunction::new(
                FunctionId::new(0),
                main,
                Vec::new(),
                TypeId::UNIT,
                HBlock::with_statements(outside, vec![stmt]),
                outside,
            );
            let mut builder = MirBuilder::new(&symbols);
            let error = match builder.lower_function(&function) {
                Ok(_) => panic!("{position}: error expression must not lower"),
                Err(error) => error,
            };
            assert_eq!(error.span, outside, "{position}");
            assert!(
                error.message.contains("error expression"),
                "{position}: {}",
                error.message
            );
        }
    }

    #[test]
    fn non_literal_global_initializers_lower_into_init_function() {
        // 계산된 전역 초기화는 더 이상 거부하지 않는다 — 합성
        // `<global_init>` 함수가 모든 전역에 대해 StoreGlobal을
        // 선언 순서대로 내린다.
        let mut symbols = SymbolTable::new();
        let value = symbols.intern("value");
        let outside = Span::new(30, 40);
        let mut prog = HProgram::new();
        prog.globals.push(co_hir::Global::new(
            value,
            TypeId::INT64,
            Some(HExpr::Tuple {
                elements: Vec::new(),
                type_id: TypeId::ERROR,
                span: outside,
            }),
            outside,
        ));
        let mut builder = MirBuilder::new(&symbols);
        let mir = builder
            .lower_program(&prog)
            .expect("computed global initializer must lower");
        let init = mir.global_init.expect("global_init index");
        let f = &mir.functions[init as usize];
        assert!(
            f.blocks
                .iter()
                .flat_map(|b| b.statements.iter())
                .any(|s| matches!(s, Statement::StoreGlobal { .. })),
            "init function must contain StoreGlobal statements"
        );
    }
}
