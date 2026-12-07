//! 정적 검증: 람다 본문 안에서 참조되는 변수는 람다 표현식보다 먼저
//! 렉시컬로 바인딩되어야 한다.
//!
//! 세 백엔드의 캡처 의미론을 하나로 모으기 위한 검사다. LLVM은 컴파일
//! 시점에 "cannot capture unknown variable"로 거부하고, 인터프리터는
//! 환경 스냅샷이 `Rc` 공유라 호출 시점에야 `undefined variable`이
//! 나며, VM은 캡처 시점에 바인딩된 이름만 보이지만 미호출 람다는
//! 그냥 지나간다. 이 검사를 `load_program`에 두면 세 백엔드 모두
//! 동일한 정적 오류로 수렴한다.
//!
//! 규칙:
//! - 람다 본문(중첩 람다 포함) 안의 단일 세그먼트 `Path` 변수 참조는
//!   그 지점까지 바인딩된 이름(params/let/for/패턴/catch)이거나
//!   전역(item/builtin/prelude variant)이어야 한다.
//! - `let`의 자기 이름은 RHS 스캔 전에 bound에 올린다 — `let f = |n| ...
//!   f(n-1)` 자기 재귀 람다는 세 백엔드 모두 지원하는 기능이다.
//! - 다중 세그먼트 path(`Color::Red` 등)와 타입/메서드명은 변수
//!   참조가 아니므로 검사하지 않는다.
//! - 람다 "밖"의 경로는 검사하지 않는다 — `if false { y }`처럼
//!   실행되지 않는 분기의 미정의 이름은 기존처럼 런타임 의미론에
//!   맡긴다(람다 내부는 LLVM 캡처 분석이 이미 정적 스캔하므로 동일
//!   규칙을 적용한다).

use std::collections::HashSet;

use co_symbol::SymbolTable;

use crate::{Block, Expr, Item, Pat, Program, Stmt, StmtOrBlock, TraitItem};

/// 빌트인 함수형 이름 + 프렐류드 variant — 프로그램 item으로 선언되지
/// 않지만 표현식에서 변수처럼 참조될 수 있는 이름들.
const BUILTIN_VALUE_NAMES: &[&str] = &[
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
    "char",
    "push",
    "pop",
    "get",
    "contains",
    "assert",
    "split",
    "join",
    "sort",
    "reverse",
    "append",
    "map",
    "filter",
    "reduce",
    "spawn",
    "cancel",
    "is_done",
    "select",
    "channel",
    "send",
    "recv",
    "try_recv",
    "close",
    "is_closed",
    "stream",
    "Some",
    "None",
    "Ok",
    "Err",
];

/// `program` 전체를 검사한다. `extra_globals`는 UDL 프로파일의 현지화
/// 빌트인 별칭(출력/表示 등)처럼 백엔드마다 등록되는 추가 전역 이름.
pub fn validate_lambda_captures(
    program: &Program,
    symbols: &SymbolTable,
    extra_globals: &HashSet<String>,
) -> Result<(), String> {
    let mut globals: HashSet<String> = BUILTIN_VALUE_NAMES
        .iter()
        .map(|s| s.to_string())
        .chain(co_gui::builtin_names().map(str::to_string))
        .chain(extra_globals.iter().cloned())
        .collect();
    for item in &program.items {
        collect_item_names(item, symbols, &mut globals);
    }
    let checker = Checker {
        symbols,
        globals: &globals,
    };
    for item in &program.items {
        checker.check_item(item)?;
    }
    Ok(())
}

struct Checker<'a> {
    symbols: &'a SymbolTable,
    globals: &'a HashSet<String>,
}

impl<'a> Checker<'a> {
    fn name(&self, id: co_symbol::SymbolId) -> &str {
        self.symbols.resolve(id)
    }

    fn check_item(&self, item: &Item) -> Result<(), String> {
        match item {
            Item::Function(f) => {
                let mut bound: Vec<co_symbol::SymbolId> = f.params.iter().map(|p| p.name).collect();
                self.check_block(&f.body, &mut bound, false)
            }
            Item::Struct(s) => {
                // 필드 타입 어노테이션 안의 표현식은 없다 — 구조체는
                // 이름만 전역으로 등록한다(collect_item_names에서 처리).
                let _ = s;
                Ok(())
            }
            Item::Enum(_) | Item::TypeAlias(_) | Item::Use(_) => Ok(()),
            Item::Trait(t) => {
                for ti in &t.items {
                    match ti {
                        TraitItem::Function { sig, .. } => {
                            let mut bound: Vec<co_symbol::SymbolId> =
                                sig.params.iter().map(|p| p.name).collect();
                            self.check_block(&sig.body, &mut bound, false)?;
                        }
                        TraitItem::Constant { value, .. } => {
                            let mut bound = Vec::new();
                            self.check_expr(value, &mut bound, false)?;
                        }
                    }
                }
                Ok(())
            }
            Item::Impl(im) => {
                for inner in &im.items {
                    self.check_item(inner)?;
                }
                Ok(())
            }
            Item::Const(c) => {
                let mut bound = Vec::new();
                self.check_expr(&c.value, &mut bound, false)
            }
            Item::Static(s) => {
                let mut bound = Vec::new();
                if let Some(v) = &s.value {
                    self.check_expr(v, &mut bound, false)?;
                }
                Ok(())
            }
        }
    }

    /// Block은 런타임 스코프 경계다 — 진입 길이를 기억하고 종료 시
    /// truncate해 내부 let이 바깥 bound로 새지 않게 한다.
    fn check_block(
        &self,
        block: &Block,
        bound: &mut Vec<co_symbol::SymbolId>,
        in_lambda: bool,
    ) -> Result<(), String> {
        let base = bound.len();
        for stmt in &block.stmts {
            self.check_stmt(stmt, bound, in_lambda)?;
        }
        bound.truncate(base);
        Ok(())
    }

    fn check_stmt(
        &self,
        stmt: &Stmt,
        bound: &mut Vec<co_symbol::SymbolId>,
        in_lambda: bool,
    ) -> Result<(), String> {
        match stmt {
            Stmt::Let(ls) => {
                // 자기 이름의 사전 바인딩은 RHS가 람다 headed일 때만 —
                // `let fact = |n| ... fact(n-1)` 자기 재귀 람다는 세
                // 백엔드 공통 지원 기능이다. 반면 `let x = [|y| x]`·
                // `let g = if c { |x| g } else { .. }`처럼 람다가 컬렉션/
                // if/튜플 등에 감싸인 자기 캡처는 LLVM이 타입을 확정하지
                // 못해 "cannot capture unknown variable"로 거부하고
                // interp/VM만 동작하던 발산 — 동일 규칙으로 수렴시킨다.
                if expr_is_lambda_headed(&ls.value) {
                    bound.push(ls.name);
                    self.check_expr(&ls.value, bound, in_lambda)?;
                } else {
                    self.check_expr(&ls.value, bound, in_lambda)?;
                    bound.push(ls.name);
                }
                Ok(())
            }
            Stmt::Expr(e) => self.check_expr(e, bound, in_lambda),
            Stmt::Return(e) => {
                if let Some(e) = e {
                    self.check_expr(e, bound, in_lambda)?;
                }
                Ok(())
            }
            Stmt::Break | Stmt::Continue => Ok(()),
            Stmt::While(w) => {
                self.check_expr(&w.condition, bound, in_lambda)?;
                self.check_block(&w.body, bound, in_lambda)
            }
            Stmt::For(f) => {
                self.check_expr(&f.iterable, bound, in_lambda)?;
                bound.push(f.variable);
                let r = self.check_block(&f.body, bound, in_lambda);
                bound.pop();
                r
            }
            Stmt::Loop(l) => self.check_block(&l.body, bound, in_lambda),
            Stmt::If(i) => {
                self.check_expr(&i.condition, bound, in_lambda)?;
                self.check_block(&i.then_branch, bound, in_lambda)?;
                if let Some(els) = &i.else_branch {
                    self.check_stmt_or_block(els, bound, in_lambda)?;
                }
                Ok(())
            }
            Stmt::Match(m) => {
                self.check_expr(&m.expr, bound, in_lambda)?;
                for arm in &m.arms {
                    self.check_arm(arm, bound, in_lambda)?;
                }
                Ok(())
            }
        }
    }

    fn check_stmt_or_block(
        &self,
        sob: &StmtOrBlock,
        bound: &mut Vec<co_symbol::SymbolId>,
        in_lambda: bool,
    ) -> Result<(), String> {
        match sob {
            StmtOrBlock::Stmt(s) => {
                let base = bound.len();
                let r = self.check_stmt(s, bound, in_lambda);
                bound.truncate(base);
                r
            }
            StmtOrBlock::Block(b) => self.check_block(b, bound, in_lambda),
        }
    }

    fn check_arm(
        &self,
        arm: &crate::MatchArm,
        bound: &mut Vec<co_symbol::SymbolId>,
        in_lambda: bool,
    ) -> Result<(), String> {
        let base = bound.len();
        // Range/Lit 패턴 안의 표현식은 바인딩 "전" 스코프에서 평가된다.
        self.check_pat_exprs(&arm.pattern, bound, in_lambda)?;
        // 패턴 바인딩은 arm body/guard 스코프에만 유효하다.
        collect_pat_bindings(&arm.pattern, bound);
        if let Some(g) = &arm.guard {
            self.check_expr(g, bound, in_lambda)?;
        }
        let r = self.check_expr(&arm.body, bound, in_lambda);
        bound.truncate(base);
        r
    }

    /// 패턴 안의 자유 표현식(Lit/Range lo·hi)을 검사한다 — 바인딩 수집과
    /// 분리해 패턴 바인딩이 자신의 bound 식에 새지 않게 한다.
    fn check_pat_exprs(
        &self,
        pat: &Pat,
        bound: &mut Vec<co_symbol::SymbolId>,
        in_lambda: bool,
    ) -> Result<(), String> {
        match pat {
            Pat::Lit(e) => self.check_expr(e, bound, in_lambda),
            Pat::Range { lo, hi, .. } => {
                self.check_expr(lo, bound, in_lambda)?;
                self.check_expr(hi, bound, in_lambda)
            }
            Pat::Ident { inner, .. } => {
                if let Some(i) = inner {
                    self.check_pat_exprs(i, bound, in_lambda)?;
                }
                Ok(())
            }
            Pat::Tuple(pats) | Pat::Or(pats) => {
                for p in pats {
                    self.check_pat_exprs(p, bound, in_lambda)?;
                }
                Ok(())
            }
            Pat::TupleStruct { fields, .. } => {
                for p in fields {
                    self.check_pat_exprs(p, bound, in_lambda)?;
                }
                Ok(())
            }
            Pat::Wild | Pat::Rest => Ok(()),
        }
    }

    fn check_expr(
        &self,
        expr: &Expr,
        bound: &mut Vec<co_symbol::SymbolId>,
        in_lambda: bool,
    ) -> Result<(), String> {
        match expr {
            Expr::Literal(_) => Ok(()),
            Expr::Path(p) => {
                if in_lambda && p.segments.len() == 1 {
                    let seg = &p.segments[0];
                    if !bound.contains(&seg.name) && !self.globals.contains(self.name(seg.name)) {
                        return Err(format!(
                            "cannot capture unknown variable '{}'",
                            self.name(seg.name)
                        ));
                    }
                }
                Ok(())
            }
            Expr::Binary { left, right, .. } => {
                self.check_expr(left, bound, in_lambda)?;
                self.check_expr(right, bound, in_lambda)
            }
            Expr::Unary { operand, .. } => self.check_expr(operand, bound, in_lambda),
            Expr::Call { func, args } => {
                self.check_expr(func, bound, in_lambda)?;
                for a in args {
                    self.check_expr(a, bound, in_lambda)?;
                }
                Ok(())
            }
            Expr::MethodCall { object, args, .. } => {
                self.check_expr(object, bound, in_lambda)?;
                for a in args {
                    self.check_expr(a, bound, in_lambda)?;
                }
                Ok(())
            }
            Expr::Index { object, index } => {
                self.check_expr(object, bound, in_lambda)?;
                self.check_expr(index, bound, in_lambda)
            }
            Expr::Field { object, .. } => self.check_expr(object, bound, in_lambda),
            Expr::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.check_expr(s, bound, in_lambda)?;
                }
                if let Some(e) = end {
                    self.check_expr(e, bound, in_lambda)?;
                }
                Ok(())
            }
            Expr::Assign { target, value } | Expr::AssignOp { target, value, .. } => {
                self.check_expr(target, bound, in_lambda)?;
                self.check_expr(value, bound, in_lambda)
            }
            Expr::Block(b) => self.check_block(b, bound, in_lambda),
            Expr::If(i) => {
                self.check_expr(&i.condition, bound, in_lambda)?;
                self.check_block(&i.then_branch, bound, in_lambda)?;
                if let Some(e) = &i.else_branch {
                    self.check_expr(e, bound, in_lambda)?;
                }
                Ok(())
            }
            Expr::Match(m) => {
                self.check_expr(&m.expr, bound, in_lambda)?;
                for arm in &m.arms {
                    self.check_arm(arm, bound, in_lambda)?;
                }
                Ok(())
            }
            Expr::Loop(l) => self.check_block(&l.body, bound, in_lambda),
            Expr::While(w) => {
                self.check_expr(&w.condition, bound, in_lambda)?;
                self.check_block(&w.body, bound, in_lambda)
            }
            Expr::For(f) => {
                self.check_expr(&f.iterable, bound, in_lambda)?;
                bound.push(f.variable);
                let r = self.check_block(&f.body, bound, in_lambda);
                bound.pop();
                r
            }
            Expr::Break(e) | Expr::Return(e) => {
                if let Some(e) = e {
                    self.check_expr(e, bound, in_lambda)?;
                }
                Ok(())
            }
            Expr::Continue => Ok(()),
            Expr::CallBlock { call, body } => {
                self.check_expr(call, bound, in_lambda)?;
                self.check_block(body, bound, in_lambda)
            }
            Expr::Pipe { left, right } => {
                self.check_expr(left, bound, in_lambda)?;
                self.check_expr(right, bound, in_lambda)
            }
            Expr::Try {
                body,
                catch_pat,
                handler,
                finally,
                ..
            } => {
                self.check_block(body, bound, in_lambda)?;
                let base = bound.len();
                if let Some(p) = catch_pat {
                    collect_pat_bindings(p, bound);
                }
                if let Some(h) = handler {
                    self.check_block(h, bound, in_lambda)?;
                }
                bound.truncate(base);
                if let Some(f) = finally {
                    self.check_block(f, bound, in_lambda)?;
                }
                Ok(())
            }
            Expr::Throw { value, .. } => self.check_expr(value, bound, in_lambda),
            Expr::Array(elems) | Expr::Tuple(elems) => {
                for e in elems {
                    self.check_expr(e, bound, in_lambda)?;
                }
                Ok(())
            }
            Expr::Map(pairs) => {
                for (k, v) in pairs {
                    self.check_expr(k, bound, in_lambda)?;
                    self.check_expr(v, bound, in_lambda)?;
                }
                Ok(())
            }
            Expr::StructLiteral { fields, .. } => {
                for (_, v) in fields {
                    self.check_expr(v, bound, in_lambda)?;
                }
                Ok(())
            }
            Expr::Lambda(lam) => {
                // 람다 본문은 새 스코프 — params를 bound에 올리고
                // in_lambda=true로 내려간다. 이후 중첩 블록/람다도
                // 계속 검사된다.
                let base = bound.len();
                for (name, _) in &lam.params {
                    bound.push(*name);
                }
                let r = self.check_block(&lam.body, bound, true);
                bound.truncate(base);
                r
            }
            Expr::Await { expr, .. } => self.check_expr(expr, bound, in_lambda),
            Expr::Paren(e) => self.check_expr(e, bound, in_lambda),
            Expr::Error => Ok(()),
        }
    }
}

/// RHS가 "람다 headed"인지 — 자기 재귀 람다가 세 백엔드에서 지원되는
/// 유일한 형태. Paren은 투과하고 Block/컬렉션/if 등 다른 래퍼는
/// LLVM의 자기 슬롯 선등록 경로를 타지 못하므로 false다.
fn expr_is_lambda_headed(expr: &Expr) -> bool {
    match expr {
        Expr::Lambda(_) => true,
        Expr::Paren(inner) => expr_is_lambda_headed(inner),
        _ => false,
    }
}

/// 패턴이 바인딩하는 이름을 bound에 추가한다(Or/TupleStruct 중첩 포함).
fn collect_pat_bindings(pat: &Pat, bound: &mut Vec<co_symbol::SymbolId>) {
    match pat {
        Pat::Ident { name, inner } => {
            bound.push(*name);
            if let Some(i) = inner {
                collect_pat_bindings(i, bound);
            }
        }
        Pat::Tuple(pats) | Pat::Or(pats) => {
            for p in pats {
                collect_pat_bindings(p, bound);
            }
        }
        Pat::TupleStruct { fields, .. } => {
            for p in fields {
                collect_pat_bindings(p, bound);
            }
        }
        Pat::Wild | Pat::Lit(_) | Pat::Range { .. } | Pat::Rest => {}
    }
}

/// 값으로 참조 가능한 아이템 이름을 전역 허용 집합에 추가한다 —
/// fn/const/static 이름과 `use` 별칭. struct/enum/trait/typealias
/// 이름은 표현식에서 값이 아니며(생성은 StructLiteral/`E::V`
/// 한정 path), LLVM 캡처 분석도 이를 "unknown variable"로 거부하므로
/// 허용 목록에 넣지 않는다.
fn collect_item_names(item: &Item, symbols: &SymbolTable, globals: &mut HashSet<String>) {
    let mut add = |id: co_symbol::SymbolId| {
        globals.insert(symbols.resolve(id).to_string());
    };
    match item {
        Item::Function(f) => add(f.name),
        Item::Const(c) => add(c.name),
        Item::Static(s) => add(s.name),
        Item::Use(u) => {
            if let Some(a) = u.alias {
                add(a);
            } else if let Some(last) = u.path.segments.last() {
                add(last.name);
            }
        }
        Item::Struct(_) | Item::Enum(_) | Item::Trait(_) | Item::TypeAlias(_) => {}
        // impl 안의 fn은 `obj.m()`/`Type::m()` 경유라 bare-name 값이
        // 아니다 — globals에 넣지 않는다.
        Item::Impl(_) => {}
    }
}
