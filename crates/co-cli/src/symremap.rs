//! 멀티버전 패키지 심볼 네임스페이스 — `name@version::item` 리네이밍.
//!
//! dep 맵에 같은 패키지 이름의 인스턴스가 2개 이상 설치됐을 때, 각
//! 인스턴스의 최상위 아이템은 정의 시점에 `inst_key::name`으로
//! 리네임되고, 그 파일 안의 참조 위치 SymbolId도 같은 매핑으로
//! 재작성된다. 덕분에 c@1의 `c_ver`와 c@2의 `c_ver`가 플랫
//! 네임스페이스에서 `c@1.0.0::c_ver`/`c@2.0.0::c_ver`로 공존한다.
//!
//! 재작성 대상은 **참조 위치만** — 선언 이름(Function.name 등),
//! 멤버 이름(Field.field/MethodCall.method/StructLiteral 필드 키),
//! 패턴 바인더(Pat::Ident.name), let/for/lambda 파라미터는 건드리지
//! 않는다. 바인더로 쓰이는 이름은 bound 집합으로 수집해 매핑에서
//! 제외한다 — 파일 어딘가에서 지역 바인딩과 이름이 겹치면 그 이름은
//! 리라이트하지 않는다(섀도잉 모호성 — 참조가 남아 명시 오류가 된다).

use std::collections::{HashMap, HashSet};

use co_ast::*;
use co_symbol::{SymbolId, SymbolTable};

/// 참조 위치 SymbolId 재작성 — `map`은 원본 심볼 → 리네임 심볼.
/// `symbols`는 리네임 문자열을 intern하기 위해 mutable로 받는다.
pub fn remap_items(
    items: &mut [Item],
    map: &HashMap<SymbolId, SymbolId>,
    symbols: &mut SymbolTable,
) {
    if map.is_empty() {
        return;
    }
    for item in items {
        remap_item(item, map, symbols);
    }
}

/// 파일 내 모든 바인더 위치의 SymbolId — 리라이트 제외용.
/// 지역 let/for/lambda/match/catch 바인딩, 함수 파라미터, 제네릭
/// 파라미터만 포함한다. 최상위 아이템 이름·필드·메서드명은 표현식
/// 스코프의 바인더가 아니므로 제외 — 최상위 이름은 오히려 리네임
/// 대상이므로 bound에 넣으면 자기 참조 재작성이 무력화된다.
pub fn bound_names(items: &[Item]) -> HashSet<SymbolId> {
    let mut out = HashSet::new();
    for item in items {
        collect_item_bound(item, &mut out);
    }
    out
}

/// 최상위 아이템의 선언 이름 — 임포트 측 리라이트 맵 구축용.
pub fn item_name(item: &Item) -> Option<SymbolId> {
    match item {
        Item::Function(f) => Some(f.name),
        Item::Struct(s) => Some(s.name),
        Item::Enum(e) => Some(e.name),
        Item::Trait(t) => Some(t.name),
        Item::TypeAlias(a) => Some(a.name),
        Item::Const(c) => Some(c.name),
        Item::Static(s) => Some(s.name),
        Item::Impl(_) | Item::Use(_) => None,
    }
}

/// 최상위 아이템의 선언 이름 슬롯 — 자기 리네임용.
/// Impl/Use는 이름이 없거나 모듈 지시문이라 `None`.
pub fn item_name_slot(item: &mut Item) -> Option<&mut SymbolId> {
    match item {
        Item::Function(f) => Some(&mut f.name),
        Item::Struct(s) => Some(&mut s.name),
        Item::Enum(e) => Some(&mut e.name),
        Item::Trait(t) => Some(&mut t.name),
        Item::TypeAlias(a) => Some(&mut a.name),
        Item::Const(c) => Some(&mut c.name),
        Item::Static(s) => Some(&mut s.name),
        Item::Impl(_) | Item::Use(_) => None,
    }
}

// ---------------------------------------------------------------------------
// 참조 재작성
// ---------------------------------------------------------------------------

fn remap_sym(id: SymbolId, map: &HashMap<SymbolId, SymbolId>) -> SymbolId {
    map.get(&id).copied().unwrap_or(id)
}

/// `::`를 포함하는 경로 심볼(qualified variant 등)은 첫 세그먼트만
/// 매핑하고 나머지를 보존해 재구성한다. 매핑 대상이 아니면 원본 유지.
fn remap_path_sym(
    id: SymbolId,
    map: &HashMap<SymbolId, SymbolId>,
    symbols: &mut SymbolTable,
) -> SymbolId {
    if let Some(&m) = map.get(&id) {
        return m;
    }
    let text = symbols.resolve(id).to_string();
    if let Some((head, tail)) = text.split_once("::") {
        let (head, tail) = (head.to_string(), tail.to_string());
        let head_id = symbols.intern(&head);
        if let Some(&m) = map.get(&head_id) {
            let new_text = format!("{}::{}", symbols.resolve(m), tail);
            return symbols.intern(&new_text);
        }
    }
    id
}

fn remap_type(ty: &mut Type, map: &HashMap<SymbolId, SymbolId>, _symbols: &mut SymbolTable) {
    match ty {
        Type::Named(id) | Type::Generic(id) => *id = remap_sym(*id, map),
        Type::Array(inner, _)
        | Type::Slice(inner)
        | Type::List(inner)
        | Type::Set(inner)
        | Type::Option(inner)
        | Type::Ref(inner, _) => remap_type(inner, map, _symbols),
        Type::Result(ok, err) => {
            remap_type(ok, map, _symbols);
            remap_type(err, map, _symbols);
        }
        Type::Map(k, v) => {
            remap_type(k, map, _symbols);
            remap_type(v, map, _symbols);
        }
        Type::Tuple(items) => {
            for t in items {
                remap_type(t, map, _symbols);
            }
        }
        Type::Func(args, ret) => {
            for t in args.iter_mut() {
                remap_type(t, map, _symbols);
            }
            remap_type(ret, map, _symbols);
        }
        _ => {}
    }
}

fn remap_type_bound(bound: &mut TypeBound, map: &HashMap<SymbolId, SymbolId>) {
    if let TypeBound::Trait(id) = bound {
        *id = remap_sym(*id, map);
    }
}

fn remap_generics(generics: &mut [GenericParam], map: &HashMap<SymbolId, SymbolId>) {
    for g in generics {
        for b in &mut g.bounds {
            remap_type_bound(b, map);
        }
    }
}

fn remap_block(block: &mut Block, map: &HashMap<SymbolId, SymbolId>, symbols: &mut SymbolTable) {
    for s in &mut block.stmts {
        remap_stmt(s, map, symbols);
    }
}

fn remap_stmt_or_block(
    sob: &mut StmtOrBlock,
    map: &HashMap<SymbolId, SymbolId>,
    symbols: &mut SymbolTable,
) {
    match sob {
        StmtOrBlock::Stmt(s) => remap_stmt(s, map, symbols),
        StmtOrBlock::Block(b) => remap_block(b, map, symbols),
    }
}

fn remap_pat(pat: &mut Pat, map: &HashMap<SymbolId, SymbolId>, symbols: &mut SymbolTable) {
    match pat {
        Pat::Wild | Pat::Rest => {}
        Pat::Lit(e) => remap_expr(e, map, symbols),
        Pat::Ident { inner, .. } => {
            if let Some(inner) = inner {
                remap_pat(inner, map, symbols);
            }
        }
        Pat::Tuple(items) => {
            for p in items {
                remap_pat(p, map, symbols);
            }
        }
        Pat::TupleStruct { path, fields } => {
            *path = remap_path_sym(*path, map, symbols);
            for p in fields {
                remap_pat(p, map, symbols);
            }
        }
        Pat::Range { lo, hi, .. } => {
            remap_expr(lo, map, symbols);
            remap_expr(hi, map, symbols);
        }
        Pat::Or(items) => {
            for p in items {
                remap_pat(p, map, symbols);
            }
        }
    }
}

fn remap_match_arms(
    arms: &mut [MatchArm],
    map: &HashMap<SymbolId, SymbolId>,
    symbols: &mut SymbolTable,
) {
    for arm in arms {
        remap_pat(&mut arm.pattern, map, symbols);
        remap_expr(&mut arm.body, map, symbols);
        if let Some(g) = &mut arm.guard {
            remap_expr(g, map, symbols);
        }
    }
}

fn remap_stmt(stmt: &mut Stmt, map: &HashMap<SymbolId, SymbolId>, symbols: &mut SymbolTable) {
    match stmt {
        Stmt::Let(l) => {
            if let Some(t) = &mut l.ty {
                remap_type(t, map, symbols);
            }
            remap_expr(&mut l.value, map, symbols);
        }
        Stmt::Expr(e) => remap_expr(e, map, symbols),
        Stmt::Return(e) => {
            if let Some(e) = e {
                remap_expr(e, map, symbols);
            }
        }
        Stmt::Break | Stmt::Continue => {}
        Stmt::While(w) => {
            remap_expr(&mut w.condition, map, symbols);
            remap_block(&mut w.body, map, symbols);
        }
        Stmt::For(f) => {
            remap_expr(&mut f.iterable, map, symbols);
            remap_block(&mut f.body, map, symbols);
        }
        Stmt::Loop(l) => remap_block(&mut l.body, map, symbols),
        Stmt::If(i) => {
            remap_expr(&mut i.condition, map, symbols);
            remap_block(&mut i.then_branch, map, symbols);
            if let Some(e) = &mut i.else_branch {
                remap_stmt_or_block(e, map, symbols);
            }
        }
        Stmt::Match(m) => {
            remap_expr(&mut m.expr, map, symbols);
            remap_match_arms(&mut m.arms, map, symbols);
        }
    }
}

fn remap_expr(expr: &mut Expr, map: &HashMap<SymbolId, SymbolId>, symbols: &mut SymbolTable) {
    match expr {
        Expr::Literal(_) | Expr::Error | Expr::Continue => {}
        Expr::Path(p) => {
            for seg in &mut p.segments {
                seg.name = remap_sym(seg.name, map);
                for t in &mut seg.generic_args {
                    remap_type(t, map, symbols);
                }
            }
        }
        Expr::Binary { left, right, .. } => {
            remap_expr(left, map, symbols);
            remap_expr(right, map, symbols);
        }
        Expr::Unary { operand, .. } => remap_expr(operand, map, symbols),
        Expr::Call { func, args } => {
            remap_expr(func, map, symbols);
            for a in args {
                remap_expr(a, map, symbols);
            }
        }
        Expr::MethodCall { object, args, .. } => {
            remap_expr(object, map, symbols);
            for a in args {
                remap_expr(a, map, symbols);
            }
        }
        Expr::Index { object, index } => {
            remap_expr(object, map, symbols);
            remap_expr(index, map, symbols);
        }
        Expr::Field { object, .. } => remap_expr(object, map, symbols),
        Expr::Range { start, end, .. } => {
            if let Some(e) = start {
                remap_expr(e, map, symbols);
            }
            if let Some(e) = end {
                remap_expr(e, map, symbols);
            }
        }
        Expr::Assign { target, value } | Expr::AssignOp { target, value, .. } => {
            remap_expr(target, map, symbols);
            remap_expr(value, map, symbols);
        }
        Expr::Block(b) => remap_block(b, map, symbols),
        Expr::If(i) => {
            remap_expr(&mut i.condition, map, symbols);
            remap_block(&mut i.then_branch, map, symbols);
            if let Some(e) = &mut i.else_branch {
                remap_expr(e, map, symbols);
            }
        }
        Expr::Match(m) => {
            remap_expr(&mut m.expr, map, symbols);
            remap_match_arms(&mut m.arms, map, symbols);
        }
        Expr::Loop(l) => remap_block(&mut l.body, map, symbols),
        Expr::While(w) => {
            remap_expr(&mut w.condition, map, symbols);
            remap_block(&mut w.body, map, symbols);
        }
        Expr::For(f) => {
            remap_expr(&mut f.iterable, map, symbols);
            remap_block(&mut f.body, map, symbols);
        }
        Expr::Break(e) | Expr::Return(e) => {
            if let Some(e) = e {
                remap_expr(e, map, symbols);
            }
        }
        Expr::CallBlock { call, body } => {
            remap_expr(call, map, symbols);
            remap_block(body, map, symbols);
        }
        Expr::Pipe { left, right } => {
            remap_expr(left, map, symbols);
            remap_expr(right, map, symbols);
        }
        Expr::Try {
            body,
            catch_pat,
            handler,
            finally,
            ..
        } => {
            remap_block(body, map, symbols);
            if let Some(p) = catch_pat {
                remap_pat(p, map, symbols);
            }
            if let Some(h) = handler {
                remap_block(h, map, symbols);
            }
            if let Some(f) = finally {
                remap_block(f, map, symbols);
            }
        }
        Expr::Throw { value, .. } => remap_expr(value, map, symbols),
        Expr::Array(elems) | Expr::Tuple(elems) => {
            for e in elems {
                remap_expr(e, map, symbols);
            }
        }
        Expr::Map(pairs) => {
            for (k, v) in pairs {
                remap_expr(k, map, symbols);
                remap_expr(v, map, symbols);
            }
        }
        Expr::StructLiteral { name, fields, .. } => {
            *name = remap_sym(*name, map);
            for (_, v) in fields {
                remap_expr(v, map, symbols);
            }
        }
        Expr::Lambda(l) => {
            for (n, t) in &mut l.params {
                let _ = n;
                if let Some(t) = t {
                    remap_type(t, map, symbols);
                }
            }
            if let Some(t) = &mut l.return_type {
                remap_type(t, map, symbols);
            }
            remap_block(&mut l.body, map, symbols);
        }
        Expr::Await { expr, .. } => remap_expr(expr, map, symbols),
        Expr::Paren(e) => remap_expr(e, map, symbols),
    }
}

fn remap_function(f: &mut Function, map: &HashMap<SymbolId, SymbolId>, symbols: &mut SymbolTable) {
    remap_generics(&mut f.generics, map);
    for p in &mut f.params {
        remap_type(&mut p.ty, map, symbols);
    }
    if let Some(t) = &mut f.return_type {
        remap_type(t, map, symbols);
    }
    remap_block(&mut f.body, map, symbols);
    for a in &mut f.attributes {
        for arg in &mut a.args {
            remap_expr(arg, map, symbols);
        }
    }
}

fn remap_item(item: &mut Item, map: &HashMap<SymbolId, SymbolId>, symbols: &mut SymbolTable) {
    match item {
        Item::Function(f) => remap_function(f, map, symbols),
        Item::Struct(s) => {
            remap_generics(&mut s.generics, map);
            for fld in &mut s.fields {
                remap_type(&mut fld.ty, map, symbols);
            }
        }
        Item::Enum(e) => {
            remap_generics(&mut e.generics, map);
            for v in &mut e.variants {
                for (_, t) in &mut v.fields {
                    remap_type(t, map, symbols);
                }
            }
        }
        Item::Trait(t) => {
            remap_generics(&mut t.generics, map);
            for ti in &mut t.items {
                match ti {
                    TraitItem::Function { sig, .. } => remap_function(sig, map, symbols),
                    TraitItem::Constant { ty, value, .. } => {
                        remap_type(ty, map, symbols);
                        remap_expr(value, map, symbols);
                    }
                }
            }
        }
        Item::Impl(i) => {
            if let Some(t) = &mut i.trait_name {
                *t = remap_sym(*t, map);
            }
            i.type_name = remap_sym(i.type_name, map);
            remap_generics(&mut i.generics, map);
            for sub in &mut i.items {
                remap_item(sub, map, symbols);
            }
        }
        Item::Const(c) => {
            remap_type(&mut c.ty, map, symbols);
            remap_expr(&mut c.value, map, symbols);
        }
        Item::Static(s) => {
            remap_type(&mut s.ty, map, symbols);
            if let Some(v) = &mut s.value {
                remap_expr(v, map, symbols);
            }
        }
        Item::TypeAlias(a) => {
            remap_generics(&mut a.generics, map);
            remap_type(&mut a.ty, map, symbols);
        }
        Item::Use(_) => {}
    }
}

// ---------------------------------------------------------------------------
// 바인더 수집
// ---------------------------------------------------------------------------

fn collect_pat_bound(pat: &Pat, out: &mut HashSet<SymbolId>) {
    match pat {
        Pat::Ident { name, inner } => {
            out.insert(*name);
            if let Some(inner) = inner {
                collect_pat_bound(inner, out);
            }
        }
        Pat::Tuple(items) | Pat::Or(items) => {
            for p in items {
                collect_pat_bound(p, out);
            }
        }
        Pat::TupleStruct { fields, .. } => {
            for p in fields {
                collect_pat_bound(p, out);
            }
        }
        _ => {}
    }
}

fn collect_block_bound(block: &Block, out: &mut HashSet<SymbolId>) {
    for s in &block.stmts {
        collect_stmt_bound(s, out);
    }
}

fn collect_stmt_bound(stmt: &Stmt, out: &mut HashSet<SymbolId>) {
    match stmt {
        Stmt::Let(l) => {
            out.insert(l.name);
            collect_expr_bound(&l.value, out);
        }
        Stmt::Expr(e) => collect_expr_bound(e, out),
        Stmt::Return(e) => {
            if let Some(e) = e {
                collect_expr_bound(e, out);
            }
        }
        Stmt::Break | Stmt::Continue => {}
        Stmt::While(w) => {
            collect_expr_bound(&w.condition, out);
            collect_block_bound(&w.body, out);
        }
        Stmt::For(f) => {
            out.insert(f.variable);
            collect_expr_bound(&f.iterable, out);
            collect_block_bound(&f.body, out);
        }
        Stmt::Loop(l) => collect_block_bound(&l.body, out),
        Stmt::If(i) => {
            collect_expr_bound(&i.condition, out);
            collect_block_bound(&i.then_branch, out);
            if let Some(StmtOrBlock::Stmt(s)) = &i.else_branch {
                collect_stmt_bound(s, out);
            } else if let Some(StmtOrBlock::Block(b)) = &i.else_branch {
                collect_block_bound(b, out);
            }
        }
        Stmt::Match(m) => {
            collect_expr_bound(&m.expr, out);
            for arm in &m.arms {
                collect_pat_bound(&arm.pattern, out);
                collect_expr_bound(&arm.body, out);
                if let Some(g) = &arm.guard {
                    collect_expr_bound(g, out);
                }
            }
        }
    }
}

fn collect_expr_bound(expr: &Expr, out: &mut HashSet<SymbolId>) {
    match expr {
        Expr::Literal(_) | Expr::Path(_) | Expr::Error | Expr::Continue => {}
        Expr::Binary { left, right, .. } => {
            collect_expr_bound(left, out);
            collect_expr_bound(right, out);
        }
        Expr::Unary { operand, .. } => collect_expr_bound(operand, out),
        Expr::Call { func, args } => {
            collect_expr_bound(func, out);
            for a in args {
                collect_expr_bound(a, out);
            }
        }
        Expr::MethodCall { object, args, .. } => {
            collect_expr_bound(object, out);
            for a in args {
                collect_expr_bound(a, out);
            }
        }
        Expr::Index { object, index } => {
            collect_expr_bound(object, out);
            collect_expr_bound(index, out);
        }
        Expr::Field { object, .. } => collect_expr_bound(object, out),
        Expr::Range { start, end, .. } => {
            if let Some(e) = start {
                collect_expr_bound(e, out);
            }
            if let Some(e) = end {
                collect_expr_bound(e, out);
            }
        }
        Expr::Assign { target, value } | Expr::AssignOp { target, value, .. } => {
            collect_expr_bound(target, out);
            collect_expr_bound(value, out);
        }
        Expr::Block(b) => collect_block_bound(b, out),
        Expr::If(i) => {
            collect_expr_bound(&i.condition, out);
            collect_block_bound(&i.then_branch, out);
            if let Some(e) = &i.else_branch {
                collect_expr_bound(e, out);
            }
        }
        Expr::Match(m) => {
            collect_expr_bound(&m.expr, out);
            for arm in &m.arms {
                collect_pat_bound(&arm.pattern, out);
                collect_expr_bound(&arm.body, out);
                if let Some(g) = &arm.guard {
                    collect_expr_bound(g, out);
                }
            }
        }
        Expr::Loop(l) => collect_block_bound(&l.body, out),
        Expr::While(w) => {
            collect_expr_bound(&w.condition, out);
            collect_block_bound(&w.body, out);
        }
        Expr::For(f) => {
            out.insert(f.variable);
            collect_expr_bound(&f.iterable, out);
            collect_block_bound(&f.body, out);
        }
        Expr::Break(e) | Expr::Return(e) => {
            if let Some(e) = e {
                collect_expr_bound(e, out);
            }
        }
        Expr::CallBlock { call, body } => {
            collect_expr_bound(call, out);
            collect_block_bound(body, out);
        }
        Expr::Pipe { left, right } => {
            collect_expr_bound(left, out);
            collect_expr_bound(right, out);
        }
        Expr::Try {
            body,
            catch_pat,
            handler,
            finally,
            ..
        } => {
            collect_block_bound(body, out);
            if let Some(p) = catch_pat {
                collect_pat_bound(p, out);
            }
            if let Some(h) = handler {
                collect_block_bound(h, out);
            }
            if let Some(f) = finally {
                collect_block_bound(f, out);
            }
        }
        Expr::Throw { value, .. } => collect_expr_bound(value, out),
        Expr::Array(elems) | Expr::Tuple(elems) => {
            for e in elems {
                collect_expr_bound(e, out);
            }
        }
        Expr::Map(pairs) => {
            for (k, v) in pairs {
                collect_expr_bound(k, out);
                collect_expr_bound(v, out);
            }
        }
        Expr::StructLiteral { fields, .. } => {
            for (_, v) in fields {
                collect_expr_bound(v, out);
            }
        }
        Expr::Lambda(l) => {
            for (n, _) in &l.params {
                out.insert(*n);
            }
            collect_block_bound(&l.body, out);
        }
        Expr::Await { expr, .. } => collect_expr_bound(expr, out),
        Expr::Paren(e) => collect_expr_bound(e, out),
    }
}

fn collect_item_bound(item: &Item, out: &mut HashSet<SymbolId>) {
    match item {
        Item::Function(f) => {
            for p in &f.params {
                out.insert(p.name);
            }
            for g in &f.generics {
                out.insert(g.name);
            }
            collect_block_bound(&f.body, out);
        }
        Item::Struct(s) => {
            for g in &s.generics {
                out.insert(g.name);
            }
        }
        Item::Enum(e) => {
            for g in &e.generics {
                out.insert(g.name);
            }
        }
        Item::Trait(t) => {
            for g in &t.generics {
                out.insert(g.name);
            }
            for ti in &t.items {
                match ti {
                    TraitItem::Function { sig, .. } => {
                        for p in &sig.params {
                            out.insert(p.name);
                        }
                        for g in &sig.generics {
                            out.insert(g.name);
                        }
                    }
                    TraitItem::Constant { value, .. } => collect_expr_bound(value, out),
                }
            }
        }
        Item::Impl(i) => {
            for sub in &i.items {
                collect_item_bound(sub, out);
            }
        }
        Item::Const(c) => collect_expr_bound(&c.value, out),
        Item::Static(s) => {
            if let Some(v) = &s.value {
                collect_expr_bound(v, out);
            }
        }
        Item::TypeAlias(a) => {
            for g in &a.generics {
                out.insert(g.name);
            }
        }
        Item::Use(_) => {}
    }
}
