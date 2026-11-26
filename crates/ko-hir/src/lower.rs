//! AST → HIR lowering pass

use crate::{
    BinOp as HBinOp, Block, Expression, Function, FunctionId, Global, Literal, Param, Pattern,
    Program, Statement, UnOp as HUnOp,
};
use ko_ast as ast;
use ko_span::Span;
use ko_symbol::{SymbolId, SymbolTable};
use ko_type::{TypeId, TypeTable};

const ERROR_TY: TypeId = TypeId(u32::MAX);

pub struct HirBuilder<'a> {
    pub symbols: &'a SymbolTable,
    /// 복합 타입(List/Map/Tuple) 인터닝에 &mut가 필요하다 — lower_type이
    /// 컨테이너를 TypeTable에 등록해 ko-llvm가 구별할 수 있게 한다.
    pub types: &'a mut TypeTable,
    pub functions: Vec<Function>,
    pub structs: Vec<crate::StructDef>,
    pub enums: Vec<crate::EnumDef>,
    pub traits: Vec<crate::TraitDef>,
    pub impls: Vec<crate::ImplDef>,
    pub globals: Vec<Global>,
    pub instantiations: Vec<crate::GenericInstantiation>,
    pub function_counter: u32,
}

impl<'a> HirBuilder<'a> {
    pub fn new(symbols: &'a SymbolTable, types: &'a mut TypeTable) -> Self {
        Self {
            symbols,
            types,
            functions: Vec::new(),
            structs: Vec::new(),
            enums: Vec::new(),
            traits: Vec::new(),
            impls: Vec::new(),
            globals: Vec::new(),
            instantiations: Vec::new(),
            function_counter: 0,
        }
    }

    pub fn lower_program(&mut self, ast_prog: &ast::Program) {
        // trait를 먼저 lowering — `impl Trait for T`가 trait의 디폴트
        // 메서드를 합성할 수 있도록 선언 순서와 무관하게 한다.
        for item in &ast_prog.items {
            if let ast::Item::Trait(t) = item {
                self.lower_trait(t);
            }
        }
        for item in &ast_prog.items {
            match item {
                ast::Item::Function(f) => self.lower_function(f),
                ast::Item::Struct(s) => self.lower_struct(s),
                ast::Item::Enum(e) => self.lower_enum(e),
                ast::Item::Trait(_) => {}
                ast::Item::Impl(i) => self.lower_impl(i),
                ast::Item::Const(c) => self.lower_const(c),
                ast::Item::Static(s_) => self.lower_static(s_),
                _ => {}
            }
        }
    }

    fn lower_function(&mut self, f: &ast::Function) {
        let id = FunctionId(self.function_counter);
        self.function_counter += 1;

        let params = f
            .params
            .iter()
            .map(|p| Param {
                name: p.name,
                type_id: self.lower_type(&p.ty),
                span: p.span,
            })
            .collect();

        let return_type = f
            .return_type
            .as_ref()
            .map(|t| self.lower_type(t))
            .unwrap_or(TypeId::UNIT);

        let body = self.lower_block(&f.body);

        self.functions.push(Function {
            id,
            name: f.name,
            params,
            return_type,
            body,
            span: f.span,
            attributes: Vec::new(),
            is_async: f.is_async,
        });
    }

    fn lower_block(&mut self, block: &ast::Block) -> Block {
        let statements = block.stmts.iter().map(|s| self.lower_stmt(s)).collect();
        Block {
            statements,
            span: block.span,
            expr: None,
        }
    }

    fn lower_stmt(&mut self, stmt: &ast::Stmt) -> Statement {
        match stmt {
            ast::Stmt::Let(s) => Statement::Let {
                name: s.name,
                type_id: s.ty.as_ref().map(|t| self.lower_type(t)),
                value: self.lower_expr(&s.value),
                span: s.span,
            },
            ast::Stmt::Expr(e) => Statement::Expr {
                expr: self.lower_expr(e),
                span: e.span(),
            },
            ast::Stmt::Return(v) => Statement::Return {
                value: v.as_ref().map(|e| self.lower_expr(e)),
                span: v.as_ref().map(|e| e.span()).unwrap_or(Span::zero()),
            },
            ast::Stmt::Break => Statement::Break {
                value: None,
                span: Span::zero(),
            },
            ast::Stmt::Continue => Statement::Continue { span: Span::zero() },
            ast::Stmt::While(w) => Statement::While {
                condition: self.lower_expr(&w.condition),
                body: self.lower_block(&w.body),
                span: w.span,
            },
            ast::Stmt::Loop(l) => Statement::Loop {
                body: self.lower_block(&l.body),
                span: l.span,
            },
            ast::Stmt::For(f_) => Statement::For {
                variable: f_.variable,
                iterator: self.lower_expr(&f_.iterable),
                body: self.lower_block(&f_.body),
                span: f_.span,
            },
            ast::Stmt::If(i) => {
                let else_branch = match &i.else_branch {
                    Some(ast::StmtOrBlock::Block(b)) => Some(self.lower_block(b)),
                    Some(ast::StmtOrBlock::Stmt(s_)) => {
                        let sp = Span::zero();
                        let mut blk = Block::new(sp);
                        blk.statements.push(self.lower_stmt(s_));
                        Some(blk)
                    }
                    None => None,
                };
                Statement::If {
                    condition: self.lower_expr(&i.condition),
                    then_branch: self.lower_block(&i.then_branch),
                    else_branch,
                    span: i.span,
                }
            }
            ast::Stmt::Match(m) => {
                let arms = m
                    .arms
                    .iter()
                    .map(|arm| crate::MatchArm {
                        pattern: self.lower_pattern(&arm.pattern),
                        body: self.lower_expr(&arm.body),
                        guard: arm.guard.as_ref().map(|g| self.lower_expr(g)),
                        span: arm.span,
                    })
                    .collect();
                Statement::Match {
                    scrutinee: self.lower_expr(&m.expr),
                    arms,
                    span: m.span,
                }
            }
        }
    }

    fn lower_pattern(&mut self, pat: &ast::Pat) -> Pattern {
        match pat {
            ast::Pat::Wild => Pattern::Wild(Span::zero()),
            ast::Pat::Lit(e) => {
                let lit = self.lower_expr(e);
                if let Expression::Literal {
                    value,
                    type_id: _,
                    span,
                } = lit
                {
                    Pattern::Lit(value, span)
                } else {
                    Pattern::Wild(Span::zero())
                }
            }
            ast::Pat::Ident { name, .. } => Pattern::Binding {
                name: *name,
                span: Span::zero(),
            },
            ast::Pat::Tuple(pats) => {
                let mut out = Vec::new();
                for p in pats {
                    out.push(self.lower_pattern(p));
                }
                Pattern::Tuple(out, Span::zero())
            }
            ast::Pat::TupleStruct { path, fields } => {
                let mut out = Vec::new();
                for p in fields {
                    out.push(self.lower_pattern(p));
                }
                Pattern::Constructor {
                    name: *path,
                    fields: out,
                    span: Span::zero(),
                }
            }
            ast::Pat::Range { lo, hi, inclusive } => {
                let lo_expr = self.lower_expr(lo);
                let hi_expr = self.lower_expr(hi);
                Pattern::Range {
                    lo: Box::new(lo_expr),
                    hi: Box::new(hi_expr),
                    inclusive: *inclusive,
                    span: Span::zero(),
                }
            }
            ast::Pat::Or(pats) => {
                let mut out = Vec::new();
                for p in pats {
                    out.push(self.lower_pattern(p));
                }
                Pattern::Or(out, Span::zero())
            }
            ast::Pat::Rest => Pattern::Rest(Span::zero()),
        }
    }

    fn lower_expr(&mut self, expr: &ast::Expr) -> Expression {
        use ast::Expr as AE;
        match expr {
            AE::Literal(l) => self.lower_lit(l),
            AE::Path(p) => {
                if let Some(seg) = p.segments.first() {
                    Expression::Var {
                        name: seg.name,
                        type_id: ERROR_TY,
                        span: p.span,
                    }
                } else {
                    Expression::Error(p.span)
                }
            }
            AE::Binary { left, op, right } => {
                let hop = match op {
                    ast::BinOp::Add => HBinOp::Add,
                    ast::BinOp::Sub => HBinOp::Sub,
                    ast::BinOp::Mul => HBinOp::Mul,
                    ast::BinOp::Div => HBinOp::Div,
                    ast::BinOp::Rem => HBinOp::Rem,
                    ast::BinOp::And => HBinOp::And,
                    ast::BinOp::Or => HBinOp::Or,
                    ast::BinOp::BitAnd => HBinOp::BitAnd,
                    ast::BinOp::BitOr => HBinOp::BitOr,
                    ast::BinOp::BitXor => HBinOp::BitXor,
                    ast::BinOp::Shl => HBinOp::Shl,
                    ast::BinOp::Shr => HBinOp::Shr,
                    ast::BinOp::Eq => HBinOp::Eq,
                    ast::BinOp::Ne => HBinOp::Ne,
                    ast::BinOp::Lt => HBinOp::Lt,
                    ast::BinOp::Gt => HBinOp::Gt,
                    ast::BinOp::Le => HBinOp::Le,
                    ast::BinOp::Ge => HBinOp::Ge,
                    ast::BinOp::Assign => HBinOp::Assign,
                    ast::BinOp::AddAssign => HBinOp::AddAssign,
                    ast::BinOp::SubAssign => HBinOp::SubAssign,
                    ast::BinOp::MulAssign => HBinOp::MulAssign,
                    ast::BinOp::DivAssign => HBinOp::DivAssign,
                    ast::BinOp::RemAssign => HBinOp::RemAssign,
                    ast::BinOp::Range => HBinOp::Range,
                    ast::BinOp::RangeInclusive => HBinOp::RangeInclusive,
                };
                Expression::Binary {
                    op: hop,
                    lhs: Box::new(self.lower_expr(left)),
                    rhs: Box::new(self.lower_expr(right)),
                    type_id: ERROR_TY,
                    span: expr.span(),
                }
            }
            AE::Unary { op, operand } => {
                let hop = match op {
                    ast::UnOp::Neg => HUnOp::Neg,
                    ast::UnOp::Not => HUnOp::Not,
                    ast::UnOp::BitNot => HUnOp::BitNot,
                };
                Expression::Unary {
                    op: hop,
                    operand: Box::new(self.lower_expr(operand)),
                    type_id: ERROR_TY,
                    span: expr.span(),
                }
            }
            AE::Call { func, args } => {
                // `obj.m(args)`는 파서가 Call{func: Field}로 생성한다 —
                // Method 노드로 재작성해 desugar의 impl 해석이 동작하게
                // 한다(엔티티 생성자 `Color::Rgb(...)`는 Expr::Path라 영향 없음).
                if let AE::Field { object, field } = &**func {
                    return Expression::Method {
                        receiver: Box::new(self.lower_expr(object)),
                        method: *field,
                        args: args.iter().map(|a| self.lower_expr(a)).collect(),
                        resolved_impl: None,
                        type_id: ERROR_TY,
                        span: expr.span(),
                    };
                }
                Expression::Call {
                    func: Box::new(self.lower_expr(func)),
                    args: args.iter().map(|a| self.lower_expr(a)).collect(),
                    type_id: ERROR_TY,
                    span: expr.span(),
                }
            }
            AE::MethodCall {
                object,
                method,
                args,
            } => Expression::Method {
                receiver: Box::new(self.lower_expr(object)),
                method: *method,
                args: args.iter().map(|a| self.lower_expr(a)).collect(),
                // Resolution runs later in `desugar::resolve_trait_methods`.
                resolved_impl: None,
                type_id: ERROR_TY,
                span: expr.span(),
            },
            AE::Field { object, field } => Expression::Field {
                object: Box::new(self.lower_expr(object)),
                field: *field,
                type_id: ERROR_TY,
                span: expr.span(),
            },
            AE::Index { object, index } => Expression::Index {
                object: Box::new(self.lower_expr(object)),
                index: Box::new(self.lower_expr(index)),
                type_id: ERROR_TY,
                span: expr.span(),
            },
            AE::Range {
                start,
                end,
                inclusive,
            } => Expression::Range {
                start: start.as_ref().map(|e| Box::new(self.lower_expr(e))),
                end: end.as_ref().map(|e| Box::new(self.lower_expr(e))),
                inclusive: *inclusive,
                type_id: ERROR_TY,
                span: expr.span(),
            },
            AE::Assign { target, value } => Expression::Binary {
                op: HBinOp::Assign,
                lhs: Box::new(self.lower_expr(target)),
                rhs: Box::new(self.lower_expr(value)),
                type_id: TypeId::UNIT,
                span: expr.span(),
            },
            AE::AssignOp { op, target, value } => {
                // 파서는 AssignOp.op에 "산술" 연산자(Add/Sub/...)를 넣는다
                // (AddAssign 변형이 아님) — 인터프리터/바이트코드와 동일
                // 규약으로 산술 op를 복합 대입 HBinOp로 매핑한다.
                // 이전 코드는 AddAssign 변형을 매칭해 `_`로 빠지며
                // HBinOp::Assign으로 강등 — `x += 1`이 `x = 1`이 되는
                // 치명 버그였다.
                let hop = match op {
                    ast::BinOp::Add => HBinOp::AddAssign,
                    ast::BinOp::Sub => HBinOp::SubAssign,
                    ast::BinOp::Mul => HBinOp::MulAssign,
                    ast::BinOp::Div => HBinOp::DivAssign,
                    ast::BinOp::Rem => HBinOp::RemAssign,
                    _ => HBinOp::Assign,
                };
                Expression::Binary {
                    op: hop,
                    lhs: Box::new(self.lower_expr(target)),
                    rhs: Box::new(self.lower_expr(value)),
                    type_id: TypeId::UNIT,
                    span: expr.span(),
                }
            }
            AE::Block(b) => Expression::Block {
                block: self.lower_block(b),
                type_id: ERROR_TY,
                span: b.span,
            },
            AE::If(i) => {
                let else_branch = if let Some(e_box) = i.else_branch.clone() {
                    let e = e_box;
                    let sp = e.span();
                    let expr = self.lower_expr(&e);
                    let mut blk = Block::new(sp);
                    blk.statements.push(Statement::Expr { expr, span: sp });
                    Some(blk)
                } else {
                    None
                };
                Expression::If {
                    condition: Box::new(self.lower_expr(&i.condition)),
                    then_branch: self.lower_block(&i.then_branch),
                    else_branch,
                    type_id: ERROR_TY,
                    span: i.span,
                }
            }
            AE::Match(m) => Expression::Match {
                scrutinee: Box::new(self.lower_expr(&m.expr)),
                arms: m
                    .arms
                    .iter()
                    .map(|arm| crate::MatchArm {
                        pattern: self.lower_pattern(&arm.pattern),
                        body: self.lower_expr(&arm.body),
                        guard: arm.guard.as_ref().map(|g| self.lower_expr(g)),
                        span: arm.span,
                    })
                    .collect(),
                type_id: ERROR_TY,
                span: m.span,
            },
            // 표현식 위치의 loop도 문장 루프로 lowering해야 한다 —
            // 이전엔 body만 Block으로 내려 break/continue가
            // "outside loop" 오류가 됐다(While/For와 동일 패턴).
            AE::Loop(l) => Expression::Block {
                block: Block {
                    statements: vec![Statement::Loop {
                        body: self.lower_block(&l.body),
                        span: l.span,
                    }],
                    span: l.span,
                    expr: None,
                },
                type_id: TypeId::UNIT,
                span: l.span,
            },
            AE::While(w) => Expression::Block {
                block: Block {
                    statements: vec![Statement::While {
                        condition: self.lower_expr(&w.condition),
                        body: self.lower_block(&w.body),
                        span: w.span,
                    }],
                    span: w.span,
                    expr: None,
                },
                type_id: TypeId::UNIT,
                span: w.span,
            },
            AE::For(f_) => Expression::Block {
                block: Block {
                    statements: vec![Statement::For {
                        variable: f_.variable,
                        iterator: self.lower_expr(&f_.iterable),
                        body: self.lower_block(&f_.body),
                        span: f_.span,
                    }],
                    span: f_.span,
                    expr: None,
                },
                type_id: TypeId::UNIT,
                span: f_.span,
            },
            // 제어문이 표현식 위치에 올 수 있다(match arm `=> return x`,
            // `=> break` 등) — 인터프리터/VM은 표현식으로 평가해 동작하지만
            // HIR은 Error로 붕괴시켜 LLVM이 "error expression"으로 죽었다.
            // 해당 문을 담은 Block 표현식으로 낮춰 제어 흐름을 보존한다.
            AE::Break(v) => Expression::Block {
                block: Block {
                    statements: vec![Statement::Break {
                        value: v.as_ref().map(|e| self.lower_expr(e)),
                        span: expr.span(),
                    }],
                    span: expr.span(),
                    expr: None,
                },
                type_id: TypeId::NEVER,
                span: expr.span(),
            },
            AE::Continue => Expression::Block {
                block: Block {
                    statements: vec![Statement::Continue { span: expr.span() }],
                    span: expr.span(),
                    expr: None,
                },
                type_id: TypeId::NEVER,
                span: expr.span(),
            },
            AE::Return(v) => Expression::Block {
                block: Block {
                    statements: vec![Statement::Return {
                        value: v.as_ref().map(|e| self.lower_expr(e)),
                        span: expr.span(),
                    }],
                    span: expr.span(),
                    expr: None,
                },
                type_id: TypeId::NEVER,
                span: expr.span(),
            },
            AE::CallBlock { call, body } => {
                let mut b = self.lower_block(body);
                b.statements.push(Statement::Expr {
                    expr: self.lower_expr(call),
                    span: expr.span(),
                });
                Expression::Block {
                    block: b,
                    type_id: TypeId::UNIT,
                    span: expr.span(),
                }
            }
            AE::Pipe { left, right } => {
                // `x |> f(a, b)` → `f(x, a, b)`, `x |> f` → `f(x)`. 우변이
                // 호출이면 기존 인자를 보존해야 한다 — 이전 구현은 인자를
                // 버려 `x |> f(2)`가 `f(x)`로 낮아졌다(A3).
                let (func, mut args) = match &**right {
                    AE::Call { func, args } => (
                        self.lower_expr(func),
                        args.iter().map(|a| self.lower_expr(a)).collect(),
                    ),
                    _ => (self.lower_expr(right), vec![]),
                };
                args.insert(0, self.lower_expr(left));
                Expression::Call {
                    func: Box::new(func),
                    args,
                    type_id: ERROR_TY,
                    span: expr.span(),
                }
            }
            AE::Array(elems) => Expression::Array {
                elements: elems.iter().map(|e| self.lower_expr(e)).collect(),
                type_id: ERROR_TY,
                span: expr.span(),
            },
            AE::Tuple(elems) => Expression::Tuple {
                elements: elems.iter().map(|e| self.lower_expr(e)).collect(),
                type_id: ERROR_TY,
                span: expr.span(),
            },
            AE::Map(entries) => Expression::Map {
                entries: entries
                    .iter()
                    .map(|(k, v)| (self.lower_expr(k), self.lower_expr(v)))
                    .collect(),
                type_id: ERROR_TY,
                span: expr.span(),
            },
            AE::Lambda(l_) => Expression::Lambda {
                params: l_
                    .params
                    .iter()
                    .map(|(n, t)| {
                        let ty = t.as_ref().map(|tt| self.lower_type(tt)).unwrap_or(ERROR_TY);
                        (*n, ty)
                    })
                    .collect(),
                body: self.lower_block(&l_.body),
                // Capture analysis runs later in `desugar::analyze_captures`.
                captures: Vec::new(),
                type_id: ERROR_TY,
                span: l_.span,
            },
            // await v → __ko_await(v) 호출로 lowering — 각 백엔드가
            // 태스크 스케줄러(인터프리터/VM) 또는 런타임 함수(LLVM)로
            // 해석한다. eager 평가가 아니다. 심볼은 파이프라인이
            // lower_ast에서 미리 intern한다(HirBuilder는 &SymbolTable).
            AE::Await { expr, span } => {
                let operand = self.lower_expr(expr);
                Expression::Call {
                    func: Box::new(Expression::Var {
                        name: self
                            .symbols
                            .get("__ko_await")
                            .expect("__ko_await must be interned by the pipeline"),
                        type_id: ERROR_TY,
                        span: *span,
                    }),
                    args: vec![operand],
                    type_id: ERROR_TY,
                    span: *span,
                }
            }
            AE::Paren(e) => self.lower_expr(e),
            // try/throw — HIR Try/Throw 변형으로 정식 하강(T5).
            // catch 패턴은 match와 같은 패턴 문법을 하강한다
            // (Ident=Binding, 복합 패턴은 Pattern 그대로 — 각 백엔드가
            // 지원 범위를 결정).
            AE::Try {
                body,
                catch_pat,
                handler,
                finally,
                span,
            } => Expression::Try {
                body: self.lower_block(body),
                catch_pat: catch_pat.as_ref().map(|p| self.lower_pattern(p)),
                handler: handler.as_ref().map(|b| self.lower_block(b)),
                finally: finally.as_ref().map(|b| self.lower_block(b)),
                type_id: ERROR_TY,
                span: *span,
            },
            AE::Throw { value, .. } => Expression::Throw {
                value: Box::new(self.lower_expr(value)),
                type_id: ERROR_TY,
                span: expr.span(),
            },
            // 구조체 리터럴 정식 하강(T4/T5) — LLVM은 태그 6 맵으로 표현.
            AE::StructLiteral { name, fields, span } => Expression::StructLiteral {
                name: *name,
                fields: fields
                    .iter()
                    .map(|(k, v)| (*k, self.lower_expr(v)))
                    .collect(),
                type_id: ERROR_TY,
                span: *span,
            },
            AE::Error => Expression::Error(expr.span()),
        }
    }

    fn lower_lit(&mut self, l: &ast::Lit) -> Expression {
        let type_id = match &l.value {
            ast::LitKind::Int(_) => TypeId::INT64,
            ast::LitKind::Float(_) => TypeId::FLOAT64,
            ast::LitKind::Str(_) => TypeId::STRING,
            ast::LitKind::Char(_) => TypeId::CHAR,
            ast::LitKind::Bool(_) => TypeId::BOOL,
            ast::LitKind::Unit => TypeId::UNIT,
        };
        let value = match &l.value {
            ast::LitKind::Int(i) => Literal::Int(*i),
            ast::LitKind::Float(f) => Literal::Float(*f),
            ast::LitKind::Str(s) => Literal::Str(s.clone()),
            ast::LitKind::Char(c) => Literal::Char(*c),
            ast::LitKind::Bool(b) => Literal::Bool(*b),
            ast::LitKind::Unit => Literal::Unit,
        };
        Expression::Literal {
            value,
            type_id,
            span: l.span,
        }
    }

    fn lower_type(&mut self, ty: &ast::Type) -> TypeId {
        match ty {
            ast::Type::Unit => TypeId::UNIT,
            ast::Type::Bool => TypeId::BOOL,
            ast::Type::Int8
            | ast::Type::Int16
            | ast::Type::Int32
            | ast::Type::Int64
            | ast::Type::Int128 => TypeId::INT64,
            ast::Type::UInt8
            | ast::Type::UInt16
            | ast::Type::UInt32
            | ast::Type::UInt64
            | ast::Type::UInt128 => TypeId::UINT64,
            ast::Type::Float32 | ast::Type::Float64 | ast::Type::Float128 => TypeId::FLOAT64,
            ast::Type::Char => TypeId::CHAR,
            ast::Type::String | ast::Type::Bytes => TypeId::STRING,
            // Generic container instantiation: intern the composite type
            // in the TypeTable so ko-llvm's vt_of can distinguish it from
            // primitives. 이전 구현은 내부 타입만 반환해 List[Int] 파라미터가
            // Int로 붕괴했다(B5 보고서).
            ast::Type::List(inner) => {
                let arg = self.lower_type(inner);
                let tid = self.types.list(arg);
                self.instantiations.push(crate::GenericInstantiation::new(
                    "List",
                    vec![arg],
                    Span::zero(),
                ));
                tid
            }
            ast::Type::Map(k, v) => {
                let kt = self.lower_type(k);
                let vt = self.lower_type(v);
                let tid = self.types.map(kt, vt);
                self.instantiations.push(crate::GenericInstantiation::new(
                    "Map",
                    vec![kt, vt],
                    Span::zero(),
                ));
                tid
            }
            ast::Type::Set(inner) => {
                let arg = self.lower_type(inner);
                let tid = self.types.set(arg);
                self.instantiations.push(crate::GenericInstantiation::new(
                    "Set",
                    vec![arg],
                    Span::zero(),
                ));
                tid
            }
            // Option/Result도 내부 타입으로 붕괴시키면 안 된다 —
            // `-> Option<Int>`가 INT64로 내려가 LLVM이 i64 리턴 채널을
            // 선택해 Some(5) 박스가 ptrtoint로 잘려 "cannot unbox"/
            // match 패턴 미바인딩이 됐다. 복합 TypeId(>=15)로 intern해
            // VTy::Value 박스 채널을 타게 한다.
            ast::Type::Option(inner) => {
                let arg = self.lower_type(inner);
                let tid = self.types.option(arg);
                self.instantiations.push(crate::GenericInstantiation::new(
                    "Option",
                    vec![arg],
                    Span::zero(),
                ));
                tid
            }
            ast::Type::Result(ok, err) => {
                let ot = self.lower_type(ok);
                let et = self.lower_type(err);
                let tid = self.types.result(ot, et);
                self.instantiations.push(crate::GenericInstantiation::new(
                    "Result",
                    vec![ot, et],
                    Span::zero(),
                ));
                tid
            }
            ast::Type::Tuple(elems) => {
                let ts: Vec<TypeId> = elems.iter().map(|t| self.lower_type(t)).collect();
                self.types.tuple(ts)
            }
            ast::Type::Array(inner, n) => {
                let arg = self.lower_type(inner);
                self.types.array(arg, *n)
            }
            ast::Type::Slice(inner) => {
                let arg = self.lower_type(inner);
                self.types.slice(arg)
            }
            ast::Type::Ref(inner, mutable) => {
                let arg = self.lower_type(inner);
                self.types.ref_(arg, *mutable)
            }
            ast::Type::Func(params, ret) => {
                let pts: Vec<TypeId> = params.iter().map(|t| self.lower_type(t)).collect();
                let rt = self.lower_type(ret);
                self.types.func(pts, rt)
            }
            // 사용자 정의 struct/enum 타입 — TypeTable에 Named로
            // intern해 TypeId>=15 → LLVM VTy::Value(태그 박스)로
            // 내려가게 한다. ERROR_TY로 붕괴시키면 파라미터가
            // I64가 되어 박스 인자 unbox 오류가 난다.
            ast::Type::Named(sym) | ast::Type::Generic(sym) => {
                if *sym == ko_symbol::SymbolId::INVALID {
                    return ERROR_TY;
                }
                let name = self.symbols.resolve(*sym).to_string();
                self.types.named(name, Vec::new())
            }
        }
    }

    fn lower_struct(&mut self, s: &ast::Struct) {
        let mut fields = Vec::new();
        for f in &s.fields {
            fields.push(crate::FieldDef {
                name: f.name,
                type_id: self.lower_type(&f.ty),
                span: f.span,
            });
        }
        self.structs.push(crate::StructDef {
            name: s.name,
            fields,
            span: s.span,
        });
    }

    fn lower_enum(&mut self, e: &ast::Enum) {
        let mut variants = Vec::new();
        for v in &e.variants {
            let mut fields = Vec::new();
            for (n, t) in &v.fields {
                fields.push((*n, self.lower_type(t)));
            }
            variants.push(crate::VariantDef {
                name: v.name,
                fields,
                span: v.span,
            });
        }
        self.enums.push(crate::EnumDef {
            name: e.name,
            variants,
            span: e.span,
        });
    }

    fn lower_trait(&mut self, t: &ast::Trait) {
        // 디폴트 메서드 바디만 methods에 남긴다 — 시그니처 전용 아이템은
        // impl이 반드시 제공해야 하므로 합성 대상이 아니다. lower_impl이
        // trait_name으로 이 테이블을 조회해 미구현 디폴트를 impl
        // 메서드로 복제한다(백엔드 디스패치는 impl 메서드와 동일 경로).
        let mut methods = Vec::new();
        for item in &t.items {
            if let ast::TraitItem::Function { sig, .. } = item {
                if sig.body.stmts.is_empty() {
                    continue;
                }
                let before = self.functions.len();
                self.lower_function(sig);
                if self.functions.len() > before {
                    methods.push(self.functions.pop().expect("just pushed"));
                }
            }
        }
        self.traits.push(crate::TraitDef {
            name: t.name,
            methods,
            span: t.span,
        });
    }

    fn lower_impl(&mut self, i: &ast::Impl) {
        // Lower the impl's functions so method resolution has bodies to point
        // at (methods get fresh HIR FunctionIds after user functions).
        let mut methods = Vec::new();
        for item in &i.items {
            if let ast::Item::Function(f) = item {
                let before = self.functions.len();
                self.lower_function(f);
                // Move the freshly pushed function into the impl's method list.
                if self.functions.len() > before {
                    methods.push(self.functions.pop().expect("just pushed"));
                }
            }
        }
        let target = self.resolve_type_name(i.type_name);
        // trait impl의 디폴트 메서드 합성 — impl이 제공하지 않은
        // trait 디폴트 바디를 impl.methods에 복제해 두면 모든 백엔드가
        // 기존 impl 메서드 디스패치 경로로 그대로 찾는다. inherent impl은
        // trait_name이 없으므로 대상이 아니다.
        if let Some(tname) = i.trait_name {
            if let Some(trait_def) = self.traits.iter().find(|t| t.name == tname) {
                for tm in &trait_def.methods {
                    let overridden = methods.iter().any(|m| m.name == tm.name);
                    if !overridden {
                        methods.push(tm.clone());
                    }
                }
            }
        }
        self.impls.push(crate::ImplDef {
            trait_name: i.trait_name,
            target,
            methods,
            span: i.span,
        });
    }

    /// Best-effort TypeId for a named type (struct/enum). Unknown names
    /// collapse to ERROR_TY; the desugar pass skips ERROR receivers.
    fn resolve_type_name(&self, name: SymbolId) -> TypeId {
        // Named struct/enum types are interned in the type table by the
        // type checker; at HIR-lowering time we synthesize a deterministic
        // pseudo-id derived from the symbol so that impl tables remain
        // self-consistent within one lowering session.
        TypeId(900_000u32.wrapping_add(name.0))
    }

    fn lower_const(&mut self, c: &ast::Const) {
        let ty = self.lower_type(&c.ty);
        let value = self.lower_expr(&c.value);
        self.globals.push(Global {
            name: c.name,
            type_id: ty,
            value: Some(value),
            span: c.span,
            mutable: false,
        });
    }

    fn lower_static(&mut self, s: &ast::Static) {
        let ty = self.lower_type(&s.ty);
        let value = s.value.as_ref().map(|v| self.lower_expr(v));
        self.globals.push(Global {
            name: s.name,
            type_id: ty,
            value,
            span: s.span,
            mutable: false,
        });
    }

    pub fn build(self) -> Program {
        Program {
            functions: self.functions,
            structs: self.structs,
            enums: self.enums,
            traits: self.traits,
            impls: self.impls,
            globals: self.globals,
            instantiations: self.instantiations,
        }
    }
}
