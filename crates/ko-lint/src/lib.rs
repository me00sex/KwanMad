//! KO Lang Linter (ko-lint)
//!
//! Lint checks: unused-variable, unused-import, unreachable-code, shadowing,
//! missing-return, pattern-inexhaustive, type-mismatch, borrow-after-move,
//! unsafe-ffi. Implemented per KO_Lang_?쒖옉怨꾪쉷.md 짠6.2.6.
//!
//! # Rule model
//!
//! - `unused-variable`, `unused-import`, `unreachable-code`, `shadowing`,
//!   `missing-return`, `pattern-inexhaustive` are checked directly over the
//!   AST with a scope walk ([`Linter::run`]).
//! - `type-mismatch`, `borrow-after-move` and `unsafe-ffi` are computed by
//!   the dedicated passes (ko-typecheck / ko-borrow / FFI scan) ??here they
//!   exist as pass-through rules via [`Linter::from_diagnostics`], which
//!   adapts pre-computed compiler findings into `LintDiagnostic`s with the
//!   exact rule ids. See the crate-level docs of the CLI wiring: `ko lint`
//!   merges `Linter::run` output with
//!   `Linter::from_diagnostics(PassThroughRule::TypeMismatch, typecheck_errors)`
//!   and the ko-borrow findings the same way.
//!
//! # pattern-inexhaustive approximation
//!
//! Without type information we cannot know the full set of enum variants, so
//! a `match` is flagged when it has **no wildcard (`_`) arm and no binding
//! (catch-all) arm** ??the syntactic heuristic sanctioned by the plan. Full
//! variant-set exhaustiveness needs type data and stays with ko-typecheck.
//!
//! # Spans
//!
//! Diagnostic spans come from the parser. The current parser derives spans
//! from token text lengths (see `ko_parser::TokenStream::new_with_spans`),
//! so spans are indicative rather than exact source byte offsets; the CLI
//! may re-map them by text scan until the lexer pipeline propagates real
//! offsets end-to-end.

use ko_ast::{Expr, Item, Pat, Stmt, StmtOrBlock};
use ko_span::Span;
use ko_symbol::{SymbolId, SymbolTable};

/// Severity of a lint diagnostic.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Severity {
    Warning,
    Error,
}

impl Severity {
    /// LSP severity number (1 = Error, 2 = Warning).
    pub fn lsp_number(self) -> u64 {
        match self {
            Severity::Error => 1,
            Severity::Warning => 2,
        }
    }
}

/// One lint finding: rule id, message, span, severity.
#[derive(Clone, Debug)]
pub struct LintDiagnostic {
    /// Rule id, exactly one of: `unused-variable`, `unused-import`,
    /// `unreachable-code`, `shadowing`, `missing-return`,
    /// `pattern-inexhaustive`, `type-mismatch`, `borrow-after-move`,
    /// `unsafe-ffi`.
    pub id: &'static str,
    pub message: String,
    pub span: Span,
    pub severity: Severity,
}

impl LintDiagnostic {
    fn new(id: &'static str, span: Span, message: impl Into<String>) -> Self {
        LintDiagnostic {
            id,
            message: message.into(),
            span,
            severity: Severity::Warning,
        }
    }
}

/// Rule ids as constants so callers never spell them wrong.
pub mod rule {
    pub const UNUSED_VARIABLE: &str = "unused-variable";
    pub const UNUSED_IMPORT: &str = "unused-import";
    pub const UNREACHABLE_CODE: &str = "unreachable-code";
    pub const SHADOWING: &str = "shadowing";
    pub const MISSING_RETURN: &str = "missing-return";
    pub const PATTERN_INEXHAUSTIVE: &str = "pattern-inexhaustive";
    pub const TYPE_MISMATCH: &str = "type-mismatch";
    pub const BORROW_AFTER_MOVE: &str = "borrow-after-move";
    pub const UNSAFE_FFI: &str = "unsafe-ffi";
}

/// All rule ids the linter can emit, in canonical order.
pub const ALL_RULES: [&str; 9] = [
    rule::UNUSED_VARIABLE,
    rule::UNUSED_IMPORT,
    rule::UNREACHABLE_CODE,
    rule::SHADOWING,
    rule::MISSING_RETURN,
    rule::PATTERN_INEXHAUSTIVE,
    rule::TYPE_MISMATCH,
    rule::BORROW_AFTER_MOVE,
    rule::UNSAFE_FFI,
];

/// One lexical scope of declared bindings during the walk.
#[derive(Default, Debug)]
struct Scope {
    /// (name, declared span, referenced?)
    bindings: Vec<(SymbolId, Span, bool)>,
    /// use-item declarations: (path text, span, referenced?)
    imports: Vec<(String, Span, bool)>,
}

impl Scope {
    fn mark_used(&mut self, name: SymbolId) {
        for (n, _, used) in self.bindings.iter_mut().rev() {
            if *n == name {
                *used = true;
                break;
            }
        }
    }
    fn has_binding(&self, name: SymbolId) -> bool {
        self.bindings.iter().any(|(n, _, _)| *n == name)
    }
    fn mark_import_used(&mut self, name_text: &str) {
        for (path, _, used) in self.imports.iter_mut() {
            if path == name_text || path.rsplit("::").next() == Some(name_text) {
                *used = true;
            }
        }
    }
}

/// The linter: run the AST scope walk or adapt external diagnostics.
#[derive(Debug, Default)]
pub struct Linter;

impl Linter {
    pub fn new() -> Self {
        Self
    }

    /// Run all AST-based rules over a program.
    ///
    /// `symbols` must be the same table the parser interned names into, so
    /// `SymbolId`s resolve to their source text.
    pub fn run(&mut self, program: &ko_ast::Program, symbols: &SymbolTable) -> Vec<LintDiagnostic> {
        let mut out = Vec::new();
        // Scope stack: [file] then one entry per function/nested block.
        let mut scopes = vec![Scope::default()];

        for item in &program.items {
            match item {
                Item::Function(f) => {
                    self.check_missing_return(f, symbols, &mut out);
                    let mut fn_scope = Scope::default();
                    // Params: pre-marked used (unused params are not part of
                    // the `unused-variable` rule, which covers `let`).
                    for p in &f.params {
                        fn_scope.bindings.push((p.name, p.span, true));
                    }
                    scopes.push(fn_scope);
                    self.walk_block(&f.body, &mut scopes, symbols, &mut out);
                    Self::pop_and_report(&mut scopes, symbols, &mut out);
                }
                Item::Use(u) => {
                    let path = Self::use_path_text(u, symbols);
                    scopes[0].imports.push((path, u.span, false));
                }
                Item::Const(c) => self.mark_expr(c.value.as_ref(), &mut scopes, symbols),
                Item::Static(s) => {
                    if let Some(v) = s.value.as_ref() {
                        self.mark_expr(v, &mut scopes, symbols);
                    }
                }
                _ => {}
            }
        }

        // Function bodies may reference imports/consts: mark them.
        for item in &program.items {
            if let Item::Function(f) = item {
                let mut fn_scope = Scope::default();
                for p in &f.params {
                    fn_scope.bindings.push((p.name, p.span, true));
                }
                scopes.push(fn_scope);
                self.mark_block(&f.body, &mut scopes, symbols);
                scopes.pop();
            }
        }

        Self::pop_and_report(&mut scopes, symbols, &mut out);
        out
    }

    /// Pass-through adapter: turn pre-computed compiler findings (from
    /// ko-typecheck / ko-borrow / FFI checks) into lint diagnostics with the
    /// exact rule ids `type-mismatch`, `borrow-after-move`, `unsafe-ffi`.
    pub fn from_diagnostics(
        source: PassThroughRule,
        diags: Vec<(String, Span)>,
    ) -> Vec<LintDiagnostic> {
        let id = match source {
            PassThroughRule::TypeMismatch => rule::TYPE_MISMATCH,
            PassThroughRule::BorrowAfterMove => rule::BORROW_AFTER_MOVE,
            PassThroughRule::UnsafeFfi => rule::UNSAFE_FFI,
        };
        diags
            .into_iter()
            .map(|(msg, span)| {
                let mut d = LintDiagnostic::new(id, span, msg);
                d.severity = Severity::Error;
                d
            })
            .collect()
    }

    // ---------- scope bookkeeping ----------

    fn pop_and_report(
        scopes: &mut Vec<Scope>,
        symbols: &SymbolTable,
        out: &mut Vec<LintDiagnostic>,
    ) {
        if let Some(scope) = scopes.pop() {
            for (name, span, used) in &scope.bindings {
                if !used && name.index() != SymbolId::INVALID.index() {
                    out.push(LintDiagnostic::new(
                        rule::UNUSED_VARIABLE,
                        *span,
                        format!("variable '{}' is never used", symbols.resolve(*name)),
                    ));
                }
            }
            for (path, span, used) in &scope.imports {
                if !used {
                    out.push(LintDiagnostic::new(
                        rule::UNUSED_IMPORT,
                        *span,
                        format!("import '{path}' is never used"),
                    ));
                }
            }
        }
    }

    /// Mark a name used: nearest binding in the scope stack, plus any import
    /// whose (last) segment matches.
    fn mark_name(scopes: &mut [Scope], symbols: &SymbolTable, name: SymbolId) {
        if name.index() == SymbolId::INVALID.index() {
            return;
        }
        for scope in scopes.iter_mut().rev() {
            if scope.has_binding(name) {
                scope.mark_used(name);
                break;
            }
        }
        let text = symbols.resolve(name).to_string();
        for scope in scopes.iter_mut() {
            scope.mark_import_used(&text);
        }
    }

    fn use_path_text(u: &ko_ast::Use, symbols: &SymbolTable) -> String {
        let mut text = String::new();
        for (i, seg) in u.path.segments.iter().enumerate() {
            if i > 0 {
                text.push_str("::");
            }
            text.push_str(symbols.resolve(seg.name));
        }
        if let Some(alias) = u.alias {
            text = symbols.resolve(alias).to_string();
        }
        text
    }

    // ---------- unreachable-code + scope walk ----------

    /// Walk a block's statements in `scopes.last()`: reports unreachable
    /// statements after return/break/continue and recurses into nested
    /// scopes (pushing/popping fresh scopes).
    fn walk_block(
        &mut self,
        block: &ko_ast::Block,
        scopes: &mut Vec<Scope>,
        symbols: &SymbolTable,
        out: &mut Vec<LintDiagnostic>,
    ) {
        let mut terminated = false;
        for stmt in &block.stmts {
            if terminated {
                out.push(LintDiagnostic::new(
                    rule::UNREACHABLE_CODE,
                    stmt.span(),
                    "unreachable statement: code after return/break/continue is never executed",
                ));
            }
            self.walk_stmt(stmt, scopes, symbols, out);
            if !terminated && stmt_terminates(stmt) {
                terminated = true;
            }
        }
    }

    fn walk_stmt(
        &mut self,
        stmt: &Stmt,
        scopes: &mut Vec<Scope>,
        symbols: &SymbolTable,
        out: &mut Vec<LintDiagnostic>,
    ) {
        match stmt {
            Stmt::Let(ls) => {
                self.mark_expr(ls.value.as_ref(), scopes, symbols);
                // Shadowing: the name is already bound anywhere on the stack.
                if scopes.iter().any(|s| s.has_binding(ls.name)) {
                    out.push(LintDiagnostic::new(
                        rule::SHADOWING,
                        ls.span,
                        format!(
                            "'{}' shadows a binding in the same or enclosing scope",
                            symbols.resolve(ls.name)
                        ),
                    ));
                }
                if let Some(scope) = scopes.last_mut() {
                    scope.bindings.push((ls.name, ls.span, false));
                }
            }
            Stmt::Expr(e) => self.mark_expr(e.as_ref(), scopes, symbols),
            Stmt::Return(e) => {
                if let Some(e) = e {
                    self.mark_expr(e.as_ref(), scopes, symbols);
                }
            }
            Stmt::Break | Stmt::Continue => {}
            Stmt::While(w) => {
                self.mark_expr(w.condition.as_ref(), scopes, symbols);
                scopes.push(Scope::default());
                self.walk_block(&w.body, scopes, symbols, out);
                Self::pop_and_report(scopes, symbols, out);
            }
            Stmt::For(f) => {
                self.mark_expr(f.iterable.as_ref(), scopes, symbols);
                scopes.push(Scope {
                    bindings: vec![(f.variable, f.body.span, false)],
                    imports: vec![],
                });
                self.walk_block(&f.body, scopes, symbols, out);
                Self::pop_and_report(scopes, symbols, out);
            }
            Stmt::Loop(l) => {
                scopes.push(Scope::default());
                self.walk_block(&l.body, scopes, symbols, out);
                Self::pop_and_report(scopes, symbols, out);
            }
            Stmt::If(i) => {
                self.mark_expr(i.condition.as_ref(), scopes, symbols);
                scopes.push(Scope::default());
                self.walk_block(&i.then_branch, scopes, symbols, out);
                Self::pop_and_report(scopes, symbols, out);
                match i.else_branch.as_ref() {
                    Some(StmtOrBlock::Block(b)) => {
                        scopes.push(Scope::default());
                        self.walk_block(b, scopes, symbols, out);
                        Self::pop_and_report(scopes, symbols, out);
                    }
                    Some(StmtOrBlock::Stmt(s)) => self.walk_stmt(s, scopes, symbols, out),
                    None => {}
                }
            }
            Stmt::Match(m) => {
                self.mark_expr(m.expr.as_ref(), scopes, symbols);
                self.check_match_exhaustiveness(m, out);
                for arm in &m.arms {
                    scopes.push(Scope::default());
                    if let Pat::Ident { name, .. } = &arm.pattern {
                        if let Some(scope) = scopes.last_mut() {
                            scope.bindings.push((*name, arm.span, false));
                        }
                    }
                    if let Some(g) = arm.guard.as_ref() {
                        self.mark_expr(g.as_ref(), scopes, symbols);
                    }
                    self.mark_expr(arm.body.as_ref(), scopes, symbols);
                    Self::pop_and_report(scopes, symbols, out);
                }
            }
        }
    }

    // ---------- pattern-inexhaustive (syntactic approximation) ----------

    fn check_match_exhaustiveness(&mut self, m: &ko_ast::MatchStmt, out: &mut Vec<LintDiagnostic>) {
        if m.arms.is_empty() {
            out.push(LintDiagnostic::new(
                rule::PATTERN_INEXHAUSTIVE,
                m.span,
                "match has no arms",
            ));
            return;
        }
        let has_catch_all = m
            .arms
            .iter()
            .any(|arm| matches!(arm.pattern, Pat::Wild | Pat::Rest | Pat::Ident { .. }));
        if !has_catch_all {
            out.push(LintDiagnostic::new(
                rule::PATTERN_INEXHAUSTIVE,
                m.span,
                "match has no wildcard arm; consider adding `_` to cover remaining cases",
            ));
        }
    }

    // ---------- missing-return ----------

    /// A function with a declared non-unit return type must end in `return`
    /// on all (syntactically visible) paths. Simple last-statement check per
    /// the plan: the final statement must be a `return` (or an `if/else`
    /// where every branch ends in `return`).
    fn check_missing_return(
        &mut self,
        f: &ko_ast::Function,
        symbols: &SymbolTable,
        out: &mut Vec<LintDiagnostic>,
    ) {
        let Some(ret) = f.return_type.as_ref() else {
            return;
        };
        if is_unit_type(ret) {
            return;
        }
        let missing = match f.body.stmts.last() {
            None => true,
            Some(last) => !ends_with_return(last),
        };
        if missing {
            out.push(LintDiagnostic::new(
                rule::MISSING_RETURN,
                f.span,
                format!(
                    "function '{}' declares a non-unit return type but its body does not end in `return`",
                    symbols.resolve(f.name)
                ),
            ));
        }
    }

    // ---------- reference marking (no new bindings) ----------

    /// Mark every reference inside an expression as used, walking the scope
    /// stack. Used for const/static initializers and to connect function
    /// bodies with file-level imports. Nested blocks only mark; they do not
    /// declare (their own lets are reported by the scope walk).
    fn mark_block(&self, block: &ko_ast::Block, scopes: &mut Vec<Scope>, symbols: &SymbolTable) {
        for stmt in &block.stmts {
            match stmt {
                Stmt::Let(ls) => {
                    self.mark_expr(ls.value.as_ref(), scopes, symbols);
                }
                Stmt::Expr(e) => self.mark_expr(e.as_ref(), scopes, symbols),
                Stmt::Return(e) => {
                    if let Some(e) = e {
                        self.mark_expr(e.as_ref(), scopes, symbols);
                    }
                }
                Stmt::Break | Stmt::Continue => {}
                Stmt::While(w) => {
                    self.mark_expr(w.condition.as_ref(), scopes, symbols);
                    self.mark_block(&w.body, scopes, symbols);
                }
                Stmt::For(f) => {
                    self.mark_expr(f.iterable.as_ref(), scopes, symbols);
                    self.mark_block(&f.body, scopes, symbols);
                }
                Stmt::Loop(l) => self.mark_block(&l.body, scopes, symbols),
                Stmt::If(i) => {
                    self.mark_expr(i.condition.as_ref(), scopes, symbols);
                    self.mark_block(&i.then_branch, scopes, symbols);
                    match i.else_branch.as_ref() {
                        Some(StmtOrBlock::Block(b)) => self.mark_block(b, scopes, symbols),
                        Some(StmtOrBlock::Stmt(s)) => self.mark_stmt_ref(s, scopes, symbols),
                        None => {}
                    }
                }
                Stmt::Match(m) => {
                    self.mark_expr(m.expr.as_ref(), scopes, symbols);
                    for arm in &m.arms {
                        if let Pat::Ident { name, .. } = &arm.pattern {
                            Self::mark_name(scopes, symbols, *name);
                        }
                        if let Some(g) = arm.guard.as_ref() {
                            self.mark_expr(g.as_ref(), scopes, symbols);
                        }
                        self.mark_expr(arm.body.as_ref(), scopes, symbols);
                    }
                }
            }
        }
    }

    fn mark_stmt_ref(&self, stmt: &Stmt, scopes: &mut Vec<Scope>, symbols: &SymbolTable) {
        match stmt {
            Stmt::Let(ls) => {
                self.mark_expr(ls.value.as_ref(), scopes, symbols);
            }
            Stmt::Expr(e) => self.mark_expr(e.as_ref(), scopes, symbols),
            Stmt::If(i) => {
                self.mark_expr(i.condition.as_ref(), scopes, symbols);
                self.mark_block(&i.then_branch, scopes, symbols);
                match i.else_branch.as_ref() {
                    Some(StmtOrBlock::Block(b)) => self.mark_block(b, scopes, symbols),
                    Some(StmtOrBlock::Stmt(s)) => self.mark_stmt_ref(s, scopes, symbols),
                    None => {}
                }
            }
            other => match other {
                Stmt::Return(e) => {
                    if let Some(e) = e {
                        self.mark_expr(e.as_ref(), scopes, symbols);
                    }
                }
                _ => {}
            },
        }
    }

    /// Mark references inside an expression (no binding declarations).
    fn mark_expr(&self, expr: &Expr, scopes: &mut Vec<Scope>, symbols: &SymbolTable) {
        match expr {
            Expr::Literal(_) | Expr::Error => {}
            Expr::Path(p) => {
                for seg in &p.segments {
                    Self::mark_name(scopes, symbols, seg.name);
                }
            }
            Expr::Binary { left, right, .. } => {
                self.mark_expr(left.as_ref(), scopes, symbols);
                self.mark_expr(right.as_ref(), scopes, symbols);
            }
            Expr::Unary { operand, .. } => self.mark_expr(operand.as_ref(), scopes, symbols),
            Expr::Call { func, args } => {
                self.mark_expr(func.as_ref(), scopes, symbols);
                for a in args {
                    self.mark_expr(a.as_ref(), scopes, symbols);
                }
            }
            Expr::MethodCall { object, args, .. } => {
                self.mark_expr(object.as_ref(), scopes, symbols);
                for a in args {
                    self.mark_expr(a.as_ref(), scopes, symbols);
                }
            }
            Expr::Index { object, index } => {
                self.mark_expr(object.as_ref(), scopes, symbols);
                self.mark_expr(index.as_ref(), scopes, symbols);
            }
            Expr::Field { object, .. } => self.mark_expr(object.as_ref(), scopes, symbols),
            Expr::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.mark_expr(s.as_ref(), scopes, symbols);
                }
                if let Some(e) = end {
                    self.mark_expr(e.as_ref(), scopes, symbols);
                }
            }
            Expr::Assign { target, value } => {
                self.mark_expr(target.as_ref(), scopes, symbols);
                self.mark_expr(value.as_ref(), scopes, symbols);
            }
            Expr::Continue => {}
            Expr::AssignOp { target, value, .. } => {
                self.mark_expr(target.as_ref(), scopes, symbols);
                self.mark_expr(value.as_ref(), scopes, symbols);
            }
            Expr::Block(b) => self.mark_block(b, scopes, symbols),
            Expr::If(i) => {
                self.mark_expr(i.condition.as_ref(), scopes, symbols);
                self.mark_block(&i.then_branch, scopes, symbols);
                if let Some(e) = i.else_branch.as_ref() {
                    self.mark_expr(e.as_ref(), scopes, symbols);
                }
            }
            Expr::Match(m) => {
                self.mark_expr(m.expr.as_ref(), scopes, symbols);
                for arm in &m.arms {
                    if let Pat::Ident { name, .. } = &arm.pattern {
                        Self::mark_name(scopes, symbols, *name);
                    }
                    if let Some(g) = arm.guard.as_ref() {
                        self.mark_expr(g.as_ref(), scopes, symbols);
                    }
                    self.mark_expr(arm.body.as_ref(), scopes, symbols);
                }
            }
            Expr::Loop(l) => self.mark_block(&l.body, scopes, symbols),
            Expr::While(w) => {
                self.mark_expr(w.condition.as_ref(), scopes, symbols);
                self.mark_block(&w.body, scopes, symbols);
            }
            Expr::For(f) => {
                self.mark_expr(f.iterable.as_ref(), scopes, symbols);
                self.mark_block(&f.body, scopes, symbols);
            }
            Expr::Break(e) | Expr::Return(e) => {
                if let Some(e) = e {
                    self.mark_expr(e.as_ref(), scopes, symbols);
                }
            }
            Expr::CallBlock { call, body } => {
                self.mark_expr(call.as_ref(), scopes, symbols);
                self.mark_block(body, scopes, symbols);
            }
            Expr::Pipe { left, right } => {
                self.mark_expr(left.as_ref(), scopes, symbols);
                self.mark_expr(right.as_ref(), scopes, symbols);
            }
            Expr::Array(els) | Expr::Tuple(els) => {
                for e in els {
                    self.mark_expr(e.as_ref(), scopes, symbols);
                }
            }
            Expr::Map(pairs) => {
                for (k, v) in pairs {
                    self.mark_expr(k.as_ref(), scopes, symbols);
                    self.mark_expr(v.as_ref(), scopes, symbols);
                }
            }
            Expr::StructLiteral { fields, .. } => {
                for (_, v) in fields {
                    self.mark_expr(v.as_ref(), scopes, symbols);
                }
            }
            Expr::Lambda(l) => self.mark_block(&l.body, scopes, symbols),
            Expr::Await { expr, .. } => self.mark_expr(expr.as_ref(), scopes, symbols),
            Expr::Paren(e) => self.mark_expr(e.as_ref(), scopes, symbols),
            // try/throw — 본문·핸들러·파이널리의 참조를 마킹한다.
            Expr::Try {
                body,
                handler,
                finally,
                ..
            } => {
                self.mark_block(body, scopes, symbols);
                if let Some(h) = handler {
                    self.mark_block(h, scopes, symbols);
                }
                if let Some(f) = finally {
                    self.mark_block(f, scopes, symbols);
                }
            }
            Expr::Throw { value, .. } => self.mark_expr(value.as_ref(), scopes, symbols),
        }
    }
}

/// Which pass-through rule `from_diagnostics` should tag.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PassThroughRule {
    TypeMismatch,
    BorrowAfterMove,
    UnsafeFfi,
}

/// Does this type AST denote `unit` (no value returned)?
fn is_unit_type(ty: &ko_ast::Type) -> bool {
    matches!(ty, ko_ast::Type::Unit)
}

/// Last-statement check for missing-return.
fn ends_with_return(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Return(_) => true,
        Stmt::If(i) => {
            // if/else where both branches end in return.
            let then_ok = i
                .then_branch
                .stmts
                .last()
                .map(ends_with_return)
                .unwrap_or(false);
            let else_ok = match i.else_branch.as_ref() {
                Some(StmtOrBlock::Block(b)) => {
                    b.stmts.last().map(ends_with_return).unwrap_or(false)
                }
                Some(StmtOrBlock::Stmt(s)) => ends_with_return(s),
                None => false,
            };
            then_ok && else_ok
        }
        _ => false,
    }
}

/// Does this statement terminate control flow (making followers unreachable)?
fn stmt_terminates(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Return(_) | Stmt::Break | Stmt::Continue => true,
        // `break <expr>`/`return <expr>` 식 문장 형태도 제어 흐름을 끝낸다.
        Stmt::Expr(e) => matches!(e.as_ref(), Expr::Break(_) | Expr::Return(_)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ko_lexer::tokenize;
    use ko_parser::Parser;
    use ko_source::FileId;
    use ko_udl::LanguageProfile;

    fn lint(source: &str) -> Vec<LintDiagnostic> {
        let profile = LanguageProfile::english_rust();
        let file_id = FileId::new(0);
        let mut symbols = SymbolTable::new();
        let (tokens, errors) = tokenize(source, file_id, &profile, &mut symbols);
        assert!(errors.is_empty(), "lexer errors: {errors:?}");
        let program = Parser::new()
            .parse_program(&tokens, &profile, &mut symbols)
            .expect("parse failed");
        Linter::new().run(&program, &symbols)
    }

    #[test]
    fn unused_variable_three_warnings() {
        // Plan 6.3: `ko lint` must detect 3+ unused-variable warnings.
        let src = r#"
            fn demo() {
                let a = 10;
                let b = 20;
                let c = 30;
                print(42);
            }
        "#;
        let diags = lint(src);
        let unused: Vec<_> = diags
            .iter()
            .filter(|d| d.id == rule::UNUSED_VARIABLE)
            .collect();
        assert_eq!(
            unused.len(),
            3,
            "expected 3 unused-variable warnings, got {diags:?}"
        );
        for d in &unused {
            assert!(d.message.contains("is never used"), "{}", d.message);
            assert_eq!(d.severity, Severity::Warning);
        }
    }

    #[test]
    fn used_variable_not_flagged() {
        let src = r#"
            fn main() {
                let x = 10;
                print(x);
            }
        "#;
        let diags = lint(src);
        assert!(
            !diags.iter().any(|d| d.id == rule::UNUSED_VARIABLE),
            "unexpected diags: {diags:?}"
        );
    }

    #[test]
    fn unused_variable_inside_block() {
        let src = r#"
            fn main() {
                if true {
                    let ghost = 5;
                }
                print(1);
            }
        "#;
        let diags = lint(src);
        assert!(
            diags
                .iter()
                .any(|d| d.id == rule::UNUSED_VARIABLE && d.message.contains("ghost")),
            "diags: {diags:?}"
        );
    }

    #[test]
    fn unused_import_flagged() {
        let src = r#"
            use math;
            use io;

            fn main() {
                print(1);
            }
        "#;
        let diags = lint(src);
        let unused: Vec<_> = diags
            .iter()
            .filter(|d| d.id == rule::UNUSED_IMPORT)
            .collect();
        assert_eq!(unused.len(), 2, "diags: {diags:?}");
        assert!(
            diags.iter().any(|d| d.message.contains("math")),
            "diags: {diags:?}"
        );
    }

    #[test]
    fn used_import_not_flagged() {
        let src = r#"
            use math;

            fn main() {
                print(math(1));
            }
        "#;
        let diags = lint(src);
        assert!(
            !diags.iter().any(|d| d.id == rule::UNUSED_IMPORT),
            "diags: {diags:?}"
        );
    }

    #[test]
    fn unreachable_code_after_return() {
        let src = r#"
            fn f() -> Int {
                return 1;
                print(2);
            }
        "#;
        let diags = lint(src);
        assert!(
            diags.iter().any(|d| d.id == rule::UNREACHABLE_CODE),
            "diags: {diags:?}"
        );
    }

    #[test]
    fn unreachable_code_after_break_in_loop() {
        let src = r#"
            fn f() {
                while true {
                    break;
                    print(1);
                }
            }
        "#;
        let diags = lint(src);
        assert!(
            diags.iter().any(|d| d.id == rule::UNREACHABLE_CODE),
            "diags: {diags:?}"
        );
    }

    #[test]
    fn unreachable_code_after_continue() {
        let src = r#"
            fn f() {
                for i in range(0, 3) {
                    continue
                    print(i);
                }
            }
        "#;
        let diags = lint(src);
        assert!(
            diags.iter().any(|d| d.id == rule::UNREACHABLE_CODE),
            "diags: {diags:?}"
        );
    }

    #[test]
    fn shadowing_inner_let() {
        let src = r#"
            fn f() {
                let x = 1;
                if true {
                    let x = 2;
                    print(x);
                }
                print(x);
            }
        "#;
        let diags = lint(src);
        assert!(
            diags.iter().any(|d| d.id == rule::SHADOWING),
            "diags: {diags:?}"
        );
    }

    #[test]
    fn shadowing_same_scope() {
        let src = r#"
            fn f() {
                let y = 1;
                let y = 2;
                print(y);
            }
        "#;
        let diags = lint(src);
        assert!(
            diags.iter().any(|d| d.id == rule::SHADOWING),
            "diags: {diags:?}"
        );
    }

    #[test]
    fn missing_return_detected() {
        let src = r#"
            fn add(a: Int, b: Int) -> Int {
                let c = a + b;
                print(c);
            }
        "#;
        let diags = lint(src);
        assert!(
            diags.iter().any(|d| d.id == rule::MISSING_RETURN),
            "diags: {diags:?}"
        );
    }

    #[test]
    fn missing_return_empty_body() {
        let src = r#"
            fn nothing() -> Int {
            }
        "#;
        let diags = lint(src);
        assert!(
            diags.iter().any(|d| d.id == rule::MISSING_RETURN),
            "diags: {diags:?}"
        );
    }

    #[test]
    fn present_return_not_flagged() {
        let src = r#"
            fn add(a: Int, b: Int) -> Int {
                return a + b;
            }

            fn unit_fn() {
                print("ok");
            }
        "#;
        let diags = lint(src);
        assert!(
            !diags.iter().any(|d| d.id == rule::MISSING_RETURN),
            "diags: {diags:?}"
        );
    }

    #[test]
    fn pattern_inexhaustive_no_wildcard() {
        let src = r#"
            fn f(x: Int) {
                match x {
                    1 => print(1)
                    2 => print(2)
                }
            }
        "#;
        let diags = lint(src);
        assert!(
            diags.iter().any(|d| d.id == rule::PATTERN_INEXHAUSTIVE),
            "diags: {diags:?}"
        );
    }

    #[test]
    fn pattern_with_wildcard_ok() {
        let src = r#"
            fn f(x: Int) {
                match x {
                    1 => print(1)
                    _ => print(0)
                }
            }
        "#;
        let diags = lint(src);
        assert!(
            !diags.iter().any(|d| d.id == rule::PATTERN_INEXHAUSTIVE),
            "diags: {diags:?}"
        );
    }

    #[test]
    fn from_diagnostics_adapter() {
        let diags = Linter::from_diagnostics(
            PassThroughRule::TypeMismatch,
            vec![("expected Int, got String".to_string(), Span::new(10, 20))],
        );
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].id, rule::TYPE_MISMATCH);
        assert_eq!(diags[0].severity, Severity::Error);
        assert_eq!(diags[0].span, Span::new(10, 20));

        let diags = Linter::from_diagnostics(
            PassThroughRule::BorrowAfterMove,
            vec![("use of moved value `s`".to_string(), Span::zero())],
        );
        assert_eq!(diags[0].id, rule::BORROW_AFTER_MOVE);

        let diags = Linter::from_diagnostics(
            PassThroughRule::UnsafeFfi,
            vec![("unsafe FFI call without unsafing".to_string(), Span::zero())],
        );
        assert_eq!(diags[0].id, rule::UNSAFE_FFI);
    }

    #[test]
    fn all_rule_ids_are_canonical() {
        for id in ALL_RULES {
            assert!(id.chars().all(|c| c.is_ascii_lowercase() || c == '-'));
        }
    }

    #[test]
    fn fib_example_is_clean() {
        // examples/fib.ko style: everything used, everything returns.
        let src = r#"
            fn fib(n: Int) -> Int {
                if n <= 1 {
                    return n;
                }
                return fib(n - 1) + fib(n - 2);
            }

            fn main() -> Int {
                print(fib(10));
                return 0;
            }
        "#;
        let diags = lint(src);
        assert!(diags.is_empty(), "unexpected diags: {diags:?}");
    }
}
