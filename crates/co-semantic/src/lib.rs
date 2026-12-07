//! Co lang Semantic Analysis
//!
//! Provides name resolution, scope management, and symbol table operations.

use co_span::Span;
use co_symbol::{SymbolId, SymbolTable};
use co_type::TypeId;
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct Scope {
    pub parent: Option<usize>,
    pub bindings: HashMap<SymbolId, Binding>,
}

#[derive(Clone, Debug)]
pub struct Binding {
    pub id: SymbolId,
    pub kind: BindingKind,
    pub span: Span,
    pub type_id: Option<TypeId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindingKind {
    Variable,
    Function,
    Constant,
    Parameter,
    Struct,
    Enum,
    Trait,
    Impl,
    Type,
    Module,
    Import,
    SelfParam,
}

impl Scope {
    pub fn new(parent: Option<usize>) -> Self {
        Self {
            parent,
            bindings: HashMap::new(),
        }
    }

    pub fn get(&self, id: SymbolId) -> Option<&Binding> {
        self.bindings.get(&id)
    }

    pub fn insert(&mut self, id: SymbolId, binding: Binding) {
        self.bindings.insert(id, binding);
    }

    pub fn contains(&self, id: SymbolId) -> bool {
        self.bindings.contains_key(&id)
    }

    pub fn len(&self) -> usize {
        self.bindings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }
}

#[derive(Default, Clone, Debug)]
pub struct ScopeTree {
    scopes: Vec<Scope>,
    current: usize,
}

impl ScopeTree {
    pub fn new() -> Self {
        let root = Scope::new(None);
        Self {
            scopes: vec![root],
            current: 0,
        }
    }

    pub fn push_scope(&mut self) -> usize {
        let id = self.scopes.len();
        self.scopes.push(Scope::new(Some(self.current)));
        self.current = id;
        id
    }

    pub fn pop_scope(&mut self) {
        if let Some(parent) = self.scopes[self.current].parent {
            self.current = parent;
        }
    }

    pub fn current_scope(&self) -> usize {
        self.current
    }

    pub fn scope(&self, id: usize) -> &Scope {
        &self.scopes[id]
    }

    pub fn scope_mut(&mut self, id: usize) -> &mut Scope {
        &mut self.scopes[id]
    }

    pub fn insert(&mut self, id: SymbolId, binding: Binding) {
        self.scopes[self.current].insert(id, binding);
    }

    pub fn resolve(&self, id: SymbolId) -> Option<&Binding> {
        let mut scope_id = Some(self.current);
        while let Some(sid) = scope_id {
            if let Some(binding) = self.scopes[sid].get(id) {
                return Some(binding);
            }
            scope_id = self.scopes[sid].parent;
        }
        None
    }

    pub fn resolve_local(&self, id: SymbolId) -> Option<&Binding> {
        self.scopes[self.current].get(id)
    }

    pub fn define_function(&mut self, id: SymbolId, span: Span, type_id: Option<TypeId>) {
        self.insert(
            id,
            Binding {
                id,
                kind: BindingKind::Function,
                span,
                type_id,
            },
        );
    }

    pub fn define_variable(&mut self, id: SymbolId, span: Span, type_id: Option<TypeId>) {
        self.insert(
            id,
            Binding {
                id,
                kind: BindingKind::Variable,
                span,
                type_id,
            },
        );
    }

    pub fn define_parameter(&mut self, id: SymbolId, span: Span, type_id: Option<TypeId>) {
        self.insert(
            id,
            Binding {
                id,
                kind: BindingKind::Parameter,
                span,
                type_id,
            },
        );
    }

    pub fn define_constant(&mut self, id: SymbolId, span: Span, type_id: Option<TypeId>) {
        self.insert(
            id,
            Binding {
                id,
                kind: BindingKind::Constant,
                span,
                type_id,
            },
        );
    }

    pub fn define_type(&mut self, id: SymbolId, span: Span, type_id: Option<TypeId>) {
        self.insert(
            id,
            Binding {
                id,
                kind: BindingKind::Type,
                span,
                type_id,
            },
        );
    }

    pub fn define_struct(&mut self, id: SymbolId, span: Span, type_id: Option<TypeId>) {
        self.insert(
            id,
            Binding {
                id,
                kind: BindingKind::Struct,
                span,
                type_id,
            },
        );
    }

    pub fn define_enum(&mut self, id: SymbolId, span: Span, type_id: Option<TypeId>) {
        self.insert(
            id,
            Binding {
                id,
                kind: BindingKind::Enum,
                span,
                type_id,
            },
        );
    }

    pub fn define_trait(&mut self, id: SymbolId, span: Span, type_id: Option<TypeId>) {
        self.insert(
            id,
            Binding {
                id,
                kind: BindingKind::Trait,
                span,
                type_id,
            },
        );
    }

    pub fn define_module(&mut self, id: SymbolId, span: Span, type_id: Option<TypeId>) {
        self.insert(
            id,
            Binding {
                id,
                kind: BindingKind::Module,
                span,
                type_id,
            },
        );
    }

    pub fn define_self_param(&mut self, id: SymbolId, span: Span, type_id: Option<TypeId>) {
        self.insert(
            id,
            Binding {
                id,
                kind: BindingKind::SelfParam,
                span,
                type_id,
            },
        );
    }

    pub fn scope_count(&self) -> usize {
        self.scopes.len()
    }

    pub fn root_scope(&self) -> usize {
        0
    }
}

#[derive(Debug)]
pub struct SemanticDatabase {
    pub symbols: SymbolTable,
    pub scope_tree: ScopeTree,
    pub errors: Vec<SemanticError>,
}

impl SemanticDatabase {
    pub fn new() -> Self {
        Self {
            symbols: SymbolTable::new(),
            scope_tree: ScopeTree::new(),
            errors: Vec::new(),
        }
    }

    pub fn intern(&mut self, name: &str) -> SymbolId {
        self.symbols.intern(name)
    }

    pub fn resolve_name(&self, name: &str) -> Option<SymbolId> {
        self.symbols.get(name)
    }

    pub fn push_error(&mut self, error: SemanticError) {
        self.errors.push(error);
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    pub fn error_count(&self) -> usize {
        self.errors.len()
    }
}

impl Default for SemanticDatabase {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SemanticError {
    UndefinedVariable {
        name: String,
        span: Span,
    },
    UndefinedFunction {
        name: String,
        span: Span,
    },
    UndefinedType {
        name: String,
        span: Span,
    },
    DuplicateDefinition {
        name: String,
        span: Span,
        previous: Span,
    },
    InvalidAssignment {
        span: Span,
    },
    TypeMismatch {
        expected: String,
        found: String,
        span: Span,
    },
    CannotInferType {
        span: Span,
    },
    WrongArgumentCount {
        expected: usize,
        found: usize,
        span: Span,
    },
    ImmutableAssignment {
        name: String,
        span: Span,
    },
}

impl SemanticError {
    /// 런타임이 `try`/`catch`로 받을 수 있는 오류인지.
    /// UndefinedVariable/UndefinedFunction은 런타임 UndefinedVariable로,
    /// WrongArgumentCount는 ArityMismatch로, ImmutableAssignment와
    /// InvalidAssignment는 런타임 할당 오류로 catch된다.
    /// UndefinedType·DuplicateDefinition·TypeMismatch·CannotInferType은
    /// 순수 정적 진단이라 catch 불가 — try 안에서도 보고해야 한다.
    fn is_runtime_catchable(&self) -> bool {
        matches!(
            self,
            Self::UndefinedVariable { .. }
                | Self::UndefinedFunction { .. }
                | Self::WrongArgumentCount { .. }
                | Self::ImmutableAssignment { .. }
                | Self::InvalidAssignment { .. }
        )
    }
}

/// catch 패턴이 모든 값을 받아들이는가(반박불가) — `_`와
/// 순수 바인딩 `e`만 참이다. `x @ pat`(inner Some)·리터럴·튜플·
/// or·range 패턴은 불일치 시 런타임이 원래 오류를 재전파한다.
fn pat_is_irrefutable(p: &Pat) -> bool {
    match p {
        Pat::Wild => true,
        Pat::Ident { inner, .. } => inner.is_none(),
        _ => false,
    }
}

impl std::fmt::Display for SemanticError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UndefinedVariable { name, .. } => write!(f, "undefined variable: {}", name),
            Self::UndefinedFunction { name, .. } => write!(f, "undefined function: {}", name),
            Self::UndefinedType { name, .. } => write!(f, "undefined type: {}", name),
            Self::DuplicateDefinition { name, .. } => {
                write!(f, "duplicate definition: {}", name)
            }
            Self::InvalidAssignment { .. } => write!(f, "invalid assignment"),
            Self::TypeMismatch {
                expected, found, ..
            } => write!(f, "type mismatch: expected {}, found {}", expected, found),
            Self::CannotInferType { .. } => write!(f, "cannot infer type"),
            Self::WrongArgumentCount {
                expected, found, ..
            } => write!(
                f,
                "wrong argument count: expected {}, found {}",
                expected, found
            ),
            Self::ImmutableAssignment { name, .. } => {
                write!(f, "cannot assign to immutable binding: {}", name)
            }
        }
    }
}

impl std::error::Error for SemanticError {}

// ---------------------------------------------------------------------------
// Name resolution (Step 1.9)
// ---------------------------------------------------------------------------

use co_ast::{Expr, Item, LitKind, Pat, Program, Stmt, Type as AstType};

/// 조건식이 리터럴 bool로 확정되는지 — `if false { ... }` 죽은 분기를
/// 런타임과 동일하게 건너뛰기 위한 판정(괄호는 벗긴다).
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

/// A registered function signature (Step 1.9: "함수 시그니처 등록").
#[derive(Clone, Debug)]
pub struct FunctionSignature {
    /// Function name as text.
    pub name: String,
    /// Number of parameters.
    pub arity: usize,
    /// Declared return type, if any.
    pub return_type: Option<AstType>,
    /// Span of the declaration.
    pub span: Span,
}

/// Name resolver: builds the scope tree over a `Program`, registers
/// function signatures and global bindings, maps local variables to their
/// declaring scope, and reports undefined / duplicate names.
///
/// Single-file mode: `use`/`import` items are treated as no-ops (there is
/// no module system yet) but are recorded in [`Resolver::imports`].
pub struct Resolver {
    /// Scope tree built during the last `resolve` run (root = globals).
    pub scopes: ScopeTree,
    /// Function signatures registered during the last run, keyed by symbol.
    pub signatures: HashMap<SymbolId, FunctionSignature>,
    /// `use` paths recorded during the last run (single-file no-op).
    pub imports: Vec<String>,
    /// Names always considered defined (the standard builtins). Tests may
    /// clear or extend this set.
    pub externals: std::collections::HashSet<String>,
    /// Python-style profiles allow bare `x = v` to declare a new binding
    /// (matches the interpreter's `auto_declare`). When true, a naked
    /// assignment target that is not yet defined is declared instead of
    /// reported as an undefined variable. (P3-1 스코프 규칙 상충 해소)
    pub auto_declare: bool,
    /// Diagnostics collected during the last run.
    errors: Vec<SemanticError>,
    symbols: SymbolTable,
}

impl Default for Resolver {
    fn default() -> Self {
        Self::new()
    }
}

impl Resolver {
    /// A resolver with the standard builtin names pre-registered.
    pub fn new() -> Self {
        let mut externals: std::collections::HashSet<String> = [
            "print",
            "println",
            "input",
            "len",
            "range",
            "int",
            "float",
            "str",
            "bool",
            "char",
            "abs",
            "min",
            "max",
            "sqrt",
            "pow",
            "floor",
            "ceil",
            "round",
            "trunc",
            "exp",
            "ln",
            "log2",
            "log10",
            "sin",
            "cos",
            "tan",
            "asin",
            "acos",
            "atan",
            "sinh",
            "cosh",
            "tanh",
            "asinh",
            "acosh",
            "atanh",
            "atan2",
            "hypot",
            "gcd",
            "lcm",
            "clamp",
            "sign",
            "radians",
            "degrees",
            "push",
            "pop",
            "get",
            "contains",
            "append",
            "split",
            "join",
            "sort",
            "reverse",
            "map",
            "filter",
            "reduce",
            "assert",
            "upper",
            "lower",
            "trim",
            "replace",
            "find",
            "index_of",
            "starts_with",
            "ends_with",
            "sub",
            "slice",
            "char_at",
            "substring",
            "concat",
            "mean",
            "remove_at",
            "random",
            "randint",
            "chars",
            "repeat",
            "to_int",
            "sum",
            "product",
            "flatten",
            "enumerate",
            "unique",
            "any",
            "all",
            "read_file",
            "write_file",
            "file_exists",
            "append_file",
            "remove_file",
            "file_size",
            "zip",
            "take",
            "drop",
            "chunk",
            "lines",
            "words",
            "pad",
            "center",
            "capitalize",
            "items",
            "get_or",
            "merge",
            "is_prime",
            "next_prime",
            "digits",
            "count",
            "pad_start",
            "title",
            "is_nan",
            "is_inf",
            "round_to",
            "cbrt",
            "partition",
            "rpartition",
            "fmod",
            "copysign",
            "exp2",
            "expm1",
            "log1p",
            "strip_prefix",
            "strip_suffix",
            "is_alpha",
            "is_digit",
            "is_alnum",
            "is_space",
            "popcount",
            "clz",
            "ctz",
            "fma",
            "trim_start",
            "trim_end",
            "chomp",
            "swapcase",
            "fract",
            "recip",
            "log",
            "div_euclid",
            "rem_euclid",
            "is_upper",
            "is_lower",
            "is_ascii",
            "expandtabs",
            "snake_case",
            "camel_case",
            "pascal_case",
            "kebab_case",
            "common_prefix",
            "common_suffix",
            "round_ties_even",
            "is_finite",
            "signbit",
            "next_up",
            "next_down",
            "current_dir",
            "path_join",
            "base_name",
            "dir_name",
            "is_link",
            "flat_map",
            "take_while",
            "drop_while",
            "intersect",
            "union",
            "difference",
            "intersperse",
            "find_index",
            "count_if",
            "min_by",
            "max_by",
            "sort_by",
            "list_dir",
            "make_dir",
            "remove_dir",
            "rename_file",
            "scan",
            "detect",
            "windows",
            "rotate",
            "minimum",
            "maximum",
            "group_by",
            "partition_if",
            "chunks_exact",
            "read_lines",
            "write_lines",
            "copy_file",
            "is_dir",
            "is_file",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        externals.extend(co_gui::builtin_names().map(str::to_string));
        Self {
            scopes: ScopeTree::new(),
            signatures: HashMap::new(),
            imports: Vec::new(),
            externals,
            errors: Vec::new(),
            symbols: SymbolTable::new(),
            auto_declare: false,
        }
    }

    /// Resolve a whole program. Returns the collected diagnostics (they are
    /// also drained from the resolver's own buffer).
    pub fn resolve(&mut self, program: &Program, symbols: &SymbolTable) -> Vec<SemanticError> {
        // Adopt the parser's table (cheap Arc-backed clone) so SymbolIds
        // resolve to their original names.
        self.symbols = symbols.clone();
        self.scopes = ScopeTree::new();
        self.signatures.clear();
        self.imports.clear();
        self.errors.clear();

        // First pass: declare top-level items so functions can refer to
        // each other regardless of order.
        for item in &program.items {
            self.declare_item(item);
        }
        // Second pass: check bodies.
        for item in &program.items {
            self.check_item(item);
        }
        std::mem::take(&mut self.errors)
    }

    /// Names currently defined: scope chain + externals.
    fn is_defined(&self, id: SymbolId) -> bool {
        // SymbolId::INVALID는 생략된 이름 플레이스홀더 — resolve하면
        // 패닉하므로 정의된 것으로 간주해 진단을 건너뛴다.
        if id == SymbolId::INVALID {
            return true;
        }
        if self.scopes.resolve(id).is_some() {
            return true;
        }
        self.externals.contains(self.name(id))
    }

    fn name(&self, id: SymbolId) -> &str {
        self.symbols.resolve(id)
    }

    fn dup(&mut self, id: SymbolId, span: Span) -> bool {
        // Returns true when the name was already bound in the same scope.
        if self.scopes.resolve_local(id).is_some() {
            let previous = self
                .scopes
                .resolve_local(id)
                .map(|b| b.span)
                .unwrap_or_else(Span::zero);
            self.errors.push(SemanticError::DuplicateDefinition {
                name: self.name(id).to_string(),
                span,
                previous,
            });
            true
        } else {
            false
        }
    }

    // -- first pass: declarations -------------------------------------------

    fn declare_item(&mut self, item: &Item) {
        match item {
            Item::Function(f) => {
                // malformed async 항목 등은 name이 INVALID일 수 있다 —
                // name()/define_* 전에 걸러야 resolve() 인덱스 패닉을 막는다.
                if f.name == SymbolId::INVALID {
                    return;
                }
                let span = f.span;
                let sig = FunctionSignature {
                    name: self.name(f.name).to_string(),
                    arity: f.params.len(),
                    return_type: f.return_type.as_deref().cloned(),
                    span,
                };
                self.dup(f.name, span);
                self.scopes.define_function(f.name, span, None);
                self.signatures.insert(f.name, sig);
            }
            Item::Struct(s) => {
                self.dup(s.name, s.span);
                self.scopes.define_struct(s.name, s.span, None);
            }
            Item::Enum(e) => {
                self.dup(e.name, e.span);
                self.scopes.define_enum(e.name, e.span, None);
                // 변형명도 바인딩 — match 패턴 `Shape::Circle(r)`의
                // TupleStruct path는 변형 심볼만 가지므로 등록해야
                // "undefined variable" 오탐이 나지 않는다.
                for v in &e.variants {
                    self.scopes.define_enum(v.name, v.span, None);
                }
            }
            Item::Trait(t) => {
                self.dup(t.name, t.span);
                self.scopes.define_trait(t.name, t.span, None);
            }
            Item::TypeAlias(a) => {
                self.dup(a.name, a.span);
                self.scopes.define_type(a.name, a.span, None);
            }
            Item::Const(c) => {
                self.dup(c.name, c.span);
                self.scopes.define_constant(c.name, c.span, None);
            }
            Item::Static(s) => {
                self.dup(s.name, s.span);
                self.scopes.define_constant(s.name, s.span, None);
            }
            // `use` in single-file mode is a no-op, recorded only.
            Item::Use(u) => {
                let path = u
                    .path
                    .segments
                    .iter()
                    .map(|seg| self.name(seg.name).to_string())
                    .collect::<Vec<_>>()
                    .join("::");
                self.imports.push(path);
            }
            // impl 블록의 메서드는 타입별 네임스페이스에 속한다 —
            // `impl P { fn val }`과 `impl Q { fn val }`의 동명 메서드는
            // 충돌이 아니므로 dup 보고를 생략한다(런타임도 impl별
            // 디스패치라 허용). 시그니처/함수 바인딩은 등록해 호출
            // 해석이 가능하게 한다.
            Item::Impl(i) => {
                for sub in &i.items {
                    if let Item::Function(f) = sub {
                        if f.name == SymbolId::INVALID {
                            continue;
                        }
                        let sig = FunctionSignature {
                            name: self.name(f.name).to_string(),
                            arity: f.params.len(),
                            return_type: f.return_type.as_deref().cloned(),
                            span: f.span,
                        };
                        self.scopes.define_function(f.name, f.span, None);
                        self.signatures.insert(f.name, sig);
                    } else {
                        self.declare_item(sub);
                    }
                }
            }
        }
    }

    // -- second pass: bodies -------------------------------------------------

    fn check_item(&mut self, item: &Item) {
        match item {
            Item::Function(f) => self.check_function(f),
            Item::Const(c) => {
                self.check_type(&c.ty);
                self.check_expr(&c.value);
            }
            Item::Static(s) => {
                self.check_type(&s.ty);
                if let Some(v) = &s.value {
                    self.check_expr(v);
                }
            }
            Item::Impl(i) => {
                for sub in &i.items {
                    self.check_item(sub);
                }
            }
            _ => {}
        }
    }

    fn check_function(&mut self, f: &co_ast::Function) {
        self.scopes.push_scope();
        // Generic parameters are visible as types inside the function.
        for g in &f.generics {
            self.scopes.define_type(g.name, g.span, None);
        }
        for p in &f.params {
            self.check_type(&p.ty);
            self.dup(p.name, p.span);
            self.scopes.define_parameter(p.name, p.span, None);
        }
        if let Some(rt) = &f.return_type {
            self.check_type(rt);
        }
        self.check_block(&f.body);
        self.scopes.pop_scope();
    }

    fn check_block(&mut self, block: &co_ast::Block) {
        self.scopes.push_scope();
        for stmt in &block.stmts {
            self.check_stmt(stmt);
        }
        self.scopes.pop_scope();
    }

    fn check_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Let(s) => {
                // 재귀 람다 `let f = |n| ... f(n-1)` — 런타임이 클로저
                // 캡처로 자기참조를 허용하므로 람다 값일 때는 바인딩을
                // 값 검사 전에 도입한다. 비람다 값은 Rust식으로 바깥
                // 바인딩을 먼저 보게 하기 위해 검사 후 도입한다.
                let is_lambda = matches!(&*s.value, Expr::Lambda(_));
                if is_lambda {
                    self.scopes.define_variable(s.name, s.span, None);
                }
                self.check_expr(&s.value);
                if let Some(t) = &s.ty {
                    self.check_type(t);
                }
                // 값은 바인딩 도입 전에 검사한다(Rust식: `let x = x;`는
                // 바깥 x를 가리킴). let 재바인딩은 런타임이 허용하므로
                // dup 검사를 하지 않는다 — 인터프리터와의 괴리 오탐이었다.
                self.scopes.define_variable(s.name, s.span, None);
            }
            Stmt::Expr(e) => self.check_expr(e),
            Stmt::Return(e) => {
                if let Some(e) = e {
                    self.check_expr(e);
                }
            }
            Stmt::Break | Stmt::Continue => {}
            Stmt::While(s) => {
                self.check_expr(&s.condition);
                if lit_bool(&s.condition) != Some(false) {
                    self.check_block(&s.body);
                }
            }
            Stmt::For(s) => {
                self.check_expr(&s.iterable);
                self.scopes.push_scope();
                self.scopes.define_variable(s.variable, s.span, None);
                self.check_block(&s.body);
                self.scopes.pop_scope();
            }
            Stmt::Loop(s) => self.check_block(&s.body),
            Stmt::If(s) => {
                self.check_expr(&s.condition);
                // 리터럴 조건의 죽은 분기는 런타임이 실행하지 않는다 —
                // `if false { nosuchfn() }`를 undefined로 보고하지 않는다.
                let cond = lit_bool(&s.condition);
                if cond != Some(false) {
                    self.check_block(&s.then_branch);
                }
                if let Some(e) = &s.else_branch {
                    if cond != Some(true) {
                        match e {
                            co_ast::StmtOrBlock::Block(b) => self.check_block(b),
                            co_ast::StmtOrBlock::Stmt(st) => self.check_stmt(st),
                        }
                    }
                }
            }
            Stmt::Match(s) => {
                self.check_expr(&s.expr);
                for arm in &s.arms {
                    self.scopes.push_scope();
                    self.check_pattern(&arm.pattern);
                    if let Some(g) = &arm.guard {
                        self.check_expr(g);
                    }
                    self.check_expr(&arm.body);
                    self.scopes.pop_scope();
                }
            }
        }
    }

    fn check_pattern(&mut self, pat: &Pat) {
        match pat {
            Pat::Wild | Pat::Rest => {}
            Pat::Lit(e) => self.check_expr(e),
            Pat::Ident { name, inner } => {
                // 패턴 바인딩 중복(`(x, x)`)은 런타임이 후자가 덮어쓰며
                // 허용한다 — checkers도 같은 의미론을 따른다.
                self.scopes.define_variable(*name, Span::zero(), None);
                if let Some(inner) = inner {
                    self.check_pattern(inner);
                }
            }
            Pat::Tuple(pats) => {
                for p in pats {
                    self.check_pattern(p);
                }
            }
            Pat::Or(pats) => {
                // or-대안은 런타임에서 매칭된 하나만 바인딩을 남긴다 —
                // 모든 대안이 바인딩하는 이름의 교집합만 arm 스코프에
                // 정의해야 `E::A(x) | E::B(y)`의 `y` 참조가
                // 미바인딩으로 잡힌다. 각 대안을 임시 스코프에서 검사해
                // 바인딩 이름 집합을 모은다.
                let mut common: Option<Vec<SymbolId>> = None;
                for p in pats {
                    self.scopes.push_scope();
                    self.check_pattern(p);
                    let cur = self.scopes.current_scope();
                    let added: Vec<SymbolId> =
                        self.scopes.scope(cur).bindings.keys().copied().collect();
                    self.scopes.pop_scope();
                    common = Some(match common {
                        None => added,
                        Some(prev) => {
                            let keys: std::collections::HashSet<SymbolId> =
                                added.iter().copied().collect();
                            prev.into_iter().filter(|k| keys.contains(k)).collect()
                        }
                    });
                }
                if let Some(names) = common {
                    for name in names {
                        self.scopes.define_variable(name, Span::zero(), None);
                    }
                }
            }
            Pat::TupleStruct { path, fields } => {
                if !self.is_defined(*path) {
                    self.errors.push(SemanticError::UndefinedVariable {
                        name: self.name(*path).to_string(),
                        span: Span::zero(),
                    });
                }
                for p in fields {
                    self.check_pattern(p);
                }
            }
            Pat::Range { lo, hi, .. } => {
                self.check_expr(lo);
                self.check_expr(hi);
            }
        }
    }

    fn check_expr(&mut self, expr: &Expr) {
        match expr {
            Expr::Path(p) => self.check_path(p, false),
            Expr::Literal(_) | Expr::Error => {}
            Expr::Binary { left, right, .. } => {
                self.check_expr(left);
                self.check_expr(right);
            }
            Expr::Unary { operand, .. } => self.check_expr(operand),
            Expr::Call { func, args } => {
                if let Expr::Path(p) = &**func {
                    self.check_path(p, true);
                } else {
                    self.check_expr(func);
                }
                for a in args {
                    self.check_expr(a);
                }
            }
            Expr::MethodCall { object, args, .. } => {
                self.check_expr(object);
                for a in args {
                    self.check_expr(a);
                }
            }
            Expr::Index { object, index } => {
                self.check_expr(object);
                self.check_expr(index);
            }
            Expr::Field { object, .. } => self.check_expr(object),
            Expr::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.check_expr(s);
                }
                if let Some(e) = end {
                    self.check_expr(e);
                }
            }
            Expr::Assign { target, value } => {
                // Python식(auto_declare): 타겟이 정의되지 않은 단순 이름이면
                // 선언을 겸한다 — 인터프리터 auto_declare와 동일 규칙(P3-1). 이
                // 처리 없이는 나키드 대입이 UndefinedVariable로 오보고돼
                // indent 프로파일과 스코프 규칙이 상충했다.
                if self.auto_declare {
                    if let Expr::Path(p) = &**target {
                        if p.segments.len() == 1 {
                            let name = p.segments[0].name;
                            if !self.is_defined(name) {
                                self.scopes.define_variable(name, p.span, None);
                            }
                        }
                    }
                }
                self.check_expr(target);
                self.check_expr(value);
            }
            Expr::AssignOp { target, value, .. } => {
                self.check_expr(target);
                self.check_expr(value);
            }
            Expr::Block(b) => self.check_block(b),
            // CallBlock은 call 위치의 이름도 검사한다 — 본문만 보면
            // `nosuchfn() { }` 같은 호출 대상이 undefined로 빠진다.
            Expr::CallBlock { call, body, .. } => {
                self.check_expr(call);
                self.check_block(body);
            }
            Expr::If(i) => {
                self.check_expr(&i.condition);
                let cond = lit_bool(&i.condition);
                if cond != Some(false) {
                    self.check_block(&i.then_branch);
                }
                if let Some(e) = &i.else_branch {
                    if cond != Some(true) {
                        self.check_expr(e);
                    }
                }
            }
            Expr::Match(m) => {
                self.check_expr(&m.expr);
                for arm in &m.arms {
                    self.scopes.push_scope();
                    self.check_pattern(&arm.pattern);
                    if let Some(g) = &arm.guard {
                        self.check_expr(g);
                    }
                    self.check_expr(&arm.body);
                    self.scopes.pop_scope();
                }
            }
            Expr::Loop(l) => self.check_block(&l.body),
            Expr::While(w) => {
                self.check_expr(&w.condition);
                // `while false { ... }` 죽은 본문은 실행되지 않는다 —
                // Stmt::While와 동일 규칙.
                if lit_bool(&w.condition) != Some(false) {
                    self.check_block(&w.body);
                }
            }
            Expr::For(f) => {
                self.check_expr(&f.iterable);
                self.scopes.push_scope();
                self.scopes.define_variable(f.variable, Span::zero(), None);
                self.check_block(&f.body);
                self.scopes.pop_scope();
            }
            Expr::Break(_) | Expr::Continue => {}
            Expr::Return(e) => {
                if let Some(e) = e {
                    self.check_expr(e);
                }
            }
            Expr::Pipe { left, right } => {
                self.check_expr(left);
                self.check_expr(right);
            }
            Expr::Array(els) | Expr::Tuple(els) => {
                for e in els {
                    self.check_expr(e);
                }
            }
            Expr::Map(entries) => {
                for (k, v) in entries {
                    self.check_expr(k);
                    self.check_expr(v);
                }
            }
            Expr::Lambda(l) => {
                self.scopes.push_scope();
                for (name, ty) in &l.params {
                    if let Some(t) = ty {
                        self.check_type(t);
                    }
                    self.scopes.define_parameter(*name, Span::zero(), None);
                }
                if let Some(rt) = &l.return_type {
                    self.check_type(rt);
                }
                self.check_block(&l.body);
                self.scopes.pop_scope();
            }
            Expr::Await { expr, .. } => self.check_expr(expr),
            Expr::Paren(e) => self.check_expr(e),
            // try/throw — 본문·핸들러·파이널리의 이름 참조를 검사한다.
            Expr::Try {
                body,
                catch_pat,
                handler,
                finally,
                ..
            } => {
                // try 본문 안의 런타임 오류는 catch가 받으므로 해당 진단은
                // 보고하지 않는다(`try { nosuchvar } catch e {...}` 정상
                // 실행). 단 두 경우는 억제하지 않는다:
                //  - handler가 없는 `try {} finally {}` — 런타임이 catch
                //    하지 않고 오류가 그대로 전파된다.
                //  - 패턴이 반박불가하지 않은 `catch 42` 등 — 런타임이
                //    패턴 불일치 시 원래 오류를 재전파한다.
                // UndefinedType/DuplicateDefinition/TypeMismatch/
                // CannotInferType은 컴파일 타임 전용이라 try 안에서도 보고.
                // 핸들러/파이널리는 검사.
                let catchable =
                    handler.is_some() && catch_pat.as_ref().map(pat_is_irrefutable).unwrap_or(true);
                let err_mark = self.errors.len();
                self.check_block(body);
                if catchable {
                    let mut kept = self.errors.split_off(err_mark);
                    kept.retain(|e| !e.is_runtime_catchable());
                    self.errors.extend(kept);
                }
                // catch 패턴이 바인딩하는 이름은 핸들러 블록 안에서만
                // 유효하다 — match arm과 동일하게 패턴 스코프를 핸들러에
                // 씌운다(`catch e`의 e가 undefined variable로 오보고되지
                // 않도록).
                if catch_pat.is_some() || handler.is_some() {
                    self.scopes.push_scope();
                    if let Some(p) = catch_pat {
                        self.check_pattern(p);
                    }
                    if let Some(h) = handler {
                        self.check_block(h);
                    }
                    self.scopes.pop_scope();
                }
                if let Some(f) = finally {
                    self.check_block(f);
                }
            }
            Expr::Throw { value, .. } => self.check_expr(value),
            // 구조체 리터럴 — 타입 이름 참조와 필드값을 검사한다. 리터럴
            // 이름이 미정의 타입이면 Resolver가 명시적으로 잡는다.
            Expr::StructLiteral { name, fields, span } => {
                if !self.is_defined(*name) {
                    self.errors.push(SemanticError::UndefinedType {
                        name: self.name(*name).to_string(),
                        span: *span,
                    });
                }
                for (_, v) in fields {
                    self.check_expr(v);
                }
            }
        }
    }

    /// Check a path reference. `in_call` selects the `UndefinedFunction`
    /// diagnostic for unresolved single-segment paths used in call position.
    fn check_path(&mut self, p: &co_ast::Path, in_call: bool) {
        if p.segments.is_empty() {
            return;
        }
        let first = &p.segments[0];
        if !self.is_defined(first.name) {
            let name = self.name(first.name).to_string();
            if in_call && p.segments.len() == 1 {
                self.errors
                    .push(SemanticError::UndefinedFunction { name, span: p.span });
            } else {
                self.errors
                    .push(SemanticError::UndefinedVariable { name, span: p.span });
            }
        }
    }

    /// Check a type annotation. Primitives never reach this as `Named`
    /// (the parser maps them), so a `Named` symbol that is not declared
    /// anywhere is an undefined type. `SymbolId::INVALID` marks an omitted
    /// annotation and is tolerated.
    /// 내장 타입/제네릭 이름 — 선언 없이 타입 위치에 등장할 수 있다.
    /// co-typecheck resolve_type_by_id의 알려진 집합 + 제네릭 + UDL
    /// canonical 소문자 철자와 동기화. 이 목록이 없으면 `List<Int>` 같은
    /// 정상 주석이 "undefined type: List"로 오보고됐다.
    fn is_builtin_type_name(name: &str) -> bool {
        matches!(
            name,
            "Unit"
                | "Bool"
                | "bool"
                | "boolean"
                | "Int"
                | "int"
                | "int64"
                | "i64"
                | "Int8"
                | "Int16"
                | "Int32"
                | "Int64"
                | "UInt"
                | "uint"
                | "uint64"
                | "u64"
                | "UInt8"
                | "UInt16"
                | "UInt32"
                | "UInt64"
                | "Float"
                | "float"
                | "float64"
                | "double"
                | "f64"
                | "Float32"
                | "f32"
                | "Float64"
                | "Char"
                | "String"
                | "string"
                | "str"
                | "Str"
                | "Bytes"
                | "Self"
                | "List"
                | "list"
                | "Set"
                | "set"
                | "Option"
                | "option"
                | "Result"
                | "result"
                | "Map"
                | "map"
                | "Vec"
                | "vec"
                | "Tuple"
                | "tuple"
                | "bytes"
                | "any"
                | "Any"
        )
    }

    fn check_type(&mut self, ty: &AstType) {
        match ty {
            AstType::Named(sym) | AstType::Generic(sym) => {
                // 생략된 주석은 SymbolId::INVALID — resolve하면 패닉하므로
                // 이름 조회 전에 걸러야 한다.
                if *sym == SymbolId::INVALID {
                    return;
                }
                let name = self.name(*sym).to_string();
                if !Self::is_builtin_type_name(&name) && !self.is_defined(*sym) {
                    self.errors.push(SemanticError::UndefinedType {
                        name,
                        span: Span::zero(),
                    });
                }
            }
            AstType::Array(inner, _)
            | AstType::Slice(inner)
            | AstType::List(inner)
            | AstType::Set(inner)
            | AstType::Option(inner)
            | AstType::Ref(inner, _) => self.check_type(inner),
            AstType::Map(k, v) => {
                self.check_type(k);
                self.check_type(v);
            }
            AstType::Result(ok, err) => {
                self.check_type(ok);
                self.check_type(err);
            }
            AstType::Tuple(els) => {
                for e in els {
                    self.check_type(e);
                }
            }
            AstType::Func(params, ret) => {
                for p in params {
                    self.check_type(p);
                }
                self.check_type(ret);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_span() -> Span {
        Span::new(0, 0)
    }

    fn span_at(start: u32, end: u32) -> Span {
        Span::new(start, end)
    }

    #[test]
    fn test_scope_new() {
        let scope = Scope::new(None);
        assert!(scope.parent.is_none());
        assert!(scope.is_empty());
        assert_eq!(scope.len(), 0);
    }

    #[test]
    fn test_scope_child() {
        let scope = Scope::new(Some(0));
        assert_eq!(scope.parent, Some(0));
    }

    #[test]
    fn test_scope_insert_and_get() {
        let mut scope = Scope::new(None);
        let id = SymbolId::new(1);
        let binding = Binding {
            id,
            kind: BindingKind::Variable,
            span: dummy_span(),
            type_id: None,
        };
        scope.insert(id, binding.clone());
        assert!(scope.contains(id));
        assert!(scope.get(id).is_some());
        assert_eq!(scope.len(), 1);
    }

    #[test]
    fn test_scope_tree_new() {
        let tree = ScopeTree::new();
        assert_eq!(tree.current_scope(), 0);
        assert_eq!(tree.root_scope(), 0);
        assert_eq!(tree.scope_count(), 1);
    }

    #[test]
    fn test_scope_tree_push_pop() {
        let mut tree = ScopeTree::new();
        let root = tree.current_scope();
        let child = tree.push_scope();
        assert_ne!(child, root);
        assert_eq!(tree.current_scope(), child);
        assert_eq!(tree.scope_count(), 2);

        tree.pop_scope();
        assert_eq!(tree.current_scope(), root);
    }

    #[test]
    fn test_scope_tree_nested() {
        let mut tree = ScopeTree::new();
        let _a = tree.push_scope();
        let b = tree.push_scope();
        let c = tree.push_scope();
        assert_eq!(tree.current_scope(), c);
        tree.pop_scope();
        assert_eq!(tree.current_scope(), b);
    }

    #[test]
    fn test_scope_tree_resolve_in_current() {
        let mut tree = ScopeTree::new();
        let id = SymbolId::new(42);
        tree.define_variable(id, dummy_span(), None);
        assert!(tree.resolve(id).is_some());
        assert_eq!(tree.resolve(id).unwrap().kind, BindingKind::Variable);
    }

    #[test]
    fn test_scope_tree_resolve_in_parent() {
        let mut tree = ScopeTree::new();
        let id = SymbolId::new(42);
        tree.define_variable(id, dummy_span(), None);
        tree.push_scope();
        assert!(tree.resolve(id).is_some());
    }

    #[test]
    fn test_scope_tree_resolve_local_does_not_search_parent() {
        let mut tree = ScopeTree::new();
        let id = SymbolId::new(42);
        tree.define_variable(id, dummy_span(), None);
        tree.push_scope();
        assert!(tree.resolve_local(id).is_none());
    }

    #[test]
    fn test_scope_tree_resolve_undefined() {
        let tree = ScopeTree::new();
        let id = SymbolId::new(99);
        assert!(tree.resolve(id).is_none());
    }

    #[test]
    fn test_scope_tree_shadowing() {
        let mut tree = ScopeTree::new();
        let id = SymbolId::new(1);
        tree.define_variable(id, span_at(1, 2), None);
        tree.push_scope();
        tree.define_variable(id, span_at(5, 6), None);
        let resolved = tree.resolve(id).unwrap();
        assert_eq!(resolved.span.start, 5);
        assert_eq!(resolved.span.end, 6);
        tree.pop_scope();
        let resolved = tree.resolve(id).unwrap();
        assert_eq!(resolved.span.start, 1);
        assert_eq!(resolved.span.end, 2);
    }

    #[test]
    fn test_define_function() {
        let mut tree = ScopeTree::new();
        let id = SymbolId::new(1);
        tree.define_function(id, dummy_span(), None);
        let resolved = tree.resolve(id).unwrap();
        assert_eq!(resolved.kind, BindingKind::Function);
    }

    #[test]
    fn test_define_parameter() {
        let mut tree = ScopeTree::new();
        let id = SymbolId::new(1);
        tree.define_parameter(id, dummy_span(), None);
        let resolved = tree.resolve(id).unwrap();
        assert_eq!(resolved.kind, BindingKind::Parameter);
    }

    #[test]
    fn test_define_constant() {
        let mut tree = ScopeTree::new();
        let id = SymbolId::new(1);
        tree.define_constant(id, dummy_span(), None);
        let resolved = tree.resolve(id).unwrap();
        assert_eq!(resolved.kind, BindingKind::Constant);
    }

    #[test]
    fn test_define_type() {
        let mut tree = ScopeTree::new();
        let id = SymbolId::new(1);
        tree.define_type(id, dummy_span(), None);
        let resolved = tree.resolve(id).unwrap();
        assert_eq!(resolved.kind, BindingKind::Type);
    }

    #[test]
    fn test_define_struct_enum_trait_module() {
        let mut tree = ScopeTree::new();
        let s = SymbolId::new(1);
        let e = SymbolId::new(2);
        let t = SymbolId::new(3);
        let m = SymbolId::new(4);
        tree.define_struct(s, dummy_span(), None);
        tree.define_enum(e, dummy_span(), None);
        tree.define_trait(t, dummy_span(), None);
        tree.define_module(m, dummy_span(), None);
        assert_eq!(tree.resolve(s).unwrap().kind, BindingKind::Struct);
        assert_eq!(tree.resolve(e).unwrap().kind, BindingKind::Enum);
        assert_eq!(tree.resolve(t).unwrap().kind, BindingKind::Trait);
        assert_eq!(tree.resolve(m).unwrap().kind, BindingKind::Module);
    }

    #[test]
    fn test_define_self_param() {
        let mut tree = ScopeTree::new();
        let id = SymbolId::new(1);
        tree.define_self_param(id, dummy_span(), None);
        let resolved = tree.resolve(id).unwrap();
        assert_eq!(resolved.kind, BindingKind::SelfParam);
    }

    #[test]
    fn test_scope_access() {
        let mut tree = ScopeTree::new();
        let root = tree.root_scope();
        let id = SymbolId::new(1);
        tree.define_variable(id, dummy_span(), None);
        let scope = tree.scope(root);
        assert!(scope.contains(id));
    }

    #[test]
    fn test_scope_mut_access() {
        let mut tree = ScopeTree::new();
        let root = tree.root_scope();
        let id = SymbolId::new(1);
        tree.scope_mut(root).insert(
            id,
            Binding {
                id,
                kind: BindingKind::Variable,
                span: dummy_span(),
                type_id: None,
            },
        );
        assert!(tree.resolve(id).is_some());
    }

    #[test]
    fn test_pop_root_stays_at_root() {
        let mut tree = ScopeTree::new();
        let root = tree.current_scope();
        tree.pop_scope();
        assert_eq!(tree.current_scope(), root);
    }

    #[test]
    fn test_semantic_database_new() {
        let db = SemanticDatabase::new();
        assert!(!db.has_errors());
        assert_eq!(db.error_count(), 0);
    }

    #[test]
    fn test_semantic_database_intern_and_resolve() {
        let mut db = SemanticDatabase::new();
        let id = db.intern("foo");
        assert_eq!(db.resolve_name("foo"), Some(id));
        assert_eq!(db.resolve_name("bar"), None);
    }

    #[test]
    fn test_semantic_database_push_error() {
        let mut db = SemanticDatabase::new();
        db.push_error(SemanticError::InvalidAssignment { span: dummy_span() });
        assert!(db.has_errors());
        assert_eq!(db.error_count(), 1);
    }

    #[test]
    fn test_default_trait() {
        let tree = ScopeTree::default();
        assert_eq!(tree.current_scope(), 0);
        let db = SemanticDatabase::default();
        assert!(!db.has_errors());
    }

    #[test]
    fn test_error_display() {
        let err = SemanticError::UndefinedVariable {
            name: "x".to_string(),
            span: dummy_span(),
        };
        assert_eq!(format!("{}", err), "undefined variable: x");

        let err = SemanticError::UndefinedFunction {
            name: "f".to_string(),
            span: dummy_span(),
        };
        assert_eq!(format!("{}", err), "undefined function: f");

        let err = SemanticError::UndefinedType {
            name: "T".to_string(),
            span: dummy_span(),
        };
        assert_eq!(format!("{}", err), "undefined type: T");

        let err = SemanticError::DuplicateDefinition {
            name: "x".to_string(),
            span: dummy_span(),
            previous: dummy_span(),
        };
        assert_eq!(format!("{}", err), "duplicate definition: x");

        let err = SemanticError::InvalidAssignment { span: dummy_span() };
        assert_eq!(format!("{}", err), "invalid assignment");

        let err = SemanticError::TypeMismatch {
            expected: "i32".to_string(),
            found: "f64".to_string(),
            span: dummy_span(),
        };
        assert_eq!(format!("{}", err), "type mismatch: expected i32, found f64");

        let err = SemanticError::CannotInferType { span: dummy_span() };
        assert_eq!(format!("{}", err), "cannot infer type");

        let err = SemanticError::WrongArgumentCount {
            expected: 2,
            found: 3,
            span: dummy_span(),
        };
        assert_eq!(
            format!("{}", err),
            "wrong argument count: expected 2, found 3"
        );

        let err = SemanticError::ImmutableAssignment {
            name: "x".to_string(),
            span: dummy_span(),
        };
        assert_eq!(format!("{}", err), "cannot assign to immutable binding: x");
    }

    #[test]
    fn test_error_equality() {
        let e1 = SemanticError::InvalidAssignment { span: dummy_span() };
        let e2 = SemanticError::InvalidAssignment { span: dummy_span() };
        assert_eq!(e1, e2);
    }

    #[test]
    fn test_binding_kind_equality() {
        assert_eq!(BindingKind::Variable, BindingKind::Variable);
        assert_ne!(BindingKind::Variable, BindingKind::Function);
    }

    #[test]
    fn test_complex_scope_nesting() {
        let mut tree = ScopeTree::new();
        let a = SymbolId::new(1);
        let b = SymbolId::new(2);
        let c = SymbolId::new(3);

        tree.define_variable(a, dummy_span(), None);
        tree.push_scope();
        tree.define_variable(b, dummy_span(), None);
        tree.push_scope();
        tree.define_variable(c, dummy_span(), None);

        assert!(tree.resolve(a).is_some());
        assert!(tree.resolve(b).is_some());
        assert!(tree.resolve(c).is_some());

        tree.pop_scope();
        assert!(tree.resolve(c).is_none());
        assert!(tree.resolve(b).is_some());

        tree.pop_scope();
        assert!(tree.resolve(b).is_none());
        assert!(tree.resolve(a).is_some());
    }

    // -----------------------------------------------------------------------
    // Name resolution (Step 1.9)
    // -----------------------------------------------------------------------

    use crate::Resolver;

    /// Lex + parse source with the English Rust profile, then resolve.
    fn resolve_src(src: &str) -> Vec<SemanticError> {
        let profile = co_udl::LanguageProfile::english_rust();
        let mut symbols = co_symbol::SymbolTable::new();
        let (tokens, lex_errors) =
            co_lexer::tokenize(src, co_source::FileId::new(0), &profile, &mut symbols);
        assert!(lex_errors.is_empty(), "lex errors: {lex_errors:?}");
        let program = co_parser::Parser::new()
            .parse_program(&tokens, &profile, &mut symbols)
            .expect("parse");
        let mut resolver = Resolver::new();
        resolver.resolve(&program, &symbols)
    }

    #[test]
    fn resolver_hello_world_is_clean() {
        let errors = resolve_src("fn main() { let x = 5; print(x); }");
        assert!(errors.is_empty(), "errors = {errors:?}");
    }

    #[test]
    fn resolver_function_signature_registered() {
        let mut symbols = co_symbol::SymbolTable::new();
        let profile = co_udl::LanguageProfile::english_rust();
        let (tokens, _) = co_lexer::tokenize(
            "fn add(a: Int, b: Int) -> Int { return a + b; }",
            co_source::FileId::new(0),
            &profile,
            &mut symbols,
        );
        let program = co_parser::Parser::new()
            .parse_program(&tokens, &profile, &mut symbols)
            .expect("parse");
        let mut r = Resolver::new();
        let errors = r.resolve(&program, &symbols);
        assert!(errors.is_empty(), "errors = {errors:?}");
        let add = symbols.get("add").expect("interned");
        let sig = r.signatures.get(&add).expect("signature registered");
        assert_eq!(sig.name, "add");
        assert_eq!(sig.arity, 2);
        assert!(sig.return_type.is_some());
    }

    #[test]
    fn resolver_undefined_variable() {
        let errors = resolve_src("fn main() { print(missing); }");
        assert!(
            errors.iter().any(|e| matches!(e, SemanticError::UndefinedVariable { ref name, .. } if name == "missing")),
            "errors = {errors:?}"
        );
    }

    #[test]
    fn resolver_undefined_function() {
        let errors = resolve_src("fn main() { ghost(1); }");
        assert!(
            errors.iter().any(|e| matches!(e, SemanticError::UndefinedFunction { ref name, .. } if name == "ghost")),
            "errors = {errors:?}"
        );
    }

    #[test]
    fn resolver_undefined_type() {
        let errors = resolve_src("fn main() { let x: Missing = 1; }");
        assert!(
            errors.iter().any(
                |e| matches!(e, SemanticError::UndefinedType { ref name, .. } if name == "Missing")
            ),
            "errors = {errors:?}"
        );
    }

    #[test]
    fn resolver_duplicate_function() {
        let errors = resolve_src("fn f() { } fn f() { }");
        assert!(
            errors.iter().any(
                |e| matches!(e, SemanticError::DuplicateDefinition { ref name, .. } if name == "f")
            ),
            "errors = {errors:?}"
        );
    }

    #[test]
    fn resolver_let_redeclare_in_same_scope_ok() {
        // 같은 스코프 `let` 재선언은 런타임 의미론이다(인터프리터 env
        // 재바인딩, VM 슬롯 재사용, LLVM alloca 재사용 — cli.rs
        // let_redeclare_closure_capture_parity 참조). duplicate 오류는
        // 실행 가능한 프로그램에 대한 오탐이었다.
        let errors = resolve_src("fn main() { let x = 1; let x = 2; }");
        assert!(errors.is_empty(), "errors = {errors:?}");
    }

    #[test]
    fn resolver_shadowing_in_nested_block_ok() {
        let errors = resolve_src("fn main() { let x = 1; { let x = 2; print(x); } print(x); }");
        assert!(errors.is_empty(), "errors = {errors:?}");
    }

    #[test]
    fn resolver_params_and_globals_resolve() {
        let errors = resolve_src(
            "const LIMIT: Int = 10;\nfn f(n: Int) -> Int { return n + LIMIT; }\nfn main() { print(f(1)); }",
        );
        assert!(errors.is_empty(), "errors = {errors:?}");
    }

    #[test]
    fn resolver_use_recorded_as_noop() {
        let mut symbols = co_symbol::SymbolTable::new();
        let profile = co_udl::LanguageProfile::english_rust();
        let (tokens, _) = co_lexer::tokenize(
            "use std::math;\nfn main() { }",
            co_source::FileId::new(0),
            &profile,
            &mut symbols,
        );
        let program = co_parser::Parser::new()
            .parse_program(&tokens, &profile, &mut symbols)
            .expect("parse");
        let mut r = Resolver::new();
        let errors = r.resolve(&program, &symbols);
        assert!(errors.is_empty(), "errors = {errors:?}");
        assert_eq!(r.imports, vec!["std::math".to_string()]);
    }

    #[test]
    fn resolver_block_scopes_close() {
        // `inner` declared inside a while body is not visible after it.
        let errors =
            resolve_src("fn main() { while true { let inner = 1; print(inner); } print(inner); }");
        assert!(
            errors.iter().any(|e| matches!(e, SemanticError::UndefinedVariable { ref name, .. } if name == "inner")),
            "errors = {errors:?}"
        );
    }

    #[test]
    fn resolver_for_variable_and_match_bind() {
        let errors = resolve_src(
            "fn main() { for i in range(0, 3) { print(i); } let m = match 1 { 1 => 2, other => other }; print(m); }",
        );
        assert!(errors.is_empty(), "errors = {errors:?}");
    }

    #[test]
    fn resolver_struct_and_undefined_struct_type() {
        let ok = resolve_src(
            "struct Point { x: Int, y: Int }\nfn main() { let p: Point = Point(1, 2); }",
        );
        assert!(ok.is_empty(), "errors = {ok:?}");

        let bad = resolve_src("fn main() { let p: Ghost = 1; }");
        assert!(
            bad.iter().any(
                |e| matches!(e, SemanticError::UndefinedType { ref name, .. } if name == "Ghost")
            ),
            "errors = {bad:?}"
        );
    }

    #[test]
    fn resolver_externals_can_be_cleared() {
        let mut symbols = co_symbol::SymbolTable::new();
        let profile = co_udl::LanguageProfile::english_rust();
        let (tokens, _) = co_lexer::tokenize(
            "fn main() { print(1); }",
            co_source::FileId::new(0),
            &profile,
            &mut symbols,
        );
        let program = co_parser::Parser::new()
            .parse_program(&tokens, &profile, &mut symbols)
            .expect("parse");
        let mut r = Resolver::new();
        r.externals.clear();
        let errors = r.resolve(&program, &symbols);
        assert!(
            errors.iter().any(|e| matches!(e, SemanticError::UndefinedFunction { ref name, .. } if name == "print")),
            "errors = {errors:?}"
        );
    }
}
