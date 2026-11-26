//! KO Lang Language Server (LSP 3.17 over stdio).
//!
//! Implements the subset VS Code needs for the success criterion:
//! - initialize / shutdown / exit handshake
//! - textDocument/didOpen|didChange|didClose  → publishDiagnostics (parse + typecheck)
//! - textDocument/completion                  → keywords + types + builtins + user symbols
//! - textDocument/hover                       → signature info for user functions / builtins
//! - textDocument/documentSymbol              → top-level functions
//! - textDocument/definition                  → jump to function definitions
//!
//! Wire format: JSON-RPC with `Content-Length` framing on stdin/stdout.

use ko_parser::Parser;
use ko_udl::LanguageProfile;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};

/// LSP semantic token type names, indexed by the numeric ids used in
/// `semanticTokens` responses (order matters).
pub const SEMANTIC_TOKEN_TYPES: &[&str] = &[
    "keyword",  // 0
    "type",     // 1
    "function", // 2
    "variable", // 3
    "number",   // 4
    "string",   // 5
    "operator", // 6
    "comment",  // 7
];

const TOK_KEYWORD: u32 = 0;
const TOK_TYPE: u32 = 1;
const TOK_FUNCTION: u32 = 2;
const TOK_VARIABLE: u32 = 3;
const TOK_NUMBER: u32 = 4;
const TOK_STRING: u32 = 5;
const TOK_OPERATOR: u32 = 6;
const TOK_COMMENT: u32 = 7;

/// Server state: the profile and all open documents.
pub struct LspServer {
    profile: LanguageProfile,
    docs: HashMap<String, String>,
}

impl LspServer {
    pub fn new(profile: LanguageProfile) -> Self {
        Self {
            profile,
            docs: HashMap::new(),
        }
    }

    /// Run the server loop over stdin/stdout until `exit`.
    pub fn run_stdio(&mut self) -> io::Result<()> {
        let stdin = io::stdin();
        let mut reader = stdin.lock();
        loop {
            let msg = match read_message(&mut reader) {
                Ok(m) => m,
                Err(_) => break, // EOF or malformed → stop
            };
            let value: Value = match serde_json::from_str(&msg) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let method = value
                .get("method")
                .and_then(|m| m.as_str())
                .unwrap_or("")
                .to_string();
            let id = value.get("id").cloned();
            let params = value.get("params").cloned().unwrap_or(Value::Null);

            if method == "exit" {
                return Ok(());
            }
            if method == "shutdown" {
                if let Some(id) = id {
                    send_response(id, Value::Null);
                }
                continue;
            }

            if let Some(result) = self.handle(&method, &params) {
                if let Some(id) = id {
                    send_response(id, result);
                }
            }
        }
        Ok(())
    }

    /// Handle one request/notification. Returns the response payload for
    /// requests (notifications return None).
    fn handle(&mut self, method: &str, params: &Value) -> Option<Value> {
        match method {
            "initialize" => Some(json!({
                "capabilities": {
                    "textDocumentSync": 1, // full sync
                    "completionProvider": { "triggerCharacters": ["."] },
                    "hoverProvider": true,
                    "definitionProvider": true,
                    "documentSymbolProvider": true,
                    "referencesProvider": true,
                    "renameProvider": true,
                    "documentFormattingProvider": true,
                    "codeActionProvider": true,
                    "semanticTokensProvider": {
                        "legend": {
                            "tokenTypes": SEMANTIC_TOKEN_TYPES.to_vec(),
                            "tokenModifiers": [],
                        },
                        "full": true,
                    },
                    "signatureHelpProvider": { "triggerCharacters": ["("] },
                },
                "serverInfo": { "name": "ko-lsp", "version": env!("CARGO_PKG_VERSION") },
            })),
            "initialized" => None,
            "textDocument/didOpen" => {
                if let Some(doc) = params.pointer("/textDocument") {
                    let uri = doc
                        .get("uri")
                        .and_then(|u| u.as_str())
                        .unwrap_or("")
                        .to_string();
                    let text = doc
                        .get("text")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                        .to_string();
                    self.docs.insert(uri.clone(), text.clone());
                    self.publish_diagnostics(&uri, &text);
                }
                None
            }
            "textDocument/didChange" => {
                if let (Some(uri), Some(changes)) = (
                    params.pointer("/textDocument/uri").and_then(|u| u.as_str()),
                    params.get("contentChanges").and_then(|c| c.as_array()),
                ) {
                    // Full sync: last change wins.
                    if let Some(last) = changes
                        .last()
                        .and_then(|c| c.get("text"))
                        .and_then(|t| t.as_str())
                    {
                        let uri = uri.to_string();
                        self.docs.insert(uri.clone(), last.to_string());
                        self.publish_diagnostics(&uri, last);
                    }
                }
                None
            }
            "textDocument/didClose" => {
                if let Some(uri) = params.pointer("/textDocument/uri").and_then(|u| u.as_str()) {
                    let uri = uri.to_string();
                    self.docs.remove(&uri);
                    // Clear diagnostics for the closed document.
                    send_notification(
                        "textDocument/publishDiagnostics",
                        json!({ "uri": uri, "diagnostics": [] }),
                    );
                }
                None
            }
            "textDocument/completion" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("");
                let text = self.docs.get(uri).cloned().unwrap_or_default();
                Some(self.completion(&text))
            }
            "textDocument/hover" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("");
                let line = params
                    .pointer("/position/line")
                    .and_then(|l| l.as_u64())
                    .unwrap_or(0) as usize;
                let ch = params
                    .pointer("/position/character")
                    .and_then(|c| c.as_u64())
                    .unwrap_or(0) as usize;
                let text = self.docs.get(uri).cloned().unwrap_or_default();
                let word = word_at(&text, line, ch);
                word.and_then(|w| self.hover(&text, &w))
                    .map(|md| json!({ "contents": { "kind": "markdown", "value": md } }))
            }
            "textDocument/definition" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string();
                let line = params
                    .pointer("/position/line")
                    .and_then(|l| l.as_u64())
                    .unwrap_or(0) as usize;
                let ch = params
                    .pointer("/position/character")
                    .and_then(|c| c.as_u64())
                    .unwrap_or(0) as usize;
                let text = self.docs.get(&uri).cloned().unwrap_or_default();
                let word = word_at(&text, line, ch);
                word.and_then(|w| self.definition(&uri, &text, &w))
                    .map(|loc| json!([loc]))
            }
            "textDocument/documentSymbol" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("");
                let text = self.docs.get(uri).cloned().unwrap_or_default();
                Some(Value::Array(self.document_symbols(&text)))
            }
            "textDocument/references" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string();
                let line = params
                    .pointer("/position/line")
                    .and_then(|l| l.as_u64())
                    .unwrap_or(0) as usize;
                let ch = params
                    .pointer("/position/character")
                    .and_then(|c| c.as_u64())
                    .unwrap_or(0) as usize;
                let include_decl = params
                    .pointer("/context/includeDeclaration")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(true);
                let text = self.docs.get(&uri).cloned().unwrap_or_default();
                Some(Value::Array(self.references(
                    &uri,
                    &text,
                    line,
                    ch,
                    include_decl,
                )))
            }
            "textDocument/rename" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string();
                let line = params
                    .pointer("/position/line")
                    .and_then(|l| l.as_u64())
                    .unwrap_or(0) as usize;
                let ch = params
                    .pointer("/position/character")
                    .and_then(|c| c.as_u64())
                    .unwrap_or(0) as usize;
                let new_name = params
                    .pointer("/newName")
                    .and_then(|n| n.as_str())
                    .unwrap_or("")
                    .to_string();
                let text = self.docs.get(&uri).cloned().unwrap_or_default();
                Some(self.rename(&uri, &text, line, ch, &new_name))
            }
            "textDocument/formatting" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string();
                let text = self.docs.get(&uri).cloned().unwrap_or_default();
                let tab_size = params
                    .pointer("/options/tabSize")
                    .and_then(|n| n.as_u64())
                    .unwrap_or(4) as usize;
                let insert_spaces = params
                    .pointer("/options/insertSpaces")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(true);
                Some(Value::Array(self.formatting(
                    &text,
                    tab_size,
                    insert_spaces,
                )))
            }
            "textDocument/codeAction" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string();
                let text = self.docs.get(&uri).cloned().unwrap_or_default();
                Some(Value::Array(self.code_actions(&uri, &text)))
            }
            "textDocument/semanticTokens" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("");
                let text = self.docs.get(uri).cloned().unwrap_or_default();
                Some(self.semantic_tokens(&text))
            }
            "textDocument/signatureHelp" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("");
                let line = params
                    .pointer("/position/line")
                    .and_then(|l| l.as_u64())
                    .unwrap_or(0) as usize;
                let ch = params
                    .pointer("/position/character")
                    .and_then(|c| c.as_u64())
                    .unwrap_or(0) as usize;
                let text = self.docs.get(uri).cloned().unwrap_or_default();
                self.signature_help(&text, line, ch)
            }
            _ => None,
        }
    }

    /// Parse + typecheck the document and publish diagnostics.
    fn publish_diagnostics(&mut self, uri: &str, text: &str) {
        let mut diags: Vec<Value> = Vec::new();
        let file_id = ko_source::FileId::new(0);
        let mut symbols = ko_symbol::SymbolTable::new();
        let (tokens, lexer_errors) = ko_lexer::tokenize(text, file_id, &self.profile, &mut symbols);

        for err in &lexer_errors {
            diags.push(json!({
                "range": diag_range(err.span.start, err.span.end),
                "severity": 1,
                "source": "ko-lsp",
                "message": err.message,
            }));
        }

        if lexer_errors.is_empty() {
            let parser = Parser::new();
            match parser.parse_program(&tokens, &self.profile, &mut symbols) {
                Ok(program) => {
                    let mut checker = ko_typecheck::TypeChecker::with_symbols(symbols.clone());
                    checker.register_std_builtins();
                    for (localized, builtin_id) in &self.profile.natural.functions {
                        if let Some(canonical) = builtin_canonical(*builtin_id) {
                            checker.add_builtin(localized, None, ko_type::TypeId::UNIT);
                            checker.add_builtin(canonical, None, ko_type::TypeId::UNIT);
                        }
                    }
                    for (localized, ct) in &self.profile.natural.types {
                        if let Some(tid) = canonical_type_id(*ct) {
                            checker.add_type_alias(localized, tid);
                        }
                    }
                    checker.auto_declare = self.profile.syntax.indent_based;
                    checker.check_program(&program);
                    for err in checker.take_errors() {
                        diags.push(json!({
                            "range": { "start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1} },
                            "severity": 1,
                            "source": "ko-lsp",
                            "message": err.to_string(),
                        }));
                    }
                }
                Err(e) => {
                    if let ko_parser::ParseError::With(errors) = e {
                        for ek in errors {
                            diags.push(json!({
                                "range": { "start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1} },
                                "severity": 1,
                                "source": "ko-lsp",
                                "message": ek.to_string(),
                            }));
                        }
                    }
                }
            }
        }

        send_notification(
            "textDocument/publishDiagnostics",
            json!({ "uri": uri, "diagnostics": diags }),
        );
    }

    /// Completion list: keywords, types, builtins, and identifiers defined
    /// in the current document (functions + let names).
    fn completion(&self, doc_text: &str) -> Value {
        let mut items: Vec<Value> = Vec::new();

        // Keywords (canonical + localized).
        for (text, id) in &self.profile.natural.keywords {
            items.push(completion_item(
                text,
                14,
                &format!(
                    "{} keyword",
                    ko_udl::profile_file::keyword_to_canonical(*id)
                ),
            ));
        }
        for kw in [
            "fn", "let", "mut", "return", "if", "else", "while", "for", "loop", "match", "break",
            "continue", "struct", "enum", "impl", "use", "and", "or", "not",
        ] {
            items.push(completion_item(kw, 14, "keyword"));
        }

        // Types (canonical + localized).
        for (text, ct) in &self.profile.natural.types {
            items.push(completion_item(text, 7, &format!("type ({:?})", ct)));
        }
        for ty in ["Int", "Float", "Bool", "String", "Char", "Unit"] {
            items.push(completion_item(ty, 7, "type"));
        }

        // Builtins (canonical + localized).
        for (text, bid) in &self.profile.natural.functions {
            items.push(completion_item(text, 3, &format!("builtin ({:?})", bid)));
        }
        for b in [
            "print", "println", "input", "len", "range", "int", "float", "str", "bool", "abs",
            "min", "max", "sqrt", "pow", "push", "pop", "get", "contains", "assert",
        ] {
            items.push(completion_item(b, 3, "builtin"));
        }

        // User symbols from the document.
        let file_id = ko_source::FileId::new(0);
        let mut symbols = ko_symbol::SymbolTable::new();
        let (tokens, _) = ko_lexer::tokenize(doc_text, file_id, &self.profile, &mut symbols);
        if let Ok(program) = Parser::new().parse_program(&tokens, &self.profile, &mut symbols) {
            for item in &program.items {
                if let ko_ast::Item::Function(f) = item {
                    let name = symbols.resolve(f.name).to_string();
                    let params: Vec<String> = f
                        .params
                        .iter()
                        .map(|p| symbols.resolve(p.name).to_string())
                        .collect();
                    items.push(completion_item(
                        &name,
                        3,
                        &format!("fn {}({})", name, params.join(", ")),
                    ));
                }
            }
        }

        Value::Array(items)
    }

    /// Hover markdown for a word: builtin → user function → 지역 변수
    /// (선언행 스니펫). 아무 것도 아니면 None(LSP 규약상 null).
    fn hover(&self, text: &str, word: &str) -> Option<String> {
        // Builtins (canonical or localized).
        if let Some(bid) = self.profile.natural.functions.get(word) {
            return Some(format!("**builtin** `{word}` — `{:?}`", bid));
        }
        for (b, desc) in [
            ("print", "writes values to stdout"),
            ("println", "writes values followed by a newline"),
            ("input", "reads a line from stdin"),
            ("len", "length of a string / list / map"),
            (
                "assert",
                "raises a runtime error when the condition is falsy",
            ),
            ("range", "builds an integer range"),
        ] {
            if b == word {
                return Some(format!("**builtin** `{b}` — {desc}"));
            }
        }
        // User functions from any open document.
        for doc in self.docs.values() {
            if let Some(sig) = fn_signature(doc, word, &self.profile) {
                return Some(format!("```ko\n{}\n```\nuser function", sig));
            }
        }
        // Local variable — 선언행(첫 let/for 바인딩)을 보여준다.
        if let Some((line, ch)) = self.declaration_position(text, word) {
            let decl: String = text
                .lines()
                .nth(line)
                .map(|l| l.chars().skip(ch).take(word.chars().count() + 60).collect())
                .unwrap_or_default();
            let decl = decl.trim_end();
            return Some(format!("```ko\n{decl}\n```\nlocal variable"));
        }
        None
    }

    /// Definition location for a user function name or a local variable
    /// (`let`/`for` 바인딩 — declaration_position 재사용). 정의가 없는
    /// 빌트인은 Location을 주지 않는다(LSP 규약: null 허용).
    fn definition(&self, uri: &str, text: &str, word: &str) -> Option<Value> {
        // 함수 정의 우선, 없으면 첫 let/for 바인딩.
        let (line, ch) = find_fn_definition(text, word, &self.profile)
            .or_else(|| self.declaration_position(text, word))?;
        Some(json!({
            "uri": uri,
            "range": {
                "start": { "line": line, "character": ch },
                "end": { "line": line, "character": ch + word.len() },
            }
        }))
    }

    /// Top-level function symbols for the outline view.
    fn document_symbols(&self, text: &str) -> Vec<Value> {
        let file_id = ko_source::FileId::new(0);
        let mut symbols = ko_symbol::SymbolTable::new();
        let (tokens, _) = ko_lexer::tokenize(text, file_id, &self.profile, &mut symbols);
        let mut out = Vec::new();
        if let Ok(program) = Parser::new().parse_program(&tokens, &self.profile, &mut symbols) {
            for item in &program.items {
                if let ko_ast::Item::Function(f) = item {
                    let name = symbols.resolve(f.name).to_string();
                    if let Some((line, ch)) = find_fn_definition(text, &name, &self.profile) {
                        out.push(json!({
                            "name": name,
                            "kind": 12, // Function
                            "range": {
                                "start": { "line": line, "character": ch },
                                "end": { "line": line, "character": ch + name.len() },
                            },
                            "location": {
                                "uri": "",
                                "range": {
                                    "start": { "line": line, "character": ch },
                                    "end": { "line": line, "character": ch + name.len() },
                                }
                            }
                        }));
                    }
                }
            }
        }
        out
    }

    // =====================================================================
    // textDocument/references — find all usages of the symbol at position
    // =====================================================================

    fn references(
        &self,
        uri: &str,
        text: &str,
        line: usize,
        ch: usize,
        include_declaration: bool,
    ) -> Vec<Value> {
        let Some(word) = word_at(text, line, ch) else {
            return vec![];
        };
        let def = self.declaration_position(text, &word);
        identifier_occurrences(text, &word)
            .into_iter()
            .filter(|(l, c, _)| {
                include_declaration || def.map_or(true, |(dl, dc)| *l != dl || *c != dc)
            })
            .map(|(l, c, len)| {
                json!({
                    "uri": uri,
                    "range": {
                        "start": { "line": l, "character": c },
                        "end": { "line": l, "character": c + len },
                    },
                })
            })
            .collect()
    }

    /// Byte-position of the declaration of `word` in `text`: a `fn <word>`
    /// definition or the first `let <word>` / `for <word> in` binding.
    fn declaration_position(&self, text: &str, word: &str) -> Option<(usize, usize)> {
        // Function declaration?
        if find_fn_definition(text, word, &self.profile).is_some() {
            return find_fn_definition(text, word, &self.profile);
        }
        // First `let <word>` binding.
        let kw = self.profile.natural.keywords.get("let").cloned();
        let let_kws: Vec<&str> = self
            .profile
            .natural
            .keywords
            .iter()
            .filter(|(_, id)| **id == ko_token::KeywordId::LET)
            .map(|(k, _)| k.as_str())
            .chain(std::iter::once("let"))
            .collect();
        let _ = kw;
        for (l, line_text) in text.lines().enumerate() {
            for kw_text in &let_kws {
                let pat = format!("{} {}", kw_text, word);
                if let Some(c) = line_text.find(&pat) {
                    return Some((l, c));
                }
            }
        }
        None
    }

    // =====================================================================
    // textDocument/rename — rename all occurrences, return WorkspaceEdit
    // =====================================================================

    fn rename(&self, uri: &str, text: &str, line: usize, ch: usize, new_name: &str) -> Value {
        let Some(word) = word_at(text, line, ch) else {
            return json!({ "changes": {} });
        };
        // 새 식별자 유효성 검사. 이전 구현은 `i > 0` 항이 항상 true를
        // 반환해 두 번째 글자부터 전혀 검사하지 않았고, 첫 글자도
        // is_alphanumeric이 숫자를 통과시켜 "1bad name" 같은 부정한
        // 식별자가 rename으로 승인되는 버그가 있었다. 식별자 규칙
        // (첫 글자 = 알파벳/밑줄, 이후 = 알파벳/숫자/밑줄)을 정확히 검사.
        let chars: Vec<char> = new_name.chars().collect();
        let valid = !chars.is_empty()
            && (chars[0].is_alphabetic() || chars[0] == '_')
            && chars
                .iter()
                .skip(1)
                .all(|c| c.is_alphanumeric() || *c == '_');
        if !valid {
            return json!({ "changes": {} });
        }
        let edits: Vec<Value> = identifier_occurrences(text, &word)
            .into_iter()
            .map(|(l, c, len)| {
                json!({
                    "range": {
                        "start": { "line": l, "character": c },
                        "end": { "line": l, "character": c + len },
                    },
                    "newText": new_name,
                })
            })
            .collect();
        json!({ "changes": { uri: edits } })
    }

    // =====================================================================
    // textDocument/formatting — delegate to ko-fmt
    // =====================================================================

    fn formatting(&self, text: &str, tab_size: usize, insert_spaces: bool) -> Vec<Value> {
        let mut symbols = ko_symbol::SymbolTable::new();
        let file_id = ko_source::FileId::new(0);
        let (tokens, _) = ko_lexer::tokenize(text, file_id, &self.profile, &mut symbols);
        let Ok(program) = Parser::new().parse_program(&tokens, &self.profile, &mut symbols) else {
            return vec![]; // cannot format a non-parsing document
        };
        let fmt = ko_fmt::Formatter::from_profile(&self.profile, &symbols);
        let mut cfg = ko_fmt::FmtConfig::default();
        cfg.profile = self.profile.syntax.clone();
        if !insert_spaces {
            cfg.indent = ko_fmt::IndentStyle::Tabs;
        } else {
            cfg.indent = ko_fmt::IndentStyle::Spaces(tab_size.max(1));
        }
        let _ = &fmt;
        let fmt = ko_fmt::Formatter::new(cfg, &symbols);
        let formatted = fmt.format(&program);
        if formatted == text {
            return vec![]; // already formatted
        }
        let (last_line, last_char) = end_position(text);
        vec![json!({
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": last_line, "character": last_char },
            },
            "newText": formatted,
        })]
    }

    // =====================================================================
    // textDocument/codeAction — quickfix for known diagnostics
    // =====================================================================

    /// Quickfix: unused variable -> rename to `_name` (the KO convention for
    /// intentionally unused bindings).
    fn code_actions(&self, uri: &str, text: &str) -> Vec<Value> {
        let mut actions = Vec::new();
        for (l, c, name) in declared_let_names(text) {
            // Count whole-word occurrences other than the declaration.
            let other_uses = identifier_occurrences(text, &name)
                .into_iter()
                .filter(|(ol, oc, _)| !(*ol == l && *oc == c))
                .count();
            if other_uses == 0 && !name.starts_with('_') {
                let new_name = format!("_{}", name);
                actions.push(json!({
                    "title": format!("Mark '{}' as intentionally unused (rename to '{}')", name, new_name),
                    "kind": "quickfix",
                    "diagnostics": [{
                        "range": {
                            "start": { "line": l, "character": c },
                            "end": { "line": l, "character": c + name.len() },
                        },
                        "severity": 2,
                        "source": "ko-lsp",
                        "message": format!("unused variable '{}'", name),
                    }],
                    "edit": {
                        "changes": {
                            uri: [{
                                "range": {
                                    "start": { "line": l, "character": c },
                                    "end": { "line": l, "character": c + name.len() },
                                },
                                "newText": new_name,
                            }]
                        }
                    },
                }));
            }
        }
        actions
    }

    // =====================================================================
    // textDocument/semanticTokens — token stream mapped to LSP token types
    // =====================================================================

    fn semantic_tokens(&self, text: &str) -> Value {
        let chars: Vec<char> = text.chars().collect();
        let is_word_start = |c: char| c.is_alphabetic() || c == '_';
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let keywords = &self.profile.natural.keywords;
        let canonical_keywords: &[&str] = &[
            "fn", "let", "const", "return", "if", "else", "while", "for", "loop", "in", "match",
            "true", "false", "break", "continue", "struct", "enum", "trait", "impl", "use", "as",
            "pub", "mod", "extern", "type", "self", "and", "or", "not", "when", "mut", "static",
            "try", "catch", "throw", "async", "await", "yield",
        ];
        let types = &self.profile.natural.types;
        let canonical_types: &[&str] = &[
            "Int", "Int8", "Int16", "Int32", "Int64", "Float", "Float32", "Float64", "Bool",
            "String", "Char", "Unit", "UInt", "UInt8", "UInt16", "UInt32", "UInt64",
        ];
        let builtins = &self.profile.natural.functions;

        let mut tokens: Vec<(u32, u32, u32, u32)> = Vec::new(); // (line, char, len, type)
        let mut line = 0u32;
        let mut col = 0u32;
        let mut i = 0usize;
        while i < chars.len() {
            let c = chars[i];
            if c == '\n' {
                line += 1;
                col = 0;
                i += 1;
                continue;
            }
            if is_word_start(c) {
                let start = i;
                while i < chars.len() && is_word(chars[i]) {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                let kind = if keywords.contains_key(&word)
                    || canonical_keywords.contains(&word.as_str())
                {
                    TOK_KEYWORD
                } else if types.contains_key(&word) || canonical_types.contains(&word.as_str()) {
                    TOK_TYPE
                } else if builtins.contains_key(&word) {
                    TOK_FUNCTION
                } else if self.profile.natural.functions.values().any(|_| false) {
                    TOK_VARIABLE
                } else {
                    // `name(` => function-like call.
                    let next_nonws = chars[i..].iter().find(|c| !c.is_whitespace()).copied();
                    if next_nonws == Some('(') {
                        TOK_FUNCTION
                    } else {
                        TOK_VARIABLE
                    }
                };
                tokens.push((line, col, (i - start) as u32, kind));
                col += (i - start) as u32;
                continue;
            }
            if c.is_ascii_digit() {
                let start = i;
                while i < chars.len()
                    && (chars[i].is_ascii_digit() || chars[i] == '_' || chars[i] == '.')
                {
                    i += 1;
                }
                tokens.push((line, col, (i - start) as u32, TOK_NUMBER));
                col += (i - start) as u32;
                continue;
            }
            if c == '"' || c == '\'' {
                let quote = c;
                let start = i;
                i += 1;
                while i < chars.len() && chars[i] != quote {
                    if chars[i] == '\\' {
                        i += 1;
                    }
                    if i < chars.len() && chars[i] != '\n' {
                        i += 1;
                    }
                }
                if i < chars.len() {
                    i += 1; // closing quote
                }
                tokens.push((line, col, (i - start) as u32, TOK_STRING));
                col += (i - start) as u32;
                continue;
            }
            if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
                let start = i;
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                tokens.push((line, col, (i - start) as u32, TOK_COMMENT));
                col += (i - start) as u32;
                continue;
            }
            // 구두점(괄호/중괄호/대괄호/쉼표/세미콜론)도 토큰으로 방출한다.
            // 닫는 중괄호만 있는 줄이 토큰 없이 누락되면 델타 인코딩을
            // 역재구성했을 때 토큰 범위가 문서 끝까지 닿지 않는 문제가
            // 생긴다. legend에 punctuation 항목이 없으므로 operator로 분류.
            if "(){}[],;".contains(c) {
                i += 1;
                tokens.push((line, col, 1, TOK_OPERATOR));
                col += 1;
                continue;
            }
            if "+-*/%=<>&|^!~?:.".contains(c) {
                let start = i;
                while i < chars.len() && "+-*/%=<>&|^!~?".contains(chars[i]) {
                    i += 1;
                }
                if i == start {
                    i += 1; // ':' or '.' singles
                }
                tokens.push((line, col, (i - start) as u32, TOK_OPERATOR));
                col += (i - start) as u32;
                continue;
            }
            i += 1;
            col += 1;
        }

        // Delta-encode per LSP spec.
        let mut data: Vec<u32> = Vec::with_capacity(tokens.len() * 5);
        let mut prev_line = 0u32;
        let mut prev_col = 0u32;
        for (l, c, len, kind) in tokens {
            let dl = l - prev_line;
            let dc = if dl == 0 { c - prev_col } else { c };
            data.extend([dl, dc, len, kind, 0]);
            prev_line = l;
            prev_col = c;
        }
        json!({ "data": data })
    }

    // =====================================================================
    // textDocument/signatureHelp — signature of the enclosing call
    // =====================================================================

    fn signature_help(&self, text: &str, line: usize, ch: usize) -> Option<Value> {
        // Offset of cursor (char-based, consistent with word_at).
        let mut offset = 0usize;
        for (l, line_text) in text.lines().enumerate() {
            if l == line {
                offset += ch.min(line_text.chars().count());
                break;
            }
            offset += line_text.chars().count() + 1;
        }
        let chars: Vec<char> = text.chars().collect();
        if offset > chars.len() {
            return None;
        }
        // Walk backwards counting paren depth; find innermost unclosed '('.
        let mut depth = 0i32;
        let mut open_pos: Option<usize> = None;
        let mut i = offset;
        while i > 0 {
            i -= 1;
            match chars[i] {
                ')' => depth += 1,
                '(' => {
                    if depth == 0 {
                        open_pos = Some(i);
                        break;
                    }
                    depth -= 1;
                }
                _ => {}
            }
        }
        let open = open_pos?;
        // Identifier before the open paren.
        let mut j = open;
        while j > 0 && chars[j - 1].is_whitespace() {
            j -= 1;
        }
        let end = j;
        while j > 0 && (chars[j - 1].is_alphanumeric() || chars[j - 1] == '_') {
            j -= 1;
        }
        if j == end {
            return None;
        }
        let callee: String = chars[j..end].iter().collect();
        // Active parameter: commas at depth 0 between open and cursor.
        let mut active = 0u32;
        let mut d = 0i32;
        let mut k = open + 1;
        while k < offset.min(chars.len()) {
            match chars[k] {
                '(' | '[' | '{' => d += 1,
                ')' | ']' | '}' => d -= 1,
                ',' if d == 0 => active += 1,
                _ => {}
            }
            k += 1;
        }
        // Signature: builtin or user function. 현재 문서 텍스트를 함께
        // 전달한다 — 서버 docs에 등록되기 전 상태(직접 호출·테스트)에서도
        // 사용자 함수 시그니처를 찾을 수 있어야 하기 때문.
        let label = self.signature_label(&callee, text)?;
        Some(json!({
            "signatures": [{ "label": label, "parameters": [] }],
            "activeSignature": 0,
            "activeParameter": active,
        }))
    }

    fn signature_label(&self, name: &str, current_text: &str) -> Option<String> {
        if self.profile.natural.functions.contains_key(name) {
            let desc = builtin_descriptions()
                .iter()
                .find(|(b, _)| *b == name)
                .map(|(_, d)| *d)
                .unwrap_or("builtin");
            return Some(format!("{}(...) — {}", name, desc));
        }
        for (b, _) in builtin_descriptions() {
            if *b == name {
                return Some(format!("{}(...) — builtin", name));
            }
        }
        // 사용자 함수 시그니처: 현재 문서를 먼저 조회하고, 없으면 다른
        // 열린 문서를 순회한다.
        for doc in std::iter::once(current_text).chain(self.docs.values().map(|s| s.as_str())) {
            if let Some(sig) = fn_signature(doc, name, &self.profile) {
                return Some(sig);
            }
        }
        None
    }
}

fn completion_item(label: &str, kind: u64, detail: &str) -> Value {
    json!({ "label": label, "kind": kind, "detail": detail })
}

fn diag_range(start: u32, end: u32) -> Value {
    json!({
        "start": { "line": 0, "character": start },
        "end": { "line": 0, "character": end.max(start + 1) },
    })
}

fn builtin_canonical(id: ko_udl::BuiltinId) -> Option<&'static str> {
    Some(match id {
        ko_udl::BuiltinId::Print => "print",
        ko_udl::BuiltinId::Println => "println",
        ko_udl::BuiltinId::Input => "input",
        ko_udl::BuiltinId::Len => "len",
        _ => return None,
    })
}

fn canonical_type_id(ct: ko_udl::CanonicalType) -> Option<ko_type::TypeId> {
    Some(match ct {
        ko_udl::CanonicalType::Unit => ko_type::TypeId::UNIT,
        ko_udl::CanonicalType::Bool => ko_type::TypeId::BOOL,
        ko_udl::CanonicalType::Int64 => ko_type::TypeId::INT64,
        ko_udl::CanonicalType::Float64 => ko_type::TypeId::FLOAT64,
        ko_udl::CanonicalType::Char => ko_type::TypeId::CHAR,
        ko_udl::CanonicalType::String => ko_type::TypeId::STRING,
        _ => return None,
    })
}

/// Extract the identifier under a 0-based line/character position.
fn word_at(text: &str, line: usize, ch: usize) -> Option<String> {
    let line_text = text.lines().nth(line)?;
    let bytes: Vec<char> = line_text.chars().collect();
    if ch > bytes.len() {
        return None;
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut start = ch.min(bytes.len().saturating_sub(1));
    while start > 0 && is_word(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = ch.min(bytes.len());
    while end < bytes.len() && is_word(bytes[end]) {
        end += 1;
    }
    if start >= end {
        return None;
    }
    Some(bytes[start..end].iter().collect())
}

/// Find `fn <name>` (in any profile's function keyword) in the text.
fn find_fn_definition(text: &str, name: &str, profile: &LanguageProfile) -> Option<(usize, usize)> {
    let fn_keywords: Vec<&String> = profile
        .natural
        .keywords
        .iter()
        .filter(|(_, id)| **id == ko_token::KeywordId::FUNCTION)
        .map(|(k, _)| k)
        .collect();
    for (i, line) in text.lines().enumerate() {
        for kw in &fn_keywords {
            let pat = format!("{} {}", kw, name);
            if let Some(ch) = line.find(&pat) {
                return Some((i, ch + kw.len() + 1));
            }
        }
    }
    None
}

/// All whole-word occurrences of `word` in `text` as
/// (line, char_col, word_len). Positions are 0-based char columns — the
/// same convention `word_at` uses (UTF-16 exactness for astral planes is
/// approximated by scalar counts).
fn identifier_occurrences(text: &str, word: &str) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    for (l, line_text) in text.lines().enumerate() {
        let chars: Vec<char> = line_text.chars().collect();
        let wchars: Vec<char> = word.chars().collect();
        let mut i = 0usize;
        while i + wchars.len() <= chars.len() {
            if chars[i..i + wchars.len()] == wchars[..]
                && (i == 0 || !is_word(chars[i - 1]))
                && (i + wchars.len() == chars.len() || !is_word(chars[i + wchars.len()]))
            {
                out.push((l, i, wchars.len()));
                i += wchars.len();
            } else {
                i += 1;
            }
        }
    }
    out
}

/// (line, char) of every `let <name>` declaration in the text.
fn declared_let_names(text: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    for (l, line_text) in text.lines().enumerate() {
        let chars: Vec<char> = line_text.chars().collect();
        for i in 0..chars.len() {
            if chars[i] != ' ' {
                continue;
            }
            // `let <name>` — the token before the space is `let` (or any
            // localized let keyword; we check the letters before).
            if i >= 3 && chars[i - 3..i] == ['l', 'e', 't'] && (i == 3 || !is_word(chars[i - 4])) {
                let mut j = i + 1;
                while j < chars.len() && chars[j] == ' ' {
                    j += 1;
                }
                let start = j;
                while j < chars.len() && is_word(chars[j]) {
                    j += 1;
                }
                if j > start {
                    out.push((l, start, chars[start..j].iter().collect()));
                }
            }
        }
    }
    out
}

/// (line, char) of the position just past the last character of `text`.
fn end_position(text: &str) -> (usize, usize) {
    let mut line = 0usize;
    let mut last_line_len = 0usize;
    for (l, line_text) in text.lines().enumerate() {
        line = l;
        last_line_len = line_text.chars().count();
    }
    (line, last_line_len)
}

/// (name, description) pairs for builtin signature help.
fn builtin_descriptions() -> &'static [(&'static str, &'static str)] {
    &[
        ("print", "writes values to stdout"),
        ("println", "writes values followed by a newline"),
        ("input", "reads a line from stdin"),
        ("len", "length of a string / list / map"),
        ("range", "builds an integer range (start, end)"),
        ("int", "converts to Int"),
        ("float", "converts to Float"),
        ("str", "converts to String"),
        ("bool", "converts to Bool"),
        ("abs", "absolute value"),
        ("min", "minimum of two values"),
        ("max", "maximum of two values"),
        ("sqrt", "square root"),
        ("pow", "first value raised to the second"),
        ("push", "appends a value to a list"),
        ("pop", "removes and returns the last element"),
        ("get", "index/key lookup"),
        ("contains", "membership test"),
        (
            "assert",
            "raises a runtime error when the condition is falsy",
        ),
    ]
}

/// Reconstruct a function signature line for hover.
fn fn_signature(text: &str, name: &str, profile: &LanguageProfile) -> Option<String> {
    let file_id = ko_source::FileId::new(0);
    let mut symbols = ko_symbol::SymbolTable::new();
    let (tokens, _) = ko_lexer::tokenize(text, file_id, profile, &mut symbols);
    let program = Parser::new()
        .parse_program(&tokens, profile, &mut symbols)
        .ok()?;
    for item in &program.items {
        if let ko_ast::Item::Function(f) = item {
            if symbols.resolve(f.name) == name {
                let params: Vec<String> = f
                    .params
                    .iter()
                    .map(|p| {
                        let ty = match p.ty.as_ref() {
                            ko_ast::Type::Named(s) if *s != ko_symbol::SymbolId::INVALID => {
                                format!(": {}", symbols.resolve(*s))
                            }
                            _ => String::new(),
                        };
                        format!("{}{}", symbols.resolve(p.name), ty)
                    })
                    .collect();
                let ret = f
                    .return_type
                    .as_ref()
                    .map(|t| {
                        let ty_name = match t.as_ref() {
                            ko_ast::Type::Named(s) => symbols.resolve(*s).to_string(),
                            other => format!("{:?}", other),
                        };
                        format!(" -> {}", ty_name)
                    })
                    .unwrap_or_default();
                return Some(format!("fn {}({}){}", name, params.join(", "), ret));
            }
        }
    }
    None
}

// ---------- JSON-RPC framing ----------

fn read_message<R: BufRead>(reader: &mut R) -> io::Result<String> {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "stdin closed"));
        }
        let line = line.trim_end();
        if line.is_empty() {
            break; // end of headers
        }
        if let Some(rest) = line
            .strip_prefix("Content-Length:")
            .or_else(|| line.strip_prefix("content-length:"))
        {
            content_length = rest.trim().parse::<usize>().ok();
        }
    }
    let len = content_length.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length header")
    })?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    String::from_utf8(buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn write_all_stdout(bytes: &[u8]) {
    let stdout = io::stdout();
    let mut lock = stdout.lock();
    let _ = lock.write_all(bytes);
    let _ = lock.flush();
}

fn send_response(id: Value, result: Value) {
    let body = json!({ "jsonrpc": "2.0", "id": id, "result": result });
    send_body(&body);
}

fn send_notification(method: &str, params: Value) {
    let body = json!({ "jsonrpc": "2.0", "method": method, "params": params });
    send_body(&body);
}

fn send_body(body: &Value) {
    let payload = body.to_string();
    let frame = format!("Content-Length: {}\r\n\r\n{}", payload.len(), payload);
    write_all_stdout(frame.as_bytes());
}

// ----------------------------------------------------------------------
// Unit tests: feature handlers called directly with JSON payloads
// ----------------------------------------------------------------------

#[cfg(test)]
mod feature_tests {
    use super::*;
    use ko_udl::LanguageProfile;

    fn server() -> LspServer {
        LspServer::new(LanguageProfile::english_rust())
    }

    const FIB_DOC: &str = "fn fib(n: Int) -> Int {\n    if n <= 1 {\n        return n;\n    }\n    return fib(n - 1) + fib(n - 2);\n}\n\nfn main() -> Int {\n    print(fib(10));\n    return 0;\n}\n";

    #[test]
    fn references_finds_all_usages() {
        let s = server();
        // Cursor on `fib` in `print(fib(10))` (line 8, char 10).
        let refs = s.references("file:///fib.ko", FIB_DOC, 8, 10, true);
        // fib 등장 위치 4곳: 0행 선언, 4행 fib(n-1)·fib(n-2), 8행 fib(10).
        // includeDeclaration=true이므로 선언 포함 총 4건.
        assert_eq!(
            refs.len(),
            4,
            "fib decl + fib(n-1) + fib(n-2) + fib(10): {refs:?}"
        );
        // fib appears at: line 0 decl, line 4 twice, line 8 once => 4 with decl.
    }

    #[test]
    fn references_exclude_declaration() {
        let s = server();
        let refs = s.references("file:///fib.ko", FIB_DOC, 8, 10, false);
        assert_eq!(refs.len(), 3, "refs without declaration: {refs:?}");
    }

    #[test]
    fn references_local_variable() {
        let doc = "fn main() {\n    let x = 1;\n    let y = x + 1;\n    print(x);\n}\n";
        let s = server();
        // 커서는 3행 `print(x);`의 x 위(문자 10). 문자 9는 '('라서
        // word_at이 "print"를 반환해 x 참조가 아니라 print 참조를 찾게 된다.
        let refs = s.references("file:///t.ko", doc, 3, 10, true);
        assert_eq!(refs.len(), 3, "x decl + x in y + x in print: {refs:?}");
    }

    #[test]
    fn rename_produces_workspace_edit() {
        let s = server();
        let edit = s.rename("file:///fib.ko", FIB_DOC, 8, 10, "fibonacci");
        let changes = edit
            .get("changes")
            .and_then(|c| c.get("file:///fib.ko"))
            .cloned();
        let edits = changes
            .and_then(|c| c.as_array().cloned())
            .unwrap_or_default();
        assert_eq!(edits.len(), 4, "rename edits: {edit}");
        for e in &edits {
            assert_eq!(e.get("newText").and_then(|t| t.as_str()), Some("fibonacci"));
        }
    }

    #[test]
    fn rename_rejects_invalid_name() {
        let s = server();
        let edit = s.rename("file:///fib.ko", FIB_DOC, 8, 10, "1bad name");
        assert_eq!(
            edit.get("changes")
                .and_then(|c| c.as_object())
                .map(|o| o.len()),
            Some(0)
        );
    }

    #[test]
    fn formatting_delegates_to_ko_fmt() {
        let s = server();
        let messy = "fn   main( ){let  x=1 ;print( x );return x;}";
        let edits = s.formatting(messy, 4, true);
        assert_eq!(edits.len(), 1);
        let new_text = edits[0].get("newText").and_then(|t| t.as_str()).unwrap();
        assert!(new_text.contains("fn main() {"), "formatted: {new_text}");
        assert!(new_text.contains("    let x = 1;"));
        assert!(new_text.contains("    print(x);"));
    }

    #[test]
    fn formatting_noop_returns_empty() {
        let s = server();
        let neat = "fn main() {\n    print(1);\n}\n";
        let edits = s.formatting(neat, 4, true);
        assert!(
            edits.is_empty(),
            "already-formatted doc should produce no edits: {edits:?}"
        );
    }

    #[test]
    fn code_action_prefixes_unused_variable() {
        let s = server();
        let doc = "fn main() {\n    let unused_var = 5;\n    print(1);\n}\n";
        let actions = s.code_actions("file:///t.ko", doc);
        assert_eq!(actions.len(), 1, "actions: {actions:?}");
        let a = &actions[0];
        assert_eq!(a.get("kind").and_then(|k| k.as_str()), Some("quickfix"));
        assert!(a
            .get("title")
            .and_then(|t| t.as_str())
            .unwrap()
            .contains("_unused_var"));
        // JSON Pointer는 "/"를 키 구분자로 해석하므로 "file:///t.ko" 같은
        // URI 키를 pointer 경로로 조회할 수 없다 — get 체인으로 직접 내려간다.
        let edit = a
            .get("edit")
            .and_then(|e| e.get("changes"))
            .and_then(|c| c.get("file:///t.ko"))
            .and_then(|e| e.as_array())
            .cloned()
            .unwrap_or_default();
        assert_eq!(edit.len(), 1);
        assert_eq!(
            edit[0].get("newText").and_then(|t| t.as_str()),
            Some("_unused_var")
        );
    }

    #[test]
    fn code_action_skips_used_variables() {
        let s = server();
        let doc = "fn main() {\n    let used = 5;\n    print(used);\n}\n";
        let actions = s.code_actions("file:///t.ko", doc);
        assert!(
            actions.is_empty(),
            "used variable must not trigger a fix: {actions:?}"
        );
    }

    #[test]
    fn semantic_tokens_classify_token_kinds() {
        let s = server();
        let doc = "fn main() {\n    let x: Int = 10;\n    print(\"hi\");\n}\n";
        let v = s.semantic_tokens(doc);
        let data = v
            .get("data")
            .and_then(|d| d.as_array())
            .cloned()
            .unwrap_or_default();
        assert!(!data.is_empty());
        // data is groups of 5: [deltaLine, deltaStart, length, type, modifiers]
        assert_eq!(data.len() % 5, 0);
        // First token: `fn` keyword.
        assert_eq!(data[0].as_u64(), Some(0)); // line delta
        assert_eq!(data[3].as_u64(), Some(TOK_KEYWORD as u64));
        // Scan for the Int type token, the number, the string.
        let mut kinds = Vec::new();
        for chunk in data.chunks(5) {
            kinds.push(chunk[3].as_u64().unwrap_or(u64::MAX));
        }
        assert!(kinds.contains(&(TOK_TYPE as u64)), "kinds: {kinds:?}");
        assert!(kinds.contains(&(TOK_NUMBER as u64)), "kinds: {kinds:?}");
        assert!(kinds.contains(&(TOK_STRING as u64)), "kinds: {kinds:?}");
        assert!(
            kinds.contains(&(TOK_FUNCTION as u64)),
            "print call: {kinds:?}"
        );
    }

    #[test]
    fn semantic_tokens_delta_encoding() {
        let s = server();
        let doc = "fn a() {\n    let b = 1;\n}\n";
        let v = s.semantic_tokens(doc);
        let data = v
            .get("data")
            .and_then(|d| d.as_array())
            .cloned()
            .unwrap_or_default();
        // Reconstruct absolute positions from deltas and check monotonicity.
        let mut line = 0u64;
        let mut _col = 0u64;
        for chunk in data.chunks(5) {
            let dl = chunk[0].as_u64().unwrap();
            let dc = chunk[1].as_u64().unwrap();
            if dl == 0 {
                _col += dc;
            } else {
                line += dl;
                _col = dc;
            }
        }
        assert!(line >= 2, "tokens must span past line 2");
    }

    #[test]
    fn signature_help_user_function() {
        let s = server();
        let doc = "fn add(a: Int, b: Int) -> Int {\n    return a + b;\n}\n\nfn main() {\n    let r = add(1, 2);\n}\n";
        // LSP 위치는 문자 사이를 가리킨다: `add(` 바로 뒤는 문자 16이고,
        // 이때 역방향 스캔이 여는 괄호(chars[15])를 검사한다. 문자 15(괄호
        // 위)는 아직 괄호가 열리기 전이므로 시그니처 대상이 아니다.
        let help = s.signature_help(doc, 5, 16);
        assert!(help.is_some(), "expected signature help inside add( call");
        let v = help.unwrap();
        let sigs = v
            .get("signatures")
            .and_then(|s| s.as_array())
            .cloned()
            .unwrap_or_default();
        assert_eq!(sigs.len(), 1);
        assert!(sigs[0]
            .get("label")
            .and_then(|l| l.as_str())
            .unwrap()
            .starts_with("fn add("));
        assert_eq!(v.get("activeParameter").and_then(|p| p.as_u64()), Some(0));
    }

    #[test]
    fn signature_help_active_parameter_advances() {
        let s = server();
        let doc = "fn add(a: Int, b: Int) -> Int {\n    return a + b;\n}\n\nfn main() {\n    let r = add(1, 2);\n}\n";
        // LSP 위치는 문자 사이를 가리킨다: 문자 17은 콤마 '앞'이므로
        // activeParameter 0, 콤마 '뒤'(문자 18)부터 파라미터 1이 활성화된다.
        let help = s.signature_help(doc, 5, 18);
        let v = help.expect("signature help");
        assert_eq!(v.get("activeParameter").and_then(|p| p.as_u64()), Some(1));
    }

    #[test]
    fn signature_help_builtin() {
        let s = server();
        let doc = "fn main() {\n    print(\"x\");\n}\n";
        let help = s.signature_help(doc, 1, 10);
        let v = help.expect("builtin signature");
        let label = v
            .pointer("/signatures/0/label")
            .and_then(|l| l.as_str())
            .unwrap()
            .to_string();
        assert!(label.contains("print"), "label: {label}");
    }

    #[test]
    fn signature_help_outside_call_returns_none() {
        let s = server();
        let doc = "fn main() {\n    let x = 1;\n}\n";
        assert!(s.signature_help(doc, 1, 4).is_none());
    }

    #[test]
    fn initialize_advertises_new_capabilities() {
        let mut s = server();
        let result = s.handle(
            "initialize",
            &json!({ "processId": 1, "rootUri": "file:///", "capabilities": {} }),
        );
        let caps = result
            .expect("initialize result")
            .get("capabilities")
            .cloned()
            .unwrap();
        for key in [
            "referencesProvider",
            "renameProvider",
            "documentFormattingProvider",
            "codeActionProvider",
            "semanticTokensProvider",
            "signatureHelpProvider",
        ] {
            assert!(caps.get(key).is_some(), "missing capability {key}");
        }
    }

    #[test]
    fn dispatch_references_over_jsonrpc_payload() {
        let mut s = server();
        s.handle(
            "textDocument/didOpen",
            &json!({ "textDocument": { "uri": "file:///fib.ko", "languageId": "ko", "version": 1, "text": FIB_DOC } }),
        );
        let result = s.handle(
            "textDocument/references",
            &json!({
                "textDocument": { "uri": "file:///fib.ko" },
                "position": { "line": 8, "character": 10 },
                "context": { "includeDeclaration": true }
            }),
        );
        let refs = result
            .and_then(|r| r.as_array().cloned())
            .unwrap_or_default();
        assert!(!refs.is_empty(), "dispatch must return references");
    }

    /// T2.4: hover가 지역 변수의 선언행 스니펫을 보여준다.
    #[test]
    fn hover_shows_local_variable_declaration() {
        let mut s = server();
        let doc = json!({ "textDocument": { "uri": "file:///vars.ko", "languageId": "ko", "version": 1,
            "text": "fn main() -> Int {\n    let count = 42;\n    print(count);\n    return 0;\n}\n" } });
        s.handle("textDocument/didOpen", &doc);
        // line 2의 `count`(사용처) 위에서 hover.
        let params = json!({
            "textDocument": { "uri": "file:///vars.ko" },
            "position": { "line": 2, "character": 10 }
        });
        let result = s.handle("textDocument/hover", &params);
        let md = result
            .and_then(|r| {
                r.pointer("/contents/value")
                    .and_then(|v| v.as_str())
                    .map(String::from)
            })
            .unwrap_or_default();
        assert!(
            md.contains("let count") && md.contains("local variable"),
            "expected local variable hover, got: {md}"
        );
    }

    /// T2.4: definition이 지역 변수의 let 위치로 점프한다.
    #[test]
    fn definition_jumps_to_local_variable_let() {
        let mut s = server();
        let doc = json!({ "textDocument": { "uri": "file:///vars.ko", "languageId": "ko", "version": 1,
            "text": "fn main() -> Int {\n    let count = 42;\n    print(count);\n    return 0;\n}\n" } });
        s.handle("textDocument/didOpen", &doc);
        let params = json!({
            "textDocument": { "uri": "file:///vars.ko" },
            "position": { "line": 2, "character": 10 }
        });
        let result = s.handle("textDocument/definition", &params);
        let loc = result
            .and_then(|r| r.as_array().cloned())
            .and_then(|a| a.into_iter().next())
            .unwrap_or(json!(null));
        assert_eq!(
            loc.pointer("/range/start/line").and_then(|l| l.as_u64()),
            Some(1),
            "definition must point at the `let` line: {loc}"
        );
        assert_eq!(
            loc.pointer("/uri").and_then(|u| u.as_str()),
            Some("file:///vars.ko")
        );
    }

    /// T2.4: 정의가 없는 식별자의 definition은 null(빈 배열 없음) — LSP 규약상
    /// 결과 없음을 허용한다.
    #[test]
    fn definition_of_unknown_word_returns_none() {
        let mut s = server();
        let doc = json!({ "textDocument": { "uri": "file:///vars.ko", "languageId": "ko", "version": 1,
            "text": "fn main() -> Int {\n    return 0;\n}\n" } });
        s.handle("textDocument/didOpen", &doc);
        let params = json!({
            "textDocument": { "uri": "file:///vars.ko" },
            "position": { "line": 1, "character": 10 }
        });
        let result = s.handle("textDocument/definition", &params);
        assert!(
            result.is_none(),
            "unknown word must yield no definition: {result:?}"
        );
    }
}
