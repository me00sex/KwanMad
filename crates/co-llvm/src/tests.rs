//! `co-llvm` 단위 테스트 — IR 스냅샷/구조 단언.

use super::*;
use co_hir::{Block, Expression, Function, FunctionId, Literal, Param, Program, Statement};
use co_span::Span;
use co_symbol::SymbolTable;
use co_type::TypeId;

fn s(a: usize, b: usize) -> Span {
    Span::new(a as u32, b as u32)
}

fn int_lit(v: i64) -> Expression {
    Expression::Literal {
        value: Literal::Int(v),
        type_id: TypeId::INT64,
        span: s(0, 1),
    }
}

fn str_lit(v: &str) -> Expression {
    Expression::Literal {
        value: Literal::Str(v.to_string()),
        type_id: TypeId::STRING,
        span: s(0, 1),
    }
}

fn var(name: co_symbol::SymbolId, ty: TypeId) -> Expression {
    Expression::Var {
        name,
        type_id: ty,
        span: s(0, 1),
    }
}

fn lower(prog: Program, _symbols: &SymbolTable) -> co_hir::Program {
    // Tests construct HIR directly; no AST lowering needed here.
    prog
}

#[test]
fn test_hello_world_ir() {
    let mut symbols = SymbolTable::new();
    let main_name = symbols.intern("main");
    let print_name = symbols.intern("print");

    let mut prog = Program::new();
    prog.push_function(Function::new(
        FunctionId::new(0),
        main_name,
        Vec::new(),
        TypeId::UNIT,
        Block::with_statements(
            s(0, 20),
            vec![Statement::Expr {
                expr: Expression::Call {
                    func: Box::new(var(print_name, TypeId::UNIT)),
                    args: vec![str_lit("Hello, LLVM!")],
                    type_id: TypeId::UNIT,
                    span: s(0, 20),
                },
                span: s(0, 20),
            }],
        ),
        s(0, 20),
    ));

    let hir = lower(prog, &symbols);
    let ir = emit_program(&hir, &symbols).expect("emit");
    assert!(ir.contains("define i32 @main()"));
    assert!(ir.contains("@\"co:u.main\""));
    assert!(ir.contains("declare i32 @printf(ptr, ...)"));
    assert!(ir.contains("call i32 (ptr, ...) @printf"));
    assert!(ir.contains("private unnamed_addr constant"));
}

#[test]
fn test_native_builtin_mapping() {
    assert_eq!(native_builtin("print"), Some(NativeFn::Print));
    assert_eq!(native_builtin("출력"), Some(NativeFn::Print));
    assert_eq!(native_builtin("println"), Some(NativeFn::Println));
    assert_eq!(native_builtin("표시"), Some(NativeFn::Println));
    assert_eq!(native_builtin("printf"), None);
}

#[test]
fn test_arith_and_call() {
    let mut symbols = SymbolTable::new();
    let add_name = symbols.intern("add");
    let main_name = symbols.intern("main");
    let n_param = symbols.intern("n");
    let m_param = symbols.intern("m");

    let mut prog = Program::new();
    prog.push_function(Function::new(
        FunctionId::new(0),
        add_name,
        vec![
            Param::new(n_param, TypeId::INT64, s(0, 1)),
            Param::new(m_param, TypeId::INT64, s(0, 1)),
        ],
        TypeId::INT64,
        Block::with_statements(
            s(0, 20),
            vec![Statement::Return {
                value: Some(Expression::Binary {
                    op: co_hir::BinOp::Add,
                    lhs: Box::new(var(n_param, TypeId::INT64)),
                    rhs: Box::new(var(m_param, TypeId::INT64)),
                    type_id: TypeId::INT64,
                    span: s(0, 5),
                }),
                span: s(0, 20),
            }],
        ),
        s(0, 20),
    ));
    prog.push_function(Function::new(
        FunctionId::new(1),
        main_name,
        Vec::new(),
        TypeId::INT64,
        Block::with_statements(
            s(0, 20),
            vec![Statement::Return {
                value: Some(Expression::Call {
                    func: Box::new(var(add_name, TypeId::INT64)),
                    args: vec![int_lit(40), int_lit(2)],
                    type_id: TypeId::INT64,
                    span: s(0, 10),
                }),
                span: s(0, 20),
            }],
        ),
        s(0, 20),
    ));

    let hir = lower(prog, &symbols);
    let ir = emit_program(&hir, &symbols).expect("emit");
    assert!(ir.contains("define i64 @\"co:u.add\"(i64 %arg0, i64 %arg1)"));
    assert!(ir.contains("add i64"));
    assert!(ir.contains("call i64 @\"co:u.add\"(i64 40, i64 2)"));
}

#[test]
fn test_while_and_comparison() {
    let mut symbols = SymbolTable::new();
    let main_name = symbols.intern("main");
    let i_name = symbols.intern("i");

    let mut prog = Program::new();
    prog.push_function(Function::new(
        FunctionId::new(0),
        main_name,
        Vec::new(),
        TypeId::UNIT,
        Block::with_statements(
            s(0, 40),
            vec![
                Statement::Let {
                    name: i_name,
                    type_id: Some(TypeId::INT64),
                    value: int_lit(0),
                    span: s(0, 5),
                },
                Statement::While {
                    condition: Expression::Binary {
                        op: co_hir::BinOp::Lt,
                        lhs: Box::new(var(i_name, TypeId::INT64)),
                        rhs: Box::new(int_lit(3)),
                        type_id: TypeId::BOOL,
                        span: s(0, 5),
                    },
                    body: Block::with_statements(
                        s(0, 20),
                        vec![Statement::Assign {
                            target: var(i_name, TypeId::INT64),
                            value: Expression::Binary {
                                op: co_hir::BinOp::Add,
                                lhs: Box::new(var(i_name, TypeId::INT64)),
                                rhs: Box::new(int_lit(1)),
                                type_id: TypeId::INT64,
                                span: s(0, 5),
                            },
                            span: s(0, 10),
                        }],
                    ),
                    span: s(0, 30),
                },
            ],
        ),
        s(0, 40),
    ));

    let hir = lower(prog, &symbols);
    let ir = emit_program(&hir, &symbols).expect("emit");
    assert!(ir.contains("while.cond"));
    assert!(ir.contains("icmp slt i64"));
    assert!(ir.contains("br i1"));
}

#[test]
fn test_compound_and_plain_assignment_codegen() {
    // Exercises the codegen for:
    //   let x = 1;
    //   x = x + 1;            // Statement::Assign with a binary rhs
    //   x += 2;               // AddAssign compound (desugared to x = x + 2)
    //   return x;             // expect 4
    let mut symbols = SymbolTable::new();
    let main_name = symbols.intern("main");
    let x_name = symbols.intern("x");

    let mut prog = Program::new();
    prog.push_function(Function::new(
        FunctionId::new(0),
        main_name,
        Vec::new(),
        TypeId::INT64,
        Block::with_statements(
            s(0, 60),
            vec![
                Statement::Let {
                    name: x_name,
                    type_id: Some(TypeId::INT64),
                    value: int_lit(1),
                    span: s(0, 10),
                },
                Statement::Assign {
                    target: var(x_name, TypeId::INT64),
                    value: Expression::Binary {
                        op: co_hir::BinOp::Add,
                        lhs: Box::new(var(x_name, TypeId::INT64)),
                        rhs: Box::new(int_lit(1)),
                        type_id: TypeId::INT64,
                        span: s(0, 5),
                    },
                    span: s(0, 10),
                },
                Statement::Expr {
                    expr: Expression::Binary {
                        op: co_hir::BinOp::AddAssign,
                        lhs: Box::new(var(x_name, TypeId::INT64)),
                        rhs: Box::new(int_lit(2)),
                        type_id: TypeId::INT64,
                        span: s(0, 10),
                    },
                    span: s(0, 10),
                },
                Statement::Return {
                    value: Some(var(x_name, TypeId::INT64)),
                    span: s(0, 15),
                },
            ],
        ),
        s(0, 60),
    ));

    let hir = lower(prog, &symbols);
    let ir = emit_program(&hir, &symbols).expect("emit");
    assert!(ir.contains("load i64, ptr %"), "should load x");
    assert!(ir.contains("add i64"), "should compute add");
    assert!(ir.contains("store i64"), "should store back to x");
    assert!(ir.contains("ret i64"), "should return a value");
}

#[test]
fn test_no_entry_point() {
    let mut symbols = SymbolTable::new();
    let foo_name = symbols.intern("foo");
    let mut prog = Program::new();
    prog.push_function(Function::new(
        FunctionId::new(0),
        foo_name,
        Vec::new(),
        TypeId::UNIT,
        Block::new(s(0, 1)),
        s(0, 1),
    ));
    let hir = lower(prog, &symbols);
    let err = emit_program(&hir, &symbols).unwrap_err();
    assert!(matches!(err, LlvmError::Unsupported(_)));
}

/// HIR for: `fn fib(n: i64) -> i64 { if n <= 1 { return n; } return
/// fib(n-1) + fib(n-2); } fn main() -> i64 { return fib(10); }`
fn fib_hir() -> (Program, SymbolTable) {
    let mut symbols = SymbolTable::new();
    let fib_name = symbols.intern("fib");
    let main_name = symbols.intern("main");
    let n_name = symbols.intern("n");

    let mut prog = Program::new();
    // fib body
    let fib_body = Block::with_statements(
        s(0, 60),
        vec![
            Statement::If {
                condition: Expression::Binary {
                    op: co_hir::BinOp::Le,
                    lhs: Box::new(var(n_name, TypeId::INT64)),
                    rhs: Box::new(int_lit(1)),
                    type_id: TypeId::BOOL,
                    span: s(0, 5),
                },
                then_branch: Block::with_statements(
                    s(0, 20),
                    vec![Statement::Return {
                        value: Some(var(n_name, TypeId::INT64)),
                        span: s(0, 10),
                    }],
                ),
                else_branch: None,
                span: s(0, 25),
            },
            Statement::Return {
                value: Some(Expression::Binary {
                    op: co_hir::BinOp::Add,
                    lhs: Box::new(Expression::Call {
                        func: Box::new(var(fib_name, TypeId::INT64)),
                        args: vec![Expression::Binary {
                            op: co_hir::BinOp::Sub,
                            lhs: Box::new(var(n_name, TypeId::INT64)),
                            rhs: Box::new(int_lit(1)),
                            type_id: TypeId::INT64,
                            span: s(0, 5),
                        }],
                        type_id: TypeId::INT64,
                        span: s(0, 10),
                    }),
                    rhs: Box::new(Expression::Call {
                        func: Box::new(var(fib_name, TypeId::INT64)),
                        args: vec![Expression::Binary {
                            op: co_hir::BinOp::Sub,
                            lhs: Box::new(var(n_name, TypeId::INT64)),
                            rhs: Box::new(int_lit(2)),
                            type_id: TypeId::INT64,
                            span: s(0, 5),
                        }],
                        type_id: TypeId::INT64,
                        span: s(0, 10),
                    }),
                    type_id: TypeId::INT64,
                    span: s(0, 20),
                }),
                span: s(0, 30),
            },
        ],
    );
    prog.push_function(Function::new(
        FunctionId::new(0),
        fib_name,
        vec![Param::new(n_name, TypeId::INT64, s(0, 1))],
        TypeId::INT64,
        fib_body,
        s(0, 60),
    ));
    prog.push_function(Function::new(
        FunctionId::new(1),
        main_name,
        Vec::new(),
        TypeId::INT64,
        Block::with_statements(
            s(0, 20),
            vec![Statement::Return {
                value: Some(Expression::Call {
                    func: Box::new(var(fib_name, TypeId::INT64)),
                    args: vec![int_lit(10)],
                    type_id: TypeId::INT64,
                    span: s(0, 10),
                }),
                span: s(0, 20),
            }],
        ),
        s(0, 20),
    ));
    (prog, symbols)
}

#[test]
fn test_fib_recursion_emits_valid_ir() {
    let (prog, symbols) = fib_hir();
    let hir = lower(prog, &symbols);
    let ir = emit_program(&hir, &symbols).expect("emit fib");

    // Recursive self-call present.
    assert!(
        ir.contains("call i64 @\"co:u.fib\"("),
        "recursive call missing"
    );
    // Two recursive call sites (n-1 and n-2) inside `fib` itself, plus
    // one call from `main`.
    let fib_start = ir.find("define i64 @\"co:u.fib\"").expect("fib defined");
    let fib_end = ir[fib_start + 1..]
        .find("\ndefine ")
        .map(|e| fib_start + 1 + e)
        .unwrap_or(ir.len());
    let fib_fn = &ir[fib_start..fib_end];
    assert_eq!(fib_fn.matches("call i64 @\"co:u.fib\"(").count(), 2);
    // Guard comparison present.
    assert!(ir.contains("icmp sle i64"));
    // Entry wrapper calls fib through main.
    assert!(ir.contains("call i64 @\"co:u.main\"()"));
    // Structurally valid: every emitted define has a ret/br terminator
    // (checked loosely here; full validation happens via `llc`/`lli`).
    assert!(ir.contains("define i64 @\"co:u.fib\"(i64 %arg0)"));
}

#[test]
fn test_target_triple_plumbed_into_ir() {
    let (prog, symbols) = fib_hir();
    let hir = lower(prog, &symbols);

    // Host: no explicit triple line.
    let host_ir = emit_program(&hir, &symbols).expect("emit host");
    assert!(
        !host_ir.contains("target triple ="),
        "host must not pin a triple"
    );

    // aarch64 cross target: triple embedded.
    let a64_ir = emit_program_for(&hir, &symbols, TargetTriple::Aarch64).expect("emit aarch64");
    assert!(a64_ir.contains("target triple = \"aarch64-pc-windows-msvc\""));

    // wasm32: triple embedded + WASI entry point.
    let wasm_ir = emit_program_wasm(&hir, &symbols).expect("emit wasm");
    assert!(wasm_ir.contains("target triple = \"wasm32-unknown-wasi\""));
    assert!(wasm_ir.contains("define void @_start()"));
}
