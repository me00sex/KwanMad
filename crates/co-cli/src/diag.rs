//! CLI 진단 유틸 — 바이트 오프셋 → 줄/컬럼 변환과 파서 오류 보고.
//!
//! `co check`/`run`/`fmt`/`lint`의 오류 보고가 공유한다. 멀티바이트
//! (한글) 소스에서도 슬라이스 패닉 없이 문자 단위 컬럼을
//! 유지하는 것이 이 모듈의 계약이다.

use std::fmt;
use std::path::Path;

use crate::CliError;

/// 위치(줄·컬럼) 계산 — `format_location`과 공유한다. 컬럼은 바이트가
/// 아니라 문자 단위로 세어 한국어 키워드 소스에서도 의미가
/// 유지된다. 오프셋이 소스 범위를 벗어나면 `(1, 1)` 폴백을 돌려준다.
pub(crate) fn line_col(source: &str, start: usize) -> (usize, usize) {
    let source_lines: Vec<&str> = source.lines().collect();
    if source_lines.is_empty() || start >= source.len() {
        return (1, 1);
    }

    let mut line = 0usize;
    let mut offset = 0usize;
    let mut col_bytes = 0usize;
    for l in &source_lines {
        let line_len = l.len() + 1; // +1 for newline
        if offset + line_len > start {
            col_bytes = start - offset;
            break;
        }
        offset += line_len;
        line += 1;
    }
    // 바이트 오프셋이 멀티바이트 문자(한글 등) 중간에 놓일 수 있다
    // — 슬라이스가 패닉하지 않도록 가장 가까운 문자 경계로 후퇴한다.
    let Some(line_text) = source_lines.get(line) else {
        return (1, 1);
    };
    let mut col_bytes = col_bytes.min(line_text.len());
    while col_bytes > 0 && !line_text.is_char_boundary(col_bytes) {
        col_bytes -= 1;
    }
    let col_chars = line_text[..col_bytes].chars().count();
    (line + 1, col_chars + 1)
}

/// 파서 실패를 사람이 을 수 있는 보고로 포맷한다.
/// 각 진단마다 `--> 경로:줄:컬럼: 메시지` 한 줄과, 상위 5건에 한해
/// 소스 발췌와 캐럿(^)을 붙인다. 소스가 필요해 CLI 계층에서만 만들 수
/// 있다 — 파서의 `Display`는 오프셋 폴백만 제공한다.
pub fn format_parse_error(path: &Path, source: &str, err: &co_parser::ParseError) -> String {
    let errors = err.spanned();
    if errors.is_empty() {
        return err.to_string();
    }
    let mut out = format!("{} error(s)", errors.len());
    const SHOWN: usize = 5;
    for e in errors.iter().take(SHOWN) {
        let start = (e.span.start as usize).min(source.len());
        let (line, col) = line_col(source, start);
        out.push_str(&format!(
            "
 --> {}:{line}:{col}: {}",
            path.display(),
            strip_offset_suffix(&e.error.to_string())
        ));
        if let Some(l) = source.lines().nth(line - 1) {
            let visible = l.chars().take(120).collect::<String>();
            out.push_str(&format!("\n      | {visible}"));
            // 캐럿 길이 = 토큰 span(최대 40자)과 남은 줄 길이 중 작은 값.
            let caret_off = (e.span.len().max(1) as usize).min(40).min(
                l.chars()
                    .count()
                    .saturating_sub(col.saturating_sub(1))
                    .max(1),
            );
            out.push_str(&format!(
                "\n      | {}{}",
                " ".repeat(col - 1),
                "^".repeat(caret_off)
            ));
        }
    }
    if errors.len() > SHOWN {
        out.push_str(&format!(
            "\n  ... and {} more error(s)",
            errors.len() - SHOWN
        ));
    }
    out
}

/// Formatted multi-line error report (used by main for non-zero exits).
pub struct ErrorFormatter<'a> {
    err: &'a CliError,
}

impl<'a> ErrorFormatter<'a> {
    pub fn new(err: &'a CliError) -> Self {
        Self { err }
    }
}

impl fmt::Display for ErrorFormatter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.err {
            CliError::Lexer { message, location } => {
                writeln!(f, "error: lexer error: {}", message)?;
                writeln!(f, "  --> {}", location)
            }
            other => write!(f, "error: {}", other),
        }
    }
}

/// 진단 메시지에서 파서 `Display`가 붙이는 `at offset N` 접미사를 뗀다 —
/// CLI 보고는 이미 `경로:줄:컬럼`을 앞에 제공하므로 오프셋은 중복이다.
fn strip_offset_suffix(msg: &str) -> &str {
    match msg.find(" at offset ") {
        Some(idx) => &msg[..idx],
        None => msg,
    }
}
