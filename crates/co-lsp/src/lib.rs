//! Co lang Language Server (LSP 3.17 over stdio).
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

use co_parser::Parser;
use co_udl::LanguageProfile;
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
    /// initialize의 rootUri — workspace/symbol 스캔 범위.
    workspace_root: Option<std::path::PathBuf>,
}

impl LspServer {
    pub fn new(profile: LanguageProfile) -> Self {
        Self {
            profile,
            docs: HashMap::new(),
            workspace_root: None,
        }
    }

    /// Run the server loop over stdin/stdout until `exit`.
    pub fn run_stdio(&mut self) -> io::Result<()> {
        let stdin = io::stdin();
        let mut reader = stdin.lock();
        while let Ok(msg) = read_message(&mut reader) {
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
            "initialize" => {
                // workspace/symbol 스캔 루트 — file:// URI를 경로로 변환.
                self.workspace_root = params
                    .pointer("/rootUri")
                    .or_else(|| params.pointer("/workspaceFolders/0/uri"))
                    .and_then(|u| u.as_str())
                    .and_then(uri_to_path);
                Some(json!({
                "capabilities": {
                    "textDocumentSync": { "openClose": true, "change": 2 }, // incremental
                    "completionProvider": { "triggerCharacters": ["."] },
                    "hoverProvider": true,
                    "definitionProvider": true,
                    "documentSymbolProvider": true,
                    "workspaceSymbolProvider": true,
                    "referencesProvider": true,
                    "documentHighlightProvider": true,
                    "renameProvider": { "prepareProvider": true },
                    "documentFormattingProvider": true,
                    "foldingRangeProvider": true,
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
                "serverInfo": { "name": "co-lsp", "version": env!("CARGO_PKG_VERSION") },
                }))
            }
            "initialized" => None,
            "workspace/symbol" => {
                let query = params
                    .get("query")
                    .and_then(|q| q.as_str())
                    .unwrap_or("")
                    .to_string();
                Some(Value::Array(self.workspace_symbols(&query)))
            }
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
                    let mut text = self.docs.remove(uri).unwrap_or_default();
                    apply_document_changes(&mut text, changes);
                    self.publish_diagnostics(uri, &text);
                    self.docs.insert(uri.to_string(), text);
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
            "textDocument/documentHighlight" => {
                let line = params
                    .pointer("/position/line")
                    .and_then(|l| l.as_u64())
                    .unwrap_or(0) as usize;
                let ch = params
                    .pointer("/position/character")
                    .and_then(|c| c.as_u64())
                    .unwrap_or(0) as usize;
                let text = params
                    .pointer("/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .and_then(|u| self.docs.get(u))
                    .cloned()
                    .unwrap_or_default();
                Some(Value::Array(self.document_highlight(&text, line, ch)))
            }
            "textDocument/prepareRename" => {
                let line = params
                    .pointer("/position/line")
                    .and_then(|l| l.as_u64())
                    .unwrap_or(0) as usize;
                let ch = params
                    .pointer("/position/character")
                    .and_then(|c| c.as_u64())
                    .unwrap_or(0) as usize;
                let text = params
                    .pointer("/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .and_then(|u| self.docs.get(u))
                    .cloned()
                    .unwrap_or_default();
                Some(self.prepare_rename(&text, line, ch))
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
            "textDocument/foldingRange" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string();
                let text = self.docs.get(&uri).cloned().unwrap_or_default();
                Some(Value::Array(self.folding_ranges(&text)))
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
        let diags = self.diagnostics_for(text);
        send_notification(
            "textDocument/publishDiagnostics",
            json!({ "uri": uri, "diagnostics": diags }),
        );
    }

    /// Parse + typecheck the document and return diagnostics without
    /// touching stdout. Unit tests call this directly.
    fn diagnostics_for(&self, text: &str) -> Vec<Value> {
        let mut diags: Vec<Value> = Vec::new();
        let file_id = co_source::FileId::new(0);
        let mut symbols = co_symbol::SymbolTable::new();
        let (lexed, lexer_errors) = co_lexer::tokenize_lexed(text, file_id, &self.profile);

        for err in &lexer_errors {
            diags.push(json!({
                "range": diag_range(err.span.start, err.span.end),
                "severity": 1,
                "source": "co-lsp",
                "message": err.message,
            }));
        }

        if lexer_errors.is_empty() {
            let tokens: Vec<co_parser::SpannedToken> = lexed
                .into_iter()
                .map(|t| co_parser::SpannedToken {
                    kind: t.kind,
                    text: t.text,
                    span: t.span,
                })
                .collect();
            let parser = Parser::new();
            match parser.parse_program_spanned(tokens, &self.profile, &mut symbols) {
                Ok(program) => {
                    let mut checker = co_typecheck::TypeChecker::with_symbols(symbols.clone());
                    checker.register_std_builtins();
                    for (localized, builtin_id) in &self.profile.natural.functions {
                        if let Some(canonical) = builtin_canonical(*builtin_id) {
                            checker.add_builtin(localized, None, co_type::TypeId::UNIT);
                            checker.add_builtin(canonical, None, co_type::TypeId::UNIT);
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
                            "range": span_range(text, err.span()),
                            "severity": 1,
                            "source": "co-lsp",
                            "message": err.to_string(),
                        }));
                    }
                }
                Err(co_parser::ParseError::WithSpanned(errors)) => {
                    for err in errors {
                        diags.push(json!({
                            "range": span_range(text, err.span),
                            "severity": 1,
                            "source": "co-lsp",
                            "message": err.error.to_string(),
                        }));
                    }
                }
                Err(co_parser::ParseError::With(errors)) => {
                    for err in errors {
                        diags.push(json!({
                            "range": span_range(text, co_span::Span::new(0, 1)),
                            "severity": 1,
                            "source": "co-lsp",
                            "message": err.to_string(),
                        }));
                    }
                }
                Err(_) => {}
            }
        }

        diags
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
                    co_udl::profile_file::keyword_to_canonical(*id)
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
            "print",
            "println",
            "input",
            "len",
            "range",
            "int",
            "float",
            "str",
            "bool",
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
        ] {
            items.push(completion_item(b, 3, "builtin"));
        }

        // GUI builtins share the co-gui registry (name + arity).
        for (name, arity, _) in co_gui::BUILTINS {
            items.push(completion_item(
                name,
                3,
                &format!("GUI builtin ({arity} args)"),
            ));
        }

        // User symbols from the document.
        let file_id = co_source::FileId::new(0);
        let mut symbols = co_symbol::SymbolTable::new();
        let (tokens, _) = co_lexer::tokenize(doc_text, file_id, &self.profile, &mut symbols);
        if let Ok(program) = Parser::new().parse_program(&tokens, &self.profile, &mut symbols) {
            for item in &program.items {
                if let co_ast::Item::Function(f) = item {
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
        if let Some(params) = co_gui::parameters(word) {
            return Some(format!("**GUI builtin** `{word}` — `{word}({params})`"));
        }
        // User functions from any open document.
        for doc in self.docs.values() {
            if let Some(sig) = fn_signature(doc, word, &self.profile) {
                return Some(format!("```co\n{}\n```\nuser function", sig));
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
            return Some(format!("```co\n{decl}\n```\nlocal variable"));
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
        let file_id = co_source::FileId::new(0);
        let mut symbols = co_symbol::SymbolTable::new();
        let (tokens, _) = co_lexer::tokenize(text, file_id, &self.profile, &mut symbols);
        let mut out = Vec::new();
        if let Ok(program) = Parser::new().parse_program(&tokens, &self.profile, &mut symbols) {
            for item in &program.items {
                if let co_ast::Item::Function(f) = item {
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
                include_declaration || def.is_none_or(|(dl, dc)| *l != dl || *c != dc)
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
            .filter(|(_, id)| **id == co_token::KeywordId::LET)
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
    // workspace/symbol — rootUri 아래 .dokdo 파일을 스캔해 최상위 선언
    // (fn/struct/enum/trait/type/const)을 이름 부분일치로 반환한다.
    // 파서 없이 줄 스캔 — 대량 파일에서도 빠르다(근사: 들여쓴 중첩
    // 선언도 잡힐 수 있으나 SymbolInformation 용도엔 충분).
    // =====================================================================

    fn workspace_symbols(&self, query: &str) -> Vec<Value> {
        let Some(root) = self.workspace_root.clone() else {
            return vec![];
        };
        let q = query.to_lowercase();
        let mut out = Vec::new();
        let mut stack = vec![root];
        let mut visited = 0usize;
        // 심볼릭 링크 순환(A→B→A)으로 디렉터리가 무한 push되는 것을 막는다 —
        // canonical 경로 집합으로 이미 본 디렉터리를 건너뛴다.
        let mut seen_dirs: std::collections::HashSet<std::path::PathBuf> =
            std::collections::HashSet::new();
        'outer: while let Some(dir) = stack.pop() {
            if out.len() >= 200 || visited >= 5000 {
                break;
            }
            visited += 1;
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().to_string();
                if p.is_dir() {
                    if name.starts_with('.') || matches!(name.as_str(), "target" | "node_modules") {
                        continue;
                    }
                    let canon = p.canonicalize().unwrap_or_else(|_| p.clone());
                    if seen_dirs.insert(canon) {
                        stack.push(p);
                    }
                } else if name.ends_with(".dokdo") {
                    visited += 1;
                    let Ok(text) = std::fs::read_to_string(&p) else {
                        continue;
                    };
                    let Some(uri) = path_to_uri(&p) else {
                        continue;
                    };
                    for (l, line) in text.lines().enumerate() {
                        let t = line.trim_start();
                        let t = t.strip_prefix("async ").unwrap_or(t);
                        for (kw, kind) in [
                            ("fn ", 12),
                            ("struct ", 23),
                            ("enum ", 10),
                            ("trait ", 11),
                            ("type ", 13),
                            ("const ", 14),
                        ] {
                            let Some(rest) = t.strip_prefix(kw) else {
                                continue;
                            };
                            let ident: String = rest
                                .chars()
                                .take_while(|c| c.is_alphanumeric() || *c == '_')
                                .collect();
                            if ident.is_empty() {
                                break;
                            }
                            if q.is_empty() || ident.to_lowercase().contains(&q) {
                                out.push(json!({
                                    "name": ident,
                                    "kind": kind,
                                    "location": {
                                        "uri": uri,
                                        "range": {
                                            "start": { "line": l, "character": 0 },
                                            "end": { "line": l, "character": 0 },
                                        },
                                    },
                                }));
                                if out.len() >= 200 {
                                    break 'outer;
                                }
                            }
                            break;
                        }
                    }
                }
            }
        }
        out
    }

    // =====================================================================
    // textDocument/documentHighlight — 커서 아래 심볼의 모든 출현을
    // 읽기/쓰기 구분 없이 "text" kind로 표시한다(references와 같은
    // 스캔을 재사용 — kind 세분류는 미구현).
    // =====================================================================

    fn document_highlight(&self, text: &str, line: usize, ch: usize) -> Vec<Value> {
        let Some(word) = word_at(text, line, ch) else {
            return vec![];
        };
        identifier_occurrences(text, &word)
            .into_iter()
            .map(|(l, c, len)| {
                json!({
                    "range": {
                        "start": { "line": l, "character": c },
                        "end": { "line": l, "character": c + len },
                    },
                    "kind": "text",
                })
            })
            .collect()
    }

    // =====================================================================
    // textDocument/prepareRename — rename 가능 위치면 {range, placeholder},
    // 아니면 null. 식별자 시작 문자(알파벳/밑줄) 검사로 숫자 리터럴 위
    // 호출을 걸러낸다.
    // =====================================================================

    fn prepare_rename(&self, text: &str, line: usize, ch: usize) -> Value {
        let Some((start, end)) = word_span_at(text, line, ch) else {
            return Value::Null;
        };
        let line_text = text.lines().nth(line).unwrap_or("");
        let word: String = line_text.chars().skip(start).take(end - start).collect();
        let first = word.chars().next().unwrap_or('\0');
        if !(first.is_alphabetic() || first == '_') {
            return Value::Null;
        }
        json!({
            "range": {
                "start": { "line": line, "character": start },
                "end": { "line": line, "character": end },
            },
            "placeholder": word,
        })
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
    // textDocument/foldingRange — `{...}` 블록과 연속된 `//` 주석 줄을
    // 폴딩 범위로 반환한다. 문자열/문자 리터럴과 줄 주석 안의 중괄호는
    // 스캔에서 제외한다(간이 상태 기계 — 파서 수준 정확도는 아님).
    // =====================================================================

    fn folding_ranges(&self, text: &str) -> Vec<Value> {
        let mut ranges = Vec::new();
        // (줄, 문자열) 단위 스캔 — 문자열 안의 `{`/`}`는 무시한다.
        let mut stack: Vec<usize> = Vec::new(); // '{'가 있는 줄
        let mut comment_run_start: Option<usize> = None;

        for (line_idx, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            let is_comment = trimmed.starts_with("//");
            // 주석 런 폴딩 — 2줄 이상 연속될 때만 범위를 만든다.
            if is_comment {
                if comment_run_start.is_none() {
                    comment_run_start = Some(line_idx);
                }
            } else if let Some(start) = comment_run_start.take() {
                if line_idx - start >= 2 {
                    ranges.push(fold_range(start, line_idx - 1, "comment"));
                }
            }

            let mut in_str = false;
            let mut in_char = false;
            let mut esc = false;
            for c in line.chars() {
                if esc {
                    esc = false;
                    continue;
                }
                match c {
                    '\\' if in_str || in_char => esc = true,
                    '"' if !in_char => in_str = !in_str,
                    '\'' if !in_str => in_char = !in_char,
                    '{' if !in_str && !in_char => {
                        stack.push(line_idx);
                    }
                    '}' if !in_str && !in_char => {
                        if let Some(open) = stack.pop() {
                            // 같은 줄에서 열리고 닫히면 폴딩 가치 없음.
                            if open != line_idx {
                                ranges.push(fold_range(open, line_idx, "region"));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        // 파일 끝의 주석 런.
        if let Some(start) = comment_run_start {
            let last = text.lines().count().saturating_sub(1);
            if last - start >= 1 {
                ranges.push(fold_range(start, last, "comment"));
            }
        }
        // 열린 채 끝난 `{` — 본문이 이어지는 한 유효한 범위로 본다.
        for open in stack {
            let last = text.lines().count().saturating_sub(1);
            if last > open {
                ranges.push(fold_range(open, last, "region"));
            }
        }
        ranges.sort_by_key(|r| {
            (
                r.pointer("/startLine")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
                r.pointer("/endLine").and_then(|v| v.as_u64()).unwrap_or(0),
            )
        });
        ranges
    }

    // =====================================================================
    // textDocument/formatting — delegate to co-fmt
    // =====================================================================

    fn formatting(&self, text: &str, tab_size: usize, insert_spaces: bool) -> Vec<Value> {
        let mut symbols = co_symbol::SymbolTable::new();
        let file_id = co_source::FileId::new(0);
        let (tokens, _) = co_lexer::tokenize(text, file_id, &self.profile, &mut symbols);
        let Ok(program) = Parser::new().parse_program(&tokens, &self.profile, &mut symbols) else {
            return vec![]; // cannot format a non-parsing document
        };
        let fmt = co_fmt::Formatter::from_profile(&self.profile, &symbols);
        let mut cfg = co_fmt::FmtConfig {
            profile: self.profile.syntax.clone(),
            ..Default::default()
        };
        if !insert_spaces {
            cfg.indent = co_fmt::IndentStyle::Tabs;
        } else {
            cfg.indent = co_fmt::IndentStyle::Spaces(tab_size.max(1));
        }
        let _ = &fmt;
        let fmt = co_fmt::Formatter::new(cfg, &symbols);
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

    /// Quickfix: unused variable -> rename to `_name` (the Co convention for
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
                        "source": "co-lsp",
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
        if let Some(params) = co_gui::parameters(name) {
            return Some(format!("{name}({params}) — GUI builtin"));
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

/// 바이트 Span을 LSP `Range`(0-based line, UTF-16 character)로 변환한다.
fn span_range(text: &str, span: co_span::Span) -> Value {
    json!({
        "start": byte_position(text, span.start as usize),
        "end": byte_position(text, span.end as usize),
    })
}

fn byte_position(text: &str, offset: usize) -> Value {
    let offset = offset.min(text.len());
    let mut line = 0usize;
    let mut line_start = 0usize;
    for (i, b) in text.bytes().enumerate() {
        if i >= offset {
            break;
        }
        if b == b'\n' {
            line += 1;
            line_start = i + 1;
        }
    }
    // LSP character는 UTF-16 코드 유닛 기준 — BMP 밖 문자는 2.
    let character: usize = text[line_start..offset]
        .chars()
        .map(|c| c.len_utf16())
        .sum();
    json!({ "line": line, "character": character })
}

fn builtin_canonical(id: co_udl::BuiltinId) -> Option<&'static str> {
    Some(match id {
        co_udl::BuiltinId::Print => "print",
        co_udl::BuiltinId::Println => "println",
        co_udl::BuiltinId::Input => "input",
        co_udl::BuiltinId::Len => "len",
        _ => return None,
    })
}

fn canonical_type_id(ct: co_udl::CanonicalType) -> Option<co_type::TypeId> {
    Some(match ct {
        co_udl::CanonicalType::Unit => co_type::TypeId::UNIT,
        co_udl::CanonicalType::Bool => co_type::TypeId::BOOL,
        co_udl::CanonicalType::Int64 => co_type::TypeId::INT64,
        co_udl::CanonicalType::Float64 => co_type::TypeId::FLOAT64,
        co_udl::CanonicalType::Char => co_type::TypeId::CHAR,
        co_udl::CanonicalType::String => co_type::TypeId::STRING,
        _ => return None,
    })
}

/// Extract the identifier under a 0-based line/character position.
/// file:// URI → 로컬 경로. 최소 퍼센트 디코딩 + Windows `/D:/` 보정.
fn uri_to_path(uri: &str) -> Option<std::path::PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut dec = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&rest[i + 1..i + 3], 16) {
                dec.push(v);
                i += 3;
                continue;
            }
        }
        dec.push(bytes[i]);
        i += 1;
    }
    let mut path = String::from_utf8_lossy(&dec).to_string();
    let b = path.as_bytes();
    // "/D:/x" 형태(Windows file:///D:/x의 나머지)를 "D:/x"로.
    if b.len() >= 3 && b[0] == b'/' && b[2] == b':' && b[1].is_ascii_alphabetic() {
        path.remove(0);
    }
    Some(std::path::PathBuf::from(path))
}

/// 로컬 경로 → file:// URI (workspace/symbol location용).
fn path_to_uri(p: &std::path::Path) -> Option<String> {
    let s = p.to_str()?.replace('\\', "/");
    let mut enc = String::with_capacity(s.len() + 8);
    enc.push_str("file://");
    if !s.starts_with('/') {
        enc.push('/');
    }
    for c in s.chars() {
        match c {
            '%' => enc.push_str("%25"),
            ' ' => enc.push_str("%20"),
            c => enc.push(c),
        }
    }
    Some(enc)
}

fn fold_range(start: usize, end: usize, kind: &str) -> Value {
    json!({
        "startLine": start,
        "endLine": end,
        "kind": kind,
    })
}

/// `word_at`과 같은 경계 탐색이지만 (시작, 끝) 열 범위를 돌려준다 —
/// prepareRename의 range 응답용.
fn word_span_at(text: &str, line: usize, ch: usize) -> Option<(usize, usize)> {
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
    (start < end).then_some((start, end))
}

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
        .filter(|(_, id)| **id == co_token::KeywordId::FUNCTION)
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
    let file_id = co_source::FileId::new(0);
    let mut symbols = co_symbol::SymbolTable::new();
    let (tokens, _) = co_lexer::tokenize(text, file_id, profile, &mut symbols);
    let program = Parser::new()
        .parse_program(&tokens, profile, &mut symbols)
        .ok()?;
    for item in &program.items {
        if let co_ast::Item::Function(f) = item {
            if symbols.resolve(f.name) == name {
                let params: Vec<String> = f
                    .params
                    .iter()
                    .map(|p| {
                        let ty = match p.ty.as_ref() {
                            co_ast::Type::Named(s) if *s != co_symbol::SymbolId::INVALID => {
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
                            co_ast::Type::Named(s) => symbols.resolve(*s).to_string(),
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

// ---------- Document sync ----------

/// LSP position → byte offset. Lines end at `\n`, `\r\n`, or `\r`; the
/// character is a UTF-16 code-unit offset. Positions past the text or
/// inside a surrogate pair clamp to the nearest valid boundary so a
/// malformed range cannot split a UTF-8 character.
fn position_to_offset(text: &str, line: u64, character: u64) -> usize {
    let bytes = text.as_bytes();
    let mut line_start = 0usize;
    let mut current_line = 0u64;
    let mut i = 0usize;
    while current_line < line && i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                i += 1;
                if i < bytes.len() && bytes[i] == b'\n' {
                    i += 1;
                }
                current_line += 1;
                line_start = i;
            }
            b'\n' => {
                i += 1;
                current_line += 1;
                line_start = i;
            }
            _ => i += 1,
        }
    }
    if current_line < line {
        return text.len();
    }

    let line_end = bytes[line_start..]
        .iter()
        .position(|b| *b == b'\r' || *b == b'\n')
        .map_or(text.len(), |n| line_start + n);
    let mut used = 0u64;
    for (byte_offset, ch) in text[line_start..line_end].char_indices() {
        if used >= character {
            return line_start + byte_offset;
        }
        used += ch.len_utf16() as u64;
        if used > character {
            return line_start + byte_offset;
        }
    }
    line_end
}

/// Apply LSP `contentChanges` in order. A change without `range` replaces
/// the whole document (full sync); a ranged change replaces that range.
/// Malformed ranges are skipped rather than panicking.
fn apply_document_changes(text: &mut String, changes: &[Value]) {
    for change in changes {
        let Some(new_text) = change.get("text").and_then(|t| t.as_str()) else {
            continue;
        };
        let Some(range) = change.get("range") else {
            *text = new_text.to_string();
            continue;
        };
        let (Some(start), Some(end)) = (range.get("start"), range.get("end")) else {
            continue;
        };
        let start = position_to_offset(
            text,
            start.get("line").and_then(|v| v.as_u64()).unwrap_or(0),
            start.get("character").and_then(|v| v.as_u64()).unwrap_or(0),
        );
        let end = position_to_offset(
            text,
            end.get("line").and_then(|v| v.as_u64()).unwrap_or(0),
            end.get("character").and_then(|v| v.as_u64()).unwrap_or(0),
        );
        if start <= end {
            text.replace_range(start..end, new_text);
        }
    }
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
    // 상한 없는 vec![0; len]은 비정상 Content-Length 하나로 OOM abort를
    // 유발한다 — LSP 메시지 현실 상한(64MiB)을 넘으면 연결을 끊는다.
    const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
    if len > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Content-Length {len} exceeds limit {MAX_MESSAGE_BYTES}"),
        ));
    }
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
    use co_udl::LanguageProfile;

    fn server() -> LspServer {
        LspServer::new(LanguageProfile::english_rust())
    }

    const FIB_DOC: &str = "fn fib(n: Int) -> Int {\n    if n <= 1 {\n        return n;\n    }\n    return fib(n - 1) + fib(n - 2);\n}\n\nfn main() -> Int {\n    print(fib(10));\n    return 0;\n}\n";

    #[test]
    fn parse_diagnostic_uses_source_span() {
        let s = server();
        let diags = s.diagnostics_for("fn main() {\n    let x = ;\n}\n");
        assert!(!diags.is_empty(), "parse error produced no diagnostics");
        assert!(
            diags.iter().any(|d| {
                let start = &d["range"]["start"];
                start["line"].as_u64().unwrap_or(0) > 0
                    || start["character"].as_u64().unwrap_or(0) > 0
            }),
            "parse diagnostics still point at 1:1: {diags:?}"
        );
    }

    #[test]
    fn references_finds_all_usages() {
        let s = server();
        // Cursor on `fib` in `print(fib(10))` (line 8, char 10).
        let refs = s.references("file:///fib.dokdo", FIB_DOC, 8, 10, true);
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
        let refs = s.references("file:///fib.dokdo", FIB_DOC, 8, 10, false);
        assert_eq!(refs.len(), 3, "refs without declaration: {refs:?}");
    }

    #[test]
    fn references_local_variable() {
        let doc = "fn main() {\n    let x = 1;\n    let y = x + 1;\n    print(x);\n}\n";
        let s = server();
        // 커서는 3행 `print(x);`의 x 위(문자 10). 문자 9는 '('라서
        // word_at이 "print"를 반환해 x 참조가 아니라 print 참조를 찾게 된다.
        let refs = s.references("file:///t.dokdo", doc, 3, 10, true);
        assert_eq!(refs.len(), 3, "x decl + x in y + x in print: {refs:?}");
    }

    #[test]
    fn rename_produces_workspace_edit() {
        let s = server();
        let edit = s.rename("file:///fib.dokdo", FIB_DOC, 8, 10, "fibonacci");
        let changes = edit
            .get("changes")
            .and_then(|c| c.get("file:///fib.dokdo"))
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
        let edit = s.rename("file:///fib.dokdo", FIB_DOC, 8, 10, "1bad name");
        assert_eq!(
            edit.get("changes")
                .and_then(|c| c.as_object())
                .map(|o| o.len()),
            Some(0)
        );
    }

    #[test]
    fn formatting_delegates_to_co_fmt() {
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
        let actions = s.code_actions("file:///t.dokdo", doc);
        assert_eq!(actions.len(), 1, "actions: {actions:?}");
        let a = &actions[0];
        assert_eq!(a.get("kind").and_then(|k| k.as_str()), Some("quickfix"));
        assert!(a
            .get("title")
            .and_then(|t| t.as_str())
            .unwrap()
            .contains("_unused_var"));
        // JSON Pointer는 "/"를 키 구분자로 해석하므로 "file:///t.dokdo" 같은
        // URI 키를 pointer 경로로 조회할 수 없다 — get 체인으로 직접 내려간다.
        let edit = a
            .get("edit")
            .and_then(|e| e.get("changes"))
            .and_then(|c| c.get("file:///t.dokdo"))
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
        let actions = s.code_actions("file:///t.dokdo", doc);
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
    fn gui_builtins_are_completed_documented_and_signature_helped() {
        let s = server();
        let doc = "fn main() {\n    let w = gui_window(\"x\", 10, 10);\n}\n";
        let items = s.completion(doc);
        let gui_create = items
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i.get("label").and_then(|l| l.as_str()) == Some("gui_create"))
            .expect("gui_create completion");
        assert_eq!(
            gui_create.get("detail").and_then(|d| d.as_str()),
            Some("GUI builtin (7 args)")
        );

        let hover = s.hover(doc, "gui_create").expect("gui hover");
        assert!(
            hover.contains("parent, kind, text, x, y, width, height"),
            "{hover}"
        );

        let help = s.signature_help(doc, 1, 23).expect("gui signature help");
        let label = help
            .pointer("/signatures/0/label")
            .and_then(|l| l.as_str())
            .unwrap();
        assert_eq!(label, "gui_window(title, width, height) — GUI builtin");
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
        let sync = caps.get("textDocumentSync").expect("sync capability");
        assert_eq!(
            sync.get("change").and_then(|v| v.as_u64()),
            Some(2),
            "incremental sync must be advertised: {sync:?}"
        );
        assert_eq!(sync.get("openClose").and_then(|v| v.as_bool()), Some(true));
    }

    #[test]
    fn lsp_positions_use_utf16_units_and_all_line_endings() {
        let text = "a😀b\r\ncd\r\ne";
        assert_eq!(position_to_offset(text, 0, 0), 0);
        // 문자(UTF-16 코드 유닛) 2는 서러게이트 페어 내부 — 문자 시작으로 클램프.
        assert_eq!(position_to_offset(text, 0, 2), 1);
        assert_eq!(position_to_offset(text, 0, 3), 5);
        assert_eq!(position_to_offset(text, 1, 1), 9);
        assert_eq!(position_to_offset(text, 2, 0), 12);
        assert_eq!(position_to_offset(text, 99, 0), text.len());
    }

    #[test]
    fn incremental_did_change_applies_ranges_in_order() {
        let mut s = server();
        let uri = "file:///fib.dokdo";
        s.handle(
            "textDocument/didOpen",
            &json!({ "textDocument": { "uri": uri, "languageId": "co", "version": 1, "text": FIB_DOC } }),
        );
        s.handle(
            "textDocument/didChange",
            &json!({
                "textDocument": { "uri": uri, "version": 2 },
                "contentChanges": [
                    { "range": { "start": { "line": 0, "character": 3 }, "end": { "line": 0, "character": 6 } }, "rangeLength": 3, "text": "fob" },
                    { "range": { "start": { "line": 0, "character": 10 }, "end": { "line": 0, "character": 13 } }, "rangeLength": 3, "text": "Num" }
                ]
            }),
        );
        let text = s.docs.get(uri).expect("document retained");
        assert!(text.starts_with("fn fob(n: Num)"), "got: {text:.40}");
        let symbols = s
            .handle(
                "textDocument/documentSymbol",
                &json!({ "textDocument": { "uri": uri } }),
            )
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        assert!(symbols
            .iter()
            .any(|s| s.get("name").and_then(|n| n.as_str()) == Some("fob")));
        assert!(!symbols
            .iter()
            .any(|s| s.get("name").and_then(|n| n.as_str()) == Some("fib")));
    }

    #[test]
    fn did_change_without_range_replaces_document_and_skips_bad_ranges() {
        let mut s = server();
        let uri = "file:///full.dokdo";
        s.handle(
            "textDocument/didOpen",
            &json!({ "textDocument": { "uri": uri, "languageId": "co", "version": 1, "text": FIB_DOC } }),
        );
        s.handle(
            "textDocument/didChange",
            &json!({
                "textDocument": { "uri": uri, "version": 2 },
                "contentChanges": [{ "text": "fn main() {\n}\n" }]
            }),
        );
        assert_eq!(
            s.docs.get(uri).map(String::as_str),
            Some("fn main() {\n}\n")
        );

        let mut text = String::from("abc");
        apply_document_changes(
            &mut text,
            &[json!({
                "range": { "start": { "line": 0, "character": 2 }, "end": { "line": 0, "character": 1 } },
                "text": "X"
            })],
        );
        assert_eq!(text, "abc", "reversed range must be skipped");
    }

    #[test]
    fn dispatch_references_over_jsonrpc_payload() {
        let mut s = server();
        s.handle(
            "textDocument/didOpen",
            &json!({ "textDocument": { "uri": "file:///fib.dokdo", "languageId": "co", "version": 1, "text": FIB_DOC } }),
        );
        let result = s.handle(
            "textDocument/references",
            &json!({
                "textDocument": { "uri": "file:///fib.dokdo" },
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
        let doc = json!({ "textDocument": { "uri": "file:///vars.dokdo", "languageId": "co", "version": 1,
            "text": "fn main() -> Int {\n    let count = 42;\n    print(count);\n    return 0;\n}\n" } });
        s.handle("textDocument/didOpen", &doc);
        // line 2의 `count`(사용처) 위에서 hover.
        let params = json!({
            "textDocument": { "uri": "file:///vars.dokdo" },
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
        let doc = json!({ "textDocument": { "uri": "file:///vars.dokdo", "languageId": "co", "version": 1,
            "text": "fn main() -> Int {\n    let count = 42;\n    print(count);\n    return 0;\n}\n" } });
        s.handle("textDocument/didOpen", &doc);
        let params = json!({
            "textDocument": { "uri": "file:///vars.dokdo" },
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
            Some("file:///vars.dokdo")
        );
    }

    /// T2.4: 정의가 없는 식별자의 definition은 null(빈 배열 없음) — LSP 규약상
    /// 결과 없음을 허용한다.
    #[test]
    fn definition_of_unknown_word_returns_none() {
        let mut s = server();
        let doc = json!({ "textDocument": { "uri": "file:///vars.dokdo", "languageId": "co", "version": 1,
            "text": "fn main() -> Int {\n    return 0;\n}\n" } });
        s.handle("textDocument/didOpen", &doc);
        let params = json!({
            "textDocument": { "uri": "file:///vars.dokdo" },
            "position": { "line": 1, "character": 10 }
        });
        let result = s.handle("textDocument/definition", &params);
        assert!(
            result.is_none(),
            "unknown word must yield no definition: {result:?}"
        );
    }

    #[test]
    fn document_highlight_finds_occurrences() {
        let s = server();
        let hl = s.document_highlight(FIB_DOC, 8, 10);
        assert!(hl.len() >= 3, "expected several highlights: {hl:?}");
        assert!(hl
            .iter()
            .all(|h| h.get("kind").and_then(|k| k.as_str()) == Some("text")));
        // 빈 줄 위치는 빈 결과.
        let blank = "fn main() -> Int {\n\n}\n";
        assert!(s.document_highlight(blank, 1, 0).is_empty());
    }

    #[test]
    fn prepare_rename_returns_range_and_placeholder() {
        let s = server();
        let r = s.prepare_rename(FIB_DOC, 8, 10);
        let ph = r.get("placeholder").and_then(|p| p.as_str()).unwrap_or("");
        assert!(!ph.is_empty(), "prepareRename must return placeholder: {r}");
        assert!(r.get("range").is_some());
        // 숫자 리터럴 위에서는 null.
        let doc = "fn main() -> Int {\n    return 42;\n}\n";
        assert!(s.prepare_rename(doc, 1, 11).is_null());
    }

    #[test]
    fn folding_ranges_cover_braces_and_comments() {
        let s = server();
        let doc = "fn main() -> Int {\n    // c1\n    // c2\n    // c3\n    if true {\n        print(1);\n    }\n    return 0;\n}\n";
        let ranges = s.folding_ranges(doc);
        let kinds: Vec<&str> = ranges
            .iter()
            .filter_map(|r| r.get("kind").and_then(|k| k.as_str()))
            .collect();
        assert!(
            kinds.contains(&"region"),
            "expected region folds: {ranges:?}"
        );
        assert!(
            kinds.contains(&"comment"),
            "expected comment fold: {ranges:?}"
        );
        // 문자열 안의 중괄호는 폴딩을 만들지 않는다.
        let tricky = "fn main() -> Int {\n    let s = \"{{{\";\n    return 0;\n}\n";
        let r2 = s.folding_ranges(tricky);
        // fn 본문 { ... } 하나만 — 문자열의 {{{는 무시돼야 한다.
        assert_eq!(r2.len(), 1, "string braces must not fold: {r2:?}");
    }

    #[test]
    fn workspace_symbol_scans_co_files() {
        let dir = std::env::temp_dir().join(format!("co_lsp_ws_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("mod_a.dokdo"),
            "fn helper() -> Int {\n    return 1;\n}\nstruct Point { x: Int }\n",
        )
        .unwrap();
        let mut s = server();
        s.workspace_root = Some(dir.clone());
        let syms = s.workspace_symbols("help");
        assert_eq!(syms.len(), 1, "expected helper: {syms:?}");
        assert_eq!(syms[0].get("name").and_then(|n| n.as_str()), Some("helper"));
        assert_eq!(syms[0].get("kind").and_then(|k| k.as_u64()), Some(12));
        // 빈 쿼리는 모든 선언.
        let all = s.workspace_symbols("");
        assert!(all.len() >= 2, "fn+struct expected: {all:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
