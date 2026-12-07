//! Runtime value model for the Co lang VM.

/// Builtin function ids (mirror of `co_udl::BuiltinId` order — the compiler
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
    /// `__co_istask(v)` — v가 Task면 true (desugar된 async 코드 전용).
    IsTask = 24,
    /// `__co_suspend(task, cont, [args])` — await suspend 마커 생성.
    CoSuspend = 25,
    /// `__co_await(v)` — Task를 스케줄러로 완료까지 구동.
    CoAwait = 26,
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
    /// `__co_push_rebind(list, elems...)` — 컴파일러가 `push(변수, ...)`
    /// 패턴에만 방출하는 내부 빌트인. (새 리스트, Unit) 튜플을 반환해
    /// 호출부가 변수에 재저장한다(interp try_mutating_builtin parity).
    PushRebind = 34,
    /// `__co_pop_rebind(list, ...)` — `pop(변수)` 패턴 전용.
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
    /// 수학 확장(P2 stdlib) — f64→f64 단항. co-bytecode BUILTIN_NAMES 및
    /// 인터프리터 등록 순서와 동일하게 43부터 배정한다.
    Floor = 43,
    Ceil = 44,
    Round = 45,
    Trunc = 46,
    Exp = 47,
    Ln = 48,
    Log2 = 49,
    Log10 = 50,
    Sin = 51,
    Cos = 52,
    Tan = 53,
    Asin = 54,
    Acos = 55,
    Atan = 56,
    Sinh = 57,
    Cosh = 58,
    Tanh = 59,
    Asinh = 60,
    Acosh = 61,
    Atanh = 62,
    /// `atan2(y, x)` — 첫 인자가 y(수학 관례).
    Atan2 = 63,
    Hypot = 64,
    /// 문자열 함수형 래퍼 — `s.upper()` 메서드와 동일 의미론을
    /// `upper(s)` 호출로 제공. index_of→Find, slice→Sub 별칭.
    Upper = 65,
    Lower = 66,
    Trim = 67,
    Replace = 68,
    Find = 69,
    StartsWith = 70,
    EndsWith = 71,
    Sub = 72,
    Chars = 73,
    Repeat = 74,
    StrToInt = 75,
    /// 컬렉션 확장(P2 stdlib) — 순서·discriminant는 co-bytecode
    /// BUILTIN_NAMES 및 인터프리터 등록 순서와 동일하게 76부터.
    Sum = 76,
    Product = 77,
    Flatten = 78,
    Enumerate = 79,
    Unique = 80,
    /// `any(xs, pred)`/`all(xs, pred)` — 술어 호출로 call_value 필요.
    Any = 81,
    All = 82,
    /// 파일 IO — 인터프리터 builtin_read_file/write_file/file_exists와
    /// 동일 의미론(std::fs, 실패는 Custom 오류).
    ReadFile = 83,
    WriteFile = 84,
    FileExists = 85,
    /// 컬렉션 2차 — zip/take/drop/chunk. iter_items로 iterable 수용.
    Zip = 86,
    Take = 87,
    Drop = 88,
    Chunk = 89,
    /// 파일 IO 2차 — append_file/remove_file/file_size.
    AppendFile = 90,
    RemoveFile = 91,
    FileSize = 92,
    /// 수학 확장 2차 — gcd/lcm(Int)/clamp/sign/radians/degrees(Float).
    Gcd = 93,
    Lcm = 94,
    Clamp = 95,
    Sign = 96,
    Radians = 97,
    Degrees = 98,
    /// 문자열 2차 — lines/words(리스트)/pad/center/capitalize(문자열).
    Lines = 99,
    Words = 100,
    Pad = 101,
    Center = 102,
    Capitalize = 103,
    /// 맵 유틸 — items(튜플 리스트)/get_or/merge.
    MapItems = 104,
    GetOr = 105,
    Merge = 106,
    /// 수학 확장 3차 — is_prime/next_prime/digits.
    IsPrime = 107,
    NextPrime = 108,
    Digits = 109,
    /// 문자열 확장 3차 — count/pad_start/title.
    StrCount = 110,
    PadStart = 111,
    Title = 112,
    /// 수학 확장 4차 — is_nan/is_inf/round_to/cbrt.
    IsNan = 113,
    IsInf = 114,
    RoundTo = 115,
    Cbrt = 116,
    /// 문자열 확장 4차 — partition/rpartition (3-튜플).
    Partition = 117,
    RPartition = 118,
    /// 수학 확장 5차 — fmod/copysign/exp2/expm1/log1p.
    Fmod = 119,
    Copysign = 120,
    Exp2 = 121,
    Expm1 = 122,
    Log1p = 123,
    /// 문자열 확장 5차 — strip_prefix/strip_suffix/is_alpha/is_digit/
    /// is_alnum/is_space.
    StripPrefix = 124,
    StripSuffix = 125,
    IsAlpha = 126,
    IsDigit = 127,
    IsAlnum = 128,
    IsSpace = 129,
    /// 컬렉션 확장 3차 — flat_map/take_while/drop_while/intersect/
    /// union/difference.
    FlatMap = 130,
    TakeWhile = 131,
    DropWhile = 132,
    Intersect = 133,
    Union = 134,
    Difference = 135,
    /// 파일 IO 3차 — read_lines/write_lines/copy_file/is_dir/is_file.
    ReadLines = 136,
    WriteLines = 137,
    CopyFile = 138,
    IsDir = 139,
    IsFile = 140,
    /// 수학 6차 — popcount/clz/ctz(i64 비트)/fma(f64 3인자).
    Popcount = 141,
    Clz = 142,
    Ctz = 143,
    Fma = 144,
    /// 문자열 6차 — trim_start/trim_end/chomp/swapcase.
    TrimStart = 145,
    TrimEnd = 146,
    Chomp = 147,
    Swapcase = 148,
    /// 수학 7차 — fract/recip/log(x,base)/div_euclid/rem_euclid.
    Fract = 149,
    Recip = 150,
    Log = 151,
    DivEuclid = 152,
    RemEuclid = 153,
    /// 문자열 7차 — is_upper/is_lower/is_ascii/expandtabs.
    IsUpper = 154,
    IsLower = 155,
    IsAscii = 156,
    Expandtabs = 157,
    /// 컬렉션 4차 — intersperse/find_index/count_if/min_by/max_by/sort_by.
    Intersperse = 158,
    FindIndex = 159,
    CountIf = 160,
    MinBy = 161,
    MaxBy = 162,
    SortBy = 163,
    /// 파일 IO 4차 — list_dir/make_dir/remove_dir/rename_file.
    ListDir = 164,
    MakeDir = 165,
    RemoveDir = 166,
    RenameFile = 167,
    /// 컬렉션 5차 — scan/detect/windows/rotate/minimum/maximum.
    Scan = 168,
    Detect = 169,
    Windows = 170,
    Rotate = 171,
    Minimum = 172,
    Maximum = 173,
    /// 문자열 8차 — 케이스 변환 4종 + 공통 접두/접미사.
    SnakeCase = 174,
    CamelCase = 175,
    PascalCase = 176,
    KebabCase = 177,
    CommonPrefix = 178,
    CommonSuffix = 179,
    /// 수학 8차 — round_ties_even/is_finite/signbit/next_up/next_down.
    RoundTiesEven = 180,
    IsFinite = 181,
    Signbit = 182,
    NextUp = 183,
    NextDown = 184,
    /// 파일 5차 — current_dir/path_join/base_name/dir_name/is_link.
    CurrentDir = 185,
    PathJoin = 186,
    BaseName = 187,
    DirName = 188,
    IsLink = 189,
    /// 컬렉션 6차 — group_by/partition/chunks_exact.
    GroupBy = 190,
    PartitionIf = 191,
    ChunksExact = 192,
    /// 문자열 배치1 — char_at(음수 인덱스 허용, 범위 밖 오류),
    /// substring(=sub 별칭, (start, end) 배타적). co-bytecode
    /// BUILTIN_NAMES 순서와 동일하게 193부터.
    CharAt = 193,
    Substring = 194,
    /// 컬렉션 배치2 — concat(List+List/Str+Str), mean(빈 리스트 오류),
    /// remove_at(음수 인덱스 허용, 원본 불변). co-bytecode BUILTIN_NAMES
    /// 순서와 동일하게 195부터.
    Concat = 195,
    Mean = 196,
    RemoveAt = 197,
    /// 수학 배치3 — random(Float [0,1))/randint(Int [0,n)). xorshift64*.
    Random = 198,
    RandInt = 199,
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
            25 => Self::CoSuspend,
            26 => Self::CoAwait,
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
            43 => Self::Floor,
            44 => Self::Ceil,
            45 => Self::Round,
            46 => Self::Trunc,
            47 => Self::Exp,
            48 => Self::Ln,
            49 => Self::Log2,
            50 => Self::Log10,
            51 => Self::Sin,
            52 => Self::Cos,
            53 => Self::Tan,
            54 => Self::Asin,
            55 => Self::Acos,
            56 => Self::Atan,
            57 => Self::Sinh,
            58 => Self::Cosh,
            59 => Self::Tanh,
            60 => Self::Asinh,
            61 => Self::Acosh,
            62 => Self::Atanh,
            63 => Self::Atan2,
            64 => Self::Hypot,
            65 => Self::Upper,
            66 => Self::Lower,
            67 => Self::Trim,
            68 => Self::Replace,
            69 => Self::Find,
            70 => Self::StartsWith,
            71 => Self::EndsWith,
            72 => Self::Sub,
            73 => Self::Chars,
            74 => Self::Repeat,
            75 => Self::StrToInt,
            76 => Self::Sum,
            77 => Self::Product,
            78 => Self::Flatten,
            79 => Self::Enumerate,
            80 => Self::Unique,
            81 => Self::Any,
            82 => Self::All,
            83 => Self::ReadFile,
            84 => Self::WriteFile,
            85 => Self::FileExists,
            86 => Self::Zip,
            87 => Self::Take,
            88 => Self::Drop,
            89 => Self::Chunk,
            90 => Self::AppendFile,
            91 => Self::RemoveFile,
            92 => Self::FileSize,
            93 => Self::Gcd,
            94 => Self::Lcm,
            95 => Self::Clamp,
            96 => Self::Sign,
            97 => Self::Radians,
            98 => Self::Degrees,
            99 => Self::Lines,
            100 => Self::Words,
            101 => Self::Pad,
            102 => Self::Center,
            103 => Self::Capitalize,
            104 => Self::MapItems,
            105 => Self::GetOr,
            106 => Self::Merge,
            107 => Self::IsPrime,
            108 => Self::NextPrime,
            109 => Self::Digits,
            110 => Self::StrCount,
            111 => Self::PadStart,
            112 => Self::Title,
            113 => Self::IsNan,
            114 => Self::IsInf,
            115 => Self::RoundTo,
            116 => Self::Cbrt,
            117 => Self::Partition,
            118 => Self::RPartition,
            119 => Self::Fmod,
            120 => Self::Copysign,
            121 => Self::Exp2,
            122 => Self::Expm1,
            123 => Self::Log1p,
            124 => Self::StripPrefix,
            125 => Self::StripSuffix,
            126 => Self::IsAlpha,
            127 => Self::IsDigit,
            128 => Self::IsAlnum,
            129 => Self::IsSpace,
            130 => Self::FlatMap,
            131 => Self::TakeWhile,
            132 => Self::DropWhile,
            133 => Self::Intersect,
            134 => Self::Union,
            135 => Self::Difference,
            136 => Self::ReadLines,
            137 => Self::WriteLines,
            138 => Self::CopyFile,
            139 => Self::IsDir,
            140 => Self::IsFile,
            141 => Self::Popcount,
            142 => Self::Clz,
            143 => Self::Ctz,
            144 => Self::Fma,
            145 => Self::TrimStart,
            146 => Self::TrimEnd,
            147 => Self::Chomp,
            148 => Self::Swapcase,
            149 => Self::Fract,
            150 => Self::Recip,
            151 => Self::Log,
            152 => Self::DivEuclid,
            153 => Self::RemEuclid,
            154 => Self::IsUpper,
            155 => Self::IsLower,
            156 => Self::IsAscii,
            157 => Self::Expandtabs,
            158 => Self::Intersperse,
            159 => Self::FindIndex,
            160 => Self::CountIf,
            161 => Self::MinBy,
            162 => Self::MaxBy,
            163 => Self::SortBy,
            164 => Self::ListDir,
            165 => Self::MakeDir,
            166 => Self::RemoveDir,
            167 => Self::RenameFile,
            168 => Self::Scan,
            169 => Self::Detect,
            170 => Self::Windows,
            171 => Self::Rotate,
            172 => Self::Minimum,
            173 => Self::Maximum,
            174 => Self::SnakeCase,
            175 => Self::CamelCase,
            176 => Self::PascalCase,
            177 => Self::KebabCase,
            178 => Self::CommonPrefix,
            179 => Self::CommonSuffix,
            180 => Self::RoundTiesEven,
            181 => Self::IsFinite,
            182 => Self::Signbit,
            183 => Self::NextUp,
            184 => Self::NextDown,
            185 => Self::CurrentDir,
            186 => Self::PathJoin,
            187 => Self::BaseName,
            188 => Self::DirName,
            189 => Self::IsLink,
            190 => Self::GroupBy,
            191 => Self::PartitionIf,
            192 => Self::ChunksExact,
            193 => Self::CharAt,
            194 => Self::Substring,
            195 => Self::Concat,
            196 => Self::Mean,
            197 => Self::RemoveAt,
            198 => Self::Random,
            199 => Self::RandInt,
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
            Self::IsTask => "__co_istask",
            Self::CoSuspend => "__co_suspend",
            Self::CoAwait => "__co_await",
            Self::Spawn => "spawn",
            Self::Cancel => "cancel",
            Self::IsDone => "is_done",
            Self::Select => "select",
            Self::Get => "get",
            Self::ToChar => "char",
            Self::Assert => "assert",
            Self::PushRebind => "__co_push_rebind",
            Self::PopRebind => "__co_pop_rebind",
            Self::Channel => "channel",
            Self::Send => "send",
            Self::Recv => "recv",
            Self::TryRecv => "try_recv",
            Self::Close => "close",
            Self::IsClosed => "is_closed",
            Self::Stream => "stream",
            Self::Floor => "floor",
            Self::Ceil => "ceil",
            Self::Round => "round",
            Self::Trunc => "trunc",
            Self::Exp => "exp",
            Self::Ln => "ln",
            Self::Log2 => "log2",
            Self::Log10 => "log10",
            Self::Sin => "sin",
            Self::Cos => "cos",
            Self::Tan => "tan",
            Self::Asin => "asin",
            Self::Acos => "acos",
            Self::Atan => "atan",
            Self::Sinh => "sinh",
            Self::Cosh => "cosh",
            Self::Tanh => "tanh",
            Self::Asinh => "asinh",
            Self::Acosh => "acosh",
            Self::Atanh => "atanh",
            Self::Atan2 => "atan2",
            Self::Hypot => "hypot",
            Self::Gcd => "gcd",
            Self::Lcm => "lcm",
            Self::Clamp => "clamp",
            Self::Sign => "sign",
            Self::Radians => "radians",
            Self::Degrees => "degrees",
            Self::Upper => "upper",
            Self::Lower => "lower",
            Self::Trim => "trim",
            Self::Replace => "replace",
            Self::Find => "find",
            Self::StartsWith => "starts_with",
            Self::EndsWith => "ends_with",
            Self::Sub => "sub",
            Self::Chars => "chars",
            Self::Repeat => "repeat",
            Self::StrToInt => "to_int",
            Self::Sum => "sum",
            Self::Product => "product",
            Self::Flatten => "flatten",
            Self::Enumerate => "enumerate",
            Self::Unique => "unique",
            Self::Any => "any",
            Self::All => "all",
            Self::ReadFile => "read_file",
            Self::WriteFile => "write_file",
            Self::FileExists => "file_exists",
            Self::Zip => "zip",
            Self::Take => "take",
            Self::Drop => "drop",
            Self::Chunk => "chunk",
            Self::AppendFile => "append_file",
            Self::RemoveFile => "remove_file",
            Self::FileSize => "file_size",
            Self::Lines => "lines",
            Self::Words => "words",
            Self::Pad => "pad",
            Self::Center => "center",
            Self::Capitalize => "capitalize",
            Self::MapItems => "items",
            Self::GetOr => "get_or",
            Self::Merge => "merge",
            Self::IsPrime => "is_prime",
            Self::NextPrime => "next_prime",
            Self::Digits => "digits",
            Self::StrCount => "count",
            Self::PadStart => "pad_start",
            Self::Title => "title",
            Self::IsNan => "is_nan",
            Self::IsInf => "is_inf",
            Self::RoundTo => "round_to",
            Self::Cbrt => "cbrt",
            Self::Partition => "partition",
            Self::RPartition => "rpartition",
            Self::Fmod => "fmod",
            Self::Copysign => "copysign",
            Self::Exp2 => "exp2",
            Self::Expm1 => "expm1",
            Self::Log1p => "log1p",
            Self::StripPrefix => "strip_prefix",
            Self::StripSuffix => "strip_suffix",
            Self::IsAlpha => "is_alpha",
            Self::IsDigit => "is_digit",
            Self::IsAlnum => "is_alnum",
            Self::IsSpace => "is_space",
            Self::FlatMap => "flat_map",
            Self::TakeWhile => "take_while",
            Self::DropWhile => "drop_while",
            Self::Intersect => "intersect",
            Self::Union => "union",
            Self::Difference => "difference",
            Self::ReadLines => "read_lines",
            Self::WriteLines => "write_lines",
            Self::CopyFile => "copy_file",
            Self::IsDir => "is_dir",
            Self::IsFile => "is_file",
            Self::Popcount => "popcount",
            Self::Clz => "clz",
            Self::Ctz => "ctz",
            Self::Fma => "fma",
            Self::TrimStart => "trim_start",
            Self::TrimEnd => "trim_end",
            Self::Chomp => "chomp",
            Self::Swapcase => "swapcase",
            Self::Fract => "fract",
            Self::Recip => "recip",
            Self::Log => "log",
            Self::DivEuclid => "div_euclid",
            Self::RemEuclid => "rem_euclid",
            Self::IsUpper => "is_upper",
            Self::IsLower => "is_lower",
            Self::IsAscii => "is_ascii",
            Self::Expandtabs => "expandtabs",
            Self::Intersperse => "intersperse",
            Self::FindIndex => "find_index",
            Self::CountIf => "count_if",
            Self::MinBy => "min_by",
            Self::MaxBy => "max_by",
            Self::SortBy => "sort_by",
            Self::ListDir => "list_dir",
            Self::MakeDir => "make_dir",
            Self::RemoveDir => "remove_dir",
            Self::RenameFile => "rename_file",
            Self::Scan => "scan",
            Self::Detect => "detect",
            Self::Windows => "windows",
            Self::Rotate => "rotate",
            Self::Minimum => "minimum",
            Self::Maximum => "maximum",
            Self::SnakeCase => "snake_case",
            Self::CamelCase => "camel_case",
            Self::PascalCase => "pascal_case",
            Self::KebabCase => "kebab_case",
            Self::CommonPrefix => "common_prefix",
            Self::CommonSuffix => "common_suffix",
            Self::RoundTiesEven => "round_ties_even",
            Self::IsFinite => "is_finite",
            Self::Signbit => "signbit",
            Self::NextUp => "next_up",
            Self::NextDown => "next_down",
            Self::CurrentDir => "current_dir",
            Self::PathJoin => "path_join",
            Self::BaseName => "base_name",
            Self::DirName => "dir_name",
            Self::IsLink => "is_link",
            Self::GroupBy => "group_by",
            Self::PartitionIf => "partition_if",
            Self::ChunksExact => "chunks_exact",
            Self::CharAt => "char_at",
            Self::Substring => "substring",
            Self::Concat => "concat",
            Self::Mean => "mean",
            Self::RemoveAt => "remove_at",
            Self::Random => "random",
            Self::RandInt => "randint",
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
    /// 이 객체가 직접 참조하는 GC 자식 — `(Value 자식, 힙 인덱스 자식)`.
    /// 할당 시점에 아직 다른 루트에 없을 수 있는 자식(생성자 로컬에서
    /// 막 꺼낸 값 등)을 mark-sweep 루트로 등록하기 위해 사용한다.
    /// heap.rs `collect`의 추적 규칙과 반드시 일치해야 한다.
    pub fn gc_children(&self) -> (Vec<Value>, Vec<u32>) {
        let mut vals = Vec::new();
        let mut idxs = Vec::new();
        match self {
            Obj::Str(_) | Obj::EnumCtor { .. } | Obj::Upvalue(UpvalState::Open(_)) => {}
            Obj::List(items) | Obj::Tuple(items) => vals.extend_from_slice(items),
            Obj::Map(pairs) => {
                for (k, v) in pairs {
                    vals.push(*k);
                    vals.push(*v);
                }
            }
            Obj::Closure { upvalues, .. } => idxs.extend_from_slice(upvalues),
            Obj::Upvalue(UpvalState::Closed(v)) => vals.push(*v),
            Obj::EnumVariant { fields, .. } => vals.extend_from_slice(fields),
            Obj::Struct { fields, .. } => {
                for (_, v) in fields {
                    vals.push(*v);
                }
            }
            Obj::Task(t) => {
                if let Some(c) = &t.cont {
                    vals.push(*c);
                }
                vals.extend_from_slice(&t.args);
                match &t.waiting_on {
                    Some(WaitTarget::Task(w)) | Some(WaitTarget::Chan(w)) => idxs.push(*w),
                    None => {}
                }
                match &t.result {
                    Some(Ok(v)) => vals.push(*v),
                    Some(Err(e)) => {
                        if let Some(v) = &e.thrown {
                            vals.push(*v);
                        }
                    }
                    None => {}
                }
            }
            Obj::Suspend { on, cont, args } => {
                idxs.push(*on);
                vals.push(*cont);
                vals.extend_from_slice(args);
            }
            Obj::SuspendChan { ch, cont, args } => {
                idxs.push(*ch);
                vals.push(*cont);
                vals.extend_from_slice(args);
            }
            Obj::Channel { queue, .. } => vals.extend(queue.iter().copied()),
        }
        (vals, idxs)
    }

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
