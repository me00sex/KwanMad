//! Runtime value model for the KO Lang VM.

/// Builtin function ids (mirror of `ko_udl::BuiltinId` order — the compiler
/// emits these as `GetBuiltin` operands).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Builtin {
    Print = 0,
    Println = 1,
    Input = 2,
    Len = 3,
    Range = 4,
    ToInt = 5,
    ToFloat = 6,
    ToString = 7,
    ToBool = 8,
    Abs = 9,
    Min = 10,
    Max = 11,
    Sqrt = 12,
    Pow = 13,
    Append = 14,
    Pop = 15,
    Contains = 16,
    Split = 17,
    Join = 18,
    Sort = 19,
    Reverse = 20,
    Map = 21,
    Filter = 22,
    Reduce = 23,
    /// `__ko_istask(v)` — v가 Task면 true (desugar된 async 코드 전용).
    IsTask = 24,
    /// `__ko_suspend(task, cont, [args])` — await suspend 마커 생성.
    KoSuspend = 25,
    /// `__ko_await(v)` — Task를 스케줄러로 완료까지 구동.
    KoAwait = 26,
    /// `spawn(f, args...)` — 호출 결과를 태스크로 생성(비동기 함수용).
    Spawn = 27,
    /// `cancel(t)` — 태스크에 협조적 취소 요청(다음 poll 경계에서 종료).
    Cancel = 28,
    /// `is_done(t)` — 태스크 완료 여부 non-blocking 조회.
    IsDone = 29,
    /// `select([t1, ...])` — 먼저 완료된 태스크의 인덱스 반환.
    Select = 30,
    /// `get(coll, key)` — 리스트/문자열/맵 공용 인덱스 접근 빌트인.
    Get = 31,
    /// `char(v)` — int/문자/한 글자 문자열을 char로 변환.
    ToChar = 32,
    /// `assert(cond)` — falsy면 "assertion failed: <표시>" 오류.
    Assert = 33,
    /// `__ko_push_rebind(list, elems...)` — 컴파일러가 `push(변수, ...)`
    /// 패턴에만 방출하는 내부 빌트인. (새 리스트, Unit) 튜플을 반환해
    /// 호출부가 변수에 재저장한다(interp try_mutating_builtin parity).
    PushRebind = 34,
    /// `__ko_pop_rebind(list, ...)` — `pop(변수)` 패턴 전용.
    /// (새 리스트, 꺼낸 원소) 튜플을 반환한다.
    PopRebind = 35,
    /// `channel()` — 새 unbounded MPMC 채널 생성.
    Channel = 36,
    /// `send(ch, v)` — 큐에 추가(항상 즉시 반환).
    Send = 37,
    /// `recv(ch)` — 값 수신. 빈 채널이면 ChanWait 마커 반환.
    Recv = 38,
    /// `try_recv(ch)` — 비어있으면 None, 아니면 Some(v) 즉시 반환.
    TryRecv = 39,
    /// `close(ch)` — 채널 닫기.
    Close = 40,
    /// `is_closed(ch)` — 닫힘 여부.
    IsClosed = 41,
    /// `stream(f)` — 채널 생성 후 f(ch)를 태스크/즉시 호출, 채널 반환.
    Stream = 42,
}

impl Builtin {
    pub fn from_u8(b: u8) -> Option<Self> {
        Some(match b {
            0 => Self::Print,
            1 => Self::Println,
            2 => Self::Input,
            3 => Self::Len,
            4 => Self::Range,
            5 => Self::ToInt,
            6 => Self::ToFloat,
            7 => Self::ToString,
            8 => Self::ToBool,
            9 => Self::Abs,
            10 => Self::Min,
            11 => Self::Max,
            12 => Self::Sqrt,
            13 => Self::Pow,
            14 => Self::Append,
            15 => Self::Pop,
            16 => Self::Contains,
            17 => Self::Split,
            18 => Self::Join,
            19 => Self::Sort,
            20 => Self::Reverse,
            21 => Self::Map,
            22 => Self::Filter,
            23 => Self::Reduce,
            24 => Self::IsTask,
            25 => Self::KoSuspend,
            26 => Self::KoAwait,
            27 => Self::Spawn,
            28 => Self::Cancel,
            29 => Self::IsDone,
            30 => Self::Select,
            31 => Self::Get,
            32 => Self::ToChar,
            33 => Self::Assert,
            34 => Self::PushRebind,
            35 => Self::PopRebind,
            36 => Self::Channel,
            37 => Self::Send,
            38 => Self::Recv,
            39 => Self::TryRecv,
            40 => Self::Close,
            41 => Self::IsClosed,
            42 => Self::Stream,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Print => "print",
            Self::Println => "println",
            Self::Input => "input",
            Self::Len => "len",
            Self::Range => "range",
            Self::ToInt => "int",
            Self::ToFloat => "float",
            Self::ToString => "str",
            Self::ToBool => "bool",
            Self::Abs => "abs",
            Self::Min => "min",
            Self::Max => "max",
            Self::Sqrt => "sqrt",
            Self::Pow => "pow",
            Self::Append => "append",
            Self::Pop => "pop",
            Self::Contains => "contains",
            Self::Split => "split",
            Self::Join => "join",
            Self::Sort => "sort",
            Self::Reverse => "reverse",
            Self::Map => "map",
            Self::Filter => "filter",
            Self::Reduce => "reduce",
            Self::IsTask => "__ko_istask",
            Self::KoSuspend => "__ko_suspend",
            Self::KoAwait => "__ko_await",
            Self::Spawn => "spawn",
            Self::Cancel => "cancel",
            Self::IsDone => "is_done",
            Self::Select => "select",
            Self::Get => "get",
            Self::ToChar => "char",
            Self::Assert => "assert",
            Self::PushRebind => "__ko_push_rebind",
            Self::PopRebind => "__ko_pop_rebind",
            Self::Channel => "channel",
            Self::Send => "send",
            Self::Recv => "recv",
            Self::TryRecv => "try_recv",
            Self::Close => "close",
            Self::IsClosed => "is_closed",
            Self::Stream => "stream",
        }
    }
}

/// A runtime value. Heap-backed objects are referenced by index into the
/// VM's [`crate::heap::Heap`]; small values are inline (copyable, no
/// allocation). No raw pointers — the memory-safety design principle holds.
#[derive(Clone, Copy, Debug)]
pub enum Value {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Char(char),
    /// Heap-allocated string.
    Str(u32),
    /// Heap-allocated list.
    List(u32),
    /// Heap-allocated map (insertion-ordered).
    Map(u32),
    /// Heap-allocated tuple.
    Tuple(u32),
    /// Inclusive range `lo..=hi` (exclusive when `false`), step 1.
    Range(i64, i64, bool),
    /// Module function (not heap-allocated).
    Func(u16),
    /// Closure (heap object holding function index + upvalues).
    Closure(u32),
    /// Builtin function.
    Builtin(u8),
    /// Enum variant constructor (heap object: type + variant name + arity).
    EnumCtor(u32),
    /// Enum variant instance (heap object: type + variant name + fields).
    EnumVariant(u32),
    /// Struct instance (heap object: type name + ordered field pairs).
    Struct(u32),
    /// `async fn` 호출이 반환하는 태스크 핸들 (heap: Obj::Task).
    Task(u32),
    /// 태스크 suspend 마커 (heap: Obj::Suspend) — poll이 해석해
    /// waiting_on/cont/args를 갱신한다.
    Suspend(u32),
    /// 채널 핸들 (heap: Obj::Channel) — send/recv/try_recv/close/is_closed 대상.
    Channel(u32),
    /// `recv`가 빈 채널에서 반환하는 awaitable 마커 — 채널 힙 인덱스를
    /// 직접 가리킨다(별도 객체 불필요 — GC 추적만 추가).
    ChanWait(u32),
    /// 채널 대기 suspend 마커 (heap: Obj::SuspendChan).
    SuspendChan(u32),
}

/// An upvalue: either still open (pointing at a stack slot) or closed
/// (captured value moved into the object).
#[derive(Clone, Debug)]
pub enum UpvalState {
    Open(usize),
    Closed(Value),
}

/// A heap object traced by the GC.
#[derive(Clone, Debug)]
pub enum Obj {
    Str(String),
    List(Vec<Value>),
    Map(Vec<(Value, Value)>),
    Tuple(Vec<Value>),
    Closure {
        func: u16,
        upvalues: Vec<u32>,
        /// FunctionProto.name 스냅샷 — display 시 interp
        /// `fn(name)`/`closure` 형식으로 해석한다(`<lambda>`→closure).
        name: String,
    },
    Upvalue(UpvalState),
    /// Enum variant constructor — `Color` 타입의 `Green` 변형 생성자.
    EnumCtor {
        type_name: String,
        variant_name: String,
        arity: u8,
    },
    /// Enum variant instance — `Color::Rgb(255, 0, 0)`의 평가 결과.
    EnumVariant {
        type_name: String,
        variant_name: String,
        fields: Vec<Value>,
    },
    /// Struct instance — 선언 순서를 보존하는 (이름, 값) 쌍 목록.
    Struct {
        type_name: String,
        fields: Vec<(String, Value)>,
    },
    /// 실행 중인 비동기 태스크.
    Task(TaskState),
    /// suspend 마커 — `on` 태스크 완료 시 `args` 마지막 슬롯을 결과로
    /// 치환해 `cont`를 재호출한다.
    Suspend {
        on: u32,
        cont: Value,
        args: Vec<Value>,
    },
    /// 채널 대기 suspend 마커 — 채널 큐가 비어있지 않거나 닫히면 깨어나
    /// `args` 마지막 슬롯에 수신값(또는 None)을 넣고 `cont`를 재호출한다.
    SuspendChan {
        ch: u32,
        cont: Value,
        args: Vec<Value>,
    },
    /// unbounded MPMC 채널 — send는 절대 블록하지 않고 recv만 블록한다.
    Channel {
        queue: std::collections::VecDeque<Value>,
        closed: bool,
        /// 데드락 진단 표시용 식별자.
        id: u64,
    },
}

/// 채널 식별자 카운터 — deadlock 보고서의 `channel#N` 표시용.
static NEXT_CHAN_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub fn next_channel_id() -> u64 {
    NEXT_CHAN_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// 태스크의 대기 대상 — 자식 태스크 완료 또는 채널 준비(상호 배타).
#[derive(Clone, Copy, Debug)]
pub enum WaitTarget {
    Task(u32),
    Chan(u32),
}

/// 태스크 한 개의 실행 상태 — 인터프리터의 TaskInner과 동일 규약.
#[derive(Clone, Debug)]
pub struct TaskState {
    /// 다음에 호출할 세그먼트 함수 값(Func/Closure).
    pub cont: Option<Value>,
    /// cont에 전달할 인자 — 마지막 슬롯은 await 결과 자리.
    pub args: Vec<Value>,
    /// 현재 대기 대상(태스크 또는 채널).
    pub waiting_on: Option<WaitTarget>,
    /// 완료 결과 — Err는 메시지 + throw 표시값(가능 시, catch 재표면화용).
    pub result: Option<Result<Value, TaskError>>,
    /// poll 진행 중 플래그 — 중첩 await 재진입 방지.
    pub in_poll: bool,
    /// cancel() 요청 — 다음 poll 경계에서 태스크를 에러로 종료한다.
    pub cancelled: bool,
}

/// 태스크 실패 정보 — `thrown`은 throw된 원본 Value로, await가
/// 동일 값으로 재throw해 catch가 문자열 변환 없이 원본을 받게 한다
/// (인터프리터 parity — 이전엔 표시 문자열만 보존해 "uncaught
/// exception: " 접두사가 catch 바인딩에 새어 나갔다).
#[derive(Clone, Debug)]
pub struct TaskError {
    pub message: String,
    pub thrown: Option<Value>,
}

impl TaskState {
    pub fn new(cont: Value, args: Vec<Value>) -> Self {
        Self {
            cont: Some(cont),
            args,
            waiting_on: None,
            result: None,
            in_poll: false,
            cancelled: false,
        }
    }
}

impl Obj {
    pub fn kind(&self) -> &'static str {
        match self {
            Obj::Str(_) => "string",
            Obj::List(_) => "list",
            Obj::Map(_) => "map",
            Obj::Tuple(_) => "tuple",
            Obj::Closure { .. } => "closure",
            Obj::Upvalue(_) => "upvalue",
            Obj::EnumCtor { .. } => "enum constructor",
            Obj::EnumVariant { .. } => "enum variant",
            Obj::Struct { .. } => "struct",
            Obj::Task(_) => "task",
            Obj::Suspend { .. } => "suspend",
            Obj::SuspendChan { .. } => "suspend_chan",
            Obj::Channel { .. } => "channel",
        }
    }
}
