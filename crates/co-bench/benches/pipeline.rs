//! Co lang 파이프라인 벤치마크 — 렉싱/파싱/트리 인터프리터/바이트코드 VM.
//!
//! 측정 대상은 "같은 프로그램을 각 단계가 얼마나 빨리 처리하느냐"다.
//! 프로그램은 출력 없는 순수 계산(재귀 fib) — 인터프리터는 print를
//! stdout에 직접 쓰고 VM은 버퍼에 쌓으므로, I/O가 끼면 단계 간 비교가
//! 무너진다. 실행: `cargo bench -p co-bench`.

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion};

/// 벤치 공통 프로그램 — 출력 없는 재귀 피보나치. tree/bytecode 백엔드가
/// 같은 소스를 같은 의미론으로 실행한다.
const FIB: &str = "\
fn fib(n: Int) -> Int {
    if n <= 1 {
        return n;
    }
    return fib(n - 1) + fib(n - 2);
}

fn main() -> Int {
    return fib(15);
}
";

/// 파싱 벤치용 넓은 소스 — 작은 함수 200개. 파서의 스케일 특성을 본다.
fn wide_source() -> String {
    let mut s = String::with_capacity(200 * 40);
    for i in 0..200 {
        s.push_str(&format!(
            "fn f{i}(a: Int) -> Int {{\n    return a + {i};\n}}\n\n"
        ));
    }
    s.push_str("fn main() -> Int {\n    return f0(1);\n}\n");
    s
}

/// 소스 → (Program, SymbolTable). 각 벤치가 동일한 입력을 쓰도록
/// 파이프라인(렉서→파서)을 그대로 통과시킨다.
fn parse(source: &str) -> (co_ast::Program, co_symbol::SymbolTable) {
    let profile = co_udl::LanguageProfile::english_rust();
    let (tokens, errors) = co_lexer::tokenize_lexed(source, co_source::FileId::new(0), &profile);
    assert!(errors.is_empty(), "bench lexer errors: {errors:?}");
    let mut symbols = co_symbol::SymbolTable::new();
    let tokens: Vec<co_parser::SpannedToken> = tokens
        .into_iter()
        .map(|t| {
            let span = t.span;
            let tok = t.to_token(&mut symbols);
            co_parser::SpannedToken {
                kind: tok.kind,
                text: tok.text,
                span,
            }
        })
        .collect();
    let parser = co_parser::Parser::with_config(co_parser::ParserConfig {
        block: co_parser::BlockKind::Brace,
        recover: true,
    });
    let program = parser
        .parse_program_spanned(tokens, &profile, &mut symbols)
        .unwrap_or_else(|e| panic!("bench parse failed: {e}"));
    (program, symbols)
}

fn bench_lex(c: &mut Criterion) {
    let mut g = c.benchmark_group("lex");
    g.throughput(criterion::Throughput::Bytes(FIB.len() as u64));
    g.bench_function("fib", |b| {
        b.iter(|| {
            let profile = co_udl::LanguageProfile::english_rust();
            let (tokens, errors) =
                co_lexer::tokenize_lexed(black_box(FIB), co_source::FileId::new(0), &profile);
            assert!(errors.is_empty());
            black_box(tokens.len())
        })
    });
    g.finish();
}

fn bench_parse(c: &mut Criterion) {
    let mut g = c.benchmark_group("parse");
    g.throughput(criterion::Throughput::Bytes(FIB.len() as u64));
    g.bench_function("fib", |b| {
        b.iter_batched(
            || FIB,
            |src| {
                let (program, _) = parse(src);
                black_box(program.items.len())
            },
            criterion::BatchSize::SmallInput,
        )
    });
    let wide = wide_source();
    g.throughput(criterion::Throughput::Bytes(wide.len() as u64));
    g.bench_function("wide_200fns", |b| {
        b.iter_batched(
            || wide.as_str(),
            |src| {
                let (program, _) = parse(src);
                black_box(program.items.len())
            },
            criterion::BatchSize::LargeInput,
        )
    });
    g.finish();
}

fn bench_interpret(c: &mut Criterion) {
    let (program, symbols) = parse(FIB);
    let mut g = c.benchmark_group("interpret");
    g.bench_function("fib15", |b| {
        b.iter(|| {
            let mut interp = co_interpreter::Interpreter::with_symbols(symbols.clone());
            let v = interp
                .run(black_box(&program))
                .unwrap_or_else(|e| panic!("interp failed: {e}"));
            black_box(v)
        })
    });
    g.finish();
}

fn bench_vm(c: &mut Criterion) {
    let (program, symbols) = parse(FIB);
    let mut g = c.benchmark_group("vm");
    g.bench_function("compile_fib15", |b| {
        b.iter(|| {
            let module = co_bytecode::compile_program(black_box(&program), &symbols)
                .unwrap_or_else(|e| panic!("compile failed: {e}"));
            black_box(module.functions.len())
        })
    });
    g.bench_function("run_fib15", |b| {
        b.iter_batched(
            || co_bytecode::compile_program(&program, &symbols).unwrap(),
            |module| {
                let mut vm = co_vm::Vm::new(&module);
                let v = vm.run().unwrap_or_else(|e| panic!("vm failed: {e}"));
                let _ = vm.take_output();
                black_box(v)
            },
            criterion::BatchSize::SmallInput,
        )
    });
    g.finish();
}

criterion_group!(benches, bench_lex, bench_parse, bench_interpret, bench_vm);
criterion_main!(benches);
