//! `async fn` → 세그먼트 함수 체인 desugar (인터프리터 전용).
//!
//! `async fn f(a, b) { ... await e ... }`를 다음과 동치인 일반 AST로
//! 재작성한다:
//!
//! - `f` 자체가 세그먼트 0 — `is_async` 플래그가 호출을 Task 생성으로 바꾼다.
//! - 각 `await` 위치에서 세그먼트가 끝나고 `__co_async_f_N` 후속 함수가
//!   이어받는다. 후속 함수의 파라미터 = 원래 파라미터 ++ 그 시점까지
//!   살아있는 모든 바인딩(let + 이전 await 슬롯) — **인자 목록 자체가 상태다.**
//! - await 문장 `let x = await e;`는 세그먼트 끝에서
//!   `let __co_avN = e; if __co_istask(__co_avN) { return __co_suspend(...) } else { return segN(...) }`
//!   로 lowering된다. suspend 마커의 args 마지막 슬롯이 await 결과 자리.
//!
//! 바인딩 전달 규약: seg i+1의 params( orig 뒤) = `carried[i+1]` =
//! `carried[i]` ++ seg i의 let 이름들 ++ `[slot_i]`. 경계 i의 args =
//! orig 값 ++ `carried[i]` 값 ++ seg i의 let 값 ++ `[__co_avN]`.
//! 두 목록은 항상 같은 순서·길이다.
//!
//! 제한 (P0, 명시적):
//! - `await`는 함수 **최상위 문장** 위치만 지원 — `if`/`while`/`for`/`match`/
//!   `try` 내부나 표현식 내부의 await는 desugar 대상이 아니며 기존 eager
//!   의미론(즉시 평가, Task면 블로킹 대기)으로 남는다.

use crate::*;
use co_span::Span;
use co_symbol::{SymbolId, SymbolTable};

/// 프로그램에 async fn이 없으면 clone 없이 원본을 돌려준다.
pub fn desugar_program(program: &Program, symbols: &mut SymbolTable) -> Program {
    if !program
        .items
        .iter()
        .any(|i| matches!(i, Item::Function(f) if f.is_async))
    {
        return program.clone();
    }
    let mut items = Vec::with_capacity(program.items.len() * 2);
    for item in &program.items {
        match item {
            Item::Function(f) if f.is_async => desugar_async_fn(f, symbols, &mut items),
            other => items.push(other.clone()),
        }
    }
    let mut out = program.clone();
    out.items = items;
    out
}

/// await 위치 분류.
enum AwaitKind {
    /// `await e;` — 결과 폐기.
    Discard,
    /// `let x = await e;` — x에 바인딩.
    Let(SymbolId),
    /// `return await e;` — 합성 슬롯 + 반환 플래그.
    Ret,
}

fn classify_await(stmt: &Stmt) -> Option<(AwaitKind, &Expr)> {
    match stmt {
        Stmt::Expr(e) => match &**e {
            Expr::Await { expr, .. } => Some((AwaitKind::Discard, expr)),
            _ => None,
        },
        Stmt::Let(l) => match &*l.value {
            Expr::Await { expr, .. } => Some((AwaitKind::Let(l.name), expr)),
            _ => None,
        },
        Stmt::Return(Some(e)) => match &**e {
            Expr::Await { expr, .. } => Some((AwaitKind::Ret, expr)),
            _ => None,
        },
        _ => None,
    }
}

fn stmt_span(s: &Stmt) -> Span {
    match s {
        Stmt::Let(l) => l.span,
        Stmt::Expr(e) => e.span(),
        Stmt::While(w) => w.span,
        Stmt::For(f) => f.span,
        Stmt::Loop(l) => l.span,
        Stmt::If(i) => i.span,
        Stmt::Match(m) => m.span,
        _ => Span::zero(),
    }
}

fn path_expr(name: SymbolId, span: Span) -> Expr {
    Expr::Path(Path {
        segments: vec![PathSegment {
            name,
            generic_args: Vec::new(),
        }],
        span,
    })
}

fn path_box(name: SymbolId, span: Span) -> P<Expr> {
    Box::new(path_expr(name, span))
}

fn desugar_async_fn(f: &Function, symbols: &mut SymbolTable, out: &mut Vec<Item>) {
    let fname = symbols.resolve(f.name).to_string();
    let orig_params: Vec<SymbolId> = f.params.iter().map(|p| p.name).collect();

    struct Boundary {
        kind: AwaitKind,
        operand: Expr,
        span: Span,
    }
    let mut boundaries: Vec<Boundary> = Vec::new();
    for s in &f.body.stmts {
        if let Some((kind, operand)) = classify_await(s) {
            boundaries.push(Boundary {
                kind,
                operand: (*operand).clone(),
                span: stmt_span(s),
            });
        }
    }

    if boundaries.is_empty() {
        out.push(Item::Function(f.clone()));
        return;
    }

    // seg_stmts[i] = 세그먼트 i의 일반 문장들(await stmt 제외).
    // 경계 i는 seg_stmts[i] 끝에서 suspend/else 분기를 만든다.
    let mut seg_stmts: Vec<Vec<Stmt>> = vec![Vec::new()];
    let mut bi = 0usize;
    let mut pending_return: Option<SymbolId> = None;
    for s in &f.body.stmts {
        if let Some((kind, _)) = classify_await(s) {
            seg_stmts.push(Vec::new());
            bi += 1;
            if let AwaitKind::Ret = kind {
                pending_return = Some(symbols.intern(&format!("__co_ret_{fname}_{bi}")));
            }
            continue;
        }
        seg_stmts.last_mut().unwrap().push(s.clone());
    }

    // seg_lets[i] = seg_stmts[i] 안의 Let 이름들 (순서).
    let seg_lets: Vec<Vec<SymbolId>> = seg_stmts
        .iter()
        .map(|stmts| {
            stmts
                .iter()
                .filter_map(|s| match s {
                    Stmt::Let(l) => Some(l.name),
                    _ => None,
                })
                .collect()
        })
        .collect();

    // 경계 i의 슬롯 이름 — await 결과가 바인딩될 이름.
    let slot_of = |i: usize| -> SymbolId {
        match &boundaries[i].kind {
            AwaitKind::Discard => SymbolId(u32::MAX - 1 - i as u32),
            AwaitKind::Let(n) => *n,
            AwaitKind::Ret => pending_return.unwrap(),
        }
    };
    // Discard 슬롯은 실제 바인딩이 필요 없지만 params 위치를 유지하기 위해
    // 고유 SymbolId를 쓴다 — intern 불필요(런타임은 SymbolId만 본다).

    // carried[i] = seg i에 진입할 때 살아있는 바인딩 이름(orig 제외).
    // carried[0] = []; carried[i+1] = carried[i] ++ seg_lets[i] ++ [slot_i].
    let mut carried: Vec<Vec<SymbolId>> = vec![Vec::new()];
    for i in 0..boundaries.len() {
        let mut next = carried[i].clone();
        next.extend_from_slice(&seg_lets[i]);
        next.push(slot_of(i));
        carried.push(next);
    }
    // 마지막 세그먼트의 carried — 반환 슬롯까지 포함.
    // seg_stmts.len() == boundaries.len() + 1 이므로 carried는
    // boundaries.len()+1 개가 된다(위 루프가 마지막 slot까지 push).

    for (i, stmts) in seg_stmts.iter().enumerate() {
        let is_last = i + 1 == seg_stmts.len();
        let mut body_stmts = stmts.clone();
        let span = f.body.span;

        if !is_last {
            let b = &boundaries[i];
            let seg_next = symbols.intern(&format!("__co_async_{fname}_{}", i + 1));
            let av = symbols.intern(&format!("__co_av_{fname}_{i}"));

            // let __co_avN = <operand>
            body_stmts.push(Stmt::Let(LetStmt {
                name: av,
                ty: None,
                value: Box::new(b.operand.clone()),
                span: b.span,
            }));

            // args = [orig..., carried[i]..., seg_lets[i]..., __co_avN]
            // = seg i+1 params(orig ++ carried[i+1])와 동일 순서.
            let mut arg_boxes: Vec<P<Expr>> = Vec::new();
            for p in &orig_params {
                arg_boxes.push(path_box(*p, b.span));
            }
            for l in &carried[i] {
                arg_boxes.push(path_box(*l, b.span));
            }
            for l in &seg_lets[i] {
                arg_boxes.push(path_box(*l, b.span));
            }
            arg_boxes.push(path_box(av, b.span));

            let suspend_call = Expr::Call {
                func: path_box(symbols.intern("__co_suspend"), b.span),
                args: vec![
                    path_box(av, b.span),
                    path_box(seg_next, b.span),
                    Box::new(Expr::Array(arg_boxes.clone())),
                ],
            };
            let else_call = Expr::Call {
                func: path_box(seg_next, b.span),
                args: arg_boxes,
            };

            body_stmts.push(Stmt::If(IfStmt {
                condition: Box::new(Expr::Call {
                    func: path_box(symbols.intern("__co_istask"), b.span),
                    args: vec![path_box(av, b.span)],
                }),
                then_branch: Block {
                    stmts: vec![Stmt::Return(Some(Box::new(suspend_call)))],
                    span: b.span,
                },
                else_branch: Some(StmtOrBlock::Block(Block {
                    stmts: vec![Stmt::Return(Some(Box::new(else_call)))],
                    span: b.span,
                })),
                span: b.span,
            }));
        } else if let Some(ret) = pending_return {
            body_stmts.push(Stmt::Return(Some(path_box(ret, span))));
        }

        if i == 0 {
            out.push(Item::Function(Function {
                id: f.id,
                name: f.name,
                generics: f.generics.clone(),
                params: f.params.clone(),
                return_type: f.return_type.clone(),
                body: Block {
                    stmts: body_stmts,
                    span: f.body.span,
                },
                attributes: f.attributes.clone(),
                is_async: true,
                span: f.span,
            }));
        } else {
            // seg i params = orig(선언 타입 유지) ++ carried[i].
            // carried/await 슬롯은 실제 타입을 알 수 없으므로 동적 값
            // 타입 `List(Unit)`을 부여한다 — HIR lower가 이를 인터닝해
            // VTy::Value(박스 ptr)로 내리고, LLVM argbuf 프롤로그가
            // 박스 포인터를 그대로 복원한다(인터프리터/VM의 동적 값과
            // 동일 의미론).
            let dyn_ty = || Box::new(Type::List(Box::new(Type::Unit)));
            let mut params: Vec<Param> = f
                .params
                .iter()
                .map(|p| Param {
                    name: p.name,
                    ty: p.ty.clone(),
                    span: p.span,
                })
                .collect();
            for l in &carried[i] {
                params.push(Param {
                    name: *l,
                    ty: dyn_ty(),
                    span,
                });
            }
            out.push(Item::Function(Function {
                id: FunctionId(u32::MAX - i as u32),
                name: symbols.intern(&format!("__co_async_{fname}_{i}")),
                generics: Vec::new(),
                params,
                return_type: None,
                body: Block {
                    stmts: body_stmts,
                    span: f.body.span,
                },
                attributes: Vec::new(),
                is_async: false,
                span: f.span,
            }));
        }
    }
}
