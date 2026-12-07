//! Co lang MIR (Mid-level Intermediate Representation)
//!
//! **Status: experimental.** MIR is produced by `co mir` (dump), consumed
//! by analysis passes ([`ssa`], [`drop_glue`]), and lowered to bytecode by
//! `co-bytecode`'s `compile_mir` module — `co run --backend mir` executes
//! programs through this path (AST → HIR → MIR → bytecode → co-vm).
//! Global reads lower to `Constant::Symbol` operands and writes to
//! [`Statement::StoreGlobal`] (bare `G = v` or projected `L[i] = v` /
//! `S.f = v`); all initializers — literal or computed — run inside the
//! synthesized `<global_init>` function (`MirProgram::global_init`)
//! in declaration order. Remaining fail-closed gaps:
//! `Rvalue::Discriminant`/`Len` (not produced by the lowering).
//!
//! MIR is in SSA form with explicit basic blocks. Lowered from HIR.
//! Function references are represented by `Constant::Function(SymbolId)` until
//! MIR gains an explicit function-item operand.
//!
//! Optimization/analysis passes live in submodules:
//! - [`ssa`] — per-block SSA versioning (documented limitation: no φ nodes),
//! - [`drop_glue`] — insertion of `Statement::Drop` markers for owned values
//!   at scope exit (before `Return`/`Unreachable` terminators).

pub mod drop_glue;
pub mod lower;
pub mod ssa;

pub use co_hir::CaptureKind;
use co_span::Span;
use co_symbol::SymbolId;
use co_type::TypeId;
use std::fmt;

#[derive(Clone, Debug, Default)]
pub struct MirProgram {
    pub functions: Vec<MirFunction>,
    pub globals: Vec<MirGlobal>,
    /// HIR enum 정의 — 백엔드가 스크립트 프롤로그에서 enum 타입을
    /// 런타임 등록(NewEnumType 상당)할 때 필요하다. 분석 패스는
    /// 참조하지 않는다.
    pub enums: Vec<co_hir::EnumDef>,
    /// 합성 `<global_init>` 함수의 `functions` 인덱스 — 모든 전역의
    /// 초기화를 선언 순서대로 `StoreGlobal`로 실행한다. 전역이
    /// 없으면 `None`.
    pub global_init: Option<u32>,
}

/// An HIR operation that the current MIR lowering cannot represent faithfully.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirLowerError {
    pub span: Span,
    pub message: String,
}

impl MirLowerError {
    pub fn new(span: Span, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
        }
    }
}

impl fmt::Display for MirLowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "MIR lowering error at {}..{}: {}",
            self.span.start, self.span.end, self.message
        )
    }
}

impl std::error::Error for MirLowerError {}

#[derive(Clone, Debug)]
pub struct MirFunction {
    pub name: SymbolId,
    pub params: Vec<Local>,
    pub locals: Vec<Local>,
    pub blocks: Vec<BasicBlock>,
    pub entry: BlockId,
    pub return_type: TypeId,
    pub span: Span,
    /// try/catch 핸들러 테이블. 각 블록의 `handler` 필드가 자신을 감싸는
    /// 가장 안쪽 핸들러 인덱스를 가리키며, `Terminator::Throw`는 그
    /// 핸들러의 `handler_block`으로 unwind한다.
    pub handlers: Vec<TryHandler>,
    /// `async fn` — VM proto의 is_async에 대응. 호출 시 Task를
    /// 만들고 본문을 지연 실행한다.
    pub is_async: bool,
    /// 람다 합성 함수의 캡처 파라미터 수 — 선행 `params[..n]`이
    /// 캡처다. 일반 함수는 0. 캡처-우선 호출 규약을 VM upvalue
    /// 모델에 연결할 때 백엔드가 이 값을 사용한다.
    pub capture_params: u32,
    /// 런타임 linkage 이름 — impl 메서드는 `Type::method` 형태
    /// (VM의 MethodCall 폴백이 proto.name으로 조회). 최상위 함수와
    /// 람다는 None — 최상위는 `name` 심볼로, 람다는 호출 불가.
    pub export_name: Option<String>,
}

/// try 표현식 하나의 핸들러 기록.
#[derive(Clone, Debug)]
pub struct TryHandler {
    /// catch 절로 진입하는 블록. 진입 시 `catch_local`(있으면)이 던져진
    /// 값을 담고 시작한다 — landingpad 결과와 같은 규약.
    pub handler_block: BlockId,
    /// `catch e` 바인딩 지역. `catch _`/패턴 없음이면 None.
    pub catch_local: Option<LocalId>,
    pub span: Span,
}

impl MirFunction {
    pub fn new(name: SymbolId, return_type: TypeId, span: Span) -> Self {
        Self {
            name,
            params: Vec::new(),
            locals: Vec::new(),
            blocks: Vec::new(),
            entry: BlockId::default(),
            return_type,
            span,
            handlers: Vec::new(),
            is_async: false,
            capture_params: 0,
            export_name: None,
        }
    }

    pub fn block(&self, id: BlockId) -> Option<&BasicBlock> {
        self.blocks.iter().find(|b| b.id == id)
    }

    pub fn block_mut(&mut self, id: BlockId) -> Option<&mut BasicBlock> {
        self.blocks.iter_mut().find(|b| b.id == id)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct LocalId(pub u32);

impl LocalId {
    pub const ZERO: Self = LocalId(0);
}

impl std::fmt::Display for LocalId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "_{}", self.0)
    }
}

#[derive(Clone, Debug)]
pub struct Local {
    pub id: LocalId,
    pub name: Option<SymbolId>,
    pub type_id: TypeId,
    pub mutable: bool,
}

impl Local {
    pub fn new(id: LocalId, type_id: TypeId) -> Self {
        Self {
            id,
            name: None,
            type_id,
            mutable: false,
        }
    }

    pub fn with_name(mut self, name: SymbolId) -> Self {
        self.name = Some(name);
        self
    }

    pub fn mutable(mut self) -> Self {
        self.mutable = true;
        self
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct BlockId(pub u32);

impl BlockId {
    pub const ZERO: Self = BlockId(0);
}

impl std::fmt::Display for BlockId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "bb{}", self.0)
    }
}

#[derive(Clone, Debug)]
pub struct BasicBlock {
    pub id: BlockId,
    pub statements: Vec<Statement>,
    pub terminator: Terminator,
    pub span: Span,
    /// 이 블록을 감싸는 가장 안쪽 try 핸들러의 인덱스
    /// (`MirFunction::handlers` 기준). 없으면 None.
    pub handler: Option<u32>,
}

impl BasicBlock {
    pub fn new(id: BlockId) -> Self {
        Self {
            id,
            statements: Vec::new(),
            terminator: Terminator::Unreachable(Span::zero()),
            span: Span::zero(),
            handler: None,
        }
    }

    pub fn push(&mut self, stmt: Statement) {
        self.statements.push(stmt);
    }

    pub fn set_terminator(&mut self, term: Terminator) {
        self.terminator = term;
    }
}

#[derive(Clone, Debug)]
pub enum Statement {
    Assign {
        dst: Place,
        rvalue: Rvalue,
        span: Span,
    },
    /// `name = rvalue` — 대입 대상이 지역이 아닌 프로그램 전역.
    /// 전역은 `Place`로 표현할 수 없으므로(심볼 기반) 별도 문장이다.
    /// `projections`가 비어 있으면(`G = v`) 백엔드는 이름 있는 전역
    /// 저장(bytecode: `DefineGlobal`)을, 비어 있지 않으면(`L[i] = v`,
    /// `S.f = v`) 전역 객체 위의 프로젝션 저장을 방출한다 — 컬렉션은
    /// 힙 객체라 제자리 변경이 전역에 그대로 반영된다.
    StoreGlobal {
        name: SymbolId,
        projections: Vec<Projection>,
        rvalue: Rvalue,
        span: Span,
    },
    Drop {
        place: Place,
        span: Span,
    },
    StorageLive(LocalId, Span),
    StorageDead(LocalId, Span),
    Nop(Span),
}

impl Statement {
    pub fn span(&self) -> Span {
        match self {
            Statement::Assign { span, .. }
            | Statement::StoreGlobal { span, .. }
            | Statement::Drop { span, .. }
            | Statement::StorageLive(_, span)
            | Statement::StorageDead(_, span)
            | Statement::Nop(span) => *span,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Rvalue {
    Use(Operand),
    BinaryOp {
        op: BinOp,
        lhs: Operand,
        rhs: Operand,
    },
    UnaryOp {
        op: UnOp,
        operand: Operand,
    },
    Aggregate {
        kind: AggregateKind,
        operands: Vec<Operand>,
    },
    Cast {
        operand: Operand,
        target: TypeId,
    },
    Ref {
        place: Place,
        mutable: bool,
    },
    Discriminant(Place),
    /// enum 변형 검사 — `place`의 값이 `variant` 이름·`arity` 필드 수의
    /// 변형이면 true. 백엔드는 CheckVariant 상당 opcode로 내린다.
    /// (Discriminant+정수 비교의 간접 인코딩 대신 직접 표현한다.)
    IsVariant {
        place: Place,
        variant: SymbolId,
        arity: u8,
    },
    Len(Place),
    /// 클로저 생성 — `function`은 `MirProgram::functions` 안 합성 람다
    /// 함수의 인덱스이고, `captures`는 생성 시점에 평가된 캡처 값들이다.
    /// 호출 규약: 캡처가 선행 파라미터로 합성 함수에 전달된다.
    Closure {
        function: u32,
        captures: Vec<ClosureCapture>,
    },
}

/// 클로저 캡처 하나 — 값 피연산자와 HIR 캡처 방식.
#[derive(Clone, Debug)]
pub struct ClosureCapture {
    pub operand: Operand,
    pub kind: CaptureKind,
}

impl Rvalue {
    pub fn uses_place(&self, target: LocalId) -> bool {
        match self {
            Rvalue::Use(op) => op.uses_place(target),
            Rvalue::BinaryOp { lhs, rhs, .. } => lhs.uses_place(target) || rhs.uses_place(target),
            Rvalue::UnaryOp { operand, .. } => operand.uses_place(target),
            Rvalue::Aggregate { operands, .. } => operands.iter().any(|o| o.uses_place(target)),
            Rvalue::Cast { operand, .. } => operand.uses_place(target),
            Rvalue::Ref { place, .. } | Rvalue::Discriminant(place) | Rvalue::Len(place) => {
                place.local == target
            }
            Rvalue::IsVariant { place, .. } => place.local == target,
            Rvalue::Closure { captures, .. } => {
                captures.iter().any(|c| c.operand.uses_place(target))
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum Operand {
    Copy(Place),
    Move(Place),
    Constant(Constant),
}

impl Operand {
    pub fn uses_place(&self, target: LocalId) -> bool {
        match self {
            Operand::Copy(p) | Operand::Move(p) => p.local == target,
            Operand::Constant(_) => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Place {
    pub local: LocalId,
    pub projections: Vec<Projection>,
}

impl Place {
    pub fn local(l: LocalId) -> Self {
        Place {
            local: l,
            projections: vec![],
        }
    }

    pub fn field(self, name: SymbolId) -> Self {
        let mut p = self;
        p.projections.push(Projection::Field(name));
        p
    }

    pub fn index(self, idx: Operand) -> Self {
        let mut p = self;
        p.projections.push(Projection::Index(idx));
        p
    }

    pub fn deref(self) -> Self {
        let mut p = self;
        p.projections.push(Projection::Deref);
        p
    }

    pub fn downcast(self, variant: SymbolId) -> Self {
        let mut p = self;
        p.projections.push(Projection::Downcast(variant));
        p
    }

    pub fn projection_count(&self) -> usize {
        self.projections.len()
    }
}

#[derive(Clone, Debug)]
pub enum Projection {
    Field(SymbolId),
    Index(Operand),
    Deref,
    Downcast(SymbolId),
}

#[derive(Clone, Debug)]
pub enum AggregateKind {
    Tuple,
    Array,
    Struct(SymbolId),
    /// Enum variant construction — `operands`는 위치 인자(필드 값)들.
    /// 타입명/변형명은 심볼로 kind에 보존한다(Struct의 필드명 심볼
    /// 인코딩과 달리 operands는 순수 값만 담는다).
    Enum {
        type_name: SymbolId,
        variant: SymbolId,
    },
    List,
    Map,
    /// Range value `start..end` / `start..=end`. `operands` is
    /// `[start, end, inclusive]`; a missing bound is `Constant::Null`.
    Range,
}

#[derive(Clone, Debug)]
pub enum Constant {
    Int {
        value: i64,
        type_id: TypeId,
    },
    Float {
        value: f64,
        type_id: TypeId,
    },
    Str(String),
    Char(char),
    Bool(bool),
    Unit,
    Null,
    /// 이름 기반 함수/전역 참조 — 심볼 이름으로 해석되는 지연 바인딩 callee.
    /// 최상위 함수로 확인되면 lowering 시 [`Constant::FuncRef`]로
    /// 승격되고, 나머지(전역·빌트인 이름)는 이름 해석에 맡긴다.
    Function(SymbolId),
    /// `MirProgram::functions` 인덱스로 직접 참조되는 함수 —
    /// impl 메서드(`Type::method` linkage)와 확인된 최상위 함수가
    /// 쓴다. 이름 중복·별칭 문제 없이 정확한 함수를 가리킨다.
    FuncRef(u32),
    /// 내장 메서드 호출 표시 — `lower_method_call`이 impl 미해석
    /// (빌트인) 호출에 사용한다. `Terminator::Call`의 func 위치에만
    /// 오며, 첫 인자가 수신자다. 백엔드는 MethodCall 계열 opcode로
    /// 내리고 일반 Call과 구분해야 한다(수신자 clone/Path 규약).
    Method(SymbolId),
    Symbol(SymbolId),
}

impl Constant {
    pub fn int(value: i64, type_id: TypeId) -> Self {
        Constant::Int { value, type_id }
    }

    pub fn float(value: f64, type_id: TypeId) -> Self {
        Constant::Float { value, type_id }
    }

    pub fn str(s: impl Into<String>) -> Self {
        Constant::Str(s.into())
    }

    pub fn bool_(b: bool) -> Self {
        Constant::Bool(b)
    }
}

#[derive(Clone, Debug)]
pub enum Terminator {
    Return {
        value: Option<Operand>,
        span: Span,
    },
    Goto {
        target: BlockId,
        span: Span,
    },
    SwitchInt {
        value: Operand,
        branches: Vec<(i64, BlockId)>,
        default: BlockId,
        span: Span,
    },
    Branch {
        condition: Operand,
        true_block: BlockId,
        false_block: BlockId,
        span: Span,
    },
    Call {
        func: Operand,
        args: Vec<Operand>,
        destination: Place,
        target: BlockId,
        span: Span,
    },
    /// `throw value` — unwinds to the nearest enclosing handler. MIR has no
    /// landing-pad edges yet, so try/catch blocks still fail closed; a bare
    /// throw is represented faithfully as a terminator.
    Throw {
        value: Operand,
        span: Span,
    },
    /// `for x in it { ... }` — 컬렉션 for-in의 반복자 프리미티브.
    /// `iter`는 평가된 이터러블 값(Operand::Copy 권장 — 인터프리터의
    /// iter_to_vec 스냅샷 의미론상 루프 후에도 원본 바인딩이 살아있다),
    /// 다음 원소를 `elem` place에 쓰고 `has_next` 블록(루프 본문 진입)으로
    /// 진행, 소진 시 `done`으로 빠진다. 분석 전용 MIR이라 실제 반복자
    /// 상태는 모델링하지 않는다.
    IterNext {
        iter: Operand,
        elem: Place,
        has_next: BlockId,
        done: BlockId,
        span: Span,
    },
    Unreachable(Span),
}

impl Terminator {
    pub fn span(&self) -> Span {
        match self {
            Terminator::Return { span: s, .. }
            | Terminator::Goto { span: s, .. }
            | Terminator::SwitchInt { span: s, .. }
            | Terminator::Branch { span: s, .. }
            | Terminator::Call { span: s, .. }
            | Terminator::Throw { span: s, .. }
            | Terminator::IterNext { span: s, .. }
            | Terminator::Unreachable(s) => *s,
        }
    }

    pub fn successors(&self) -> Vec<BlockId> {
        match self {
            Terminator::Return { .. } | Terminator::Throw { .. } | Terminator::Unreachable(_) => {
                Vec::new()
            }
            Terminator::Goto { target, .. } => vec![*target],
            Terminator::SwitchInt {
                branches, default, ..
            } => {
                let mut v: Vec<BlockId> = branches.iter().map(|(_, b)| *b).collect();
                v.push(*default);
                v
            }
            Terminator::Branch {
                true_block,
                false_block,
                ..
            } => {
                vec![*true_block, *false_block]
            }
            Terminator::Call { target, .. } => vec![*target],
            Terminator::IterNext { has_next, done, .. } => vec![*has_next, *done],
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
}

impl BinOp {
    pub fn is_comparison(&self) -> bool {
        matches!(
            self,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge
        )
    }

    pub fn is_arithmetic(&self) -> bool {
        matches!(
            self,
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem
        )
    }

    pub fn is_bitwise(&self) -> bool {
        matches!(
            self,
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr
        )
    }

    pub fn is_logical(&self) -> bool {
        matches!(self, BinOp::And | BinOp::Or)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Clone, Debug)]
pub struct MirGlobal {
    pub name: SymbolId,
    pub type_id: TypeId,
    pub initializer: Option<Constant>,
    pub mutable: bool,
    pub span: Span,
}

impl MirGlobal {
    pub fn new(name: SymbolId, type_id: TypeId, span: Span) -> Self {
        Self {
            name,
            type_id,
            initializer: None,
            mutable: false,
            span,
        }
    }

    pub fn with_initializer(mut self, init: Constant) -> Self {
        self.initializer = Some(init);
        self
    }

    pub fn mutable(mut self) -> Self {
        self.mutable = true;
        self
    }
}

impl Default for BasicBlock {
    fn default() -> Self {
        Self {
            id: BlockId::default(),
            statements: vec![],
            terminator: Terminator::Unreachable(Span::zero()),
            span: Span::zero(),
            handler: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_span() -> Span {
        Span::zero()
    }

    fn dummy_type() -> TypeId {
        TypeId::new(u32::MAX)
    }

    #[test]
    fn test_mir_program_default() {
        let p = MirProgram::default();
        assert!(p.functions.is_empty());
        assert!(p.globals.is_empty());
    }

    #[test]
    fn test_mir_function_new() {
        let f = MirFunction::new(SymbolId::INVALID, dummy_type(), dummy_span());
        assert!(f.params.is_empty());
        assert!(f.locals.is_empty());
        assert!(f.blocks.is_empty());
        assert_eq!(f.entry, BlockId::ZERO);
    }

    #[test]
    fn test_block_id_display() {
        assert_eq!(BlockId(0).to_string(), "bb0");
        assert_eq!(BlockId(42).to_string(), "bb42");
    }

    #[test]
    fn test_local_id_display() {
        assert_eq!(LocalId(0).to_string(), "_0");
        assert_eq!(LocalId(7).to_string(), "_7");
    }

    #[test]
    fn test_block_id_default() {
        assert_eq!(BlockId::default(), BlockId(0));
    }

    #[test]
    fn test_basic_block_new() {
        let bb = BasicBlock::new(BlockId(1));
        assert_eq!(bb.id, BlockId(1));
        assert!(bb.statements.is_empty());
        matches!(bb.terminator, Terminator::Unreachable(_));
    }

    #[test]
    fn test_basic_block_default() {
        let bb = BasicBlock::default();
        assert_eq!(bb.id, BlockId::ZERO);
    }

    #[test]
    fn test_basic_block_push() {
        let mut bb = BasicBlock::new(BlockId(0));
        bb.push(Statement::Nop(dummy_span()));
        assert_eq!(bb.statements.len(), 1);
    }

    #[test]
    fn test_local_builder() {
        let l = Local::new(LocalId(1), dummy_type())
            .with_name(SymbolId::INVALID)
            .mutable();
        assert_eq!(l.id, LocalId(1));
        assert_eq!(l.name, Some(SymbolId::INVALID));
        assert!(l.mutable);
    }

    #[test]
    fn test_place_local() {
        let p = Place::local(LocalId(2));
        assert_eq!(p.local, LocalId(2));
        assert!(p.projections.is_empty());
    }

    #[test]
    fn test_place_field_chain() {
        let p = Place::local(LocalId(0))
            .field(SymbolId::INVALID)
            .index(Operand::Constant(Constant::int(0, dummy_type())));
        assert_eq!(p.projection_count(), 2);
    }

    #[test]
    fn test_place_deref_downcast() {
        let p = Place::local(LocalId(0)).deref().downcast(SymbolId::INVALID);
        assert_eq!(p.projection_count(), 2);
        assert!(matches!(p.projections[0], Projection::Deref));
        assert!(matches!(p.projections[1], Projection::Downcast(_)));
    }

    #[test]
    fn test_constant_builders() {
        let _ = Constant::int(5, dummy_type());
        let _ = Constant::float(1.5, dummy_type());
        let _ = Constant::str("hello");
        let _ = Constant::bool_(true);
        assert!(matches!(Constant::Unit, Constant::Unit));
        assert!(matches!(Constant::Null, Constant::Null));
        assert!(matches!(
            Constant::Function(SymbolId::INVALID),
            Constant::Function(_)
        ));
        assert!(matches!(
            Constant::Symbol(SymbolId::INVALID),
            Constant::Symbol(_)
        ));
    }

    #[test]
    fn test_terminator_successors() {
        let t1 = Terminator::Return {
            value: None,
            span: dummy_span(),
        };
        assert!(t1.successors().is_empty());

        let t2 = Terminator::Goto {
            target: BlockId(1),
            span: dummy_span(),
        };
        assert_eq!(t2.successors(), vec![BlockId(1)]);

        let t3 = Terminator::SwitchInt {
            value: Operand::Constant(Constant::int(0, dummy_type())),
            branches: vec![(1, BlockId(2)), (2, BlockId(3))],
            default: BlockId(4),
            span: dummy_span(),
        };
        assert_eq!(t3.successors().len(), 3);

        let t4 = Terminator::Branch {
            condition: Operand::Constant(Constant::bool_(true)),
            true_block: BlockId(5),
            false_block: BlockId(6),
            span: dummy_span(),
        };
        assert_eq!(t4.successors(), vec![BlockId(5), BlockId(6)]);

        let t5 = Terminator::Call {
            func: Operand::Constant(Constant::Unit),
            args: vec![],
            destination: Place::local(LocalId(0)),
            target: BlockId(7),
            span: dummy_span(),
        };
        assert_eq!(t5.successors(), vec![BlockId(7)]);

        let t6 = Terminator::Unreachable(dummy_span());
        assert!(t6.successors().is_empty());
    }

    #[test]
    fn test_terminator_span() {
        let t = Terminator::Return {
            value: None,
            span: dummy_span(),
        };
        assert_eq!(t.span(), dummy_span());
    }

    #[test]
    fn test_binop_categories() {
        assert!(BinOp::Add.is_arithmetic());
        assert!(!BinOp::Add.is_comparison());
        assert!(BinOp::Eq.is_comparison());
        assert!(!BinOp::Eq.is_arithmetic());
        assert!(BinOp::BitAnd.is_bitwise());
        assert!(!BinOp::BitAnd.is_logical());
        assert!(BinOp::And.is_logical());
        assert!(!BinOp::And.is_bitwise());
    }

    #[test]
    fn test_statement_span() {
        let s1 = Statement::Nop(dummy_span());
        assert_eq!(s1.span(), dummy_span());

        let s2 = Statement::StorageLive(LocalId(0), dummy_span());
        assert_eq!(s2.span(), dummy_span());

        let s3 = Statement::StorageDead(LocalId(0), dummy_span());
        assert_eq!(s3.span(), dummy_span());
    }

    #[test]
    fn test_rvalue_uses_place() {
        let place = Place::local(LocalId(1));
        let other = Place::local(LocalId(2));

        let r = Rvalue::Use(Operand::Copy(place.clone()));
        assert!(r.uses_place(LocalId(1)));
        assert!(!r.uses_place(LocalId(2)));

        let r = Rvalue::BinaryOp {
            op: BinOp::Add,
            lhs: Operand::Copy(place.clone()),
            rhs: Operand::Move(other.clone()),
        };
        assert!(r.uses_place(LocalId(1)));
        assert!(r.uses_place(LocalId(2)));

        let r = Rvalue::UnaryOp {
            op: UnOp::Neg,
            operand: Operand::Copy(other.clone()),
        };
        assert!(r.uses_place(LocalId(2)));

        let r = Rvalue::Aggregate {
            kind: AggregateKind::Tuple,
            operands: vec![Operand::Copy(place.clone()), Operand::Copy(other.clone())],
        };
        assert!(r.uses_place(LocalId(1)));
        assert!(r.uses_place(LocalId(2)));

        let r = Rvalue::Cast {
            operand: Operand::Move(place.clone()),
            target: dummy_type(),
        };
        assert!(r.uses_place(LocalId(1)));

        let r = Rvalue::Ref {
            place: place.clone(),
            mutable: false,
        };
        assert!(r.uses_place(LocalId(1)));

        let r = Rvalue::Discriminant(place.clone());
        assert!(r.uses_place(LocalId(1)));

        let r = Rvalue::Len(place.clone());
        assert!(r.uses_place(LocalId(1)));
    }

    #[test]
    fn test_operand_uses_place() {
        let p = Place::local(LocalId(3));
        let op1 = Operand::Copy(p.clone());
        let op2 = Operand::Move(p.clone());
        let op3 = Operand::Constant(Constant::int(0, dummy_type()));

        assert!(op1.uses_place(LocalId(3)));
        assert!(op2.uses_place(LocalId(3)));
        assert!(!op3.uses_place(LocalId(3)));
        assert!(!op1.uses_place(LocalId(0)));
    }

    #[test]
    fn test_mir_global_builder() {
        let g = MirGlobal::new(SymbolId::INVALID, dummy_type(), dummy_span())
            .with_initializer(Constant::int(42, dummy_type()))
            .mutable();
        assert!(g.initializer.is_some());
        assert!(g.mutable);
    }

    #[test]
    fn test_function_block_lookup() {
        let mut f = MirFunction::new(SymbolId::INVALID, dummy_type(), dummy_span());
        let bb = BasicBlock::new(BlockId(0));
        f.blocks.push(bb);

        assert!(f.block(BlockId(0)).is_some());
        assert!(f.block(BlockId(99)).is_none());

        let b = f.block_mut(BlockId(0)).unwrap();
        b.push(Statement::Nop(dummy_span()));
        assert_eq!(f.blocks[0].statements.len(), 1);
    }

    #[test]
    fn test_aggregate_kind_variants() {
        let _ = AggregateKind::Tuple;
        let _ = AggregateKind::Array;
        let _ = AggregateKind::Struct(SymbolId::INVALID);
        let _ = AggregateKind::List;
        let _ = AggregateKind::Map;
    }

    #[test]
    fn test_local_id_zero_const() {
        assert_eq!(LocalId::ZERO, LocalId(0));
        assert_eq!(BlockId::ZERO, BlockId(0));
    }
}
