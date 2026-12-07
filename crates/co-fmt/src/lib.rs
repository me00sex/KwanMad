//! Co lang Formatter (co-fmt)
//!
//! AST-based pretty printer with UDL block-style awareness (Brace / Indent /
//! End-keyword), line width and tab/space configuration, and import sorting.
//! Implemented per CO_Lang_제작계획.md §6.2.5.
//!
//! # Overview
//!
//! ```no_run
//! use co_fmt::Formatter;
//! use co_lexer::tokenize;
//! use co_parser::Parser;
//! use co_source::FileId;
//! use co_symbol::SymbolTable;
//! use co_udl::LanguageProfile;
//!
//! let profile = LanguageProfile::english_rust();
//! let mut symbols = SymbolTable::new();
//! let (tokens, _) = tokenize("fn main(){print(1);}", FileId::new(0), &profile, &mut symbols);
//! let program = Parser::new().parse_program(&tokens, &profile, &mut symbols).unwrap();
//! let fmt = Formatter::from_profile(&profile, &symbols);
//! let out = fmt.format(&program);
//! assert!(out.contains("fn main() {"));
//! ```
//!
//! # UDL awareness
//!
//! [`FmtConfig::profile`] (a [`co_udl::SyntaxProfile`]) drives:
//! - block style: `Brace { }`, indentation-based (`:` headers, no braces),
//!   or `EndKeyword { open, close }` (close keyword on its own line),
//! - statement terminator: `;` for `Required`/`Optional`, nothing for
//!   `Newline`,
//! - variable keyword (let / var / val / walrus / plain / custom),
//! - function keyword and return-type position (after `->` / before / `as`).
//!
//! Keyword *text* is resolved through an optional canonical-keyword to
//! source-keyword map ([`FmtConfig::keyword_map`]); when absent, canonical
//! English keyword text is emitted (`fn`, `let`, `return`, ...).
//! [`Formatter::from_profile`] builds that map from any
//! [`co_udl::LanguageProfile`] automatically.
//!
//! # Deviations
//!
//! - The AST keeps no comments or original spans, so formatting is a
//!   canonical re-print (comments are dropped by design per the plan).
//! - `mut` on `let` is not preserved (the parser does not store it).
//! - Compound type texts (`List<T>`, `Map<K, V>`, fn types, ...) are emitted
//!   best-effort; round-trip parsing is only guaranteed for the simple
//!   types every parser recognizes (`Int`, `Float`, `Bool`, `String`,
//!   `Char`, `Unit`, named types).
//! - Long function headers exceeding [`FmtConfig::line_width`] are broken
//!   one-parameter-per-line; long expressions are not yet wrapped.

use co_ast::{Expr, Item, LitKind, Pat, Stmt, StmtOrBlock, Type as AstType};
use co_symbol::{SymbolId, SymbolTable};
use co_udl::{
    profile_file, BlockStyle, FunctionStyle, LanguageProfile, NaturalLanguageProfile,
    ReturnTypePosition, SyntaxProfile, TerminatorStyle, VariableStyle,
};
use std::collections::HashMap;

/// Indentation style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndentStyle {
    Tabs,
    Spaces(usize),
}

impl Default for IndentStyle {
    fn default() -> Self {
        IndentStyle::Spaces(4)
    }
}

impl IndentStyle {
    fn text(self, level: usize) -> String {
        match self {
            IndentStyle::Tabs => "\t".repeat(level),
            IndentStyle::Spaces(n) => " ".repeat(n.saturating_mul(level)),
        }
    }
}

/// Formatter configuration: layout + UDL syntax profile + keyword text.
#[derive(Clone, Debug)]
pub struct FmtConfig {
    /// Maximum line width before parameter lists are broken (default 100).
    pub line_width: usize,
    /// Indentation (default 4 spaces).
    pub indent: IndentStyle,
    /// UDL syntax profile: block style, terminator, keyword styles.
    pub profile: SyntaxProfile,
    /// Collect `use` items and emit them sorted at the top (default true).
    pub sort_imports: bool,
    /// Optional canonical-keyword -> source-keyword text map
    /// (e.g. "function" -> the profile's function keyword).
    /// `None` emits canonical English keywords.
    pub keyword_map: Option<HashMap<String, String>>,
}

impl Default for FmtConfig {
    fn default() -> Self {
        FmtConfig {
            line_width: 100,
            indent: IndentStyle::default(),
            profile: SyntaxProfile::default(),
            sort_imports: true,
            keyword_map: None,
        }
    }
}

/// AST pretty printer over a symbol table.
pub struct Formatter<'a> {
    cfg: FmtConfig,
    symbols: &'a SymbolTable,
    keywords: HashMap<String, String>,
}

impl<'a> Formatter<'a> {
    /// Formatter with explicit config; keywords default to canonical English.
    pub fn new(cfg: FmtConfig, symbols: &'a SymbolTable) -> Self {
        let mut keywords = Self::english_keywords();
        if let Some(map) = &cfg.keyword_map {
            for (k, v) in map {
                keywords.insert(k.clone(), v.clone());
            }
        }
        Formatter {
            cfg,
            symbols,
            keywords,
        }
    }

    /// Convenience constructor: config derived from a `LanguageProfile`
    /// (its `SyntaxProfile` plus the inverted natural keyword map so output
    /// re-parses under the same profile).
    pub fn from_profile(profile: &LanguageProfile, symbols: &'a SymbolTable) -> Self {
        // 역인덱스 구축은 결정적이어야 한다 — profile.natural.keywords는
        // HashMap이라 순회 순서가 실행마다 달라지고, 하나의 canonical에
        // 여러 텍스트(use/import)가 매핑된 경우 과거 or_insert 방식은
        // 포맷 출력이 실행마다 바뀌는 비결정 버그였다. 규칙: canonical
        // 이름과 동일한 텍스트 최우선 → 사전순.
        let mut candidates: std::collections::BTreeMap<String, Vec<String>> =
            std::collections::BTreeMap::new();
        for (text, id) in &profile.natural.keywords {
            candidates
                .entry(profile_file::keyword_to_canonical(*id).to_string())
                .or_default()
                .push(text.clone());
        }
        let mut keyword_map = HashMap::new();
        for (canonical, mut texts) in candidates {
            texts.sort_by(|a, b| {
                let ac = (a != &canonical) as u8;
                let bc = (b != &canonical) as u8;
                ac.cmp(&bc).then(a.cmp(b))
            });
            keyword_map.insert(canonical, texts.remove(0));
        }
        let cfg = FmtConfig {
            profile: profile.syntax.clone(),
            keyword_map: Some(keyword_map),
            ..FmtConfig::default()
        };
        Formatter::new(cfg, symbols)
    }

    /// Canonical English keyword text map (canonical name -> English text).
    fn english_keywords() -> HashMap<String, String> {
        let mut m = HashMap::new();
        for (text, id) in NaturalLanguageProfile::english().keywords {
            let canonical = profile_file::keyword_to_canonical(id).to_string();
            m.entry(canonical).or_insert(text);
        }
        m
    }

    fn kw(&self, canonical: &str) -> String {
        self.keywords
            .get(canonical)
            .cloned()
            .unwrap_or_else(|| canonical.to_string())
    }

    /// Statement terminator text for the active profile.
    fn term(&self) -> &'static str {
        match self.cfg.profile.statement_terminator {
            TerminatorStyle::Required | TerminatorStyle::Optional => ";",
            TerminatorStyle::Newline => "",
        }
    }

    /// Open text appended to a block header (`{`, `:`, or EndKeyword open).
    fn block_open(&self) -> String {
        match &self.cfg.profile.block {
            BlockStyle::Brace => " {".to_string(),
            BlockStyle::Indent => ":".to_string(),
            BlockStyle::EndKeyword { open, .. } => {
                if open.is_empty() {
                    String::new()
                } else {
                    format!(" {}", open)
                }
            }
        }
    }

    fn block_close(&self) -> String {
        match &self.cfg.profile.block {
            BlockStyle::Brace => "}".to_string(),
            BlockStyle::Indent => String::new(),
            BlockStyle::EndKeyword { close, .. } => close.clone(),
        }
    }

    // ------------------------------------------------------------------
    // Program
    // ------------------------------------------------------------------

    /// Format a whole program.
    pub fn format(&self, program: &co_ast::Program) -> String {
        let mut w = Writer::new(&self.cfg);
        let mut uses: Vec<&co_ast::Use> = Vec::new();
        let mut rest: Vec<&Item> = Vec::new();
        for item in &program.items {
            match item {
                Item::Use(u) => uses.push(u),
                other => rest.push(other),
            }
        }
        if self.cfg.sort_imports {
            uses.sort_by_cached_key(|u| self.use_text(u));
        }
        for u in &uses {
            self.emit_use(u, &mut w);
        }
        if !uses.is_empty() && !rest.is_empty() {
            w.blank();
        }
        for (i, item) in rest.iter().enumerate() {
            if i > 0 {
                w.blank();
            }
            self.emit_item(item, &mut w);
        }
        w.finish()
    }

    fn use_text(&self, u: &co_ast::Use) -> String {
        let mut text = String::new();
        for (i, seg) in u.path.segments.iter().enumerate() {
            if i > 0 {
                text.push_str("::");
            }
            text.push_str(self.name(seg.name));
        }
        if let Some(alias) = u.alias {
            text.push_str(" as ");
            text.push_str(self.name(alias));
        }
        text
    }

    fn emit_use(&self, u: &co_ast::Use, w: &mut Writer) {
        let text = format!("{} {}{}", self.kw("use"), self.use_text(u), self.term());
        w.line(&text);
    }

    fn emit_item(&self, item: &Item, w: &mut Writer) {
        match item {
            Item::Function(f) => self.emit_function(f, w),
            Item::Struct(s) => {
                let head = format!(
                    "{} {}{}",
                    self.kw("struct"),
                    self.name(s.name),
                    self.generics_text(&s.generics)
                );
                w.open(&(head + &self.block_open()));
                for field in &s.fields {
                    let line =
                        format!("{}: {},", self.name(field.name), self.ty(field.ty.as_ref()));
                    w.line(&line);
                }
                w.close(&self.block_close());
            }
            Item::Enum(e) => {
                let head = format!(
                    "{} {}{}",
                    self.kw("enum"),
                    self.name(e.name),
                    self.generics_text(&e.generics)
                );
                w.open(&(head + &self.block_open()));
                for v in &e.variants {
                    let line = if v.fields.is_empty() {
                        format!("{},", self.name(v.name))
                    } else {
                        let fields: Vec<String> = v
                            .fields
                            .iter()
                            .map(|(n, t)| format!("{}: {}", self.name(*n), self.ty(t.as_ref())))
                            .collect();
                        format!("{}({}),", self.name(v.name), fields.join(", "))
                    };
                    w.line(&line);
                }
                w.close(&self.block_close());
            }
            Item::Trait(t) => {
                let head = format!(
                    "{} {}{}",
                    self.kw("trait"),
                    self.name(t.name),
                    self.generics_text(&t.generics)
                );
                w.open(&(head + &self.block_open()));
                for ti in &t.items {
                    match ti {
                        co_ast::TraitItem::Function { name, sig } => {
                            let line = format!(
                                "{} {}({}){}{}",
                                self.fn_keyword(&self.cfg.profile.function),
                                self.name(*name),
                                self.params_text(&sig.params),
                                self.return_type_text(sig.return_type.as_deref()),
                                self.term(),
                            );
                            w.line(&line);
                        }
                        co_ast::TraitItem::Constant { name, ty, value } => {
                            let line = format!(
                                "{} {}: {} = {}{}",
                                self.kw("const"),
                                self.name(*name),
                                self.ty(ty.as_ref()),
                                self.expr(value.as_ref()),
                                self.term(),
                            );
                            w.line(&line);
                        }
                    }
                }
                w.close(&self.block_close());
            }
            Item::Impl(im) => {
                let head = match im.trait_name {
                    Some(tr) => format!(
                        "{} {} for {}{}",
                        self.kw("impl"),
                        self.name(tr),
                        self.name(im.type_name),
                        self.generics_text(&im.generics)
                    ),
                    None => format!(
                        "{} {}{}",
                        self.kw("impl"),
                        self.name(im.type_name),
                        self.generics_text(&im.generics)
                    ),
                };
                w.open(&(head + &self.block_open()));
                for (i, inner) in im.items.iter().enumerate() {
                    if i > 0 {
                        w.blank();
                    }
                    self.emit_item(inner, w);
                }
                w.close(&self.block_close());
            }
            Item::Use(u) => self.emit_use(u, w),
            Item::Const(c) => {
                let line = format!(
                    "{} {}: {} = {}{}",
                    self.kw("const"),
                    self.name(c.name),
                    self.ty(c.ty.as_ref()),
                    self.expr(c.value.as_ref()),
                    self.term(),
                );
                w.line(&line);
            }
            Item::Static(s) => {
                let value = match s.value.as_ref() {
                    Some(v) => format!(" = {}", self.expr(v)),
                    None => String::new(),
                };
                let line = format!(
                    "{} {}: {}{}{}",
                    self.kw("static"),
                    self.name(s.name),
                    self.ty(s.ty.as_ref()),
                    value,
                    self.term(),
                );
                w.line(&line);
            }
            Item::TypeAlias(t) => {
                let line = format!(
                    "{} {}{} = {}{}",
                    self.kw("type"),
                    self.name(t.name),
                    self.generics_text(&t.generics),
                    self.ty(t.ty.as_ref()),
                    self.term(),
                );
                w.line(&line);
            }
        }
    }

    fn generics_text(&self, generics: &[co_ast::GenericParam]) -> String {
        if generics.is_empty() {
            return String::new();
        }
        let inner: Vec<String> = generics
            .iter()
            .map(|g| {
                if g.bounds.is_empty() {
                    self.name(g.name).to_string()
                } else {
                    let bounds: Vec<String> = g
                        .bounds
                        .iter()
                        .map(|b| match b {
                            co_ast::TypeBound::Trait(s) => self.name(*s).to_string(),
                            co_ast::TypeBound::Lifetime(l) => self.name(l.name).to_string(),
                        })
                        .collect();
                    format!("{}: {}", self.name(g.name), bounds.join(" + "))
                }
            })
            .collect();
        format!("<{}>", inner.join(", "))
    }

    fn fn_keyword(&self, style: &FunctionStyle) -> String {
        match style {
            FunctionStyle::Rust | FunctionStyle::JavaScript | FunctionStyle::Php => {
                self.kw("function")
            }
            FunctionStyle::Go => self
                .keywords
                .get("function")
                .cloned()
                .unwrap_or_else(|| "fn".into()),
            FunctionStyle::Kotlin => self
                .keywords
                .get("function")
                .cloned()
                .unwrap_or_else(|| "fun".into()),
            FunctionStyle::Python => self.kw("function"),
            FunctionStyle::VisualBasic { open, .. } => open.clone(),
            FunctionStyle::Pascal { function_kw, .. } => function_kw.clone(),
            FunctionStyle::Custom(s) => s.clone(),
        }
    }

    fn params_text(&self, params: &[co_ast::Param]) -> String {
        params
            .iter()
            .map(|p| match p.ty.as_ref() {
                // Untyped param (Named with the invalid symbol).
                AstType::Named(s) if s.index() == SymbolId::INVALID.index() => {
                    self.name(p.name).to_string()
                }
                t => format!("{}: {}", self.name(p.name), self.ty(t)),
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn return_type_text(&self, ret: Option<&AstType>) -> String {
        let Some(t) = ret else { return String::new() };
        match self.cfg.profile.return_type {
            ReturnTypePosition::After => format!(" -> {}", self.ty(t)),
            ReturnTypePosition::Before => format!(" {}", self.ty(t)),
            ReturnTypePosition::AsKeyword => format!(" {} {}", self.kw("as"), self.ty(t)),
        }
    }

    fn emit_function(&self, f: &co_ast::Function, w: &mut Writer) {
        let kw = self.fn_keyword(&self.cfg.profile.function);
        let head = format!(
            "{} {}{}(",
            kw,
            self.name(f.name),
            self.generics_text(&f.generics)
        );
        let ret = self.return_type_text(f.return_type.as_deref());
        let inline_params = self.params_text(&f.params);

        // Line-width breaking for long parameter lists.
        let too_long = !f.params.is_empty()
            && head.len() + inline_params.len() + ret.len() + 4 > self.cfg.line_width;

        if too_long {
            w.open(&head);
            for p in &f.params {
                match p.ty.as_ref() {
                    AstType::Named(s) if s.index() == SymbolId::INVALID.index() => {
                        let line = format!("{},", self.name(p.name));
                        w.line(&line);
                    }
                    t => {
                        let line = format!("{}: {},", self.name(p.name), self.ty(t));
                        w.line(&line);
                    }
                }
            }
            let closer = format!("){}{}", ret, self.block_open());
            w.line(&closer);
            self.emit_block_body(&f.body, w);
            w.close(&self.block_close());
            return;
        }

        let header = format!("{}{}){}{}", head, inline_params, ret, self.block_open());
        w.open(&header);
        self.emit_block_body(&f.body, w);
        w.close(&self.block_close());
    }

    /// Statements of a block body (already inside the opened header line).
    fn emit_block_body(&self, block: &co_ast::Block, w: &mut Writer) {
        for stmt in &block.stmts {
            self.emit_stmt(stmt, w);
        }
    }

    // ------------------------------------------------------------------
    // Statements
    // ------------------------------------------------------------------

    fn emit_stmt(&self, stmt: &Stmt, w: &mut Writer) {
        match stmt {
            Stmt::Let(ls) => {
                let ty = match ls.ty.as_deref() {
                    Some(t) => format!(": {}", self.ty(t)),
                    None => String::new(),
                };
                let kw = match &self.cfg.profile.variable {
                    VariableStyle::Let => format!("{} ", self.kw("let")),
                    VariableStyle::Var => "var ".to_string(),
                    VariableStyle::Val => "val ".to_string(),
                    VariableStyle::Walrus | VariableStyle::Plain => String::new(),
                    VariableStyle::Custom(s) => format!("{} ", s),
                };
                let line = format!(
                    "{}{}{} = {}{}",
                    kw,
                    self.name(ls.name),
                    ty,
                    self.expr(ls.value.as_ref()),
                    self.term(),
                );
                w.line(&line);
            }
            Stmt::Expr(e) => {
                let line = format!("{}{}", self.expr(e.as_ref()), self.term());
                w.line(&line);
            }
            Stmt::Return(e) => {
                let text = match e {
                    Some(e) => format!("{} {}", self.kw("return"), self.expr(e.as_ref())),
                    None => self.kw("return"),
                };
                let line = format!("{}{}", text, self.term());
                w.line(&line);
            }
            Stmt::Break => w.line(&self.kw("break")),
            Stmt::Continue => w.line(&self.kw("continue")),
            Stmt::While(ws) => {
                let header = format!(
                    "{} {}{}",
                    self.kw("while"),
                    self.expr(ws.condition.as_ref()),
                    self.block_open()
                );
                let close = self.block_close();
                w.open(&header);
                self.emit_block_body(&ws.body, w);
                w.close(&close);
            }
            Stmt::For(fs) => {
                let header = format!(
                    "{} {} {} {}{}",
                    self.kw("for"),
                    self.name(fs.variable),
                    self.kw("in"),
                    self.expr(fs.iterable.as_ref()),
                    self.block_open()
                );
                let close = self.block_close();
                w.open(&header);
                self.emit_block_body(&fs.body, w);
                w.close(&close);
            }
            Stmt::Loop(l) => {
                let header = format!("{}{}", self.kw("loop"), self.block_open());
                let close = self.block_close();
                w.open(&header);
                self.emit_block_body(&l.body, w);
                w.close(&close);
            }
            Stmt::If(is) => self.emit_if(is, w),
            Stmt::Match(ms) => {
                let header = format!(
                    "{} {}{}",
                    self.kw("match"),
                    self.expr(ms.expr.as_ref()),
                    self.block_open()
                );
                let close = self.block_close();
                w.open(&header);
                for arm in &ms.arms {
                    let guard = match arm.guard.as_ref() {
                        Some(g) => format!(" {} {}", self.kw("when"), self.expr(g.as_ref())),
                        None => String::new(),
                    };
                    let line = format!(
                        "{} => {}{}{}",
                        self.pat(&arm.pattern),
                        self.expr(arm.body.as_ref()),
                        guard,
                        self.term()
                    );
                    w.line(&line);
                }
                w.close(&close);
            }
        }
    }

    fn emit_if(&self, is: &co_ast::IfStmt, w: &mut Writer) {
        let close = self.block_close();
        let header = format!(
            "{} {}{}",
            self.kw("if"),
            self.expr(is.condition.as_ref()),
            self.block_open()
        );
        w.open(&header);
        self.emit_block_body(&is.then_branch, w);
        match is.else_branch.as_ref() {
            None => w.close(&close),
            Some(rest) => self.emit_else_part(rest, w),
        }
    }

    /// Emit the `else` part of an if-chain at the current (closed) level.
    fn emit_else_part(&self, rest: &StmtOrBlock, w: &mut Writer) {
        let close = self.block_close();
        match &self.cfg.profile.block {
            BlockStyle::Brace => match rest {
                StmtOrBlock::Block(b) => {
                    w.open_with_dedent("} else {");
                    self.emit_block_body(b, w);
                    w.close(&close);
                }
                StmtOrBlock::Stmt(s) => match &**s {
                    // `} else if cond {` — chained header, then recurse.
                    Stmt::If(nested) => {
                        let header = format!(
                            "}} else {} {}{}",
                            self.kw("if"),
                            self.expr(nested.condition.as_ref()),
                            self.block_open()
                        );
                        w.open_with_dedent(&header);
                        self.emit_block_body(&nested.then_branch, w);
                        match nested.else_branch.as_ref() {
                            Some(next) => self.emit_else_part(next, w),
                            None => w.close(&close),
                        }
                    }
                    other => {
                        w.open_with_dedent("} else {");
                        self.emit_stmt(other, w);
                        w.close(&close);
                    }
                },
            },
            BlockStyle::Indent => {
                w.open("else:");
                match rest {
                    StmtOrBlock::Block(b) => self.emit_block_body(b, w),
                    StmtOrBlock::Stmt(s) => match &**s {
                        Stmt::If(nested) => self.emit_if(nested, w),
                        other => self.emit_stmt(other, w),
                    },
                }
                w.close(&close);
            }
            BlockStyle::EndKeyword { .. } => {
                let header = match &self.cfg.profile.block {
                    BlockStyle::EndKeyword { open, .. } if !open.is_empty() => {
                        format!("else {}", open)
                    }
                    _ => "else".to_string(),
                };
                w.open(&header);
                match rest {
                    StmtOrBlock::Block(b) => self.emit_block_body(b, w),
                    StmtOrBlock::Stmt(s) => match &**s {
                        Stmt::If(nested) => self.emit_if(nested, w),
                        other => self.emit_stmt(other, w),
                    },
                }
                w.close(&close);
            }
        }
    }

    // ------------------------------------------------------------------
    // Patterns
    // ------------------------------------------------------------------

    fn pat(&self, p: &Pat) -> String {
        match p {
            Pat::Wild => "_".to_string(),
            Pat::Lit(e) => self.expr(e.as_ref()),
            Pat::Ident { name, inner } => match inner {
                Some(inner) => format!("{}({})", self.name(*name), self.pat(inner.as_ref())),
                None => self.name(*name).to_string(),
            },
            Pat::Tuple(els) => {
                let parts: Vec<String> = els.iter().map(|p| self.pat(p)).collect();
                format!("({})", parts.join(", "))
            }
            Pat::TupleStruct { path, fields } => {
                let parts: Vec<String> = fields.iter().map(|p| self.pat(p)).collect();
                format!("{}({})", self.name(*path), parts.join(", "))
            }
            Pat::Range { lo, hi, inclusive } => {
                format!(
                    "{}{}{}",
                    self.expr(lo.as_ref()),
                    if *inclusive { "..=" } else { ".." },
                    self.expr(hi.as_ref())
                )
            }
            Pat::Or(els) => {
                let parts: Vec<String> = els.iter().map(|p| self.pat(p)).collect();
                parts.join(" | ")
            }
            Pat::Rest => "..".to_string(),
        }
    }

    // ------------------------------------------------------------------
    // Types
    // ------------------------------------------------------------------

    fn ty(&self, t: &AstType) -> String {
        match t {
            AstType::Unit => "Unit".to_string(),
            AstType::Bool => "Bool".to_string(),
            AstType::Int8 => "Int8".to_string(),
            AstType::Int16 => "Int16".to_string(),
            AstType::Int32 => "Int32".to_string(),
            AstType::Int64 => "Int".to_string(),
            AstType::Int128 => "Int128".to_string(),
            AstType::UInt8 => "UInt8".to_string(),
            AstType::UInt16 => "UInt16".to_string(),
            AstType::UInt32 => "UInt32".to_string(),
            AstType::UInt64 => "UInt".to_string(),
            AstType::UInt128 => "UInt128".to_string(),
            AstType::Float32 => "Float32".to_string(),
            AstType::Float64 => "Float".to_string(),
            AstType::Float128 => "Float128".to_string(),
            AstType::Char => "Char".to_string(),
            AstType::String => "String".to_string(),
            AstType::Bytes => "Bytes".to_string(),
            AstType::Array(inner, n) => format!("[{}; {}]", self.ty(inner.as_ref()), n),
            AstType::Slice(inner) => format!("[{}]", self.ty(inner.as_ref())),
            AstType::List(inner) => format!("List<{}>", self.ty(inner.as_ref())),
            AstType::Map(k, v) => format!("Map<{}, {}>", self.ty(k.as_ref()), self.ty(v.as_ref())),
            AstType::Set(inner) => format!("Set<{}>", self.ty(inner.as_ref())),
            AstType::Tuple(els) => {
                let parts: Vec<String> = els.iter().map(|t| self.ty(t)).collect();
                format!("({})", parts.join(", "))
            }
            AstType::Option(inner) => format!("Option<{}>", self.ty(inner.as_ref())),
            AstType::Result(a, b) => {
                format!("Result<{}, {}>", self.ty(a.as_ref()), self.ty(b.as_ref()))
            }
            AstType::Ref(inner, mutable) => {
                if *mutable {
                    format!("&mut {}", self.ty(inner.as_ref()))
                } else {
                    format!("&{}", self.ty(inner.as_ref()))
                }
            }
            AstType::Func(args, ret) => {
                let parts: Vec<String> = args.iter().map(|t| self.ty(t)).collect();
                format!("fn({}) -> {}", parts.join(", "), self.ty(ret.as_ref()))
            }
            AstType::Named(s) | AstType::Generic(s) => self.name(*s).to_string(),
        }
    }

    // ------------------------------------------------------------------
    // Expressions
    // ------------------------------------------------------------------

    fn name(&self, id: SymbolId) -> &str {
        if id.index() == SymbolId::INVALID.index() {
            "_"
        } else {
            self.symbols.resolve(id)
        }
    }

    fn prec(op: co_ast::BinOp) -> u8 {
        use co_ast::BinOp::*;
        match op {
            Or | Range | RangeInclusive => 1,
            And => 2,
            BitOr => 3,
            BitXor => 4,
            BitAnd => 5,
            Eq | Ne => 6,
            Lt | Gt | Le | Ge => 7,
            Shl | Shr => 8,
            Add | Sub => 9,
            Mul | Div | Rem => 10,
            Assign | AddAssign | SubAssign | MulAssign | DivAssign | RemAssign => 0,
        }
    }

    fn op_text(&self, op: co_ast::BinOp) -> String {
        use co_ast::BinOp::*;
        match op {
            Add => "+".into(),
            Sub => "-".into(),
            Mul => "*".into(),
            Div => "/".into(),
            Rem => "%".into(),
            And => format!(" {}", self.kw("and")),
            Or => format!(" {}", self.kw("or")),
            BitAnd => "&".into(),
            BitOr => "|".into(),
            BitXor => "^".into(),
            Shl => "<<".into(),
            Shr => ">>".into(),
            Eq => "==".into(),
            Ne => "!=".into(),
            Lt => "<".into(),
            Gt => ">".into(),
            Le => "<=".into(),
            Ge => ">=".into(),
            Range => "..".into(),
            RangeInclusive => "..=".into(),
            Assign => "=".into(),
            AddAssign => "+=".into(),
            SubAssign => "-=".into(),
            MulAssign => "*=".into(),
            DivAssign => "/=".into(),
            RemAssign => "%=".into(),
        }
    }

    fn expr(&self, e: &Expr) -> String {
        match e {
            Expr::Literal(l) => self.lit(&l.value),
            Expr::Path(p) => {
                let mut text = String::new();
                for (i, seg) in p.segments.iter().enumerate() {
                    if i > 0 {
                        text.push_str("::");
                    }
                    text.push_str(self.name(seg.name));
                    if !seg.generic_args.is_empty() {
                        let args: Vec<String> = seg
                            .generic_args
                            .iter()
                            .map(|t| self.ty(t.as_ref()))
                            .collect();
                        text.push_str(&format!("<{}>", args.join(", ")));
                    }
                }
                text
            }
            Expr::Binary { left, op, right } => {
                let my = Self::prec(*op);
                let l = self.expr_prec(left.as_ref(), my, false);
                let r = self.expr_prec(right.as_ref(), my, true);
                format!("{} {} {}", l, self.op_text(*op).trim(), r)
            }
            Expr::Unary { op, operand } => {
                let text = match op {
                    co_ast::UnOp::Neg => "-",
                    co_ast::UnOp::Not => "!",
                    co_ast::UnOp::BitNot => "~",
                };
                format!("{}{}", text, self.expr_prec(operand.as_ref(), 11, false))
            }
            Expr::Call { func, args } => {
                let args: Vec<String> = args.iter().map(|a| self.expr(a.as_ref())).collect();
                format!("{}({})", self.expr(func.as_ref()), args.join(", "))
            }
            Expr::MethodCall {
                object,
                method,
                args,
            } => {
                let args: Vec<String> = args.iter().map(|a| self.expr(a.as_ref())).collect();
                format!(
                    "{}.{}({})",
                    self.expr(object.as_ref()),
                    self.name(*method),
                    args.join(", ")
                )
            }
            Expr::Index { object, index } => {
                format!(
                    "{}[{}]",
                    self.expr(object.as_ref()),
                    self.expr(index.as_ref())
                )
            }
            Expr::Field { object, field } => {
                format!("{}.{}", self.expr(object.as_ref()), self.name(*field))
            }
            Expr::Range {
                start,
                end,
                inclusive,
            } => {
                let op = if *inclusive { "..=" } else { ".." };
                let s = start
                    .as_ref()
                    .map(|e| self.expr(e.as_ref()))
                    .unwrap_or_default();
                let en = end
                    .as_ref()
                    .map(|e| self.expr(e.as_ref()))
                    .unwrap_or_default();
                format!("{}{}{}", s, op, en)
            }
            Expr::Assign { target, value } => {
                format!(
                    "{} = {}",
                    self.expr(target.as_ref()),
                    self.expr(value.as_ref())
                )
            }
            Expr::AssignOp { op, target, value } => {
                format!(
                    "{} {} {}",
                    self.expr(target.as_ref()),
                    self.op_text(*op).trim(),
                    self.expr(value.as_ref())
                )
            }
            Expr::Block(b) => self.inline_block(b),
            Expr::If(i) => self.inline_if_expr(i),
            Expr::Match(m) => {
                let arms: Vec<String> = m
                    .arms
                    .iter()
                    .map(|a| {
                        let guard = match a.guard.as_ref() {
                            Some(g) => format!(" {} {}", self.kw("when"), self.expr(g.as_ref())),
                            None => String::new(),
                        };
                        format!(
                            "{}{} => {}",
                            self.pat(&a.pattern),
                            guard,
                            self.expr(a.body.as_ref())
                        )
                    })
                    .collect();
                format!(
                    "{} {} {{ {} }}",
                    self.kw("match"),
                    self.expr(m.expr.as_ref()),
                    arms.join(", ")
                )
            }
            Expr::Loop(l) => format!("{} {}", self.kw("loop"), self.inline_block(&l.body)),
            Expr::While(w) => format!(
                "{} {} {}",
                self.kw("while"),
                self.expr(w.condition.as_ref()),
                self.inline_block(&w.body)
            ),
            Expr::For(f) => format!(
                "{} {} {} {} {}",
                self.kw("for"),
                self.name(f.variable),
                self.kw("in"),
                self.expr(f.iterable.as_ref()),
                self.inline_block(&f.body)
            ),
            Expr::Break(v) => match v {
                Some(v) => format!("{}({})", self.kw("break"), self.expr(v.as_ref())),
                None => self.kw("break"),
            },
            Expr::Continue => self.kw("continue"),
            Expr::Return(v) => match v {
                Some(v) => format!("{} {}", self.kw("return"), self.expr(v.as_ref())),
                None => self.kw("return"),
            },
            Expr::CallBlock { call, body } => {
                format!("{} {}", self.expr(call.as_ref()), self.inline_block(body))
            }
            Expr::Pipe { left, right } => {
                format!(
                    "{} |> {}",
                    self.expr(left.as_ref()),
                    self.expr(right.as_ref())
                )
            }
            Expr::Try {
                body,
                catch_pat,
                handler,
                finally,
                ..
            } => {
                let mut out = format!("{} {}", self.kw("try"), self.inline_block(body));
                if let Some(h) = handler {
                    let catch_head = match catch_pat {
                        Some(Pat::Ident { name, .. }) => format!(" {}", self.name(*name)),
                        _ => String::new(),
                    };
                    out.push_str(&format!(
                        " {}{} {}",
                        self.kw("catch"),
                        catch_head,
                        self.inline_block(h)
                    ));
                }
                if let Some(f) = finally {
                    out.push_str(&format!(" {} {}", self.kw("finally"), self.inline_block(f)));
                }
                out
            }
            Expr::Throw { value, .. } => {
                format!("{} {}", self.kw("throw"), self.expr(value.as_ref()))
            }
            Expr::Array(els) => {
                let parts: Vec<String> = els.iter().map(|e| self.expr(e.as_ref())).collect();
                format!("[{}]", parts.join(", "))
            }
            Expr::Tuple(els) => {
                let parts: Vec<String> = els.iter().map(|e| self.expr(e.as_ref())).collect();
                format!("({})", parts.join(", "))
            }
            Expr::Map(pairs) => {
                let parts: Vec<String> = pairs
                    .iter()
                    .map(|(k, v)| format!("{}: {}", self.expr(k.as_ref()), self.expr(v.as_ref())))
                    .collect();
                format!("{{{}}}", parts.join(", "))
            }
            Expr::StructLiteral { name, fields, .. } => {
                let parts: Vec<String> = fields
                    .iter()
                    .map(|(k, v)| format!("{}: {}", self.name(*k), self.expr(v.as_ref())))
                    .collect();
                format!("{} {{ {} }}", self.name(*name), parts.join(", "))
            }
            Expr::Lambda(l) => {
                let params: Vec<String> = l
                    .params
                    .iter()
                    .map(|(n, t)| match t {
                        Some(t) => format!("{}: {}", self.name(*n), self.ty(t.as_ref())),
                        None => self.name(*n).to_string(),
                    })
                    .collect();
                format!("|{}| {}", params.join(", "), self.inline_block(&l.body))
            }
            Expr::Await { expr, .. } => format!("await {}", self.expr(expr.as_ref())),
            Expr::Paren(e) => format!("({})", self.expr(e.as_ref())),
            Expr::Error => String::new(),
        }
    }

    /// Expression printing with parenthesization by precedence.
    fn expr_prec(&self, e: &Expr, parent: u8, is_right: bool) -> String {
        let needs_parens = match e {
            Expr::Binary { op, .. } => {
                let my = Self::prec(*op);
                my < parent || (my == parent && is_right)
            }
            _ => false,
        };
        if needs_parens {
            format!("({})", self.expr(e))
        } else {
            self.expr(e)
        }
    }

    fn lit(&self, value: &LitKind) -> String {
        match value {
            LitKind::Int(i) => i.to_string(),
            LitKind::Float(f) => {
                if f.fract() == 0.0 && f.is_finite() {
                    format!("{:.1}", f)
                } else {
                    f.to_string()
                }
            }
            LitKind::Str(s) => self.quote(s),
            LitKind::Char(c) => match c {
                '\'' => "'\\''".to_string(),
                '\\' => "'\\\\'".to_string(),
                '\n' => "'\\n'".to_string(),
                '\t' => "'\\t'".to_string(),
                '\r' => "'\\r'".to_string(),
                other => format!("'{}'", other),
            },
            LitKind::Bool(b) => {
                if *b {
                    self.kw("true")
                } else {
                    self.kw("false")
                }
            }
            LitKind::Unit => "()".to_string(),
        }
    }

    fn quote(&self, s: &str) -> String {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                '\r' => out.push_str("\\r"),
                other => out.push(other),
            }
        }
        out.push('"');
        out
    }

    fn inline_block(&self, b: &co_ast::Block) -> String {
        let stmts: Vec<String> = b
            .stmts
            .iter()
            .map(|s| match s {
                Stmt::Expr(e) => self.expr(e.as_ref()),
                other => {
                    let mut w = Writer::new(&self.cfg);
                    self.emit_stmt(other, &mut w);
                    w.finish().trim_end().to_string()
                }
            })
            .collect();
        format!("{{ {} }}", stmts.join(" "))
    }

    fn inline_if_expr(&self, i: &co_ast::IfExpr) -> String {
        let mut out = format!(
            "{} {} {}",
            self.kw("if"),
            self.expr(i.condition.as_ref()),
            self.inline_block(&i.then_branch)
        );
        if let Some(e) = i.else_branch.as_ref() {
            out.push_str(&format!(" {} {}", self.kw("else"), self.expr(e.as_ref())));
        }
        out
    }
}

/// Internal line writer.
struct Writer {
    cfg_indent: IndentStyle,
    lines: Vec<String>,
    level: usize,
}

impl Writer {
    fn new(cfg: &FmtConfig) -> Self {
        Writer {
            cfg_indent: cfg.indent,
            lines: Vec::new(),
            level: 0,
        }
    }

    fn line(&mut self, text: &str) {
        if text.is_empty() {
            self.lines.push(String::new());
        } else {
            self.lines
                .push(format!("{}{}", self.cfg_indent.text(self.level), text));
        }
    }

    /// Emit a line and increase indentation (block header).
    fn open(&mut self, text: &str) {
        self.line(text);
        self.level += 1;
    }

    /// Emit a `}`-prefixed line at the parent level then re-indent.
    fn open_with_dedent(&mut self, text: &str) {
        self.level = self.level.saturating_sub(1);
        self.line(text);
        self.level += 1;
    }

    /// Emit a closing line at the parent level.
    fn close(&mut self, text: &str) {
        self.level = self.level.saturating_sub(1);
        if !text.is_empty() {
            self.line(text);
        }
    }

    fn blank(&mut self) {
        self.lines.push(String::new());
    }

    fn finish(self) -> String {
        let mut out = self.lines.join("\n");
        out.push('\n');
        out
    }
}

// ----------------------------------------------------------------------
// Tests
// ----------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use co_lexer::tokenize;
    use co_parser::{BlockKind, Parser, ParserConfig};
    use co_source::FileId;

    fn parse_with(
        source: &str,
        profile: &LanguageProfile,
        indent: bool,
    ) -> (co_ast::Program, SymbolTable) {
        let mut symbols = SymbolTable::new();
        let (tokens, errors) = tokenize(source, FileId::new(0), profile, &mut symbols);
        assert!(errors.is_empty(), "lexer errors: {errors:?}");
        let cfg = ParserConfig {
            block: if indent {
                BlockKind::Indent
            } else {
                BlockKind::Brace
            },
            recover: false,
        };
        let program = Parser::with_config(cfg)
            .parse_program(&tokens, profile, &mut symbols)
            .expect("parse failed");
        (program, symbols)
    }

    #[test]
    fn round_trip_english_rust() {
        let profile = LanguageProfile::english_rust();
        let src = r#"
            use math;
            use io;
            fn add(a: Int, b: Int) -> Int {
                return a + b;
            }
            fn main() -> Int {
                let x: Int = add(1, 2);
                if x > 2 { print("big"); } else { print("small"); }
                let i = 0;
                while i < 3 { i = i + 1; }
                for k in range(0, 3) { print(k); }
                return 0;
            }
        "#;
        let (program, symbols) = parse_with(src, &profile, false);
        let fmt = Formatter::from_profile(&profile, &symbols);
        let once = fmt.format(&program);

        // Formatted output must re-parse with the same profile.
        let (re_parsed, symbols2) = parse_with(&once, &profile, false);
        let twice = Formatter::from_profile(&profile, &symbols2).format(&re_parsed);

        assert_eq!(once, twice, "formatting must be idempotent");
        assert!(
            once.contains("fn add(a: Int, b: Int) -> Int {"),
            "once:\n{once}"
        );
        assert!(once.contains("    return a + b;"));
        assert!(once.contains("if x > 2 {"));
        assert!(once.contains("} else {"));
        assert!(once.contains("while i < 3 {"));
        assert!(once.contains("for k in range(0, 3) {"));
        // Import sorting: math before io alphabetically.
        let io_pos = once
            .find("use io;")
            .unwrap_or_else(|| panic!("io import missing; once:\n{once}"));
        let math_pos = once.find("use math;").expect("math import");
        assert!(io_pos < math_pos, "imports must be sorted:\n{once}");
    }

    #[test]
    fn format_normalizes_messy_code() {
        let profile = LanguageProfile::english_rust();
        let src = "fn   main( ){let  x=1 ;print( x );return x;}";
        let (program, symbols) = parse_with(src, &profile, false);
        let out = Formatter::from_profile(&profile, &symbols).format(&program);
        assert!(out.contains("fn main() {"), "out:\n{out}");
        assert!(out.contains("    let x = 1;"), "out:\n{out}");
        assert!(out.contains("    print(x);"), "out:\n{out}");
    }

    #[test]
    fn indent_style_python_profile() {
        let profile = LanguageProfile::english_python();
        let src = "fn main():\n    x = 1\n    if x > 0:\n        print(x)\n";
        let (program, symbols) = parse_with(src, &profile, true);
        let fmt = Formatter::from_profile(&profile, &symbols);
        let once = fmt.format(&program);

        assert!(once.contains("fn main():"), "out:\n{once}");
        assert!(
            !once.contains('{'),
            "indent style must not emit braces:\n{once}"
        );
        assert!(
            !once.contains(';'),
            "newline terminator must not emit semicolons:\n{once}"
        );
        assert!(once.contains("    x = 1"), "out:\n{once}");
        assert!(once.contains("    if x > 0:"), "out:\n{once}");
        assert!(once.contains("        print(x)"), "out:\n{once}");

        // Re-parse the formatted output and check idempotence.
        let (re_parsed, symbols2) = parse_with(&once, &profile, true);
        let twice = Formatter::from_profile(&profile, &symbols2).format(&re_parsed);
        assert_eq!(once, twice);
    }

    #[test]
    fn long_parameter_list_breaks() {
        let profile = LanguageProfile::english_rust();
        let src = "fn combine(alpha: Int, beta: Int, gamma: Int, delta: Int, epsilon: Int, zeta: Int, eta: Int) -> Int { return alpha; }";
        let (program, symbols) = parse_with(src, &profile, false);
        let out = Formatter::from_profile(&profile, &symbols).format(&program);
        assert!(out.contains("fn combine("), "out:\n{out}");
        assert!(out.contains("    alpha: Int,"), "out:\n{out}");
        assert!(out.contains("    ) -> Int {"), "out:\n{out}");
    }

    #[test]
    fn match_and_patterns() {
        let profile = LanguageProfile::english_rust();
        let src = "fn f(x: Int) { match x { 1 => print(1); _ => print(0); } }";
        let (program, symbols) = parse_with(src, &profile, false);
        let out = Formatter::from_profile(&profile, &symbols).format(&program);
        assert!(out.contains("match x {"), "out:\n{out}");
        assert!(out.contains("1 => print(1);"), "out:\n{out}");
        assert!(out.contains("_ => print(0);"), "out:\n{out}");
    }

    #[test]
    fn struct_enum_const_items() {
        let profile = LanguageProfile::english_rust();
        let src = "struct Point { x: Int; y: Int } enum Color { Red; Green } const MAX: Int = 10; type Alias = Int;";
        let (program, symbols) = parse_with(src, &profile, false);
        let out = Formatter::from_profile(&profile, &symbols).format(&program);
        assert!(out.contains("struct Point {"), "out:\n{out}");
        assert!(out.contains("    x: Int,"), "out:\n{out}");
        assert!(out.contains("enum Color {"), "out:\n{out}");
        assert!(out.contains("const MAX: Int = 10;"), "out:\n{out}");
    }

    #[test]
    fn end_keyword_style_emits_close_line() {
        let profile = LanguageProfile::english_rust();
        let mut syntax = profile.syntax.clone();
        syntax.block = BlockStyle::EndKeyword {
            open: String::new(),
            close: "end".to_string(),
        };
        syntax.statement_terminator = TerminatorStyle::Newline;
        let src = "fn main() { print(1); }";
        let (program, symbols) = parse_with(src, &profile, false);
        let cfg = FmtConfig {
            profile: syntax,
            ..FmtConfig::default()
        };
        let out = Formatter::new(cfg, &symbols).format(&program);
        assert!(out.contains("fn main()"), "out:\n{out}");
        assert!(out.contains("    print(1)"), "out:\n{out}");
        assert!(out.contains("end"), "out:\n{out}");
    }

    #[test]
    fn untyped_params_python_style() {
        let profile = LanguageProfile::english_rust();
        let src = "fn greet(name) { print(name); }";
        let (program, symbols) = parse_with(src, &profile, false);
        let out = Formatter::from_profile(&profile, &symbols).format(&program);
        assert!(out.contains("fn greet(name) {"), "out:\n{out}");
    }
}
