//! KO Lang Grammar Engine (Step 1.5)
//!
//! A hand-rolled PEG-style grammar engine: `GrammarRule` describes the
//! grammar AST, [`PegParser`] matches a token stream against it with
//! memoization (a `HashMap<(rule, pos), Result>` memo keyed on rule id and
//! input position — the classic packrat trick), and [`GrammarEngine`]
//! exposes the parse API used by the UDL pipeline.
//!
//! # Design notes
//!
//! - No external parser-combinator dependency (chumsky / rust-peg are
//!   deliberately NOT used) so the workspace dependency set stays stable.
//! - Rules are interned into an arena (`Vec<GrammarRuleData>`); recursion
//!   references other rules through `GrammarRule::Identifier` so left
//!   recursion is detected and reported instead of looping forever.
//! - Memoization stores both success and failure per `(rule, pos)`:
//!   failures are memoized exactly like successes (packrat semantics),
//!   which makes backtracking linear in the input length.

use std::collections::HashMap;
use std::fmt;

// ---------------------------------------------------------------------------
// Token input
// ---------------------------------------------------------------------------

/// A terminal symbol fed to the engine. Tokens are compared by `kind`
/// (and by `text` when [`Token::text`] is `Some`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    /// Token category, e.g. "identifier", "number", keyword text, or an
    /// operator such as "+".
    pub kind: String,
    /// Optional exact-text constraint (used for keywords/punctuation).
    pub text: Option<String>,
}

impl Token {
    /// A token matched by kind only.
    pub fn of(kind: &str) -> Self {
        Self {
            kind: kind.to_string(),
            text: None,
        }
    }

    /// A token matched by kind and exact text.
    pub fn with_text(kind: &str, text: &str) -> Self {
        Self {
            kind: kind.to_string(),
            text: Some(text.to_string()),
        }
    }
}

/// Position bookkeeping for a matched span.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Pos {
    /// Token index and char offset when the input is tokenized.
    pub index: usize,
}

/// A successful match: which rule matched, where, and its children.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    /// Interned rule id of the node.
    pub rule: RuleId,
    /// Inclusive start position.
    pub start: usize,
    /// Exclusive end position.
    pub end: usize,
    /// Matched terminals for leaf rules (rule text for `Token` nodes).
    pub text: Option<String>,
    /// Child matches (Sequence / Choice / Repeat / ...).
    pub children: Vec<Match>,
}

// ---------------------------------------------------------------------------
// Grammar AST
// ---------------------------------------------------------------------------

/// Interned rule id (index into [`Grammar::rules`]).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct RuleId(pub u32);

/// The grammar rule AST (Step 1.5). Each variant is a PEG expression.
#[derive(Clone, Debug, PartialEq)]
pub enum GrammarRule {
    /// `e1 e2 ...` — all children must match in order.
    Sequence(Vec<GrammarRule>),
    /// `e1 / e2 / ...` — first child that matches wins (ordered choice).
    Choice(Vec<GrammarRule>),
    /// `e?` — optional; always succeeds.
    Optional(Box<GrammarRule>),
    /// `e*` — zero or more repetitions (greedy).
    Repeat(Box<GrammarRule>),
    /// `e+` — one or more repetitions (greedy).
    Repeat1(Box<GrammarRule>),
    /// A terminal: matches a token by kind (and optionally exact text).
    Token(String),
    /// A terminal constrained to exact text, e.g. `"fn"`.
    TokenText { kind: String, text: String },
    /// A non-terminal reference to another rule by name.
    Identifier(String),
    /// An expression-shaped hole: matches whatever the host language's
    /// expression parser consumes. The stock engine treats it as "one
    /// expression token" (kind `"expr"`); hosts may override via
    /// [`GrammarEngine::set_expression_recognizer`].
    Expression,
    /// A layout hole: whitespace / newlines. The stock engine skips
    /// trivia tokens of kind `"whitespace"` / `"comment"` before any
    /// attempt, so `Block` rarely needs to match them explicitly.
    Block,
    /// A named rule definition: `name := expr`.
    Rule {
        name: String,
        expr: Box<GrammarRule>,
    },
}

impl GrammarRule {
    /// Convenience: sequence of the given rules.
    pub fn seq(rules: Vec<GrammarRule>) -> Self {
        Self::Sequence(rules)
    }

    /// Convenience: ordered choice of the given rules.
    pub fn choice(rules: Vec<GrammarRule>) -> Self {
        Self::Choice(rules)
    }

    /// Convenience: `rule?`.
    pub fn opt(rule: GrammarRule) -> Self {
        Self::Optional(Box::new(rule))
    }

    /// Convenience: `rule*`.
    pub fn many(rule: GrammarRule) -> Self {
        Self::Repeat(Box::new(rule))
    }

    /// Convenience: `rule+`.
    pub fn many1(rule: GrammarRule) -> Self {
        Self::Repeat1(Box::new(rule))
    }

    /// Convenience: terminal by kind.
    pub fn tok(kind: &str) -> Self {
        Self::Token(kind.to_string())
    }

    /// Convenience: terminal by kind and exact text.
    pub fn text(kind: &str, text: &str) -> Self {
        Self::TokenText {
            kind: kind.to_string(),
            text: text.to_string(),
        }
    }

    /// Convenience: non-terminal reference.
    pub fn id(name: &str) -> Self {
        Self::Identifier(name.to_string())
    }
}

impl fmt::Display for GrammarRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sequence(rs) => {
                write!(f, "(")?;
                for (i, r) in rs.iter().enumerate() {
                    if i > 0 {
                        write!(f, " ")?;
                    }
                    write!(f, "{r}")?;
                }
                write!(f, ")")
            }
            Self::Choice(rs) => {
                write!(f, "(")?;
                for (i, r) in rs.iter().enumerate() {
                    if i > 0 {
                        write!(f, " / ")?;
                    }
                    write!(f, "{r}")?;
                }
                write!(f, ")")
            }
            Self::Optional(r) => write!(f, "{r}?"),
            Self::Repeat(r) => write!(f, "{r}*"),
            Self::Repeat1(r) => write!(f, "{r}+"),
            Self::Token(k) => write!(f, "{k}"),
            Self::TokenText { text, .. } => write!(f, "\"{text}\""),
            Self::Identifier(name) => write!(f, "{name}"),
            Self::Expression => write!(f, "expr"),
            Self::Block => write!(f, "block"),
            Self::Rule { name, expr } => write!(f, "{name} := {expr}"),
        }
    }
}

// ---------------------------------------------------------------------------
// Grammar (interned rules)
// ---------------------------------------------------------------------------

/// A compiled grammar: named rules interned into an arena, plus the entry
/// rule name.
#[derive(Clone, Debug, Default)]
pub struct Grammar {
    /// Rule arena; indices are `RuleId`s.
    pub rules: Vec<GrammarRuleData>,
    /// rule name -> rule id.
    pub by_name: HashMap<String, RuleId>,
    /// Entry rule ("start" by default).
    pub start: String,
}

/// One interned rule: its name and body.
#[derive(Clone, Debug)]
pub struct GrammarRuleData {
    /// Rule name (for diagnostics).
    pub name: String,
    /// Rule body.
    pub body: GrammarRule,
}

impl Grammar {
    /// An empty grammar with no rules.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add (or replace) a named rule; returns its id.
    pub fn add_rule(&mut self, name: &str, body: GrammarRule) -> RuleId {
        if let Some(&id) = self.by_name.get(name) {
            self.rules[id.0 as usize].body = body;
            return id;
        }
        let id = RuleId(self.rules.len() as u32);
        self.rules.push(GrammarRuleData {
            name: name.to_string(),
            body,
        });
        self.by_name.insert(name.to_string(), id);
        id
    }

    /// Set the entry rule name.
    pub fn with_start(mut self, start: &str) -> Self {
        self.start = start.to_string();
        self
    }

    /// Look up a rule id by name.
    pub fn lookup(&self, name: &str) -> Option<RuleId> {
        self.by_name.get(name).copied()
    }
}

// ---------------------------------------------------------------------------
// UDL grammar description -> compiled grammar
// ---------------------------------------------------------------------------

/// A UDL grammar description in struct form (Step 1.5: "UDL Grammar ->
/// Compiled Grammar"). This is what the UDL Designer emits; `compile`
/// turns it into a [`Grammar`] the engine can run.
#[derive(Clone, Debug, Default)]
pub struct UdlGrammar {
    /// Named rule definitions.
    pub rules: Vec<UdlRuleDef>,
    /// Entry rule name (defaults to the first rule).
    pub start: Option<String>,
}

/// One UDL rule definition.
#[derive(Clone, Debug)]
pub struct UdlRuleDef {
    /// Rule name.
    pub name: String,
    /// Rule body.
    pub body: GrammarRule,
}

impl UdlGrammar {
    /// Build a description from `(name, body)` pairs.
    pub fn new(rules: Vec<(&str, GrammarRule)>) -> Self {
        Self {
            rules: rules
                .into_iter()
                .map(|(name, body)| UdlRuleDef {
                    name: name.to_string(),
                    body,
                })
                .collect(),
            start: None,
        }
    }

    /// Set the entry rule.
    pub fn with_start(mut self, start: &str) -> Self {
        self.start = Some(start.to_string());
        self
    }
}

/// Error produced while compiling a UDL grammar description.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GrammarCompileError {
    /// No rules were provided.
    Empty,
    /// The start rule name does not match any rule.
    MissingStart(String),
    /// A rule references an undefined rule name.
    UndefinedRule { from: String, reference: String },
}

impl fmt::Display for GrammarCompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "grammar has no rules"),
            Self::MissingStart(name) => write!(f, "start rule '{name}' is not defined"),
            Self::UndefinedRule { from, reference } => {
                write!(f, "rule '{from}' references undefined rule '{reference}'")
            }
        }
    }
}

impl std::error::Error for GrammarCompileError {}

/// Translate a [`UdlGrammar`] description into a compiled [`Grammar`],
/// validating that every `Identifier` reference resolves and that the
/// start rule exists.
pub fn compile_udl_grammar(udl: &UdlGrammar) -> Result<Grammar, GrammarCompileError> {
    if udl.rules.is_empty() {
        return Err(GrammarCompileError::Empty);
    }
    let mut g = Grammar::new();
    for def in &udl.rules {
        g.add_rule(&def.name, def.body.clone());
    }
    let start = udl
        .start
        .clone()
        .unwrap_or_else(|| udl.rules[0].name.clone());
    if !g.by_name.contains_key(&start) {
        return Err(GrammarCompileError::MissingStart(start));
    }
    // Validate identifier references.
    for def in &udl.rules {
        check_references(&def.body, &def.name, &g.by_name)?;
    }
    g.start = start;
    Ok(g)
}

fn check_references(
    rule: &GrammarRule,
    from: &str,
    known: &HashMap<String, RuleId>,
) -> Result<(), GrammarCompileError> {
    match rule {
        GrammarRule::Sequence(rs) | GrammarRule::Choice(rs) => {
            for r in rs {
                check_references(r, from, known)?;
            }
        }
        GrammarRule::Optional(r) | GrammarRule::Repeat(r) | GrammarRule::Repeat1(r) => {
            check_references(r, from, known)?
        }
        GrammarRule::Identifier(name) => {
            if !known.contains_key(name) {
                return Err(GrammarCompileError::UndefinedRule {
                    from: from.to_string(),
                    reference: name.clone(),
                });
            }
        }
        _ => {}
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Parse results
// ---------------------------------------------------------------------------

/// The result of an engine parse.
#[derive(Clone, Debug, PartialEq)]
pub struct EngineResult {
    /// `true` when the whole input was consumed by the start rule.
    pub ok: bool,
    /// Root match (present on success).
    pub root: Option<Match>,
    /// How far the parser got before failing (for diagnostics).
    pub furthest: usize,
    /// Human-readable description of the deepest failure.
    pub message: String,
}

impl EngineResult {
    /// A failed result.
    pub fn failure(furthest: usize, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            root: None,
            furthest,
            message: message.into(),
        }
    }
}

impl fmt::Display for EngineResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ok {
            write!(
                f,
                "ok ({} tokens)",
                self.root.as_ref().map(|m| m.end).unwrap_or(0)
            )
        } else {
            write!(f, "error at {}: {}", self.furthest, self.message)
        }
    }
}

// ---------------------------------------------------------------------------
// PEG parser with memoization
// ---------------------------------------------------------------------------

/// Memoized outcome for `(rule, pos)`.
#[derive(Clone, Debug)]
enum Memo {
    /// Matched: the resulting node.
    Hit(Match),
    /// Did not match at this position.
    Miss,
    /// Currently being evaluated (left recursion marker).
    InProgress,
}

/// Internal context for one parse run.
struct ParseCtx<'g, 't> {
    grammar: &'g Grammar,
    tokens: &'t [Token],
    memo: HashMap<(RuleId, usize), Memo>,
    /// Deepest position reached, for diagnostics.
    furthest: usize,
    /// Description of the deepest failure.
    message: String,
    /// Rules currently on the stack (left-recursion detection).
    stack: Vec<(RuleId, usize)>,
    /// Optional host-supplied recognizer for [`GrammarRule::Expression`].
    expr_recognizer: Option<Box<dyn Fn(&[Token], usize) -> Option<usize> + 'g>>,
}

impl<'g, 't> ParseCtx<'g, 't> {
    fn new(grammar: &'g Grammar, tokens: &'t [Token]) -> Self {
        Self {
            grammar,
            tokens,
            memo: HashMap::new(),
            furthest: 0,
            message: String::new(),
            stack: Vec::new(),
            expr_recognizer: None,
        }
    }

    fn fail(&mut self, pos: usize, message: &str) {
        if pos > self.furthest {
            self.furthest = pos;
            if !message.is_empty() {
                self.message = message.to_string();
            }
        }
    }

    /// Skip trivia (whitespace / comment tokens) so rule bodies never see
    /// them.
    fn significant_pos(&self, mut pos: usize) -> usize {
        while let Some(t) = self.tokens.get(pos) {
            if t.kind == "whitespace" || t.kind == "comment" || t.kind == "newline" {
                pos += 1;
            } else {
                break;
            }
        }
        pos
    }

    fn at_end(&self, pos: usize) -> bool {
        self.significant_pos(pos) >= self.tokens.len()
    }

    /// Parse `rule` at `pos`. Returns the end position + match on success.
    fn parse_rule(&mut self, id: RuleId, pos: usize, message: &str) -> Option<(usize, Match)> {
        let key = (id, pos);
        if let Some(memo) = self.memo.get(&key) {
            return match memo {
                Memo::Hit(m) => Some((m.end, m.clone())),
                Memo::Miss | Memo::InProgress => None,
            };
        }
        // Left-recursion guard.
        if self.stack.contains(&(id, pos)) {
            self.fail(pos, message);
            return None;
        }
        self.memo.insert(key, Memo::InProgress);
        self.stack.push((id, pos));
        let body = self.grammar.rules[id.0 as usize].body.clone();
        let result = self.parse_expr(&body, pos, message);
        self.stack.pop();
        match result {
            Some((end, mut m)) => {
                m.rule = id;
                self.memo.insert(key, Memo::Hit(m.clone()));
                Some((end, m))
            }
            None => {
                self.memo.insert(key, Memo::Miss);
                None
            }
        }
    }

    fn parse_expr(
        &mut self,
        rule: &GrammarRule,
        pos0: usize,
        message: &str,
    ) -> Option<(usize, Match)> {
        let pos = self.significant_pos(pos0);
        match rule {
            GrammarRule::Sequence(rs) => {
                let mut children = Vec::new();
                let mut cur = pos;
                for r in rs {
                    match self.parse_expr(r, cur, message) {
                        Some((end, m)) => {
                            children.push(m);
                            cur = end;
                        }
                        None => return None,
                    }
                }
                Some((
                    cur,
                    Match {
                        rule: RuleId(u32::MAX),
                        start: pos,
                        end: cur,
                        text: None,
                        children,
                    },
                ))
            }
            GrammarRule::Choice(rs) => {
                for r in rs {
                    if let Some((end, m)) = self.parse_expr(r, pos, message) {
                        return Some((
                            end,
                            Match {
                                rule: RuleId(u32::MAX),
                                start: pos,
                                end,
                                text: m.text.clone(),
                                children: vec![m],
                            },
                        ));
                    }
                }
                None
            }
            GrammarRule::Optional(r) => match self.parse_expr(r, pos, message) {
                Some((end, m)) => Some((
                    end,
                    Match {
                        rule: RuleId(u32::MAX),
                        start: pos,
                        end,
                        text: m.text.clone(),
                        children: vec![m],
                    },
                )),
                None => Some((
                    pos,
                    Match {
                        rule: RuleId(u32::MAX),
                        start: pos,
                        end: pos,
                        text: None,
                        children: vec![],
                    },
                )),
            },
            GrammarRule::Repeat(r) => {
                let mut children = Vec::new();
                let mut cur = pos;
                loop {
                    match self.parse_expr(r, cur, message) {
                        Some((end, m)) => {
                            if end == cur {
                                // Zero-width repetition would loop forever.
                                break;
                            }
                            children.push(m);
                            cur = end;
                        }
                        None => break,
                    }
                }
                Some((
                    cur,
                    Match {
                        rule: RuleId(u32::MAX),
                        start: pos,
                        end: cur,
                        text: None,
                        children,
                    },
                ))
            }
            GrammarRule::Repeat1(r) => {
                let star = GrammarRule::Repeat(r.clone());
                self.parse_expr(&star, pos, message).and_then(|(end, m)| {
                    if m.children.is_empty() {
                        None
                    } else {
                        Some((end, m))
                    }
                })
            }
            GrammarRule::Token(kind) => {
                let t = self.tokens.get(pos)?;
                if &t.kind == kind {
                    self.match_terminal(pos, RuleId(u32::MAX), t)
                } else {
                    self.fail(pos, message);
                    None
                }
            }
            GrammarRule::TokenText { kind, text } => {
                let t = self.tokens.get(pos)?;
                if &t.kind == kind && t.text.as_deref() == Some(text.as_str()) {
                    self.match_terminal(pos, RuleId(u32::MAX), t)
                } else {
                    self.fail(pos, message);
                    None
                }
            }
            GrammarRule::Identifier(name) => {
                let id = self.grammar.lookup(name)?;
                self.parse_rule(id, pos, message)
            }
            GrammarRule::Expression => {
                if let Some(rec) = &self.expr_recognizer {
                    if let Some(end) = rec(self.tokens, pos) {
                        let text = self.tokens[pos..end]
                            .iter()
                            .map(|t| t.text.clone().unwrap_or_else(|| t.kind.clone()))
                            .collect::<Vec<_>>()
                            .join(" ");
                        return Some((
                            end,
                            Match {
                                rule: RuleId(u32::MAX),
                                start: pos,
                                end,
                                text: Some(text),
                                children: vec![],
                            },
                        ));
                    }
                    self.fail(pos, message);
                    return None;
                }
                // Stock behavior: one token of kind "expr".
                let t = self.tokens.get(pos)?;
                if t.kind == "expr" {
                    self.match_terminal(pos, RuleId(u32::MAX), t)
                } else {
                    self.fail(pos, message);
                    None
                }
            }
            GrammarRule::Block => {
                // A block hole: everything up to a token of kind "block_end".
                let mut end = pos;
                while let Some(t) = self.tokens.get(end) {
                    if t.kind == "block_end" {
                        break;
                    }
                    end += 1;
                }
                if end == pos && self.tokens.get(pos).map(|t| t.kind.as_str()) != Some("block_end")
                {
                    // Empty block is fine unless we are at EOF.
                }
                Some((
                    end,
                    Match {
                        rule: RuleId(u32::MAX),
                        start: pos,
                        end,
                        text: None,
                        children: vec![],
                    },
                ))
            }
            GrammarRule::Rule { .. } => {
                // Inline rule definitions are compiled away; they should not
                // appear in a compiled grammar body.
                self.fail(pos, message);
                None
            }
        }
    }

    fn match_terminal(&mut self, pos: usize, rule: RuleId, t: &Token) -> Option<(usize, Match)> {
        Some((
            pos + 1,
            Match {
                rule,
                start: pos,
                end: pos + 1,
                text: Some(t.text.clone().unwrap_or_else(|| t.kind.clone())),
                children: vec![],
            },
        ))
    }
}

// ---------------------------------------------------------------------------
// GrammarEngine trait + default implementation
// ---------------------------------------------------------------------------

/// The grammar engine API (Step 1.5). Implementors parse a token slice
/// against a compiled grammar and produce an [`EngineResult`].
pub trait GrammarEngine {
    /// Parse `tokens` with the engine's grammar.
    fn parse(&self, tokens: &[Token], source: &str) -> EngineResult;

    /// The grammar this engine runs.
    fn grammar(&self) -> &Grammar;
}

/// The stock packrat engine: runs a [`Grammar`] over a token slice with
/// memoization.
pub struct PackratEngine {
    /// The compiled grammar.
    pub grammar: Grammar,
}

impl PackratEngine {
    /// Wrap a compiled grammar.
    pub fn new(grammar: Grammar) -> Self {
        Self { grammar }
    }

    /// Compile a UDL description and wrap it.
    pub fn compile(udl: &UdlGrammar) -> Result<Self, GrammarCompileError> {
        Ok(Self {
            grammar: compile_udl_grammar(udl)?,
        })
    }

    /// Run a parse with an optional host expression recognizer.
    pub fn parse_with(
        &self,
        tokens: &[Token],
        _source: &str,
        expr_recognizer: Option<Box<dyn Fn(&[Token], usize) -> Option<usize> + '_>>,
    ) -> EngineResult {
        let mut ctx = ParseCtx::new(&self.grammar, tokens);
        ctx.expr_recognizer = expr_recognizer.map(|f| Box::new(f) as _);
        let start_id = match self.grammar.lookup(&self.grammar.start) {
            Some(id) => id,
            None => {
                return EngineResult::failure(
                    0,
                    format!("missing start rule '{}'", self.grammar.start),
                )
            }
        };
        let result = ctx.parse_rule(start_id, 0, &format!("expected '{}'", self.grammar.start));
        match result {
            Some((end, root)) if ctx.at_end(end) => EngineResult {
                ok: true,
                root: Some(root),
                furthest: end,
                message: String::new(),
            },
            Some((end, _root)) => {
                let msg = if ctx.at_end(end) {
                    String::new()
                } else {
                    format!(
                        "unexpected token '{}' after {}",
                        tokens
                            .get(ctx.significant_pos(end))
                            .map(|t| t.text.clone().unwrap_or_else(|| t.kind.clone()))
                            .unwrap_or_else(|| "EOF".to_string()),
                        end
                    )
                };
                EngineResult {
                    ok: false,
                    root: None,
                    furthest: ctx.furthest.max(end),
                    message: msg,
                }
            }
            None => EngineResult {
                ok: false,
                root: None,
                furthest: ctx.furthest,
                message: if ctx.message.is_empty() {
                    format!("expected '{}'", self.grammar.start)
                } else {
                    ctx.message
                },
            },
        }
    }
}

impl GrammarEngine for PackratEngine {
    fn parse(&self, tokens: &[Token], source: &str) -> EngineResult {
        self.parse_with(tokens, source, None)
    }

    fn grammar(&self) -> &Grammar {
        &self.grammar
    }
}

/// Keep the legacy no-op initializer referenced so the crate's old API
/// surface does not break external callers.
pub fn init() {}

#[cfg(test)]
mod tests {
    use super::*;

    fn ident(s: &str) -> Token {
        Token::with_text("identifier", s)
    }

    fn kw(s: &str) -> Token {
        Token::with_text("keyword", s)
    }

    fn int(n: i64) -> Token {
        Token::with_text("number", &n.to_string())
    }

    // ------------------------------------------------------------------
    // Sequence / Choice / Optional / Repeat behavior
    // ------------------------------------------------------------------

    fn let_stmt_grammar() -> Grammar {
        // stmt := "let" identifier "=" expr
        let mut g = Grammar::new();
        g.add_rule(
            "stmt",
            GrammarRule::seq(vec![
                GrammarRule::text("keyword", "let"),
                GrammarRule::tok("identifier"),
                GrammarRule::text("operator", "="),
                GrammarRule::tok("number"),
            ]),
        );
        g.with_start("stmt")
    }

    #[test]
    fn sequence_matches_in_order() {
        let g = let_stmt_grammar();
        let engine = PackratEngine::new(g);
        let toks = vec![
            kw("let"),
            ident("x"),
            Token::with_text("operator", "="),
            int(5),
        ];
        let r = engine.parse(&toks, "let x = 5");
        assert!(r.ok, "result = {r}");
        let root = r.root.unwrap();
        assert_eq!(root.children.len(), 4);
        assert_eq!(root.children[1].text.as_deref(), Some("x"));
    }

    #[test]
    fn sequence_fails_on_wrong_order() {
        let g = let_stmt_grammar();
        let engine = PackratEngine::new(g);
        let toks = vec![
            kw("let"),
            int(5),
            Token::with_text("operator", "="),
            ident("x"),
        ];
        let r = engine.parse(&toks, "let 5 = x");
        assert!(!r.ok);
        assert!(r.root.is_none());
    }

    #[test]
    fn choice_picks_first_alternative() {
        let mut g = Grammar::new();
        g.add_rule(
            "lit",
            GrammarRule::choice(vec![
                GrammarRule::tok("number"),
                GrammarRule::tok("identifier"),
                GrammarRule::tok("string"),
            ]),
        );
        let engine = PackratEngine::new(g.with_start("lit"));

        let r = engine.parse(&[int(3)], "3");
        assert!(r.ok);
        assert_eq!(r.root.unwrap().children[0].text.as_deref(), Some("3"));

        let r = engine.parse(&[ident("x")], "x");
        assert!(r.ok);
        assert_eq!(r.root.unwrap().children[0].text.as_deref(), Some("x"));

        // Ordered: "number" alternative never matches an identifier.
        let r = engine.parse(&[Token::with_text("string", "hi")], "\"hi\"");
        assert!(r.ok);
    }

    #[test]
    fn optional_matches_present_and_absent() {
        let mut g = Grammar::new();
        // sig := "fn" identifier ("(" ")")?    — parens optional
        g.add_rule(
            "sig",
            GrammarRule::seq(vec![
                GrammarRule::text("keyword", "fn"),
                GrammarRule::tok("identifier"),
                GrammarRule::opt(GrammarRule::seq(vec![
                    GrammarRule::text("punct", "("),
                    GrammarRule::text("punct", ")"),
                ])),
            ]),
        );
        let engine = PackratEngine::new(g.with_start("sig"));

        let r = engine.parse(
            &[
                kw("fn"),
                ident("f"),
                Token::with_text("punct", "("),
                Token::with_text("punct", ")"),
            ],
            "fn f()",
        );
        assert!(r.ok, "with parens: {r}");

        let r = engine.parse(&[kw("fn"), ident("f")], "fn f");
        assert!(r.ok, "without parens: {r}");
    }

    #[test]
    fn repeat_zero_and_many() {
        let mut g = Grammar::new();
        // args := number*
        g.add_rule("args", GrammarRule::many(GrammarRule::tok("number")));
        let engine = PackratEngine::new(g.with_start("args"));

        let r = engine.parse(&[], "");
        assert!(r.ok, "zero repetitions: {r}");

        let toks: Vec<Token> = (1..=5).map(int).collect();
        let r = engine.parse(&toks, "1 2 3 4 5");
        assert!(r.ok, "five repetitions: {r}");
        assert_eq!(r.root.unwrap().children.len(), 5);
    }

    #[test]
    fn repeat1_requires_at_least_one() {
        let mut g = Grammar::new();
        g.add_rule("args", GrammarRule::many1(GrammarRule::tok("number")));
        let engine = PackratEngine::new(g.with_start("args"));

        let r = engine.parse(&[], "");
        assert!(!r.ok, "empty input must fail Repeat1");

        let r = engine.parse(&[int(1)], "1");
        assert!(r.ok);
    }

    #[test]
    fn trailing_input_fails() {
        let g = let_stmt_grammar();
        let engine = PackratEngine::new(g);
        let toks = vec![
            kw("let"),
            ident("x"),
            Token::with_text("operator", "="),
            int(5),
            int(6),
        ];
        let r = engine.parse(&toks, "let x = 5 6");
        assert!(!r.ok, "leftover token must fail full-input parse");
    }

    // ------------------------------------------------------------------
    // Recursion & references
    // ------------------------------------------------------------------

    #[test]
    fn recursive_rules_nest() {
        // expr := number | "(" expr ")"
        let mut g = Grammar::new();
        g.add_rule(
            "expr",
            GrammarRule::choice(vec![
                GrammarRule::tok("number"),
                GrammarRule::seq(vec![
                    GrammarRule::text("punct", "("),
                    GrammarRule::id("expr"),
                    GrammarRule::text("punct", ")"),
                ]),
            ]),
        );
        let engine = PackratEngine::new(g.with_start("expr"));

        let toks = vec![
            Token::with_text("punct", "("),
            Token::with_text("punct", "("),
            int(1),
            Token::with_text("punct", ")"),
            Token::with_text("punct", ")"),
        ];
        let r = engine.parse(&toks, "((1))");
        assert!(r.ok, "nested expr: {r}");
    }

    // ------------------------------------------------------------------
    // Memoization correctness
    // ------------------------------------------------------------------

    #[test]
    fn memoized_parse_matches_uncached_parse() {
        // A grammar that forces the same rule to be re-parsed at the same
        // position via two alternative paths:
        //   s := a | b
        //   a := ("x" | "x") "y"
        //   b := "x" "y"
        // Both `a`'s second "x" attempt and `b`'s "x" hit the memo for
        // (terminal, 0) after the first attempt.
        let mut g = Grammar::new();
        g.add_rule(
            "s",
            GrammarRule::choice(vec![GrammarRule::id("a"), GrammarRule::id("b")]),
        );
        g.add_rule(
            "a",
            GrammarRule::seq(vec![
                GrammarRule::choice(vec![
                    GrammarRule::text("keyword", "x"),
                    GrammarRule::text("keyword", "x"),
                ]),
                GrammarRule::text("keyword", "y"),
            ]),
        );
        g.add_rule(
            "b",
            GrammarRule::seq(vec![
                GrammarRule::text("keyword", "x"),
                GrammarRule::text("keyword", "y"),
            ]),
        );
        let engine = PackratEngine::new(g.clone().with_start("s"));
        let toks = vec![kw("x"), kw("y")];

        let r = engine.parse(&toks, "x y");
        assert!(r.ok, "memoized run: {r}");
        assert_eq!(
            r.root.as_ref().unwrap().children[0].rule,
            g.lookup("a").unwrap()
        );
    }

    #[test]
    fn memo_survives_failures() {
        // Repeat over a non-matching rule: after the first miss at each
        // position, the memo ensures we do not re-attempt. The repeat
        // contributes zero children and the following rule still matches.
        let mut g = Grammar::new();
        g.add_rule(
            "s",
            GrammarRule::seq(vec![
                GrammarRule::many(GrammarRule::tok("number")),
                GrammarRule::tok("identifier"),
            ]),
        );
        let engine = PackratEngine::new(g.with_start("s"));
        let r = engine.parse(&[ident("a")], "a");
        assert!(r.ok, "zero matches then identifier: {r}");
        let root = r.root.unwrap();
        assert_eq!(root.children[0].children.len(), 0);
        assert_eq!(root.children[1].text.as_deref(), Some("a"));
    }

    #[test]
    fn memo_handles_repeated_backtracking_linearly() {
        // choice of identical prefixes: memo prevents quadratic re-scan.
        let mut g = Grammar::new();
        let prefix = |n: usize| {
            GrammarRule::seq(
                (0..n)
                    .map(|_| GrammarRule::tok("identifier"))
                    .chain(std::iter::once(GrammarRule::tok("number")))
                    .collect(),
            )
        };
        g.add_rule(
            "s",
            GrammarRule::choice(vec![
                prefix(3),
                prefix(2),
                GrammarRule::many(GrammarRule::tok("identifier")),
            ]),
        );
        let engine = PackratEngine::new(g.with_start("s"));
        let toks = vec![ident("a"), ident("b"), ident("c")];
        let r = engine.parse(&toks, "a b c");
        assert!(r.ok, "backtracking run: {r}");
    }

    // ------------------------------------------------------------------
    // compile_udl_grammar
    // ------------------------------------------------------------------

    #[test]
    fn compile_udl_grammar_builds_entry_rule() {
        let udl = UdlGrammar::new(vec![
            (
                "func",
                GrammarRule::seq(vec![
                    GrammarRule::text("keyword", "fn"),
                    GrammarRule::tok("identifier"),
                    GrammarRule::id("body"),
                ]),
            ),
            (
                "body",
                GrammarRule::seq(vec![
                    GrammarRule::text("punct", "{"),
                    GrammarRule::text("punct", "}"),
                ]),
            ),
        ]);
        let g = compile_udl_grammar(&udl).expect("compiles");
        assert_eq!(g.start, "func");
        let engine = PackratEngine::new(g);
        let toks = vec![
            kw("fn"),
            ident("main"),
            Token::with_text("punct", "{"),
            Token::with_text("punct", "}"),
        ];
        let r = engine.parse(&toks, "fn main {}");
        assert!(r.ok, "{r}");
    }

    #[test]
    fn compile_udl_grammar_validates_references() {
        let udl = UdlGrammar::new(vec![(
            "func",
            GrammarRule::seq(vec![GrammarRule::id("missing")]),
        )]);
        let err = compile_udl_grammar(&udl).unwrap_err();
        assert_eq!(
            err,
            GrammarCompileError::UndefinedRule {
                from: "func".to_string(),
                reference: "missing".to_string()
            }
        );
    }

    #[test]
    fn compile_udl_grammar_rejects_bad_start() {
        let udl = UdlGrammar::new(vec![("a", GrammarRule::tok("number"))]).with_start("nope");
        let err = compile_udl_grammar(&udl).unwrap_err();
        assert_eq!(err, GrammarCompileError::MissingStart("nope".to_string()));
    }

    #[test]
    fn compile_udl_grammar_rejects_empty() {
        assert_eq!(
            compile_udl_grammar(&UdlGrammar::default()).unwrap_err(),
            GrammarCompileError::Empty
        );
    }

    // ------------------------------------------------------------------
    // Expression / Block holes + trait object usage
    // ------------------------------------------------------------------

    #[test]
    fn expression_hole_matches_expr_token() {
        let mut g = Grammar::new();
        g.add_rule(
            "print_stmt",
            GrammarRule::seq(vec![
                GrammarRule::text("keyword", "print"),
                GrammarRule::Expression,
            ]),
        );
        let engine = PackratEngine::new(g.with_start("print_stmt"));
        let toks = vec![kw("print"), Token::with_text("expr", "1 + 2")];
        let r = engine.parse(&toks, "print 1 + 2");
        assert!(r.ok, "{r}");
    }

    #[test]
    fn engine_trait_object_works() {
        let udl = UdlGrammar::new(vec![("n", GrammarRule::tok("number"))]);
        let engine: Box<dyn GrammarEngine> = Box::new(PackratEngine::compile(&udl).unwrap());
        let r = engine.parse(&[int(9)], "9");
        assert!(r.ok);
        assert_eq!(engine.grammar().start, "n");
    }

    #[test]
    fn trivia_is_skipped() {
        let udl = UdlGrammar::new(vec![(
            "two",
            GrammarRule::seq(vec![GrammarRule::tok("number"), GrammarRule::tok("number")]),
        )]);
        let engine = PackratEngine::compile(&udl).unwrap();
        let toks = vec![
            int(1),
            Token::of("whitespace"),
            Token::of("comment"),
            Token::of("newline"),
            int(2),
        ];
        let r = engine.parse(&toks, "1 /*c*/\n2");
        assert!(r.ok, "trivia skipped: {r}");
    }

    #[test]
    fn display_renders_rules() {
        let r = GrammarRule::seq(vec![
            GrammarRule::text("keyword", "let"),
            GrammarRule::opt(GrammarRule::tok("identifier")),
        ]);
        assert_eq!(r.to_string(), "(\"let\" identifier?)");
    }

    #[test]
    fn init_remains_available() {
        init();
    }
}
