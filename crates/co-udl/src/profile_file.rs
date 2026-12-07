//! UDL profile file I/O — `.dokdoprofile` TOML format.
//!
//! A profile file fully describes a UDL: canonical keyword/type/builtin
//! mappings plus the syntax style. This is the UDL Designer's file format
//! (Phase 4): `co udl new <natural>-<syntax>` scaffolds one, and
//! `co -p <file|.dokdoprofile name>` loads it.
//!
//! ```toml
//! [profile]
//! name = "SpanishKotlin"
//! locale = "es-ES"
//!
//! [syntax]
//! block = "brace"        # brace | indent | end:<open>:<close>
//! function = "kotlin"    # rust | python | kotlin | go | javascript | php | custom:<word>
//! variable = "val"       # let | var | val | walrus | plain | custom:<word>
//! return_type = "after"  # after | before | as
//! indent_based = false
//! terminator = "optional" # required | optional | newline
//!
//! [keywords]      # <source text> = <canonical keyword>
//! si = "if"
//!
//! [types]         # <source text> = <canonical type>
//! Entero = "int64"
//!
//! [functions]     # <source text> = <canonical builtin>
//! imprimir = "print"
//!
//! [operators]     # <source text> = <canonical operator>
//! y = "&&"
//! ```

use crate::{
    BlockStyle, BuiltinId, CanonicalType, FunctionStyle, LanguageProfile, NaturalLanguageProfile,
    ReturnTypePosition, SyntaxProfile, TerminatorStyle, VariableStyle,
};
use co_token::{KeywordId, OperatorId};

/// Canonical keyword name for a `KeywordId`.
pub fn keyword_to_canonical(id: KeywordId) -> &'static str {
    match id {
        KeywordId::FUNCTION => "function",
        KeywordId::LET => "let",
        KeywordId::CONST => "const",
        KeywordId::RETURN => "return",
        KeywordId::IF => "if",
        KeywordId::ELSE => "else",
        KeywordId::WHILE => "while",
        KeywordId::FOR => "for",
        KeywordId::LOOP => "loop",
        KeywordId::IN => "in",
        KeywordId::MATCH => "match",
        KeywordId::TRUE => "true",
        KeywordId::FALSE => "false",
        KeywordId::BREAK => "break",
        KeywordId::CONTINUE => "continue",
        KeywordId::STRUCT => "struct",
        KeywordId::ENUM => "enum",
        KeywordId::TRAIT => "trait",
        KeywordId::IMPL => "impl",
        KeywordId::USE => "use",
        KeywordId::AS => "as",
        KeywordId::PUB => "pub",
        KeywordId::MOD => "mod",
        KeywordId::EXTERN => "extern",
        KeywordId::TYPE => "type",
        KeywordId::SELF_ => "self",
        KeywordId::IMPORT => "import",
        KeywordId::FROM => "from",
        KeywordId::AND => "and",
        KeywordId::OR => "or",
        KeywordId::NOT => "not",
        KeywordId::WHEN => "when",
        KeywordId::SOME => "some",
        KeywordId::NONE => "none",
        KeywordId::OK => "ok",
        KeywordId::ERROR => "err",
        KeywordId::TRY => "try",
        KeywordId::CATCH => "catch",
        KeywordId::FINALLY => "finally",
        KeywordId::THROW => "throw",
        KeywordId::ASYNC => "async",
        KeywordId::AWAIT => "await",
        KeywordId::YIELD => "yield",
        KeywordId::STATIC => "static",
        KeywordId::MUT => "mut",
        KeywordId::REF => "ref",
        KeywordId::WHERE => "where",
        KeywordId::CLASS => "class",
        KeywordId::INTERFACE => "interface",
        KeywordId::EXTENDS => "extends",
        KeywordId::IMPLEMENTS => "implements",
        KeywordId::OVERRIDE => "override",
        KeywordId::FINAL => "final",
        KeywordId::ABSTRACT => "abstract",
        KeywordId::PRIVATE => "private",
        KeywordId::PROTECTED => "protected",
        KeywordId::VIRTUAL => "virtual",
        KeywordId::NAMESPACE => "namespace",
        KeywordId::PACKAGE => "package",
        _ => "unknown",
    }
}

/// `KeywordId` for a canonical keyword name.
pub fn keyword_from_canonical(name: &str) -> Option<KeywordId> {
    let id = match name {
        "function" => KeywordId::FUNCTION,
        "let" => KeywordId::LET,
        "const" => KeywordId::CONST,
        "return" => KeywordId::RETURN,
        "if" => KeywordId::IF,
        "else" => KeywordId::ELSE,
        "while" => KeywordId::WHILE,
        "for" => KeywordId::FOR,
        "loop" => KeywordId::LOOP,
        "in" => KeywordId::IN,
        "match" => KeywordId::MATCH,
        "true" => KeywordId::TRUE,
        "false" => KeywordId::FALSE,
        "break" => KeywordId::BREAK,
        "continue" => KeywordId::CONTINUE,
        "struct" => KeywordId::STRUCT,
        "enum" => KeywordId::ENUM,
        "trait" => KeywordId::TRAIT,
        "impl" => KeywordId::IMPL,
        "use" => KeywordId::USE,
        "as" => KeywordId::AS,
        "pub" => KeywordId::PUB,
        "mod" => KeywordId::MOD,
        "extern" => KeywordId::EXTERN,
        "type" => KeywordId::TYPE,
        "self" => KeywordId::SELF_,
        "import" => KeywordId::IMPORT,
        "from" => KeywordId::FROM,
        "and" => KeywordId::AND,
        "or" => KeywordId::OR,
        "not" => KeywordId::NOT,
        "when" => KeywordId::WHEN,
        "some" => KeywordId::SOME,
        "none" => KeywordId::NONE,
        "ok" => KeywordId::OK,
        "err" => KeywordId::ERROR,
        "try" => KeywordId::TRY,
        "catch" => KeywordId::CATCH,
        "finally" => KeywordId::FINALLY,
        "throw" => KeywordId::THROW,
        "async" => KeywordId::ASYNC,
        "await" => KeywordId::AWAIT,
        "yield" => KeywordId::YIELD,
        "static" => KeywordId::STATIC,
        "mut" => KeywordId::MUT,
        "ref" => KeywordId::REF,
        "where" => KeywordId::WHERE,
        "class" => KeywordId::CLASS,
        "interface" => KeywordId::INTERFACE,
        "extends" => KeywordId::EXTENDS,
        "implements" => KeywordId::IMPLEMENTS,
        "override" => KeywordId::OVERRIDE,
        "final" => KeywordId::FINAL,
        "abstract" => KeywordId::ABSTRACT,
        "private" => KeywordId::PRIVATE,
        "protected" => KeywordId::PROTECTED,
        "virtual" => KeywordId::VIRTUAL,
        "namespace" => KeywordId::NAMESPACE,
        "package" => KeywordId::PACKAGE,
        _ => return None,
    };
    Some(id)
}

/// Canonical type name for a `CanonicalType`.
pub fn type_to_canonical(ct: CanonicalType) -> &'static str {
    match ct {
        CanonicalType::Unit => "unit",
        CanonicalType::Bool => "bool",
        CanonicalType::Int8 => "int8",
        CanonicalType::Int16 => "int16",
        CanonicalType::Int32 => "int32",
        CanonicalType::Int64 => "int64",
        CanonicalType::Int128 => "int128",
        CanonicalType::UInt8 => "uint8",
        CanonicalType::UInt16 => "uint16",
        CanonicalType::UInt32 => "uint32",
        CanonicalType::UInt64 => "uint64",
        CanonicalType::UInt128 => "uint128",
        CanonicalType::Float16 => "float16",
        CanonicalType::Float32 => "float32",
        CanonicalType::Float64 => "float64",
        CanonicalType::Float128 => "float128",
        CanonicalType::Char => "char",
        CanonicalType::String => "string",
        CanonicalType::Bytes => "bytes",
        CanonicalType::Self_ => "self",
    }
}

/// `CanonicalType` for a canonical (or common alias) type name.
pub fn type_from_canonical(name: &str) -> Option<CanonicalType> {
    let ct = match name.to_ascii_lowercase().as_str() {
        "unit" | "void" | "()" => CanonicalType::Unit,
        "bool" | "boolean" => CanonicalType::Bool,
        "int" | "int64" | "i64" => CanonicalType::Int64,
        "int8" | "i8" => CanonicalType::Int8,
        "int16" | "i16" => CanonicalType::Int16,
        "int32" | "i32" => CanonicalType::Int32,
        "int128" => CanonicalType::Int128,
        "uint" | "uint64" | "u64" => CanonicalType::UInt64,
        "uint8" | "u8" => CanonicalType::UInt8,
        "uint16" | "u16" => CanonicalType::UInt16,
        "uint32" | "u32" => CanonicalType::UInt32,
        "uint128" => CanonicalType::UInt128,
        "float" | "float64" | "f64" | "double" => CanonicalType::Float64,
        "float16" | "f16" => CanonicalType::Float16,
        "float32" | "f32" | "single" => CanonicalType::Float32,
        "float128" => CanonicalType::Float128,
        "char" => CanonicalType::Char,
        "string" | "str" => CanonicalType::String,
        "bytes" => CanonicalType::Bytes,
        "self" => CanonicalType::Self_,
        _ => return None,
    };
    Some(ct)
}

/// Canonical builtin name for a `BuiltinId`.
pub fn builtin_to_canonical(b: BuiltinId) -> &'static str {
    match b {
        BuiltinId::Print => "print",
        BuiltinId::Println => "println",
        BuiltinId::Input => "input",
        BuiltinId::Len => "len",
        BuiltinId::Range => "range",
        BuiltinId::ToInt => "to_int",
        BuiltinId::ToFloat => "to_float",
        BuiltinId::ToString => "to_string",
        BuiltinId::ToBool => "to_bool",
        BuiltinId::Abs => "abs",
        BuiltinId::Min => "min",
        BuiltinId::Max => "max",
        BuiltinId::Sqrt => "sqrt",
        BuiltinId::Pow => "pow",
        BuiltinId::Append => "append",
        BuiltinId::Pop => "pop",
        BuiltinId::Contains => "contains",
        BuiltinId::Split => "split",
        BuiltinId::Join => "join",
        BuiltinId::Sort => "sort",
        BuiltinId::Reverse => "reverse",
        BuiltinId::Map => "map",
        BuiltinId::Filter => "filter",
        BuiltinId::Reduce => "reduce",
        BuiltinId::Upper => "upper",
        BuiltinId::Lower => "lower",
        BuiltinId::Trim => "trim",
        BuiltinId::Replace => "replace",
        BuiltinId::StartsWith => "starts_with",
        BuiltinId::EndsWith => "ends_with",
        BuiltinId::IndexOf => "index_of",
        BuiltinId::CharAt => "char_at",
        BuiltinId::Substring => "substring",
        BuiltinId::Repeat => "repeat",
        BuiltinId::Concat => "concat",
        BuiltinId::Mean => "mean",
        BuiltinId::RemoveAt => "remove_at",
        BuiltinId::Random => "random",
        BuiltinId::RandInt => "randint",
        BuiltinId::Floor => "floor",
        BuiltinId::Ceil => "ceil",
        BuiltinId::Round => "round",
        BuiltinId::Trunc => "trunc",
        BuiltinId::Exp => "exp",
        BuiltinId::Ln => "ln",
        BuiltinId::Log2 => "log2",
        BuiltinId::Log10 => "log10",
        BuiltinId::Sin => "sin",
        BuiltinId::Cos => "cos",
        BuiltinId::ReadFile => "read_file",
        BuiltinId::WriteFile => "write_file",
        BuiltinId::AppendFile => "append_file",
        BuiltinId::RemoveFile => "remove_file",
        BuiltinId::FileExists => "file_exists",
        BuiltinId::FileSize => "file_size",
        BuiltinId::ReadLines => "read_lines",
        BuiltinId::WriteLines => "write_lines",
        BuiltinId::CopyFile => "copy_file",
        BuiltinId::ListDir => "list_dir",
        BuiltinId::MakeDir => "make_dir",
        BuiltinId::RemoveDir => "remove_dir",
        BuiltinId::RenameFile => "rename_file",
        BuiltinId::CurrentDir => "current_dir",
        BuiltinId::PathJoin => "path_join",
        BuiltinId::BaseName => "base_name",
        BuiltinId::DirName => "dir_name",
        BuiltinId::IsLink => "is_link",
        BuiltinId::IsDir => "is_dir",
        BuiltinId::IsFile => "is_file",
    }
}

/// `BuiltinId` for a canonical builtin name.
pub fn builtin_from_canonical(name: &str) -> Option<BuiltinId> {
    let b = match name {
        "print" => BuiltinId::Print,
        "println" => BuiltinId::Println,
        "input" => BuiltinId::Input,
        "len" => BuiltinId::Len,
        "range" => BuiltinId::Range,
        "to_int" | "int" => BuiltinId::ToInt,
        "to_float" | "float" => BuiltinId::ToFloat,
        "to_string" | "str" => BuiltinId::ToString,
        "to_bool" | "bool" => BuiltinId::ToBool,
        "abs" => BuiltinId::Abs,
        "min" => BuiltinId::Min,
        "max" => BuiltinId::Max,
        "sqrt" => BuiltinId::Sqrt,
        "pow" => BuiltinId::Pow,
        "append" | "push" => BuiltinId::Append,
        "pop" => BuiltinId::Pop,
        "contains" => BuiltinId::Contains,
        "split" => BuiltinId::Split,
        "join" => BuiltinId::Join,
        "sort" => BuiltinId::Sort,
        "reverse" => BuiltinId::Reverse,
        "map" => BuiltinId::Map,
        "filter" => BuiltinId::Filter,
        "reduce" => BuiltinId::Reduce,
        "upper" => BuiltinId::Upper,
        "lower" => BuiltinId::Lower,
        "trim" => BuiltinId::Trim,
        "replace" => BuiltinId::Replace,
        "starts_with" => BuiltinId::StartsWith,
        "ends_with" => BuiltinId::EndsWith,
        "index_of" => BuiltinId::IndexOf,
        "char_at" => BuiltinId::CharAt,
        "substring" => BuiltinId::Substring,
        "repeat" => BuiltinId::Repeat,
        "concat" => BuiltinId::Concat,
        "mean" => BuiltinId::Mean,
        "remove_at" => BuiltinId::RemoveAt,
        "random" => BuiltinId::Random,
        "randint" => BuiltinId::RandInt,
        "floor" => BuiltinId::Floor,
        "ceil" => BuiltinId::Ceil,
        "round" => BuiltinId::Round,
        "trunc" => BuiltinId::Trunc,
        "exp" => BuiltinId::Exp,
        "ln" => BuiltinId::Ln,
        "log2" => BuiltinId::Log2,
        "log10" => BuiltinId::Log10,
        "sin" => BuiltinId::Sin,
        "cos" => BuiltinId::Cos,
        "read_file" => BuiltinId::ReadFile,
        "write_file" => BuiltinId::WriteFile,
        "append_file" => BuiltinId::AppendFile,
        "remove_file" => BuiltinId::RemoveFile,
        "file_exists" => BuiltinId::FileExists,
        "file_size" => BuiltinId::FileSize,
        "read_lines" => BuiltinId::ReadLines,
        "write_lines" => BuiltinId::WriteLines,
        "copy_file" => BuiltinId::CopyFile,
        "list_dir" => BuiltinId::ListDir,
        "make_dir" => BuiltinId::MakeDir,
        "remove_dir" => BuiltinId::RemoveDir,
        "rename_file" => BuiltinId::RenameFile,
        "current_dir" => BuiltinId::CurrentDir,
        "path_join" => BuiltinId::PathJoin,
        "base_name" => BuiltinId::BaseName,
        "dir_name" => BuiltinId::DirName,
        "is_link" => BuiltinId::IsLink,
        "is_dir" => BuiltinId::IsDir,
        "is_file" => BuiltinId::IsFile,
        _ => return None,
    };
    Some(b)
}

/// Canonical operator name for an `OperatorId`.
pub fn operator_to_canonical(op: OperatorId) -> &'static str {
    match op {
        OperatorId::ADD => "+",
        OperatorId::SUB => "-",
        OperatorId::MUL => "*",
        OperatorId::DIV => "/",
        OperatorId::REM => "%",
        OperatorId::BITAND => "&",
        OperatorId::BITOR => "|",
        OperatorId::BITXOR => "^",
        OperatorId::BITNOT => "~",
        OperatorId::SHL => "<<",
        OperatorId::SHR => ">>",
        OperatorId::EQ => "==",
        OperatorId::NE => "!=",
        OperatorId::LT => "<",
        OperatorId::GT => ">",
        OperatorId::LE => "<=",
        OperatorId::GE => ">=",
        OperatorId::LAND => "&&",
        OperatorId::LOR => "||",
        OperatorId::LNOT => "!",
        OperatorId::ASSIGN => "=",
        OperatorId::ADD_ASSIGN => "+=",
        OperatorId::SUB_ASSIGN => "-=",
        OperatorId::MUL_ASSIGN => "*=",
        OperatorId::DIV_ASSIGN => "/=",
        _ => "unknown",
    }
}

/// `OperatorId` for a canonical operator name.
pub fn operator_from_canonical(name: &str) -> Option<OperatorId> {
    let op = match name {
        "+" => OperatorId::ADD,
        "-" => OperatorId::SUB,
        "*" => OperatorId::MUL,
        "/" => OperatorId::DIV,
        "%" => OperatorId::REM,
        "&" => OperatorId::BITAND,
        "|" => OperatorId::BITOR,
        "^" => OperatorId::BITXOR,
        "~" => OperatorId::BITNOT,
        "<<" => OperatorId::SHL,
        ">>" => OperatorId::SHR,
        "==" => OperatorId::EQ,
        "!=" => OperatorId::NE,
        "<" => OperatorId::LT,
        ">" => OperatorId::GT,
        "<=" => OperatorId::LE,
        ">=" => OperatorId::GE,
        "&&" => OperatorId::LAND,
        "||" => OperatorId::LOR,
        "!" => OperatorId::LNOT,
        "=" => OperatorId::ASSIGN,
        "+=" => OperatorId::ADD_ASSIGN,
        "-=" => OperatorId::SUB_ASSIGN,
        "*=" => OperatorId::MUL_ASSIGN,
        "/=" => OperatorId::DIV_ASSIGN,
        _ => return None,
    };
    Some(op)
}

impl LanguageProfile {
    /// Parse a `.dokdoprofile` profile from TOML text.
    pub fn from_toml_str(s: &str) -> Result<Self, String> {
        let v: toml::Value = toml::from_str(s).map_err(|e| format!("invalid TOML: {e}"))?;

        let profile_v = v.get("profile").ok_or("missing [profile] section")?;
        let name = profile_v
            .get("name")
            .and_then(|x| x.as_str())
            .ok_or("[profile] requires a name string")?
            .to_string();
        let locale = profile_v
            .get("locale")
            .and_then(|x| x.as_str())
            .unwrap_or("en-US")
            .to_string();

        let empty = toml::Value::Table(Default::default());
        let syn = v.get("syntax").unwrap_or(&empty);
        let s_str = |key: &str| syn.get(key).and_then(|x| x.as_str()).map(|s| s.to_string());

        let block = match s_str("block").as_deref() {
            Some("indent") => BlockStyle::Indent,
            Some(other) if other.starts_with("end:") => {
                let parts: Vec<&str> = other.split(':').collect();
                BlockStyle::EndKeyword {
                    open: parts.get(1).unwrap_or(&"").to_string(),
                    close: parts
                        .get(2)
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| "end".to_string()),
                }
            }
            _ => BlockStyle::Brace,
        };
        let function = match s_str("function").as_deref() {
            Some("python") => FunctionStyle::Python,
            Some("kotlin") => FunctionStyle::Kotlin,
            Some("go") => FunctionStyle::Go,
            Some("javascript") => FunctionStyle::JavaScript,
            Some("php") => FunctionStyle::Php,
            Some(other) if other.starts_with("pascal:") => {
                let p: Vec<&str> = other.split(':').collect();
                FunctionStyle::Pascal {
                    procedure_kw: p.get(1).unwrap_or(&"procedure").to_string(),
                    function_kw: p.get(2).unwrap_or(&"function").to_string(),
                    begin_kw: p.get(3).unwrap_or(&"begin").to_string(),
                    end_kw: p.get(4).unwrap_or(&"end").to_string(),
                }
            }
            Some(other) if other.starts_with("custom:") => {
                FunctionStyle::Custom(other["custom:".len()..].to_string())
            }
            _ => FunctionStyle::Rust,
        };
        let variable = match s_str("variable").as_deref() {
            Some("var") => VariableStyle::Var,
            Some("val") => VariableStyle::Val,
            Some("walrus") => VariableStyle::Walrus,
            Some("plain") => VariableStyle::Plain,
            Some(other) if other.starts_with("custom:") => {
                VariableStyle::Custom(other["custom:".len()..].to_string())
            }
            _ => VariableStyle::Let,
        };
        let return_type = match s_str("return_type").as_deref() {
            Some("before") => ReturnTypePosition::Before,
            Some("as") => ReturnTypePosition::AsKeyword,
            _ => ReturnTypePosition::After,
        };
        let indent_based = syn
            .get("indent_based")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        let string_interpolation = syn
            .get("string_interpolation")
            .and_then(|x| x.as_bool())
            .unwrap_or(true);
        let statement_terminator = match s_str("terminator").as_deref() {
            Some("required") => TerminatorStyle::Required,
            Some("newline") => TerminatorStyle::Newline,
            _ => TerminatorStyle::Optional,
        };

        // .dokdoprofile 프로파일은 English Canonical Core 위에 합성된다(PRD §24) —
        // canonical 키워드를 파일이 선언하지 않으면 이전 구현은 테이블에서
        // 아예 빠져 파서가 정상 소스(`fn`)를 식별자로 렉싱했다. English
        // 기본 테이블을 시드하고 파일 항목으로 덮어쓴다(override 우선순위).
        let mut keywords = NaturalLanguageProfile::english().keywords;
        if let Some(t) = v.get("keywords").and_then(|x| x.as_table()) {
            for (text, canon) in t {
                let canon = canon
                    .as_str()
                    .ok_or_else(|| format!("[keywords] {text}: expected a string"))?;
                let id = keyword_from_canonical(canon).ok_or_else(|| {
                    format!("[keywords] {text}: unknown canonical keyword '{canon}'")
                })?;
                keywords.insert(text.clone(), id);
            }
        }

        let mut types = NaturalLanguageProfile::english().types;
        if let Some(t) = v.get("types").and_then(|x| x.as_table()) {
            for (text, canon) in t {
                let canon = canon
                    .as_str()
                    .ok_or_else(|| format!("[types] {text}: expected a string"))?;
                let ct = type_from_canonical(canon)
                    .ok_or_else(|| format!("[types] {text}: unknown canonical type '{canon}'"))?;
                types.insert(text.clone(), ct);
            }
        }

        let mut functions = NaturalLanguageProfile::english().functions;
        if let Some(t) = v.get("functions").and_then(|x| x.as_table()) {
            for (text, canon) in t {
                let canon = canon
                    .as_str()
                    .ok_or_else(|| format!("[functions] {text}: expected a string"))?;
                let b = builtin_from_canonical(canon)
                    .ok_or_else(|| format!("[functions] {text}: unknown builtin '{canon}'"))?;
                functions.insert(text.clone(), b);
            }
        }

        let mut operators = NaturalLanguageProfile::english().operators;
        if let Some(t) = v.get("operators").and_then(|x| x.as_table()) {
            for (text, canon) in t {
                let canon = canon
                    .as_str()
                    .ok_or_else(|| format!("[operators] {text}: expected a string"))?;
                let op = operator_from_canonical(canon)
                    .ok_or_else(|| format!("[operators] {text}: unknown operator '{canon}'"))?;
                operators.insert(text.clone(), op);
            }
        }

        Ok(Self {
            name,
            syntax: SyntaxProfile {
                block,
                function,
                variable,
                return_type,
                indent_based,
                statement_terminator,
                string_interpolation,
            },
            natural: NaturalLanguageProfile {
                locale,
                keywords,
                types,
                functions,
                operators,
            },
        })
    }

    /// Serialize this profile to the `.dokdoprofile` TOML format.
    pub fn to_toml_string(&self) -> String {
        let mut out = String::new();
        out.push_str("[profile]\n");
        out.push_str(&format!("name = {:?}\n", self.name));
        out.push_str(&format!("locale = {:?}\n", self.natural.locale));
        out.push_str("\n[syntax]\n");
        let block = match &self.syntax.block {
            BlockStyle::Brace => "brace".to_string(),
            BlockStyle::Indent => "indent".to_string(),
            BlockStyle::EndKeyword { open, close } => format!("end:{open}:{close}"),
        };
        out.push_str(&format!("block = {block:?}\n"));
        let function = match &self.syntax.function {
            FunctionStyle::Rust => "rust".to_string(),
            FunctionStyle::Python => "python".to_string(),
            FunctionStyle::Kotlin => "kotlin".to_string(),
            FunctionStyle::Go => "go".to_string(),
            FunctionStyle::JavaScript => "javascript".to_string(),
            FunctionStyle::Php => "php".to_string(),
            FunctionStyle::Custom(w) => format!("custom:{w}"),
            FunctionStyle::VisualBasic { .. } => "custom:function".to_string(),
            FunctionStyle::Pascal {
                procedure_kw,
                function_kw,
                begin_kw,
                end_kw,
            } => {
                format!("pascal:{procedure_kw}:{function_kw}:{begin_kw}:{end_kw}")
            }
        };
        out.push_str(&format!("function = {function:?}\n"));
        let variable = match &self.syntax.variable {
            VariableStyle::Let => "let".to_string(),
            VariableStyle::Var => "var".to_string(),
            VariableStyle::Val => "val".to_string(),
            VariableStyle::Walrus => "walrus".to_string(),
            VariableStyle::Plain => "plain".to_string(),
            VariableStyle::Custom(w) => format!("custom:{w}"),
        };
        out.push_str(&format!("variable = {variable:?}\n"));
        let ret = match self.syntax.return_type {
            ReturnTypePosition::After => "after",
            ReturnTypePosition::Before => "before",
            ReturnTypePosition::AsKeyword => "as",
        };
        out.push_str(&format!("return_type = {ret:?}\n"));
        out.push_str(&format!("indent_based = {}\n", self.syntax.indent_based));
        out.push_str(&format!(
            "string_interpolation = {}\n",
            self.syntax.string_interpolation
        ));
        let term = match self.syntax.statement_terminator {
            TerminatorStyle::Required => "required",
            TerminatorStyle::Optional => "optional",
            TerminatorStyle::Newline => "newline",
        };
        out.push_str(&format!("terminator = {term:?}\n"));

        if !self.natural.keywords.is_empty() {
            out.push_str("\n[keywords]\n");
            let mut entries: Vec<(&String, &KeywordId)> = self.natural.keywords.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            for (text, id) in entries {
                out.push_str(&format!(
                    "{} = {:?}\n",
                    escape_key(text),
                    keyword_to_canonical(*id)
                ));
            }
        }
        if !self.natural.types.is_empty() {
            out.push_str("\n[types]\n");
            let mut entries: Vec<(&String, &CanonicalType)> = self.natural.types.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            for (text, ct) in entries {
                out.push_str(&format!(
                    "{} = {:?}\n",
                    escape_key(text),
                    type_to_canonical(*ct)
                ));
            }
        }
        if !self.natural.functions.is_empty() {
            out.push_str("\n[functions]\n");
            let mut entries: Vec<(&String, &BuiltinId)> = self.natural.functions.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            for (text, b) in entries {
                out.push_str(&format!(
                    "{} = {:?}\n",
                    escape_key(text),
                    builtin_to_canonical(*b)
                ));
            }
        }
        if !self.natural.operators.is_empty() {
            out.push_str("\n[operators]\n");
            let mut entries: Vec<(&String, &OperatorId)> = self.natural.operators.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            for (text, op) in entries {
                out.push_str(&format!(
                    "{} = {:?}\n",
                    escape_key(text),
                    operator_to_canonical(*op)
                ));
            }
        }
        out
    }
}

/// Quote a TOML key if it contains characters outside bare-key syntax.
fn escape_key(text: &str) -> String {
    let bare = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if bare {
        text.to_string()
    } else {
        format!("{text:?}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlockStyle, LanguageProfile, NaturalLanguageProfile};

    const SPANISH_RUST_TOML: &str = r#"
[profile]
name = "SpanishRust"
locale = "es-ES"

[syntax]
block = "brace"
function = "custom:función"
variable = "let"
return_type = "after"
indent_based = false
terminator = "required"
string_interpolation = true

[keywords]
"función" = "function"
si = "if"
sino = "else"
verdadero = "true"

[types]
Entero = "int64"

[functions]
imprimir = "print"
"#;

    #[test]
    fn from_toml_str_basic_fields() {
        let p = LanguageProfile::from_toml_str(SPANISH_RUST_TOML).expect("parses");
        assert_eq!(p.name, "SpanishRust");
        assert_eq!(p.natural.locale, "es-ES");
        assert_eq!(
            p.syntax.function,
            FunctionStyle::Custom("función".to_string())
        );
        assert_eq!(p.syntax.block, BlockStyle::Brace);
        assert!(p.syntax.string_interpolation);
        // Keyword maps land in the natural profile.
        let if_id = keyword_from_canonical("if").unwrap();
        assert_eq!(p.natural.keywords.get("si"), Some(&if_id));
    }

    #[test]
    fn from_toml_str_pascal_function_style() {
        let toml = r#"
[profile]
name = "DelphiLike"

[syntax]
function = "pascal:procedure:function:begin:end"
"#;
        let p = LanguageProfile::from_toml_str(toml).expect("parses");
        assert_eq!(
            p.syntax.function,
            FunctionStyle::Pascal {
                procedure_kw: "procedure".to_string(),
                function_kw: "function".to_string(),
                begin_kw: "begin".to_string(),
                end_kw: "end".to_string(),
            }
        );
    }

    #[test]
    fn pascal_function_style_round_trip() {
        let toml = r#"
[profile]
name = "DelphiLike"

[syntax]
function = "pascal:procedure:function:begin:end"
variable = "var"
terminator = "required"
"#;
        let p1 = LanguageProfile::from_toml_str(toml).expect("parses");
        let serialized = p1.to_toml_string();
        let p2 = LanguageProfile::from_toml_str(&serialized).expect("re-parses");
        assert_eq!(p1.syntax, p2.syntax);
        assert_eq!(p1.name, p2.name);
        // The serialized form carries the pascal tuple verbatim.
        assert!(serialized.contains("pascal:procedure:function:begin:end"));
    }

    #[test]
    fn string_interpolation_flag_round_trip() {
        let mut off = LanguageProfile::from_toml_str(SPANISH_RUST_TOML).unwrap();
        off.syntax.string_interpolation = false;
        let re = LanguageProfile::from_toml_str(&off.to_toml_string()).unwrap();
        assert!(!re.syntax.string_interpolation);
        assert_eq!(off.syntax, re.syntax);
        // Absent flag defaults to true.
        let minimal = "[profile]\nname = \"X\"\n";
        let p = LanguageProfile::from_toml_str(minimal).unwrap();
        assert!(p.syntax.string_interpolation);
    }

    #[test]
    fn compose_merges_natural_maps_and_syntax() {
        // Base: Spanish Rust-style profile. Override: user-level .dokdoprofile that
        // renames `si` (if) and switches to a Python-ish layout.
        let base = LanguageProfile::from_toml_str(SPANISH_RUST_TOML).unwrap();
        let override_toml = r#"
[profile]
name = "MySpanishPython"
locale = "es-ES"

[syntax]
block = "indent"
function = "python"
indent_based = true
terminator = "newline"

[keywords]
si = "match"
"además" = "loop"

[functions]
mostrar = "print"
"#;
        let over = LanguageProfile::from_toml_str(override_toml).unwrap();
        let composed = LanguageProfile::compose(&base, &over);

        // Syntax: override wins field-wise.
        assert_eq!(composed.syntax, over.syntax);
        assert_eq!(composed.syntax.block, BlockStyle::Indent);
        assert!(composed.syntax.indent_based);

        // Name: override's name wins.
        assert_eq!(composed.name, "MySpanishPython");

        // Natural maps: override entries win, base entries are preserved.
        let match_id = keyword_from_canonical("match").unwrap();
        let else_id = keyword_from_canonical("else").unwrap();
        assert_eq!(composed.natural.keywords.get("si"), Some(&match_id));
        assert_eq!(composed.natural.keywords.get("sino"), Some(&else_id));
        let loop_id = keyword_from_canonical("loop").unwrap();
        assert_eq!(composed.natural.keywords.get("además"), Some(&loop_id));

        // Base type/function entries survive; override function entries win.
        let int64 = type_from_canonical("int64").unwrap();
        assert_eq!(composed.natural.types.get("Entero"), Some(&int64));
        assert_eq!(
            composed.natural.functions.get("imprimir"),
            Some(&BuiltinId::Print)
        );
        assert_eq!(
            composed.natural.functions.get("mostrar"),
            Some(&BuiltinId::Print)
        );
    }

    #[test]
    fn compose_built_in_profiles_round_trips() {
        let base = LanguageProfile::english_rust();
        let mut over = LanguageProfile::korean_rust();
        over.syntax.block = BlockStyle::EndKeyword {
            open: "시작".to_string(),
            close: "끝".to_string(),
        };
        let composed = LanguageProfile::compose(&base, &over);

        // Composed profile serializes and re-parses losslessly for syntax.
        let re = LanguageProfile::from_toml_str(&composed.to_toml_string()).expect("re-parses");
        assert_eq!(re.syntax, composed.syntax);
        assert_eq!(re.syntax.function, over.syntax.function);
        assert_eq!(
            re.syntax.block,
            BlockStyle::EndKeyword {
                open: "시작".to_string(),
                close: "끝".to_string()
            }
        );
        // Merged keyword map kept the base English entries.
        assert!(composed.natural.keywords.contains_key("fn"));
        assert!(composed.natural.keywords.contains_key("함수"));
    }

    #[test]
    fn all_natural_profiles_have_required_entries() {
        // Step 1.6: every built-in natural profile must cover the core
        // keyword/builtin/type set.
        let profiles = [
            ("en", NaturalLanguageProfile::english()),
            ("co", NaturalLanguageProfile::korean()),
            ("es", NaturalLanguageProfile::spanish()),
            ("fr", NaturalLanguageProfile::french()),
            ("de", NaturalLanguageProfile::german()),
            ("it", NaturalLanguageProfile::italian()),
            ("pt", NaturalLanguageProfile::portuguese()),
            ("ru", NaturalLanguageProfile::russian()),
            ("ar", NaturalLanguageProfile::arabic()),
        ];
        for (tag, p) in profiles {
            let req_kw = [
                "function", "let", "if", "else", "while", "for", "return", "true", "false",
            ];
            for canon in req_kw {
                let id = keyword_from_canonical(canon).expect(canon);
                assert!(
                    p.keywords.values().any(|&k| k == id),
                    "{tag}: missing keyword '{canon}'"
                );
            }
            {
                let canon = "print";
                let b = builtin_from_canonical(canon).unwrap();
                assert!(
                    p.functions.values().any(|&f| f == b),
                    "{tag}: missing '{canon}'"
                );
            }
            for canon in ["int", "float", "string", "bool"] {
                let ct = type_from_canonical(canon).unwrap();
                assert!(
                    p.types.values().any(|&t| t == ct),
                    "{tag}: missing type '{canon}'"
                );
            }
        }
    }

    #[test]
    fn profile_priority_ordering() {
        use crate::ProfilePriority;
        assert!(ProfilePriority::ProjectOverride > ProfilePriority::UserProfile);
        assert!(ProfilePriority::UserProfile > ProfilePriority::Custom);
        assert!(ProfilePriority::Custom > ProfilePriority::Language);
        assert!(ProfilePriority::Language > ProfilePriority::Core);
        assert!(!ProfilePriority::Core.description().is_empty());
    }
}
