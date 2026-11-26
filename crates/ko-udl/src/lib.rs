//! KO Lang UDL (Universal User-Defined Language) System
//!
//! Defines the LanguageProfile, KeywordMap, TypeMap, and related structures.

pub mod grammar;
pub mod profile_file;
pub mod syntax;

use ko_token::KeywordId;
use std::collections::HashMap;

/// Syntax style for blocks/conditionals/loops
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockStyle {
    /// `Brace { }` (Rust, C, Java, Go, JS)
    Brace,
    /// Indentation-based (Python)
    Indent,
    /// End-keyword (Visual Basic, Pascal)
    EndKeyword { open: String, close: String },
}

/// Function definition style
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FunctionStyle {
    /// `fn name() { }` (Rust)
    Rust,
    /// `function name() { }` (JS)
    JavaScript,
    /// `def name():` (Python)
    Python,
    /// `func name() { }` (Go)
    Go,
    /// `fun name() { }` (Kotlin)
    Kotlin,
    /// `Function name() ... End Function` (VB)
    VisualBasic { open: String, close: String },
    /// `function name() { }` (PHP)
    Php,
    /// `procedure Name(); begin ... end;` / `function Name(): T; begin ... end;`
    /// (Delphi / Free Pascal)
    Pascal {
        procedure_kw: String,
        function_kw: String,
        begin_kw: String,
        end_kw: String,
    },
    /// User keyword (Korean: 함수, etc.)
    Custom(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VariableStyle {
    Let,
    Var,
    Val,
    Walrus,
    Plain,
    Custom(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReturnTypePosition {
    /// `fn main() -> Int` (Rust)
    After,
    /// `fn main() Int` (Go)
    Before,
    /// `Function Main() As Integer` (VB)
    AsKeyword,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxProfile {
    pub block: BlockStyle,
    pub function: FunctionStyle,
    pub variable: VariableStyle,
    pub return_type: ReturnTypePosition,
    pub indent_based: bool,
    pub statement_terminator: TerminatorStyle,
    /// Allow `$name` / `${expr}` interpolation inside double-quoted
    /// strings (Step 1.4). Default: `true`.
    pub string_interpolation: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminatorStyle {
    /// `;` required (Rust, C, Java)
    Required,
    /// `;` optional but allowed
    Optional,
    /// Newline-terminated (Python, Go)
    Newline,
}

impl Default for SyntaxProfile {
    fn default() -> Self {
        Self {
            block: BlockStyle::Brace,
            function: FunctionStyle::Rust,
            variable: VariableStyle::Let,
            return_type: ReturnTypePosition::After,
            indent_based: false,
            statement_terminator: TerminatorStyle::Required,
            string_interpolation: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct NaturalLanguageProfile {
    pub locale: String,
    /// Map of keyword text -> canonical KeywordId
    pub keywords: HashMap<String, KeywordId>,
    /// Map of type text -> canonical TypeId
    pub types: HashMap<String, CanonicalType>,
    /// Map of built-in function text -> canonical builtin id
    pub functions: HashMap<String, BuiltinId>,
    /// Map of operator alias text -> canonical OperatorId
    pub operators: HashMap<String, ko_token::OperatorId>,
}

impl Default for NaturalLanguageProfile {
    fn default() -> Self {
        Self::english()
    }
}

impl NaturalLanguageProfile {
    pub fn english() -> Self {
        use ko_token::KeywordId as K;
        let mut keywords = HashMap::new();
        keywords.insert("fn".to_string(), K::FUNCTION);
        keywords.insert("let".to_string(), K::LET);
        keywords.insert("const".to_string(), K::CONST);
        keywords.insert("return".to_string(), K::RETURN);
        keywords.insert("if".to_string(), K::IF);
        keywords.insert("else".to_string(), K::ELSE);
        keywords.insert("while".to_string(), K::WHILE);
        keywords.insert("for".to_string(), K::FOR);
        keywords.insert("loop".to_string(), K::LOOP);
        keywords.insert("in".to_string(), K::IN);
        keywords.insert("match".to_string(), K::MATCH);
        keywords.insert("true".to_string(), K::TRUE);
        keywords.insert("false".to_string(), K::FALSE);
        keywords.insert("break".to_string(), K::BREAK);
        keywords.insert("continue".to_string(), K::CONTINUE);
        keywords.insert("struct".to_string(), K::STRUCT);
        keywords.insert("enum".to_string(), K::ENUM);
        keywords.insert("trait".to_string(), K::TRAIT);
        keywords.insert("impl".to_string(), K::IMPL);
        keywords.insert("use".to_string(), K::USE);
        keywords.insert("as".to_string(), K::AS);
        keywords.insert("pub".to_string(), K::PUB);
        keywords.insert("mod".to_string(), K::MOD);
        keywords.insert("extern".to_string(), K::EXTERN);
        keywords.insert("type".to_string(), K::TYPE);
        keywords.insert("self".to_string(), K::SELF_);
        keywords.insert("import".to_string(), K::USE);
        keywords.insert("and".to_string(), K::AND);
        keywords.insert("or".to_string(), K::OR);
        keywords.insert("not".to_string(), K::NOT);
        keywords.insert("when".to_string(), K::WHEN);
        keywords.insert("Some".to_string(), K::SOME);
        keywords.insert("None".to_string(), K::NONE);
        keywords.insert("Ok".to_string(), K::OK);
        keywords.insert("Err".to_string(), K::ERROR);
        keywords.insert("try".to_string(), K::TRY);
        keywords.insert("catch".to_string(), K::CATCH);
        keywords.insert("finally".to_string(), K::FINALLY);
        keywords.insert("throw".to_string(), K::THROW);
        keywords.insert("async".to_string(), K::ASYNC);
        keywords.insert("await".to_string(), K::AWAIT);
        keywords.insert("yield".to_string(), K::YIELD);
        keywords.insert("static".to_string(), K::STATIC);
        keywords.insert("mut".to_string(), K::MUT);
        keywords.insert("class".to_string(), K::CLASS);
        keywords.insert("interface".to_string(), K::INTERFACE);

        let mut types = HashMap::new();
        types.insert("Int".to_string(), CanonicalType::Int64);
        types.insert("Int8".to_string(), CanonicalType::Int8);
        types.insert("Int16".to_string(), CanonicalType::Int16);
        types.insert("Int32".to_string(), CanonicalType::Int32);
        types.insert("Int64".to_string(), CanonicalType::Int64);
        types.insert("UInt".to_string(), CanonicalType::UInt64);
        types.insert("Float".to_string(), CanonicalType::Float64);
        types.insert("Float32".to_string(), CanonicalType::Float32);
        types.insert("Float64".to_string(), CanonicalType::Float64);
        types.insert("Bool".to_string(), CanonicalType::Bool);
        types.insert("String".to_string(), CanonicalType::String);
        types.insert("Char".to_string(), CanonicalType::Char);
        types.insert("Unit".to_string(), CanonicalType::Unit);
        types.insert("Self".to_string(), CanonicalType::Self_);

        let mut functions = HashMap::new();
        functions.insert("print".to_string(), BuiltinId::Print);
        functions.insert("println".to_string(), BuiltinId::Println);
        functions.insert("input".to_string(), BuiltinId::Input);
        functions.insert("len".to_string(), BuiltinId::Len);
        functions.insert("length".to_string(), BuiltinId::Len);
        functions.insert("range".to_string(), BuiltinId::Range);
        functions.insert("int".to_string(), BuiltinId::ToInt);
        functions.insert("float".to_string(), BuiltinId::ToFloat);
        functions.insert("str".to_string(), BuiltinId::ToString);
        functions.insert("bool".to_string(), BuiltinId::ToBool);
        functions.insert("abs".to_string(), BuiltinId::Abs);
        functions.insert("min".to_string(), BuiltinId::Min);
        functions.insert("max".to_string(), BuiltinId::Max);
        functions.insert("sqrt".to_string(), BuiltinId::Sqrt);
        functions.insert("pow".to_string(), BuiltinId::Pow);
        functions.insert("append".to_string(), BuiltinId::Append);
        functions.insert("push".to_string(), BuiltinId::Append);
        functions.insert("pop".to_string(), BuiltinId::Pop);
        functions.insert("contains".to_string(), BuiltinId::Contains);
        functions.insert("split".to_string(), BuiltinId::Split);
        functions.insert("join".to_string(), BuiltinId::Join);
        functions.insert("sort".to_string(), BuiltinId::Sort);
        functions.insert("reverse".to_string(), BuiltinId::Reverse);
        functions.insert("map".to_string(), BuiltinId::Map);
        functions.insert("filter".to_string(), BuiltinId::Filter);
        functions.insert("reduce".to_string(), BuiltinId::Reduce);

        let operators = HashMap::new();

        Self {
            locale: "en-US".to_string(),
            keywords,
            types,
            functions,
            operators,
        }
    }

    pub fn korean() -> Self {
        use ko_token::KeywordId as K;
        use ko_token::OperatorId as O;
        let mut keywords = HashMap::new();
        keywords.insert("함수".to_string(), K::FUNCTION);
        keywords.insert("변수".to_string(), K::LET);
        keywords.insert("상수".to_string(), K::CONST);
        keywords.insert("반환".to_string(), K::RETURN);
        keywords.insert("돌려주기".to_string(), K::RETURN);
        keywords.insert("만약".to_string(), K::IF);
        keywords.insert("아니면".to_string(), K::ELSE);
        keywords.insert("동안".to_string(), K::WHILE);
        keywords.insert("반복".to_string(), K::FOR);
        keywords.insert("무한반복".to_string(), K::LOOP);
        keywords.insert("에서".to_string(), K::IN);
        keywords.insert("비교".to_string(), K::MATCH);
        keywords.insert("참".to_string(), K::TRUE);
        keywords.insert("거짓".to_string(), K::FALSE);
        keywords.insert("멈춤".to_string(), K::BREAK);
        keywords.insert("중단".to_string(), K::BREAK);
        keywords.insert("계속".to_string(), K::CONTINUE);
        keywords.insert("구조체".to_string(), K::STRUCT);
        keywords.insert("열거체".to_string(), K::ENUM);
        keywords.insert("트레잇".to_string(), K::TRAIT);
        keywords.insert("구현".to_string(), K::IMPL);
        keywords.insert("사용".to_string(), K::USE);
        keywords.insert("가져오기".to_string(), K::USE);
        keywords.insert("처럼".to_string(), K::AS);
        keywords.insert("공개".to_string(), K::PUB);
        keywords.insert("모듈".to_string(), K::MOD);
        keywords.insert("외부".to_string(), K::EXTERN);
        keywords.insert("타입".to_string(), K::TYPE);
        keywords.insert("자체".to_string(), K::SELF_);
        keywords.insert("그리고".to_string(), K::AND);
        keywords.insert("또는".to_string(), K::OR);
        keywords.insert("아니다".to_string(), K::NOT);
        keywords.insert("성공".to_string(), K::OK);
        keywords.insert("실패".to_string(), K::ERROR);
        keywords.insert("시도".to_string(), K::TRY);
        keywords.insert("잡기".to_string(), K::CATCH);
        keywords.insert("마무리".to_string(), K::FINALLY);
        keywords.insert("던지기".to_string(), K::THROW);
        keywords.insert("비동기".to_string(), K::ASYNC);
        keywords.insert("기다림".to_string(), K::AWAIT);
        keywords.insert("산출".to_string(), K::YIELD);
        keywords.insert("정적".to_string(), K::STATIC);
        keywords.insert("가변".to_string(), K::MUT);
        keywords.insert("있음".to_string(), K::SOME);
        keywords.insert("없음".to_string(), K::NONE);

        let mut types = HashMap::new();
        types.insert("정수".to_string(), CanonicalType::Int64);
        types.insert("정수8".to_string(), CanonicalType::Int8);
        types.insert("정수16".to_string(), CanonicalType::Int16);
        types.insert("정수32".to_string(), CanonicalType::Int32);
        types.insert("정수64".to_string(), CanonicalType::Int64);
        types.insert("실수".to_string(), CanonicalType::Float64);
        types.insert("논리값".to_string(), CanonicalType::Bool);
        types.insert("문자열".to_string(), CanonicalType::String);
        types.insert("문자".to_string(), CanonicalType::Char);
        types.insert("없음".to_string(), CanonicalType::Unit);
        types.insert("자체".to_string(), CanonicalType::Self_);

        let mut functions = HashMap::new();
        functions.insert("출력".to_string(), BuiltinId::Print);
        functions.insert("출력후".to_string(), BuiltinId::Println);
        functions.insert("입력".to_string(), BuiltinId::Input);
        functions.insert("길이".to_string(), BuiltinId::Len);
        functions.insert("정수".to_string(), BuiltinId::ToInt);
        functions.insert("실수".to_string(), BuiltinId::ToFloat);
        functions.insert("문자열".to_string(), BuiltinId::ToString);
        functions.insert("논리값".to_string(), BuiltinId::ToBool);
        functions.insert("절댓값".to_string(), BuiltinId::Abs);
        functions.insert("최소".to_string(), BuiltinId::Min);
        functions.insert("최대".to_string(), BuiltinId::Max);
        functions.insert("제곱근".to_string(), BuiltinId::Sqrt);
        functions.insert("거듭제곱".to_string(), BuiltinId::Pow);
        functions.insert("추가".to_string(), BuiltinId::Append);
        functions.insert("넣기".to_string(), BuiltinId::Append);
        functions.insert("빼기".to_string(), BuiltinId::Pop);
        functions.insert("포함".to_string(), BuiltinId::Contains);
        functions.insert("분할".to_string(), BuiltinId::Split);
        functions.insert("결합".to_string(), BuiltinId::Join);
        functions.insert("정렬".to_string(), BuiltinId::Sort);
        functions.insert("역순".to_string(), BuiltinId::Reverse);

        let mut operators = HashMap::new();
        operators.insert("그리고".to_string(), O::LAND);
        operators.insert("또는".to_string(), O::LOR);
        operators.insert("아니다".to_string(), O::LNOT);

        Self {
            locale: "ko-KR".to_string(),
            keywords,
            types,
            functions,
            operators,
        }
    }

    /// Spanish natural language profile (Español).
    pub fn spanish() -> Self {
        use ko_token::KeywordId as K;
        let mut keywords = HashMap::new();
        keywords.insert("función".to_string(), K::FUNCTION);
        keywords.insert("fun".to_string(), K::FUNCTION);
        keywords.insert("val".to_string(), K::LET);
        keywords.insert("var".to_string(), K::LET);
        keywords.insert("constante".to_string(), K::CONST);
        keywords.insert("devolver".to_string(), K::RETURN);
        keywords.insert("si".to_string(), K::IF);
        keywords.insert("sino".to_string(), K::ELSE);
        keywords.insert("mientras".to_string(), K::WHILE);
        keywords.insert("para".to_string(), K::FOR);
        keywords.insert("bucle".to_string(), K::LOOP);
        keywords.insert("en".to_string(), K::IN);
        keywords.insert("coincidir".to_string(), K::MATCH);
        keywords.insert("verdadero".to_string(), K::TRUE);
        keywords.insert("falso".to_string(), K::FALSE);
        keywords.insert("romper".to_string(), K::BREAK);
        keywords.insert("continuar".to_string(), K::CONTINUE);
        keywords.insert("estructura".to_string(), K::STRUCT);
        keywords.insert("usar".to_string(), K::USE);
        keywords.insert("como".to_string(), K::AS);
        keywords.insert("y".to_string(), K::AND);
        keywords.insert("o".to_string(), K::OR);
        keywords.insert("no".to_string(), K::NOT);
        keywords.insert("mut".to_string(), K::MUT);

        let mut types = HashMap::new();
        types.insert("Entero".to_string(), CanonicalType::Int64);
        types.insert("Cadena".to_string(), CanonicalType::String);
        types.insert("Booleano".to_string(), CanonicalType::Bool);
        types.insert("Real".to_string(), CanonicalType::Float64);
        types.insert("Carácter".to_string(), CanonicalType::Char);
        types.insert("Vacío".to_string(), CanonicalType::Unit);
        types.insert("Int".to_string(), CanonicalType::Int64);
        types.insert("String".to_string(), CanonicalType::String);

        let mut functions = HashMap::new();
        functions.insert("imprimir".to_string(), BuiltinId::Print);
        functions.insert("imprimir_linea".to_string(), BuiltinId::Println);
        functions.insert("entrada".to_string(), BuiltinId::Input);
        functions.insert("longitud".to_string(), BuiltinId::Len);
        functions.insert("entero".to_string(), BuiltinId::ToInt);
        functions.insert("cadena".to_string(), BuiltinId::ToString);
        functions.insert("absoluto".to_string(), BuiltinId::Abs);
        functions.insert("mínimo".to_string(), BuiltinId::Min);
        functions.insert("máximo".to_string(), BuiltinId::Max);

        let mut operators = HashMap::new();
        operators.insert("y".to_string(), ko_token::OperatorId::LAND);
        operators.insert("o".to_string(), ko_token::OperatorId::LOR);
        operators.insert("no".to_string(), ko_token::OperatorId::LNOT);

        Self {
            locale: "es-ES".to_string(),
            keywords,
            types,
            functions,
            operators,
        }
    }

    pub fn japanese() -> Self {
        use ko_token::KeywordId as K;
        let mut keywords = HashMap::new();
        keywords.insert("関数".to_string(), K::FUNCTION);
        keywords.insert("変数".to_string(), K::LET);
        keywords.insert("定数".to_string(), K::CONST);
        keywords.insert("返す".to_string(), K::RETURN);
        keywords.insert("戻り".to_string(), K::RETURN);
        keywords.insert("もし".to_string(), K::IF);
        keywords.insert("でなければ".to_string(), K::ELSE);
        keywords.insert("間".to_string(), K::WHILE);
        keywords.insert("繰り返し".to_string(), K::FOR);
        keywords.insert("無限".to_string(), K::LOOP);
        keywords.insert("で".to_string(), K::IN);
        keywords.insert("比較".to_string(), K::MATCH);
        keywords.insert("真".to_string(), K::TRUE);
        keywords.insert("偽".to_string(), K::FALSE);
        keywords.insert("止める".to_string(), K::BREAK);
        keywords.insert("続ける".to_string(), K::CONTINUE);
        keywords.insert("構造体".to_string(), K::STRUCT);
        keywords.insert("列挙体".to_string(), K::ENUM);
        keywords.insert("トレイト".to_string(), K::TRAIT);
        keywords.insert("実装".to_string(), K::IMPL);
        keywords.insert("使用".to_string(), K::USE);
        keywords.insert("公開".to_string(), K::PUB);

        let mut types = HashMap::new();
        types.insert("整数".to_string(), CanonicalType::Int64);
        types.insert("実数".to_string(), CanonicalType::Float64);
        types.insert("文字列".to_string(), CanonicalType::String);
        types.insert("文字".to_string(), CanonicalType::Char);
        types.insert("真偽".to_string(), CanonicalType::Bool);
        types.insert("単位".to_string(), CanonicalType::Unit);

        let mut functions = HashMap::new();
        functions.insert("表示".to_string(), BuiltinId::Print);
        functions.insert("入力".to_string(), BuiltinId::Input);
        functions.insert("長さ".to_string(), BuiltinId::Len);

        Self {
            locale: "ja-JP".to_string(),
            keywords,
            types,
            functions,
            operators: HashMap::new(),
        }
    }

    /// Chinese natural language profile (简体中文).
    pub fn chinese() -> Self {
        use ko_token::KeywordId as K;
        let mut keywords = HashMap::new();
        keywords.insert("函数".to_string(), K::FUNCTION);
        keywords.insert("变量".to_string(), K::LET);
        keywords.insert("常量".to_string(), K::CONST);
        keywords.insert("返回".to_string(), K::RETURN);
        keywords.insert("如果".to_string(), K::IF);
        keywords.insert("否则".to_string(), K::ELSE);
        keywords.insert("当".to_string(), K::WHILE);
        keywords.insert("循环".to_string(), K::LOOP);
        keywords.insert("对于".to_string(), K::FOR);
        keywords.insert("遍历".to_string(), K::FOR);
        keywords.insert("在".to_string(), K::IN);
        keywords.insert("匹配".to_string(), K::MATCH);
        keywords.insert("真".to_string(), K::TRUE);
        keywords.insert("假".to_string(), K::FALSE);
        keywords.insert("中断".to_string(), K::BREAK);
        keywords.insert("继续".to_string(), K::CONTINUE);
        keywords.insert("结构体".to_string(), K::STRUCT);
        keywords.insert("枚举".to_string(), K::ENUM);
        keywords.insert("使用".to_string(), K::USE);
        keywords.insert("作为".to_string(), K::AS);
        keywords.insert("并且".to_string(), K::AND);
        keywords.insert("或者".to_string(), K::OR);
        keywords.insert("非".to_string(), K::NOT);
        keywords.insert("可变".to_string(), K::MUT);

        let mut types = HashMap::new();
        types.insert("整数".to_string(), CanonicalType::Int64);
        types.insert("整数8".to_string(), CanonicalType::Int8);
        types.insert("整数16".to_string(), CanonicalType::Int16);
        types.insert("整数32".to_string(), CanonicalType::Int32);
        types.insert("整数64".to_string(), CanonicalType::Int64);
        types.insert("浮点".to_string(), CanonicalType::Float64);
        types.insert("浮点32".to_string(), CanonicalType::Float32);
        types.insert("布尔".to_string(), CanonicalType::Bool);
        types.insert("字符串".to_string(), CanonicalType::String);
        types.insert("字符".to_string(), CanonicalType::Char);
        types.insert("空".to_string(), CanonicalType::Unit);

        let mut functions = HashMap::new();
        functions.insert("打印".to_string(), BuiltinId::Print);
        functions.insert("打印行".to_string(), BuiltinId::Println);
        functions.insert("输入".to_string(), BuiltinId::Input);
        functions.insert("长度".to_string(), BuiltinId::Len);
        functions.insert("绝对值".to_string(), BuiltinId::Abs);
        functions.insert("最小".to_string(), BuiltinId::Min);
        functions.insert("最大".to_string(), BuiltinId::Max);
        functions.insert("平方根".to_string(), BuiltinId::Sqrt);
        functions.insert("幂".to_string(), BuiltinId::Pow);
        functions.insert("追加".to_string(), BuiltinId::Append);
        functions.insert("弹出".to_string(), BuiltinId::Pop);
        functions.insert("包含".to_string(), BuiltinId::Contains);
        functions.insert("分割".to_string(), BuiltinId::Split);
        functions.insert("连接".to_string(), BuiltinId::Join);
        functions.insert("排序".to_string(), BuiltinId::Sort);
        functions.insert("反转".to_string(), BuiltinId::Reverse);

        let mut operators = HashMap::new();
        operators.insert("并且".to_string(), ko_token::OperatorId::LAND);
        operators.insert("或者".to_string(), ko_token::OperatorId::LOR);
        operators.insert("非".to_string(), ko_token::OperatorId::LNOT);

        Self {
            locale: "zh-CN".to_string(),
            keywords,
            types,
            functions,
            operators,
        }
    }

    /// French natural language profile (Français).
    pub fn french() -> Self {
        use ko_token::KeywordId as K;
        let mut keywords = HashMap::new();
        keywords.insert("fonction".to_string(), K::FUNCTION);
        keywords.insert("soit".to_string(), K::LET);
        keywords.insert("var".to_string(), K::LET);
        keywords.insert("constante".to_string(), K::CONST);
        keywords.insert("retourner".to_string(), K::RETURN);
        keywords.insert("si".to_string(), K::IF);
        keywords.insert("sinon".to_string(), K::ELSE);
        keywords.insert("tant_que".to_string(), K::WHILE);
        keywords.insert("pour".to_string(), K::FOR);
        keywords.insert("boucle".to_string(), K::LOOP);
        keywords.insert("dans".to_string(), K::IN);
        keywords.insert("correspond".to_string(), K::MATCH);
        keywords.insert("vrai".to_string(), K::TRUE);
        keywords.insert("faux".to_string(), K::FALSE);
        keywords.insert("interrompre".to_string(), K::BREAK);
        keywords.insert("continuer".to_string(), K::CONTINUE);
        keywords.insert("structure".to_string(), K::STRUCT);
        keywords.insert("enum".to_string(), K::ENUM);
        keywords.insert("utiliser".to_string(), K::USE);
        keywords.insert("comme".to_string(), K::AS);
        keywords.insert("et".to_string(), K::AND);
        keywords.insert("ou".to_string(), K::OR);
        keywords.insert("non".to_string(), K::NOT);
        keywords.insert("mutable".to_string(), K::MUT);

        let mut types = HashMap::new();
        types.insert("Entier".to_string(), CanonicalType::Int64);
        types.insert("Entier8".to_string(), CanonicalType::Int8);
        types.insert("Entier16".to_string(), CanonicalType::Int16);
        types.insert("Entier32".to_string(), CanonicalType::Int32);
        types.insert("Entier64".to_string(), CanonicalType::Int64);
        types.insert("Flottant".to_string(), CanonicalType::Float64);
        types.insert("Flottant32".to_string(), CanonicalType::Float32);
        types.insert("Booléen".to_string(), CanonicalType::Bool);
        types.insert("Chaîne".to_string(), CanonicalType::String);
        types.insert("Caractère".to_string(), CanonicalType::Char);
        types.insert("Vide".to_string(), CanonicalType::Unit);

        let mut functions = HashMap::new();
        functions.insert("afficher".to_string(), BuiltinId::Print);
        functions.insert("afficher_ligne".to_string(), BuiltinId::Println);
        functions.insert("entrée".to_string(), BuiltinId::Input);
        functions.insert("longueur".to_string(), BuiltinId::Len);
        functions.insert("absolu".to_string(), BuiltinId::Abs);
        functions.insert("minimum".to_string(), BuiltinId::Min);
        functions.insert("maximum".to_string(), BuiltinId::Max);
        functions.insert("racine".to_string(), BuiltinId::Sqrt);
        functions.insert("puissance".to_string(), BuiltinId::Pow);
        functions.insert("ajouter".to_string(), BuiltinId::Append);
        functions.insert("retirer".to_string(), BuiltinId::Pop);
        functions.insert("contient".to_string(), BuiltinId::Contains);
        functions.insert("diviser".to_string(), BuiltinId::Split);
        functions.insert("joindre".to_string(), BuiltinId::Join);
        functions.insert("trier".to_string(), BuiltinId::Sort);
        functions.insert("inverser".to_string(), BuiltinId::Reverse);

        let mut operators = HashMap::new();
        operators.insert("et".to_string(), ko_token::OperatorId::LAND);
        operators.insert("ou".to_string(), ko_token::OperatorId::LOR);
        operators.insert("non".to_string(), ko_token::OperatorId::LNOT);

        Self {
            locale: "fr-FR".to_string(),
            keywords,
            types,
            functions,
            operators,
        }
    }

    /// German natural language profile (Deutsch).
    pub fn german() -> Self {
        use ko_token::KeywordId as K;
        let mut keywords = HashMap::new();
        keywords.insert("funktion".to_string(), K::FUNCTION);
        keywords.insert("sei".to_string(), K::LET);
        keywords.insert("var".to_string(), K::LET);
        keywords.insert("konstante".to_string(), K::CONST);
        keywords.insert("zurück".to_string(), K::RETURN);
        keywords.insert("wenn".to_string(), K::IF);
        keywords.insert("sonst".to_string(), K::ELSE);
        keywords.insert("solange".to_string(), K::WHILE);
        keywords.insert("für".to_string(), K::FOR);
        keywords.insert("schleife".to_string(), K::LOOP);
        keywords.insert("in".to_string(), K::IN);
        keywords.insert("vergleiche".to_string(), K::MATCH);
        keywords.insert("wahr".to_string(), K::TRUE);
        keywords.insert("falsch".to_string(), K::FALSE);
        keywords.insert("abbruch".to_string(), K::BREAK);
        keywords.insert("weiter".to_string(), K::CONTINUE);
        keywords.insert("struktur".to_string(), K::STRUCT);
        keywords.insert("aufzählung".to_string(), K::ENUM);
        keywords.insert("nutze".to_string(), K::USE);
        keywords.insert("als".to_string(), K::AS);
        keywords.insert("und".to_string(), K::AND);
        keywords.insert("oder".to_string(), K::OR);
        keywords.insert("nicht".to_string(), K::NOT);
        keywords.insert("veränderbar".to_string(), K::MUT);

        let mut types = HashMap::new();
        types.insert("Ganzzahl".to_string(), CanonicalType::Int64);
        types.insert("Ganzzahl8".to_string(), CanonicalType::Int8);
        types.insert("Ganzzahl16".to_string(), CanonicalType::Int16);
        types.insert("Ganzzahl32".to_string(), CanonicalType::Int32);
        types.insert("Ganzzahl64".to_string(), CanonicalType::Int64);
        types.insert("Kommazahl".to_string(), CanonicalType::Float64);
        types.insert("Wahrheitswert".to_string(), CanonicalType::Bool);
        types.insert("Zeichenkette".to_string(), CanonicalType::String);
        types.insert("Zeichen".to_string(), CanonicalType::Char);
        types.insert("Leer".to_string(), CanonicalType::Unit);

        let mut functions = HashMap::new();
        functions.insert("ausgeben".to_string(), BuiltinId::Print);
        functions.insert("ausgeben_zeile".to_string(), BuiltinId::Println);
        functions.insert("eingabe".to_string(), BuiltinId::Input);
        functions.insert("länge".to_string(), BuiltinId::Len);
        functions.insert("betrag".to_string(), BuiltinId::Abs);
        functions.insert("minimum".to_string(), BuiltinId::Min);
        functions.insert("maximum".to_string(), BuiltinId::Max);
        functions.insert("wurzel".to_string(), BuiltinId::Sqrt);
        functions.insert("potenz".to_string(), BuiltinId::Pow);
        functions.insert("anhängen".to_string(), BuiltinId::Append);
        functions.insert("entfernen".to_string(), BuiltinId::Pop);
        functions.insert("enthält".to_string(), BuiltinId::Contains);
        functions.insert("teilen".to_string(), BuiltinId::Split);
        functions.insert("verbinden".to_string(), BuiltinId::Join);
        functions.insert("sortieren".to_string(), BuiltinId::Sort);
        functions.insert("umkehren".to_string(), BuiltinId::Reverse);

        let mut operators = HashMap::new();
        operators.insert("und".to_string(), ko_token::OperatorId::LAND);
        operators.insert("oder".to_string(), ko_token::OperatorId::LOR);
        operators.insert("nicht".to_string(), ko_token::OperatorId::LNOT);

        Self {
            locale: "de-DE".to_string(),
            keywords,
            types,
            functions,
            operators,
        }
    }

    /// Italian natural language profile (Italiano).
    pub fn italian() -> Self {
        use ko_token::KeywordId as K;
        let mut keywords = HashMap::new();
        keywords.insert("funzione".to_string(), K::FUNCTION);
        keywords.insert("variabile".to_string(), K::LET);
        keywords.insert("var".to_string(), K::LET);
        keywords.insert("costante".to_string(), K::CONST);
        keywords.insert("restituisci".to_string(), K::RETURN);
        keywords.insert("se".to_string(), K::IF);
        keywords.insert("altrimenti".to_string(), K::ELSE);
        keywords.insert("finché".to_string(), K::WHILE);
        keywords.insert("per".to_string(), K::FOR);
        keywords.insert("ciclo".to_string(), K::LOOP);
        keywords.insert("in".to_string(), K::IN);
        keywords.insert("corrisponde".to_string(), K::MATCH);
        keywords.insert("vero".to_string(), K::TRUE);
        keywords.insert("falso".to_string(), K::FALSE);
        keywords.insert("interrompi".to_string(), K::BREAK);
        keywords.insert("continua".to_string(), K::CONTINUE);
        keywords.insert("struttura".to_string(), K::STRUCT);
        keywords.insert("enum".to_string(), K::ENUM);
        keywords.insert("usa".to_string(), K::USE);
        keywords.insert("come".to_string(), K::AS);
        keywords.insert("e".to_string(), K::AND);
        keywords.insert("o".to_string(), K::OR);
        keywords.insert("non".to_string(), K::NOT);
        keywords.insert("mutabile".to_string(), K::MUT);

        let mut types = HashMap::new();
        types.insert("Intero".to_string(), CanonicalType::Int64);
        types.insert("Intero8".to_string(), CanonicalType::Int8);
        types.insert("Intero16".to_string(), CanonicalType::Int16);
        types.insert("Intero32".to_string(), CanonicalType::Int32);
        types.insert("Intero64".to_string(), CanonicalType::Int64);
        types.insert("Decimale".to_string(), CanonicalType::Float64);
        types.insert("Booleano".to_string(), CanonicalType::Bool);
        types.insert("Stringa".to_string(), CanonicalType::String);
        types.insert("Carattere".to_string(), CanonicalType::Char);
        types.insert("Vuoto".to_string(), CanonicalType::Unit);

        let mut functions = HashMap::new();
        functions.insert("stampa".to_string(), BuiltinId::Print);
        functions.insert("stampa_riga".to_string(), BuiltinId::Println);
        functions.insert("input".to_string(), BuiltinId::Input);
        functions.insert("lunghezza".to_string(), BuiltinId::Len);
        functions.insert("assoluto".to_string(), BuiltinId::Abs);
        functions.insert("minimo".to_string(), BuiltinId::Min);
        functions.insert("massimo".to_string(), BuiltinId::Max);
        functions.insert("radice".to_string(), BuiltinId::Sqrt);
        functions.insert("potenza".to_string(), BuiltinId::Pow);
        functions.insert("aggiungi".to_string(), BuiltinId::Append);
        functions.insert("rimuovi".to_string(), BuiltinId::Pop);
        functions.insert("contiene".to_string(), BuiltinId::Contains);
        functions.insert("dividi".to_string(), BuiltinId::Split);
        functions.insert("unisci".to_string(), BuiltinId::Join);
        functions.insert("ordina".to_string(), BuiltinId::Sort);
        functions.insert("inverti".to_string(), BuiltinId::Reverse);

        let mut operators = HashMap::new();
        operators.insert("e".to_string(), ko_token::OperatorId::LAND);
        operators.insert("o".to_string(), ko_token::OperatorId::LOR);
        operators.insert("non".to_string(), ko_token::OperatorId::LNOT);

        Self {
            locale: "it-IT".to_string(),
            keywords,
            types,
            functions,
            operators,
        }
    }

    /// Portuguese natural language profile (Português).
    pub fn portuguese() -> Self {
        use ko_token::KeywordId as K;
        let mut keywords = HashMap::new();
        keywords.insert("função".to_string(), K::FUNCTION);
        keywords.insert("fun".to_string(), K::FUNCTION);
        keywords.insert("variável".to_string(), K::LET);
        keywords.insert("var".to_string(), K::LET);
        keywords.insert("constante".to_string(), K::CONST);
        keywords.insert("retorne".to_string(), K::RETURN);
        keywords.insert("se".to_string(), K::IF);
        keywords.insert("senão".to_string(), K::ELSE);
        keywords.insert("enquanto".to_string(), K::WHILE);
        keywords.insert("para".to_string(), K::FOR);
        keywords.insert("laço".to_string(), K::LOOP);
        keywords.insert("em".to_string(), K::IN);
        keywords.insert("caso".to_string(), K::MATCH);
        keywords.insert("verdadeiro".to_string(), K::TRUE);
        keywords.insert("falso".to_string(), K::FALSE);
        keywords.insert("pare".to_string(), K::BREAK);
        keywords.insert("continue".to_string(), K::CONTINUE);
        keywords.insert("estrutura".to_string(), K::STRUCT);
        keywords.insert("enum".to_string(), K::ENUM);
        keywords.insert("use".to_string(), K::USE);
        keywords.insert("como".to_string(), K::AS);
        keywords.insert("e".to_string(), K::AND);
        keywords.insert("ou".to_string(), K::OR);
        keywords.insert("não".to_string(), K::NOT);
        keywords.insert("mutável".to_string(), K::MUT);

        let mut types = HashMap::new();
        types.insert("Inteiro".to_string(), CanonicalType::Int64);
        types.insert("Inteiro8".to_string(), CanonicalType::Int8);
        types.insert("Inteiro16".to_string(), CanonicalType::Int16);
        types.insert("Inteiro32".to_string(), CanonicalType::Int32);
        types.insert("Inteiro64".to_string(), CanonicalType::Int64);
        types.insert("Real".to_string(), CanonicalType::Float64);
        types.insert("Booleano".to_string(), CanonicalType::Bool);
        types.insert("Texto".to_string(), CanonicalType::String);
        types.insert("Caractere".to_string(), CanonicalType::Char);
        types.insert("Vazio".to_string(), CanonicalType::Unit);

        let mut functions = HashMap::new();
        functions.insert("imprimir".to_string(), BuiltinId::Print);
        functions.insert("imprimir_linha".to_string(), BuiltinId::Println);
        functions.insert("entrada".to_string(), BuiltinId::Input);
        functions.insert("comprimento".to_string(), BuiltinId::Len);
        functions.insert("absoluto".to_string(), BuiltinId::Abs);
        functions.insert("mínimo".to_string(), BuiltinId::Min);
        functions.insert("máximo".to_string(), BuiltinId::Max);
        functions.insert("raiz".to_string(), BuiltinId::Sqrt);
        functions.insert("potência".to_string(), BuiltinId::Pow);
        functions.insert("adicionar".to_string(), BuiltinId::Append);
        functions.insert("remover".to_string(), BuiltinId::Pop);
        functions.insert("contém".to_string(), BuiltinId::Contains);
        functions.insert("dividir".to_string(), BuiltinId::Split);
        functions.insert("juntar".to_string(), BuiltinId::Join);
        functions.insert("ordenar".to_string(), BuiltinId::Sort);
        functions.insert("inverter".to_string(), BuiltinId::Reverse);

        let mut operators = HashMap::new();
        operators.insert("e".to_string(), ko_token::OperatorId::LAND);
        operators.insert("ou".to_string(), ko_token::OperatorId::LOR);
        operators.insert("não".to_string(), ko_token::OperatorId::LNOT);

        Self {
            locale: "pt-BR".to_string(),
            keywords,
            types,
            functions,
            operators,
        }
    }

    /// Russian natural language profile (Русский).
    pub fn russian() -> Self {
        use ko_token::KeywordId as K;
        let mut keywords = HashMap::new();
        keywords.insert("функция".to_string(), K::FUNCTION);
        keywords.insert("переменная".to_string(), K::LET);
        keywords.insert("константа".to_string(), K::CONST);
        keywords.insert("вернуть".to_string(), K::RETURN);
        keywords.insert("если".to_string(), K::IF);
        keywords.insert("иначе".to_string(), K::ELSE);
        keywords.insert("пока".to_string(), K::WHILE);
        keywords.insert("для".to_string(), K::FOR);
        keywords.insert("цикл".to_string(), K::LOOP);
        keywords.insert("в".to_string(), K::IN);
        keywords.insert("выбор".to_string(), K::MATCH);
        keywords.insert("истина".to_string(), K::TRUE);
        keywords.insert("ложь".to_string(), K::FALSE);
        keywords.insert("прервать".to_string(), K::BREAK);
        keywords.insert("продолжить".to_string(), K::CONTINUE);
        keywords.insert("структура".to_string(), K::STRUCT);
        keywords.insert("перечисление".to_string(), K::ENUM);
        keywords.insert("использовать".to_string(), K::USE);
        keywords.insert("как".to_string(), K::AS);
        keywords.insert("и".to_string(), K::AND);
        keywords.insert("или".to_string(), K::OR);
        keywords.insert("не".to_string(), K::NOT);
        keywords.insert("изменяемый".to_string(), K::MUT);

        let mut types = HashMap::new();
        types.insert("Целое".to_string(), CanonicalType::Int64);
        types.insert("Целое8".to_string(), CanonicalType::Int8);
        types.insert("Целое16".to_string(), CanonicalType::Int16);
        types.insert("Целое32".to_string(), CanonicalType::Int32);
        types.insert("Целое64".to_string(), CanonicalType::Int64);
        types.insert("Дробное".to_string(), CanonicalType::Float64);
        types.insert("Логическое".to_string(), CanonicalType::Bool);
        types.insert("Строка".to_string(), CanonicalType::String);
        types.insert("Символ".to_string(), CanonicalType::Char);
        types.insert("Пусто".to_string(), CanonicalType::Unit);

        let mut functions = HashMap::new();
        functions.insert("печать".to_string(), BuiltinId::Print);
        functions.insert("печать_строки".to_string(), BuiltinId::Println);
        functions.insert("ввод".to_string(), BuiltinId::Input);
        functions.insert("длина".to_string(), BuiltinId::Len);
        functions.insert("модуль".to_string(), BuiltinId::Abs);
        functions.insert("минимум".to_string(), BuiltinId::Min);
        functions.insert("максимум".to_string(), BuiltinId::Max);
        functions.insert("корень".to_string(), BuiltinId::Sqrt);
        functions.insert("степень".to_string(), BuiltinId::Pow);
        functions.insert("добавить".to_string(), BuiltinId::Append);
        functions.insert("извлечь".to_string(), BuiltinId::Pop);
        functions.insert("содержит".to_string(), BuiltinId::Contains);
        functions.insert("разделить".to_string(), BuiltinId::Split);
        functions.insert("соединить".to_string(), BuiltinId::Join);
        functions.insert("сортировать".to_string(), BuiltinId::Sort);
        functions.insert("развернуть".to_string(), BuiltinId::Reverse);

        let mut operators = HashMap::new();
        operators.insert("и".to_string(), ko_token::OperatorId::LAND);
        operators.insert("или".to_string(), ko_token::OperatorId::LOR);
        operators.insert("не".to_string(), ko_token::OperatorId::LNOT);

        Self {
            locale: "ru-RU".to_string(),
            keywords,
            types,
            functions,
            operators,
        }
    }

    /// Arabic natural language profile (العربية).
    pub fn arabic() -> Self {
        use ko_token::KeywordId as K;
        let mut keywords = HashMap::new();
        keywords.insert("دالة".to_string(), K::FUNCTION);
        keywords.insert("متغير".to_string(), K::LET);
        keywords.insert("ثابت".to_string(), K::CONST);
        keywords.insert("إرجاع".to_string(), K::RETURN);
        keywords.insert("إذا".to_string(), K::IF);
        keywords.insert("وإلا".to_string(), K::ELSE);
        keywords.insert("طالما".to_string(), K::WHILE);
        keywords.insert("لكل".to_string(), K::FOR);
        keywords.insert("كرر".to_string(), K::LOOP);
        keywords.insert("في".to_string(), K::IN);
        keywords.insert("طابق".to_string(), K::MATCH);
        keywords.insert("صحيح".to_string(), K::TRUE);
        keywords.insert("كاذب".to_string(), K::FALSE);
        keywords.insert("توقف".to_string(), K::BREAK);
        keywords.insert("استمر".to_string(), K::CONTINUE);
        keywords.insert("بنية".to_string(), K::STRUCT);
        keywords.insert("استخدم".to_string(), K::USE);
        keywords.insert("مثل".to_string(), K::AS);
        keywords.insert("و".to_string(), K::AND);
        keywords.insert("أو".to_string(), K::OR);
        keywords.insert("ليس".to_string(), K::NOT);
        keywords.insert("قابل".to_string(), K::MUT);

        let mut types = HashMap::new();
        types.insert("عدد".to_string(), CanonicalType::Int64);
        types.insert("عشري".to_string(), CanonicalType::Float64);
        types.insert("منطقي".to_string(), CanonicalType::Bool);
        types.insert("نص".to_string(), CanonicalType::String);
        types.insert("حرف".to_string(), CanonicalType::Char);
        types.insert("فراغ".to_string(), CanonicalType::Unit);

        let mut functions = HashMap::new();
        functions.insert("اطبع".to_string(), BuiltinId::Print);
        functions.insert("اطبع_سطر".to_string(), BuiltinId::Println);
        functions.insert("اقرأ".to_string(), BuiltinId::Input);
        functions.insert("طول".to_string(), BuiltinId::Len);
        functions.insert("قيمة_مطلقة".to_string(), BuiltinId::Abs);
        functions.insert("أصغر".to_string(), BuiltinId::Min);
        functions.insert("أكبر".to_string(), BuiltinId::Max);
        functions.insert("جذر".to_string(), BuiltinId::Sqrt);
        functions.insert("قوة".to_string(), BuiltinId::Pow);
        functions.insert("أضف".to_string(), BuiltinId::Append);
        functions.insert("أزل".to_string(), BuiltinId::Pop);
        functions.insert("يحتوي".to_string(), BuiltinId::Contains);
        functions.insert("قسّم".to_string(), BuiltinId::Split);
        functions.insert("اربط".to_string(), BuiltinId::Join);
        functions.insert("رتب".to_string(), BuiltinId::Sort);
        functions.insert("اعكس".to_string(), BuiltinId::Reverse);

        let mut operators = HashMap::new();
        operators.insert("و".to_string(), ko_token::OperatorId::LAND);
        operators.insert("أو".to_string(), ko_token::OperatorId::LOR);
        operators.insert("ليس".to_string(), ko_token::OperatorId::LNOT);

        Self {
            locale: "ar".to_string(),
            keywords,
            types,
            functions,
            operators,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CanonicalType {
    Unit,
    Bool,
    Int8,
    Int16,
    Int32,
    Int64,
    Int128,
    UInt8,
    UInt16,
    UInt32,
    UInt64,
    UInt128,
    Float16,
    Float32,
    Float64,
    Float128,
    Char,
    String,
    Bytes,
    Self_,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BuiltinId {
    Print,
    Println,
    Input,
    Len,
    Range,
    ToInt,
    ToFloat,
    ToString,
    ToBool,
    Abs,
    Min,
    Max,
    Sqrt,
    Pow,
    Append,
    Pop,
    Contains,
    Split,
    Join,
    Sort,
    Reverse,
    Map,
    Filter,
    Reduce,
}

/// A complete language profile combining syntax + natural language
#[derive(Clone, Debug)]
pub struct LanguageProfile {
    pub name: String,
    pub syntax: SyntaxProfile,
    pub natural: NaturalLanguageProfile,
}

impl LanguageProfile {
    pub fn english_rust() -> Self {
        Self {
            name: "EnglishRust".to_string(),
            syntax: SyntaxProfile {
                block: BlockStyle::Brace,
                function: FunctionStyle::Rust,
                variable: VariableStyle::Let,
                return_type: ReturnTypePosition::After,
                indent_based: false,
                statement_terminator: TerminatorStyle::Required,
                string_interpolation: true,
            },
            natural: NaturalLanguageProfile::english(),
        }
    }

    pub fn korean_rust() -> Self {
        Self {
            name: "KoreanRust".to_string(),
            syntax: SyntaxProfile {
                block: BlockStyle::Brace,
                function: FunctionStyle::Custom("함수".to_string()),
                variable: VariableStyle::Custom("변수".to_string()),
                return_type: ReturnTypePosition::After,
                indent_based: false,
                statement_terminator: TerminatorStyle::Required,
                string_interpolation: true,
            },
            natural: NaturalLanguageProfile::korean(),
        }
    }

    pub fn korean_python() -> Self {
        Self {
            name: "KoreanPython".to_string(),
            syntax: SyntaxProfile {
                block: BlockStyle::Indent,
                function: FunctionStyle::Python,
                variable: VariableStyle::Plain,
                return_type: ReturnTypePosition::After,
                indent_based: true,
                statement_terminator: TerminatorStyle::Newline,
                string_interpolation: true,
            },
            natural: NaturalLanguageProfile::korean(),
        }
    }

    pub fn japanese_c() -> Self {
        Self {
            name: "JapaneseC".to_string(),
            syntax: SyntaxProfile {
                block: BlockStyle::Brace,
                function: FunctionStyle::Custom("関数".to_string()),
                variable: VariableStyle::Let,
                return_type: ReturnTypePosition::After,
                indent_based: false,
                statement_terminator: TerminatorStyle::Required,
                string_interpolation: true,
            },
            natural: NaturalLanguageProfile::japanese(),
        }
    }

    /// English keywords with Python-style layout (indent-based blocks,
    /// newline-terminated statements, bare assignment).
    pub fn english_python() -> Self {
        Self {
            name: "EnglishPython".to_string(),
            syntax: SyntaxProfile {
                block: BlockStyle::Indent,
                function: FunctionStyle::Python,
                variable: VariableStyle::Plain,
                return_type: ReturnTypePosition::After,
                indent_based: true,
                statement_terminator: TerminatorStyle::Newline,
                string_interpolation: true,
            },
            natural: NaturalLanguageProfile::english(),
        }
    }

    /// Profile Composition (Step 1.6): merge a `base` profile with an
    /// `override_` profile. The override wins field-wise for `syntax`,
    /// and override entries win for every natural-language map; entries
    /// present only in the base (keywords / types / functions / operators)
    /// are preserved. The composed profile takes the override's name.
    pub fn compose(base: &LanguageProfile, override_: &LanguageProfile) -> LanguageProfile {
        let merge = |base: &HashMap<String, KeywordId>, over: &HashMap<String, KeywordId>| {
            let mut m = base.clone();
            for (k, v) in over {
                m.insert(k.clone(), *v);
            }
            m
        };
        let merge_types = |base: &HashMap<String, CanonicalType>,
                           over: &HashMap<String, CanonicalType>| {
            let mut m = base.clone();
            for (k, v) in over {
                m.insert(k.clone(), *v);
            }
            m
        };
        let merge_fns = |base: &HashMap<String, BuiltinId>, over: &HashMap<String, BuiltinId>| {
            let mut m = base.clone();
            for (k, v) in over {
                m.insert(k.clone(), *v);
            }
            m
        };
        let merge_ops = |base: &HashMap<String, ko_token::OperatorId>,
                         over: &HashMap<String, ko_token::OperatorId>| {
            let mut m = base.clone();
            for (k, v) in over {
                m.insert(k.clone(), *v);
            }
            m
        };

        LanguageProfile {
            name: override_.name.clone(),
            syntax: SyntaxProfile {
                block: override_.syntax.block.clone(),
                function: override_.syntax.function.clone(),
                variable: override_.syntax.variable.clone(),
                return_type: override_.syntax.return_type.clone(),
                indent_based: override_.syntax.indent_based,
                statement_terminator: override_.syntax.statement_terminator.clone(),
                string_interpolation: override_.syntax.string_interpolation,
            },
            natural: NaturalLanguageProfile {
                locale: override_.natural.locale.clone(),
                keywords: merge(&base.natural.keywords, &override_.natural.keywords),
                types: merge_types(&base.natural.types, &override_.natural.types),
                functions: merge_fns(&base.natural.functions, &override_.natural.functions),
                operators: merge_ops(&base.natural.operators, &override_.natural.operators),
            },
        }
    }
}

/// Resolution priority for profile composition (Step 1.6). When several
/// profile sources define the same keyword/type/function, the source with
/// the highest priority wins. Ordering (lowest → highest):
///
/// `Core` < `Language` < `Custom` < `UserProfile` < `ProjectOverride`
///
/// - **Core** — the built-in canonical grammar (English keywords).
/// - **Language** — a natural-language profile (`korean()`, `spanish()`, …).
/// - **Custom** — a per-UDL custom profile shipped with a language package.
/// - **UserProfile** — a user-level `.dokdo` override (per user).
/// - **ProjectOverride** — the project's `ko.dokdo` override (highest).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProfilePriority {
    /// Built-in canonical grammar keywords (English base).
    Core,
    /// Natural-language profile (`korean()`, `spanish()`, ...).
    Language,
    /// Custom per-UDL profile shipped with a language definition.
    Custom,
    /// User-level profile (per-user `.dokdo` overrides).
    UserProfile,
    /// Project-level override (`ko.dokdo` in the project root).
    ProjectOverride,
}

impl ProfilePriority {
    /// Human-readable description of this priority level.
    pub fn description(self) -> &'static str {
        match self {
            Self::Core => "core (built-in canonical grammar)",
            Self::Language => "language (natural-language profile)",
            Self::Custom => "custom (per-UDL profile)",
            Self::UserProfile => "user profile (per-user .dokdo)",
            Self::ProjectOverride => "project override (ko.dokdo)",
        }
    }
}

impl Default for LanguageProfile {
    fn default() -> Self {
        Self::english_rust()
    }
}

// Add Custom variant for VariableStyle
impl VariableStyle {
    pub fn is_custom(&self) -> bool {
        matches!(self, Self::Custom(_))
    }
    pub fn custom_text(&self) -> Option<&str> {
        match self {
            Self::Custom(s) => Some(s),
            _ => None,
        }
    }
}
