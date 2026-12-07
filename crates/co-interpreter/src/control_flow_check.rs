//! 정적 break/continue 스코프 검사.
//!
//! VM/LLVM 백엔드는 break/continue가 루프 밖(함수 경계 포함)에 있으면
//! 컴파일 타임에 거부한다. 인터프리터는 동적 평가라 같은 검사가 없어
//! break가 호출자의 루프를 탈출하는 발산이 있었다. exec_program에서
//! async desugar 이후·실행 이전에 이 검사를 수행해, try/catch로 포획
//! 불가능한 컴파일 오류와 동등한 "실행 전 실패" 의미론을 얻는다.

use co_ast::{Block, Expr, Item, MatchArm, Pat, Program, Stmt, StmtOrBlock, TraitItem};

use crate::RuntimeError;

/// `depth`는 현재 함수/람다 경계 안에서의 루프 중첩 깊이.
/// 함수·람다 본문은 항상 depth 0에서 시작한다 — 바깥 루프는 경계를
/// 넘지 못하므로 별도 검사 단위다.
pub(crate) fn validate_program(program: &Program) -> Result<(), RuntimeError> {
    for item in &program.items {
        check_item(item)?;
    }
    Ok(())
}

fn check_item(item: &Item) -> Result<(), RuntimeError> {
    match item {
        Item::Function(f) => check_block(&f.body, 0),
        Item::Impl(i) => {
            for it in &i.items {
                if let Item::Function(f) = it {
                    check_block(&f.body, 0)?;
                }
            }
            Ok(())
        }
        Item::Trait(t) => {
            for ti in &t.items {
                match ti {
                    TraitItem::Function { sig, .. } => check_block(&sig.body, 0)?,
                    TraitItem::Constant { value, .. } => check_expr(value, 0)?,
                }
            }
            Ok(())
        }
        Item::Const(c) => check_expr(&c.value, 0),
        Item::Static(s) => match &s.value {
            Some(v) => check_expr(v, 0),
            None => Ok(()),
        },
        _ => Ok(()),
    }
}

fn check_block(block: &Block, depth: u32) -> Result<(), RuntimeError> {
    for stmt in &block.stmts {
        check_stmt(stmt, depth)?;
    }
    Ok(())
}

fn check_stmt(stmt: &Stmt, depth: u32) -> Result<(), RuntimeError> {
    match stmt {
        Stmt::Let(l) => check_expr(&l.value, depth),
        Stmt::Expr(e) => check_expr(e, depth),
        Stmt::Return(v) => match v {
            Some(e) => check_expr(e, depth),
            None => Ok(()),
        },
        Stmt::Break | Stmt::Continue => {
            if depth == 0 {
                Err(outside_loop())
            } else {
                Ok(())
            }
        }
        Stmt::While(w) => {
            check_expr(&w.condition, depth)?;
            check_block(&w.body, depth + 1)
        }
        Stmt::For(f) => {
            check_expr(&f.iterable, depth)?;
            check_block(&f.body, depth + 1)
        }
        Stmt::Loop(l) => check_block(&l.body, depth + 1),
        Stmt::If(i) => {
            check_expr(&i.condition, depth)?;
            check_block(&i.then_branch, depth)?;
            match &i.else_branch {
                Some(StmtOrBlock::Stmt(s)) => check_stmt(s, depth),
                Some(StmtOrBlock::Block(b)) => check_block(b, depth),
                None => Ok(()),
            }
        }
        Stmt::Match(m) => check_match(m.expr.as_ref(), &m.arms, depth),
    }
}

fn check_match(expr: &Expr, arms: &[MatchArm], depth: u32) -> Result<(), RuntimeError> {
    check_expr(expr, depth)?;
    for arm in arms {
        check_pat(&arm.pattern, depth)?;
        check_expr(&arm.body, depth)?;
        if let Some(g) = &arm.guard {
            check_expr(g, depth)?;
        }
    }
    Ok(())
}

fn check_pat(pat: &Pat, depth: u32) -> Result<(), RuntimeError> {
    match pat {
        Pat::Wild | Pat::Rest => Ok(()),
        Pat::Lit(e) => check_expr(e, depth),
        Pat::Ident { inner, .. } => match inner {
            Some(p) => check_pat(p, depth),
            None => Ok(()),
        },
        Pat::Tuple(ps) => {
            for p in ps {
                check_pat(p, depth)?;
            }
            Ok(())
        }
        Pat::TupleStruct { fields, .. } => {
            for p in fields {
                check_pat(p, depth)?;
            }
            Ok(())
        }
        Pat::Range { lo, hi, .. } => {
            check_expr(lo, depth)?;
            check_expr(hi, depth)
        }
        Pat::Or(ps) => {
            for p in ps {
                check_pat(p, depth)?;
            }
            Ok(())
        }
    }
}

fn check_expr(expr: &Expr, depth: u32) -> Result<(), RuntimeError> {
    match expr {
        Expr::Literal(_) | Expr::Path(_) | Expr::Error => Ok(()),
        Expr::Binary { left, right, .. } => {
            check_expr(left, depth)?;
            check_expr(right, depth)
        }
        Expr::Unary { operand, .. } => check_expr(operand, depth),
        Expr::Call { func, args } => {
            check_expr(func, depth)?;
            for a in args {
                check_expr(a, depth)?;
            }
            Ok(())
        }
        Expr::MethodCall { object, args, .. } => {
            check_expr(object, depth)?;
            for a in args {
                check_expr(a, depth)?;
            }
            Ok(())
        }
        Expr::Index { object, index } => {
            check_expr(object, depth)?;
            check_expr(index, depth)
        }
        Expr::Field { object, .. } => check_expr(object, depth),
        Expr::Range { start, end, .. } => {
            if let Some(s) = start {
                check_expr(s, depth)?;
            }
            if let Some(e) = end {
                check_expr(e, depth)?;
            }
            Ok(())
        }
        Expr::Assign { target, value } | Expr::AssignOp { target, value, .. } => {
            check_expr(target, depth)?;
            check_expr(value, depth)
        }
        Expr::Block(b) => check_block(b, depth),
        Expr::If(i) => {
            check_expr(&i.condition, depth)?;
            check_block(&i.then_branch, depth)?;
            match &i.else_branch {
                Some(e) => check_expr(e, depth),
                None => Ok(()),
            }
        }
        Expr::Match(m) => check_match(&m.expr, &m.arms, depth),
        Expr::Loop(l) => check_block(&l.body, depth + 1),
        Expr::While(w) => {
            check_expr(&w.condition, depth)?;
            check_block(&w.body, depth + 1)
        }
        Expr::For(f) => {
            check_expr(&f.iterable, depth)?;
            check_block(&f.body, depth + 1)
        }
        Expr::Break(v) => {
            if depth == 0 {
                return Err(outside_loop());
            }
            match v {
                Some(e) => check_expr(e, depth),
                None => Ok(()),
            }
        }
        Expr::Continue => {
            if depth == 0 {
                Err(outside_loop())
            } else {
                Ok(())
            }
        }
        Expr::Return(v) => match v {
            Some(e) => check_expr(e, depth),
            None => Ok(()),
        },
        // CallBlock 본문은 호출자 컨텍스트에서 인라인 평가된다(eval.rs) —
        // 함수 경계가 아니므로 같은 depth를 유지한다.
        Expr::CallBlock { call, body } => {
            check_expr(call, depth)?;
            check_block(body, depth)
        }
        Expr::Pipe { left, right } => {
            check_expr(left, depth)?;
            check_expr(right, depth)
        }
        Expr::Try {
            body,
            catch_pat,
            handler,
            finally,
            ..
        } => {
            check_block(body, depth)?;
            if let Some(p) = catch_pat {
                check_pat(p, depth)?;
            }
            if let Some(h) = handler {
                check_block(h, depth)?;
            }
            if let Some(f) = finally {
                check_block(f, depth)?;
            }
            Ok(())
        }
        Expr::Throw { value, .. } => check_expr(value, depth),
        Expr::Array(items) | Expr::Tuple(items) => {
            for it in items {
                check_expr(it, depth)?;
            }
            Ok(())
        }
        Expr::Map(entries) => {
            for (k, v) in entries {
                check_expr(k, depth)?;
                check_expr(v, depth)?;
            }
            Ok(())
        }
        Expr::StructLiteral { fields, .. } => {
            for (_, e) in fields {
                check_expr(e, depth)?;
            }
            Ok(())
        }
        // 람다는 별도 함수 경계 — 바깥 루프는 보이지 않는다.
        Expr::Lambda(l) => check_block(&l.body, 0),
        Expr::Await { expr, .. } => check_expr(expr, depth),
        Expr::Paren(e) => check_expr(e, depth),
    }
}

fn outside_loop() -> RuntimeError {
    RuntimeError::Other("break/continue outside of a loop".to_string())
}
