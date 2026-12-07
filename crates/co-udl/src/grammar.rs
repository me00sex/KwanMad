//! UDL Grammar Engine (Phase 3, Step 3.1) and Conflict Resolver (Step 3.5).
//!
//! Step 3.1 — layout handling: a [`GrammarProfile`] describes how a grammar
//! lays out blocks ([`Layout::Brace`], [`Layout::Indent`] or
//! [`Layout::EndKeyword`]). The [`LayoutProcessor`] converts source written
//! in one layout into brace form (the canonical token layout of the Co
//! pipeline) and back:
//!
//! * Python-style indentation → `{ }` blocks (`if x:` → `if x {`, dedent → `}`)
//! * End-keyword blocks → `{ }` (Pascal `begin`/`end`, VB `Function`/`End Function`)
//! * Brace form → indentation (the "vice versa" direction)
//!
//! Step 3.5 — profile priority: [`ProfilePriority`] encodes the precedence
//! `Project Override > User Profile > Custom > Language > Core`, and
//! [`resolve_conflict`] merges overlapping profiles, emitting warnings on
//! conflicts (the same keyword mapped to different targets) and recording
//! fallbacks (a keyword the higher-priority profile lacks is inherited from
//! a lower-priority profile).

use crate::{BlockStyle, LanguageProfile};
use co_token::{KeywordId, OperatorId};
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// Step 3.1 — Grammar profile + layout processor
// ---------------------------------------------------------------------------

/// Layout family of a grammar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Layout {
    /// `{ ... }` blocks (Rust, C, Java, Go, JS, ...).
    Brace,
    /// Indentation-delimited blocks (Python).
    Indent,
    /// Keyword-delimited blocks: `begin ... end` (Pascal),
    /// `Function ... End Function` (VB), `def ... end` (Ruby).
    EndKeyword { open: String, close: String },
}

/// Grammar-level view of a profile: how blocks are laid out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrammarProfile {
    pub name: String,
    pub layout: Layout,
}

impl GrammarProfile {
    pub fn brace(name: &str) -> Self {
        Self {
            name: name.to_string(),
            layout: Layout::Brace,
        }
    }

    pub fn indent(name: &str) -> Self {
        Self {
            name: name.to_string(),
            layout: Layout::Indent,
        }
    }

    pub fn end_keyword(name: &str, open: &str, close: &str) -> Self {
        Self {
            name: name.to_string(),
            layout: Layout::EndKeyword {
                open: open.to_string(),
                close: close.to_string(),
            },
        }
    }
}

impl From<&LanguageProfile> for GrammarProfile {
    /// Derive the grammar profile (layout descriptor) from a full
    /// [`LanguageProfile`] — grammar composition over the syntax profile.
    fn from(p: &LanguageProfile) -> Self {
        let layout = match &p.syntax.block {
            BlockStyle::Brace => Layout::Brace,
            BlockStyle::Indent => Layout::Indent,
            BlockStyle::EndKeyword { open, close } => Layout::EndKeyword {
                open: open.clone(),
                close: close.clone(),
            },
        };
        Self {
            name: p.name.clone(),
            layout,
        }
    }
}

/// Layout processor (Step 3.1): converts source between layout families.
///
/// Brace form is the canonical form the Co pipeline consumes; the processor
/// turns indent- or end-keyword-delimited source into equivalent brace-form
/// "token hints" (inserted `{` / `}`) and vice versa.
pub struct LayoutProcessor;

/// Header keywords that open a block in Python-style indent layout.
const INDENT_CONTINUATIONS: &[&str] = &["else", "elif", "except", "finally", "catch"];

impl LayoutProcessor {
    /// Convert `source` written in `profile`'s layout into brace form.
    ///
    /// * [`Layout::Brace`] — returned unchanged (already brace form).
    /// * [`Layout::Indent`] — indentation is replaced by `{ }`:
    ///   a header line ending with `:` (if/while/for/def/class/...) opens a
    ///   block, each dedent closes one, `else:`/`elif ...:` close and reopen
    ///   (`} else {`).
    /// * [`Layout::EndKeyword`] — the close keyword line (`end`, `end;`,
    ///   `end.`, `End Function`, ...) becomes `}`; the open keyword
    ///   (`begin`, `Function ...`, ...) opens a block.
    pub fn to_brace_form(source: &str, profile: &GrammarProfile) -> String {
        match &profile.layout {
            Layout::Brace => source.to_string(),
            Layout::Indent => indent_to_braces(source),
            Layout::EndKeyword { open, close } => end_keyword_to_braces(source, open, close),
        }
    }

    /// The "vice versa" direction: convert brace-form `source` into the
    /// indentation layout of `profile`. Only [`Layout::Indent`] targets are
    /// supported; other layouts are returned unchanged.
    pub fn to_indent_form(source: &str, profile: &GrammarProfile) -> String {
        match profile.layout {
            Layout::Indent => braces_to_indent(source),
            _ => source.to_string(),
        }
    }
}

/// Column width of the leading whitespace of a line (tab = 4).
fn indent_width(line: &str) -> usize {
    line.chars()
        .take_while(|c| c.is_whitespace())
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

/// Python-style indentation → braces.
fn indent_to_braces(source: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    // (opener_indent, child_indent) of the currently open blocks.
    let mut stack: Vec<(usize, usize)> = Vec::new();
    // Previous content line: (indent, opens_a_block, index in `out`).
    let mut prev: Option<(usize, bool, usize)> = None;

    for raw in source.lines() {
        if raw.trim().is_empty() {
            out.push(String::new());
            continue;
        }
        let indent = indent_width(raw);
        let ws: String = raw.chars().take_while(|c| c.is_whitespace()).collect();
        let rest = raw.trim();

        // Continuation headers (`else:`, `elif x:`, `except ...:`) close
        // the block opened at their own level and reopen one at the same
        // level — the closing brace is merged into the line (`} else {`).
        let is_continuation = rest.ends_with(':')
            && INDENT_CONTINUATIONS.contains(
                &rest
                    .trim_end_matches(':')
                    .split_whitespace()
                    .next()
                    .unwrap_or(""),
            );

        // Dedent: close every block deeper than this line. The closing
        // brace sits at the block opener's indentation. A continuation
        // line closes its own-level block through the `}` prefix instead.
        let mut prefix = String::new();
        while let Some(&(open_ind, child_ind)) = stack.last() {
            if child_ind > indent {
                stack.pop();
                if is_continuation && open_ind == indent {
                    prefix = "} ".to_string();
                } else {
                    out.push(format!("{}}}", " ".repeat(open_ind)));
                }
            } else {
                break;
            }
        }

        // If the previous content line was a header and this line is
        // deeper, the header opens a block: append `{` to it.
        if let Some((p_ind, is_header, p_idx)) = prev {
            if is_header && indent > p_ind {
                stack.push((p_ind, indent));
                if let Some(line) = out.get_mut(p_idx) {
                    line.push_str(" {");
                }
            }
        }

        // A header line ends with `:` (Python if/while/for/def/...).
        let content = rest.strip_suffix(':').unwrap_or(rest);
        out.push(format!("{ws}{prefix}{content}"));
        prev = Some((indent, rest.ends_with(':'), out.len() - 1));
    }
    // Close any blocks left open at EOF.
    while let Some(&(open_ind, _)) = stack.last() {
        stack.pop();
        out.push(format!("{}}}", " ".repeat(open_ind)));
    }
    let mut joined = out.join("\n");
    if source.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

/// Header keywords that receive a trailing `:` again in the reverse
/// (brace → indent) direction.
const INDENT_HEADERS: &[&str] = &[
    "if", "elif", "else", "while", "for", "def", "class", "try", "except", "finally", "with",
    "match", "case",
];

/// Brace form → Python-style indentation.
fn braces_to_indent(source: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut depth: usize = 0;
    for raw in source.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            out.push(String::new());
            continue;
        }
        // A line that is only `}` closes the current block.
        if trimmed == "}" {
            depth = depth.saturating_sub(1);
            continue;
        }
        // Header line ending with `{` (or a lone `{`): open a block.
        let (text, opened) = if let Some(stripped) = trimmed.strip_suffix('{') {
            (stripped.trim_end().to_string(), true)
        } else {
            (trimmed.to_string(), false)
        };
        // Restore the Python header colon (`if x {` → `if x:`).
        let first = text.split_whitespace().next().unwrap_or("");
        let colon = if opened && INDENT_HEADERS.contains(&first) {
            ":"
        } else {
            ""
        };
        out.push(format!("{}{}{}", "    ".repeat(depth), text, colon));
        if opened {
            depth += 1;
        }
    }
    let mut joined = out.join("\n");
    if source.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

/// `true` when `s` starts with the word `w` at a word boundary
/// (`"end"` matches `"end if"`, not `"endless"`).
fn word_starts(s: &str, w: &str) -> bool {
    !w.is_empty()
        && s.starts_with(w)
        && (s.len() == w.len() || s.as_bytes()[w.len()].is_ascii_whitespace())
}

/// `true` when `s` ends with the word `w` at a word boundary.
fn word_ends(s: &str, w: &str) -> bool {
    !w.is_empty()
        && s.ends_with(w)
        && (s.len() == w.len() || s.as_bytes()[s.len() - w.len() - 1].is_ascii_whitespace())
}

/// End-keyword layout → braces (Pascal `begin`/`end`, VB `Function`/`End
/// Function`). `open` may be empty (no dedicated opener keyword).
/// Original indentation is preserved.
fn end_keyword_to_braces(source: &str, open: &str, close: &str) -> String {
    let open_kw = open.trim().to_lowercase();
    let close_kw = close.trim().to_lowercase();
    let first_close_word = close_kw.split_whitespace().next().unwrap_or("").to_string();

    let mut out: Vec<String> = Vec::new();
    for raw in source.lines() {
        let rest = raw.trim_end();
        if rest.trim().is_empty() {
            out.push(String::new());
            continue;
        }
        let ws: String = rest.chars().take_while(|c| c.is_whitespace()).collect();
        let trimmed = rest.trim();
        // Normalize: lowercase, trailing `;` / `.` stripped ("end;" / "end.").
        let norm = trimmed
            .trim_end_matches([';', '.'])
            .trim_end()
            .to_lowercase();

        // Closer: `end`, `end;`, `end.`, `End Function`, ... Anything that
        // starts with the close keyword (or its first word, so `End If`
        // closes under an `end function`-style profile) closes a block.
        let matched_len = if word_starts(&norm, &close_kw) {
            close_kw.len()
        } else if word_starts(&norm, &first_close_word) {
            first_close_word.len()
        } else {
            0
        };
        if matched_len > 0 {
            out.push(format!("{ws}}}"));
            // `end else begin` → `}` followed by the reopened remainder.
            let remainder = norm[matched_len..].trim().to_string();
            if !remainder.is_empty() {
                let mut rest_line = remainder;
                if !open_kw.is_empty() && word_ends(&rest_line, &open_kw) {
                    rest_line.truncate(rest_line.len() - open_kw.len());
                    rest_line = rest_line.trim_end().to_string();
                    if !rest_line.is_empty() {
                        rest_line = format!("{rest_line} {{");
                    }
                }
                out.push(format!("{ws}{rest_line}"));
            }
            continue;
        }

        // Opener: the open keyword on its own line (Pascal `begin`),
        // at the end of a header (`function f(): Integer; begin`), or at
        // the start of a header (VB `Function Add(a) As Integer`).
        if !open_kw.is_empty() && (norm == open_kw || word_ends(&norm, &open_kw)) {
            let head_len = if norm == open_kw {
                // 독립 오프너(`begin` 단독 줄) — Co 파서는 begin을 모르므로
                // 헤더 없이 `{`만 남긴다(이전 구현은 단어를 유지해
                // "undefined identifier begin" 오류가 났다).
                0
            } else {
                // The open keyword (lowercase ASCII) sits at the end of the
                // trimmed text; strip it and keep the header.
                trimmed.len() - open_kw.len()
            };
            let head = trimmed[..head_len].trim_end();
            out.push(format!("{ws}{head} {{"));
            continue;
        }
        if !open_kw.is_empty() && word_starts(&norm, &open_kw) {
            out.push(format!("{ws}{trimmed} {{"));
            continue;
        }

        out.push(rest.to_string());
    }
    let mut joined = out.join("\n");
    if source.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

// ---------------------------------------------------------------------------
// Step 3.5 — Conflict Resolver (profile priority)
// ---------------------------------------------------------------------------

/// Precedence layers for profile resolution (Step 3.5), strongest first:
/// `Project Override > User Profile > Custom > Language > Core`.
///
/// The ordering is encoded in the declaration order (derives `Ord`), so
/// `ProjectOverride < UserProfile < ... < Core` — the *smaller* variant is
/// the *stronger* layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProfilePriority {
    /// Per-project override (`co.dokdo` / project config).
    ProjectOverride,
    /// User-level profile (`~/.dokdo` profiles).
    UserProfile,
    /// Custom user-defined UDL (UDL Designer).
    Custom,
    /// Built-in natural-language profile (English, Korean, ...).
    Language,
    /// Core defaults (lowest precedence).
    Core,
}

/// All priorities, strongest first.
pub const PROFILE_PRIORITY_ORDER: [ProfilePriority; 5] = [
    ProfilePriority::ProjectOverride,
    ProfilePriority::UserProfile,
    ProfilePriority::Custom,
    ProfilePriority::Language,
    ProfilePriority::Core,
];

/// Result of conflict resolution: the merged profile plus diagnostics.
#[derive(Clone, Debug)]
pub struct ConflictReport {
    /// Merged profile: highest-priority layer wins on conflicts; keywords
    /// missing from higher layers are inherited from lower ones.
    pub resolved: LanguageProfile,
    /// Conflicts found: the same keyword/type/function/operator mapped to
    /// different canonical targets by different layers.
    pub warnings: Vec<String>,
    /// Fallback resolutions: entries the higher-priority profiles lacked
    /// and were inherited from a lower-priority profile.
    pub fallbacks: Vec<String>,
}

impl ConflictReport {
    /// `true` when no conflicts and no fallbacks occurred.
    pub fn is_clean(&self) -> bool {
        self.warnings.is_empty() && self.fallbacks.is_empty()
    }
}

/// Resolve overlapping profiles (Step 3.5).
///
/// `profiles` must be ordered strongest first: `profiles[0]` is the Project
/// Override and the last entry is Core. The strongest layer wins on
/// conflicts (a warning is emitted per differing mapping); keywords missing
/// from the stronger layers are inherited from lower layers (recorded as
/// fallbacks). The resolved profile keeps the strongest layer's name,
/// locale and syntax (a warning is emitted if the syntax styles differ).
///
/// See [`resolve_conflict_tagged`] for the enum-tagged variant.
pub fn resolve_conflict(profiles: &[LanguageProfile]) -> ConflictReport {
    let Some(top) = profiles.first() else {
        let mut report = resolve_conflict(&[LanguageProfile::english_rust()]);
        report.warnings.insert(
            0,
            "no profiles provided — falling back to the core default (EnglishRust)".to_string(),
        );
        return report;
    };

    let mut warnings: Vec<String> = Vec::new();
    let mut fallbacks: Vec<String> = Vec::new();

    // Merge natural-language maps weakest → strongest so stronger entries
    // overwrite weaker ones; `providers` tracks which layer contributed
    // each surviving entry (used for the fallback report).
    let mut keywords: HashMap<String, KeywordId> = HashMap::new();
    let mut types: HashMap<String, crate::CanonicalType> = HashMap::new();
    let mut functions: HashMap<String, crate::BuiltinId> = HashMap::new();
    let mut operators: HashMap<String, OperatorId> = HashMap::new();
    let mut kw_providers: HashMap<String, String> = HashMap::new();
    let mut ty_providers: HashMap<String, String> = HashMap::new();
    let mut fn_providers: HashMap<String, String> = HashMap::new();
    let mut op_providers: HashMap<String, String> = HashMap::new();

    for layer in profiles.iter().rev() {
        merge_map(
            &mut keywords,
            &mut kw_providers,
            &layer.natural.keywords,
            layer,
            "keyword",
            &mut warnings,
        );
        merge_map(
            &mut types,
            &mut ty_providers,
            &layer.natural.types,
            layer,
            "type",
            &mut warnings,
        );
        merge_map(
            &mut functions,
            &mut fn_providers,
            &layer.natural.functions,
            layer,
            "function",
            &mut warnings,
        );
        merge_map(
            &mut operators,
            &mut op_providers,
            &layer.natural.operators,
            layer,
            "operator",
            &mut warnings,
        );
    }

    // Fallback rule (Step 3.5): an entry the top profile lacks is inherited
    // from the lower-priority layer that ended up providing it.
    for (providers, kind) in [
        (&kw_providers, "keyword"),
        (&ty_providers, "type"),
        (&fn_providers, "function"),
        (&op_providers, "operator"),
    ] {
        for (text, provider) in providers {
            if provider != &top.name {
                fallbacks.push(format!(
                    "{kind} '{text}' not defined by stronger profiles — inherited from '{provider}'"
                ));
            }
        }
    }
    // Deterministic reports regardless of HashMap iteration order.
    fallbacks.sort();
    warnings.sort();

    // Syntax: strongest layer wins; warn when layers disagree.
    let syntax = top.syntax.clone();
    for layer in profiles.iter().skip(1) {
        if layer.syntax != syntax {
            warnings.push(format!(
                "syntax style of '{}' differs from top profile '{}' — using '{}'",
                layer.name, top.name, top.name
            ));
        }
    }

    let mut resolved = top.clone();
    resolved.natural.keywords = keywords;
    resolved.natural.types = types;
    resolved.natural.functions = functions;
    resolved.natural.operators = operators;

    ConflictReport {
        resolved,
        warnings,
        fallbacks,
    }
}

/// Resolve enum-tagged profiles: sorted by [`ProfilePriority`] (strongest
/// first, stable for equal priorities) and then merged via
/// [`resolve_conflict`].
pub fn resolve_conflict_tagged(profiles: &[(ProfilePriority, LanguageProfile)]) -> ConflictReport {
    let mut sorted: Vec<&(ProfilePriority, LanguageProfile)> = profiles.iter().collect();
    sorted.sort_by_key(|(p, _)| *p);
    let ordered: Vec<LanguageProfile> = sorted.into_iter().map(|(_, p)| p.clone()).collect();
    resolve_conflict(&ordered)
}

/// Merge one natural-language map into the accumulated result.
///
/// * Entry already present with a different target → conflict warning;
///   the incoming (higher-priority) target wins.
/// * Entry not yet present → inserted and attributed to `layer` so the
///   caller can report fallbacks (entries the top profile lacked).
fn merge_map<T: PartialEq + Clone + std::fmt::Debug>(
    into: &mut HashMap<String, T>,
    providers: &mut HashMap<String, String>,
    from: &HashMap<String, T>,
    layer: &LanguageProfile,
    kind: &str,
    warnings: &mut Vec<String>,
) {
    for (text, target) in from {
        match into.get(text) {
            Some(existing) if existing != target => {
                let prev_layer = providers.get(text).map(String::as_str).unwrap_or("?");
                warnings.push(format!(
                    "{kind} '{text}' maps to {existing:?} in '{prev_layer}' but {target:?} in '{}' — keeping the higher-priority mapping {target:?}",
                    layer.name
                ));
                into.insert(text.clone(), target.clone());
                providers.insert(text.clone(), layer.name.clone());
            }
            // Same target as the existing entry: the entry now belongs to
            // this (stronger) layer, so it is not reported as a fallback.
            Some(_) => {
                providers.insert(text.clone(), layer.name.clone());
            }
            None => {
                into.insert(text.clone(), target.clone());
                providers.insert(text.clone(), layer.name.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NaturalLanguageProfile, ReturnTypePosition, SyntaxProfile};

    /// A minimal layer with an empty natural profile (so fallback tests
    /// only see the keywords they explicitly add).
    fn layer(name: &str) -> LanguageProfile {
        LanguageProfile::with_syntax(
            NaturalLanguageProfile {
                locale: "en-US".to_string(),
                keywords: HashMap::new(),
                types: HashMap::new(),
                functions: HashMap::new(),
                operators: HashMap::new(),
            },
            name,
            SyntaxProfile::default(),
        )
    }

    fn custom_layer(name: &str, keywords: &[(&str, KeywordId)]) -> LanguageProfile {
        let mut p = layer(name);
        for (text, id) in keywords {
            p.natural.keywords.insert(text.to_string(), *id);
        }
        p
    }

    // ---------- layout processor ----------

    #[test]
    fn brace_layout_is_identity() {
        let gp = GrammarProfile::brace("EnglishRust");
        let src = "fn main() {\n    return 0;\n}\n";
        assert_eq!(LayoutProcessor::to_brace_form(src, &gp), src);
        // Non-indent targets are untouched in the reverse direction too.
        assert_eq!(LayoutProcessor::to_indent_form(src, &gp), src);
    }

    #[test]
    fn python_indent_to_braces() {
        let gp = GrammarProfile::indent("EnglishPython");
        let src = "def main():\n    if x > 0:\n        print(x)\n    else:\n        print(-x)\n";
        let out = LayoutProcessor::to_brace_form(src, &gp);
        assert_eq!(
            out,
            "def main() {\n    if x > 0 {\n        print(x)\n    } else {\n        print(-x)\n    }\n}\n"
        );
    }

    #[test]
    fn nested_indent_and_while_for_convert() {
        let gp = GrammarProfile::indent("EnglishPython");
        let src = "def f(n):\n    for i in range(n):\n        while i > 0:\n            i = i - 1\n    return n\n";
        let out = LayoutProcessor::to_brace_form(src, &gp);
        assert_eq!(
            out,
            "def f(n) {\n    for i in range(n) {\n        while i > 0 {\n            i = i - 1\n        }\n    }\n    return n\n}\n"
        );
    }

    #[test]
    fn indent_form_round_trips_through_brace_form() {
        let gp = GrammarProfile::indent("EnglishPython");
        let src = "def f(n):\n    if n > 0:\n        return 1\n    return 0\n";
        let brace = LayoutProcessor::to_brace_form(src, &gp);
        let back = LayoutProcessor::to_indent_form(&brace, &gp);
        assert_eq!(
            back, src,
            "brace -> indent should restore the original layout"
        );
    }

    #[test]
    fn pascal_end_keyword_to_braces() {
        let gp = GrammarProfile::end_keyword("EnglishPascal", "begin", "end");
        let src = "function Add(a: Integer): Integer;\nbegin\n    Result := a + 1;\nend;\n";
        let out = LayoutProcessor::to_brace_form(src, &gp);
        // 독립 `begin`은 Co 파서가 소비할 수 있도록 `{`만 남긴다(단어 유지는
        // "undefined identifier begin" 오류의 원인).
        assert_eq!(
            out,
            "function Add(a: Integer): Integer;\n {\n    Result := a + 1;\n}\n"
        );
    }

    #[test]
    fn pascal_end_else_begin_reopens_block() {
        let gp = GrammarProfile::end_keyword("EnglishPascal", "begin", "end");
        // `end else begin` closes the block and reopens one for the else arm.
        let out = LayoutProcessor::to_brace_form("end else begin\n", &gp);
        assert_eq!(out, "}\nelse {\n");

        let src = "if x > 0 then\nbegin\n    writeln(1);\nend;\nbegin\n    writeln(2);\nend.\n";
        let out = LayoutProcessor::to_brace_form(src, &gp);
        assert_eq!(
            out,
            "if x > 0 then\n {\n    writeln(1);\n}\n {\n    writeln(2);\n}\n"
        );
    }

    #[test]
    fn vb_function_end_keyword_to_braces() {
        let gp = GrammarProfile::end_keyword("EnglishVisualBasic", "function", "end function");
        let src = "Function Add(a As Integer) As Integer\n    Return a + 1\nEnd Function\n";
        let out = LayoutProcessor::to_brace_form(src, &gp);
        assert_eq!(
            out,
            "Function Add(a As Integer) As Integer {\n    Return a + 1\n}\n"
        );
    }

    #[test]
    fn grammar_profile_derives_from_language_profile() {
        let gp = GrammarProfile::from(&LanguageProfile::delphi());
        assert_eq!(gp.name, "EnglishDelphi");
        assert_eq!(
            gp.layout,
            Layout::EndKeyword {
                open: "begin".to_string(),
                close: "end".to_string()
            }
        );
        let gp2 = GrammarProfile::from(&LanguageProfile::english_python());
        assert_eq!(gp2.layout, Layout::Indent);
        let gp3 = GrammarProfile::from(&LanguageProfile::rust());
        assert_eq!(gp3.layout, Layout::Brace);
    }

    // ---------- conflict resolver ----------

    #[test]
    fn project_override_wins_over_core() {
        let core = custom_layer("Core", &[("if", KeywordId::IF)]);
        let project = custom_layer("ProjectOverride", &[("if", KeywordId::WHILE)]);
        let report = resolve_conflict(&[project, core]);
        assert!(
            report.warnings.len() == 1,
            "expected one conflict warning: {report:?}"
        );
        assert_eq!(
            report.resolved.natural.keywords.get("if"),
            Some(&KeywordId::WHILE),
            "the project override must win"
        );
    }

    #[test]
    fn duplicate_mapping_with_different_target_warns() {
        let core = custom_layer(
            "Core",
            &[("if", KeywordId::IF), ("while", KeywordId::WHILE)],
        );
        let user = custom_layer("UserProfile", &[("if", KeywordId::WHILE)]);
        let report = resolve_conflict(&[user, core.clone()]);
        assert_eq!(report.warnings.len(), 1);
        assert!(
            report.warnings[0].contains("keyword 'if'"),
            "warning should name the conflicting keyword: {}",
            report.warnings[0]
        );
        assert!(
            report.warnings[0].contains("UserProfile") && report.warnings[0].contains("Core"),
            "warning should name both layers: {}",
            report.warnings[0]
        );
        // Same target mapped twice is *not* a conflict.
        let user_same = custom_layer("UserProfile", &[("while", KeywordId::WHILE)]);
        let report2 = resolve_conflict(&[user_same, core.clone()]);
        assert!(
            report2.warnings.is_empty(),
            "identical mappings are clean: {report2:?}"
        );
    }

    #[test]
    fn missing_keyword_inherits_from_lower_profile() {
        let core = custom_layer(
            "Core",
            &[("if", KeywordId::IF), ("while", KeywordId::WHILE)],
        );
        let top = custom_layer("ProjectOverride", &[("if", KeywordId::IF)]);
        let report = resolve_conflict(&[top, core]);
        // `while` is absent from the top profile -> inherited from Core.
        assert_eq!(
            report.resolved.natural.keywords.get("while"),
            Some(&KeywordId::WHILE)
        );
        assert!(
            report
                .fallbacks
                .iter()
                .any(|f| f.contains("'while'") && f.contains("Core")),
            "fallback should be recorded: {:?}",
            report.fallbacks
        );
        // `if` came from the top layer, so it is not a fallback.
        assert!(!report.fallbacks.iter().any(|f| f.contains("'if'")));
    }

    #[test]
    fn tagged_variant_sorts_by_priority() {
        let core = custom_layer("Core", &[("if", KeywordId::IF)]);
        let project = custom_layer("ProjectOverride", &[("if", KeywordId::WHILE)]);
        // Deliberately pass Core (lowest) first.
        let report = resolve_conflict_tagged(&[
            (ProfilePriority::Core, core),
            (ProfilePriority::ProjectOverride, project),
        ]);
        assert_eq!(
            report.resolved.natural.keywords.get("if"),
            Some(&KeywordId::WHILE)
        );
        assert_eq!(report.resolved.name, "ProjectOverride");
    }

    #[test]
    fn resolved_profile_uses_top_syntax_and_warns_on_difference() {
        let mut core = layer("Core");
        core.syntax.statement_terminator = crate::TerminatorStyle::Optional;
        let mut top = layer("ProjectOverride");
        top.syntax.return_type = ReturnTypePosition::Before;
        let expected_syntax = top.syntax.clone();
        let report = resolve_conflict(&[top, core]);
        assert_eq!(report.resolved.syntax, expected_syntax);
        assert_eq!(report.resolved.name, "ProjectOverride");
        assert!(
            report.warnings.iter().any(|w| w.contains("syntax style")),
            "syntax difference should warn: {:?}",
            report.warnings
        );
    }

    #[test]
    fn empty_profiles_fall_back_to_core_default() {
        let report = resolve_conflict(&[]);
        assert_eq!(report.resolved.name, "EnglishRust");
        assert!(!report.warnings.is_empty());
    }

    #[test]
    fn priority_order_matches_the_plan() {
        // Project Override > User Profile > Custom > Language > Core
        assert!(ProfilePriority::ProjectOverride < ProfilePriority::UserProfile);
        assert!(ProfilePriority::UserProfile < ProfilePriority::Custom);
        assert!(ProfilePriority::Custom < ProfilePriority::Language);
        assert!(ProfilePriority::Language < ProfilePriority::Core);
        assert_eq!(PROFILE_PRIORITY_ORDER[0], ProfilePriority::ProjectOverride);
        assert_eq!(PROFILE_PRIORITY_ORDER[4], ProfilePriority::Core);
    }

    #[test]
    fn clean_resolution_reports_nothing() {
        let core = custom_layer("Core", &[("if", KeywordId::IF)]);
        let top = custom_layer("ProjectOverride", &[("if", KeywordId::IF)]);
        let report = resolve_conflict(&[top, core]);
        assert!(report.is_clean(), "{report:?}");
    }
}
