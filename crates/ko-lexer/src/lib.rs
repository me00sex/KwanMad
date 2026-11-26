//! KO Lang Lexer
//!
//! Unicode-aware, UDL-driven lexer with support for multiple natural languages.

use ko_source::FileId;
use ko_span::Span;
use ko_symbol::SymbolTable;
use ko_token::{LiteralValue, OperatorId, Token, TokenKind};
use ko_udl::LanguageProfile;
use std::collections::VecDeque;

#[derive(Clone, Debug)]
pub struct LexerError {
    pub message: String,
    pub span: Span,
}

impl LexerError {
    pub fn new(message: String, span: Span) -> Self {
        Self { message, span }
    }
}

#[derive(Clone, Debug)]
pub struct LexerToken {
    pub kind: TokenKind,
    pub text: String,
    pub span: Span,
}

impl LexerToken {
    pub fn new(kind: TokenKind, text: String, span: Span) -> Self {
        Self { kind, text, span }
    }

    pub fn to_token(self, _symbols: &mut SymbolTable) -> Token {
        Token {
            kind: self.kind,
            text: self.text,
        }
    }
}

struct IndentStack {
    depths: Vec<u32>,
}

impl IndentStack {
    fn new() -> Self {
        Self { depths: vec![0] }
    }

    fn push(&mut self, depth: u32) -> Vec<u32> {
        let mut dedents = Vec::new();
        while *self.depths.last().unwrap() > depth {
            self.depths.pop();
            dedents.push(*self.depths.last().unwrap());
        }
        if *self.depths.last().unwrap() != depth {
            self.depths.push(depth);
        }
        dedents
    }

    fn current(&self) -> u32 {
        *self.depths.last().unwrap()
    }
}

pub struct Lexer<'a> {
    #[allow(dead_code)] // 원문 보관 — 향후 span 복원·에러 하이라이트용
    source: &'a str,
    chars: Vec<char>,
    len: usize,
    pos: usize,
    file_id: FileId,
    start: usize,
    profile: &'a LanguageProfile,
    indent_stack: IndentStack,
    pending_dedents: Vec<u32>,
    at_line_start: bool,
    errors: Vec<LexerError>,
    /// Tokens queued ahead of the scanner position. A single scan step may
    /// produce several tokens (e.g. an interpolated string lexes into a
    /// `"chunk" + name + "chunk"` sequence); the queue drains first.
    pending: VecDeque<LexerToken>,
}

impl<'a> Lexer<'a> {
    pub fn new(source: &'a str, file_id: FileId, profile: &'a LanguageProfile) -> Self {
        let chars: Vec<char> = source.chars().collect();
        Self {
            source,
            len: chars.len(),
            chars,
            pos: 0,
            file_id,
            start: 0,
            profile,
            indent_stack: IndentStack::new(),
            pending_dedents: Vec::new(),
            at_line_start: true,
            errors: Vec::new(),
            pending: VecDeque::new(),
        }
    }

    fn current_span(&self) -> Span {
        Span::new(self.start as u32, self.pos as u32)
    }

    fn advance(&mut self) -> Option<char> {
        if self.pos < self.len {
            let ch = self.chars[self.pos];
            self.pos += 1;
            if ch == '\n' {
                self.at_line_start = true;
            } else if !ch.is_whitespace() {
                self.at_line_start = false;
            }
            Some(ch)
        } else {
            None
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_n(&self, n: usize) -> Option<char> {
        self.chars.get(self.pos + n).copied()
    }

    /// 뒤의 n번째 문자 — 현재 참조자가 없지만 토큰 경계 판단 헬퍼로 남긴다.
    #[allow(dead_code)]
    fn look_back(&self, n: usize) -> Option<char> {
        if self.pos >= n {
            self.chars.get(self.pos - n).copied()
        } else {
            None
        }
    }

    fn slice(&self, start: usize, end: usize) -> String {
        self.chars[start..end].iter().collect()
    }

    fn is_at_end(&self) -> bool {
        self.pos >= self.len
    }

    fn skip_whitespace(&mut self) {
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() && ch != '\n' {
                self.advance();
            } else {
                break;
            }
        }
    }

    fn is_ident_start(&self, ch: char) -> bool {
        ch == '_'
            || ch.is_alphabetic()
            || unicode_is_cjk(ch)
            || unicode_is_arabic(ch)
            || unicode_is_hebrew(ch)
            || unicode_is_thai(ch)
            || unicode_is_devanagari(ch)
            || unicode_is_hangul(ch)
    }

    fn is_ident_continue(&self, ch: char) -> bool {
        self.is_ident_start(ch) || ch.is_numeric() || ch == '\'' || ch == '\u{2032}'
    }

    fn read_ident(&mut self) -> Option<String> {
        if !self.at_line_start {
            if let Some(ch) = self.peek() {
                if !self.is_ident_start(ch) {
                    return None;
                }
            } else {
                return None;
            }
        }
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if self.is_ident_continue(ch) {
                self.advance();
            } else {
                break;
            }
        }
        if self.pos > start {
            Some(self.slice(start, self.pos))
        } else {
            None
        }
    }

    fn read_number(&mut self) -> Option<String> {
        let start = self.pos;
        let mut has_dot = false;
        let mut has_exp = false;
        let mut base: u32 = 10;

        if self.peek() == Some('0') {
            if self.peek_n(1) == Some('x') || self.peek_n(1) == Some('X') {
                base = 16;
                self.advance();
                self.advance();
            } else if self.peek_n(1) == Some('b') || self.peek_n(1) == Some('B') {
                base = 2;
                self.advance();
                self.advance();
            } else if self.peek_n(1) == Some('o') || self.peek_n(1) == Some('O') {
                base = 8;
                self.advance();
                self.advance();
            }
        }

        while let Some(ch) = self.peek() {
            if ch == '.' && !has_dot && !has_exp && base == 10 {
                if let Some(next) = self.peek_n(1) {
                    if next.is_numeric() {
                        has_dot = true;
                        self.advance();
                        continue;
                    }
                }
                break;
            }
            if (ch == 'e' || ch == 'E') && !has_exp && base == 10 {
                has_exp = true;
                self.advance();
                if let Some(sign) = self.peek() {
                    if sign == '+' || sign == '-' {
                        self.advance();
                    }
                }
                continue;
            }
            // `_`는 숫자 사이 구분자 — 뒤에 해당 진법의 유효 숫자가
            // 올 때만 소비한다(1_000_000, 0xFF_AA). 파싱 시 제거된다.
            if ch == '_' {
                let next_ok = self
                    .peek_n(1)
                    .map(|n| match base {
                        16 => n.is_ascii_hexdigit(),
                        8 => ('0'..='7').contains(&n),
                        2 => n == '0' || n == '1',
                        _ => n.is_ascii_digit(),
                    })
                    .unwrap_or(false);
                if next_ok {
                    self.advance();
                    continue;
                }
                break;
            }
            let valid = match base {
                16 => ch.is_ascii_hexdigit(),
                8 => ('0'..='7').contains(&ch),
                2 => ch == '0' || ch == '1',
                _ => ch.is_ascii_digit(),
            };
            if valid {
                self.advance();
            } else {
                break;
            }
        }

        if self.pos > start {
            Some(self.slice(start, self.pos))
        } else {
            None
        }
    }

    /// Decode the escape sequence at the current position. `self.pos` must
    /// sit on the character *after* the backslash. Returns `None` at EOF.
    /// Supported: `\n \t \r \0 \\ \" \'` and `\u{XXXX}` (Rust-style unicode
    /// escape). Unknown escapes pass the escaped character through verbatim.
    fn decode_escape(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.advance();
        let decoded = match ch {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            '\\' => '\\',
            '"' => '"',
            '\'' => '\'',
            'u' => {
                if self.peek() == Some('{') {
                    self.advance();
                    let mut hex = String::new();
                    while let Some(c) = self.peek() {
                        if c == '}' {
                            self.advance();
                            break;
                        }
                        hex.push(c);
                        self.advance();
                    }
                    u32::from_str_radix(&hex, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .unwrap_or('\u{FFFD}')
                } else {
                    'u'
                }
            }
            other => other,
        };
        Some(decoded)
    }

    /// Read a simple (non-interpolated) quoted run — used for character
    /// literals. Escape sequences are decoded. Returns `None` when the quote
    /// is never closed. Single-quoted runs may span a newline (historic
    /// behavior); double-quoted runs may not.
    fn read_quoted(&mut self, quote: char) -> Option<String> {
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return None,
                Some('"') if quote == '"' => {
                    self.advance();
                    return Some(out);
                }
                Some('\'') if quote == '\'' => {
                    self.advance();
                    return Some(out);
                }
                Some('\n') if quote != '\'' => return None,
                Some('\\') => {
                    self.advance();
                    out.push(self.decode_escape()?);
                }
                Some(c) => {
                    self.advance();
                    out.push(c);
                }
            }
        }
    }

    /// Collect the raw text of a `${...}` interpolation expression. Called
    /// with `self.pos` just after the opening `{`; consumes through the
    /// matching `}`. Nested braces and nested string literals are tracked so
    /// a `}` inside a string does not close the expression.
    fn read_interp_expr_raw(&mut self) -> Option<String> {
        let mut depth = 1usize;
        let mut out = String::new();
        let mut in_str: Option<char> = None;
        loop {
            let c = self.peek()?;
            if let Some(q) = in_str {
                out.push(c);
                self.advance();
                if c == '\\' {
                    if let Some(e) = self.peek() {
                        out.push(e);
                        self.advance();
                    }
                } else if c == q {
                    in_str = None;
                }
                continue;
            }
            match c {
                '{' => {
                    depth += 1;
                    out.push(c);
                    self.advance();
                }
                '}' => {
                    self.advance();
                    depth -= 1;
                    if depth == 0 {
                        return Some(out);
                    }
                    out.push(c);
                }
                '"' | '\'' | '`' => {
                    in_str = Some(c);
                    out.push(c);
                    self.advance();
                }
                _ => {
                    out.push(c);
                    self.advance();
                }
            }
        }
    }

    /// Push one string-literal token for `text`.
    fn string_token(&self, text: String, span: Span) -> LexerToken {
        let display = format!("\"{}\"", text);
        LexerToken::new(
            TokenKind::Literal(LiteralValue::String_(text)),
            display,
            span,
        )
    }

    /// Scan a double-quoted string, starting with `self.pos` on the opening
    /// quote. Emits one or more tokens:
    ///
    /// - without interpolation (or without `$`): a single `String_` literal;
    /// - with interpolation: the chunks are joined with `+` so the parser's
    ///   existing binary-`+` handling performs the concatenation. `$name`
    ///   lexes as the identifier, `${expr}` as a parenthesized token run
    ///   `(expr)` (the parentheses preserve precedence). Escape sequences
    ///   are decoded in every chunk.
    ///
    /// Returns `None` when the string is unterminated (caller reports the
    /// error). Returns `Some(tokens)` otherwise; tokens for pieces after the
    /// first are queued in `self.pending`.
    fn scan_double_quoted(&mut self, _span_start: usize) -> Option<Vec<LexerToken>> {
        let allow_interp = self.profile.syntax.string_interpolation;
        let mut tokens: Vec<LexerToken> = Vec::new();
        let mut chunk = String::new();
        let mut chunk_start = self.pos + 1;

        // Join the pieces with `+`: the parser's Pratt loop folds
        // `str + ident + str` into nested `Binary { op: Add }` expressions,
        // which both the type checker (string concat) and the interpreter
        // evaluate as concatenation.
        let push_add = |tokens: &mut Vec<LexerToken>, span: Span| {
            tokens.push(LexerToken::new(
                TokenKind::Operator(OperatorId::ADD),
                "+".to_string(),
                span,
            ));
        };

        loop {
            match self.peek() {
                None | Some('\n') => return None,
                Some('"') => {
                    self.advance();
                    break;
                }
                Some('\\') => {
                    self.advance();
                    chunk.push(self.decode_escape()?);
                }
                Some('$') if allow_interp => {
                    self.advance(); // consume `$`
                    match self.peek() {
                        Some('{') => {
                            self.advance(); // consume `{`
                            let expr_start = self.pos;
                            let inner = self.read_interp_expr_raw()?;
                            // Flush the literal chunk before the hole.
                            if !chunk.is_empty() {
                                let span = Span::new(chunk_start as u32, (expr_start - 2) as u32);
                                if !tokens.is_empty() {
                                    push_add(&mut tokens, span);
                                }
                                tokens.push(self.string_token(std::mem::take(&mut chunk), span));
                            }
                            // Lex the expression with a sub-lexer over the
                            // raw inner text and shift its spans into place.
                            let mut sub = Lexer::new(&inner, self.file_id, self.profile);
                            let sub_tokens = sub.tokenize();
                            for e in sub.errors() {
                                self.errors.push(LexerError::new(
                                    e.message.clone(),
                                    Span::new(
                                        e.span.start + expr_start as u32,
                                        e.span.end + expr_start as u32,
                                    ),
                                ));
                            }
                            if !tokens.is_empty() {
                                push_add(
                                    &mut tokens,
                                    Span::new(expr_start as u32, expr_start as u32),
                                );
                            }
                            tokens.push(LexerToken::new(
                                TokenKind::OpenParen,
                                "(".to_string(),
                                Span::new((expr_start - 1) as u32, expr_start as u32),
                            ));
                            for t in sub_tokens {
                                let span = Span::new(
                                    t.span.start + expr_start as u32,
                                    t.span.end + expr_start as u32,
                                );
                                tokens.push(LexerToken::new(t.kind, t.text, span));
                            }
                            tokens.push(LexerToken::new(
                                TokenKind::CloseParen,
                                ")".to_string(),
                                Span::new(self.pos as u32, (self.pos + 1) as u32),
                            ));
                            chunk_start = self.pos;
                        }
                        Some(c) if self.is_ident_start(c) => {
                            let name_start = self.pos;
                            while let Some(c2) = self.peek() {
                                if self.is_ident_continue(c2) {
                                    self.advance();
                                } else {
                                    break;
                                }
                            }
                            let name = self.slice(name_start, self.pos);
                            let span = Span::new(name_start as u32, self.pos as u32);
                            if !chunk.is_empty() {
                                let cspan = Span::new(chunk_start as u32, name_start as u32);
                                if !tokens.is_empty() {
                                    push_add(&mut tokens, cspan);
                                }
                                tokens.push(self.string_token(std::mem::take(&mut chunk), cspan));
                            }
                            if !tokens.is_empty() {
                                push_add(&mut tokens, span);
                            }
                            let kind = match self.profile.natural.keywords.get(&name) {
                                Some(&kw) => TokenKind::Keyword(kw),
                                None => TokenKind::Identifier,
                            };
                            tokens.push(LexerToken::new(kind, name, span));
                            chunk_start = self.pos;
                        }
                        _ => {
                            // Lone `$` (e.g. `"cost: $5"`) is literal text.
                            chunk.push('$');
                        }
                    }
                }
                Some(c) => {
                    self.advance();
                    chunk.push(c);
                }
            }
        }

        // Flush the trailing literal chunk.
        if !chunk.is_empty() || tokens.is_empty() {
            let span = Span::new(chunk_start as u32, (self.pos - 1) as u32);
            if !tokens.is_empty() {
                push_add(&mut tokens, span);
            }
            tokens.push(self.string_token(chunk, span));
        }

        // 선행 홀(`"${a} ..."`)은 첫 토큰이 문자열 리터럴이 아니라
        // `Int + String` 타입 오류가 된다. 빈 문자열 + 를 앞에 붙여
        // 연결이 항상 문자열 연결이 되게 한다 — `"${a}"` 단독도
        // Int가 아니라 String을 산출하게 되어 타입이 일관된다.
        if let Some(first) = tokens.first() {
            if !matches!(first.kind, TokenKind::Literal(LiteralValue::String_(_))) {
                let span = Span::new(chunk_start as u32, chunk_start as u32);
                let mut head = vec![
                    self.string_token(String::new(), span),
                    LexerToken::new(TokenKind::Operator(OperatorId::ADD), "+".to_string(), span),
                ];
                head.append(&mut tokens);
                tokens = head;
            }
        }

        // All pieces after the first are drained by scan_token from the
        // pending queue.
        let first = tokens.remove(0);
        self.pending.extend(tokens);
        Some(vec![first])
    }

    fn handle_indentation(&mut self) -> Vec<LexerToken> {
        let mut tokens = Vec::new();

        // Walk blank / comment-only lines, then measure the indent of the
        // first content line. A line that starts directly with content
        // (depth 0) must still emit Dedent tokens when the stack is deeper.
        loop {
            match self.peek() {
                Some('\n') => {
                    self.advance();
                    self.at_line_start = true;
                }
                Some(c) if c.is_whitespace() => {
                    // Measure leading whitespace of this line.
                    let mut depth: u32 = 0;
                    while let Some(ws) = self.peek() {
                        match ws {
                            ' ' => {
                                self.advance();
                                depth += 1;
                            }
                            '\t' => {
                                self.advance();
                                depth += 4;
                            }
                            '\r' => {
                                self.advance();
                            } // CRLF: don't count
                            _ => break,
                        }
                    }
                    match self.peek() {
                        Some('#') => {
                            // Comment-only line: consume through end of line,
                            // then keep scanning for the next content line.
                            while let Some(c) = self.peek() {
                                if c == '\n' {
                                    break;
                                }
                                self.advance();
                            }
                            self.start = self.pos;
                            continue;
                        }
                        Some('\n') | None => {
                            // Blank line: no layout change.
                            self.start = self.pos;
                            continue;
                        }
                        _ => {
                            let current = self.indent_stack.current();
                            let span = self.current_span();
                            if depth > current {
                                self.indent_stack.depths.push(depth);
                                tokens.push(LexerToken::new(
                                    TokenKind::Indent,
                                    " ".repeat(depth as usize),
                                    span,
                                ));
                            } else if depth < current {
                                let mut dedents = self.indent_stack.push(depth);
                                while let Some(d) = dedents.pop() {
                                    tokens.push(LexerToken::new(
                                        TokenKind::Dedent,
                                        " ".repeat(d as usize),
                                        span,
                                    ));
                                }
                            }
                            self.start = self.pos;
                            break;
                        }
                    }
                }
                _ => {
                    // Content at (possibly) column 0: dedent to 0 if needed.
                    let current = self.indent_stack.current();
                    if current > 0 {
                        let mut dedents = self.indent_stack.push(0);
                        while let Some(d) = dedents.pop() {
                            tokens.push(LexerToken::new(
                                TokenKind::Dedent,
                                " ".repeat(d as usize),
                                Span::zero(),
                            ));
                        }
                    }
                    break;
                }
            }
        }

        for d in self.pending_dedents.drain(..) {
            tokens.push(LexerToken::new(
                TokenKind::Dedent,
                " ".repeat(d as usize),
                Span::zero(),
            ));
        }

        tokens
    }

    fn scan_token(&mut self) -> Option<LexerToken> {
        // Interpolated strings queue multiple tokens; drain them first.
        if let Some(t) = self.pending.pop_front() {
            return Some(t);
        }
        self.start = self.pos;
        let span_start = self.pos;

        if self.is_at_end() {
            return None;
        }

        let ch = self.advance()?;

        match ch {
            '\n' => {
                if self.profile.syntax.indent_based {
                    self.at_line_start = true;
                    let span = Span::new(span_start as u32, self.pos as u32);
                    return Some(LexerToken::new(TokenKind::Newline, "\\n".to_string(), span));
                }
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(TokenKind::Newline, "\\n".to_string(), span))
            }
            ' ' | '\t' | '\r' => {
                while let Some(c) = self.peek() {
                    if c == ' ' || c == '\t' || c == '\r' {
                        self.advance();
                    } else {
                        break;
                    }
                }
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(
                    TokenKind::Whitespace,
                    self.slice(span_start, self.pos),
                    span,
                ))
            }
            '#' => {
                while let Some(c) = self.peek() {
                    if c == '\n' {
                        break;
                    }
                    self.advance();
                }
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(
                    TokenKind::Comment,
                    self.slice(span_start, self.pos),
                    span,
                ))
            }
            '/' if self.peek() == Some('/') => {
                // Line comment `// ...`
                self.advance();
                while let Some(c) = self.peek() {
                    if c == '\n' {
                        break;
                    }
                    self.advance();
                }
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(
                    TokenKind::Comment,
                    self.slice(span_start, self.pos),
                    span,
                ))
            }
            '/' if self.peek() == Some('*') => {
                // Block comment `/* ... */` (nesting-aware, per the PRD).
                self.advance();
                let mut depth = 1usize;
                while depth > 0 {
                    match self.peek() {
                        None => break,
                        Some('*') if self.peek_n(1) == Some('/') => {
                            self.advance();
                            self.advance();
                            depth -= 1;
                        }
                        Some('/') if self.peek_n(1) == Some('*') => {
                            self.advance();
                            self.advance();
                            depth += 1;
                        }
                        Some(_) => {
                            self.advance();
                        }
                    }
                }
                let span = Span::new(span_start as u32, self.pos as u32);
                if depth > 0 {
                    self.errors.push(LexerError::new(
                        "Unterminated block comment".to_string(),
                        span,
                    ));
                }
                Some(LexerToken::new(
                    TokenKind::Comment,
                    self.slice(span_start, self.pos),
                    span,
                ))
            }
            '"' => Some(match self.scan_double_quoted(span_start) {
                Some(tokens) => tokens.into_iter().next().unwrap_or_else(|| {
                    LexerToken::new(
                        TokenKind::Literal(LiteralValue::String_(String::new())),
                        "\"\"".to_string(),
                        self.current_span(),
                    )
                }),
                None => {
                    self.errors.push(LexerError::new(
                        "Unterminated string".to_string(),
                        self.current_span(),
                    ));
                    LexerToken::new(
                        TokenKind::Error("Unterminated string".to_string()),
                        self.slice(span_start, self.pos),
                        self.current_span(),
                    )
                }
            }),
            '\'' => {
                if self.peek() == Some('\'') {
                    self.advance();
                    let span = Span::new(span_start as u32, self.pos as u32);
                    Some(LexerToken::new(
                        TokenKind::Literal(LiteralValue::Char('\0')),
                        "''".to_string(),
                        span,
                    ))
                } else {
                    match self.read_quoted('\'') {
                        Some(t) => {
                            let ch = t.chars().next().unwrap_or('\0');
                            let span = Span::new(span_start as u32, self.pos as u32);
                            let display = format!("'{}'", t);
                            Some(LexerToken::new(
                                TokenKind::Literal(LiteralValue::Char(ch)),
                                display,
                                span,
                            ))
                        }
                        None => {
                            let span = Span::new(span_start as u32, self.pos as u32);
                            self.errors
                                .push(LexerError::new("Unterminated character".to_string(), span));
                            Some(LexerToken::new(
                                TokenKind::Error("Unterminated character".to_string()),
                                self.slice(span_start, self.pos),
                                span,
                            ))
                        }
                    }
                }
            }
            '`' => {
                let start = self.pos;
                while let Some(c) = self.peek() {
                    if c == '`' {
                        self.advance();
                        break;
                    }
                    self.advance();
                }
                let span = Span::new(span_start as u32, self.pos as u32);
                let text = self.slice(start, self.pos - 1);
                let display = format!("`{}`", text);
                Some(LexerToken::new(
                    TokenKind::Literal(LiteralValue::String_(text)),
                    display,
                    span,
                ))
            }
            '0'..='9' => {
                self.pos -= 1;
                if let Some(num) = self.read_number() {
                    let span = Span::new(span_start as u32, self.pos as u32);
                    // 숫자 파싱 실패(진법 오류·오버플로)는 조용한 Int(0) 대신
                    // 렉서 오류로 기록한다(E7). 파서/체커가 이를 표면화한다.
                    let value = match self.parse_number(&num) {
                        Some(v) => v,
                        None => {
                            self.errors.push(LexerError::new(
                                format!("invalid number literal '{}'", num),
                                span,
                            ));
                            LiteralValue::Int(0)
                        }
                    };
                    Some(LexerToken::new(TokenKind::Literal(value), num, span))
                } else {
                    let span = Span::new(span_start as u32, self.pos as u32);
                    Some(LexerToken::new(
                        TokenKind::Error("Invalid number".to_string()),
                        ch.to_string(),
                        span,
                    ))
                }
            }
            '(' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(TokenKind::OpenParen, "(".to_string(), span))
            }
            ')' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(
                    TokenKind::CloseParen,
                    ")".to_string(),
                    span,
                ))
            }
            '[' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(
                    TokenKind::OpenBracket,
                    "[".to_string(),
                    span,
                ))
            }
            ']' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(
                    TokenKind::CloseBracket,
                    "]".to_string(),
                    span,
                ))
            }
            '{' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(TokenKind::OpenBrace, "{".to_string(), span))
            }
            '}' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(
                    TokenKind::CloseBrace,
                    "}".to_string(),
                    span,
                ))
            }
            ',' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(TokenKind::Comma, ",".to_string(), span))
            }
            ';' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(TokenKind::Semi, ";".to_string(), span))
            }
            ':' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                if self.peek() == Some(':') {
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::DOUBLE_COLON),
                        "::".to_string(),
                        span,
                    ))
                } else {
                    Some(LexerToken::new(TokenKind::Colon, ":".to_string(), span))
                }
            }
            '.' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                if self.peek() == Some('.') {
                    self.advance();
                    if self.peek() == Some('=') {
                        self.advance();
                        Some(LexerToken::new(
                            TokenKind::Operator(OperatorId::DOTDOTEQ),
                            "..=".to_string(),
                            span,
                        ))
                    } else {
                        Some(LexerToken::new(
                            TokenKind::Operator(OperatorId::DOTDOT),
                            "..".to_string(),
                            span,
                        ))
                    }
                } else {
                    Some(LexerToken::new(TokenKind::Dot, ".".to_string(), span))
                }
            }
            '+' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                if self.peek() == Some('=') {
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::ADD_ASSIGN),
                        "+=".to_string(),
                        span,
                    ))
                } else {
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::ADD),
                        "+".to_string(),
                        span,
                    ))
                }
            }
            '-' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                if self.peek() == Some('>') {
                    self.advance();
                    Some(LexerToken::new(TokenKind::Arrow, "->".to_string(), span))
                } else if self.peek() == Some('=') {
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::SUB_ASSIGN),
                        "-=".to_string(),
                        span,
                    ))
                } else {
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::SUB),
                        "-".to_string(),
                        span,
                    ))
                }
            }
            '*' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                if self.peek() == Some('=') {
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::MUL_ASSIGN),
                        "*=".to_string(),
                        span,
                    ))
                } else {
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::MUL),
                        "*".to_string(),
                        span,
                    ))
                }
            }
            '/' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                if self.peek() == Some('=') {
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::DIV_ASSIGN),
                        "/=".to_string(),
                        span,
                    ))
                } else {
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::DIV),
                        "/".to_string(),
                        span,
                    ))
                }
            }
            '%' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                // `x %= 2`가 `x % = 2`로 분리돼 파싱 실패하던 버그(A2) 수정 —
                // 다른 복합 대입들과 동일한 2글자 조합 경로를 제공한다.
                if self.peek() == Some('=') {
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::REM_ASSIGN),
                        "%=".to_string(),
                        span,
                    ))
                } else {
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::REM),
                        "%".to_string(),
                        span,
                    ))
                }
            }
            '=' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                if self.peek() == Some('=') {
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::EQ),
                        "==".to_string(),
                        span,
                    ))
                } else if self.peek() == Some('>') {
                    self.advance();
                    Some(LexerToken::new(TokenKind::FatArrow, "=>".to_string(), span))
                } else {
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::ASSIGN),
                        "=".to_string(),
                        span,
                    ))
                }
            }
            '!' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                if self.peek() == Some('=') {
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::NE),
                        "!=".to_string(),
                        span,
                    ))
                } else {
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::LNOT),
                        "!".to_string(),
                        span,
                    ))
                }
            }
            '<' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                if self.peek() == Some('=') {
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::LE),
                        "<=".to_string(),
                        span,
                    ))
                } else if self.peek() == Some('<') {
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::SHL),
                        "<<".to_string(),
                        span,
                    ))
                } else {
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::LT),
                        "<".to_string(),
                        span,
                    ))
                }
            }
            '>' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                if self.peek() == Some('=') {
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::GE),
                        ">=".to_string(),
                        span,
                    ))
                } else if self.peek() == Some('>') {
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::SHR),
                        ">>".to_string(),
                        span,
                    ))
                } else {
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::GT),
                        ">".to_string(),
                        span,
                    ))
                }
            }
            '&' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                if self.peek() == Some('&') {
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::LAND),
                        "&&".to_string(),
                        span,
                    ))
                } else {
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::BITAND),
                        "&".to_string(),
                        span,
                    ))
                }
            }
            '|' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                if self.peek() == Some('|') {
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::LOR),
                        "||".to_string(),
                        span,
                    ))
                } else if self.peek() == Some('>') {
                    // 파이프 연산자(A3) — `x |> f(...)` 형태의 좌측 값 전달.
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::PIPE),
                        "|>".to_string(),
                        span,
                    ))
                } else {
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::BITOR),
                        "|".to_string(),
                        span,
                    ))
                }
            }
            '^' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(
                    TokenKind::Operator(OperatorId::BITXOR),
                    "^".to_string(),
                    span,
                ))
            }
            '~' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(
                    TokenKind::Operator(OperatorId::BITNOT),
                    "~".to_string(),
                    span,
                ))
            }
            '?' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                if self.peek() == Some('?') {
                    self.advance();
                    Some(LexerToken::new(
                        TokenKind::Operator(OperatorId::QUEST_QUEST),
                        "??".to_string(),
                        span,
                    ))
                } else {
                    Some(LexerToken::new(TokenKind::Question, "?".to_string(), span))
                }
            }
            '@' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(TokenKind::At, "@".to_string(), span))
            }
            '$' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                Some(LexerToken::new(TokenKind::Dollar, "$".to_string(), span))
            }
            '_' => {
                let span = Span::new(span_start as u32, self.pos as u32);
                if self.peek() == Some('_') && self.peek_n(1) == Some('_') {
                    self.advance();
                    self.advance();
                    while let Some(c) = self.peek() {
                        if c == '_' && self.peek_n(1) == Some('_') {
                            self.advance();
                            self.advance();
                            break;
                        }
                        self.advance();
                    }
                    let text = self.slice(span_start, self.pos);
                    Some(LexerToken::new(TokenKind::Identifier, text, span))
                } else {
                    Some(LexerToken::new(
                        TokenKind::Underscore,
                        "_".to_string(),
                        span,
                    ))
                }
            }
            _ => {
                let span = Span::new(span_start as u32, self.pos as u32);
                if self.is_ident_start(ch) {
                    self.pos -= 1;
                    if let Some(text) = self.read_ident() {
                        let span = Span::new(span_start as u32, self.pos as u32);
                        if let Some(&kw_id) = self.profile.natural.keywords.get(&text) {
                            Some(LexerToken::new(TokenKind::Keyword(kw_id), text, span))
                        } else {
                            Some(LexerToken::new(TokenKind::Identifier, text, span))
                        }
                    } else {
                        Some(LexerToken::new(
                            TokenKind::Error(format!("Invalid identifier")),
                            ch.to_string(),
                            span,
                        ))
                    }
                } else {
                    Some(LexerToken::new(
                        TokenKind::Error(format!("Unexpected character: {}", ch)),
                        ch.to_string(),
                        span,
                    ))
                }
            }
        }
    }

    /// 숫자 파싱. 실패 시 None — 호출부가 렉서 오류로 기록한다(이전에는
    /// 조용한 Int(0)으로 삼켜 잘못된 프로그램이 통과됐다).
    fn parse_number(&self, text: &str) -> Option<LiteralValue> {
        // 언더스코어 구분자 제거 — read_number가 위치만 검증하고
        // 실제 파싱은 정제된 문자열로 수행한다.
        let cleaned = text.replace('_', "");
        let text = cleaned.as_str();
        let lower = text.to_lowercase();
        let (text, base) = if lower.starts_with("0x") {
            (&text[2..], 16)
        } else if lower.starts_with("0b") {
            (&text[2..], 2)
        } else if lower.starts_with("0o") {
            (&text[2..], 8)
        } else {
            (text, 10)
        };

        if base != 10 {
            if let Ok(val) = u64::from_str_radix(text, base) {
                return Some(LiteralValue::Int(val as i64));
            }
        }

        if lower.contains('.') || lower.contains('e') {
            if let Ok(val) = text.parse::<f64>() {
                return Some(LiteralValue::Float(val));
            }
        } else {
            if let Ok(val) = text.parse::<i64>() {
                return Some(LiteralValue::Int(val));
            }
            if let Ok(val) = text.parse::<u64>() {
                return Some(LiteralValue::Int(val as i64));
            }
        }

        None
    }

    pub fn tokenize(&mut self) -> Vec<LexerToken> {
        let mut tokens = Vec::new();

        while !self.is_at_end() || !self.pending.is_empty() {
            if self.profile.syntax.indent_based && self.at_line_start && self.pending.is_empty() {
                let indent_tokens = self.handle_indentation();
                tokens.extend(indent_tokens);
                if self.is_at_end() && self.pending.is_empty() {
                    break;
                }
            }

            if self.pending.is_empty() {
                self.start = self.pos;
                self.skip_whitespace();

                if self.is_at_end() {
                    break;
                }
            }

            if let Some(token) = self.scan_token() {
                match token.kind {
                    TokenKind::Whitespace | TokenKind::Comment => continue,
                    TokenKind::Newline => {
                        if self.profile.syntax.indent_based {
                            tokens.push(token);
                        } else {
                            continue;
                        }
                    }
                    _ => tokens.push(token),
                }
            }
        }

        if self.profile.syntax.indent_based {
            while self.indent_stack.depths.len() > 1 {
                self.indent_stack.depths.pop();
                tokens.push(LexerToken::new(
                    TokenKind::Dedent,
                    "".to_string(),
                    Span::zero(),
                ));
            }
        }

        tokens
    }

    pub fn errors(&self) -> &[LexerError] {
        &self.errors
    }
}

/// `LexerToken`(실제 바이트 span 포함) 리스트를 반환하는 토큰화.
/// 파서가 `SpannedToken`으로 span을 보존해야 하는 경로(디버거 줄
/// 매핑 등)에서 사용한다. `tokenize`는 `Token`으로 span을 버린다.
pub fn tokenize_lexed(
    source: &str,
    file_id: FileId,
    profile: &LanguageProfile,
) -> (Vec<LexerToken>, Vec<LexerError>) {
    let source = source.strip_prefix('\u{FEFF}').unwrap_or(source);
    let mut lexer = Lexer::new(source, file_id, profile);
    let tokens = lexer.tokenize();
    (tokens, lexer.errors().to_vec())
}

pub fn tokenize(
    source: &str,
    file_id: FileId,
    profile: &LanguageProfile,
    symbols: &mut SymbolTable,
) -> (Vec<Token>, Vec<LexerError>) {
    // UTF-8 BOM(U+FEFF) 제거 — Windows 에디터가 BOM 붙은 UTF-8로 저장하면
    // 첫 문자가 알파벳이 아닌 관계로 파서가 첫 항목을 인식하지 못했다
    // (write 툴 파일은 BOM 없어 통과, Set-Content 파일은 BOM 있어 실패).
    let source = source.strip_prefix('\u{FEFF}').unwrap_or(source);
    let mut lexer = Lexer::new(source, file_id, profile);
    let lexer_tokens = lexer.tokenize();
    let tokens: Vec<Token> = lexer_tokens
        .into_iter()
        .map(|t| t.to_token(symbols))
        .collect();
    (tokens, lexer.errors().to_vec())
}

fn unicode_is_cjk(ch: char) -> bool {
    matches!(ch,
        '\u{4E00}'..='\u{9FFF}' |
        '\u{3400}'..='\u{4DBF}' |
        '\u{20000}'..='\u{2A6DF}' |
        '\u{2A700}'..='\u{2B73F}' |
        '\u{2B740}'..='\u{2B81F}' |
        '\u{2B820}'..='\u{2CEAF}' |
        '\u{2F800}'..='\u{2FA1F}'
    )
}

fn unicode_is_arabic(ch: char) -> bool {
    matches!(ch,
        '\u{0600}'..='\u{06FF}' |
        '\u{0750}'..='\u{077F}' |
        '\u{08A0}'..='\u{08FF}' |
        '\u{FB50}'..='\u{FDFF}' |
        '\u{FE70}'..='\u{FEFF}' |
        '\u{10E60}'..='\u{10E7F}'
    )
}

fn unicode_is_hebrew(ch: char) -> bool {
    matches!(ch, '\u{0590}'..='\u{05FF}')
}

fn unicode_is_thai(ch: char) -> bool {
    matches!(ch, '\u{0E00}'..='\u{0E7F}')
}

fn unicode_is_devanagari(ch: char) -> bool {
    matches!(ch,
        '\u{0900}'..='\u{097F}' |
        '\u{A8E0}'..='\u{A8FF}'
    )
}

fn unicode_is_hangul(ch: char) -> bool {
    matches!(ch,
        '\u{AC00}'..='\u{D7AF}' |
        '\u{1100}'..='\u{11FF}' |
        '\u{3130}'..='\u{318F}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ko_token::KeywordId;
    use ko_udl::NaturalLanguageProfile;

    fn make_profile() -> LanguageProfile {
        LanguageProfile {
            name: "test".to_string(),
            syntax: ko_udl::SyntaxProfile::default(),
            natural: NaturalLanguageProfile::english(),
        }
    }

    #[test]
    fn test_basic_tokens() {
        let source = "fn main() {}";
        let profile = make_profile();
        let mut symbols = SymbolTable::new();
        let (tokens, _) = tokenize(source, FileId::new(0), &profile, &mut symbols);

        assert!(tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Keyword(KeywordId::FUNCTION))));
        assert!(tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Identifier)));
    }

    #[test]
    fn test_unicode_identifiers() {
        let source = "함수 출력 변수";
        let profile = make_profile();
        let mut symbols = SymbolTable::new();
        let (tokens, _) = tokenize(source, FileId::new(0), &profile, &mut symbols);

        assert!(tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Identifier)));
    }

    #[test]
    fn test_numbers() {
        let source = "42 3.14 0xFF 0b1010 0o77";
        let profile = make_profile();
        let mut symbols = SymbolTable::new();
        let (tokens, _) = tokenize(source, FileId::new(0), &profile, &mut symbols);

        assert!(tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Literal(LiteralValue::Int(42)))));
        assert!(tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Literal(LiteralValue::Float(_)))));
    }

    #[test]
    fn test_string_literals() {
        let source = r#""hello" "world""#;
        let profile = make_profile();
        let mut symbols = SymbolTable::new();
        let (tokens, _) = tokenize(source, FileId::new(0), &profile, &mut symbols);

        assert!(tokens.iter().any(|t| match &t.kind {
            TokenKind::Literal(LiteralValue::String_(s)) => s == "hello",
            _ => false,
        }));
    }

    #[test]
    fn test_operators() {
        let source = "+ - * / == != <= >= -> => .. ..=";
        let profile = make_profile();
        let mut symbols = SymbolTable::new();
        let (tokens, _) = tokenize(source, FileId::new(0), &profile, &mut symbols);

        assert!(tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Operator(OperatorId::ADD))));
        assert!(tokens.iter().any(|t| matches!(t.kind, TokenKind::Arrow)));
        assert!(tokens.iter().any(|t| matches!(t.kind, TokenKind::FatArrow)));
    }

    #[test]
    fn test_punctuation() {
        let source = "(){}[],;:";
        let profile = make_profile();
        let mut symbols = SymbolTable::new();
        let (tokens, _) = tokenize(source, FileId::new(0), &profile, &mut symbols);

        assert!(tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::OpenParen)));
        assert!(tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::CloseParen)));
        assert!(tokens.iter().any(|t| matches!(t.kind, TokenKind::Comma)));
        assert!(tokens.iter().any(|t| matches!(t.kind, TokenKind::Semi)));
    }

    #[test]
    fn test_comments() {
        let source = "x # this is a comment";
        let profile = make_profile();
        let mut symbols = SymbolTable::new();
        let (tokens, _) = tokenize(source, FileId::new(0), &profile, &mut symbols);

        assert!(tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Identifier)));
        assert!(!tokens.iter().any(|t| matches!(t.kind, TokenKind::Comment)));
    }

    #[test]
    fn test_cjk_identifiers() {
        let source = "函数 main 日本語";
        let profile = make_profile();
        let mut symbols = SymbolTable::new();
        let (tokens, _) = tokenize(source, FileId::new(0), &profile, &mut symbols);

        assert!(
            tokens
                .iter()
                .filter(|t| matches!(t.kind, TokenKind::Identifier))
                .count()
                >= 3
        );
    }

    #[test]
    fn test_arabic_identifiers() {
        let source = "دالةMain دالة";
        let profile = make_profile();
        let mut symbols = SymbolTable::new();
        let (tokens, _) = tokenize(source, FileId::new(0), &profile, &mut symbols);

        assert!(tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Identifier)));
    }

    #[test]
    fn test_mixed_unicode() {
        let source = "함수 print(日本語, العربية)";
        let profile = make_profile();
        let mut symbols = SymbolTable::new();
        let (tokens, _) = tokenize(source, FileId::new(0), &profile, &mut symbols);

        assert!(tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Identifier)));
        assert!(tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::OpenParen)));
    }

    // -----------------------------------------------------------------------
    // String escape sequences (Step 1.4)
    // -----------------------------------------------------------------------

    fn lex_string(source: &str) -> (Vec<LexerToken>, Vec<LexerError>) {
        let profile = make_profile();
        let mut lexer = Lexer::new(source, FileId::new(0), &profile);
        let tokens = lexer.tokenize();
        (tokens, lexer.errors().to_vec())
    }

    fn string_value(tokens: &[LexerToken]) -> Option<String> {
        tokens.iter().find_map(|t| match &t.kind {
            TokenKind::Literal(LiteralValue::String_(s)) => Some(s.clone()),
            _ => None,
        })
    }

    #[test]
    fn test_string_escapes() {
        let (tokens, errors) = lex_string(r#""a\nb\tc\\d\"e\r\0""#);
        assert!(errors.is_empty(), "errors = {:?}", errors);
        let v = string_value(&tokens).expect("string token");
        assert_eq!(v, "a\nb\tc\\d\"e\r\0");
    }

    #[test]
    fn test_string_unicode_escape() {
        let (tokens, errors) = lex_string(r#""\u{41}\u{1F600}""#);
        assert!(errors.is_empty(), "errors = {:?}", errors);
        let v = string_value(&tokens).expect("string token");
        assert_eq!(v, "A\u{1F600}");
    }

    #[test]
    fn test_string_unknown_escape_passes_through() {
        let (tokens, errors) = lex_string(r#""\q""#);
        assert!(errors.is_empty(), "errors = {:?}", errors);
        assert_eq!(string_value(&tokens).unwrap(), "q");
    }

    #[test]
    fn test_char_escapes() {
        let (tokens, errors) = lex_string(r"'\n' '\\'");
        assert!(errors.is_empty(), "errors = {:?}", errors);
        let chars: Vec<char> = tokens
            .iter()
            .filter_map(|t| match t.kind {
                TokenKind::Literal(LiteralValue::Char(c)) => Some(c),
                _ => None,
            })
            .collect();
        assert_eq!(chars, vec!['\n', '\\']);
    }

    #[test]
    fn test_unterminated_string_reports() {
        let (_, errors) = lex_string("\"oops");
        assert!(errors
            .iter()
            .any(|e| e.message.contains("Unterminated string")));
    }

    // -----------------------------------------------------------------------
    // String interpolation (Step 1.4)
    // -----------------------------------------------------------------------

    #[test]
    fn test_interpolation_simple_name() {
        let (tokens, errors) = lex_string(r#""Hello $name!""#);
        assert!(errors.is_empty(), "errors = {:?}", errors);
        // "Hello " + name + "!"
        let kinds: Vec<&TokenKind> = tokens.iter().map(|t| &t.kind).collect();
        assert_eq!(
            kinds,
            vec![
                &TokenKind::Literal(LiteralValue::String_("Hello ".to_string())),
                &TokenKind::Operator(OperatorId::ADD),
                &TokenKind::Identifier,
                &TokenKind::Operator(OperatorId::ADD),
                &TokenKind::Literal(LiteralValue::String_("!".to_string())),
            ]
        );
        // The identifier keeps its text.
        let ident = tokens
            .iter()
            .find(|t| t.kind == TokenKind::Identifier)
            .expect("identifier token");
        assert_eq!(ident.text, "name");
    }

    #[test]
    fn test_interpolation_braced_expr() {
        let (tokens, errors) = lex_string(r#""n=${1 + 2}""#);
        assert!(errors.is_empty(), "errors = {:?}", errors);
        // "n=" + (1 + 2)  — parens preserve precedence.
        let kinds: Vec<&TokenKind> = tokens.iter().map(|t| &t.kind).collect();
        assert_eq!(
            kinds,
            vec![
                &TokenKind::Literal(LiteralValue::String_("n=".to_string())),
                &TokenKind::Operator(OperatorId::ADD),
                &TokenKind::OpenParen,
                &TokenKind::Literal(LiteralValue::Int(1)),
                &TokenKind::Operator(OperatorId::ADD),
                &TokenKind::Literal(LiteralValue::Int(2)),
                &TokenKind::CloseParen,
            ]
        );
    }

    #[test]
    fn test_interpolation_only_variable() {
        // `"$x"`는 선행 리터럴 청크가 없으므로 빈 문자열 + 를 앞에 붙인다 —
        // 보간 결과가 항상 String이 되도록 하기 위함.
        let (tokens, errors) = lex_string("\"$x\"");
        assert!(errors.is_empty(), "errors = {:?}", errors);
        let kinds: Vec<&TokenKind> = tokens.iter().map(|t| &t.kind).collect();
        assert_eq!(
            kinds,
            vec![
                &TokenKind::Literal(LiteralValue::String_(String::new())),
                &TokenKind::Operator(OperatorId::ADD),
                &TokenKind::Identifier,
            ]
        );
    }

    #[test]
    fn test_interpolation_adjacent_holes() {
        let (tokens, errors) = lex_string("\"$a $b\"");
        assert!(errors.is_empty(), "errors = {:?}", errors);
        let idents: Vec<&str> = tokens
            .iter()
            .filter(|t| t.kind == TokenKind::Identifier)
            .map(|t| t.text.as_str())
            .collect();
        assert_eq!(idents, vec!["a", "b"]);
        // Plus signs join the pieces ("" + a, " ", b) — 선행 홀이라
        // 빈 문자열 + 가 추가되어 총 3개.
        assert_eq!(
            tokens
                .iter()
                .filter(|t| t.kind == TokenKind::Operator(OperatorId::ADD))
                .count(),
            3
        );
    }

    #[test]
    fn test_interpolation_lone_dollar_is_literal() {
        let (tokens, errors) = lex_string(r#""cost: $5""#);
        assert!(errors.is_empty(), "errors = {:?}", errors);
        assert_eq!(string_value(&tokens).unwrap(), "cost: $5");
    }

    #[test]
    fn test_interpolation_disabled_by_profile() {
        let mut profile = make_profile();
        profile.syntax.string_interpolation = false;
        let mut lexer = Lexer::new(r#""a ${b} $c \n""#, FileId::new(0), &profile);
        let tokens = lexer.tokenize();
        assert!(lexer.errors().is_empty(), "errors = {:?}", lexer.errors());
        // A single string token; `$...` stays raw, escapes still decode.
        assert_eq!(tokens.len(), 1);
        assert_eq!(string_value(&tokens).unwrap(), "a ${b} $c \n");
    }

    #[test]
    fn test_interpolation_nested_string() {
        let (tokens, errors) = lex_string(r#""outer ${"inner"} end""#);
        assert!(errors.is_empty(), "errors = {:?}", errors);
        // "outer " + ("inner") + " end"
        let values: Vec<String> = tokens
            .iter()
            .filter_map(|t| match &t.kind {
                TokenKind::Literal(LiteralValue::String_(s)) => Some(s.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(values, vec!["outer ", "inner", " end"]);
    }

    #[test]
    fn test_interpolation_spans_are_absolute() {
        let (tokens, _) = lex_string("x = \"a${b}\"");
        // Every emitted token span must sit inside the source range.
        for t in &tokens {
            assert!(t.span.end >= t.span.start);
        }
        let ident = tokens
            .iter()
            .find(|t| t.kind == TokenKind::Identifier && t.text == "b")
            .expect("interpolated ident");
        assert_eq!(ident.span.start, 8);
        assert_eq!(ident.span.end, 9);
    }

    // -----------------------------------------------------------------------
    // Identifier recognition across the planned natural languages
    // (Step 1.4: 18 syntaxes × 11 natural languages — the identifier
    // layer is script-based, so each script must lex as one token)
    // -----------------------------------------------------------------------

    /// (language label, natural profile name, identifier text)
    const NATURAL_ID_CASES: &[(&str, &str)] = &[
        // English (Latin, ASCII)
        ("english", "greeting"),
        // Korean (Hangul)
        ("korean", "인사말"),
        // Japanese — Kana and Kanji
        ("japanese_kana", "あいさつ"),
        ("japanese_kanji", "挨拶"),
        // Chinese (Han)
        ("chinese", "问候"),
        // Spanish — accented Latin (ñ)
        ("spanish", "año"),
        // French — accented Latin (é)
        ("french", "café"),
        // German — accented Latin (ü)
        ("german", "über"),
        // Italian — accented Latin (è)
        ("italian", "perché"),
        // Portuguese — accented Latin (ã)
        ("portuguese", "coração"),
        // Russian — Cyrillic
        ("russian", "значение"),
        // Arabic
        ("arabic", "قيمة"),
    ];

    fn profile_for(label: &str) -> LanguageProfile {
        let natural = match label {
            "korean" => NaturalLanguageProfile::korean(),
            "japanese_kana" | "japanese_kanji" => NaturalLanguageProfile::japanese(),
            "chinese" => NaturalLanguageProfile::chinese(),
            "spanish" => NaturalLanguageProfile::spanish(),
            "french" => NaturalLanguageProfile::french(),
            "german" => NaturalLanguageProfile::german(),
            "italian" => NaturalLanguageProfile::italian(),
            "portuguese" => NaturalLanguageProfile::portuguese(),
            "russian" => NaturalLanguageProfile::russian(),
            "arabic" => NaturalLanguageProfile::arabic(),
            _ => NaturalLanguageProfile::english(),
        };
        LanguageProfile {
            name: format!("test-{}", label),
            syntax: ko_udl::SyntaxProfile::default(),
            natural,
        }
    }

    #[test]
    fn test_natural_language_identifiers() {
        for (label, word) in NATURAL_ID_CASES {
            let profile = profile_for(label);
            let mut symbols = SymbolTable::new();
            let (tokens, errors) = tokenize(word, FileId::new(0), &profile, &mut symbols);
            assert!(errors.is_empty(), "{}: errors = {:?}", label, errors);
            let idents: Vec<&Token> = tokens
                .iter()
                .filter(|t| t.kind == TokenKind::Identifier)
                .collect();
            assert_eq!(
                idents.len(),
                1,
                "{}: expected one identifier, got {:?}",
                label,
                tokens
            );
            assert_eq!(idents[0].text, *word, "{}: text mismatch", label);
        }
    }

    #[test]
    fn test_identifier_with_digits_and_underscore() {
        // Digits/underscores continue an identifier in every script.
        for (label, word) in &[
            ("korean", "변수1"),
            ("russian", "счет_2"),
            ("english", "x_1y"),
        ] {
            let profile = profile_for(label);
            let mut symbols = SymbolTable::new();
            let (tokens, errors) = tokenize(word, FileId::new(0), &profile, &mut symbols);
            assert!(errors.is_empty(), "{}: errors = {:?}", label, errors);
            assert_eq!(tokens.len(), 1, "{}: {:?}", label, tokens);
            assert_eq!(tokens[0].kind, TokenKind::Identifier);
            assert_eq!(tokens[0].text, *word);
        }
    }

    #[test]
    fn test_syntax_names_as_identifiers() {
        // The 18 planned syntax names must lex as identifiers under the
        // English core profile (they are not keywords).
        let names = [
            "Rust",
            "Python",
            "C",
            "Java",
            "Kotlin",
            "Swift",
            "Go",
            "JavaScript",
            "TypeScript",
            "PHP",
            "Ruby",
            "Dart",
            "Lua",
        ];
        let profile = make_profile();
        for name in names {
            let mut symbols = SymbolTable::new();
            let (tokens, errors) = tokenize(name, FileId::new(0), &profile, &mut symbols);
            assert!(errors.is_empty(), "{}: errors = {:?}", name, errors);
            assert_eq!(tokens.len(), 1, "{}: {:?}", name, tokens);
            assert_eq!(tokens[0].kind, TokenKind::Identifier, "{}", name);
            assert_eq!(tokens[0].text, name);
        }
    }

    #[test]
    fn test_cpp_name_lexes_as_ident_plus_operators() {
        // `C++` cannot be a single identifier (no `+` in ident chars);
        // it must lex as `C` followed by two `+` operators.
        let profile = make_profile();
        let mut symbols = SymbolTable::new();
        let (tokens, errors) = tokenize("C++", FileId::new(0), &profile, &mut symbols);
        assert!(errors.is_empty(), "errors = {:?}", errors);
        assert_eq!(tokens[0].kind, TokenKind::Identifier);
        assert_eq!(tokens[0].text, "C");
        assert_eq!(tokens[1].kind, TokenKind::Operator(OperatorId::ADD));
        assert_eq!(tokens[2].kind, TokenKind::Operator(OperatorId::ADD));
    }

    #[test]
    fn test_identifiers_in_context() {
        // Identifiers of several scripts in one line, adjacent to keywords
        // and punctuation.
        let source = "함수 greet(переменная, 名前) { año = 1 }";
        let profile = make_profile();
        let mut symbols = SymbolTable::new();
        let (tokens, errors) = tokenize(source, FileId::new(0), &profile, &mut symbols);
        assert!(errors.is_empty(), "errors = {:?}", errors);
        let texts: Vec<&str> = tokens
            .iter()
            .filter(|t| t.kind == TokenKind::Identifier)
            .map(|t| t.text.as_str())
            .collect();
        assert!(texts.contains(&"greet"));
        assert!(texts.contains(&"переменная"));
        assert!(texts.contains(&"名前"));
        assert!(texts.contains(&"año"));
    }
}
