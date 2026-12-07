//! `co ast` — AST 덤프 명령 (lib.rs에서 분리).

use crate::*;

pub fn ast_file(path: &Path, profile_name: Option<&str>, normalize: bool) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name)?;
    let (program, symbols) = load_program(path, &profile)?;

    // --normalize: 사용자 식별자를 첫 등장 순서대로 u1, u2, ...로 치환해
    // 다른 UDL로 쓴 동일 알고리즘의 AST 덤프가 일치하도록 한다(Phase 3).
    let mut renamer = IdentRenamer {
        map: std::collections::HashMap::new(),
        next: 0,
        profile: &profile,
    };
    for item in &program.items {
        dump_item(item, &symbols, normalize, &mut renamer, 0);
    }
    Ok(())
}

/// 사용자 식별자를 첫 등장 순서대로 u1, u2, ...로 치환하는 정규화 맵.
struct IdentRenamer<'a> {
    map: std::collections::HashMap<co_symbol::SymbolId, String>,
    next: u32,
    profile: &'a LanguageProfile,
}

impl<'a> IdentRenamer<'a> {
    fn rename(&mut self, id: co_symbol::SymbolId, symbols: &SymbolTable) -> String {
        if id == co_symbol::SymbolId::INVALID {
            return "_".to_string();
        }
        if let Some(n) = self.map.get(&id) {
            return n.clone();
        }
        let raw = symbols.resolve(id).to_string();
        // 현지화 빌트인(출력→print, 表示→println 등)은 normalize 시
        // canonical 영어 이름으로 치환한다 — 다른 UDL로 쓴 동일 알고리즘의
        // 덤프가 일치해야 하기 때문(Phase 3 동형성 기준).
        let canonical = self.canonical_builtin_name(&raw);
        if let Some(c) = canonical {
            self.map.insert(id, c.clone());
            return c;
        }
        self.next += 1;
        let name = format!("u{}", self.next);
        self.map.insert(id, name.clone());
        name
    }

    /// 현지화 이름을 canonical 영어 빌트인 이름으로 변환한다.
    /// 이미 canonical이면 그대로 반환, 빌트인이 아니면 None.
    fn canonical_builtin_name(&self, raw: &str) -> Option<String> {
        // 빌트인 함수: profile.natural.functions는 현지화이름→BuiltinId.
        if let Some(bid) = self.profile.natural.functions.get(raw) {
            return Some(
                match bid {
                    co_udl::BuiltinId::Print => "print",
                    co_udl::BuiltinId::Println => "println",
                    co_udl::BuiltinId::Input => "input",
                    co_udl::BuiltinId::Len => "len",
                    co_udl::BuiltinId::Range => "range",
                    co_udl::BuiltinId::ToInt => "int",
                    co_udl::BuiltinId::ToFloat => "float",
                    co_udl::BuiltinId::ToString => "str",
                    co_udl::BuiltinId::ToBool => "bool",
                    co_udl::BuiltinId::Abs => "abs",
                    co_udl::BuiltinId::Min => "min",
                    co_udl::BuiltinId::Max => "max",
                    co_udl::BuiltinId::Sqrt => "sqrt",
                    co_udl::BuiltinId::Pow => "pow",
                    co_udl::BuiltinId::Append => "append",
                    co_udl::BuiltinId::Pop => "pop",
                    co_udl::BuiltinId::Contains => "contains",
                    co_udl::BuiltinId::Split => "split",
                    co_udl::BuiltinId::Join => "join",
                    co_udl::BuiltinId::Sort => "sort",
                    co_udl::BuiltinId::Reverse => "reverse",
                    co_udl::BuiltinId::Map => "map",
                    co_udl::BuiltinId::Filter => "filter",
                    co_udl::BuiltinId::Reduce => "reduce",
                    co_udl::BuiltinId::Upper => "upper",
                    co_udl::BuiltinId::Lower => "lower",
                    co_udl::BuiltinId::Trim => "trim",
                    co_udl::BuiltinId::Replace => "replace",
                    co_udl::BuiltinId::StartsWith => "starts_with",
                    co_udl::BuiltinId::EndsWith => "ends_with",
                    co_udl::BuiltinId::IndexOf => "index_of",
                    co_udl::BuiltinId::CharAt => "char_at",
                    co_udl::BuiltinId::Substring => "substring",
                    co_udl::BuiltinId::Repeat => "repeat",
                    co_udl::BuiltinId::Concat => "concat",
                    co_udl::BuiltinId::Mean => "mean",
                    co_udl::BuiltinId::RemoveAt => "remove_at",
                    co_udl::BuiltinId::Random => "random",
                    co_udl::BuiltinId::RandInt => "randint",
                    co_udl::BuiltinId::Floor => "floor",
                    co_udl::BuiltinId::Ceil => "ceil",
                    co_udl::BuiltinId::Round => "round",
                    co_udl::BuiltinId::Trunc => "trunc",
                    co_udl::BuiltinId::Exp => "exp",
                    co_udl::BuiltinId::Ln => "ln",
                    co_udl::BuiltinId::Log2 => "log2",
                    co_udl::BuiltinId::Log10 => "log10",
                    co_udl::BuiltinId::Sin => "sin",
                    co_udl::BuiltinId::Cos => "cos",
                    co_udl::BuiltinId::ReadFile => "read_file",
                    co_udl::BuiltinId::WriteFile => "write_file",
                    co_udl::BuiltinId::AppendFile => "append_file",
                    co_udl::BuiltinId::RemoveFile => "remove_file",
                    co_udl::BuiltinId::FileExists => "file_exists",
                    co_udl::BuiltinId::FileSize => "file_size",
                    co_udl::BuiltinId::ReadLines => "read_lines",
                    co_udl::BuiltinId::WriteLines => "write_lines",
                    co_udl::BuiltinId::CopyFile => "copy_file",
                    co_udl::BuiltinId::ListDir => "list_dir",
                    co_udl::BuiltinId::MakeDir => "make_dir",
                    co_udl::BuiltinId::RemoveDir => "remove_dir",
                    co_udl::BuiltinId::RenameFile => "rename_file",
                    co_udl::BuiltinId::CurrentDir => "current_dir",
                    co_udl::BuiltinId::PathJoin => "path_join",
                    co_udl::BuiltinId::BaseName => "base_name",
                    co_udl::BuiltinId::DirName => "dir_name",
                    co_udl::BuiltinId::IsLink => "is_link",
                    co_udl::BuiltinId::IsDir => "is_dir",
                    co_udl::BuiltinId::IsFile => "is_file",
                }
                .to_string(),
            );
        }
        // 영어 canonical 이름 그대로인 경우도 처리.
        let is_canonical = matches!(
            raw,
            "print"
                | "println"
                | "input"
                | "len"
                | "range"
                | "int"
                | "float"
                | "str"
                | "bool"
                | "abs"
                | "min"
                | "max"
                | "sqrt"
                | "pow"
                | "floor"
                | "ceil"
                | "round"
                | "trunc"
                | "exp"
                | "ln"
                | "log2"
                | "log10"
                | "sin"
                | "cos"
                | "tan"
                | "asin"
                | "acos"
                | "atan"
                | "sinh"
                | "cosh"
                | "tanh"
                | "asinh"
                | "acosh"
                | "atanh"
                | "atan2"
                | "hypot"
                | "gcd"
                | "lcm"
                | "clamp"
                | "sign"
                | "radians"
                | "degrees"
                | "upper"
                | "lower"
                | "trim"
                | "replace"
                | "find"
                | "index_of"
                | "starts_with"
                | "ends_with"
                | "sub"
                | "slice"
                | "chars"
                | "repeat"
                | "to_int"
                | "sum"
                | "product"
                | "flatten"
                | "enumerate"
                | "unique"
                | "any"
                | "all"
                | "read_file"
                | "write_file"
                | "file_exists"
                | "append_file"
                | "remove_file"
                | "file_size"
                | "zip"
                | "take"
                | "drop"
                | "chunk"
                | "lines"
                | "words"
                | "pad"
                | "center"
                | "capitalize"
                | "items"
                | "get_or"
                | "merge"
                | "is_prime"
                | "next_prime"
                | "digits"
                | "count"
                | "pad_start"
                | "title"
                | "is_nan"
                | "is_inf"
                | "round_to"
                | "cbrt"
                | "partition"
                | "rpartition"
                | "fmod"
                | "copysign"
                | "exp2"
                | "expm1"
                | "log1p"
                | "strip_prefix"
                | "strip_suffix"
                | "is_alpha"
                | "is_digit"
                | "is_alnum"
                | "is_space"
                | "popcount"
                | "clz"
                | "ctz"
                | "fma"
                | "trim_start"
                | "trim_end"
                | "chomp"
                | "swapcase"
                | "fract"
                | "recip"
                | "log"
                | "div_euclid"
                | "rem_euclid"
                | "is_upper"
                | "is_lower"
                | "is_ascii"
                | "expandtabs"
                | "snake_case"
                | "camel_case"
                | "pascal_case"
                | "kebab_case"
                | "common_prefix"
                | "common_suffix"
                | "round_ties_even"
                | "is_finite"
                | "signbit"
                | "next_up"
                | "next_down"
                | "current_dir"
                | "path_join"
                | "base_name"
                | "dir_name"
                | "is_link"
                | "flat_map"
                | "take_while"
                | "drop_while"
                | "intersect"
                | "union"
                | "difference"
                | "intersperse"
                | "find_index"
                | "count_if"
                | "min_by"
                | "max_by"
                | "sort_by"
                | "list_dir"
                | "make_dir"
                | "remove_dir"
                | "rename_file"
                | "scan"
                | "detect"
                | "windows"
                | "rotate"
                | "minimum"
                | "maximum"
                | "group_by"
                | "partition_if"
                | "chunks_exact"
                | "read_lines"
                | "write_lines"
                | "copy_file"
                | "is_dir"
                | "is_file"
                | "push"
                | "pop"
                | "get"
                | "contains"
                | "assert"
                | "split"
                | "join"
                | "sort"
                | "reverse"
                | "append"
                | "map"
                | "filter"
                | "reduce"
        );
        if is_canonical {
            return Some(raw.to_string());
        }
        None
    }
}

fn dump_item(
    item: &co_ast::Item,
    symbols: &SymbolTable,
    normalize: bool,
    renamer: &mut IdentRenamer,
    depth: usize,
) {
    let pad = "  ".repeat(depth);
    let name_of = |id: co_symbol::SymbolId, renamer: &mut IdentRenamer| -> String {
        if normalize {
            renamer.rename(id, symbols)
        } else {
            symbols.resolve(id).to_string()
        }
    };
    match item {
        co_ast::Item::Function(f) => {
            let name = name_of(f.name, renamer);
            println!("{}fn {}", pad, name);
            for p in &f.params {
                let pname = name_of(p.name, renamer);
                println!("{}  param: {}", pad, pname);
            }
            dump_block(&f.body, symbols, normalize, renamer, depth + 1);
        }
        co_ast::Item::Struct(s) => {
            let name = name_of(s.name, renamer);
            println!("{}struct {}", pad, name);
        }
        co_ast::Item::Enum(e) => {
            let name = name_of(e.name, renamer);
            println!("{}enum {}", pad, name);
        }
        co_ast::Item::Use(u) => {
            let path: Vec<String> = u
                .path
                .segments
                .iter()
                .map(|s| symbols.resolve(s.name).to_string())
                .collect();
            println!("{}use {}", pad, path.join("::"));
        }
        other => println!("{}{:?}", pad, std::mem::discriminant(other)),
    }
}

fn dump_block(
    block: &Block,
    symbols: &SymbolTable,
    normalize: bool,
    renamer: &mut IdentRenamer,
    depth: usize,
) {
    let pad = "  ".repeat(depth);
    for stmt in &block.stmts {
        match stmt {
            co_ast::Stmt::Let(ls) => {
                let name = if normalize {
                    renamer.rename(ls.name, symbols)
                } else {
                    symbols.resolve(ls.name).to_string()
                };
                println!("{}let {}", pad, name);
                dump_expr(&ls.value, symbols, normalize, renamer, depth);
            }
            co_ast::Stmt::Expr(e) => dump_expr(e, symbols, normalize, renamer, depth),
            co_ast::Stmt::Return(Some(e)) => {
                println!("{}return", pad);
                dump_expr(e, symbols, normalize, renamer, depth);
            }
            co_ast::Stmt::Return(None) => println!("{}return", pad),
            co_ast::Stmt::Break => println!("{}break", pad),
            co_ast::Stmt::Continue => println!("{}continue", pad),
            co_ast::Stmt::If(s) => {
                println!("{}if", pad);
                dump_expr(&s.condition, symbols, normalize, renamer, depth);
                dump_block(&s.then_branch, symbols, normalize, renamer, depth + 1);
            }
            co_ast::Stmt::While(s) => {
                println!("{}while", pad);
                dump_expr(&s.condition, symbols, normalize, renamer, depth);
                dump_block(&s.body, symbols, normalize, renamer, depth + 1);
            }
            co_ast::Stmt::For(s) => {
                let name = if normalize {
                    renamer.rename(s.variable, symbols)
                } else {
                    symbols.resolve(s.variable).to_string()
                };
                println!("{}for {}", pad, name);
                dump_expr(&s.iterable, symbols, normalize, renamer, depth);
                dump_block(&s.body, symbols, normalize, renamer, depth + 1);
            }
            _ => {}
        }
    }
}

fn dump_expr(
    expr: &Expr,
    symbols: &SymbolTable,
    normalize: bool,
    renamer: &mut IdentRenamer,
    depth: usize,
) {
    let pad = "  ".repeat(depth + 1);
    match expr {
        Expr::Literal(l) => match &l.value {
            LitKind::Int(i) => println!("{}int {}", pad, i),
            LitKind::Float(f) => println!("{}float {}", pad, f),
            LitKind::Str(s) => println!("{}str \"{}\"", pad, s),
            LitKind::Char(c) => println!("{}char '{}'", pad, c),
            LitKind::Bool(b) => println!("{}bool {}", pad, b),
            LitKind::Unit => println!("{}unit", pad),
        },
        Expr::Path(p) => {
            for seg in &p.segments {
                let name = if normalize {
                    renamer.rename(seg.name, symbols)
                } else {
                    symbols.resolve(seg.name).to_string()
                };
                println!("{}var {}", pad, name);
            }
        }
        Expr::Binary { left, op, right } => {
            println!("{}binop {:?}", pad, op);
            dump_expr(left, symbols, normalize, renamer, depth + 1);
            dump_expr(right, symbols, normalize, renamer, depth + 1);
        }
        Expr::Unary { op, operand } => {
            println!("{}unop {:?}", pad, op);
            dump_expr(operand, symbols, normalize, renamer, depth + 1);
        }
        Expr::Call { func, args } => {
            println!("{}call", pad);
            dump_expr(func, symbols, normalize, renamer, depth + 1);
            for a in args {
                dump_expr(a, symbols, normalize, renamer, depth + 1);
            }
        }
        Expr::If(i) => {
            println!("{}if", pad);
            dump_expr(&i.condition, symbols, normalize, renamer, depth + 1);
            dump_block(&i.then_branch, symbols, normalize, renamer, depth + 1);
        }
        Expr::While(w) => {
            println!("{}while", pad);
            dump_expr(&w.condition, symbols, normalize, renamer, depth + 1);
            dump_block(&w.body, symbols, normalize, renamer, depth + 1);
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// fmt / lint
// ---------------------------------------------------------------------------
