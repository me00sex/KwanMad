//! Co lang Token Definitions

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeywordId(pub u16);

impl KeywordId {
    pub const FUNCTION: Self = KeywordId(0);
    pub const LET: Self = KeywordId(1);
    pub const CONST: Self = KeywordId(2);
    pub const RETURN: Self = KeywordId(3);
    pub const IF: Self = KeywordId(4);
    pub const ELSE: Self = KeywordId(5);
    pub const WHILE: Self = KeywordId(6);
    pub const FOR: Self = KeywordId(7);
    pub const LOOP: Self = KeywordId(8);
    pub const IN: Self = KeywordId(9);
    pub const MATCH: Self = KeywordId(10);
    pub const TRUE: Self = KeywordId(11);
    pub const FALSE: Self = KeywordId(12);
    pub const BREAK: Self = KeywordId(13);
    pub const CONTINUE: Self = KeywordId(14);
    pub const STRUCT: Self = KeywordId(15);
    pub const ENUM: Self = KeywordId(16);
    pub const TRAIT: Self = KeywordId(17);
    pub const IMPL: Self = KeywordId(18);
    pub const USE: Self = KeywordId(19);
    pub const AS: Self = KeywordId(20);
    pub const PUB: Self = KeywordId(21);
    pub const MOD: Self = KeywordId(22);
    pub const EXTERN: Self = KeywordId(23);
    pub const TYPE: Self = KeywordId(24);
    pub const SELF_: Self = KeywordId(25);
    pub const IMPORT: Self = KeywordId(26);
    pub const FROM: Self = KeywordId(27);
    pub const AND: Self = KeywordId(28);
    pub const OR: Self = KeywordId(29);
    pub const NOT: Self = KeywordId(30);
    pub const WHEN: Self = KeywordId(31);
    pub const SOME: Self = KeywordId(32);
    pub const NONE: Self = KeywordId(33);
    pub const OK: Self = KeywordId(34);
    pub const ERROR: Self = KeywordId(35);
    pub const TRY: Self = KeywordId(36);
    pub const CATCH: Self = KeywordId(37);
    pub const THROW: Self = KeywordId(38);
    pub const ASYNC: Self = KeywordId(39);
    pub const AWAIT: Self = KeywordId(40);
    pub const YIELD: Self = KeywordId(41);
    pub const STATIC: Self = KeywordId(42);
    pub const MUT: Self = KeywordId(43);
    pub const REF: Self = KeywordId(44);
    pub const WHERE: Self = KeywordId(45);
    pub const CLASS: Self = KeywordId(46);
    pub const INTERFACE: Self = KeywordId(47);
    pub const EXTENDS: Self = KeywordId(48);
    pub const IMPLEMENTS: Self = KeywordId(49);
    pub const OVERRIDE: Self = KeywordId(50);
    pub const FINAL: Self = KeywordId(51);
    pub const ABSTRACT: Self = KeywordId(52);
    pub const PRIVATE: Self = KeywordId(53);
    pub const PROTECTED: Self = KeywordId(54);
    pub const VIRTUAL: Self = KeywordId(55);
    pub const NAMESPACE: Self = KeywordId(56);
    pub const PACKAGE: Self = KeywordId(57);
    pub const FINALLY: Self = KeywordId(58);
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct OperatorId(pub u8);

impl OperatorId {
    pub const ADD: Self = OperatorId(0);
    pub const SUB: Self = OperatorId(1);
    pub const MUL: Self = OperatorId(2);
    pub const DIV: Self = OperatorId(3);
    pub const REM: Self = OperatorId(4);
    pub const REM_ASSIGN: Self = OperatorId(28);
    pub const NEG: Self = OperatorId(5);
    pub const BITAND: Self = OperatorId(6);
    pub const BITOR: Self = OperatorId(7);
    pub const BITXOR: Self = OperatorId(8);
    pub const BITNOT: Self = OperatorId(9);
    pub const SHL: Self = OperatorId(10);
    pub const SHR: Self = OperatorId(11);
    pub const EQ: Self = OperatorId(12);
    pub const NE: Self = OperatorId(13);
    pub const LT: Self = OperatorId(14);
    pub const GT: Self = OperatorId(15);
    pub const LE: Self = OperatorId(16);
    pub const GE: Self = OperatorId(17);
    pub const LAND: Self = OperatorId(18);
    pub const LOR: Self = OperatorId(19);
    pub const LNOT: Self = OperatorId(20);
    pub const ASSIGN: Self = OperatorId(21);
    pub const ADD_ASSIGN: Self = OperatorId(22);
    pub const SUB_ASSIGN: Self = OperatorId(23);
    pub const MUL_ASSIGN: Self = OperatorId(24);
    pub const DIV_ASSIGN: Self = OperatorId(25);
    pub const RANGE: Self = OperatorId(26);
    pub const RANGE_INC: Self = OperatorId(27);
    pub const QUEST: Self = OperatorId(28);
    pub const QUEST_QUEST: Self = OperatorId(29);
    pub const DOT: Self = OperatorId(30);
    pub const DOTDOT: Self = OperatorId(31);
    pub const DOTDOTEQ: Self = OperatorId(32);
    pub const DOUBLE_COLON: Self = OperatorId(33);
    pub const FAT_ARROW: Self = OperatorId(34);
    pub const ARROW: Self = OperatorId(35);
    pub const PIPE: Self = OperatorId(36);

    pub fn precedence(self) -> u8 {
        match self {
            // 대입군이 최하위(우결합) — `a = 1..2`가 `(a = 1)..2`로
            // 접히는 버그(A5)를 막는다. RANGE도 대입 바로 위 단계로
            // 올려 식 RHS에서 범위가 완결되게 한다.
            Self::ASSIGN
            | Self::ADD_ASSIGN
            | Self::SUB_ASSIGN
            | Self::MUL_ASSIGN
            | Self::DIV_ASSIGN
            | Self::REM_ASSIGN => 1,
            Self::RANGE | Self::RANGE_INC | Self::DOTDOT | Self::DOTDOTEQ => 3,
            // `??`(널 병합): 대입(1)·삼항(2) 위·범위(3) 아래 —
            // `x = a ?? b`가 `x = (a ?? b)`가 되고 `a ?? b .. c`는
            // `a ?? (b .. c)`가 된다. 우결합.
            Self::QUEST_QUEST => 2,
            Self::LOR => 4,
            Self::LAND => 5,
            Self::BITOR => 6,
            Self::BITXOR => 7,
            Self::BITAND => 8,
            Self::EQ | Self::NE => 9,
            Self::LT | Self::GT | Self::LE | Self::GE => 10,
            Self::SHL | Self::SHR => 11,
            Self::ADD | Self::SUB => 12,
            Self::MUL | Self::DIV | Self::REM => 13,
            // 파이프 `|>`(A3): Elixir처럼 비교 연산보다 단단하고 산술보다
            // 느슨하게 묻는다 — `x |> f == 2`는 `(x |> f) == 2`,
            // `x |> f + 1`은 `x |> (f + 1)`. 좌결합이라 체인
            // `xs |> map(..) |> filter(..)`가 왼쪽부터 접힌다.
            Self::PIPE => 11,
            _ => 0,
        }
    }

    pub fn is_right_associative(self) -> bool {
        // 복합 대입도 우결합 — `a += b += c`는 `a += (b += c)`.
        matches!(
            self,
            Self::ASSIGN
                | Self::ADD_ASSIGN
                | Self::SUB_ASSIGN
                | Self::MUL_ASSIGN
                | Self::DIV_ASSIGN
                | Self::REM_ASSIGN
                | Self::QUEST_QUEST
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LiteralValue {
    Int(i64),
    Float(f64),
    String_(String),
    Char(char),
    Bool(bool),
    Unit,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    Identifier,
    Literal(LiteralValue),
    Keyword(KeywordId),
    Operator(OperatorId),
    OpenParen,
    CloseParen,
    OpenBrace,
    CloseBrace,
    OpenBracket,
    CloseBracket,
    Comma,
    Semi,
    Colon,
    DoubleColon,
    Dot,
    Arrow,
    FatArrow,
    At,
    Hash,
    Question,
    Underscore,
    Dollar,
    Newline,
    Indent,
    Dedent,
    Comment,
    Whitespace,
    Error(String),
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: TokenKind,
    pub text: String,
}

impl Token {
    pub fn new(kind: TokenKind, text: String) -> Self {
        Token { kind, text }
    }
    pub fn ident(text: &str) -> Self {
        Token::new(TokenKind::Identifier, text.to_string())
    }
    pub fn kw(id: KeywordId, text: &str) -> Self {
        Token::new(TokenKind::Keyword(id), text.to_string())
    }
    pub fn op(id: OperatorId, text: &str) -> Self {
        Token::new(TokenKind::Operator(id), text.to_string())
    }
    pub fn lit(v: LiteralValue) -> Self {
        Token::new(TokenKind::Literal(v), String::new())
    }
    pub fn eof() -> Self {
        Token::new(TokenKind::Eof, String::new())
    }
}
