//! Bytecode opcodes.
//!
//! Encoding: 1 byte opcode + fixed operands (`u16` little-endian for
//! indices/offsets/counts, `u8` for small values) as documented per variant.
//! Jump offsets are relative to the byte position *after* the operand.

/// Every bytecode operation supported by the Co lang VM.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Opcode {
    /// No operation.
    Nop = 0,
    /// Pop and discard the top stack value.
    Pop = 1,
    /// Duplicate the top stack value.
    Dup = 2,
    /// Push a constant. Operand: `u16` constant index.
    LoadConst = 3,
    /// Push a local. Operand: `u16` slot (relative to frame base).
    LoadLocal = 4,
    /// Store top of stack into a local (pops). Operand: `u16` slot.
    StoreLocal = 5,
    /// Push a global. Operand: `u16` name constant index.
    LoadGlobal = 6,
    /// Define a global from top of stack (pops). Operand: `u16` name const idx.
    DefineGlobal = 7,
    /// Push an upvalue. Operand: `u16` upvalue index.
    LoadUpvalue = 8,
    /// Store top of stack into an upvalue (pops). Operand: `u16` upvalue index.
    StoreUpvalue = 9,
    /// Create a closure. Operands: `u16` function index, `u8` upvalue count,
    /// then count × (`u8` kind (1 = enclosing local slot, 0 = enclosing
    /// upvalue index), `u16` index).
    MakeClosure = 10,
    /// Close upvalues pointing at a slot. Operand: `u16` slot (frame-relative).
    CloseUpvalue = 11,
    /// Push `Nil`.
    LoadNil = 12,
    /// Push `true`.
    LoadTrue = 13,
    /// Push `false`.
    LoadFalse = 14,
    /// `a + b` (numbers; strings concatenate via `Concat`).
    Add = 15,
    /// `a - b`
    Sub = 16,
    /// `a * b`
    Mul = 17,
    /// `a / b` (integer division for ints, float division otherwise)
    Div = 18,
    /// `a % b`
    Rem = 19,
    /// `a == b` (deep structural equality)
    Eq = 20,
    /// `a != b`
    Ne = 21,
    /// `a < b`
    Lt = 22,
    /// `a <= b`
    Le = 23,
    /// `a > b`
    Gt = 24,
    /// `a >= b`
    Ge = 25,
    /// `a & b` (ints; also logical AND for bools)
    BitAnd = 26,
    /// `a | b` (ints; also logical OR for bools)
    BitOr = 27,
    /// `a ^ b`
    BitXor = 28,
    /// `a << b`
    Shl = 29,
    /// `a >> b`
    Shr = 30,
    /// `-a`
    Neg = 31,
    /// `!a` (logical not)
    Not = 32,
    /// `~a` (bitwise not, ints)
    BitNot = 33,
    /// Jump forward. Operand: `u16` offset from end of operand.
    Jump = 34,
    /// Pop and jump forward if falsy. Operand: `u16` offset from end of operand.
    JumpIfFalse = 35,
    /// Jump backward (loops). Operand: `u16` offset back from end of operand.
    Loop = 36,
    /// Call. Operand: `u8` argument count. Stack: `[callee, arg0..argN]`.
    Call = 37,
    /// Return from current frame (pops result).
    Return = 38,
    /// Build a list. Operand: `u16` element count.
    NewList = 39,
    /// Build a map. Operand: `u16` key-value pair count.
    NewMap = 40,
    /// Build a tuple. Operand: `u16` element count.
    NewTuple = 41,
    /// Build a range. Operand: `u8` inclusive flag. Stack: `[lo, hi]`.
    NewRange = 42,
    /// `a[i]` — index into list/str/tuple/range or key lookup in map.
    GetIndex = 43,
    /// `a[i] = v` — stack: `[obj, idx, value]`.
    SetIndex = 44,
    /// Print top of stack (pops). Operand: `u8` newline flag.
    Print = 45,
    /// Push a builtin function value. Operand: `u8` builtin id.
    GetBuiltin = 46,
    /// Install an exception handler. Operand: `u16` catch offset (forward,
    /// from end of operand). The caught value is pushed before control
    /// transfers to the catch address.
    PushHandler = 47,
    /// Remove the most recently installed exception handler.
    PopHandler = 48,
    /// Throw the top of stack as an exception (pops).
    Throw = 49,
    /// String concatenation (`Str + Str`).
    Concat = 50,
    /// Method call. Operands: `u16` method-name constant index, `u8` arg count.
    /// Stack: `[receiver, arg0..argN-1]` — receiver stays until the VM
    /// consumes it; the result replaces the whole group.
    MethodCall = 51,
    /// Build an enum type: a map of variant name → constructor.
    /// Operands: `u16` type-name constant index, `u8` variant count, then
    /// count × (`u16` variant-name index, `u8` arity). Pushes the type map.
    NewEnumType = 52,
    /// Enum variant pattern check. Operands: `u16` slot (frame-relative
    /// scrutinee), `u16` variant-name index, `u8` expected field count.
    /// Pushes `true` when the value is an enum variant with that name and
    /// field count; `false` otherwise (including non-enum values).
    CheckVariant = 53,
    /// Build a struct value. Operands: `u16` type-name constant index,
    /// `u8` field count, then count × (`u16` field-name index).
    /// Stack: `[v0..vN-1]` in field order — values are popped, the struct
    /// is pushed.
    MakeStruct = 54,
    /// For-loop iteration index — `GetIndex`와 동일하지만 Map에 대해
    /// 인터프리터 `iter_to_vec` 의미론(삽입 순서의 (k,v) 튜플 열거)을
    /// 적용한다. 명시적 `m[0]` 인덱싱은 여전히 `GetIndex`(키 오류)를
    /// 타므로 두 경로의 의미론이 분리된다.
    IterGet = 55,
    /// 스택 최상단 값을 깊은 복제(`co-vm`의 clone_value)로 교체한다.
    /// 비-Path 수신자의 변형 메서드 호출에서 rvalue 의미론을 구현한다 —
    /// `xs[0].push(1)`은 인덱스 결과의 사본을 변형해 원본 `xs`에 영향이
    /// 없게 한다(인터프리터의 "Path가 아닌 수신자는 변형 메서드 미적용"
    /// 규약과 동일). 오퍼랜드 없음.
    Clone = 56,
    /// for-in 전용 길이 — `len()` 빌트인과 달리 Range를 허용한다
    /// (`length_of` 의미론). 사용자 `len(range)`는 인터프리터/LLVM과
    /// 같이 명시 오류여야 하므로 내부 순회 길이 조회를 이 opcode로
    /// 분리한다. 스택: `[iterable]` → `[len]`. 오퍼랜드 없음.
    IterLen = 57,
    /// 스택 최상단이 튜플 값인지 검사해 bool을 푸시한다(pop value →
    /// push bool). match의 튜플 패턴(Pat::Tuple)은 인터프리터처럼
    /// `Value::Tuple`만 매칭해야 하는데, len 검사만으로는 같은 길이의
    /// 리스트가 오매칭됐다 — 타입 게이트로 분리한다.
    IsTuple = 58,
    /// `a.b` 필드 접근 — `GetIndex`와 달리 enum variant의 숫자 필드
    /// (`e.0`)를 허용한다. 인터프리터 eval_field/eval_index 구분과 동일:
    /// `e[0]`/`e["0"]` 인덱스 문법은 GetIndex로 내려가 enum에서 오류가
    /// 된다. 스택: `[obj, Str key]` → `[value]`.
    GetField = 59,
    /// `MethodCall`의 rvalue 수신자 변형 — 비-Path 수신자(`xs[0]`,
    /// `f()`, `{"k":v}` 리터럴 등)의 메서드 호출. 인터프리터는
    /// try_mutating_method가 단일 세그먼트 Path에만 적용되므로
    /// rvalue에서는 push/append가 새 리스트를 반환하고 pop/insert/
    /// remove는 메서드 없음 오류가 된다. 오퍼랜드/스택 규약은
    /// `MethodCall`과 동일.
    MethodCallRV = 60,
    /// 런타임 오류 발생 — u16 상수 인덱스가 오류 메시지 문자열을
    /// 가리킨다. 컴파일 타임에만 알 수 있는 오류(미정의 이름 등)를
    /// 인터프리터의 런타임 오류와 동일하게 catch 가능하게 만들기
    /// 위해 사용한다(예: rvalue 인덱스/필드 대입 대상).
    RuntimeError = 61,
    /// `to_int` 의미론 변환 — 스택 최상단 Value를 Int/Float(절단·
    /// 포화)/Char/Bool → i64 Int로 바꾼다. 인터프리터 Value::to_int과
    /// 동일하며, range 패턴(`match v { lo..hi }`)의 scrutinee/경계
    /// 변환에 사용한다 — 원시 비교 op는 Bool/Char를 거부해 인터프리터와
    /// 발산했다. 나머지 타입은 명시 런타임 오류. 오퍼랜드 없음.
    ToInt = 62,
    /// 스택 최상단이 채널 값(`Value::Channel`)인지 검사해 bool을
    /// 푸시한다(pop value → push bool). `for x in <expr>`의 채널 순회
    /// 경로 분기에 사용한다 — iterable 타입은 컴파일 타임에 알 수
    /// 없어 런타임 디스패치가 필요하다. 오퍼랜드 없음.
    IsChannel = 63,
    /// `ChanIterNext` — 채널 for-in 전용 블로킹 수신 — `await recv(ch)`의 채널 대기
    /// 의미론(큐 선두 pop, 닫힘+빈 큐면 종료, 그 외 태스크 round-robin
    /// 구동, 진전 없으면 데드락 오류)을 따른다. 스택: `[channel]` →
    /// `[value, has_next]` — has_next가 최상단이라 JumpIfFalse로
    /// 바로 분기할 수 있다. value는 has_next=false일 때 Nil 플레이스
    /// 홀더(호출부가 Pop으로 폐기). 오퍼랜드 없음.
    ChanIterNext = 64,
    /// Push a local without the defensive deep copy. Operand: `u16` slot.
    /// Only emitted when the compiler proved the value is freshly allocated
    /// (constructor literal, call result, concatenation) and therefore has no
    /// other binding that could observe a later mutation.
    StoreLocalOwned = 65,
    /// Define a global without the defensive deep copy. Operand: `u16` name
    /// constant index. Same freshness contract as `StoreLocalOwned`.
    DefineGlobalOwned = 66,
}

impl Opcode {
    /// Decode an opcode from its byte representation.
    pub fn from_u8(byte: u8) -> Option<Self> {
        if byte > Self::DefineGlobalOwned as u8 {
            return None;
        }
        // SAFETY-free: the enum is repr(u8) with contiguous discriminants 0..=66.
        Some(match byte {
            0 => Self::Nop,
            1 => Self::Pop,
            2 => Self::Dup,
            3 => Self::LoadConst,
            4 => Self::LoadLocal,
            5 => Self::StoreLocal,
            6 => Self::LoadGlobal,
            7 => Self::DefineGlobal,
            8 => Self::LoadUpvalue,
            9 => Self::StoreUpvalue,
            10 => Self::MakeClosure,
            11 => Self::CloseUpvalue,
            12 => Self::LoadNil,
            13 => Self::LoadTrue,
            14 => Self::LoadFalse,
            15 => Self::Add,
            16 => Self::Sub,
            17 => Self::Mul,
            18 => Self::Div,
            19 => Self::Rem,
            20 => Self::Eq,
            21 => Self::Ne,
            22 => Self::Lt,
            23 => Self::Le,
            24 => Self::Gt,
            25 => Self::Ge,
            26 => Self::BitAnd,
            27 => Self::BitOr,
            28 => Self::BitXor,
            29 => Self::Shl,
            30 => Self::Shr,
            31 => Self::Neg,
            32 => Self::Not,
            33 => Self::BitNot,
            34 => Self::Jump,
            35 => Self::JumpIfFalse,
            36 => Self::Loop,
            37 => Self::Call,
            38 => Self::Return,
            39 => Self::NewList,
            40 => Self::NewMap,
            41 => Self::NewTuple,
            42 => Self::NewRange,
            43 => Self::GetIndex,
            44 => Self::SetIndex,
            45 => Self::Print,
            46 => Self::GetBuiltin,
            47 => Self::PushHandler,
            48 => Self::PopHandler,
            49 => Self::Throw,
            50 => Self::Concat,
            51 => Self::MethodCall,
            52 => Self::NewEnumType,
            53 => Self::CheckVariant,
            54 => Self::MakeStruct,
            55 => Self::IterGet,
            56 => Self::Clone,
            57 => Self::IterLen,
            58 => Self::IsTuple,
            59 => Self::GetField,
            60 => Self::MethodCallRV,
            61 => Self::RuntimeError,
            62 => Self::ToInt,
            63 => Self::IsChannel,
            64 => Self::ChanIterNext,
            65 => Self::StoreLocalOwned,
            66 => Self::DefineGlobalOwned,
            _ => return None,
        })
    }

    /// Human-readable mnemonic.
    pub fn name(self) -> &'static str {
        match self {
            Self::Nop => "nop",
            Self::Pop => "pop",
            Self::Dup => "dup",
            Self::LoadConst => "load_const",
            Self::LoadLocal => "load_local",
            Self::StoreLocal => "store_local",
            Self::LoadGlobal => "load_global",
            Self::DefineGlobal => "define_global",
            Self::LoadUpvalue => "load_upvalue",
            Self::StoreUpvalue => "store_upvalue",
            Self::MakeClosure => "make_closure",
            Self::CloseUpvalue => "close_upvalue",
            Self::LoadNil => "load_nil",
            Self::LoadTrue => "load_true",
            Self::LoadFalse => "load_false",
            Self::Add => "add",
            Self::Sub => "sub",
            Self::Mul => "mul",
            Self::Div => "div",
            Self::Rem => "rem",
            Self::Eq => "eq",
            Self::Ne => "ne",
            Self::Lt => "lt",
            Self::Le => "le",
            Self::Gt => "gt",
            Self::Ge => "ge",
            Self::BitAnd => "bit_and",
            Self::BitOr => "bit_or",
            Self::BitXor => "bit_xor",
            Self::Shl => "shl",
            Self::Shr => "shr",
            Self::Neg => "neg",
            Self::Not => "not",
            Self::BitNot => "bit_not",
            Self::Jump => "jump",
            Self::JumpIfFalse => "jump_if_false",
            Self::Loop => "loop",
            Self::Call => "call",
            Self::Return => "return",
            Self::NewList => "new_list",
            Self::NewMap => "new_map",
            Self::NewTuple => "new_tuple",
            Self::NewRange => "new_range",
            Self::GetIndex => "get_index",
            Self::SetIndex => "set_index",
            Self::Print => "print",
            Self::GetBuiltin => "get_builtin",
            Self::PushHandler => "push_handler",
            Self::PopHandler => "pop_handler",
            Self::Throw => "throw",
            Self::Concat => "concat",
            Self::MethodCall => "method_call",
            Self::NewEnumType => "new_enum_type",
            Self::CheckVariant => "check_variant",
            Self::MakeStruct => "make_struct",
            Self::IterGet => "iter_get",
            Self::Clone => "clone",
            Self::IterLen => "iter_len",
            Self::IsTuple => "is_tuple",
            Self::GetField => "get_field",
            Self::MethodCallRV => "method_call_rv",
            Self::RuntimeError => "runtime_error",
            Self::ToInt => "to_int",
            Self::IsChannel => "is_channel",
            Self::ChanIterNext => "chan_iter_next",
            Self::StoreLocalOwned => "store_local_owned",
            Self::DefineGlobalOwned => "define_global_owned",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_all_opcodes() {
        for byte in 0..=66u8 {
            let op = Opcode::from_u8(byte).expect("all bytes 0..=66 are valid opcodes");
            assert_eq!(op as u8, byte);
            assert!(!op.name().is_empty());
        }
        assert_eq!(Opcode::from_u8(67), None);
        assert_eq!(Opcode::from_u8(255), None);
    }

    #[test]
    fn opcode_count_at_least_fifty() {
        // Plan §4.2 requires 50+ opcodes.
        assert!(Opcode::Concat as u8 + 1 >= 50);
    }
}
