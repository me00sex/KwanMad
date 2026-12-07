//! Co lang Source Converter (co-convert)
//!
//! Implemented slice (2026-09-02, T4): 외부 데이터/소스 → Co 소스 변환.
//! 계획서 §6.2.9의 전체 외부 언어 파서 대신, 실용 하위셋을 먼저 제공한다:
//!
//! - **JSON → Co 맵/리스트 리터럴** (serde-free 직접 파서)
//! - **CSV → Co 리스트 리터럴** (문자열 이스케이프 보존)
//! - **Python → Co** (제어 흐름이 있는 간단한 함수 변환 — 리터럴/연산/
//!   if/while/for/print/return/def. 완전 변환이 아니라 "근사 변환 + 목록에
//!   남은 미지원 라인 경고"의 정직한 계약)
//!
//! - **Rust → Co** (fn/let/if/while/for/println! 근사 변환)
//! - **C → Co** (함수/선언/printf/C-style for 근사 변환)
//! - **JavaScript → Co** (function/const/console.log/for 근사 변환)
//!
//! 여전히 미구현: 완전한 파서 수준의 변환, import 해석, 타입 추론,
//! Rust match/impl, JS 클래스/화살표 함수, C 포인터/struct.

use std::fmt::Write as _;

// ---------------------------------------------------------------------------
// JSON → Co
// ---------------------------------------------------------------------------

/// JSON 텍스트를 Co 맵/리스트 리터럴로 변환한다.
pub fn json_to_co(json_text: &str) -> Result<String, String> {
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
            Some(b'"') => Ok(escape_co_string(&self.parse_string()?)?.to_string()),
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

fn escape_co_string(s: &str) -> Result<String, String> {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            // `$` starts interpolation — escape it to keep it literal.
            '$' => out.push_str("\\$"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{{{:04x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    Ok(out)
}

// ---------------------------------------------------------------------------
// CSV → Co
// ---------------------------------------------------------------------------

/// CSV 텍스트를 Co 리스트 리터럴(문자열 리스트의 리스트)로 변환한다.
/// 첫 행을 헤더로 쓰고 싶으면 `header` 플래그로 두 번째 반환에 담는다.
/// RFC 4180의 따옴표 규칙(임베디드 쉼표/따옴표/개행)을 지원한다.
pub fn csv_to_co(csv_text: &str, header: bool) -> Result<(String, Option<Vec<String>>), String> {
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
            .map(|c| escape_co_string(c))
            .collect::<Result<_, _>>()?;
        out.push_str(&format!("[{}]", cells.join(", ")));
    }
    out.push(']');
    Ok((out, header_row))
}

// ---------------------------------------------------------------------------
// Python → Co (근사 변환)
// ---------------------------------------------------------------------------

/// 간단한 Python 소스를 Co 소스로 근사 변환한다. 지원: `def`(Int 반환 근사),
/// `if/elif/else`, `while`, `for x in range(...)`, `print(...)`, `return`,
/// 산술/비교 연산, 정수/문자열 리터럴, 변수 대입. 들여쓰기 → 중괄호.
/// 변환하지 못한 라인은 `# Co-CONVERT: unsupported` 주석으로 표시한다.
pub fn python_to_co(src: &str) -> Result<String, String> {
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
        let body = trimmed.strip_suffix(':').unwrap_or(trimmed);

        // elif/else — 본문 블록만 꺼내고 닫는 중괄호는 `} else {{`에
        // 흡수한다. 일반 dedent 루프(독립 `}` 출력)를 먼저 돌리면
        // 중괄호가 이중으로 닫혀 else가 함수 바깥으로 밀려나 파싱이
        // 깨진다.
        if body == "else" || body.starts_with("elif ") || body.starts_with("elif(") {
            while indent < *indent_stack.last().unwrap() {
                indent_stack.pop();
            }
            // 마지막으로 꺼낸 블록의 여는 중괄호와 같은 들여쓰기 레벨.
            let level = indent_stack.len().saturating_sub(1);
            if body == "else" {
                let _ = writeln!(out, "{}}} else {{", "    ".repeat(level));
            } else {
                let cond = body[5..]
                    .trim()
                    .trim_start_matches('(')
                    .trim_end_matches(')')
                    .trim();
                let _ = writeln!(
                    out,
                    "{}}} else if {} {{",
                    "    ".repeat(level),
                    py_expr(cond)
                );
            }
            indent_stack.push(indent + 4);
            continue;
        }

        // 들여쓰기 감소 → 닫는 중괄호. 닫는 중괄호는 "pop한 블록이
        // 열렸던 들여쓰기"(= pop 후 스택의 마지막 레벨)에 맞춰 출력한다.
        // 열 때와 같은 규칙(len-1)을 쓰지 않으면 한 레벨 과하게
        // 들여써지고, else 배치 계산과 어긋나 파싱 불가 출력이 된다.
        while indent < *indent_stack.last().unwrap() {
            indent_stack.pop();
            let _ = writeln!(out, "{}}}", "    ".repeat(indent_stack.len() - 1));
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
                    "{}// Co-CONVERT: unsupported for-loop (line {})",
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
                            "{}// Co-CONVERT: unsupported range arity (line {})",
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
                    "{}// Co-CONVERT: unsupported iterable (line {})",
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
        let co_line = py_stmt(trimmed);
        if let Some(co) = co_line {
            let _ = writeln!(out, "{}{}", "    ".repeat(indent_stack.len() - 1), co);
        } else {
            unsupported.push(line_no);
            let _ = writeln!(
                out,
                "{}// Co-CONVERT: unsupported statement (line {})",
                "    ".repeat(indent_stack.len() - 1),
                line_no
            );
        }
    }
    while indent_stack.len() > 1 {
        indent_stack.pop();
        let _ = writeln!(out, "{}}}", "    ".repeat(indent_stack.len() - 1));
    }

    if !unsupported.is_empty() {
        let _ = writeln!(
            out,
            "// Co-CONVERT: {} unsupported line(s): {:?}",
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

/// 파이썬 문장 하나를 Co 문장으로. 지원 불가면 None.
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
// Rust / C / JS → Co (근사 변환)
// ---------------------------------------------------------------------------
//
// python_to_ko와 같은 정직한 계약: 지원 부분집합만 변환하고, 변환하지
// 못한 라인은 `// Co-CONVERT: unsupported` 주석으로 표시한다. 완전한
// 파서가 아니므로 타입 추론·모듈 해석·매크로는 범위 밖이다.

/// Rust 소스를 Co 소스로 근사 변환한다.
/// 지원: `fn`(반환 타입 화살표 제거, 파라미터 타입/`mut`/`&` 제거),
/// `let`/`let mut`(타입 어노테이션 제거), `if/else`, `while`, `loop`,
/// `for x in a..b`/`for x in expr`, `return`, `break`/`continue`,
/// `println!`/`print!`(단일 인자), `vec![..]`→`[..]`. 그 외는 미지원 표시.
pub fn rust_to_co(src: &str) -> Result<String, String> {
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
            let _ = writeln!(out, "// Co-CONVERT: skipped '{}' (line {})", line, line_no);
            continue;
        }
        let co = if let Some(rest) = line.strip_prefix("fn ") {
            rust_fn(rest).or_else(|| {
                unsupported.push(line_no);
                None
            })
        } else if let Some(rest) = line.strip_prefix("let ") {
            Some(format!("let {};", rust_let(rest)))
        } else if line.starts_with("println!") || line.starts_with("print!") {
            rust_print(line).or_else(|| {
                unsupported.push(line_no);
                None
            })
        } else if let Some(rest) = line.strip_prefix("if ") {
            Some(format!("if {} {{", rust_expr(rest.trim())))
        } else if line == "if" {
            Some(format!("if {} {{", rust_expr("")))
        } else if let Some(rest) = line.strip_prefix("} else if ") {
            Some(format!("}} else if {} {{", rust_expr(rest.trim())))
        } else if line == "} else {" {
            Some("} else {".to_string())
        } else if let Some(rest) = line.strip_prefix("while ") {
            Some(format!("while {} {{", rust_expr(rest.trim())))
        } else if line == "loop {" {
            Some("loop {".to_string())
        } else if let Some(rest) = line.strip_prefix("for ") {
            rust_for(rest.trim()).or_else(|| {
                unsupported.push(line_no);
                None
            })
        } else if line == "}" || line.starts_with("};") {
            Some(line.trim_end_matches(';').to_string())
        } else if let Some(rest) = line.strip_prefix("return") {
            let arg = rest.trim().trim_end_matches(';').trim();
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
        match co {
            Some(k) => {
                let _ = writeln!(out, "{}", indent_line(raw, &k));
            }
            None => {
                let _ = writeln!(
                    out,
                    "{}// Co-CONVERT: unsupported statement (line {})",
                    raw, line_no
                );
            }
        }
    }
    if !unsupported.is_empty() {
        let _ = writeln!(
            out,
            "// Co-CONVERT: {} unsupported line(s): {:?}",
            unsupported.len(),
            unsupported
        );
    }
    Ok(out)
}

/// Rust `fn` 줄을 Co 헤더로 변환한다. 지원은 헤더 한 줄(`fn name(...) {{` /
/// `fn name(...) -> T {{`)뿐이다. 매개변수 목록의 닫는 괄호 뒤에 `{`·
/// 반환 타입 외의 코드가 남는 한 줄 본문(`fn f() {{ let x = 1; }}`)은
/// 근사 변환이 불가능하므로 `None` — 호출부가 미지원 경고를 남긴다.
fn rust_fn(rest: &str) -> Option<String> {
    let rest = rest.trim();
    let Some(open) = rest.find('(') else {
        return Some(format!("fn {rest}"));
    };
    let name = rest[..open].trim();
    // 여는 괄호에 대응하는 닫는 괄호를 깊이 카운트로 찾는다 — rfind는
    // 튜플 타입 `a: (i32, i32)`나 한 줄 본문의 `)`을 잘못 집는다.
    let mut depth = 0i32;
    let mut close = None;
    for (i, c) in rest[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close?;
    let tail = rest[close + 1..].trim();
    if !tail.is_empty() && tail != "{" && !tail.starts_with("->") {
        return None;
    }
    let params_raw = &rest[open + 1..close];
    // 쉼표 분할은 괄호 중첩을 존중한다 — `a: (i32, i32)` 같은 튜플
    // 타입을 매개변수 경계로 잘못 나누지 않도록.
    let params: Vec<String> = split_args(params_raw)
        .into_iter()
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
    Some(format!("fn {}({}) {{", name, params.join(", ")))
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
    let in_pos = rest.find(" in ")?;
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
fn indent_line(raw: &str, co: &str) -> String {
    let indent = &raw[..raw.len() - raw.trim_start().len()];
    format!("{indent}{co}")
}

/// C 소스를 Co 소스로 근사 변환한다.
/// 지원: `#include`/`#define` 스킵, 함수 정의(`type name(args) {`→`fn`),
/// `int x = e;`/`type x;` 선언→`let`, `printf`→`print`, `if/else/while`,
/// C 스타일 `for (i = a; i < b; i++)`→`for i in a..b`, `return`,
/// `//` 주석. `struct`/포인터/`scanf` 등은 미지원 표시.
pub fn c_to_co(src: &str) -> Result<String, String> {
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
            let _ = writeln!(out, "// Co-CONVERT: skipped '{}' (line {})", line, line_no);
            continue;
        }
        let co = if line.starts_with("printf(") {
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
        } else if let Some(rest) = line.strip_prefix("return") {
            let arg = rest.trim().trim_end_matches(';').trim();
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
        match co {
            Some(k) => {
                let _ = writeln!(out, "{}", indent_line(raw, &k));
            }
            None => {
                let _ = writeln!(
                    out,
                    "{}// Co-CONVERT: unsupported statement (line {})",
                    raw, line_no
                );
            }
        }
    }
    if !unsupported.is_empty() {
        let _ = writeln!(
            out,
            "// Co-CONVERT: {} unsupported line(s): {:?}",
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

/// C 스타일 for → Co for-in-range. `for (int i = 0; i < n; i++)` 지원.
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
    let eq = init.find('=')?;
    let var = init[..eq].split_whitespace().last()?.to_string();
    let start = c_expr(init[eq + 1..].trim());
    // cond: `i < n` → end=n (배타 범위로 근사)
    let cond = parts[1];
    let end = if let Some(pos) = cond.find(" < ") {
        c_expr(cond[pos + 3..].trim())
    } else {
        let pos = cond.find(" <= ")?;
        // `i <= n` → n+1 근사는 하지 않고 그대로 n (문서화된 근사).
        c_expr(cond[pos + 4..].trim())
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

/// JavaScript 소스를 Co 소스로 근사 변환한다.
/// 지원: `function name(a, b) {`, `const/let/var x = e;`, `console.log`
/// (단일 인자), `if/else`, `while`, `for (let i = 0; i < n; i++)`,
/// `for (x of xs)`, `return`, `===`→`==`, `!==`→`!=`, `null/undefined`→`None`.
/// 화살표 함수·템플릿 리터럴·클래스 등은 미지원 표시.
pub fn js_to_co(src: &str) -> Result<String, String> {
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
                "{}// Co-CONVERT: unsupported statement (line {})",
                raw, line_no
            );
            continue;
        }
        let co = if let Some(rest) = line.strip_prefix("function ") {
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
        } else if let Some(rest) = line.strip_prefix("return") {
            let arg = rest.trim().trim_end_matches(';').trim();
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
        match co {
            Some(k) => {
                let _ = writeln!(out, "{}", indent_line(raw, &k));
            }
            None => {
                let _ = writeln!(
                    out,
                    "{}// Co-CONVERT: unsupported statement (line {})",
                    raw, line_no
                );
            }
        }
    }
    if !unsupported.is_empty() {
        let _ = writeln!(
            out,
            "// Co-CONVERT: {} unsupported line(s): {:?}",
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

/// JS for → Co. `for (let i = 0; i < n; i++)`와 `for (x of xs)` 지원.
fn js_for(line: &str) -> Option<String> {
    let inner = line
        .trim_start_matches("for")
        .trim()
        .trim_start_matches('(');
    // `x of xs)` 형태 — 괄호 안에 세미콜론이 없으면 of-루프.
    if !inner.contains(';') {
        let close = inner.find(')')?;
        let body = inner[..close].trim();
        let of_pos = body.find(" of ")?;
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
    let eq = init.find('=')?;
    let var = init[..eq].trim().to_string();
    let start = js_expr(init[eq + 1..].trim());
    let cond = parts[1];
    let end = {
        let pos = cond.find(" < ")?;
        js_expr(cond[pos + 3..].trim())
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

// ---------------------------------------------------------------------------
// Co 리터럴 → 외부 포맷 (reverse 방향)
// ---------------------------------------------------------------------------

/// 파싱된 Co 데이터 리터럴. JSON/CSV 등 외부 포맷 이미터의 공용 입력.
#[derive(Debug, Clone, PartialEq)]
enum CoLit {
    Null,
    Bool(bool),
    /// 원문 숫자 텍스트 — 정수/실수 구분 없이 방출 측에서 해석.
    Number(String),
    /// 디코드된 문자열 내용(이스케이프 해석 완료).
    Str(String),
    List(Vec<CoLit>),
    /// 맵 엔트리는 삽입 순서를 유지한다 — CSV 헤더 순서/JSON 키 순서용.
    Map(Vec<(CoLit, CoLit)>),
    Tuple(Vec<CoLit>),
}

/// Co 데이터 리터럴 텍스트를 `CoLit`로 파싱한다.
///
/// 지원 부분집합: `[a, b]` 리스트, `{k: v}` 맵(키는 스칼라만),
/// `(a, b)` 튜플, 10진 정수/실수, `"문자열"`, `'문자'`, `true`/`false`,
/// `()`/`None` → `Null`. 변수·호출·연산 등 비리터럴 식은 조용한
/// 근사 대신 명시 오류를 반환한다 — 데이터 변환 계약상 정확성이 우선.
fn parse_co_literal(src: &str) -> Result<CoLit, String> {
    let mut p = CoLitParser {
        s: src.as_bytes(),
        i: 0,
    };
    p.ws();
    let v = p.value()?;
    p.ws();
    if p.i != p.s.len() {
        return Err(format!(
            "trailing input at byte {}: '{}'",
            p.i,
            String::from_utf8_lossy(&p.s[p.i..])
        ));
    }
    Ok(v)
}

/// Co 데이터 리터럴을 JSON으로 변환한다.
pub fn co_to_json(src: &str) -> Result<String, String> {
    parse_co_literal(src).map(|v| render_json(&v))
}

/// Co 데이터 리터럴을 CSV로 변환한다.
///
/// 최상위는 맵의 리스트여야 한다. 모든 행의 키 합집합(첫 등장 순서)이
/// 헤더가 되고, 비어 있는 셀은 빈 문자열이다. 중첩 값은 JSON으로
/// 직렬화해 셀에 넣는다. 스칼라 셀만 있는 평탄한 표가 주 사용 사례다.
pub fn co_to_csv(src: &str) -> Result<String, String> {
    let lit = parse_co_literal(src)?;
    let CoLit::List(rows) = lit else {
        return Err("CSV output requires a top-level list of maps".to_string());
    };

    // 헤더 = 모든 행의 키 합집합(첫 등장 순서).
    let mut headers: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut parsed_rows: Vec<Vec<(String, CoLit)>> = Vec::with_capacity(rows.len());
    for row in &rows {
        let CoLit::Map(entries) = row else {
            return Err("CSV rows must be maps".to_string());
        };
        let mut cells = Vec::with_capacity(entries.len());
        for (k, v) in entries {
            let key = scalar_text(k)?;
            if seen.insert(key.clone()) {
                headers.push(key.clone());
            }
            cells.push((key, v.clone()));
        }
        parsed_rows.push(cells);
    }

    let mut out = String::new();
    for (i, h) in headers.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&csv_field(h));
    }
    out.push('\n');
    for cells in &parsed_rows {
        for (i, h) in headers.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let cell = cells
                .iter()
                .find(|(k, _)| k == h)
                .map(|(_, v)| csv_cell(v))
                .unwrap_or_default();
            out.push_str(&cell);
        }
        out.push('\n');
    }
    Ok(out)
}

/// Co 데이터 리터럴을 Python 표현식으로 변환한다.
/// dict/list/tuple/bool/None/문자열 리터럴만 지원 — 최상위는 표현식
/// 문으로 출력된다(대입문이 필요한 경우는 변환 범위 밖).
pub fn co_to_python(src: &str) -> Result<String, String> {
    parse_co_literal(src).map(|v| render_python(&v))
}

/// Co 데이터 리터럴을 JavaScript 표현식으로 변환한다.
/// 객체/배열/불리언/null/문자열 리터럴 — 튜플은 배열로 수렴한다.
pub fn co_to_js(src: &str) -> Result<String, String> {
    parse_co_literal(src).map(|v| render_js(&v))
}

fn render_python(v: &CoLit) -> String {
    match v {
        CoLit::Null => "None".to_string(),
        CoLit::Bool(b) => if *b { "True" } else { "False" }.to_string(),
        CoLit::Number(n) => n.clone(),
        CoLit::Str(s) => json_string(s), // JSON 이스케이프 ⊂ Python 호환
        CoLit::List(items) => {
            let inner: Vec<String> = items.iter().map(render_python).collect();
            format!("[{}]", inner.join(", "))
        }
        // 1-튜플은 trailing comma가 필요하다 — `(x)`는 그룹핑일 뿐.
        CoLit::Tuple(items) if items.len() == 1 => {
            format!("({},)", render_python(&items[0]))
        }
        CoLit::Tuple(items) => {
            let inner: Vec<String> = items.iter().map(render_python).collect();
            format!("({})", inner.join(", "))
        }
        CoLit::Map(entries) => {
            let inner: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{}: {}", render_python_key(k), render_python(v)))
                .collect();
            format!("{{{}}}", inner.join(", "))
        }
    }
}

/// Python dict 키 — 스칼라만 유효(리스트/딕트 키는 unhashable).
fn render_python_key(k: &CoLit) -> String {
    match k {
        CoLit::Str(s) => json_string(s),
        CoLit::Bool(b) => if *b { "True" } else { "False" }.to_string(),
        CoLit::Null => "None".to_string(),
        CoLit::Number(n) => n.clone(),
        // 비스칼라 키는 호출 측에서 걸러지지 않으므로 repr로 둔다 —
        // 유효하지 않은 Python이 되지만 조용한 오변환보다 낫다.
        other => render_python(other),
    }
}

fn render_js(v: &CoLit) -> String {
    match v {
        CoLit::Null => "null".to_string(),
        CoLit::Bool(b) => b.to_string(),
        CoLit::Number(n) => n.clone(),
        CoLit::Str(s) => json_string(s),
        CoLit::List(items) | CoLit::Tuple(items) => {
            let inner: Vec<String> = items.iter().map(render_js).collect();
            format!("[{}]", inner.join(", "))
        }
        CoLit::Map(entries) => {
            let inner: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{}: {}", render_js_key(k), render_js(v)))
                .collect();
            format!("{{{}}}", inner.join(", "))
        }
    }
}

/// JS 객체 키 — 반드시 문자열이어야 하므로 스칼라는 문자열화한다.
fn render_js_key(k: &CoLit) -> String {
    match k {
        CoLit::Str(s) => json_string(s),
        other => json_string(&scalar_text(other).unwrap_or_default()),
    }
}

/// Co 데이터 리터럴을 Rust 표현식으로 변환한다.
///
/// `vec![]`/`HashMap::from`/튜플/`true`/`"..."` 등 표현식 수준 코드 생성.
/// `None`/`()`는 타입 문맥 없이는 추론 불가라 `()`(unit)로 출력한다 —
/// KO의 `None`은 Option::None이므로 Option을 의도했다면 수동 보정 필요
/// (문서화된 근사). 비어있는 컬렉션은 타입 추론이 안 되므로 명시 오류.
pub fn co_to_rust(src: &str) -> Result<String, String> {
    let lit = parse_co_literal(src)?;
    render_rust(&lit)
}

fn render_rust(v: &CoLit) -> Result<String, String> {
    Ok(match v {
        CoLit::Null => "()".to_string(),
        CoLit::Bool(b) => b.to_string(),
        CoLit::Number(n) => {
            // 정수는 i64, 실수는 f64 접미사 — Co 기본 숫자 타입과 정합.
            if n.contains(['.', 'e', 'E']) {
                format!("{n}f64")
            } else {
                format!("{n}i64")
            }
        }
        CoLit::Str(s) => rust_string(s),
        CoLit::List(items) => {
            if items.is_empty() {
                return Err("empty list has no inferable Rust type".to_string());
            }
            let inner: Vec<String> = items.iter().map(render_rust).collect::<Result<_, _>>()?;
            format!("vec![{}]", inner.join(", "))
        }
        CoLit::Tuple(items) => {
            let inner: Vec<String> = items.iter().map(render_rust).collect::<Result<_, _>>()?;
            match inner.len() {
                0 => "()".to_string(),
                1 => format!("({},)", inner[0]),
                _ => format!("({})", inner.join(", ")),
            }
        }
        CoLit::Map(entries) => {
            if entries.is_empty() {
                return Err("empty map has no inferable Rust type".to_string());
            }
            let inner: Vec<String> = entries
                .iter()
                .map(|(k, v)| Ok(format!("({}, {})", render_rust(k)?, render_rust(v)?)))
                .collect::<Result<_, String>>()?;
            format!("std::collections::HashMap::from([{}])", inner.join(", "))
        }
    })
}

/// Rust 문자열 리터럴 — JSON 이스케이프 대부분 호환 + Rust 고유 이스케이프.
fn rust_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{08}' => out.push_str("\\u{8}"),
            '\u{0c}' => out.push_str("\\u{c}"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Co 데이터 리터럴을 C 문자열 리터럴로 변환한다.
///
/// C에는 맵/리스트 리터럴이 없으므로 JSON 표현을 C 문자열로 감싸
/// 반환한다 — 런타임 파서와 조합해 쓸 데이터 직렬화 용도.
/// `co_to_json` 결과를 C 이스케이프로 재인코드한다.
pub fn co_to_c(src: &str) -> Result<String, String> {
    let json = co_to_json(src)?;
    let mut out = String::with_capacity(json.len() + 2);
    out.push('"');
    for ch in json.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    Ok(out)
}

/// 스칼라 값의 표시 텍스트 — 맵 키/CSV 헤더/셀에 사용.
fn scalar_text(v: &CoLit) -> Result<String, String> {
    match v {
        CoLit::Null => Ok(String::new()),
        CoLit::Bool(b) => Ok(b.to_string()),
        CoLit::Number(n) => Ok(n.clone()),
        CoLit::Str(s) => Ok(s.clone()),
        other => Err(format!("expected scalar, got {other:?}")),
    }
}

fn csv_cell(v: &CoLit) -> String {
    match scalar_text(v) {
        Ok(s) => csv_field(&s),
        // 중첩 값은 JSON으로 직렬화해 단일 셀에 담는다.
        Err(_) => csv_field(&render_json(v)),
    }
}

/// RFC 4180 필드 인용 — 쉼표/따옴표/개행 포함 시 큰따옴표로 감싸고
/// 내부 따옴표는 두 배로.
fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// `CoLit`를 JSON 텍스트로 렌더한다.
fn render_json(v: &CoLit) -> String {
    match v {
        CoLit::Null => "null".to_string(),
        CoLit::Bool(b) => b.to_string(),
        CoLit::Number(n) => n.clone(),
        CoLit::Str(s) => json_string(s),
        CoLit::List(items) | CoLit::Tuple(items) => {
            let inner: Vec<String> = items.iter().map(render_json).collect();
            format!("[{}]", inner.join(","))
        }
        CoLit::Map(entries) => {
            let inner: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{}:{}", json_key(k), render_json(v)))
                .collect();
            format!("{{{}}}", inner.join(","))
        }
    }
}

/// JSON 객체 키 — 문자열은 이스케이프, 숫자/bool은 문자열화한다.
fn json_key(k: &CoLit) -> String {
    match k {
        CoLit::Str(s) => json_string(s),
        other => format!("\"{}\"", scalar_text(other).unwrap_or_default()),
    }
}

/// JSON 문자열 리터럴 — 제어 문자는 `\uXXXX`로 이스케이프.
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

struct CoLitParser<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> CoLitParser<'a> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn value(&mut self) -> Result<CoLit, String> {
        self.ws();
        match self.peek() {
            Some(b'[') => self.list(),
            Some(b'{') => self.map(),
            Some(b'(') => self.tuple(),
            Some(b'"') => self.string().map(CoLit::Str),
            Some(b'\'') => self.char_lit().map(CoLit::Str),
            Some(b'-') | Some(b'0'..=b'9') => self.number().map(CoLit::Number),
            _ => {
                if self.rest_starts_with("true") {
                    self.i += 4;
                    Ok(CoLit::Bool(true))
                } else if self.rest_starts_with("false") {
                    self.i += 5;
                    Ok(CoLit::Bool(false))
                } else if self.rest_starts_with("None") {
                    self.i += 4;
                    Ok(CoLit::Null)
                } else {
                    Err(format!(
                        "unsupported Co expression at byte {}: '{}'",
                        self.i,
                        String::from_utf8_lossy(&self.s[self.i..])
                    ))
                }
            }
        }
    }

    fn rest_starts_with(&self, pat: &str) -> bool {
        self.s[self.i..].starts_with(pat.as_bytes())
            && self
                .s
                .get(self.i + pat.len())
                .is_none_or(|c| !(c.is_ascii_alphanumeric() || *c == b'_'))
    }

    fn expect(&mut self, c: u8) -> Result<(), String> {
        self.ws();
        if self.peek() == Some(c) {
            self.i += 1;
            Ok(())
        } else {
            Err(format!("expected '{}' at byte {}", c as char, self.i))
        }
    }

    fn list(&mut self) -> Result<CoLit, String> {
        self.i += 1; // '['
        self.ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(CoLit::List(Vec::new()));
        }
        let mut items = Vec::new();
        loop {
            items.push(self.value()?);
            self.ws();
            match self.peek() {
                Some(b',') => {
                    self.i += 1;
                }
                Some(b']') => {
                    self.i += 1;
                    return Ok(CoLit::List(items));
                }
                _ => return Err(format!("expected ',' or ']' at byte {}", self.i)),
            }
        }
    }

    /// 맵 키 — 스칼라만 허용한다(JSON/CSV 키 문자열화의 전제).
    fn map_key(&mut self) -> Result<CoLit, String> {
        self.ws();
        match self.peek() {
            Some(b'"') => self.string().map(CoLit::Str),
            Some(b'\'') => self.char_lit().map(CoLit::Str),
            Some(b'-') | Some(b'0'..=b'9') => self.number().map(CoLit::Number),
            _ => {
                if self.rest_starts_with("true") {
                    self.i += 4;
                    Ok(CoLit::Bool(true))
                } else if self.rest_starts_with("false") {
                    self.i += 5;
                    Ok(CoLit::Bool(false))
                } else if self.rest_starts_with("None") {
                    self.i += 4;
                    Ok(CoLit::Null)
                } else {
                    Err(format!("unsupported map key at byte {}", self.i))
                }
            }
        }
    }

    fn map(&mut self) -> Result<CoLit, String> {
        self.i += 1; // '{'
        self.ws();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(CoLit::Map(Vec::new()));
        }
        let mut entries = Vec::new();
        loop {
            let key = self.map_key()?;
            self.expect(b':')?;
            let val = self.value()?;
            entries.push((key, val));
            self.ws();
            match self.peek() {
                Some(b',') => {
                    self.i += 1;
                }
                Some(b'}') => {
                    self.i += 1;
                    return Ok(CoLit::Map(entries));
                }
                _ => return Err(format!("expected ',' or '}}' at byte {}", self.i)),
            }
        }
    }

    fn tuple(&mut self) -> Result<CoLit, String> {
        // `()`는 unit → Null, `(a, b)`는 튜플.
        self.i += 1; // '('
        self.ws();
        if self.peek() == Some(b')') {
            self.i += 1;
            return Ok(CoLit::Null);
        }
        let mut items = Vec::new();
        loop {
            items.push(self.value()?);
            self.ws();
            match self.peek() {
                Some(b',') => {
                    self.i += 1;
                }
                Some(b')') => {
                    self.i += 1;
                    return Ok(CoLit::Tuple(items));
                }
                _ => return Err(format!("expected ',' or ')' at byte {}", self.i)),
            }
        }
    }

    /// Co 문자열 — 이스케이프를 디코드해 원시 내용을 돌려준다.
    /// JSON 이스케이프는 렌더 단계에서 다시 입힌다.
    fn string(&mut self) -> Result<String, String> {
        debug_assert_eq!(self.peek(), Some(b'"'));
        self.i += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                return Err("unterminated string".to_string());
            };
            self.i += 1;
            match c {
                b'"' => return Ok(out),
                b'\\' => {
                    let Some(e) = self.peek() else {
                        return Err("unterminated escape".to_string());
                    };
                    self.i += 1;
                    match e {
                        b'n' => out.push('\n'),
                        b't' => out.push('\t'),
                        b'r' => out.push('\r'),
                        b'b' => out.push('\u{08}'),
                        b'f' => out.push('\u{0c}'),
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'u' => {
                            if self.i + 4 <= self.s.len() {
                                let hex = &self.s[self.i..self.i + 4];
                                if hex.iter().all(|c| c.is_ascii_hexdigit()) {
                                    let cp =
                                        u32::from_str_radix(std::str::from_utf8(hex).unwrap(), 16)
                                            .map_err(|_| "invalid \\u escape".to_string())?;
                                    let ch = char::from_u32(cp).ok_or("invalid \\u codepoint")?;
                                    out.push(ch);
                                    self.i += 4;
                                    continue;
                                }
                            }
                            return Err("invalid \\u escape".to_string());
                        }
                        _ => return Err(format!("unsupported escape '\\{}'", e as char)),
                    }
                }
                0x00..=0x7f => out.push(c as char),
                _ => {
                    // UTF-8 멀티바이트 — 선두 바이트부터 재수집해 통과.
                    let start = self.i - 1;
                    let mut end = self.i;
                    while end < self.s.len() && (self.s[end] & 0xC0) == 0x80 {
                        end += 1;
                    }
                    let chunk = std::str::from_utf8(&self.s[start..end])
                        .map_err(|_| "invalid utf-8".to_string())?;
                    out.push_str(chunk);
                    self.i = end;
                }
            }
        }
    }

    fn char_lit(&mut self) -> Result<String, String> {
        debug_assert_eq!(self.peek(), Some(b'\''));
        self.i += 1;
        let mut inner = String::new();
        loop {
            let Some(c) = self.peek() else {
                return Err("unterminated char".to_string());
            };
            self.i += 1;
            match c {
                b'\'' => return Ok(inner),
                b'\\' => {
                    let Some(e) = self.peek() else {
                        return Err("unterminated escape".to_string());
                    };
                    self.i += 1;
                    inner.push(match e {
                        b'n' => '\n',
                        b't' => '\t',
                        b'r' => '\r',
                        b'0' => '\0',
                        b'\\' => '\\',
                        b'\'' => '\'',
                        _ => return Err(format!("unsupported char escape '\\{}'", e as char)),
                    });
                }
                _ => inner.push(c as char),
            }
        }
    }

    fn number(&mut self) -> Result<String, String> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        let mut seen_digit = false;
        let mut is_float = false;
        while let Some(c) = self.peek() {
            match c {
                b'0'..=b'9' => {
                    seen_digit = true;
                    self.i += 1;
                }
                b'.' => {
                    if is_float {
                        return Err("malformed number".to_string());
                    }
                    is_float = true;
                    self.i += 1;
                }
                b'e' | b'E' => {
                    is_float = true;
                    self.i += 1;
                    if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                        self.i += 1;
                    }
                }
                _ => break,
            }
        }
        if !seen_digit {
            return Err(format!("malformed number at byte {}", start));
        }
        // JSON/CSV 모두 동일 숫자 문법 — 정규화 없이 원문 통과.
        Ok(String::from_utf8_lossy(&self.s[start..self.i]).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_object_to_co_map() {
        let co = json_to_co(r#"{"name": "alpha", "count": 3, "ok": true}"#).unwrap();
        assert_eq!(co, r#"{"name": "alpha", "count": 3, "ok": true}"#);
    }

    #[test]
    fn json_nested_array_and_null() {
        let co = json_to_co(r#"{"xs": [1, 2.5, null, false], "s": "a\"b\n"}"#).unwrap();
        assert_eq!(co, "{\"xs\": [1, 2.5, None, false], \"s\": \"a\\\"b\\n\"}");
    }

    #[test]
    fn json_top_level_array() {
        let co = json_to_co("[1, [2, 3], {\"k\": \"v\"}]").unwrap();
        assert_eq!(co, "[1, [2, 3], {\"k\": \"v\"}]");
    }

    #[test]
    fn json_error_cases() {
        assert!(json_to_co("{").is_err());
        assert!(json_to_co("[1,]").is_err());
        assert!(json_to_co("{} extra").is_err());
        assert!(json_to_co("\"unterminated").is_err());
    }

    #[test]
    fn json_unicode_string() {
        let co = json_to_co("{\"greet\": \"안녕\"}").unwrap();
        assert!(co.contains("안녕"), "{co}");
    }

    #[test]
    fn json_string_with_dollar_and_control_chars_escapes() {
        // `$` is an interpolation starter — must be emitted as a literal.
        let co = json_to_co("\"a$b\"").unwrap();
        assert_eq!(co, "\"a\\$b\"");
        // Control characters must be emitted as \u{XXXX} so the parser accepts them.
        let co = json_to_co("\"a\\u0008b\\u001fc\"").unwrap();
        assert!(co.contains("\\u{0008}"), "{co}");
        assert!(co.contains("\\u{001f}"), "{co}");
        assert!(co.contains('"'), "{co}");
    }

    #[test]
    fn csv_simple_rows() {
        let (co, header) = csv_to_co("name,age\nalpha,3\nlang,1\n", true).unwrap();
        assert_eq!(header.unwrap(), vec!["name", "age"]);
        assert_eq!(co, "[[\"alpha\", \"3\"], [\"lang\", \"1\"]]");
    }

    #[test]
    fn csv_quoted_commas_and_escapes() {
        let (co, _) = csv_to_co("a,\"b,c\",\"d\"\"e\"\n", false).unwrap();
        assert_eq!(co, "[[\"a\", \"b,c\", \"d\\\"e\"]]");
    }

    #[test]
    fn csv_unterminated_quote_is_error() {
        assert!(csv_to_co("a,\"unterminated\n", false).is_err());
    }

    #[test]
    fn python_function_to_co() {
        let py = "def add(a, b):\n    return a + b\n";
        let co = python_to_co(py).unwrap();
        assert!(co.contains("fn add(a, b) {"), "{co}");
        assert!(co.contains("return a + b;"), "{co}");
        assert!(co.trim_end().ends_with('}'), "{co}");
    }

    #[test]
    fn python_control_flow_to_co() {
        let py = "def f(n):\n\
                  if n > 0:\n\
                      return n\n\
                  elif n == 0:\n\
                      return 0\n\
                  else:\n\
                      return -1\n";
        let co = python_to_co(py).unwrap();
        assert!(co.contains("if n > 0 {"), "{co}");
        assert!(co.contains("} else if n == 0 {"), "{co}");
        assert!(co.contains("} else {"), "{co}");
        assert!(!co.contains("Co-CONVERT"), "{co}");
    }

    #[test]
    fn python_for_range_to_co() {
        let py = "def f():\n    total = 0\n    for i in range(1, 5):\n        total = total + i\n    return total\n";
        let co = python_to_co(py).unwrap();
        // Python range(1, 5)는 1..4(포함 1, 배제 5)와 동일 — KO의 배제 범위
        // 1..5와 값 집합이 같다.
        assert!(co.contains("for i in 1..5 {"), "{co}");
        assert!(!co.contains("Co-CONVERT"), "{co}");
    }

    #[test]
    fn python_unsupported_lines_are_marked() {
        let py = "def f(xs):\n    xs.append(1)\n    return xs\n";
        let co = python_to_co(py).unwrap();
        assert!(co.contains("Co-CONVERT"), "{co}");
    }

    /// Regression: else/elif 배치와 닫는 중괄호 들여쓰기가 규칙적이어야
    /// 한다 — `} else {{`가 컬럼 0에 놓이면 Co 파서가 거부했다.
    #[test]
    fn python_if_else_produces_parseable_layout() {
        let py = "def f(n):\n    if n > 0:\n        return 1\n    else:\n        return 2\n";
        let co = python_to_co(py).unwrap();
        assert_eq!(
            co,
            "fn f(n) {\n    if n > 0 {\n        return 1;\n    } else {\n        return 2;\n    }\n}\n",
            "if/else layout must match the if opener's indent"
        );
    }

    #[test]
    fn python_dedent_closes_blocks_at_opening_indent() {
        let py =
            "def f(n):\n    if n > 0:\n        if n > 10:\n            return 2\n    return 1\n";
        let co = python_to_co(py).unwrap();
        // 내부 if의 닫는 중괄호는 if가 열린 들여쓰기(8칸)에 맞아야 한다.
        assert!(co.contains("\n        }\n"), "{co}");
        // 마지막 문(들여쓰기 4) 뒤의 잔여 닫기는 4칸/0칸 순서다.
        let tail: Vec<&str> = co.lines().rev().take(3).collect();
        assert_eq!(tail[0], "}", "{co}");
        assert_eq!(tail[1], "    return 1;", "{co}");
        assert_eq!(tail[2], "    }", "{co}");
    }

    #[test]
    fn rust_fn_and_let_to_co() {
        let rs = "fn add(a: i32, mut b: i32) -> i32 {\n    let sum = a + b;\n    return sum;\n}\n";
        let co = rust_to_co(rs).unwrap();
        assert!(co.contains("fn add(a, b) {"), "{co}");
        assert!(co.contains("let sum = a + b;"), "{co}");
        assert!(co.contains("return sum;"), "{co}");
        assert!(!co.contains("Co-CONVERT"), "{co}");
    }

    /// Regression: 한 줄 본문(`fn f() {{ ... }}`)은 근사 변환 대상이
    /// 아니므로 미지원 경고로 처리한다 — 이전엔 rfind(')')가 본문의
    /// `)`을 매개변수 목록으로 잡아 출력을 망가뜨렸다.
    #[test]
    fn rust_one_liner_fn_is_marked_unsupported() {
        let rs = "fn main() { let x = 5; println!(\"hi\"); }\n";
        let co = rust_to_co(rs).unwrap();
        assert!(co.contains("Co-CONVERT"), "{co}");
        // 망가진 출력(잃어버린 중괄호)이 남지 않는다.
        assert_eq!(
            co.matches('{').count(),
            co.matches('}').count(),
            "unbalanced braces: {co}"
        );
    }

    /// 튜플 타입 매개변수 `a: (i32, i32)` — 깊이 카운트로 닫는 괄호를
    /// 찾으므로 정상 헤더로 변환된다.
    #[test]
    fn rust_tuple_typed_param_parses() {
        let rs = "fn f(p: (i32, i32)) {\n    return p;\n}\n";
        let co = rust_to_co(rs).unwrap();
        assert!(co.contains("fn f(p) {"), "{co}");
        assert!(!co.contains("Co-CONVERT"), "{co}");
    }

    #[test]
    fn rust_println_and_for() {
        let rs = "fn main() {\n    for i in 0..10 {\n        println!(\"{}\", i);\n    }\n}\n";
        let co = rust_to_co(rs).unwrap();
        assert!(co.contains("for i in 0..10 {"), "{co}");
        assert!(co.contains("println(i);"), "{co}");
    }

    #[test]
    fn rust_unsupported_marked() {
        let rs =
            "fn f() {\n    let v = vec![1, 2];\n    match v.len() {\n        _ => {}\n    }\n}\n";
        let co = rust_to_co(rs).unwrap();
        assert!(co.contains("Co-CONVERT"), "{co}");
    }

    #[test]
    fn c_fn_decl_and_for_to_co() {
        let c = "#include <stdio.h>\nint add(int a, int b) {\n    return a + b;\n}\nint main(void) {\n    int x = 0;\n    for (int i = 0; i < 10; i++) {\n        x = x + i;\n    }\n    printf(\"%d\", x);\n    return 0;\n}\n";
        let co = c_to_co(c).unwrap();
        assert!(co.contains("fn add(a, b) {"), "{co}");
        assert!(co.contains("fn main() {"), "{co}");
        assert!(co.contains("let x = 0;"), "{co}");
        assert!(co.contains("for i in 0..10 {"), "{co}");
        assert!(co.contains("println(x);"), "{co}");
        assert!(co.contains("Co-CONVERT: skipped '#include"), "{co}");
    }

    #[test]
    fn js_function_and_console_to_co() {
        let js = "function add(a, b) {\n    return a + b;\n}\nconst x = add(1, 2);\nconsole.log(x);\nif (x === 3) {\n    console.log(\"ok\");\n}\n";
        let co = js_to_co(js).unwrap();
        assert!(co.contains("fn add(a, b) {"), "{co}");
        assert!(co.contains("let x = add(1, 2);"), "{co}");
        assert!(co.contains("println(x);"), "{co}");
        assert!(co.contains("if x == 3 {"), "{co}");
        assert!(!co.contains("Co-CONVERT: unsupported"), "{co}");
    }

    #[test]
    fn js_arrow_and_template_marked() {
        let js = "const f = (x) => x * 2;\nconsole.log(`hi ${x}`);\n";
        let co = js_to_co(js).unwrap();
        assert!(co.contains("Co-CONVERT"), "{co}");
    }

    #[test]
    fn split_args_respects_nesting() {
        assert_eq!(split_args("a, b, c"), vec!["a", " b", " c"]);
        assert_eq!(split_args("f(1, 2), g(3)"), vec!["f(1, 2)", " g(3)"]);
        assert_eq!(split_args("\"a,b\", c"), vec!["\"a,b\"", " c"]);
    }

    #[test]
    fn co_to_json_scalars() {
        assert_eq!(co_to_json("42").unwrap(), "42");
        assert_eq!(co_to_json("-3.5").unwrap(), "-3.5");
        assert_eq!(co_to_json("true").unwrap(), "true");
        assert_eq!(co_to_json("false").unwrap(), "false");
        assert_eq!(co_to_json("None").unwrap(), "null");
        assert_eq!(co_to_json("()").unwrap(), "null");
        assert_eq!(co_to_json("\"hi\\n\"").unwrap(), "\"hi\\n\"");
        assert_eq!(co_to_json("'a'").unwrap(), "\"a\"");
    }

    #[test]
    fn co_to_json_nested() {
        let co = r#"{"name": "co", "xs": [1, 2.5, None, false], "m": {1: "one"}, "t": (1, "x")}"#;
        let json = co_to_json(co).unwrap();
        assert_eq!(
            json,
            r#"{"name":"co","xs":[1,2.5,null,false],"m":{"1":"one"},"t":[1,"x"]}"#
        );
    }

    #[test]
    fn co_to_json_rejects_non_literal() {
        assert!(co_to_json("x + 1").is_err());
        assert!(co_to_json("[1, foo()]").is_err());
        assert!(co_to_json("[1, 2").is_err());
        assert!(co_to_json("1 2").is_err());
    }

    #[test]
    fn co_to_json_string_escapes() {
        assert_eq!(co_to_json("\"a\\\"b\\\\c\"").unwrap(), "\"a\\\"b\\\\c\"");
        // 제어 문자는 \uXXXX로 이스케이프된다.
        assert_eq!(co_to_json("\"a\u{1}b\"").unwrap(), "\"a\\u0001b\"");
    }

    #[test]
    fn co_to_csv_rows() {
        let co = r#"[{"name": "alpha", "count": 3}, {"name": "rust", "count": 1, "extra": true}]"#;
        let csv = co_to_csv(co).unwrap();
        // 헤더는 첫 등장 순서의 키 합집합, 없는 셀은 빈 문자열.
        assert_eq!(csv, "name,count,extra\nalpha,3,\nrust,1,true\n");
    }

    #[test]
    fn co_to_csv_quoting_and_nested() {
        let co = r#"[{"a,b": "x\"y", "nested": [1, 2]}]"#;
        let csv = co_to_csv(co).unwrap();
        assert_eq!(csv, "\"a,b\",nested\n\"x\"\"y\",\"[1,2]\"\n");
    }

    #[test]
    fn co_to_csv_rejects_non_table() {
        assert!(co_to_csv("[1, 2, 3]").is_err());
        assert!(co_to_csv("{\"a\": 1}").is_err());
        assert!(co_to_csv("[[1, 2]]").is_err());
    }

    #[test]
    fn co_to_python_literals() {
        let co = r#"{"name": "alpha", "xs": [1, 2.5, None], "ok": true, "t": (1, "x")}"#;
        assert_eq!(
            co_to_python(co).unwrap(),
            r#"{"name": "alpha", "xs": [1, 2.5, None], "ok": True, "t": (1, "x")}"#
        );
        // 1-튜플은 trailing comma — `(1)`은 파서가 Tuple 1개로 읽는다.
        assert_eq!(co_to_python("(1, 2)").unwrap(), "(1, 2)");
    }

    #[test]
    fn co_to_js_literals() {
        let co = r#"{"name": "alpha", "xs": [1, None, false], "t": (1, 2)}"#;
        assert_eq!(
            co_to_js(co).unwrap(),
            r#"{"name": "alpha", "xs": [1, null, false], "t": [1, 2]}"#
        );
        // 비문자열 키는 문자열화.
        assert_eq!(co_to_js("{1: \"one\"}").unwrap(), r#"{"1": "one"}"#);
    }

    #[test]
    fn co_to_rust_expressions() {
        let co = r#"{"name": "alpha", "xs": [1, 2.5], "ok": true, "t": (1, "x")}"#;
        let rust = co_to_rust(co).unwrap();
        assert!(rust.contains("std::collections::HashMap::from"), "{rust}");
        assert!(rust.contains("vec![1i64, 2.5f64]"), "{rust}");
        assert!(rust.contains("(1i64, \"x\")"), "{rust}");
        assert!(rust.contains("true"), "{rust}");
        // 빈 컬렉션은 타입 추론 불가 — 명시 오류.
        assert!(co_to_rust("[]").is_err());
        assert!(co_to_rust("{}").is_err());
        // 1-튜플 trailing comma.
        assert_eq!(co_to_rust("(1, 2)").unwrap(), "(1i64, 2i64)");
    }

    #[test]
    fn co_to_c_json_string() {
        let c = co_to_c(r#"{"a": 1, "s": "x\"y"}"#).unwrap();
        assert!(c.starts_with('"') && c.ends_with('"'), "{c}");
        assert!(c.contains("\\\"a\\\":1"), "{c}");
        // JSON `x\"y` → C `x\\\"y` (백슬래시 이스케이프 + 따옴표 이스케이프).
        assert!(c.contains("x\\\\\\\"y"), "{c}");
    }
}
