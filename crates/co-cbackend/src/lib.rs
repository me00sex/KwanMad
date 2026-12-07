//! Co lang C backend — AST를 C11 소스로 트랜스파일한다.
//!
//! `co-cli`의 `co build --backend c`가 사용하는 독립 크레이트.
//! 값 모델: i64/f64/char* 슬롯 + 태그드 컬렉션(co_list_t/co_map_t).

// ---------------------------------------------------------------------------
// C backend (CEmitter)
// ---------------------------------------------------------------------------

mod emit_expr;
mod emit_stmt;
mod runtime_prelude;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NameKind {
    Param,
    Local,
    Func,
    /// struct/enum 등 사용자 타입명 — `co_s_` 접두사.
    Type,
}

/// 방출 대기 중인 람다 — (co_lam_N 번호, Lambda AST, 캡처(심볼,C타입)).
/// 람다 캡처 슬롯 하나 — ctype 외에 coll/char/enum/closure 종류도
/// 함께 보존한다. emit_lambda_def가 심볼 테이블을 clear하므로
/// 복원 시 이 메타로 재등록해야 lambda 본문의 Index/println/match
/// 디스패치가 캡처 변수의 실제 타입을 알 수 있다.
#[derive(Clone)]
struct Capture {
    sym: co_symbol::SymbolId,
    ctype: String,
    coll: u8,
    is_char: bool,
    is_enum: bool,
    is_closure: bool,
}

/// 파라미터 시딩 복원 토큰 — (심볼, var_types, bool, char, enum,
/// coll, tuple_tys, map_lit_vals, dyn_sig_syms) 이전 값 스냅샷.
type ParamSeed = (
    co_symbol::SymbolId,
    Option<String>,
    bool,
    bool,
    bool,
    Option<u8>,
    Option<(Vec<TupleElem>, bool)>,
    Option<Vec<(co_ast::LitKind, TupleElem)>>,
    Option<String>,
    Option<u8>,
    Option<TupleElem>,
    Option<TupleElem>,
);

struct PendingLambda {
    n: usize,
    lam: co_ast::Lambda,
    caps: Vec<Capture>,
    /// HOF 호출부의 원소 종류 특수화 — Some이면 타입 없는 파라미터를
    /// 이 TupleElem으로 디코드한다(map/filter는 원소, reduce는
    /// (acc, 원소)). 인덱스가 파라미터 위치에 대응.
    spec: Option<Vec<TupleElem>>,
}

/// match arm 바인딩의 타입 테이블 섀도 — SymbolId가 이름 intern이라
/// `let r`(enum)와 패턴 바인딩 `r`가 같은 ID를 공유한다. arm 본문
/// 방출 동안 바인딩 심볼의 coll/var_types/char/enum/closure/task
/// 항목을 제거했다가 복원해 외부 변수의 속성이 새어나가지 않게 한다.
struct SymShadow {
    sym: co_symbol::SymbolId,
    coll: Option<u8>,
    var_ty: Option<String>,
    task_ret: Option<String>,
    flags: u8,
}

/// enum 필드 타입 — (C 타입명, is_enum). "f64"/"char*"는 런타임
/// 타입 태그로 co_enum_show가 표시 형식을 고른다.
type EnumFieldTy = (String, bool);

/// __co_suspend 스캔 컨텍스트 — let 바인딩(av 역추적), 현재 세그먼트의
/// 파라미터 타입(orig 선언 + 기기록 carried), 소유 async fn 반환형.
struct SuspendScanCtx<'a> {
    lets: std::collections::HashMap<co_symbol::SymbolId, &'a co_ast::Expr>,
    ptys: std::collections::HashMap<co_symbol::SymbolId, String>,
    owner_ret: Option<String>,
}

/// 루프 본문의 break/continue 방출 방식 — 일반 C 루프는 break/continue
/// 문, 튜플 for-in 언롤(블록 나열)은 goto 라벨로 변환한다.
#[derive(Clone)]
enum FlowKind {
    Plain,
    Unroll { brk: String, cont: String },
}

/// 튜플 원소의 정적 분류 — 비동종 튜플의 인덱스 타입·표시 판별용.
/// i64 슬롯에 저장되는 값의 표시/디코드 방법을 원소별로 기록한다.
#[derive(Clone, PartialEq)]
enum TupleElem {
    Char,
    Int,
    F64,
    Str,
    Bool,
    Enum,
    Struct(String),
    /// 중첩 시퀀스 — 원소별 종류와 튜플/리스트 구분을 재귀 보존한다.
    /// 빈 Vec은 원소 미추적(동적/비리터럴) — 표시 시 co_list_show/
    /// co_map_show 폴백으로 내려간다.
    Seq(Vec<TupleElem>, bool),
    /// 중첩 맵 — 키별 원소 종류를 재귀 보존. 빈 Vec은 원소 미추적.
    MapV(Vec<(co_ast::LitKind, TupleElem)>),
    /// 런타임 시그니처 — 정적 종류를 알 수 없지만 맵 엔트리에 저장된
    /// sig 문자열을 담은 C 변수/표현식 이름(예: `_co_sig_3`). 맵 for-in
    /// 쌍의 비추적 값 슬롯에 사용 — co_show_node_sig가 런타임 디코드.
    Dyn(String),
    /// 중첩 Option/Result 페이로드 — kind(1=Option, 2=Result)와
    /// 내부 Ok/Some·Err 페이로드 종류를 재귀 보존한다.
    /// `Some(Some(1)).unwrap().unwrap()` 같은 중첩 해제 추적용.
    OptRes(u8, Option<Box<TupleElem>>, Option<Box<TupleElem>>),
    /// 채널 값 — i64 슬롯의 co_chan_t 포인터. 표시 sig는 'h'.
    Channel,
}

/// TupleElem 동종 합치기 — 정확히 같으면 그대로, OptRes는 kind가
/// 같으면 페이로드를 재귀 합친다(한쪽 미추적 None은 다른 쪽을
/// 계승 — `[Some(1), None]`의 원소 종류는 Option<Int>). 그 외
/// 종류 불일치는 None(원소 종류 미확정).
fn unify_tuple_elem(a: &TupleElem, b: &TupleElem) -> Option<TupleElem> {
    if a == b {
        return Some(a.clone());
    }
    if let (TupleElem::OptRes(k1, p1, e1), TupleElem::OptRes(k2, p2, e2)) = (a, b) {
        if k1 == k2 {
            let u = |x: &Option<Box<TupleElem>>, y: &Option<Box<TupleElem>>| match (x, y) {
                (Some(x), Some(y)) => unify_tuple_elem(x, y).map(Box::new),
                (Some(x), None) | (None, Some(x)) => Some(x.clone()),
                (None, None) => None,
            };
            return Some(TupleElem::OptRes(*k1, u(p1, p2), u(e1, e2)));
        }
    }
    None
}

/// Option/Result 페이로드 종류 쌍 — (Ok/Some, Err).
type OptResPay = (Option<TupleElem>, Option<TupleElem>);

/// struct Option/Result 필드 프리스캔 관측 맵 —
/// (struct C 이름, 필드명) → 페이로드·에러 페이로드 원소.
type OptResObs =
    std::collections::HashMap<(String, co_symbol::SymbolId), (Vec<TupleElem>, Vec<TupleElem>)>;

/// 페이로드 미추적 unwrap의 런타임 sig 선언 결과 — Safe는
/// 이미 초기화된 sig 변수, Impure는 stmt-expr 안에서 대입할
/// 미초기화 변수와 unwrap 디스패치 정보(수신자가 중복 평가
/// 불가라 sig와 값을 한 번의 평가로 묶어야 한다).
enum UnwrapSigDecl {
    Safe(String),
    Impure {
        sign: String,
        kind: u8,
        is_err: bool,
    },
}

impl UnwrapSigDecl {
    fn sign(&self) -> &str {
        match self {
            Self::Safe(s) | Self::Impure { sign: s, .. } => s,
        }
    }
}

/// struct 필드가 담는 컬렉션의 정적 종류 — struct 리터럴
/// 프리스캔으로 기록해 co_show_{Struct} 표시·`r.f[i]`·
/// `println(r.f)` 역조회에 사용한다.
#[derive(Clone, PartialEq)]
enum FieldSeq {
    Seq(Vec<TupleElem>, bool),
    Map(Vec<(co_ast::LitKind, TupleElem)>),
}

/// enum 변형 필드 위치의 관측 상태 — Unseen은 미관측(첫 Some 수용),
/// Val은 합의된 종류, Poison은 상충 관측으로 영구 무효화.
#[derive(Clone, PartialEq)]
enum SigSlot {
    Unseen,
    Val(FieldSeq),
    Poison,
}

/// fn/람다 반환 시퀀스의 정적 종류 — Concrete은 원소 타입이 확정,
/// Param(i)는 반환식이 i번째 파라미터(또는 그에 의존하는 호출)에
/// 의존할 때 호출부의 인자 종류로 치환하기 위한 지연 형태.
/// fn_ret_seq와 람다 반환 추론에 공용.
#[derive(Clone, PartialEq)]
enum FnRetSeq {
    Concrete(Vec<TupleElem>, bool),
    Param(usize),
}

/// 리스트 원소 접근의 인덱스 형태 — `get(i)`는 인덱스 Expr,
/// `first`/`last`는 합성 접근(정적 종류는 0번/동종 추정, 방출부가
/// 런타임 인덱스 식을 만든다).
#[derive(Clone, Copy)]
enum ElemIdx<'e> {
    Expr(&'e co_ast::Expr),
    First,
    Last,
}

/// 런타임 sig 조회의 인덱스 형태 — Expr는 emit_expr(리스트)/
/// emit_map_key(맵)로, First/Last는 합성 인덱스(0 / len-1)를 방출.
#[derive(Clone, Copy)]
enum SigIx<'e> {
    E(&'e co_ast::Expr),
    First,
    Last,
}

struct CEmitter<'a> {
    sym_map_param: std::collections::HashMap<co_symbol::SymbolId, String>,
    sym_map_local: std::collections::HashMap<co_symbol::SymbolId, String>,
    sym_map_func: std::collections::HashMap<co_symbol::SymbolId, String>,
    sym_map_type: std::collections::HashMap<co_symbol::SymbolId, String>,
    /// struct SymbolId → [(필드 SymbolId, C 타입)] 선언 순서 —
    /// StructLiteral 방출과 Named 타입 해석에 사용.
    struct_fields:
        std::collections::HashMap<co_symbol::SymbolId, Vec<(co_symbol::SymbolId, String)>>,
    /// struct C 이름 → [(필드 SymbolId, C 타입)] — var_types의
    /// "struct {cname}"에서 필드 접근(expr_c_type E::Field)의 타입을
    /// 역조회하기 위한 보조 테이블.
    struct_fields_by_cname: std::collections::HashMap<String, Vec<(co_symbol::SymbolId, String)>>,
    /// (struct C 이름, 필드 SymbolId) → 필드가 enum 타입인지 —
    /// `h.e` 같은 struct 필드 접근이 enum 값을 산출하는지
    /// enum_kind_of_expr가 판별하는 데 사용.
    struct_field_enums: std::collections::HashSet<(String, co_symbol::SymbolId)>,
    /// (struct C 이름, 필드 SymbolId) → Option/Result 필드의
    /// OptRes 원소 종류 — `b.v.unwrap()` 같은 struct 필드 접근의
    /// 프리앰블 메서드 디스패치·페이로드 추적용.
    struct_field_optres: std::collections::HashMap<(String, co_symbol::SymbolId), TupleElem>,
    /// (struct C 이름, 필드 SymbolId) → bool/char 필드 — `p.ok`의
    /// println true/false·문자 표시 디스패치용(C 타입은 int/i64라
    /// c_type만으로는 구분 불가).
    struct_field_bools: std::collections::HashSet<(String, co_symbol::SymbolId)>,
    struct_field_chars: std::collections::HashSet<(String, co_symbol::SymbolId)>,
    /// (struct C 이름, 필드 SymbolId) → 필드의 컬렉션 종류 —
    /// struct 리터럴 프리스캔 결과. 시그니처 문자열로 직렬화해
    /// co_show_typed 런타임 디코더에 넘긴다.
    struct_field_seqs: std::collections::HashMap<(String, co_symbol::SymbolId), FieldSeq>,
    /// fn 반환 종류 사전 스캔 — fn 방출 전(struct 필드 프리스캔·
    /// 정방향 참조 호출)에는 fn_ret_seq/fn_ret_map_vals가 비어
    /// 있으므로 리터럴 중심으로 미리 계산해 둔다. emit 중에는
    /// fn_ret_seq가 우선하고 이 테이블은 항목 부재 시에만 조회.
    pre_fn_seq: std::collections::HashMap<String, Option<FnRetSeq>>,
    pre_fn_map_vals: std::collections::HashMap<String, Option<Vec<(co_ast::LitKind, TupleElem)>>>,
    /// fn 반환 원소 종류 사전 스캔 — 선언 반환 타입에서 유도.
    /// emit 전(정방향 참조)의 fn 값 바인딩용 폴백.
    pre_fn_elems: std::collections::HashMap<String, Option<TupleElem>>,
    /// (enum Co 타입명, 변형 KO명) → 필드 위치별 컬렉션 종류 —
    /// enum 생성자 호출 프리스캔 결과. co_enum_field_sig 레지스트리와
    /// match 바인딩의 tuple_tys/map_lit_vals 등록에 사용.
    /// Vec 원소 SigSlot::Val만 유효 — Unseen/Poison은 미표시.
    enum_variant_sigs: std::collections::HashMap<(String, String), Vec<SigSlot>>,
    /// 변형명 단독 키 버전 — match 바인딩은 주체 enum 타입을 모르므로
    /// 동명 변형은 enum_variant_ftys와 같은 근사로 합친다(충돌 위치는
    /// Poison으로 무효화).
    enum_variant_sigs_vn: std::collections::HashMap<String, Vec<SigSlot>>,
    /// 리스트 변수 → 원소가 enum 값인지 — `l[0]`의 enum 판별
    /// (match/println)에 사용. 동종 가정(태그드 유니온 부재의 근사).
    list_elem_enums: std::collections::HashSet<co_symbol::SymbolId>,
    /// 리스트 변수 → 원소 struct C 이름 — `l[0].x` 필드 접근의
    /// 언박스와 expr_c_type 역조회에 사용.
    list_elem_structs: std::collections::HashMap<co_symbol::SymbolId, String>,
    /// 맵 변수 → 값 struct C 이름/enum 여부 — `m[k]` 조회의
    /// 언박스·match/println 판별에 사용(동종 가정).
    map_val_structs: std::collections::HashMap<co_symbol::SymbolId, String>,
    /// 맵 리터럴의 키별 값 타입 — `{"a": 1, "b": "x"}` 비동종 값의
    /// `m["a"]` 타입 역조회와 `println(m)` 키별 표시를 지원한다.
    /// 키는 LitKind 리터럴, 값은 TupleElem 분류(삽입 순서 유지).
    map_lit_vals: std::collections::HashMap<co_symbol::SymbolId, Vec<(co_ast::LitKind, TupleElem)>>,
    /// 맵 변수 → 값 종류 합의 — 리터럴/삽입/대입을 거치며 모든 값이
    /// 같은 TupleElem일 때만 유지된다. insert/remove로 map_lit_vals가
    /// 무효화돼도 `for kv in m`의 값 슬롯 타입을 보존하기 위한
    /// 합의 추적(비동종이면 항목 자체가 없다).
    map_uni_vals: std::collections::HashMap<co_symbol::SymbolId, TupleElem>,
    /// 변수 → 런타임 sig C 변수명 — `let x = kv[1]`처럼 Dyn 원소를
    /// 복사한 바인딩의 println이 co_show_node_sig로 디코드하도록
    /// 추적한다. 값은 for-in 본문 블록 안에서만 유효한 `_co_sig_N`.
    dyn_sig_syms: std::collections::HashMap<co_symbol::SymbolId, String>,
    map_val_enums: std::collections::HashSet<co_symbol::SymbolId>,
    /// 리스트 변수 → 원소가 char*/f64인지 — `l[i]`의 타입 역조회와
    /// co_showlist_str/f64 표시·문자열 연결에 사용(동종 가정).
    list_elem_strs: std::collections::HashSet<co_symbol::SymbolId>,
    list_elem_f64s: std::collections::HashSet<co_symbol::SymbolId>,
    /// bool 값을 담는 변수 — println이 1/0 대신 true/false를
    /// 출력하도록 인터프리터와 맞춘다.
    bool_syms: std::collections::HashSet<co_symbol::SymbolId>,
    /// 튜플 변수 → 원소별 정적 타입 — `(1, "a", 2.5)` 같은 비동종
    /// 튜플의 `t[i]` 타입 역조회와 `(...)` 표시를 위해 리터럴·
    /// Path 복사·대입 시 기록한다(동적 인덱스·fn 경계는 i64).
    tuple_tys: std::collections::HashMap<co_symbol::SymbolId, (Vec<TupleElem>, bool)>,
    /// push/pop/+= 로 길이가 바뀐 리스트 — tuple_tys의 원소별 타입은
    /// 필드 접근용으로 유지하되, 전체 표시는 런타임 sig 디코드로
    /// 폴백한다(정적 kinds는 선언 당시 길이만 덮으므로).
    seq_dyn_show: std::collections::HashSet<co_symbol::SymbolId>,
    /// fn C 이름 → 반환 시퀀스 종류 — `fn mk() -> List { return [1,"a"] }`
    /// 의 원소 타입을 호출부로 전파하기 위한 테이블. 엔트리 값 None은
    /// "반환 경로가 시퀀스/패스스루로 확정 불가"(여러 반환 형태 혼재
    /// 등 보수적 무효). fn 방출 중 S::Return/꼬리 표현식에서 기록.
    fn_ret_seq: std::collections::HashMap<String, Option<FnRetSeq>>,
    /// fn C 이름 → 반환 맵의 키별 원소 종류 — `return {"a":1}`의
    /// map_lit_vals를 호출부로 전파하기 위한 테이블. None 엔트리는
    /// 보수적 무효(혼재 반환·비리터럴 키).
    fn_ret_map_vals: std::collections::HashMap<String, Option<Vec<(co_ast::LitKind, TupleElem)>>>,
    /// fn C 이름 → 반환 원소 종류 — `let f = greet` 후 `f(...)`
    /// 호출 결과의 println/let 타입을 디코드하기 위한 테이블.
    /// fn_ret_seq와 동일 수명(emit 중 S::Return/꼬리에서 기록,
    /// Some(None) 엔트리는 관측 충돌의 보수적 무효).
    fn_ret_elems: std::collections::HashMap<String, Option<TupleElem>>,
    /// fn 값 변수 → 반환 원소 종류 — `let f = greet`·`f = greet`·
    /// `let g = f` 전파로 기록해 호출 결과의 표시/캐스트를 정한다.
    fn_val_kinds: std::collections::HashMap<co_symbol::SymbolId, TupleElem>,
    /// fn 값 변수 → 반환 시퀀스 종류 — `let g = fst`가 fst의
    /// FnRetSeq(Param 포함)를 물려받아 `g(t,0)` 호출의 튜플 표시를
    /// 인자 종류 치환으로 추론하기 위해서다.
    fn_val_seqs: std::collections::HashMap<co_symbol::SymbolId, FnRetSeq>,
    /// fn 값 변수 → 표시 문자열 — 인터프리터는 `println(f)`를
    /// `fn(name)`(이름 있는 fn)/`closure`(람다)로 출력한다. 포인터
    /// 주소 대신 이 문자열을 fputs한다.
    fn_val_disp: std::collections::HashMap<co_symbol::SymbolId, String>,
    /// fn 값 변수 → 별칭 대상 fn의 SymbolId — `let f = pick`·
    /// `g = f` 전파로 기록. 호출 반환 sig가 런타임(_co_last_sig)
    /// 인지 정적 kind인지 판별할 때 원본 fn의 fn_ret_elem을 조회한다.
    fn_val_srcs: std::collections::HashMap<co_symbol::SymbolId, co_symbol::SymbolId>,
    /// 람다 변수 → 파라미터별 원소 종류(어노테이션 해석 결과) —
    /// `let f = |x: Float| ..`의 호출 반환 추론 시딩용. 인덱스는
    /// 파라미터 위치, None은 미지(i64).
    lambda_param_kinds: std::collections::HashMap<co_symbol::SymbolId, Vec<Option<TupleElem>>>,
    /// let 바인딩 람다 — SymbolId → (파라미터 SymbolId 목록, 본문).
    /// `let f = |x| x` 후 `f(t)` 호출의 반환 종류를 인자 종류로
    /// 추론할 때 사용한다(람다 본문은 emit 시점에 이미 C로 나갔으므로
    /// AST를 보관해야 한다).
    lambda_bodies:
        std::collections::HashMap<co_symbol::SymbolId, (Vec<co_symbol::SymbolId>, co_ast::Block)>,
    /// emit 중인 fn의 C 이름 — S::Return의 반환 종류 기록 대상.
    cur_fn: Option<String>,
    /// emit 중인 fn의 파라미터 SymbolId — Path가 Param(i)로
    /// 해석되게 하는 테이블.
    cur_fn_params: Vec<co_symbol::SymbolId>,
    /// emit 중인 fn의 무타입 파라미터 — 반환 표현식이 이들을
    /// 참조하면 반환 원소 종류를 확정할 수 없어 기록을 None으로
    /// 둔다(미지 종류를 Int로 오인하는 것 방지).
    cur_fn_untyped_params: std::collections::HashSet<co_symbol::SymbolId>,
    /// SymbolId → C 타입 — println 포맷 선택 등에 사용. 스코프를
    /// 구분하지 않는 근사(let/param 등록 시 갱신).
    var_types: std::collections::HashMap<co_symbol::SymbolId, String>,
    /// 함수 C 이름 → 반환 C 타입 — expr_c_type의 Call 추론에 사용.
    fn_rets: std::collections::HashMap<String, String>,
    /// fn C 이름 → 파라미터 C 타입 목록 — 호출부에서 인자 표현식의
    /// C 타입(char*/f64/i64)과 파라미터 타입이 어긋날 때 비트 캐스트를
    /// 삽입하기 위한 테이블. KO는 동적 타입이라 `Int` 파라미터에
    /// 문자열이 들어와도 인터프리터는 통과시키므로, C 백엔드는
    /// `(i64)(uintptr_t)` 캐스트로 i64 슬롯 의미론을 유지한다.
    fn_param_tys: std::collections::HashMap<String, Vec<String>>,
    /// 함수 C 이름 → 무타입 파라미터 인덱스 — 호출부가 `_co_psig`에
    /// 런타임 sig를 스테이징해야 하는 위치. 프리앰블의 fn_param_tys
    /// 등록 지점에서 함께 채운다.
    fn_untyped_idxs: std::collections::HashMap<String, Vec<usize>>,
    /// 함수 C 이름 → 반환 컬렉션 종류 — let 대입 시 coll_kinds 전파용.
    fn_ret_kinds: std::collections::HashMap<String, u8>,
    /// SymbolId → char 여부 — char는 i64 코드포인트 슬롯이라 println이
    /// 숫자 대신 문자를 출력하도록 구분한다.
    char_syms: std::collections::HashSet<co_symbol::SymbolId>,
    /// SymbolId → 확정 int 여부 — i64 슬롯이 int로 확정된 바인딩만
    /// 등록한다(len()/메서드 호출의 "got int" 오류 판별용). 미등록은
    /// "알 수 없음"이라 런타임 컬렉션 가능성으로 통과시킨다 —
    /// bool_syms/char_syms와 달리 긍정 증거만 기록하는 보수적 추적.
    int_syms: std::collections::HashSet<co_symbol::SymbolId>,
    /// SymbolId → 컬렉션 종류(1=list, 2=map) — Index/len/for 디스패치용.
    /// let/param의 정적 타입에서만 기록(반환값·요소 타입은 미추적).
    coll_kinds: std::collections::HashMap<co_symbol::SymbolId, u8>,
    /// let 재선언 스코프 — 프레임별 (SymbolId, 이전 C 이름) 복원 목록.
    /// 심볼맵은 함수 전역이라 블록 종료 시 덮어쓴 매핑을 되돌려야
    /// 중첩 섀도잉(내부 let이 외부 let을 가림)이 정확하다.
    /// None은 "이 프레임에서 신규 등록" — pop 시 매핑을 제거한다
    /// (내부 블록의 첫 선언이 함수 전역 테이블에 누수되던 버그 수정).
    local_scopes: Vec<Vec<(co_symbol::SymbolId, Option<String>)>>,
    /// 루프 중첩 스택 — 각 루프 방출 시 push, break 문의 값 채널.
    /// Some(tmp)는 값-산출 loop 표현식(_tmp에 break 값을 기록),
    /// None은 일반 루프(값 없음 — break 값은 평가만 하고 폐기).
    /// 최상위만이 break의 대상 루프다.
    loop_val_stack: Vec<Option<String>>,
    /// loop_val_stack과 나란히 — 각 루프 프레임의 break/continue
    /// 방출 방식(Unroll이면 goto 라벨).
    flow_kinds: Vec<FlowKind>,
    /// (self C 타입, 메서드명) → (함수 C 이름, 반환 C 타입) —
    /// impl 블록의 고유 메서드 디스패치용. 정의보다 먼저 등록한다.
    impl_methods: std::collections::HashMap<(String, String), (String, String)>,
    /// enum 타입명 SymbolId 집합 — `Shape::Circle(5)` 생성자 인식용.
    enum_types: std::collections::HashSet<co_symbol::SymbolId>,
    /// (enum 타입명, 변형명) → (전역 tag, 필드 수) — 생성자 방출용.
    /// (enum 타입명, 변형명) → (tag, 필드 (C 타입, enum 여부) 목록).
    /// 필드 타입은 생성자 인자 캐스트·match 바인딩 선언·co_enum_show
    /// 표시가 공유하는 정적 정보다.
    /// (enum명, 변형명) → (태그, 필드 타입 목록). 필드 타입은
    /// (C 타입명, is_enum) — f64/char* 필드는 런타임 타입 태그로
    /// 저장·표시를 구분한다.
    enum_variants: std::collections::HashMap<(String, String), (usize, Vec<EnumFieldTy>)>,
    /// 변형명 → 등록된 모든 tag — match TupleStruct 패턴은 인터프리터처럼
    /// 변형명만 비교하므로 동명 변형의 tag를 OR로 묶는다.
    enum_variant_tags: std::collections::HashMap<String, Vec<usize>>,
    /// 내장 Option/Result 변형명 → co_enum tag — `Some(1)`/`None`/
    /// `Ok(x)`/`Err(x)` 방출과 베어 생성자 클로저에 사용.
    builtin_variant_tags: std::collections::HashMap<String, usize>,
    /// SymbolId → enum 값을 담는 변수 — enum 패턴의 안전한 매칭과
    /// co_enum_show println에 사용(i64 슬롯 포인터와 정수 구분).
    enum_syms: std::collections::HashSet<co_symbol::SymbolId>,
    /// SymbolId → 범위(co_range 포인터) 변수 — println/for-in/인덱스
    /// 디스패치용. let/대입 전파만 지원(fn 반환 범위는 미추적).
    range_syms: std::collections::HashSet<co_symbol::SymbolId>,
    /// 함수 C 이름 → enum 반환 여부 — `let e = mk()`의 enum_syms 전파용.
    fn_ret_enums: std::collections::HashSet<String>,
    /// SymbolId → 내장 Option(1)/Result(2) 값 변수 — unwrap/is_some
    /// 등 프리앰블 메서드 디스패치용. let/대입/메서드 결과로 전파.
    optres_syms: std::collections::HashMap<co_symbol::SymbolId, u8>,
    /// 함수 C 이름 → Option(1)/Result(2) 반환 — `f().unwrap()` 디스패치용.
    fn_ret_optres: std::collections::HashMap<String, u8>,
    /// SymbolId → Option/Result Ok/Some 페이로드 원소 종류 —
    /// map/and_then의 인라인 람다 파라미터 디코드 spec과 반환 sig
    /// 추론에 사용. Result의 Err 페이로드는 optres_err_payloads.
    optres_payloads: std::collections::HashMap<co_symbol::SymbolId, TupleElem>,
    /// SymbolId → Result Err 페이로드 원소 종류 — unwrap_err/
    /// map_err의 입력 spec과 반환 sig 추론에 사용.
    optres_err_payloads: std::collections::HashMap<co_symbol::SymbolId, TupleElem>,
    /// 함수 C 이름 → Option/Result 반환 시 (Ok,Err) 페이로드 종류 —
    /// `mk().map(f)`의 spec/sig 추론용.
    fn_ret_optres_pay: std::collections::HashMap<String, (Option<TupleElem>, Option<TupleElem>)>,
    /// scan_fn_returns 진행 중 수집하는 반환 위치별 Option/Result
    /// 종류+페이로드 — fn_ret_optres/fn_ret_optres_pay 추론용.
    scan_ret_optres: Vec<Option<(u8, OptResPay)>>,
    /// scan_fn_returns 진행 중 수집하는 반환 위치별 enum 여부 —
    /// 선언 반환 타입 없이 enum을 반환하는 fn(`fn f() { Some(1) }`)
    /// 의 fn_ret_enums 추론용. fn마다 clear된다.
    scan_ret_enums: Vec<bool>,
    /// 함수 C 이름 → bool 반환 여부 — `println(f())`/`let b = f()`의
    /// true/false 표시용. 선언 `-> bool` 또는 모든 반환 위치가 bool
    /// 표현식일 때 등록.
    fn_ret_bools: std::collections::HashSet<String>,
    /// scan_fn_returns 진행 중 수집하는 반환 위치별 bool 여부 —
    /// fn_ret_bools 추론용. fn마다 clear된다.
    scan_ret_bools: Vec<bool>,
    /// scan_fn_returns 진행 중 수집하는 반환 위치별 컨테이너 종류 —
    /// 'A'/'T'(시퀀스)/'s'(문자열)/'M'(맵)/None(비이터러블·미확정).
    /// 원소 종류와 무관하게 "반환이 iterable인가"만 보므로
    /// flat_map 콜백 sig 추론에 쓴다. fn마다 clear된다.
    scan_ret_containers: Vec<Option<u8>>,
    /// 함수 C 이름 → 반환 컨테이너 종류 바이트 — 모든 반환 위치가
    /// 같은 iterable 종류일 때만 등록(flat_map의 fsig 첫 글자).
    pre_fn_container: std::collections::HashMap<String, u8>,
    /// scan_fn_returns 진행 중 수집하는 반환 위치별 C 타입 —
    /// 어노테이션 없는 fn의 반환형 추론용. fn마다 clear된다.
    scan_ret_ctys: Vec<Option<String>>,
    /// 함수 C 이름 → 프리스캔이 추론한 C 반환 타입 — 모든 반환
    /// 위치의 expr_c_type이 일치할 때만 등록. `fn f() { return "x" }`
    /// 처럼 어노테이션 없이 문자열/f64/bool을 반환하는 fn이
    /// i64로 잘못 선언돼 C 컴파일이 깨지는 것을 막는다.
    pre_fn_ret_ty: std::collections::HashMap<String, String>,
    /// trait명 → (메서드명, 시그니처 Function) — 기본 구현이 있는
    /// trait 메서드. impl Trait for Type에서 오버라이드되지 않은
    /// 기본 메서드를 impl 타입별 함수로 복제 방출하는 데 쓴다.
    trait_defaults: std::collections::HashMap<String, Vec<(String, co_ast::Function)>>,
    /// 전역 enum 변형 tag 카운터 — enum 선언 순서대로 부여.
    enum_tag_counter: usize,
    /// 현재 match의 주체가 enum 값인지 — TupleStruct 패턴의 태그
    /// 역참조가 비enum 정수에서 크래시하지 않도록 정적 판별한다.
    match_enum_subj: bool,
    /// match 주체의 런타임 sig C 변수(dyn_sig_syms) — 정적 enum이
    /// 아니어도 sig=='e'이면 TupleStruct 패턴을 런타임 태그 검사로
    /// 방출할 수 있다(람다 파라미터·dyn 바인딩의 enum 값).
    match_dyn_sig: Option<String>,
    /// 방출 대기 중인 람다 — (번호, Lambda AST, 캡처 목록(심볼, C타입)).
    /// let 위치에서 env 채우기 문장을 방출하고 fn 정의는 파일 끝에서
    /// 방출한다(캡처 슬롯 인덱스가 생성 시점에만 결정되므로).
    pending_lambdas: Vec<PendingLambda>,
    /// HOF 호출부가 일시 설정하는 람다 파라미터 spec — emit_arg_expr의
    /// E::Lambda 분기가 take()로 소비한다. 람다가 아닌 인자에는
    /// 적용되지 않으며 호출 직후 None으로 복원된다.
    pending_spec: Option<Vec<TupleElem>>,
    /// 클로저 값을 담는 지역 심볼 — Call{func:Path} 디스패치가 일반
    /// 함수 호출과 클로저 호출을 구분하는 데 사용한다.
    closure_syms: std::collections::HashSet<co_symbol::SymbolId>,
    /// 실제 정의된 최상위 fn의 SymbolId — Path 호출 디스패치에서
    /// "함수가 아닌 이름"(파라미터·지역의 fn 값)을 클로저 호출로
    /// 보내기 위한 기준. sym_map_func는 스캐너의 resolve_for가
    /// 미정의 이름도 등록하므로 판별에 쓸 수 없다.
    fn_defs: std::collections::HashSet<co_symbol::SymbolId>,
    /// is_async fn의 SymbolId — 호출 시 co_task 래핑, `__co_istask`/
    /// `__co_suspend` 디스패치, println "task" 표시에 사용.
    async_fns: std::collections::HashSet<co_symbol::SymbolId>,
    /// 태스크 값을 담는 변수 — println이 "task"를 출력하도록 추적.
    task_syms: std::collections::HashSet<co_symbol::SymbolId>,
    /// 태스크 변수 → await 결과의 C 타입. `let t = f()`(async f)에서
    /// fn_rets의 선언 반환형을 기록해 `await t`의 결과 캐스트에 쓴다.
    task_ret_tys: std::collections::HashMap<co_symbol::SymbolId, String>,
    /// 채널 값을 담는 변수 — println이 "channel#N"을 출력하도록 추적.
    chan_syms: std::collections::HashSet<co_symbol::SymbolId>,
    /// 채널 recv를 await하는 세그먼트 fn — await 슬롯 바인딩 시
    /// `_co_last_sig`를 dyn sig 변수로 캡처해야 표시 디코드가 된다.
    seg_slot_chandyn: std::collections::HashSet<String>,
    /// async 세그먼트 fn → 파라미터별 C 타입(Vec, 인덱스 정렬).
    /// desugar가 carried 슬롯 전부를 동적 타입(List Unit)으로 내려
    /// 타입이 소실된다 — __co_suspend의 args 배열이 seg params와
    /// 1:1 정렬되므로 각 원소의 타입을 역추적해 복원한다.
    seg_param_tys: std::collections::HashMap<String, Vec<Option<String>>>,
    /// async 세그먼트 fn → 반환 C 타입. 꼬리 호출 체인이 값을
    /// 그대로 전달하므로 세그먼트 반환형은 소유 async fn의 선언
    /// 반환형과 같아야 한다(char* 반환 세그먼트가 i64로 선언되면
    /// C 컴파일이 깨진다).
    seg_ret_tys: std::collections::HashMap<String, String>,
    /// async 세그먼트 fn → await 결과 슬롯(마지막 파라미터)의 원소
    /// 종류 — desugar가 슬롯을 동적 타입으로 내려 optres/enum/
    /// 컬렉션/bool 추적이 소실되는 것을 복원한다. emit_fn_def가
    /// 해당 파라미터에 kind 맵만 시드한다(var_types는 seg_param_tys의
    /// C 타입을 유지).
    seg_slot_elems: std::collections::HashMap<String, TupleElem>,
    /// async fn C 이름 → 선언 반환형의 원소 종류 — await 슬롯
    /// 시드와 Await 표현식 kind 추론의 근거. 반환 표현식 스캔은
    /// desugar된 태스크 반환만 보므로 선언 타입에서 복원한다.
    fn_ret_slot_elems: std::collections::HashMap<String, TupleElem>,
    /// enum 생성자 클로저를 담은 심볼 — `let f = Shape::Circle`.
    /// `f(5)`의 호출 결과가 enum 값임을 enum_kind_of_expr가 알도록
    /// 기록한다(클로저 자체는 closure_syms와 별도 추적).
    enum_ctor_closures: std::collections::HashSet<co_symbol::SymbolId>,
    /// 클로저를 반환하는 함수의 C 이름 — `let f = adder(10)`처럼
    /// 호출 결과가 클로저일 때 closure_syms 전파에 사용한다.
    /// 본문에 `return |..|`가 있으면 등록한다(중첩 블록 포함).
    fn_ret_closures: std::collections::HashSet<String>,
    /// 함수 C 이름 → 탈출하는 throw 값의 C 타입 집합 — try 본문이
    /// 함수를 호출할 때 callee의 throw 타입까지 catch 바인딩 추론에
    /// 전파하기 위한 인터프로시저 테이블(단일 패스 — 전방 참조는
    /// 미포함되는 근사).
    fn_throw_tys: std::collections::HashMap<String, Vec<String>>,
    /// 방출된 let-람다 사이트 총수 — 프로토타입 범위(0..count) 확보용.
    /// 소스 스팬이 이 파이프라인에서 전부 0이라 위치 기반 ID는 불가 —
    /// 생성 순서대로 co_lam_N 번호를 부여하는 순차 방식으로 대응한다.
    lambda_count: usize,
    /// 다음에 부여할 co_lam_N 번호 — emit_lambda_capture 호출 순서.
    lambda_emit_seq: usize,
    /// 열린 try 블록 스택 — break/continue/return 전에 finally를
    /// 인라인 실행하기 위해 사용. 프레임은 try 본문 방출 중에만 존재.
    try_stack: Vec<TryFrame>,
    next_try: u32,
    symbols: &'a co_symbol::SymbolTable,
    counter: u32,
    /// UDL 현지화 빌트인 별칭(무작위→random 등) — emit_stdlib_call의
    /// 게이트가 canonical 영어 이름으로 매칭하므로 전번 치환이 필요.
    /// co-cli가 builtin_alias_map(&profile)을 전달한다.
    builtin_aliases: std::collections::HashMap<String, String>,
}

/// try/catch/finally 방출 중 추적할 프레임. `finally`는 unwind 시점에
/// 재방출해야 하므로 Block을 클론해 보관한다.
struct TryFrame {
    id: u32,
    finally: Option<co_ast::Block>,
    /// 이 프레임의 finally를 현재 방출 중 — unwind 재진입으로 인한
    /// finally 중복 실행(무한 재귀)을 막는다.
    emitting_finally: bool,
}

impl<'a> CEmitter<'a> {
    /// SymbolId → C 이름. **반드시 메모이즈한다** — 이전 구현은
    /// 매 호출마다 새 이름을 생성해 `let x` 선언(`var_x`)과 참조
    /// (`co_x`/`var_x_1`)가 어긋나는 근본 버그가 있었다. SymbolId는
    /// 이름 단위라 같은 이름의 서로 다른 스코프 바인딩이 같은 C
    /// 이름을 공유하지만, C 함수 스코프라 충돌하지 않는다.
    /// Call 수신자 이름의 별칭 정규화 — 무작위→random, 파일읽기→read_file.
    /// coll_kind/seq 추론 등 영어 이름 기반 게이트가 이 헬퍼를 쓴다.
    fn canon_call_name(&self, id: co_symbol::SymbolId) -> String {
        let raw = self.symbols.resolve(id).to_string();
        self.builtin_aliases.get(&raw).cloned().unwrap_or(raw)
    }

    fn resolve_for(&mut self, id: co_symbol::SymbolId, kind: NameKind) -> String {
        {
            let map = match kind {
                NameKind::Param => &self.sym_map_param,
                NameKind::Local => &self.sym_map_local,
                NameKind::Func => &self.sym_map_func,
                NameKind::Type => &self.sym_map_type,
            };
            if let Some(n) = map.get(&id) {
                return n.clone();
            }
        }
        // intern되지 않은 sentinel SymbolId — async desugar의
        // AwaitKind::Discard 슬롯(u32::MAX-1-i). 본문에서 참조되지
        // 않으므로 결정적 플레이스홀더만 돌려준다.
        if (id.0 as usize) >= self.symbols.len() {
            return format!("arg_discard_{}", id.0);
        }
        let raw = self.symbols.resolve(id).to_string();
        let prefix = match kind {
            NameKind::Param => "arg_",
            NameKind::Local => "var_",
            NameKind::Func => "co_",
            NameKind::Type => "co_s_",
        };
        let base = if raw.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !raw.is_empty()
        {
            raw
        } else {
            let mut s = String::from("s_");
            for c in raw.chars().take(18) {
                if c.is_ascii_alphanumeric() {
                    s.push(c);
                } else {
                    s.push('_');
                }
            }
            s
        };
        let mut name = format!("{}{}", prefix, base);
        // Uniqueness
        loop {
            let conflict = self.sym_map_param.values().any(|v| *v == name)
                || self.sym_map_local.values().any(|v| *v == name)
                || self.sym_map_func.values().any(|v| *v == name)
                || self.sym_map_type.values().any(|v| *v == name)
                || name == "main";
            if !conflict {
                break;
            }
            self.counter += 1;
            name = format!("{}_{}", name, self.counter);
        }
        if kind == NameKind::Local {
            if let Some(frame) = self.local_scopes.last_mut() {
                frame.push((id, None));
            }
        }
        let map = match kind {
            NameKind::Param => &mut self.sym_map_param,
            NameKind::Local => &mut self.sym_map_local,
            NameKind::Func => &mut self.sym_map_func,
            NameKind::Type => &mut self.sym_map_type,
        };
        map.insert(id, name.clone());
        name
    }

    /// 패턴이 바인딩하는 심볼을 수집 — Ident(name)와 재귀 서브패턴.
    fn pat_bound_syms(pat: &co_ast::Pat, out: &mut Vec<co_symbol::SymbolId>) {
        use co_ast::Pat as P;
        match pat {
            P::Ident { name, inner } => {
                out.push(*name);
                if let Some(i) = inner {
                    Self::pat_bound_syms(i, out);
                }
            }
            P::Tuple(elems) => {
                for e in elems {
                    Self::pat_bound_syms(e, out);
                }
            }
            P::TupleStruct { fields, .. } => {
                for f in fields {
                    Self::pat_bound_syms(f, out);
                }
            }
            P::Or(pats) => {
                for p in pats {
                    Self::pat_bound_syms(p, out);
                }
            }
            _ => {}
        }
    }

    /// 바인딩 심볼들의 타입 속성을 제거하고 스냅샷 반환.
    fn shadow_syms(&mut self, syms: &[co_symbol::SymbolId]) -> Vec<SymShadow> {
        syms.iter()
            .map(|&s| {
                // Option/Result 종류는 스냅샷하지 않는다 — 보수적으로
                // 제거해 arm 내부의 재바인딩 오염을 막는다.
                self.optres_syms.remove(&s);
                self.optres_payloads.remove(&s);
                self.optres_err_payloads.remove(&s);
                SymShadow {
                    sym: s,
                    coll: self.coll_kinds.remove(&s),
                    var_ty: self.var_types.remove(&s),
                    task_ret: self.task_ret_tys.remove(&s),
                    flags: (self.char_syms.remove(&s) as u8)
                        | ((self.enum_syms.remove(&s) as u8) << 1)
                        | ((self.closure_syms.remove(&s) as u8) << 2)
                        | ((self.task_syms.remove(&s) as u8) << 3)
                        | ((self.enum_ctor_closures.remove(&s) as u8) << 4)
                        | ((self.int_syms.remove(&s) as u8) << 5)
                        | ((self.chan_syms.remove(&s) as u8) << 6),
                }
            })
            .collect()
    }

    fn unshadow_syms(&mut self, saved: Vec<SymShadow>) {
        for sh in saved {
            // arm 본문이 바인딩 심볼에 새 타입을 기록했을 수 있으므로
            // 먼저 제거한 뒤 스냅샷 값을 복원한다(외부 상태 오염 방지).
            self.coll_kinds.remove(&sh.sym);
            self.var_types.remove(&sh.sym);
            self.char_syms.remove(&sh.sym);
            self.enum_syms.remove(&sh.sym);
            self.optres_syms.remove(&sh.sym);
            self.optres_payloads.remove(&sh.sym);
            self.optres_err_payloads.remove(&sh.sym);
            self.closure_syms.remove(&sh.sym);
            self.task_syms.remove(&sh.sym);
            self.task_ret_tys.remove(&sh.sym);
            self.enum_ctor_closures.remove(&sh.sym);
            self.int_syms.remove(&sh.sym);
            self.chan_syms.remove(&sh.sym);
            if let Some(k) = sh.coll {
                self.coll_kinds.insert(sh.sym, k);
            }
            if let Some(t) = sh.var_ty {
                self.var_types.insert(sh.sym, t);
            }
            if let Some(t) = sh.task_ret {
                self.task_ret_tys.insert(sh.sym, t);
            }
            if sh.flags & 1 != 0 {
                self.char_syms.insert(sh.sym);
            }
            if sh.flags & 2 != 0 {
                self.enum_syms.insert(sh.sym);
            }
            if sh.flags & 4 != 0 {
                self.closure_syms.insert(sh.sym);
            }
            if sh.flags & 8 != 0 {
                self.task_syms.insert(sh.sym);
            }
            if sh.flags & 16 != 0 {
                self.enum_ctor_closures.insert(sh.sym);
            }
            if sh.flags & 32 != 0 {
                self.int_syms.insert(sh.sym);
            }
            if sh.flags & 64 != 0 {
                self.chan_syms.insert(sh.sym);
            }
        }
    }

    /// 변형명만으로 필드 타입 조회 — 패턴의 `path`는 변형명
    /// SymbolId라 enum 타입명이 없다. 동명 변형이 여러 enum에
    /// 있으면 첫 매칭을 쓴다(근사 — 문서화된 제한).
    fn enum_variant_ftys(&self, vname: co_symbol::SymbolId) -> Option<Vec<EnumFieldTy>> {
        let vn = self.symbols.resolve(vname).to_string();
        self.enum_variants
            .iter()
            .find(|((_, v), _)| *v == vn)
            .map(|(_, (_, f))| f.clone())
    }

    /// 블록 스코프 진입/탈출 — let 재선언이 덮어쓴 심볼 매핑을
    /// 프레임에 기록했다가 탈출 시 복원한다(중첩 섀도잉 정확성).
    fn scope_push(&mut self) {
        self.local_scopes.push(Vec::new());
    }

    fn scope_pop(&mut self) {
        if let Some(frame) = self.local_scopes.pop() {
            for (id, old) in frame {
                match old {
                    Some(name) => {
                        self.sym_map_local.insert(id, name);
                    }
                    None => {
                        self.sym_map_local.remove(&id);
                    }
                }
            }
        }
    }

    /// let 선언용 지역 C 이름 — 첫 선언은 resolve_for, 재선언
    /// (같은 블록의 `let x` 반복 — KO는 허용)은 새 이름을 발급하고
    /// 프레임에 이전 이름을 기록해 블록 탈출 시 복원한다. 프레임이
    /// 없는 경로는 복원 없이 덮어쓴다(최상위 fn 본문은 항상 프레임 있음).
    fn local_decl_name(&mut self, id: co_symbol::SymbolId) -> String {
        let Some(old) = self.sym_map_local.get(&id).cloned() else {
            return self.resolve_for(id, NameKind::Local);
        };
        let raw = self.symbols.resolve(id).to_string();
        let base = if raw.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !raw.is_empty()
        {
            raw
        } else {
            let mut s = String::from("s_");
            for c in raw.chars().take(18) {
                s.push(if c.is_ascii_alphanumeric() { c } else { '_' });
            }
            s
        };
        loop {
            self.counter += 1;
            let name = format!("var_{}_{}", base, self.counter);
            let conflict = self.sym_map_param.values().any(|v| *v == name)
                || self.sym_map_local.values().any(|v| *v == name)
                || self.sym_map_func.values().any(|v| *v == name)
                || self.sym_map_type.values().any(|v| *v == name);
            if !conflict {
                if let Some(frame) = self.local_scopes.last_mut() {
                    frame.push((id, Some(old)));
                }
                self.sym_map_local.insert(id, name.clone());
                return name;
            }
        }
    }

    fn resolve_any(&mut self, id: co_symbol::SymbolId) -> String {
        if let Some(n) = self.sym_map_param.get(&id) {
            return n.clone();
        }
        if let Some(n) = self.sym_map_local.get(&id) {
            return n.clone();
        }
        self.resolve_for(id, NameKind::Func)
    }

    /// struct 필드의 C 이름 — 변수와 달리 접두사 없이 원명 유지
    /// (struct별 스코프라 충돌 없음). 비ASCII·C 키워드·선행 숫자는
    /// `f_`+정제로 우회한다 — 파서가 임의 토큰을 필드명으로 받으므로
    /// `struct S { int: Int }`가 `i64 int;`를 방출하던 버그가 있었다.
    /// 한계: 18자 절단·구두점 정규화로 서로 다른 두 필드명이 같은
    /// C 이름에 수렴할 수 있다(드묾 — per-struct uniquify는 미구현).
    fn field_name(&self, id: co_symbol::SymbolId) -> String {
        const C_KEYWORDS: &[&str] = &[
            "auto",
            "break",
            "case",
            "char",
            "const",
            "continue",
            "default",
            "do",
            "double",
            "else",
            "enum",
            "extern",
            "float",
            "for",
            "goto",
            "if",
            "inline",
            "int",
            "long",
            "register",
            "restrict",
            "return",
            "short",
            "signed",
            "sizeof",
            "static",
            "struct",
            "switch",
            "typedef",
            "union",
            "unsigned",
            "void",
            "volatile",
            "while",
            "_Bool",
            "_Complex",
            "_Imaginary",
            "alignas",
            "alignof",
            "asm",
            "typeof",
            "typeof_unqual",
            "nullptr",
        ];
        let raw = self.symbols.resolve(id);
        let ident_safe = !raw.is_empty()
            && raw.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !raw.chars().next().is_some_and(|c| c.is_ascii_digit())
            && !C_KEYWORDS.contains(&raw);
        if ident_safe {
            return raw.to_string();
        }
        let mut s = String::from("f_");
        for c in raw.chars().take(18) {
            s.push(if c.is_ascii_alphanumeric() { c } else { '_' });
        }
        s
    }

    /// Co 문자열 리터럴 → C 이스케이프 문자열. 이전엔 원문 그대로
    /// 출력해 `"`·`\n` 등이 포함되면 생성 C가 깨졌다.
    fn c_string(s: &str) -> String {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('"');
        for ch in s.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                '\r' => out.push_str("\\r"),
                // 8진수 이스케이프는 최대 3자리라 뒤따르는 16진수 문자가
                // 이스케이프와 합쳐지지 않는다(\xNN은 무제한이라 위험).
                c if (c as u32) < 0x20 => out.push_str(&format!("\\{:03o}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    /// saux '|'-구분 세그먼트 이스케이프 — dyn sig 문자열(맵 키 등
    /// 사용자 텍스트 포함)과 struct 이름이 '|'·'%'를 포함해도
    /// 구분자와 충돌하지 않게 %25/%7C로 인코딩한다. 생성 C의
    /// co_sname_at이 대응 문자를 복원한다. '%'를 먼저 처리해야
    /// 이스케이프 자체가 재이스케이프되지 않는다.
    fn saux_escape(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for ch in s.chars() {
            match ch {
                '%' => out.push_str("%25"),
                '|' => out.push_str("%7C"),
                c => out.push(c),
            }
        }
        out
    }

    fn emit(&mut self, program: &co_ast::Program) -> Result<String, String> {
        let mut out = String::new();
        runtime_prelude::push_runtime_prelude(&mut out);

        // enum 타입 이름 사전 등록 — struct 필드의 enum 여부 판별
        // (struct_field_enums)이 struct 선언 루프보다 먼저 필요하다.
        for item in &program.items {
            if let co_ast::Item::Enum(en) = item {
                self.enum_types.insert(en.name);
            }
        }
        // struct 선언 — C struct로 내리고 struct_fields에 필드 순서/
        // 타입을 기록해 StructLiteral·Named 타입 해석에 사용한다.
        // 제네릭 struct는 미지원(모노모피제이션 없음) — 필드는 선언
        // 타입 그대로 방출한다.
        // struct_show_specs: co_show_{cname} 방출용 필드 정보 —
        // enum 타입 판별에 enum_types가 필요해 enum 루프 이후에 방출한다.
        // (표시명, C 필드명, 선언 타입, 필드 SymbolId) — SymbolId는
        // struct_field_seqs의 컬렉션 표시 조회 키.
        type ShowField = (String, String, co_ast::Type, co_symbol::SymbolId);
        let mut struct_show_specs: Vec<(String, String, Vec<ShowField>)> = Vec::new();
        for item in &program.items {
            if let co_ast::Item::Struct(st) = item {
                let cname = self.resolve_for(st.name, NameKind::Type);
                let mut fields = Vec::with_capacity(st.fields.len());
                let mut show_fields = Vec::with_capacity(st.fields.len());
                out.push_str(&format!("struct {} {{\n", cname));
                for f in &st.fields {
                    let ft = self.c_type(&f.ty);
                    fields.push((f.name, ft.clone()));
                    if matches!(&*f.ty, co_ast::Type::Named(id) if self.enum_types.contains(id)) {
                        self.struct_field_enums.insert((cname.clone(), f.name));
                    }
                    // Option/Result 필드 — co_enum 값이라 enum 표시·
                    // match 판별에 등록하고, unwrap 등 프리앰블
                    // 메서드 디스패치용 OptRes 종류도 기록한다.
                    if let Some(oe) = self.ty_optres_elem(&f.ty) {
                        self.struct_field_enums.insert((cname.clone(), f.name));
                        self.struct_field_optres.insert((cname.clone(), f.name), oe);
                    }
                    // bool/char 필드 — `p.ok` println이 true/false·
                    // 문자로 표시되도록 선언 타입을 기록한다.
                    let fbool = matches!(&*f.ty, co_ast::Type::Bool)
                        || matches!(&*f.ty, co_ast::Type::Named(id)
                            if *id != co_symbol::SymbolId::INVALID
                                && self.symbols.resolve(*id) == "bool");
                    let fchar = matches!(&*f.ty, co_ast::Type::Char)
                        || matches!(&*f.ty, co_ast::Type::Named(id)
                            if *id != co_symbol::SymbolId::INVALID
                                && self.symbols.resolve(*id) == "char");
                    if fbool {
                        self.struct_field_bools.insert((cname.clone(), f.name));
                    }
                    if fchar {
                        self.struct_field_chars.insert((cname.clone(), f.name));
                    }
                    show_fields.push((
                        self.symbols.resolve(f.name).to_string(),
                        self.field_name(f.name),
                        (*f.ty).clone(),
                        f.name,
                    ));
                    out.push_str(&format!("    {} {};\n", ft, self.field_name(f.name)));
                }
                out.push_str("};\n\n");
                // 인터프리터 Display는 필드명을 정렬해 출력한다
                // (BTreeMap) — 표시용 사본만 이름순 정렬하고
                // struct_fields(위치 초기화 순서)는 그대로 둔다.
                show_fields.sort_by(|a, b| a.0.cmp(&b.0));
                // enum의 's' 필드/클로저 인자가 i64 슬롯에 담을 수 있게
                // 힙 박스 — co_box_{cname}(struct 값) → 포인터 비트.
                out.push_str(&format!(
                    "static i64 co_box_{cname}(struct {cname} v) {{\n    struct {cname} *p = malloc(sizeof(struct {cname}));\n    if (!p) {{ fprintf(stderr, \"out of memory\\n\"); exit(1); }}\n    *p = v;\n    return (i64)(uintptr_t)p;\n}}\n\n"
                ));
                struct_show_specs.push((
                    cname.clone(),
                    self.symbols.resolve(st.name).to_string(),
                    show_fields,
                ));
                self.struct_fields_by_cname.insert(cname, fields.clone());
                self.struct_fields.insert(st.name, fields);
            }
        }
        // enum 선언 — C 출력은 없고(co_enum 공유 표현) 변형 테이블만
        // 등록한다. tag는 전역 카운터 — 생성자/패턴 해석이 fn 본문보다
        // 먼저 필요하므로 forward decl 이전에 처리한다.
        for item in &program.items {
            if let co_ast::Item::Enum(en) = item {
                self.enum_types.insert(en.name);
                let tname = self.symbols.resolve(en.name).to_string();
                for v in &en.variants {
                    // 이름 있는 필드 변형(`Circle(radius: Float)`)도
                    // 인터프리터와 동일하게 위치 인덱스로 취급한다 —
                    // 생성 `Circle(1.5)`·패턴 `Circle(r)` 모두 위치
                    // 문법이라 필드명은 기록용이다.
                    if v.fields.len() > 8 {
                        return Err(format!(
                            "C backend: enum `{}` variant `{}` has {} fields (max 8)",
                            tname,
                            self.symbols.resolve(v.name),
                            v.fields.len()
                        ));
                    }
                    let tag = self.enum_tag_counter;
                    self.enum_tag_counter += 1;
                    let vname = self.symbols.resolve(v.name).to_string();
                    // 필드 (C 타입, enum 여부) — struct 필드는 힙 박스
                    // 포인터(i64 슬롯)로 저장하고 saux에 struct 이름을
                    // 기록한다. 나머지는 타입 코드로 기록.
                    let mut ftys = Vec::with_capacity(v.fields.len());
                    for (_, fty) in &v.fields {
                        let ct = self.c_type(fty);
                        let is_enum = matches!(fty.as_ref(), co_ast::Type::Named(id) if self.enum_types.contains(id));
                        ftys.push((ct, is_enum));
                    }
                    // saux — 필드 인덱스 순서의 struct 이름 '|' 연결.
                    // 's'가 아닌 필드는 빈 세그먼트.
                    let saux: String = ftys
                        .iter()
                        .map(|(ct, _)| ct.strip_prefix("struct ").unwrap_or("").to_string())
                        .collect::<Vec<_>>()
                        .join("|");
                    self.enum_variants
                        .insert((tname.clone(), vname.clone()), (tag, ftys.clone()));
                    self.enum_variant_tags
                        .entry(vname.clone())
                        .or_default()
                        .push(tag);
                    // 필드 있는 변형의 생성자-값 트램펄린 — `let f =
                    // Shape::Circle`가 co_closure로 표현된다. 호출부의
                    // 인자 인코딩(f64 비트/char* 포인터/i64)과 co_enum의
                    // data[] 인코딩이 동일하므로 a0..a7을 그대로 전달한다.
                    if !ftys.is_empty() {
                        let tys_str: String = ftys
                            .iter()
                            .map(|(ct, is_enum)| {
                                if *is_enum {
                                    'e'
                                } else if ct == "f64" {
                                    'f'
                                } else if ct == "char*" {
                                    'p'
                                } else if ct.starts_with("struct ") {
                                    's'
                                } else {
                                    'i'
                                }
                            })
                            .collect();
                        out.push_str(&format!(
                            "static i64 co_enumctor_{tag}(co_env *cap, i64 a0, i64 a1, i64 a2, i64 a3, i64 a4, i64 a5, i64 a6, i64 a7) {{\n    (void)cap;\n    return co_enum_newv({tag}, {}, \"{tname}\", \"{vname}\", \"{tys_str}\", \"{saux}\", a0, a1, a2, a3, a4, a5, a6, a7);\n}}\n\n",
                            ftys.len()
                        ));
                    }
                }
            }
        }
        // Option/Result 내장 변형 — 인터프리터는 Some/None/Ok/Err를
        // EnumConstructor로 등록한다. C 백엔드는 tname="" 의 co_enum으로
        // 표현하고 co_enum_show/매치가 vname만 사용한다. Some/Ok/Err의
        // 페이로드 타입은 호출 사이트마다 다르므로 여기선 태그만
        // 예약하고 필드 타입은 방출 시점에 인자에서 계산한다.
        for (vn, slot) in [("Some", 0usize), ("None", 1), ("Ok", 2), ("Err", 3)] {
            let tag = self.enum_tag_counter;
            self.enum_tag_counter += 1;
            self.builtin_variant_tags.insert(vn.to_string(), tag);
            self.enum_variant_tags
                .entry(vn.to_string())
                .or_default()
                .push(tag);
            let _ = slot;
        }
        // 생성자-값 트램펄린 — `map(Some)`처럼 베어 변형 경로가
        // co_closure로 쓰일 때. 페이로드 타입을 알 수 없어 'i'로
        // 고정한다(int 원소 컬렉션에서는 정확, 문자열/실수는
        // 표시가 i64로 나오는 근사 — 문서화된 한계).
        for (vn, w) in [
            ("Some", "co_bctor_some"),
            ("Ok", "co_bctor_ok"),
            ("Err", "co_bctor_err"),
        ] {
            let tag = self.builtin_variant_tags[vn];
            out.push_str(&format!(
                "static i64 {w}(co_env *cap, i64 a0, i64 a1, i64 a2, i64 a3, i64 a4, i64 a5, i64 a6, i64 a7) {{\n    (void)cap;\n    return co_enum_newv({tag}, 1, \"\", {}, \"i\", \"\", a0, a1, a2, a3, a4, a5, a6, a7);\n}}\n\n",
                Self::c_string(vn)
            ));
        }
        // fn 반환 종류 사전 스캔 — struct 필드 프리스캔이 fn
        // 호출 반환값의 원소 종류를 알 수 있도록 먼저 채운다.
        self.scan_fn_returns(program);
        // struct 필드 컬렉션 프리스캔 — struct_show_specs 방출 전에
        // 모든 struct 리터럴의 필드 값을 스캔해 struct_field_seqs를
        // 채운다(enum_variants 등록 이후라 enum 원소 판별 가능).
        self.scan_program_field_seqs(program);
        // struct/enum 필드 시그니처 디코더 — co_enum_show(프렐류드)가
        // 전방 선언으로 호출하므로 무조건 방출한다. co_struct_show_named는
        // 프렐류드 전방 선언으로 해석되고, co_enum_show는 위에서 이미
        // 방출됐다.
        {
            out.push_str(
                "static char *co_cp_str(i64 cp) {\n    char b[5]; int n = 0;\n    if (cp < 0x80) { b[n++] = (char)cp; }\n    else if (cp < 0x800) { b[n++] = (char)(0xC0 | (cp >> 6)); b[n++] = (char)(0x80 | (cp & 0x3F)); }\n    else if (cp < 0x10000) { b[n++] = (char)(0xE0 | (cp >> 12)); b[n++] = (char)(0x80 | ((cp >> 6) & 0x3F)); b[n++] = (char)(0x80 | (cp & 0x3F)); }\n    else { b[n++] = (char)(0xF0 | (cp >> 18)); b[n++] = (char)(0x80 | ((cp >> 12) & 0x3F)); b[n++] = (char)(0x80 | ((cp >> 6) & 0x3F)); b[n++] = (char)(0x80 | (cp & 0x3F)); }\n    b[n] = 0;\n    return strdup(b);\n}\n\n",
            );
            out.push_str(
                "static char *co_show_node(i64 v, const char **sp);\nstatic char *co_show_node(i64 v, const char **sp) {\n    char k = **sp; (*sp)++;\n    char b[64];\n    switch (k) {\n    case 'i': if (v == CO_UNIT) return strdup(\"()\"); snprintf(b, 64, \"%lld\", (long long)v); return strdup(b);\n    case 'f': { char fb[400]; co_fmt_f64(co_bits_f64(v), fb, sizeof fb); snprintf(b, 64, \"%s\", fb); return strdup(b); }\n    case 's': return strdup((char *)(uintptr_t)v);\n    case 'b': return strdup(v ? \"true\" : \"false\");\n    case 'c': return co_cp_str(v);\n    case 'e': return co_enum_show(v);\n    case 'S': {\n        int n = 0;\n        while (**sp != ':') { n = n * 10 + (**sp - '0'); (*sp)++; }\n        (*sp)++;\n        char nm[80];\n        if (n > 79) n = 79;\n        memcpy(nm, *sp, (size_t)n); nm[n] = 0; *sp += n;\n        if (**sp == ';') (*sp)++;\n        return co_struct_show_named(nm, (void *)(uintptr_t)v);\n    }\n    case 'T': case 'A': {\n        int n = 0;\n        while (**sp != ':') { n = n * 10 + (**sp - '0'); (*sp)++; }\n        (*sp)++;\n        i64 len = co_list_len(v);\n        if (len > n) len = n;\n        size_t cap = 16 + (size_t)(len > 0 ? len : 1) * 64;\n        char *r = malloc(cap);\n        if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n        int off = 0; co_catf(r, cap, &off, \"%s\", k == 'T' ? \"(\" : \"[\");\n        /* sig 원소 수 n개를 모두 소비(파싱 정합)하되 표시는\n           실제 len개만 — 런타임 리스트가 변이로 길어져도 안전. */\n        for (i64 i = 0; i < n; i++) {\n            char *s = co_show_node(i < len ? co_list_get(v, i) : 0, sp);\n            if (i < len) co_catf(r, cap, &off, \"%s%s\", i ? \", \" : \"\", s);\n            free(s);\n        }\n        co_catf(r, cap, &off, \"%s\", k == 'T' ? \")\" : \"]\");\n        return r;\n    }\n    case 'M': {\n        int n = 0;\n        while (**sp != ':') { n = n * 10 + (**sp - '0'); (*sp)++; }\n        (*sp)++;\n        size_t cap = 64 + (size_t)(n > 0 ? n : 1) * 96;\n        char *r = malloc(cap);\n        if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n        int off = 0; co_catf(r, cap, &off, \"{\");\n        int shown = 0;\n        for (int j = 0; j < n; j++) {\n            int kl = 0;\n            while (**sp != ':') { kl = kl * 10 + (**sp - '0'); (*sp)++; }\n            (*sp)++;\n            char *key = malloc((size_t)kl + 1);\n            memcpy(key, *sp, (size_t)kl); key[kl] = 0; *sp += kl;\n            i64 vv = 0; int found = 0;\n            for (co_map_ent *e = (co_map_ent *)(uintptr_t)v; e; e = e->next) {\n                if (!strcmp(e->k, key)) { vv = e->v; found = 1; break; }\n            }\n            if (found) {\n                char *s = co_show_node(vv, sp);\n                co_catf(r, cap, &off, \"%s%s: %s\", shown ? \", \" : \"\", key, s);\n                free(s);\n                shown++;\n            } else {\n                char *s = co_show_node(0, sp);\n                free(s);\n            }\n            free(key);\n        }\n        co_catf(r, cap, &off, \"}\");\n        return r;\n    }\n    case 'h': return co_ch_show(v);\n    case 'w': return strdup(\"chan_wait\");\n    default:\n        return strdup(\"?\");\n    }\n}\nstatic char *co_show_typed(i64 v, const char *sig) {\n    return co_show_node(v, &sig);\n}\n/* 런타임 sig 디스패치 — 맵 엔트리/for-in 쌍 등 정적 종류를 모르는\n   값의 표시용. sig가 NULL이면 'i'(%lld)로 폴백. */\nstatic char *co_show_node_sig(i64 v, const char *sig) {\n    const char *sp = sig ? sig : \"i\";\n    return co_show_node(v, &sp);\n}\n\n",
            );
        }
        // enum 변형 필드 시그니처 레지스트리 — co_enum_show의 'i'
        // 분기가 (tname,vname,필드위치)로 조회. SigSlot::Val만 방출.
        out.push_str(
            "static const char *co_enum_field_sig(const char *tn, const char *vn, i64 i) {\n",
        );
        for ((tn, vn), slots) in &self.enum_variant_sigs {
            for (i, slot) in slots.iter().enumerate() {
                if let SigSlot::Val(fs) = slot {
                    let sig = self.field_seq_sig(fs);
                    out.push_str(&format!(
                        "    if (!strcmp(tn, {}) && !strcmp(vn, {}) && i == {i}) return {};\n",
                        Self::c_string(tn),
                        Self::c_string(vn),
                        Self::c_string(&sig)
                    ));
                }
            }
        }
        out.push_str("    (void)tn; (void)vn; (void)i;\n    return 0;\n}\n\n");
        // struct 표시 함수 — enum의 's' 필드(co_enum_show)가
        // co_struct_show_named로 이름 조회한다. 인터프리터 Display와
        // 동일하게 `Name { f: v, ... }` 형식. 필드 종류는 c_type과
        // enum_types로 판별한다.
        if !struct_show_specs.is_empty() {
            for (cname, _, _) in &struct_show_specs {
                out.push_str(&format!("static char *co_show_{cname}(void *vp);\n"));
            }
            for (cname, koname, fields) in &struct_show_specs {
                // 표시명은 printf 포맷이 아니라 %s 인자로 전달한다 —
                // 필드명이 `%`·`"` 등을 포함해도 포맷 스트링 인젝션과
                // C 문자열 탈출이 모두 원천 차단된다(c_string은 따옴표
                // 이스케이프만 담당).
                out.push_str(&format!(
                    "static char *co_show_{cname}(void *vp) {{\n    struct {cname} *p = (struct {cname} *)vp;\n    size_t cap = {} ;\n    char *r = malloc(cap);\n    if (!r) {{ fprintf(stderr, \"out of memory\\n\"); exit(1); }}\n    int off = 0; co_catf(r, cap, &off, \"%s {{\", {});\n",
                    128 + fields.len() * 384,
                    Self::c_string(koname)
                ));
                for (i, (kname, cname_f, fty, fsym)) in fields.iter().enumerate() {
                    let ct = self.c_type(fty);
                    let sep = if i == 0 { " " } else { ", " };
                    let kname_lit = Self::c_string(kname);
                    // 컬렉션 필드 — struct_field_seqs의 시그니처로
                    // 원소별 디코드 표시(포인터 출력 방지).
                    if let Some(fs) = self.struct_field_seqs.get(&(cname.clone(), *fsym)) {
                        let sig = self.field_seq_sig(fs);
                        out.push_str(&format!(
                            "    co_catf(r, cap, &off, \"{sep}%s: %s\", {}, co_show_typed((i64)p->{}, {}));\n",
                            kname_lit,
                            cname_f,
                            Self::c_string(&sig)
                        ));
                    } else if let Some(sn) = ct.strip_prefix("struct ") {
                        out.push_str(&format!(
                            "    co_catf(r, cap, &off, \"{sep}%s: %s\", {}, co_show_{sn}(&p->{}));\n",
                            kname_lit, cname_f
                        ));
                    } else if matches!(fty, co_ast::Type::Named(id) if self.enum_types.contains(id))
                    {
                        out.push_str(&format!(
                            "    co_catf(r, cap, &off, \"{sep}%s: %s\", {}, co_enum_show((i64)p->{}));\n",
                            kname_lit, cname_f
                        ));
                    } else if ct == "f64" {
                        out.push_str(&format!(
                            "    {{ char _fb[400]; co_fmt_f64(p->{}, _fb, sizeof _fb); co_catf(r, cap, &off, \"{sep}%s: %s\", {}, _fb); }}\n",
                            cname_f, kname_lit
                        ));
                    } else if ct == "char*" {
                        out.push_str(&format!(
                            "    co_catf(r, cap, &off, \"{sep}%s: %s\", {}, p->{});\n",
                            kname_lit, cname_f
                        ));
                    } else {
                        out.push_str(&format!(
                            "    co_catf(r, cap, &off, \"{sep}%s: %lld\", {}, (long long)p->{});\n",
                            kname_lit, cname_f
                        ));
                    }
                }
                out.push_str("    co_catf(r, cap, &off, \" }\");\n    return r;\n}\n\n");
            }
        }
        // 일반 컬렉션 표시 — 타입 미추적 원소는 i64 슬롯 그대로
        // %lld 출력(문자열/실수 원소는 태그드 유니온 부재로 정수
        // 표시 — 동종 struct/enum/문자열/실수는 전용 showlist가 처리).
        out.push_str(
            "static char *co_list_show(i64 lp) {\n    co_list *l = (co_list *)(uintptr_t)lp;\n    /* 원소별 런타임 sig 디코드 — 정적 추적이 없는 리스트\n       (fn 인자·values() 등)도 인터프리터 형식으로 표시. */\n    char **vals = malloc(sizeof(char *) * (size_t)(l->len ? l->len : 1));\n    if (!vals) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    size_t cap = 16;\n    for (i64 i = 0; i < l->len; i++) {\n        const char *sp = (l->sigs && l->sigs[i]) ? l->sigs[i] : \"i\";\n        vals[i] = co_show_node(l->data[i], &sp);\n        cap += strlen(vals[i]) + 4;\n    }\n    char *r = malloc(cap);\n    if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    int off = 0; co_catf(r, cap, &off, \"[\");\n    for (i64 i = 0; i < l->len; i++) {\n        co_catf(r, cap, &off, \"%s%s\", i ? \", \" : \"\", vals[i]);\n    }\n    co_catf(r, cap, &off, \"]\");\n    return r;\n}\n\n",
        );
        out.push_str(
            "static char *co_map_show(i64 mp) {\n    i64 n = 0;\n    for (co_map_ent *e = (co_map_ent *)(uintptr_t)mp; e; e = e->next) n++;\n    /* 엔트리별 런타임 sig로 값 디코드 — 정적 추적이 없는 맵\n       (fn 인자 등)도 인터프리터 형식으로 표시한다. */\n    co_map_ent **arr = malloc(sizeof(co_map_ent *) * (size_t)(n ? n : 1));\n    char **vals = malloc(sizeof(char *) * (size_t)(n ? n : 1));\n    if (!arr || !vals) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    i64 i = 0;\n    for (co_map_ent *e = (co_map_ent *)(uintptr_t)mp; e; e = e->next) arr[i++] = e;\n    size_t cap = 64;\n    for (i64 j = 0; j < n; j++) {\n        const char *sp = arr[j]->sig ? arr[j]->sig : \"i\";\n        vals[j] = co_show_node(arr[j]->v, &sp);\n        cap += strlen(arr[j]->k) + strlen(vals[j]) + 4;\n    }\n    char *r = malloc(cap);\n    if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    int off = 0; co_catf(r, cap, &off, \"{\");\n    /* co_map_set은 헤드 삽입 — 역순 노드를 거슬러 올라가며 출력하면\n       삽입 순서와 같다(co_map_kv_at과 동일 논리). */\n    for (i64 j = n - 1; j >= 0; j--) {\n        co_catf(r, cap, &off, \"%s%s: %s\", j == n - 1 ? \"\" : \", \", arr[j]->k, vals[j]);\n    }\n    free(arr); free(vals);\n    co_catf(r, cap, &off, \"}\");\n    return r;\n}\n\n",
        );
        // 길이 미추적 중첩 시퀀스 표시 — co_list_show와 동일하게 원소별
        // 런타임 sig를 디코드하되 튜플(is_tuple)은 ( ) 구분자를 쓴다.
        // 정적 kinds가 비어 emit_seq_elem_show가 호출한다.
        out.push_str(
            "static char *co_seq_show_dyn(i64 lp, i64 is_tuple) {
    co_list *l = (co_list *)(uintptr_t)lp;
    char **vals = malloc(sizeof(char *) * (size_t)(l->len ? l->len : 1));
    if (!vals) { fprintf(stderr, \"out of memory\\n\"); exit(1); }
    size_t cap = 16;
    for (i64 i = 0; i < l->len; i++) {
        const char *sp = (l->sigs && l->sigs[i]) ? l->sigs[i] : \"i\";
        vals[i] = co_show_node(l->data[i], &sp);
        cap += strlen(vals[i]) + 4;
    }
    char *r = malloc(cap);
    if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }
    int off = 0; co_catf(r, cap, &off, \"%s\", is_tuple ? \"(\" : \"[\");
    for (i64 i = 0; i < l->len; i++) {
        co_catf(r, cap, &off, \"%s%s\", i ? \", \" : \"\", vals[i]);
    }
    co_catf(r, cap, &off, \"%s\", is_tuple ? \")\" : \"]\");
    return r;
}

",
        );
        // 이름 → show fn 레지스트리 — co_enum_show의 's' 필드가 사용.
        // struct가 없는 프로그램에서도 정의해야 링크가 된다.
        out.push_str("static char *co_struct_show_named(const char *name, void *ptr) {\n");
        for (cname, _, _) in &struct_show_specs {
            out.push_str(&format!(
                "    if (!strcmp(name, \"{cname}\")) return co_show_{cname}(ptr);\n"
            ));
        }
        out.push_str("    (void)name; (void)ptr;\n    return strdup(\"?\");\n}\n\n");
        // 동종 원소 리스트 표시 — `println(l)`이 인터프리터처럼
        // `[elem, elem]`를 출력하도록. enum 원소는 co_enum_show,
        // struct 원소는 co_show_{Struct}(박스 포인터 역참조 없이
        // void* 캐스트 — co_box가 이미 힙 포인터).
        out.push_str(
            "static char *co_showlist_enum(i64 lp) {\n    co_list *l = (co_list *)(uintptr_t)lp;\n    size_t cap = 16 + (size_t)l->len * 96;\n    char *r = malloc(cap);\n    if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    int off = 0; co_catf(r, cap, &off, \"[\");\n    for (i64 i = 0; i < l->len; i++) {\n        char *s = co_enum_show(l->data[i]);\n        co_catf(r, cap, &off, \"%s%s\", i ? \", \" : \"\", s);\n    }\n    co_catf(r, cap, &off, \"]\");\n    return r;\n}\n\n",
        );
        // 동종 char*/f64 원소 리스트 — `println(["a","b"])`·
        // `println([1.5,2.5])` 인터프리터 형식.
        out.push_str(
            "static char *co_showlist_str(i64 lp) {\n    co_list *l = (co_list *)(uintptr_t)lp;\n    size_t cap = 16 + (size_t)l->len * 32;\n    char *r = malloc(cap);\n    if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    int off = 0; co_catf(r, cap, &off, \"[\");\n    for (i64 i = 0; i < l->len; i++) {\n        co_catf(r, cap, &off, \"%s%s\", i ? \", \" : \"\", (char *)(uintptr_t)l->data[i]);\n    }\n    co_catf(r, cap, &off, \"]\");\n    return r;\n}\n\n",
        );
        out.push_str(
            "static char *co_showlist_f64(i64 lp) {\n    co_list *l = (co_list *)(uintptr_t)lp;\n    size_t cap = 16 + (size_t)l->len * 400;\n    char *r = malloc(cap);\n    if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    int off = 0; co_catf(r, cap, &off, \"[\");\n    for (i64 i = 0; i < l->len; i++) {\n        char fb[400]; co_fmt_f64(co_bits_f64(l->data[i]), fb, sizeof fb);\n        co_catf(r, cap, &off, \"%s%s\", i ? \", \" : \"\", fb);\n    }\n    co_catf(r, cap, &off, \"]\");\n    return r;\n}\n\n",
        );
        for (cname, _, _) in &struct_show_specs {
            out.push_str(&format!(
                "static char *co_showlist_{cname}(i64 lp) {{\n    co_list *l = (co_list *)(uintptr_t)lp;\n    size_t cap = 16 + (size_t)l->len * 384;\n    char *r = malloc(cap);\n    if (!r) {{ fprintf(stderr, \"out of memory\\n\"); exit(1); }}\n    int off = 0; co_catf(r, cap, &off, \"[\");\n    for (i64 i = 0; i < l->len; i++) {{\n        char *s = co_show_{cname}((void *)(uintptr_t)l->data[i]);\n        co_catf(r, cap, &off, \"%s%s\", i ? \", \" : \"\", s);\n    }}\n    co_catf(r, cap, &off, \"]\");\n    return r;\n}}\n\n"
            ));
        }
        // trait 선언 — 기본 구현(본문이 있는 Function 아이템)을 수집.
        // impl Trait for Type에서 오버라이드되지 않은 기본 메서드를
        // impl 타입별 함수로 복제 방출하기 위해 forward decl 이전에
        // 등록한다(trait 자체는 C 심볼을 만들지 않는다).
        for item in &program.items {
            if let co_ast::Item::Trait(t) = item {
                let tname = self.symbols.resolve(t.name).to_string();
                let mut defs = Vec::new();
                for ti in &t.items {
                    if let co_ast::TraitItem::Function { sig, .. } = ti {
                        if !sig.body.stmts.is_empty() {
                            defs.push((self.symbols.resolve(sig.name).to_string(), sig.clone()));
                        }
                    }
                }
                if !defs.is_empty() {
                    self.trait_defaults.insert(tname, defs);
                }
            }
        }
        // 람다 사전 스캔 — co_lam_N 번호를 span.start로 부여하고
        // 프로토타입을 fn 정의보다 먼저 방출한다(람다 fn 정의는 파일
        // 끝에 오므로 사용부보다 앞에 선언이 필요하다).
        self.scan_lambda_ids(program);
        for n in 0..self.lambda_count {
            out.push_str(&format!(
                "static i64 co_lam_{n}(co_env *cap, i64 _a0, i64 _a1, i64 _a2, i64 _a3, i64 _a4, i64 _a5, i64 _a6, i64 _a7);\n"
            ));
        }
        // async 메타 사전 수집 — suspend 슬롯 스캔이 await 피연산자
        // 타입을 fn_rets에서 조회하므로 forward decls보다 먼저 채운다.
        for item in &program.items {
            if let co_ast::Item::Function(f) = item {
                if f.is_async {
                    self.async_fns.insert(f.name);
                }
                let fn_c = self.resolve_for(f.name, NameKind::Func);
                let ret = self.c_ret_type(f);
                self.fn_rets.insert(fn_c, ret);
            }
        }
        // __co_suspend 스캔 — 다음 세그먼트의 await 결과 슬롯 타입을
        // seg_slot_tys에 기록한다(forward decls의 파라미터 오버라이드용).
        for item in &program.items {
            if let co_ast::Item::Function(f) = item {
                self.scan_fn_suspend_slots(f);
            }
        }
        // struct Option/Result 필드 페이로드 프리스캔 — 베어
        // `Option`/`Result` 필드의 unwrap 페이로드를 struct 리터럴
        // 관측으로 채운다(fn 본문 방출 전이어야 적용된다).
        self.prescan_optres_field_payloads(program);
        // Forward decls
        for item in &program.items {
            if let co_ast::Item::Function(f) = item {
                if f.is_async {
                    // async fn — 호출을 co_task 생성으로 바꾸고 await는
                    // desugar된 __co_istask/__co_suspend 프로토콜로
                    // eager 구동한다(런타임은 프렐류드의 co_task).
                    self.async_fns.insert(f.name);
                }
                let fn_c = self.resolve_for(f.name, NameKind::Func);
                self.fn_defs.insert(f.name);
                let mut ret = self.c_ret_type(f);
                // async 세그먼트 반환형 — 소유 async fn의 선언 반환형.
                if let Some(t) = self.seg_ret_tys.get(&fn_c) {
                    ret = t.clone();
                }
                // 호출부의 반환 타입/컬렉션 종류 추론용 테이블 —
                // forward decl 시점에 미리 채운다.
                self.fn_rets.insert(fn_c.clone(), ret.clone());
                let mut ptys: Vec<String> = f.params.iter().map(|p| self.c_type(&p.ty)).collect();
                // async 세그먼트 carried 슬롯 — desugar가 동적 타입으로
                // 내린 파라미터를 suspend args 역추적 결과로 복원한다.
                if let Some(tys) = self.seg_param_tys.get(&fn_c) {
                    for (i, t) in tys.iter().enumerate() {
                        if let (Some(t), Some(slot)) = (t, ptys.get_mut(i)) {
                            *slot = t.clone();
                        }
                    }
                }
                self.fn_param_tys.insert(fn_c.clone(), ptys.clone());
                // 무타입 파라미터 위치 — 호출부 sig 스테이징 대상.
                let uidxs: Vec<usize> = f
                    .params
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| {
                        matches!(&*p.ty, co_ast::Type::Named(id) if *id == co_symbol::SymbolId::INVALID)
                    })
                    .map(|(i, _)| i)
                    .collect();
                if !uidxs.is_empty() {
                    self.fn_untyped_idxs.insert(fn_c.clone(), uidxs);
                }
                if let Some(k) = f
                    .return_type
                    .as_deref()
                    .and_then(|t| self.coll_kind_of_ty_sym(t))
                {
                    self.fn_ret_kinds.insert(fn_c.clone(), k);
                }
                // enum 반환 함수 — let 대입 시 enum_syms 전파용.
                if let Some(co_ast::Type::Named(id)) = f.return_type.as_deref() {
                    if self.enum_types.contains(id) {
                        self.fn_ret_enums.insert(fn_c.clone());
                    }
                }
                // bool 반환 함수 — `println(f())`/`let b = f()`의
                // true/false 표시용(async fn도 선언 반환형이 결과형).
                if f.return_type.as_deref().is_some_and(|t| self.ty_is_bool(t)) {
                    self.fn_ret_bools.insert(fn_c.clone());
                }
                // async fn — await 결과 원소 종류를 선언 반환형에서
                // 복원(desugar가 반환 스캔을 태스크로 오염시킨다).
                if f.is_async {
                    if let Some(elem) = f.return_type.as_deref().map(|t| self.ty_ret_elem(t)) {
                        self.fn_ret_slot_elems.insert(fn_c.clone(), elem);
                    }
                }
                out.push_str(&format!("{} {}(", ret, fn_c));
                for (i, p) in f.params.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&ptys[i]);
                    out.push_str(&format!(" {}", self.resolve_for(p.name, NameKind::Param)));
                }
                out.push_str(");\n");
                // fn 값 트램펄린 전방 선언 — `map(double_it)`처럼
                // 정의보다 앞선 본문에서 fn 이름을 값으로 쓸 때
                // co_fnwrap_*가 이미 선언돼 있어야 한다(async 제외 —
                // emit_fn_def가 비동기 fn에는 co_tramp_*만 생성).
                if !f.is_async {
                    out.push_str(&format!(
                        "static i64 co_fnwrap_{}(co_env *cap, i64 a0, i64 a1, i64 a2, i64 a3, i64 a4, i64 a5, i64 a6, i64 a7);\n",
                        fn_c
                    ));
                }
            }
            // impl 블록 — 호출부 디스패치(emit_method_call/method_c_type)가
            // 정의보다 먼저 fn 본문을 만날 수 있으므로 여기서 메서드
            // 테이블을 등록하고 포워드 선언한다. self 첫 파라미터는
            // impl 대상 타입으로 대체한다(파서가 ty를 INVALID로 둠).
            if let co_ast::Item::Impl(im) = item {
                // trait impl도 동일하게 디스패치한다 — KO에서 impl
                // 메서드 호출은 정적 타입 기준이라 trait명은 타입검사
                // 전용이며 C 백엔드는 시그니처 검사를 하지 않는다.
                // trait 선언의 기본 메서드는 impl에서 오버라이드되지
                // 않으면 impl 타입별 함수로 복제 방출한다.
                if !im.generics.is_empty() {
                    return Err("C backend: generic impl blocks are not supported".to_string());
                }
                let ty_name = self.symbols.resolve(im.type_name).to_string();
                let self_ty = self.c_type(&co_ast::Type::Named(im.type_name));
                for (method, f) in self.impl_method_list(im) {
                    let fn_c = Self::impl_method_cname(&ty_name, &method);
                    let ret = self.c_ret_type(&f);
                    let has_self = f
                        .params
                        .first()
                        .is_some_and(|p| self.symbols.resolve(p.name) == "self");
                    let param_tys: Vec<String> = f
                        .params
                        .iter()
                        .enumerate()
                        .map(|(i, p)| {
                            if i == 0 && has_self {
                                self_ty.clone()
                            } else {
                                self.c_type(&p.ty)
                            }
                        })
                        .collect();
                    if has_self {
                        self.impl_methods
                            .insert((self_ty.clone(), method), (fn_c.clone(), ret.clone()));
                    }
                    out.push_str(&format!("{} {}(", ret, fn_c));
                    for (i, (p, t)) in f.params.iter().zip(&param_tys).enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        out.push_str(t);
                        out.push_str(&format!(" {}", self.resolve_for(p.name, NameKind::Param)));
                    }
                    out.push_str(");\n");
                }
            }
        }
        out.push('\n');

        for item in &program.items {
            if let co_ast::Item::Function(f) = item {
                let fn_c = self.resolve_for(f.name, NameKind::Func);
                let mut ret = self.c_ret_type(f);
                if let Some(t) = self.seg_ret_tys.get(&fn_c) {
                    ret = t.clone();
                }
                let mut param_tys: Vec<String> =
                    f.params.iter().map(|p| self.c_type(&p.ty)).collect();
                // async 세그먼트 carried 슬롯 — forward decl과 동일하게
                // suspend args 역추적 타입을 적용한다(본문 var_types도
                // 이 목록에서 기록되므로 일치가 보장된다).
                if let Some(tys) = self.seg_param_tys.get(&fn_c) {
                    for (i, t) in tys.iter().enumerate() {
                        if let (Some(t), Some(slot)) = (t, param_tys.get_mut(i)) {
                            *slot = t.clone();
                        }
                    }
                }
                self.emit_fn_def(&mut out, f, &fn_c, &ret, &param_tys)?;
                // async fn — co_task.run 트램펄린. i64 args[] 슬롯을
                // 파라미터 타입으로 복원해 실제 fn을 호출하고 결과를
                // i64 비트 패턴으로 정규화한다(char*/f64 보존).
                if f.is_async {
                    if f.params.len() > 24 {
                        return Err(format!(
                            "C backend: async fn `{}` has {} params (max 24)",
                            self.symbols.resolve(f.name),
                            f.params.len()
                        ));
                    }
                    let tramp = format!("co_tramp_{}", fn_c);
                    out.push_str(&format!("static i64 {tramp}(co_task *t) {{\n    "));
                    // struct 반환 — i64 슬롯엔 co_box 힙 포인터.
                    // await 측 디코드가 역참조해 struct 값을 복원한다.
                    let struct_ret = ret.strip_prefix("struct ").map(str::to_string);
                    if ret == "void" {
                        // Unit 반환 async fn — 값을 만들지 않는다.
                        out.push_str(&fn_c);
                        out.push('(');
                    } else {
                        out.push_str("return ");
                        match ret.as_str() {
                            "char*" => out.push_str("(i64)(uintptr_t)("),
                            "f64" => out.push_str("co_f64_bits("),
                            _ => {}
                        }
                        if struct_ret.is_some() {
                            out.push_str(&format!("({{ {ret} _r = "));
                        }
                        out.push_str(&fn_c);
                        out.push('(');
                    }
                    for (i, pty) in param_tys.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        match pty.as_str() {
                            "char*" => out.push_str(&format!("(char *)(uintptr_t)t->args[{i}]")),
                            // t->args는 i64 비트 패턴 — f64 복원은
                            // co_bits_f64(디코드). co_f64_bits는
                            // f64→i64 인코딩이라 방향이 반대다.
                            "f64" => out.push_str(&format!("co_bits_f64(t->args[{i}])")),
                            "i64" | "int" | "u64" | "void" => {
                                out.push_str(&format!("t->args[{i}]"))
                            }
                            // struct 파라미터 — 호출부가 힙에 복사한
                            // 값을 역참조해 값으로 복원한다.
                            p if p.starts_with("struct ") => {
                                out.push_str(&format!("*({p} *)(uintptr_t)t->args[{i}]"))
                            }
                            _ => {
                                return Err(format!(
                                    "C backend: async fn `{}` has unsupported param type `{pty}`",
                                    self.symbols.resolve(f.name)
                                ));
                            }
                        }
                    }
                    out.push(')');
                    if let Some(sn) = &struct_ret {
                        out.push_str(&format!("; co_box_{sn}(_r); }})"));
                    } else if ret != "void" && matches!(ret.as_str(), "char*" | "f64") {
                        out.push(')');
                    }
                    out.push(';');
                    if ret == "void" {
                        out.push_str("\n    return 0;");
                    }
                    out.push_str("\n}\n\n");
                } else {
                    // fn 값 트램펄린 — `let f = double`·`l.map(double)`에서
                    // Path가 co_closure를 담도록 co_fnwrap_{fn_c}를 생성.
                    // i64 슬롯 인자를 파라미터 타입으로 복원하고 반환값을
                    // i64 비트 패턴으로 정규화한다(co_tramp_*와 동일 규약,
                    // async 제외 — 태스크 의미론이 달라 별도 지원 필요).
                    let w = format!("co_fnwrap_{}", fn_c);
                    out.push_str(&format!("static i64 {w}(co_env *cap"));
                    for i in 0..8 {
                        out.push_str(&format!(", i64 a{i}"));
                    }
                    out.push_str(") {\n    ");
                    let mut wrapped = false;
                    if ret == "void" {
                        out.push_str(&fn_c);
                        out.push('(');
                    } else {
                        out.push_str("return ");
                        match ret.as_str() {
                            "char*" => {
                                out.push_str("(i64)(uintptr_t)(");
                                wrapped = true;
                            }
                            "f64" => {
                                out.push_str("co_f64_bits(");
                                wrapped = true;
                            }
                            r if r.starts_with("struct ") => {
                                out.push_str(&format!(
                                    "co_box_{}(",
                                    r.strip_prefix("struct ").unwrap_or("")
                                ));
                                wrapped = true;
                            }
                            _ => {}
                        }
                        out.push_str(&fn_c);
                        out.push('(');
                    }
                    for (i, pty) in param_tys.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        if i < 8 {
                            match pty.as_str() {
                                "char*" => out.push_str(&format!("(char *)(uintptr_t)a{i}")),
                                "f64" => out.push_str(&format!("co_bits_f64(a{i})")),
                                "i64" | "int" | "u64" | "void" => out.push_str(&format!("a{i}")),
                                p if p.starts_with("struct ") => {
                                    out.push_str(&format!("*({p} *)(uintptr_t)a{i}"))
                                }
                                _ => {
                                    return Err(format!(
                                        "C backend: fn `{}` has unsupported param type `{pty}` for fn-value",
                                        self.symbols.resolve(f.name)
                                    ));
                                }
                            }
                        } else {
                            // 8인자 클로저 ABI 한계 — 초과 파라미터는 0 패딩.
                            out.push('0');
                        }
                    }
                    out.push(')');
                    if wrapped {
                        out.push(')');
                    }
                    if ret == "void" {
                        out.push_str(";\n    return CO_UNIT;");
                    } else {
                        out.push(';');
                    }
                    out.push_str("\n}\n\n");
                }
            } else if let co_ast::Item::Impl(im) = item {
                let ty_name = self.symbols.resolve(im.type_name).to_string();
                let self_ty = self.c_type(&co_ast::Type::Named(im.type_name));
                for (method, f) in self.impl_method_list(im) {
                    let fn_c = Self::impl_method_cname(&ty_name, &method);
                    let ret = self.c_ret_type(&f);
                    let has_self = f
                        .params
                        .first()
                        .is_some_and(|p| self.symbols.resolve(p.name) == "self");
                    let param_tys: Vec<String> = f
                        .params
                        .iter()
                        .enumerate()
                        .map(|(i, p)| {
                            if i == 0 && has_self {
                                self_ty.clone()
                            } else {
                                self.c_type(&p.ty)
                            }
                        })
                        .collect();
                    self.emit_fn_def(&mut out, &f, &fn_c, &ret, &param_tys)?;
                }
            }
        }
        // 대기 중인 람다 fn 정의 방출 — 람다 본문 안의 중첩 람다가 방출
        // 중 추가될 수 있으므로 큐가 빌 때까지 반복한다. 번호는 생성
        // 시점에 유일하게 부여되므로 dedup 불필요(trait 기본 메서드가
        // 여러 impl로 복제되면 각각 별도 co_lam_N으로 방출 — 캡처
        // 타입이 impl마다 다를 수 있어 오히려 정확하다).
        while let Some(p) = self.pending_lambdas.pop() {
            self.emit_lambda_def(&mut out, p.n, &p.lam, &p.caps, p.spec)?;
        }
        out.push_str("int main(void) {\n");
        let mut entry_i64 = false;
        for item in &program.items {
            if let co_ast::Item::Function(f) = item {
                let name = self.symbols.resolve(f.name);
                if name == "main" || name == "메인" || name == "メイン" {
                    let call = format!("{}()", self.resolve_for(f.name, NameKind::Func));
                    // Int 반환만 종료 코드로 전달한다. char*/struct/void는
                    // `(int)` 캐스팅이 컴파일 오류가 되므로 버린다.
                    if self.ret_is_int(f) {
                        out.push_str(&format!("    i64 co_exit = {};\n", call));
                        entry_i64 = true;
                    } else {
                        out.push_str(&format!("    (void){};\n", call));
                    }
                }
            }
        }
        if entry_i64 {
            out.push_str("    return (int)co_exit;\n}\n");
        } else {
            out.push_str("    return 0;\n}\n");
        }
        Ok(out)
    }

    /// impl 블록의 방출 대상 메서드 목록 — impl에 정의된 Function
    /// 아이템에 더해, trait impl이면 trait 선언의 기본 구현 중
    /// 오버라이드되지 않은 메서드를 (이름, Function 클론)으로 덧붙인다.
    /// 반환값은 소유라 호출부에서 self를 자유롭게 mutate할 수 있다.
    fn impl_method_list(&self, im: &co_ast::Impl) -> Vec<(String, co_ast::Function)> {
        let mut out: Vec<(String, co_ast::Function)> = im
            .items
            .iter()
            .filter_map(|m| match m {
                co_ast::Item::Function(f) => {
                    Some((self.symbols.resolve(f.name).to_string(), f.clone()))
                }
                _ => None,
            })
            .collect();
        if let Some(tn) = im.trait_name {
            let tname = self.symbols.resolve(tn).to_string();
            if let Some(defs) = self.trait_defaults.get(&tname) {
                for (mn, tf) in defs {
                    if !out.iter().any(|(n, _)| n == mn) {
                        out.push((mn.clone(), tf.clone()));
                    }
                }
            }
        }
        out
    }

    /// impl 메서드 C 심볼명 — 타입/메서드 원문을 바이트 단위 hex로
    /// 인코딩한다. hex는 [0-9a-f]만 포함하므로 `_` 구분자가 인코딩
    /// 내부에 나타날 수 없고, 임의 바이트(비ASCII·아포스트로피·공백
    /// 포함 선언명)가 유효한 C 식별자로 결정적·단사 주입된다.
    /// 이전 `co_m_{ty}_{method}`는 `S`+`x_y`와 `S_x`+`y`가
    /// `co_m_S_x_y`로 충돌하고 비ASCII 이름이 그대로 새어나갔다.
    fn impl_method_cname(ty_name: &str, method: &str) -> String {
        fn hex(s: &str) -> String {
            s.bytes().map(|b| format!("{b:02x}")).collect()
        }
        format!("co_m_{}_{}", hex(ty_name), hex(method))
    }

    /// 함수 정의 방출 — 일반 fn과 impl 메서드가 공유한다.
    /// `param_tys`는 이미 self 타입 대체 등이 반영된 최종 C 타입 목록.
    /// fn마다 param 맵/타입 테이블을 초기화한다 — SymbolId가 이름 기준
    /// intern이라 다른 fn의 동명 심볼이 id를 공유해 resolve_any가
    /// arg_를 잘못 반환하는 버그가 있었다.
    fn emit_fn_def(
        &mut self,
        out: &mut String,
        f: &co_ast::Function,
        fn_c: &str,
        ret: &str,
        param_tys: &[String],
    ) -> Result<(), String> {
        out.push_str(&format!("{} {}(", ret, fn_c));
        for (i, p) in f.params.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(&param_tys[i]);
            out.push_str(&format!(" {}", self.resolve_for(p.name, NameKind::Param)));
        }
        out.push_str(") {\n");
        // 반환 sig 기본값 — 미계측 반환 경로(암묵 return, bare return)가
        // 이전 호출의 _co_last_sig를 호출부에 잘못 전파하지 않게 한다.
        out.push_str("    _co_last_sig = \"i\";\n");
        self.sym_map_param.clear();
        self.var_types.clear();
        // 반환 종류 기록 대상 — S::Return/꼬리 표현식이 fn_ret_seq에
        // 쌓이도록 현재 fn 컨텍스트를 설정한다.
        self.cur_fn = Some(fn_c.to_string());
        self.cur_fn_params = f.params.iter().map(|p| p.name).collect();
        self.cur_fn_untyped_params = f
            .params
            .iter()
            .filter(|p| matches!(&*p.ty, co_ast::Type::Named(id) if *id == co_symbol::SymbolId::INVALID))
            .map(|p| p.name)
            .collect();
        // dyn_sig_syms도 fn 스코프 — 파라미터/지역 바인딩의 dyn sig가
        // SymbolId 이름 intern 공유로 후속 fn/람다에 유출되면 안 된다
        // (예: fn id(t)의 무타입 t와 main의 지역 t). 진입 시 비우고
        // 탈출 시 복원한다.
        let saved_dynsig = std::mem::take(&mut self.dyn_sig_syms);
        // coll_kinds도 SymbolId 이름 intern 충돌 대상 — fn마다 초기화.
        self.coll_kinds.clear();
        self.list_elem_enums.clear();
        self.list_elem_structs.clear();
        self.map_val_structs.clear();
        self.map_lit_vals.clear();
        self.map_val_enums.clear();
        self.list_elem_strs.clear();
        self.list_elem_f64s.clear();
        self.bool_syms.clear();
        self.tuple_tys.clear();
        self.char_syms.clear();
        self.int_syms.clear();
        self.enum_syms.clear();
        self.optres_syms.clear();
        self.optres_payloads.clear();
        self.optres_err_payloads.clear();
        self.range_syms.clear();
        // task_syms/task_ret_tys도 SymbolId 이름 intern 충돌 대상.
        self.task_syms.clear();
        self.task_ret_tys.clear();
        self.chan_syms.clear();
        // sym_map_local도 fn마다 초기화 — 이름은 var_{이름}으로 결정적이라
        // 재생성해도 동일하지만, 이전 fn의 지역 심볼이 남아 있으면
        // 클로저 캡처 집합에 다른 fn의 변수가 섞여 미선언 C 변수를
        // 참조하는 버그가 있었다.
        self.sym_map_local.clear();
        self.closure_syms.clear();
        self.local_scopes.clear();
        self.local_scopes.push(Vec::new());
        for (i, p) in f.params.iter().enumerate() {
            // 시그니처는 clear 전에 출력됐지만 이름은 결정적 — 여기서
            // 재등록해 본문 resolve_any가 arg_를 찾게 한다.
            self.resolve_for(p.name, NameKind::Param);
            self.var_types.insert(p.name, param_tys[i].clone());
            // 무타입 파라미터 — 호출부가 `_co_psig[i]`에 스테이징한
            // 런타임 sig를 dyn sig 변수로 캡처한다. println/len/중첩
            // 호출의 sig 전파가 이 값을 소비한다. 타이머 있는 파라미터는
            // 다른 fn의 동명 무타입 파라미터가 남긴 dyn sig가 유출되지
            // 않게 제거한다(SymbolId는 이름 intern 공유 가능).
            if matches!(&*p.ty, co_ast::Type::Named(id) if *id == co_symbol::SymbolId::INVALID) {
                let pc = self.resolve_for(p.name, NameKind::Param);
                let sigv = format!("{pc}__co_psig");
                out.push_str(&format!(
                    "    const char *{sigv} = _co_psig[{i}] ? _co_psig[{i}] : \"i\";\n"
                ));
                self.dyn_sig_syms.insert(p.name, sigv);
            } else {
                self.dyn_sig_syms.remove(&p.name);
            }
            if let Some(k) = self.coll_kind_of_ty_sym(&p.ty) {
                self.coll_kinds.insert(p.name, k);
            }
            // 컬렉션 타입 파라미터 — 원소/값 종류를 정적 테이블에
            // 등록해 `opts[0].unwrap()`·`m["k"].unwrap()` 같은
            // 원소 접근의 Option/Result 추적을 가능하게 한다.
            match &*p.ty {
                co_ast::Type::List(et) | co_ast::Type::Array(et, _) | co_ast::Type::Slice(et) => {
                    let ek = self.param_ty_elem(et);
                    self.tuple_tys.insert(p.name, (vec![ek], false));
                }
                co_ast::Type::Tuple(ts) => {
                    let kinds: Vec<TupleElem> = ts.iter().map(|t| self.param_ty_elem(t)).collect();
                    self.tuple_tys.insert(p.name, (kinds, true));
                }
                co_ast::Type::Map(_, vt) => {
                    let vk = self.param_ty_elem(vt);
                    self.map_uni_vals.insert(p.name, vk);
                }
                _ => {}
            }
            // Option/Result 타입 파라미터 — `o.unwrap()`/`o.is_some()`
            // 디스패치와 fn 반환 optres 전파용으로 등록한다.
            if let Some(TupleElem::OptRes(k, pk, ek)) = self.ty_optres_elem(&p.ty) {
                self.optres_syms.insert(p.name, k);
                if let Some(pke) = pk {
                    self.optres_payloads.insert(p.name, *pke);
                }
                if let Some(eke) = ek {
                    self.optres_err_payloads.insert(p.name, *eke);
                }
            }
            // enum 타입 파라미터 — match TupleStruct/println 판별용.
            // C 타입은 i64(co_enum 포인터) 슬롯.
            if let co_ast::Type::Named(id) = &*p.ty {
                if self.enum_types.contains(id) {
                    self.enum_syms.insert(p.name);
                }
            }
            // bool/char 타입 파라미터 — `println(b)`가 true/false·
            // 문자로 표시되도록 등록(C 타입은 int/i64라 c_type만으로
            // 구분 불가). `bool`/`char` 소문자 별칭 Named도 포함.
            let pb = matches!(&*p.ty, co_ast::Type::Bool)
                || matches!(&*p.ty, co_ast::Type::Named(id)
                    if *id != co_symbol::SymbolId::INVALID
                        && self.symbols.resolve(*id) == "bool");
            if pb {
                self.bool_syms.insert(p.name);
            }
            let pc = matches!(&*p.ty, co_ast::Type::Char)
                || matches!(&*p.ty, co_ast::Type::Named(id)
                    if *id != co_symbol::SymbolId::INVALID
                        && self.symbols.resolve(*id) == "char");
            if pc {
                self.char_syms.insert(p.name);
            }
            // int 타입 파라미터 — `len(n)` 등의 "got int" 오류 판별.
            let pi = matches!(
                &*p.ty,
                co_ast::Type::Int8
                    | co_ast::Type::Int16
                    | co_ast::Type::Int32
                    | co_ast::Type::Int64
                    | co_ast::Type::Int128
                    | co_ast::Type::UInt8
                    | co_ast::Type::UInt16
                    | co_ast::Type::UInt32
                    | co_ast::Type::UInt64
                    | co_ast::Type::UInt128
            ) || matches!(&*p.ty, co_ast::Type::Named(id)
                if *id != co_symbol::SymbolId::INVALID
                    && matches!(self.symbols.resolve(*id), "int" | "i64" | "i32" | "i16" | "i8" | "u64" | "u32" | "u16" | "u8"));
            if pi {
                self.int_syms.insert(p.name);
            }
            // async 세그먼트의 await 결과 슬롯(마지막 파라미터) —
            // desugar의 List(Unit) 동적 마커가 남긴 잘못된 coll/tuple
            // 추적을 실제 await 결과 kind로 교체한다(var_types는
            // seg_param_tys 복원 C 타입 유지).
            if i + 1 == f.params.len() {
                if let Some(elem) = self.seg_slot_elems.get(fn_c).cloned() {
                    self.seed_slot_elem(p.name, &elem);
                }
                // 채널 recv await 슬롯 — 꼬리 호출 직전 부모 세그먼트가
                // recv를 평가해 _co_last_sig에 원소 sig를 남겼으므로
                // 세그먼트 진입에서 dyn sig 변수를 캡처한다.
                if self.seg_slot_chandyn.contains(fn_c) {
                    let pc = self.resolve_for(p.name, NameKind::Param);
                    let sigv = format!("{pc}__co_sig");
                    out.push_str(&format!("    const char *{sigv} = _co_last_sig;\n"));
                    self.dyn_sig_syms.insert(p.name, sigv);
                }
            }
        }
        // 꼬리 표현식은 반환값 — 인터프리터는 블록 마지막 Expr의 값을
        // 돌려주므로 `return <expr>`와 동등하게 tmp에 모은 뒤 반환한다.
        // 특수 식(if/match/try/컬렉션)은 emit_block_capture가 tmp
        // 채널로 처리한다. 꼬리 Expr이 없으면 암묵 0 반환(기존 동작).
        // 꼬리 match 문도 값을 생산한다 — 인터프리터 eval_block_inner가
        // Stmt::Match의 arm 결과를 블록 값으로 취급하는 것과 동일 의미론.
        let tail_expr = matches!(
            f.body.stmts.last(),
            Some(co_ast::Stmt::Expr(_)) | Some(co_ast::Stmt::Match(_))
        );
        let mut funcret_tmp = String::new();
        if tail_expr {
            self.counter += 1;
            let tmp = format!("_co_funcret_{}", self.counter);
            funcret_tmp = tmp.clone();
            let zero = if ret.starts_with("struct ") {
                format!("({ret}){{0}}")
            } else {
                Self::c_zero(ret).to_string()
            };
            out.push_str(&format!("    {ret} {tmp} = {zero};\n"));
            self.emit_block_capture(out, &f.body, Some(&tmp), "    ", 1, Some(ret))?;
            // 꼬리 표현식도 반환값 — fn_ret_seq에 기록한다.
            // match 꼬리는 arm 합의로, Expr 꼬리는 직접 평가.
            let r = match f.body.stmts.last() {
                Some(co_ast::Stmt::Expr(e)) => self.seq_kinds_full(e),
                Some(co_ast::Stmt::Match(m)) => self.match_seq_kinds(&m.arms, None),
                _ => None,
            };
            self.record_fn_ret_seq(r);
            // 반환 원소 종류도 동일 위치에서 기록 — fn 값 호출의
            // 결과 디코드(println/let)에 사용한다.
            let re = match f.body.stmts.last() {
                Some(co_ast::Stmt::Expr(e)) => {
                    if self.expr_refs_syms(e, &self.cur_fn_untyped_params.clone()) {
                        None
                    } else {
                        Some(self.tuple_elem_kind(e))
                    }
                }
                Some(co_ast::Stmt::Match(m)) => {
                    if m.arms
                        .iter()
                        .any(|a| self.expr_refs_syms(&a.body, &self.cur_fn_untyped_params.clone()))
                    {
                        None
                    } else {
                        self.match_elem_kind(&m.arms)
                    }
                }
                _ => None,
            };
            self.record_fn_ret_elem(re);
            let rm = match f.body.stmts.last() {
                Some(co_ast::Stmt::Expr(e)) => self.map_vals_of_expr(e),
                _ => None,
            };
            self.record_fn_ret_map(rm);
        } else {
            for stmt in &f.body.stmts {
                self.emit_stmt(out, stmt, 1)?;
            }
        }
        self.cur_fn = None;
        self.cur_fn_params.clear();
        self.cur_fn_untyped_params.clear();
        self.scope_pop();
        if tail_expr {
            // 꼬리 반환 sig — S::Return과 동일 규칙(Call/Await는 내부
            // 호출의 sig를 전파). match 꼬리는 arm 합의 kind로 직렬화.
            // dyn_sig_syms 복원 전에 계산해야 파라미터 psig 변수를 본다.
            match f.body.stmts.last() {
                Some(co_ast::Stmt::Expr(te)) => {
                    let mut re: &co_ast::Expr = te;
                    while let co_ast::Expr::Paren(inner) = re {
                        re = inner;
                    }
                    // sig를 스스로 남기는 호출은 내부 sig 전파,
                    // 그 외 호출(enum 생성자·빌트인)은 정적 sig 기록.
                    let inner_leaves = match re {
                        co_ast::Expr::Await { .. } => true,
                        co_ast::Expr::Call { .. } => {
                            self.expr_is_chan_recv(re) || self.expr_leaves_ret_sig(re)
                        }
                        co_ast::Expr::Index { object, .. } => self.index_leaves_ret_sig(object),
                        _ => false,
                    };
                    if !inner_leaves {
                        let rsig = self.expr_arg_sig(re);
                        out.push_str(&format!("    _co_last_sig = {rsig};\n"));
                    }
                }
                Some(co_ast::Stmt::Match(m)) => {
                    let k = self
                        .match_elem_kind(&m.arms)
                        .map(|k| self.elem_sig(&k))
                        .unwrap_or_else(|| "i".to_string());
                    out.push_str(&format!("    _co_last_sig = {};\n", Self::c_string(&k)));
                }
                _ => {}
            }
            out.push_str(&format!("    return {funcret_tmp};\n}}\n\n"));
        } else if ret.starts_with("struct ") {
            // struct 반환은 `return 0`이 무효 — 복합 리터럴 제로값 사용.
            out.push_str("    _co_last_sig = \"i\";\n");
            out.push_str(&format!("    return ({}){{{{0}}}};\n}}\n\n", ret));
        } else {
            out.push_str("    _co_last_sig = \"i\";\n");
            out.push_str("    return 0;\n}\n\n");
        }
        self.dyn_sig_syms = saved_dynsig;
        Ok(())
    }

    /// for-in 등 새 바인딩 진입 시 같은 SymbolId의 이전 바인딩이 남긴
    /// 정적 타입 정보를 전부 지운다. 루프 변수는 반복/경로마다 다른
    /// 종류의 값을 담으므로 잔존 엔트리가 새어나가면 안 된다.
    /// `var_types`는 호출부가 새 타입을 직접 등록하므로 여기서
    /// 건드리지 않는다. `remove`는 미존재 키에 no-op이라
    /// superset 제거가 안전하다 — 과거 복사본마다 빠진 테이블이
    /// 제각각이라 누락된 잔존이 새는 잠재 결함도 함께 해소된다.
    fn reset_loop_var_syms(&mut self, sym: co_symbol::SymbolId) {
        self.bool_syms.remove(&sym);
        self.enum_syms.remove(&sym);
        self.optres_syms.remove(&sym);
        self.optres_payloads.remove(&sym);
        self.optres_err_payloads.remove(&sym);
        self.coll_kinds.remove(&sym);
        self.list_elem_strs.remove(&sym);
        self.list_elem_f64s.remove(&sym);
        self.list_elem_enums.remove(&sym);
        self.list_elem_structs.remove(&sym);
        self.map_val_enums.remove(&sym);
        self.map_val_structs.remove(&sym);
        self.map_lit_vals.remove(&sym);
        self.map_uni_vals.remove(&sym);
        self.dyn_sig_syms.remove(&sym);
        self.tuple_tys.remove(&sym);
        self.char_syms.remove(&sym);
        self.int_syms.remove(&sym);
        self.chan_syms.remove(&sym);
    }

    /// `for x in <channel>`의 채널 수신 루프 본체 — 정적 판별
    /// (expr_is_channel)과 dyn 판별(co_is_channel 런타임 분기)이 공유.
    /// `bound_handle`이 Some이면 이미 평가된 i64 핸들 임시 변수명을
    /// 복사해 쓰고(이중 평가 방지), None이면 iterable을 여기서 평가.
    fn emit_for_channel_iter(
        &mut self,
        out: &mut String,
        pad: &str,
        indent: usize,
        f: &co_ast::ForStmt,
        bound_handle: Option<&str>,
    ) -> Result<(), String> {
        self.counter += 1;
        let chp = format!("_co_for_ch_{}", self.counter);
        self.counter += 1;
        let csig = format!("_co_for_csig_{}", self.counter);
        self.scope_push();
        let var = self.resolve_for(f.variable, NameKind::Local);
        self.var_types.insert(f.variable, "i64".to_string());
        // 이전 바인딩의 정적 종류 잔존 제거 — 수신 원소
        // 종류는 채널마다 다르므로 dyn sig만 단다.
        self.reset_loop_var_syms(f.variable);
        out.push_str(&format!("{}{{\n", pad));
        out.push_str(&format!("{}    i64 {} = ", pad, chp));
        match bound_handle {
            Some(name) => out.push_str(name),
            None => self.emit_expr(out, &f.iterable)?,
        }
        out.push_str(";\n");
        out.push_str(&format!("{}    for (;;) {{\n", pad));
        // 상태 out-param 방식 — 반환값 i64는 항상 실제 수신 값이라
        // send(ch, 임의 i64)가 종료 판정과 충돌하지 않는다.
        out.push_str(&format!(
            "{}        i64 {var} = 0;\n{}        if (!co_ch_iter_next({chp}, {}, &{var})) break;\n",
            pad,
            pad,
            Self::c_string("channel iteration expects a channel")
        ));
        // 수신 직후 _co_last_sig가 원소의 런타임 sig —
        // 반복 스코프에 캡처해 본문의 dyn 디코드가
        // 사용한다(중첩 recv가 _co_last_sig를 덮어써도
        // 이 반복의 sig는 유지된다).
        out.push_str(&format!(
            "{}        const char *{csig} = _co_last_sig;\n",
            pad
        ));
        self.dyn_sig_syms.insert(f.variable, csig);
        self.loop_val_stack.push(None);
        self.flow_kinds.push(FlowKind::Plain);
        for stmt in &f.body.stmts {
            self.emit_stmt(out, stmt, indent + 2)?;
        }
        self.loop_val_stack.pop();
        self.flow_kinds.pop();
        self.scope_pop();
        out.push_str(&format!("{pad}    }}\n{pad}}}\n"));
        Ok(())
    }

    fn emit_stmt(
        &mut self,
        out: &mut String,
        stmt: &co_ast::Stmt,
        indent: usize,
    ) -> Result<(), String> {
        use co_ast::Expr as E;
        use co_ast::Stmt as S;
        let pad = "    ".repeat(indent);
        match stmt {
            S::Let(s) => {
                // 값이 try 식이면 결과 타입을 try 블록에서 가져온다 —
                // c_let_type은 Try를 i64로만 추정해 float try가 잘렸다.
                if let E::Try { .. } = &*s.value {
                    let (tmp, tty) = self.emit_try(out, &pad, indent, &s.value)?;
                    let cty = if s.ty.is_some() {
                        self.c_let_type(s)
                    } else {
                        tty
                    };
                    self.var_types.insert(s.name, cty.clone());
                    out.push_str(&format!(
                        "{}{} {} = {};\n",
                        pad,
                        cty,
                        self.local_decl_name(s.name),
                        tmp
                    ));
                    return Ok(());
                }
                // if/match 표현식 — 임시 변수에 결과를 모은 뒤 let에 대입.
                if let E::If(ie) = &*s.value {
                    self.counter += 1;
                    let tmp = format!("_co_ifval_{}", self.counter);
                    let tty = self.block_result_ty(&ie.then_branch);
                    out.push_str(&format!("{pad}{tty} {tmp} = {};\n", Self::c_zero(&tty)));
                    self.emit_if_value(out, &pad, indent, ie, &tmp)?;
                    let cty = if s.ty.is_some() {
                        self.c_let_type(s)
                    } else {
                        tty
                    };
                    self.var_types.insert(s.name, cty.clone());
                    out.push_str(&format!(
                        "{pad}{cty} {} = {tmp};\n",
                        self.local_decl_name(s.name)
                    ));
                    return Ok(());
                }
                if let E::Match(me) = &*s.value {
                    self.counter += 1;
                    let tmp = format!("_co_matchval_{}", self.counter);
                    let tty = me
                        .arms
                        .first()
                        .and_then(|a| self.expr_c_type(&a.body))
                        .unwrap_or_else(|| "i64".to_string());
                    out.push_str(&format!("{pad}{tty} {tmp} = {};\n", Self::c_zero(&tty)));
                    self.emit_match(out, &pad, &me.expr, &me.arms, Some(&tmp))?;
                    let cty = if s.ty.is_some() {
                        self.c_let_type(s)
                    } else {
                        tty
                    };
                    self.var_types.insert(s.name, cty.clone());
                    out.push_str(&format!(
                        "{pad}{cty} {} = {tmp};\n",
                        self.local_decl_name(s.name)
                    ));
                    return Ok(());
                }
                // 블록 표현식 — `let y = { stmts; tail }`. emit_block_capture의
                // tmp 채널로 꼬리 값을 모은다(if/match와 동일 패턴).
                if let E::Block(b) = &*s.value {
                    self.counter += 1;
                    let tmp = format!("_co_blkval_{}", self.counter);
                    let tty = self.block_result_ty(b);
                    out.push_str(&format!("{pad}{tty} {tmp} = {};\n", Self::c_zero(&tty)));
                    self.emit_block_capture(out, b, Some(&tmp), &pad, indent, Some(tty.as_str()))?;
                    let cty = if s.ty.is_some() {
                        self.c_let_type(s)
                    } else {
                        tty
                    };
                    self.var_types.insert(s.name, cty.clone());
                    out.push_str(&format!(
                        "{pad}{cty} {} = {tmp};\n",
                        self.local_decl_name(s.name)
                    ));
                    return Ok(());
                }
                // 빈 튜플 `()` — unit 값 바인딩(i64 슬롯에 센티널).
                if matches!(&*s.value, E::Tuple(items) if items.is_empty()) {
                    let cty = if s.ty.is_some() {
                        self.c_let_type(s)
                    } else {
                        "i64".to_string()
                    };
                    self.var_types.insert(s.name, cty.clone());
                    out.push_str(&format!(
                        "{pad}{cty} {} = CO_UNIT;\n",
                        self.local_decl_name(s.name)
                    ));
                    return Ok(());
                }
                // 배열 리터럴 — i64 슬롯에 리스트 포인터를 담는다.
                if let E::Array(items) | E::Tuple(items) = &*s.value {
                    self.counter += 1;
                    let tmp = format!("_co_listval_{}", self.counter);
                    out.push_str(&format!("{pad}i64 {tmp} = 0;\n"));
                    self.emit_list_value(out, &pad, items, &tmp)?;
                    let cty = if s.ty.is_some() {
                        self.c_let_type(s)
                    } else {
                        "i64".to_string()
                    };
                    self.var_types.insert(s.name, cty.clone());
                    self.coll_kinds.insert(s.name, 1);
                    // 원소 타입 추적 — enum 원소는 match/println 판별,
                    // struct 원소는 l[i].x 언박스에 사용(동종 가정).
                    self.track_list_elem(s.name, items);
                    self.seq_dyn_show.remove(&s.name);
                    // 비동종 시퀀스(튜플/배열) — 원소별 정적 타입을 기록해
                    // `t[i]`의 타입 역조회와 `(e0, ...)`/`[e0, ...]` 표시,
                    // for-in 언롤을 지원한다.
                    if let E::Tuple(items) | E::Array(items) = &*s.value {
                        if !items.is_empty() {
                            let kinds: Vec<TupleElem> =
                                items.iter().map(|e| self.tuple_elem_kind(e)).collect();
                            let is_tuple = matches!(&*s.value, E::Tuple(_));
                            self.tuple_tys.insert(s.name, (kinds, is_tuple));
                        }
                    }
                    out.push_str(&format!(
                        "{pad}{cty} {} = {tmp};\n",
                        self.local_decl_name(s.name)
                    ));
                    return Ok(());
                }
                // 맵 리터럴 — i64 슬롯에 맵 포인터를 담는다.
                if let E::Map(entries) = &*s.value {
                    self.counter += 1;
                    let tmp = format!("_co_mapval_{}", self.counter);
                    out.push_str(&format!("{pad}i64 {tmp} = 0;\n"));
                    self.emit_map_value(out, &pad, entries, &tmp)?;
                    let cty = if s.ty.is_some() {
                        self.c_let_type(s)
                    } else {
                        "i64".to_string()
                    };
                    self.var_types.insert(s.name, cty.clone());
                    self.coll_kinds.insert(s.name, 2);
                    self.track_map_vals(s.name, entries);
                    // 비동종 맵 값 — 키가 전부 리터럴이면 키별 원소 타입
                    // 기록(비리터럴 키가 하나라도 있으면 생략).
                    let lit_vals: Option<Vec<(co_ast::LitKind, TupleElem)>> = entries
                        .iter()
                        .map(|(k, v)| match &**k {
                            E::Literal(l) => Some((l.value.clone(), self.tuple_elem_kind(v))),
                            _ => None,
                        })
                        .collect();
                    if let Some(v) = lit_vals {
                        self.note_map_uni(s.name, &v);
                        self.map_lit_vals.insert(s.name, v);
                    } else {
                        self.map_uni_vals.remove(&s.name);
                    }
                    out.push_str(&format!(
                        "{pad}{cty} {} = {tmp};\n",
                        self.local_decl_name(s.name)
                    ));
                    return Ok(());
                }
                // 람다 — let 위치만 지원. 생성 시점의 스코프 전체를
                // co_env 슬롯에 캡처하고 fn 정의는 파일 끝에서 방출한다.
                if let E::Lambda(lam) = &*s.value {
                    self.counter += 1;
                    let tmp = format!("_co_lamval_{}", self.counter);
                    out.push_str(&format!("{pad}i64 {tmp} = 0;\n"));
                    self.emit_lambda_capture(out, &pad, lam, &tmp, None)?;
                    self.var_types.insert(s.name, "i64".to_string());
                    let lname = self.local_decl_name(s.name);
                    out.push_str(&format!("{pad}i64 {lname} = {tmp};\n"));
                    self.closure_syms.insert(s.name);
                    // 람다 본문 AST 보관 — `f(t)` 호출의 반환 시퀀스
                    // 종류를 인자 종류 치환으로 추론하기 위해서다.
                    self.lambda_bodies.insert(
                        s.name,
                        (
                            lam.params.iter().map(|(n, _)| *n).collect(),
                            lam.body.clone(),
                        ),
                    );
                    // 파라미터 원소 종류(어노테이션 해석)와 반환 종류
                    // 기록 — `f(1.5)` 호출의 sig/표시 디코드용.
                    let pkinds: Vec<Option<TupleElem>> = lam
                        .params
                        .iter()
                        .map(|(_, pty)| pty.as_ref().map(|t| self.param_ty_elem(t)))
                        .collect();
                    self.lambda_param_kinds.insert(s.name, pkinds);
                    // 인터프리터 표시 — 람다는 `closure`.
                    self.fn_val_disp.insert(s.name, "closure".to_string());
                    match self.hof_lambda_ret_kind(lam, &[]) {
                        Some(k) => {
                            self.fn_val_kinds.insert(s.name, k);
                        }
                        None => {
                            self.fn_val_kinds.remove(&s.name);
                        }
                    }
                    return Ok(());
                }
                let cty = if s.ty.is_some() {
                    self.c_let_type(s)
                } else {
                    // 리터럴 외 표현식(문자열 연결·float 산술·함수 호출)도
                    // 얕은 타입 추적으로 선언 타입을 맞춘다 — 이전엔
                    // Binary가 전부 i64로 선언돼 char*/f64 값이 잘렸다.
                    self.expr_c_type(&s.value)
                        .unwrap_or_else(|| self.c_let_type(s))
                };
                // async fn 호출 값은 co_task 포인터 — fn_rets의 "결과"
                // 타입(char*/f64)이 아니라 i64 슬롯으로 선언해야
                // 태스크 포인터 비트가 보존된다.
                let cty = if matches!(
                    &*s.value,
                    E::Call { func, .. }
                        if matches!(&**func, E::Path(p)
                            if p.segments.first().is_some_and(|sg| self.async_fns.contains(&sg.name)))
                ) {
                    "i64".to_string()
                } else {
                    cty
                };
                // 재선언 시 RHS는 이전 바인딩을 봐야 하므로 값을 먼저
                // 임시 변수에 방출한 뒤 선언한다 — 이름 등록/타입 기록이
                // RHS의 Path 해석에 새 바인딩을 노출하면 안 된다.
                // 비추적 컬렉션 접근(`l[i]`/`l.get(i)`/`m["k"]`)은 런타임
                // sig 변수를 먼저 선언해 dyn_sig_syms에 등록한다.
                let access_sig = self.emit_access_sig_decl(out, &pad, &s.value)?;
                // 페이로드 미추적 unwrap — co_enum 페이로드 sig로
                // `let x = s.w.unwrap()`의 표시를 디코드한다.
                let unwrap_sig = self.emit_unwrap_sig_decl(out, &pad, &s.value)?;
                // 채널 recv — `_co_last_sig`가 방금 수신 원소의 런타임
                // sig. dyn_sig_syms에 등록해 println/원소 접근이
                // co_show_node_sig로 디코드한다(try_recv는 Option
                // 내부 sig라 이 경로 불필요). 아래 dyn_sig 체인에서
                // access/unwrap과 합류해 등록한다.
                let mut chan_sig: Option<String> = None;
                self.counter += 1;
                let tmp = format!("_co_letval_{}", self.counter);
                out.push_str(&format!("{pad}{cty} {tmp} = "));
                // fn 값 호출 결과 — i64 슬롯(문자열/f64 비트·struct
                // 박스 포인터)을 선언 타입으로 디코드/캐스트한다.
                let fvc = self.fn_val_call_kind(&s.value);
                // struct 원소 리스트의 `l[i]`는 박스 포인터(i64) —
                // struct 선언에는 역참조 복사가 필요하다.
                if cty.starts_with("struct ")
                    && (self.is_seq_elem_access(&s.value)
                        || matches!(fvc, Some(TupleElem::Struct(_))))
                {
                    out.push_str(&format!("(*({cty} *)(uintptr_t)("));
                    self.emit_arg_expr(out, &s.value)?;
                    out.push_str("))");
                } else if cty == "char*"
                    && (self.is_seq_elem_access(&s.value) || matches!(fvc, Some(TupleElem::Str)))
                {
                    // 맵/리스트 인덱스의 문자열 값은 i64 슬롯 —
                    // char* 선언에 uintptr_t 경유 캐스트가 필요하다.
                    out.push_str("(char *)(uintptr_t)(");
                    self.emit_arg_expr(out, &s.value)?;
                    out.push(')');
                } else if cty == "f64"
                    && (self.is_seq_elem_access(&s.value) || matches!(fvc, Some(TupleElem::F64)))
                {
                    // f64 원소 인덱스는 i64 비트 패턴 — 디코드 필요.
                    out.push_str("co_bits_f64(");
                    self.emit_arg_expr(out, &s.value)?;
                    out.push(')');
                } else {
                    // Impure unwrap sig — 수신자 단일 평가 stmt-expr로
                    // sig를 대입하며 값을 산출한다.
                    let mut done = false;
                    if let Some(UnwrapSigDecl::Impure { .. }) = &unwrap_sig {
                        if let Some((obj, _)) = self.as_method_call(&s.value) {
                            if let Some(u) = &unwrap_sig {
                                self.emit_unwrap_stmt_expr(out, obj, u)?;
                                done = true;
                            }
                        }
                    }
                    if !done {
                        // emit_arg_expr — Paren/블록으로 감싼 컬렉션·람다·
                        // if/match도 문장식 호이스트로 값 산출이 가능하다.
                        self.emit_arg_expr(out, &s.value)?;
                    }
                }
                out.push_str(";\n");
                if self.expr_is_chan_recv(&s.value) {
                    self.counter += 1;
                    let sigv = format!("_co_chansig_{}", self.counter);
                    out.push_str(&format!("{pad}const char *{sigv} = _co_last_sig;\n"));
                    chan_sig = Some(sigv);
                }
                self.var_types.insert(s.name, cty.clone());
                // 범위 리터럴 바인딩 — for-in/인덱스/println 디스패치용.
                if matches!(&*s.value, E::Range { .. }) {
                    self.range_syms.insert(s.name);
                }
                // char 추적 — 문자 리터럴/Char 어노테이션이면 println이
                // 코드포인트 대신 문자를 출력하도록 기록한다.
                if matches!(s.ty.as_deref(), Some(co_ast::Type::Char))
                    || matches!(&*s.value, E::Literal(l) if matches!(l.value, co_ast::LitKind::Char(_)))
                    || self.call_is_builtin_char(&s.value)
                    || self.index_str_char(&s.value)
                    || self.index_tuple_char(&s.value)
                {
                    self.char_syms.insert(s.name);
                }
                // 컬렉션 종류 기록 — 어노테이션 우선, 없으면 값이
                // 컬렉션 변수의 Path면 종류를 상속한다(`let m2 = m`).
                // 배열/맵 리터럴은 위 분기에서 이미 기록했다.
                if let Some(k) = s.ty.as_deref().and_then(|t| self.coll_kind_of_ty_sym(t)) {
                    self.coll_kinds.insert(s.name, k);
                } else {
                    // 값 표현식에서 종류 상속 — Path 복사·컬렉션 반환
                    // 함수 호출·keys()/values() 결과까지 커버한다.
                    if let Some(k) = self.coll_kind_of_expr(&s.value) {
                        self.coll_kinds.insert(s.name, k);
                    }
                }
                // enum 값 추적 — 어노테이션 Named-enum 또는 값이 enum
                // 생성자/enum 반환 호출/enum 변수 복사일 때 기록한다.
                let is_enum_let = match s.ty.as_deref() {
                    Some(co_ast::Type::Named(id)) => self.enum_types.contains(id),
                    _ => self.enum_kind_of_expr(&s.value),
                };
                if is_enum_let {
                    self.enum_syms.insert(s.name);
                }
                // 내장 Option/Result 추적 — `let o = Some(1)`·
                // `let r = o.map(f)` 등이 unwrap/is_some 등 프리앰블
                // 메서드 디스패치에 필요하다.
                match self.optres_kind_of_expr(&s.value) {
                    Some(k) => {
                        self.optres_syms.insert(s.name, k);
                    }
                    None => {
                        self.optres_syms.remove(&s.name);
                    }
                }
                match self.optres_payload_kind_of_expr(&s.value) {
                    Some(k) => {
                        self.optres_payloads.insert(s.name, k);
                    }
                    None => {
                        self.optres_payloads.remove(&s.name);
                    }
                }
                match self.optres_err_payload_kind_of_expr(&s.value) {
                    Some(k) => {
                        self.optres_err_payloads.insert(s.name, k);
                    }
                    None => {
                        self.optres_err_payloads.remove(&s.name);
                    }
                }
                // unwrap 계열 — `let x = o.unwrap()`의 페이로드 종류를
                // bool/char/enum/컬렉션 표시·접근 추적에 반영한다.
                if let Some(k) = self.optres_unwrap_kind(&s.value) {
                    let is_coll = matches!(k, TupleElem::Seq(..) | TupleElem::MapV(_));
                    match k {
                        TupleElem::Bool => {
                            self.bool_syms.insert(s.name);
                        }
                        TupleElem::Char => {
                            self.char_syms.insert(s.name);
                        }
                        TupleElem::Enum | TupleElem::OptRes(..) => {
                            self.enum_syms.insert(s.name);
                        }
                        TupleElem::Seq(kinds, is_t) => {
                            self.coll_kinds.insert(s.name, 1);
                            if !kinds.is_empty() {
                                self.tuple_tys.insert(s.name, (kinds, is_t));
                            }
                        }
                        TupleElem::MapV(vals) => {
                            self.coll_kinds.insert(s.name, 2);
                            self.note_map_uni(s.name, &vals);
                            self.map_lit_vals.insert(s.name, vals);
                        }
                        _ => {}
                    }
                    if !is_coll {
                        self.coll_kinds.remove(&s.name);
                        self.tuple_tys.remove(&s.name);
                        self.map_lit_vals.remove(&s.name);
                        self.map_uni_vals.remove(&s.name);
                    }
                }
                // bool 값 추적 — 비교 연산·contains/has·Bool 리터럴
                // 바인딩은 println이 true/false로 표시한다.
                if self.expr_is_bool(&s.value)
                    || matches!(s.ty.as_deref(), Some(co_ast::Type::Bool))
                {
                    self.bool_syms.insert(s.name);
                }
                // split/keys 결과 — char* 원소 리스트로 추적한다.
                if let Some((_, m)) = self.as_method_call(&s.value) {
                    if matches!(m.as_str(), "split" | "keys") {
                        self.list_elem_strs.insert(s.name);
                    }
                }
                // 리스트 원소 타입 전파 — `let l2 = l` Path 복사.
                if let E::Path(vp) = &*s.value {
                    if let Some(vseg) = vp.segments.first() {
                        let v = vseg.name;
                        if self.list_elem_enums.contains(&v) {
                            self.list_elem_enums.insert(s.name);
                        }
                        if let Some(sn) = self.list_elem_structs.get(&v).cloned() {
                            self.list_elem_structs.insert(s.name, sn);
                        }
                        if self.map_val_enums.contains(&v) {
                            self.map_val_enums.insert(s.name);
                        }
                        if let Some(sn) = self.map_val_structs.get(&v).cloned() {
                            self.map_val_structs.insert(s.name, sn);
                        }
                        if let Some(vals) = self.map_lit_vals.get(&v).cloned() {
                            self.map_lit_vals.insert(s.name, vals);
                        } else {
                            self.map_lit_vals.remove(&s.name);
                        }
                        if let Some(uk) = self.map_uni_vals.get(&v).cloned() {
                            self.map_uni_vals.insert(s.name, uk);
                        } else {
                            self.map_uni_vals.remove(&s.name);
                        }
                        if self.list_elem_strs.contains(&v) {
                            self.list_elem_strs.insert(s.name);
                        }
                        if self.list_elem_f64s.contains(&v) {
                            self.list_elem_f64s.insert(s.name);
                        }
                        if self.bool_syms.contains(&v) {
                            self.bool_syms.insert(s.name);
                        }
                        if self.chan_syms.contains(&v) {
                            self.chan_syms.insert(s.name);
                        } else {
                            self.chan_syms.remove(&s.name);
                        }
                        if let Some(k) = self.tuple_tys.get(&v).cloned() {
                            self.tuple_tys.insert(s.name, k);
                        }
                    }
                }
                // fn/람다 반환·비Path 표현식의 시퀀스 종류 전파 —
                // `let l = mk()`, `let t = id(x)`, Paren 래핑 리터럴.
                // Param 의존·비시퀀스는 이전 바인딩의 잔여 타입을 지운다.
                match self.seq_kinds_of_expr(&s.value) {
                    Some(k) => {
                        self.tuple_tys.insert(s.name, k);
                    }
                    None => {
                        self.tuple_tys.remove(&s.name);
                    }
                }
                // fn 반환 맵·비Path 맵 표현식의 키별 값 종류 전파 —
                // `let m = mkmap()`이 map_lit_vals를 물려받는다.
                // Path 값은 위 Path 복사 블록이 map_lit_vals/uni를
                // 함께 전파하므로 여기선 비Path만 처리한다 — 변이된
                // 맵(uni만 있고 lit_vals 없음)의 합의를 지우면 안 된다.
                if !matches!(&*s.value, E::Path(_)) {
                    match self.map_vals_of_expr(&s.value) {
                        Some(v) => {
                            self.note_map_uni(s.name, &v);
                            self.map_lit_vals.insert(s.name, v);
                        }
                        None => {
                            self.map_lit_vals.remove(&s.name);
                            self.map_uni_vals.remove(&s.name);
                        }
                    }
                }
                // Dyn sig 전파 — `let x = kv[1]`(런타임 sig 원소)와
                // `let y = x`(Dyn 변수 복사)는 sig C 변수를 물려받아
                // println이 co_show_node_sig로 디코드한다.
                let dyn_sig = match &*s.value {
                    E::Index { object, index } => match self.index_elem_kind(object, index) {
                        Some(TupleElem::Dyn(sg)) => Some(sg),
                        _ => None,
                    },
                    E::Path(vp) => vp
                        .segments
                        .first()
                        .and_then(|sg| self.dyn_sig_syms.get(&sg.name).cloned()),
                    _ => self.elem_access_parts(&s.value).and_then(|(o, ei)| {
                        match self.access_elem_kind(o, ei) {
                            Some(TupleElem::Dyn(sg)) => Some(sg),
                            _ => None,
                        }
                    }),
                };
                // 사용자 fn/클로저 호출 반환 sig — callee가 _co_last_sig에
                // 남긴 값을 캡처 변수로 등록한다. 정적 반환 kind가 있는
                // fn·빌트인 호출은 기존 경로가 처리하므로 제외.
                let call_sig = self.let_call_ret_sig(out, &pad, &s.value);
                // 비추적 접근·미추적 unwrap의 런타임 sig — 방출된
                // sig 변수를 등록.
                let dyn_sig = dyn_sig
                    .or(access_sig)
                    .or_else(|| unwrap_sig.map(|u| u.sign().to_string()))
                    .or(chan_sig)
                    .or(call_sig);
                match dyn_sig {
                    Some(sg) => {
                        self.dyn_sig_syms.insert(s.name, sg);
                    }
                    None => {
                        self.dyn_sig_syms.remove(&s.name);
                    }
                }
                // 채널 값 재바인딩 정리 — Path/Call 암이 이미 정확히
                // 전파했으므로 여기선 비채널 값의 잔여 기록만 지운다.
                if !self.expr_is_channel(&s.value) {
                    self.chan_syms.remove(&s.name);
                }
                // 클로저 전파 — `let g = f`(Path 복사)와
                // `let f = adder(10)`(클로저 반환 함수 호출) 모두
                // 호출 디스패치가 올바르게 동작하도록 기록한다.
                match &*s.value {
                    E::Path(p) => {
                        // enum 생성자 클로저 — `let f = Shape::Circle`.
                        // 필드 있는 변형의 베어 경로는 co_closure 값.
                        if p.segments.len() == 2 && self.enum_types.contains(&p.segments[0].name) {
                            let key = (
                                self.symbols.resolve(p.segments[0].name).to_string(),
                                self.symbols.resolve(p.segments[1].name).to_string(),
                            );
                            if self
                                .enum_variants
                                .get(&key)
                                .is_some_and(|(_, f)| !f.is_empty())
                            {
                                self.closure_syms.insert(s.name);
                                self.enum_ctor_closures.insert(s.name);
                            }
                        }
                        if let Some(seg) = p.segments.first() {
                            // 내장 생성자 바인딩 — `let f = Some`는
                            // enum_ctor_closures에 등록해 `f(x)` 호출이
                            // enum 값임을 알린다.
                            if p.segments.len() == 1 && !self.var_types.contains_key(&seg.name) {
                                let vn = self.symbols.resolve(seg.name).to_string();
                                if vn != "None" && self.builtin_variant_tags.contains_key(&vn) {
                                    self.closure_syms.insert(s.name);
                                    self.enum_ctor_closures.insert(s.name);
                                }
                            }
                            if self.closure_syms.contains(&seg.name) {
                                self.closure_syms.insert(s.name);
                            }
                            if self.enum_ctor_closures.contains(&seg.name) {
                                self.enum_ctor_closures.insert(s.name);
                            }
                            if let Some((params, body)) = self.lambda_bodies.get(&seg.name).cloned()
                            {
                                self.lambda_bodies.insert(s.name, (params, body));
                                if let Some(kinds) = self.lambda_param_kinds.get(&seg.name).cloned()
                                {
                                    self.lambda_param_kinds.insert(s.name, kinds);
                                }
                                // 람다 변수 복사 — 반환 원소 종류도 전파.
                                if let Some(k) = self.fn_val_kinds.get(&seg.name).cloned() {
                                    self.fn_val_kinds.insert(s.name, k);
                                }
                            }
                            // fn 값 바인딩 — `let f = greet`는 greet의
                            // 반환 원소 종류를, `let g = f`는 f의 것을
                            // 물려받는다.
                            if self.fn_defs.contains(&seg.name) {
                                let cn = self.resolve_for(seg.name, NameKind::Func);
                                // 표시 — `let f = fib`는 `fn(fib)`.
                                self.fn_val_disp.insert(
                                    s.name,
                                    format!("fn({})", self.symbols.resolve(seg.name)),
                                );
                                self.fn_val_srcs.insert(s.name, seg.name);
                                match self.fn_ret_elem(&cn) {
                                    Some(k) => {
                                        self.fn_val_kinds.insert(s.name, k);
                                    }
                                    None => {
                                        self.fn_val_kinds.remove(&s.name);
                                    }
                                }
                                match self.fn_ret_seq_kind(&cn) {
                                    Some(k) => {
                                        self.fn_val_seqs.insert(s.name, k);
                                    }
                                    None => {
                                        self.fn_val_seqs.remove(&s.name);
                                    }
                                }
                            } else {
                                // fn 값 별칭 전파 — `let g = f`는 f의
                                // 원본 fn 추적을 물려받는다.
                                match self.fn_val_srcs.get(&seg.name).copied() {
                                    Some(src) => {
                                        self.fn_val_srcs.insert(s.name, src);
                                    }
                                    None => {
                                        self.fn_val_srcs.remove(&s.name);
                                    }
                                }
                                match self.fn_val_kinds.get(&seg.name).cloned() {
                                    Some(k) => {
                                        self.fn_val_kinds.insert(s.name, k);
                                    }
                                    None => {
                                        self.fn_val_kinds.remove(&s.name);
                                    }
                                }
                                match self.fn_val_seqs.get(&seg.name).cloned() {
                                    Some(k) => {
                                        self.fn_val_seqs.insert(s.name, k);
                                    }
                                    None => {
                                        self.fn_val_seqs.remove(&s.name);
                                    }
                                }
                                match self.fn_val_disp.get(&seg.name).cloned() {
                                    Some(d) => {
                                        self.fn_val_disp.insert(s.name, d);
                                    }
                                    None => {
                                        self.fn_val_disp.remove(&s.name);
                                        self.fn_val_srcs.remove(&s.name);
                                    }
                                }
                            }
                            if self.task_syms.contains(&seg.name) {
                                self.task_syms.insert(s.name);
                                if let Some(rt) = self.task_ret_tys.get(&seg.name).cloned() {
                                    self.task_ret_tys.insert(s.name, rt);
                                }
                            }
                            if self.range_syms.contains(&seg.name) {
                                self.range_syms.insert(s.name);
                            }
                        }
                    }
                    E::Call { func, args } => {
                        if let E::Path(p) = &**func {
                            if let Some(seg) = p.segments.first() {
                                // async fn 호출 결과는 co_task — println이
                                // "task"를 출력하고 await 결과 타입을
                                // fn_rets에서 기록한다.
                                if self.async_fns.contains(&seg.name) {
                                    self.task_syms.insert(s.name);
                                    let cn = self.resolve_for(seg.name, NameKind::Func);
                                    if let Some(rt) = self.fn_rets.get(&cn).cloned() {
                                        self.task_ret_tys.insert(s.name, rt);
                                    }
                                }
                                // spawn(async_fn, ...)·spawn(task)·
                                // cancel(task) — 태스크 값 전파.
                                if !self.var_types.contains_key(&seg.name)
                                    && !self.closure_syms.contains(&seg.name)
                                    && !self.fn_val_kinds.contains_key(&seg.name)
                                    && !self.task_syms.contains(&seg.name)
                                {
                                    match self.symbols.resolve(seg.name) {
                                        "spawn" => {
                                            if let Some(a0) = args.first() {
                                                if let E::Path(ap) = &**a0 {
                                                    if let Some(asg) = ap.segments.first() {
                                                        if self.async_fns.contains(&asg.name) {
                                                            self.task_syms.insert(s.name);
                                                            let cn = self.resolve_for(
                                                                asg.name,
                                                                NameKind::Func,
                                                            );
                                                            if let Some(rt) =
                                                                self.fn_rets.get(&cn).cloned()
                                                            {
                                                                self.task_ret_tys
                                                                    .insert(s.name, rt);
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        "cancel"
                                            if args
                                                .first()
                                                .is_some_and(|a0| self.expr_is_task(a0)) =>
                                        {
                                            self.task_syms.insert(s.name);
                                        }
                                        _ => {}
                                    }
                                }
                                // channel()/stream() 호출 결과는
                                // co_chan_t — println "channel#N"·
                                // send/recv 인자 판별용으로 기록.
                                if self.expr_is_channel(&s.value) {
                                    self.chan_syms.insert(s.name);
                                } else {
                                    self.chan_syms.remove(&s.name);
                                }
                                let cn = self.resolve_for(seg.name, NameKind::Func);
                                if self.fn_ret_closures.contains(&cn) {
                                    self.closure_syms.insert(s.name);
                                    // 클로저 반환 fn — `let f = adder(1)`
                                    // 도 인터프리터는 `closure`로 표시.
                                    self.fn_val_disp.insert(s.name, "closure".to_string());
                                } else {
                                    self.fn_val_disp.remove(&s.name);
                                    self.fn_val_srcs.remove(&s.name);
                                }
                            }
                        }
                    }
                    // `let f = Shape::Circle`의 E::Field 파싱 형태 —
                    // 수신자가 enum 타입명이고 필드가 필드 있는 변형.
                    E::Field { object, field } => {
                        if let E::Path(p) = &**object {
                            if let Some(tseg) = p.segments.first() {
                                if self.enum_types.contains(&tseg.name) {
                                    let key = (
                                        self.symbols.resolve(tseg.name).to_string(),
                                        self.symbols.resolve(*field).to_string(),
                                    );
                                    if self
                                        .enum_variants
                                        .get(&key)
                                        .is_some_and(|(_, f)| !f.is_empty())
                                    {
                                        self.closure_syms.insert(s.name);
                                        self.enum_ctor_closures.insert(s.name);
                                    }
                                }
                            }
                        }
                    }
                    // 비Path/비Call 값 — fn 값 표시 정보는 무효.
                    _ => {
                        self.fn_val_disp.remove(&s.name);
                        self.fn_val_srcs.remove(&s.name);
                    }
                }
                // 확정 int 추적 — len()/메서드 호출의 "got int" 오류
                // 판별용. int 어노테이션 또는 definite_scalar_type이
                // int를 확정할 때만 등록 — 미등록은 "알 수 없음"이라
                // 런타임 컬렉션 가능성으로 통과시킨다(오탐 없음).
                let int_typed = matches!(
                    s.ty.as_deref(),
                    Some(
                        co_ast::Type::Int8
                            | co_ast::Type::Int16
                            | co_ast::Type::Int32
                            | co_ast::Type::Int64
                            | co_ast::Type::Int128
                            | co_ast::Type::UInt8
                            | co_ast::Type::UInt16
                            | co_ast::Type::UInt32
                            | co_ast::Type::UInt64
                            | co_ast::Type::UInt128
                    )
                ) || matches!(s.ty.as_deref(), Some(co_ast::Type::Named(id))
                    if *id != co_symbol::SymbolId::INVALID
                        && matches!(self.symbols.resolve(*id), "int" | "i64" | "i32" | "i16" | "i8" | "u64" | "u32" | "u16" | "u8"));
                if int_typed || self.definite_scalar_type(&s.value) == Some("int") {
                    self.int_syms.insert(s.name);
                } else {
                    self.int_syms.remove(&s.name);
                }
                out.push_str(&format!(
                    "{}{} {} = {tmp};\n",
                    pad,
                    cty,
                    self.local_decl_name(s.name)
                ));
            }
            S::Expr(e) => match &**e {
                E::Assign { target, value } => {
                    if let E::Path(p) = &**target {
                        if let Some(seg) = p.segments.first() {
                            // 비추적 컬렉션 접근의 런타임 sig 선언 —
                            // `x = l.get(i)` 후 println(x) 디코드용.
                            let access_sig =
                                self.emit_access_sig_decl(out, &pad, value.as_ref())?;
                            let unwrap_sig =
                                self.emit_unwrap_sig_decl(out, &pad, value.as_ref())?;
                            // unwrap 계열의 정적 페이로드 종류 — i64
                            // 슬롯 변수에 f64/char* 결과를 인코딩할 때
                            // 대입 방출부와 dyn sig 등록이 공유한다.
                            let unwrap_elem = self.optres_unwrap_kind(value);
                            // i64 슬롯 대입 시 unwrap 페이로드 재인코딩
                            // 표시 — f64 비트/'s' 문자열 sig.
                            let mut dyn_override: Option<String> = None;
                            out.push_str(&format!("{}{} = ", pad, self.resolve_any(seg.name)));
                            // char*/f64 변수에 인덱스·fn 값 호출
                            // 결과를 대입 — i64 슬롯을 선언 타입으로
                            // 디코드/캐스트한다.
                            let avc = self.fn_val_call_kind(value.as_ref());
                            match (self.var_types.get(&seg.name).map(String::as_str), &**value) {
                                (Some("char*"), v)
                                    if self.is_seq_elem_access(v)
                                        || matches!(avc, Some(TupleElem::Str)) =>
                                {
                                    out.push_str("(char *)(uintptr_t)(");
                                    self.emit_arg_expr(out, value)?;
                                    out.push(')');
                                }
                                (Some("f64"), v)
                                    if self.is_seq_elem_access(v)
                                        || matches!(avc, Some(TupleElem::F64)) =>
                                {
                                    out.push_str("co_bits_f64(");
                                    self.emit_arg_expr(out, value)?;
                                    out.push(')');
                                }
                                _ => {
                                    // Impure unwrap sig — 수신자 단일
                                    // 평가 stmt-expr로 sig 대입.
                                    let mut done = false;
                                    if let Some(UnwrapSigDecl::Impure { .. }) = &unwrap_sig {
                                        if let Some((obj, _)) = self.as_method_call(value.as_ref())
                                        {
                                            if let Some(u) = &unwrap_sig {
                                                self.emit_unwrap_stmt_expr(out, obj, u)?;
                                                done = true;
                                            }
                                        }
                                    }
                                    if !done {
                                        // i64 슬롯 변수에 unwrap의 f64/
                                        // char* 페이로드 — emit_typed_
                                        // unwrap은 선언 타입(f64,
                                        // char*)을 내므로 비트/포인터
                                        // 패턴으로 재인코딩하고 dyn
                                        // sig로 표시를 복원한다.
                                        match (
                                            &unwrap_elem,
                                            self.var_types.get(&seg.name).map(String::as_str),
                                        ) {
                                            (Some(TupleElem::F64), Some("i64")) => {
                                                out.push_str("co_f64_bits(");
                                                self.emit_arg_expr(out, value)?;
                                                out.push(')');
                                                dyn_override = Some("\"f\"".to_string());
                                            }
                                            (Some(TupleElem::Str), Some("i64")) => {
                                                out.push_str("(i64)(uintptr_t)(");
                                                self.emit_arg_expr(out, value)?;
                                                out.push(')');
                                                dyn_override = Some("\"s\"".to_string());
                                            }
                                            _ => self.emit_arg_expr(out, value)?,
                                        }
                                    }
                                }
                            }
                            out.push_str(";\n");
                            // Path→Path 대입의 속성 전파 — `m2 = m`에서
                            // coll_kinds/enum/클로저/문자열 타입이 빠지면
                            // 이후 `m2[k]`·`println(m2)`가 잘못된 경로로
                            // 간다(let의 coll_kind_of_expr 상속과 동일 규칙).
                            if let E::Path(vp) = &**value {
                                if let Some(vseg) = vp.segments.first() {
                                    let (t, v) = (seg.name, vseg.name);
                                    if t != v {
                                        if let Some(k) = self.coll_kinds.get(&v).copied() {
                                            self.coll_kinds.insert(t, k);
                                        }
                                        if let Some(vt) = self.var_types.get(&v).cloned() {
                                            self.var_types.insert(t, vt);
                                        }
                                        if self.enum_syms.contains(&v) {
                                            self.enum_syms.insert(t);
                                        }
                                        // Option/Result Path 복사 —
                                        // `o2 = o`도 프리앰블 메서드
                                        // 디스패치를 유지한다.
                                        if let Some(&k) = self.optres_syms.get(&v) {
                                            self.optres_syms.insert(t, k);
                                        } else {
                                            self.optres_syms.remove(&t);
                                        }
                                        if let Some(k) = self.optres_payloads.get(&v).cloned() {
                                            self.optres_payloads.insert(t, k);
                                        } else {
                                            self.optres_payloads.remove(&t);
                                        }
                                        if let Some(k) = self.optres_err_payloads.get(&v).cloned() {
                                            self.optres_err_payloads.insert(t, k);
                                        } else {
                                            self.optres_err_payloads.remove(&t);
                                        }
                                        if self.closure_syms.contains(&v) {
                                            self.closure_syms.insert(t);
                                        }
                                        if self.enum_ctor_closures.contains(&v) {
                                            self.enum_ctor_closures.insert(t);
                                        }
                                        // fn 값 대입 — `f = greet`·`g = f`.
                                        if self.fn_defs.contains(&v) {
                                            let cn = self.resolve_for(v, NameKind::Func);
                                            match self.fn_ret_elem(&cn) {
                                                Some(k) => {
                                                    self.fn_val_kinds.insert(t, k);
                                                }
                                                None => {
                                                    self.fn_val_kinds.remove(&t);
                                                }
                                            }
                                            match self.fn_ret_seq_kind(&cn) {
                                                Some(k) => {
                                                    self.fn_val_seqs.insert(t, k);
                                                }
                                                None => {
                                                    self.fn_val_seqs.remove(&t);
                                                }
                                            }
                                            self.fn_val_disp.insert(
                                                t,
                                                format!("fn({})", self.symbols.resolve(v)),
                                            );
                                            self.fn_val_srcs.insert(t, v);
                                        } else {
                                            // fn 값 별칭 전파 — `g = f`는
                                            // f의 원본 fn 추적을 물려받는다.
                                            match self.fn_val_srcs.get(&v).copied() {
                                                Some(src) => {
                                                    self.fn_val_srcs.insert(t, src);
                                                }
                                                None => {
                                                    self.fn_val_srcs.remove(&t);
                                                }
                                            }
                                            match self.fn_val_kinds.get(&v).cloned() {
                                                Some(k) => {
                                                    self.fn_val_kinds.insert(t, k);
                                                }
                                                None => {
                                                    self.fn_val_kinds.remove(&t);
                                                }
                                            }
                                            match self.fn_val_seqs.get(&v).cloned() {
                                                Some(k) => {
                                                    self.fn_val_seqs.insert(t, k);
                                                }
                                                None => {
                                                    self.fn_val_seqs.remove(&t);
                                                }
                                            }
                                            match self.fn_val_disp.get(&v).cloned() {
                                                Some(d) => {
                                                    self.fn_val_disp.insert(t, d);
                                                }
                                                None => {
                                                    self.fn_val_disp.remove(&t);
                                                    self.fn_val_srcs.remove(&t);
                                                }
                                            }
                                        }
                                        if self.task_syms.contains(&v) {
                                            self.task_syms.insert(t);
                                            if let Some(rt) = self.task_ret_tys.get(&v).cloned() {
                                                self.task_ret_tys.insert(t, rt);
                                            }
                                        }
                                        if self.char_syms.contains(&v) {
                                            self.char_syms.insert(t);
                                        }
                                        if self.range_syms.contains(&v) {
                                            self.range_syms.insert(t);
                                        }
                                        if self.list_elem_enums.contains(&v) {
                                            self.list_elem_enums.insert(t);
                                        }
                                        if let Some(sn) = self.list_elem_structs.get(&v).cloned() {
                                            self.list_elem_structs.insert(t, sn);
                                        }
                                        if self.map_val_enums.contains(&v) {
                                            self.map_val_enums.insert(t);
                                        }
                                        if let Some(sn) = self.map_val_structs.get(&v).cloned() {
                                            self.map_val_structs.insert(t, sn);
                                        }
                                        if let Some(vals) = self.map_lit_vals.get(&v).cloned() {
                                            self.map_lit_vals.insert(t, vals);
                                        } else {
                                            self.map_lit_vals.remove(&t);
                                        }
                                        if let Some(uk) = self.map_uni_vals.get(&v).cloned() {
                                            self.map_uni_vals.insert(t, uk);
                                        } else {
                                            self.map_uni_vals.remove(&t);
                                        }
                                        if self.list_elem_strs.contains(&v) {
                                            self.list_elem_strs.insert(t);
                                        }
                                        if self.list_elem_f64s.contains(&v) {
                                            self.list_elem_f64s.insert(t);
                                        }
                                        if self.seq_dyn_show.contains(&v) {
                                            self.seq_dyn_show.insert(t);
                                        } else {
                                            self.seq_dyn_show.remove(&t);
                                        }
                                        if self.bool_syms.contains(&v) {
                                            self.bool_syms.insert(t);
                                        }
                                        if let Some(k) = self.tuple_tys.get(&v).cloned() {
                                            self.tuple_tys.insert(t, k);
                                        }
                                    }
                                }
                            }
                            // 비Path RHS의 시퀀스 종류 — `x = mk()`/
                            // `x = (1,"a")`도 tuple_tys로 전파한다.
                            // Path→Path는 위에서 동일 결과로 수렴.
                            match self.seq_kinds_of_expr(value) {
                                Some(k) => {
                                    self.tuple_tys.insert(seg.name, k);
                                    if !matches!(&**value, E::Path(_)) {
                                        self.seq_dyn_show.remove(&seg.name);
                                    }
                                }
                                None => {
                                    self.tuple_tys.remove(&seg.name);
                                    self.seq_dyn_show.remove(&seg.name);
                                }
                            }
                            // 비Path 대입의 컬렉션 종류 — `l = [1]`·
                            // `l = mk()`도 coll_kinds를 갱신하고,
                            // 비컬렉션 대입(`l = 5`)은 stale을 지워
                            // 이후 메서드가 잘못된 리스트 경로로
                            // 디스패치되지 않게 한다.
                            if !matches!(&**value, E::Path(_)) {
                                match self.coll_kind_of_expr(value) {
                                    Some(k) => {
                                        self.coll_kinds.insert(seg.name, k);
                                    }
                                    None => {
                                        self.coll_kinds.remove(&seg.name);
                                    }
                                }
                            }
                            // Option/Result 대입 — `o = mk()`·
                            // `o = p.map(f)`도 프리앰블 메서드 디스패치.
                            match self.optres_kind_of_expr(value) {
                                Some(k) => {
                                    self.optres_syms.insert(seg.name, k);
                                }
                                None => {
                                    self.optres_syms.remove(&seg.name);
                                }
                            }
                            match self.optres_payload_kind_of_expr(value) {
                                Some(k) => {
                                    self.optres_payloads.insert(seg.name, k);
                                }
                                None => {
                                    self.optres_payloads.remove(&seg.name);
                                }
                            }
                            match self.optres_err_payload_kind_of_expr(value) {
                                Some(k) => {
                                    self.optres_err_payloads.insert(seg.name, k);
                                }
                                None => {
                                    self.optres_err_payloads.remove(&seg.name);
                                }
                            }
                            // unwrap 계열 — `x = o.unwrap()`의 페이로드
                            // 종류를 bool/char/enum/컬렉션 추적에 반영.
                            if let Some(k) = unwrap_elem.clone() {
                                let is_coll = matches!(k, TupleElem::Seq(..) | TupleElem::MapV(_));
                                match k {
                                    TupleElem::Bool => {
                                        self.bool_syms.insert(seg.name);
                                    }
                                    TupleElem::Char => {
                                        self.char_syms.insert(seg.name);
                                    }
                                    TupleElem::Enum | TupleElem::OptRes(..) => {
                                        self.enum_syms.insert(seg.name);
                                    }
                                    TupleElem::Seq(kinds, is_t) => {
                                        self.coll_kinds.insert(seg.name, 1);
                                        if !kinds.is_empty() {
                                            self.tuple_tys.insert(seg.name, (kinds, is_t));
                                        }
                                    }
                                    TupleElem::MapV(vals) => {
                                        self.coll_kinds.insert(seg.name, 2);
                                        if !vals.is_empty() {
                                            self.note_map_uni(seg.name, &vals);
                                            self.map_lit_vals.insert(seg.name, vals);
                                        }
                                    }
                                    _ => {}
                                }
                                if !is_coll {
                                    self.coll_kinds.remove(&seg.name);
                                    self.tuple_tys.remove(&seg.name);
                                    self.map_lit_vals.remove(&seg.name);
                                    self.map_uni_vals.remove(&seg.name);
                                }
                            }
                            // Path→Path는 위 복사 블록이 lit_vals/uni를
                            // 함께 전파 — 변이 맵(uni만 존재)의 합의를
                            // 지우지 않도록 비Path만 여기서 처리한다.
                            if !matches!(&**value, E::Path(_)) {
                                match self.map_vals_of_expr(value) {
                                    Some(v) => {
                                        self.note_map_uni(seg.name, &v);
                                        self.map_lit_vals.insert(seg.name, v);
                                    }
                                    None => {
                                        self.map_lit_vals.remove(&seg.name);
                                        self.map_uni_vals.remove(&seg.name);
                                    }
                                }
                            }
                            // 채널 recv·fn 반환 sig 대입 — `_co_last_sig`는
                            // 방금 평가된 호출이 설정. 대입문 종료 후 sig
                            // 변수를 선언해 dyn_sig 체인에 합류시킨다.
                            let chan_sig = if self.expr_is_chan_recv(value)
                                || self.expr_leaves_ret_sig(value)
                            {
                                self.counter += 1;
                                let sigv = format!("_co_chansig_{}", self.counter);
                                out.push_str(&format!("{pad}const char *{sigv} = _co_last_sig;\n"));
                                Some(sigv)
                            } else {
                                None
                            };
                            // Dyn sig 전파 — `x = kv[1]`·`y = x`·
                            // 비추적 접근(`x = l.get(i)`).
                            let dyn_sig = match &**value {
                                E::Index { object, index } => {
                                    match self.index_elem_kind(object, index) {
                                        Some(TupleElem::Dyn(sg)) => Some(sg),
                                        _ => None,
                                    }
                                }
                                E::Path(vp) => vp
                                    .segments
                                    .first()
                                    .and_then(|sg| self.dyn_sig_syms.get(&sg.name).cloned()),
                                _ => self.elem_access_parts(value.as_ref()).and_then(|(o, ei)| {
                                    match self.access_elem_kind(o, ei) {
                                        Some(TupleElem::Dyn(sg)) => Some(sg),
                                        _ => None,
                                    }
                                }),
                            };
                            let dyn_sig = dyn_sig
                                .or(access_sig)
                                .or_else(|| unwrap_sig.map(|u| u.sign().to_string()))
                                .or(chan_sig);
                            // i64 재인코딩 unwrap — 정적 페이로드 sig가
                            // 다른 조회보다 우선한다(페이로드가 확정된
                            // 경우라 런타임 sig 선언은 없다).
                            let dyn_sig = dyn_override.or(dyn_sig);
                            match dyn_sig {
                                Some(sg) => {
                                    self.dyn_sig_syms.insert(seg.name, sg);
                                }
                                None => {
                                    self.dyn_sig_syms.remove(&seg.name);
                                }
                            }
                            // 비Path 대입 RHS — fn 값 표시 정보는 무효
                            // (Path→Path는 위 복사 블록이 전파).
                            if !matches!(&**value, E::Path(_)) {
                                self.fn_val_disp.remove(&seg.name);
                                self.fn_val_srcs.remove(&seg.name);
                            }
                            // 확정 int 추적 — 재대입으로 int가 아니게
                            // 되면 제거(let의 int_syms 시드와 동일 규칙).
                            if self.definite_scalar_type(value) == Some("int") {
                                self.int_syms.insert(seg.name);
                            } else {
                                self.int_syms.remove(&seg.name);
                            }
                            // 채널 값 대입 — `c2 = c1`/`c2 = channel()`.
                            if self.expr_is_channel(value) {
                                self.chan_syms.insert(seg.name);
                            } else {
                                self.chan_syms.remove(&seg.name);
                            }
                            return Ok(());
                        }
                    }
                    // struct 필드 대입 `p.x = v` → `(p).x = v`.
                    if let E::Field { object, field } = &**target {
                        out.push_str(&pad);
                        out.push('(');
                        self.emit_expr(out, object)?;
                        out.push_str(").");
                        out.push_str(&self.field_name(*field));
                        out.push_str(" = ");
                        self.emit_arg_expr(out, value)?;
                        out.push_str(";\n");
                        return Ok(());
                    }
                    // 인덱스 대입 — coll_kind_of_expr로 리스트/맵 구분.
                    // 맵은 삽입 시 헤드 포인터가 바뀔 수 있어 Path 객체는
                    // 대입-재대입, 비Path(rvalue)는 (void) 호출로 처리 —
                    // 임시 맵의 기존 키 갱신은 노드 공유로 유지된다.
                    if let E::Index { object, index } = &**target {
                        // 튜플은 불변 — 인터프리터처럼 인덱스 대입을 거부.
                        if let E::Path(p) = &**object {
                            if let Some(seg) = p.segments.first() {
                                if self
                                    .tuple_tys
                                    .get(&seg.name)
                                    .is_some_and(|(_, is_tuple)| *is_tuple)
                                {
                                    return Err(
                                        "C backend: type mismatch: expected index-assignable (list or map), got tuple"
                                            .to_string(),
                                    );
                                }
                            }
                        }
                        if self.coll_kind_of_expr(object) == Some(2) {
                            // 값 종류 + 런타임 sig — 엔트리에 저장해
                            // 비추적 맵의 for-in/println이 디코드한다.
                            let nk = self.tuple_elem_kind(value);
                            let sigarg = match &nk {
                                TupleElem::Dyn(var) => var.clone(),
                                _ => Self::c_string(&self.elem_sig(&nk)),
                            };
                            if let E::Path(p) = &**object {
                                let Some(seg) = p.segments.first() else {
                                    unreachable!()
                                };
                                // 맵 리터럴 값 추적 갱신 — 리터럴 키는
                                // 엔트리 kind 교체/추가, 비리터럴 키는 제거.
                                if self.map_lit_vals.contains_key(&seg.name) {
                                    match Self::lit_key_of(index).cloned() {
                                        Some(lk) => {
                                            if let Some(vals) = self.map_lit_vals.get_mut(&seg.name)
                                            {
                                                if let Some(e) =
                                                    vals.iter_mut().find(|(k, _)| *k == lk)
                                                {
                                                    e.1 = nk.clone();
                                                } else {
                                                    vals.push((lk, nk.clone()));
                                                }
                                            }
                                        }
                                        None => {
                                            self.map_lit_vals.remove(&seg.name);
                                        }
                                    }
                                }
                                // 값 종류 합의 갱신 — lit_vals가
                                // 무효화된 변이 맵도 uni는 유지된다.
                                if self.map_uni_vals.contains_key(&seg.name) {
                                    self.merge_map_uni(seg.name, &nk);
                                }
                                let name = self.resolve_any(seg.name);
                                out.push_str(&format!("{pad}{name} = co_map_set_sig({name}, "));
                            } else {
                                out.push_str(&format!("{pad}(void)co_map_set_sig("));
                                self.emit_expr(out, object)?;
                                out.push_str(", ");
                            }
                            self.emit_map_key(out, index)?;
                            out.push_str(", ");
                            self.emit_slot_value(out, value)?;
                            out.push_str(&format!(", {sigarg});\n"));
                        } else {
                            // 원소 대입 — 기록된 시퀀스 타입이 있으면
                            // 리터럴 인덱스 원소만 갱신하고, 아니면 제거.
                            if let E::Path(p) = &**object {
                                if let Some(seg) = p.segments.first() {
                                    let tracked = self.tuple_tys.contains_key(&seg.name);
                                    let lit_idx = if tracked {
                                        match &**index {
                                            E::Literal(l) => match l.value {
                                                co_ast::LitKind::Int(i) => Some(i as usize),
                                                _ => None,
                                            },
                                            _ => None,
                                        }
                                    } else {
                                        None
                                    };
                                    if let Some(raw_i) = lit_idx {
                                        // 음수 인덱스 — co_list_set과 동일하게
                                        // len 보정 후 원소 타입을 갱신한다.
                                        let eff = self.tuple_tys.get(&seg.name).map(|(k, _)| {
                                            let n = k.len() as i64;
                                            let r = raw_i as i64;
                                            if r < 0 {
                                                (r + n).max(0) as usize
                                            } else {
                                                r as usize
                                            }
                                        });
                                        if let Some(i) = eff.filter(|&i| {
                                            self.tuple_tys
                                                .get(&seg.name)
                                                .is_some_and(|(k, _)| i < k.len())
                                        }) {
                                            let nk = self.tuple_elem_kind(value);
                                            if let Some((kinds, _)) =
                                                self.tuple_tys.get_mut(&seg.name)
                                            {
                                                kinds[i] = nk;
                                            }
                                        } else {
                                            self.tuple_tys.remove(&seg.name);
                                        }
                                    } else if tracked {
                                        // 동적 인덱스 — 새 원소 종류가
                                        // 기존 원소 전부와 같으면 타입을
                                        // 유지하고, 다르면 전체 타입 추적을
                                        // 버려 표시를 런타임 sig로 폴백한다.
                                        let nk = self.tuple_elem_kind(value);
                                        let homogeneous = self
                                            .tuple_tys
                                            .get(&seg.name)
                                            .is_some_and(|(k, _)| k.iter().all(|x| *x == nk));
                                        if !homogeneous {
                                            self.tuple_tys.remove(&seg.name);
                                            self.seq_dyn_show.insert(seg.name);
                                            self.list_elem_strs.remove(&seg.name);
                                            self.list_elem_f64s.remove(&seg.name);
                                            self.list_elem_enums.remove(&seg.name);
                                            self.list_elem_structs.remove(&seg.name);
                                        }
                                    }
                                }
                            }
                            // 런타임 sig도 함께 갱신 — 비추적 리스트의
                            // 원소 표시가 대입 후에도 정확하다.
                            let nk = self.tuple_elem_kind(value);
                            let sigarg = match &nk {
                                TupleElem::Dyn(var) => var.clone(),
                                _ => Self::c_string(&self.elem_sig(&nk)),
                            };
                            out.push_str(&format!("{pad}co_list_set_sig("));
                            self.emit_expr(out, object)?;
                            out.push_str(", ");
                            self.emit_expr(out, index)?;
                            out.push_str(", ");
                            self.emit_slot_value(out, value)?;
                            out.push_str(&format!(", {sigarg});\n"));
                            // 원소 타입이 바뀌었을 수 있음 — 원소별
                            // tuple_tys는 위에서 갱신했으므로 표시/순회
                            // 분류만 다시 계산한다(구조체 필드 타입은
                            // tuple_tys가 계속 제공).
                            if let E::Path(p) = &**object {
                                if let Some(seg) = p.segments.first() {
                                    self.refresh_list_classes(seg.name);
                                }
                            }
                        }
                        return Ok(());
                    }
                    return Err("C backend: assignment target is not supported yet".to_string());
                }
                E::AssignOp { op, target, value } => {
                    // `x += v` → `x = x + v`. Path 타깃만 지원 — 인덱스/
                    // 필드 타깃은 컬렉션/구조체 미지원과 함께 명시 오류.
                    let E::Path(p) = &**target else {
                        return Err(
                            "C backend: compound assignment requires a plain variable target"
                                .to_string(),
                        );
                    };
                    let Some(seg) = p.segments.first() else {
                        return Err("C backend: empty path expression".to_string());
                    };
                    let name = self.resolve_any(seg.name);
                    // 문자열/리스트 `+=` — C 포인터 산술이 아니라
                    // 인터프리터의 연결 의미론(strcat/concat)이다.
                    if matches!(op, co_ast::BinOp::Add) {
                        let cty = self
                            .var_types
                            .get(&seg.name)
                            .cloned()
                            .unwrap_or_else(|| "i64".to_string());
                        if cty == "char*" {
                            out.push_str(&format!(
                                "{pad}{name} = co_strcat2((char *)(uintptr_t){name}, "
                            ));
                            self.emit_strcat_operand(out, value)?;
                            out.push_str(");\n");
                            return Ok(());
                        }
                        if self.coll_kinds.get(&seg.name) == Some(&1)
                            && self.seq_is_tuple(target) != Some(true)
                        {
                            out.push_str(&format!("{pad}{name} = co_coll_concat({name}, "));
                            self.emit_arg_expr(out, value)?;
                            out.push_str(");\n");
                            // 길이가 선언 리터럴과 달라짐 — 표시는
                            // 런타임 sig로 폴백(tuple_tys는 필드 타입용).
                            self.seq_dyn_show.insert(seg.name);
                            match self.static_seq_elems(value) {
                                Some(extra) => {
                                    for k in extra {
                                        self.note_push_kind(seg.name, &k);
                                    }
                                }
                                None => {
                                    self.list_elem_strs.remove(&seg.name);
                                    self.list_elem_f64s.remove(&seg.name);
                                    self.list_elem_enums.remove(&seg.name);
                                    self.list_elem_structs.remove(&seg.name);
                                }
                            }
                            return Ok(());
                        }
                    }
                    let cop = Self::c_binop(op)?;
                    out.push_str(&format!("{}{} = {} {} ", pad, name, name, cop));
                    self.emit_arg_expr(out, value)?;
                    out.push_str(";\n");
                    return Ok(());
                }
                E::Try { .. } => {
                    self.emit_try(out, &pad, indent, e)?;
                }
                E::If(ie) => {
                    // 문장 위치 if 표현식 — 결과는 버리고 분기만 실행.
                    self.counter += 1;
                    let tmp = format!("_co_ifval_{}", self.counter);
                    let ty = self.block_result_ty(&ie.then_branch);
                    out.push_str(&format!("{pad}{ty} {tmp} = {};\n", Self::c_zero(&ty)));
                    self.emit_if_value(out, &pad, indent, ie, &tmp)?;
                }
                E::Match(me) => {
                    self.emit_match(out, &pad, &me.expr, &me.arms, None)?;
                }
                E::Array(items) | E::Tuple(items) => {
                    // 문장 위치 배열/튜플 리터럴 — 값은 버리고 생성만 한다.
                    self.counter += 1;
                    let tmp = format!("_co_listval_{}", self.counter);
                    out.push_str(&format!("{pad}i64 {tmp} = 0;\n"));
                    self.emit_list_value(out, &pad, items, &tmp)?;
                }
                E::Map(entries) => {
                    self.counter += 1;
                    let tmp = format!("_co_mapval_{}", self.counter);
                    out.push_str(&format!("{pad}i64 {tmp} = 0;\n"));
                    self.emit_map_value(out, &pad, entries, &tmp)?;
                }
                E::Throw { value, .. } => {
                    self.emit_throw(out, &pad, value)?;
                }
                // break 값 — 값-산출 loop 표현식의 최상위 루프면 tmp에
                // 기록하고, 일반 루프 안이면 값을 평가만 하고 폐기한다
                // (인터프리터는 for/while의 break 값을 취하지 않는다).
                E::Break(v) => {
                    self.emit_try_unwind(out, &pad, indent)?;
                    if let Some(val) = v {
                        if let Some(Some(tmp)) = self.loop_val_stack.last() {
                            let tmp = tmp.clone();
                            out.push_str(&format!("{pad}{tmp} = "));
                            self.emit_arg_expr(out, val)?;
                            out.push_str(";\n");
                        } else {
                            out.push_str(&pad);
                            self.emit_arg_expr(out, val)?;
                            out.push_str(";\n");
                        }
                    }
                    match self.flow_kinds.last() {
                        Some(FlowKind::Unroll { brk, .. }) => {
                            out.push_str(&format!("{pad}goto {brk};\n"));
                        }
                        _ => out.push_str(&format!("{pad}break;\n")),
                    }
                }
                _ => {
                    out.push_str(&pad);
                    self.emit_expr(out, e)?;
                    out.push_str(";\n");
                }
            },
            S::Return(e) => {
                // 열린 try의 finally를 먼저 실행한 뒤 return —
                // 인터프리터 의미론과 동일(모든 탈출 경로에서 finally).
                self.emit_try_unwind(out, &pad, indent)?;
                out.push_str(&pad);
                if let Some(e) = e {
                    // 반환 sig 전파 — 호출부 let/표시가 _co_last_sig를
                    // 캡처한다. sig를 스스로 남기는 호출(chan recv/
                    // detect·무타입 의존 fn/클로버)은 내부 sig를 그대로
                    // 전파하고, 그 외 호출(enum 생성자·빌트인)은 결과의
                    // 정적 sig를 기록한다 — 방치하면 엔트리의 "i"가
                    // 남아 enum 반환이 포인터로 출력된다.
                    {
                        let mut re: &co_ast::Expr = e;
                        while let co_ast::Expr::Paren(inner) = re {
                            re = inner;
                        }
                        let inner_leaves = match re {
                            co_ast::Expr::Await { .. } => true,
                            co_ast::Expr::Call { .. } => {
                                self.expr_is_chan_recv(re) || self.expr_leaves_ret_sig(re)
                            }
                            co_ast::Expr::Index { object, .. } => self.index_leaves_ret_sig(object),
                            _ => false,
                        };
                        if !inner_leaves {
                            let rsig = self.expr_arg_sig(re);
                            out.push_str(&format!("{pad}_co_last_sig = {rsig};\n"));
                        }
                    }
                    // 반환 시퀀스 종류를 fn_ret_seq에 기록 — 호출부의
                    // `let l = mk()` 등이 원소 타입을 물려받는다.
                    let r = self.seq_kinds_full(e);
                    self.record_fn_ret_seq(r);
                    let rm = self.map_vals_of_expr(e);
                    self.record_fn_ret_map(rm);
                    let re = if self.expr_refs_syms(e, &self.cur_fn_untyped_params.clone()) {
                        None
                    } else {
                        Some(self.tuple_elem_kind(e))
                    };
                    self.record_fn_ret_elem(re);
                    // 컬렉션 리터럴은 문장 위치 생성 후 포인터 반환 —
                    // emit_expr는 리터럴을 표현식으로 못 낸다.
                    match &**e {
                        // 빈 튜플 `()` 반환 — unit 센티널.
                        E::Tuple(items) if items.is_empty() => {
                            out.push_str("return CO_UNIT;\n");
                        }
                        E::Array(items) | E::Tuple(items) => {
                            self.counter += 1;
                            let tmp = format!("_co_retlist_{}", self.counter);
                            out.push_str(&format!("i64 {tmp} = 0;\n{pad}"));
                            self.emit_list_value(out, &pad, items, &tmp)?;
                            out.push_str(&format!("return {tmp};\n"));
                        }
                        E::Map(entries) => {
                            self.counter += 1;
                            let tmp = format!("_co_retmap_{}", self.counter);
                            out.push_str(&format!("i64 {tmp} = 0;\n{pad}"));
                            self.emit_map_value(out, &pad, entries, &tmp)?;
                            out.push_str(&format!("return {tmp};\n"));
                        }
                        // `return |x| ...` — let과 동일한 캡처 경로로
                        // 클로저를 만들어 반환한다.
                        E::Lambda(lam) => {
                            self.counter += 1;
                            let tmp = format!("_co_retlam_{}", self.counter);
                            out.push_str(&format!("i64 {tmp} = 0;\n{pad}"));
                            self.emit_lambda_capture(out, &pad, lam, &tmp, None)?;
                            out.push_str(&format!("return {tmp};\n"));
                        }
                        _ => {
                            out.push_str("return ");
                            // 람다 내부 return — 클로저 ABI는 i64
                            // 슬롯이라 f64/문자열/struct 값은
                            // 슬롯 인코드가 필요하다(cur_fn이
                            // 없으면 lambda 컨텍스트).
                            if self.cur_fn.is_none() {
                                self.emit_slot_value(out, e)?;
                            } else {
                                self.emit_expr(out, e)?;
                            }
                            out.push_str(";\n");
                        }
                    }
                } else {
                    // bare return — unit/void. stale sig가 호출부에
                    // 새지 않게 "i"로 리셋한다.
                    out.push_str(&format!("{pad}_co_last_sig = \"i\";\n"));
                    // 람다의 bare `return;`는 i64 함수에서 void
                    // 반환이므로 unit 센티널을 돌려준다.
                    if self.cur_fn.is_none() {
                        out.push_str("return CO_UNIT;\n");
                    } else {
                        out.push_str("return;\n");
                    }
                }
            }
            S::If(s) => {
                out.push_str(&format!("{}if (", pad));
                self.emit_expr(out, &s.condition)?;
                out.push_str(") {\n");
                self.scope_push();
                for stmt in &s.then_branch.stmts {
                    self.emit_stmt(out, stmt, indent + 1)?;
                }
                self.scope_pop();
                out.push_str(&format!("{}}} ", pad));
                if let Some(else_b) = &s.else_branch {
                    match else_b {
                        co_ast::StmtOrBlock::Block(b) => {
                            out.push_str("else {\n");
                            self.scope_push();
                            for stmt in &b.stmts {
                                self.emit_stmt(out, stmt, indent + 1)?;
                            }
                            self.scope_pop();
                            out.push_str(&format!("{}}}\n", pad));
                        }
                        co_ast::StmtOrBlock::Stmt(st) => {
                            out.push_str("else ");
                            self.emit_stmt(out, st, indent)?;
                        }
                    }
                } else {
                    out.push('\n');
                }
            }
            S::While(s) => {
                self.loop_val_stack.push(None);
                self.flow_kinds.push(FlowKind::Plain);
                out.push_str(&format!("{}while (", pad));
                self.emit_expr(out, &s.condition)?;
                out.push_str(") {\n");
                self.scope_push();
                for stmt in &s.body.stmts {
                    self.emit_stmt(out, stmt, indent + 1)?;
                }
                self.scope_pop();
                out.push_str(&format!("{}}}\n", pad));
                self.loop_val_stack.pop();
                self.flow_kinds.pop();
            }
            S::Loop(s) => {
                self.loop_val_stack.push(None);
                self.flow_kinds.push(FlowKind::Plain);
                out.push_str(&format!("{}for (;;) {{\n", pad));
                self.scope_push();
                for stmt in &s.body.stmts {
                    self.emit_stmt(out, stmt, indent + 1)?;
                }
                self.scope_pop();
                out.push_str(&format!("{}}}\n", pad));
                self.loop_val_stack.pop();
                self.flow_kinds.pop();
            }
            S::For(f) => {
                // 리스트 이터러블 — i64 포인터 슬롯을 co_list_len/get으로 순회.
                // 문자열은 char*라 co_list_*에 넣으면 크래시 — 명시 오류.
                if !matches!(&*f.iterable, E::Range { .. }) {
                    // 채널 이터러블 — co_ch_iter_next 블로킹 수신 루프
                    // (인터프리터 chan_recv_blocking·VM chan_iter_next와
                    // 동일: 닫힘+소진 시 상태 0으로 종료). 수신 원소는
                    // i64 슬롯 + _co_last_sig 런타임 sig라 dyn_sig_syms로
                    // 표시 디코드를 등록한다.
                    if self.expr_is_channel(&f.iterable) {
                        return self.emit_for_channel_iter(out, &pad, indent, f, None);
                    }
                    // 문자열 이터러블 — UTF-8 코드포인트 단위 순회
                    // (인터프리터의 chars() 순회와 동일).
                    if matches!(self.expr_c_type(&f.iterable).as_deref(), Some("char*")) {
                        self.counter += 1;
                        let sp = format!("_co_for_str_{}", self.counter);
                        let pp = format!("_co_for_pp_{}", self.counter);
                        self.scope_push();
                        let var = self.resolve_for(f.variable, NameKind::Local);
                        self.char_syms.insert(f.variable);
                        out.push_str(&format!("{}{{\n", pad));
                        out.push_str(&format!("{}    const char *{sp} = ", pad));
                        self.emit_expr(out, &f.iterable)?;
                        out.push_str(";\n");
                        out.push_str(&format!("{}    const char *{pp} = {sp};\n", pad));
                        out.push_str(&format!(
                            "{}    for (; *{pp}; ) {{\n{}        i64 {var} = co_utf8_next(&{pp});\n",
                            pad, pad
                        ));
                        self.loop_val_stack.push(None);
                        self.flow_kinds.push(FlowKind::Plain);
                        for stmt in &f.body.stmts {
                            self.emit_stmt(out, stmt, indent + 2)?;
                        }
                        self.loop_val_stack.pop();
                        self.flow_kinds.pop();
                        self.scope_pop();
                        out.push_str(&format!("{pad}    }}\n{pad}}}\n"));
                        return Ok(());
                    }
                    // 맵 순회는 (키,값) 튜플을 산출 — 2-elem co_list로
                    // 표현해 재사용한다. 함수 호출·메서드 결과의 맵도
                    // coll_kind_of_expr로 판별한다.
                    if self.coll_kind_of_expr(&f.iterable) == Some(2) {
                        self.counter += 1;
                        let mp = format!("_co_for_map_{}", self.counter);
                        self.counter += 1;
                        let ctr = format!("_co_for_i_{}", self.counter);
                        self.scope_push();
                        let var = self.resolve_for(f.variable, NameKind::Local);
                        // 튜플 변수는 리스트 — pair[0]/pair[1] 인덱스 가능.
                        // 같은 SymbolId의 이전 바인딩 타입이 새어나가지
                        // 않도록 리셋(비동종 언롤/일반 경로 공통) —
                        // coll_kinds=1 등록보다 먼저 지워야 한다.
                        self.reset_loop_var_syms(f.variable);
                        self.coll_kinds.insert(f.variable, 1);
                        // (키,값) 튜플 원소 종류 — 인터프리터는
                        // Tuple([String(k), v])를 산출하므로 키는 항상
                        // Str. 값 종류가 맵 전체에서 동종이면 tuple_tys에
                        // 등록해 println/`kv[i]`가 원소별 디코드된다.
                        if let Some(vals) = self.map_vals_of_expr(&f.iterable) {
                            let mut it = vals.iter();
                            if let Some((_, first)) = it.next() {
                                if it.all(|(_, k)| k == first) {
                                    self.tuple_tys.insert(
                                        f.variable,
                                        (vec![TupleElem::Str, first.clone()], true),
                                    );
                                }
                            }
                        }
                        // 리터럴 추적 맵은 언롤 — 키별 값 종류가
                        // 다를 수 있어 반복마다 tuple_tys를 다시 등록.
                        // break/continue는 Unroll 라벨 goto 변환.
                        if let Some(vals) = self.map_vals_of_expr(&f.iterable) {
                            if !vals.is_empty() {
                                out.push_str(&format!("{}{{\n", pad));
                                out.push_str(&format!("{}    i64 {mp} = ", pad));
                                self.emit_expr(out, &f.iterable)?;
                                out.push_str(";\n");
                                let brk_lbl = format!("_co_mapkv_brk_{}", self.counter);
                                for (i, (lk, vk)) in vals.iter().enumerate() {
                                    let cont_lbl = format!("_co_mapkv_cont_{}_{}", self.counter, i);
                                    // 반복마다 요소 변수의 타입 테이블을 리셋.
                                    self.reset_loop_var_syms(f.variable);
                                    self.tuple_tys.insert(
                                        f.variable,
                                        (vec![TupleElem::Str, vk.clone()], true),
                                    );
                                    let keydisp = Self::map_key_lit_stored(lk);
                                    let keyexpr = Self::map_key_lit_c(lk);
                                    let vsig = match vk {
                                        TupleElem::Dyn(var) => var.clone(),
                                        _ => Self::c_string(&self.elem_sig(vk)),
                                    };
                                    out.push_str(&format!(
                                        "{pad}    {{\n{pad}        i64 {var} = co_list_new(2);\n{pad}        co_list_set_sig({var}, 0, (i64)(uintptr_t){}, \"s\");\n{pad}        co_list_set_sig({var}, 1, co_map_get({mp}, {keyexpr}), {vsig});\n",
                                        Self::c_string(&keydisp)
                                    ));
                                    self.loop_val_stack.push(None);
                                    self.flow_kinds.push(FlowKind::Unroll {
                                        brk: brk_lbl.clone(),
                                        cont: cont_lbl.clone(),
                                    });
                                    for stmt in &f.body.stmts {
                                        self.emit_stmt(out, stmt, indent + 3)?;
                                    }
                                    self.flow_kinds.pop();
                                    self.loop_val_stack.pop();
                                    out.push_str(&format!(
                                        "{pad}        {cont_lbl}: ;\n{pad}    }}\n"
                                    ));
                                }
                                out.push_str(&format!("{pad}{brk_lbl}: ;\n{pad}}}\n"));
                                self.scope_pop();
                                return Ok(());
                            }
                        }
                        out.push_str(&format!("{}{{\n", pad));
                        out.push_str(&format!("{}    i64 {} = ", pad, mp));
                        self.emit_expr(out, &f.iterable)?;
                        out.push_str(";\n");
                        out.push_str(&format!(
                            "{}    for (i64 {} = 0; {} < co_map_len({}); {}++) {{\n",
                            pad, ctr, ctr, mp, ctr
                        ));
                        out.push_str(&format!("{}        const char *{mp}k; i64 {mp}v;\n", pad,));
                        out.push_str(&format!(
                            "{}        co_map_kv_at({}, {}, &{mp}k, &{mp}v);\n",
                            pad, mp, ctr
                        ));
                        // 엔트리의 런타임 sig — 정적 종류를 모르는 값의
                        // 표시 디코드에 사용(태그드 유니온 경량판).
                        self.counter += 1;
                        let sign = format!("_co_sig_{}", self.counter);
                        out.push_str(&format!(
                            "{}        const char *{sign} = co_map_sig_at({mp}, {ctr});\n",
                            pad
                        ));
                        out.push_str(&format!("{}        i64 {var} = co_list_new(2);\n", pad));
                        // 값 슬롯 sig는 엔트리의 런타임 sig 변수 —
                        // 쌍 리스트를 다시 순회/표시해도 디코드가 유지된다.
                        out.push_str(&format!(
                            "{}        co_list_set_sig({var}, 0, (i64)(uintptr_t){mp}k, \"s\");\n{}        co_list_set_sig({var}, 1, {mp}v, {sign});\n",
                            pad, pad
                        ));
                        // 비리터럴/변이 맵 — 값 종류 합의(map_uni_vals)
                        // 로 쌍의 값 슬롯 타입을 등록한다. 합의도
                        // 없으면 런타임 sig(Dyn)로 폴백 — 엔트리에
                        // 저장된 종류 문자열이 반복마다 표시를 디코드.
                        if !self.tuple_tys.contains_key(&f.variable) {
                            match self.map_uni_kind_of_expr(&f.iterable) {
                                Some(uk) => {
                                    self.tuple_tys
                                        .insert(f.variable, (vec![TupleElem::Str, uk], true));
                                }
                                None => {
                                    self.tuple_tys.insert(
                                        f.variable,
                                        (vec![TupleElem::Str, TupleElem::Dyn(sign.clone())], true),
                                    );
                                }
                            }
                        }
                        self.loop_val_stack.push(None);
                        self.flow_kinds.push(FlowKind::Plain);
                        for stmt in &f.body.stmts {
                            self.emit_stmt(out, stmt, indent + 2)?;
                        }
                        self.loop_val_stack.pop();
                        self.flow_kinds.pop();
                        self.scope_pop();
                        out.push_str(&format!("{pad}    }}\n{pad}}}\n"));
                        return Ok(());
                    }
                    // 범위 이터러블 — `for i in r`(변수)/비리터럴 범위
                    // 표현식. 인터프리터는 to_collection으로 벡터 확장해
                    // 순회하므로 커서를 소비하지 않는다 — 인덱스 루프.
                    if self.range_kind_of_expr(&f.iterable) {
                        self.counter += 1;
                        let rp = format!("_co_for_rng_{}", self.counter);
                        self.counter += 1;
                        let ctr = format!("_co_for_i_{}", self.counter);
                        self.scope_push();
                        let var = self.resolve_for(f.variable, NameKind::Local);
                        self.int_syms.insert(f.variable);
                        out.push_str(&format!("{}{{\n", pad));
                        out.push_str(&format!("{}    i64 {} = ", pad, rp));
                        self.emit_expr(out, &f.iterable)?;
                        out.push_str(";\n");
                        out.push_str(&format!(
                            "{}    for (i64 {ctr} = 0; {ctr} < co_range_len({rp}); {ctr}++) {{\n{}        i64 {var} = co_range_at({rp}, {ctr});\n",
                            pad, pad
                        ));
                        self.loop_val_stack.push(None);
                        self.flow_kinds.push(FlowKind::Plain);
                        for stmt in &f.body.stmts {
                            self.emit_stmt(out, stmt, indent + 2)?;
                        }
                        self.loop_val_stack.pop();
                        self.flow_kinds.pop();
                        self.scope_pop();
                        out.push_str(&format!("{pad}    }}\n{pad}}}\n"));
                        return Ok(());
                    }
                    // dyn 채널 판별 — 정적 분류(channel/문자열/맵/범위/
                    // 리스트)를 통과한 i64 이터러블은 채널을 반환하는
                    // fn 호출처럼 정적 추적이 안 되는 경로일 수 있다.
                    // co_is_channel 런타임 검사가 채널 수신 루프와
                    // 컬렉션 순회를 가른다(VM Op::IsChannel·인터프리터
                    // Value::Channel 분기와 동일 의미론). 부수효과
                    // 평가 순서 보존을 위해 iterable은 1회만 평가해
                    // 임시 변수에 둔다. 리스트/맵으로 정적 확정된
                    // 이터러블은 채널이 될 수 없으므로 검사 생략 —
                    // 채널 분기 본문은 요소 정적 타입 없이 방출되므로
                    // 확정 컬렉션에는 적용하면 is_ok 같은 메서드
                    // 호출이 방출 단계에서 실패한다.
                    let dyn_chan_it = if matches!(&*f.iterable, E::Array(_) | E::Tuple(_))
                        || self.coll_kind_of_expr(&f.iterable).is_some()
                    {
                        None
                    } else {
                        self.counter += 1;
                        let it = format!("_co_for_it_{}", self.counter);
                        out.push_str(&format!("{}{{\n", pad));
                        out.push_str(&format!("{}    i64 {it} = ", pad));
                        self.emit_expr(out, &f.iterable)?;
                        out.push_str(";\n");
                        out.push_str(&format!("{}    if (co_is_channel({it})) {{\n", pad));
                        self.emit_for_channel_iter(
                            out,
                            &format!("{pad}    "),
                            indent + 2,
                            f,
                            Some(&it),
                        )?;
                        out.push_str(&format!("{}    }} else {{\n", pad));
                        Some(it)
                    };
                    // 리스트/튜플 이터러블 — 원소가 전부 확정 int면
                    // 루프 변수도 int(len() 등의 타입 오류 판별용).
                    self.int_syms.remove(&f.variable);
                    if let Some((kinds, _)) = self.seq_kinds_of_expr(&f.iterable) {
                        if !kinds.is_empty() && kinds.iter().all(|k| matches!(k, TupleElem::Int)) {
                            self.int_syms.insert(f.variable);
                        }
                    }
                    self.counter += 1;
                    // dyn 채널 분기의 else 경로는 iterable이 이미
                    // `_co_for_it_N`에 평가돼 있으므로 그 이름을 lst로
                    // 재사용한다(이중 평가 방지).
                    let lst = match &dyn_chan_it {
                        Some(it) => it.clone(),
                        None => format!("_co_for_list_{}", self.counter),
                    };
                    self.scope_push();
                    let var = self.resolve_for(f.variable, NameKind::Local);
                    // `for ch in s.chars()`/`for p in s.split(sep)` —
                    // 요소 타입이 문자열 순회와 다르므로 구분해 기록한다.
                    let (chars_iter, split_iter) = {
                        let (mobj, mname) = match &*f.iterable {
                            E::MethodCall { object, method, .. } => {
                                (object.as_ref(), self.symbols.resolve(*method).to_string())
                            }
                            E::Call { func, .. } => match &**func {
                                E::Field { object, field } => {
                                    (object.as_ref(), self.symbols.resolve(*field).to_string())
                                }
                                _ => (f.iterable.as_ref(), String::new()),
                            },
                            _ => (f.iterable.as_ref(), String::new()),
                        };
                        let is_str_m = (mname == "chars" || mname == "split")
                            && self.expr_c_type(mobj).as_deref() == Some("char*");
                        // map.keys() 요소도 char* — 수신자 종류로 판별.
                        let keys_iter = mname == "keys" && self.coll_kind_of_expr(mobj) == Some(2);
                        (
                            mname == "chars" && is_str_m,
                            (mname == "split" && is_str_m) || keys_iter,
                        )
                    };
                    if chars_iter {
                        self.char_syms.insert(f.variable);
                    }
                    // split/keys 요소는 char* — i64 슬롯에 포인터가
                    // 들어가므로 요소 변수를 char*로 선언·캐스트한다.
                    // struct 원소 리스트는 박스 포인터이므로 역참조
                    // 복사로 struct 변수를 선언한다.
                    let iter_struct = match &*f.iterable {
                        E::Path(p) => p
                            .segments
                            .first()
                            .and_then(|s| self.list_elem_structs.get(&s.name).cloned()),
                        E::Array(items) | E::Tuple(items) => items.iter().find_map(|e| {
                            self.expr_c_type(e)
                                .and_then(|t| t.strip_prefix("struct ").map(str::to_string))
                        }),
                        _ => None,
                    };
                    if let Some(sn) = &iter_struct {
                        self.var_types.insert(f.variable, format!("struct {sn}"));
                    }
                    let iter_enum = matches!(
                        &*f.iterable,
                        E::Path(p) if p
                            .segments
                            .first()
                            .is_some_and(|s| self.list_elem_enums.contains(&s.name))
                    );
                    if iter_enum {
                        self.enum_syms.insert(f.variable);
                    }
                    let elem_ty = if iter_struct.is_some() {
                        format!("struct {}", iter_struct.as_deref().unwrap_or(""))
                    } else if split_iter {
                        "char*".to_string()
                    } else {
                        "i64".to_string()
                    };
                    if split_iter {
                        self.var_types.insert(f.variable, "char*".to_string());
                    }
                    // 이전 루프/바인딩의 요소 타입 잔존을 제거 — 같은
                    // 이름의 변수는 SymbolId를 공유해 bool_syms·var_types
                    // 등이 새 바인딩에 새어 나간다.
                    self.var_types.insert(f.variable, elem_ty.clone());
                    // 이전 루프/바인딩의 요소 타입 잔존을 제거 — 같은
                    // 이름의 변수는 SymbolId를 공유해 bool_syms·var_types
                    // 등이 새 바인딩에 새어 나간다.
                    self.reset_loop_var_syms(f.variable);
                    if chars_iter {
                        self.char_syms.insert(f.variable);
                    }
                    if iter_enum {
                        self.enum_syms.insert(f.variable);
                    }
                    // 비동종 튜플 — 원소 타입이 인덱스별로 다르므로 루프를
                    // 언롤해 반복마다 정적 타입을 부여한다. break/continue는
                    // flow_kinds의 Unroll 라벨로 goto 변환된다.
                    let tup_kinds: Option<(Vec<TupleElem>, bool)> = match &*f.iterable {
                        E::Path(p) => p
                            .segments
                            .first()
                            .and_then(|sg| self.tuple_tys.get(&sg.name).cloned()),
                        E::Tuple(items) | E::Array(items) if !items.is_empty() => Some((
                            items.iter().map(|e| self.tuple_elem_kind(e)).collect(),
                            matches!(&*f.iterable, E::Tuple(_)),
                        )),
                        // fn 반환·Paren 등 비Path iterable — seq_kinds_full로
                        // 원소 종류를 물려받아 언롤한다(아래 else 분기가
                        // iterable을 i64 lst에 한 번만 평가).
                        _ => self.seq_kinds_of_expr(&f.iterable),
                    };
                    // 빈 kinds는 "길이 미지"(filter/unique/items 등 동적
                    // 길이 builtin)와 "빈 리터럴"을 구분할 수 없다 —
                    // 미지 경우 언롤하면 본문이 0회 방출돼 순회가
                    // 통째로 사라진다(기존 unique/take에서도 재현).
                    // 비어 있으면 런타임 길이 루프로 내려 정답을 얻는다.
                    if let Some((kinds, _)) = tup_kinds.filter(|(k, _)| !k.is_empty()) {
                        out.push_str(&format!("{}{{\n", pad));
                        if let E::Tuple(items) | E::Array(items) = &*f.iterable {
                            out.push_str(&format!("{}    i64 {} = 0;\n", pad, lst));
                            self.emit_list_value(out, &format!("{}    ", pad), items, &lst)?;
                        } else if dyn_chan_it.is_none() {
                            out.push_str(&format!("{}    i64 {} = ", pad, lst));
                            self.emit_expr(out, &f.iterable)?;
                            out.push_str(";\n");
                        }
                        let brk_lbl = format!("_co_tup_brk_{}", self.counter);
                        for (i, k) in kinds.iter().enumerate() {
                            let get = format!("co_list_get({lst}, {i})");
                            let cont_lbl = format!("_co_tup_cont_{}_{}", self.counter, i);
                            // 반복마다 요소 변수의 타입 테이블을 리셋.
                            self.reset_loop_var_syms(f.variable);
                            let (dty, init) = match k {
                                TupleElem::F64 => {
                                    self.var_types.insert(f.variable, "f64".into());
                                    ("f64".to_string(), format!("co_bits_f64({get})"))
                                }
                                TupleElem::Str => {
                                    self.var_types.insert(f.variable, "char*".into());
                                    ("char*".to_string(), format!("(char *)(uintptr_t){get}"))
                                }
                                TupleElem::Bool => {
                                    self.bool_syms.insert(f.variable);
                                    ("i64".to_string(), get.clone())
                                }
                                TupleElem::Enum => {
                                    self.enum_syms.insert(f.variable);
                                    ("i64".to_string(), get.clone())
                                }
                                TupleElem::Struct(sn) => {
                                    self.var_types.insert(f.variable, format!("struct {sn}"));
                                    (
                                        format!("struct {sn}"),
                                        format!("*(struct {sn} *)(uintptr_t){get}"),
                                    )
                                }
                                TupleElem::Seq(k, is_t) => {
                                    self.coll_kinds.insert(f.variable, 1);
                                    if !k.is_empty() {
                                        // 중첩 시퀀스 원소 — 종류와
                                        // 튜플/리스트 구분까지 전파.
                                        self.tuple_tys.insert(f.variable, (k.clone(), *is_t));
                                    }
                                    ("i64".to_string(), get.clone())
                                }
                                TupleElem::MapV(v) => {
                                    self.coll_kinds.insert(f.variable, 2);
                                    if !v.is_empty() {
                                        self.note_map_uni(f.variable, v);
                                        self.map_lit_vals.insert(f.variable, v.clone());
                                    }
                                    ("i64".to_string(), get.clone())
                                }
                                TupleElem::Char => {
                                    self.var_types.insert(f.variable, "i64".into());
                                    self.char_syms.insert(f.variable);
                                    ("i64".to_string(), get.clone())
                                }
                                TupleElem::OptRes(k, pk, ek) => {
                                    self.enum_syms.insert(f.variable);
                                    self.optres_syms.insert(f.variable, *k);
                                    if let Some(p) = pk {
                                        self.optres_payloads.insert(f.variable, (**p).clone());
                                    }
                                    if let Some(p) = ek {
                                        self.optres_err_payloads.insert(f.variable, (**p).clone());
                                    }
                                    ("i64".to_string(), get.clone())
                                }
                                TupleElem::Dyn(sigvar) => {
                                    // Dyn 원소 — 원본의 sig 변수를 이어받아
                                    // println/let 전파가 런타임 디코드되게 한다.
                                    self.counter += 1;
                                    let nsign = format!("_co_sig_{}", self.counter);
                                    out.push_str(&format!(
                                        "{pad}        const char *{nsign} = {sigvar};\n"
                                    ));
                                    self.dyn_sig_syms.insert(f.variable, nsign);
                                    self.var_types.insert(f.variable, "i64".into());
                                    ("i64".to_string(), get.clone())
                                }
                                TupleElem::Int => {
                                    self.var_types.insert(f.variable, "i64".into());
                                    self.int_syms.insert(f.variable);
                                    ("i64".to_string(), get.clone())
                                }
                                TupleElem::Channel => {
                                    self.chan_syms.insert(f.variable);
                                    ("i64".to_string(), get.clone())
                                }
                            };
                            out.push_str(&format!(
                                "{pad}    {{\n{pad}        {dty} {var} = {init};\n"
                            ));
                            // 언롤 본문의 break/continue는 goto 라벨로 —
                            // 블록 나열엔 C 루프가 없기 때문.
                            self.loop_val_stack.push(None);
                            self.flow_kinds.push(FlowKind::Unroll {
                                brk: brk_lbl.clone(),
                                cont: cont_lbl.clone(),
                            });
                            for stmt in &f.body.stmts {
                                self.emit_stmt(out, stmt, indent + 3)?;
                            }
                            self.flow_kinds.pop();
                            self.loop_val_stack.pop();
                            out.push_str(&format!("{pad}        {cont_lbl}: ;\n"));
                            out.push_str(&format!("{pad}    }}\n"));
                        }
                        out.push_str(&format!("{pad}{brk_lbl}: ;\n"));
                        self.scope_pop();
                        out.push_str(&format!("{pad}}}\n"));
                        if dyn_chan_it.is_some() {
                            // else 블록 + 외부 `{` 닫기.
                            out.push_str("}\n}\n");
                        }
                        return Ok(());
                    }
                    out.push_str(&format!("{}{{\n", pad));
                    // 배열 리터럴은 인라인 생성, 나머지 표현식은 i64 평가.
                    if let E::Array(items) | E::Tuple(items) = &*f.iterable {
                        out.push_str(&format!("{}    i64 {} = 0;\n", pad, lst));
                        self.emit_list_value(out, &format!("{}    ", pad), items, &lst)?;
                    } else if dyn_chan_it.is_none() {
                        out.push_str(&format!("{}    i64 {} = ", pad, lst));
                        self.emit_expr(out, &f.iterable)?;
                        out.push_str(";\n");
                    }
                    // 순회 카운터는 요소 변수와 별개여야 한다 — 같은
                    // 변수를 쓰면 요소 대입이 카운터를 덮어 무한 루프.
                    self.counter += 1;
                    let ctr = format!("_co_for_i_{}", self.counter);
                    out.push_str(&format!(
                        "{}    for (i64 {} = 0; {} < co_list_len({}); {}++) {{\n",
                        pad, ctr, ctr, lst, ctr
                    ));
                    if let Some(sn) = &iter_struct {
                        // struct 원소 — 박스 포인터 역참조 값 복사.
                        out.push_str(&format!(
                            "{}        struct {sn} {var} = *(struct {sn} *)(uintptr_t)co_list_get({lst}, {ctr});\n",
                            pad
                        ));
                    } else {
                        out.push_str(&format!(
                            "{}        {} {} = {}co_list_get({}, {});\n",
                            pad,
                            elem_ty,
                            var,
                            if split_iter { "(char *)" } else { "" },
                            lst,
                            ctr
                        ));
                    }
                    // 원소의 런타임 sig — 정적 종류를 모르는 리스트
                    // (fn 인자·values() 결과 등)의 println/let 전파가
                    // co_show_node_sig로 디코드한다(맵 엔트리 sig와 동일).
                    if elem_ty == "i64" {
                        self.counter += 1;
                        let sign = format!("_co_sig_{}", self.counter);
                        out.push_str(&format!(
                            "{}        const char *{sign} = co_list_sig_at({lst}, {ctr});\n",
                            pad
                        ));
                        self.dyn_sig_syms.insert(f.variable, sign);
                    }
                    self.loop_val_stack.push(None);
                    self.flow_kinds.push(FlowKind::Plain);
                    for stmt in &f.body.stmts {
                        self.emit_stmt(out, stmt, indent + 2)?;
                    }
                    self.loop_val_stack.pop();
                    self.flow_kinds.pop();
                    self.scope_pop();
                    // for 본문 `}` + 외부 블록 `}`.
                    out.push_str(&format!("{pad}    }}\n{pad}}}\n"));
                    if dyn_chan_it.is_some() {
                        // else 블록 + 외부 `{` 닫기.
                        out.push_str("}\n}\n");
                    }
                    return Ok(());
                }
                // for..in은 범위 리터럴(`a..b`/`a..=b`)만 지원 — 다른
                // 이터러블(리스트 등)은 이 백엔드의 i64 값 모델로 표현
                // 불가라 명시 오류. 끝 값은 반복당 재평가되지 않도록
                // 루프 전에 임시 변수로 호이스트한다(Co 의미론과 동일).
                let E::Range {
                    start: Some(start),
                    end: Some(end),
                    inclusive,
                } = &*f.iterable
                else {
                    return Err(
                        "C backend: for..in requires a range iterable `a..b` (use --backend llvm for other iterables)"
                            .to_string(),
                    );
                };
                self.counter += 1;
                let tmp = format!("_co_for_end_{}", self.counter);
                self.scope_push();
                let var = self.resolve_for(f.variable, NameKind::Local);
                self.int_syms.insert(f.variable);
                out.push_str(&format!("{}{{\n", pad));
                out.push_str(&format!("{}    i64 {} = ", pad, tmp));
                self.emit_expr(out, end)?;
                out.push_str(";\n");
                out.push_str(&format!("{}    for (i64 {} = ", pad, var));
                self.emit_expr(out, start)?;
                out.push_str(&format!(
                    "; {0} {1} {2}; {0}++) {{\n",
                    var,
                    if *inclusive { "<=" } else { "<" },
                    tmp
                ));
                self.loop_val_stack.push(None);
                self.flow_kinds.push(FlowKind::Plain);
                for stmt in &f.body.stmts {
                    self.emit_stmt(out, stmt, indent + 2)?;
                }
                self.loop_val_stack.pop();
                self.flow_kinds.pop();
                self.scope_pop();
                out.push_str(&pad);
                out.push_str("}}\n");
            }
            S::Match(m) => {
                self.emit_match(out, &pad, &m.expr, &m.arms, None)?;
            }
            S::Break => {
                self.emit_try_unwind(out, &pad, indent)?;
                match self.flow_kinds.last() {
                    Some(FlowKind::Unroll { brk, .. }) => {
                        out.push_str(&format!("{}goto {brk};\n", pad));
                    }
                    _ => out.push_str(&format!("{}break;\n", pad)),
                }
            }
            S::Continue => {
                self.emit_try_unwind(out, &pad, indent)?;
                match self.flow_kinds.last() {
                    Some(FlowKind::Unroll { cont, .. }) => {
                        out.push_str(&format!("{}goto {cont};\n", pad));
                    }
                    _ => out.push_str(&format!("{}continue;\n", pad)),
                }
            }
        }
        Ok(())
    }
}

pub fn emit_c_program(
    program: &co_ast::Program,
    symbols: &co_symbol::SymbolTable,
    builtin_aliases: &std::collections::HashMap<String, String>,
) -> Result<String, String> {
    // async fn → 세그먼트 체인 desugar — 인터프리터/bytecode와 동일한
    // AST 변환을 공유한다. 심볼 테이블은 clone — desugar가 `__co_*`
    // 이름을 intern해도 기존 SymbolId 인덱스는 유지된다.
    let mut syms = symbols.clone();
    let program = co_ast::async_desugar::desugar_program(program, &mut syms);
    let mut emitter = CEmitter {
        sym_map_param: std::collections::HashMap::new(),
        sym_map_local: std::collections::HashMap::new(),
        sym_map_func: std::collections::HashMap::new(),
        sym_map_type: std::collections::HashMap::new(),
        struct_fields: std::collections::HashMap::new(),
        struct_fields_by_cname: std::collections::HashMap::new(),
        struct_field_enums: std::collections::HashSet::new(),
        struct_field_optres: std::collections::HashMap::new(),
        struct_field_bools: std::collections::HashSet::new(),
        struct_field_chars: std::collections::HashSet::new(),
        struct_field_seqs: std::collections::HashMap::new(),
        pre_fn_seq: std::collections::HashMap::new(),
        pre_fn_map_vals: std::collections::HashMap::new(),
        pre_fn_elems: std::collections::HashMap::new(),
        enum_variant_sigs: std::collections::HashMap::new(),
        enum_variant_sigs_vn: std::collections::HashMap::new(),
        list_elem_enums: std::collections::HashSet::new(),
        list_elem_structs: std::collections::HashMap::new(),
        map_val_structs: std::collections::HashMap::new(),
        map_lit_vals: std::collections::HashMap::new(),
        map_uni_vals: std::collections::HashMap::new(),
        dyn_sig_syms: std::collections::HashMap::new(),
        map_val_enums: std::collections::HashSet::new(),
        list_elem_strs: std::collections::HashSet::new(),
        list_elem_f64s: std::collections::HashSet::new(),
        bool_syms: std::collections::HashSet::new(),
        tuple_tys: std::collections::HashMap::new(),
        seq_dyn_show: std::collections::HashSet::new(),
        fn_val_seqs: std::collections::HashMap::new(),
        fn_val_disp: std::collections::HashMap::new(),
        fn_val_srcs: std::collections::HashMap::new(),
        fn_ret_seq: std::collections::HashMap::new(),
        fn_ret_map_vals: std::collections::HashMap::new(),
        fn_ret_elems: std::collections::HashMap::new(),
        fn_val_kinds: std::collections::HashMap::new(),
        lambda_param_kinds: std::collections::HashMap::new(),
        lambda_bodies: std::collections::HashMap::new(),
        cur_fn: None,
        cur_fn_params: Vec::new(),
        cur_fn_untyped_params: std::collections::HashSet::new(),
        var_types: std::collections::HashMap::new(),
        fn_rets: std::collections::HashMap::new(),
        fn_param_tys: std::collections::HashMap::new(),
        fn_untyped_idxs: std::collections::HashMap::new(),
        fn_ret_kinds: std::collections::HashMap::new(),
        char_syms: std::collections::HashSet::new(),
        int_syms: std::collections::HashSet::new(),
        coll_kinds: std::collections::HashMap::new(),
        local_scopes: Vec::new(),
        loop_val_stack: Vec::new(),
        flow_kinds: Vec::new(),
        impl_methods: std::collections::HashMap::new(),
        enum_types: std::collections::HashSet::new(),
        enum_variants: std::collections::HashMap::new(),
        enum_variant_tags: std::collections::HashMap::new(),
        builtin_variant_tags: std::collections::HashMap::new(),
        enum_syms: std::collections::HashSet::new(),
        range_syms: std::collections::HashSet::new(),
        fn_ret_enums: std::collections::HashSet::new(),
        fn_ret_bools: std::collections::HashSet::new(),
        optres_syms: std::collections::HashMap::new(),
        fn_ret_optres: std::collections::HashMap::new(),
        optres_payloads: std::collections::HashMap::new(),
        optres_err_payloads: std::collections::HashMap::new(),
        fn_ret_optres_pay: std::collections::HashMap::new(),
        scan_ret_optres: Vec::new(),
        scan_ret_enums: Vec::new(),
        scan_ret_bools: Vec::new(),
        scan_ret_containers: Vec::new(),
        pre_fn_container: std::collections::HashMap::new(),
        scan_ret_ctys: Vec::new(),
        pre_fn_ret_ty: std::collections::HashMap::new(),
        trait_defaults: std::collections::HashMap::new(),
        pending_lambdas: Vec::new(),
        pending_spec: None,
        closure_syms: std::collections::HashSet::new(),
        fn_defs: std::collections::HashSet::new(),
        async_fns: std::collections::HashSet::new(),
        task_syms: std::collections::HashSet::new(),
        task_ret_tys: std::collections::HashMap::new(),
        chan_syms: std::collections::HashSet::new(),
        seg_slot_chandyn: std::collections::HashSet::new(),
        seg_param_tys: std::collections::HashMap::new(),
        seg_ret_tys: std::collections::HashMap::new(),
        seg_slot_elems: std::collections::HashMap::new(),
        fn_ret_slot_elems: std::collections::HashMap::new(),
        enum_ctor_closures: std::collections::HashSet::new(),
        fn_ret_closures: std::collections::HashSet::new(),
        fn_throw_tys: std::collections::HashMap::new(),
        lambda_count: 0,
        lambda_emit_seq: 0,
        enum_tag_counter: 0,
        match_enum_subj: false,
        match_dyn_sig: None,
        try_stack: Vec::new(),
        next_try: 0,
        symbols: &syms,
        counter: 0,
        builtin_aliases: builtin_aliases.clone(),
    };
    emitter.emit(&program)
}
