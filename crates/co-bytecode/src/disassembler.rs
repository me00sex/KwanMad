//! Human-readable bytecode disassembler.

use crate::chunk::inst_size_at;
use crate::const_pool::Constant;
use crate::module::Module;
use crate::opcode::Opcode;

/// Disassemble a whole module (all functions).
pub fn disassemble_module(module: &Module) -> String {
    let mut out = String::new();
    for (idx, proto) in module.functions.iter().enumerate() {
        out.push_str(&format!(
            "== fn {} (#{}, arity {}) ==\n",
            proto.name, idx, proto.arity
        ));
        disassemble_chunk(&proto.chunk, &module.pool, &mut out);
        out.push('\n');
    }
    out
}

/// Disassemble one chunk into `out`.
pub fn disassemble_chunk(
    chunk: &crate::chunk::Chunk,
    pool: &crate::const_pool::ConstPool,
    out: &mut String,
) {
    let bytes = chunk.bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let size = inst_size_at(bytes, pos).max(1);
        let op_byte = bytes[pos];
        let (op, text) = match Opcode::from_u8(op_byte) {
            Some(op) => (op, decode_operands(op, bytes, pos, pool)),
            None => {
                out.push_str(&format!("{:04}  <invalid opcode {op_byte:#04x}>\n", pos));
                pos += size;
                continue;
            }
        };
        out.push_str(&format!("{:04}  {:<14} {}\n", pos, op.name(), text));
        pos += size;
    }
}

fn decode_operands(
    op: Opcode,
    bytes: &[u8],
    pos: usize,
    pool: &crate::const_pool::ConstPool,
) -> String {
    let u16_at = |i: usize| -> u16 { u16::from_le_bytes([bytes[i], bytes[i + 1]]) };
    match op {
        Opcode::LoadConst => {
            let idx = u16_at(pos + 1);
            let preview = match pool.get(idx) {
                Some(Constant::Int(v)) => format!("; Int({v})"),
                Some(Constant::Float(v)) => format!("; Float({v})"),
                Some(Constant::Str(s)) => format!("; Str({s:?})"),
                Some(Constant::Char(c)) => format!("; Char({c:?})"),
                None => "; <bad const>".to_string(),
            };
            format!("{idx:<6} {preview}")
        }
        Opcode::LoadLocal
        | Opcode::StoreLocal
        | Opcode::StoreLocalOwned
        | Opcode::LoadGlobal
        | Opcode::DefineGlobal
        | Opcode::DefineGlobalOwned
        | Opcode::LoadUpvalue
        | Opcode::StoreUpvalue
        | Opcode::CloseUpvalue
        | Opcode::Jump
        | Opcode::JumpIfFalse
        | Opcode::Loop
        | Opcode::NewList
        | Opcode::NewMap
        | Opcode::NewTuple
        | Opcode::PushHandler
        | Opcode::RuntimeError => format!("{}", u16_at(pos + 1)),
        Opcode::Call => format!("{}", bytes[pos + 1]),
        Opcode::NewRange | Opcode::Print | Opcode::GetBuiltin => {
            format!("{}", bytes[pos + 1])
        }
        Opcode::MethodCall => {
            let name_idx = u16_at(pos + 1);
            let argc = bytes[pos + 3];
            let preview = match pool.get(name_idx) {
                Some(Constant::Str(s)) => s.clone(),
                _ => "<bad const>".to_string(),
            };
            format!("{name_idx:<6} ; {preview} argc={argc}")
        }
        Opcode::MakeClosure => {
            let func = u16_at(pos + 1);
            let count = bytes[pos + 3] as usize;
            let mut text = format!("fn={func} upvalues={count} [");
            for i in 0..count {
                let base = pos + 4 + i * 3;
                let kind = bytes[base];
                let index = u16_at(base + 1);
                if i > 0 {
                    text.push_str(", ");
                }
                text.push_str(&format!(
                    "{}({index})",
                    if kind == 1 { "local" } else { "upvalue" }
                ));
            }
            text.push(']');
            text
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::Chunk;
    use crate::const_pool::ConstPool;
    use crate::module::{FunctionProto, Module};
    use co_span::Span;

    #[test]
    fn disassemble_snapshot() {
        let mut chunk = Chunk::new();
        chunk.write_op(Opcode::LoadConst, Span::zero());
        chunk.write_u16(0, Span::zero());
        chunk.write_op(Opcode::Print, Span::zero());
        chunk.write_u8(1, Span::zero());
        chunk.write_op(Opcode::LoadNil, Span::zero());
        chunk.write_op(Opcode::Return, Span::zero());

        let mut pool = ConstPool::new();
        pool.add_str("hello");

        let mut module = Module::new();
        module.add_function(FunctionProto::new("main", 0), vec![], Span::zero());
        module.functions[0].chunk = chunk;
        let _ = &mut module.pool;

        let text = disassemble_module(&Module { pool, ..module });
        assert!(text.contains("== fn main"), "header missing:\n{text}");
        assert!(text.contains("load_const"), "op missing:\n{text}");
        assert!(
            text.contains("Str(\"hello\")"),
            "const preview missing:\n{text}"
        );
        assert!(text.contains("print"), "print missing:\n{text}");
        assert!(text.contains("return"), "return missing:\n{text}");
    }
}
