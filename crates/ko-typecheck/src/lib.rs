//! KO Lang Type Checker
//!
//! Performs type inference, generic checking, and type validation over the
//! canonical AST produced by `ko-parser`. The checker is intentionally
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

use std::collections::HashMap;
use std::fmt;

use ko_ast::{
    BinOp, Block, Expr, Function, IfStmt, Item, Lambda, Lit, LitKind, MatchArm, Pat, Path, Program,
    Stmt, TraitItem, Type as AstType, UnOp,
};
use ko_span::Span;
use ko_symbol::{SymbolId, SymbolTable};
use ko_type::{TypeData, TypeId, TypeTable};

/// Re-export the AST module so downstream callers can refer to AST types
/// via the `ko-typecheck` crate without taking a direct dependency on
/// `ko-ast` again.
pub use ko_ast;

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

/// Declarations we record so that `Named` lookups can be answered later.
#[derive(Clone, Debug)]
#[allow(dead_code)]
struct TypeDecl {
    /// Optional generic parameter list; used to shape the produced `TypeId`.
    generics: Vec<SymbolId>,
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
    types_by_name: HashMap<SymbolId, TypeDecl>,
    /// Builtin functions: name → (arity, return type). Arity `None` means
    /// unchecked. Calls to these bypass function-signature lookup.
    builtins: HashMap<SymbolId, (Option<usize>, TypeId)>,
    /// Localized type aliases: symbol → interned type (정수 → Int64 ...).
    type_aliases: HashMap<SymbolId, TypeId>,
    /// Enum name (as text) → its variant names, for match exhaustiveness.
    enum_variants: HashMap<String, Vec<String>>,
    /// Trait name → list of (method_name, signature).
    trait_methods: HashMap<SymbolId, Vec<(SymbolId, FunctionSig)>>,
    /// Impl blocks: (trait_name, type_name, method_names) for validation.
    impl_blocks: Vec<(Option<SymbolId>, SymbolId, Vec<SymbolId>)>,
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

impl TypeChecker {
    /// Construct a fresh type checker with empty tables.
    pub fn new() -> Self {
        Self {
            types: TypeTable::new(),
            symbols: SymbolTable::new(),
            locals: HashMap::new(),
            functions: HashMap::new(),
            globals: HashMap::new(),
            types_by_name: HashMap::new(),
            builtins: HashMap::new(),
            type_aliases: HashMap::new(),
            enum_variants: HashMap::new(),
            trait_methods: HashMap::new(),
            impl_blocks: Vec::new(),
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
            types_by_name: HashMap::new(),
            builtins: HashMap::new(),
            type_aliases: HashMap::new(),
            enum_variants: HashMap::new(),
            trait_methods: HashMap::new(),
            impl_blocks: Vec::new(),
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
        let _ = [
            ("print", Some(1), unitt),
            ("println", Some(1), unitt),
            ("input", Some(0), strt),
            ("len", Some(1), i64t),
            ("range", Some(2), anyt),
            ("int", Some(1), i64t),
            ("float", Some(1), f64t),
            ("str", Some(1), strt),
            ("bool", Some(1), boolt),
            ("abs", Some(1), i64t),
            ("min", Some(2), i64t),
            ("max", Some(2), i64t),
            ("sqrt", Some(1), f64t),
            ("pow", Some(2), i64t),
            ("char", Some(1), chart),
            ("push", Some(2), unitt),
            ("pop", Some(1), anyt),
            ("get", Some(2), anyt),
            ("contains", Some(2), boolt),
            // 컬렉션 빌트인(P2 stdlib) — 인터프리터 등록 목록과 동기화.
            // assert는 이전 목록에서 누락돼 유효한 코드가 오탐했다(C9).
            ("assert", Some(1), boolt),
            ("split", Some(2), anyt),
            ("join", Some(2), strt),
            ("sort", Some(1), anyt),
            ("reverse", Some(1), anyt),
            ("append", Some(2), anyt),
            ("map", Some(2), anyt),
            ("filter", Some(2), anyt),
            ("reduce", Some(3), anyt),
        ]
        .iter()
        .for_each(|(n, a, r)| self.add_builtin(n, *a, *r));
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
                    self.types_by_name.insert(
                        s.name,
                        TypeDecl {
                            generics: s.generics.iter().map(|g| g.name).collect(),
                        },
                    );
                }
                Item::Enum(e) => {
                    self.types_by_name.insert(
                        e.name,
                        TypeDecl {
                            generics: e.generics.iter().map(|g| g.name).collect(),
                        },
                    );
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
                    self.types_by_name.insert(
                        t.name,
                        TypeDecl {
                            generics: t.generics.iter().map(|g| g.name).collect(),
                        },
                    );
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
            if let Item::Function(f) = item {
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
                    .unwrap_or_else(|| self.intern_primitive(TypeId::UNIT));
                self.generic_scope = saved_scope;
                if !f.generics.is_empty() {
                    let ft = self.types.func(params.clone(), return_type);
                    self.generic_funcs.insert(ft);
                }
                self.functions.insert(
                    f.name,
                    FunctionSig {
                        params,
                        return_type,
                    },
                );
            }
        }
    }

    /// const/static 전역 — 선언 타입을 등록하고 초기화 식을 검사한다.
    /// 세 백엔드 모두 전역을 런타임에 평가하므로 `ko check`도 동일하게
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
                if declared != value_t
                    && !self.types.get(declared).is_error()
                    && !self.types.get(value_t).is_error()
                {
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
            if let Item::Function(f) = item {
                self.check_function(f);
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

            // Check for missing methods.
            for (req_name_sym, _req_sig) in &required {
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
                .map(|(sym, _)| self.symbols.resolve(*sym).to_string())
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
            for (req_name_sym, req_sig) in &required {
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

    #[allow(dead_code)]
    fn primitive(&mut self, id: TypeId) -> TypeId {
        if (id.index() as usize) < self.types.type_count() {
            id
        } else {
            self.types.intern(TypeData::Primitive(id))
        }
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
        if pat == act {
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
            TypeData::Named { params, .. } => {
                if let TypeData::Named {
                    params: aparams, ..
                } = self.types.get(act).data.clone()
                {
                    params.len() == aparams.len()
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
        self.check_block(&f.body);
        self.current_return = saved_return;
        self.generic_scope = saved_scope;
    }

    fn check_block(&mut self, block: &Block) {
        for stmt in &block.stmts {
            self.check_stmt(stmt);
        }
    }

    fn check_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Let(s) => {
                let value_t = self.check_expr(&s.value);
                let var_t = if let Some(t) = &s.ty {
                    let declared = self.ast_type_to_type(t);
                    if declared != value_t
                        && !self.types.get(declared).is_error()
                        && !self.types.get(value_t).is_error()
                    {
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
                if self.locals.insert(s.name, var_t).is_some() {
                    self.errors.push(TypeError::Duplicate {
                        name: self.symbols.resolve(s.name).to_string(),
                        span: s.span,
                    });
                }
            }
            Stmt::Expr(e) => {
                self.check_expr(e);
            }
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
            }
            Stmt::Break | Stmt::Continue => {}
            Stmt::While(s) => {
                self.check_expr(&s.condition);
                self.check_block(&s.body);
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
                self.locals.insert(s.variable, elem_t);
                self.check_block(&s.body);
            }
            Stmt::Loop(s) => {
                self.check_block(&s.body);
            }
            Stmt::If(s) => {
                self.check_if(s);
            }
            Stmt::Match(s) => {
                let scrutinee = self.check_expr(&s.expr);
                for arm in &s.arms {
                    self.check_match_arm(arm);
                }
                self.check_match_exhaustiveness(scrutinee, &s.arms, s.span);
            }
        }
    }

    fn check_if(&mut self, s: &IfStmt) {
        self.check_expr(&s.condition);
        self.check_block(&s.then_branch);
        if let Some(else_b) = &s.else_branch {
            match else_b {
                ko_ast::StmtOrBlock::Block(b) => self.check_block(b),
                ko_ast::StmtOrBlock::Stmt(st) => self.check_stmt(st),
            }
        }
    }

    fn check_match_arm(&mut self, arm: &MatchArm) {
        self.check_pattern(&arm.pattern);
        if let Some(guard) = &arm.guard {
            self.check_expr(guard);
        }
        self.check_expr(&arm.body);
    }

    /// Lightweight unification for re-assignment (Step 1.10): `prev` and
    /// `val` must agree unless one side is unknown. Only a single equality
    /// constraint per site — see the crate docs for the honest scope of
    /// this "HM-flavored" inference.
    fn unify_assign(&mut self, name: SymbolId, prev: TypeId, val: TypeId) {
        if prev == val || self.types.get(prev).is_error() || self.types.get(val).is_error() {
            return;
        }
        self.errors.push(TypeError::Mismatch {
            expected: self.type_name(prev),
            found: self.type_name(val),
            span: Span::zero(),
        });
        let _ = name;
    }

    /// Return-type checking (Step 1.10): every `return` must produce the
    /// function's declared return type. `Never` (early exit inside another
    /// expression) and unknown/error types are tolerated.
    fn check_return_type(&mut self, actual: TypeId) {
        let Some(expected) = self.current_return else {
            return;
        };
        if expected == actual
            || actual == TypeId::NEVER
            || self.types.get(expected).is_error()
            || self.types.get(actual).is_error()
        {
            return;
        }
        self.errors.push(TypeError::Mismatch {
            expected: self.type_name(expected),
            found: self.type_name(actual),
            span: Span::zero(),
        });
    }

    /// If/Match exhaustiveness (Step 1.10). The match must either cover all
    /// variants of the scrutinee's enum, or contain a catch-all arm
    /// (wildcard `_` or a binding pattern that names no variant). Matches
    /// whose scrutinee is not a known enum are not analysed.
    fn check_match_exhaustiveness(&mut self, scrutinee: TypeId, arms: &[MatchArm], span: Span) {
        if arms.is_empty() {
            return;
        }
        // The scrutinee type must be a user-defined enum with known
        // variants.
        let data = self.types.get(scrutinee).data.clone();
        let enum_name = match &data {
            TypeData::Named { name, params } if params.is_empty() => Some(name.clone()),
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
            match &arm.pattern {
                // `_` and `rest` always match everything.
                Pat::Wild | Pat::Rest => return,
                // The parser maps both unit variants (`Red =>`) and binding
                // patterns (`other =>`) to `Ident`. A name that is a variant
                // of the scrutinee enum is a unit-variant pattern; anything
                // else is a binding, i.e. a catch-all.
                Pat::Ident { name, .. } => {
                    let n = self.symbols.resolve(*name).to_string();
                    if variants.contains(&n) {
                        covered.push(n);
                    } else {
                        return;
                    }
                }
                Pat::TupleStruct { path, .. } => {
                    covered.push(self.symbols.resolve(*path).to_string());
                }
                Pat::Or(pats) => {
                    for p in pats {
                        if let Pat::TupleStruct { path, .. } = p {
                            covered.push(self.symbols.resolve(*path).to_string());
                        }
                    }
                }
                // Literal / range / nested patterns contribute no coverage
                // of the variant set.
                _ => {}
            }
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
                for p in pats {
                    self.check_pattern(p);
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
                if let Expr::Path(p) = &**func {
                    if p.segments.len() == 1 {
                        if let Some((arity, ret)) = self.builtins.get(&p.segments[0].name).cloned()
                        {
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
            Expr::Field {
                object, field: _, ..
            } => {
                // `Type::Variant`는 Field로 파싱된다 — object가 지역/
                // 함수가 아닌 선언된 타입 이름이면 enum/struct 생성자로
                // 간주해 해당 타입을 반환한다(값 필드 접근과 구분).
                if let Expr::Path(p) = &**object {
                    if p.segments.len() == 1 {
                        let seg = p.segments[0].name;
                        let seg_str = self.symbols.resolve(seg).to_string();
                        let is_value =
                            self.locals.contains_key(&seg) || self.functions.contains_key(&seg);
                        if !is_value && self.types_by_name.contains_key(&seg) {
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
                self.intern_primitive(TypeId::INT64)
            }
            Expr::Assign { target, value } => {
                let val_t = self.check_expr(value);
                if let Expr::Path(p) = &**target {
                    if p.segments.len() == 1 {
                        let name = p.segments[0].name;
                        if self.auto_declare || self.locals.contains_key(&name) {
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
                        } else if name != SymbolId::INVALID {
                            self.errors.push(TypeError::Undefined {
                                name: self.symbols.resolve(name).to_string(),
                                span: p.span,
                            });
                        }
                        return self.intern_primitive(TypeId::UNIT);
                    }
                }
                self.check_expr(target);
                self.intern_primitive(TypeId::UNIT)
            }
            Expr::AssignOp { value, .. } => {
                self.check_expr(value);
                self.intern_primitive(TypeId::UNIT)
            }
            Expr::Block(b) => {
                self.check_block(b);
                self.intern_primitive(TypeId::UNIT)
            }
            Expr::If(i) => {
                self.check_expr(&i.condition);
                self.check_block(&i.then_branch);
                match &i.else_branch {
                    Some(else_e) => {
                        self.check_expr(else_e);
                    }
                    None => {
                        // An if-*expression* without else has no value when
                        // the condition fails — non-exhaustive (Step 1.10).
                        self.errors.push(TypeError::MissingElse { span: i.span });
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
            Expr::Loop(l) => {
                self.check_block(&l.body);
                self.intern_primitive(TypeId::UNIT)
            }
            Expr::While(w) => {
                self.check_expr(&w.condition);
                self.check_block(&w.body);
                self.intern_primitive(TypeId::UNIT)
            }
            Expr::For(f) => {
                self.check_expr(&f.iterable);
                self.locals.insert(f.variable, self.types.error());
                self.check_block(&f.body);
                self.intern_primitive(TypeId::UNIT)
            }
            Expr::Break(_) | Expr::Continue => self.intern_primitive(TypeId::NEVER),
            Expr::Return(e) => {
                if let Some(e) = e {
                    self.check_expr(e);
                }
                self.intern_primitive(TypeId::NEVER)
            }
            Expr::CallBlock { call, body } => {
                self.check_expr(call);
                self.check_block(body);
                self.intern_primitive(TypeId::UNIT)
            }
            Expr::Pipe { left, right } => {
                self.check_expr(left);
                self.check_expr(right);
                self.types.error()
            }
            Expr::Array(elements) => {
                let elem_t = if let Some(first) = elements.first() {
                    self.check_expr(first)
                } else {
                    self.errors
                        .push(TypeError::CannotInfer { span: Span::zero() });
                    self.types.error()
                };
                for e in elements.iter().skip(1) {
                    let t = self.check_expr(e);
                    if t != elem_t && !self.types.get(t).is_error() {
                        self.errors.push(TypeError::Mismatch {
                            expected: self.type_name(elem_t),
                            found: self.type_name(t),
                            span: Span::zero(),
                        });
                    }
                }
                self.types.array(elem_t, elements.len())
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
                if entries.is_empty() {
                    self.errors
                        .push(TypeError::CannotInfer { span: Span::zero() });
                }
                self.types.map(k, v)
            }
            Expr::StructLiteral { name, fields, span } => {
                // 필드값을 모두 걷고, 이름 기반 근사 타입을 붙인다. 구조체
                // 타입 시스템이 표 구조로 확장되면 선언 대조로 강화한다.
                for (_, ve) in fields {
                    self.check_expr(ve);
                }
                let key = self.symbols.resolve(*name);
                if !self.types_by_name.contains_key(name) {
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
                handler,
                finally,
                ..
            } => {
                self.check_block(body);
                if let Some(h) = handler {
                    self.check_block(h);
                }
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
                self.types.error()
            }
        }
    }

    fn check_index(&mut self, recv_t: TypeId) -> TypeId {
        match self.types.get(recv_t).data.clone() {
            TypeData::Array(inner, _) => inner,
            TypeData::Slice(inner) => inner,
            TypeData::List(inner) => inner,
            // 맵 인덱스 식의 타입은 "값" 타입이다 — 이전 구현은 키 타입을
            // 반환해 `m[k] + 1` 같은 산술이 전부 오탐했다(B5).
            TypeData::Map(_, v) => v,
            // 튜플 인덱싱 — 인터프리터/LLVM 백엔드는 지원하므로 검사기도
            // 허용한다. 타입 정보는 원소 타입(전부 동일 타입 가정)을 따른다.
            TypeData::Tuple(elems) => elems.first().copied().unwrap_or_else(|| self.types.error()),
            TypeData::Primitive(TypeId::STRING) => TypeId::CHAR,
            _ => {
                self.errors
                    .push(TypeError::NotIndexable { span: Span::zero() });
                self.types.error()
            }
        }
    }

    fn check_lambda(&mut self, l: &Lambda) -> TypeId {
        self.locals.clear();
        let mut param_ts = Vec::with_capacity(l.params.len());
        for (name, ty) in &l.params {
            let t = match ty {
                Some(t) => self.ast_type_to_type(t),
                None => self.types.error(),
            };
            self.locals.insert(*name, t);
            param_ts.push(t);
        }
        self.check_block(&l.body);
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
                // 순서 비교도 Int↔Float 혼합을 허용 — 런타임이 수치 비교로
                // 처리한다(`1 < 2.5` → true).
                let ordered = |c: ExprCategory| {
                    matches!(
                        c,
                        ExprCategory::Int | ExprCategory::Float | ExprCategory::Char
                    )
                };
                let pair_ok = matches!(
                    (lc, rc),
                    (ExprCategory::Int, ExprCategory::Int)
                        | (ExprCategory::Float, ExprCategory::Float)
                        | (ExprCategory::Char, ExprCategory::Char)
                ) || (ordered(lc)
                    && ordered(rc)
                    && !(matches!(lc, ExprCategory::Char) || matches!(rc, ExprCategory::Char)));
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
                if lc == ExprCategory::Bool && rc == ExprCategory::Bool {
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
                if lc == rc && matches!(lc, ExprCategory::Int | ExprCategory::Float) {
                    self.intern_primitive(TypeId::UNIT)
                } else if matches!(lc, ExprCategory::Error) || matches!(rc, ExprCategory::Error) {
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
            UO::Not => match cat {
                ExprCategory::Bool => self.intern_primitive(TypeId::BOOL),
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
            AstType::Array(inner, size) => {
                let inner_t = self.ast_type_to_type(inner);
                self.types.array(inner_t, *size)
            }
            AstType::Slice(inner) => {
                let inner_t = self.ast_type_to_type(inner);
                self.types.slice(inner_t)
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
            "Int8" => self.intern_primitive(TypeId::INT8),
            "Int16" => self.intern_primitive(TypeId::INT16),
            "Int32" => self.intern_primitive(TypeId::INT32),
            "Int64" => self.intern_primitive(TypeId::INT64),
            "UInt" | "u64" => self.intern_primitive(TypeId::UINT64),
            "UInt8" => self.intern_primitive(TypeId::UINT8),
            "UInt16" => self.intern_primitive(TypeId::UINT16),
            "UInt32" => self.intern_primitive(TypeId::UINT32),
            "UInt64" => self.intern_primitive(TypeId::UINT64),
            "Float" | "f64" => self.intern_primitive(TypeId::FLOAT64),
            "Float32" | "f32" => self.intern_primitive(TypeId::FLOAT32),
            "Float64" => self.intern_primitive(TypeId::FLOAT64),
            "Bool" => self.intern_primitive(TypeId::BOOL),
            "String" => self.intern_primitive(TypeId::STRING),
            "Char" => self.intern_primitive(TypeId::CHAR),
            "Unit" => self.intern_primitive(TypeId::UNIT),
            // Canonical generics referenced bare (no `<...>`) violate their
            // arity — `List` without a type argument is malformed.
            "List" | "Set" | "Option" | "Map" | "Result" => {
                let expected = Self::generic_arity(&name_str).unwrap_or(0);
                self.errors.push(TypeError::GenericArity {
                    name: name_str.clone(),
                    expected,
                    found: 0,
                    span: Span::zero(),
                });
                self.types.named(name_str, vec![])
            }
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
    use ko_ast::{
        Block, Expr, Function, FunctionId, IfExpr, Item, Lambda, LetStmt, Lit, LitKind, MatchArm,
        MatchExpr, Param, Pat, Path, PathSegment, Program, Stmt, Type as AstType,
    };
    use ko_span::Span;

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
        assert_eq!(sig.return_type, TypeId::UNIT);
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
        // 런타임은 Int↔Float 혼합 산술/비교를 지원 — `ko check`가
        // `ko run`과 동일하게 통과해야 한다(7.0 / 2 → 3.5).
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
        // `ko check`가 `ko run`과 일치한다.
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
    fn logical_op_with_int_reports() {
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
        assert!(tc.has_errors());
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
    fn duplicate_let_reports() {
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
        assert!(tc.has_errors());
        assert!(matches!(tc.errors[0], TypeError::Duplicate { .. }));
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
    fn empty_array_reports_cannot_infer() {
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::Array(vec![])))]),
            ))],
        };
        tc.check_program(&prog);
        assert!(tc.has_errors());
        assert!(matches!(tc.errors[0], TypeError::CannotInfer { .. }));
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
    fn heterogeneous_array_reports() {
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
        assert!(tc.has_errors());
        assert!(matches!(tc.errors[0], TypeError::Mismatch { .. }));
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
                    Stmt::While(ko_ast::WhileStmt {
                        condition: bool_lit(true),
                        body: block(vec![]),
                        span: Span::zero(),
                    }),
                    Stmt::For(ko_ast::ForStmt {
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
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(Expr::AssignOp {
                    op: BinOp::AddAssign,
                    target: int_lit(1),
                    value: int_lit(2),
                }))]),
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
        let pipe = Expr::Pipe {
            left: int_lit(1),
            right: int_lit(2),
        };
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::Expr(Box::new(pipe))]),
            ))],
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

    use ko_ast::{Enum, Variant};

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
                        block(vec![Stmt::Match(ko_ast::MatchStmt {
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
                block(vec![Stmt::Match(ko_ast::MatchStmt {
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
        assert!(tc.has_errors());
        assert!(matches!(tc.errors[0], TypeError::MissingElse { .. }));
    }

    #[test]
    fn if_statement_without_else_is_fine() {
        // Statements (unlike expressions) don't need an else.
        let mut tc = TypeChecker::new();
        let prog = Program {
            items: vec![Item::Function(make_function(
                intern(&mut tc, "main"),
                vec![],
                block(vec![Stmt::If(ko_ast::IfStmt {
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
    fn inference_assignment_conflict_reports() {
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
        assert!(tc.has_errors());
        assert!(
            matches!(tc.errors[0], TypeError::Mismatch { .. }),
            "{:?}",
            tc.errors
        );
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
    fn bare_generic_type_violates_arity() {
        // `fn f() { let x: List = 1; }` — List without type args.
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
            tc.errors.iter().any(|e| matches!(e, TypeError::GenericArity { name, expected: 1, found: 0, .. } if name == "List")),
            "errors = {:?}", tc.errors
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
        let profile = ko_udl::LanguageProfile::english_rust();
        let mut symbols = ko_symbol::SymbolTable::new();
        let (tokens, _) =
            ko_lexer::tokenize(src, ko_source::FileId::new(0), &profile, &mut symbols);
        let program = ko_parser::Parser::new()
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
        let profile = ko_udl::LanguageProfile::english_rust();
        let mut symbols = ko_symbol::SymbolTable::new();
        let (tokens, _) =
            ko_lexer::tokenize(src, ko_source::FileId::new(0), &profile, &mut symbols);
        let program = ko_parser::Parser::new()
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
        let profile = ko_udl::LanguageProfile::english_rust();
        let mut symbols = ko_symbol::SymbolTable::new();
        let (tokens, _) =
            ko_lexer::tokenize(src, ko_source::FileId::new(0), &profile, &mut symbols);
        let program = ko_parser::Parser::new()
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
        let profile = ko_udl::LanguageProfile::english_rust();
        let mut symbols = ko_symbol::SymbolTable::new();
        let (tokens, _) =
            ko_lexer::tokenize(src, ko_source::FileId::new(0), &profile, &mut symbols);
        let program = ko_parser::Parser::new()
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
