//! Built-in syntax styles (Phase 3, Step 3.2) — 18 grammar styles.
//!
//! The KO combination model is `(NaturalLanguageProfile) x (SyntaxProfile)`:
//! every syntax style below composes with any natural-language profile via
//! [`LanguageProfile::with_syntax`]. The built-in constructors use the
//! canonical English natural profile (EnglishRust-style keywords), so they
//! parse the English example suite out of the box.
//!
//! This module intentionally lives in its own file (with a separate
//! `impl LanguageProfile` block) so it can be extended additively while the
//! natural-language constructors in `lib.rs` evolve in parallel.
//!
//! Per-language choices follow the plan (§4.3 Step 3.2 / §5.1.1):
//!
//! | Style          | Block                       | Function              | Variable        | Return | Terminator |
//! |----------------|-----------------------------|-----------------------|-----------------|--------|------------|
//! | Rust           | Brace                       | Rust (`fn`)           | Let             | After  | Required   |
//! | C / C++        | Brace                       | Custom("") type-first | Plain           | Before | Required   |
//! | C#             | Brace                       | Custom("") type-first | Var (`var`)     | Before | Required   |
//! | Java           | Brace                       | Custom("") type-first | Plain           | Before | Required   |
//! | Kotlin         | Brace                       | Kotlin (`fun`)        | Val             | After  | Optional   |
//! | Swift          | Brace                       | Custom("func")        | Let             | After  | Optional   |
//! | Go             | Brace                       | Go (`func`)           | Walrus (`:=`)   | Before | Newline    |
//! | JavaScript     | Brace                       | JavaScript            | Let             | After  | Optional   |
//! | TypeScript     | Brace                       | JavaScript            | Let             | After  | Optional   |
//! | PHP            | Brace                       | Php (`function`)      | Custom("$")     | After  | Required   |
//! | Ruby           | EndKeyword { do, end }      | Custom("def")         | Plain           | After  | Newline    |
//! | Dart           | Brace                       | Custom("") type-first | Var             | Before | Required   |
//! | Lua            | EndKeyword { function,end } | Custom("function")    | Custom("local") | After  | Optional   |
//! | Haskell        | Indent (layout)             | Custom("") equations  | Let             | After  | Newline    |
//! | Elixir         | EndKeyword { do, end }      | Custom("def")         | Plain           | After  | Newline    |
//! | Pascal/Delphi  | EndKeyword { begin, end }   | Pascal                | Var             | After  | Required   |
//! | Free Pascal    | EndKeyword { begin, end }   | Pascal                | Var             | After  | Required   |
//! | Visual Basic   | EndKeyword { function,
//!                  end function }            | VisualBasic           | Custom("dim")   | As     | Newline    |

use crate::{
    BlockStyle, FunctionStyle, LanguageProfile, NaturalLanguageProfile, ReturnTypePosition,
    SyntaxProfile, TerminatorStyle, VariableStyle,
};

impl LanguageProfile {
    /// Compose a natural-language profile with a syntax style.
    ///
    /// This is the (natural x syntax) combination primitive, e.g.
    /// `LanguageProfile::with_syntax(NaturalLanguageProfile::korean(), "KoreanGo", syntax_go())`.
    pub fn with_syntax(natural: NaturalLanguageProfile, name: &str, syntax: SyntaxProfile) -> Self {
        Self {
            name: name.to_string(),
            syntax,
            natural,
        }
    }

    /// Rust style, explicitly named `"Rust"` — convenience alias for
    /// `english_rust()` so the reference style is available by name.
    pub fn rust() -> Self {
        Self::with_syntax(NaturalLanguageProfile::english(), "Rust", syntax_rust())
    }

    /// C: `int main() { ... }` — type-first definitions, required `;`.
    pub fn c() -> Self {
        Self::with_syntax(NaturalLanguageProfile::english(), "EnglishC", syntax_c())
    }

    /// C++: same shape as C.
    pub fn cpp() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishCpp",
            syntax_cpp(),
        )
    }

    /// C#: `void Method() { ... }`, `var x = 0;`.
    pub fn csharp() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishCSharp",
            syntax_csharp(),
        )
    }

    /// Java: `void main() { ... }`, `int x = 0;`.
    pub fn java() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishJava",
            syntax_java(),
        )
    }

    /// Kotlin: `fun f(): Int { ... }`, `val x = 0`.
    pub fn kotlin() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishKotlin",
            syntax_kotlin(),
        )
    }

    /// Swift: `func f() -> Int { ... }`, `let x = 0`.
    pub fn swift() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishSwift",
            syntax_swift(),
        )
    }

    /// Go: `func f() int { ... }`, `x := 0`, newline-terminated.
    pub fn go() -> Self {
        Self::with_syntax(NaturalLanguageProfile::english(), "EnglishGo", syntax_go())
    }

    /// JavaScript: `function f() { ... }`, `let x = 0`, ASI (optional `;`).
    pub fn javascript() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishJavaScript",
            syntax_javascript(),
        )
    }

    /// TypeScript: JavaScript layout with `: Type` annotations.
    pub fn typescript() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishTypeScript",
            syntax_typescript(),
        )
    }

    /// PHP: `function f(): int { ... }`, `$x = 0`, required `;`.
    pub fn php() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishPhp",
            syntax_php(),
        )
    }

    /// Ruby: `def f ... end`, `do ... end` blocks, newline-terminated.
    pub fn ruby() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishRuby",
            syntax_ruby(),
        )
    }

    /// Dart: `void main() { ... }`, `var x = 0;`.
    pub fn dart() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishDart",
            syntax_dart(),
        )
    }

    /// Lua: `function f() ... end`, `local x = 0`, optional `;`.
    pub fn lua() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishLua",
            syntax_lua(),
        )
    }

    /// Haskell: significant layout (indent), `let x = ...` bindings,
    /// equational definitions without a function keyword.
    pub fn haskell() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishHaskell",
            syntax_haskell(),
        )
    }

    /// Elixir: `def f do ... end`, `do ... end` blocks, pipe-first style.
    pub fn elixir() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishElixir",
            syntax_elixir(),
        )
    }

    /// (Object) Pascal: `function Name(): Integer; begin ... end;`, `var` blocks.
    pub fn pascal() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishPascal",
            syntax_pascal(),
        )
    }

    /// Delphi — alias of the Pascal style.
    pub fn delphi() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishDelphi",
            syntax_pascal(),
        )
    }

    /// Free Pascal — Pascal style under the FPC name.
    pub fn free_pascal() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishFreePascal",
            syntax_pascal(),
        )
    }

    /// Visual Basic: `Function F() As Integer ... End Function`,
    /// `Dim x As Integer`.
    pub fn visual_basic() -> Self {
        Self::with_syntax(
            NaturalLanguageProfile::english(),
            "EnglishVisualBasic",
            syntax_visual_basic(),
        )
    }
}

/// `FunctionStyle::Custom("")` — keyword-less, type-first definitions
/// (C, C++, C#, Java, Dart) or pure equations (Haskell).
fn type_first() -> FunctionStyle {
    FunctionStyle::Custom(String::new())
}

pub fn syntax_rust() -> SyntaxProfile {
    SyntaxProfile {
        block: BlockStyle::Brace,
        function: FunctionStyle::Rust,
        variable: VariableStyle::Let,
        return_type: ReturnTypePosition::After,
        ..SyntaxProfile::default()
    }
}

pub fn syntax_c() -> SyntaxProfile {
    SyntaxProfile {
        block: BlockStyle::Brace,
        function: type_first(),
        variable: VariableStyle::Plain,
        return_type: ReturnTypePosition::Before,
        ..SyntaxProfile::default()
    }
}

pub fn syntax_cpp() -> SyntaxProfile {
    syntax_c()
}

pub fn syntax_csharp() -> SyntaxProfile {
    SyntaxProfile {
        block: BlockStyle::Brace,
        function: type_first(),
        variable: VariableStyle::Var,
        return_type: ReturnTypePosition::Before,
        ..SyntaxProfile::default()
    }
}

pub fn syntax_java() -> SyntaxProfile {
    syntax_c()
}

pub fn syntax_kotlin() -> SyntaxProfile {
    SyntaxProfile {
        block: BlockStyle::Brace,
        function: FunctionStyle::Kotlin,
        variable: VariableStyle::Val,
        return_type: ReturnTypePosition::After,
        statement_terminator: TerminatorStyle::Optional,
        ..SyntaxProfile::default()
    }
}

pub fn syntax_swift() -> SyntaxProfile {
    SyntaxProfile {
        block: BlockStyle::Brace,
        function: FunctionStyle::Custom("func".to_string()),
        variable: VariableStyle::Let,
        return_type: ReturnTypePosition::After,
        statement_terminator: TerminatorStyle::Optional,
        ..SyntaxProfile::default()
    }
}

pub fn syntax_go() -> SyntaxProfile {
    SyntaxProfile {
        block: BlockStyle::Brace,
        function: FunctionStyle::Go,
        variable: VariableStyle::Walrus,
        return_type: ReturnTypePosition::Before,
        statement_terminator: TerminatorStyle::Newline,
        ..SyntaxProfile::default()
    }
}

pub fn syntax_javascript() -> SyntaxProfile {
    SyntaxProfile {
        block: BlockStyle::Brace,
        function: FunctionStyle::JavaScript,
        variable: VariableStyle::Let,
        return_type: ReturnTypePosition::After,
        statement_terminator: TerminatorStyle::Optional,
        ..SyntaxProfile::default()
    }
}

pub fn syntax_typescript() -> SyntaxProfile {
    syntax_javascript()
}

pub fn syntax_php() -> SyntaxProfile {
    SyntaxProfile {
        block: BlockStyle::Brace,
        function: FunctionStyle::Php,
        variable: VariableStyle::Custom("$".to_string()),
        return_type: ReturnTypePosition::After,
        ..SyntaxProfile::default()
    }
}

pub fn syntax_ruby() -> SyntaxProfile {
    SyntaxProfile {
        block: BlockStyle::EndKeyword {
            open: "do".to_string(),
            close: "end".to_string(),
        },
        function: FunctionStyle::Custom("def".to_string()),
        variable: VariableStyle::Plain,
        return_type: ReturnTypePosition::After,
        statement_terminator: TerminatorStyle::Newline,
        ..SyntaxProfile::default()
    }
}

pub fn syntax_dart() -> SyntaxProfile {
    SyntaxProfile {
        block: BlockStyle::Brace,
        function: type_first(),
        variable: VariableStyle::Var,
        return_type: ReturnTypePosition::Before,
        ..SyntaxProfile::default()
    }
}

pub fn syntax_lua() -> SyntaxProfile {
    SyntaxProfile {
        block: BlockStyle::EndKeyword {
            open: "function".to_string(),
            close: "end".to_string(),
        },
        function: FunctionStyle::Custom("function".to_string()),
        variable: VariableStyle::Custom("local".to_string()),
        return_type: ReturnTypePosition::After,
        statement_terminator: TerminatorStyle::Optional,
        ..SyntaxProfile::default()
    }
}

pub fn syntax_haskell() -> SyntaxProfile {
    SyntaxProfile {
        block: BlockStyle::Indent,
        function: type_first(),
        variable: VariableStyle::Let,
        return_type: ReturnTypePosition::After,
        indent_based: true,
        statement_terminator: TerminatorStyle::Newline,
        ..SyntaxProfile::default()
    }
}

pub fn syntax_elixir() -> SyntaxProfile {
    SyntaxProfile {
        block: BlockStyle::EndKeyword {
            open: "do".to_string(),
            close: "end".to_string(),
        },
        function: FunctionStyle::Custom("def".to_string()),
        variable: VariableStyle::Plain,
        return_type: ReturnTypePosition::After,
        statement_terminator: TerminatorStyle::Newline,
        ..SyntaxProfile::default()
    }
}

/// Pascal / Delphi / Free Pascal: `begin ... end` blocks,
/// `procedure`/`function` definitions, `var` declarations,
/// required `;`, `function Name(): Integer;` (type after the parens).
pub fn syntax_pascal() -> SyntaxProfile {
    SyntaxProfile {
        block: BlockStyle::EndKeyword {
            open: "begin".to_string(),
            close: "end".to_string(),
        },
        function: FunctionStyle::Pascal {
            procedure_kw: "procedure".to_string(),
            function_kw: "function".to_string(),
            begin_kw: "begin".to_string(),
            end_kw: "end".to_string(),
        },
        variable: VariableStyle::Var,
        return_type: ReturnTypePosition::After,
        ..SyntaxProfile::default()
    }
}

pub fn syntax_visual_basic() -> SyntaxProfile {
    SyntaxProfile {
        block: BlockStyle::EndKeyword {
            open: "function".to_string(),
            close: "end function".to_string(),
        },
        function: FunctionStyle::VisualBasic {
            open: "function".to_string(),
            close: "end function".to_string(),
        },
        variable: VariableStyle::Custom("dim".to_string()),
        return_type: ReturnTypePosition::AsKeyword,
        statement_terminator: TerminatorStyle::Newline,
        ..SyntaxProfile::default()
    }
}

/// Every built-in syntax style with its canonical (lowercase) name —
/// used by tooling such as `ko udl list` / profile scaffolding.
pub fn all_syntax_profiles() -> Vec<(&'static str, SyntaxProfile)> {
    vec![
        ("rust", syntax_rust()),
        ("c", syntax_c()),
        ("cpp", syntax_cpp()),
        ("csharp", syntax_csharp()),
        ("java", syntax_java()),
        ("kotlin", syntax_kotlin()),
        ("swift", syntax_swift()),
        ("go", syntax_go()),
        ("javascript", syntax_javascript()),
        ("typescript", syntax_typescript()),
        ("php", syntax_php()),
        ("ruby", syntax_ruby()),
        ("dart", syntax_dart()),
        ("lua", syntax_lua()),
        ("haskell", syntax_haskell()),
        ("elixir", syntax_elixir()),
        ("pascal", syntax_pascal()),
        ("delphi", syntax_pascal()),
        ("freepascal", syntax_pascal()),
        ("visualbasic", syntax_visual_basic()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn rust_alias_is_named_rust() {
        let p = LanguageProfile::rust();
        assert_eq!(p.name, "Rust");
        assert_eq!(p.syntax, syntax_rust());
        // Same shape as the reference EnglishRust profile.
        assert_eq!(p.syntax, LanguageProfile::english_rust().syntax);
        assert_eq!(p.natural.locale, "en-US");
    }

    #[test]
    fn with_syntax_combines_natural_and_syntax() {
        let p =
            LanguageProfile::with_syntax(NaturalLanguageProfile::korean(), "KoreanGo", syntax_go());
        assert_eq!(p.name, "KoreanGo");
        assert_eq!(p.natural.locale, "ko-KR");
        assert_eq!(p.syntax.function, FunctionStyle::Go);
        assert_eq!(p.syntax.variable, VariableStyle::Walrus);
    }

    #[test]
    fn go_uses_walrus_newline_and_brace() {
        let s = syntax_go();
        assert_eq!(s.block, BlockStyle::Brace);
        assert_eq!(s.function, FunctionStyle::Go);
        assert_eq!(s.variable, VariableStyle::Walrus);
        assert_eq!(s.return_type, ReturnTypePosition::Before);
        assert_eq!(s.statement_terminator, TerminatorStyle::Newline);
        assert!(!s.indent_based);
    }

    #[test]
    fn pascal_family_uses_begin_end() {
        for p in [
            LanguageProfile::pascal(),
            LanguageProfile::delphi(),
            LanguageProfile::free_pascal(),
        ] {
            assert_eq!(
                p.syntax.block,
                BlockStyle::EndKeyword {
                    open: "begin".to_string(),
                    close: "end".to_string(),
                }
            );
            assert_eq!(
                p.syntax.function,
                FunctionStyle::Pascal {
                    procedure_kw: "procedure".to_string(),
                    function_kw: "function".to_string(),
                    begin_kw: "begin".to_string(),
                    end_kw: "end".to_string(),
                }
            );
            assert_eq!(p.syntax.variable, VariableStyle::Var);
            assert_eq!(p.syntax.statement_terminator, TerminatorStyle::Required);
            // `function Name(): Integer;` — type after the parens.
            assert_eq!(p.syntax.return_type, ReturnTypePosition::After);
        }
        assert_eq!(
            LanguageProfile::delphi().syntax,
            LanguageProfile::pascal().syntax
        );
        assert_eq!(
            LanguageProfile::free_pascal().syntax,
            LanguageProfile::pascal().syntax
        );
    }

    #[test]
    fn vb_uses_end_keyword_and_as_return() {
        let p = LanguageProfile::visual_basic();
        assert_eq!(
            p.syntax.block,
            BlockStyle::EndKeyword {
                open: "function".to_string(),
                close: "end function".to_string(),
            }
        );
        assert_eq!(
            p.syntax.function,
            FunctionStyle::VisualBasic {
                open: "function".to_string(),
                close: "end function".to_string(),
            }
        );
        assert_eq!(p.syntax.return_type, ReturnTypePosition::AsKeyword);
        assert_eq!(p.syntax.variable, VariableStyle::Custom("dim".to_string()));
    }

    #[test]
    fn python_family_haskell_use_indent() {
        let s = syntax_haskell();
        assert!(s.indent_based);
        assert_eq!(s.block, BlockStyle::Indent);
        assert_eq!(s.statement_terminator, TerminatorStyle::Newline);
    }

    #[test]
    fn all_constructors_have_distinct_names() {
        let profiles = [
            LanguageProfile::rust(),
            LanguageProfile::c(),
            LanguageProfile::cpp(),
            LanguageProfile::csharp(),
            LanguageProfile::java(),
            LanguageProfile::kotlin(),
            LanguageProfile::swift(),
            LanguageProfile::go(),
            LanguageProfile::javascript(),
            LanguageProfile::typescript(),
            LanguageProfile::php(),
            LanguageProfile::ruby(),
            LanguageProfile::dart(),
            LanguageProfile::lua(),
            LanguageProfile::haskell(),
            LanguageProfile::elixir(),
            LanguageProfile::pascal(),
            LanguageProfile::delphi(),
            LanguageProfile::free_pascal(),
            LanguageProfile::visual_basic(),
        ];
        let mut names: Vec<&str> = profiles.iter().map(|p| p.name.as_str()).collect();
        names.sort_unstable();
        let len = names.len();
        names.dedup();
        assert_eq!(names.len(), len, "duplicate profile names: {names:?}");
    }

    /// The Phase 3 combination model: every natural-language profile
    /// (English, Korean, Japanese, Spanish + the 7 added alongside Phase 3)
    /// composes with every syntax style via `with_syntax`.
    #[test]
    fn natural_x_syntax_combination_matrix() {
        let naturals: Vec<(String, fn() -> NaturalLanguageProfile)> = vec![
            ("en-US".into(), NaturalLanguageProfile::english),
            ("ko-KR".into(), NaturalLanguageProfile::korean),
            ("ja-JP".into(), NaturalLanguageProfile::japanese),
            ("es-ES".into(), NaturalLanguageProfile::spanish),
            (
                NaturalLanguageProfile::chinese().locale.clone(),
                NaturalLanguageProfile::chinese,
            ),
            (
                NaturalLanguageProfile::french().locale.clone(),
                NaturalLanguageProfile::french,
            ),
            (
                NaturalLanguageProfile::german().locale.clone(),
                NaturalLanguageProfile::german,
            ),
            (
                NaturalLanguageProfile::italian().locale.clone(),
                NaturalLanguageProfile::italian,
            ),
            (
                NaturalLanguageProfile::portuguese().locale.clone(),
                NaturalLanguageProfile::portuguese,
            ),
            (
                NaturalLanguageProfile::russian().locale.clone(),
                NaturalLanguageProfile::russian,
            ),
            (
                NaturalLanguageProfile::arabic().locale.clone(),
                NaturalLanguageProfile::arabic,
            ),
        ];
        let syntaxes: Vec<(&str, fn() -> SyntaxProfile)> = vec![
            ("rust", syntax_rust),
            ("go", syntax_go),
            ("pascal", syntax_pascal),
            ("haskell", syntax_haskell),
            ("visualbasic", syntax_visual_basic),
            ("javascript", syntax_javascript),
        ];
        for (locale, natural) in &naturals {
            assert!(!locale.is_empty(), "natural profile has empty locale");
            for (style, syntax) in &syntaxes {
                let p =
                    LanguageProfile::with_syntax(natural(), &format!("{locale}-{style}"), syntax());
                assert_eq!(p.name, format!("{locale}-{style}"));
                // Keywords stay usable: the natural word for `if` survives.
                assert!(
                    !p.natural.keywords.is_empty(),
                    "{locale} x {style}: natural keywords lost in composition"
                );
            }
        }
    }

    // ---------- .dokdo profile files (Step 3.4) ----------

    fn profiles_dir() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../profiles")
    }

    /// Every hand-maintained .dokdo file must load via `from_toml_str` and
    /// re-serialize to a byte-identical second pass (stable round-trip).
    /// 로드 시 English Canonical Core가 시드되므로 1차 직렬화에는 core
    /// 항목이 포함된다 — 검증은 "로드→직렬화"와 "그 출력→재로드→재직렬화"
    /// 의 멱등성으로 한다.
    #[test]
    fn dokdo_files_load_and_round_trip() {
        for name in [
            "delphi",
            "free-pascal",
            "rust",
            "go",
            "javascript",
            "vb",
            "spanish-kotlin",
        ] {
            let path = profiles_dir().join(format!("{name}.dokdo"));
            let src = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
            let p = LanguageProfile::from_toml_str(&src)
                .unwrap_or_else(|e| panic!("{name}.dokdo failed to load: {e}"));
            let first = p.to_toml_string();
            let p2 = LanguageProfile::from_toml_str(&first)
                .unwrap_or_else(|e| panic!("{name}.dokdo round-trip failed to reload: {e}"));
            assert_eq!(
                p2.to_toml_string(),
                first,
                "{name}.dokdo is not idempotent across round-trips"
            );
            // 파일에 선언된 [keywords] 항목이 시드 후에도 보존되는지 확인
            // (override 항목은 core 시드에 의해 사라지면 안 된다).
            // [syntax] 섹션 안에 있을 때는 건너뛴다(indent_based 등 TOML 부울).
            let mut in_keywords = false;
            for line in src.lines() {
                let t = line.trim();
                if t.is_empty() || t.starts_with('#') {
                    continue;
                }
                if t.starts_with('[') {
                    in_keywords = t == "[keywords]";
                    continue;
                }
                if !in_keywords {
                    continue;
                }
                if let Some((text, canon)) = t.split_once(" = ") {
                    let text = text.trim_matches('"');
                    let canon = canon.trim_matches('"');
                    if let Some(kid) = crate::profile_file::keyword_from_canonical(canon) {
                        assert_eq!(
                            p.natural.keywords.get(text),
                            Some(&kid),
                            "{name}.dokdo keyword '{text}' lost after core seeding"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn delphi_dokdo_describes_pascal_syntax() {
        let src = std::fs::read_to_string(profiles_dir().join("delphi.dokdo")).unwrap();
        let p = LanguageProfile::from_toml_str(&src).unwrap();
        assert_eq!(p.name, "Delphi");
        assert_eq!(
            p.syntax.block,
            BlockStyle::EndKeyword {
                open: "begin".to_string(),
                close: "end".to_string(),
            }
        );
        assert_eq!(
            p.syntax.function,
            FunctionStyle::Pascal {
                procedure_kw: "procedure".to_string(),
                function_kw: "function".to_string(),
                begin_kw: "begin".to_string(),
                end_kw: "end".to_string(),
            }
        );
        assert_eq!(p.syntax.variable, VariableStyle::Var);
        assert_eq!(p.syntax.return_type, ReturnTypePosition::After);
        assert_eq!(p.syntax.statement_terminator, TerminatorStyle::Required);
        // Keywords survive the round trip (canonical -> same profile).
        assert_eq!(p.natural.keywords.get("if"), Some(&ko_token::KeywordId::IF));
        assert_eq!(
            p.natural.keywords.get("mod"),
            Some(&ko_token::KeywordId::MOD)
        );
    }

    #[test]
    fn vb_dokdo_describes_vb_syntax() {
        let src = std::fs::read_to_string(profiles_dir().join("vb.dokdo")).unwrap();
        let p = LanguageProfile::from_toml_str(&src).unwrap();
        assert_eq!(p.name, "VisualBasic");
        assert_eq!(
            p.syntax.block,
            BlockStyle::EndKeyword {
                open: "function".to_string(),
                close: "end function".to_string(),
            }
        );
        // `FunctionStyle::VisualBasic` serializes as `custom:function`
        // (the .dokdo encoding) and loads back as the custom keyword form.
        assert_eq!(
            p.syntax.function,
            FunctionStyle::Custom("function".to_string())
        );
        assert_eq!(p.syntax.return_type, ReturnTypePosition::AsKeyword);
        assert_eq!(p.syntax.variable, VariableStyle::Custom("dim".to_string()));
    }

    #[test]
    fn go_dokdo_uses_walrus_and_newline() {
        let src = std::fs::read_to_string(profiles_dir().join("go.dokdo")).unwrap();
        let p = LanguageProfile::from_toml_str(&src).unwrap();
        assert_eq!(p.name, "Go");
        assert_eq!(p.syntax.function, FunctionStyle::Go);
        assert_eq!(p.syntax.variable, VariableStyle::Walrus);
        assert_eq!(p.syntax.return_type, ReturnTypePosition::Before);
        assert_eq!(p.syntax.statement_terminator, TerminatorStyle::Newline);
        assert_eq!(p.syntax.block, BlockStyle::Brace);
        // Go spells the function keyword `func`.
        assert_eq!(
            p.natural.keywords.get("func"),
            Some(&ko_token::KeywordId::FUNCTION)
        );
    }

    #[test]
    fn javascript_dokdo_uses_javascript_style() {
        let src = std::fs::read_to_string(profiles_dir().join("javascript.dokdo")).unwrap();
        let p = LanguageProfile::from_toml_str(&src).unwrap();
        assert_eq!(p.name, "JavaScript");
        assert_eq!(p.syntax.function, FunctionStyle::JavaScript);
        assert_eq!(p.syntax.variable, VariableStyle::Let);
        assert_eq!(p.syntax.statement_terminator, TerminatorStyle::Optional);
    }

    #[test]
    fn rust_dokdo_matches_rust_style() {
        let src = std::fs::read_to_string(profiles_dir().join("rust.dokdo")).unwrap();
        let p = LanguageProfile::from_toml_str(&src).unwrap();
        assert_eq!(p.name, "Rust");
        assert_eq!(p.syntax, syntax_rust());
        assert_eq!(
            p.natural.keywords.get("fn"),
            Some(&ko_token::KeywordId::FUNCTION)
        );
    }
}
