//! Errors raised by the Co lang VM.

use crate::value::{Builtin, Obj, Value};

impl VmError {
    /// try/catch로 잡을 수 있는 오류인지 — 언어 수준 오류만 잡힌다.
    /// 스택 언더플로·잘못된 opcode 같은 VM 내부 결함과 스택 오버플로우·
    /// OOM은 무한 catch 루프를 막기 위해 전파된다.
    pub fn is_catchable(&self) -> bool {
        matches!(
            self,
            VmError::Type(_)
                | VmError::Arithmetic(_)
                | VmError::IndexOutOfBounds { .. }
                | VmError::BadKeyType
                | VmError::MissingKey(..)
                | VmError::BadIndexTarget { .. }
                | VmError::UndefinedVariable(_)
                | VmError::WrongArity(..)
                | VmError::UncaughtException(_)
                | VmError::Custom(_)
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub enum VmError {
    #[error("stack underflow")]
    StackUnderflow,
    #[error("invalid operand: {0}")]
    InvalidOperand(&'static str),
    #[error("invalid opcode byte {0:#04x}")]
    InvalidOpcode(u8),
    #[error("bad constant index {0}")]
    BadConstant(u16),
    #[error("bad function index {0}")]
    BadFunction(u16),
    #[error("bad local slot {0}")]
    BadSlot(u16),
    #[error("bad upvalue index {0}")]
    BadUpvalue(u16),
    #[error("bad jump offset {0}")]
    BadJump(usize),
    #[error("type error: {0}")]
    Type(&'static str),
    #[error("arithmetic error: {0}")]
    Arithmetic(&'static str),
    // 인터프리터 error.rs의 메시지 형식과 통일.
    #[error("index out of bounds: index {idx}, size {len}")]
    IndexOutOfBounds { idx: i64, len: usize },
    #[error("bad key type for map index")]
    BadKeyType,
    #[error("key not found: {0}")]
    MissingKey(String),
    #[error("cannot index into {kind}")]
    BadIndexTarget { kind: &'static str },
    #[error("undefined variable: {0}")]
    UndefinedVariable(String),
    #[error("{0}() expects {1} argument(s), got {2}")]
    WrongArity(
        std::borrow::Cow<'static, str>,
        std::borrow::Cow<'static, str>,
        usize,
    ),
    // UnsupportedBuiltin은 Builtin이 Display를 구현하지 않아 thiserror
    // 보간 대신 name()을 호출하는 헬퍼 형식이 필요하다 — 수동 Display.
    #[error("unsupported builtin")]
    UnsupportedBuiltin(Builtin),
    #[error("uncaught exception: {0}")]
    UncaughtException(String),
    #[error("call stack overflow (limit {0})")]
    StackOverflow(usize),
    #[error("out of memory")]
    OutOfMemory,
    #[error("{0}")]
    Custom(String),
    /// 내부 센티널 — 예외가 catch 프레임보다 바깥으로 라우팅되어 대기
    /// 중이던 중첩 exec_until의 callee 프레임이 제거됐음을 알린다.
    /// route_error가 삼키므로 사용자에게 노출되지 않는다.
    #[error("internal unwind")]
    Unwind,
}

/// Internal panic-style short-circuit used by helpers.
pub type VmResult<T> = Result<T, VmError>;

/// Human-readable rendering of a value (for `print` and error messages).
pub fn display_value(heap: &crate::heap::Heap, value: &Value) -> String {
    match value {
        // 인터프리터의 Value::Unit과 동일 개념 — 표시도 `()`로 통일.
        Value::Nil => "()".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => {
            // 인터프리터 display와 동일 — Rust 최단 왕복 표현
            // (2.0 → "2", 3.14 → "3.14").
            f.to_string()
        }
        Value::Char(c) => c.to_string(),
        Value::Str(i) => match heap.get(*i) {
            crate::value::Obj::Str(s) => s.clone(),
            _ => "<corrupt string>".to_string(),
        },
        Value::List(i) => {
            let Obj::List(items) = heap.get(*i) else {
                return "<corrupt list>".to_string();
            };
            // 문자열도 따옴표 없이 원시 표시 — 인터프리터 display()와
            // 동일(`["x"]`가 아니라 `[x]`).
            let elems: Vec<String> = items.iter().map(|v| display_value(heap, v)).collect();
            format!("[{}]", elems.join(", "))
        }
        Value::Map(i) => {
            let Obj::Map(pairs) = heap.get(*i) else {
                return "<corrupt map>".to_string();
            };
            // 맵 키도 따옴표 없이 원시 표시 — 인터프리터 `{k: v}`와 동일.
            let elems: Vec<String> = pairs
                .iter()
                .map(|(k, v)| format!("{}: {}", display_value(heap, k), display_value(heap, v)))
                .collect();
            format!("{{{}}}", elems.join(", "))
        }
        Value::Tuple(i) => {
            let Obj::Tuple(items) = heap.get(*i) else {
                return "<corrupt tuple>".to_string();
            };
            let elems: Vec<String> = items.iter().map(|v| display_value(heap, v)).collect();
            // 1-원소 튜플은 후행 콤마 — 인터프리터 `(1,)`와 동일.
            if items.len() == 1 {
                format!("({},)", elems[0])
            } else {
                format!("({})", elems.join(", "))
            }
        }
        Value::Range(lo, hi, incl) => {
            if *incl {
                format!("{lo}..={hi}")
            } else {
                format!("{lo}..{hi}")
            }
        }
        Value::Func(idx) => format!("<fn #{idx}>"),
        Value::Closure(i) => match heap.get(*i) {
            // interp display와 동일 규약 — `<lambda>` 프로토는
            // 익명 클로저로 "closure", 네임드 함수 참조는 `fn(name)`.
            crate::value::Obj::Closure { name, .. } => {
                if name == "<lambda>" {
                    "closure".to_string()
                } else {
                    format!("fn({name})")
                }
            }
            _ => "<corrupt closure>".to_string(),
        },
        Value::Builtin(b) => Builtin::from_u8(*b)
            .map(|b| format!("builtin({})", b.name()))
            .unwrap_or_else(|| "<builtin ?>".to_string()),
        Value::EnumCtor(i) => match heap.get(*i) {
            // 0-필드 변형은 생성자 값이 곧 변형 값처럼 쓰인다 — 동일 형식으로
            // 표시해 print(Color::Green)이 자연스럽게 나오게 한다.
            // Option/Result는 인터프리터 display와 맞춰 타입명 없이 출력.
            crate::value::Obj::EnumCtor {
                type_name,
                variant_name,
                ..
            } => {
                format!("{type_name}::{variant_name}")
            }
            _ => "<corrupt enum ctor>".to_string(),
        },
        Value::EnumVariant(i) => match heap.get(*i) {
            crate::value::Obj::EnumVariant {
                type_name,
                variant_name,
                fields,
            } => {
                // Option/Result — `Some(x)`/`None`/`Ok(x)`/`Err(e)` (인터프리터
                // Value::Option/Result display와 동일, 타입 접두 없음).
                if type_name == "Option" || type_name == "Result" {
                    if fields.is_empty() {
                        return variant_name.clone();
                    }
                    let inner = display_value(heap, &fields[0]);
                    return format!("{variant_name}({inner})");
                }
                if fields.is_empty() {
                    format!("{type_name}::{variant_name}")
                } else {
                    let items: Vec<String> =
                        fields.iter().map(|f| display_value(heap, f)).collect();
                    format!("{type_name}::{}({})", variant_name, items.join(", "))
                }
            }
            _ => "<corrupt enum variant>".to_string(),
        },
        Value::Struct(i) => match heap.get(*i) {
            crate::value::Obj::Struct { type_name, fields } => {
                // 인터프리터 display와 동일하게 필드명을 정렬해 안정 출력.
                let mut sorted: Vec<&(String, Value)> = fields.iter().collect();
                sorted.sort_by(|a, b| a.0.cmp(&b.0));
                let fs: Vec<String> = sorted
                    .iter()
                    .map(|(k, v)| format!("{k}: {}", display_value(heap, v)))
                    .collect();
                format!("{type_name} {{ {} }}", fs.join(", "))
            }
            _ => "<corrupt struct>".to_string(),
        },
        Value::Task(_) => "task".to_string(),
        Value::Suspend(_) => "suspend".to_string(),
        // 인터프리터 display와 동일 — channel#N / chan_wait / suspend_chan.
        Value::Channel(i) => match heap.get(*i) {
            crate::value::Obj::Channel { id, .. } => format!("channel#{id}"),
            _ => "channel".to_string(),
        },
        Value::ChanWait(_) => "chan_wait".to_string(),
        Value::SuspendChan(_) => "suspend_chan".to_string(),
    }
}

/// Truthiness — 인터프리터 `Value::is_truthy`/`builtin_bool`와 동일 규약:
/// false, nil, 0, 0.0, 빈 문자열/리스트/맵/튜플/구조체만 falsy.
/// 힙 객체의 크기 판정에 heap이 필요하다.
pub fn truthy(heap: &crate::heap::Heap, v: &Value) -> bool {
    match v {
        Value::Nil | Value::Bool(false) => false,
        Value::Bool(true) => true,
        Value::Int(i) => *i != 0,
        Value::Float(f) => *f != 0.0,
        Value::Str(idx) => match heap.get(*idx) {
            Obj::Str(s) => !s.is_empty(),
            _ => true,
        },
        Value::List(idx) => match heap.get(*idx) {
            Obj::List(l) => !l.is_empty(),
            _ => true,
        },
        Value::Map(idx) => match heap.get(*idx) {
            Obj::Map(m) => !m.is_empty(),
            _ => true,
        },
        Value::Tuple(idx) => match heap.get(*idx) {
            Obj::Tuple(t) => !t.is_empty(),
            _ => true,
        },
        Value::Struct(idx) => match heap.get(*idx) {
            Obj::Struct { fields, .. } => !fields.is_empty(),
            _ => true,
        },
        // 인터프리터 parity — Option/Result는 페이로드 재귀:
        // None→false, Some(x)/Ok(x)→x의 진리값, Err→true, 사용자 enum→true.
        Value::EnumVariant(idx) => match heap.get(*idx) {
            Obj::EnumVariant {
                type_name,
                variant_name,
                fields,
            } => {
                let is_opt = type_name == "Option";
                let is_res = type_name == "Result";
                if is_opt && variant_name == "None" {
                    return false;
                }
                if (is_opt && variant_name == "Some") || (is_res && variant_name == "Ok") {
                    return fields.first().map(|f| truthy(heap, f)).unwrap_or(true);
                }
                true
            }
            _ => true,
        },
        // bare `None`은 호출되지 않은 0-인자 생성자(EnumCtor)로 평가된다 —
        // 인터프리터의 Option(None) falsy와 동일하게 false.
        Value::EnumCtor(idx) => match heap.get(*idx) {
            Obj::EnumCtor {
                type_name,
                variant_name,
                arity,
            } => !(*arity == 0 && type_name == "Option" && variant_name == "None"),
            _ => true,
        },
        // 인터프리터 Value::Range{exhausted} → !exhausted와 동일:
        // 범위에 원소가 하나라도 있으면 truthy.
        Value::Range(lo, hi, inclusive) => {
            if *inclusive {
                lo <= hi
            } else {
                lo < hi
            }
        }
        _ => true,
    }
}

/// Structural equality (deep for heap objects).
pub fn values_equal(heap: &crate::heap::Heap, a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Nil, Value::Nil) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Int(x), Value::Float(y)) | (Value::Float(y), Value::Int(x)) => (*x as f64) == *y,
        (Value::Float(x), Value::Float(y)) => x == y,
        (Value::Char(x), Value::Char(y)) => x == y,
        (Value::Str(x), Value::Str(y)) => {
            x == y
                || match (heap.get(*x), heap.get(*y)) {
                    (Obj::Str(s1), Obj::Str(s2)) => s1 == s2,
                    _ => false,
                }
        }
        (Value::List(x), Value::List(y)) => {
            if x == y {
                return true;
            }
            match (heap.get(*x), heap.get(*y)) {
                (Obj::List(l1), Obj::List(l2)) => {
                    l1.len() == l2.len() && l1.iter().zip(l2).all(|(a, b)| values_equal(heap, a, b))
                }
                _ => false,
            }
        }
        (Value::Tuple(x), Value::Tuple(y)) => {
            if x == y {
                return true;
            }
            match (heap.get(*x), heap.get(*y)) {
                (Obj::Tuple(t1), Obj::Tuple(t2)) => {
                    t1.len() == t2.len() && t1.iter().zip(t2).all(|(a, b)| values_equal(heap, a, b))
                }
                _ => false,
            }
        }
        (Value::Map(x), Value::Map(y)) => {
            if x == y {
                return true;
            }
            match (heap.get(*x), heap.get(*y)) {
                (Obj::Map(m1), Obj::Map(m2)) => {
                    m1.len() == m2.len()
                        && m1.iter().all(|(k, v)| {
                            m2.iter().any(|(k2, v2)| {
                                values_equal(heap, k, k2) && values_equal(heap, v, v2)
                            })
                        })
                }
                _ => false,
            }
        }
        (Value::Range(l1, h1, i1), Value::Range(l2, h2, i2)) => l1 == l2 && h1 == h2 && i1 == i2,
        // 함수/클로저/빌트인/태스크 값은 인터프리터 PartialEq의
        // `_ => false`에 해당 — 동일 객체끼리의 비교(`f == f`)도
        // 항상 false다.
        (Value::Func(_), Value::Func(_)) => false,
        (Value::Closure(_), Value::Closure(_)) => false,
        (Value::Builtin(_), Value::Builtin(_)) => false,
        (Value::Task(_), Value::Task(_)) => false,
        (Value::Suspend(_), Value::Suspend(_)) => false,
        // 채널은 참조 동일성 — 같은 힙 객체면 같은 채널(tree Rc::ptr_eq 대응).
        (Value::Channel(x), Value::Channel(y)) => x == y,
        (Value::ChanWait(_), Value::ChanWait(_)) => false,
        (Value::SuspendChan(_), Value::SuspendChan(_)) => false,
        // 생성자 값의 동등은 항상 false — 인터프리터 PartialEq 규약
        // (`f == f`도 false). 동일 변형끼리의 비교는 변형 인스턴스
        // (EnumVariant) 동등 경로가 담당한다.
        (Value::EnumCtor(_), Value::EnumCtor(_)) => false,
        (Value::EnumVariant(x), Value::EnumVariant(y)) => {
            if x == y {
                return true;
            }
            match (heap.get(*x), heap.get(*y)) {
                (
                    Obj::EnumVariant {
                        type_name: t1,
                        variant_name: v1,
                        fields: f1,
                    },
                    Obj::EnumVariant {
                        type_name: t2,
                        variant_name: v2,
                        fields: f2,
                    },
                ) => {
                    t1 == t2
                        && v1 == v2
                        && f1.len() == f2.len()
                        && f1.iter().zip(f2).all(|(a, b)| values_equal(heap, a, b))
                }
                _ => false,
            }
        }
        (Value::Struct(x), Value::Struct(y)) => {
            if x == y {
                return true;
            }
            match (heap.get(*x), heap.get(*y)) {
                (
                    Obj::Struct {
                        type_name: t1,
                        fields: f1,
                    },
                    Obj::Struct {
                        type_name: t2,
                        fields: f2,
                    },
                ) => {
                    // 인터프리터 HashMap 의미론과 동일 — 필드 "집합" 비교라
                    // 리터럴 필드 나열 순서가 달라도 동등하다.
                    t1 == t2
                        && f1.len() == f2.len()
                        && f1.iter().all(|(k1, a)| {
                            f2.iter()
                                .find(|(k2, _)| k1 == k2)
                                .is_some_and(|(_, b)| values_equal(heap, a, b))
                        })
                }
                _ => false,
            }
        }
        _ => false,
    }
}

impl std::fmt::Display for crate::value::Builtin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}
