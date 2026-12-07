//! Instruction chunk: encoded bytecode stream + span table.
//!
//! Encoding rules:
//! - 1 byte opcode
//! - operands are `u16` little-endian, or `u8` where documented on [`Opcode`]
//! - jump offsets are relative to the byte position *after* the operand
//! - every instruction records its source [`Span`] for runtime diagnostics

use co_span::Span;

use crate::opcode::Opcode;

/// A compiled, executable bytecode unit (one function body).
#[derive(Default, Debug, Clone)]
pub struct Chunk {
    bytes: Vec<u8>,
    /// One span per instruction (parallel to `inst_offsets`).
    spans: Vec<Span>,
    /// Byte offset of each instruction start (for pretty diagnostics).
    inst_offsets: Vec<usize>,
}

impl Chunk {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn len_bytes(&self) -> usize {
        self.bytes.len()
    }

    /// Append a raw instruction (opcode already encoded).
    pub fn write_byte(&mut self, byte: u8, span: Span) {
        // First byte of a new instruction records span+offset.
        if self.last_inst_complete() {
            self.inst_offsets.push(self.bytes.len());
            self.spans.push(span);
        }
        self.bytes.push(byte);
    }

    /// Append an opcode.
    pub fn write_op(&mut self, op: Opcode, span: Span) {
        self.write_byte(op as u8, span);
    }

    /// Append a `u16` operand (little-endian).
    pub fn write_u16(&mut self, v: u16, span: Span) {
        self.write_byte((v & 0xff) as u8, span);
        self.write_byte((v >> 8) as u8, span);
    }

    /// Append a `u8` operand.
    pub fn write_u8(&mut self, v: u8, span: Span) {
        self.write_byte(v, span);
    }

    /// Patch a previously written `u16` operand at `at` (position of its low
    /// byte) with `v`.
    pub fn patch_u16(&mut self, at: usize, v: u16) {
        self.bytes[at] = (v & 0xff) as u8;
        self.bytes[at + 1] = (v >> 8) as u8;
    }

    /// Current write position (used for backpatching jumps).
    pub fn current_offset(&self) -> usize {
        self.bytes.len()
    }

    /// Position where a jump operand will be written next (for patching).
    pub fn next_operand_pos(&self) -> usize {
        self.bytes.len()
    }

    /// Byte offset of the instruction containing `offset`.
    pub fn instruction_index_at(&self, offset: usize) -> Option<usize> {
        self.inst_offsets.iter().rposition(|&o| o <= offset)
    }

    /// Span of the instruction at byte `offset`.
    pub fn span_at(&self, offset: usize) -> Span {
        match self.instruction_index_at(offset) {
            Some(i) => self.spans[i],
            None => Span::zero(),
        }
    }

    /// Iterate `(instruction offset, opcode, operand positions)` — used by
    /// the disassembler and the VM's decoder.
    pub fn instructions(&self) -> impl Iterator<Item = Instruction<'_>> {
        InstructionIter {
            bytes: &self.bytes,
            offsets: &self.inst_offsets,
            pos: 0,
            idx: 0,
        }
    }

    fn last_inst_complete(&self) -> bool {
        // An instruction is "complete" when the byte count matches the sum
        // of expected sizes; we track this implicitly by recomputing from
        // the last instruction start. Simplest robust approach: decode the
        // last instruction and see whether its size covers the tail.
        match self.inst_offsets.last() {
            None => true,
            Some(&start) => {
                let size = inst_size_at(&self.bytes, start);
                start + size <= self.bytes.len()
            }
        }
    }
}

/// Decoded operand layout for one instruction.
#[derive(Clone, Copy, Debug)]
pub struct Instruction<'a> {
    pub offset: usize,
    pub opcode: Opcode,
    bytes: &'a [u8],
}

impl<'a> Instruction<'a> {
    /// First `u16` operand.
    pub fn a16(&self) -> u16 {
        u16::from_le_bytes([self.bytes[1], self.bytes[2]])
    }

    /// `u8` operand directly after the opcode.
    pub fn a8(&self) -> u8 {
        self.bytes[1]
    }

    /// Raw operand bytes (excluding opcode).
    pub fn operand_bytes(&self) -> &'a [u8] {
        &self.bytes[1..]
    }
}

/// Total encoded size (opcode + operands) of the instruction at `start`.
/// Returns the remaining tail when decoding runs off the end (defensive).
pub fn inst_size_at(bytes: &[u8], start: usize) -> usize {
    let Some(&op_byte) = bytes.get(start) else {
        return bytes.len() - start;
    };
    let Some(op) = Opcode::from_u8(op_byte) else {
        return 1;
    };
    let operands = match op {
        Opcode::Nop
        | Opcode::Pop
        | Opcode::Dup
        | Opcode::Add
        | Opcode::Sub
        | Opcode::Mul
        | Opcode::Div
        | Opcode::Rem
        | Opcode::Eq
        | Opcode::Ne
        | Opcode::Lt
        | Opcode::Le
        | Opcode::Gt
        | Opcode::Ge
        | Opcode::BitAnd
        | Opcode::BitOr
        | Opcode::BitXor
        | Opcode::Shl
        | Opcode::Shr
        | Opcode::Neg
        | Opcode::Not
        | Opcode::BitNot
        | Opcode::Return
        | Opcode::GetIndex
        | Opcode::IterGet
        | Opcode::SetIndex
        | Opcode::Concat
        | Opcode::Throw
        | Opcode::PopHandler
        | Opcode::LoadNil
        | Opcode::LoadTrue
        | Opcode::LoadFalse
        | Opcode::Clone
        | Opcode::IterLen
        | Opcode::IsTuple
        | Opcode::GetField
        | Opcode::ToInt
        | Opcode::IsChannel
        | Opcode::ChanIterNext => 0,

        Opcode::LoadConst
        | Opcode::LoadLocal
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
        | Opcode::RuntimeError => 2,

        Opcode::Call | Opcode::NewRange | Opcode::Print | Opcode::GetBuiltin => 1,

        Opcode::MethodCall | Opcode::MethodCallRV => 3, // u16 name idx + u8 argc

        Opcode::CheckVariant => 5, // u16 slot + u16 variant name + u8 arity

        Opcode::MakeStruct => {
            // 피연산자만: u16 type idx + u8 count + count*u16 field names
            if bytes.len() < start + 4 {
                return bytes.len() - start;
            }
            let count = bytes[start + 3] as usize;
            3 + count * 2
        }

        Opcode::NewEnumType => {
            // 피연산자만: u16 type idx + u8 count + count*(u16 name + u8 arity)
            if bytes.len() < start + 4 {
                return bytes.len() - start;
            }
            let count = bytes[start + 3] as usize;
            3 + count * 3
        }

        Opcode::MakeClosure => {
            // u16 func idx + u8 count + count*3 bytes
            if bytes.len() < start + 4 {
                return bytes.len() - start;
            }
            let count = bytes[start + 3] as usize;
            3 + count * 3
        }
    };
    1 + operands
}

struct InstructionIter<'a> {
    bytes: &'a [u8],
    offsets: &'a [usize],
    pos: usize,
    idx: usize,
}

impl<'a> Iterator for InstructionIter<'a> {
    type Item = Instruction<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos >= self.bytes.len() {
            return None;
        }
        let size = inst_size_at(self.bytes, self.pos);
        let size = size.max(1);
        let inst = Instruction {
            offset: self.pos,
            opcode: Opcode::from_u8(self.bytes[self.pos])?,
            bytes: &self.bytes[self.pos..(self.pos + size).min(self.bytes.len())],
        };
        // Track canonical offsets when they align (they should).
        if self.idx < self.offsets.len() && self.offsets[self.idx] == self.pos {
            self.idx += 1;
        }
        self.pos += size;
        Some(inst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_and_read_simple() {
        let mut c = Chunk::new();
        c.write_op(Opcode::LoadConst, Span::zero());
        c.write_u16(7, Span::zero());
        c.write_op(Opcode::Return, Span::zero());
        assert_eq!(
            c.bytes(),
            &[Opcode::LoadConst as u8, 7, 0, Opcode::Return as u8]
        );
        let insts: Vec<_> = c.instructions().collect();
        assert_eq!(insts.len(), 2);
        assert_eq!(insts[0].opcode, Opcode::LoadConst);
        assert_eq!(insts[0].a16(), 7);
        assert_eq!(insts[1].opcode, Opcode::Return);
    }

    #[test]
    fn patch_u16() {
        let mut c = Chunk::new();
        c.write_op(Opcode::Jump, Span::zero());
        let at = c.next_operand_pos();
        c.write_u16(0, Span::zero());
        c.patch_u16(at, 1234);
        assert_eq!(c.bytes(), &[Opcode::Jump as u8, 0xd2, 0x04]);
    }

    #[test]
    fn span_tracking() {
        let mut c = Chunk::new();
        c.write_op(Opcode::Add, Span::new(10, 12));
        c.write_op(Opcode::Return, Span::new(20, 22));
        assert_eq!(c.span_at(0), Span::new(10, 12));
        assert_eq!(c.span_at(1), Span::new(20, 22));
    }

    #[test]
    fn make_closure_size() {
        let mut c = Chunk::new();
        c.write_op(Opcode::MakeClosure, Span::zero());
        c.write_u16(3, Span::zero()); // func index
        c.write_u8(2, Span::zero()); // upvalue count
        c.write_u8(1, Span::zero()); // kind: local
        c.write_u16(9, Span::zero()); // slot
        c.write_u8(0, Span::zero()); // kind: upvalue
        c.write_u16(4, Span::zero()); // upvalue idx
        assert_eq!(c.bytes().len(), 1 + 2 + 1 + 2 * 3);
        let insts: Vec<_> = c.instructions().collect();
        assert_eq!(insts.len(), 1);
        assert_eq!(insts[0].opcode, Opcode::MakeClosure);
    }
}
