//! KO Lang Source Converter (ko-convert)
//!
//! Implemented slice (2026-09-02, T4): 외부 데이터/소스 → KO 소스 변환.
//! 계획서 §6.2.9의 전체 외부 언어 파서 대신, 실용 하위셋을 먼저 제공한다:
//!
//! - **JSON → KO 맵/리스트 리터럴** (serde-free 직접 파서)
//! - **CSV → KO 리스트 리터럴** (문자열 이스케이프 보존)
//! - **Python → KO** (제어 흐름이 있는 간단한 함수 변환 — 리터럴/연산/
//!   if/while/for/print/return/def. 완전 변환이 아니라 "근사 변환 + 목록에
//!   남은 미지원 라인 경고"의 정직한 계약)
//!
//! - **Rust → KO** (fn/let/if/while/for/println! 근사 변환)
//! - **C → KO** (함수/선언/printf/C-style for 근사 변환)
//! - **JavaScript → KO** (function/const/console.log/for 근사 변환)
//!
//! 여전히 미구현: 완전한 파서 수준의 변환, import 해석, 타입 추론,
//! Rust match/impl, JS 클래스/화살표 함수, C 포인터/struct.

use std::fmt::Write as _;

// ---------------------------------------------------------------------------
// JSON → KO
// ---------------------------------------------------------------------------

/// JSON 텍스트를 KO 맵/리스트 리터럴로 변환한다.
pub fn json_to_ko(json_text: &str) -> Result<String, String> {
    let mut p = JsonParser {
        s: json_text.as_bytes(),
        i: 0,
    };
    p.skip_ws();
    let v = p.parse_value()?;
    p.skip_ws();
    if p.i != p.s.len() {
        return Err(format!("trailing characters at byte {}", p.i));
    }
    Ok(v)
}

struct JsonParser<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn expect(&mut self, b: u8) -> Result<(), String> {
        if self.peek() == Some(b) {
            self.i += 1;
            Ok(())
        } else {
            Err(format!("expected '{}' at byte {}", b as char, self.i))
        }
    }

    fn parse_value(&mut self) -> Result<String, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => Ok(format!("{}", escape_ko_string(&self.parse_string()?)?)),
            Some(b't') => self.parse_lit("true", "true"),
            Some(b'f') => self.parse_lit("false", "false"),
            Some(b'n') => self.parse_lit("null", "None"),
            Some(_) => self.parse_number(),
            None => Err("unexpected end of input".to_string()),
        }
    }

    fn parse_lit(&mut self, lit: &str, out: &str) -> Result<String, String> {
        if self.s[self.i..].starts_with(lit.as_bytes()) {
            self.i += lit.len();
            Ok(out.to_string())
        } else {
            Err(format!("invalid literal at byte {}", self.i))
        }
    }

    fn parse_number(&mut self) -> Result<String, String> {
        let start = self.i;
        while self.i < self.s.len()
            && matches!(
                self.s[self.i],
                b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E'
            )
        {
            self.i += 1;
        }
        let text = std::str::from_utf8(&self.s[start..self.i])
            .map_err(|_| "invalid utf-8 in number")?
            .to_string();
        if text.is_empty() {
            return Err(format!("invalid number at byte {start}"));
        }
        Ok(text)
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect(b'"')?;
        let mut out = String::new();
        while let Some(b) = self.peek() {
            self.i += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = self.peek().ok_or("unterminated escape")?;
                    self.i += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            if self.i + 4 > self.s.len() {
                                return Err("truncated \\u escape".to_string());
                            }
                            let hex = std::str::from_utf8(&self.s[self.i..self.i + 4])
                                .map_err(|_| "invalid utf-8 in \\u")?;
                            let cp =
                                u32::from_str_radix(hex, 16).map_err(|_| "invalid \\u escape")?;
                            self.i += 4;
                            // surrogate pair — 상위만 있으면 REPLACEMENT CHAR.
                            let ch = char::from_u32(cp).unwrap_or('\u{FFFD}');
                            out.push(ch);
                        }
                        _ => return Err(format!("unknown escape \\{}", esc as char)),
                    }
                }
                _ => {
                    // UTF-8 멀티바이트는 그대로 복사한다.
                    let len = utf8_len(b);
                    let start = self.i - 1;
                    let end = (start + len).min(self.s.len());
                    let chunk = std::str::from_utf8(&self.s[start..end])
                        .map_err(|_| "invalid utf-8 in string")?;
                    out.push_str(chunk);
                    self.i = end;
                }
            }
        }
        Err("unterminated string".to_string())
    }

    fn parse_array(&mut self) -> Result<String, String> {
        self.expect(b'[')?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok("[]".to_string());
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.i += 1;
                }
                Some(b']') => {
                    self.i += 1;
                    break;
                }
                _ => return Err(format!("expected ',' or ']' at byte {}", self.i)),
            }
        }
        Ok(format!("[{}]", items.join(", ")))
    }

    fn parse_object(&mut self) -> Result<String, String> {
        self.expect(b'{')?;
        let mut pairs = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok("{}".to_string());
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect(b':')?;
            let value = self.parse_value()?;
            pairs.push(format!("\"{}\": {}", key, value));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.i += 1;
                }
                Some(b'}') => {
                    self.i += 1;
                    break;
                }
                _ => return Err(format!("expected ',' or '}}' at byte {}", self.i)),
            }
        }
        Ok(format!("{{{}}}", pairs.join(", ")))
    }
}

fn utf8_len(first: u8) -> usize {
    match first {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}

fn escape_ko_string(s: &str) -> Result<String, String> {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            _ => write!(out, "{c}").map_err(|e| e.to_string())?,
        }
    }
    out.push('"');
    Ok(out)
}

// ---------------------------------------------------------------------------
// CSV → KO
// ---------------------------------------------------------------------------

/// CSV 텍스트를 KO 리스트 리터럴(문자열 리스트의 리스트)로 변환한다.
/// 첫 행을 헤더로 쓰고 싶으면 `header` 플래그로 두 번째 반환에 담는다.
/// RFC 4180의 따옴표 규칙(임베디드 쉼표/따옴표/개행)을 지원한다.
pub fn csv_to_ko(csv_text: &str, header: bool) -> Result<(String, Option<Vec<String>>), String> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut field = String::new();
    let mut row: Vec<String> = Vec::new();
    let mut in_quotes = false;
    let mut chars = csv_text.chars().peekable();
    let mut any_field = false;

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' => {
                in_quotes = true;
                any_field = true;
            }
            ',' => {
                row.push(std::mem::take(&mut field));
                any_field = true;
            }
            '\n' => {
                if any_field || !field.is_empty() || !row.is_empty() {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                    any_field = false;
                }
            }
            '\r' => {}
            _ => {
                field.push(c);
                any_field = true;
            }
        }
    }
    if in_quotes {
        return Err("unterminated quoted field".to_string());
    }
    if any_field || !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }

    let header_row = if header { rows.first().cloned() } else { None };
    let data = if header && !rows.is_empty() {
        &rows[1..]
    } else {
        &rows[..]
    };

    let mut out = String::from("[");
    for (i, r) in data.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let cells: Vec<String> = r
            .iter()
            .map(|c| escape_ko_string(c))
            .collect::<Result<_, _>>()?;
        out.push_str(&format!("[{}]", cells.join(", ")));
    }
    out.push(']');
    Ok((out, header_row))
}

// ---------------------------------------------------------------------------
// Python → KO (근사 변환)
// ---------------------------------------------------------------------------

/// 간단한 Python 소스를 KO 소스로 근사 변환한다. 지원: `def`(Int 반환 근사),
/// `if/elif/else`, `while`, `for x in range(...)`, `print(...)`, `return`,
/// 산술/비교 연산, 정수/문자열 리터럴, 변수 대입. 들여쓰기 → 중괄호.
/// 변환하지 못한 라인은 `# KO-CONVERT: unsupported` 주석으로 표시한다.
pub fn python_to_ko(src: &str) -> Result<String, String> {
    let lines: Vec<&str> = src.lines().collect();
    let mut out = String::new();
    let mut indent_stack: Vec<usize> = vec![0];
    let mut unsupported = Vec::new();

    let indent_of = |s: &str| s.len() - s.trim_start().len();

    for (idx, raw) in lines.iter().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            let _ = writeln!(out, "{raw}");
            continue;
        }
        let indent = indent_of(raw);
        // 들여쓰기 감소 → 닫는 중괄호.
        while indent < *indent_stack.last().unwrap() {
            indent_stack.pop();
            let _ = writeln!(out, "{}}}", "    ".repeat(indent_stack.len()));
        }

        let body = trimmed.strip_suffix(':').unwrap_or(trimmed);
        if let Some(rest) = body.strip_prefix("def ") {
            // def name(a, b): → fn name(a, b) { — 타입은 근사(무타입).
            let (name, params) = parse_def(rest);
            let _ = writeln!(
                out,
                "{}fn {}({}) {{",
                "    ".repeat(indent_stack.len() - 1),
                name,
                params
            );
            indent_stack.push(indent + 4);
            continue;
        }
        if body.starts_with("if ") || body.starts_with("if(") {
            let cond = body[3..]
                .trim()
                .trim_start_matches('(')
                .trim_end_matches(')')
                .trim();
            let _ = writeln!(
                out,
                "{}if {} {{",
                "    ".repeat(indent_stack.len() - 1),
                py_expr(cond)
            );
            indent_stack.push(indent + 4);
            continue;
        }
        if let Some(rest) = body.strip_prefix("elif ") {
            let cond = rest
                .trim()
                .trim_start_matches('(')
                .trim_end_matches(')')
                .trim();
            let _ = writeln!(
                out,
                "{}}} else if {} {{",
                "    ".repeat(indent_stack.len().saturating_sub(2)),
                py_expr(cond)
            );
            indent_stack.push(indent + 4);
            continue;
        }
        if body == "else" {
            let _ = writeln!(
                out,
                "{}}} else {{",
                "    ".repeat(indent_stack.len().saturating_sub(2))
            );
            indent_stack.push(indent + 4);
            continue;
        }
        if let Some(rest) = body.strip_prefix("while ") {
            let cond = rest
                .trim()
                .trim_start_matches('(')
                .trim_end_matches(')')
                .trim();
            let _ = writeln!(
                out,
                "{}while {} {{",
                "    ".repeat(indent_stack.len() - 1),
                py_expr(cond)
            );
            indent_stack.push(indent + 4);
            continue;
        }
        if let Some(rest) = body.strip_prefix("for ") {
            // for x in range(a, b): → for x in a..b {
            let Some((var, iter)) = rest.split_once(" in ") else {
                unsupported.push(line_no);
                let _ = writeln!(
                    out,
                    "{}// KO-CONVERT: unsupported for-loop (line {})",
                    "    ".repeat(indent_stack.len() - 1),
                    line_no
                );
                continue;
            };
            let it = iter
                .trim()
                .trim_start_matches('(')
                .trim_end_matches(')')
                .trim();
            let range_expr = if let Some(args) = it
                .strip_prefix("range")
                .and_then(|r| r.trim().strip_prefix('('))
            {
                let args = args.trim_end_matches(')');
                let parts: Vec<&str> = args.split(',').map(str::trim).collect();
                match parts.len() {
                    1 => format!("0..{}", py_expr(parts[0])),
                    2 => format!("{}..{}", py_expr(parts[0]), py_expr(parts[1])),
                    _ => {
                        unsupported.push(line_no);
                        let _ = writeln!(
                            out,
                            "{}// KO-CONVERT: unsupported range arity (line {})",
                            "    ".repeat(indent_stack.len() - 1),
                            line_no
                        );
                        continue;
                    }
                }
            } else {
                unsupported.push(line_no);
                let _ = writeln!(
                    out,
                    "{}// KO-CONVERT: unsupported iterable (line {})",
                    "    ".repeat(indent_stack.len() - 1),
                    line_no
                );
                continue;
            };
            let _ = writeln!(
                out,
                "{}for {} in {} {{",
                "    ".repeat(indent_stack.len() - 1),
                var.trim(),
                range_expr
            );
            indent_stack.push(indent + 4);
            continue;
        }
        if body == "pass" {
            continue;
        }

        // 문장들 — print/return/대입/식.
        let ko_line = py_stmt(trimmed);
        if let Some(ko) = ko_line {
            let _ = writeln!(out, "{}{}", "    ".repeat(indent_stack.len() - 1), ko);
        } else {
            unsupported.push(line_no);
            let _ = writeln!(
                out,
                "{}// KO-CONVERT: unsupported statement (line {})",
                "    ".repeat(indent_stack.len() - 1),
                line_no
            );
        }
    }
    while indent_stack.len() > 1 {
        indent_stack.pop();
        let _ = writeln!(out, "{}}}", "    ".repeat(indent_stack.len()));
    }

    if !unsupported.is_empty() {
        let _ = writeln!(
            out,
            "// KO-CONVERT: {} unsupported line(s): {:?}",
            unsupported.len(),
            unsupported
        );
    }
    Ok(out)
}

fn parse_def(rest: &str) -> (String, String) {
    let Some(open) = rest.find('(') else {
        return (rest.trim().to_string(), String::new());
    };
    let name = rest[..open].trim().to_string();
    let inner = rest[open..]
        .trim_start_matches('(')
        .trim_end_matches(')')
        .trim();
    // 타입 힌트 제거: a: int → a
    let params: Vec<String> = inner
        .split(',')
        .filter(|p| !p.trim().is_empty())
        .map(|p| p.split(':').next().unwrap_or(p).trim().to_string())
        .collect();
    (name, params.join(", "))
}

/// 파이썬 문장 하나를 KO 문장으로. 지원 불가면 None.
fn py_stmt(s: &str) -> Option<String> {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("print(") {
        let arg = rest.strip_suffix(')')?.trim();
        return Some(format!("print({});", py_expr(arg)));
    }
    if let Some(rest) = s.strip_prefix("return") {
        let arg = rest.trim();
        return Some(if arg.is_empty() {
            "return;".to_string()
        } else {
            format!("return {};", py_expr(arg))
        });
    }
    if s.contains("==")
        || s.contains("!=")
        || s.contains(">=")
        || s.contains("<=")
        || s.contains('+')
        || s.contains('-')
        || s.contains('*')
        || s.contains('/')
        || s.starts_with(char::is_alphabetic)
    {
        // 대입/식 근사 — f-string·메서드 호출 등은 지원 불가로 걸러낸다.
        if s.contains("f\"") || s.contains("f'") || s.contains(".append(") || s.contains('.') {
            return None;
        }
        if let Some((lhs, rhs)) = s.split_once('=') {
            if !rhs.starts_with('=') {
                return Some(format!("{} = {};", lhs.trim(), py_expr(rhs.trim())));
            }
        }
        return Some(format!("{};", py_expr(s)));
    }
    None
}

/// 파이썬 식의 최소 치환 — True/False/None, and/or/not.
fn py_expr(s: &str) -> String {
    s.replace("True", "true")
        .replace("False", "false")
        .replace("None", "nil")
        .replace(" and ", " && ")
        .replace(" or ", " || ")
}

// ---------------------------------------------------------------------------
// Rust / C / JS → KO (근사 변환)
// ---------------------------------------------------------------------------
//
// python_to_ko와 같은 정직한 계약: 지원 부분집합만 변환하고, 변환하지
// 못한 라인은 `// KO-CONVERT: unsupported` 주석으로 표시한다. 완전한
// 파서가 아니므로 타입 추론·모듈 해석·매크로는 범위 밖이다.

/// Rust 소스를 KO 소스로 근사 변환한다.
/// 지원: `fn`(반환 타입 화살표 제거, 파라미터 타입/`mut`/`&` 제거),
/// `let`/`let mut`(타입 어노테이션 제거), `if/else`, `while`, `loop`,
/// `for x in a..b`/`for x in expr`, `return`, `break`/`continue`,
/// `println!`/`print!`(단일 인자), `vec![..]`→`[..]`. 그 외는 미지원 표시.
pub fn rust_to_ko(src: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut unsupported = Vec::new();
    for (idx, raw) in src.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with("//") {
            let _ = writeln!(out, "{raw}");
            continue;
        }
        if line.starts_with("use ") || line.starts_with("#") || line.starts_with("mod ") {
            let _ = writeln!(out, "// KO-CONVERT: skipped '{}' (line {})", line, line_no);
            continue;
        }
        let ko = if let Some(rest) = line.strip_prefix("fn ") {
            Some(rust_fn(rest))
        } else if let Some(rest) = line.strip_prefix("let ") {
            Some(format!("let {};", rust_let(rest)))
        } else if line.starts_with("println!") || line.starts_with("print!") {
            rust_print(line).or_else(|| {
                unsupported.push(line_no);
                None
            })
        } else if line.starts_with("if ") || line == "if" {
            Some(format!("if {} {{", rust_expr(line[2..].trim())))
        } else if line.starts_with("} else if ") {
            Some(format!(
                "}} else if {} {{",
                rust_expr(line["} else if ".len()..].trim())
            ))
        } else if line == "} else {" {
            Some("} else {".to_string())
        } else if line.starts_with("while ") {
            Some(format!("while {} {{", rust_expr(line[6..].trim())))
        } else if line == "loop {" {
            Some("loop {".to_string())
        } else if line.starts_with("for ") {
            rust_for(line[4..].trim()).or_else(|| {
                unsupported.push(line_no);
                None
            })
        } else if line == "}" || line.starts_with("};") {
            Some(line.trim_end_matches(';').to_string())
        } else if line.starts_with("return") {
            let arg = line[6..].trim().trim_end_matches(';').trim();
            Some(if arg.is_empty() {
                "return;".into()
            } else {
                format!("return {};", rust_expr(arg))
            })
        } else if line == "break;" || line == "continue;" {
            Some(line.to_string())
        } else if line.contains("match ")
            || line.contains("impl ")
            || line.contains("struct ")
            || line.contains("enum ")
            || line.contains("trait ")
            || line.contains("=>")
        {
            unsupported.push(line_no);
            None
        } else {
            // 일반 문장 — vec![] 치환 후 그대로.
            Some(format!("{};", rust_expr(line.trim_end_matches(';'))))
        };
        match ko {
            Some(k) => {
                let _ = writeln!(out, "{}", indent_line(raw, &k));
            }
            None => {
                let _ = writeln!(
                    out,
                    "{}// KO-CONVERT: unsupported statement (line {})",
                    raw, line_no
                );
            }
        }
    }
    if !unsupported.is_empty() {
        let _ = writeln!(
            out,
            "// KO-CONVERT: {} unsupported line(s): {:?}",
            unsupported.len(),
            unsupported
        );
    }
    Ok(out)
}

/// Rust `fn name(a: i32, mut b: String) -> i32 {` → KO 헤더.
fn rust_fn(rest: &str) -> String {
    let rest = rest.trim();
    let Some(open) = rest.find('(') else {
        return format!("fn {rest}");
    };
    let name = rest[..open].trim();
    let close = rest.rfind(')').unwrap_or(rest.len());
    let params_raw = &rest[open + 1..close];
    let params: Vec<String> = params_raw
        .split(',')
        .filter(|p| !p.trim().is_empty())
        .map(|p| {
            let p = p
                .trim()
                .trim_start_matches("mut ")
                .trim_start_matches('&')
                .trim();
            // `self`/`&self`/`&mut self` → self
            if p == "self" || p.ends_with(" self") {
                return "self".to_string();
            }
            // `name: Type` → name
            p.split(':').next().unwrap_or(p).trim().to_string()
        })
        .collect();
    format!("fn {}({}) {{", name, params.join(", "))
}

/// Rust `let mut x: i32 = e` → `x = e` (let 키워드는 호출부가 붙인다).
fn rust_let(rest: &str) -> String {
    let rest = rest.trim().trim_end_matches(';').trim();
    let Some(eq) = rest.find('=') else {
        // `let x: i32;` → `x = 0`
        let name = rest
            .trim_start_matches("mut ")
            .split(':')
            .next()
            .unwrap_or("")
            .trim();
        return format!("{name} = 0");
    };
    let lhs = rest[..eq].trim().trim_start_matches("mut ").trim();
    let lhs = lhs.split(':').next().unwrap_or(lhs).trim();
    format!("{} = {}", lhs, rust_expr(rest[eq + 1..].trim()))
}

/// `println!("...", a)`/`print!("...")` — 단일 인자만 지원.
fn rust_print(line: &str) -> Option<String> {
    let is_println = line.starts_with("println!");
    let inner = line
        .trim_start_matches("println!")
        .trim_start_matches("print!")
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(";")
        .trim_end_matches(')');
    let args: Vec<&str> = split_args(inner);
    match args.len() {
        1 => Some(format!(
            "{}({});",
            if is_println { "println" } else { "print" },
            rust_expr(args[0].trim())
        )),
        2 if args[0].trim_start().starts_with('"') => {
            // `println!("fmt {}", x)` — 포맷 문자열은 버리고 값을 출력(근사).
            Some(format!("println({});", rust_expr(args[1].trim())))
        }
        _ => None,
    }
}

/// Rust `for x in a..b {` / `for x in expr {`.
fn rust_for(rest: &str) -> Option<String> {
    let rest = rest.trim();
    let Some(in_pos) = rest.find(" in ") else {
        return None;
    };
    let var = rest[..in_pos].trim();
    let iter = rest[in_pos + 4..].trim().trim_end_matches('{').trim();
    Some(format!("for {} in {} {{", var, rust_expr(iter)))
}

/// Rust 식의 최소 치환 — `vec![`→`[`, `true/false` 동일, `&` 제거는
/// 하지 않는다(차용 의미론이 다르므로 보존).
fn rust_expr(s: &str) -> String {
    s.replace("vec![", "[").replace(".clone()", "")
}

/// 쉼표로 분리하되 문자열/괄호 중첩을 존중한다.
fn split_args(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        if in_str {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

/// 원본 들여쓰기를 유지하면서 변환문을 붙인다.
fn indent_line(raw: &str, ko: &str) -> String {
    let indent = &raw[..raw.len() - raw.trim_start().len()];
    format!("{indent}{ko}")
}

/// C 소스를 KO 소스로 근사 변환한다.
/// 지원: `#include`/`#define` 스킵, 함수 정의(`type name(args) {`→`fn`),
/// `int x = e;`/`type x;` 선언→`let`, `printf`→`print`, `if/else/while`,
/// C 스타일 `for (i = a; i < b; i++)`→`for i in a..b`, `return`,
/// `//` 주석. `struct`/포인터/`scanf` 등은 미지원 표시.
pub fn c_to_ko(src: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut unsupported = Vec::new();
    for (idx, raw) in src.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with("//") {
            let _ = writeln!(out, "{raw}");
            continue;
        }
        if line.starts_with('#') {
            let _ = writeln!(out, "// KO-CONVERT: skipped '{}' (line {})", line, line_no);
            continue;
        }
        let ko = if line.starts_with("printf(") {
            c_printf(line).or_else(|| {
                unsupported.push(line_no);
                None
            })
        } else if line.starts_with("if (") || line.starts_with("if(") {
            Some(format!("if {} {{", c_paren_cond(line)))
        } else if line.starts_with("} else if (") || line.starts_with("} else if(") {
            Some(format!(
                "}} else if {} {{",
                c_paren_cond(&line["} else if ".len()..])
            ))
        } else if line == "} else {" {
            Some("} else {".to_string())
        } else if line.starts_with("while (") || line.starts_with("while(") {
            Some(format!("while {} {{", c_paren_cond(line)))
        } else if line.starts_with("for (") || line.starts_with("for(") {
            c_for(line).or_else(|| {
                unsupported.push(line_no);
                None
            })
        } else if line == "}" || line.starts_with("};") {
            Some(line.trim_end_matches(';').to_string())
        } else if line.starts_with("return") {
            let arg = line[6..].trim().trim_end_matches(';').trim();
            Some(if arg.is_empty() || arg == "0" {
                "return;".into()
            } else {
                format!("return {};", c_expr(arg))
            })
        } else if line == "break;" || line == "continue;" {
            Some(line.to_string())
        } else if is_c_fn_def(line) {
            Some(c_fn(line))
        } else if is_c_decl(line) {
            Some(c_decl(line))
        } else if line.contains("struct ")
            || line.contains("typedef")
            || line.contains("scanf")
            || line.contains("malloc")
            || line.contains('*')
        {
            unsupported.push(line_no);
            None
        } else {
            Some(format!("{};", c_expr(line.trim_end_matches(';'))))
        };
        match ko {
            Some(k) => {
                let _ = writeln!(out, "{}", indent_line(raw, &k));
            }
            None => {
                let _ = writeln!(
                    out,
                    "{}// KO-CONVERT: unsupported statement (line {})",
                    raw, line_no
                );
            }
        }
    }
    if !unsupported.is_empty() {
        let _ = writeln!(
            out,
            "// KO-CONVERT: {} unsupported line(s): {:?}",
            unsupported.len(),
            unsupported
        );
    }
    Ok(out)
}

fn is_c_fn_def(line: &str) -> bool {
    // `int add(int a, int b) {` — 타입+이름+( 로 시작하고 { 로 끝남.
    line.ends_with('{')
        && line.contains('(')
        && !line.starts_with("if")
        && !line.starts_with("for")
        && !line.starts_with("while")
        && !line.starts_with("switch")
        && !line.contains('=')
}

fn c_fn(line: &str) -> String {
    let head = line.trim_end_matches('{').trim();
    let Some(open) = head.find('(') else {
        return line.to_string();
    };
    let ret_and_name = head[..open].trim();
    let name = ret_and_name
        .split_whitespace()
        .last()
        .unwrap_or(ret_and_name);
    let close = head.rfind(')').unwrap_or(head.len());
    let params_raw = &head[open + 1..close];
    let params: Vec<String> = params_raw
        .split(',')
        .filter(|p| !p.trim().is_empty() && p.trim() != "void")
        .map(|p| {
            // `int a` / `char *s` → 마지막 토큰(이름)
            let p = p.trim().trim_start_matches("const ");
            p.split_whitespace()
                .last()
                .unwrap_or(p)
                .trim_start_matches('*')
                .to_string()
        })
        .collect();
    format!("fn {}({}) {{", name, params.join(", "))
}

fn is_c_decl(line: &str) -> bool {
    // `int x = 5;` / `int x;` / `char *s = "..";` — 타입 키워드로 시작.
    const TYPES: [&str; 12] = [
        "int ",
        "long ",
        "short ",
        "char ",
        "float ",
        "double ",
        "unsigned ",
        "signed ",
        "bool ",
        "size_t ",
        "void ",
        "const ",
    ];
    TYPES.iter().any(|t| line.starts_with(t)) && line.ends_with(';') && !line.contains('(')
}

fn c_decl(line: &str) -> String {
    let s = line.trim_end_matches(';').trim();
    let Some(eq) = s.find('=') else {
        // `int x;` → `let x = 0`
        let name = s
            .split_whitespace()
            .last()
            .unwrap_or("")
            .trim_start_matches('*');
        return format!("let {name} = 0");
    };
    let lhs = s[..eq].trim();
    let name = lhs
        .split_whitespace()
        .last()
        .unwrap_or("")
        .trim_start_matches('*');
    format!("let {} = {};", name, c_expr(s[eq + 1..].trim()))
}

/// `if (cond)`/`while (cond)`의 조건부를 추출한다.
fn c_paren_cond(line: &str) -> String {
    let start = line.find('(').unwrap_or(0);
    let end = line.rfind(')').unwrap_or(line.len());
    c_expr(line[start + 1..end].trim())
}

/// C 스타일 for → KO for-in-range. `for (int i = 0; i < n; i++)` 지원.
fn c_for(line: &str) -> Option<String> {
    let inner = line
        .trim_start_matches("for")
        .trim()
        .trim_start_matches('(');
    let close = inner.find(')')?;
    let parts: Vec<&str> = inner[..close].split(';').map(str::trim).collect();
    if parts.len() != 3 {
        return None;
    }
    // init: `int i = 0` → var=i, start=0
    let init = parts[0];
    let Some(eq) = init.find('=') else {
        return None;
    };
    let var = init[..eq].trim().split_whitespace().last()?.to_string();
    let start = c_expr(init[eq + 1..].trim());
    // cond: `i < n` → end=n (배타 범위로 근사)
    let cond = parts[1];
    let end = if let Some(pos) = cond.find(" < ") {
        c_expr(cond[pos + 3..].trim())
    } else if let Some(pos) = cond.find(" <= ") {
        // `i <= n` → n+1 근사는 하지 않고 그대로 n (문서화된 근사).
        c_expr(cond[pos + 4..].trim())
    } else {
        return None;
    };
    Some(format!("for {var} in {start}..{end} {{"))
}

/// `printf("...", a)` → `print(a)`/`println(a)` 근사.
fn c_printf(line: &str) -> Option<String> {
    let inner = line
        .trim_start_matches("printf")
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(';')
        .trim_end_matches(')');
    let args = split_args(inner);
    match args.len() {
        1 => Some(format!("println({});", c_expr(args[0].trim()))),
        2 if args[0].trim_start().starts_with('"') => {
            Some(format!("println({});", c_expr(args[1].trim())))
        }
        _ => None,
    }
}

/// C 식의 최소 치환 — `NULL`→`None`, `true/false` 동일.
fn c_expr(s: &str) -> String {
    s.replace("NULL", "None")
}

/// JavaScript 소스를 KO 소스로 근사 변환한다.
/// 지원: `function name(a, b) {`, `const/let/var x = e;`, `console.log`
/// (단일 인자), `if/else`, `while`, `for (let i = 0; i < n; i++)`,
/// `for (x of xs)`, `return`, `===`→`==`, `!==`→`!=`, `null/undefined`→`None`.
/// 화살표 함수·템플릿 리터럴·클래스 등은 미지원 표시.
pub fn js_to_ko(src: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut unsupported = Vec::new();
    for (idx, raw) in src.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with("//") {
            let _ = writeln!(out, "{raw}");
            continue;
        }
        // 화살표 함수·템플릿 리터럴은 어떤 문맥에서도 지원 불가 —
        // decl/log 핸들러보다 먼저 걸러야 마커가 빠지지 않는다.
        if line.contains("=>") || line.contains('`') {
            unsupported.push(line_no);
            let _ = writeln!(
                out,
                "{}// KO-CONVERT: unsupported statement (line {})",
                raw, line_no
            );
            continue;
        }
        let ko = if let Some(rest) = line.strip_prefix("function ") {
            Some(js_fn(rest))
        } else if line.starts_with("console.log(") || line.starts_with("console.log (") {
            js_log(line).or_else(|| {
                unsupported.push(line_no);
                None
            })
        } else if line.starts_with("if (") || line.starts_with("if(") {
            Some(format!("if {} {{", js_paren_cond(line)))
        } else if line.starts_with("} else if (") || line.starts_with("} else if(") {
            Some(format!(
                "}} else if {} {{",
                js_paren_cond(&line["} else if ".len()..])
            ))
        } else if line == "} else {" {
            Some("} else {".to_string())
        } else if line.starts_with("while (") || line.starts_with("while(") {
            Some(format!("while {} {{", js_paren_cond(line)))
        } else if line.starts_with("for (") || line.starts_with("for(") {
            js_for(line).or_else(|| {
                unsupported.push(line_no);
                None
            })
        } else if line == "}" || line.starts_with("};") {
            Some(line.trim_end_matches(';').to_string())
        } else if line.starts_with("return") {
            let arg = line[6..].trim().trim_end_matches(';').trim();
            Some(if arg.is_empty() {
                "return;".into()
            } else {
                format!("return {};", js_expr(arg))
            })
        } else if line == "break;" || line == "continue;" {
            Some(line.to_string())
        } else if line.starts_with("const ") || line.starts_with("let ") || line.starts_with("var ")
        {
            Some(js_decl(line))
        } else if line.starts_with("class ")
            || line.starts_with("import ")
            || line.starts_with("export ")
        {
            unsupported.push(line_no);
            None
        } else {
            Some(format!("{};", js_expr(line.trim_end_matches(';'))))
        };
        match ko {
            Some(k) => {
                let _ = writeln!(out, "{}", indent_line(raw, &k));
            }
            None => {
                let _ = writeln!(
                    out,
                    "{}// KO-CONVERT: unsupported statement (line {})",
                    raw, line_no
                );
            }
        }
    }
    if !unsupported.is_empty() {
        let _ = writeln!(
            out,
            "// KO-CONVERT: {} unsupported line(s): {:?}",
            unsupported.len(),
            unsupported
        );
    }
    Ok(out)
}

fn js_fn(rest: &str) -> String {
    // `name(a, b) {` — rest는 `name(a, b) { ...` 형태.
    let rest = rest.trim();
    let Some(open) = rest.find('(') else {
        return format!("fn {rest}");
    };
    let name = rest[..open].trim();
    let close = rest[open..]
        .find(')')
        .map(|i| open + i)
        .unwrap_or(rest.len());
    let params_raw = &rest[open + 1..close];
    let params: Vec<String> = params_raw
        .split(',')
        .filter(|p| !p.trim().is_empty())
        .map(|p| p.trim().to_string())
        .collect();
    format!("fn {}({}) {{", name, params.join(", "))
}

fn js_decl(line: &str) -> String {
    // `const x = e;` / `let x = e;` → `let x = e;`
    let rest = line
        .trim_start_matches("const ")
        .trim_start_matches("let ")
        .trim_start_matches("var ");
    match rest.find('=') {
        Some(eq) => format!(
            "let {} = {};",
            rest[..eq].trim(),
            js_expr(rest[eq + 1..].trim().trim_end_matches(';'))
        ),
        None => format!("let {};", js_expr(rest.trim_end_matches(';'))),
    }
}

fn js_paren_cond(line: &str) -> String {
    let start = line.find('(').unwrap_or(0);
    let end = line.rfind(')').unwrap_or(line.len());
    js_expr(line[start + 1..end].trim())
}

/// JS for → KO. `for (let i = 0; i < n; i++)`와 `for (x of xs)` 지원.
fn js_for(line: &str) -> Option<String> {
    let inner = line
        .trim_start_matches("for")
        .trim()
        .trim_start_matches('(');
    // `x of xs)` 형태 — 괄호 안에 세미콜론이 없으면 of-루프.
    if !inner.contains(';') {
        let close = inner.find(')')?;
        let body = inner[..close].trim();
        let Some(of_pos) = body.find(" of ") else {
            return None;
        };
        let var = body[..of_pos]
            .trim()
            .trim_start_matches("let ")
            .trim_start_matches("const ")
            .trim();
        let iter = js_expr(body[of_pos + 4..].trim());
        return Some(format!("for {var} in {iter} {{"));
    }
    let close = inner.find(')')?;
    let parts: Vec<&str> = inner[..close].split(';').map(str::trim).collect();
    if parts.len() != 3 {
        return None;
    }
    let init = parts[0]
        .trim_start_matches("let ")
        .trim_start_matches("const ")
        .trim_start_matches("var ");
    let Some(eq) = init.find('=') else {
        return None;
    };
    let var = init[..eq].trim().to_string();
    let start = js_expr(init[eq + 1..].trim());
    let cond = parts[1];
    let end = if let Some(pos) = cond.find(" < ") {
        js_expr(cond[pos + 3..].trim())
    } else {
        return None;
    };
    Some(format!("for {var} in {start}..{end} {{"))
}

/// `console.log(x)` → `println(x)`.
fn js_log(line: &str) -> Option<String> {
    let inner = line
        .trim_start_matches("console.log")
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(';')
        .trim_end_matches(')');
    let args = split_args(inner);
    match args.len() {
        1 => Some(format!("println({});", js_expr(args[0].trim()))),
        2 if args[0].trim_start().starts_with('"') => {
            Some(format!("println({});", js_expr(args[1].trim())))
        }
        _ => None,
    }
}

/// JS 식의 최소 치환 — `===`/`!==`, `null`/`undefined`→`None`.
fn js_expr(s: &str) -> String {
    s.replace("===", "==")
        .replace("!==", "!=")
        .replace("undefined", "None")
        .replace("null", "None")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_object_to_ko_map() {
        let ko = json_to_ko(r#"{"name": "ko", "count": 3, "ok": true}"#).unwrap();
        assert_eq!(ko, r#"{"name": "ko", "count": 3, "ok": true}"#);
    }

    #[test]
    fn json_nested_array_and_null() {
        let ko = json_to_ko(r#"{"xs": [1, 2.5, null, false], "s": "a\"b\n"}"#).unwrap();
        assert_eq!(ko, "{\"xs\": [1, 2.5, None, false], \"s\": \"a\\\"b\\n\"}");
    }

    #[test]
    fn json_top_level_array() {
        let ko = json_to_ko("[1, [2, 3], {\"k\": \"v\"}]").unwrap();
        assert_eq!(ko, "[1, [2, 3], {\"k\": \"v\"}]");
    }

    #[test]
    fn json_error_cases() {
        assert!(json_to_ko("{").is_err());
        assert!(json_to_ko("[1,]").is_err());
        assert!(json_to_ko("{} extra").is_err());
        assert!(json_to_ko("\"unterminated").is_err());
    }

    #[test]
    fn json_unicode_string() {
        let ko = json_to_ko("{\"greet\": \"안녕\"}").unwrap();
        assert!(ko.contains("안녕"), "{ko}");
    }

    #[test]
    fn csv_simple_rows() {
        let (ko, header) = csv_to_ko("name,age\nko,3\nlang,1\n", true).unwrap();
        assert_eq!(header.unwrap(), vec!["name", "age"]);
        assert_eq!(ko, "[[\"ko\", \"3\"], [\"lang\", \"1\"]]");
    }

    #[test]
    fn csv_quoted_commas_and_escapes() {
        let (ko, _) = csv_to_ko("a,\"b,c\",\"d\"\"e\"\n", false).unwrap();
        assert_eq!(ko, "[[\"a\", \"b,c\", \"d\\\"e\"]]");
    }

    #[test]
    fn csv_unterminated_quote_is_error() {
        assert!(csv_to_ko("a,\"unterminated\n", false).is_err());
    }

    #[test]
    fn python_function_to_ko() {
        let py = "def add(a, b):\n    return a + b\n";
        let ko = python_to_ko(py).unwrap();
        assert!(ko.contains("fn add(a, b) {"), "{ko}");
        assert!(ko.contains("return a + b;"), "{ko}");
        assert!(ko.trim_end().ends_with('}'), "{ko}");
    }

    #[test]
    fn python_control_flow_to_ko() {
        let py = "def f(n):\n\
                  if n > 0:\n\
                      return n\n\
                  elif n == 0:\n\
                      return 0\n\
                  else:\n\
                      return -1\n";
        let ko = python_to_ko(py).unwrap();
        assert!(ko.contains("if n > 0 {"), "{ko}");
        assert!(ko.contains("} else if n == 0 {"), "{ko}");
        assert!(ko.contains("} else {"), "{ko}");
        assert!(!ko.contains("KO-CONVERT"), "{ko}");
    }

    #[test]
    fn python_for_range_to_ko() {
        let py = "def f():\n    total = 0\n    for i in range(1, 5):\n        total = total + i\n    return total\n";
        let ko = python_to_ko(py).unwrap();
        // Python range(1, 5)는 1..4(포함 1, 배제 5)와 동일 — KO의 배제 범위
        // 1..5와 값 집합이 같다.
        assert!(ko.contains("for i in 1..5 {"), "{ko}");
        assert!(!ko.contains("KO-CONVERT"), "{ko}");
    }

    #[test]
    fn python_unsupported_lines_are_marked() {
        let py = "def f(xs):\n    xs.append(1)\n    return xs\n";
        let ko = python_to_ko(py).unwrap();
        assert!(ko.contains("KO-CONVERT"), "{ko}");
    }

    #[test]
    fn rust_fn_and_let_to_ko() {
        let rs = "fn add(a: i32, mut b: i32) -> i32 {\n    let sum = a + b;\n    return sum;\n}\n";
        let ko = rust_to_ko(rs).unwrap();
        assert!(ko.contains("fn add(a, b) {"), "{ko}");
        assert!(ko.contains("let sum = a + b;"), "{ko}");
        assert!(ko.contains("return sum;"), "{ko}");
        assert!(!ko.contains("KO-CONVERT"), "{ko}");
    }

    #[test]
    fn rust_println_and_for() {
        let rs = "fn main() {\n    for i in 0..10 {\n        println!(\"{}\", i);\n    }\n}\n";
        let ko = rust_to_ko(rs).unwrap();
        assert!(ko.contains("for i in 0..10 {"), "{ko}");
        assert!(ko.contains("println(i);"), "{ko}");
    }

    #[test]
    fn rust_unsupported_marked() {
        let rs =
            "fn f() {\n    let v = vec![1, 2];\n    match v.len() {\n        _ => {}\n    }\n}\n";
        let ko = rust_to_ko(rs).unwrap();
        assert!(ko.contains("KO-CONVERT"), "{ko}");
    }

    #[test]
    fn c_fn_decl_and_for_to_ko() {
        let c = "#include <stdio.h>\nint add(int a, int b) {\n    return a + b;\n}\nint main(void) {\n    int x = 0;\n    for (int i = 0; i < 10; i++) {\n        x = x + i;\n    }\n    printf(\"%d\", x);\n    return 0;\n}\n";
        let ko = c_to_ko(c).unwrap();
        assert!(ko.contains("fn add(a, b) {"), "{ko}");
        assert!(ko.contains("fn main() {"), "{ko}");
        assert!(ko.contains("let x = 0;"), "{ko}");
        assert!(ko.contains("for i in 0..10 {"), "{ko}");
        assert!(ko.contains("println(x);"), "{ko}");
        assert!(ko.contains("KO-CONVERT: skipped '#include"), "{ko}");
    }

    #[test]
    fn js_function_and_console_to_ko() {
        let js = "function add(a, b) {\n    return a + b;\n}\nconst x = add(1, 2);\nconsole.log(x);\nif (x === 3) {\n    console.log(\"ok\");\n}\n";
        let ko = js_to_ko(js).unwrap();
        assert!(ko.contains("fn add(a, b) {"), "{ko}");
        assert!(ko.contains("let x = add(1, 2);"), "{ko}");
        assert!(ko.contains("println(x);"), "{ko}");
        assert!(ko.contains("if x == 3 {"), "{ko}");
        assert!(!ko.contains("KO-CONVERT: unsupported"), "{ko}");
    }

    #[test]
    fn js_arrow_and_template_marked() {
        let js = "const f = (x) => x * 2;\nconsole.log(`hi ${x}`);\n";
        let ko = js_to_ko(js).unwrap();
        assert!(ko.contains("KO-CONVERT"), "{ko}");
    }

    #[test]
    fn split_args_respects_nesting() {
        assert_eq!(split_args("a, b, c"), vec!["a", " b", " c"]);
        assert_eq!(split_args("f(1, 2), g(3)"), vec!["f(1, 2)", " g(3)"]);
        assert_eq!(split_args("\"a,b\", c"), vec!["\"a,b\"", " c"]);
    }
}
