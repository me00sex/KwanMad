//! HIR desugaring and analysis passes.
//!
//! Passes in this module run after AST → HIR lowering (see [`crate::lower`]):
//!
//! 1. **`for` 순회 변수**: `for` 루프는 desugar하지 않고 [`Statement::For`]로
//!    유지한다 — MIR/LLVM 백엔드가 range와 일반 이터러블을 네이티브로
//!    처리하며, 과거의 `while`+카운터 desugar는 표현식 위치의 for 값을
//!    지우고 `break <expr>` 값을 버려 제거됐다.
//! 2. **if-let / `?`**: the current grammar has no `if let` or postfix `?`
//!    constructs (no `IfLet`/`Try` AST nodes), and `if/elif` chains are
//!    already lowered into nested [`Statement::If`] blocks, so no desugar
//!    rules are needed for them yet.
//! 3. **Generic instantiation** ([`Program::push_instantiation`]): monomorphized
//!    `List[T]`-style instantiations are recorded during lowering and stored on
//!    [`crate::Program::instantiations`].
//! 4. **Trait method resolution** ([`resolve_trait_methods`]): `Method` calls
//!    whose receiver type is known are resolved against the impl table and
//!    annotated with a [`MethodTarget`].
//! 5. **Closure capture analysis** ([`analyze_captures`]): every `Lambda` is
//!    annotated with the list of variables it captures from enclosing scopes.

use crate::{Block, Capture, CaptureKind, Expression, GenericInstantiation, Program, Statement};
use ko_span::Span;
use ko_symbol::{SymbolId, SymbolTable};
use ko_type::TypeId;

const ERROR_TY: TypeId = TypeId(u32::MAX);

/// Resolution result for a `Method` expression: the impl block defining the
/// method and the index of the method function inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MethodTarget {
    /// Index into `Program::impls`.
    pub impl_index: usize,
    /// Index into `ImplDef::methods`.
    pub method_index: usize,
}

/// Statistics returned by [`desugar_program`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DesugarStats {
    /// Number of method calls resolved to a concrete impl.
    pub methods_resolved: u32,
    /// Number of lambdas annotated with capture lists.
    pub lambdas_annotated: u32,
    /// Number of expressions rewritten to `EnumConstruct`.
    pub enum_ctors_resolved: u32,
}

/// Run all desugaring passes over a HIR program.
///
/// `symbols` is used by enum-constructor resolution to intern variant names.
pub fn desugar_program(prog: &mut Program, symbols: &mut SymbolTable) -> DesugarStats {
    let mut stats = DesugarStats::default();
    let desugarer = ForDesugarer;

    for f in &mut prog.functions {
        desugarer.desugar_block(&mut f.body, &mut stats);
    }

    stats.enum_ctors_resolved = resolve_enum_constructors(prog, symbols);
    stats.methods_resolved = resolve_trait_methods(prog);
    stats.lambdas_annotated = analyze_captures(prog);
    stats
}

// ---------------------------------------------------------------------------
// for → while + counter
// ---------------------------------------------------------------------------

struct ForDesugarer;

impl ForDesugarer {
    fn desugar_block(&self, block: &mut Block, stats: &mut DesugarStats) {
        for stmt in &mut block.statements {
            self.desugar_stmt(stmt, stats);
        }
        if let Some(expr) = &mut block.expr {
            self.desugar_expr(expr, stats);
        }
    }

    fn desugar_stmt(&self, stmt: &mut Statement, stats: &mut DesugarStats) {
        match stmt {
            Statement::For {
                variable,
                iterator,
                body,
                span,
            } => {
                // Desugar nested statements first (bottom-up), so inner loops
                // are already `while`/`loop` and act as break/continue
                // boundaries for the rewrite below.
                self.desugar_block(body, stats);
                let variable = *variable;
                let span = *span;
                let iterator = std::mem::replace(iterator, Expression::Error(span));
                let body = std::mem::replace(body, Block::new(span));
                // range-for도 desugar하지 않는다 — LLVM emit_for가 range를
                // 네이티브 처리하고 result_slot/break-값 의미론을
                // 지원한다. desugar는 expr/stmt 구분을 지워 for-표현식이
                // unit을 반환하고 `break <expr>`의 done-flag 재작성이
                // 값을 버리게 했다(루프 이탈 불가 → 무한루프).
                *stmt = Statement::For {
                    variable,
                    iterator,
                    body,
                    span,
                };
            }
            Statement::Let { value, .. } => self.desugar_expr(value, stats),
            Statement::Assign { target, value, .. } => {
                self.desugar_expr(target, stats);
                self.desugar_expr(value, stats);
            }
            Statement::Expr { expr, .. } => self.desugar_expr(expr, stats),
            Statement::Return { value, .. } => {
                if let Some(v) = value {
                    self.desugar_expr(v, stats);
                }
            }
            Statement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                self.desugar_expr(condition, stats);
                self.desugar_block(then_branch, stats);
                if let Some(els) = else_branch {
                    self.desugar_block(els, stats);
                }
            }
            Statement::While {
                condition, body, ..
            } => {
                self.desugar_expr(condition, stats);
                self.desugar_block(body, stats);
            }
            Statement::Loop { body, .. } => self.desugar_block(body, stats),
            Statement::Match {
                scrutinee, arms, ..
            } => {
                self.desugar_expr(scrutinee, stats);
                for arm in arms {
                    self.desugar_expr(&mut arm.body, stats);
                    if let Some(g) = &mut arm.guard {
                        self.desugar_expr(g, stats);
                    }
                }
            }
            Statement::Block { block, .. } => self.desugar_block(block, stats),
            Statement::Break { .. } | Statement::Continue { .. } => {}
        }
    }

    fn desugar_expr(&self, expr: &mut Expression, stats: &mut DesugarStats) {
        match expr {
            Expression::Binary { lhs, rhs, .. } => {
                self.desugar_expr(lhs, stats);
                self.desugar_expr(rhs, stats);
            }
            Expression::Unary { operand, .. } => self.desugar_expr(operand, stats),
            Expression::Call { func, args, .. } => {
                self.desugar_expr(func, stats);
                for a in args {
                    self.desugar_expr(a, stats);
                }
            }
            Expression::Method { receiver, args, .. } => {
                self.desugar_expr(receiver, stats);
                for a in args {
                    self.desugar_expr(a, stats);
                }
            }
            Expression::Field { object, .. } => self.desugar_expr(object, stats),
            Expression::Index { object, index, .. } => {
                self.desugar_expr(object, stats);
                self.desugar_expr(index, stats);
            }
            Expression::Tuple { elements, .. } | Expression::Array { elements, .. } => {
                for e in elements {
                    self.desugar_expr(e, stats);
                }
            }
            Expression::Map { entries, .. } => {
                for (k, v) in entries {
                    self.desugar_expr(k, stats);
                    self.desugar_expr(v, stats);
                }
            }
            Expression::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                self.desugar_expr(condition, stats);
                self.desugar_block(then_branch, stats);
                if let Some(els) = else_branch {
                    self.desugar_block(els, stats);
                }
            }
            Expression::Match {
                scrutinee, arms, ..
            } => {
                self.desugar_expr(scrutinee, stats);
                for arm in arms {
                    self.desugar_expr(&mut arm.body, stats);
                    if let Some(g) = &mut arm.guard {
                        self.desugar_expr(g, stats);
                    }
                }
            }
            Expression::Block { block, .. } => self.desugar_block(block, stats),
            Expression::Lambda { body, .. } => self.desugar_block(body, stats),
            Expression::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.desugar_expr(s, stats);
                }
                if let Some(e) = end {
                    self.desugar_expr(e, stats);
                }
            }
            Expression::Try {
                body,
                handler,
                finally,
                ..
            } => {
                self.desugar_block(body, stats);
                if let Some(h) = handler {
                    self.desugar_block(h, stats);
                }
                if let Some(f) = finally {
                    self.desugar_block(f, stats);
                }
            }
            Expression::Throw { value, .. } => self.desugar_expr(value, stats),
            Expression::StructLiteral { fields, .. } => {
                for (_, v) in fields {
                    self.desugar_expr(v, stats);
                }
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// enum constructor resolution
// ---------------------------------------------------------------------------

/// `Color::Rgb(...)`/`Color::Green`/`Some(x)`/`None`을 `EnumConstruct`로
/// 재작성한다. AST는 `::`와 `.`를 모두 `Field`/`Method`/`Call`로 표현하므로
/// (파서가 구분자를 보존하지 않는다), 수신자/객체가 enum 타입 이름이거나
/// 함수 위치가 `Some`/`Ok`/`Err` 키워드 경로일 때만 생성자로 해석한다.
///
/// 한계: 함수 내 `let`/`for`/파라미터가 enum 타입과 동명인 경우(섀도잉)는
/// 그 이름을 바운드 이름으로 수집해 재작성을 건너뛴다 — 스코프 단위가
/// 아닌 함수 단위의 보수적 근사다. 인터프리터는 env 조회 순서로 지역
/// 변수가 우선하므로 방향은 일치한다.
pub fn resolve_enum_constructors(prog: &mut Program, symbols: &mut SymbolTable) -> u32 {
    use std::collections::HashSet;

    let option_ty = symbols.intern("Option");
    let result_ty = symbols.intern("Result");
    let enum_names: HashSet<SymbolId> = prog.enums.iter().map(|e| e.name).collect();
    let mut ctx = EnumCtorCtx {
        enum_names: &enum_names,
        option_ty,
        result_ty,
        symbols,
    };
    let mut resolved = 0u32;

    // 함수별 바운드 이름 수집 — enum 타입과 동명인 지역 바인딩이 있으면
    // `Color::Green`을 생성자가 아닌 필드 접근으로 두어야 한다.
    for i in 0..prog.functions.len() {
        let mut bound: HashSet<SymbolId> =
            prog.functions[i].params.iter().map(|p| p.name).collect();
        collect_bound_names(&prog.functions[i].body, &mut bound);
        let mut f = std::mem::replace(&mut prog.functions[i], empty_function(i as u32));
        resolved += rewrite_enum_block(&mut ctx, &mut bound, &mut f.body);
        prog.functions[i] = f;
    }

    // 전역 초기화 식도 동일 규칙으로 재작성한다 — 함수 본문만 처리하면
    // `static X = Some(3)`의 생성자 호출이 원시 Call/Method/Field로 남아
    // LLVM 백엔드에서 "undefined variable"이 된다. 바운드 집합은 전역
    // 이름(전역이 enum 타입명이나 Some/Ok/Err를 가릴 수 있음)과 init 식
    // 내부의 바인딩(lambda/match)으로 구성한다.
    let global_names: HashSet<SymbolId> = prog.globals.iter().map(|g| g.name).collect();
    for g in &mut prog.globals {
        if let Some(v) = &mut g.value {
            let mut bound = global_names.clone();
            collect_bound_expr(v, &mut bound);
            resolved += rewrite_enum_expr(&mut ctx, &bound, v);
        }
    }
    resolved
}

struct EnumCtorCtx<'a> {
    enum_names: &'a std::collections::HashSet<SymbolId>,
    option_ty: SymbolId,
    result_ty: SymbolId,
    symbols: &'a SymbolTable,
}

/// 문장/블록 안의 모든 바인딩 이름을 수집한다(let/for/람다 파라미터 포함).
fn collect_bound_names(block: &crate::Block, out: &mut std::collections::HashSet<SymbolId>) {
    for stmt in &block.statements {
        match stmt {
            Statement::Let { name, value, .. } => {
                out.insert(*name);
                collect_bound_expr(value, out);
            }
            Statement::Assign { target, value, .. } => {
                collect_bound_expr(target, out);
                collect_bound_expr(value, out);
            }
            Statement::Expr { expr, .. } => collect_bound_expr(expr, out),
            Statement::Return { value, .. } => {
                if let Some(v) = value {
                    collect_bound_expr(v, out);
                }
            }
            Statement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                collect_bound_expr(condition, out);
                collect_bound_names(then_branch, out);
                if let Some(b) = else_branch {
                    collect_bound_names(b, out);
                }
            }
            Statement::While {
                condition, body, ..
            } => {
                collect_bound_expr(condition, out);
                collect_bound_names(body, out);
            }
            Statement::Loop { body, .. } => collect_bound_names(body, out),
            Statement::For {
                variable,
                iterator,
                body,
                ..
            } => {
                out.insert(*variable);
                collect_bound_expr(iterator, out);
                collect_bound_names(body, out);
            }
            Statement::Match {
                scrutinee, arms, ..
            } => {
                collect_bound_expr(scrutinee, out);
                for arm in arms {
                    collect_bound_pat(&arm.pattern, out);
                    collect_bound_expr(&arm.body, out);
                    if let Some(g) = &arm.guard {
                        collect_bound_expr(g, out);
                    }
                }
            }
            Statement::Block { block, .. } => collect_bound_names(block, out),
            Statement::Break { .. } | Statement::Continue { .. } => {}
        }
    }
    if let Some(e) = &block.expr {
        collect_bound_expr(e, out);
    }
}

fn collect_bound_pat(pat: &crate::Pattern, out: &mut std::collections::HashSet<SymbolId>) {
    match pat {
        crate::Pattern::Binding { name, .. } => {
            out.insert(*name);
        }
        crate::Pattern::Or(alts, _) | crate::Pattern::Tuple(alts, _) => {
            for a in alts {
                collect_bound_pat(a, out);
            }
        }
        crate::Pattern::Constructor { fields, .. } => {
            for f in fields {
                collect_bound_pat(f, out);
            }
        }
        _ => {}
    }
}

fn collect_bound_expr(expr: &Expression, out: &mut std::collections::HashSet<SymbolId>) {
    for child in crate::desugar::expr_children(expr) {
        collect_bound_expr(child, out);
    }
    if let Expression::Lambda { params, body, .. } = expr {
        for p in params {
            out.insert(p.0);
        }
        collect_bound_names(body, out);
    }
    if let Expression::Match { arms, .. } = expr {
        for arm in arms {
            collect_bound_pat(&arm.pattern, out);
        }
    }
    if let Expression::Try {
        handler,
        catch_pat,
        finally,
        ..
    } = expr
    {
        if let Some(p) = catch_pat {
            collect_bound_pat(p, out);
        }
        if let Some(h) = handler {
            collect_bound_names(h, out);
        }
        if let Some(f) = finally {
            collect_bound_names(f, out);
        }
    }
    if let Expression::If {
        then_branch,
        else_branch,
        ..
    } = expr
    {
        collect_bound_names(then_branch, out);
        if let Some(b) = else_branch {
            collect_bound_names(b, out);
        }
    }
    if let Expression::Block { block, .. } = expr {
        collect_bound_names(block, out);
    }
}

/// 블록 내 표현식 재작성 — 재작성된 노드 수를 반환한다.
fn rewrite_enum_block(
    ctx: &mut EnumCtorCtx,
    bound: &std::collections::HashSet<SymbolId>,
    block: &mut crate::Block,
) -> u32 {
    let mut n = 0;
    for stmt in &mut block.statements {
        n += rewrite_enum_stmt(ctx, bound, stmt);
    }
    if let Some(e) = &mut block.expr {
        n += rewrite_enum_expr(ctx, bound, e) as u32;
    }
    n
}

fn rewrite_enum_stmt(
    ctx: &mut EnumCtorCtx,
    bound: &std::collections::HashSet<SymbolId>,
    stmt: &mut Statement,
) -> u32 {
    match stmt {
        Statement::Let { value, .. } => rewrite_enum_expr(ctx, bound, value) as u32,
        Statement::Assign { target, value, .. } => {
            rewrite_enum_expr(ctx, bound, target) as u32
                + rewrite_enum_expr(ctx, bound, value) as u32
        }
        Statement::Expr { expr, .. } => rewrite_enum_expr(ctx, bound, expr) as u32,
        Statement::Return { value: Some(v), .. } => rewrite_enum_expr(ctx, bound, v) as u32,
        Statement::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            let mut n = rewrite_enum_expr(ctx, bound, condition) as u32;
            n += rewrite_enum_block(ctx, bound, then_branch);
            if let Some(b) = else_branch {
                n += rewrite_enum_block(ctx, bound, b);
            }
            n
        }
        Statement::While {
            condition, body, ..
        } => rewrite_enum_expr(ctx, bound, condition) as u32 + rewrite_enum_block(ctx, bound, body),
        Statement::For { iterator, body, .. } => {
            rewrite_enum_expr(ctx, bound, iterator) as u32 + rewrite_enum_block(ctx, bound, body)
        }
        Statement::Loop { body, .. } => rewrite_enum_block(ctx, bound, body),
        Statement::Match {
            scrutinee, arms, ..
        } => {
            let mut n = rewrite_enum_expr(ctx, bound, scrutinee) as u32;
            for arm in arms {
                n += rewrite_enum_expr(ctx, bound, &mut arm.body) as u32;
                if let Some(g) = &mut arm.guard {
                    n += rewrite_enum_expr(ctx, bound, g) as u32;
                }
            }
            n
        }
        Statement::Block { block, .. } => rewrite_enum_block(ctx, bound, block),
        _ => 0,
    }
}

/// 표현식 하나를 재작성한다 — 자신이 생성자 형태면 교체하고 true 반환,
/// 아니면 자식을 재귀한다. 재작성 수(0 또는 1 + 자식 합)를 반환한다.
fn rewrite_enum_expr(
    ctx: &mut EnumCtorCtx,
    bound: &std::collections::HashSet<SymbolId>,
    expr: &mut Expression,
) -> u32 {
    // Var 수신자/객체가 enum 타입 이름이고 바운드 이름이 아니면 생성자.
    let is_ctor_base = |name: &SymbolId| ctx.enum_names.contains(name) && !bound.contains(name);
    let replacement = match expr {
        // `Color::Rgb(a, b)` — Call{func: Field}가 lower에서 Method로
        // 재작성된 형태.
        Expression::Method {
            receiver,
            method,
            args,
            resolved_impl: None,
            span,
            ..
        } => match &**receiver {
            Expression::Var { name, .. } if is_ctor_base(name) => Some(Expression::EnumConstruct {
                type_name: *name,
                variant: *method,
                args: args.clone(),
                bare: false,
                type_id: ERROR_TY,
                span: *span,
            }),
            _ => None,
        },
        // `Color::Green` — 0인자 변형.
        Expression::Field {
            object,
            field,
            type_id,
            span,
        } => match &**object {
            Expression::Var { name, .. } if is_ctor_base(name) => Some(Expression::EnumConstruct {
                type_name: *name,
                variant: *field,
                args: Vec::new(),
                bare: true,
                type_id: *type_id,
                span: *span,
            }),
            _ => None,
        },
        // `Some(x)` / `Ok(x)` / `Err(x)` — 키워드 경로 호출.
        Expression::Call {
            func, args, span, ..
        } => match &**func {
            Expression::Var { name, .. } if args.len() == 1 => {
                let ty = match ctx.symbols.resolve(*name) {
                    "Some" => Some(ctx.option_ty),
                    "Ok" | "Err" => Some(ctx.result_ty),
                    _ => None,
                };
                ty.map(|t| Expression::EnumConstruct {
                    type_name: t,
                    variant: *name,
                    args: args.clone(),
                    bare: false,
                    type_id: ERROR_TY,
                    span: *span,
                })
            }
            _ => None,
        },
        // `None` — bare 키워드 경로는 항상 Option(None) 값.
        // `Some`/`Ok`/`Err` bare 참조는 생성자 "값"(bare=true) —
        // 로컬 바인딩이 있으면 사용자의 변수를 우선한다.
        Expression::Var {
            name,
            type_id,
            span,
        } => {
            let resolved = ctx.symbols.resolve(*name);
            if resolved == "None" {
                Some(Expression::EnumConstruct {
                    type_name: ctx.option_ty,
                    variant: *name,
                    args: Vec::new(),
                    bare: false,
                    type_id: *type_id,
                    span: *span,
                })
            } else if !bound.contains(name)
                && (resolved == "Some" || resolved == "Ok" || resolved == "Err")
            {
                let ty = if resolved == "Some" {
                    ctx.option_ty
                } else {
                    ctx.result_ty
                };
                Some(Expression::EnumConstruct {
                    type_name: ty,
                    variant: *name,
                    args: Vec::new(),
                    bare: true,
                    type_id: *type_id,
                    span: *span,
                })
            } else {
                None
            }
        }
        _ => None,
    };
    let mut n = 0;
    if let Some(new) = replacement {
        *expr = new;
        n += 1;
        // 생성자로 교체된 노드의 인자도 계속 재작성한다 — 조기 반환하면
        // `E::Add(E::Num(1), E::Num(2))`처럼 중첩된 생성자 호출의 내부
        // Method 노드가 Method로 남아 백엔드에서 미해석 메서드 호출이 된다.
    }
    for child in expr_children_mut(expr) {
        n += rewrite_enum_expr(ctx, bound, child);
    }
    // 블록/매치/람다 등 expr_children가 덮지 않는 중첩 구조.
    match expr {
        Expression::If {
            then_branch,
            else_branch,
            ..
        } => {
            n += rewrite_enum_block(ctx, bound, then_branch);
            if let Some(b) = else_branch {
                n += rewrite_enum_block(ctx, bound, b);
            }
        }
        Expression::Match { arms, .. } => {
            for arm in arms {
                n += rewrite_enum_expr(ctx, bound, &mut arm.body);
                if let Some(g) = &mut arm.guard {
                    n += rewrite_enum_expr(ctx, bound, g);
                }
            }
        }
        Expression::Block { block, .. } => {
            n += rewrite_enum_block(ctx, bound, block);
        }
        Expression::Try {
            body,
            handler,
            finally,
            ..
        } => {
            n += rewrite_enum_block(ctx, bound, body);
            if let Some(h) = handler {
                n += rewrite_enum_block(ctx, bound, h);
            }
            if let Some(f) = finally {
                n += rewrite_enum_block(ctx, bound, f);
            }
        }
        Expression::Lambda { body, .. } => {
            n += rewrite_enum_block(ctx, bound, body);
        }
        _ => {}
    }
    n
}

// ---------------------------------------------------------------------------
// Trait method resolution
// ---------------------------------------------------------------------------

/// Resolve `Method` calls to impl blocks where the receiver type is known.
///
/// This is a lookup-table pass: it walks every expression in the program and,
/// for each `Method` node whose receiver has a concrete (non-error) type,
/// queries `Program::resolve_method`. On a hit the node is annotated with a
/// [`MethodTarget`] so backends can emit a direct call.
pub fn resolve_trait_methods(prog: &mut Program) -> u32 {
    let mut resolved = 0u32;
    let mut i = 0;
    while i < prog.functions.len() {
        // Split borrow: pass the impl table (shared) and one function at a
        // time (unique). `resolve_block` only reads `prog.impls`, so we take
        // the functions out through an index-based loop.
        let mut f = std::mem::replace(&mut prog.functions[i], empty_function(i as u32));
        resolve_block(prog, &mut f.body, &mut resolved);
        prog.functions[i] = f;
        i += 1;
    }
    // 전역 초기화 식의 메서드 호출도 impl 해석이 필요하다 — 함수 본문만
    // 순회하면 `static X = v.method()`의 resolved_impl이 비어 백엔드가
    // 정적 디스패치를 못 한다. value를 잠시 빼내 prog을 공유 차용한다.
    for i in 0..prog.globals.len() {
        if let Some(mut v) = prog.globals[i].value.take() {
            resolve_expr(prog, &mut v, &mut resolved);
            prog.globals[i].value = Some(v);
        }
    }
    resolved
}

/// Placeholder used to move a function out of the program during resolution.
fn empty_function(id: u32) -> crate::Function {
    crate::Function {
        id: crate::FunctionId(id),
        name: SymbolId(u32::MAX),
        params: Vec::new(),
        return_type: TypeId::UNIT,
        body: Block::new(Span::zero()),
        span: Span::zero(),
        attributes: Vec::new(),
        is_async: false,
    }
}

fn resolve_block(prog: &mut Program, block: &mut Block, resolved: &mut u32) {
    for stmt in &mut block.statements {
        match stmt {
            Statement::Let { value, .. } => resolve_expr(prog, value, resolved),
            Statement::Assign { target, value, .. } => {
                resolve_expr(prog, target, resolved);
                resolve_expr(prog, value, resolved);
            }
            Statement::Expr { expr, .. } => resolve_expr(prog, expr, resolved),
            Statement::Return { value, .. } => {
                if let Some(v) = value {
                    resolve_expr(prog, v, resolved);
                }
            }
            Statement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                resolve_expr(prog, condition, resolved);
                resolve_block(prog, then_branch, resolved);
                if let Some(els) = else_branch {
                    resolve_block(prog, els, resolved);
                }
            }
            Statement::While {
                condition, body, ..
            } => {
                resolve_expr(prog, condition, resolved);
                resolve_block(prog, body, resolved);
            }
            Statement::For { iterator, body, .. } => {
                resolve_expr(prog, iterator, resolved);
                resolve_block(prog, body, resolved);
            }
            Statement::Loop { body, .. } => resolve_block(prog, body, resolved),
            Statement::Match {
                scrutinee, arms, ..
            } => {
                resolve_expr(prog, scrutinee, resolved);
                for arm in arms {
                    resolve_expr(prog, &mut arm.body, resolved);
                    if let Some(g) = &mut arm.guard {
                        resolve_expr(prog, g, resolved);
                    }
                }
            }
            Statement::Block { block, .. } => resolve_block(prog, block, resolved),
            Statement::Break { .. } | Statement::Continue { .. } => {}
        }
    }
    if let Some(e) = &mut block.expr {
        resolve_expr(prog, e, resolved);
    }
}

fn resolve_expr(prog: &mut Program, expr: &mut Expression, resolved: &mut u32) {
    match expr {
        Expression::Method {
            receiver,
            method,
            resolved_impl,
            ..
        } => {
            resolve_expr(prog, receiver, resolved);
            let recv_ty = receiver.type_id();
            if recv_ty != ERROR_TY && resolved_impl.is_none() {
                // Find an impl defining this method for this receiver type.
                // Inherent impls take priority over trait impls.
                let find = |inherent: bool| {
                    prog.impls.iter().enumerate().find_map(|(i, imp)| {
                        let matches = imp.target == recv_ty
                            && imp.is_inherent_impl() == inherent
                            && imp.find_method(*method).is_some();
                        matches.then(|| MethodTarget {
                            impl_index: i,
                            method_index: imp.find_method_index(*method).unwrap(),
                        })
                    })
                };
                if let Some(target) = find(true).or_else(|| find(false)) {
                    *resolved_impl = Some(target);
                    *resolved += 1;
                }
            }
        }
        _ => {
            for child in expr_children_mut(expr) {
                resolve_expr(prog, child, resolved);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Closure capture analysis
// ---------------------------------------------------------------------------

/// Annotate every `Lambda` with the list of variables it captures.
///
/// A variable is captured when it is referenced inside the lambda body but is
/// neither a lambda parameter nor bound by a `let` inside the lambda (in the
/// lambda's own scope). Capture kind defaults to `ByValue` for copyable
/// primitives and `ByRef` for everything else (the borrow checker refines
/// this later).
pub fn analyze_captures(prog: &mut Program) -> u32 {
    let mut count = 0u32;
    for f in &mut prog.functions {
        analyze_block_captures(&mut f.body, &mut count);
    }
    // trait 기본 메서드·impl 메서드 본문의 람다도 캡처 분석이 필요하다 —
    // 빠뜨리면 captures=[]로 남아 LLVM이 메서드 안 클로저의 모든 캡처를
    // "undefined variable"로 실패시킨다(interp/VM은 동적 환경이라 영향
    // 없음 — self뿐 아니라 일반 let 캡처도 동일하게 죽었다).
    for t in &mut prog.traits {
        for m in &mut t.methods {
            analyze_block_captures(&mut m.body, &mut count);
        }
    }
    for imp in &mut prog.impls {
        for m in &mut imp.methods {
            analyze_block_captures(&mut m.body, &mut count);
        }
    }
    // 전역 초기화 식 안의 람다도 캡처 분석이 필요하다.
    for g in &mut prog.globals {
        if let Some(v) = &mut g.value {
            analyze_expr_captures(v, &mut count);
        }
    }
    count
}

fn analyze_block_captures(block: &mut Block, count: &mut u32) {
    for stmt in &mut block.statements {
        analyze_stmt_captures(stmt, count);
    }
    if let Some(e) = &mut block.expr {
        analyze_expr_captures(e, count);
    }
}

fn analyze_stmt_captures(stmt: &mut Statement, count: &mut u32) {
    match stmt {
        Statement::Let { value, .. } => analyze_expr_captures(value, count),
        Statement::Assign { target, value, .. } => {
            analyze_expr_captures(target, count);
            analyze_expr_captures(value, count);
        }
        Statement::Expr { expr, .. } => analyze_expr_captures(expr, count),
        Statement::Return { value, .. } => {
            if let Some(v) = value {
                analyze_expr_captures(v, count);
            }
        }
        Statement::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            analyze_expr_captures(condition, count);
            analyze_block_captures(then_branch, count);
            if let Some(els) = else_branch {
                analyze_block_captures(els, count);
            }
        }
        Statement::While {
            condition, body, ..
        } => {
            analyze_expr_captures(condition, count);
            analyze_block_captures(body, count);
        }
        Statement::For { iterator, body, .. } => {
            analyze_expr_captures(iterator, count);
            analyze_block_captures(body, count);
        }
        Statement::Loop { body, .. } => analyze_block_captures(body, count),
        Statement::Match {
            scrutinee, arms, ..
        } => {
            analyze_expr_captures(scrutinee, count);
            for arm in arms {
                analyze_expr_captures(&mut arm.body, count);
                if let Some(g) = &mut arm.guard {
                    analyze_expr_captures(g, count);
                }
            }
        }
        Statement::Block { block, .. } => analyze_block_captures(block, count),
        Statement::Break { .. } | Statement::Continue { .. } => {}
    }
}

fn analyze_expr_captures(expr: &mut Expression, count: &mut u32) {
    match expr {
        Expression::Lambda {
            params,
            body,
            captures,
            ..
        } => {
            // Compute this lambda's capture set: free variables of the body
            // with respect to the lambda's own parameters and lets.
            let mut bound: Vec<SymbolId> = params.iter().map(|(n, _)| *n).collect();
            let mut found: Vec<Capture> = Vec::new();
            collect_block_captures(body, &mut bound, &mut found);
            *captures = found;

            // Then visit nested lambdas (they compute their own captures).
            analyze_nested_lambdas(body, count);
            *count += 1;
        }
        // expr_children_mut는 블록을 품은 변형(Block/If/Match/Try)을
        // 내려가지 않는다 — 이 안의 람다가 캡처 분석을 건너뛰면
        // captures=[]로 남아 LLVM이 "unknown variable"로 실패한다
        // (tree/VM은 동적 환경이라 영향 없음). 블록 내용을 명시 순회.
        Expression::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            analyze_expr_captures(condition, count);
            analyze_block_captures(then_branch, count);
            if let Some(b) = else_branch {
                analyze_block_captures(b, count);
            }
        }
        Expression::Match {
            scrutinee, arms, ..
        } => {
            analyze_expr_captures(scrutinee, count);
            for arm in arms {
                analyze_expr_captures(&mut arm.body, count);
                if let Some(g) = &mut arm.guard {
                    analyze_expr_captures(g, count);
                }
            }
        }
        Expression::Block { block, .. } => analyze_block_captures(block, count),
        Expression::Try {
            body,
            handler,
            finally,
            ..
        } => {
            analyze_block_captures(body, count);
            if let Some(h) = handler {
                analyze_block_captures(h, count);
            }
            if let Some(f) = finally {
                analyze_block_captures(f, count);
            }
        }
        _ => {
            for child in expr_children_mut(expr) {
                analyze_expr_captures(child, count);
            }
        }
    }
}

fn analyze_nested_lambdas(block: &mut Block, count: &mut u32) {
    analyze_block_captures_nested(block, count);
}

fn analyze_block_captures_nested(block: &mut Block, count: &mut u32) {
    for stmt in &mut block.statements {
        match stmt {
            Statement::Let { value, .. } => analyze_expr_captures(value, count),
            Statement::Assign { target, value, .. } => {
                analyze_expr_captures(target, count);
                analyze_expr_captures(value, count);
            }
            Statement::Expr { expr, .. } => analyze_expr_captures(expr, count),
            Statement::Return { value, .. } => {
                if let Some(v) = value {
                    analyze_expr_captures(v, count);
                }
            }
            Statement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                analyze_expr_captures(condition, count);
                analyze_block_captures_nested(then_branch, count);
                if let Some(els) = else_branch {
                    analyze_block_captures_nested(els, count);
                }
            }
            Statement::While {
                condition, body, ..
            } => {
                analyze_expr_captures(condition, count);
                analyze_block_captures_nested(body, count);
            }
            Statement::For { iterator, body, .. } => {
                analyze_expr_captures(iterator, count);
                analyze_block_captures_nested(body, count);
            }
            Statement::Loop { body, .. } => analyze_block_captures_nested(body, count),
            Statement::Match {
                scrutinee, arms, ..
            } => {
                analyze_expr_captures(scrutinee, count);
                for arm in arms {
                    analyze_expr_captures(&mut arm.body, count);
                    if let Some(g) = &mut arm.guard {
                        analyze_expr_captures(g, count);
                    }
                }
            }
            Statement::Block { block, .. } => analyze_block_captures_nested(block, count),
            Statement::Break { .. } | Statement::Continue { .. } => {}
        }
    }
    if let Some(e) = &mut block.expr {
        analyze_expr_captures(e, count);
    }
}

/// Collect the free variables of a block. Nested lambdas are treated as
/// opaque (their captures are computed separately).
///
/// `bound`는 블록 진입 시점 길이로 복원된다 — 블록 내부 let/for/패턴
/// 바인딩이 바깥 스코프로 새어 나가면(예: `{ let x = 1 }` 뒤의 `x`가
/// 내부 바인딩으로 오인) 바깥 동명 변수가 캡처에서 누락돼 LLVM이
/// "undefined variable"로 실패한다. 인터프리터/VM은 동적 스코프라
/// 블록 경계가 자연스럽게 지켜진다.
fn collect_block_captures(block: &Block, bound: &mut Vec<SymbolId>, out: &mut Vec<Capture>) {
    let base = bound.len();
    for stmt in &block.statements {
        match stmt {
            Statement::Let { name, value, .. } => {
                // 자기 참조 let — 값 안 람다가 name 자신을 자유 변수로
                // 참조하면(재귀 람다) name은 이 let이 제공하는 바인딩이다.
                // bound에 넣고 스캔해 외부 람다 캡처로 전파되지 않게 한다
                // (전파되면 아직 존재하지 않는 슬롯을 캡처하려다
                // "cannot capture unknown variable"이 된다). 직접
                // 참조(람다 밖)는 이 let 이전의 외부 바인딩을 가리키지만
                // VM/LLVM 모두 람다 캡처가 먼저 실패해 명시 오류로
                // 수렴하므로 bound 처리로 통일한다.
                let scan = let_self_ref_scan(value, *name);
                if scan.lambda_free {
                    bound.push(*name);
                    collect_expr_captures(value, bound, out);
                    bound.pop();
                } else {
                    collect_expr_captures(value, bound, out);
                }
                bound.push(*name);
            }
            Statement::Assign { target, value, .. } => {
                collect_expr_captures(target, bound, out);
                collect_expr_captures(value, bound, out);
            }
            Statement::Expr { expr, .. } => collect_expr_captures(expr, bound, out),
            Statement::Return { value, .. } => {
                if let Some(v) = value {
                    collect_expr_captures(v, bound, out);
                }
            }
            Statement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                collect_expr_captures(condition, bound, out);
                collect_block_captures(then_branch, bound, out);
                if let Some(els) = else_branch {
                    collect_block_captures(els, bound, out);
                }
            }
            Statement::While {
                condition, body, ..
            } => {
                collect_expr_captures(condition, bound, out);
                collect_block_captures(body, bound, out);
            }
            Statement::For {
                variable,
                iterator,
                body,
                ..
            } => {
                collect_expr_captures(iterator, bound, out);
                // for 변수는 body 스코프에만 바인딩된다 — body 스캔 전에
                // push해야 `for i in ... { f(|| i) }`의 `i`가 자유 변수로
                // 오인되지 않는다(블록 truncate가 스캔 후 자동 pop).
                bound.push(*variable);
                collect_block_captures(body, bound, out);
                bound.pop();
            }
            Statement::Loop { body, .. } => collect_block_captures(body, bound, out),
            Statement::Match {
                scrutinee, arms, ..
            } => {
                collect_expr_captures(scrutinee, bound, out);
                for arm in arms {
                    collect_arm_captures(arm, bound, out);
                }
            }
            Statement::Block { block, .. } => collect_block_captures(block, bound, out),
            Statement::Break { .. } | Statement::Continue { .. } => {}
        }
    }
    if let Some(e) = &block.expr {
        collect_expr_captures(e, bound, out);
    }
    bound.truncate(base);
}

/// Range 패턴의 lo/hi 바운드 표현식을 수집한다 — 이들은 암의 패턴
/// 바인딩 스코프 "밖"에서 평가되는 자유 표현식이므로 캡처 스캔이
/// 필요하다(`x..=10`의 `x` 등).
fn collect_pat_range_exprs<'a>(pat: &'a crate::Pattern, out: &mut Vec<&'a Expression>) {
    match pat {
        crate::Pattern::Range { lo, hi, .. } => {
            out.push(lo);
            out.push(hi);
        }
        crate::Pattern::Or(alts, _) | crate::Pattern::Tuple(alts, _) => {
            for a in alts {
                collect_pat_range_exprs(a, out);
            }
        }
        crate::Pattern::Constructor { fields, .. } => {
            for f in fields {
                collect_pat_range_exprs(f, out);
            }
        }
        _ => {}
    }
}

/// match 암 하나의 캡처 스캔 — 패턴 바인딩(`Some(v)`, 튜플/Or/생성자
/// 중첩 포함)은 arm body/guard 스코프에만 유효하므로 스캔 중에만
/// bound에 올렸다가 복원한다. 바인딩을 올리지 않으면 `Some(v) => v`의
/// `v`가 자유 변수로 오인돼 "cannot capture unknown variable"이 된다.
fn collect_arm_captures(arm: &crate::MatchArm, bound: &mut Vec<SymbolId>, out: &mut Vec<Capture>) {
    let mut rexprs = Vec::new();
    collect_pat_range_exprs(&arm.pattern, &mut rexprs);
    for e in rexprs {
        collect_expr_captures(e, bound, out);
    }
    let mut names = std::collections::HashSet::new();
    collect_bound_pat(&arm.pattern, &mut names);
    let base = bound.len();
    bound.extend(names);
    collect_expr_captures(&arm.body, bound, out);
    if let Some(g) = &arm.guard {
        collect_expr_captures(g, bound, out);
    }
    bound.truncate(base);
}

fn collect_expr_captures(expr: &Expression, bound: &mut Vec<SymbolId>, out: &mut Vec<Capture>) {
    match expr {
        Expression::Var { name, type_id, .. } => {
            if !bound.contains(name) && !out.iter().any(|c| c.name == *name) {
                let kind = if is_copyable_primitive(*type_id) {
                    CaptureKind::ByValue
                } else {
                    CaptureKind::ByRef
                };
                out.push(Capture { name: *name, kind });
            }
        }
        Expression::Lambda { params, body, .. } => {
            // 중첩 람다의 자유 변수는 외부 람다가 대신 캡처해야 한다 —
            // 그렇지 않으면 중첩 클로저가 필요로 하는 바깥-중간 스코프
            // 변수가 외부 클로저 객체에 실리지 않아 LLVM 같은 정적 백엔드가
            // "cannot capture unknown variable"로 실패한다(인터프리터/VM은
            // 동적 스코프 체인이라 문제없음). 내부 바운드(파라미터+내부 let)를
            // 제외한 자유 변수 집합을 재귀적으로 수집해 외부 캡처에 합산한다.
            let mut inner_bound: Vec<SymbolId> = params.iter().map(|(n, _)| *n).collect();
            let mut inner_found: Vec<Capture> = Vec::new();
            collect_block_captures(body, &mut inner_bound, &mut inner_found);
            for cap in inner_found {
                if !bound.contains(&cap.name) && !out.iter().any(|c| c.name == cap.name) {
                    out.push(cap);
                }
            }
        }
        // expr_children는 블록을 품은 변형을 내려가지 않는다 —
        // analyze_expr_captures와 동일하게 블록 내용을 명시 순회해
        // 블록/if/match/try 안의 자유 변수가 외부 람다 캡처에
        // 합산되게 한다(빠지면 중첩 클로저의 캡처가 소실된다).
        Expression::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            collect_expr_captures(condition, bound, out);
            collect_block_captures(then_branch, bound, out);
            if let Some(b) = else_branch {
                collect_block_captures(b, bound, out);
            }
        }
        Expression::Match {
            scrutinee, arms, ..
        } => {
            collect_expr_captures(scrutinee, bound, out);
            for arm in arms {
                collect_arm_captures(arm, bound, out);
            }
        }
        Expression::Block { block, .. } => collect_block_captures(block, bound, out),
        Expression::Try {
            body,
            catch_pat,
            handler,
            finally,
            ..
        } => {
            collect_block_captures(body, bound, out);
            // catch 패턴 바인딩은 handler 스코프에만 유효하다.
            let base = bound.len();
            if let Some(p) = catch_pat {
                let mut names = std::collections::HashSet::new();
                collect_bound_pat(p, &mut names);
                bound.extend(names);
            }
            if let Some(h) = handler {
                collect_block_captures(h, bound, out);
            }
            bound.truncate(base);
            if let Some(f) = finally {
                collect_block_captures(f, bound, out);
            }
        }
        _ => {
            // Immutable borrow of the tree — children visited via the
            // immutable child iterator.
            for child in expr_children(expr) {
                collect_expr_captures(child, bound, out);
            }
        }
    }
}

fn is_copyable_primitive(ty: TypeId) -> bool {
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

// ---------------------------------------------------------------------------
// Generic child traversal helpers
// ---------------------------------------------------------------------------

/// Mutable iterator over the direct child expressions of an expression.
pub fn expr_children_mut(expr: &mut Expression) -> Vec<&mut Expression> {
    match expr {
        Expression::Binary { lhs, rhs, .. } => vec![lhs.as_mut(), rhs.as_mut()],
        Expression::Unary { operand, .. } => vec![operand.as_mut()],
        Expression::Call { func, args, .. } => {
            let mut v: Vec<&mut Expression> = vec![func.as_mut()];
            v.extend(args.iter_mut());
            v
        }
        Expression::Method { receiver, args, .. } => {
            let mut v: Vec<&mut Expression> = vec![receiver.as_mut()];
            v.extend(args.iter_mut());
            v
        }
        Expression::Field { object, .. } => vec![object.as_mut()],
        Expression::Index { object, index, .. } => vec![object.as_mut(), index.as_mut()],
        Expression::Tuple { elements, .. } | Expression::Array { elements, .. } => {
            elements.iter_mut().collect()
        }
        Expression::Map { entries, .. } => {
            entries.iter_mut().flat_map(|(k, v)| vec![k, v]).collect()
        }
        Expression::If { condition, .. } => vec![condition.as_mut()],
        Expression::Match { scrutinee, .. } => vec![scrutinee.as_mut()],
        Expression::Range { start, end, .. } => {
            let mut v: Vec<&mut Expression> = Vec::new();
            if let Some(s) = start {
                v.push(s.as_mut());
            }
            if let Some(e) = end {
                v.push(e.as_mut());
            }
            v
        }
        Expression::Throw { value, .. } => vec![value.as_mut()],
        Expression::StructLiteral { fields, .. } => fields.iter_mut().map(|(_, v)| v).collect(),
        Expression::EnumConstruct { args, .. } => args.iter_mut().collect(),
        _ => Vec::new(),
    }
}

/// Immutable iterator over the direct child expressions of an expression.
pub fn expr_children(expr: &Expression) -> Vec<&Expression> {
    match expr {
        Expression::Binary { lhs, rhs, .. } => vec![lhs.as_ref(), rhs.as_ref()],
        Expression::Unary { operand, .. } => vec![operand.as_ref()],
        Expression::Call { func, args, .. } => {
            let mut v: Vec<&Expression> = vec![func.as_ref()];
            v.extend(args.iter());
            v
        }
        Expression::Method { receiver, args, .. } => {
            let mut v: Vec<&Expression> = vec![receiver.as_ref()];
            v.extend(args.iter());
            v
        }
        Expression::Field { object, .. } => vec![object.as_ref()],
        Expression::Index { object, index, .. } => vec![object.as_ref(), index.as_ref()],
        Expression::Tuple { elements, .. } | Expression::Array { elements, .. } => {
            elements.iter().collect()
        }
        Expression::Map { entries, .. } => entries.iter().flat_map(|(k, v)| vec![k, v]).collect(),
        Expression::If { condition, .. } => vec![condition.as_ref()],
        Expression::Match { scrutinee, .. } => vec![scrutinee.as_ref()],
        Expression::Range { start, end, .. } => {
            let mut v: Vec<&Expression> = Vec::new();
            if let Some(s) = start {
                v.push(s.as_ref());
            }
            if let Some(e) = end {
                v.push(e.as_ref());
            }
            v
        }
        Expression::Throw { value, .. } => vec![value.as_ref()],
        Expression::StructLiteral { fields, .. } => fields.iter().map(|(_, v)| v).collect(),
        Expression::EnumConstruct { args, .. } => args.iter().collect(),
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Instantiation recording helper (used by the lowering pass)
// ---------------------------------------------------------------------------

/// Record a generic instantiation (e.g. `List[Int64]`) if not already present.
pub fn record_instantiation(prog: &mut Program, inst: GenericInstantiation) {
    prog.push_instantiation(inst);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BinOp, Block, Expression, Function, FunctionId, ImplDef, Literal, Param, Statement,
    };
    use ko_symbol::SymbolTable;

    fn span(a: u32, b: u32) -> Span {
        Span::new(a, b)
    }

    fn int_lit(v: i64) -> Expression {
        Expression::Literal {
            value: Literal::Int(v),
            type_id: TypeId::INT64,
            span: span(0, 1),
        }
    }

    fn var(name: SymbolId, ty: TypeId) -> Expression {
        Expression::Var {
            name,
            type_id: ty,
            span: span(0, 1),
        }
    }

    #[test]
    fn test_for_preserved() {
        let mut symbols = SymbolTable::new();
        let v = symbols.intern("v");
        let main = symbols.intern("main");

        let mut prog = Program::new();
        prog.push_function(Function::new(
            FunctionId::new(0),
            main,
            Vec::new(),
            TypeId::UNIT,
            Block::with_statements(
                span(0, 40),
                vec![Statement::For {
                    variable: v,
                    iterator: Expression::Range {
                        start: Some(Box::new(int_lit(0))),
                        end: Some(Box::new(int_lit(10))),
                        inclusive: false,
                        type_id: ERROR_TY,
                        span: span(5, 12),
                    },
                    body: Block::new(span(13, 20)),
                    span: span(4, 21),
                }],
            ),
            span(0, 40),
        ));

        desugar_program(&mut prog, &mut symbols);

        // `for`는 desugar하지 않는다 — MIR/LLVM이 range를 네이티브 처리.
        let body = &prog.functions[0].body;
        assert_eq!(body.statements.len(), 1);
        assert!(matches!(body.statements[0], Statement::For { .. }));
    }

    #[test]
    fn test_for_non_range_unchanged() {
        let mut symbols = SymbolTable::new();
        let v = symbols.intern("v");
        let list = symbols.intern("list");
        let main = symbols.intern("main");

        let mut prog = Program::new();
        prog.push_function(Function::new(
            FunctionId::new(0),
            main,
            Vec::new(),
            TypeId::UNIT,
            Block::with_statements(
                span(0, 40),
                vec![Statement::For {
                    variable: v,
                    iterator: var(list, ERROR_TY),
                    body: Block::new(span(13, 20)),
                    span: span(4, 21),
                }],
            ),
            span(0, 40),
        ));

        desugar_program(&mut prog, &mut symbols);
        assert!(matches!(
            prog.functions[0].body.statements[0],
            Statement::For { .. }
        ));
    }

    #[test]
    fn test_for_break_continue_preserved() {
        let mut symbols = SymbolTable::new();
        let v = symbols.intern("v");
        let main = symbols.intern("main");

        let mut prog = Program::new();
        prog.push_function(Function::new(
            FunctionId::new(0),
            main,
            Vec::new(),
            TypeId::UNIT,
            Block::with_statements(
                span(0, 40),
                vec![Statement::For {
                    variable: v,
                    iterator: Expression::Range {
                        start: Some(Box::new(int_lit(0))),
                        end: Some(Box::new(int_lit(10))),
                        inclusive: false,
                        type_id: ERROR_TY,
                        span: span(5, 12),
                    },
                    body: Block::with_statements(
                        span(13, 30),
                        vec![
                            Statement::Break {
                                value: None,
                                span: span(14, 15),
                            },
                            Statement::Continue { span: span(16, 17) },
                        ],
                    ),
                    span: span(4, 31),
                }],
            ),
            span(0, 40),
        ));

        desugar_program(&mut prog, &mut symbols);
        // break/continue는 재작성하지 않고 For 안에 그대로 둔다 —
        // 백엔드가 루프 값과 break-값 의미론을 직접 처리한다.
        let Statement::For { body: for_body, .. } = &prog.functions[0].body.statements[0] else {
            panic!("expected For");
        };
        assert!(matches!(for_body.statements[0], Statement::Break { .. }));
        assert!(matches!(for_body.statements[1], Statement::Continue { .. }));
    }

    #[test]
    fn test_inclusive_range_preserved() {
        let mut symbols = SymbolTable::new();
        let v = symbols.intern("v");
        let main = symbols.intern("main");

        let mut prog = Program::new();
        prog.push_function(Function::new(
            FunctionId::new(0),
            main,
            Vec::new(),
            TypeId::UNIT,
            Block::with_statements(
                span(0, 40),
                vec![Statement::For {
                    variable: v,
                    iterator: Expression::Range {
                        start: Some(Box::new(int_lit(1))),
                        end: Some(Box::new(int_lit(5))),
                        inclusive: true,
                        type_id: ERROR_TY,
                        span: span(5, 12),
                    },
                    body: Block::new(span(13, 20)),
                    span: span(4, 21),
                }],
            ),
            span(0, 40),
        ));

        desugar_program(&mut prog, &mut symbols);
        let Statement::For { iterator, .. } = &prog.functions[0].body.statements[0] else {
            panic!("expected For");
        };
        let Expression::Range { inclusive, .. } = iterator else {
            panic!("expected Range");
        };
        assert!(*inclusive);
    }

    #[test]
    fn test_capture_analysis() {
        let mut symbols = SymbolTable::new();
        let outer = symbols.intern("outer");
        let local = symbols.intern("local");
        let x = symbols.intern("x");
        let inner_param = symbols.intern("p");
        let main = symbols.intern("main");

        // lambda(x) { inner = lambda(p) { outer + local + p }; inner }
        // outer lambda captures nothing itself; inner captures outer+local.
        let inner_lambda = Expression::Lambda {
            params: vec![(inner_param, TypeId::INT64)],
            body: Block::with_expr(
                span(20, 30),
                Vec::new(),
                Expression::Binary {
                    op: BinOp::Add,
                    lhs: Box::new(var(outer, TypeId::INT64)),
                    rhs: Box::new(Expression::Binary {
                        op: BinOp::Add,
                        lhs: Box::new(var(local, TypeId::INT64)),
                        rhs: Box::new(var(inner_param, TypeId::INT64)),
                        type_id: TypeId::INT64,
                        span: span(22, 28),
                    }),
                    type_id: TypeId::INT64,
                    span: span(21, 29),
                },
            ),
            captures: Vec::new(),
            type_id: ERROR_TY,
            span: span(19, 31),
        };
        // Give the outer lambda a body expr referencing the inner lambda and x.
        // (Block::with_expr was consumed above; rebuild properly.)
        let outer_lambda = Expression::Lambda {
            params: vec![(x, TypeId::INT64)],
            body: Block::with_expr(
                span(10, 40),
                vec![Statement::Let {
                    name: local,
                    type_id: Some(TypeId::INT64),
                    value: int_lit(1),
                    span: span(11, 12),
                }],
                inner_lambda,
            ),
            captures: Vec::new(),
            type_id: ERROR_TY,
            span: span(9, 41),
        };

        let mut prog = Program::new();
        prog.push_function(Function::new(
            FunctionId::new(0),
            main,
            Vec::new(),
            TypeId::UNIT,
            Block::with_statements(
                span(0, 50),
                vec![Statement::Let {
                    name: outer,
                    type_id: Some(TypeId::INT64),
                    value: outer_lambda,
                    span: span(8, 42),
                }],
            ),
            span(0, 50),
        ));

        let stats = desugar_program(&mut prog, &mut symbols);
        assert_eq!(stats.lambdas_annotated, 2);

        // Walk to the outer lambda.
        let Statement::Let { value, .. } = &prog.functions[0].body.statements[0] else {
            panic!("expected Let");
        };
        let Expression::Lambda { captures, body, .. } = value else {
            panic!("expected Lambda");
        };
        // 외부 람다는 중첩 람다가 필요로 하는 함수 레벨 `outer`만 캡처한다 —
        // 중첩 클로저의 자유 변수는 외부 클로저가 대신 실어야 정적 백엔드
        // (LLVM)가 캡처 체인을 구성할 수 있다. `local`은 외부 람다 내부
        // let이라 캡처 불필요, `x`는 파라미터.
        assert_eq!(captures.len(), 1, "outer captures: {:?}", captures);
        assert_eq!(captures[0].name, outer);

        // Inner lambda captures `local` (bound by outer lambda's let) — but
        // `outer` (the let at function level) is also free w.r.t. the inner
        // lambda. Both must be captured.
        let nested = body.expr.as_ref().expect("inner lambda");
        let Expression::Lambda {
            captures: inner_caps,
            ..
        } = &**nested
        else {
            panic!("expected nested Lambda");
        };
        let names: Vec<_> = inner_caps.iter().map(|c| c.name).collect();
        assert!(names.contains(&outer));
        assert!(names.contains(&local));
        assert!(!names.contains(&inner_param));
        assert!(
            !names.contains(&x),
            "x is the outer lambda's param, not free in inner"
        );
    }

    #[test]
    fn test_trait_method_resolution() {
        let mut symbols = SymbolTable::new();
        let dist = symbols.intern("dist");
        let pt = symbols.intern("pt");
        let main = symbols.intern("main");
        let recv_ty = TypeId::new(77);

        let mut prog = Program::new();
        // impl Point { fn dist(self) -> Int64 { 0 } }
        let mut impl_def = ImplDef::new(None, recv_ty, Vec::new(), span(0, 10));
        impl_def.methods.push(Function::new(
            FunctionId::new(0),
            dist,
            vec![Param::new(pt, recv_ty, span(1, 2))],
            TypeId::INT64,
            Block::new(span(2, 3)),
            span(1, 4),
        ));
        prog.push_impl(impl_def);

        // main { pt.dist(); }
        prog.push_function(Function::new(
            FunctionId::new(1),
            main,
            Vec::new(),
            TypeId::UNIT,
            Block::with_statements(
                span(0, 20),
                vec![Statement::Expr {
                    expr: Expression::Method {
                        receiver: Box::new(var(pt, recv_ty)),
                        method: dist,
                        args: Vec::new(),
                        resolved_impl: None,
                        type_id: TypeId::INT64,
                        span: span(5, 10),
                    },
                    span: span(5, 10),
                }],
            ),
            span(0, 20),
        ));

        let stats = desugar_program(&mut prog, &mut symbols);
        assert_eq!(stats.methods_resolved, 1);

        let Statement::Expr { expr, .. } = &prog.functions[0].body.statements[0] else {
            panic!("expected Expr");
        };
        let Expression::Method { resolved_impl, .. } = expr else {
            panic!("expected Method");
        };
        let target = resolved_impl.expect("method should be resolved");
        assert_eq!(target.impl_index, 0);
        assert_eq!(target.method_index, 0);
    }

    #[test]
    fn test_generic_instantiation_recording() {
        let mut prog = Program::new();
        let list_int = GenericInstantiation::new("List", vec![TypeId::INT64], Span::zero());
        prog.push_instantiation(list_int.clone());
        prog.push_instantiation(GenericInstantiation::new(
            "List",
            vec![TypeId::INT64],
            Span::zero(),
        ));
        assert_eq!(prog.instantiations.len(), 1);
        assert_eq!(list_int.mangled_name(), "List$Int64");
    }
}

// ===== 재귀 람다 자기 참조 =====

/// `let name = value`의 value 안에서 `name`의 자유 참조 위치 분류.
/// 람다 내부 자유 참조(lambda_free)가 있으면 이 let은 자기 참조
/// 바인딩을 제공하므로 캡처 전파에서 name을 bound 처리해야 한다 —
/// 그렇지 않으면 외부 람다의 캡처 목록에 name이 새어 "cannot capture
/// unknown variable"이 된다(슬롯은 아직 존재하지 않으므로).
#[derive(Default)]
struct LetSelfRef {
    lambda_free: bool,
    #[allow(dead_code)]
    outside_free: bool,
}

fn let_self_ref_scan(value: &Expression, name: SymbolId) -> LetSelfRef {
    let mut scan = LetSelfRef::default();
    lsr_expr(value, name, &mut scan, 0, false);
    scan
}

fn lsr_note(hit: bool, sh: bool, ld: u32, scan: &mut LetSelfRef) {
    if hit && !sh {
        if ld > 0 {
            scan.lambda_free = true;
        } else {
            scan.outside_free = true;
        }
    }
}

fn lsr_expr(e: &Expression, name: SymbolId, scan: &mut LetSelfRef, ld: u32, sh: bool) {
    match e {
        Expression::Literal { .. } | Expression::Error(_) => {}
        Expression::Var { name: n, .. } => lsr_note(*n == name, sh, ld, scan),
        Expression::Binary { lhs, rhs, .. } => {
            lsr_expr(lhs, name, scan, ld, sh);
            lsr_expr(rhs, name, scan, ld, sh);
        }
        Expression::Unary { operand, .. } => lsr_expr(operand, name, scan, ld, sh),
        Expression::Call { func, args, .. } => {
            lsr_expr(func, name, scan, ld, sh);
            for a in args {
                lsr_expr(a, name, scan, ld, sh);
            }
        }
        Expression::Method { receiver, args, .. } => {
            lsr_expr(receiver, name, scan, ld, sh);
            for a in args {
                lsr_expr(a, name, scan, ld, sh);
            }
        }
        Expression::Field { object, .. } => lsr_expr(object, name, scan, ld, sh),
        Expression::Index { object, index, .. } => {
            lsr_expr(object, name, scan, ld, sh);
            lsr_expr(index, name, scan, ld, sh);
        }
        Expression::Tuple { elements, .. } | Expression::Array { elements, .. } => {
            for el in elements {
                lsr_expr(el, name, scan, ld, sh);
            }
        }
        Expression::Map { entries, .. } => {
            for (k, v) in entries {
                lsr_expr(k, name, scan, ld, sh);
                lsr_expr(v, name, scan, ld, sh);
            }
        }
        Expression::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            lsr_expr(condition, name, scan, ld, sh);
            lsr_block(then_branch, name, scan, ld, sh);
            if let Some(el) = else_branch {
                lsr_block(el, name, scan, ld, sh);
            }
        }
        Expression::Match {
            scrutinee, arms, ..
        } => {
            lsr_expr(scrutinee, name, scan, ld, sh);
            for arm in arms {
                lsr_pat(&arm.pattern, name, scan, ld, sh);
                let sh2 = sh || lsr_pat_binds(&arm.pattern, name);
                if let Some(g) = &arm.guard {
                    lsr_expr(g, name, scan, ld, sh2);
                }
                lsr_expr(&arm.body, name, scan, ld, sh2);
            }
        }
        Expression::Block { block, .. } => lsr_block(block, name, scan, ld, sh),
        Expression::Lambda { params, body, .. } => {
            let sh2 = sh || params.iter().any(|(n, _)| *n == name);
            lsr_block(body, name, scan, ld + 1, sh2);
        }
        Expression::Range { start, end, .. } => {
            if let Some(s) = start {
                lsr_expr(s, name, scan, ld, sh);
            }
            if let Some(en) = end {
                lsr_expr(en, name, scan, ld, sh);
            }
        }
        Expression::Try {
            body,
            catch_pat,
            handler,
            finally,
            ..
        } => {
            lsr_block(body, name, scan, ld, sh);
            let sh2 = sh || catch_pat.as_ref().is_some_and(|p| lsr_pat_binds(p, name));
            if let Some(h) = handler {
                lsr_block(h, name, scan, ld, sh2);
            }
            if let Some(f) = finally {
                lsr_block(f, name, scan, ld, sh);
            }
        }
        Expression::Throw { value, .. } => lsr_expr(value, name, scan, ld, sh),
        Expression::StructLiteral { fields, .. } => {
            for (_, fv) in fields {
                lsr_expr(fv, name, scan, ld, sh);
            }
        }
        Expression::EnumConstruct { args, .. } => {
            for a in args {
                lsr_expr(a, name, scan, ld, sh);
            }
        }
    }
}

fn lsr_block(b: &Block, name: SymbolId, scan: &mut LetSelfRef, ld: u32, mut sh: bool) {
    for s in &b.statements {
        if let Statement::Let { name: n, value, .. } = s {
            lsr_expr(value, name, scan, ld, sh);
            if *n == name {
                sh = true;
            }
            continue;
        }
        lsr_stmt(s, name, scan, ld, sh);
    }
    if let Some(e) = &b.expr {
        lsr_expr(e, name, scan, ld, sh);
    }
}

fn lsr_stmt(s: &Statement, name: SymbolId, scan: &mut LetSelfRef, ld: u32, sh: bool) {
    match s {
        Statement::Let { value, .. } => lsr_expr(value, name, scan, ld, sh),
        Statement::Assign { target, value, .. } => {
            lsr_expr(target, name, scan, ld, sh);
            lsr_expr(value, name, scan, ld, sh);
        }
        Statement::Expr { expr, .. } => lsr_expr(expr, name, scan, ld, sh),
        Statement::Return { value, .. } => {
            if let Some(v) = value {
                lsr_expr(v, name, scan, ld, sh);
            }
        }
        Statement::Break { .. } | Statement::Continue { .. } => {}
        Statement::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            lsr_expr(condition, name, scan, ld, sh);
            lsr_block(then_branch, name, scan, ld, sh);
            if let Some(el) = else_branch {
                lsr_block(el, name, scan, ld, sh);
            }
        }
        Statement::While {
            condition, body, ..
        } => {
            lsr_expr(condition, name, scan, ld, sh);
            lsr_block(body, name, scan, ld, sh);
        }
        Statement::For {
            variable,
            iterator,
            body,
            ..
        } => {
            lsr_expr(iterator, name, scan, ld, sh);
            lsr_block(body, name, scan, ld, sh || *variable == name);
        }
        Statement::Loop { body, .. } => lsr_block(body, name, scan, ld, sh),
        Statement::Match {
            scrutinee, arms, ..
        } => {
            lsr_expr(scrutinee, name, scan, ld, sh);
            for arm in arms {
                lsr_pat(&arm.pattern, name, scan, ld, sh);
                let sh2 = sh || lsr_pat_binds(&arm.pattern, name);
                if let Some(g) = &arm.guard {
                    lsr_expr(g, name, scan, ld, sh2);
                }
                lsr_expr(&arm.body, name, scan, ld, sh2);
            }
        }
        Statement::Block { block, .. } => lsr_block(block, name, scan, ld, sh),
    }
}

fn lsr_pat(p: &crate::Pattern, name: SymbolId, scan: &mut LetSelfRef, ld: u32, sh: bool) {
    match p {
        crate::Pattern::Range { lo, hi, .. } => {
            lsr_expr(lo, name, scan, ld, sh);
            lsr_expr(hi, name, scan, ld, sh);
        }
        crate::Pattern::Tuple(pats, _) | crate::Pattern::Or(pats, _) => {
            for p in pats {
                lsr_pat(p, name, scan, ld, sh);
            }
        }
        crate::Pattern::Constructor { fields, .. } => {
            for p in fields {
                lsr_pat(p, name, scan, ld, sh);
            }
        }
        _ => {}
    }
}

fn lsr_pat_binds(p: &crate::Pattern, name: SymbolId) -> bool {
    match p {
        crate::Pattern::Binding { name: n, .. } => *n == name,
        crate::Pattern::Tuple(pats, _) | crate::Pattern::Or(pats, _) => {
            pats.iter().any(|p| lsr_pat_binds(p, name))
        }
        crate::Pattern::Constructor { fields, .. } => fields.iter().any(|p| lsr_pat_binds(p, name)),
        _ => false,
    }
}
