//! Co lang Bytecode
//!
//! Opcode definitions (51 opcodes), instruction encoding (1-byte opcode +
//! `u16`/`u8` operands), constant pool, AST→bytecode compiler, and
//! disassembler. Implemented per CO_Lang_제작계획.md §4.2 Step 2.5.1.
//!
//! Encoding rules (see [`chunk`]):
//! - opcodes are single bytes ([`Opcode`])
//! - `u16` operands are little-endian
//! - jump offsets are relative to the byte after the operand
//! - every instruction carries its source [`co_span::Span`]

pub mod chunk;
pub mod compile;
pub mod compile_mir;
pub mod const_pool;
pub mod disassembler;
pub mod module;
pub mod opcode;

pub use chunk::Chunk;
pub use compile::{compile_program, compile_program_with_aliases, CompileError};
pub use compile_mir::compile_mir_program;
pub use const_pool::{ConstPool, Constant};
pub use disassembler::{disassemble_chunk, disassemble_module};
pub use module::{FunctionProto, Module, UpvalueDesc};
pub use opcode::Opcode;

#[cfg(test)]
mod tests {
    use super::*;
    use co_source::FileId;
    use co_symbol::SymbolTable;
    use co_udl::LanguageProfile;

    /// Parse + compile Co source (English Rust profile) for tests.
    pub(crate) fn compile_source(src: &str) -> Result<Module, String> {
        let profile = LanguageProfile::english_rust();
        let mut symbols = SymbolTable::new();
        let (tokens, errs) = co_lexer::tokenize(src, FileId::new(0), &profile, &mut symbols);
        assert!(errs.is_empty(), "lexer errors: {errs:?}");
        let parser = co_parser::Parser::with_config(co_parser::ParserConfig {
            block: co_parser::BlockKind::Brace,
            recover: false,
        });
        let program = parser
            .parse_program(&tokens, &profile, &mut symbols)
            .map_err(|e| format!("parse error: {e:?}"))?;
        compile_program(&program, &symbols).map_err(|e| format!("compile error: {e}"))
    }

    #[test]
    fn compile_simple_script() {
        let module = compile_source("fn main() { let x = 2; if x > 1 { println(x + 3); } }")
            .expect("compiles");
        assert_eq!(module.functions[0].name, "<main>");
        let text = disassemble_module(&module);
        assert!(text.contains("load_const"), "{text}");
        assert!(text.contains("call"), "{text}");
    }

    #[test]
    fn compile_recursive_fib() {
        let src = "fn fib(n) { if n < 2 { return n; } return fib(n - 1) + fib(n - 2); }";
        let module = compile_source(src).expect("compiles");
        let fib = module
            .functions
            .iter()
            .position(|f| f.name == "fib")
            .expect("fib registered");
        assert_eq!(module.functions[fib].arity, 1);
        let text = disassemble_module(&module);
        assert!(
            text.contains("make_closure"),
            "calls compile to closures:\n{text}"
        );
        assert!(text.contains("call"), "{text}");
    }

    #[test]
    fn entry_calls_main() {
        let src = "fn main() { println(\"hi\"); }";
        let module = compile_source(src).expect("compiles");
        let text = disassemble_module(&module);
        // Script tail-calls main.
        assert!(text.contains("make_closure"), "{text}");
        assert!(text.contains("call"), "{text}");
    }

    #[test]
    fn match_compiles() {
        let src = "fn main() { let x = 2; match x { 1 => println(\"one\"); 2 => println(\"two\"); _ => println(\"other\") } }";
        let module = compile_source(src).expect("compiles");
        let text = disassemble_module(&module);
        assert!(text.contains("throw"), "unmatched arm fallback:\n{text}");
    }

    #[test]
    fn method_call_lowers_to_methodcall() {
        // `a.len()`은 파서에서 Call{func: Field}로 내려오고, 컴파일러는
        // 이를 MethodCall 명령으로 하강한다(T2.3 — 이전에는 map-style
        // 인덱스 하강으로 런타임에서 문자열을 "호출"하려 했다).
        let module =
            compile_source("fn main() { let a = [1, 2]; let _ = a.len(); }").expect("compiles");
        let text = disassemble_module(&module);
        assert!(text.contains("method_call"), "{text}");
    }
}
