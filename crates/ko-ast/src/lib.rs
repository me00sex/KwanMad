//! KO Lang AST Definitions
//!
//! Canonical AST for all UDL styles. This is the core data structure
//! that all parsers (regardless of language/syntax) produce.

use ko_span::Span;
use ko_symbol::SymbolId;

pub mod async_desugar;
pub mod lambda_check;

#[derive(Clone, Debug)]
pub struct Program {
    pub items: Vec<Item>,
}

#[derive(Clone, Debug)]
pub enum Item {
    Function(Function),
    Struct(Struct),
    Enum(Enum),
    Trait(Trait),
    Impl(Impl),
    Use(Use),
    Const(Const),
    Static(Static),
    TypeAlias(TypeAlias),
}

#[derive(Clone, Debug)]
pub struct Function {
    pub id: FunctionId,
    pub name: SymbolId,
    pub generics: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub return_type: Option<P<Type>>,
    pub body: Block,
    pub attributes: Vec<Attribute>,
    /// `async fn` — 현재 백엔드는 eager 의미론으로 실행한다
    /// (await는 내부 식을 즉시 평가; 실제 스케줄링은 미구현).
    pub is_async: bool,
    pub span: Span,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct FunctionId(pub u32);

#[derive(Clone, Debug)]
pub struct Param {
    pub name: SymbolId,
    pub ty: P<Type>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct GenericParam {
    pub name: SymbolId,
    pub bounds: Vec<TypeBound>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum TypeBound {
    Trait(SymbolId),
    Lifetime(Lifetime),
}

#[derive(Clone, Debug)]
pub struct Lifetime {
    pub name: SymbolId,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Let(LetStmt),
    Expr(P<Expr>),
    Return(Option<P<Expr>>),
    Break,
    Continue,
    While(WhileStmt),
    For(ForStmt),
    Loop(LoopStmt),
    If(IfStmt),
    Match(MatchStmt),
}

#[derive(Clone, Debug)]
pub struct LetStmt {
    pub name: SymbolId,
    pub ty: Option<P<Type>>,
    pub value: P<Expr>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct WhileStmt {
    pub condition: P<Expr>,
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct ForStmt {
    pub variable: SymbolId,
    pub iterable: P<Expr>,
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct LoopStmt {
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct IfStmt {
    pub condition: P<Expr>,
    pub then_branch: Block,
    pub else_branch: Option<StmtOrBlock>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum StmtOrBlock {
    Stmt(Box<Stmt>),
    Block(Block),
}

#[derive(Clone, Debug)]
pub struct MatchStmt {
    pub expr: P<Expr>,
    pub arms: Vec<MatchArm>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct MatchArm {
    pub pattern: Pat,
    pub body: P<Expr>,
    pub guard: Option<P<Expr>>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Pat {
    Wild,
    Lit(P<Expr>),
    Ident {
        name: SymbolId,
        inner: Option<Box<Pat>>,
    },
    Tuple(Vec<Pat>),
    TupleStruct {
        path: SymbolId,
        fields: Vec<Pat>,
    },
    Range {
        lo: P<Expr>,
        hi: P<Expr>,
        inclusive: bool,
    },
    Or(Vec<Pat>),
    Rest,
}

#[derive(Clone, Debug)]
pub enum Expr {
    Literal(Lit),
    Path(Path),
    Binary {
        left: P<Expr>,
        op: BinOp,
        right: P<Expr>,
    },
    Unary {
        op: UnOp,
        operand: P<Expr>,
    },
    Call {
        func: P<Expr>,
        args: Vec<P<Expr>>,
    },
    MethodCall {
        object: P<Expr>,
        method: SymbolId,
        args: Vec<P<Expr>>,
    },
    Index {
        object: P<Expr>,
        index: P<Expr>,
    },
    Field {
        object: P<Expr>,
        field: SymbolId,
    },
    Range {
        start: Option<P<Expr>>,
        end: Option<P<Expr>>,
        inclusive: bool,
    },
    Assign {
        target: P<Expr>,
        value: P<Expr>,
    },
    AssignOp {
        op: BinOp,
        target: P<Expr>,
        value: P<Expr>,
    },
    Block(Block),
    If(IfExpr),
    Match(MatchExpr),
    Loop(LoopExpr),
    While(WhileExpr),
    For(ForExpr),
    Break(Option<P<Expr>>),
    Continue,
    Return(Option<P<Expr>>),
    CallBlock {
        call: P<Expr>,
        body: Block,
    },
    Pipe {
        left: P<Expr>,
        right: P<Expr>,
    },
    /// try { body } catch name { handler } finally { fin } — handler 안에서
    /// catch 이름이 감지된 오류 값으로 바인딩된다. catch 없이 finally만
    /// 오는 형태(`try { } finally { }`)도 허용한다 — handler=None.
    /// finally는 정상 완료·catch 완료·예외 전파·break/continue/return
    /// 모든 경로에서 실행된다(미지원이던 TODO, 계획서 §11 해소).
    Try {
        body: Block,
        catch_pat: Option<Pat>,
        handler: Option<Block>,
        finally: Option<Block>,
        span: Span,
    },
    /// throw expr — ControlFlow::Throw로 전파된다.
    Throw {
        value: P<Expr>,
        span: Span,
    },
    Array(Vec<P<Expr>>),
    Tuple(Vec<P<Expr>>),
    Map(Vec<(P<Expr>, P<Expr>)>),
    /// 구조체 리터럴 — `Point { x: 1, y: 2 }`. 타입 이름은 SymbolId로
    /// intern되며, 런타임은 등록된 구조체 선언의 필드 순서대로 값을
    /// 받아 구조체 값을 만든다(런타임 타입 검사는 이름 기반 근사).
    StructLiteral {
        name: SymbolId,
        fields: Vec<(SymbolId, P<Expr>)>,
        span: Span,
    },
    Lambda(Lambda),
    /// `await expr` — eager 백엔드에서는 내부 식의 값 그대로다.
    Await {
        expr: P<Expr>,
        span: Span,
    },
    Paren(P<Expr>),
    Error,
}

pub type P<T> = Box<T>;

impl Expr {
    pub fn span(&self) -> Span {
        match self {
            Expr::Literal(l) => l.span,
            Expr::Path(p) => p.span,
            Expr::Binary { left, .. } => left.span(),
            Expr::Unary { operand, .. } => operand.span(),
            Expr::Call { func, .. } => func.span(),
            Expr::MethodCall { object, .. } => object.span(),
            Expr::Field { object, .. } => object.span(),
            Expr::Index { object, .. } => object.span(),
            Expr::Range { .. } => Span::zero(),
            Expr::Assign { target, .. } => target.span(),
            Expr::AssignOp { target, .. } => target.span(),
            Expr::Block(b) => b.span,
            Expr::If(i) => i.span,
            Expr::Match(m) => m.span,
            Expr::Loop(l) => l.span,
            Expr::While(w) => w.span,
            Expr::For(f) => f.span,
            Expr::Break(_) => Span::zero(),
            Expr::Continue => Span::zero(),
            Expr::Return(_) => Span::zero(),
            Expr::CallBlock { body, .. } => body.span,
            Expr::Pipe { left, .. } => left.span(),
            Expr::Try { span, .. } => *span,
            Expr::Throw { span, .. } => *span,
            Expr::Array(_) => Span::zero(),
            Expr::Tuple(_) => Span::zero(),
            Expr::Map(_) => Span::zero(),
            Expr::StructLiteral { span, .. } => *span,
            Expr::Lambda(l) => l.span,
            Expr::Await { span, .. } => *span,
            Expr::Paren(e) => e.span(),
            Expr::Error => Span::zero(),
        }
    }
}

impl Stmt {
    pub fn span(&self) -> Span {
        match self {
            Stmt::Let(s) => s.span,
            Stmt::Expr(e) => e.span(),
            Stmt::Return(e) => e.as_ref().map(|x| x.span()).unwrap_or(Span::zero()),
            Stmt::Break => Span::zero(),
            Stmt::Continue => Span::zero(),
            Stmt::While(w) => w.span,
            Stmt::For(f) => f.span,
            Stmt::Loop(l) => l.span,
            Stmt::If(i) => i.span,
            Stmt::Match(m) => m.span,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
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

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LitKind {
    Int(i64),
    Float(f64),
    Str(String),
    Char(char),
    Bool(bool),
    Unit,
}

#[derive(Clone, Debug)]
pub struct Lit {
    pub value: LitKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Path {
    pub segments: Vec<PathSegment>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct PathSegment {
    pub name: SymbolId,
    pub generic_args: Vec<P<Type>>,
}

#[derive(Clone, Debug)]
pub struct IfExpr {
    pub condition: P<Expr>,
    pub then_branch: Block,
    pub else_branch: Option<P<Expr>>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct MatchExpr {
    pub expr: P<Expr>,
    pub arms: Vec<MatchArm>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct LoopExpr {
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct WhileExpr {
    pub condition: P<Expr>,
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct ForExpr {
    pub variable: SymbolId,
    pub iterable: P<Expr>,
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Lambda {
    pub params: Vec<(SymbolId, Option<P<Type>>)>,
    pub return_type: Option<P<Type>>,
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Unit,
    Bool,
    Int8,
    Int16,
    Int32,
    Int64,
    Int128,
    UInt8,
    UInt16,
    UInt32,
    UInt64,
    UInt128,
    Float32,
    Float64,
    Float128,
    Char,
    String,
    Bytes,
    Array(P<Type>, usize),
    Slice(P<Type>),
    List(P<Type>),
    Map(P<Type>, P<Type>),
    Set(P<Type>),
    Tuple(Vec<Type>),
    Option(P<Type>),
    Result(P<Type>, P<Type>),
    Ref(P<Type>, bool),
    Func(Vec<Type>, Box<Type>),
    Named(SymbolId),
    Generic(SymbolId),
}

#[derive(Clone, Debug)]
pub struct Struct {
    pub name: SymbolId,
    pub fields: Vec<StructField>,
    pub generics: Vec<GenericParam>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct StructField {
    pub name: SymbolId,
    pub ty: P<Type>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Enum {
    pub name: SymbolId,
    pub variants: Vec<Variant>,
    pub generics: Vec<GenericParam>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Variant {
    pub name: SymbolId,
    pub fields: Vec<(SymbolId, P<Type>)>,
    /// unnamed 필드일 때 `true` — `Rgb(Int, Int, Int)`처럼 이름 없이 타입만 있는 경우.
    pub fields_unnamed: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Trait {
    pub name: SymbolId,
    pub items: Vec<TraitItem>,
    pub generics: Vec<GenericParam>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum TraitItem {
    Function {
        name: SymbolId,
        sig: Function,
    },
    Constant {
        name: SymbolId,
        ty: P<Type>,
        value: P<Expr>,
    },
}

#[derive(Clone, Debug)]
pub struct Impl {
    pub trait_name: Option<SymbolId>,
    pub type_name: SymbolId,
    pub items: Vec<Item>,
    pub generics: Vec<GenericParam>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Use {
    pub path: Path,
    pub alias: Option<SymbolId>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Const {
    pub name: SymbolId,
    pub ty: P<Type>,
    pub value: P<Expr>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Static {
    pub name: SymbolId,
    pub ty: P<Type>,
    pub value: Option<P<Expr>>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct TypeAlias {
    pub name: SymbolId,
    pub ty: P<Type>,
    pub generics: Vec<GenericParam>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Attribute {
    pub name: SymbolId,
    pub args: Vec<P<Expr>>,
    pub span: Span,
}
