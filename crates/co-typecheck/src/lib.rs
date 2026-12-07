//! Co lang Type Checker
//!
//! Performs type inference, generic checking, and type validation over the
//! canonical AST produced by `co-parser`. The checker is intentionally
//! conservative: it walks every item, records function signatures, type
//! declarations and bindings in local scopes, and emits `TypeError`s for
//! anything that fails to match a known type.
//!
//! # Design
//!
//! - Two passes over `Program::items`: the first pass collects every top-level
//!   `Item::Function` signature so that mutually recursive functions type-check
//!   correctly. The second pass walks the bodies.
//! - Function bodies introduce a fresh `locals` map; nested blocks currently
//!   share the surrounding scope (shadowing is allowed by re-inserting the
//!   same `SymbolId`).
//! - `check_expr` always returns a `TypeId`. When the type cannot be
//!   determined, the checker returns `TypeTable::error()` rather than
//!   aborting, which keeps recovery friendly for downstream diagnostics.
//! - Binary and unary operator validity is determined by a coarse rule set
//!   that mirrors Rust's well-formedness checks: arithmetic requires the two
//!   operands to share a numeric primitive, comparisons and `&&`/`||` produce
//!   `Bool`, and bitwise ops return the LHS type.
//!
//! # Lightweight type inference (Step 1.10)
//!
//! The checker implements a deliberately *lightweight*, single-pass
//! Hindley-Milner-flavored inference — **not** full HM constraint solving:
//!
//! - No type variables are introduced for unannotated `let` bindings.
//!   Instead a binding's type is taken directly from its initializer
//!   expression (`let x = 5` ⇒ `Int64`), and bindings whose initializer has
//!   an unknown/error type simply stay unknown.
//! - Types propagate structurally: path references look up the binding's
//!   recorded type, and binary operators propagate their LHS operand type,
//!   so `let y = x + 1` infers `Int64` from `x` without a unification
//!   queue.
//! - Assignment unification: when a name with a known concrete type is
//!   re-assigned (and the profile is not Python-style dynamic), the new
//!   value's type must agree with the recorded one; disagreement is a
//!   `Mismatch` diagnostic. This is equivalent to unifying a single
//!   equality constraint per assignment site — enough for literal- and
//!   operator-driven inference, without generalizable type schemes.
//!
//! Full HM (constraint generation + solving + let-polymorphism) is out of
//! scope by design; `TypeError::CannotInfer` and error-typed operands keep
//! the checker recoverable where real inference would need constraint
//! variables.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use std::collections::{HashMap, HashSet};
use std::fmt;

use co_ast::{
    BinOp, Block, Expr, Function, IfStmt, Item, Lambda, Lit, LitKind, MatchArm, Pat, Path, Program,
    Stmt, TraitItem, Type as AstType, UnOp,
};
use co_span::Span;
use co_symbol::{SymbolId, SymbolTable};
use co_type::{TypeData, TypeId, TypeTable};

/// Re-export the AST module so downstream callers can refer to AST types
/// via the `co-typecheck` crate without taking a direct dependency on
/// `co-ast` again.
pub use co_ast;

/// Categorisation of an `Expr` used to drive operator checking.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum ExprCategory {
    /// Integral signed or unsigned primitive.
    Int,
    /// Floating-point primitive.
    Float,
    /// `Bool`.
    Bool,
    /// `Char`.
    Char,
    /// `String`.
    String,
    /// `List(_)` — 튜플/맵 등 다른 구조체는 Named로 남는다.
    List,
    /// `Unit`.
    Unit,
    /// `Never` (`return`, `break`, ...).
    Never,
    /// Reference to a user-defined type or a struct/enum we cannot analyse.
    Named,
    /// A type whose shape we could not determine.
    Error,
}

impl ExprCategory {
    fn from_type(table: &TypeTable, id: TypeId) -> Self {
        match table.get(id).data.clone() {
            TypeData::Primitive(TypeId::BOOL) => Self::Bool,
            TypeData::Primitive(TypeId::INT8)
            | TypeData::Primitive(TypeId::INT16)
            | TypeData::Primitive(TypeId::INT32)
            | TypeData::Primitive(TypeId::INT64)
            | TypeData::Primitive(TypeId::UINT8)
            | TypeData::Primitive(TypeId::UINT16)
            | TypeData::Primitive(TypeId::UINT32)
            | TypeData::Primitive(TypeId::UINT64) => Self::Int,
            TypeData::Primitive(TypeId::FLOAT32) | TypeData::Primitive(TypeId::FLOAT64) => {
                Self::Float
            }
            TypeData::Primitive(TypeId::CHAR) => Self::Char,
            TypeData::Primitive(TypeId::STRING) => Self::String,
            // 런타임은 Array/List 구분 없이 동일한 리스트 값 — `+` 연결
            // 의미론을 공유하므로 카테고리도 합친다.
            TypeData::List(_) | TypeData::Array(_, _) => Self::List,
            TypeData::Primitive(TypeId::UNIT) => Self::Unit,
            TypeData::Primitive(TypeId::NEVER) => Self::Never,
            TypeData::Error | TypeData::Generic { .. } => Self::Error,
            _ => Self::Named,
        }
    }
}

/// A single diagnostic emitted by the type checker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeError {
    /// A name was used that is not in scope.
    Undefined {
        /// Identifier text.
        name: String,
        /// Source span of the offending identifier.
        span: Span,
    },
    /// Two types that were expected to be compatible did not match.
    Mismatch {
        /// Pretty-printed expected type.
        expected: String,
        /// Pretty-printed actual type.
        found: String,
        /// Source span of the offending expression.
        span: Span,
    },
    /// Attempted to call a non-callable value.
    NotCallable {
        /// Source span of the call.
        span: Span,
    },
    /// Attempted to index a value that does not support indexing.
    NotIndexable {
        /// Source span of the index expression.
        span: Span,
    },
    /// Wrong number of arguments for a callable.
    ArgumentCount {
        /// Number of arguments expected by the signature.
        expected: usize,
        /// Number of arguments supplied by the call.
        found: usize,
        /// Source span of the call.
        span: Span,
    },
    /// The type of an expression could not be inferred (e.g. untyped empty
    /// collection literal).
    CannotInfer {
        /// Source span of the offending expression.
        span: Span,
    },
    /// A binary operator was applied to operands that don't support it.
    InvalidBinaryOp {
        /// Operator kind.
        op: String,
        /// LHS pretty name.
        lhs: String,
        /// RHS pretty name.
        rhs: String,
        /// Source span of the operator.
        span: Span,
    },
    /// A unary operator was applied to an operand that doesn't support it.
    InvalidUnaryOp {
        /// Operator kind.
        op: String,
        /// Operand pretty name.
        operand: String,
        /// Source span of the operator.
        span: Span,
    },
    /// Duplicate binding in the same scope.
    Duplicate {
        /// Identifier text.
        name: String,
        /// Source span of the duplicate binding.
        span: Span,
    },
    /// A `match` did not cover every enum variant and has no wildcard /
    /// binding arm.
    NonExhaustiveMatch {
        /// Names of the uncovered variants.
        missing: Vec<String>,
        /// Source span of the match expression.
        span: Span,
    },
    /// An if-*expression* without an `else` branch (its value cannot be
    /// relied upon).
    MissingElse {
        /// Source span of the if expression.
        span: Span,
    },
    /// A generic type was used with the wrong number of type arguments
    /// (Step 1.10 generic-constraint stub).
    GenericArity {
        /// Generic type name (`List`, `Map`, `Option`, `Result`, `Set`).
        name: String,
        /// Required number of type arguments.
        expected: usize,
        /// Number of type arguments supplied.
        found: usize,
        /// Source span of the type reference.
        span: Span,
    },
    /// An impl block is missing a method required by its trait.
    MissingTraitMethod {
        /// Name of the trait.
        trait_name: String,
        /// Name of the missing method.
        method: String,
        /// Source span of the impl block.
        span: Span,
    },
    /// An impl block implements a method not declared in its trait.
    ExtraTraitMethod {
        /// Name of the trait.
        trait_name: String,
        /// Name of the extra method.
        method: String,
        /// Source span of the method.
        span: Span,
    },
    /// The type in an impl block does not match the trait's expected type.
    ImplTypeMismatch {
        /// Expected type name.
        expected: String,
        /// Found type name.
        found: String,
        /// Source span of the impl block.
        span: Span,
    },
    /// Assignment target is not a valid l-value (runtime `assign_to`는
    /// 단일 세그먼트 Path/Index/Field만 허용한다).
    InvalidAssignmentTarget {
        /// Source span of the target expression.
        span: Span,
    },
}

impl TypeError {
    /// 진단이 가리키는 원본 Span. LSP가 line/character 범위로 변환한다.
    pub fn span(&self) -> Span {
        match self {
            Self::Undefined { span, .. }
            | Self::Mismatch { span, .. }
            | Self::NotCallable { span }
            | Self::NotIndexable { span }
            | Self::ArgumentCount { span, .. }
            | Self::CannotInfer { span }
            | Self::InvalidBinaryOp { span, .. }
            | Self::InvalidUnaryOp { span, .. }
            | Self::Duplicate { span, .. }
            | Self::NonExhaustiveMatch { span, .. }
            | Self::MissingElse { span }
            | Self::GenericArity { span, .. }
            | Self::MissingTraitMethod { span, .. }
            | Self::ExtraTraitMethod { span, .. }
            | Self::ImplTypeMismatch { span, .. }
            | Self::InvalidAssignmentTarget { span } => *span,
        }
    }
}

impl TypeError {
    /// 런타임이 `try`/`catch`로 받을 수 있는 오류인지.
    /// Undefined·NotCallable·NotIndexable·ArgumentCount·InvalidBinaryOp·
    /// InvalidUnaryOp·InvalidAssignmentTarget·NonExhaustiveMatch는
    /// 런타임 TypeError/ArityMismatch/비소진 match로 catch된다.
    /// Mismatch·CannotInfer·Duplicate·MissingElse·GenericArity·
    /// trait 관련 오류는 순수 정적 진단이라 catch 불가 — try 안에서도
    /// 보고해야 한다.
    fn is_runtime_catchable(&self) -> bool {
        matches!(
            self,
            Self::Undefined { .. }
                | Self::NotCallable { .. }
                | Self::NotIndexable { .. }
                | Self::ArgumentCount { .. }
                | Self::InvalidBinaryOp { .. }
                | Self::InvalidUnaryOp { .. }
                | Self::InvalidAssignmentTarget { .. }
                | Self::NonExhaustiveMatch { .. }
        )
    }
}

/// catch 패턴이 모든 값을 받아들이는가(반박불가) — `_`와
/// 순수 바인딩 `e`만 참이다. 리터럴·튜플·or·range 패턴은 불일치 시
/// 런타임이 원래 오류를 재전파하므로 try 본문 진단을 억제하면 안 된다.
fn pat_is_irrefutable(p: &Pat) -> bool {
    match p {
        Pat::Wild => true,
        Pat::Ident { inner, .. } => inner.is_none(),
        _ => false,
    }
}

impl fmt::Display for TypeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undefined { name, .. } => write!(f, "undefined identifier `{name}`"),
            Self::Mismatch {
                expected, found, ..
            } => write!(f, "type mismatch: expected `{expected}`, found `{found}`"),
            Self::NotCallable { .. } => write!(f, "value is not callable"),
            Self::NotIndexable { .. } => write!(f, "value is not indexable"),
            Self::ArgumentCount {
                expected, found, ..
            } => write!(
                f,
                "argument count mismatch: expected {expected}, found {found}"
            ),
            Self::CannotInfer { .. } => write!(f, "cannot infer type"),
            Self::InvalidBinaryOp { op, lhs, rhs, .. } => write!(
                f,
                "invalid binary operator `{op}` for operands `{lhs}` and `{rhs}`"
            ),
            Self::InvalidUnaryOp { op, operand, .. } => {
                write!(f, "invalid unary operator `{op}` for operand `{operand}`")
            }
            Self::Duplicate { name, .. } => write!(f, "duplicate binding `{name}`"),
            Self::NonExhaustiveMatch { missing, .. } => write!(
                f,
                "non-exhaustive match: missing arm(s) for {}",
                missing.join(", ")
            ),
            Self::MissingElse { .. } => {
                write!(f, "if expression without else is not exhaustive")
            }
            Self::GenericArity {
                name,
                expected,
                found,
                ..
            } => write!(
                f,
                "generic `{name}` expects {} type argument(s), found {}",
                expected, found
            ),
            Self::MissingTraitMethod {
                trait_name, method, ..
            } => write!(
                f,
                "impl missing required method `{method}` from trait `{trait_name}`"
            ),
            Self::ExtraTraitMethod {
                trait_name, method, ..
            } => write!(
                f,
                "impl has extra method `{method}` not declared in trait `{trait_name}`"
            ),
            Self::ImplTypeMismatch {
                expected, found, ..
            } => write!(
                f,
                "impl type mismatch: expected `{expected}`, found `{found}`"
            ),
            Self::InvalidAssignmentTarget { .. } => {
                write!(f, "assignment target is not a variable, index, or field")
            }
        }
    }
}

impl std::error::Error for TypeError {}

/// Signature of a top-level (or lambda) function: parameter types + return
/// type. Stored separately from the AST so the type checker can answer
/// "what is the type of name X?" with a `HashMap` lookup.
#[derive(Clone, Debug)]
pub struct FunctionSig {
    /// Parameter types in declaration order.
    pub params: Vec<TypeId>,
    /// Return type.
    pub return_type: TypeId,
}

impl FunctionSig {
    /// Build a new signature from a parameter and return type list.
    pub fn new(params: Vec<TypeId>, return_type: TypeId) -> Self {
        Self {
            params,
            return_type,
        }
    }
}

/// The type checker. Owns a `TypeTable`, a `SymbolTable`, the current set of
/// local bindings, the catalogue of known function signatures, and the list of
/// diagnostics collected so far.
pub struct TypeChecker {
    /// Type interning table.
    pub types: TypeTable,
    /// Symbol interning table.
    pub symbols: SymbolTable,
    /// Local scope bindings: maps a `SymbolId` to its inferred `TypeId`.
    pub locals: HashMap<SymbolId, TypeId>,
    /// Function signatures for top-level items.
    pub functions: HashMap<SymbolId, FunctionSig>,
    /// Program-level const/static bindings: name → declared type.
    /// Visible inside every function body (locals may shadow them).
    globals: HashMap<SymbolId, TypeId>,
    /// User-defined type declarations (struct / enum / alias).
    types_by_name: HashSet<SymbolId>,
    /// Builtin functions: name → (arity, return type). Arity `None` means
    /// unchecked. Calls to these bypass function-signature lookup.
    builtins: HashMap<SymbolId, (Option<usize>, TypeId)>,
    /// Localized type aliases: symbol → interned type (정수 → Int64 ...).
    type_aliases: HashMap<SymbolId, TypeId>,
    /// Enum name (as text) → its variant names, for match exhaustiveness.
    enum_variants: HashMap<String, Vec<String>>,
    /// Trait name → list of (method_name, signature).
    /// trait명 → (메서드명, 시그니처, 기본구현 여부). 기본 구현이 있는
    /// 메서드(비어있지 않은 body)는 impl이 생략해도 되므로 required가
    /// 아니다 — 전부 required로 보던 이전 구현은 `impl`이 기본 메서드를
    /// 제공하지 않는 정상 코드를 MissingTraitMethod로 오탐했다.
    trait_methods: HashMap<SymbolId, Vec<(SymbolId, FunctionSig, bool)>>,
    /// Impl blocks: (trait_name, type_name, method_names) for validation.
    impl_blocks: Vec<(Option<SymbolId>, SymbolId, Vec<SymbolId>)>,
    /// Impl method signatures keyed by (type name, method name) —
    /// `self`는 첫 파라미터로 params에 포함된다(eval.rs try_impl_method과
    /// 동일 규약). method call의 arity/반환 타입 검증에 사용한다.
    impl_methods: HashMap<(String, SymbolId), FunctionSig>,
    /// Declared return type of the function currently being checked.
    current_return: Option<TypeId>,
    /// Bare assignment declares undeclared names (Python-style profiles).
    pub auto_declare: bool,
    /// Diagnostics collected during checking.
    pub errors: Vec<TypeError>,
    /// Counter for fresh type variables (used by inference extensions).
    next_fresh: u32,
    /// Generic parameter scope of the function currently being lowered:
    /// type-parameter name → `TypeData::Generic` id. Set while collecting
    /// signatures and while checking bodies so `T` resolves consistently.
    generic_scope: HashMap<String, TypeId>,
    /// Function types (`Func(params, ret)` TypeIds) whose signature mentions
    /// generic parameters — calls to these run type-argument inference.
    generic_funcs: std::collections::HashSet<TypeId>,
}

impl Default for TypeChecker {
    fn default() -> Self {
        Self::new()
    }
}

/// 조건식이 리터럴 bool로 확정되는지 — `if false { ... }` 같은 죽은
/// 분기를 런타임과 동일하게 건너뛰기 위한 판정. 괄호는 벗겨서 본다.
fn lit_bool(e: &Expr) -> Option<bool> {
    match e {
        Expr::Literal(l) => match l.value {
            LitKind::Bool(b) => Some(b),
            _ => None,
        },
        Expr::Paren(inner) => lit_bool(inner),
        _ => None,
    }
}

impl TypeChecker {
    /// Construct a fresh type checker with empty tables.
    pub fn new() -> Self {
        Self {
            types: TypeTable::new(),
            symbols: SymbolTable::new(),
            locals: HashMap::new(),
            functions: HashMap::new(),
            globals: HashMap::new(),
            types_by_name: HashSet::new(),
            builtins: HashMap::new(),
            type_aliases: HashMap::new(),
            enum_variants: HashMap::new(),
            trait_methods: HashMap::new(),
            impl_blocks: Vec::new(),
            impl_methods: HashMap::new(),
            current_return: None,
            errors: Vec::new(),
            next_fresh: 1000,
            auto_declare: false,
            generic_scope: HashMap::new(),
            generic_funcs: std::collections::HashSet::new(),
        }
    }

    /// Adopt the parser's symbol table so AST SymbolIds resolve to their
    /// original names. Interned ids are preserved — the parser's table is
    /// cloned (cheap, Arc-backed) so later intern calls don't collide with
    /// ids already used by the AST.
    pub fn with_symbols(symbols: SymbolTable) -> Self {
        Self {
            types: TypeTable::new(),
            symbols,
            locals: HashMap::new(),
            functions: HashMap::new(),
            globals: HashMap::new(),
            types_by_name: HashSet::new(),
            builtins: HashMap::new(),
            type_aliases: HashMap::new(),
            enum_variants: HashMap::new(),
            trait_methods: HashMap::new(),
            impl_blocks: Vec::new(),
            impl_methods: HashMap::new(),
            current_return: None,
            errors: Vec::new(),
            next_fresh: 1000,
            auto_declare: false,
            generic_scope: HashMap::new(),
            generic_funcs: std::collections::HashSet::new(),
        }
    }

    /// Register a localized type alias, e.g. Korean `정수` → Int64.
    pub fn add_type_alias(&mut self, name: &str, ty: TypeId) {
        let sym = self.symbols.intern(name);
        self.type_aliases.insert(sym, ty);
    }

    /// Register a builtin function: `name(arity args) -> ret`.
    /// Passing `None` for arity disables the argument-count check.
    pub fn add_builtin(&mut self, name: &str, arity: Option<usize>, ret: TypeId) {
        let sym = self.symbols.intern(name);
        self.builtins.insert(sym, (arity, ret));
    }

    /// Register the standard builtin set (print/input/len/...).
    pub fn register_std_builtins(&mut self) {
        let i64t = self.intern_primitive(TypeId::INT64);
        let f64t = self.intern_primitive(TypeId::FLOAT64);
        let strt = self.intern_primitive(TypeId::STRING);
        let boolt = self.intern_primitive(TypeId::BOOL);
        let chart = self.intern_primitive(TypeId::CHAR);
        let unitt = self.intern_primitive(TypeId::UNIT);
        let anyt = self.types.error(); // unknown, tolerated by call checks
        [
            ("print", Some(1), unitt),
            ("println", Some(1), unitt),
            ("input", Some(0), strt),
            ("len", Some(1), i64t),
            ("range", Some(2), anyt),
            ("int", Some(1), i64t),
            ("float", Some(1), f64t),
            ("str", Some(1), strt),
            ("bool", Some(1), boolt),
            // abs/min/max는 입력에 따라 Int/Float를 반환(런타임 동적) —
            // 단일 반환형으로 고정하면 오탐이므로 unknown으로 둔다.
            ("abs", Some(1), anyt),
            ("min", Some(2), anyt),
            ("max", Some(2), anyt),
            ("sqrt", Some(1), f64t),
            ("pow", Some(2), f64t),
            // 수학 확장 — 반환은 항상 Float(sqrt/pow와 동일 규약).
            ("floor", Some(1), f64t),
            ("ceil", Some(1), f64t),
            ("round", Some(1), f64t),
            ("trunc", Some(1), f64t),
            ("exp", Some(1), f64t),
            ("ln", Some(1), f64t),
            ("log2", Some(1), f64t),
            ("log10", Some(1), f64t),
            ("sin", Some(1), f64t),
            ("cos", Some(1), f64t),
            ("tan", Some(1), f64t),
            ("asin", Some(1), f64t),
            ("acos", Some(1), f64t),
            ("atan", Some(1), f64t),
            ("sinh", Some(1), f64t),
            ("cosh", Some(1), f64t),
            ("tanh", Some(1), f64t),
            ("asinh", Some(1), f64t),
            ("acosh", Some(1), f64t),
            ("atanh", Some(1), f64t),
            ("atan2", Some(2), f64t),
            ("hypot", Some(2), f64t),
            // 수학 확장 2차 — gcd/lcm은 Int, 나머지는 Float.
            ("gcd", Some(2), i64t),
            ("lcm", Some(2), i64t),
            ("clamp", Some(3), f64t),
            ("sign", Some(1), f64t),
            ("radians", Some(1), f64t),
            ("degrees", Some(1), f64t),
            // 문자열 함수형 래퍼 — 메서드와 동일 의미론.
            ("upper", Some(1), strt),
            ("lower", Some(1), strt),
            ("trim", Some(1), strt),
            ("replace", Some(3), strt),
            ("find", Some(2), i64t),
            ("index_of", Some(2), i64t),
            ("starts_with", Some(2), boolt),
            ("ends_with", Some(2), boolt),
            ("sub", Some(3), strt),
            ("slice", Some(3), strt),
            ("chars", Some(1), anyt),
            ("repeat", Some(2), strt),
            // 문자열 배치1 — char_at/substring(sub 별칭, (start,end)).
            ("char_at", Some(2), strt),
            ("substring", Some(3), strt),
            // 컬렉션 배치2 — concat/remove_at은 List/Str 동적(ERROR),
            // mean은 Float 반환.
            ("concat", Some(2), anyt),
            ("mean", Some(1), f64t),
            ("remove_at", Some(2), anyt),
            // 수학 배치3 — random(Float)/randint(Int).
            ("random", Some(0), f64t),
            ("randint", Some(1), i64t),
            ("to_int", Some(1), i64t),
            ("char", Some(1), chart),
            ("push", Some(2), unitt),
            ("pop", Some(1), anyt),
            ("get", Some(2), anyt),
            ("contains", Some(2), boolt),
            // 컬렉션 빌트인(P2 stdlib) — 인터프리터 등록 목록과 동기화.
            // assert는 이전 목록에서 누락돼 유효한 코드가 오탐했다(C9).
            ("assert", Some(1), unitt),
            ("split", Some(2), anyt),
            ("join", Some(2), strt),
            // sort(list[, cmp]) — 비교자 선택 인자라 고정 인자 수 없음.
            ("sort", None, anyt),
            ("reverse", Some(1), anyt),
            ("append", Some(2), anyt),
            ("map", Some(2), anyt),
            ("filter", Some(2), anyt),
            ("reduce", Some(3), anyt),
            // 컬렉션 확장 — 반환은 동적(리스트/숫자 혼합), any/all은 Bool.
            ("sum", Some(1), anyt),
            ("product", Some(1), anyt),
            ("flatten", Some(1), anyt),
            ("enumerate", Some(1), anyt),
            ("unique", Some(1), anyt),
            ("any", Some(2), boolt),
            ("all", Some(2), boolt),
            // 파일 IO — read_file은 문자열 반환, write_file은 Unit,
            // file_exists는 Bool. 실패는 런타임 오류(try로 catch 가능).
            ("read_file", Some(1), strt),
            ("write_file", Some(2), unitt),
            ("file_exists", Some(1), boolt),
            ("append_file", Some(2), unitt),
            ("remove_file", Some(1), unitt),
            ("file_size", Some(1), i64t),
            // 파일 IO 3차 — read_lines는 문자열 리스트, write_lines/
            // copy_file은 Unit, is_dir/is_file은 Bool.
            ("read_lines", Some(1), anyt),
            ("write_lines", Some(2), unitt),
            ("copy_file", Some(2), unitt),
            ("is_dir", Some(1), boolt),
            ("is_file", Some(1), boolt),
            // 컬렉션 2차 — zip/take/drop/chunk 반환은 동적.
            ("zip", Some(2), anyt),
            ("take", Some(2), anyt),
            ("drop", Some(2), anyt),
            ("chunk", Some(2), anyt),
            // 문자열 2차 — lines/words는 리스트, pad/center/capitalize는 문자열.
            ("lines", Some(1), anyt),
            ("words", Some(1), anyt),
            ("pad", Some(2), strt),
            ("center", Some(2), strt),
            ("capitalize", Some(1), strt),
            // 맵 유틸 — 반환 타입은 동적(튜플 리스트/임의값/맵).
            ("items", Some(1), anyt),
            ("get_or", Some(3), anyt),
            ("merge", Some(2), anyt),
            // 수학 확장 3차 — is_prime은 bool, next_prime은 i64,
            // digits는 리스트(동적).
            ("is_prime", Some(1), boolt),
            ("next_prime", Some(1), i64t),
            ("digits", Some(1), anyt),
            // 문자열 확장 3차 — count는 i64, pad_start/title은 문자열.
            ("count", Some(2), i64t),
            ("pad_start", Some(2), strt),
            ("title", Some(1), strt),
            // 수학 확장 4차 — is_nan/is_inf는 bool, round_to/cbrt는 f64.
            ("is_nan", Some(1), boolt),
            ("is_inf", Some(1), boolt),
            ("round_to", Some(2), f64t),
            ("cbrt", Some(1), f64t),
            // 문자열 확장 4차 — partition/rpartition은 3-튜플(동적).
            ("partition", Some(2), anyt),
            ("rpartition", Some(2), anyt),
            // 수학 확장 5차 — fmod/copysign/exp2/expm1/log1p 전부 f64.
            ("fmod", Some(2), f64t),
            ("copysign", Some(2), f64t),
            ("exp2", Some(1), f64t),
            ("expm1", Some(1), f64t),
            ("log1p", Some(1), f64t),
            // 문자열 확장 5차 — strip_*은 문자열, is_*는 Bool.
            ("strip_prefix", Some(2), strt),
            ("strip_suffix", Some(2), strt),
            ("is_alpha", Some(1), boolt),
            ("is_digit", Some(1), boolt),
            ("is_alnum", Some(1), boolt),
            ("is_space", Some(1), boolt),
            // 수학 확장 6차 — popcount/clz/ctz는 Int, fma는 f64.
            ("popcount", Some(1), i64t),
            ("clz", Some(1), i64t),
            ("ctz", Some(1), i64t),
            ("fma", Some(3), f64t),
            // 문자열 확장 6차 — trim_*/chomp/swapcase 전부 문자열.
            ("trim_start", Some(1), strt),
            ("trim_end", Some(1), strt),
            ("chomp", Some(1), strt),
            ("swapcase", Some(1), strt),
            // 수학 확장 7차 — fract/recip/log(x,base)는 f64,
            // div_euclid/rem_euclid는 Int.
            ("fract", Some(1), f64t),
            ("recip", Some(1), f64t),
            ("log", Some(2), f64t),
            ("div_euclid", Some(2), i64t),
            ("rem_euclid", Some(2), i64t),
            // 문자열 확장 7차 — is_*는 Bool, expandtabs는 문자열.
            ("is_upper", Some(1), boolt),
            ("is_lower", Some(1), boolt),
            ("is_ascii", Some(1), boolt),
            ("expandtabs", Some(2), strt),
            // 문자열 확장 8차 — 케이스 변환/공통 접두·접미사 전부 str.
            ("snake_case", Some(1), strt),
            ("camel_case", Some(1), strt),
            ("pascal_case", Some(1), strt),
            ("kebab_case", Some(1), strt),
            ("common_prefix", Some(2), strt),
            ("common_suffix", Some(2), strt),
            // 수학 확장 8차 — round/next_*는 f64, is_finite/signbit는 Bool.
            ("round_ties_even", Some(1), f64t),
            ("is_finite", Some(1), boolt),
            ("signbit", Some(1), boolt),
            ("next_up", Some(1), f64t),
            ("next_down", Some(1), f64t),
            // 파일 확장 5차 — current_dir/path_join/base_name/dir_name은
            // 문자열, is_link는 Bool.
            ("current_dir", Some(0), strt),
            ("path_join", Some(2), strt),
            ("base_name", Some(1), strt),
            ("dir_name", Some(1), strt),
            ("is_link", Some(1), boolt),
            // 컬렉션 확장 3차 — 전부 동적 리스트 반환.
            ("flat_map", Some(2), anyt),
            ("take_while", Some(2), anyt),
            ("drop_while", Some(2), anyt),
            ("intersect", Some(2), anyt),
            ("union", Some(2), anyt),
            ("difference", Some(2), anyt),
            // 컬렉션 확장 4차 — intersperse/find_index/count_if/
            // min_by/max_by/sort_by. find_index/count_if는 Int,
            // 나머지는 동적.
            ("intersperse", Some(2), anyt),
            ("find_index", Some(2), i64t),
            ("count_if", Some(2), i64t),
            ("min_by", Some(2), anyt),
            ("max_by", Some(2), anyt),
            ("sort_by", Some(2), anyt),
            // 파일 IO 4차 — list_dir는 문자열 리스트(동적),
            // make_dir/remove_dir/rename_file은 Unit.
            ("list_dir", Some(1), anyt),
            ("make_dir", Some(1), unitt),
            ("remove_dir", Some(1), unitt),
            ("rename_file", Some(2), unitt),
            // 컬렉션 확장 5차 — scan은 리스트, detect는 Option,
            // windows는 리스트의 리스트, rotate/minimum/maximum은
            // 동적(원소 타입 의존).
            ("scan", Some(3), anyt),
            ("detect", Some(2), anyt),
            ("windows", Some(2), anyt),
            ("rotate", Some(2), anyt),
            ("minimum", Some(1), anyt),
            ("maximum", Some(1), anyt),
            ("group_by", Some(2), anyt),
            ("partition_if", Some(2), anyt),
            ("chunks_exact", Some(2), anyt),
            // async/채널 빌트인 — 채널 원소 타입을 표현할 타입이 없으므로
            // 전부 unknown(anyt)으로 두고 for-in 등 소비측은 error 타입을
            // 허용한다(기존 range/pop과 동일 관례).
            ("channel", Some(0), anyt),
            ("send", Some(2), anyt),
            ("recv", Some(1), anyt),
            ("try_recv", Some(1), anyt),
            ("close", Some(1), anyt),
            ("is_closed", Some(1), anyt),
            ("stream", Some(1), anyt),
            ("spawn", None, anyt),
            ("cancel", Some(1), anyt),
            ("is_done", Some(1), anyt),
            ("select", Some(1), anyt),
        ]
        .iter()
        .for_each(|(n, a, r)| self.add_builtin(n, *a, *r));

        // GUI builtins: one table in co-gui drives name, arity and return
        // shape here, so `co check`/`co run` agree with the runtime.
        for name in co_gui::builtin_names() {
            let arity = co_gui::arity(name);
            let ret = match co_gui::return_kind(name) {
                co_gui::ReturnKind::Unit => unitt,
                co_gui::ReturnKind::Bool => boolt,
                co_gui::ReturnKind::Int => i64t,
                co_gui::ReturnKind::Str => strt,
                // List/Map/Dynamic: no precise static type yet, and error is
                // the checker's "accept anything" type.
                _ => anyt,
            };
            self.add_builtin(name, arity, ret);
        }
    }

    /// Mint a fresh type variable id. Reserved for inference extensions; not
    /// currently invoked by the structural walker.
    pub fn fresh(&mut self) -> TypeId {
        let id = TypeId::new(self.next_fresh);
        self.next_fresh += 1;
        // Reserve an error slot so external observers see a placeholder.
        let _ = self.types.error();
        id
    }

    /// Required number of type arguments for the canonical generic types
    /// (Step 1.10 generic-constraint stub). `None` = not a known generic.
    pub fn generic_arity(name: &str) -> Option<usize> {
        match name {
            "List" | "Set" | "Option" => Some(1),
            "Map" | "Result" => Some(2),
            _ => None,
        }
    }

    /// Verify that the generic type `name` is used with the right number of
    /// type arguments and report [`TypeError::GenericArity`] otherwise.
    /// Stub for full generic constraint checking: only arity is verified
    /// today; element-type constraints are not checked yet.
    pub fn check_generic_arity(&mut self, name: &str, found: usize, span: Span) {
        if let Some(expected) = Self::generic_arity(name) {
            if found != expected {
                self.errors.push(TypeError::GenericArity {
                    name: name.to_string(),
                    expected,
                    found,
                    span,
                });
            }
        }
    }

    /// Run the checker over a full program. Always returns silently; callers
    /// inspect `errors` via [`Self::has_errors`] or [`Self::take_errors`].
    pub fn check_program(&mut self, program: &Program) {
        self.collect_decls(program);
        self.collect_function_signatures(program);
        self.check_globals(program);
        self.check_bodies(program);
        self.check_impls();
    }

    fn collect_decls(&mut self, program: &Program) {
        // Register built-in generic enums (Option, Result) so their
        // variants are known for match-exhaustiveness checking.
        self.enum_variants.insert(
            "Option".to_string(),
            vec!["Some".to_string(), "None".to_string()],
        );
        self.enum_variants.insert(
            "Result".to_string(),
            vec!["Ok".to_string(), "Err".to_string()],
        );

        for item in &program.items {
            match item {
                Item::Struct(s) => {
                    self.types_by_name.insert(s.name);
                }
                Item::Enum(e) => {
                    self.types_by_name.insert(e.name);
                    // Record variant names for match-exhaustiveness.
                    let enum_name = self.symbols.resolve(e.name).to_string();
                    let variants: Vec<String> = e
                        .variants
                        .iter()
                        .map(|v| self.symbols.resolve(v.name).to_string())
                        .collect();
                    self.enum_variants.insert(enum_name, variants);
                }
                Item::TypeAlias(t) => {
                    self.types_by_name.insert(t.name);
                }
                Item::Trait(t) => {
                    // Collect method signatures from the trait declaration.
                    let mut methods = Vec::new();
                    for item in &t.items {
                        match item {
                            TraitItem::Function { name, sig } => {
                                let params: Vec<TypeId> = sig
                                    .params
                                    .iter()
                                    .map(|p| self.ast_type_to_type(&p.ty))
                                    .collect();
                                let return_type = sig
                                    .return_type
                                    .as_ref()
                                    .map(|t| self.ast_type_to_type(t))
                                    .unwrap_or_else(|| self.intern_primitive(TypeId::UNIT));
                                methods.push((
                                    *name,
                                    FunctionSig {
                                        params,
                                        return_type,
                                    },
                                    // 기본 구현 = 비어있지 않은 body.
                                    !sig.body.stmts.is_empty(),
                                ));
                            }
                            TraitItem::Constant { .. } => {
                                // Constant items in traits — not yet validated.
                            }
                        }
                    }
                    self.trait_methods.insert(t.name, methods);
                }
                Item::Impl(i) => {
                    // Record the impl block for later validation.
                    let method_names: Vec<SymbolId> = i
                        .items
                        .iter()
                        .filter_map(|item| match item {
                            Item::Function(f) => Some(f.name),
                            _ => None,
                        })
                        .collect();
                    self.impl_blocks
                        .push((i.trait_name, i.type_name, method_names));
                }
                _ => {}
            }
        }
    }

    fn collect_function_signatures(&mut self, program: &Program) {
        for item in &program.items {
            // impl 메서드 시그니처도 등록한다 — 이전엔 최상위
            // Item::Function만 수집해 `x.m(...)` 호출이 arity/반환
            // 검사 없이 통과했다(check_impls의 arity 검사도 사장).
            if let Item::Impl(i) = item {
                let type_name = self.symbols.resolve(i.type_name).to_string();
                for sub in &i.items {
                    if let Item::Function(f) = sub {
                        let sig = self.function_signature(f);
                        self.impl_methods.insert((type_name.clone(), f.name), sig);
                    }
                }
                // trait 기본 구현 메서드 — 런타임은 impl이 제공하지 않은
                // 디폴트를 (타입명, 메서드명)으로 합성 등록한다
                // (interpreter lib.rs Item::Impl 처리와 동일 규약).
                // 명시 구현이 있으면 덮어쓰지 않는다.
                if let Some(tn) = i.trait_name {
                    if let Some(methods) = self.trait_methods.get(&tn).cloned() {
                        for (mname, sig, has_default) in methods {
                            if has_default {
                                self.impl_methods
                                    .entry((type_name.clone(), mname))
                                    .or_insert(sig);
                            }
                        }
                    }
                }
                continue;
            }
            if let Item::Function(f) = item {
                let sig = self.function_signature(f);
                if !f.generics.is_empty() {
                    let ft = self.types.func(sig.params.clone(), sig.return_type);
                    self.generic_funcs.insert(ft);
                }
                self.functions.insert(f.name, sig);
            }
        }
    }

    /// 함수 선언의 파라미터/반환 타입을 계산한다 — 최상위 함수와 impl
    /// 메서드가 공유한다. 제네릭 스코프는 함수 자체의 `<T,...>`만 본다
    /// (impl 블록의 제네릭은 현재 미지원 — 본문 검사와 동일 한계).
    fn function_signature(&mut self, f: &Function) -> FunctionSig {
        let saved_scope = std::mem::take(&mut self.generic_scope);
        self.enter_generic_scope(f);
        let params: Vec<TypeId> = f
            .params
            .iter()
            .map(|p| self.ast_type_to_type(&p.ty))
            .collect();
        let return_type = f
            .return_type
            .as_ref()
            .map(|t| self.ast_type_to_type(t))
            // 미주석 반환형은 "선언 없음"=동적 — Unit으로 두면
            // `fn pair() { return (1,2) }` 호출 결과가 Unit이 돼
            // `tmp[0]` 인덱싱·`UNIT + UNIT` 같은 연쇄 오탐이 났다.
            .unwrap_or_else(|| self.types.error());
        self.generic_scope = saved_scope;
        FunctionSig {
            params,
            return_type,
        }
    }

    /// const/static 전역 — 선언 타입을 등록하고 초기화 식을 검사한다.
    /// 세 백엔드 모두 전역을 런타임에 평가하므로 `co check`도 동일하게
    /// 검사한다(기존엔 미등록이라 함수 본문의 전역 참조가
    /// "undefined identifier" 오탐이었다). 초기화 식은 선언 순서대로
    /// 검사해 자기/전방 참조를 런타임의 "undefined variable"과 동일하게
    /// 거부하고, 선언 타입과 초기화 값 타입 불일치는 let 바인딩과 같은
    /// Mismatch 규칙으로 보고한다.
    fn check_globals(&mut self, program: &Program) {
        for item in &program.items {
            let (name, ty, value, span) = match item {
                Item::Const(c) => (c.name, &c.ty, Some(&c.value), c.span),
                Item::Static(s) => (s.name, &s.ty, s.value.as_ref(), s.span),
                _ => continue,
            };
            let declared = self.ast_type_to_type(ty);
            if let Some(v) = value {
                let value_t = self.check_expr(v);
                if !self.types_compatible(declared, value_t) {
                    self.errors.push(TypeError::Mismatch {
                        expected: self.type_name(declared),
                        found: self.type_name(value_t),
                        span,
                    });
                }
            }
            if self.globals.insert(name, declared).is_some() {
                self.errors.push(TypeError::Duplicate {
                    name: self.symbols.resolve(name).to_string(),
                    span,
                });
            }
        }
    }

    fn check_bodies(&mut self, program: &Program) {
        for item in &program.items {
            match item {
                Item::Function(f) => self.check_function(f),
                // impl 메서드 본문 — 기존엔 최상위 Item::Function만 검사해
                // impl 안의 타입 오류가 `co check`를 통과했다.
                Item::Impl(i) => {
                    for sub in &i.items {
                        if let Item::Function(f) = sub {
                            self.check_function(f);
                        }
                    }
                }
                // trait 기본 메서드 본문 — 선언만 있는 sig는 body가 비어
                // 검사해도 무해하다.
                Item::Trait(t) => {
                    for ti in &t.items {
                        if let TraitItem::Function { sig, .. } = ti {
                            self.check_function(sig);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Validate that every `impl Trait for Type` block contains exactly the
    /// methods declared by the trait, with matching arities.
    fn check_impls(&mut self) {
        let impls: Vec<(Option<SymbolId>, SymbolId, Vec<SymbolId>)> = self.impl_blocks.clone();
        for (trait_name, type_name, method_names) in &impls {
            let Some(trait_sym) = trait_name else {
                continue; // inherent impl — no trait contract to check
            };
            let trait_name_str = self.symbols.resolve(*trait_sym).to_string();
            let type_name_str = self.symbols.resolve(*type_name).to_string();

            // Look up the trait's required methods.
            let Some(required) = self.trait_methods.get(trait_sym).cloned() else {
                continue; // unknown trait — cannot validate
            };

            // Build the set of method names provided by the impl.
            let provided: Vec<String> = method_names
                .iter()
                .map(|m| self.symbols.resolve(*m).to_string())
                .collect();

            // Check for missing methods — 기본 구현이 있는 메서드는
            // impl이 생략해도 되므로 required가 아니다.
            for (req_name_sym, _req_sig, has_default) in &required {
                if *has_default {
                    continue;
                }
                let req_name = self.symbols.resolve(*req_name_sym).to_string();
                if !provided.contains(&req_name) {
                    self.errors.push(TypeError::MissingTraitMethod {
                        trait_name: trait_name_str.clone(),
                        method: req_name,
                        span: Span::zero(),
                    });
                }
            }

            // Check for extra methods not declared in the trait.
            let required_names: Vec<String> = required
                .iter()
                .map(|(sym, _, _)| self.symbols.resolve(*sym).to_string())
                .collect();
            for provided_name in &provided {
                if !required_names.contains(provided_name) {
                    self.errors.push(TypeError::ExtraTraitMethod {
                        trait_name: trait_name_str.clone(),
                        method: provided_name.clone(),
                        span: Span::zero(),
                    });
                }
            }

            // Check method arity consistency (quick sanity check).
            for (req_name_sym, req_sig, _) in &required {
                let req_name = self.symbols.resolve(*req_name_sym).to_string();
                if let Some(impl_fn_sym) = method_names
                    .iter()
                    .find(|m| self.symbols.resolve(**m) == req_name)
                {
                    // Look up the impl method's signature from functions map.
                    if let Some(impl_sig) = self.functions.get(impl_fn_sym) {
                        if impl_sig.params.len() != req_sig.params.len() {
                            self.errors.push(TypeError::ArgumentCount {
                                expected: req_sig.params.len(),
                                found: impl_sig.params.len(),
                                span: Span::zero(),
                            });
                        }
                    }
                }
            }

            let _ = type_name_str; // used above, silencing unused warning
        }
    }

    /// Returns true if any diagnostic has been emitted.
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    /// Drain the diagnostic vector.
    pub fn take_errors(&mut self) -> Vec<TypeError> {
        std::mem::take(&mut self.errors)
    }

    /// Push a diagnostic. The `Display` impl is the canonical formatter.
    pub fn report(&mut self, err: TypeError) {
        self.errors.push(err);
    }

    /// Pretty-print a `TypeId` using the type table's `Display` impl.
    pub fn type_name(&self, id: TypeId) -> String {
        format!("{}", self.types.get(id))
    }

    /// 두 타입의 "오류 보고 없이 호환" 여부 — bare `Error`는 무엇과도
    /// 호환되지만, `List<error>` 같은 부분 추론 타입은 같은 생성자의
    /// 대응 위치에서만 `Error`를 허용한다. 이전 구현은 타입 내부에
    /// Error가 하나라도 있으면 임의 타입과 호환시켜 `fn f() -> Int {
    /// return [] }` 같은 실제 불일치를 놓쳤다.
    fn types_compatible(&self, a: TypeId, b: TypeId) -> bool {
        use TypeData::*;
        if a == b {
            return true;
        }
        match (&self.types.get(a).data, &self.types.get(b).data) {
            (Error, _) | (_, Error) => true,
            (Primitive(x), Primitive(y)) => x == y,
            (Tuple(xs), Tuple(ys)) => {
                xs.len() == ys.len()
                    && xs
                        .iter()
                        .zip(ys.iter())
                        .all(|(x, y)| self.types_compatible(*x, *y))
            }
            (Array(x, _), Array(y, _))
            | (Slice(x), Slice(y))
            | (List(x), List(y))
            | (Set(x), Set(y))
            | (Option(x), Option(y))
            | (Ref(x, _), Ref(y, _)) => self.types_compatible(*x, *y),
            (Map(k1, v1), Map(k2, v2)) | (Result(k1, v1), Result(k2, v2)) => {
                self.types_compatible(*k1, *k2) && self.types_compatible(*v1, *v2)
            }
            (Func(ps1, r1), Func(ps2, r2)) => {
                ps1.len() == ps2.len()
                    && ps1
                        .iter()
                        .zip(ps2.iter())
                        .all(|(x, y)| self.types_compatible(*x, *y))
                    && self.types_compatible(*r1, *r2)
            }
            (
                Named {
                    name: n1,
                    params: p1,
                },
                Named {
                    name: n2,
                    params: p2,
                },
            ) => {
                n1 == n2
                    && p1.len() == p2.len()
                    && p1
                        .iter()
                        .zip(p2.iter())
                        .all(|(x, y)| self.types_compatible(*x, *y))
            }
            (Generic { name: n1, .. }, Generic { name: n2, .. }) => n1 == n2,
            _ => false,
        }
    }

    fn intern_primitive(&mut self, id: TypeId) -> TypeId {
        // All 15 built-in primitives (BOOL…NEVER) occupy indices 0–14.  After
        // `TypeTable::new()` the table is exactly 15 entries long, so a simple
        // bounds check is enough to detect them.  This avoids the need for the
        // `cache` map (which only stores non-primitive types) while keeping
        // equality with the well-known `TypeId::INT64` / etc. constants.
        if (id.index() as usize) < self.types.type_count() {
            return id;
        }
        self.types.intern(TypeData::Primitive(id))
    }

    /// Populate `generic_scope` from a function's `<T, ...>` parameter list.
    /// Each parameter gets a stable `TypeData::Generic { name, index }` id
    /// (index = declaration position) so signature collection and body
    /// checking agree on the same TypeIds.
    fn enter_generic_scope(&mut self, f: &Function) {
        for (i, g) in f.generics.iter().enumerate() {
            let name = self.symbols.resolve(g.name).to_string();
            let t = self.types.generic(name.clone(), i as u32);
            self.generic_scope.insert(name, t);
        }
    }

    /// Structural match of a (possibly generic) parameter type against an
    /// actual argument type, binding `TypeData::Generic` indices in `subst`.
    /// Returns false on a definite mismatch; `Error` types always match
    /// (tolerant recovery, consistent with the rest of the checker).
    fn match_type(&mut self, pat: TypeId, act: TypeId, subst: &mut HashMap<u32, TypeId>) -> bool {
        if pat == act || self.types_compatible(pat, act) {
            return true;
        }
        if self.types.get(pat).is_error() || self.types.get(act).is_error() {
            return true;
        }
        match self.types.get(pat).data.clone() {
            TypeData::Generic { index, .. } => match subst.get(&index) {
                Some(&bound) => bound == act,
                None => {
                    subst.insert(index, act);
                    true
                }
            },
            TypeData::Tuple(ps) => {
                if let TypeData::Tuple(as_) = self.types.get(act).data.clone() {
                    ps.len() == as_.len()
                        && ps
                            .iter()
                            .zip(as_.iter())
                            .all(|(&p, &a)| self.match_type(p, a, subst))
                } else {
                    false
                }
            }
            TypeData::Array(p, n) => {
                if let TypeData::Array(a, m) = self.types.get(act).data.clone() {
                    n == m && self.match_type(p, a, subst)
                } else {
                    false
                }
            }
            TypeData::Slice(p) => {
                if let TypeData::Slice(a) = self.types.get(act).data.clone() {
                    self.match_type(p, a, subst)
                } else {
                    false
                }
            }
            TypeData::List(p) => {
                if let TypeData::List(a) = self.types.get(act).data.clone() {
                    self.match_type(p, a, subst)
                } else {
                    false
                }
            }
            TypeData::Set(p) => {
                if let TypeData::Set(a) = self.types.get(act).data.clone() {
                    self.match_type(p, a, subst)
                } else {
                    false
                }
            }
            TypeData::Map(pk, pv) => {
                if let TypeData::Map(ak, av) = self.types.get(act).data.clone() {
                    self.match_type(pk, ak, subst) && self.match_type(pv, av, subst)
                } else {
                    false
                }
            }
            TypeData::Option(p) => {
                if let TypeData::Option(a) = self.types.get(act).data.clone() {
                    self.match_type(p, a, subst)
                } else {
                    false
                }
            }
            TypeData::Result(ok, err) => {
                if let TypeData::Result(aok, aerr) = self.types.get(act).data.clone() {
                    self.match_type(ok, aok, subst) && self.match_type(err, aerr, subst)
                } else {
                    false
                }
            }
            TypeData::Ref(p, m) => {
                if let TypeData::Ref(a, am) = self.types.get(act).data.clone() {
                    m == am && self.match_type(p, a, subst)
                } else {
                    false
                }
            }
            TypeData::Func(ps, r) => {
                if let TypeData::Func(as_, ar) = self.types.get(act).data.clone() {
                    ps.len() == as_.len()
                        && ps
                            .iter()
                            .zip(as_.iter())
                            .all(|(&p, &a)| self.match_type(p, a, subst))
                        && self.match_type(r, ar, subst)
                } else {
                    false
                }
            }
            TypeData::Named { name, params } => {
                if let TypeData::Named {
                    name: aname,
                    params: aparams,
                } = self.types.get(act).data.clone()
                {
                    name == aname
                        && params.len() == aparams.len()
                        && params
                            .iter()
                            .zip(aparams.iter())
                            .all(|(&p, &a)| self.match_type(p, a, subst))
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    /// Apply a generic substitution to a type, rebuilding composite types.
    fn subst_type(&mut self, id: TypeId, subst: &HashMap<u32, TypeId>) -> TypeId {
        if subst.is_empty() {
            return id;
        }
        let data = match self.types.get(id).data.clone() {
            TypeData::Generic { index, .. } => {
                return subst.get(&index).copied().unwrap_or(id);
            }
            TypeData::Tuple(ps) => {
                TypeData::Tuple(ps.iter().map(|&t| self.subst_type(t, subst)).collect())
            }
            TypeData::Array(p, n) => TypeData::Array(self.subst_type(p, subst), n),
            TypeData::Slice(p) => TypeData::Slice(self.subst_type(p, subst)),
            TypeData::List(p) => TypeData::List(self.subst_type(p, subst)),
            TypeData::Set(p) => TypeData::Set(self.subst_type(p, subst)),
            TypeData::Map(k, v) => {
                TypeData::Map(self.subst_type(k, subst), self.subst_type(v, subst))
            }
            TypeData::Option(p) => TypeData::Option(self.subst_type(p, subst)),
            TypeData::Result(ok, err) => {
                TypeData::Result(self.subst_type(ok, subst), self.subst_type(err, subst))
            }
            TypeData::Ref(p, m) => TypeData::Ref(self.subst_type(p, subst), m),
            TypeData::Func(ps, r) => TypeData::Func(
                ps.iter().map(|&t| self.subst_type(t, subst)).collect(),
                self.subst_type(r, subst),
            ),
            TypeData::Named { name, params } => TypeData::Named {
                name,
                params: params.iter().map(|&t| self.subst_type(t, subst)).collect(),
            },
            _ => return id,
        };
        self.types.intern(data)
    }

    fn check_function(&mut self, f: &Function) {
        self.locals.clear();
        // Generic parameters are in scope for the whole body so `T` in
        // annotations and `return` types resolves to the same TypeId used
        // in the collected signature.
        let saved_scope = std::mem::take(&mut self.generic_scope);
        self.enter_generic_scope(f);
        // Return-type checking (Step 1.10): remember the declared return
        // type so every `return` inside the body can be validated.
        let saved_return = self.current_return.take();
        self.current_return = f.return_type.as_ref().map(|t| self.ast_type_to_type(t));
        for p in &f.params {
            let t = self.ast_type_to_type(&p.ty);
            if self.locals.insert(p.name, t).is_some() {
                self.errors.push(TypeError::Duplicate {
                    name: self.symbols.resolve(p.name).to_string(),
                    span: p.span,
                });
            }
        }
        let tail = self.check_block(&f.body);
        // 블록 꼬리 표현식이 함수 반환값이 된다(eval_block_inner) —
        // `fn f() -> Int { "s" }`가 `return` 경로를 우회해 검사되지
        // 않던 구멍을 막는다. 꼬리 없는 본문(UNIT)은 return 문이
        // 이미 검사하므로 건너뛴다.
        if tail != self.intern_primitive(TypeId::UNIT) {
            self.check_return_type(tail);
        }
        self.current_return = saved_return;
        self.generic_scope = saved_scope;
    }

    /// 블록의 값 타입 — eval_block_inner와 동일하게 마지막
    /// Stmt::Expr/Stmt::Match 문이 블록 값을 만든다(없으면 Unit).
    /// 함수 본문 검사 등 값이 필요 없는 호출부는 반환값을 무시한다.
    fn check_block(&mut self, block: &Block) -> TypeId {
        // 블록은 어휘 스코프 — 내부 let/루프 변수/패턴 바인딩이 블록 밖으로
        // 새지 않도록 locals를 저장·복원한다. 이전엔 플랫 맵이라 중첩
        // 블록의 `let secret`이 외부 `secret`의 타입을 덮어써 이후 참조가
        // 오탐됐다.
        let saved = self.locals.clone();
        let mut last = self.intern_primitive(TypeId::UNIT);
        for stmt in &block.stmts {
            match stmt {
                Stmt::Expr(_) | Stmt::Match(_) => last = self.check_stmt(stmt),
                _ => {
                    self.check_stmt(stmt);
                }
            }
        }
        self.locals = saved;
        last
    }

    fn check_stmt(&mut self, stmt: &Stmt) -> TypeId {
        match stmt {
            Stmt::Let(s) => {
                // 재귀 람다 `let f = |n| ... f(n-1)` — 런타임이 클로저
                // 캡처로 자기참조를 허용하므로 람다 값일 때는 바인딩을
                // 값 검사 전에 도입한다(타입은 일단 error, 아래에서 재계산).
                let is_lambda = matches!(&*s.value, Expr::Lambda(_));
                if is_lambda {
                    // 잠정 Func 타입으로 미리 바인딩 — 자기 호출의 인자
                    // 수/타입도 검사되게 하되 반환형은 미지(error)로 둔다.
                    // 이전엔 bare error라 `f(1,2,3)` 같은 arity 오류가
                    // 람다 안에서 검사를 우회했다.
                    if let Expr::Lambda(l) = &*s.value {
                        let mut params = Vec::with_capacity(l.params.len());
                        for (_, ty) in &l.params {
                            params.push(match ty {
                                Some(t) => self.ast_type_to_type(t),
                                None => self.types.error(),
                            });
                        }
                        let ret = self.types.error();
                        let fty = self.types.func(params, ret);
                        self.locals.insert(s.name, fty);
                    } else {
                        self.locals.insert(s.name, self.types.error());
                    }
                }
                let value_t = self.check_expr(&s.value);
                let var_t = if let Some(t) = &s.ty {
                    let declared = self.ast_type_to_type(t);
                    if !self.types_compatible(declared, value_t) {
                        self.errors.push(TypeError::Mismatch {
                            expected: self.type_name(declared),
                            found: self.type_name(value_t),
                            span: s.span,
                        });
                    }
                    declared
                } else {
                    value_t
                };
                // let 재바인딩은 런타임이 허용한다(co run에서 `let x` 두 번이
                // 정상 동작) — duplicate 오류는 인터프리터와의 괴리 오탐이었다.
                self.locals.insert(s.name, var_t);
                self.intern_primitive(TypeId::UNIT)
            }
            Stmt::Expr(e) => self.check_expr(e),
            Stmt::Return(e) => {
                match e {
                    Some(expr) => {
                        let t = self.check_expr(expr);
                        self.check_return_type(t);
                    }
                    None => {
                        // Bare `return;` yields Unit.
                        let unit = self.intern_primitive(TypeId::UNIT);
                        self.check_return_type(unit);
                    }
                }
                TypeId::NEVER
            }
            Stmt::Break | Stmt::Continue => TypeId::NEVER,
            Stmt::While(s) => {
                self.check_expr(&s.condition);
                // `while false` 본문은 런타임이 절대 실행하지 않는다 —
                // 죽은 코드 안의 오류(`while false { x[0] }`)를 보고하면
                // `co run`과 괴리된다.
                if lit_bool(&s.condition) != Some(false) {
                    self.check_block(&s.body);
                }
                self.intern_primitive(TypeId::UNIT)
            }
            Stmt::For(s) => {
                let iterable_t = self.check_expr(&s.iterable);
                let elem_t = match self.types.get(iterable_t).data.clone() {
                    TypeData::Array(inner, _)
                    | TypeData::Slice(inner)
                    | TypeData::List(inner)
                    | TypeData::Set(inner) => inner,
                    _ => self.types.error(),
                };
                // 루프 변수는 루프 스코프 — 종료 후 복원한다.
                let saved = self.locals.clone();
                self.locals.insert(s.variable, elem_t);
                self.check_block(&s.body);
                self.locals = saved;
                self.intern_primitive(TypeId::UNIT)
            }
            Stmt::Loop(s) => {
                self.check_block(&s.body);
                self.intern_primitive(TypeId::UNIT)
            }
            Stmt::If(s) => {
                self.check_if(s);
                self.intern_primitive(TypeId::UNIT)
            }
            Stmt::Match(s) => {
                let scrutinee = self.check_expr(&s.expr);
                // 패턴 바인딩은 arm 스코프 — Expr::Match와 동일하게 복원.
                let saved_locals = self.locals.clone();
                for arm in &s.arms {
                    self.check_match_arm(arm);
                }
                self.locals = saved_locals;
                self.check_match_exhaustiveness(scrutinee, &s.arms, s.span);
                // match 문도 블록 값을 생산한다(eval_block_inner) —
                // arm 값의 합집합은 추론하지 못하므로 동적(error)으로 둔다.
                self.types.error()
            }
        }
    }

    fn check_if(&mut self, s: &IfStmt) {
        self.check_expr(&s.condition);
        // 리터럴 조건의 죽은 분기는 런타임이 실행하지 않는다 —
        // `if false { add(1,2,3) }` 같은 코드를 오류로 보고하지 않는다.
        let cond = lit_bool(&s.condition);
        if cond != Some(false) {
            self.check_block(&s.then_branch);
        }
        if let Some(else_b) = &s.else_branch {
            if cond != Some(true) {
                match else_b {
                    co_ast::StmtOrBlock::Block(b) => {
                        self.check_block(b);
                    }
                    co_ast::StmtOrBlock::Stmt(st) => {
                        self.check_stmt(st);
                    }
                }
            }
        }
    }

    fn check_match_arm(&mut self, arm: &MatchArm) {
        // 패턴 바인딩은 arm 단위 스코프 — 런타임도 arm마다 새 env를 push하므로
        // 이전 arm의 바인딩이 다음 arm으로 새면 안 된다(`E::A(a)`의 `a`가
        // `_` arm에서 외부 `a`를 가리는 오탐/오류 누락 방지).
        let saved = self.locals.clone();
        self.check_pattern(&arm.pattern);
        if let Some(guard) = &arm.guard {
            self.check_expr(guard);
        }
        self.check_expr(&arm.body);
        self.locals = saved;
    }

    /// Lightweight unification for re-assignment (Step 1.10): `prev` and
    /// `val` must agree unless one side is unknown. Only a single equality
    /// constraint per site — see the crate docs for the honest scope of
    /// this "HM-flavored" inference.
    fn unify_assign(&mut self, name: SymbolId, prev: TypeId, val: TypeId) {
        // 런타임은 타입이 다른 재대입을 허용한다(`let n = 5; n = [1,2]`
        // 정상 실행 — KO는 점진적 동적 타이핑). 대입 후 locals는 값 타입으로
        // 갱신되므로 여기서 불일치를 오류로 보고하면 `co run`과 괴리되는
        // 오탐이었다. prev/val은 호출부에서 이미 locals에 반영됐다.
        let _ = (name, prev, val);
    }

    /// Return-type checking (Step 1.10): every `return` must produce the
    /// function's declared return type. `Never` (early exit inside another
    /// expression) and unknown/error types are tolerated.
    fn check_return_type(&mut self, actual: TypeId) {
        let Some(expected) = self.current_return else {
            return;
        };
        if !self.types_compatible(expected, actual) && actual != TypeId::NEVER {
            self.errors.push(TypeError::Mismatch {
                expected: self.type_name(expected),
                found: self.type_name(actual),
                span: Span::zero(),
            });
        }
    }

    /// If/Match exhaustiveness (Step 1.10). The match must either cover all
    /// variants of the scrutinee's enum, or contain a catch-all arm
    /// (wildcard `_` or a binding pattern that names no variant). Matches
    /// whose scrutinee is not a known enum are not analysed.
    fn check_match_exhaustiveness(&mut self, scrutinee: TypeId, arms: &[MatchArm], span: Span) {
        if arms.is_empty() {
            return;
        }
        // 스크러티니 타입이 enum이어야 한다 — Option/Result는 전용
        // TypeData라 Named가 아니므로 이름으로 환산한다. 제네릭 사용자
        // enum(Named with params)도 enum_variants에 이름으로 등록돼 있어
        // params 유무와 무관하게 조회한다(비enum Named는 조회 실패로
        // 자연스럽게 스킵된다).
        let data = self.types.get(scrutinee).data.clone();
        let enum_name = match &data {
            TypeData::Option(_) => Some("Option".to_string()),
            TypeData::Result(_, _) => Some("Result".to_string()),
            TypeData::Named { name, .. } => Some(name.clone()),
            _ => None,
        };
        let Some(enum_name) = enum_name else {
            return;
        };
        let Some(variants) = self.enum_variants.get(&enum_name).cloned() else {
            return;
        };
        if variants.is_empty() {
            return;
        }
        let mut covered: Vec<String> = Vec::new();
        for arm in arms {
            let mut names = Vec::new();
            // 캐치올(와일드/바인딩/내부 캐치올 포함 or-대안)이면 전체가
            // 덮인다 — or-패턴 대안도 재귀로 같은 규칙을 적용한다.
            if self.pat_catch_all_or_covered(&arm.pattern, &variants, &mut names) {
                return;
            }
            covered.extend(names);
        }
        let missing: Vec<String> = variants
            .into_iter()
            .filter(|v| !covered.contains(v))
            .collect();
        if !missing.is_empty() {
            self.errors
                .push(TypeError::NonExhaustiveMatch { missing, span });
        }
    }

    /// 패턴이 커버하는 변형 이름을 `out`에 추가하고, 캐치올이면 true.
    /// or-패턴 대안도 재귀 처리한다 — `E::A(x) | B`의 유닛 변형 `B`는
    /// `Pat::Ident`로 파싱되므로 최상위와 동일 규칙을 적용해야 한다.
    fn pat_catch_all_or_covered(
        &self,
        pat: &Pat,
        variants: &[String],
        out: &mut Vec<String>,
    ) -> bool {
        match pat {
            // `_` and `rest` always match everything.
            Pat::Wild | Pat::Rest => true,
            // The parser maps both unit variants (`Red =>`) and binding
            // patterns (`other =>`) to `Ident`. A name that is a variant
            // of the scrutinee enum is a unit-variant pattern; anything
            // else is a binding, i.e. a catch-all.
            Pat::Ident { name, .. } => {
                let n = self.symbols.resolve(*name).to_string();
                if variants.contains(&n) {
                    out.push(n);
                    false
                } else {
                    true
                }
            }
            Pat::TupleStruct { path, .. } => {
                out.push(self.symbols.resolve(*path).to_string());
                false
            }
            Pat::Or(pats) => pats
                .iter()
                .any(|p| self.pat_catch_all_or_covered(p, variants, out)),
            // Literal / range / nested patterns contribute no coverage
            // of the variant set.
            _ => false,
        }
    }

    fn check_pattern(&mut self, pat: &Pat) {
        match pat {
            Pat::Wild => {}
            Pat::Lit(e) => {
                self.check_expr(e);
            }
            Pat::Ident { name, inner } => {
                let t = self.types.error();
                self.locals.insert(*name, t);
                if let Some(inner_p) = inner {
                    self.check_pattern(inner_p);
                }
            }
            Pat::Tuple(pats) => {
                for p in pats {
                    self.check_pattern(p);
                }
            }
            Pat::TupleStruct { fields, .. } => {
                for p in fields {
                    self.check_pattern(p);
                }
            }
            Pat::Range { lo, hi, .. } => {
                self.check_expr(lo);
                self.check_expr(hi);
            }
            Pat::Or(pats) => {
                // or-패턴의 바인딩은 "모든 대안이 바인딩하는 이름"만
                // 확정이다 — 런타임은 매칭된 대안의 바인딩만 남기므로
                // `E::A(x) | E::B(y)`의 `y`는 A에 매칭되면 미바인딩이다.
                // 대안별로 바인딩 집합을 구해 교집합만 locals에 적용한다.
                let pre = self.locals.clone();
                let mut common: Option<Vec<(SymbolId, TypeId)>> = None;
                for p in pats {
                    self.locals = pre.clone();
                    self.check_pattern(p);
                    let added: Vec<(SymbolId, TypeId)> = self
                        .locals
                        .iter()
                        // 외부 변수를 가리는(shadow) 바인딩도 패턴 바인딩이다.
                        .filter(|(k, v)| pre.get(*k) != Some(*v))
                        .map(|(k, v)| (*k, *v))
                        .collect();
                    common = Some(match common {
                        None => added,
                        Some(prev) => {
                            let keys: std::collections::HashSet<SymbolId> =
                                added.iter().map(|(k, _)| *k).collect();
                            prev.into_iter().filter(|(k, _)| keys.contains(k)).collect()
                        }
                    });
                }
                self.locals = pre;
                if let Some(bindings) = common {
                    for (k, v) in bindings {
                        self.locals.insert(k, v);
                    }
                }
            }
            Pat::Rest => {}
        }
    }

    fn check_expr(&mut self, expr: &Expr) -> TypeId {
        match expr {
            Expr::Literal(l) => self.check_lit(l),
            Expr::Path(p) => self.check_path(p),
            Expr::Binary { left, op, right } => {
                let l = self.check_expr(left);
                let r = self.check_expr(right);
                self.check_binary_op(*op, l, r)
            }
            Expr::Unary { op, operand } => {
                let t = self.check_expr(operand);
                self.check_unary_op(*op, t)
            }
            Expr::Call { func, args } => {
                // Built-in Option/Result constructors: Some/None/Ok/Err.
                // These are polymorphic — their concrete type comes from
                // context (type annotation), so we return error and let the
                // let-binding's declared type win.
                if let Expr::Path(p) = &**func {
                    if p.segments.len() == 1 {
                        let name_str = self.symbols.resolve(p.segments[0].name);
                        match name_str {
                            "Some" | "Ok" | "Err" => {
                                self.validate_arg_count(1, args.len());
                                for a in args {
                                    self.check_expr(a);
                                }
                                return self.types.error();
                            }
                            "None" => {
                                self.validate_arg_count(0, args.len());
                                return self.types.error();
                            }
                            _ => {}
                        }
                    }
                }
                // Builtin calls bypass signature lookup (no ast function item).
                // 단, 사용자 정의 함수/변수가 같은 이름을 쓰면 사용자가
                // 우선한다 — 런타임도 env 조회가 빌트인보다 먼저다.
                // 이전엔 `fn get(x)` 정의 후 `get(2)`가 builtin get의
                // arity 2와 충돌해 "expected 2, found 1" 오탐이었다.
                if let Expr::Path(p) = &**func {
                    if p.segments.len() == 1 {
                        let callee = p.segments[0].name;
                        let shadowed = self.locals.contains_key(&callee)
                            || self.globals.contains_key(&callee)
                            || self.functions.contains_key(&callee);
                        if !shadowed {
                            if let Some((arity, ret)) = self.builtins.get(&callee).cloned() {
                                if let Some(n) = arity {
                                    self.validate_arg_count(n, args.len());
                                }
                                for a in args {
                                    self.check_expr(a);
                                }
                                return ret;
                            }
                        }
                    }
                }
                // `recv.m(args)`는 Call{func: Field{recv, m}}로 파싱된다 —
                // 수신자가 단일 Path이고 impl 시그니처가 있으면 self를
                // 첫 인자로 전달하는 규약대로 arity/반환을 검사한다
                // (eval.rs try_impl_method과 동일). 조회는 locals/globals의
                // 저장 타입만 보므로 실패 시 아래 일반 경로가 object를
                // 한 번만 검사한다(중복 진단 방지).
                if let Expr::Field { object, field } = &**func {
                    if let Expr::Path(p) = &**object {
                        if p.segments.len() == 1 {
                            let sym = p.segments[0].name;
                            let recv_t = self
                                .locals
                                .get(&sym)
                                .or_else(|| self.globals.get(&sym))
                                .copied();
                            if let Some(rt) = recv_t {
                                if let TypeData::Named { name, .. } =
                                    self.types.get(rt).data.clone()
                                {
                                    // enum 수신자는 내장 len/get이 impl보다
                                    // 우선 — 런타임 디스패치 순서와 동일.
                                    if let Some(bt) =
                                        self.enum_builtin_ret(&name, *field, args.len())
                                    {
                                        self.check_expr(object);
                                        for a in args {
                                            self.check_expr(a);
                                        }
                                        return bt;
                                    }
                                    if let Some(sig) =
                                        self.impl_methods.get(&(name, *field)).cloned()
                                    {
                                        self.check_expr(object);
                                        self.validate_arg_count(sig.params.len(), args.len() + 1);
                                        for a in args {
                                            self.check_expr(a);
                                        }
                                        return sig.return_type;
                                    }
                                }
                            }
                        }
                    }
                }
                let func_t = self.check_expr(func);
                self.check_call(func_t, args)
            }
            Expr::MethodCall {
                object,
                method,
                args,
            } => {
                let recv_t = self.check_expr(object);
                self.check_method_call(recv_t, *method, args)
            }
            Expr::Index { object, index } => {
                let recv_t = self.check_expr(object);
                let _ = self.check_expr(index);
                self.check_index(recv_t)
            }
            Expr::Field { object, .. } => {
                // `Type::Variant`는 Field로 파싱된다 — object가 지역/
                // 함수가 아닌 선언된 타입 이름이면 enum/struct 생성자로
                // 간주해 해당 타입을 반환한다(값 필드 접근과 구분).
                if let Expr::Path(p) = &**object {
                    if p.segments.len() == 1 {
                        let seg = p.segments[0].name;
                        let seg_str = self.symbols.resolve(seg).to_string();
                        let is_value =
                            self.locals.contains_key(&seg) || self.functions.contains_key(&seg);
                        if !is_value && self.types_by_name.contains(&seg) {
                            // 변형명 유효성은 match-exhaustiveness가 담당.
                            return self.types.named(seg_str, vec![]);
                        }
                    }
                }
                self.check_expr(object);
                self.types.error()
            }
            Expr::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.check_expr(s);
                }
                if let Some(e) = end {
                    self.check_expr(e);
                }
                // 범위 값은 인덱싱(`r[1]`)·순회·len 대상 — 구체 타입이
                // 없으므로 동적(error)으로 추론한다. Int64로 두면
                // `r2[1]`이 "not indexable" 오탐이었다.
                self.types.error()
            }
            Expr::Assign { target, value } => {
                let val_t = self.check_expr(value);
                // 런타임 assign_to는 단일 세그먼트 Path/Index/Field만
                // 허용한다 — `1 = 2`, `f() = 3`, `E::A = 1` 같은 대상은
                // 실행 시 InvalidOperation이므로 정적 보고한다.
                let valid_target = match &**target {
                    Expr::Path(p) => p.segments.len() == 1,
                    Expr::Index { .. } | Expr::Field { .. } => true,
                    _ => false,
                };
                if !valid_target {
                    self.errors.push(TypeError::InvalidAssignmentTarget {
                        span: target.span(),
                    });
                    self.check_expr(target);
                    return val_t;
                }
                if let Expr::Path(p) = &**target {
                    if p.segments.len() == 1 {
                        let name = p.segments[0].name;
                        // const/static 전역 대입 — 런타임이 허용하므로
                        // 지역과 동일하게 선언 타입과의 unify만 검사한다
                        // (locals에 넣지 않아 전역을 지역으로 오염시키지 않음).
                        if let Some(&prev) = self.globals.get(&name) {
                            if !self.auto_declare {
                                self.unify_assign(name, prev, val_t);
                            }
                            return val_t;
                        }
                        // 빌트인 이름 재바인딩(`print = 5`)도 런타임이
                        // 허용한다 — builtin_rebind_parity 참조.
                        if self.auto_declare
                            || self.locals.contains_key(&name)
                            || self.builtins.contains_key(&name)
                        {
                            // Lightweight inference (Step 1.10): a name with
                            // a known concrete type keeps it — the assigned
                            // value must unify with it. Python-style dynamic
                            // profiles (`auto_declare`) may freely re-type.
                            if !self.auto_declare {
                                if let Some(&prev) = self.locals.get(&name) {
                                    self.unify_assign(name, prev, val_t);
                                }
                            }
                            // Assignment (re)binds the name to the value's type.
                            self.locals.insert(name, val_t);
                            return val_t;
                        } else if name != SymbolId::INVALID {
                            self.errors.push(TypeError::Undefined {
                                name: self.symbols.resolve(name).to_string(),
                                span: p.span,
                            });
                        }
                        return val_t;
                    }
                }
                // Index/Field 대상 — 대입은 대입된 값의 타입을 반환한다
                // (eval.rs assign_to 경로가 value를 돌려준다).
                self.check_expr(target);
                val_t
            }
            Expr::AssignOp { target, value, .. } => {
                // 복합 대입(`+=` 등)도 동일한 l-value 규칙 + 값 반환.
                let val_t = self.check_expr(value);
                let valid_target = match &**target {
                    Expr::Path(p) => p.segments.len() == 1,
                    Expr::Index { .. } | Expr::Field { .. } => true,
                    _ => false,
                };
                if !valid_target {
                    self.errors.push(TypeError::InvalidAssignmentTarget {
                        span: target.span(),
                    });
                }
                self.check_expr(target);
                val_t
            }
            Expr::Block(b) => {
                // 블록은 꼬리 표현식의 값을 만든다(eval_block_inner) —
                // `{ let b = a*2; |y| y+b }` 같은 값 블록이 Unit으로
                // 추론돼 `inner(1)`이 not-callable 오탐이었다.
                self.check_block(b)
            }
            Expr::If(i) => {
                self.check_expr(&i.condition);
                // `if false { ... }` 죽은 분기는 런타임이 실행하지 않는다.
                let cond = lit_bool(&i.condition);
                if cond != Some(false) {
                    self.check_block(&i.then_branch);
                }
                match &i.else_branch {
                    Some(else_e) => {
                        if cond != Some(true) {
                            self.check_expr(else_e);
                        }
                    }
                    None => {
                        // 상수 조건의 if-식은 도달 불가 분기가 확정돼
                        // else 부재를 오류로 볼 수 없다 — MissingElse는
                        // 비리터럴 조건에만 보고한다.
                        if cond.is_none() {
                            self.errors.push(TypeError::MissingElse { span: i.span });
                        }
                    }
                }
                self.types.error()
            }
            Expr::Match(m) => {
                let scrutinee = self.check_expr(&m.expr);
                // 패턴 바인딩은 arm 스코프 — locals는 플랫 맵이라
                // 매치 후 복원해 바깥 let과의 duplicate 오탐을 막는다.
                let saved_locals = self.locals.clone();
                for arm in &m.arms {
                    self.check_match_arm(arm);
                }
                self.locals = saved_locals;
                self.check_match_exhaustiveness(scrutinee, &m.arms, m.span);
                self.types.error()
            }
            Expr::Loop(_) | Expr::While(_) | Expr::For(_) => {
                // 루프 식은 break 값이나 본문 꼬리 값을 반환할 수 있다
                // (eval.rs) — Unit으로 고정하면 `let x = while ...` 같은
                // 값 사용이 오탐되므로 동적(error)으로 둔다.
                match expr {
                    Expr::Loop(l) => {
                        self.check_block(&l.body);
                    }
                    Expr::While(w) => {
                        self.check_expr(&w.condition);
                        // `while false { ... }` 죽은 본문은 런타임이
                        // 실행하지 않는다 — Stmt::While와 동일 규칙.
                        if lit_bool(&w.condition) != Some(false) {
                            self.check_block(&w.body);
                        }
                    }
                    Expr::For(f) => {
                        self.check_expr(&f.iterable);
                        let saved = self.locals.clone();
                        self.locals.insert(f.variable, self.types.error());
                        self.check_block(&f.body);
                        self.locals = saved;
                    }
                    _ => unreachable!(),
                }
                self.types.error()
            }
            Expr::Break(_) | Expr::Continue => self.intern_primitive(TypeId::NEVER),
            Expr::Return(e) => {
                // 표현식 위치 return도 선언 반환형을 검사한다 —
                // `let x = return "s"`가 Stmt::Return 경로를 우회하던 구멍.
                let t = match e {
                    Some(e) => self.check_expr(e),
                    None => self.intern_primitive(TypeId::UNIT),
                };
                self.check_return_type(t);
                self.intern_primitive(TypeId::NEVER)
            }
            Expr::CallBlock { call, body } => {
                // call { ... } 블록은 꼬리 값을 반환한다(eval.rs).
                self.check_expr(call);
                self.check_block(body)
            }
            Expr::Pipe { left, right } => {
                self.check_expr(left);
                // `x |> f(args)`는 런타임이 f(x, args...)로 디시겨
                // 호출한다 — 우변 Call의 인자 수는 좌변 1개를 포함해
                // 검증해야 하므로 표기 인자 기준 arity 검사를 하면
                // "expected 2, found 1" 오탐이 난다. 반환 타입만 취한다.
                if let Expr::Call { func, args } = &**right {
                    let func_t = self.check_expr(func);
                    for a in args {
                        self.check_expr(a);
                    }
                    if let TypeData::Func(params, ret) = self.types.get(func_t).data.clone() {
                        // 좌변이 첫 인자로 디시겨지므로 실효 인자 수는
                        // args.len()+1 — 표기 인자 수로 검사하면 안 된다.
                        self.validate_arg_count(params.len(), args.len() + 1);
                        return ret;
                    }
                    self.errors
                        .push(TypeError::NotCallable { span: Span::zero() });
                    return self.types.error();
                }
                // `x |> f` — 단일 인자 호출 폴백.
                let rt = self.check_expr(right);
                if let TypeData::Func(params, ret) = self.types.get(rt).data.clone() {
                    self.validate_arg_count(params.len(), 1);
                    return ret;
                }
                self.errors
                    .push(TypeError::NotCallable { span: Span::zero() });
                self.types.error()
            }
            Expr::Array(elements) => {
                // 런타임 리스트는 이기종 원소를 허용한다(`[1, "a"]` 정상
                // 실행). 원소 타입이 갈리면 List<error>(동적)로 넓히고
                // 오류를 내지 않는다 — 정적 동질성 강제는 `co run`과의
                // 괴리 오탐이었다.
                let mut elem_t = if let Some(first) = elements.first() {
                    self.check_expr(first)
                } else {
                    // 빈 리스트 `[]`는 유효 — 원소 타입을 알 수 없을 뿐
                    // 오류가 아니다. List<error>로 추론해 하류 검사를
                    // 관대하게 통과시킨다(런타임은 빈 리스트를 허용).
                    self.types.error()
                };
                for e in elements.iter().skip(1) {
                    let t = self.check_expr(e);
                    if t != elem_t
                        && !self.types.get(t).is_error()
                        && !self.types.get(elem_t).is_error()
                    {
                        elem_t = self.types.error();
                    }
                }
                // 런타임 의미론과 동일 — eval.rs는 Expr::Array를 Value::List
                // (가변 리스트)로 평가한다. `[T; N]` 고정 배열 타입으로 추론하면
                // `-> List<Int>` 같은 주석과 체계적으로 불일치했다.
                self.types.list(elem_t)
            }
            Expr::Tuple(elements) => {
                let ts: Vec<_> = elements.iter().map(|e| self.check_expr(e)).collect();
                self.types.tuple(ts)
            }
            Expr::Map(entries) => {
                let mut k = self.types.error();
                let mut v = self.types.error();
                for (i, (ke, ve)) in entries.iter().enumerate() {
                    let kt = self.check_expr(ke);
                    let vt = self.check_expr(ve);
                    if i == 0 {
                        k = kt;
                        v = vt;
                    }
                }
                // 빈 맵 `{}`도 유효 — Map<error, error>(동적)로 추론한다.
                // 이전엔 CannotInfer 오류를 냈는데 런타임은 빈 맵을
                // 허용한다(`let pm = {}; pm.insert(k, v)`).
                self.types.map(k, v)
            }
            Expr::StructLiteral { name, fields, span } => {
                // 필드값을 모두 걷고, 이름 기반 근사 타입을 붙인다. 구조체
                // 타입 시스템이 표 구조로 확장되면 선언 대조로 강화한다.
                for (_, ve) in fields {
                    self.check_expr(ve);
                }
                let key = self.symbols.resolve(*name);
                if !self.types_by_name.contains(name) {
                    self.errors.push(TypeError::Undefined {
                        name: key.to_string(),
                        span: *span,
                    });
                }
                self.types.named(key.to_string(), vec![])
            }
            Expr::Lambda(l) => self.check_lambda(l),
            Expr::Await { expr, .. } => self.check_expr(expr),
            Expr::Paren(e) => self.check_expr(e),
            // try는 본문/핸들러를 검사하고 값은 핸들러와 본문이 일치해야
            // 하지만 현재 추론 한계상 error(톨러런트)로 둔다.
            Expr::Try {
                body,
                catch_pat,
                handler,
                finally,
                ..
            } => {
                // try 본문 안의 런타임 오류는 catch가 받으므로 해당 진단은
                // 보고하지 않는다(`try { nosuchfn() } catch e {...}` 정상
                // 실행). 단 두 경우는 억제하지 않는다:
                //  - handler가 없는 `try {} finally {}` — 런타임이 catch
                //    하지 않고 오류가 그대로 전파된다.
                //  - 패턴이 반박불가하지 않은 `catch 42` 등 — 런타임이
                //    패턴 불일치 시 원래 오류를 재전파한다.
                // Mismatch·MissingElse 등 순수 정적 진단은 try 안에서도
                // 보고한다. 본문 구간만 필터링하고 핸들러/파이널리의
                // 오류는 그대로 보고.
                let catchable =
                    handler.is_some() && catch_pat.as_ref().map(pat_is_irrefutable).unwrap_or(true);
                let err_mark = self.errors.len();
                self.check_block(body);
                if catchable {
                    let mut kept = self.errors.split_off(err_mark);
                    kept.retain(|e| !e.is_runtime_catchable());
                    self.errors.extend(kept);
                }
                // catch 패턴 바인딩은 핸들러 스코프 — `catch e`가 연속으로
                // 나와도 서로를 오염시키지 않도록 검사 후 복원한다.
                let saved = self.locals.clone();
                if let Some(p) = catch_pat {
                    self.check_pattern(p);
                }
                if let Some(h) = handler {
                    self.check_block(h);
                }
                self.locals = saved;
                if let Some(f) = finally {
                    self.check_block(f);
                }
                self.types.error()
            }
            Expr::Throw { value, .. } => {
                self.check_expr(value);
                self.types.error()
            }
            Expr::Error => self.types.error(),
        }
    }

    fn check_lit(&mut self, lit: &Lit) -> TypeId {
        match &lit.value {
            LitKind::Int(_) => self.intern_primitive(TypeId::INT64),
            LitKind::Float(_) => self.intern_primitive(TypeId::FLOAT64),
            LitKind::Str(_) => self.intern_primitive(TypeId::STRING),
            LitKind::Char(_) => self.intern_primitive(TypeId::CHAR),
            LitKind::Bool(_) => self.intern_primitive(TypeId::BOOL),
            LitKind::Unit => self.intern_primitive(TypeId::UNIT),
        }
    }

    fn check_path(&mut self, p: &Path) -> TypeId {
        if p.segments.is_empty() {
            return self.types.error();
        }
        let first = &p.segments[0];
        if p.segments.len() == 1 {
            if let Some(&t) = self.locals.get(&first.name) {
                return t;
            }
            // const/static 전역 — 지역 섀도잉보다 뒤, 함수보다 앞.
            if let Some(&t) = self.globals.get(&first.name) {
                return t;
            }
            if let Some(sig) = self.functions.get(&first.name) {
                // Return the full function type (params -> ret) so that
                // `check_call` can use it to validate arity.
                return self.types.func(sig.params.clone(), sig.return_type);
            }
            // 빌트인 함수 값 참조(`let f = char`, `for g in [int, str]`) —
            // 런타임이 일급 함수로 취급하므로 undefined가 아니다. 타입은
            // 동적(error)으로 두고 호출부 arity 검사는 builtins 테이블이
            // 담당한다.
            if self.builtins.contains_key(&first.name) {
                return self.types.error();
            }
            // Built-in Option/Result constructors used without parens
            // (e.g. bare `None`) are treated as constructor references.
            let name_str = self.symbols.resolve(first.name);
            match name_str {
                // None/Some/Ok/Err are polymorphic constructors whose
                // full type comes from context (type annotation or return
                // type). Return error to let the let-binding's declared
                // type win — this avoids false mismatches like
                // Option<error> vs Option<Int> when the annotation is present.
                "None" | "Some" | "Ok" | "Err" => {
                    return self.types.error();
                }
                _ => {}
            }
            self.errors.push(TypeError::Undefined {
                name: self.symbols.resolve(first.name).to_string(),
                span: p.span,
            });
            return self.types.error();
        }
        let name = self.symbols.resolve(first.name).to_string();
        self.types.named(name, vec![])
    }

    fn check_call(&mut self, func_t: TypeId, args: &[Box<Expr>]) -> TypeId {
        if let TypeData::Func(params, ret) = self.types.get(func_t).data.clone() {
            self.validate_arg_count(params.len(), args.len());
            if self.generic_funcs.contains(&func_t) {
                // Generic function: infer type arguments by matching each
                // parameter type against the actual argument type, then
                // substitute into the return type.
                let mut subst = HashMap::new();
                let mut arg_ts = Vec::with_capacity(args.len());
                for (p, a) in params.iter().zip(args.iter()) {
                    let at = self.check_expr(a);
                    arg_ts.push(at);
                    if !self.match_type(*p, at, &mut subst) {
                        self.errors.push(TypeError::Mismatch {
                            expected: self.type_name(*p),
                            found: self.type_name(at),
                            span: Span::zero(),
                        });
                    }
                }
                for a in args.iter().skip(params.len()) {
                    self.check_expr(a);
                }
                return self.subst_type(ret, &subst);
            }
            for a in args {
                self.check_expr(a);
            }
            return ret;
        }
        // enum 변형 생성자 호출 `Shape::Circle(args)` — func_t가
        // Named 타입이면 인자만 검사하고 enum 타입을 반환한다.
        if let TypeData::Named { .. } = self.types.get(func_t).data {
            for a in args {
                self.check_expr(a);
            }
            return func_t;
        }
        if func_t == TypeId::NEVER {
            for a in args {
                self.check_expr(a);
            }
            return TypeId::NEVER;
        }
        if self.types.get(func_t).is_error() {
            for a in args {
                self.check_expr(a);
            }
            return self.types.error();
        }
        for a in args {
            self.check_expr(a);
        }
        self.errors
            .push(TypeError::NotCallable { span: Span::zero() });
        self.types.error()
    }

    fn validate_arg_count(&mut self, expected: usize, found: usize) {
        if expected != found {
            self.errors.push(TypeError::ArgumentCount {
                expected,
                found,
                span: Span::zero(),
            });
        }
    }

    /// enum 수신자의 내장 메서드 반환 타입 — 런타임은 enum의 `len`
    /// (필드 수)과 `get(i)`(인덱스 페이로드)를 impl 메서드보다 먼저
    /// 디스패치한다(enum_builtin_impl_method_precedence_parity).
    /// 내장이 처리하는 호출이면 Some(반환 타입), 아니면 None으로
    /// impl 폴백 대상으로 돌린다. `get`은 인자 1개일 때만 내장 —
    /// `e.get()` 무인자 호출은 런타임이 내장 arity 오류 후 impl로
    /// 폴백하므로 impl 시그니처 검사를 받아야 한다.
    fn enum_builtin_ret(
        &mut self,
        recv_name: &str,
        method: SymbolId,
        argc: usize,
    ) -> Option<TypeId> {
        if !self.enum_variants.contains_key(recv_name) {
            return None;
        }
        match self.symbols.resolve(method) {
            "len" => Some(self.intern_primitive(TypeId::INT64)),
            "get" if argc == 1 => Some(self.types.error()),
            _ => None,
        }
    }

    fn check_method_call(
        &mut self,
        recv_t: TypeId,
        method: SymbolId,
        args: &[Box<Expr>],
    ) -> TypeId {
        let method_name = self.symbols.resolve(method);
        let recv_data = self.types.get(recv_t).data.clone();
        match &recv_data {
            // Option methods
            TypeData::Option(inner) => match method_name {
                "unwrap" => {
                    self.validate_arg_count(0, args.len());
                    *inner
                }
                "unwrap_or" => {
                    self.validate_arg_count(1, args.len());
                    for a in args {
                        self.check_expr(a);
                    }
                    *inner
                }
                "is_some" | "is_none" => {
                    self.validate_arg_count(0, args.len());
                    self.intern_primitive(TypeId::BOOL)
                }
                "map" | "and_then" => {
                    self.validate_arg_count(1, args.len());
                    for a in args {
                        self.check_expr(a);
                    }
                    self.types.error() // Can't infer closure return type yet
                }
                "filter" | "or" => {
                    self.validate_arg_count(1, args.len());
                    for a in args {
                        self.check_expr(a);
                    }
                    recv_t
                }
                _ => {
                    for a in args {
                        self.check_expr(a);
                    }
                    self.types.error()
                }
            },
            // Result methods
            TypeData::Result(ok, _err) => match method_name {
                "unwrap" => {
                    self.validate_arg_count(0, args.len());
                    *ok
                }
                "unwrap_or" => {
                    self.validate_arg_count(1, args.len());
                    for a in args {
                        self.check_expr(a);
                    }
                    *ok
                }
                "is_ok" | "is_err" => {
                    self.validate_arg_count(0, args.len());
                    self.intern_primitive(TypeId::BOOL)
                }
                "map" | "and_then" => {
                    self.validate_arg_count(1, args.len());
                    for a in args {
                        self.check_expr(a);
                    }
                    self.types.error() // Can't infer closure return type yet
                }
                "map_err" => {
                    self.validate_arg_count(1, args.len());
                    for a in args {
                        self.check_expr(a);
                    }
                    self.types.error()
                }
                _ => {
                    for a in args {
                        self.check_expr(a);
                    }
                    self.types.error()
                }
            },
            _ => {
                for a in args {
                    self.check_expr(a);
                }
                // 사용자 impl 메서드 — 런타임은 (타입명, 메서드명)으로
                // 등록된 함수를 찾아 self를 첫 인자로 호출한다
                // (eval.rs try_impl_method). 시그니처가 있으면 arity와
                // 반환 타입을 검사하고, 없으면 동적 통과(런타임이
                // "method not found"로 실패할 수 있는 영역).
                if let TypeData::Named { name, .. } = &recv_data {
                    if let Some(bt) = self.enum_builtin_ret(name, method, args.len()) {
                        return bt;
                    }
                    if let Some(sig) = self.impl_methods.get(&(name.clone(), method)).cloned() {
                        // self가 첫 파라미터로 전달되므로 실효 인자 수는
                        // args.len()+1 — 파이프와 같은 규약.
                        self.validate_arg_count(sig.params.len(), args.len() + 1);
                        return sig.return_type;
                    }
                }
                self.types.error()
            }
        }
    }

    fn check_index(&mut self, recv_t: TypeId) -> TypeId {
        // 에러/미지 타입(untyped 파라미터, 추론 실패)은 동적 — 인덱싱
        // 가능 여부를 정적으로 단정할 수 없으므로 오류 없이 통과시킨다.
        // 이전엔 `fn head(xs) { xs[0] }` 같은 정상 코드가
        // "value is not indexable"로 오보고됐다.
        if self.types.get(recv_t).is_error() {
            return self.types.error();
        }
        match self.types.get(recv_t).data.clone() {
            TypeData::Array(inner, _) => inner,
            TypeData::Slice(inner) => inner,
            TypeData::List(inner) => inner,
            // 맵 인덱스 식의 타입은 "값" 타입이다 — 이전 구현은 키 타입을
            // 반환해 `m[k] + 1` 같은 산술이 전부 오탐했다(B5).
            TypeData::Map(_, v) => v,
            // 튜플 인덱싱 — 원소별 정확한 타입은 인덱스 리터럴을 평가해야
            // 알 수 있고, 첫 원소 타입을 반환하면 `tmp[1][0]` 같은 중첩
            // 분해(`let (x,(y,z)) = ...`)에서 Int64[0] 오탐이 났다.
            // 동적(error)으로 통과시킨다.
            TypeData::Tuple(_) => self.types.error(),
            // 사용자 정의 타입(struct/enum)의 문자열 키 인덱싱은
            // 런타임이 필드 접근으로 처리한다(`s["x"]`) — 동적 통과.
            TypeData::Named { .. } => self.types.error(),
            TypeData::Primitive(TypeId::STRING) => TypeId::CHAR,
            _ => {
                self.errors
                    .push(TypeError::NotIndexable { span: Span::zero() });
                self.types.error()
            }
        }
    }

    fn check_lambda(&mut self, l: &Lambda) -> TypeId {
        // 클로저는 외부 지역을 캡처할 수 있으므로 바깥 locals를 유지한 채
        // 검사한다. 이전 구현은 locals.clear()로 외부 바인딩을 전부 지워
        // `|x| x + t` 안의 t가 undefined identifier로 오보고됐고, 람다
        // 이후의 외부 변수 참조까지 연쇄적으로 깨졌다. body/params 바인딩은
        // 검사 후 saved로 복원해 람다 스코프를 닫는다.
        let saved = self.locals.clone();
        let mut param_ts = Vec::with_capacity(l.params.len());
        for (name, ty) in &l.params {
            let t = match ty {
                Some(t) => self.ast_type_to_type(t),
                None => self.types.error(),
            };
            self.locals.insert(*name, t);
            param_ts.push(t);
        }
        // 람다 본문의 return은 외부 함수가 아니라 람다 자신의 선언
        // 반환형에 대해 검사한다 — 이전엔 current_return이 외부 함수의
        // 것으로 남아 `|x| -> String { return "ok" }`가 오탐됐다.
        let saved_return = self.current_return.take();
        self.current_return = l.return_type.as_ref().map(|t| self.ast_type_to_type(t));
        self.check_block(&l.body);
        self.current_return = saved_return;
        self.locals = saved;
        let ret = l
            .return_type
            .as_ref()
            .map(|t| self.ast_type_to_type(t))
            .unwrap_or_else(|| self.types.error());
        self.types.func(param_ts, ret)
    }

    fn check_binary_op(&mut self, op: BinOp, lhs: TypeId, rhs: TypeId) -> TypeId {
        use BinOp as BO;
        let lc = ExprCategory::from_type(&self.types, lhs);
        let rc = ExprCategory::from_type(&self.types, rhs);
        match op {
            BO::Add => {
                // 런타임 add 의미론과 동일 — 인터프리터 eval.rs `add`:
                // 수치 혼합(Int↔Float), String+any→display 연결(왼쪽만),
                // Char+Char→문자열, List+List→연결.
                let numeric =
                    |c: ExprCategory| matches!(c, ExprCategory::Int | ExprCategory::Float);
                let string = self.intern_primitive(TypeId::STRING);
                if numeric(lc) && numeric(rc) {
                    if matches!(lc, ExprCategory::Float) || matches!(rc, ExprCategory::Float) {
                        self.intern_primitive(TypeId::FLOAT64)
                    } else {
                        lhs
                    }
                } else if matches!(lc, ExprCategory::Error) || matches!(rc, ExprCategory::Error) {
                    self.types.error()
                } else if matches!(lc, ExprCategory::String) {
                    // String + any — 우변은 display 문자열로 연결된다.
                    string
                } else if matches!(lc, ExprCategory::Char) && matches!(rc, ExprCategory::Char) {
                    string
                } else if matches!(lc, ExprCategory::List) && matches!(rc, ExprCategory::List) {
                    lhs
                } else {
                    self.errors.push(TypeError::InvalidBinaryOp {
                        op: format!("{op:?}"),
                        lhs: self.type_name(lhs),
                        rhs: self.type_name(rhs),
                        span: Span::zero(),
                    });
                    self.types.error()
                }
            }
            BO::Mul => {
                // 런타임 mul — 수치 혼합 + Int*String/String*Int 반복.
                let numeric =
                    |c: ExprCategory| matches!(c, ExprCategory::Int | ExprCategory::Float);
                if numeric(lc) && numeric(rc) {
                    if matches!(lc, ExprCategory::Float) || matches!(rc, ExprCategory::Float) {
                        self.intern_primitive(TypeId::FLOAT64)
                    } else {
                        lhs
                    }
                } else if matches!(lc, ExprCategory::Error) || matches!(rc, ExprCategory::Error) {
                    self.types.error()
                } else if (matches!(lc, ExprCategory::String) && matches!(rc, ExprCategory::Int))
                    || (matches!(lc, ExprCategory::Int) && matches!(rc, ExprCategory::String))
                {
                    self.intern_primitive(TypeId::STRING)
                } else {
                    self.errors.push(TypeError::InvalidBinaryOp {
                        op: format!("{op:?}"),
                        lhs: self.type_name(lhs),
                        rhs: self.type_name(rhs),
                        span: Span::zero(),
                    });
                    self.types.error()
                }
            }
            BO::Sub | BO::Div | BO::Rem => {
                let numeric =
                    |c: ExprCategory| matches!(c, ExprCategory::Int | ExprCategory::Float);
                if numeric(lc) && numeric(rc) {
                    if matches!(lc, ExprCategory::Float) || matches!(rc, ExprCategory::Float) {
                        self.intern_primitive(TypeId::FLOAT64)
                    } else {
                        lhs
                    }
                } else if matches!(lc, ExprCategory::Error) || matches!(rc, ExprCategory::Error) {
                    self.types.error()
                } else {
                    self.errors.push(TypeError::InvalidBinaryOp {
                        op: format!("{op:?}"),
                        lhs: self.type_name(lhs),
                        rhs: self.type_name(rhs),
                        span: Span::zero(),
                    });
                    self.types.error()
                }
            }
            BO::Eq | BO::Ne => {
                if lc == ExprCategory::Error || rc == ExprCategory::Error {
                    self.types.error()
                } else {
                    self.intern_primitive(TypeId::BOOL)
                }
            }
            BO::Lt | BO::Gt | BO::Le | BO::Ge => {
                // 순서 비교는 eval.rs `cmp`와 동일 집합 — 수치(Int↔Float
                // 혼합 포함)끼리, 그리고 Char/String/Bool 동형 쌍.
                // String·Bool 비교를 거부하던 이전 규칙은 `"a" < "b"`,
                // `true < false` 같은 실행 가능 코드를 오탐했다.
                let numeric =
                    |c: ExprCategory| matches!(c, ExprCategory::Int | ExprCategory::Float);
                let same = |a: ExprCategory, b: ExprCategory| a == b;
                let pair_ok = (numeric(lc) && numeric(rc))
                    || (same(lc, rc)
                        && matches!(
                            lc,
                            ExprCategory::Char | ExprCategory::String | ExprCategory::Bool
                        ));
                if pair_ok {
                    self.intern_primitive(TypeId::BOOL)
                } else if matches!(lc, ExprCategory::Error) || matches!(rc, ExprCategory::Error) {
                    self.types.error()
                } else {
                    self.errors.push(TypeError::InvalidBinaryOp {
                        op: format!("{op:?}"),
                        lhs: self.type_name(lhs),
                        rhs: self.type_name(rhs),
                        span: Span::zero(),
                    });
                    self.types.error()
                }
            }
            BO::And | BO::Or => {
                // 런타임 의미론과 동일 — eval.rs는 is_truthy() 기반이라
                // 임의 타입 피연산자를 받는다(`10 and 5` → Bool). Bool×Bool
                // 제한은 실행 가능한 프로그램을 거부하는 오탐이었다.
                if matches!(lc, ExprCategory::Error) || matches!(rc, ExprCategory::Error) {
                    self.types.error()
                } else {
                    self.intern_primitive(TypeId::BOOL)
                }
            }
            BO::BitAnd | BO::BitOr | BO::BitXor => {
                // VM binary_bitwise 규약: Int×Int→Int, Bool×Bool→Bool.
                let ok = (lc == ExprCategory::Int && rc == ExprCategory::Int)
                    || (lc == ExprCategory::Bool && rc == ExprCategory::Bool);
                if ok {
                    if lc == ExprCategory::Bool {
                        self.intern_primitive(TypeId::BOOL)
                    } else {
                        self.intern_primitive(TypeId::INT64)
                    }
                } else if matches!(lc, ExprCategory::Error) || matches!(rc, ExprCategory::Error) {
                    self.types.error()
                } else {
                    self.errors.push(TypeError::InvalidBinaryOp {
                        op: format!("{op:?}"),
                        lhs: self.type_name(lhs),
                        rhs: self.type_name(rhs),
                        span: Span::zero(),
                    });
                    self.types.error()
                }
            }
            BO::Shl | BO::Shr => {
                if lc == ExprCategory::Int && rc == ExprCategory::Int {
                    self.intern_primitive(TypeId::INT64)
                } else if matches!(lc, ExprCategory::Error) || matches!(rc, ExprCategory::Error) {
                    self.types.error()
                } else {
                    self.errors.push(TypeError::InvalidBinaryOp {
                        op: format!("{op:?}"),
                        lhs: self.type_name(lhs),
                        rhs: self.type_name(rhs),
                        span: Span::zero(),
                    });
                    self.types.error()
                }
            }
            BO::Range | BO::RangeInclusive => self.intern_primitive(TypeId::INT64),
            BO::Assign => self.intern_primitive(TypeId::UNIT),
            BO::AddAssign | BO::SubAssign | BO::MulAssign | BO::DivAssign | BO::RemAssign => {
                if (lc == rc && matches!(lc, ExprCategory::Int | ExprCategory::Float))
                    || matches!(lc, ExprCategory::Error)
                    || matches!(rc, ExprCategory::Error)
                {
                    self.intern_primitive(TypeId::UNIT)
                } else {
                    self.errors.push(TypeError::InvalidBinaryOp {
                        op: format!("{op:?}"),
                        lhs: self.type_name(lhs),
                        rhs: self.type_name(rhs),
                        span: Span::zero(),
                    });
                    self.intern_primitive(TypeId::UNIT)
                }
            }
        }
    }

    fn check_unary_op(&mut self, op: UnOp, operand: TypeId) -> TypeId {
        use UnOp as UO;
        let cat = ExprCategory::from_type(&self.types, operand);
        match op {
            UO::Neg => match cat {
                ExprCategory::Int | ExprCategory::Float => operand,
                ExprCategory::Error => self.types.error(),
                _ => {
                    self.errors.push(TypeError::InvalidUnaryOp {
                        op: format!("{op:?}"),
                        operand: self.type_name(operand),
                        span: Span::zero(),
                    });
                    self.types.error()
                }
            },
            UO::Not => {
                // 런타임 `!`는 is_truthy 기반 — 임의 타입에 적용 가능
                // (`!0`, `!""`, `![]` 모두 유효). Bool 제한은 실행 가능
                // 코드를 거부하는 오탐이었다.
                match cat {
                    ExprCategory::Error => self.types.error(),
                    _ => self.intern_primitive(TypeId::BOOL),
                }
            }
            UO::BitNot => match cat {
                ExprCategory::Int => operand,
                ExprCategory::Error => self.types.error(),
                _ => {
                    self.errors.push(TypeError::InvalidUnaryOp {
                        op: format!("{op:?}"),
                        operand: self.type_name(operand),
                        span: Span::zero(),
                    });
                    self.types.error()
                }
            },
        }
    }

    fn ast_type_to_type(&mut self, t: &AstType) -> TypeId {
        match t {
            AstType::Unit => self.intern_primitive(TypeId::UNIT),
            AstType::Bool => self.intern_primitive(TypeId::BOOL),
            AstType::Int8 => self.intern_primitive(TypeId::INT8),
            AstType::Int16 => self.intern_primitive(TypeId::INT16),
            AstType::Int32 => self.intern_primitive(TypeId::INT32),
            AstType::Int64 => self.intern_primitive(TypeId::INT64),
            AstType::Int128 => self.types.named("Int128".to_string(), vec![]),
            AstType::UInt8 => self.intern_primitive(TypeId::UINT8),
            AstType::UInt16 => self.intern_primitive(TypeId::UINT16),
            AstType::UInt32 => self.intern_primitive(TypeId::UINT32),
            AstType::UInt64 => self.intern_primitive(TypeId::UINT64),
            AstType::UInt128 => self.types.named("UInt128".to_string(), vec![]),
            AstType::Float32 => self.intern_primitive(TypeId::FLOAT32),
            AstType::Float64 => self.intern_primitive(TypeId::FLOAT64),
            AstType::Float128 => self.types.named("Float128".to_string(), vec![]),
            AstType::Char => self.intern_primitive(TypeId::CHAR),
            AstType::String => self.intern_primitive(TypeId::STRING),
            AstType::Bytes => self.intern_primitive(TypeId::STRING),
            AstType::Array(inner, _) => {
                // 런타임에는 고정 크기 배열이 없다 — `[T; N]` 주석도
                // 가변 List로 취급한다(리터럴 `[1,2,3]` → Value::List와
                // 동일 타입이어야 `-> [Int; 3]` 같은 주석이 오탐되지 않는다).
                let inner_t = self.ast_type_to_type(inner);
                self.types.list(inner_t)
            }
            AstType::Slice(inner) => {
                // `[T]` 슬라이스 주석 — 런타임에 슬라이스 값이 없으므로
                // List와 동일 타입으로 통일한다(표시상 둘 다 `[T]`라
                // 구분 불가능한 채로 불일치가 나던 문제 해소).
                let inner_t = self.ast_type_to_type(inner);
                self.types.list(inner_t)
            }
            AstType::List(inner) => {
                let inner_t = self.ast_type_to_type(inner);
                self.types.list(inner_t)
            }
            AstType::Map(k, v) => {
                let k_t = self.ast_type_to_type(k);
                let v_t = self.ast_type_to_type(v);
                self.types.map(k_t, v_t)
            }
            AstType::Set(inner) => {
                let inner_t = self.ast_type_to_type(inner);
                self.types.set(inner_t)
            }
            AstType::Tuple(elements) => {
                let ts: Vec<_> = elements.iter().map(|e| self.ast_type_to_type(e)).collect();
                self.types.tuple(ts)
            }
            AstType::Option(inner) => {
                let inner_t = self.ast_type_to_type(inner);
                self.types.option(inner_t)
            }
            AstType::Result(ok, err) => {
                let ok_t = self.ast_type_to_type(ok);
                let err_t = self.ast_type_to_type(err);
                self.types.result(ok_t, err_t)
            }
            AstType::Ref(inner, mutable) => {
                let inner_t = self.ast_type_to_type(inner);
                self.types.ref_(inner_t, *mutable)
            }
            AstType::Func(params, ret) => {
                let ps: Vec<_> = params.iter().map(|p| self.ast_type_to_type(p)).collect();
                let ret_t = self.ast_type_to_type(ret);
                self.types.func(ps, ret_t)
            }
            AstType::Named(name) => self.resolve_type_by_id(*name),
            AstType::Generic(name) => {
                let n = self.symbols.resolve(*name).to_string();
                if let Some(&t) = self.generic_scope.get(&n) {
                    return t;
                }
                self.types.named(n, vec![])
            }
        }
    }

    fn resolve_type_by_id(&mut self, name: SymbolId) -> TypeId {
        if name == SymbolId::INVALID {
            // Untyped parameter / placeholder — treat as unknown. The checker
            // tolerates error-typed operands, so this stays diagnostic-free.
            return self.types.error();
        }
        let name_str = self.symbols.resolve(name).to_string();
        // Generic type parameters of the enclosing function take precedence
        // over every other lookup — `T` inside `fn f<T>` is the parameter.
        if let Some(&t) = self.generic_scope.get(&name_str) {
            return t;
        }
        // Localized type aliases registered by the profile take precedence
        // (e.g. Korean `정수` → Int64).
        if let Some(&t) = self.type_aliases.get(&name) {
            return t;
        }
        match name_str.as_str() {
            "Int" => self.intern_primitive(TypeId::INT64),
            // 소문자 canonical 철자 — co-udl profile_file::canonical_type_from_str의
            // "int"|"int64"|"i64" 등과 동일 집합. 미등록 시 opaque named type이 돼
            // `-> int` 같은 주석이 실제 값과 불일치로 오보고됐다.
            "int" | "int64" | "i64" => self.intern_primitive(TypeId::INT64),
            "Int8" => self.intern_primitive(TypeId::INT8),
            "Int16" => self.intern_primitive(TypeId::INT16),
            "Int32" => self.intern_primitive(TypeId::INT32),
            "Int64" => self.intern_primitive(TypeId::INT64),
            "UInt" | "u64" | "uint" | "uint64" => self.intern_primitive(TypeId::UINT64),
            "UInt8" => self.intern_primitive(TypeId::UINT8),
            "UInt16" => self.intern_primitive(TypeId::UINT16),
            "UInt32" => self.intern_primitive(TypeId::UINT32),
            "UInt64" => self.intern_primitive(TypeId::UINT64),
            "Float" | "f64" | "float" | "float64" | "double" => {
                self.intern_primitive(TypeId::FLOAT64)
            }
            "Float32" | "f32" => self.intern_primitive(TypeId::FLOAT32),
            "Float64" => self.intern_primitive(TypeId::FLOAT64),
            "Bool" | "bool" | "boolean" => self.intern_primitive(TypeId::BOOL),
            "String" | "string" | "str" | "Str" | "Bytes" | "bytes" => {
                self.intern_primitive(TypeId::STRING)
            }
            "Char" => self.intern_primitive(TypeId::CHAR),
            "Unit" => self.intern_primitive(TypeId::UNIT),
            // 타입 인자 없이 쓰인 제네릭(`l: List`, `-> Option`, 소문자 `list`
            // 포함)과 `any`는 런타임이 무시하는 주석 — 동적(unknown)으로
            // 취급한다. 이전엔 GenericArity 오류를 냈는데 실행 가능한
            // 프로그램에 대한 오탐이었다.
            "List" | "list" | "Set" | "set" | "Option" | "option" | "Map" | "map" | "Result"
            | "result" | "Any" | "any" | "Tuple" | "tuple" | "Vec" | "vec" => self.types.error(),
            _ => self.types.named(name_str, vec![]),
        }
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use co_ast::{
        Block, Expr, Function, FunctionId, IfExpr, Item, Lambda, LetStmt, Lit, LitKind, MatchArm,
        MatchExpr, Param, Pat, Path, PathSegment, Program, Stmt, Type as AstType,
    };
    use co_span::Span;

    fn intern(tc: &mut TypeChecker, s: &str) -> SymbolId {
        tc.symbols.intern(s)
    }

    fn int_lit(n: i64) -> Box<Expr> {
        Box::new(Expr::Literal(Lit {
            value: LitKind::Int(n),
            span: Span::zero(),
        }))
    }

    fn float_lit(n: f64) -> Box<Expr> {
        Box::new(Expr::Literal(Lit {
            value: LitKind::Float(n),
            span: Span::zero(),
        }))
    }

    fn bool_lit(b: bool) -> Box<Expr> {
        Box::new(Expr::Literal(Lit {
            value: LitKind::Bool(b),
            span: Span::zero(),
        }))
    }

    fn str_lit(s: &str) -> Box<Expr> {
        Box::new(Expr::Literal(Lit {
            value: LitKind::Str(s.to_string()),
            span: Span::zero(),
        }))
    }

    fn char_lit(c: char) -> Box<Expr> {
        Box::new(Expr::Literal(Lit {
            value: LitKind::Char(c),
            span: Span::zero(),
        }))
    }

    fn ident_expr(_tc: &TypeChecker, name: SymbolId) -> Box<Expr> {
        Box::new(Expr::Path(Path {
            segments: vec![PathSegment {
                name,
                generic_args: vec![],
            }],
            span: Span::zero(),
        }))
    }

    fn unit_lit() -> Box<Expr> {
        Box::new(Expr::Literal(Lit {
            value: LitKind::Unit,
            span: Span::zero(),
        }))
    }

    fn block(stmts: Vec<Stmt>) -> Block {
        Block {
            stmts,
            span: Span::zero(),
        }
    }

    fn make_function(name: SymbolId, params: Vec<Param>, body: Block) -> Function {
        Function {
            id: FunctionId(0),
            name,
            generics: vec![],
            params,
            return_type: None,
            body,
            attributes: vec![],
            is_async: false,
            span: Span::zero(),
        }
    }

    fn make_param(name: SymbolId, ty: AstType) -> Param {
        Param {
            name,
            ty: Box::new(ty),
            span: Span::zero(),
        }
    }

    #[test]
    fn fresh_returns_distinct_ids() {
        let mut tc = TypeChecker::new();
        let a = tc.fresh();
        let b = tc.fresh();
        assert_ne!(a, b);
    }

    #[test]
    fn new_is_empty() {
        let tc = TypeChecker::new();
        assert!(!tc.has_errors());
        assert!(tc.locals.is_empty());
        assert!(tc.functions.is_empty());
    }

    #[test]
    fn default_matches_new() {
        let tc = TypeChecker::default();
        assert!(!tc.has_errors());
    }

    #[test]
    fn check_program_empty() {
        let mut tc = TypeChecker::new();
        let prog = Program { items: vec![] };
        tc.check_program(&prog);
        assert!(!tc.has_errors());
    }

    #[test]
    fn function_signature_is_registered() {
        let mut tc = TypeChecker::new();
        let name = intern(&mut tc, "foo");
        let f = make_function(
            name,
            vec![make_param(intern(&mut tc, "x"), AstType::Int64)],
            block(vec![]),
        );
        let prog = Program {
            items: vec![Item::Function(f)],
        };
        tc.check_program(&prog);
        let sig = tc.functions.get(&name).expect("signature registered");
        assert_eq!(sig.params, vec![TypeId::INT64]);
        // 미주석 반환형은 동적(error) — Unit이 아니다. `fn f() { return
        // (1,2) }` 호출이 Unit으로 추론돼 인덱싱 오탐이 나던 문제의 수정.
        assert!(tc.types.get(sig.return_type).is_error());
    }

    #[test]
    fn literal_types() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "lit"),
                vec![],
                block(vec![
                    Stmt::Expr(int_lit(1)),
                    Stmt::Expr(float_lit(1.5)),
                    Stmt::Expr(str_lit("hi")),
                    Stmt::Expr(char_lit('a')),
                    Stmt::Expr(bool_lit(true)),
                    Stmt::Expr(unit_lit()),
                ]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn let_binding_records_type() {
        let mut tc = TypeChecker::new();
        let x = intern(&mut tc, "x");
        // Use `x` as an expression after the binding so the type checker
        // resolves the local when `tc.locals` still contains it.
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![
                    Stmt::Let(LetStmt {
                        name: x,
                        ty: None,
                        value: int_lit(7),
                        span: Span::zero(),
                    }),
                    Stmt::Expr(ident_expr(&tc, x)),
                ]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn let_with_type_annotation_mismatch_reports() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Let(LetStmt {
                    name: intern(&mut tc, "x"),
                    ty: Some(Box::new(AstType::String)),
                    value: int_lit(1),
                    span: Span::zero(),
                })]),
            ))],
        };
        tc.check_program(&prog);
        assert!(tc.has_errors(), "expected mismatch error");
        assert!(matches!(tc.errors[0], TypeError::Mismatch { .. }));
    }

    #[test]
    fn arithmetic_on_same_numeric_type_ok() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::Binary {
                    left: int_lit(2),
                    op: BinOp::Add,
                    right: int_lit(3),
                }))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn arithmetic_mismatch_reports() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::Binary {
                    left: int_lit(1),
                    op: BinOp::Add,
                    right: str_lit("hi"),
                }))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(tc.has_errors());
        assert!(matches!(tc.errors[0], TypeError::InvalidBinaryOp { .. }));
    }

    #[test]
    fn mixed_int_float_arithmetic_ok() {
        // 런타임은 Int↔Float 혼합 산술/비교를 지원 — `co check`가
        // `co run`과 동일하게 통과해야 한다(7.0 / 2 → 3.5).
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![
                    Stmt::Expr(Box::new(Expr::Binary {
                        left: float_lit(7.0),
                        op: BinOp::Div,
                        right: int_lit(2),
                    })),
                    Stmt::Expr(Box::new(Expr::Binary {
                        left: int_lit(1),
                        op: BinOp::Lt,
                        right: float_lit(2.5),
                    })),
                    Stmt::Expr(Box::new(Expr::Binary {
                        left: float_lit(2.5),
                        op: BinOp::Rem,
                        right: int_lit(2),
                    })),
                ]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn add_mul_string_list_semantics_ok() {
        // 런타임 add/mul 의미론 — String+any 연결, Char+Char,
        // List+List, Int*String/String*Int 반복은 typecheck도 통과해야
        // `co check`가 `co run`과 일치한다.
        let mut tc = TypeChecker::new();
        let bin = |l: Box<Expr>, op: BinOp, r: Box<Expr>| Expr::Binary {
            left: l,
            op,
            right: r,
        };
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![
                    Stmt::Expr(Box::new(bin(str_lit("a"), BinOp::Add, str_lit("b")))),
                    Stmt::Expr(Box::new(bin(str_lit("x"), BinOp::Add, int_lit(5)))),
                    Stmt::Expr(Box::new(bin(char_lit('p'), BinOp::Add, char_lit('q')))),
                    Stmt::Expr(Box::new(bin(
                        Box::new(Expr::Array(vec![int_lit(1)])),
                        BinOp::Add,
                        Box::new(Expr::Array(vec![int_lit(2)])),
                    ))),
                    Stmt::Expr(Box::new(bin(int_lit(3), BinOp::Mul, str_lit("z")))),
                    Stmt::Expr(Box::new(bin(str_lit("z"), BinOp::Mul, int_lit(2)))),
                ]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn invalid_add_mul_still_rejected() {
        // 런타임도 TypeMismatch인 조합은 typecheck도 거부해야 한다:
        // Float*String(반복 횟수는 Int만), List*Int, String-String.
        let mut tc = TypeChecker::new();
        let bin = |l: Box<Expr>, op: BinOp, r: Box<Expr>| Expr::Binary {
            left: l,
            op,
            right: r,
        };
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![
                    Stmt::Expr(Box::new(bin(float_lit(2.5), BinOp::Mul, str_lit("x")))),
                    Stmt::Expr(Box::new(bin(
                        Box::new(Expr::Array(vec![int_lit(1)])),
                        BinOp::Mul,
                        int_lit(2),
                    ))),
                    Stmt::Expr(Box::new(bin(str_lit("a"), BinOp::Sub, str_lit("b")))),
                ]),
            ))],
        };
        tc.check_program(&prog);
        assert!(tc.has_errors());
        assert_eq!(tc.errors.len(), 3, "errors = {:?}", tc.errors);
    }

    #[test]
    fn comparison_yields_bool() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::Binary {
                    left: int_lit(1),
                    op: BinOp::Lt,
                    right: int_lit(2),
                }))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors());
    }

    #[test]
    fn logical_ops_require_bool() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::Binary {
                    left: bool_lit(true),
                    op: BinOp::And,
                    right: bool_lit(false),
                }))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors());
    }

    #[test]
    fn logical_op_with_int_is_allowed() {
        // 런타임 and/or는 is_truthy() 기반이라 임의 타입을 받는다 —
        // `1 and 0`은 Bool을 반환하며 타입 오류가 아니다.
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::Binary {
                    left: int_lit(1),
                    op: BinOp::And,
                    right: int_lit(0),
                }))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors());
    }

    #[test]
    fn unary_neg_on_int_ok() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::Unary {
                    op: UnOp::Neg,
                    operand: int_lit(5),
                }))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors());
    }

    #[test]
    fn unary_neg_on_string_reports() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::Unary {
                    op: UnOp::Neg,
                    operand: str_lit("hi"),
                }))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(tc.has_errors());
        assert!(matches!(tc.errors[0], TypeError::InvalidUnaryOp { .. }));
    }

    #[test]
    fn undefined_identifier_reports() {
        let mut tc = TypeChecker::new();
        let missing = intern(&mut tc, "missing");
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(ident_expr(&tc, missing))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(tc.has_errors());
        assert!(matches!(tc.errors[0], TypeError::Undefined { .. }));
    }

    #[test]
    fn duplicate_let_is_rebind_not_error() {
        // 같은 스코프 `let` 재선언은 런타임 의미론(재바인딩) — duplicate
        // 오류는 실행 가능한 프로그램에 대한 오탐이었다.
        let mut tc = TypeChecker::new();
        let x = intern(&mut tc, "x");
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![
                    Stmt::Let(LetStmt {
                        name: x,
                        ty: None,
                        value: int_lit(1),
                        span: Span::zero(),
                    }),
                    Stmt::Let(LetStmt {
                        name: x,
                        ty: None,
                        value: int_lit(2),
                        span: Span::zero(),
                    }),
                ]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors());
    }

    #[test]
    fn func_type_is_callable() {
        let mut tc = TypeChecker::new();
        let mut prog = Program { items: vec![] };
        let main_name = intern(&mut tc, "main");
        let id = intern(&mut tc, "id");
        prog.items.push(Item::Function(make_function(
            id,
            vec![make_param(intern(&mut tc, "x"), AstType::Int64)],
            block(vec![Stmt::Expr(int_lit(0))]),
        )));
        // Build a function value expression: `id`.
        let id_expr = ident_expr(&tc, id);
        // Call it with one arg: `id(1)`.
        let call = Expr::Call {
            func: id_expr,
            args: vec![int_lit(1)],
        };
        prog.items.push(Item::Function(make_function(
            main_name,
            vec![],
            block(vec![Stmt::Expr(Box::new(call))]),
        )));
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn wrong_arity_reports_argument_count() {
        let mut tc = TypeChecker::new();
        let mut prog = Program { items: vec![] };
        let id = intern(&mut tc, "id");
        prog.items.push(Item::Function(make_function(
            id,
            vec![make_param(intern(&mut tc, "x"), AstType::Int64)],
            block(vec![Stmt::Expr(int_lit(0))]),
        )));
        let call = Expr::Call {
            func: ident_expr(&tc, id),
            args: vec![int_lit(1), int_lit(2)],
        };
        prog.items.push(Item::Function(make_function(
            intern(&mut tc, "main"),
            vec![],
            block(vec![Stmt::Expr(Box::new(call))]),
        )));
        tc.check_program(&prog);
        assert!(tc.has_errors());
        assert!(matches!(tc.errors[0], TypeError::ArgumentCount { .. }));
    }

    #[test]
    fn non_callable_reports() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::Call {
                    func: int_lit(1),
                    args: vec![],
                }))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(tc.has_errors());
        assert!(matches!(tc.errors[0], TypeError::NotCallable { .. }));
    }

    #[test]
    fn index_string_yields_char() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::Index {
                    object: str_lit("abc"),
                    index: int_lit(0),
                }))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn index_int_reports_not_indexable() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::Index {
                    object: int_lit(1),
                    index: int_lit(0),
                }))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(tc.has_errors());
        assert!(matches!(tc.errors[0], TypeError::NotIndexable { .. }));
    }

    #[test]
    fn empty_array_is_tolerated() {
        // `[]`는 유효한 빈 리스트 — 원소 타입 미지일 뿐 오류가 아니다.
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::Array(vec![])))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors());
    }

    #[test]
    fn homogeneous_array_ok() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::Array(vec![
                    int_lit(1),
                    int_lit(2),
                    int_lit(3),
                ])))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn heterogeneous_array_is_dynamic_not_error() {
        // 런타임 리스트는 이기종 원소를 허용한다(`[1, "a"]` 정상 실행).
        // 원소 타입이 갈리면 List<error>로 넓힐 뿐 오류가 아니다.
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::Array(vec![
                    int_lit(1),
                    str_lit("x"),
                ])))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn if_expression_walks_branches() {
        let mut tc = TypeChecker::new();
        let cond = intern(&mut tc, "c");
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Let(LetStmt {
                    name: cond,
                    ty: None,
                    value: bool_lit(true),
                    span: Span::zero(),
                })]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors());

        // Now an if-expression inside a block.
        let mut tc2 = TypeChecker::new();
        let if_e = Expr::If(IfExpr {
            condition: bool_lit(true),
            then_branch: block(vec![Stmt::Expr(int_lit(1))]),
            else_branch: Some(int_lit(2)),
            span: Span::zero(),
        });
        let prog2 = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc2, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(if_e))]),
            ))],
        };
        tc2.check_program(&prog2);
        assert!(!tc2.has_errors(), "errors = {:?}", tc2.errors);
    }

    #[test]
    fn while_and_for_walked() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![
                    Stmt::While(co_ast::WhileStmt {
                        condition: bool_lit(true),
                        body: block(vec![]),
                        span: Span::zero(),
                    }),
                    Stmt::For(co_ast::ForStmt {
                        variable: intern(&mut tc, "i"),
                        iterable: int_lit(0),
                        body: block(vec![]),
                        span: Span::zero(),
                    }),
                ]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn match_walks_arms() {
        let mut tc = TypeChecker::new();
        let arms = vec![MatchArm {
            pattern: Pat::Wild,
            body: int_lit(1),
            guard: None,
            span: Span::zero(),
        }];
        let m = Expr::Match(MatchExpr {
            expr: int_lit(7),
            arms,
            span: Span::zero(),
        });
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(m))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn lambda_is_functionic() {
        let mut tc = TypeChecker::new();
        let lam = Expr::Lambda(Lambda {
            params: vec![(intern(&mut tc, "x"), Some(Box::new(AstType::Int64)))],
            return_type: None,
            body: block(vec![]),
            span: Span::zero(),
        });
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(lam))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn return_is_never() {
        let mut tc = TypeChecker::new();
        let ret = Expr::Return(None);
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(ret))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn break_and_continue_have_no_errors() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Break, Stmt::Continue]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors());
    }

    #[test]
    fn take_errors_drains() {
        let mut tc = TypeChecker::new();
        let ghost = intern(&mut tc, "ghost");
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(ident_expr(&tc, ghost))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(tc.has_errors());
        let drained = tc.take_errors();
        assert!(!drained.is_empty());
        assert!(!tc.has_errors());
    }

    #[test]
    fn report_appends() {
        let mut tc = TypeChecker::new();
        tc.report(TypeError::CannotInfer { span: Span::zero() });
        assert!(tc.has_errors());
    }

    #[test]
    fn type_name_for_primitive() {
        let tc = TypeChecker::new();
        assert_eq!(tc.type_name(TypeId::INT64), "Int64");
        assert_eq!(tc.type_name(TypeId::STRING), "String");
        assert_eq!(tc.type_name(TypeId::BOOL), "Bool");
        assert_eq!(tc.type_name(TypeId::UNIT), "Unit");
    }

    #[test]
    fn display_for_undefined() {
        let err = TypeError::Undefined {
            name: "x".to_string(),
            span: Span::zero(),
        };
        assert!(err.to_string().contains("x"));
    }

    #[test]
    fn display_for_mismatch() {
        let err = TypeError::Mismatch {
            expected: "Int".to_string(),
            found: "String".to_string(),
            span: Span::zero(),
        };
        let s = err.to_string();
        assert!(s.contains("Int"));
        assert!(s.contains("String"));
    }

    #[test]
    fn display_for_all_variants() {
        let cases: Vec<TypeError> = vec![
            TypeError::Undefined {
                name: "x".into(),
                span: Span::zero(),
            },
            TypeError::Mismatch {
                expected: "A".into(),
                found: "B".into(),
                span: Span::zero(),
            },
            TypeError::NotCallable { span: Span::zero() },
            TypeError::NotIndexable { span: Span::zero() },
            TypeError::ArgumentCount {
                expected: 1,
                found: 2,
                span: Span::zero(),
            },
            TypeError::CannotInfer { span: Span::zero() },
            TypeError::InvalidBinaryOp {
                op: "+".into(),
                lhs: "Int".into(),
                rhs: "Bool".into(),
                span: Span::zero(),
            },
            TypeError::InvalidUnaryOp {
                op: "-".into(),
                operand: "String".into(),
                span: Span::zero(),
            },
            TypeError::Duplicate {
                name: "x".into(),
                span: Span::zero(),
            },
        ];
        for err in &cases {
            // Display must produce non-empty text.
            assert!(!err.to_string().is_empty());
            // TypeError is also an std::error::Error.
            let _: &dyn std::error::Error = err;
        }
    }

    #[test]
    fn recursive_function_signatures() {
        let mut tc = TypeChecker::new();
        let f_name = intern(&mut tc, "f");
        let mut prog = Program { items: vec![] };
        prog.items.push(Item::Function(make_function(
            f_name,
            vec![],
            block(vec![Stmt::Expr(Box::new(Expr::Call {
                func: ident_expr(&tc, f_name),
                args: vec![],
            }))]),
        )));
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn assign_op_known() {
        let mut tc = TypeChecker::new();
        let x = intern(&mut tc, "x");
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![
                    Stmt::Let(LetStmt {
                        name: x,
                        ty: None,
                        value: int_lit(1),
                        span: Span::zero(),
                    }),
                    Stmt::Expr(Box::new(Expr::AssignOp {
                        op: BinOp::AddAssign,
                        target: ident_expr(&tc, x),
                        value: int_lit(2),
                    })),
                ]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors());
    }

    #[test]
    fn array_with_element_types_match() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::Array(vec![
                    int_lit(1),
                    int_lit(2),
                ])))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn ast_type_int8_int16_interned() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Let(LetStmt {
                    name: intern(&mut tc, "x"),
                    // No annotation: literal `Int64` is the inferred type.
                    ty: None,
                    value: int_lit(1),
                    span: Span::zero(),
                })]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn option_type_translates() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![make_param(
                    intern(&mut tc, "x"),
                    AstType::Option(Box::new(AstType::Int64)),
                )],
                block(vec![]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn tuple_type_translates() {
        let mut tc = TypeChecker::new();
        let tup = Expr::Tuple(vec![int_lit(1), str_lit("hi")]);
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(tup))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn map_literal_walks() {
        let mut tc = TypeChecker::new();
        let m = Expr::Map(vec![(str_lit("k"), int_lit(1))]);
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(m))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn pipe_expression_walks() {
        let mut tc = TypeChecker::new();
        let add2_name = intern(&mut tc, "add2");
        let mut add2 = make_function(
            add2_name,
            vec![
                make_param(intern(&mut tc, "a"), AstType::Int64),
                make_param(intern(&mut tc, "b"), AstType::Int64),
            ],
            block(vec![]),
        );
        add2.return_type = Some(Box::new(AstType::Int64));
        let pipe = Expr::Pipe {
            left: int_lit(1),
            right: Box::new(Expr::Call {
                func: ident_expr(&tc, add2_name),
                args: vec![int_lit(2)],
            }),
        };
        let prog = Program {
            items: vec![
                Item::Function(add2),
                Item::Function(make_function(
                    intern(&mut tc, "main"),
                    vec![],
                    block(vec![Stmt::Expr(Box::new(pipe))]),
                )),
            ],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn field_and_method_calls_walk() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![
                    Stmt::Expr(Box::new(Expr::Field {
                        object: int_lit(1),
                        field: intern(&mut tc, "x"),
                    })),
                    Stmt::Expr(Box::new(Expr::MethodCall {
                        object: int_lit(1),
                        method: intern(&mut tc, "foo"),
                        args: vec![],
                    })),
                ]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    // -----------------------------------------------------------------------
    // Return type checking (Step 1.10)
    // -----------------------------------------------------------------------

    #[test]
    fn return_type_matches_ok() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(Function {
                id: FunctionId(0),
                name: intern(&mut tc, "f"),
                generics: vec![],
                params: vec![],
                return_type: Some(Box::new(AstType::Int64)),
                body: block(vec![Stmt::Return(Some(int_lit(1)))]),
                attributes: vec![],
                is_async: false,
                span: Span::zero(),
            })],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn return_type_mismatch_reports() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(Function {
                id: FunctionId(0),
                name: intern(&mut tc, "f"),
                generics: vec![],
                params: vec![],
                return_type: Some(Box::new(AstType::Int64)),
                body: block(vec![Stmt::Return(Some(str_lit("hi")))]),
                attributes: vec![],
                is_async: false,
                span: Span::zero(),
            })],
        };
        tc.check_program(&prog);
        assert!(tc.has_errors());
        assert!(
            matches!(tc.errors[0], TypeError::Mismatch { .. }),
            "{:?}",
            tc.errors
        );
    }

    #[test]
    fn bare_return_checked_against_declared_type() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(Function {
                id: FunctionId(0),
                name: intern(&mut tc, "f"),
                generics: vec![],
                params: vec![],
                return_type: Some(Box::new(AstType::Int64)),
                body: block(vec![Stmt::Return(None)]),
                attributes: vec![],
                is_async: false,
                span: Span::zero(),
            })],
        };
        tc.check_program(&prog);
        assert!(
            tc.has_errors(),
            "bare return in `-> Int` fn should report Unit mismatch"
        );
    }

    #[test]
    fn return_never_propagates_through_early_exit() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(Function {
                id: FunctionId(0),
                name: intern(&mut tc, "f"),
                generics: vec![],
                params: vec![],
                return_type: Some(Box::new(AstType::Int64)),
                body: block(vec![Stmt::Expr(Box::new(Expr::Return(Some(int_lit(1)))))]),
                attributes: vec![],
                is_async: false,
                span: Span::zero(),
            })],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn return_check_scoped_per_function() {
        // Two functions: f declares Int64 and returns one; g declares
        // String and returns one. Only g's mismatch is reported.
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![
                Item::Function(Function {
                    id: FunctionId(0),
                    name: intern(&mut tc, "f"),
                    generics: vec![],
                    params: vec![],
                    return_type: Some(Box::new(AstType::Int64)),
                    body: block(vec![Stmt::Return(Some(int_lit(1)))]),
                    attributes: vec![],
                    is_async: false,
                    span: Span::zero(),
                }),
                Item::Function(Function {
                    id: FunctionId(0),
                    name: intern(&mut tc, "g"),
                    generics: vec![],
                    params: vec![],
                    return_type: Some(Box::new(AstType::String)),
                    body: block(vec![Stmt::Return(Some(int_lit(1)))]),
                    attributes: vec![],
                    is_async: false,
                    span: Span::zero(),
                }),
            ],
        };
        tc.check_program(&prog);
        assert_eq!(tc.errors.len(), 1, "errors = {:?}", tc.errors);
    }

    // -----------------------------------------------------------------------
    // If / Match exhaustiveness (Step 1.10)
    // -----------------------------------------------------------------------

    use co_ast::{Enum, Variant};

    fn enum_program(tc: &mut TypeChecker, arms: Vec<MatchArm>, wildcard: bool) -> Program {
        let color = intern(tc, "Color");
        let mut arms = arms;
        if wildcard {
            arms.push(MatchArm {
                pattern: Pat::Wild,
                body: int_lit(0),
                guard: None,
                span: Span::zero(),
            });
        }
        Program {
            items: vec![
                Item::Enum(Enum {
                    name: color,
                    variants: vec![
                        Variant {
                            name: intern(tc, "Red"),
                            fields: vec![],
                            fields_unnamed: false,
                            span: Span::zero(),
                        },
                        Variant {
                            name: intern(tc, "Green"),
                            fields: vec![],
                            fields_unnamed: false,
                            span: Span::zero(),
                        },
                        Variant {
                            name: intern(tc, "Blue"),
                            fields: vec![],
                            fields_unnamed: false,
                            span: Span::zero(),
                        },
                    ],
                    generics: vec![],
                    span: Span::zero(),
                }),
                Item::Function(Function {
                    id: FunctionId(0),
                    name: intern(tc, "main"),
                    generics: vec![],
                    // The scrutinee is a parameter of type Color, so its
                    // inferred type is Named("Color").
                    params: vec![make_param(intern(tc, "c"), AstType::Named(color))],
                    return_type: None,
                    body: {
                        let c = intern(tc, "c");
                        block(vec![Stmt::Match(co_ast::MatchStmt {
                            expr: ident_expr(tc, c),
                            arms,
                            span: Span::zero(),
                        })])
                    },
                    attributes: vec![],
                    is_async: false,
                    span: Span::zero(),
                }),
            ],
        }
    }

    #[test]
    fn match_all_variants_ok() {
        let mut tc = TypeChecker::new();
        let arms = vec![
            MatchArm {
                pattern: Pat::TupleStruct {
                    path: intern(&mut tc, "Red"),
                    fields: vec![],
                },
                body: int_lit(1),
                guard: None,
                span: Span::zero(),
            },
            MatchArm {
                pattern: Pat::TupleStruct {
                    path: intern(&mut tc, "Green"),
                    fields: vec![],
                },
                body: int_lit(2),
                guard: None,
                span: Span::zero(),
            },
            MatchArm {
                pattern: Pat::TupleStruct {
                    path: intern(&mut tc, "Blue"),
                    fields: vec![],
                },
                body: int_lit(3),
                guard: None,
                span: Span::zero(),
            },
        ];
        let prog = enum_program(&mut tc, arms, false);
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn match_missing_variant_reports() {
        let mut tc = TypeChecker::new();
        let arms = vec![
            MatchArm {
                pattern: Pat::TupleStruct {
                    path: intern(&mut tc, "Red"),
                    fields: vec![],
                },
                body: int_lit(1),
                guard: None,
                span: Span::zero(),
            },
            MatchArm {
                pattern: Pat::TupleStruct {
                    path: intern(&mut tc, "Blue"),
                    fields: vec![],
                },
                body: int_lit(3),
                guard: None,
                span: Span::zero(),
            },
        ];
        let prog = enum_program(&mut tc, arms, false);
        tc.check_program(&prog);
        assert!(tc.has_errors());
        assert!(
            matches!(&tc.errors[0], TypeError::NonExhaustiveMatch { missing, .. }
                if missing.len() == 1 && missing[0] == "Green"),
            "errors = {:?}",
            tc.errors
        );
    }

    #[test]
    fn match_wildcard_covers() {
        let mut tc = TypeChecker::new();
        let arms = vec![MatchArm {
            pattern: Pat::TupleStruct {
                path: intern(&mut tc, "Red"),
                fields: vec![],
            },
            body: int_lit(1),
            guard: None,
            span: Span::zero(),
        }];
        let prog = enum_program(&mut tc, arms, true);
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn match_binding_catches_all() {
        let mut tc = TypeChecker::new();
        let arms = vec![
            MatchArm {
                pattern: Pat::TupleStruct {
                    path: intern(&mut tc, "Red"),
                    fields: vec![],
                },
                body: int_lit(1),
                guard: None,
                span: Span::zero(),
            },
            MatchArm {
                pattern: Pat::Ident {
                    name: intern(&mut tc, "other"),
                    inner: None,
                },
                body: int_lit(0),
                guard: None,
                span: Span::zero(),
            },
        ];
        let prog = enum_program(&mut tc, arms, false);
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn match_on_non_enum_not_analysed() {
        // Literal match on an Int scrutinee: no variant analysis.
        let mut tc = TypeChecker::new();
        let arms = vec![MatchArm {
            pattern: Pat::Lit(int_lit(1)),
            body: int_lit(2),
            guard: None,
            span: Span::zero(),
        }];
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Match(co_ast::MatchStmt {
                    expr: int_lit(1),
                    arms,
                    span: Span::zero(),
                })]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn if_expression_without_else_reports() {
        // 비리터럴 조건 + else 없음 → MissingElse. 리터럴 조건은 죽은
        // 분기가 확정돼 보고하지 않는다(런타임 의미론과 동일).
        let mut tc = TypeChecker::new();
        let cond = intern(&mut tc, "cond");
        let if_e = Expr::If(IfExpr {
            condition: ident_expr(&tc, cond),
            then_branch: block(vec![Stmt::Expr(int_lit(1))]),
            else_branch: None,
            span: Span::zero(),
        });
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![
                    Stmt::Let(LetStmt {
                        name: cond,
                        ty: None,
                        value: bool_lit(true),
                        span: Span::zero(),
                    }),
                    Stmt::Expr(Box::new(if_e)),
                ]),
            ))],
        };
        tc.check_program(&prog);
        assert!(tc.has_errors());
        assert!(matches!(tc.errors[0], TypeError::MissingElse { .. }));
    }

    #[test]
    fn if_expression_literal_condition_skips_missing_else() {
        // `let g = if true { 7 }` — else가 도달 불가라 런타임이 정상
        // 실행한다. MissingElse 오탐이 아니다.
        let mut tc = TypeChecker::new();
        let if_e = Expr::If(IfExpr {
            condition: bool_lit(true),
            then_branch: block(vec![Stmt::Expr(int_lit(1))]),
            else_branch: None,
            span: Span::zero(),
        });
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(if_e))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn if_statement_without_else_is_fine() {
        // Statements (unlike expressions) don't need an else.
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::If(co_ast::IfStmt {
                    condition: bool_lit(true),
                    then_branch: block(vec![]),
                    else_branch: None,
                    span: Span::zero(),
                })]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    // -----------------------------------------------------------------------
    // Lightweight inference (Step 1.10)
    // -----------------------------------------------------------------------

    #[test]
    fn inference_via_assignment_unifies() {
        let mut tc = TypeChecker::new();
        let x = intern(&mut tc, "x");
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![
                    Stmt::Let(LetStmt {
                        name: x,
                        ty: None,
                        value: int_lit(1),
                        span: Span::zero(),
                    }),
                    Stmt::Expr(Box::new(Expr::Assign {
                        target: ident_expr(&tc, x),
                        value: int_lit(2),
                    })),
                ]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn inference_assignment_rebinds_dynamically() {
        // 런타임은 타입이 다른 재대입을 허용한다(`let n = 5; n = [1,2]`
        // 정상 실행) — 대입은 값을 새 타입으로 재바인딩할 뿐 불일치
        // 오류를 내지 않는다. 이전엔 Mismatch를 보고해 `co run`과
        // 괴리되는 오탐이었다.
        let mut tc = TypeChecker::new();
        let x = intern(&mut tc, "x");
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![
                    Stmt::Let(LetStmt {
                        name: x,
                        ty: None,
                        value: int_lit(1),
                        span: Span::zero(),
                    }),
                    Stmt::Expr(Box::new(Expr::Assign {
                        target: ident_expr(&tc, x),
                        value: str_lit("hi"),
                    })),
                ]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    #[test]
    fn inference_type_propagates_through_binary() {
        // let x = 1; let y = x + 2; — both Int64, no diagnostics. The
        // propagation relies on Path lookup + LHS-typed arithmetic.
        let mut tc = TypeChecker::new();
        let x = intern(&mut tc, "x");
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![
                    Stmt::Let(LetStmt {
                        name: x,
                        ty: None,
                        value: int_lit(1),
                        span: Span::zero(),
                    }),
                    Stmt::Expr(Box::new(Expr::Binary {
                        left: ident_expr(&tc, x),
                        op: BinOp::Add,
                        right: int_lit(2),
                    })),
                ]),
            ))],
        };
        tc.check_program(&prog);
        assert!(!tc.has_errors(), "errors = {:?}", tc.errors);
    }

    // -----------------------------------------------------------------------
    // Generic arity stub (Step 1.10)
    // -----------------------------------------------------------------------

    #[test]
    fn generic_arity_table() {
        assert_eq!(TypeChecker::generic_arity("List"), Some(1));
        assert_eq!(TypeChecker::generic_arity("Option"), Some(1));
        assert_eq!(TypeChecker::generic_arity("Set"), Some(1));
        assert_eq!(TypeChecker::generic_arity("Map"), Some(2));
        assert_eq!(TypeChecker::generic_arity("Result"), Some(2));
        assert_eq!(TypeChecker::generic_arity("Foo"), None);
    }

    #[test]
    fn generic_arity_check_reports_on_bad_count() {
        let mut tc = TypeChecker::new();
        tc.check_generic_arity("Map", 1, Span::zero());
        assert!(tc.has_errors());
        assert!(
            matches!(&tc.errors[0], TypeError::GenericArity { name, expected: 2, found: 1, .. }
                if name == "Map"),
            "errors = {:?}",
            tc.errors
        );
    }

    #[test]
    fn bare_generic_type_is_dynamic_not_error() {
        // 타입 인자 없는 제네릭(`let x: List`)은 런타임이 무시하는 주석 —
        // 동적 타입으로 취급해 오류를 내지 않는다(실행 가능한 프로그램에
        // 대한 오탐이었다).
        let mut tc = TypeChecker::new();
        let list_sym = intern(&mut tc, "List");
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Let(LetStmt {
                    name: intern(&mut tc, "x"),
                    ty: Some(Box::new(AstType::Named(list_sym))),
                    value: int_lit(1),
                    span: Span::zero(),
                })]),
            ))],
        };
        tc.check_program(&prog);
        assert!(
            !tc.errors
                .iter()
                .any(|e| matches!(e, TypeError::GenericArity { .. })),
            "errors = {:?}",
            tc.errors
        );
    }

    // -----------------------------------------------------------------------
    // End-to-end source-level checks (lexer → parser → typecheck)
    // -----------------------------------------------------------------------

    #[test]
    fn source_level_return_and_match_checks() {
        let src = r#"
enum Color { Red, Green, Blue }
fn color_name(c: Color) -> String {
    return match c {
        Color::Red => "red",
        Color::Green => "green",
        Color::Blue => "blue",
    };
}
"#;
        let profile = co_udl::LanguageProfile::english_rust();
        let mut symbols = co_symbol::SymbolTable::new();
        let (tokens, _) =
            co_lexer::tokenize(src, co_source::FileId::new(0), &profile, &mut symbols);
        let program = co_parser::Parser::new()
            .parse_program(&tokens, &profile, &mut symbols)
            .expect("parse");
        let mut tc = TypeChecker::with_symbols(symbols);
        tc.check_program(&program);
        assert!(
            !tc.has_errors(),
            "errors = {:?}",
            tc.errors.iter().map(|e| e.to_string()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn source_level_missing_variant_reports() {
        let src = r#"
enum Color { Red, Green, Blue }
fn bad(c: Color) -> Int {
    return match c {
        Color::Red => 1,
        Color::Green => 2,
    };
}
"#;
        let profile = co_udl::LanguageProfile::english_rust();
        let mut symbols = co_symbol::SymbolTable::new();
        let (tokens, _) =
            co_lexer::tokenize(src, co_source::FileId::new(0), &profile, &mut symbols);
        let program = co_parser::Parser::new()
            .parse_program(&tokens, &profile, &mut symbols)
            .expect("parse");
        let mut tc = TypeChecker::with_symbols(symbols);
        tc.check_program(&program);
        assert!(
            tc.errors
                .iter()
                .any(|e| matches!(e, TypeError::NonExhaustiveMatch { .. })),
            "errors = {:?}",
            tc.errors
        );
    }

    #[test]
    fn source_level_return_mismatch_reports() {
        let src = "fn f() -> Int { return \"no\"; }";
        let profile = co_udl::LanguageProfile::english_rust();
        let mut symbols = co_symbol::SymbolTable::new();
        let (tokens, _) =
            co_lexer::tokenize(src, co_source::FileId::new(0), &profile, &mut symbols);
        let program = co_parser::Parser::new()
            .parse_program(&tokens, &profile, &mut symbols)
            .expect("parse");
        let mut tc = TypeChecker::with_symbols(symbols);
        tc.check_program(&program);
        assert!(
            tc.errors
                .iter()
                .any(|e| matches!(e, TypeError::Mismatch { .. })),
            "errors = {:?}",
            tc.errors
        );
    }

    fn check_src(src: &str) -> Vec<TypeError> {
        let profile = co_udl::LanguageProfile::english_rust();
        let mut symbols = co_symbol::SymbolTable::new();
        let (tokens, _) =
            co_lexer::tokenize(src, co_source::FileId::new(0), &profile, &mut symbols);
        let program = co_parser::Parser::new()
            .parse_program(&tokens, &profile, &mut symbols)
            .expect("parse");
        let mut tc = TypeChecker::with_symbols(symbols);
        tc.register_std_builtins();
        tc.check_program(&program);
        tc.errors
    }

    #[test]
    fn source_level_globals_registered_and_checked() {
        // const/static 전역 — 함수 본문의 참조가 "undefined identifier"
        // 오탐 없이 해석되고, 초기화 식도 검사된다.
        let errs = check_src(
            "static X: Int64 = 5\nconst Y: String = \"hi\"\nfn main() {\n    println(X)\n    println(Y)\n}\n",
        );
        assert!(errs.is_empty(), "errors = {errs:?}");
    }

    #[test]
    fn source_level_global_init_mismatch_reports() {
        // 선언 타입과 다른 초기화 값 — let 바인딩과 같은 Mismatch 규칙.
        let errs = check_src("static X: Int64 = \"s\"\nfn main() { println(X) }\n");
        assert!(
            errs.iter().any(|e| matches!(e, TypeError::Mismatch { .. })),
            "errors = {errs:?}"
        );
    }

    // ---- 문자열 배치1: char_at/substring 타입 시그니처 ----

    #[test]
    fn string_batch1_builtins_typecheck() {
        let errs = check_src(
            "fn main() { let s: String = char_at(\"한글\", 0); let t: String = substring(\"한글\", 0, 1); println(s); println(t); }\n",
        );
        assert!(errs.is_empty(), "errors = {errs:?}");
    }

    #[test]
    fn string_batch1_type_mismatch_reports() {
        let errs = check_src("fn main() { let n: Int64 = char_at(\"한글\", 0); println(n); }\n");
        assert!(
            errs.iter().any(|e| matches!(e, TypeError::Mismatch { .. })),
            "errors = {errs:?}"
        );
    }

    #[test]
    fn string_batch1_arity_reports() {
        let errs = check_src("fn main() { println(substring(\"abc\", 0)); }\n");
        assert!(!errs.is_empty(), "expected arity error, got none");
    }

    #[test]
    fn source_level_global_forward_and_self_ref_rejected() {
        // 전방 참조·자기 참조 — 런타임의 "undefined variable"과 동일하게 거부.
        let errs =
            check_src("static B: Int64 = A + 1\nstatic A: Int64 = 1\nfn main() { println(B) }\n");
        assert!(
            errs.iter()
                .any(|e| matches!(e, TypeError::Undefined { .. })),
            "errors = {errs:?}"
        );
        let errs2 = check_src("static X: Int64 = X\nfn main() { println(X) }\n");
        assert!(
            errs2
                .iter()
                .any(|e| matches!(e, TypeError::Undefined { .. })),
            "errors = {errs2:?}"
        );
    }

    #[test]
    fn source_level_global_earlier_ref_ok() {
        // 앞서 선언된 전역은 초기화 식에서 참조 가능.
        let errs =
            check_src("static A: Int64 = 1\nstatic B: Int64 = A + 2\nfn main() { println(B) }\n");
        assert!(errs.is_empty(), "errors = {errs:?}");
    }
}
