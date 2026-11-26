//! KO Lang HIR (High-level Intermediate Representation)
//!
//! HIR desugars AST constructs and provides a simplified structure for type checking
//! and codegen.
//!
//! Desugaring passes live in [`desugar`]:
//! - `for` loops over ranges are rewritten into `while` + counter,
//! - generic instantiations (`List[Int]`, `Map[K, V]`, ...) are recorded during
//!   lowering and stored on [`Program::instantiations`],
//! - method calls are resolved against impl blocks via [`Program::resolve_method`],
//! - lambda bodies are annotated with their captured variables.

pub mod desugar;
pub mod lower;

use ko_span::Span;
use ko_symbol::SymbolId;
use ko_type::TypeId;

#[derive(Clone, Debug)]
pub struct Program {
    pub functions: Vec<Function>,
    pub structs: Vec<StructDef>,
    pub enums: Vec<EnumDef>,
    pub traits: Vec<TraitDef>,
    pub impls: Vec<ImplDef>,
    pub globals: Vec<Global>,
    /// Monomorphized generic instantiations recorded during lowering
    /// (e.g. `List[Int64]`, `Map[String, Int64]`).
    pub instantiations: Vec<GenericInstantiation>,
}

impl Program {
    pub fn new() -> Self {
        Self {
            functions: Vec::new(),
            structs: Vec::new(),
            enums: Vec::new(),
            traits: Vec::new(),
            impls: Vec::new(),
            globals: Vec::new(),
            instantiations: Vec::new(),
        }
    }

    pub fn push_function(&mut self, f: Function) {
        self.functions.push(f);
    }

    pub fn push_struct(&mut self, s: StructDef) {
        self.structs.push(s);
    }

    pub fn push_enum(&mut self, e: EnumDef) {
        self.enums.push(e);
    }

    pub fn push_trait(&mut self, t: TraitDef) {
        self.traits.push(t);
    }

    pub fn push_impl(&mut self, i: ImplDef) {
        self.impls.push(i);
    }

    pub fn push_global(&mut self, g: Global) {
        self.globals.push(g);
    }

    /// Record a generic instantiation (no-op for duplicates).
    pub fn push_instantiation(&mut self, inst: GenericInstantiation) {
        if !self.instantiations.contains(&inst) {
            self.instantiations.push(inst);
        }
    }

    /// Resolve a method call `receiver.method(...)` against the impl table.
    ///
    /// Returns the impl block defining `method` for `receiver_ty`, preferring
    /// inherent impls (no trait name) over trait impls. This is the HIR-level
    /// trait method resolution lookup table.
    pub fn resolve_method(&self, receiver_ty: TypeId, method: SymbolId) -> Option<&ImplDef> {
        // Inherent impls take priority over trait impls.
        self.impls
            .iter()
            .find(|i| {
                i.trait_name.is_none()
                    && i.target == receiver_ty
                    && i.method_names().any(|m| m == method)
            })
            .or_else(|| {
                self.impls.iter().find(|i| {
                    i.trait_name.is_some()
                        && i.target == receiver_ty
                        && i.method_names().any(|m| m == method)
                })
            })
    }

    pub fn function_count(&self) -> usize {
        self.functions.len()
    }

    pub fn item_count(&self) -> usize {
        self.functions.len()
            + self.structs.len()
            + self.enums.len()
            + self.traits.len()
            + self.impls.len()
            + self.globals.len()
    }
}

impl Default for Program {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug)]
pub struct Function {
    pub id: FunctionId,
    pub name: SymbolId,
    pub params: Vec<Param>,
    pub return_type: TypeId,
    pub body: Block,
    pub span: Span,
    pub attributes: Vec<Attribute>,
    /// `async fn` — 현재 eager 의미론(일반 함수와 동일 실행).
    pub is_async: bool,
}

impl Function {
    pub fn new(
        id: FunctionId,
        name: SymbolId,
        params: Vec<Param>,
        return_type: TypeId,
        body: Block,
        span: Span,
    ) -> Self {
        Self {
            id,
            name,
            params,
            return_type,
            body,
            span,
            attributes: Vec::new(),
            is_async: false,
        }
    }

    pub fn with_attributes(mut self, attrs: Vec<Attribute>) -> Self {
        self.attributes = attrs;
        self
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct FunctionId(pub u32);

impl FunctionId {
    pub const fn new(idx: u32) -> Self {
        FunctionId(idx)
    }
    pub const fn index(self) -> u32 {
        self.0
    }
    pub const INVALID: Self = FunctionId(u32::MAX);
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: SymbolId,
    pub type_id: TypeId,
    pub span: Span,
}

impl Param {
    pub fn new(name: SymbolId, type_id: TypeId, span: Span) -> Self {
        Self {
            name,
            type_id,
            span,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Block {
    pub statements: Vec<Statement>,
    pub span: Span,
    pub expr: Option<Box<Expression>>,
}

impl Block {
    pub fn new(span: Span) -> Self {
        Self {
            statements: Vec::new(),
            span,
            expr: None,
        }
    }

    pub fn with_statements(span: Span, statements: Vec<Statement>) -> Self {
        Self {
            statements,
            span,
            expr: None,
        }
    }

    pub fn with_expr(span: Span, statements: Vec<Statement>, expr: Expression) -> Self {
        Self {
            statements,
            span,
            expr: Some(Box::new(expr)),
        }
    }

    pub fn push(&mut self, stmt: Statement) {
        self.statements.push(stmt);
    }

    pub fn is_empty(&self) -> bool {
        self.statements.is_empty() && self.expr.is_none()
    }
}

#[derive(Clone, Debug)]
pub enum Statement {
    Let {
        name: SymbolId,
        type_id: Option<TypeId>,
        value: Expression,
        span: Span,
    },
    Assign {
        target: Expression,
        value: Expression,
        span: Span,
    },
    Expr {
        expr: Expression,
        span: Span,
    },
    Return {
        value: Option<Expression>,
        span: Span,
    },
    Break {
        /// `break <expr>`의 값 — 표현식 위치 루프의 결과가 된다.
        value: Option<Expression>,
        span: Span,
    },
    Continue {
        span: Span,
    },
    If {
        condition: Expression,
        then_branch: Block,
        else_branch: Option<Block>,
        span: Span,
    },
    While {
        condition: Expression,
        body: Block,
        span: Span,
    },
    For {
        variable: SymbolId,
        iterator: Expression,
        body: Block,
        span: Span,
    },
    Loop {
        body: Block,
        span: Span,
    },
    Match {
        scrutinee: Expression,
        arms: Vec<MatchArm>,
        span: Span,
    },
    Block {
        block: Block,
        span: Span,
    },
}

impl Statement {
    pub fn span(&self) -> Span {
        match self {
            Statement::Let { span, .. }
            | Statement::Assign { span, .. }
            | Statement::Expr { span, .. }
            | Statement::Return { span, .. }
            | Statement::Break { span, .. }
            | Statement::Continue { span }
            | Statement::If { span, .. }
            | Statement::While { span, .. }
            | Statement::For { span, .. }
            | Statement::Loop { span, .. }
            | Statement::Match { span, .. }
            | Statement::Block { span, .. } => *span,
        }
    }
}

#[derive(Clone, Debug)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body: Expression,
    pub guard: Option<Expression>,
    pub span: Span,
}

impl MatchArm {
    pub fn new(pattern: Pattern, body: Expression, span: Span) -> Self {
        Self {
            pattern,
            body,
            guard: None,
            span,
        }
    }

    pub fn with_guard(mut self, guard: Expression) -> Self {
        self.guard = Some(guard);
        self
    }
}

#[derive(Clone, Debug)]
pub enum Pattern {
    Wild(Span),
    Lit(Literal, Span),
    Binding {
        name: SymbolId,
        span: Span,
    },
    Tuple(Vec<Pattern>, Span),
    Or(Vec<Pattern>, Span),
    Rest(Span),
    Constructor {
        name: SymbolId,
        fields: Vec<Pattern>,
        span: Span,
    },
    Range {
        lo: Box<Expression>,
        hi: Box<Expression>,
        inclusive: bool,
        span: Span,
    },
}

impl Pattern {
    pub fn span(&self) -> Span {
        match self {
            Pattern::Wild(s)
            | Pattern::Lit(_, s)
            | Pattern::Binding { span: s, .. }
            | Pattern::Tuple(_, s)
            | Pattern::Or(_, s)
            | Pattern::Rest(s)
            | Pattern::Constructor { span: s, .. }
            | Pattern::Range { span: s, .. } => *s,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Literal {
    Int(i64),
    Float(f64),
    Str(String),
    Char(char),
    Bool(bool),
    Unit,
}

impl Literal {
    pub fn ty(&self) -> TypeId {
        match self {
            Literal::Int(_) => TypeId::INT64,
            Literal::Float(_) => TypeId::FLOAT64,
            Literal::Str(_) => TypeId::STRING,
            Literal::Char(_) => TypeId::CHAR,
            Literal::Bool(_) => TypeId::BOOL,
            Literal::Unit => TypeId::UNIT,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Expression {
    Literal {
        value: Literal,
        type_id: TypeId,
        span: Span,
    },
    Var {
        name: SymbolId,
        type_id: TypeId,
        span: Span,
    },
    Binary {
        op: BinOp,
        lhs: Box<Expression>,
        rhs: Box<Expression>,
        type_id: TypeId,
        span: Span,
    },
    Unary {
        op: UnOp,
        operand: Box<Expression>,
        type_id: TypeId,
        span: Span,
    },
    Call {
        func: Box<Expression>,
        args: Vec<Expression>,
        type_id: TypeId,
        span: Span,
    },
    Method {
        receiver: Box<Expression>,
        method: SymbolId,
        args: Vec<Expression>,
        /// Resolved impl block for the call, if the receiver type was known
        /// during trait method resolution (`None` = dynamic/unresolved).
        resolved_impl: Option<crate::desugar::MethodTarget>,
        type_id: TypeId,
        span: Span,
    },
    Field {
        object: Box<Expression>,
        field: SymbolId,
        type_id: TypeId,
        span: Span,
    },
    Index {
        object: Box<Expression>,
        index: Box<Expression>,
        type_id: TypeId,
        span: Span,
    },
    Tuple {
        elements: Vec<Expression>,
        type_id: TypeId,
        span: Span,
    },
    Array {
        elements: Vec<Expression>,
        type_id: TypeId,
        span: Span,
    },
    Map {
        entries: Vec<(Expression, Expression)>,
        type_id: TypeId,
        span: Span,
    },
    If {
        condition: Box<Expression>,
        then_branch: Block,
        else_branch: Option<Block>,
        type_id: TypeId,
        span: Span,
    },
    Match {
        scrutinee: Box<Expression>,
        arms: Vec<MatchArm>,
        type_id: TypeId,
        span: Span,
    },
    Block {
        block: Block,
        type_id: TypeId,
        span: Span,
    },
    Lambda {
        params: Vec<(SymbolId, TypeId)>,
        body: Block,
        /// Variables captured from the enclosing scope (capture analysis).
        captures: Vec<Capture>,
        type_id: TypeId,
        span: Span,
    },
    Range {
        start: Option<Box<Expression>>,
        end: Option<Box<Expression>>,
        inclusive: bool,
        type_id: TypeId,
        span: Span,
    },
    /// try { body } [catch pat { handler }] [finally { fin }] — LLVM
    /// 백엔드의 예외 하강용(T5). 인터프리터는 AST를 직접 평가하므로
    /// 이 변형을 소비하지 않는다. handler=None이면 catch 없는
    /// try-finally 형태.
    Try {
        body: Block,
        catch_pat: Option<Pattern>,
        handler: Option<Block>,
        finally: Option<Block>,
        type_id: TypeId,
        span: Span,
    },
    /// throw expr — 예외 값을 던진다 (LLVM 코드젠용).
    Throw {
        value: Box<Expression>,
        type_id: TypeId,
        span: Span,
    },
    /// 구조체 리터럴 — `Point { x: 1, y: 2 }` (T4/T5). LLVM은 태그 6 맵에
    /// `__struct__` 마커를 심어 표현한다(맵 머신 재사용).
    StructLiteral {
        name: SymbolId,
        fields: Vec<(SymbolId, Expression)>,
        type_id: TypeId,
        span: Span,
    },
    /// enum 변형 생성 — `Color::Rgb(1,2,3)`, `Color::Green`, `Some(x)`,
    /// `None`. AST는 `::`와 `.`를 모두 Field/Method로 표현하므로 desugar가
    /// 수신자/객체가 enum 타입 이름일 때 `Field`/`Method`/`Call`/`Var`를
    /// 이 노드로 재작성한다. `type_name`은 사용자 enum 이름 또는 내장
    /// "Option"/"Result" 심볼.
    EnumConstruct {
        type_name: SymbolId,
        variant: SymbolId,
        args: Vec<Expression>,
        /// true면 호출 괄호 없는 bare 참조(`E::A`, `Some`) — 생성자
        /// "값"을 의미한다(interp의 EnumConstructor). false면 호출
        /// 형태(`E::A(1,2)`, `Some(x)`)로 변형 값을 생성한다.
        bare: bool,
        type_id: TypeId,
        span: Span,
    },
    Error(Span),
}

impl Expression {
    pub fn type_id(&self) -> TypeId {
        match self {
            Expression::Literal { type_id, .. }
            | Expression::Var { type_id, .. }
            | Expression::Binary { type_id, .. }
            | Expression::Unary { type_id, .. }
            | Expression::Call { type_id, .. }
            | Expression::Method { type_id, .. }
            | Expression::Field { type_id, .. }
            | Expression::Index { type_id, .. }
            | Expression::Tuple { type_id, .. }
            | Expression::Array { type_id, .. }
            | Expression::Map { type_id, .. }
            | Expression::If { type_id, .. }
            | Expression::Match { type_id, .. }
            | Expression::Block { type_id, .. }
            | Expression::Lambda { type_id, .. }
            | Expression::Range { type_id, .. }
            | Expression::Try { type_id, .. }
            | Expression::Throw { type_id, .. }
            | Expression::StructLiteral { type_id, .. }
            | Expression::EnumConstruct { type_id, .. } => *type_id,
            Expression::Error(_) => TypeId::ERROR,
        }
    }

    pub fn span(&self) -> Span {
        match self {
            Expression::Literal { span, .. }
            | Expression::Var { span, .. }
            | Expression::Binary { span, .. }
            | Expression::Unary { span, .. }
            | Expression::Call { span, .. }
            | Expression::Method { span, .. }
            | Expression::Field { span, .. }
            | Expression::Index { span, .. }
            | Expression::Tuple { span, .. }
            | Expression::Array { span, .. }
            | Expression::Map { span, .. }
            | Expression::If { span, .. }
            | Expression::Match { span, .. }
            | Expression::Block { span, .. }
            | Expression::Lambda { span, .. }
            | Expression::Range { span, .. }
            | Expression::Try { span, .. }
            | Expression::Throw { span, .. }
            | Expression::StructLiteral { span, .. }
            | Expression::EnumConstruct { span, .. }
            | Expression::Error(span) => *span,
        }
    }

    pub fn is_error(&self) -> bool {
        matches!(self, Expression::Error(_))
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Mod,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    Range,
    RangeInclusive,
    Assign,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
    RemAssign,
}

impl BinOp {
    pub fn is_assignment(&self) -> bool {
        matches!(
            self,
            BinOp::Assign
                | BinOp::AddAssign
                | BinOp::SubAssign
                | BinOp::MulAssign
                | BinOp::DivAssign
                | BinOp::RemAssign
        )
    }

    pub fn is_comparison(&self) -> bool {
        matches!(
            self,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge
        )
    }

    pub fn is_logical(&self) -> bool {
        matches!(self, BinOp::And | BinOp::Or)
    }

    pub fn is_arithmetic(&self) -> bool {
        matches!(
            self,
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem | BinOp::Mod
        )
    }

    pub fn is_bitwise(&self) -> bool {
        matches!(
            self,
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr
        )
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::Mod => "mod",
            BinOp::And => "&&",
            BinOp::Or => "||",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Gt => ">",
            BinOp::Le => "<=",
            BinOp::Ge => ">=",
            BinOp::Range => "..",
            BinOp::RangeInclusive => "..=",
            BinOp::Assign => "=",
            BinOp::AddAssign => "+=",
            BinOp::SubAssign => "-=",
            BinOp::MulAssign => "*=",
            BinOp::DivAssign => "/=",
            BinOp::RemAssign => "%=",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
    Deref,
    Ref,
    RefMut,
}

impl UnOp {
    pub fn as_str(&self) -> &'static str {
        match self {
            UnOp::Neg => "-",
            UnOp::Not => "!",
            UnOp::BitNot => "~",
            UnOp::Deref => "*",
            UnOp::Ref => "&",
            UnOp::RefMut => "&mut",
        }
    }
}

#[derive(Clone, Debug)]
pub struct StructDef {
    pub name: SymbolId,
    pub fields: Vec<FieldDef>,
    pub span: Span,
}

impl StructDef {
    pub fn new(name: SymbolId, fields: Vec<FieldDef>, span: Span) -> Self {
        Self { name, fields, span }
    }

    pub fn field(&self, name: SymbolId) -> Option<&FieldDef> {
        self.fields.iter().find(|f| f.name == name)
    }
}

#[derive(Clone, Debug)]
pub struct FieldDef {
    pub name: SymbolId,
    pub type_id: TypeId,
    pub span: Span,
}

impl FieldDef {
    pub fn new(name: SymbolId, type_id: TypeId, span: Span) -> Self {
        Self {
            name,
            type_id,
            span,
        }
    }
}

#[derive(Clone, Debug)]
pub struct EnumDef {
    pub name: SymbolId,
    pub variants: Vec<VariantDef>,
    pub span: Span,
}

impl EnumDef {
    pub fn new(name: SymbolId, variants: Vec<VariantDef>, span: Span) -> Self {
        Self {
            name,
            variants,
            span,
        }
    }

    pub fn variant(&self, name: SymbolId) -> Option<&VariantDef> {
        self.variants.iter().find(|v| v.name == name)
    }
}

#[derive(Clone, Debug)]
pub struct VariantDef {
    pub name: SymbolId,
    pub fields: Vec<(SymbolId, TypeId)>,
    pub span: Span,
}

impl VariantDef {
    pub fn new(name: SymbolId, fields: Vec<(SymbolId, TypeId)>, span: Span) -> Self {
        Self { name, fields, span }
    }
}

#[derive(Clone, Debug)]
pub struct TraitDef {
    pub name: SymbolId,
    pub methods: Vec<Function>,
    pub span: Span,
}

impl TraitDef {
    pub fn new(name: SymbolId, methods: Vec<Function>, span: Span) -> Self {
        Self {
            name,
            methods,
            span,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ImplDef {
    pub trait_name: Option<SymbolId>,
    pub target: TypeId,
    pub methods: Vec<Function>,
    pub span: Span,
}

impl ImplDef {
    pub fn new(
        trait_name: Option<SymbolId>,
        target: TypeId,
        methods: Vec<Function>,
        span: Span,
    ) -> Self {
        Self {
            trait_name,
            target,
            methods,
            span,
        }
    }

    pub fn is_trait_impl(&self) -> bool {
        self.trait_name.is_some()
    }

    pub fn is_inherent_impl(&self) -> bool {
        self.trait_name.is_none()
    }

    /// Iterate over the method names defined by this impl block.
    pub fn method_names(&self) -> impl Iterator<Item = SymbolId> + '_ {
        self.methods.iter().map(|f| f.name)
    }

    /// Find the function for `method` inside this impl block.
    pub fn find_method(&self, method: SymbolId) -> Option<&Function> {
        self.methods.iter().find(|f| f.name == method)
    }

    /// Index of `method` inside this impl block's method list.
    pub fn find_method_index(&self, method: SymbolId) -> Option<usize> {
        self.methods.iter().position(|f| f.name == method)
    }
}

#[derive(Clone, Debug)]
pub struct Global {
    pub name: SymbolId,
    pub type_id: TypeId,
    pub value: Option<Expression>,
    pub span: Span,
    pub mutable: bool,
}

impl Global {
    pub fn new(name: SymbolId, type_id: TypeId, value: Option<Expression>, span: Span) -> Self {
        Self {
            name,
            type_id,
            value,
            span,
            mutable: false,
        }
    }

    pub fn mutable(mut self) -> Self {
        self.mutable = true;
        self
    }
}

#[derive(Clone, Debug)]
pub struct Attribute {
    pub name: SymbolId,
    pub args: Vec<Expression>,
    pub span: Span,
}

impl Attribute {
    pub fn new(name: SymbolId, args: Vec<Expression>, span: Span) -> Self {
        Self { name, args, span }
    }
}

/// A variable captured by a lambda/closure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capture {
    pub name: SymbolId,
    pub kind: CaptureKind,
}

/// How a lambda captures an outer variable.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CaptureKind {
    /// Captured by value (copy / move into the closure).
    ByValue,
    /// Captured by shared reference.
    ByRef,
    /// Captured by mutable reference.
    ByMutRef,
}

/// A monomorphized generic instantiation recorded at the HIR level.
///
/// For `List[Int64]` the base name is `List` and the type arguments are
/// `[TypeId::INT64]`. Backends can use this table to emit specialized
/// versions of generic containers or functions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenericInstantiation {
    /// Base generic constructor name (e.g. `List`, `Map`, `Option`).
    pub base: String,
    /// Concrete type arguments of the instantiation.
    pub args: Vec<TypeId>,
    /// Span of the instantiation site (zero for types without spans).
    pub span: Span,
}

impl GenericInstantiation {
    pub fn new(base: impl Into<String>, args: Vec<TypeId>, span: Span) -> Self {
        Self {
            base: base.into(),
            args,
            span,
        }
    }

    /// Human-readable mangled name, e.g. `List$Int64`.
    pub fn mangled_name(&self) -> String {
        let mut out = self.base.clone();
        for arg in &self.args {
            out.push('$');
            out.push_str(&type_name(*arg));
        }
        out
    }
}

/// Best-effort readable name for a built-in type id (used in mangled names).
pub fn type_name(ty: TypeId) -> &'static str {
    match ty {
        TypeId::BOOL => "Bool",
        TypeId::INT8 => "Int8",
        TypeId::INT16 => "Int16",
        TypeId::INT32 => "Int32",
        TypeId::INT64 => "Int64",
        TypeId::UINT8 => "UInt8",
        TypeId::UINT16 => "UInt16",
        TypeId::UINT32 => "UInt32",
        TypeId::UINT64 => "UInt64",
        TypeId::FLOAT32 => "Float32",
        TypeId::FLOAT64 => "Float64",
        TypeId::CHAR => "Char",
        TypeId::STRING => "String",
        TypeId::UNIT => "Unit",
        _ => "Opaque",
    }
}

/// HIR 전용 TypeId 상수 헬퍼 — 현재 lower/desugar 경로가 직접 생성자를
/// 쓰므로 참조자가 없다. 향후 type_id 피드백(P3-5) 시 사용 예정.
#[allow(dead_code)]
trait TypeIdExt {
    const ERROR: Self;
}

impl TypeIdExt for TypeId {
    const ERROR: Self = TypeId(u32::MAX);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(start: u32, end: u32) -> Span {
        Span::new(start, end)
    }

    #[test]
    fn test_program_default() {
        let p = Program::default();
        assert_eq!(p.function_count(), 0);
        assert_eq!(p.item_count(), 0);
        assert!(p.structs.is_empty());
        assert!(p.enums.is_empty());
        assert!(p.traits.is_empty());
        assert!(p.impls.is_empty());
        assert!(p.globals.is_empty());
    }

    #[test]
    fn test_program_push_items() {
        let mut p = Program::new();
        p.push_function(Function::new(
            FunctionId::new(0),
            SymbolId::new(0),
            Vec::new(),
            TypeId::UNIT,
            Block::default(),
            s(0, 1),
        ));
        assert_eq!(p.function_count(), 1);
        assert_eq!(p.item_count(), 1);
    }

    #[test]
    fn test_function_id() {
        assert_eq!(FunctionId::new(42).index(), 42);
        assert_eq!(FunctionId::INVALID.index(), u32::MAX);
        assert_eq!(FunctionId::default(), FunctionId(0));
    }

    #[test]
    fn test_function_construction() {
        let f = Function::new(
            FunctionId::new(1),
            SymbolId::new(2),
            vec![Param::new(SymbolId::new(3), TypeId::INT64, s(1, 5))],
            TypeId::INT64,
            Block::default(),
            s(0, 20),
        );
        assert_eq!(f.id, FunctionId(1));
        assert_eq!(f.name, SymbolId(2));
        assert_eq!(f.params.len(), 1);
        assert_eq!(f.return_type, TypeId::INT64);
        assert!(f.attributes.is_empty());
    }

    #[test]
    fn test_function_with_attributes() {
        let attr = Attribute::new(SymbolId::new(10), Vec::new(), s(0, 5));
        let f = Function::new(
            FunctionId::new(0),
            SymbolId::new(0),
            Vec::new(),
            TypeId::UNIT,
            Block::default(),
            s(0, 10),
        )
        .with_attributes(vec![attr]);
        assert_eq!(f.attributes.len(), 1);
    }

    #[test]
    fn test_block() {
        let mut b = Block::new(s(0, 10));
        assert!(b.is_empty());
        b.push(Statement::Break {
            value: None,
            span: s(2, 3),
        });
        assert!(!b.is_empty());
        assert_eq!(b.statements.len(), 1);
    }

    #[test]
    fn test_block_with_expr() {
        let expr = Expression::Literal {
            value: Literal::Unit,
            type_id: TypeId::UNIT,
            span: s(0, 1),
        };
        let b = Block::with_expr(s(0, 5), Vec::new(), expr);
        assert!(b.expr.is_some());
    }

    #[test]
    fn test_block_with_statements() {
        let b = Block::with_statements(
            s(0, 5),
            vec![Statement::Break {
                value: None,
                span: s(1, 2),
            }],
        );
        assert_eq!(b.statements.len(), 1);
        assert!(b.expr.is_none());
    }

    #[test]
    fn test_statement_span() {
        let span = s(1, 5);
        let stmt = Statement::Return { value: None, span };
        assert_eq!(stmt.span(), span);
    }

    #[test]
    fn test_match_arm_construction() {
        let body = Expression::Literal {
            value: Literal::Int(1),
            type_id: TypeId::INT64,
            span: s(0, 1),
        };
        let arm = MatchArm::new(Pattern::Wild(s(0, 1)), body.clone(), s(0, 5));
        assert!(arm.guard.is_none());

        let arm2 = arm.with_guard(body);
        assert!(arm2.guard.is_some());
    }

    #[test]
    fn test_pattern_span() {
        assert_eq!(Pattern::Wild(s(1, 2)).span(), s(1, 2));
        assert_eq!(
            Pattern::Binding {
                name: SymbolId::new(0),
                span: s(3, 4)
            }
            .span(),
            s(3, 4)
        );
    }

    #[test]
    fn test_literal_type() {
        assert_eq!(Literal::Int(0).ty(), TypeId::INT64);
        assert_eq!(Literal::Float(0.0).ty(), TypeId::FLOAT64);
        assert_eq!(Literal::Str(String::new()).ty(), TypeId::STRING);
        assert_eq!(Literal::Char('a').ty(), TypeId::CHAR);
        assert_eq!(Literal::Bool(true).ty(), TypeId::BOOL);
        assert_eq!(Literal::Unit.ty(), TypeId::UNIT);
    }

    #[test]
    fn test_expression_type_id() {
        let e = Expression::Literal {
            value: Literal::Int(42),
            type_id: TypeId::INT64,
            span: s(0, 1),
        };
        assert_eq!(e.type_id(), TypeId::INT64);
        assert_eq!(e.span(), s(0, 1));
    }

    #[test]
    fn test_expression_error() {
        let e = Expression::Error(s(0, 0));
        assert!(e.is_error());
        assert_eq!(e.type_id(), TypeId::ERROR);
    }

    #[test]
    fn test_binop_classification() {
        assert!(BinOp::Assign.is_assignment());
        assert!(BinOp::AddAssign.is_assignment());
        assert!(!BinOp::Add.is_assignment());

        assert!(BinOp::Eq.is_comparison());
        assert!(BinOp::Lt.is_comparison());
        assert!(!BinOp::Add.is_comparison());

        assert!(BinOp::And.is_logical());
        assert!(BinOp::Or.is_logical());
        assert!(!BinOp::Add.is_logical());

        assert!(BinOp::Add.is_arithmetic());
        assert!(BinOp::Mod.is_arithmetic());
        assert!(!BinOp::Eq.is_arithmetic());

        assert!(BinOp::BitAnd.is_bitwise());
        assert!(BinOp::Shl.is_bitwise());
        assert!(!BinOp::Add.is_bitwise());
    }

    #[test]
    fn test_binop_as_str() {
        assert_eq!(BinOp::Add.as_str(), "+");
        assert_eq!(BinOp::Range.as_str(), "..");
        assert_eq!(BinOp::RangeInclusive.as_str(), "..=");
        assert_eq!(BinOp::And.as_str(), "&&");
    }

    #[test]
    fn test_unop_as_str() {
        assert_eq!(UnOp::Neg.as_str(), "-");
        assert_eq!(UnOp::Not.as_str(), "!");
        assert_eq!(UnOp::RefMut.as_str(), "&mut");
    }

    #[test]
    fn test_struct_def() {
        let s = StructDef::new(
            SymbolId::new(0),
            vec![FieldDef::new(SymbolId::new(1), TypeId::INT64, s(0, 5))],
            s(0, 10),
        );
        assert_eq!(s.fields.len(), 1);
        assert!(s.field(SymbolId::new(1)).is_some());
        assert!(s.field(SymbolId::new(99)).is_none());
    }

    #[test]
    fn test_enum_def() {
        let e = EnumDef::new(
            SymbolId::new(0),
            vec![VariantDef::new(
                SymbolId::new(1),
                vec![(SymbolId::new(2), TypeId::INT64)],
                s(0, 5),
            )],
            s(0, 10),
        );
        assert_eq!(e.variants.len(), 1);
        assert!(e.variant(SymbolId::new(1)).is_some());
        assert!(e.variant(SymbolId::new(99)).is_none());
    }

    #[test]
    fn test_impl_def_classification() {
        let inherent = ImplDef::new(None, TypeId::INT64, Vec::new(), s(0, 1));
        assert!(inherent.is_inherent_impl());
        assert!(!inherent.is_trait_impl());

        let trait_impl = ImplDef::new(Some(SymbolId::new(0)), TypeId::INT64, Vec::new(), s(0, 1));
        assert!(trait_impl.is_trait_impl());
        assert!(!trait_impl.is_inherent_impl());
    }

    #[test]
    fn test_global_mutable() {
        let g = Global::new(SymbolId::new(0), TypeId::INT64, None, s(0, 1));
        assert!(!g.mutable);
        let g2 = g.mutable();
        assert!(g2.mutable);
    }

    #[test]
    fn test_attribute() {
        let a = Attribute::new(
            SymbolId::new(0),
            vec![Expression::Literal {
                value: Literal::Str("test".to_string()),
                type_id: TypeId::STRING,
                span: s(0, 5),
            }],
            s(0, 10),
        );
        assert_eq!(a.args.len(), 1);
    }

    #[test]
    fn test_full_program_construction() {
        let mut program = Program::new();

        let main_fn = Function::new(
            FunctionId::new(0),
            SymbolId::new(0),
            vec![Param::new(SymbolId::new(1), TypeId::INT64, s(0, 5))],
            TypeId::INT64,
            Block::with_statements(
                s(0, 50),
                vec![Statement::Return {
                    value: Some(Expression::Var {
                        name: SymbolId::new(1),
                        type_id: TypeId::INT64,
                        span: s(0, 1),
                    }),
                    span: s(0, 50),
                }],
            ),
            s(0, 50),
        );
        program.push_function(main_fn);

        let point = StructDef::new(
            SymbolId::new(10),
            vec![
                FieldDef::new(SymbolId::new(11), TypeId::INT64, s(0, 5)),
                FieldDef::new(SymbolId::new(12), TypeId::INT64, s(6, 11)),
            ],
            s(0, 20),
        );
        program.push_struct(point);

        assert_eq!(program.function_count(), 1);
        assert_eq!(program.structs.len(), 1);
        assert_eq!(program.item_count(), 2);
    }
}
