//! HIR → LLVM IR 텍스트 코드 생성기 — `Emitter` 구조체와 그 전체
//! impl이 여기 있다(가장 큰 모듈). 함수/제어문/표현식/클로저/async를
//! LLVM IR 문자열로 방출하며, 런타임 호출이 필요하면 `uses_rt`를
//! 세워 `runtime` 모듈의 헬퍼 블록을 함께 방출한다.
//!
//! ## 내부 구조 안내 (impl 메서드 그룹)
//!
//! - **블록/emit 프리미티브** — `fresh`/`fresh_label`/`start_block`/
//!   `emit`/`emit_term`/`current`: SSA 임시변수·라벨 채번과 현재
//!   블록에 IR 라인을 쌓는 기본기.
//! - **함수 방출** — `emit_program_inner`(모듈 조립), `emit_function`/
//!   `render_function_tail`(시그니처·본문·epilogue), `emit_lambda_function`
//!   (클로저 합성 함수).
//! - **문/제어 흐름** — `emit_block`/`emit_stmt`/`emit_for`/
//!   `emit_for_collect`/`compile_match`/`emit_pattern_test`/
//!   `emit_lit_eq`/`bind_pattern`.
//! - **표현식** — `compile_expr` 디스패치 아래 `compile_literal`/
//!   `compile_binary`/`compile_unary`/`compile_logical`/`compile_call`/
//!   `compile_method`/`compile_lambda`/`compile_map_literal`/
//!   `compile_seq_literal`/`compile_struct_literal`/
//!   `compile_enum_construct`/`compile_try`/`compile_range_expr`.
//! - **인덱싱/대입** — `compile_index_key`/`compile_target_slot`/
//!   `compile_target_box`/`compile_index_store`/`compile_index_arith`.
//! - **호출** — `call_user_fn`/`emit_closure_call`/`emit_indirect_call`/
//!   `emit_argbuf_call`/`emit_argbuf_ret`/`pack_argbuf`.
//! - **async** — `emit_task_new`/`emit_co_await`/`emit_co_suspend`/
//!   `emit_co_spawn`/`emit_co_is_done`/`emit_co_select`/`emit_co_cancel`/
//!   `emit_co_istask`/`emit_exc_check`/`ensure_bail`.
//! - **빌트인** — `emit_builtin_*` 일련(len/abs/minmax/bool/range/
//!   sqrtpow/push/pop/get/contains/reverse/split/sort/convert/str/
//!   join/hof)과 `emit_hof_map`/`emit_hof_filter`/`emit_hof_reduce`,
//!   `emit_native`(print/println), `emit_rt_call`.
//! - **타입 변환/박싱** — `vt_of`/`coerce`/`box_value`/`clone_box`/
//!   `vt_to_i64`/`i64_to_f64`/`emit_to_i1`/`str_ptr`.
//!
//! ⚠️ 이 impl은 원래 단일 파일의 일부였으며, `runtime`/`types`/`util`/
//! `native` 모듈로 분리됐다. 새 메서드를 추가할 때는 위 그룹 중
//! 알맞은 위치에 두고, 런타임 헬퍼가 필요하면 `runtime.rs`에 IR을
//! 추가한 뒤 `uses_rt`를 세우는 것을 잊지 말 것.

use co_hir::{
    BinOp as HBinOp, Block as HBlock, Expression as HExpr, Function as HFunction, Literal,
    MatchArm, Pattern as HPattern, Program as HProgram, Statement as HStmt, UnOp as HUnOp,
};
use co_symbol::SymbolTable;
use co_type::TypeId;

use crate::api::program_uses_try;
use crate::native::{native_builtin, NativeFn};
use crate::runtime::{runtime_text, ASYNC_RT, WASM_HELPERS};
use crate::types::{
    Block, ClosureCaptureInfo, ClosureInfo, IrValue, LoopCtx, PendingLambda, Slot, VTy,
};
use crate::util::{closure_struct_type, escape_bytes, escape_ident, format_float, CLOSURE_MAGIC};
use crate::Result;
use crate::{LlvmError, TargetTriple};

const ENTRY_NAMES: [&str; 3] = ["main", "메인", "メ인"];

/// 스코프 스냅샷 — scope_snapshot/scope_restore가 다루는 6개 맵의 튜플.
/// try-finally의 FinallyCtx도 같은 상태를 보관해 finally 블록이 try
/// 진입 시점의 스코프에서 이름을 해석하게 한다.
type ScopeSnap = (
    std::collections::HashMap<co_symbol::SymbolId, Slot>,
    std::collections::HashMap<co_symbol::SymbolId, u32>,
    std::collections::HashMap<co_symbol::SymbolId, co_symbol::SymbolId>,
    std::collections::HashMap<co_symbol::SymbolId, co_symbol::SymbolId>,
    std::collections::HashMap<co_symbol::SymbolId, co_symbol::SymbolId>,
    std::collections::HashMap<co_symbol::SymbolId, u32>,
);

/// 열린 try-finally의 컴파일타임 컨텍스트. return/break/continue가
/// 이 블록을 트램펄린으로 인라인 실행한다(바이트코드 TryCtx와 동일 역할).
struct FinallyCtx {
    /// finally 블록 — AST를 복제해 출구 지점마다 다시 방출한다.
    finally: HBlock,
    /// try 진입 시점의 스코프 스냅샷.
    snap: ScopeSnap,
    /// 이 try의 핸들러 push 전 try_handlers 깊이 — finally 안의 throw가
    /// 자기 try가 아니라 바깥 핸들러로 가도록 절단 기준.
    handler_depth: usize,
}

pub struct Emitter<'a> {
    symbols: &'a SymbolTable,
    /// 타입 테이블 — named TypeId → 타입명 심볼 해석용(구조체 반환
    /// 추적). emit_program_for는 None을 넘겨 기존 동작을 유지한다.
    types_table: Option<&'a co_type::TypeTable>,
    /// Target machine for this emission.
    triple: TargetTriple,
    /// user function name (resolved string) -> mangled LLVM name
    funcs: std::collections::HashMap<String, String>,
    /// per-function local slots: symbol id -> slot
    locals: std::collections::HashMap<co_symbol::SymbolId, Slot>,
    blocks: Vec<Block>,
    loop_stack: Vec<LoopCtx>,
    tmp: u32,
    str_idx: u32,
    block_idx: u32,
    /// string global definitions collected across the program
    str_globals: Vec<String>,
    /// function definitions
    fn_defs: Vec<String>,
    entry_name: Option<String>,
    /// function name -> param LLVM types (for call-site coercion)
    fn_params: std::collections::HashMap<String, Vec<VTy>>,
    /// boxed-return 함수 집합 — 반환 타입이 INT64/ERROR/NEVER가 아닌
    /// 함수는 `ret i64` 채널에 %co.value 박스의 ptrtoint을 돌려준다
    /// (argbuf 규약과 동일 표현). 호출부는 inttoptr로 VTy::Value 복원.
    /// Bool/Float/Char/String/컬렉션/Unit 반환의 타입 붕괴(bool→1,
    /// float→절단 int, char→코드포인트, string→컴파일 오류)를 해소한다.
    fn_ret_boxed: std::collections::HashSet<String>,
    /// 함수/impl 메서드의 선언 반환 TypeId — `let q = f()`의 구조체
    /// 타입 추적(미해석 메서드 호출 해석)에 사용한다.
    fn_ret_ty: std::collections::HashMap<String, TypeId>,
    /// const/static 전역의 값 표현식 — Var 미해석 시 사용 지점에서
    /// 인라인 컴파일한다. 순환 참조(`const A = B; const B = A`)는
    /// global_active 가드로 명시 오류. 인터프리터는 전역을 선언
    /// 순서대로 평가하므로 global_ord/global_floor로 순방향 참조를
    /// 차단한다(`const A = B`가 뒤의 B를 못 보는 의미론과 동일).
    global_values: std::collections::HashMap<co_symbol::SymbolId, (usize, HExpr)>,
    global_ord: std::collections::HashMap<co_symbol::SymbolId, usize>,
    global_floor: usize,
    global_active: std::collections::HashSet<co_symbol::SymbolId>,
    /// 가변 전역 저장소 — const/static 모두 인터프리터/VM에서 대입
    /// 가능하므로 값 있는 전역은 전부 스토리지 backed로 방출한다.
    /// (SymbolId → (ord, llvm global 이름, 저장 타입))
    mutable_globals: std::collections::HashMap<co_symbol::SymbolId, (usize, String, VTy)>,
    /// 전역 초기화 함수에 방출할 (name, ord, init expr) 순서 목록.
    global_init_exprs: Vec<(co_symbol::SymbolId, usize, HExpr)>,
    /// builtin/native 이름의 bare 대입(`len = 5`)으로 런타임에 생성된
    /// 섀도 전역의 llvm global 이름 목록 — 초기화 순서가 없으므로
    /// global_init_exprs와 분리해 zeroinitializer로만 선언한다.
    shadow_globals: Vec<String>,
    /// shadow_globals의 gi 집합 — Var 로드의 초기화 순서 가드
    /// (gi_active/gi_idx)를 우회하기 위해 사용한다.
    shadow_gis: std::collections::HashSet<usize>,
    /// 섀도 전역 이름 → 폴백 builtin의 canonical 이름 — 미대입(null)
    /// 상태의 섀도를 읽을 때 emit_builtin_value thunk로 대체하는 데 쓴다.
    shadow_canon: std::collections::HashMap<co_symbol::SymbolId, String>,
    /// 전역 초기화 진행 중인 ord — 초기화 중인 전역 이후 참조 차단
    /// (인터프리터의 선언 순서 평가와 동일한 순방향 참조 금지).
    global_init_active: Option<usize>,
    /// 현재 emit 중인 함수가 boxed-return 규약인지.
    cur_fn_boxed_ret: bool,
    /// 런타임 헬퍼(박싱/컬렉션)를 하나라도 썼는지 — 헤더에 RT 블록을
    /// 넣을지 결정한다. 안 쓴 프로그램의 IR을 오염시키지 않기 위함.
    uses_rt: bool,
    /// 프로그램에 try/throw가 있는지 — 프리스캔으로 확정하며, 예외 전역
    /// 상태와 호출 후 전파 체크를 게이트한다(쓰지 않는 프로그램의 IR 보호).
    uses_try: bool,
    /// 현재 함수 내 활성 try 핸들러 레이블 스택(안쪽이 마지막).
    try_handlers: Vec<String>,
    /// 열린 try-finally 컨텍스트 — return/break/continue 같은 비예외
    /// 급격한 종료가 finally 블록을 트램펄린으로 인라인 실행한다.
    finally_stack: Vec<FinallyCtx>,
    /// 현재 함수의 전파용 탈출 블록 — 핸들러 없이 예외가 세팅된 채로
    /// 돌아오면 즉시 `ret i64 0`으로 상위로 전파한다.
    fn_bail: Option<String>,
    /// bail 블록이 void 함수(co:init_globals) 안에 있을 때 true —
    /// 상위 프레임이 없으므로 `ret i64 0` 대신 예외 페이로드로
    /// co:die를 호출해 즉시 종료한다.
    bail_is_void: bool,
    /// 프로그램 내 클로저 정보 — 합성 함수 `@"co:lambda.N"`과 객체
    /// 레이아웃 `{ ptr fn, <captures...> }`을 기록한다.
    closures: Vec<ClosureInfo>,
    /// 합성 람다 함수 방출 대기열 — `emit_function` 종료 후 drain.
    pending_lambdas: Vec<PendingLambda>,
    /// 네임드 함수를 값으로 사용할 때 필요한 thunk 함수 목록 —
    /// `let f = add1` / `apply(add1, x)` 경로. 각 원소는 funcs 키.
    fn_thunks: Vec<String>,
    /// async fn을 값으로 사용할 때 필요한 taskmaker thunk 목록 —
    /// `let f = work` 경로. thunk 본문은 호출 시 co:task_new로 태스크를
    /// 만들어 반환한다(interp/VM의 async fn 값 = 호출 시 태스크 생성).
    async_thunks: Vec<String>,
    /// Or 패턴 바인딩의 대안 간 공유 슬롯 스택 — 각 프레임은
    /// 바인딩명→(alloca, VTy). 중첩 Or는 프레임을 push/pop한다.
    or_bindings: Vec<std::collections::HashMap<co_symbol::SymbolId, (String, VTy)>>,
    /// 현재 함수/람다/전역초기화 본문에서 대입 대상이 되는 바인딩
    /// 심볼 — interp/VM의 동적 타입 의미론(`let x = 1; x = "s"` 허용)을
    /// 재현하기 위해 이 심볼들의 슬롯은 정적 스칼라 타입 대신
    /// VTy::Value 박스로 할당한다. 타입 고정 슬롯은 coerce 실패
    /// (컴파일 오류) 또는 묵시적 절단(fptosi 등)을 일으켜 발산했다.
    dyn_syms: std::collections::HashSet<co_symbol::SymbolId>,
    /// 방출 완료된 enum-생성자 HOF shim(`co:cshim.N`)의 want_arity 집합 —
    /// hof_prologue의 태그8 콜백 정규화가 사용한다.
    ctor_shims: std::collections::HashSet<i64>,
    /// 빌트인 이름의 값 참조(`let f = char`, `[1,2].map(len)`)를
    /// 위한 thunk 대기열 — 각 원소는 (canonical builtin 이름, 인자 수).
    /// interp BuiltinFunction/VM builtin 값 parity.
    builtin_thunks: Vec<(String, usize)>,
    /// thunk fnptr → display 문자열 쌍 — emit_fn_value/emit_builtin_value가
    /// 신규 thunk를 큐잉할 때 기록한다. emit_fn_thunks/emit_builtin_thunks가
    /// 대기열을 take()로 비우므로 display 헬퍼 생성 시점엔 여기만 남는다.
    closure_display_pairs: Vec<(String, String)>,
    /// 지역 변수 → 클로저 인덱스 — `f(args)` 형태의 간접 호출 해석용.
    /// 클로저가 인자/반환값으로 흐르면 추적이 끊긴다(문서화된 한계).
    local_closures: std::collections::HashMap<co_symbol::SymbolId, u32>,
    /// ByRef 캡처로 힙 셀로 승격된 지역 — 재캡처 시 셀을 재사용해
    /// 여러 클로저/원본이 같은 셀을 공유하게 한다. 값은 셀 alloca의
    /// SSA 이름 — 같은 SymbolId의 블록 섀도 바인딩이 locals를 덮어써도
    /// "현재 슬롯이 진짜 셀인지"를 구분하는 데 쓴다.
    heap_cells: std::collections::HashMap<co_symbol::SymbolId, String>,
    /// 본문 alloca 지연 버퍼 — 루프 안 alloca는 반복마다 스택을 소비해
    /// 긴 루프에서 스택 오버플로가 나므로 entry 블록으로 모아 한 번만
    /// 할당한다. render_function_tail이 entry_alloca_pos 위치에 삽입.
    deferred_allocas: Vec<String>,
    /// deferred_allocas를 삽입할 entry 블록 내 위치 — 프롤로그 직후.
    entry_alloca_pos: Option<usize>,
    /// 지역 변수 → 구조체 타입 이름 심볼 — `let p = Point{..}` 바인딩을
    /// 추적해 미해석 메서드 호출의 impl을 이름으로 찾는다(HIR type_id가
    /// ERROR_TY라 desugar 해석이 동작하지 않는 현실 경로의 보완).
    local_types: std::collections::HashMap<co_symbol::SymbolId, co_symbol::SymbolId>,
    /// 지역 변수 → 컬렉션 원소의 구조체 타입 이름 심볼 — `let ps =
    /// [Point{..}]` / `for p in ps` 경로에서 순회 변수의 메서드 impl을
    /// 해석하기 위한 병렬 추적(local_types와 동일 수명).
    local_elem_types: std::collections::HashMap<co_symbol::SymbolId, co_symbol::SymbolId>,
    /// Option/Result 페이로드의 구조체 타입명 심볼 — `let o = Some(P{..})`의
    /// o에 대해 Some(p) 패턴의 p가 impl 메서드를 이름으로 해석하게 한다.
    local_payload_types: std::collections::HashMap<co_symbol::SymbolId, co_symbol::SymbolId>,
    /// 전역(const/static) 변수 → 선언 TypeId — `static c: Counter`의
    /// `c.m()` 메서드 impl 해석용. 지역 맵과 달리 함수 간 유지되며
    /// 조회 시 지역 매핑이 없을 때만 폴백한다(섀도잉 우선순위 동일).
    global_type_ids: std::collections::HashMap<co_symbol::SymbolId, TypeId>,
    /// 현재 렉시컬 스코프 깊이 — scope_snapshot/restore와 연동.
    /// `let` 재선언의 슬롯 재사용 판정에 사용한다.
    scope_depth: u32,
    /// let 바인딩의 스코프 깊이 — 같은 깊이의 재선언만 alloca를
    /// 재사용해 인터프리터 env 재바인딩(클로저가 최신 값을 봄)과
    /// 동일 의미론을 만든다. 블록 섀도잉은 새 alloca.
    local_let_depths: std::collections::HashMap<co_symbol::SymbolId, u32>,
    /// 프로그램의 impl 테이블 — 메서드 호출의 (impl_index, method_index)
    /// 해석에 사용한다.
    impls: Vec<co_hir::ImplDef>,
    /// (enum 타입명 심볼, 변형 심볼) → 선언 필드 수 — EnumConstruct의
    /// 인자 수 검증에 사용한다(인터프리터/VM의 arity 오류와 동일).
    enum_arity: std::collections::HashMap<(co_symbol::SymbolId, co_symbol::SymbolId), usize>,
    /// 선언된 enum 타입명 집합 — EnumConstruct가 미선언 변형(`E::C`)을
    /// 만나면 런타임 오류로 보내기 위한 판별에 사용한다(인터프리터/VM은
    /// enum 디스크립터 맵의 키 조회 실패로 런타임 오류를 낸다).
    enum_types: std::collections::HashSet<co_symbol::SymbolId>,
    /// (enum 타입명 심볼, 변형 심볼) → 필드 TypeId 목록 — match 패턴
    /// 바인딩의 local_types 시드에 사용한다(`Expr::Add(a, b)`의 a/b가
    /// `a.eval()` 같은 impl 메서드 호출을 이름으로 해석하게 한다).
    enum_fields: std::collections::HashMap<(co_symbol::SymbolId, co_symbol::SymbolId), Vec<TypeId>>,
    /// (struct 타입명 심볼, 필드 심볼) → 필드 TypeId — `o.inner.m()`처럼
    /// 필드 접근 수신자의 impl 메서드 해석(expr_type_name_sym Field 경로)에
    /// 사용한다. StructDef.fields의 선언 타입 어노테이션에서 온다.
    struct_fields: std::collections::HashMap<(co_symbol::SymbolId, co_symbol::SymbolId), TypeId>,
    /// async fn 이름 집합 — 호출 시 태스크 생성으로 lowering된다.
    async_fns: std::collections::HashSet<String>,
    /// 프로그램에 async/await가 있는지 — 태스크 런타임 IR 주입 게이트.
    uses_async: bool,
    /// 현재 emit 중인 함수가 argbuf 규약(async fn/세그먼트)인지.
    argbuf_mode: bool,
    /// 현지화 빌트인 별칭 — 소스 이름 → canonical builtin 이름
    /// (UDL profile.natural.functions에서 cli가 주입).
    builtin_aliases: std::collections::HashMap<String, String>,
}

impl<'a> Emitter<'a> {
    pub(crate) fn new(symbols: &'a SymbolTable, triple: TargetTriple) -> Self {
        Self::with_types(symbols, triple, None)
    }

    pub(crate) fn with_types(
        symbols: &'a SymbolTable,
        triple: TargetTriple,
        types_table: Option<&'a co_type::TypeTable>,
    ) -> Self {
        Self {
            symbols,
            types_table,
            triple,
            funcs: std::collections::HashMap::new(),
            locals: std::collections::HashMap::new(),
            blocks: Vec::new(),
            loop_stack: Vec::new(),
            deferred_allocas: Vec::new(),
            entry_alloca_pos: None,
            tmp: 0,
            str_idx: 0,
            block_idx: 0,
            str_globals: Vec::new(),
            fn_defs: Vec::new(),
            entry_name: None,
            fn_params: std::collections::HashMap::new(),
            fn_ret_boxed: std::collections::HashSet::new(),
            fn_ret_ty: std::collections::HashMap::new(),
            global_values: std::collections::HashMap::new(),
            global_ord: std::collections::HashMap::new(),
            global_floor: usize::MAX,
            global_active: std::collections::HashSet::new(),
            mutable_globals: std::collections::HashMap::new(),
            global_init_exprs: Vec::new(),
            shadow_globals: Vec::new(),
            shadow_gis: std::collections::HashSet::new(),
            shadow_canon: std::collections::HashMap::new(),
            global_init_active: None,
            enum_arity: std::collections::HashMap::new(),
            enum_types: std::collections::HashSet::new(),
            enum_fields: std::collections::HashMap::new(),
            struct_fields: std::collections::HashMap::new(),
            cur_fn_boxed_ret: false,
            uses_rt: false,
            uses_try: false,
            try_handlers: Vec::new(),
            finally_stack: Vec::new(),
            fn_bail: None,
            bail_is_void: false,
            closures: Vec::new(),
            pending_lambdas: Vec::new(),
            fn_thunks: Vec::new(),
            async_thunks: Vec::new(),
            or_bindings: Vec::new(),
            dyn_syms: std::collections::HashSet::new(),
            ctor_shims: std::collections::HashSet::new(),
            builtin_thunks: Vec::new(),
            closure_display_pairs: Vec::new(),
            local_closures: std::collections::HashMap::new(),
            heap_cells: std::collections::HashMap::new(),
            local_types: std::collections::HashMap::new(),
            local_elem_types: std::collections::HashMap::new(),
            local_payload_types: std::collections::HashMap::new(),
            global_type_ids: std::collections::HashMap::new(),
            scope_depth: 0,
            local_let_depths: std::collections::HashMap::new(),
            impls: Vec::new(),
            async_fns: std::collections::HashSet::new(),
            uses_async: false,
            argbuf_mode: false,
            builtin_aliases: std::collections::HashMap::new(),
        }
    }

    /// UDL 프로파일의 현지화 빌트인 별칭(정렬→sort 등)을 주입한다.
    /// compile_call의 builtin 디스패치가 canonical 이름으로 해석할 때 사용.
    pub(crate) fn set_builtin_aliases(
        &mut self,
        aliases: std::collections::HashMap<String, String>,
    ) {
        self.builtin_aliases = aliases;
    }

    /// builtin 디스패치용 canonical 이름 — 별칭이 있으면 치환, 없으면 원본.
    fn canonical_builtin_name<'b>(&'b self, name: &'b str) -> &'b str {
        self.builtin_aliases
            .get(name)
            .map(String::as_str)
            .unwrap_or(name)
    }

    /// WASI-flavored output (fd_write helpers, `_start` entry)?
    fn is_wasm(&self) -> bool {
        matches!(self.triple, TargetTriple::Wasm32)
    }

    /// Windows CRT 타깃 여부 — UCRT 텍스트 모드 변환(_setmode)을
    /// 적용할지 결정한다. Host는 컴파일러 실행 호스트 OS를 따르고,
    /// 명시 triple은 문자열의 windows 여부로 판별한다.
    fn is_windows_target(&self) -> bool {
        match &self.triple {
            TargetTriple::Host => cfg!(windows),
            TargetTriple::Wasm32 => false,
            TargetTriple::Custom(s) => s.contains("windows"),
            _ => true,
        }
    }

    /// 보수적 GC 지원 여부 — x86_64 네이티브만 스택/레지스터 스캔이
    /// 가능하다(docs/gc-design.md §5). 그 외 타깃은 threshold=MAX로
    /// 사실상 비활성(종전 무제한 누수와 동일).
    fn gc_x86_64(&self) -> bool {
        if self.is_wasm() {
            return false;
        }
        let t = match &self.triple {
            TargetTriple::Host => TargetTriple::detected_host(),
            TargetTriple::Custom(s) => s.as_str(),
            other => other.triple().unwrap_or(""),
        };
        t.starts_with("x86_64")
    }

    fn fresh(&mut self) -> String {
        self.tmp += 1;
        format!("%t{}", self.tmp)
    }

    fn fresh_label(&mut self, prefix: &str) -> String {
        self.block_idx += 1;
        format!("{}.{}", prefix, self.block_idx)
    }

    fn start_block(&mut self, label: String) {
        self.blocks.push(Block {
            label,
            lines: Vec::new(),
            terminated: false,
        });
    }

    fn current(&mut self) -> &mut Block {
        self.blocks.last_mut().expect("no current block")
    }

    /// 종료된 블록에 지시를 추가하기 전에 새 데드 블록을 연다 —
    /// `throw`/`return` 이후의 도달 불가 코드가 terminator 뒤에
    /// 이어지는 invalid IR을 막는다. 데드 블록도 미종료 상태로 시작해
    /// 후속 방출이 계속 쌓인다(기존 동작과 동일, 블록 경계만 추가).
    fn ensure_open(&mut self) {
        if self.blocks.last().map(|b| b.terminated).unwrap_or(false) {
            let l = self.fresh_label("dead");
            self.start_block(l);
        }
    }

    fn emit(&mut self, line: impl Into<String>) {
        self.ensure_open();
        self.current().lines.push(line.into());
    }

    fn emit_term(&mut self, line: impl Into<String>) {
        self.ensure_open();
        let b = self.current();
        b.lines.push(line.into());
        b.terminated = true;
    }

    /// 본문 alloca를 지연 버퍼에 기록한다 — entry 블록이 지배하는 모든
    /// 블록에서 한 번만 실행되도록 render_function_tail이 entry의
    /// 프롤로그 직후에 삽입한다. 파라미터/캡처 프롤로그 alloca는
    /// entry 블록에 직접 방출하는 기존 경로를 유지한다(삽입 위치보다
    /// 앞서므로 지연 불가).
    fn emit_alloca(&mut self, reg: &str, ty: &str) {
        self.deferred_allocas
            .push(format!("  {} = alloca {}", reg, ty));
        // wasm GC — 포인터성 슬롯은 주소를 co:gc.pinned에 escape시켜
        // mem2reg 승격을 막는다. 승격되면 값이 wasm 로컬(선형 메모리
        // 밖)로 올라가 [0,heap_lo) 루트 스캔에서 빠진다.
        if self.is_wasm() && matches!(ty, "ptr" | "i64" | "i32") {
            self.deferred_allocas
                .push(format!("  store ptr {}, ptr @\"co:gc.pinned\"", reg));
        }
    }

    /// alloca를 직접 emit하는 경로(파라미터/캡처 프롤로그)용 pin —
    /// emit_alloca와 동일 규칙을 지연 삽입이 아닌 즉시 위치에 적용한다.
    fn emit_pin_if_gc(&mut self, alloca: &str, ir_ty: &str) {
        if self.is_wasm() && matches!(ir_ty, "ptr" | "i64" | "i32") {
            self.emit(format!("  store ptr {}, ptr @\"co:gc.pinned\"", alloca));
        }
    }

    fn terminated(&self) -> bool {
        self.blocks.last().map(|b| b.terminated).unwrap_or(true)
    }

    fn mangle_fn(name: &str) -> String {
        // `co:u.` 접두 — 런타임 헬퍼(`co:len`, `co:get`, `co:raise` …)와
        // 사용자가 만든 동명 함수(`fn len`)가 심볼 충돌로 invalid
        // redefinition을 내지 않게 한다. 모든 참조는 funcs 맵 경유라
        // 접두 변경만으로 일관된다.
        format!("@\"co:u.{}\"", escape_ident(name))
    }

    fn intern_str(&mut self, s: &str) -> String {
        let bytes = escape_bytes(s);
        let label = format!("@\"str.{}\"", self.str_idx);
        self.str_idx += 1;
        let len = s.len() + 1; // NUL terminator
        self.str_globals.push(format!(
            "{} = private unnamed_addr constant [{} x i8] c\"{}\\00\"",
            label, len, bytes
        ));
        label
    }

    // ---------- program ----------

    /// 파라미터가 `self`인지 판정 — async desugar의 Discard 슬롯은
    /// intern되지 않은 sentinel SymbolId(u32::MAX-1-i)를 쓰므로
    /// intern 범위 밖이면 resolve 없이 false를 반환한다.
    fn param_is_self(&self, name: co_symbol::SymbolId) -> bool {
        (name.0 as usize) < self.symbols.len() && self.symbols.resolve(name) == "self"
    }

    pub(crate) fn emit_program_inner(&mut self, hir: &HProgram) -> Result<String> {
        // 프리스캔 — try/throw 사용 여부로 예외 전역·전파 체크를 게이트한다.
        self.uses_try = program_uses_try(hir);
        self.impls = hir.impls.clone();
        // enum 변형 arity 테이블 — EnumConstruct 인자 수 검증용.
        for e in &hir.enums {
            self.enum_types.insert(e.name);
            for v in &e.variants {
                self.enum_arity.insert((e.name, v.name), v.fields.len());
                self.enum_fields
                    .insert((e.name, v.name), v.fields.iter().map(|(_, t)| *t).collect());
            }
        }
        // struct 필드 타입 테이블 — `o.inner.m()` 수신자 타입 해석용.
        for s in &hir.structs {
            for f in &s.fields {
                self.struct_fields.insert((s.name, f.name), f.type_id);
            }
        }
        // Build function table and find entry.
        for f in &hir.functions {
            let name = self.symbols.resolve(f.name).to_string();
            if std::env::var("CO_LLVM_DEBUG").is_ok() {
                eprintln!("[llvm-debug] hir function: {:?}", name);
            }

            if self
                .funcs
                .insert(name.clone(), Self::mangle_fn(&name))
                .is_some()
            {
                return Err(LlvmError::Unsupported(format!(
                    "duplicate function '{}'",
                    name
                )));
            }
            if ENTRY_NAMES.contains(&name.as_str()) {
                self.entry_name.get_or_insert(name.clone());
            }
            let mut pts = Vec::new();
            // argbuf 규약(async fn/세그먼트)의 미주석 파라미터는 Value
            // 박스로 받는다 — raw i64 슬롯은 포인터 비트만 보존해
            // 컬렉션 파라미터가 "indexing a non-collection"으로 죽던
            // 것을 해소(스칼라 사용은 coerce 언박스가 처리).
            // emit_function과 동일하게 본문 대입 대상 파라미터도 Value.
            let f_dyn = {
                let mut s = std::collections::HashSet::new();
                hir_assigned_syms_block(&f.body, &mut s);
                s
            };
            for p in &f.params {
                // emit_function과 동일 규칙 — `self`는 박스 Value.
                // 미주석(ERROR) 파라미터도 Value 박스 — raw i64 슬롯은
                // 포인터 비트만 보존해 컬렉션/문자열/생성자 파라미터가
                // 죽는다(interp/VM은 타입 구분 없이 값 전달).
                pts.push(
                    if self.param_is_self(p.name)
                        || p.type_id == TypeId::ERROR
                        || f_dyn.contains(&p.name)
                    {
                        VTy::Value
                    } else {
                        self.vt_of(p.type_id)?
                    },
                );
            }
            self.fn_params.insert(name.clone(), pts);
            self.fn_ret_ty.insert(name.clone(), f.return_type);
            if Self::needs_boxed_ret(f.return_type) || Self::body_falls_through_to_unit(&f.body) {
                self.fn_ret_boxed.insert(name.clone());
            }
            // async fn은 태스크로 생성되고, `__co_async_*` 세그먼트는
            // argbuf 규약으로 호출된다 — 둘 다 태스크 런타임이 필요하다.
            if f.is_async {
                self.async_fns.insert(name.clone());
                self.uses_async = true;
                // 태스크 런타임이 co:alloc/%co.value를 쓰므로 RT 블록 필수.
                self.uses_rt = true;
            }
            if name.starts_with("__co_async_") {
                self.uses_async = true;
                self.uses_rt = true;
            }
        }
        if self.entry_name.is_none() {
            return Err(LlvmError::Unsupported(
                "no entry point (main/메인/メイン)".into(),
            ));
        }
        // const/static 전역 — 값 표현식을 사용 지점에서 인라인한다
        // (Var 컴파일의 global_values 폴백). 값 없는 선언이나
        // 지역과 이름이 겹치는 경우는 기존 오류 경로를 유지한다.
        for (gi, g) in hir.globals.iter().enumerate() {
            self.global_ord.insert(g.name, gi);
            // 전역 타입 등록 — `static c: Counter`의 `c.m()` impl 해석용.
            // ERROR 타입은 이름 해석 불가라 등록하지 않는다.
            if g.type_id != TypeId::ERROR {
                self.global_type_ids.insert(g.name, g.type_id);
            }
            if let Some(v) = &g.value {
                self.global_values.insert(g.name, (gi, v.clone()));
                // 가변 전역 저장소 — const/static 모두 대입 가능하므로
                // 값 있는 전역은 전부 스토리지 backed로 방출한다.
                // 슬롯은 항상 Value 박스 — interp/VM은 선언 타입을
                // 강제하지 않는 동적 의미론이라 `static X: Int = "s"`나
                // `X = 2.5` 재할당이 허용된다. 정적 타입 슬롯은
                // coerce 실패(컴파일 오류) 또는 fptosi 같은 묵시적
                // 절단으로 값을 바꿔 발산했다(선언 타입은 어노테이션
                // 힌트일 뿐 저장 표현을 결정하지 않는다).
                let gty = VTy::Value;
                self.mutable_globals
                    .insert(g.name, (gi, format!("@\"co:g{}\"", gi), gty));
                self.global_init_exprs.push((g.name, gi, v.clone()));
            }
        }

        // impl 메서드 — `__co_impl_{i}_{j}` 합성 이름으로 등록한다.
        // 호출 측은 desugar의 resolved_impl이 (impl_index, method_index)를
        // 직접 가리키므로 이름 충돌이 없다. 수신자 `self`는 첫 파라미터다
        // (bytecode의 `Type::method` + receiver-first 규약과 동일).
        let mut method_fns: Vec<(String, &HFunction, Option<co_symbol::SymbolId>)> = Vec::new();
        for (ii, imp) in hir.impls.iter().enumerate() {
            // impl 대상 타입의 이름 심볼 — `self` 파라미터 타입 시드용.
            // HIR lower의 의사 TypeId 규약: TypeId(900_000 + type_name_sym).
            let self_ty =
                (imp.target.0 >= 900_000).then(|| co_symbol::SymbolId(imp.target.0 - 900_000));
            for (mi, m) in imp.methods.iter().enumerate() {
                let key = format!("__co_impl_{}_{}", ii, mi);
                if self
                    .funcs
                    .insert(key.clone(), Self::mangle_fn(&key))
                    .is_some()
                {
                    return Err(LlvmError::Unsupported(format!(
                        "duplicate method '{}'",
                        key
                    )));
                }
                let mut pts = Vec::new();
                // emit_function과 동일 규칙 — 본문 대입 대상 파라미터는
                // Value 박스(interp/VM 동적 대입 parity).
                let m_dyn = {
                    let mut s = std::collections::HashSet::new();
                    hir_assigned_syms_block(&m.body, &mut s);
                    s
                };
                for p in &m.params {
                    // `self` 파라미터는 타입 주석이 없어 ERROR_TY지만
                    // 실제로는 박스된 구조체 Value(ptr)다. 미주석
                    // 파라미터도 Value 박스 — 등록부(일반 함수)와
                    // 동일 규칙.
                    let vt = if self.param_is_self(p.name)
                        || p.type_id == TypeId::ERROR
                        || m_dyn.contains(&p.name)
                    {
                        VTy::Value
                    } else {
                        self.vt_of(p.type_id)?
                    };
                    pts.push(vt);
                }
                self.fn_params.insert(key.clone(), pts);
                self.fn_ret_ty.insert(key.clone(), m.return_type);
                if Self::needs_boxed_ret(m.return_type) || Self::body_falls_through_to_unit(&m.body)
                {
                    self.fn_ret_boxed.insert(key.clone());
                }
                method_fns.push((key, m, self_ty));
            }
        }

        for f in &hir.functions {
            let src = self.emit_function(f, None, None)?;
            self.fn_defs.push(src);
            // 함수 안에서 발견된 람다 합성 함수들을 큐 순서대로 방출 —
            // 합성 함수 안의 중첩 람다는 drain 루프가 이어서 처리한다.
            while !self.pending_lambdas.is_empty() {
                let pl = self.pending_lambdas.remove(0);
                let src = self.emit_lambda_function(&pl)?;
                self.fn_defs.push(src);
            }
        }
        for (key, m, self_ty) in method_fns {
            let src = self.emit_function(m, Some(&key), self_ty)?;
            self.fn_defs.push(src);
            while !self.pending_lambdas.is_empty() {
                let pl = self.pending_lambdas.remove(0);
                let src = self.emit_lambda_function(&pl)?;
                self.fn_defs.push(src);
            }
        }
        // 전역 초기화 함수 — 가변 전역 스토리지(@co:gN)를 채운다.
        // 엔트리 래퍼가 main 호출 전에 실행한다.
        // thunk 방출보다 먼저 컴파일해야 한다 — init 식 안의 fn/builtin
        // 값 참조가 co:thunk.N/bthunk.N을 큐잉하는데, emit_*_thunks는
        // mem::take으로 큐를 비우므로 나중에 방출하면 인덱스가 0부터
        // 재시작해 이미 방출된 thunk와 라벨이 충돌한다(전역 fn 값이
        // 엉뚱한 함수로 디스패치되거나 미정의 라벨이 된다).
        for src in self.emit_global_init()? {
            self.fn_defs.push(src);
        }
        // 네임드 함수 값 thunk — 모든 함수/람다/전역 초기화 방출 후 남은
        // 대기열을 방출한다(thunk 본문은 raw IR이라 재귀적으로 새 thunk를
        // 만들지 않음).
        self.emit_fn_thunks()?;
        // async fn 값 thunk — taskmaker 본문은 raw IR이라 fn thunk와
        // 독립 방출한다(athunk는 fn_thunks를 참조하지 않음).
        self.emit_async_thunks()?;
        // 빌트인 함수 값 thunk — `let f = char`/`map(len)` 경로.
        self.emit_builtin_thunks()?;
        // 위 thunk 본문/전역 초기화 람다가 새 builtin/async thunk를
        // 큐잉했을 수 있다 — 한 번 더 방출해 누락을 막는다.
        self.emit_builtin_thunks()?;
        self.emit_async_thunks()?;

        // Entry wrapper — async main은 태스크로 생성해 await한다
        // (argbuf 규약 `i64 fn(i64)`이라 직접 call 규약과 다르다).
        let entry = self.entry_name.clone().unwrap();
        let entry_ir = Self::mangle_fn(&entry);
        let entry_async = self.async_fns.contains(&entry);
        // 전역 초기화 — 인터프리터의 전역 선언 순차 평가와 동일하게
        // main/태스크 생성 전에 실행한다.
        let init_call = if self.global_init_exprs.is_empty() {
            String::new()
        } else {
            "  call void @\"co:init_globals\"()\n".to_string()
        };
        let call_entry = if entry_async {
            // 태스크 생성 → co:await로 완료까지 구동. 이름은 데드락
            // 진단 표시용 C 문자열 상수로 intern한다.
            let entry_label = self.intern_str(&entry);
            format!(
                "{}  %task.r = ptrtoint ptr {} to i64\n  %task.t = call ptr @\"co:task_new\"(i64 %task.r, i64 0, i64 0, ptr {})\n  %task.res = call ptr @\"co:await\"(ptr %task.t)\n  %entry.ret = ptrtoint ptr %task.res to i64\n",
                init_call, entry_ir, entry_label
            )
        } else {
            format!("{}  %entry.ret = call i64 {}()\n", init_call, entry_ir)
        };
        let mut out = String::new();
        out.push_str("; Co lang LLVM IR backend\n");
        out.push_str("; target: ");
        out.push_str(&self.triple.to_string());
        out.push('\n');
        if self.is_wasm() {
            out.push_str(
                "target datalayout = \"e-m:e-p:32:32-p10:10:20-p20:32:32-i64:64-n32:64-S128\"\n",
            );
            out.push_str("target triple = \"wasm32-unknown-wasi\"\n\n");
            out.push_str("declare i32 @fd_write(i32, i32, i32, i32) #0\n");
            out.push_str("attributes #0 = { \"wasm-import-module\"=\"wasi_snapshot_preview1\" \"wasm-import-name\"=\"fd_write\" }\n\n");
        } else {
            // Native: only emit an explicit triple for cross-compilation
            // targets; the host default lets llc choose the machine.
            if let Some(t) = self.triple.triple() {
                out.push_str(&format!("target triple = \"{}\"\n\n", t));
            } else {
                out.push('\n');
            }
            out.push_str("declare i32 @printf(ptr, ...)\n");
            // 네이티브 스택 가드 — 매 사용자 함수 프롤로그가
            // co:check_stack을 호출해 실측 SP로 재귀 깊이를 제한한다
            // (interp MAX_CALL_DEPTH/VM MAX_FRAMES와 동일 목적).
            // 카운터 방식과 달리 예외 longjmp가 epilogue를 건너뛰어도
            // 누수가 없다. @exit 선언은 prelude에서 여기로 이동 —
            // prelude는 uses_rt 프로그램에만 실려 이 블록과 중복
            // declare가 되면 llvm-as가 redefinition 오류를 낸다.
            out.push_str(
                "declare void @exit(i32)\ndeclare ptr @llvm.stacksave()\n\n\
                 @\"co:stack_base\" = global i64 0\n\
                 @\"co:stack_hi\" = global i64 0\n\
                 @\"co:rt.msg.stackof\" = private unnamed_addr constant [16 x i8] c\"stack overflow\\0A\\00\"\n\n\
                 define void @\"co:check_stack\"() {\n\
                 entry:\n\
                 \x20 %cur = call ptr @llvm.stacksave()\n\
                 \x20 %curi = ptrtoint ptr %cur to i64\n\
                 \x20 %base = load i64, ptr @\"co:stack_base\"\n\
                 \x20 %unset = icmp eq i64 %base, 0\n\
                 \x20 br i1 %unset, label %init, label %chk\n\
                 init:\n\
                 \x20 store i64 %curi, ptr @\"co:stack_base\"\n\
                 \x20 ret void\n\
                 chk:\n\
                 \x20 %used = sub i64 %base, %curi\n\
                 \x20 %over = icmp sgt i64 %used, 8388608\n\
                 \x20 br i1 %over, label %of, label %ok\n\
                 of:\n\
                 \x20 %r = call i32 (ptr, ...) @printf(ptr @\"co:rt.msg.stackof\")\n\
                 \x20 call void @exit(i32 1)\n\
                 \x20 unreachable\n\
                 ok:\n\
                 \x20 ret void\n\
                 }\n\n",
            );
        }
        for g in &self.str_globals {
            out.push_str(g);
            out.push('\n');
        }
        if !self.str_globals.is_empty() {
            out.push('\n');
        }
        // 가변 전역 저장소 — 선언 순서대로 zeroinitializer.
        for (name, _, _) in &self.global_init_exprs {
            if let Some((_, gname, gty)) = self.mutable_globals.get(name) {
                out.push_str(&format!(
                    "{} = global {} zeroinitializer\n",
                    gname,
                    gty.ir()
                ));
            }
        }
        for gname in &self.shadow_globals {
            out.push_str(&format!("{} = global ptr zeroinitializer\n", gname));
        }
        // GC 루트 슬롯 — 힙 포인터를 담는 전역의 "주소"를 나열한다.
        // co:gc_collect가 각 슬롯의 8B 값을 후보 워드로 스캔한다.
        // mutable_globals는 shadow 전역도 포함한다(등록 시 함께 삽입).
        // wasm GC 루트 escape 슬롯 — emitter가 포인터성 alloca/스필
        // 슬롯의 "주소"를 여기에 store해 mem2reg 승격을 막는다. 값 자체는
        // 의미 없고(마지막 핀 주소) 존재만이 중요하다. uses_rt와 무관하게
        // 항상 방출한다 — 비-RT wasm 프로그램의 pin store도 참조한다.
        if self.is_wasm() {
            out.push_str("@\"co:gc.pinned\" = global ptr null\n");
        }
        if self.uses_rt && !self.is_wasm() {
            let mut roots: Vec<String> = self
                .mutable_globals
                .values()
                .map(|(_, g, _)| g.clone())
                .collect();
            roots.push("@\"co:exc_value\"".to_string());
            roots.push("@\"co:exc_label\"".to_string());
            roots.push("@\"co:clo.tab\"".to_string());
            if self.uses_async {
                roots.push("@\"co:tasks\"".to_string());
                roots.push("@\"co:tasks_tail\"".to_string());
                roots.push("@\"co:drain_err\"".to_string());
            }
            let n = roots.len();
            let elems: Vec<String> = roots.iter().map(|g| format!("ptr {}", g)).collect();
            out.push_str(&format!(
                "@\"co:gc.user_roots\" = internal global [{} x ptr] [ {} ]\n",
                n,
                elems.join(", ")
            ));
            out.push_str(&format!(
                "@\"co:gc.n_user_roots\" = internal global i64 {}\n\n",
                n
            ));
        }
        if !self.global_init_exprs.is_empty() {
            // 전역 초기화 진행 가드 — co:init_globals가 설정하고
            // 초기화 도중 호출된 함수의 전역 로드가 검사한다.
            out.push_str("@\"co:gi_active\" = global i64 0\n");
            out.push_str("@\"co:gi_idx\" = global i64 0\n");
            out.push('\n');
        }
        // 런타임 헬퍼: 박싱/컬렉션 기능이 쓰인 프로그램에만 주입한다.
        // 반드시 fn_defs보다 앞에 와야 한다 — %co.value 등 구조체 타입이
        // 사용자 코드의 aggregate load/store 시점에 선언돼 있어야 하고,
        // 사용자 코드→헬퍼 호출이 역방향 참조가 된다.
        if self.uses_rt {
            out.push_str(&runtime_text(self.is_wasm(), self.gc_x86_64()));
            out.push('\n');
            // 클로저 display 이름 해석 — runtime_text의 print_value/
            // display_str이 태그13에서 호출한다. fnptr을 thunk/builtin
            // thunk 주소와 비교해 interp `fn(name)`/`builtin(name)`을
            // 재현하고, 람다/미등록 callable은 null → "closure" 폴백.
            out.push_str(&self.closure_display_helper_ir());
        }
        // 태스크 런타임 — async 프로그램에만 주입. %co.value/co:alloc에
        // 의존하므로 프리스캔에서 uses_rt를 강제해 runtime_text가 항상
        // 먼저 출력되게 한다.
        if self.uses_async {
            out.push_str(ASYNC_RT);
            out.push('\n');
        }
        // 예외 전역 상태(T5) — 런타임 헬퍼(uses_rt)가 co:raise로
        // 참조하므로 rt 사용 프로그램에는 항상 방출한다.
        // `@"co:exc_value"`는 박스 ptr 또는 null(예외 없음)이고,
        // `@"co:exc_armed"`는 try 사용 프로그램에서 1 — co:raise가
        // catchable raise와 즉시 종료를 선택하는 스위치다.
        if self.uses_rt {
            out.push_str("@\"co:exc_value\" = global ptr null\n");
            out.push_str("@\"co:exc_label\" = global ptr null\n");
            // 에러 종류 — 0=없음, 1=사용자 throw 값, 2=런타임 오류.
            // async 태스크 경계(await/drain)에서 인터프리터의
            // thrown/RuntimeError 구분을 재현하는 데 사용한다.
            out.push_str("@\"co:exc_thrown\" = global i64 0\n");
            out.push_str(&format!(
                "@\"co:exc_armed\" = global i64 {}\n\n",
                if self.uses_try { 1 } else { 0 }
            ));
        }
        for f in &self.fn_defs {
            out.push_str(f);
            out.push('\n');
        }
        if self.is_wasm() {
            // Runtime helpers: strlen / print (string) / print_int, then the
            // `_start` WASI entry point.
            out.push_str(WASM_HELPERS);
            out.push_str(&format!("define void @_start() {{\nentry:\n{}", call_entry));
            if self.uses_async {
                // await되지 않은 태스크 drain — 인터프리터/VM과 동일.
                out.push_str("  call void @\"co:drain\"()\n");
            }
            if self.uses_try || self.uses_async {
                // 미포획 예외 — 네이티브 @main과 동일하게 메시지를 출력하고
                // 비정상 종료한다(co:die wasm판 = print + unreachable).
                out.push_str("  %exc = load ptr, ptr @\"co:exc_value\"\n");
                out.push_str("  %hasexc = icmp ne ptr %exc, null\n");
                out.push_str("  br i1 %hasexc, label %uncaught, label %ok\n");
                out.push_str("uncaught:\n");
                out.push_str("  %msgp = call ptr @\"co:exc_payload_str\"(ptr %exc)\n");
                out.push_str("  call void @\"co:die\"(ptr %msgp)\n");
                out.push_str("  unreachable\n");
                out.push_str("ok:\n");
            }
            out.push_str("  ret void\n}\n");
        } else {
            // Windows UCRT/레거시 CRT 텍스트 모드의 \n→\r\n 변환을 끈다 —
            // 네이티브 exe/lli JIT 모두 @main 진입 시 fd 1(stdout)에
            // _O_BINARY를 적용해 interp/VM의 \n 출력과 바이트 단위로
            // 일치시킨다. CRT는 두 계열이 공존한다: 네이티브 exe는
            // libcmt 정적 링크(직접 심볼이 printf와 동일 인스턴스),
            // lli JIT은 로드된 DLL 중 임의 CRT에 바인딩될 수 있어
            // GetProcAddress로 msvcrt/ucrtbase 양쪽에 명시 호출한다
            // (사용하지 않는 쪽 fd 테이블을 건드려도 무해).
            if self.is_windows_target() {
                out.push_str("declare i32 @_setmode(i32, i32)\n");
                out.push_str("declare ptr @GetModuleHandleA(ptr)\n");
                out.push_str("declare ptr @GetProcAddress(ptr, ptr)\n\n");
                out.push_str(
                    "@\"co:sm.msv\" = private unnamed_addr constant [11 x i8] c\"msvcrt.dll\\00\"\n",
                );
                out.push_str(
                    "@\"co:sm.ucrt\" = private unnamed_addr constant [13 x i8] c\"ucrtbase.dll\\00\"\n",
                );
                out.push_str(
                    "@\"co:sm.fn\" = private unnamed_addr constant [9 x i8] c\"_setmode\\00\"\n\n",
                );
            }
            out.push_str("define i32 @main() {\nentry:\n");
            if self.is_windows_target() {
                // 정적 CRT 경로 — 네이티브 exe의 libcmt _setmode.
                out.push_str("  %co_sr0 = call i32 @_setmode(i32 1, i32 32768)\n");
                // JIT 경로 — 로드된 각 CRT 모듈의 _setmode을 명시 호출.
                for (i, glob) in ["co:sm.msv", "co:sm.ucrt"].iter().enumerate() {
                    out.push_str(&format!(
                        "  %um{i} = call ptr @GetModuleHandleA(ptr @\"{glob}\")\n  %un{i} = icmp eq ptr %um{i}, null\n  br i1 %un{i}, label %sm{i}.done, label %sm{i}.get\nsm{i}.get:\n  %uf{i} = call ptr @GetProcAddress(ptr %um{i}, ptr @\"co:sm.fn\")\n  %fn{i} = icmp eq ptr %uf{i}, null\n  br i1 %fn{i}, label %sm{i}.done, label %sm{i}.call\nsm{i}.call:\n  %co_g{i} = call i32 %uf{i}(i32 1, i32 32768)\n  br label %sm{i}.done\nsm{i}.done:\n"
                    ));
                }
            }
            // GC 스택 상한 — @main 프레임의 SP를 기록한다. 사용자 main
            // 이하 모든 프레임은 이 주소보다 낮으므로 [collect_sp,
            // stack_hi) 스캔이 전체 라이브 스택을 커버한다.
            out.push_str(
                "  %koshi = call ptr @llvm.stacksave()\n  %koshii = ptrtoint ptr %koshi to i64\n  store i64 %koshii, ptr @\"co:stack_hi\"\n",
            );
            out.push_str(&call_entry);
            if self.uses_async {
                out.push_str("  call void @\"co:drain\"()\n");
            }
            if self.uses_try || self.uses_async {
                // 미포획 예외 — 문자열이면 메시지를 출력하고 1로 종료.
                out.push_str("  %exc = load ptr, ptr @\"co:exc_value\"\n");
                out.push_str("  %hasexc = icmp ne ptr %exc, null\n");
                out.push_str("  br i1 %hasexc, label %uncaught, label %ok\n");
                out.push_str("uncaught:\n");
                out.push_str("  %msgp = call ptr @\"co:exc_payload_str\"(ptr %exc)\n");
                // co:die 경유 — printf+fflush 채널로 프로그램 출력과
                // 순서를 보존한다(직접 puts는 lli JIT에서 버퍼를
                // 우회해 메시지가 먼저 출력되는 발산이 있었다).
                out.push_str("  call void @\"co:die\"(ptr %msgp)\n");
                out.push_str("  unreachable\n");
                out.push_str("ok:\n");
            }
            if !entry_async && self.fn_ret_ty.get(&entry) == Some(&TypeId::INT64) {
                // `main() -> Int`의 반환값을 프로세스 종료 코드로 쓴다.
                // 인터프리터/VM 경로와 동일한 계약.
                out.push_str("  %co_exit = trunc i64 %entry.ret to i32\n  ret i32 %co_exit\n}\n");
            } else {
                // Unit/boxed 반환값은 포인터 비트이므로 exit code로 쓰지 않는다.
                out.push_str("  ret i32 0\n}\n");
            }
        }
        Ok(out)
    }

    // ---------- functions ----------

    fn emit_function(
        &mut self,
        f: &HFunction,
        name_override: Option<&str>,
        self_ty: Option<co_symbol::SymbolId>,
    ) -> Result<String> {
        self.locals.clear();
        self.local_closures.clear();
        self.heap_cells.clear();
        self.local_types.clear();
        self.local_elem_types.clear();
        self.local_payload_types.clear();
        self.local_let_depths.clear();
        self.scope_depth = 0;
        self.loop_stack.clear();
        self.blocks.clear();
        self.deferred_allocas.clear();
        self.entry_alloca_pos = None;
        self.try_handlers.clear();
        self.finally_stack.clear();
        self.fn_bail = None;
        self.bail_is_void = false;
        self.tmp = 0;
        self.block_idx = 0;
        // 대입 대상/재선언 캡처 바인딩 — `x = v`/`x op= v`로
        // 재할당되거나, 클로저가 캡처한 뒤 같은 이름이 다시 `let`되는
        // 경우 런타임 타입이 바뀔 수 있으므로 Value 박스 슬롯으로
        // 할당한다(interp/VM 동적 의미론 parity).
        self.dyn_syms = {
            let mut s = std::collections::HashSet::new();
            hir_assigned_syms_block(&f.body, &mut s);
            hir_add_captured_redecls_block(&f.body, &mut s);
            s
        };

        let name = name_override
            .map(str::to_string)
            .unwrap_or_else(|| self.symbols.resolve(f.name).to_string());
        let mangled = Self::mangle_fn(&name);

        // Resolve param types. `self`(impl 메서드 수신자)는 타입 주석이
        // 없어 ERROR_TY지만 실제로는 박스된 구조체 Value(ptr)다 —
        // fn_params 등록부와 동일한 규칙을 적용한다. argbuf 규약
        // (async fn/`__co_async_*` 세그먼트)의 미주석 파라미터도
        // Value 박스 — raw i64 슬롯이 포인터 비트만 보존해 컬렉션
        // 파라미터가 죽던 것을 해소한다(등록부와 동일 규칙).
        let mut param_tys = Vec::new();
        for p in &f.params {
            // `self`와 미주석(ERROR) 파라미터는 박스 Value — raw i64
            // 슬롯은 포인터 비트만 보존해 컬렉션/문자열/생성자
            // 파라미터가 죽는다(interp/VM은 타입 구분 없이 값 전달).
            // 본문에서 재할당되는 파라미터도 Value — `fn f(x: Int) {
            // x = "s" }`가 coerce 오류 없이 동작해야 한다.
            // fn_params 등록부와 동일 규칙.
            let vt = if self.param_is_self(p.name)
                || p.type_id == TypeId::ERROR
                || self.dyn_syms.contains(&p.name)
            {
                VTy::Value
            } else {
                self.vt_of(p.type_id)?
            };
            param_tys.push((p.name, vt));
        }

        // argbuf 규약 — async fn과 `__co_async_*` 세그먼트는 태스크의
        // raw i64 인자 버퍼 하나만 받는다. 스케줄러가 이기종 파라미터
        // 목록을 동적으로 호출할 수 없으므로, 프롤로그에서 슬롯별로
        // unbox해 일반 파라미터처럼 바인딩한다. 반환값은 항상
        // ptrtoint(%co.value 박스) — 태스크 결과/서스펜드 마커가
        // 동일한 i64 표현을 공유한다.
        self.argbuf_mode = self.async_fns.contains(&name) || name.starts_with("__co_async_");
        let argbuf_mode = self.argbuf_mode;
        // boxed-return 규약 — fn_ret_boxed 등록 함수(반환 타입이
        // INT64/ERROR/NEVER가 아님)는 %co.value 박스의 ptrtoint을 i64로
        // 돌려준다. argbuf_mode(async)도 이미 같은 표현을 쓴다.
        self.cur_fn_boxed_ret = argbuf_mode || self.fn_ret_boxed.contains(&name);

        let sig: Vec<String> = if argbuf_mode {
            vec!["i64 %argbuf".to_string()]
        } else {
            param_tys
                .iter()
                .enumerate()
                .map(|(i, (_, t))| format!("{} %arg{}", t.ir(), i))
                .collect()
        };
        // Entry block: allocas + param stores.
        self.start_block("entry".to_string());
        // 네이티브 스택 가드 — 모든 사용자 함수/람다가 진입 시 실측
        // SP로 깊이를 검사한다(재귀 폭주 시 0xC00000FD 크래시 대신
        // "stack overflow" 종료). wasm은 자체 스택 모델이라 제외.
        if !self.is_wasm() {
            self.emit("  call void @\"co:check_stack\"()");
        }
        if argbuf_mode {
            self.emit("  %abuf = inttoptr i64 %argbuf to ptr".to_string());
            for (i, (sym, ty)) in param_tys.iter().enumerate() {
                let alloca = self.fresh();
                self.emit(format!("  {} = alloca {}", alloca, ty.ir()));
                self.emit_pin_if_gc(&alloca, ty.ir());
                let slot = self.fresh();
                self.emit(format!(
                    "  {} = getelementptr i64, ptr %abuf, i64 {}",
                    slot, i
                ));
                let raw = self.fresh();
                self.emit(format!("  {} = load i64, ptr {}", raw, slot));
                // raw i64 비트 → 파라미터 타입 값. Value/Ptr은 포인터
                // 비트 그대로, F64는 bitcast, 나머지는 trunc/sext.
                let conv = self.fresh();
                match ty {
                    VTy::I64 => {
                        self.emit(format!("  {} = add i64 {}, 0", conv, raw));
                    }
                    VTy::F64 => {
                        self.emit(format!("  {} = bitcast i64 {} to double", conv, raw));
                    }
                    VTy::I1 => {
                        self.emit(format!("  {} = trunc i64 {} to i1", conv, raw));
                    }
                    VTy::I32 => {
                        self.emit(format!("  {} = trunc i64 {} to i32", conv, raw));
                    }
                    VTy::Ptr | VTy::Value => {
                        self.emit(format!("  {} = inttoptr i64 {} to ptr", conv, raw));
                    }
                }
                self.emit(format!("  store {} {}, ptr {}", ty.ir(), conv, alloca));
                self.locals.insert(
                    *sym,
                    Slot {
                        alloca: alloca.clone(),
                        ty: *ty,
                    },
                );
            }
        } else {
            for (i, (sym, ty)) in param_tys.iter().enumerate() {
                let alloca = self.fresh();
                self.emit(format!("  {} = alloca {}", alloca, ty.ir()));
                self.emit_pin_if_gc(&alloca, ty.ir());
                self.emit(format!("  store {} %arg{}, ptr {}", ty.ir(), i, alloca));
                self.locals.insert(
                    *sym,
                    Slot {
                        alloca: alloca.clone(),
                        ty: *ty,
                    },
                );
            }
        }
        // impl 메서드의 `self` 파라미터를 구조체 타입으로 시드 —
        // 메서드 본문의 `self.other()` 호출이 impl을 이름으로 해석한다.
        if let Some(ty) = self_ty {
            if let Some((sym, _)) = param_tys.iter().find(|(s, _)| self.param_is_self(*s)) {
                self.local_types.insert(*sym, ty);
            }
        }
        // 구조체/enum 타입 파라미터도 local_types에 시드 —
        // `fn f(p: P)`의 `p.m()` 호출이 impl을 이름으로 해석한다.
        // int/list 등 비명명 타입은 type_name_sym이 None을 반환한다.
        for p in &f.params {
            if let Some(ty_sym) = self.type_name_sym(p.type_id) {
                self.local_types.insert(p.name, ty_sym);
            }
        }

        // 지연 alloca 삽입 위치 — 프롤로그(param alloca/store) 직후.
        self.entry_alloca_pos = Some(self.blocks.first().map(|b| b.lines.len()).unwrap_or(0));
        // 본문 꼬리 값 반환 — 인터프리터의 블록 규약(마지막 Expr 문의
        // 값)과 동일. 명시적 return/throw가 있으면 이미 terminated.
        // boxed-return 함수는 unit_as_value=true로 꼬리 없는 본문이
        // 빈 튜플 박스( unit )를 만들게 한다 — i64 0이 "0"으로 출력되는
        // 것을 방지.
        let tail = self.emit_value_block(&f.body, self.cur_fn_boxed_ret)?;

        if !self.terminated() {
            if self.cur_fn_boxed_ret {
                self.emit_argbuf_ret(tail)?;
            } else {
                let v = self.coerce(tail, VTy::I64)?;
                self.emit_term(format!("  ret i64 {}", v.reg));
            }
        }

        Ok(self.render_function_tail(format!("define i64 {}({}) {{\n", mangled, sig.join(", "))))
    }

    /// 공통 함수 꼬리 — 전파용 bail 블록을 붙이고 emit된 블록들을
    /// `head`(define 헤더) 뒤에 렌더링해 `}`까지 닫는다.
    fn render_function_tail(&mut self, mut src: String) -> String {
        // 전파용 탈출 블록 — try 본문 밖의 호출이 예외 플래그를 발견하면
        // 여기로 br해 즉시 반환한다(상위 프레임이 이어서 검사).
        if let Some(bail) = self.fn_bail.take() {
            self.start_block(bail);
            if self.bail_is_void {
                // co:init_globals — 상위 프레임이 없으므로 예외를 즉시
                // 종료로 변환한다(스토어 후 검사와 동일한 co:die 경로).
                let exv = self.fresh();
                self.emit(format!("  {} = load ptr, ptr @\"co:exc_value\"", exv));
                let msgp = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:exc_payload_str\"(ptr {})",
                    msgp, exv
                ));
                self.emit(format!("  call void @\"co:die\"(ptr {})", msgp));
                self.emit_term("  unreachable");
            } else {
                self.emit_term("  ret i64 0");
            }
        }
        self.bail_is_void = false;

        // 지연 alloca를 entry 블록 프롤로그 직후에 삽입 — 모든 사용
        // 블록이 entry에 지배되므로 use-before-def가 없고, 루프 안
        // 반복 실행도 원천 차단된다.
        if !self.deferred_allocas.is_empty() {
            if let (Some(pos), Some(entry)) = (self.entry_alloca_pos, self.blocks.first_mut()) {
                for (i, line) in self.deferred_allocas.drain(..).enumerate() {
                    entry.lines.insert(pos + i, line);
                }
            }
        }

        // Render blocks.
        let blocks = std::mem::take(&mut self.blocks);
        for (i, b) in blocks.iter().enumerate() {
            // Always emit the label (including `entry:`) — phi nodes may
            // reference the entry block by name.
            if i > 0 {
                src.push('\n');
            }
            src.push_str(&b.label);
            src.push_str(":\n");
            for line in &b.lines {
                src.push_str(line);
                src.push('\n');
            }
        }
        src.push_str("}\n");
        src
    }

    /// 합성 람다 함수 방출 — 시그니처 `fn(ptr %env, 선언 파라미터...)`.
    /// %env는 클로저 객체({magic, fn, captures...})의 베이스 ptr이며
    /// 캡처는 객체 필드에서 로드한다(env 포인터 규약 — 클로저가
    /// 인자/반환값으로 흐를 수 있게 하는 uniform ABI).
    /// ByRef 캡처 필드는 호출자 alloca ptr을 담으므로 로드한 ptr을
    /// 슬롯 alloca로 그대로 쓴다.
    fn emit_lambda_function(&mut self, pl: &PendingLambda) -> Result<String> {
        self.locals.clear();
        self.local_closures.clear();
        self.heap_cells.clear();
        self.local_types.clear();
        self.local_elem_types.clear();
        self.local_payload_types.clear();
        self.local_let_depths.clear();
        self.scope_depth = 0;
        self.loop_stack.clear();
        self.blocks.clear();
        self.deferred_allocas.clear();
        self.entry_alloca_pos = None;
        self.try_handlers.clear();
        self.finally_stack.clear();
        self.fn_bail = None;
        self.bail_is_void = false;
        self.tmp = 0;
        self.block_idx = 0;
        // 람다 본문의 대입 대상 — 본문 let/매치 바인딩이 재할당되면
        // Value 박스 슬롯으로 할당한다(emit_function과 동일 규칙).
        // 람다 파라미터는 이미 전부 Value 박스라 별도 처리 불필요.
        self.dyn_syms = {
            let mut s = std::collections::HashSet::new();
            hir_assigned_syms_block(&pl.body, &mut s);
            hir_add_captured_redecls_block(&pl.body, &mut s);
            // ByRef로 받은 캡처는 부모의 공유 셀이다 — 이 람다 안의
            // 중첩 람다도 같은 셀을 참조해야 부모의 재바인딩이 보인다.
            for cap in &self.closures[pl.info].captures {
                if cap.by_ref {
                    s.insert(cap.name);
                }
            }
            s
        };
        // 클로저 반환도 boxed 채널로 통일 — %co.value 박스의 ptrtoint을
        // i64로 반환하면 스칼라/문자열/컬렉션 혼합 반환이 모두 살아남고
        // 호출부(emit_closure_call/emit_indirect_call)는 inttoptr로
        // VTy::Value를 복원한다. 사용자 함수의 boxed-return와 동일 규약.
        self.cur_fn_boxed_ret = true;

        let info = self.closures[pl.info].clone();
        // 시그니처: env(ptr) ++ 람다 파라미터 — 전부 boxed 채널.
        // 모든 인자는 %co.value 박스 ptr로 통일해 비-Int 원소/컬렉션
        // 파라미터가 HOF·간접 호출 규약과 무관하게 동작한다
        // (스칼라 사용은 본문 coerce의 co:unbox_*가 처리).
        let mut sig_params: Vec<(Option<co_symbol::SymbolId>, VTy, Option<VTy>)> = Vec::new();
        sig_params.push((None, VTy::Ptr, None));
        for (name, _ty) in &pl.params {
            sig_params.push((Some(*name), VTy::Value, None));
        }

        let sig: Vec<String> = sig_params
            .iter()
            .enumerate()
            .map(|(i, (_, t, _))| format!("{} %arg{}", t.ir(), i))
            .collect();
        let head = format!("define i64 {}({}) {{\n", info.mangled, sig.join(", "));

        self.start_block("entry".to_string());
        // 스택 가드 — emit_function과 동일 규약(람다 재귀도 커버).
        if !self.is_wasm() {
            self.emit("  call void @\"co:check_stack\"()");
        }
        // 캡처 — env 객체의 field 2.. 에서 로드해 지역 슬롯으로 만든다.
        let stype = closure_struct_type(&info.captures);
        for (i, cap) in info.captures.iter().enumerate() {
            let fld = self.fresh();
            self.emit(format!(
                "  {} = getelementptr {}, ptr %arg0, i32 0, i32 {}",
                fld,
                stype,
                i as i32 + 3
            ));
            if cap.by_ref {
                // 필드는 호출자 alloca ptr — 로드 결과를 슬롯으로 사용.
                // 이미 공유 셀이므로 중첩 람다 캡처 시 재승격하지 않는다
                // (재승격은 셀을 복사해 부모 재바인딩과 분리된다).
                let p = self.fresh();
                self.emit(format!("  {} = load ptr, ptr {}", p, fld));
                self.heap_cells.insert(cap.name, p.clone());
                self.locals.insert(
                    cap.name,
                    Slot {
                        alloca: p,
                        ty: cap.inner_ty,
                    },
                );
            } else {
                let v = self.fresh();
                self.emit(format!(
                    "  {} = load {}, ptr {}",
                    v,
                    cap.storage_ty.ir(),
                    fld
                ));
                let alloca = self.fresh();
                self.emit(format!("  {} = alloca {}", alloca, cap.storage_ty.ir()));
                self.emit_pin_if_gc(&alloca, cap.storage_ty.ir());
                self.emit(format!(
                    "  store {} {}, ptr {}",
                    cap.storage_ty.ir(),
                    v,
                    alloca
                ));
                self.locals.insert(
                    cap.name,
                    Slot {
                        alloca,
                        ty: cap.storage_ty,
                    },
                );
            }
        }
        for (i, (name, ty, inner)) in sig_params.iter().enumerate().skip(1) {
            let arg = format!("%arg{}", i);
            match (name, inner) {
                (Some(n), Some(inner_ty)) => {
                    self.locals.insert(
                        *n,
                        Slot {
                            alloca: arg,
                            ty: *inner_ty,
                        },
                    );
                }
                (Some(n), None) => {
                    let alloca = self.fresh();
                    self.emit(format!("  {} = alloca {}", alloca, ty.ir()));
                    self.emit_pin_if_gc(&alloca, ty.ir());
                    self.emit(format!("  store {} {}, ptr {}", ty.ir(), arg, alloca));
                    self.locals.insert(*n, Slot { alloca, ty: *ty });
                }
                (None, _) => {}
            }
        }

        // 지연 alloca 삽입 위치 — 캡처/파라미터 프롤로그 직후.
        self.entry_alloca_pos = Some(self.blocks.first().map(|b| b.lines.len()).unwrap_or(0));
        // 본문 — 값 위치 블록 규약으로 컴파일해 boxed 채널로 반환
        // (emit_argbuf_ret = coerce→Value 박스→ptrtoint i64).
        let v = self.emit_value_block(&pl.body, true)?;
        if !self.terminated() {
            self.emit_argbuf_ret(v)?;
        }
        Ok(self.render_function_tail(head))
    }

    fn vt_of(&self, ty: TypeId) -> Result<VTy> {
        match ty {
            TypeId::INT64 => Ok(VTy::I64),
            TypeId::FLOAT64 => Ok(VTy::F64),
            TypeId::BOOL => Ok(VTy::I1),
            TypeId::CHAR => Ok(VTy::I32),
            TypeId::STRING => Ok(VTy::Ptr),
            TypeId::UNIT | TypeId::ERROR => Ok(VTy::I64),
            // 인터닝된 복합 타입(List/Map/Tuple/Array) → 태그 박스.
            // primitive 상수는 0-14, ERROR는 u32::MAX이므로 15 이상은
            // TypeTable에 인터닝된 복합 타입이다. 태그 박스 런타임이
            // 동적 디스패치를 처리하므로 VTy::Value로 통일한다.
            _ if ty.index() >= 15 => Ok(VTy::Value),
            _ => Err(LlvmError::Unsupported(format!("type id {}", ty.0))),
        }
    }

    // ---------- blocks & statements ----------

    /// 블록 스코프 스냅샷 — 인터프리터 env.push_scope/pop_scope와 동일하게
    /// 지역/클로저/타입 바인딩 맵을 블록 경계에서 복원한다. 이전에는
    /// 내부 블록의 `let`이 locals에 영구 잔류해 `{ let x = 2 }` 이후
    /// 외부 `x`까지 가려지는 섀도잉 버그가 있었다.
    fn scope_snapshot(&mut self) -> ScopeSnap {
        self.scope_depth += 1;
        (
            self.locals.clone(),
            self.local_closures.clone(),
            self.local_types.clone(),
            self.local_elem_types.clone(),
            self.local_payload_types.clone(),
            self.local_let_depths.clone(),
        )
    }

    /// 스냅샷 상태를 locals 계열 맵에 적용한다 — scope_restore의 본체.
    /// scope_depth는 건드리지 않는다(try-finally의 FinallyCtx 복원처럼
    /// 스코프 중첩과 무관한 복원에 사용).
    fn apply_scope_snap(&mut self, snap: ScopeSnap) {
        // 힙 셀로 승격된 변수는 셀이 정식 저장소다 — 스냅샷의 alloca로
        // 되돌리면 셀에 쓴 변이가 유실되고, heap_cells가 살아남아 다음
        // 캡처가 stale alloca를 "셀"로 재사용한다. 현재 슬롯이 기록된
        // 셀 포인터와 일치할 때만(블록 섀도가 같은 SymbolId를 덮어쓴
        // 경우는 제외) 셀 포인터를 복원본 슬롯에 다시 입힌다.
        let promoted: Vec<(co_symbol::SymbolId, String)> = self
            .locals
            .iter()
            .filter(|(n, s)| self.heap_cells.get(n) == Some(&s.alloca))
            .map(|(n, s)| (*n, s.alloca.clone()))
            .collect();
        self.locals = snap.0;
        self.local_closures = snap.1;
        self.local_types = snap.2;
        self.local_elem_types = snap.3;
        self.local_payload_types = snap.4;
        self.local_let_depths = snap.5;
        for (name, alloca) in promoted {
            if let Some(s) = self.locals.get_mut(&name) {
                s.alloca = alloca;
            }
        }
    }

    /// 현재 스코프 상태의 스냅샷 — scope_snapshot과 달리 scope_depth를
    /// 증가시키지 않는다(try-finally ctx 보관용).
    fn snap_locals(&self) -> ScopeSnap {
        (
            self.locals.clone(),
            self.local_closures.clone(),
            self.local_types.clone(),
            self.local_elem_types.clone(),
            self.local_payload_types.clone(),
            self.local_let_depths.clone(),
        )
    }

    fn scope_restore(&mut self, snap: ScopeSnap) {
        self.apply_scope_snap(snap);
        self.scope_depth = self.scope_depth.saturating_sub(1);
    }

    /// 지역을 힙 셀로 승격 — ByRef/ByMutRef 캡처 공유와 루프 선승격이
    /// 공용으로 쓴다. 이미 셀화됐으면 아무것도 하지 않는다(여러 클로저가
    /// 같은 셀을 공유해야 변이가 갈라지지 않는다). 승격 후 `locals`의
    /// alloca는 셀 포인터를 가리키고 `heap_cells`에 이름이 기록된다.
    fn promote_local_to_cell(&mut self, name: co_symbol::SymbolId) {
        let Some(slot) = self.locals.get(&name).cloned() else {
            return;
        };
        if self.heap_cells.contains_key(&name) {
            return;
        }
        self.uses_rt = true;
        let cell = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:alloc\"(i64 8)", cell));
        let cur = self.fresh();
        self.emit(format!(
            "  {} = load {}, ptr {}",
            cur,
            slot.ty.ir(),
            slot.alloca
        ));
        self.emit(format!("  store {} {}, ptr {}", slot.ty.ir(), cur, cell));
        if let Some(s) = self.locals.get_mut(&name) {
            s.alloca = cell.clone();
        }
        self.heap_cells.insert(name, cell.clone());
    }

    /// 루프 본문(및 조건 식) 안 람다가 ByRef/ByMutRef로 캡처하는 지역을
    /// 백엣지 이전에 힙 셀로 선승격한다. 본문 emit 도중 승격되면 이미
    /// 출력된 조건/선행문의 load가 옛 alloca를 계속 읽어 변이가 조건에
    /// 반영되지 않는다 — `while i<n { let f=|x|x+i; i=i+1 }`가 LLVM에서
    /// 무한루프가 되던 버그. 조건 블록은 본문보다 먼저 emit되므로 조건
    /// 식의 람다 캡처도 함께 승격한다.
    ///
    /// 단, 루프 **내부**에 바인딩되는 변수(let/for 변수/매치 패턴)는
    /// 제외한다 — 이들은 반복마다 새 바인딩이라 본문 중간 승격이
    /// 방출하는 셀 할당이 루프 안에 위치해 자연히 반복별 셀이 된다
    /// (for 변수 `i`를 공유 셀로 승격하면 모든 반복의 클로저가 최종
    /// 값을 보게 돼 인터프리터/VM과 발산한다).
    fn pre_promote_loop_captures(&mut self, body: &HBlock, extra_bound: &[co_symbol::SymbolId]) {
        let bound = hir_loop_bound_names(body, extra_bound);
        let mut names: Vec<co_symbol::SymbolId> = Vec::new();
        hir_collect_captures_block(body, &mut names);
        self.pre_promote_names(names, &bound);
    }

    /// while 조건+본문의 캡처를 한 번에 선승격 — 둘이 같은 bound 집합을
    /// 공유하므로 별도 호출 대비 중복 수집을 피한다.
    fn pre_promote_while_captures(&mut self, condition: &HExpr, body: &HBlock) {
        let bound = hir_loop_bound_names(body, &[]);
        let mut names: Vec<co_symbol::SymbolId> = Vec::new();
        hir_collect_captures_expr(condition, &mut names);
        hir_collect_captures_block(body, &mut names);
        self.pre_promote_names(names, &bound);
    }

    fn pre_promote_names(
        &mut self,
        names: Vec<co_symbol::SymbolId>,
        bound: &std::collections::HashSet<co_symbol::SymbolId>,
    ) {
        for name in names {
            if !bound.contains(&name) {
                self.promote_local_to_cell(name);
            }
        }
    }

    /// if/match/try/`&&`/`||` 같은 다중 분기 구성 전에 ByRef 캡처를
    /// 선승격한다 — 분기 안에서 처음 승격되면 셀 SSA가 그 분기에만
    /// 지배돼 형제 분기나 병합점의 슬롯 접근이 dominance를 위반한다
    /// ("Instruction does not dominate all uses"). 구성 내부에
    /// 바인딩되는 이름은 제외 — 분기별 중간 승격이 처리한다.
    fn pre_promote_if(
        &mut self,
        condition: &HExpr,
        then_branch: &HBlock,
        else_branch: Option<&HBlock>,
    ) {
        let mut bound = std::collections::HashSet::new();
        hir_bound_names_block(then_branch, &mut bound);
        if let Some(el) = else_branch {
            hir_bound_names_block(el, &mut bound);
        }
        let mut names: Vec<co_symbol::SymbolId> = Vec::new();
        hir_collect_captures_expr(condition, &mut names);
        hir_collect_captures_block(then_branch, &mut names);
        if let Some(el) = else_branch {
            hir_collect_captures_block(el, &mut names);
        }
        self.pre_promote_names(names, &bound);
    }

    fn pre_promote_match(&mut self, scrutinee: &HExpr, arms: &[MatchArm]) {
        let mut bound = std::collections::HashSet::new();
        for arm in arms {
            hir_bound_names_pat(&arm.pattern, &mut bound);
            if let Some(g) = &arm.guard {
                hir_bound_names_expr(g, &mut bound);
            }
            hir_bound_names_expr(&arm.body, &mut bound);
        }
        let mut names: Vec<co_symbol::SymbolId> = Vec::new();
        hir_collect_captures_expr(scrutinee, &mut names);
        hir_collect_captures_arms(arms, &mut names);
        self.pre_promote_names(names, &bound);
    }

    fn pre_promote_try(
        &mut self,
        body: &HBlock,
        handler: Option<&HBlock>,
        finally: Option<&HBlock>,
    ) {
        let mut bound = std::collections::HashSet::new();
        hir_bound_names_block(body, &mut bound);
        if let Some(h) = handler {
            hir_bound_names_block(h, &mut bound);
        }
        if let Some(f) = finally {
            hir_bound_names_block(f, &mut bound);
        }
        let mut names: Vec<co_symbol::SymbolId> = Vec::new();
        hir_collect_captures_block(body, &mut names);
        if let Some(h) = handler {
            hir_collect_captures_block(h, &mut names);
        }
        if let Some(f) = finally {
            hir_collect_captures_block(f, &mut names);
        }
        self.pre_promote_names(names, &bound);
    }

    /// `&&`/`||`의 rhs는 조건부 블록에서 평가된다 — rhs 안 람다의
    /// ByRef 캡처를 미리 셀화해 rhs 블록에 갇힌 SSA가 병합점 사용을
    /// 오염시키지 않게 한다. rhs 내부 바인딩은 제외.
    fn pre_promote_logical_rhs(&mut self, rhs: &HExpr) {
        let mut bound = std::collections::HashSet::new();
        hir_bound_names_expr(rhs, &mut bound);
        let mut names: Vec<co_symbol::SymbolId> = Vec::new();
        hir_collect_captures_expr(rhs, &mut names);
        self.pre_promote_names(names, &bound);
    }

    fn emit_block(&mut self, block: &HBlock) -> Result<()> {
        let scope = self.scope_snapshot();
        let len = block.statements.len();
        for (i, stmt) in block.statements.iter().enumerate() {
            self.emit_stmt(stmt)?;
            // 런타임 오류 포착 — co:raise가 exc_value를 세팅하고 더미를
            // 반환한 뒤 문장 경계에서 검사해 핸들러/bail로 분기한다
            // (인터프리터/VM의 즉시 오류와 문장 단위로 동일 의미론).
            if !self.terminated() {
                self.emit_exc_check();
            }
            // Statements after a terminator (e.g. code after return/break)
            // must live in a fresh block for IR validity.
            if self.terminated() && i + 1 < len {
                let label = self.fresh_label("dead");
                self.start_block(label);
            }
        }
        if let Some(expr) = &block.expr {
            self.compile_expr(expr)?;
        }
        self.scope_restore(scope);
        Ok(())
    }

    fn emit_stmt(&mut self, stmt: &HStmt) -> Result<()> {
        match stmt {
            HStmt::Let { name, value, .. } => {
                // 구조체 타입 추적 — `let p = Point{..}` / `let q = p`의
                // 경우 지역 → 타입 이름 심볼을 기록해 미해석 메서드 호출을
                // impl 테이블에서 이름으로 해석한다.
                let tracked_ty = self.expr_type_name_sym(value);
                let tracked_elem = self.expr_elem_type_name_sym(value);
                let tracked_payload = self.expr_payload_type_name_sym(value);
                // 재귀 람다 자기 참조 — init 안 람다가 name을 캡처하면
                // 슬롯을 init 평가 전에 등록한다. ByRef 캡처는 지역
                // alloca를 힙 셀로 승격해 StoreLocal 이후 클로저가 자기
                // 자신을 읽는다(인터프리터/VM의 지연 바인딩과 동일
                // 의미론). 람다 밖에서도 name이 자유 참조되거나 init
                // 결과 타입이 클로저로 확정되지 않으면 선행 등록을
                // 포기해 기존 명시 오류를 유지한다.
                let early_ty = {
                    let scan = hir_scan_let_init(value, *name);
                    if scan.lambda_free && !scan.outside_free {
                        hir_closure_result_ty(value)
                    } else {
                        None
                    }
                };
                if let Some(ty) = early_ty {
                    // 재할당 대상이면 early 슬롯도 Value 박스여야 한다 —
                    // 최종 바인딩이 Value 슬롯을 만들 때 alloca 재사용이
                    // 성립하고, init 안 람다가 캡처한 선행 alloca와
                    // 본문의 최신 슬롯이 같은 셀을 가리킨다.
                    let ty = if self.dyn_syms.contains(name) {
                        VTy::Value
                    } else {
                        ty
                    };
                    let a = self.fresh();
                    self.emit_alloca(&a, ty.ir());
                    self.locals.insert(*name, Slot { alloca: a, ty });
                    self.local_let_depths.insert(*name, self.scope_depth);
                }
                let v = self.compile_expr(value)?;
                let clos = v.clos;
                // 값 의미론: 컬렉션 박스는 바인딩 시점에 깊은 복제 —
                // `let a = xs` 이후 a의 원소 교체가 xs에 영향을 주지 않는다
                // (인터프리터의 Value clone과 동일).
                let v = if v.ty == VTy::Value {
                    self.clone_box(&v)?
                } else {
                    v
                };
                // 재할당 대상 바인딩은 Value 박스 슬롯 — `let x = 1;
                // x = "s"`가 coerce 오류/절단 없이 동작해야 한다
                // (interp/VM 동적 대입 parity). reuse 판정 전에
                // 박스화해 같은 스코프 재선언도 Value끼리 재사용된다.
                let v = if self.dyn_syms.contains(name) && v.ty != VTy::Value {
                    self.box_value(v)?
                } else {
                    v
                };
                // 같은 스코프의 `let` 재선언은 alloca를 재사용한다 —
                // 인터프리터 env 재바인딩과 동일 의미론이라 이미 생성된
                // 클로저가 캡처한 alloca를 통해 최신 값을 본다
                // (`let b = 1; let f = || b; let b = 2` → f() == 2).
                // 타입이 다른 재선언은 alloca 재사용이 불가해 새 바인딩.
                // 블록 스코프(depth가 다른) 섀도잉도 새 alloca.
                let reuse = self
                    .local_let_depths
                    .get(name)
                    .is_some_and(|d| *d == self.scope_depth)
                    .then(|| self.locals.get(name))
                    .flatten()
                    .filter(|s| s.ty == v.ty)
                    .map(|s| s.alloca.clone());
                let (alloca, ty) = match reuse {
                    Some(a) => (a, v.ty),
                    None => {
                        let a = self.fresh();
                        self.emit_alloca(&a, v.ty.ir());
                        (a, v.ty)
                    }
                };
                self.emit(format!("  store {} {}, ptr {}", ty.ir(), v.reg, alloca));
                self.locals.insert(*name, Slot { alloca, ty });
                self.local_let_depths.insert(*name, self.scope_depth);
                match clos {
                    Some(c) => {
                        self.local_closures.insert(*name, c);
                    }
                    None => {
                        self.local_closures.remove(name);
                    }
                }
                match tracked_ty {
                    Some(ty) => {
                        self.local_types.insert(*name, ty);
                    }
                    None => {
                        self.local_types.remove(name);
                    }
                }
                match tracked_elem {
                    Some(ty) => {
                        self.local_elem_types.insert(*name, ty);
                    }
                    None => {
                        self.local_elem_types.remove(name);
                    }
                }
                match tracked_payload {
                    Some(ty) => {
                        self.local_payload_types.insert(*name, ty);
                    }
                    None => {
                        self.local_payload_types.remove(name);
                    }
                }
                Ok(())
            }
            HStmt::Assign { target, value, .. } => {
                match target {
                    HExpr::Index { .. } | HExpr::Field { .. } => {
                        self.compile_index_store(target, value)?;
                        Ok(())
                    }
                    HExpr::Var { name, .. } => match self.locals.get(name) {
                        Some(slot) => {
                            let alloca = slot.alloca.clone();
                            let ty = slot.ty;
                            let v = self.compile_expr(value)?;
                            let clos = v.clos;
                            let v = if ty == VTy::Value && v.ty == VTy::Value {
                                self.clone_box(&v)?
                            } else {
                                self.coerce(v, ty)?
                            };
                            self.emit(format!("  store {} {}, ptr {}", ty.ir(), v.reg, alloca));
                            match clos {
                                Some(c) => {
                                    self.local_closures.insert(*name, c);
                                }
                                None => {
                                    self.local_closures.remove(name);
                                }
                            }
                            Ok(())
                        }
                        None => {
                            // 가변 전역 또는 builtin 섀도 전역 대입 —
                            // 스토리지에 store. const도 인터프리터/VM에서
                            // 대입 가능하므로 mutable 플래그와 무관하게
                            // 동일 처리. builtin 이름(`len = 5`)은
                            // env.assign가 builtin 바인딩을 덮어쓰는
                            // 인터프리터 의미론을 재현하는 섀도를 만든다.
                            let mut slot =
                                self.mutable_globals.get(name).map(|(_, gname, gty)| Slot {
                                    alloca: gname.clone(),
                                    ty: *gty,
                                });
                            if slot.is_none() {
                                slot = self.builtin_shadow_slot(*name);
                            }
                            match slot {
                                Some(slot) => {
                                    let v = self.compile_expr(value)?;
                                    let v = if slot.ty == VTy::Value && v.ty == VTy::Value {
                                        self.clone_box(&v)?
                                    } else {
                                        self.coerce(v, slot.ty)?
                                    };
                                    self.emit(format!(
                                        "  store {} {}, ptr {}",
                                        slot.ty.ir(),
                                        v.reg,
                                        slot.alloca
                                    ));
                                    Ok(())
                                }
                                None => Err(LlvmError::UnknownFunction(format!(
                                    "assignment to unknown variable '{}'",
                                    self.symbols.resolve(*name)
                                ))),
                            }
                        }
                    },
                    _ => {
                        // 인터프리터 assign_to `_` 팔 — 대상을 평가하지
                        // 않고 값을 먼저 평가한 뒤 런타임 오류(catchable).
                        let _ = self.compile_expr(value)?;
                        let _ =
                            self.emit_type_error("assignment to non-variable target not supported");
                        Ok(())
                    }
                }
            }
            HStmt::Expr { expr, .. } => {
                self.compile_expr(expr)?;
                Ok(())
            }
            HStmt::Return { value, .. } => {
                // 반환값을 ret 없이 IrValue로 계산한다 — finally 언와인드
                // 동안 alloca에 보존해야 하기 때문(인터프리터/바이트코드와
                // 동일하게 반환식은 핸들러 장전 상태로 평가된다).
                let ret_v: IrValue = if self.cur_fn_boxed_ret {
                    // boxed-return 규약 — argbuf와 동일하게 %co.value
                    // 박스의 ptrtoint을 i64로 반환한다.
                    match value {
                        Some(e) => {
                            let v = self.compile_expr(e)?;
                            let boxed = self.coerce(v, VTy::Value)?;
                            let pi = self.fresh();
                            self.emit(format!("  {} = ptrtoint ptr {} to i64", pi, boxed.reg));
                            IrValue::new(VTy::I64, pi)
                        }
                        None => {
                            let unit = self.emit_unit_box()?;
                            let pi = self.fresh();
                            self.emit(format!("  {} = ptrtoint ptr {} to i64", pi, unit.reg));
                            IrValue::new(VTy::I64, pi)
                        }
                    }
                } else {
                    match value {
                        Some(e) => {
                            let v = self.compile_expr(e)?;
                            self.coerce(v, VTy::I64)?
                        }
                        None => IrValue::new(VTy::I64, "0"),
                    }
                };
                if self.finally_stack.is_empty() {
                    self.emit_term(format!("  ret {} {}", ret_v.ty.ir(), ret_v.reg));
                    return Ok(());
                }
                // try-finally 안 — 값을 보존하고 모든 finally를 실행한 뒤 ret.
                let slot = self.fresh();
                self.emit_alloca(&slot, ret_v.ty.ir());
                self.emit(format!(
                    "  store {} {}, ptr {}",
                    ret_v.ty.ir(),
                    ret_v.reg,
                    slot
                ));
                self.emit_finally_unwind(0)?;
                if !self.terminated() {
                    let r = self.fresh();
                    self.emit(format!("  {} = load {}, ptr {}", r, ret_v.ty.ir(), slot));
                    self.emit_term(format!("  ret {} {}", ret_v.ty.ir(), r));
                }
                Ok(())
            }
            HStmt::Break { value, .. } => {
                // `break <expr>` — 표현식 위치 루프는 값을 결과
                // 슬롯에 박스 저장(인터프리터 bv.unwrap_or(v)와
                // 동일). 문장 위치 루프는 값을 평가만 하고 폐기 —
                // 부수효과는 보존한다.
                let (break_label, result_slot, from) = match self.loop_stack.last() {
                    Some(l) => (
                        l.break_label.clone(),
                        l.result_slot.clone(),
                        l.finally_depth,
                    ),
                    None => return Err(LlvmError::Unsupported("break outside loop".into())),
                };
                if self.terminated() {
                    return Ok(());
                }
                if let Some(v) = value {
                    let ev = self.compile_expr(v)?;
                    let bv = self.box_value(ev)?;
                    if let Some(slot) = &result_slot {
                        self.emit(format!("  store ptr {}, ptr {}", bv.reg, slot));
                    }
                }
                if self.finally_stack.len() > from {
                    self.emit_finally_unwind(from)?;
                }
                if !self.terminated() {
                    self.emit_term(format!("  br label %{}", break_label));
                }
                Ok(())
            }
            HStmt::Continue { .. } => {
                let Some(l) = self.loop_stack.last() else {
                    return Err(LlvmError::Unsupported("continue outside loop".into()));
                };
                let target = l.continue_label.clone();
                let from = l.finally_depth;
                if !self.terminated() {
                    if self.finally_stack.len() > from {
                        self.emit_finally_unwind(from)?;
                    }
                    if !self.terminated() {
                        self.emit_term(format!("  br label %{}", target));
                    }
                }
                Ok(())
            }
            HStmt::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                self.pre_promote_if(condition, then_branch, else_branch.as_ref());
                let then_l = self.fresh_label("if.then");
                let else_l = self.fresh_label("if.else");
                let end_l = self.fresh_label("if.end");
                let has_else = else_branch.is_some();

                let cond = self.compile_expr(condition)?;
                let cond = self.emit_to_i1(cond)?;

                if has_else {
                    self.emit_term(format!(
                        "  br i1 {}, label %{}, label %{}",
                        cond.reg, then_l, else_l
                    ));
                } else {
                    self.emit_term(format!(
                        "  br i1 {}, label %{}, label %{}",
                        cond.reg, then_l, end_l
                    ));
                }

                self.start_block(then_l);
                self.emit_block(then_branch)?;
                if !self.terminated() {
                    self.emit_term(format!("  br label %{}", end_l));
                }

                if let Some(els) = else_branch {
                    self.start_block(else_l);
                    self.emit_block(els)?;
                    if !self.terminated() {
                        self.emit_term(format!("  br label %{}", end_l));
                    }
                }

                self.start_block(end_l);
                Ok(())
            }
            HStmt::While {
                condition, body, ..
            } => {
                // 조건/본문의 ByRef 캡처를 루프 진입 전에 셀화 — 조건
                // 블록이 본문보다 먼저 emit돼 중간 승격이 소급되지 않는다.
                self.pre_promote_while_captures(condition, body);
                let cond_l = self.fresh_label("while.cond");
                let body_l = self.fresh_label("while.body");
                let end_l = self.fresh_label("while.end");

                self.emit_term(format!("  br label %{}", cond_l));
                self.start_block(cond_l.clone());
                let cond = self.compile_expr(condition)?;
                let cond = self.emit_to_i1(cond)?;
                self.emit_term(format!(
                    "  br i1 {}, label %{}, label %{}",
                    cond.reg, body_l, end_l
                ));

                self.start_block(body_l.clone());
                self.loop_stack.push(LoopCtx {
                    continue_label: cond_l.clone(),
                    break_label: end_l.clone(),
                    result_slot: None,
                    finally_depth: self.finally_stack.len(),
                });
                let r = self.emit_block(body);
                self.loop_stack.pop();
                r?;
                if !self.terminated() {
                    self.emit_term(format!("  br label %{}", cond_l));
                }

                self.start_block(end_l);
                Ok(())
            }
            HStmt::Loop { body, .. } => {
                self.pre_promote_loop_captures(body, &[]);
                let body_l = self.fresh_label("loop.body");
                let end_l = self.fresh_label("loop.end");

                self.emit_term(format!("  br label %{}", body_l));
                self.start_block(body_l.clone());
                self.loop_stack.push(LoopCtx {
                    continue_label: body_l.clone(),
                    break_label: end_l.clone(),
                    result_slot: None,
                    finally_depth: self.finally_stack.len(),
                });
                let r = self.emit_block(body);
                self.loop_stack.pop();
                r?;
                if !self.terminated() {
                    self.emit_term(format!("  br label %{}", body_l));
                }

                self.start_block(end_l);
                Ok(())
            }
            HStmt::For {
                variable,
                iterator,
                body,
                ..
            } => {
                let _ = self.emit_for(*variable, iterator, body, None)?;
                Ok(())
            }
            HStmt::Match {
                scrutinee, arms, ..
            } => {
                self.compile_match(scrutinee, arms, false)?;
                Ok(())
            }
            HStmt::Block { block, .. } => self.emit_block(block),
        }
    }

    /// Desugar `for v in a..b` into a while loop. Only range iterators
    /// (`Range { start, end }`) are supported in this prototype.
    /// `result_slot`이 Some이면 표현식 위치 for — 본문을 추적 컴파일해
    /// 반복마다 결과 슬롯에 저장하고, 종료 시 슬롯 값을 읽어 반환한다.
    fn emit_for(
        &mut self,
        variable: co_symbol::SymbolId,
        iterator: &HExpr,
        body: &HBlock,
        result_slot: Option<String>,
    ) -> Result<Option<IrValue>> {
        let (start, end, inclusive) = match iterator {
            HExpr::Range {
                start: Some(s),
                end: Some(e),
                inclusive,
                ..
            } => (s, e, *inclusive),
            // 그 외 이터러블(변수·호출 결과·범위 값·컬렉션)은 런타임
            // iter_collect로 리스트로 구체화해 순회한다 — 인터프리터의
            // iter_to_vec와 동일 의미론.
            _ => return self.emit_for_collect(variable, iterator, body, result_slot),
        };
        let scope = self.scope_snapshot();

        let cond_l = self.fresh_label("for.cond");
        let body_l = self.fresh_label("for.body");
        let step_l = self.fresh_label("for.step");
        let end_l = self.fresh_label("for.end");

        // 숨은 카운터 + 사용자 변수 분리 — 본문에서 `i = i + 10` 같은
        // 재할당이 반복 횟수에 영향을 주지 않도록(인터프리터/VM의
        // 반복별 새 바인딩 의미론) 카운터는 별도 alloca로 둔다.
        let sv = self.compile_expr(start)?;
        let sv = self.coerce(sv, VTy::I64)?;
        let cnt_alloca = self.fresh();
        self.emit_alloca(&cnt_alloca, "i64");
        self.emit(format!("  store i64 {}, ptr {}", sv.reg, cnt_alloca));
        // 본문에서 재할당되는 순회 변수는 Value 박스 슬롯 —
        // `for i in 0..3 { i = "s" }`가 coerce 오류 없이 동작해야
        // 한다(interp/VM 동적 대입 parity). 미재할당 변수는 i64 유지.
        let var_dyn = self.dyn_syms.contains(&variable);
        let var_alloca = self.fresh();
        self.emit_alloca(&var_alloca, if var_dyn { "ptr" } else { "i64" });
        self.locals.insert(
            variable,
            Slot {
                alloca: var_alloca.clone(),
                ty: if var_dyn { VTy::Value } else { VTy::I64 },
            },
        );

        // hidden end slot
        let ev = self.compile_expr(end)?;
        let ev = self.coerce(ev, VTy::I64)?;
        let end_alloca = self.fresh();
        self.emit_alloca(&end_alloca, "i64");
        self.emit(format!("  store i64 {}, ptr {}", ev.reg, end_alloca));

        // 본문의 ByRef 캡처(루프 바깥 변수)를 cond emit 전에 셀화하고,
        // cond/step은 승격 후의 실제 슬롯(셀 또는 alloca)을 통해 접근한다.
        // 순회 변수는 반복마다 새 바인딩 — bound에 넣어 선승격에서 제외.
        self.pre_promote_loop_captures(body, std::slice::from_ref(&variable));
        let var_slot = self
            .locals
            .get(&variable)
            .map(|s| s.alloca.clone())
            .unwrap_or_else(|| var_alloca.clone());

        self.emit_term(format!("  br label %{}", cond_l));
        self.start_block(cond_l.clone());
        let cur = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", cur, cnt_alloca));
        let lim = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", lim, end_alloca));
        let cmp = self.fresh();
        self.emit(format!(
            "  {} = icmp {} i64 {}, {}",
            cmp,
            if inclusive { "sle" } else { "slt" },
            cur,
            lim
        ));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            cmp, body_l, end_l
        ));

        self.start_block(body_l.clone());
        // 반복마다 순회 변수를 카운터 값으로 새로 바인딩 — emit_for_collect의
        // list_slot store와 동일 위치. 본문의 재할당/캡처는 이 반복의
        // 바인딩에만 영향을 준다.
        let bv = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", bv, cnt_alloca));
        if var_dyn {
            // Value 슬롯 — 반복마다 새 박스를 만들어 카운터 값을 담는다.
            self.uses_rt = true;
            let bb = self.fresh();
            self.emit(format!("  {} = call ptr @\"co:box_i64\"(i64 {})", bb, bv));
            self.emit(format!("  store ptr {}, ptr {}", bb, var_slot));
        } else {
            self.emit(format!("  store i64 {}, ptr {}", bv, var_slot));
        }
        self.loop_stack.push(LoopCtx {
            continue_label: step_l.clone(),
            break_label: end_l.clone(),
            result_slot: result_slot.clone(),
            finally_depth: self.finally_stack.len(),
        });
        let r = match &result_slot {
            Some(slot) => self.emit_track_body(body, slot),
            None => self.emit_block(body),
        };
        self.loop_stack.pop();
        r?;
        if !self.terminated() {
            self.emit_term(format!("  br label %{}", step_l));
        }

        self.start_block(step_l);
        let cur2 = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", cur2, cnt_alloca));
        let inc = self.fresh();
        self.emit(format!("  {} = add i64 {}, 1", inc, cur2));
        self.emit(format!("  store i64 {}, ptr {}", inc, cnt_alloca));
        self.emit_term(format!("  br label %{}", cond_l));

        self.start_block(end_l);
        // 순회 변수는 루프 스코프 — 인터프리터와 동일하게 루프 종료 후
        // 바인딩을 해제한다(이전엔 함수 끝까지 누수됐다).
        self.scope_restore(scope);
        if let Some(slot) = result_slot {
            // for 표현식 — 조건 종료·break 모두 마지막 반복의 본문
            // 값(슬롯에 이미 있음). 0회 반복이면 초기 Unit.
            let out = self.fresh();
            self.emit(format!("  {} = load ptr, ptr {}", out, slot));
            return Ok(Some(IrValue::new(VTy::Value, out)));
        }
        Ok(None)
    }

    /// `for v in <expr>` 일반 경로 — 이터러블을 `co:iter_collect`로
    /// 리스트 헤더로 구체화한 뒤 인덱스로 순회한다. 순회 변수는
    /// 박스된 %co.value ptr(VTy::Value)이다.
    fn emit_for_collect(
        &mut self,
        variable: co_symbol::SymbolId,
        iterator: &HExpr,
        body: &HBlock,
        result_slot: Option<String>,
    ) -> Result<Option<IrValue>> {
        self.uses_rt = true;
        let scope = self.scope_snapshot();
        let iv = self.compile_expr(iterator)?;
        // 문자열 리터럴은 날 ptr(VTy::Ptr) — 박스해서 태그 4 값으로 만든다.
        let iv = if iv.ty == VTy::Ptr {
            self.uses_rt = true;
            let b = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:box_str\"(ptr {})",
                b, iv.reg
            ));
            IrValue::new(VTy::Value, b)
        } else {
            iv
        };
        if iv.ty != VTy::Value {
            // 비컬렉션 순회 — 인터프리터/VM은 런타임 오류(catchable).
            // 본문은 반복 시작 전 실패로 실행되지 않으므로 raise만 방출.
            return Ok(Some(self.emit_type_error("for over non-collection value")));
        }
        let cond_l = self.fresh_label("for.cond");
        let body_l = self.fresh_label("for.body");
        let step_l = self.fresh_label("for.step");
        let end_l = self.fresh_label("for.end");
        let chan_init_l = self.fresh_label("for.chaninit");
        let chan_loop_l = self.fresh_label("for.chanloop");
        let chan_body_l = self.fresh_label("for.chanbody");
        let coll_l = self.fresh_label("for.coll");

        let idx_alloca = self.fresh();
        self.emit_alloca(&idx_alloca, "i64");
        self.emit(format!("  store i64 0, ptr {}", idx_alloca));
        let var_alloca = self.fresh();
        self.emit_alloca(&var_alloca, "ptr");
        self.emit(format!("  store ptr null, ptr {}", var_alloca));
        self.locals.insert(
            variable,
            Slot {
                alloca: var_alloca.clone(),
                ty: VTy::Value,
            },
        );
        // 순회 변수의 원소 타입을 local_types에 등록 — `[Pt{..}]` 순회
        // 변수 `p`의 `p.method()`가 impl을 이름으로 해석할 수 있게 한다.
        match self.expr_elem_type_name_sym(iterator) {
            Some(ty) => {
                self.local_types.insert(variable, ty);
            }
            None => {
                self.local_types.remove(&variable);
            }
        }

        // 본문의 ByRef 캡처(루프 바깥 변수)를 cond emit 전에 셀화 —
        // 승격되면 아래 반복당 바인딩 store는 셀 포인터를 향해야 한다.
        // 순회 변수는 반복마다 새 바인딩 — bound에 넣어 선승격에서 제외.
        self.pre_promote_loop_captures(body, std::slice::from_ref(&variable));
        let var_slot = self
            .locals
            .get(&variable)
            .map(|s| s.alloca.clone())
            .unwrap_or_else(|| var_alloca.clone());

        // 채널 for-in — iterable의 타입은 컴파일 타임에 없으므로 태그14
        // (채널 박스) 여부로 런타임 분기한다. 채널은 비종결 스트림이라
        // iter_collect/인덱스 순회가 불가해 co:chan_iter_next 블로킹
        // 수신 루프로 내린다(인터프리터 chan_recv_blocking·VM
        // chan_iter_next와 동일 의미론: 닫힘+소진 시 종료). 수신 대기는
        // co:pass/co:deadlock 태스크 런타임에 의존하므로 uses_async를
        // 강제한다 — async fn 없는 채널 프로그램에서도 ASYNC_RT가
        // 방출돼 co:chan_iter_next의 참조가 해석된다.
        self.uses_async = true;
        let ch_alloca = self.fresh();
        self.emit_alloca(&ch_alloca, "ptr");
        let tagp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 0, i32 0",
            tagp, iv.reg
        ));
        let tagv = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", tagv, tagp));
        let isch = self.fresh();
        self.emit(format!("  {} = icmp eq i64 {}, 14", isch, tagv));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            isch, chan_init_l, coll_l
        ));

        // ---- 채널 순회 경로 ----
        self.start_block(chan_init_l.clone());
        self.emit(format!("  store ptr {}, ptr {}", iv.reg, ch_alloca));
        self.emit_term(format!("  br label %{}", chan_loop_l));

        self.start_block(chan_loop_l.clone());
        let chv = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", chv, ch_alloca));
        let rn = self.fresh();
        self.emit(format!(
            "  {} = call {{ ptr, i1 }} @\"co:chan_iter_next\"(ptr {})",
            rn, chv
        ));
        // 수신 대기 중 태스크 에러는 exc 채널로 전파된다 — 호출 후 검사.
        self.emit_exc_check();
        let cval = self.fresh();
        self.emit(format!("  {} = extractvalue {{ ptr, i1 }} {}, 0", cval, rn));
        let chas = self.fresh();
        self.emit(format!("  {} = extractvalue {{ ptr, i1 }} {}, 1", chas, rn));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            chas, chan_body_l, end_l
        ));

        self.start_block(chan_body_l.clone());
        self.emit(format!("  store ptr {}, ptr {}", cval, var_slot));
        self.loop_stack.push(LoopCtx {
            continue_label: chan_loop_l.clone(),
            break_label: end_l.clone(),
            result_slot: result_slot.clone(),
            finally_depth: self.finally_stack.len(),
        });
        let rc = match &result_slot {
            Some(slot) => self.emit_track_body(body, slot),
            None => self.emit_block(body),
        };
        self.loop_stack.pop();
        rc?;
        if !self.terminated() {
            self.emit_term(format!("  br label %{}", chan_loop_l));
        }

        // ---- 컬렉션 순회 경로 ----
        self.start_block(coll_l.clone());
        let h = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:iter_collect\"(ptr {})",
            h, iv.reg
        ));
        let lenp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.list, ptr {}, i64 0, i32 0",
            lenp, h
        ));
        let lenv = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", lenv, lenp));

        self.emit_term(format!("  br label %{}", cond_l));
        self.start_block(cond_l.clone());
        let i = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", i, idx_alloca));
        let cmp = self.fresh();
        self.emit(format!("  {} = icmp slt i64 {}, {}", cmp, i, lenv));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            cmp, body_l, end_l
        ));

        self.start_block(body_l.clone());
        // 현재 원소를 순회 변수에 바인딩 — list_slot이 요소의 %co.value
        // 슬롯 ptr을 반환하므로 그대로 저장한다(인터프리터의 값 공유와 동일).
        let slot = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:list_slot\"(ptr {}, i64 {})",
            slot, h, i
        ));
        self.emit(format!("  store ptr {}, ptr {}", slot, var_slot));
        self.loop_stack.push(LoopCtx {
            continue_label: step_l.clone(),
            break_label: end_l.clone(),
            result_slot: result_slot.clone(),
            finally_depth: self.finally_stack.len(),
        });
        let r = match &result_slot {
            Some(slot) => self.emit_track_body(body, slot),
            None => self.emit_block(body),
        };
        self.loop_stack.pop();
        r?;
        if !self.terminated() {
            self.emit_term(format!("  br label %{}", step_l));
        }

        self.start_block(step_l);
        let i2 = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", i2, idx_alloca));
        let inc = self.fresh();
        self.emit(format!("  {} = add i64 {}, 1", inc, i2));
        self.emit(format!("  store i64 {}, ptr {}", inc, idx_alloca));
        self.emit_term(format!("  br label %{}", cond_l));

        self.start_block(end_l);
        self.scope_restore(scope);
        if let Some(slot) = result_slot {
            let out = self.fresh();
            self.emit(format!("  {} = load ptr, ptr {}", out, slot));
            return Ok(Some(IrValue::new(VTy::Value, out)));
        }
        Ok(None)
    }

    /// `a..b` / `a..=b` 범위 값 생성 — 시작·끝 생략 시 0(인터프리터와 동일).
    /// 결괏값은 태그 9 박스 ptr(VTy::Value).
    fn compile_range_expr(
        &mut self,
        start: Option<&HExpr>,
        end: Option<&HExpr>,
        inclusive: bool,
    ) -> Result<IrValue> {
        self.uses_rt = true;
        let sv = match start {
            Some(e) => {
                let v = self.compile_expr(e)?;
                self.coerce(v, VTy::I64)?
            }
            None => IrValue::new(VTy::I64, "0"),
        };
        let ev = match end {
            Some(e) => {
                let v = self.compile_expr(e)?;
                self.coerce(v, VTy::I64)?
            }
            None => IrValue::new(VTy::I64, "0"),
        };
        let out = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:range_new\"(i64 {}, i64 {}, i64 {})",
            out,
            sv.reg,
            ev.reg,
            if inclusive { 1 } else { 0 }
        ));
        Ok(IrValue::new(VTy::Value, out))
    }

    /// `lhs .. rhs` / `lhs ..= rhs` 이항 범위 — compile_range_expr와 동일.
    fn compile_range_binop(
        &mut self,
        lhs: &HExpr,
        rhs: &HExpr,
        inclusive: bool,
    ) -> Result<IrValue> {
        self.uses_rt = true;
        let lv = self.compile_expr(lhs)?;
        let l = self.coerce(lv, VTy::I64)?;
        let rv = self.compile_expr(rhs)?;
        let r = self.coerce(rv, VTy::I64)?;
        let out = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:range_new\"(i64 {}, i64 {}, i64 {})",
            out,
            l.reg,
            r.reg,
            if inclusive { 1 } else { 0 }
        ));
        Ok(IrValue::new(VTy::Value, out))
    }

    // ---------- expressions ----------

    /// wasm GC 루트 스필 — 포인터성 SSA 결과를 alloca 슬롯에 한 번 더
    /// 저장해 선형 메모리([0,heap_lo) 전수 스캔)에 루트를 남긴다. wasm은
    /// 보수적 스택 스캔이 불가하므로 wasm 로컬/레지스터에만 있는 포인터는
    /// GC에 보이지 않는다. 슬롯은 emit_alloca가 co:gc.pinned로 escape
    /// 시켜 승격을 막는다. 네이티브는 스택 스캔이 커버하므로 스킵.
    fn gc_spill_value(&mut self, v: &IrValue) {
        if !self.is_wasm() || self.terminated() || self.entry_alloca_pos.is_none() {
            return;
        }
        let carries = matches!(v.ty, VTy::I64 | VTy::I32 | VTy::Ptr | VTy::Value);
        if !carries || !v.reg.starts_with('%') {
            return;
        }
        let slot = self.fresh();
        let ir = v.ty.ir();
        self.emit_alloca(&slot, ir);
        self.emit(format!("  store {} {}, ptr {}", ir, v.reg, slot));
    }

    fn compile_expr(&mut self, expr: &HExpr) -> Result<IrValue> {
        let v = self.compile_expr_inner(expr)?;
        self.gc_spill_value(&v);
        Ok(v)
    }

    fn compile_expr_inner(&mut self, expr: &HExpr) -> Result<IrValue> {
        match expr {
            HExpr::Literal { value, .. } => Ok(self.compile_literal(value)),
            HExpr::Var { name, .. } => match self.locals.get(name) {
                Some(slot) => {
                    let alloca = slot.alloca.clone();
                    let ty = slot.ty;
                    let r = self.fresh();
                    self.emit(format!("  {} = load {}, ptr {}", r, ty.ir(), alloca));
                    let mut v = IrValue::new(ty, r);
                    // clos 메타데이터는 raw i64 클로저 핸들 전용 —
                    // Value 박스 슬롯(재할당 대상 바인딩)이면 박스 안의
                    // tag13 페이로드를 가리키는 것이라 i64 핸들이 아니다.
                    // print_value/간접 호출의 동적 태그 경로가 처리한다.
                    if ty == VTy::I64 {
                        v.clos = self.local_closures.get(name).copied();
                    }
                    Ok(v)
                }
                None => {
                    // 네임드 함수를 값으로 참조 — `let f = add1`,
                    // `apply(add1, x)` 등. 클로저 ABI와 호환되는 thunk
                    // 객체({magic, fnptr})를 만들어 i64 값으로 반환한다.
                    let fname = self.symbols.resolve(*name).to_string();
                    if self.funcs.contains_key(&fname) && !fname.starts_with("__co_async_") {
                        if self.async_fns.contains(&fname) {
                            return self.emit_async_fn_value(&fname);
                        }
                        return self.emit_fn_value(&fname);
                    }
                    // 가변 전역 저장소 — 스토리지에서 로드한다.
                    // 초기화 함수 진행 중에는 자신/이후 전역 참조를
                    // 차단해 인터프리터의 순차 평가와 동일하게 한다.
                    if let Some((gidx, gname, gty)) = self.mutable_globals.get(name).cloned() {
                        if self.shadow_gis.contains(&gidx) {
                            // builtin 섀도 — null(미대입)이면 builtin
                            // thunk로 폴백하는 동적 조회(interp/VM env와
                            // 동일). 초기화 순서 가드는 적용하지 않는다.
                            return self.emit_shadow_value(*name);
                        }
                        if let Some(fi) = self.global_init_active {
                            if gidx >= fi {
                                return Err(LlvmError::UnknownFunction(format!(
                                    "unknown variable '{}'",
                                    self.symbols.resolve(*name)
                                )));
                            }
                        }
                        // 런타임 가드 — 전역 초기화 도중 호출된 함수가
                        // 아직 초기화되지 않은(ord >= 현재 인덱스) 전역을
                        // 읽으면 인터프리터/VM처럼 오류로 종료한다.
                        // 초기화 밖에서는 active=0이라 fast path로 진행.
                        self.uses_rt = true;
                        let act = self.fresh();
                        self.emit(format!("  {} = load i64, ptr @\"co:gi_active\"", act));
                        let nz = self.fresh();
                        self.emit(format!("  {} = icmp ne i64 {}, 0", nz, act));
                        let slow_l = self.fresh_label("gi.chk");
                        let fast_l = self.fresh_label("gi.ok");
                        let end_l = self.fresh_label("gi.end");
                        self.emit_term(format!(
                            "  br i1 {}, label %{}, label %{}",
                            nz, slow_l, fast_l
                        ));
                        self.start_block(fast_l.clone());
                        let vfast = self.fresh();
                        self.emit(format!("  {} = load {}, ptr {}", vfast, gty.ir(), gname));
                        self.emit(format!("  br label %{}", end_l));
                        self.start_block(slow_l);
                        let idx = self.fresh();
                        self.emit(format!("  {} = load i64, ptr @\"co:gi_idx\"", idx));
                        let bad = self.fresh();
                        self.emit(format!("  {} = icmp sge i64 {}, {}", bad, gidx, idx));
                        let die_l = self.fresh_label("gi.die");
                        let ok_l = self.fresh_label("gi.ok2");
                        self.emit_term(format!(
                            "  br i1 {}, label %{}, label %{}",
                            bad, die_l, ok_l
                        ));
                        self.start_block(die_l);
                        let msg = self.intern_str(&format!(
                            "undefined variable: {}",
                            self.symbols.resolve(*name)
                        ));
                        self.emit(format!("  call void @\"co:die\"(ptr {})", msg));
                        self.emit_term("  unreachable");
                        self.start_block(ok_l.clone());
                        let vok = self.fresh();
                        self.emit(format!("  {} = load {}, ptr {}", vok, gty.ir(), gname));
                        self.emit(format!("  br label %{}", end_l));
                        self.start_block(end_l);
                        let phi = self.fresh();
                        self.emit(format!(
                            "  {} = phi {} [ {}, %{} ], [ {}, %{} ]",
                            phi,
                            gty.ir(),
                            vfast,
                            fast_l,
                            vok,
                            ok_l
                        ));
                        return Ok(IrValue::new(gty, phi));
                    }
                    // const/static 전역 — 값을 사용 지점에서 인라인.
                    // 지역/함수보다 후순위(지역 섀도잉이 우선). 전역
                    // 평가 컨텍스트(global_floor) 안에서는 자신보다
                    // 앞서 선언된 전역만 참조 가능 — 인터프리터의
                    // 순차 평가와 동일(순방향 참조는 미정의 변수).
                    if let Some((gidx, gexpr)) = self.global_values.get(name).cloned() {
                        if gidx >= self.global_floor {
                            return Err(LlvmError::UnknownFunction(format!(
                                "unknown variable '{}'",
                                self.symbols.resolve(*name)
                            )));
                        }
                        if !self.global_active.insert(*name) {
                            return Err(LlvmError::Unsupported(format!(
                                "cyclic global constant '{}'",
                                self.symbols.resolve(*name)
                            )));
                        }
                        let saved_floor = self.global_floor;
                        self.global_floor = gidx;
                        let r = self.compile_expr(&gexpr);
                        self.global_floor = saved_floor;
                        self.global_active.remove(name);
                        return r;
                    }
                    // 빌트인 함수 값 — `let f = char`, `[1,2].map(len)`.
                    // 지역/함수/전역이 우선이고 canonical builtin 표에
                    // 있는 이름만 값으로 materialize한다(interp
                    // BuiltinFunction/VM builtin 값 parity).
                    let canon = self.canonical_builtin_name(&fname).to_string();
                    if Self::builtin_value_arity(&canon).is_some() {
                        return self.emit_builtin_value(&canon);
                    }
                    // 해석 실패 변수 — 인터프리터/VM은 UndefinedVariable
                    // 런타임 오류(catchable). 컴파일 오류 대신 raise 전환.
                    Ok(self.emit_type_error(&format!(
                        "undefined variable: {}",
                        self.symbols.resolve(*name)
                    )))
                }
            },
            HExpr::Binary { op, lhs, rhs, .. } => self.compile_binary(*op, lhs, rhs),
            HExpr::Unary { op, operand, .. } => self.compile_unary(*op, operand),
            HExpr::Call { func, args, .. } => self.compile_call(func, args),
            HExpr::If {
                condition,
                then_branch,
                else_branch,
                type_id,
                ..
            } => {
                self.pre_promote_if(condition, then_branch, else_branch.as_ref());
                let then_l = self.fresh_label("ite.then");
                let else_l = self.fresh_label("ite.else");
                let end_l = self.fresh_label("ite.end");

                let cond = self.compile_expr(condition)?;
                let cond = self.emit_to_i1(cond)?;
                // 혼합 타입 arm 통일 슬롯(try-expr와 동일 규약) — 각 arm이
                // 자연값을 박스해 저장하고, 타입이 엇갈리면 end에서
                // Value로 통일한다. 동일 타입이면 phi fast path.
                let mix_slot = self.fresh();
                self.emit_alloca(&mix_slot, "ptr");
                self.emit_term(format!(
                    "  br i1 {}, label %{}, label %{}",
                    cond.reg, then_l, else_l
                ));

                self.start_block(then_l);
                let then_raw = self.emit_value_block(then_branch, true)?;
                // arm이 throw/return으로 끝나면 미종료 데드 블록의 dummy
                // I64가 실값으로 오인된다 — 조기 종료를 먼저 기록하고
                // 슬롯/phi에서 제외한다(try-expr와 동일 규약).
                let then_div = self.terminated();
                let then_v = if then_div || *type_id == TypeId::ERROR {
                    then_raw
                } else {
                    self.coerce(then_raw, self.vt_of(*type_id)?)?
                };
                let then_end = self.current().label.clone();
                if !then_div {
                    let tb = self.box_value(then_v.clone())?;
                    self.emit(format!("  store ptr {}, ptr {}", tb.reg, mix_slot));
                    self.emit_term(format!("  br label %{}", end_l));
                }

                self.start_block(else_l);
                let else_v = match else_branch {
                    Some(els) => {
                        let er = self.emit_value_block(els, true)?;
                        if self.terminated() {
                            None
                        } else {
                            Some(er)
                        }
                    }
                    None => {
                        // else 없음 — unit(빈 튜플 박스)이 자연스러운 결과.
                        self.uses_rt = true;
                        let h = self.fresh();
                        self.emit(format!("  {} = call ptr @\"co:list_new\"(i64 0)", h));
                        let u = self.fresh();
                        self.emit(format!("  {} = call ptr @\"co:wrap_tuple\"(ptr {})", u, h));
                        Some(IrValue::new(VTy::Value, u))
                    }
                };
                let else_end = self.current().label.clone();
                if let Some(ev) = &else_v {
                    let eb = self.box_value(ev.clone())?;
                    self.emit(format!("  store ptr {}, ptr {}", eb.reg, mix_slot));
                    self.emit_term(format!("  br label %{}", end_l));
                }

                self.start_block(end_l);
                // phi 선행자는 실제로 end에 도달한 arm만 — throw/return으로
                // 끝난 arm의 미도달 블록을 포함하면 invalid IR이 된다.
                // 동일 타입이면 phi fast path, 혼합 타입이면 슬롯의 박스
                // 값을 로드해 Value로 통일한다(coerce 강제 오류/손실 변환
                // 대신 tree/VM 동적 의미론과 동일하게 동작).
                match (&then_div, &else_v) {
                    (false, Some(ev)) if then_v.ty == ev.ty => {
                        let result = self.fresh();
                        self.emit(format!(
                            "  {} = phi {} [ {}, %{} ], [ {}, %{} ]",
                            result,
                            then_v.ty.ir(),
                            then_v.reg,
                            then_end,
                            ev.reg,
                            else_end
                        ));
                        Ok(IrValue::new(then_v.ty, result))
                    }
                    (false, Some(_)) => {
                        let res = self.fresh();
                        self.emit(format!("  {} = load ptr, ptr {}", res, mix_slot));
                        Ok(IrValue::new(VTy::Value, res))
                    }
                    (false, None) => Ok(then_v),
                    (true, Some(ev)) => Ok(ev.clone()),
                    (true, None) => {
                        self.emit_term("  unreachable");
                        Ok(IrValue::new(VTy::I64, "0"))
                    }
                }
            }
            HExpr::Block { block, .. } => {
                // 표현식 위치 루프 — lowering이 `loop/while/for` 식을
                // `Block{[단일 루프 문], expr:None}`으로 생성한다.
                // 본문 마지막 값-생산 문 값을 결과로 하는 interp/VM
                // 규약을 위해 전용 경로로 보낸다.
                if block.expr.is_none() && block.statements.len() == 1 {
                    if let HStmt::Loop { .. } | HStmt::While { .. } | HStmt::For { .. } =
                        &block.statements[0]
                    {
                        return self.compile_loop_expr(&block.statements[0]);
                    }
                }
                let v = self.emit_value_block(block, true)?;
                Ok(v)
            }
            HExpr::Method {
                receiver,
                method,
                args,
                resolved_impl,
                ..
            } => self.compile_method(receiver, *method, args, *resolved_impl),
            HExpr::Field { object, field, .. } => {
                // 구조체/맵 필드 접근(T5) — 박스된 컬렉션의 문자열 키 조회.
                // 인터프리터의 p.x(명명 접근)와 동일한 의미론이다.
                let obj = self.compile_expr(object)?;
                if obj.ty != VTy::Value {
                    // 스칼라/문자열 리터럴의 필드 접근 — 인터프리터/VM은
                    // 런타임 오류(catchable). raise로 전환.
                    return Ok(
                        self.emit_type_error("type mismatch: field access on non-collection")
                    );
                }
                let key = self.str_ptr(self.symbols.resolve(*field));
                self.uses_rt = true;
                let out = self.fresh();
                // co:field_load — enum variant의 `e.0` 위치 필드 접근을
                // 허용하되 `e[0]`/`e["0"]` 인덱스 문법은 거부한다
                // (인터프리터 eval_field/eval_index 구분과 동일).
                self.emit(format!(
                    "  {} = call ptr @\"co:field_load\"(ptr {}, ptr {})",
                    out, obj.reg, key.reg
                ));
                Ok(IrValue::new(VTy::Value, out))
            }
            HExpr::Index { object, index, .. } => {
                let obj = self.compile_expr(object)?;
                if obj.ty == VTy::Ptr {
                    // 문자열 인덱싱 — co:str_char_at이 UTF-8 코드포인트를
                    // box_char로 반환(음수 인덱스·범위 검사는 런타임이 처리).
                    // 결과는 Char이므로 필드1을 i32로 언박스해 돌려준다.
                    let iv = self.compile_expr(index)?;
                    let ii = match iv.ty {
                        VTy::Value => {
                            self.uses_rt = true;
                            let u = self.fresh();
                            self.emit(format!(
                                "  {} = call i64 @\"co:unbox_i64\"(ptr {})",
                                u, iv.reg
                            ));
                            IrValue::new(VTy::I64, u)
                        }
                        _ => self.coerce(iv, VTy::I64)?,
                    };
                    self.uses_rt = true;
                    let chbox = self.fresh();
                    self.emit(format!(
                        "  {} = call ptr @\"co:str_char_at\"(ptr {}, i64 {})",
                        chbox, obj.reg, ii.reg
                    ));
                    let f1p = self.fresh();
                    self.emit(format!(
                        "  {} = getelementptr %co.value, ptr {}, i64 0, i32 1",
                        f1p, chbox
                    ));
                    let cp = self.fresh();
                    self.emit(format!("  {} = load i64, ptr {}", cp, f1p));
                    let ch = self.fresh();
                    self.emit(format!("  {} = trunc i64 {} to i32", ch, cp));
                    return Ok(IrValue::new(VTy::I32, ch));
                }
                if obj.ty != VTy::Value {
                    // 비컬렉션 인덱스 읽기 — 인터프리터는 인덱스 식을
                    // 먼저 평가한 뒤 eval_index에서 실패하므로 부수효과
                    // 보존을 위해 키 컴파일 후 raise.
                    let _ = self.compile_index_key(index)?;
                    return Ok(self.emit_type_error("indexing a non-collection value"));
                }
                self.uses_rt = true;
                let out = self.fresh();
                match self.compile_index_key(index)? {
                    IndexKey::Static(kb, ii) => self.emit(format!(
                        "  {} = call ptr @\"co:index_load\"(ptr {}, ptr {}, i64 {})",
                        out, obj.reg, kb.reg, ii.reg
                    )),
                    IndexKey::Dyn(kb) => self.emit(format!(
                        "  {} = call ptr @\"co:index_load_key\"(ptr {}, ptr {})",
                        out, obj.reg, kb.reg
                    )),
                }
                Ok(IrValue::new(VTy::Value, out))
            }
            HExpr::Tuple { elements, .. } => self.compile_seq_literal(elements, true),
            HExpr::Array { elements, .. } => self.compile_seq_literal(elements, false),
            HExpr::Map { entries, .. } => self.compile_map_literal(entries),
            HExpr::Match {
                scrutinee, arms, ..
            } => self.compile_match(scrutinee, arms, true),
            HExpr::Lambda {
                params,
                body,
                captures,
                span,
                ..
            } => self.compile_lambda(params, body, captures, *span),
            HExpr::Range {
                start,
                end,
                inclusive,
                ..
            } => self.compile_range_expr(start.as_deref(), end.as_deref(), *inclusive),
            HExpr::Try {
                body,
                catch_pat,
                handler,
                finally,
                ..
            } => self.compile_try(body, catch_pat.as_ref(), handler.as_ref(), finally.as_ref()),
            HExpr::Throw { value, .. } => {
                // throw expr — 예외 전역에 박스를 넣고 현재 핸들러(없으면
                // 전파용 bail 블록)로 점프한다. 이 명령 이후는 도달 불가.
                // program_uses_try 프리스캔이 if/match 분기 내부의 throw를
                // 놓칠 수 있으므로 여기서도 플래그를 세운다(전역 선언 게이트).
                self.uses_rt = true;
                self.uses_try = true;
                let v = self.compile_expr(value)?;
                let boxed = self.box_value(v)?;
                let thrown = self.clone_box(&boxed)?;
                self.emit(format!("  store ptr {}, ptr @\"co:exc_value\"", thrown.reg));
                self.emit("  store i64 1, ptr @\"co:exc_thrown\"");
                if let Some(h) = self.try_handlers.last().cloned() {
                    self.emit_term(format!("  br label %{}", h));
                } else {
                    self.ensure_bail();
                    self.emit_term(format!(
                        "  br label %{}",
                        self.fn_bail.clone().expect("set above")
                    ));
                }
                let dead = self.fresh_label("throw.dead");
                self.start_block(dead);
                // 데드 블록을 unreachable로 종료 — compile_try/match/if의
                // phi가 도달 불가 경로의 dummy I64를 실값으로 오인해
                // 타입 강제 coerce("cannot coerce Ptr to I64")하던
                // 버그 방지. 후속 코드는 ensure_open이 새 데드 블록을 연다.
                self.emit_term("  unreachable");
                Ok(IrValue::new(VTy::I64, "0"))
            }
            HExpr::StructLiteral { name, fields, .. } => self.compile_struct_literal(*name, fields),
            HExpr::EnumConstruct {
                type_name,
                variant,
                args,
                bare,
                ..
            } => self.compile_enum_construct(*type_name, *variant, args, *bare),
            HExpr::Error(_) => Err(LlvmError::Unsupported("error expression".into())),
        }
    }

    /// match 문/식 공통 코드젠 — 패턴 테스트 사슬 + 가드 + arm 본문을
    /// 블록으로 펼친다. `want_value`이면 arm 값을 phi로 모아 반환하고,
    /// 아니면(문장형) 값을 버린다. 지원 패턴: Wild/Binding/Lit/Or/Range
    /// (Tuple/Constructor는 MIR과 마찬가지로 명시적 미지원 오류).
    /// 비 exhaustive한 경우 default는 `co:die`로 보고한다.
    fn compile_match(
        &mut self,
        scrutinee: &HExpr,
        arms: &[MatchArm],
        want_value: bool,
    ) -> Result<IrValue> {
        self.pre_promote_match(scrutinee, arms);
        let scrut = self.compile_expr(scrutinee)?;
        if arms.is_empty() {
            return Err(LlvmError::Unsupported("match with no arms".into()));
        }
        let end_l = self.fresh_label("match.end");
        let default_l = self.fresh_label("match.default");
        // 혼합 타입 arm 통일 슬롯(try/if-expr와 동일 규약) — 각 arm이
        // 자연값을 박스해 저장하고, arm 타입이 엇갈리면 end에서 Value로
        // 통일한다. 동일 타입이면 phi fast path, 슬롯 저장은 dead code.
        let mix_slot = if want_value {
            let s = self.fresh();
            self.emit_alloca(&s, "ptr");
            Some(s)
        } else {
            None
        };
        let mut preds: Vec<(String, VTy, String)> = Vec::new();

        for (i, arm) in arms.iter().enumerate() {
            let is_last = i + 1 == arms.len();
            let next_l = if is_last {
                default_l.clone()
            } else {
                self.fresh_label("match.next")
            };
            let pass_l = self.fresh_label("match.arm");
            // `None`은 파서가 Ident(바인딩)로 생성하지만 인터프리터는
            // Option(None) 변형 패턴으로 해석한다 — Constructor로 환원해
            // 동일 의미론을 얻는다(None은 키워드라 사용자 바인딩 불가).
            let none_pat;
            let pat = match &arm.pattern {
                HPattern::Binding { name, span } if self.symbols.resolve(*name) == "None" => {
                    none_pat = HPattern::Constructor {
                        name: *name,
                        fields: Vec::new(),
                        span: *span,
                    };
                    &none_pat
                }
                p => p,
            };
            // 현재 블록에서 패턴 테스트 — 성공 pass_l / 실패 next_l.
            self.emit_pattern_test(&scrut, pat, &pass_l, &next_l)?;

            self.start_block(pass_l);
            // 패턴 바인딩은 arm 스코프 — 이후 코드가 비지배 블록의 alloca를
            // 재사용하지 않도록 arm 종료 시 locals를 복원한다.
            let saved_locals = self.locals.clone();
            let saved_closures = self.local_closures.clone();
            let saved_types = self.local_types.clone();
            let saved_payloads = self.local_payload_types.clone();
            // scrutinee의 구조체 타입 — 패턴 바인딩(`Expr::Add(a, b)`의
            // a/b, `p @ P` 캐치올)의 local_types 시드에 사용한다.
            let scrut_ctx = self.expr_type_name_sym(scrutinee);
            let scrut_payload = self.expr_payload_type_name_sym(scrutinee);
            self.bind_pattern(pat, &scrut, scrut_ctx, scrut_payload)?;
            if let Some(guard) = &arm.guard {
                let body_l = self.fresh_label("match.body");
                let cond = self.compile_expr(guard)?;
                let cond = self.emit_to_i1(cond)?;
                self.emit_term(format!(
                    "  br i1 {}, label %{}, label %{}",
                    cond.reg, body_l, next_l
                ));
                self.start_block(body_l);
            }
            let v = self.compile_expr(&arm.body)?;
            if !self.terminated() {
                let lbl = self.current().label.clone();
                if want_value {
                    // 자연값을 슬롯에 박스로 저장 — 타입 통일은 end에서
                    // 결정한다(coerce 강제 오류/손실 변환 방지).
                    if let Some(slot) = &mix_slot {
                        let bv = self.box_value(v.clone())?;
                        self.emit(format!("  store ptr {}, ptr {}", bv.reg, slot));
                    }
                }
                self.emit_term(format!("  br label %{}", end_l));
                if want_value {
                    preds.push((v.reg, v.ty, lbl));
                }
            }
            self.locals = saved_locals;
            self.local_closures = saved_closures;
            self.local_types = saved_types;
            self.local_payload_types = saved_payloads;
            if !is_last {
                // 다음 arm의 패턴 테스트 진입 — 패턴 실패·가드 실패 공통.
                self.start_block(next_l);
            }
        }

        // 비 exhaustive — 인터프리터의 non-exhaustive 오류에 해당.
        // co:raise로 포획 채널에 올려 try/catch 가능하게 한다
        // (co:die 직접 호출이면 uncaught와 동일하게 종료돼 catch 불가).
        self.start_block(default_l);
        self.uses_rt = true;
        let msg = self.intern_str("non-exhaustive match");
        self.emit(format!("  call void @\"co:raise\"(ptr {})", msg));
        self.emit_raise_divert();
        // 도달 불가 블록 — 이후 IR 생성을 위해 새 블록에서 계속.
        let dead_l = self.fresh_label("match.dead");
        self.start_block(dead_l);
        self.emit_term("  unreachable");

        self.start_block(end_l);
        if !want_value {
            return Ok(IrValue::new(VTy::I64, "0"));
        }
        if preds.is_empty() {
            self.emit_term("  unreachable");
            return Ok(IrValue::new(VTy::I64, "0"));
        }
        // arm 타입이 전부 동일하면 phi fast path — 값은 arm 블록에서
        // 정의됐으므로 predecessor로서 유효. 하나라도 다르면 슬롯의
        // 박스 값을 로드해 Value로 통일한다.
        let ty = preds[0].1;
        if preds.iter().all(|p| p.1 == ty) {
            let result = self.fresh();
            let incoming = preds
                .iter()
                .map(|(r, _, l)| format!("[ {}, %{} ]", r, l))
                .collect::<Vec<_>>()
                .join(", ");
            self.emit(format!("  {} = phi {} {}", result, ty.ir(), incoming));
            Ok(IrValue::new(ty, result))
        } else {
            let res = self.fresh();
            self.emit(format!(
                "  {} = load ptr, ptr {}",
                res,
                mix_slot.expect("want_value sets mix_slot")
            ));
            Ok(IrValue::new(VTy::Value, res))
        }
    }

    /// 패턴 테스트 — 현재 블록을 pass/fail로 조건 분기하며 종료한다.
    /// `scrut`은 매치 대상 SSA 값(여러 블록에서 지배됨).
    fn emit_pattern_test(
        &mut self,
        scrut: &IrValue,
        pat: &HPattern,
        pass: &str,
        fail: &str,
    ) -> Result<()> {
        match pat {
            HPattern::Wild(_) | HPattern::Rest(_) | HPattern::Binding { .. } => {
                self.emit_term(format!("  br label %{}", pass));
            }
            HPattern::Lit(lit, _) => {
                let eq = self.emit_lit_eq(scrut.clone(), lit)?;
                self.emit_term(format!(
                    "  br i1 {}, label %{}, label %{}",
                    eq.reg, pass, fail
                ));
            }
            HPattern::Or(alts, _) => {
                for (i, alt) in alts.iter().enumerate() {
                    let alt_fail = if i + 1 == alts.len() {
                        fail.to_string()
                    } else {
                        self.fresh_label("match.or")
                    };
                    self.emit_pattern_test(scrut, alt, pass, &alt_fail)?;
                    if i + 1 < alts.len() {
                        self.start_block(alt_fail);
                    }
                }
            }
            HPattern::Range {
                lo, hi, inclusive, ..
            } => {
                let lo_v = self.compile_expr(lo)?;
                let hi_v = self.compile_expr(hi)?;
                // 인터프리터 Pat::Range: lo/hi 평가 후 scrutinee→lo→hi
                // 순으로 to_int 변환(Int/Float 절단·포화/Char/Bool → i64)
                // 해 정수 비교한다. 원시 타입 비교는 float 경계(-0.5 vs
                // 0..1)와 비수치 scrutinee에서 발산하므로 to_int 변환
                // 경로로 통일 — 변환 불가는 catchable 런타임 오류.
                let s = self.emit_range_to_int(scrut.clone())?;
                let lo_c = self.emit_range_to_int(lo_v)?;
                // hi 변환도 비교 전에 — 인터프리터는 세 변환을 모두
                // 끝낸 뒤 비교하므로 hi가 변환 불가면 ge 결과와 무관하게
                // 오류가 나야 한다.
                let hi_c = self.emit_range_to_int(hi_v)?;
                let ge = self.emit_comparison(HBinOp::Ge, s.clone(), lo_c)?;
                let mid = self.fresh_label("match.range.mid");
                self.emit_term(format!(
                    "  br i1 {}, label %{}, label %{}",
                    ge.reg, mid, fail
                ));
                self.start_block(mid);
                let cmp = if *inclusive { HBinOp::Le } else { HBinOp::Lt };
                let le = self.emit_comparison(cmp, s, hi_c)?;
                self.emit_term(format!(
                    "  br i1 {}, label %{}, label %{}",
                    le.reg, pass, fail
                ));
            }
            HPattern::Tuple(pats, _) => {
                // 구조적 튜플 패턴 — 태그 7 박스의 길이 검사 후 요소별
                // 재귀 테스트. 인터프리터 Pat::Tuple(튜플 전용·길이 일치)
                // 과 동일 의미론.
                if scrut.ty != VTy::Value {
                    self.emit_term(format!("  br label %{}", fail));
                    return Ok(());
                }
                self.uses_rt = true;
                let tagp = self.fresh();
                self.emit(format!(
                    "  {} = getelementptr %co.value, ptr {}, i64 0, i32 0",
                    tagp, scrut.reg
                ));
                let tag = self.fresh();
                self.emit(format!("  {} = load i64, ptr {}", tag, tagp));
                let istup = self.fresh();
                self.emit(format!("  {} = icmp eq i64 {}, 7", istup, tag));
                let tup_l = self.fresh_label("match.tuple");
                self.emit_term(format!(
                    "  br i1 {}, label %{}, label %{}",
                    istup, tup_l, fail
                ));
                self.start_block(tup_l);
                let hp = self.fresh();
                self.emit(format!(
                    "  {} = getelementptr %co.value, ptr {}, i64 0, i32 2",
                    hp, scrut.reg
                ));
                let h = self.fresh();
                self.emit(format!("  {} = load ptr, ptr {}", h, hp));
                let lenp = self.fresh();
                self.emit(format!(
                    "  {} = getelementptr %co.list, ptr {}, i64 0, i32 0",
                    lenp, h
                ));
                let len = self.fresh();
                self.emit(format!("  {} = load i64, ptr {}", len, lenp));
                let lenok = self.fresh();
                self.emit(format!(
                    "  {} = icmp eq i64 {}, {}",
                    lenok,
                    len,
                    pats.len() as i64
                ));
                if pats.is_empty() {
                    self.emit_term(format!(
                        "  br i1 {}, label %{}, label %{}",
                        lenok, pass, fail
                    ));
                    return Ok(());
                }
                let len_l = self.fresh_label("match.tuple.len");
                self.emit_term(format!(
                    "  br i1 {}, label %{}, label %{}",
                    lenok, len_l, fail
                ));
                self.start_block(len_l);
                for (i, sub) in pats.iter().enumerate() {
                    let last = i + 1 == pats.len();
                    let next_l = if last {
                        pass.to_string()
                    } else {
                        self.fresh_label("match.tuple.next")
                    };
                    let slot = self.fresh();
                    self.emit(format!(
                        "  {} = call ptr @\"co:index_load\"(ptr {}, ptr null, i64 {})",
                        slot, scrut.reg, i as i64
                    ));
                    let elem = IrValue::new(VTy::Value, slot);
                    self.emit_pattern_test(&elem, sub, &next_l, fail)?;
                    if !last {
                        self.start_block(next_l);
                    }
                }
            }
            HPattern::Constructor { name, fields, .. } => {
                // enum 변형 패턴 — 태그 10 박스의 변형명(strcmp)+길이 검사 후
                // 필드를 elems[2..]에서 재귀 테스트. 인터프리터의
                // TupleStruct 패턴(Some/Ok/Err/사용자 enum 공통)과 동일 의미론.
                if scrut.ty != VTy::Value {
                    self.emit_term(format!("  br label %{}", fail));
                    return Ok(());
                }
                self.uses_rt = true;
                // 패턴 변형명을 C 문자열로 — elems[0]의 문자열 박스와 비교.
                let pname = self.str_ptr(self.symbols.resolve(*name));
                let tagp = self.fresh();
                self.emit(format!(
                    "  {} = getelementptr %co.value, ptr {}, i64 0, i32 0",
                    tagp, scrut.reg
                ));
                let tag = self.fresh();
                self.emit(format!("  {} = load i64, ptr {}", tag, tagp));
                let isenum = self.fresh();
                self.emit(format!("  {} = icmp eq i64 {}, 10", isenum, tag));
                let en_l = self.fresh_label("match.enum");
                self.emit_term(format!(
                    "  br i1 {}, label %{}, label %{}",
                    isenum, en_l, fail
                ));
                self.start_block(en_l);
                // 페이로드(%co.list 헤더)와 길이 — len == fields+2.
                let hp = self.fresh();
                self.emit(format!(
                    "  {} = getelementptr %co.value, ptr {}, i64 0, i32 2",
                    hp, scrut.reg
                ));
                let h = self.fresh();
                self.emit(format!("  {} = load ptr, ptr {}", h, hp));
                let lenp = self.fresh();
                self.emit(format!(
                    "  {} = getelementptr %co.list, ptr {}, i64 0, i32 0",
                    lenp, h
                ));
                let len = self.fresh();
                self.emit(format!("  {} = load i64, ptr {}", len, lenp));
                let want_len = fields.len() as i64 + 2;
                let lenok = self.fresh();
                self.emit(format!("  {} = icmp eq i64 {}, {}", lenok, len, want_len));
                let len_l = self.fresh_label("match.enum.len");
                self.emit_term(format!(
                    "  br i1 {}, label %{}, label %{}",
                    lenok, len_l, fail
                ));
                self.start_block(len_l);
                // elems[0] = 변형 이름 문자열 박스 → 페이로드 바이트 strcmp.
                let vslot = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:list_slot\"(ptr {}, i64 0)",
                    vslot, h
                ));
                let vp = self.fresh();
                self.emit(format!(
                    "  {} = getelementptr %co.value, ptr {}, i64 0, i32 2",
                    vp, vslot
                ));
                let vbytes = self.fresh();
                self.emit(format!("  {} = load ptr, ptr {}", vbytes, vp));
                let cmp = self.fresh();
                self.emit(format!(
                    "  {} = call i32 @\"co:strcmp\"(ptr {}, ptr {})",
                    cmp, vbytes, pname.reg
                ));
                let nameok = self.fresh();
                self.emit(format!("  {} = icmp eq i32 {}, 0", nameok, cmp));
                if fields.is_empty() {
                    self.emit_term(format!(
                        "  br i1 {}, label %{}, label %{}",
                        nameok, pass, fail
                    ));
                    return Ok(());
                }
                let name_l = self.fresh_label("match.enum.name");
                self.emit_term(format!(
                    "  br i1 {}, label %{}, label %{}",
                    nameok, name_l, fail
                ));
                self.start_block(name_l);
                for (i, sub) in fields.iter().enumerate() {
                    let last = i + 1 == fields.len();
                    let next_l = if last {
                        pass.to_string()
                    } else {
                        self.fresh_label("match.enum.next")
                    };
                    let slot = self.fresh();
                    self.emit(format!(
                        "  {} = call ptr @\"co:list_slot\"(ptr {}, i64 {})",
                        slot,
                        h,
                        i as i64 + 2
                    ));
                    let elem = IrValue::new(VTy::Value, slot);
                    self.emit_pattern_test(&elem, sub, &next_l, fail)?;
                    if !last {
                        self.start_block(next_l);
                    }
                }
            }
        }
        Ok(())
    }

    /// 리터럴 패턴 동등 비교 — 인터프리터 Pat::Lit의 `lit_val == *val`
    /// (Value PartialEq)과 동일 의미론:
    /// - 문자열은 `co:strcmp` 내용 비교
    /// - Int↔Float은 f64 교차 비교(`1 == 1.0`이 참), Bool/Char/String은
    ///   태그가 정확히 일치할 때만 값 비교
    /// - 종류가 다른 스칼라 조합(Bool vs Int, Char vs Int 등)은 절대
    ///   매치되지 않는다 — coerce하면 `1.5`→`1` 절단이나 `true`→`1`
    ///   확장으로 잘못 매치되던 것을 방지
    fn emit_lit_eq(&mut self, scrut: IrValue, lit: &Literal) -> Result<IrValue> {
        // 박스 스크루티니 — 런타임 태그 검사 후 값 비교. 태그 미스매치는
        // 오류가 아니라 false(다음 암/비철저 오류로 진행) — coerce의
        // unbox_*는 태그 오류를 명시 오류로 올리므로 패턴 비교에 쓸 수
        // 없다(세그폴트/오류 발산 방지).
        if scrut.ty == VTy::Value {
            return self.emit_boxed_lit_eq(&scrut, lit);
        }
        let lit_v = self.compile_literal(lit);
        if lit_v.ty == VTy::Ptr {
            // 문자열 리터럴 패턴 — 문자열(Ptr) 스크루티니만 비교 가능.
            if scrut.ty != VTy::Ptr {
                return Ok(IrValue::new(VTy::I1, "0"));
            }
            self.uses_rt = true;
            let cmp = self.fresh();
            self.emit(format!(
                "  {} = call i32 @\"co:strcmp\"(ptr {}, ptr {})",
                cmp, scrut.reg, lit_v.reg
            ));
            let out = self.fresh();
            self.emit(format!("  {} = icmp eq i32 {}, 0", out, cmp));
            return Ok(IrValue::new(VTy::I1, out));
        }
        // 스칼라 — 수치 계열(I64/F64)만 교차 비교. f64가 끼면 f64 도메인
        // (i64→f64는 scrut 방향만 — 리터럴 f64를 i64로 절단하면
        // `match 1 { 1.5 => }`가 잘못 매치된다).
        let numeric = |t: VTy| matches!(t, VTy::I64 | VTy::F64);
        if numeric(scrut.ty) && numeric(lit_v.ty) {
            let target = if scrut.ty == VTy::F64 || lit_v.ty == VTy::F64 {
                VTy::F64
            } else {
                VTy::I64
            };
            let s = self.coerce(scrut, target)?;
            let l = self.coerce(lit_v, target)?;
            return self.emit_comparison(HBinOp::Eq, s, l);
        }
        if scrut.ty == lit_v.ty {
            return self.emit_comparison(HBinOp::Eq, scrut, lit_v);
        }
        Ok(IrValue::new(VTy::I1, "0"))
    }

    /// 박스(%co.value) 스크루티니에 대한 리터럴 패턴 비교 — 태그가
    /// 맞을 때만 값을 비교한다. 태그 레이아웃: field0=tag, field1=aux
    /// (스칼라 값/float 비트), field2=payload(문자열 바이트 ptr).
    fn emit_boxed_lit_eq(&mut self, scrut: &IrValue, lit: &Literal) -> Result<IrValue> {
        self.uses_rt = true;
        let tagp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 0, i32 0",
            tagp, scrut.reg
        ));
        let tag = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", tag, tagp));
        let auxp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 0, i32 1",
            auxp, scrut.reg
        ));
        let aux = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", aux, auxp));

        // i1 조합 헬퍼 — and/or/icmp 결과를 새 레지스터로.
        macro_rules! i1_and {
            ($a:expr, $b:expr) => {{
                let r = self.fresh();
                self.emit(format!("  {} = and i1 {}, {}", r, $a, $b));
                r
            }};
        }
        macro_rules! i1_or {
            ($a:expr, $b:expr) => {{
                let r = self.fresh();
                self.emit(format!("  {} = or i1 {}, {}", r, $a, $b));
                r
            }};
        }
        macro_rules! tag_is {
            ($t:expr) => {{
                let r = self.fresh();
                self.emit(format!("  {} = icmp eq i64 {}, {}", r, tag, $t));
                r
            }};
        }
        macro_rules! aux_icmp {
            ($pred:expr, $rhs:expr) => {{
                let r = self.fresh();
                self.emit(format!("  {} = icmp {} i64 {}, {}", r, $pred, aux, $rhs));
                r
            }};
        }

        let res = match lit {
            // 문자열 — tag4, payload(field2)가 NUL 종료 바이트.
            Literal::Str(s) => {
                let g = self.intern_str(s);
                let litp = self.fresh();
                self.emit(format!(
                    "  {} = getelementptr inbounds [{} x i8], ptr {}, i64 0, i64 0",
                    litp,
                    s.len() + 1,
                    g
                ));
                let payp = self.fresh();
                self.emit(format!(
                    "  {} = getelementptr %co.value, ptr {}, i64 0, i32 2",
                    payp, scrut.reg
                ));
                let pay = self.fresh();
                self.emit(format!("  {} = load ptr, ptr {}", pay, payp));
                let t4 = tag_is!(4);
                // tag!=4면 payload는 쓰레기 포인터 — strcmp이 크래시하므로
                // select로 유효 문자열 포인터를 선택(speculation 안전:
                // select는 side effect가 없고 strcmp은 순수 읽기).
                let safe = self.fresh();
                self.emit(format!(
                    "  {} = select i1 {}, ptr {}, ptr @\"co:rt.empty\"",
                    safe, t4, pay
                ));
                let cmp = self.fresh();
                self.emit(format!(
                    "  {} = call i32 @\"co:strcmp\"(ptr {}, ptr {})",
                    cmp, safe, litp
                ));
                let eq = self.fresh();
                self.emit(format!("  {} = icmp eq i32 {}, 0", eq, cmp));
                i1_and!(t4, eq)
            }
            // Int — tag0은 aux 직접 비교, tag1(Float 박스)은 비트를
            // double로 bitcast해 리터럴의 f64 변환값과 비교
            // (인터프리터 Int==Float 교차 비교와 동일).
            Literal::Int(i) => {
                let t0 = tag_is!(0);
                let vi = aux_icmp!("eq", i.to_string());
                let c0 = i1_and!(t0, vi);
                let is1 = tag_is!(1);
                let fb = self.fresh();
                self.emit(format!("  {} = bitcast i64 {} to double", fb, aux));
                let lf = self.fresh();
                self.emit(format!("  {} = sitofp i64 {} to double", lf, i));
                let fe = self.fresh();
                self.emit(format!("  {} = fcmp oeq double {}, {}", fe, fb, lf));
                let c1 = i1_and!(is1, fe);
                i1_or!(c0, c1)
            }
            // Float — tag1은 비트 비교, tag0(Int 박스)은 aux를 f64로
            // 변환해 비교(인터프리터 Float==Int 교차 비교와 동일).
            Literal::Float(f) => {
                let d = format_float(*f);
                let is1 = tag_is!(1);
                let fb = self.fresh();
                self.emit(format!("  {} = bitcast i64 {} to double", fb, aux));
                let fe = self.fresh();
                self.emit(format!("  {} = fcmp oeq double {}, {}", fe, fb, d));
                let c1 = i1_and!(is1, fe);
                let is0 = tag_is!(0);
                let fi = self.fresh();
                self.emit(format!("  {} = sitofp i64 {} to double", fi, aux));
                let fe2 = self.fresh();
                self.emit(format!("  {} = fcmp oeq double {}, {}", fe2, fi, d));
                let c0 = i1_and!(is0, fe2);
                i1_or!(c1, c0)
            }
            // Bool — tag2, aux 0/1.
            Literal::Bool(b) => {
                let t2 = tag_is!(2);
                let vb = aux_icmp!("eq", if *b { 1 } else { 0 });
                i1_and!(t2, vb)
            }
            // Char — tag3, aux는 코드포인트.
            Literal::Char(c) => {
                let t3 = tag_is!(3);
                let vc = aux_icmp!("eq", (*c as u32).to_string());
                i1_and!(t3, vc)
            }
            // Unit 리터럴은 패턴에서 HPattern::Tuple([])로 내려와
            // 여기 도달하지 않는다 — 방어적으로 false.
            Literal::Unit => "0".to_string(),
        };
        Ok(IrValue::new(VTy::I1, res))
    }

    /// range 패턴의 to_int 변환 — 인터프리터 Value::to_int과 동일:
    /// Int/Float(절단·포화)/Char/Bool → i64, 나머지는 catchable
    /// 런타임 오류. 박스는 co:unbox_i64(태그 0-3만 허용, 그 외 raise),
    /// 문자열(Ptr)은 직접 raise. 반환은 항상 I64.
    fn emit_range_to_int(&mut self, v: IrValue) -> Result<IrValue> {
        match v.ty {
            VTy::I64 => Ok(v),
            VTy::F64 => {
                self.uses_rt = true;
                let out = self.fresh();
                self.emit(format!(
                    "  {} = call i64 @\"co:f64_to_i64_sat\"(double {})",
                    out, v.reg
                ));
                Ok(IrValue::new(VTy::I64, out))
            }
            VTy::I1 => {
                let out = self.fresh();
                self.emit(format!("  {} = zext i1 {} to i64", out, v.reg));
                Ok(IrValue::new(VTy::I64, out))
            }
            VTy::I32 => {
                let out = self.fresh();
                self.emit(format!("  {} = sext i32 {} to i64", out, v.reg));
                Ok(IrValue::new(VTy::I64, out))
            }
            VTy::Value => {
                self.uses_rt = true;
                let out = self.fresh();
                self.emit(format!(
                    "  {} = call i64 @\"co:unbox_i64\"(ptr {})",
                    out, v.reg
                ));
                Ok(IrValue::new(VTy::I64, out))
            }
            _ => {
                // 문자열(Ptr) 등 비수치 — 인터프리터 to_int의
                // TypeMismatch에 해당하는 catchable 런타임 오류.
                let _ = self.emit_type_error("type mismatch: expected numeric, got string");
                // raise가 항상 divert — 도달 불가 더미.
                Ok(IrValue::new(VTy::I64, "0"))
            }
        }
    }

    /// Or 패턴의 바인딩명 수집 — Tuple/Constructor 내부는 요소가
    /// VTy::Value 박스라 바인딩 타입도 Value. 최상위 Or/Binding만
    /// scrutinee 타입을 물려받는다.
    fn or_binding_names(pat: &HPattern, ty: VTy, out: &mut Vec<(co_symbol::SymbolId, VTy)>) {
        match pat {
            HPattern::Binding { name, .. } => out.push((*name, ty)),
            HPattern::Or(alts, _) => {
                for a in alts {
                    Self::or_binding_names(a, ty, out);
                }
            }
            HPattern::Tuple(pats, _) => {
                for p in pats {
                    Self::or_binding_names(p, VTy::Value, out);
                }
            }
            HPattern::Constructor { fields, .. } => {
                for f in fields {
                    Self::or_binding_names(f, VTy::Value, out);
                }
            }
            _ => {}
        }
    }

    /// 패턴의 Binding을 구조적으로 바인딩 — Tuple은 요소별 index_load로
    /// 내려가고, Or은 각 대안을 같은 scrutinee에 재귀 적용한다.
    /// 값 의미론: 박스 바인딩은 깊은 복제(let과 동일 규약).
    /// `ty_ctx`: scrutinee(또는 enum 변형 필드)의 구조체 타입명 심볼 —
    /// Binding 리프를 local_types에 시드해 `p.get()`/`a.eval()` 같은
    /// impl 메서드 호출이 이름으로 해석되게 한다. 알 수 없으면 None.
    /// `payload_ctx`: Option/Result scrutinee의 페이로드 타입 심볼 —
    /// `Some(p)`/`Ok(v)`/`Err(e)` 단일 필드 변형의 바인딩에 사용한다.
    fn bind_pattern(
        &mut self,
        pat: &HPattern,
        scrut: &IrValue,
        ty_ctx: Option<co_symbol::SymbolId>,
        payload_ctx: Option<co_symbol::SymbolId>,
    ) -> Result<()> {
        match pat {
            HPattern::Binding { name, .. } => {
                // Or 대안 간 공유 슬롯 — 같은 이름이 복수 대안에 바인딩될 때
                // Or 케이스가 미리 할당한 alloca를 재사용한다. 대안별 alloca면
                // 매치되지 않은 대안의 슬롯을 본문이 읽어 쓰레기 값이 된다.
                // 재할당 대상 바인딩은 Value 박스 슬롯 — `match 1 { x =>
                // x = "s" }`가 coerce 오류/절단 없이 동작해야 한다
                // (interp/VM 동적 대입 parity).
                let eff_ty = if self.dyn_syms.contains(name) {
                    VTy::Value
                } else {
                    scrut.ty
                };
                let shared = self.or_bindings.iter().rev().find_map(|m| {
                    m.get(name)
                        .filter(|(_, ty)| *ty == eff_ty)
                        .map(|(a, _)| a.clone())
                });
                let alloca = match shared {
                    Some(a) => a,
                    None => {
                        let a = self.fresh();
                        self.emit_alloca(&a, eff_ty.ir());
                        a
                    }
                };
                let v = if eff_ty == VTy::Value {
                    if scrut.ty == VTy::Value {
                        self.clone_box(scrut)?
                    } else {
                        self.box_value(scrut.clone())?
                    }
                } else {
                    scrut.clone()
                };
                self.emit(format!("  store {} {}, ptr {}", eff_ty.ir(), v.reg, alloca));
                self.locals.insert(*name, Slot { alloca, ty: eff_ty });
                // 바인딩은 외부 스코프를 섀도 — 타입을 모르거나 다르면
                // stale 엔트리를 제거해 잘못된 impl 해석을 막는다.
                match ty_ctx {
                    Some(s) => {
                        self.local_types.insert(*name, s);
                    }
                    None => {
                        self.local_types.remove(name);
                    }
                }
                Ok(())
            }
            HPattern::Tuple(pats, _) if scrut.ty == VTy::Value => {
                for (i, sub) in pats.iter().enumerate() {
                    let slot = self.fresh();
                    self.emit(format!(
                        "  {} = call ptr @\"co:index_load\"(ptr {}, ptr null, i64 {})",
                        slot, scrut.reg, i as i64
                    ));
                    self.bind_pattern(sub, &IrValue::new(VTy::Value, slot), None, None)?;
                }
                Ok(())
            }
            HPattern::Or(alts, _) => {
                // 각 대안을 순서대로 재검사해 "매치된" 대안의 바인딩만
                // 적용한다 — 무조건 전부 바인딩하면 필드 수가 다른
                // 변형 대안의 추출이 OOB로 죽는다(`E::A(x)|E::B(x,y)`가
                // A 값에 매치될 때 B의 두 번째 필드 list_slot이 범위 밖).
                // interp/VM은 매치된 대안의 필드만 바인딩한다.
                // 같은 이름이 복수 대안에 바인딩되면 하나의 alloca를 공유
                // 해야 한다 — 대안별 alloca면 실행되지 않은 대안의 슬롯이
                // 미초기화로 남아 본문이 쓰레기 포인터를 읽는다.
                let mut shared: std::collections::HashMap<co_symbol::SymbolId, (String, VTy)> =
                    std::collections::HashMap::new();
                // 이름이 모든 대안에 나타나지 않으면 매치된 대안이
                // 바인딩하지 않을 수 있다 — VM은 그런 슬롯을 unit으로
                // 초기화하므로 동일하게 정의된 값으로 시드한다
                // (미초기화 alloca는 쓰레기 포인터를 읽을 수 있다).
                let mut alt_counts: std::collections::HashMap<co_symbol::SymbolId, usize> =
                    std::collections::HashMap::new();
                for alt in alts {
                    let mut names = Vec::new();
                    Self::or_binding_names(alt, scrut.ty, &mut names);
                    // 재할당 대상 바인딩은 Value 박스 슬롯 — bind_pattern의
                    // eff_ty와 같은 규칙으로 사전 할당 타입을 맞춘다.
                    for (n, t) in &mut names {
                        if self.dyn_syms.contains(n) {
                            *t = VTy::Value;
                        }
                    }
                    let mut seen = std::collections::HashSet::new();
                    names.retain(|(n, _)| seen.insert(*n));
                    for (n, _) in &names {
                        *alt_counts.entry(*n).or_insert(0) += 1;
                    }
                    for (n, t) in names {
                        shared.entry(n).or_insert_with(|| {
                            let a = self.fresh();
                            self.emit_alloca(&a, t.ir());
                            (a, t)
                        });
                    }
                }
                if alt_counts.values().any(|&c| c < alts.len()) {
                    self.uses_rt = true;
                    for (n, (a, t)) in &shared {
                        if alt_counts.get(n).copied().unwrap_or(0) < alts.len() {
                            match t {
                                VTy::Value => {
                                    let u = self.fresh();
                                    self.emit(format!(
                                        "  {} = call ptr @\"co:list_new\"(i64 0)",
                                        u
                                    ));
                                    let ub = self.fresh();
                                    self.emit(format!(
                                        "  {} = call ptr @\"co:wrap_tuple\"(ptr {})",
                                        ub, u
                                    ));
                                    self.emit(format!("  store ptr {}, ptr {}", ub, a));
                                }
                                VTy::Ptr => {
                                    self.emit(format!("  store ptr null, ptr {}", a));
                                }
                                VTy::I64 => {
                                    self.emit(format!("  store i64 0, ptr {}", a));
                                }
                                VTy::F64 => {
                                    self.emit(format!("  store double 0.000000e+00, ptr {}", a));
                                }
                                VTy::I1 => {
                                    self.emit(format!("  store i1 false, ptr {}", a));
                                }
                                VTy::I32 => {
                                    self.emit(format!("  store i32 0, ptr {}", a));
                                }
                            }
                        }
                    }
                }
                self.or_bindings.push(shared);
                let end_l = self.fresh_label("bind.or.end");
                for (i, alt) in alts.iter().enumerate() {
                    let bind_l = self.fresh_label("bind.or.hit");
                    let next_l = if i + 1 == alts.len() {
                        end_l.clone()
                    } else {
                        self.fresh_label("bind.or.next")
                    };
                    self.emit_pattern_test(scrut, alt, &bind_l, &next_l)?;
                    self.start_block(bind_l);
                    self.bind_pattern(alt, scrut, ty_ctx, payload_ctx)?;
                    self.emit_term(format!("  br label %{}", end_l));
                    if i + 1 < alts.len() {
                        self.start_block(next_l);
                    }
                }
                self.start_block(end_l);
                self.or_bindings.pop();
                Ok(())
            }
            HPattern::Tuple(..) => Ok(()),
            HPattern::Constructor { name, fields, .. } if scrut.ty == VTy::Value => {
                // enum 변형 — 페이로드 %co.list 헤더에서 elems[2..]를
                // 꺼내 각 필드 패턴에 재귀 바인딩한다.
                self.uses_rt = true;
                let hp = self.fresh();
                self.emit(format!(
                    "  {} = getelementptr %co.value, ptr {}, i64 0, i32 2",
                    hp, scrut.reg
                ));
                let h = self.fresh();
                self.emit(format!("  {} = load ptr, ptr {}", h, hp));
                // 필드별 타입 컨텍스트 — (enum 타입, 변형) → 선언 필드
                // TypeId에서 타입명 심볼을 환산한다. Option/Result의
                // Some/Ok는 프렐류드라 테이블에 없어 scrutinee의 페이로드
                // 타입으로 단일 필드를 시드한다(Err는 에러 타입이라 제외).
                let field_ctx: Vec<Option<co_symbol::SymbolId>> = ty_ctx
                    .and_then(|t| self.enum_fields.get(&(t, *name)))
                    .map(|tys| tys.iter().map(|t| self.type_name_sym(*t)).collect())
                    .or_else(|| {
                        (fields.len() == 1 && matches!(self.symbols.resolve(*name), "Some" | "Ok"))
                            .then(|| vec![payload_ctx])
                    })
                    .unwrap_or_default();
                for (i, sub) in fields.iter().enumerate() {
                    let slot = self.fresh();
                    self.emit(format!(
                        "  {} = call ptr @\"co:list_slot\"(ptr {}, i64 {})",
                        slot,
                        h,
                        i as i64 + 2
                    ));
                    let sub_ctx = field_ctx.get(i).copied().flatten();
                    self.bind_pattern(sub, &IrValue::new(VTy::Value, slot), sub_ctx, None)?;
                }
                Ok(())
            }
            HPattern::Constructor { .. } => Ok(()),
            _ => Ok(()),
        }
    }

    /// Compile a block in value position; returns the block's value.
    /// HIR은 꼬리 값을 `expr` 필드가 아니라 마지막 `Stmt::Expr`에 담는다 —
    /// 트리 인터프리터 eval_block과 동일하게 "마지막 Expr 문의 값"을
    /// 블록 값으로 취한다(`block.expr`가 있으면 그쪽이 우선).
    /// `unit_as_value`: 표현식 블록(HExpr::Block)의 꼬리 없는 결과를
    /// 빈 튜플 박스(태그7 len0)로 만든다 — 인터프리터의 Value::Unit이
    /// display "()"·falsy인 것과 동일 관측 의미론. 함수/클로저 본문과
    /// if/try 분기는 i64 리턴 채널 규약을 유지하기 위해 false를 넘긴다
    /// (fn 경계를 넘는 unit의 정확한 표현은 값 채널 재설계가 필요한
    /// 문서화된 한계).
    fn emit_value_block(&mut self, block: &HBlock, unit_as_value: bool) -> Result<IrValue> {
        let scope = self.scope_snapshot();
        let mut last: Option<IrValue> = None;
        let len = block.statements.len();
        // 블록 값 = 마지막 값-생산 문(Expr/Match)의 값 — tree의
        // eval_block·bytecode compile_block_value와 동일 규약.
        // Match도 위치와 무관하게 생산자가 될 수 있다(`{ match..; while{} }`).
        let last_prod = block
            .statements
            .iter()
            .rposition(|s| matches!(s, HStmt::Expr { .. } | HStmt::Match { .. }));
        for (i, stmt) in block.statements.iter().enumerate() {
            if let HStmt::Match {
                scrutinee, arms, ..
            } = stmt
            {
                if block.expr.is_none() && Some(i) == last_prod {
                    last = Some(self.compile_match(scrutinee, arms, true)?);
                } else {
                    self.compile_match(scrutinee, arms, false)?;
                }
            } else if let HStmt::Expr { expr, .. } = stmt {
                last = Some(self.compile_expr(expr)?);
            } else {
                self.emit_stmt(stmt)?;
            }
            // 런타임 오류 포착 — emit_block과 동일하게 문장 경계에서
            // exc_value를 검사한다(co:raise 경로).
            if !self.terminated() {
                self.emit_exc_check();
            }
            if self.terminated() && i + 1 < len {
                let label = self.fresh_label("dead");
                self.start_block(label);
            }
        }
        let result = if let Some(expr) = &block.expr {
            self.compile_expr(expr)
        } else if let Some(l) = last {
            Ok(l)
        } else if unit_as_value {
            // 빈 튜플 = unit의 표현 가능 프록시 — display "()", falsy,
            // 깊은 동등성 지원. fn 리턴 채널(i64)과 달리 레지스터 내
            // Value로 흐르므로 박스가 그대로 유효하다.
            self.uses_rt = true;
            let h = self.fresh();
            self.emit(format!("  {} = call ptr @\"co:list_new\"(i64 0)", h));
            let out = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:wrap_tuple\"(ptr {})",
                out, h
            ));
            Ok(IrValue::new(VTy::Value, out))
        } else {
            Ok(IrValue::new(VTy::I64, "0"))
        };
        self.scope_restore(scope);
        result
    }

    /// 루프 표현식 본문 컴파일 — 값-생산 문(Expr/Match)이 평가될 때마다
    /// result slot(박스 ptr alloca)에 저장한다. 인터프리터 eval_block의
    /// `last` 갱신·bytecode compile_track_body와 동일 의미론: break가
    /// 값-생산 문보다 먼저 나와도 "직전에 평가된 값"이 결과이고,
    /// 반복 시작 시 Unit으로 리셋해 이전 반복 값을 새지 않게 한다.
    fn emit_track_body(&mut self, body: &HBlock, slot: &str) -> Result<()> {
        let scope = self.scope_snapshot();
        let unit = self.emit_unit_box()?;
        self.emit(format!("  store ptr {}, ptr {}", unit.reg, slot));
        let len = body.statements.len();
        for (i, stmt) in body.statements.iter().enumerate() {
            match stmt {
                HStmt::Expr { expr, .. } => {
                    let v = self.compile_expr(expr)?;
                    let b = self.box_value(v)?;
                    self.emit(format!("  store ptr {}, ptr {}", b.reg, slot));
                }
                HStmt::Match {
                    scrutinee, arms, ..
                } => {
                    let v = self.compile_match(scrutinee, arms, true)?;
                    let b = self.box_value(v)?;
                    self.emit(format!("  store ptr {}, ptr {}", b.reg, slot));
                }
                _ => self.emit_stmt(stmt)?,
            }
            if self.terminated() && i + 1 < len {
                let label = self.fresh_label("dead");
                self.start_block(label);
            }
        }
        if let Some(expr) = &body.expr {
            let v = self.compile_expr(expr)?;
            let b = self.box_value(v)?;
            self.emit(format!("  store ptr {}, ptr {}", b.reg, slot));
        }
        self.scope_restore(scope);
        Ok(())
    }

    /// 표현식 위치 루프 진입점 — HIR lowering이 `loop/while/for` 식을
    /// `Block{[단일 루프 문]}`으로 내리므로 HExpr::Block에서 패턴 감지해
    /// 호출한다. 결과 의미론(interp/VM과 동일):
    /// - loop: break 시점 본문의 마지막 값-생산 문 값(없으면 Unit)
    /// - while: break 시 본문 값, 조건 종료 시 Unit
    /// - for: 마지막 반복(또는 break 반복)의 본문 값, 0회면 Unit
    fn compile_loop_expr(&mut self, stmt: &HStmt) -> Result<IrValue> {
        match stmt {
            HStmt::Loop { body, .. } => self.compile_loop_expr_loop(body),
            HStmt::While {
                condition, body, ..
            } => self.compile_loop_expr_while(condition, body),
            HStmt::For {
                variable,
                iterator,
                body,
                ..
            } => {
                self.uses_rt = true;
                let slot = self.fresh();
                self.emit_alloca(&slot, "ptr");
                let unit = self.emit_unit_box()?;
                self.emit(format!("  store ptr {}, ptr {}", unit.reg, slot));
                match self.emit_for(*variable, iterator, body, Some(slot.clone()))? {
                    Some(v) => Ok(v),
                    None => unreachable!("expr for always yields a value"),
                }
            }
            _ => unreachable!("compile_loop_expr called on non-loop stmt"),
        }
    }

    /// `let r = loop { ... }` — 유일한 탈출이 break이므로 결과는
    /// 항상 슬롯 값(본문 마지막 값-생산 문 또는 Unit).
    fn compile_loop_expr_loop(&mut self, body: &HBlock) -> Result<IrValue> {
        self.uses_rt = true;
        self.pre_promote_loop_captures(body, &[]);
        let slot = self.fresh();
        self.emit_alloca(&slot, "ptr");
        let unit = self.emit_unit_box()?;
        self.emit(format!("  store ptr {}, ptr {}", unit.reg, slot));

        let body_l = self.fresh_label("loopexpr.body");
        let end_l = self.fresh_label("loopexpr.end");
        self.emit_term(format!("  br label %{}", body_l));
        self.start_block(body_l.clone());
        self.loop_stack.push(LoopCtx {
            continue_label: body_l.clone(),
            break_label: end_l.clone(),
            result_slot: Some(slot.clone()),
            finally_depth: self.finally_stack.len(),
        });
        let r = self.emit_track_body(body, &slot);
        self.loop_stack.pop();
        r?;
        if !self.terminated() {
            self.emit_term(format!("  br label %{}", body_l));
        }

        self.start_block(end_l);
        let out = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", out, slot));
        Ok(IrValue::new(VTy::Value, out))
    }

    /// `let r = while c { ... }` — break는 슬롯 값으로, 조건 종료는
    /// Unit으로 분기한다(인터프리터 result 규약).
    fn compile_loop_expr_while(&mut self, condition: &HExpr, body: &HBlock) -> Result<IrValue> {
        self.uses_rt = true;
        self.pre_promote_while_captures(condition, body);
        let slot = self.fresh();
        self.emit_alloca(&slot, "ptr");
        let unit = self.emit_unit_box()?;
        self.emit(format!("  store ptr {}, ptr {}", unit.reg, slot));

        let cond_l = self.fresh_label("whilex.cond");
        let body_l = self.fresh_label("whilex.body");
        let norm_l = self.fresh_label("whilex.norm");
        let merge_l = self.fresh_label("whilex.merge");

        self.emit_term(format!("  br label %{}", cond_l));
        self.start_block(cond_l.clone());
        let cond = self.compile_expr(condition)?;
        let cond = self.emit_to_i1(cond)?;
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            cond.reg, body_l, norm_l
        ));

        self.start_block(body_l.clone());
        self.loop_stack.push(LoopCtx {
            continue_label: cond_l.clone(),
            break_label: merge_l.clone(),
            result_slot: Some(slot.clone()),
            finally_depth: self.finally_stack.len(),
        });
        let r = self.emit_track_body(body, &slot);
        self.loop_stack.pop();
        r?;
        if !self.terminated() {
            self.emit_term(format!("  br label %{}", cond_l));
        }

        // 조건 종료 — 인터프리터는 result를 갱신하지 않아 Unit.
        self.start_block(norm_l);
        let unit2 = self.emit_unit_box()?;
        self.emit(format!("  store ptr {}, ptr {}", unit2.reg, slot));
        self.emit_term(format!("  br label %{}", merge_l));

        self.start_block(merge_l);
        let out = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", out, slot));
        Ok(IrValue::new(VTy::Value, out))
    }

    fn compile_literal(&mut self, lit: &Literal) -> IrValue {
        match lit {
            Literal::Int(i) => IrValue::new(VTy::I64, i.to_string()),
            Literal::Float(f) => IrValue::new(VTy::F64, format_float(*f)),
            Literal::Bool(b) => IrValue::new(VTy::I1, if *b { "1" } else { "0" }),
            Literal::Char(c) => IrValue::new(VTy::I32, (*c as u32).to_string()),
            Literal::Str(s) => {
                let g = self.intern_str(s);
                let p = self.fresh();
                self.emit(format!(
                    "  {} = getelementptr inbounds [{} x i8], ptr {}, i64 0, i64 0",
                    p,
                    s.len() + 1,
                    g
                ));
                IrValue::new(VTy::Ptr, p)
            }
            Literal::Unit => IrValue::new(VTy::I64, "0"),
        }
    }

    fn compile_binary(&mut self, op: HBinOp, lhs: &HExpr, rhs: &HExpr) -> Result<IrValue> {
        match op {
            HBinOp::And | HBinOp::Or => self.compile_logical(op == HBinOp::Or, lhs, rhs),
            HBinOp::AddAssign
            | HBinOp::SubAssign
            | HBinOp::MulAssign
            | HBinOp::DivAssign
            | HBinOp::RemAssign => {
                // Desugar `x op= v` into `x = x op v`.
                let arith = match op {
                    HBinOp::AddAssign => HBinOp::Add,
                    HBinOp::SubAssign => HBinOp::Sub,
                    HBinOp::MulAssign => HBinOp::Mul,
                    HBinOp::DivAssign => HBinOp::Div,
                    _ => HBinOp::Rem,
                };
                match lhs {
                    HExpr::Var { name, .. } => {
                        // 지역 슬롯 또는 가변 전역 저장소(@co:gN) —
                        // 둘 다 `load/store ty, ptr <name>` 규약이
                        // 동일해 Slot으로 통합한다.
                        let slot = match self.locals.get(name).cloned() {
                            Some(s) => s,
                            None => {
                                let mut gs =
                                    self.mutable_globals.get(name).map(|(_, gname, gty)| Slot {
                                        alloca: gname.clone(),
                                        ty: *gty,
                                    });
                                if gs.is_none() {
                                    gs = self.builtin_shadow_slot(*name);
                                }
                                match gs {
                                    Some(s) => s,
                                    None => {
                                        // 복합 대입은 인터프리터가 대상을
                                        // 먼저 해석해 rhs 평가 전에 실패 —
                                        // rhs를 컴파일하지 않고 raise.
                                        return Ok(self.emit_type_error(&format!(
                                            "undefined variable: {}",
                                            self.symbols.resolve(*name)
                                        )));
                                    }
                                }
                            }
                        };
                        // 섀도 전역은 null(미대입)이면 builtin thunk로
                        // 폴백 — `len += 1`이 미초기화 null을 읽지 않게.
                        let cur_iv = if self.shadow_canon.contains_key(name) {
                            self.emit_shadow_value(*name)?
                        } else {
                            let cur = self.fresh();
                            self.emit(format!(
                                "  {} = load {}, ptr {}",
                                cur,
                                slot.ty.ir(),
                                slot.alloca
                            ));
                            IrValue::new(slot.ty, cur)
                        };
                        let r = self.compile_expr(rhs)?;
                        // `+`는 문자열/박스 의미론 포함 — emit_add 사용.
                        // 다른 연산은 Value 피연산자를 스칼라로 정규화
                        // (compile_binary의 일반 경로와 동일 규약).
                        let newv = if arith == HBinOp::Add {
                            self.emit_add(cur_iv, r)?
                        } else {
                            let mut cl = cur_iv;
                            let mut cr = r;
                            if cl.ty == VTy::Value && cr.ty != VTy::Value {
                                cl = self.coerce(cl, cr.ty)?;
                            } else if cr.ty == VTy::Value && cl.ty != VTy::Value {
                                cr = self.coerce(cr, cl.ty)?;
                            } else if cl.ty == VTy::Value && cr.ty == VTy::Value {
                                cl = self.coerce(cl, VTy::I64)?;
                                cr = self.coerce(cr, VTy::I64)?;
                            }
                            self.emit_arith(arith, cl, cr)?
                        };
                        let newv = self.coerce(newv, slot.ty)?;
                        self.emit(format!(
                            "  store {} {}, ptr {}",
                            slot.ty.ir(),
                            newv.reg,
                            slot.alloca
                        ));
                        // 복합 대입 식의 값은 유닛 — 인터프리터 AssignOp
                        // 규약(Ok(Value::Unit))과 동일하게 boxed unit 반환.
                        self.emit_unit_box()
                    }
                    HExpr::Index { .. } | HExpr::Field { .. } => {
                        self.compile_index_arith(lhs, rhs, arith)
                    }
                    _ => {
                        // 인터프리터 AssignOp: 대상을 읽고 값을 평가·
                        // 연산한 뒤 assign_to `_` 런타임 오류 — 연산
                        // 오류가 대입 오류보다 우선하므로 동일 순서로
                        // 방출한다.
                        let cur = self.compile_expr(lhs)?;
                        let r = self.compile_expr(rhs)?;
                        // `+`는 문자열/박스 의미론 포함 — emit_add 사용
                        // (Var 경로와 동일 규약).
                        if arith == HBinOp::Add {
                            let _ = self.emit_add(cur, r)?;
                        } else {
                            let cur2 = if r.ty != VTy::Value {
                                self.coerce(cur, r.ty)?
                            } else {
                                self.coerce(cur, VTy::I64)?
                            };
                            let r2 = if r.ty == VTy::Value {
                                self.coerce(r, cur2.ty)?
                            } else {
                                r
                            };
                            let _ = self.emit_arith(arith, cur2, r2)?;
                        }
                        Ok(self.emit_type_error("assignment to non-variable target not supported"))
                    }
                }
            }

            HBinOp::Assign => {
                // `target = value` as an expression (statement-level assignments
                // are lowered to a Binary(Assign) expression by the HIR).
                match lhs {
                    HExpr::Var { name, .. } => {
                        // 지역 슬롯 또는 가변 전역 저장소(@co:gN).
                        let slot = match self.locals.get(name).cloned() {
                            Some(s) => s,
                            None => {
                                let mut gs =
                                    self.mutable_globals.get(name).map(|(_, gname, gty)| Slot {
                                        alloca: gname.clone(),
                                        ty: *gty,
                                    });
                                if gs.is_none() {
                                    gs = self.builtin_shadow_slot(*name);
                                }
                                match gs {
                                    Some(s) => s,
                                    None => {
                                        let _ = self.compile_expr(rhs)?;
                                        return Ok(self.emit_type_error(&format!(
                                            "undefined variable: {}",
                                            self.symbols.resolve(*name)
                                        )));
                                    }
                                }
                            }
                        };
                        let v = self.compile_expr(rhs)?;
                        let clos = v.clos;
                        // 값 의미론: 박스를 변수에 재바인딩할 때는 깊은 복제
                        // (별칭 방지 — 인터프리터의 Value clone과 동일).
                        let v = if slot.ty == VTy::Value && v.ty == VTy::Value {
                            self.clone_box(&v)?
                        } else {
                            self.coerce(v, slot.ty)?
                        };
                        self.emit(format!(
                            "  store {} {}, ptr {}",
                            slot.ty.ir(),
                            v.reg,
                            slot.alloca
                        ));
                        match clos {
                            Some(c) => {
                                self.local_closures.insert(*name, c);
                            }
                            None => {
                                self.local_closures.remove(name);
                            }
                        }
                        Ok(v)
                    }
                    HExpr::Index { .. } | HExpr::Field { .. } => self.compile_index_store(lhs, rhs),
                    _ => {
                        // 인터프리터 Assign: 대상을 평가하지 않고 값을
                        // 먼저 평가한 뒤 assign_to `_` 런타임 오류.
                        let _ = self.compile_expr(rhs)?;
                        Ok(self.emit_type_error("assignment to non-variable target not supported"))
                    }
                }
            }

            HBinOp::Range | HBinOp::RangeInclusive => {
                let inclusive = matches!(op, HBinOp::RangeInclusive);
                self.compile_range_binop(lhs, rhs, inclusive)
            }
            _ => {
                let mut l = self.compile_expr(lhs)?;
                let mut r = self.compile_expr(rhs)?;
                // `+`는 emit_add가 문자열/박스/수치 전체 의미론을 처리한다.
                if op == HBinOp::Add {
                    return self.emit_add(l, r);
                }
                // Value 피연산자 정규화: 한쪽이 스칼라면 그 타입으로 언박스.
                // 둘 다 박스면 I64로 가정 — int 리스트 인덱스 산술(m[1]+m[2])이
                // 검증된 표면이고, float끼리는 unbox_f64의 태그 검사로 처리되므로
                // 한쪽만 스칼라 float인 경우까지는 정확하다. 둘 다 박스이면서
                // float 값인 경우는 정적 타입 정보가 없어 미지원(문서화).
                // == / != 이고 한쪽이라도 박스면 둘 다 Value로 승격해
                // co:value_eq 깊은 동등성을 사용 — 비스칼라(빈 튜플=unit
                // 프록시, 컬렉션, enum)와 스칼라/문자열 혼합 비교가
                // "cannot unbox" 없이 태그 불일치 false로 정확히 판정된다.
                if (op == HBinOp::Eq || op == HBinOp::Ne)
                    && (l.ty == VTy::Value || r.ty == VTy::Value)
                {
                    l = self.coerce(l, VTy::Value)?;
                    r = self.coerce(r, VTy::Value)?;
                } else if l.ty == VTy::Value && r.ty != VTy::Value {
                    l = self.coerce(l, r.ty)?;
                } else if r.ty == VTy::Value && l.ty != VTy::Value {
                    r = self.coerce(r, l.ty)?;
                } else if l.ty == VTy::Value && r.ty == VTy::Value {
                    // == / != 는 박스 그대로 emit_comparison에 넘겨
                    // co:value_eq 깊은 동등성을 사용한다 — 컬렉션 동등
                    // 비교 지원. 순서 비교도 박스 그대로 — emit_comparison이
                    // co:val_order로 태그별 동적 디스패치한다(문자열/문자/
                    // 불리언/수치 혼합까지 인터프리터 cmp()와 동일).
                    // 산술만 I64 강제 언박스(비스칼라 float 등은 미지원 —
                    // 문서화된 잔여).
                    if !(op.is_comparison()) {
                        l = self.coerce(l, VTy::I64)?;
                        r = self.coerce(r, VTy::I64)?;
                    }
                }
                if op.is_comparison() {
                    self.emit_comparison(op, l, r)
                } else {
                    self.emit_arith(op, l, r)
                }
            }
        }
    }

    // ---------- 컬렉션 코드젠 (T3: 배열/튜플/맵/인덱싱) ----------

    /// 인덱스 식을 (키 문자열 ptr|"null", 정수 인덱스) 쌍으로 컴파일한다.
    /// 문자열 식은 키 경로, 정수 식은 리스트 경로와 맵 정수 키 정규화에
    /// 함께 쓰인다 — 런타임 태그가 최종 대상을 결정한다(인터프리터와 동일).
    fn compile_index_key(&mut self, index: &HExpr) -> Result<IndexKey> {
        let iv = self.compile_expr(index)?;
        match iv.ty {
            VTy::Ptr => Ok(IndexKey::Static(iv, IrValue::new(VTy::I64, "0"))),
            VTy::I64 => Ok(IndexKey::Static(IrValue::new(VTy::Ptr, "null"), iv)),
            // bool/char/float/Value 키는 정적으로 맵 키인지 위치 인덱스인지
            // 알 수 없다 — 박스로 넘겨 런타임이 대상 태그로 분기시킨다.
            // (이전엔 I32 char를 무조건 문자열 키로, I1/F64를 I64로 강제
            // 변환해 `l[char(1)]` 오류·`m[true]`→"1" 조회 같은 발산이 있었다.)
            VTy::I1 => {
                self.uses_rt = true;
                let b = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:box_bool\"(i1 {})",
                    b, iv.reg
                ));
                Ok(IndexKey::Dyn(IrValue::new(VTy::Value, b)))
            }
            VTy::I32 => {
                self.uses_rt = true;
                let ch = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:box_char\"(i32 {})",
                    ch, iv.reg
                ));
                Ok(IndexKey::Dyn(IrValue::new(VTy::Value, ch)))
            }
            VTy::F64 => {
                self.uses_rt = true;
                let fb = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:box_f64\"(double {})",
                    fb, iv.reg
                ));
                Ok(IndexKey::Dyn(IrValue::new(VTy::Value, fb)))
            }
            VTy::Value => Ok(IndexKey::Dyn(iv)),
        }
    }

    /// 대입 대상 사슬(Var 또는 Index 중첩)에서 "값 슬롯 ptr"을 얻는다.
    /// 복제 없이 참조를 따라가므로 중첩 대입 m[a][b]=v가 원본을 정확히
    /// 갱신한다(인터프리터 update_indexed의 종료 상태와 동일).
    /// 인터프리터 `update_indexed`의 object 사슬 유효성(HIR) —
    /// Index 중첩 대상의 object는 Var 또는 Index만 허용된다
    /// (update_indexed가 assign_to가 아닌 자기 재귀를 쓰므로 Field는
    /// `p.x[0] = v`에서 "expected index target" 오류가 된다).
    fn hir_index_chain_ok(e: &HExpr) -> bool {
        match e {
            HExpr::Var { .. } => true,
            HExpr::Index { object, .. } => Self::hir_index_chain_ok(object),
            _ => false,
        }
    }

    /// 인터프리터 `assign_to` 기준 Field 사슬 유효성 — Field의 object는
    /// assign_to 재귀를 타므로 Var/Index/Field 모두 허용된다.
    fn hir_field_chain_ok(e: &HExpr) -> bool {
        match e {
            HExpr::Var { .. } => true,
            HExpr::Index { object, .. } => Self::hir_index_chain_ok(object),
            HExpr::Field { object, .. } => Self::hir_field_chain_ok(object),
            _ => false,
        }
    }

    /// Index/Field 대입 대상의 유효성 — 무효면 인터프리터가 내는
    /// 런타임 오류 메시지를 반환한다(최상위 대상 자체는 Index/Field만
    /// 여기 도달한다 — 나머지는 호출부의 `_` 팔이 처리).
    fn hir_assign_invalid(e: &HExpr) -> Option<&'static str> {
        match e {
            HExpr::Index { object, .. } if !Self::hir_index_chain_ok(object) => {
                Some("expected index target")
            }
            HExpr::Field { object, .. } if !Self::hir_field_chain_ok(object) => {
                Some("assignment to non-variable target not supported")
            }
            _ => None,
        }
    }

    /// 무효 대입 대상의 부수효과 보존 평가 — 인터프리터 update_indexed는
    /// 인덱스→객체 순, update_field는 객체 순으로 평가한 뒤 오류를 낸다.
    /// 값/읽기/연산은 호출부에서 이미 방출됐다.
    fn emit_invalid_assign_evals(&mut self, target: &HExpr) -> Result<()> {
        match target {
            HExpr::Index { object, index, .. } => {
                let _ = self.compile_expr(index)?;
                let _ = self.compile_expr(object)?;
            }
            HExpr::Field { object, .. } => {
                let _ = self.compile_expr(object)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn compile_target_slot(&mut self, target: &HExpr) -> Result<IrValue> {
        match target {
            HExpr::Var { name, .. } => {
                // 지역 슬롯 또는 Value 타입 가변 전역 — 전역은 박스 ptr을
                // 로드해 반환하므로 컬렉션 내부 변이가 그대로 공유된다
                // (맵/리스트는 참조 의미론). 스칼라 슬롯은 컬렉션 박스가
                // 아니다 — `load ptr`가 i64 비트를 포인터로 오독해
                // co:field_slot 등이 세그폴트하던 버그. 인터프리터의
                // index_assign/field_assign 타입 오류에 해당하는
                // catchable 런타임 오류로 전환한다.
                if self.shadow_canon.contains_key(name) {
                    // 섀도 — null(미대입)이면 builtin thunk 박스.
                    return self.emit_shadow_value(*name);
                }
                if let Some(slot) = self.locals.get(name) {
                    if slot.ty != VTy::Value {
                        return Ok(self
                            .emit_type_error("index/field assignment target is not a collection"));
                    }
                    let alloca = slot.alloca.clone();
                    let boxp = self.fresh();
                    self.emit(format!("  {} = load ptr, ptr {}", boxp, alloca));
                    return Ok(IrValue::new(VTy::Value, boxp));
                }
                // 스칼라 전역은 존재하지만 컬렉션이 아니다 — 기존엔
                // Value 필터에 걸려 "undefined variable"로 잘못 보고됐다.
                if self
                    .mutable_globals
                    .get(name)
                    .is_some_and(|(_, _, gty)| *gty != VTy::Value)
                {
                    return Ok(
                        self.emit_type_error("index/field assignment target is not a collection")
                    );
                }
                let alloca = match self
                    .mutable_globals
                    .get(name)
                    .and_then(|(_, gname, gty)| (*gty == VTy::Value).then(|| gname.clone()))
                {
                    Some(g) => g,
                    None => {
                        match self
                            .builtin_shadow_slot(*name)
                            .and_then(|s| (s.ty == VTy::Value).then_some(s.alloca))
                        {
                            Some(g) => g,
                            None => {
                                return Ok(self.emit_type_error(&format!(
                                    "undefined variable: {}",
                                    self.symbols.resolve(*name)
                                )));
                            }
                        }
                    }
                };
                let boxp = self.fresh();
                self.emit(format!("  {} = load ptr, ptr {}", boxp, alloca));
                Ok(IrValue::new(VTy::Value, boxp))
            }
            HExpr::Index { object, index, .. } => {
                let obj = self.compile_target_box(object)?;
                if obj.ty != VTy::Value {
                    // 비컬렉션 인덱스 대입 대상 — rhs는 호출자가 이미
                    // 평가했고 interp는 인덱스 식도 평가한 뒤 실패하므로
                    // 키 컴파일 후 raise.
                    let _ = self.compile_index_key(index)?;
                    return Ok(self.emit_type_error("indexing a non-collection value"));
                }
                self.uses_rt = true;
                let out = self.fresh();
                match self.compile_index_key(index)? {
                    // 쓰기 최종 단계: 맵 미존재 키를 append하는 변형 사용.
                    IndexKey::Static(kb, ii) => self.emit(format!(
                        "  {} = call ptr @\"co:index_slot_insert\"(ptr {}, ptr {}, i64 {})",
                        out, obj.reg, kb.reg, ii.reg
                    )),
                    IndexKey::Dyn(kb) => self.emit(format!(
                        "  {} = call ptr @\"co:index_slot_key\"(ptr {}, ptr {})",
                        out, obj.reg, kb.reg
                    )),
                }
                // index_slot_insert의 반환값도 %co.value ptr — Var 경로와 동일 태그.
                Ok(IrValue::new(VTy::Value, out))
            }
            HExpr::Field { object, field, .. } => {
                // `p.x = v` 최종 단계 — 구조체는 미존재 필드를 오류로,
                // 맵은 새 키를 추가한다(co:field_slot).
                let obj = self.compile_target_box(object)?;
                if obj.ty != VTy::Value {
                    return Err(LlvmError::Type(
                        "field store target is not a collection".into(),
                    ));
                }
                let key = self.str_ptr(self.symbols.resolve(*field));
                self.uses_rt = true;
                let out = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:field_slot\"(ptr {}, ptr {})",
                    out, obj.reg, key.reg
                ));
                Ok(IrValue::new(VTy::Value, out))
            }
            _ => Err(LlvmError::Unsupported(
                "assignment to non-variable/index target".into(),
            )),
        }
    }

    /// 대상 사슬의 컨테이너 박스를 참조로 얻는다 (복제 금지 경로).
    fn compile_target_box(&mut self, object: &HExpr) -> Result<IrValue> {
        match object {
            // Var: 슬롯에서 박스 ptr 로드 — 헤더가 공유되므로 이후
            // index_store의 원소 교체가 원본에 그대로 반영된다.
            HExpr::Var { .. } => self.compile_target_slot(object),
            // 중첩 Index: 하위 슬롯 ptr 자체가 곧 박스(복제 없음).
            HExpr::Index { .. } => self.compile_target_slot(object),
            // 중첩 Field(`a.b.c = v`의 `a.b`): 존재하는 필드의 슬롯 ptr가
            // 곧 하위 박스 — strict 조회(미존재는 co:index_slot이 죽인다).
            HExpr::Field { object, field, .. } => {
                let obj = self.compile_target_box(object)?;
                if obj.ty != VTy::Value {
                    return Err(LlvmError::Type(
                        "assignment through a non-collection field path".into(),
                    ));
                }
                let key = self.str_ptr(self.symbols.resolve(*field));
                self.uses_rt = true;
                let out = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:index_slot\"(ptr {}, ptr {}, i64 0)",
                    out, obj.reg, key.reg
                ));
                Ok(IrValue::new(VTy::Value, out))
            }
            _ => Err(LlvmError::Unsupported(
                "assignment through a non-variable/index path".into(),
            )),
        }
    }

    /// `target = value` 인덱스 대입. RHS는 값 의미론에 맞춰 새 박스로
    /// 만들어(공유 박스는 깊은 복제) 대상 슬롯에 기록한다.
    fn compile_index_store(&mut self, target: &HExpr, rhs: &HExpr) -> Result<IrValue> {
        let v = self.compile_expr(rhs)?;
        let b = if v.ty == VTy::Value {
            self.clone_box(&v)?
        } else {
            self.box_value(v)?
        };
        if let Some(msg) = Self::hir_assign_invalid(target) {
            // 인터프리터는 값을 먼저 평가한 뒤(위 rhs) 대상 식들을
            // 평가하고 런타임 오류를 낸다 — catchable raise로 전환.
            self.emit_invalid_assign_evals(target)?;
            return Ok(self.emit_type_error(msg));
        }
        let slot = self.compile_target_slot(target)?;
        if slot.ty != VTy::Value {
            return Err(LlvmError::Type("index store target is not a slot".into()));
        }
        self.uses_rt = true;
        // 박스 내용 통째로 슬롯에 복사 — 구조체는 first-class이므로
        // aggregate load/store가 유효하다(단, 타입이 먼저 선언돼야 함:
        // RT 블록이 fn_defs보다 앞에 오는 이유).
        let val = self.fresh();
        self.emit(format!("  {} = load %co.value, ptr {}", val, b.reg));
        self.emit(format!("  store %co.value {}, ptr {}", val, slot.reg));
        Ok(b)
    }

    /// `target op= value` 인덱스 복합 대입. 현재 값을 슬롯에서 읽어
    /// 산술한 뒤 새 박스로 다시 기록한다(인터프리터 eval_compound 대응).
    fn compile_index_arith(&mut self, target: &HExpr, rhs: &HExpr, op: HBinOp) -> Result<IrValue> {
        if let Some(msg) = Self::hir_assign_invalid(target) {
            // 인터프리터 AssignOp: 대상을 먼저 읽고(eval_expr) 값을
            // 평가·연산한 뒤 assign_to 재귀가 대상을 재평가하고 런타임
            // 오류를 낸다. 읽기 평가·연산 자체가 오류를 낼 수 있으므로
            // 본 경로와 동일한 순서로 방출한다(연산 오류가 대입 오류보다
            // 우선 — `mk().x += 1`의 "addable types" 사례).
            let cur = self.compile_expr(target)?;
            let r = self.compile_expr(rhs)?;
            // `+`는 문자열/박스 의미론 포함 — emit_add 사용(본 경로와
            // 동일 규약).
            if op == HBinOp::Add {
                let _ = self.emit_add(cur, r)?;
            } else {
                let cur2 = if r.ty != VTy::Value {
                    self.coerce(cur, r.ty)?
                } else {
                    self.coerce(cur, VTy::I64)?
                };
                let r2 = if r.ty == VTy::Value {
                    self.coerce(r, cur2.ty)?
                } else {
                    r
                };
                let _ = self.emit_arith(op, cur2, r2)?;
            }
            self.emit_invalid_assign_evals(target)?;
            return Ok(self.emit_type_error(msg));
        }
        let slot = self.compile_target_slot(target)?;
        if slot.ty != VTy::Value {
            return Err(LlvmError::Type("index store target is not a slot".into()));
        }
        let cur = IrValue::new(VTy::Value, slot.reg.clone());
        let r = self.compile_expr(rhs)?;
        // 현재 값 언박스: r이 스칼라면 그 타입으로, 둘 다 박스면 I64.
        let cur2 = if r.ty != VTy::Value {
            self.coerce(cur, r.ty)?
        } else {
            self.coerce(cur, VTy::I64)?
        };
        let r2 = if r.ty == VTy::Value {
            self.coerce(r, cur2.ty)?
        } else {
            r
        };
        let newv = self.emit_arith(op, cur2, r2)?;
        let b = self.box_value(newv)?;
        self.uses_rt = true;
        let val = self.fresh();
        self.emit(format!("  {} = load %co.value, ptr {}", val, b.reg));
        self.emit(format!("  store %co.value {}, ptr {}", val, slot.reg));
        // 복합 대입 식의 값은 유닛(interp AssignOp 규약).
        let _ = b;
        self.emit_unit_box()
    }

    /// 배열/튜플 리터럴: 용량을 미리 잡은 리스트 헤더에 원소를 채우고
    /// 태그(5=리스트, 7=튜플)로 감싼다. 빌드 단계 기록은 경계 검사 없이
    /// 이루어진다(컴파일 타임에 인덱스가 보장됨).
    fn compile_seq_literal(&mut self, elements: &[HExpr], is_tuple: bool) -> Result<IrValue> {
        self.uses_rt = true;
        let n = elements.len() as i64;
        let h = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:list_new\"(i64 {})", h, n));
        for (i, el) in elements.iter().enumerate() {
            let v = self.compile_expr(el)?;
            let b = self.box_value(v)?;
            self.emit(format!(
                "  call void @\"co:list_store\"(ptr {}, i64 {}, ptr {})",
                h, i as i64, b.reg
            ));
        }
        let wrap = if is_tuple {
            "co:wrap_tuple"
        } else {
            "co:wrap_list"
        };
        let out = self.fresh();
        self.emit(format!("  {} = call ptr @\"{}\"(ptr {})", out, wrap, h));
        Ok(IrValue::new(VTy::Value, out))
    }

    /// 맵 리터럴: 초기 용량으로 헤더를 만들고 엔트리마다 map_put.
    /// 키는 스칼라 태그를 문자열로 정규화(key_bytes) — 인터프리터의
    /// 키 정규화(display 문자열)와 동일한 규칙.
    /// 문자열 상수를 전역으로 인터닝하고 첫 바이트 ptr을 반환한다.
    fn str_ptr(&mut self, s: &str) -> IrValue {
        let g = self.intern_str(s);
        let p = self.fresh();
        self.emit(format!(
            "  {} = getelementptr inbounds [{} x i8], ptr {}, i64 0, i64 0",
            p,
            s.len() + 1,
            g
        ));
        IrValue::new(VTy::Ptr, p)
    }

    /// 구조체 리터럴(T5) — 태그 6 맵 박스에 `__struct__` 마커(문자열)를
    /// 먼저 심고 필드를 채운다. 맵 머신(index/eq/display)을 전부 재사용해
    /// 별도 레이아웃이 필요 없다. 인터프리터 `Value::Struct`와 동일하게
    /// `p.x` 필드 접근과 `p == q` 구조 동등 비교가 동작한다.
    fn compile_struct_literal(
        &mut self,
        name: co_symbol::SymbolId,
        fields: &[(co_symbol::SymbolId, HExpr)],
    ) -> Result<IrValue> {
        self.uses_rt = true;
        let type_name = self.symbols.resolve(name).to_string();
        let m = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:map_new\"(i64 {})",
            m,
            fields.len() + 1
        ));
        // `__struct__` 마커 — 이 맵이 구조체임을 나타낸다.
        let marker_key = self.str_ptr("__struct__");
        let marker_val = self.str_ptr(&type_name);
        let marker_box = self.box_value(marker_val)?;
        self.emit(format!(
            "  call void @\"co:map_put\"(ptr {}, ptr {}, ptr {})",
            m, marker_key.reg, marker_box.reg
        ));
        // 인터프리터는 HashMap 필드를 이름순으로 정렬해 표시한다 —
        // 삽입 순서를 동일하게 맞춰 `str(p)` 출력이 백엔드 간 일치하도록 한다.
        let mut sorted: Vec<&(co_symbol::SymbolId, HExpr)> = fields.iter().collect();
        sorted.sort_by_key(|f| self.symbols.resolve(f.0));
        for (k, v_expr) in sorted {
            let key = self.str_ptr(self.symbols.resolve(*k));
            let v = self.compile_expr(v_expr)?;
            let b = self.box_value(v)?;
            self.emit(format!(
                "  call void @\"co:map_put\"(ptr {}, ptr {}, ptr {})",
                m, key.reg, b.reg
            ));
        }
        let out = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:wrap_map\"(ptr {})", out, m));
        Ok(IrValue::new(VTy::Value, out))
    }

    /// enum 변형 생성(T6) — 태그 10 박스. 페이로드는 %co.list 헤더이고
    /// elems[0]=변형명, elems[1]=타입명(문자열 박스), elems[2..]=필드.
    /// 패턴 매칭은 변형명 strcmp + 길이로 판정한다(인터프리터의
    /// variant_name 비교와 동일 — 타입명은 표시용).
    fn compile_enum_construct(
        &mut self,
        type_name: co_symbol::SymbolId,
        variant: co_symbol::SymbolId,
        args: &[HExpr],
        bare: bool,
    ) -> Result<IrValue> {
        self.uses_rt = true;
        // 인자 수 검증 — 인터프리터/VM은 잘못된 arity를 명시 오류로
        // 거부한다(이전엔 LLVM이 묵인해 0필드 변형을 만들었다).
        // Option/Result는 프렐류드라 hir.enums에 없으므로 이름으로 판정.
        let expected = {
            let tn = self.symbols.resolve(type_name);
            let vn = self.symbols.resolve(variant);
            match (tn, vn) {
                ("Option", "Some") | ("Result", "Ok") | ("Result", "Err") => Some(1),
                ("Option", "None") => Some(0),
                _ => self.enum_arity.get(&(type_name, variant)).copied(),
            }
        };
        if expected.is_none() && self.enum_types.contains(&type_name) {
            // 선언된 enum의 미선언 변형(`E::C`) — 인터프리터/VM은 enum
            // 디스크립터 맵의 키 조회 실패로 런타임 오류(catchable)를
            // 내는데 LLVM은 조용히 변형 값을 만들던 발산. 동일하게
            // co:raise로 보내고 이후 생성은 dead code로 둔다.
            self.emit("  call void @\"co:raise\"(ptr @\"co:rt.msg.key\")");
            self.emit_raise_divert();
            let dead_l = self.fresh_label("enum.dead");
            self.start_block(dead_l);
        }
        if let Some(want) = expected {
            if bare && want > 0 && args.is_empty() {
                // bare 생성자 참조(`E::A`, `Some`) — 호출 인자가 없으므로
                // 변형이 아니라 생성자 "값"(태그11)을 만든다. 인터프리터의
                // EnumConstructor에 해당 — .len()은 arity, 호출 시 변형 생성.
                return self.emit_enum_ctor_value(type_name, variant, want);
            }
            if args.len() != want {
                return self.emit_arity_error(args);
            }
            // `None` bare 참조도 desugar가 bare:false/args:[]로 내리므로
            // Option::None은 호출형이 아닌 값으로 면제한다.
            let is_none_value = self.symbols.resolve(type_name) == "Option"
                && self.symbols.resolve(variant) == "None";
            if !bare && want == 0 && args.is_empty() && !is_none_value {
                // `Color::Red()` — 0-인자 변형은 bare 참조가
                // 이미 변형 "값"이므로 `()` 호출은 비함수 값 호출이다.
                // interp/VM은 런타임 오류 — co:die로 동일 의미론.
                self.emit("  call void @\"co:raise\"(ptr @\"co:rt.msg.notfn\")");
                self.emit_raise_divert();
                // 도달 불가 블록 — 이후 IR 생성을 위해 새 블록에서 계속.
                let dead_l = self.fresh_label("enum.dead");
                self.start_block(dead_l);
            }
        }
        let n = args.len() as i64;
        let h = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:list_new\"(i64 {})",
            h,
            n + 2
        ));
        // elems[0] = 변형 이름, elems[1] = 타입 이름 — 문자열 박스로 저장.
        for (i, s) in [
            self.symbols.resolve(variant).to_string(),
            self.symbols.resolve(type_name).to_string(),
        ]
        .iter()
        .enumerate()
        {
            let key = self.str_ptr(s);
            let b = self.box_value(key)?;
            self.emit(format!(
                "  call void @\"co:list_store\"(ptr {}, i64 {}, ptr {})",
                h, i as i64, b.reg
            ));
        }
        for (i, arg) in args.iter().enumerate() {
            let v = self.compile_expr(arg)?;
            let b = self.box_value(v)?;
            self.emit(format!(
                "  call void @\"co:list_store\"(ptr {}, i64 {}, ptr {})",
                h,
                i as i64 + 2,
                b.reg
            ));
        }
        let out = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:wrap_enum\"(ptr {})", out, h));
        Ok(IrValue::new(VTy::Value, out))
    }

    /// try 진입점 — finally가 있으면 try-finally 디슈거로, 없으면
    /// try/catch(또는 본문만)으로 내린다.
    fn compile_try(
        &mut self,
        body: &HBlock,
        catch_pat: Option<&HPattern>,
        handler: Option<&HBlock>,
        finally: Option<&HBlock>,
    ) -> Result<IrValue> {
        match finally {
            None => match handler {
                Some(h) => self.compile_try_catch(body, catch_pat, h),
                None => self.emit_value_block(body, true),
            },
            Some(f) => self.compile_try_finally(body, catch_pat, handler, f),
        }
    }

    /// try/catch/finally 디슈거 — `try { try{body}catch{handler} } finally {F}`.
    /// 바깥 핸들러(fin.handler)는 "예외 값 보존 → F 실행 → 재전파" 트램펄린,
    /// 정상 완료는 값을 슬롯에 보존한 뒤 F를 인라인 실행한다. return/
    /// break/continue는 finally_stack 언와인드(emit_finally_unwind)가 F를
    /// 복제 실행한다 — 바이트코드 백엔드와 동일 구조.
    fn compile_try_finally(
        &mut self,
        body: &HBlock,
        catch_pat: Option<&HPattern>,
        handler: Option<&HBlock>,
        f: &HBlock,
    ) -> Result<IrValue> {
        self.pre_promote_try(body, handler, Some(f));
        self.uses_try = true;
        self.uses_rt = true;
        self.ensure_bail();

        let fin_handler_l = self.fresh_label("fin.handler");
        let end_l = self.fresh_label("fin.end");
        // 예외 트램펄린용 보존 슬롯 — F 실행 동안 exc 전역은 비워야
        // F 안의 호출들이 exc_check로 다시 디비트되지 않는다.
        let exc_slot = self.fresh();
        self.emit_alloca(&exc_slot, "ptr");
        let kind_slot = self.fresh();
        self.emit_alloca(&kind_slot, "i64");

        self.try_handlers.push(fin_handler_l.clone());
        let ctx = FinallyCtx {
            finally: f.clone(),
            snap: self.snap_locals(),
            handler_depth: self.try_handlers.len() - 1,
        };
        self.finally_stack.push(ctx);

        // 보호 영역 — catch가 있으면 내부 try-catch, 없으면 본문.
        let region_v = match handler {
            Some(h) => self.compile_try_catch(body, catch_pat, h)?,
            None => self.emit_value_block(body, true)?,
        };
        let region_falls = !self.terminated();
        self.try_handlers.pop();
        let ctx = self.finally_stack.pop().expect("pushed above");

        // 정상 완료 — 값을 타입드 슬롯에 보존하고 finally를 실행한다.
        // finally 값은 폐기하고 보존 값을 end에서 복원한다.
        let mut vslot: Option<(String, &'static str)> = None;
        let mut normal_br = false;
        if region_falls {
            let slot = self.fresh();
            self.emit_alloca(&slot, region_v.ty.ir());
            self.emit(format!(
                "  store {} {}, ptr {}",
                region_v.ty.ir(),
                region_v.reg,
                slot
            ));
            vslot = Some((slot, region_v.ty.ir()));
            self.apply_scope_snap(ctx.snap.clone());
            let _ = self.emit_value_block(f, true)?;
            if !self.terminated() {
                self.emit_term(format!("  br label %{}", end_l));
                normal_br = true;
            }
        }

        // 예외 트램펄린 — 던져진 값을 슬롯에 보존하고 전역을 비운 뒤
        // finally를 실행하고, 복원해 바깥 핸들러(없으면 bail)로 재전파.
        self.start_block(fin_handler_l);
        let exc = self.fresh();
        self.emit(format!("  {} = load ptr, ptr @\"co:exc_value\"", exc));
        self.emit("  store ptr null, ptr @\"co:exc_value\"");
        let kind = self.fresh();
        self.emit(format!("  {} = load i64, ptr @\"co:exc_thrown\"", kind));
        self.emit("  store i64 0, ptr @\"co:exc_thrown\"");
        self.emit(format!("  store ptr {}, ptr {}", exc, exc_slot));
        self.emit(format!("  store i64 {}, ptr {}", kind, kind_slot));
        self.apply_scope_snap(ctx.snap);
        let _ = self.emit_value_block(f, true)?;
        if !self.terminated() {
            let e2 = self.fresh();
            self.emit(format!("  {} = load ptr, ptr {}", e2, exc_slot));
            self.emit(format!("  store ptr {}, ptr @\"co:exc_value\"", e2));
            let k2 = self.fresh();
            self.emit(format!("  {} = load i64, ptr {}", k2, kind_slot));
            self.emit(format!("  store i64 {}, ptr @\"co:exc_thrown\"", k2));
            let target = match self.try_handlers.last().cloned() {
                Some(h) => h,
                None => {
                    self.ensure_bail();
                    self.fn_bail.clone().expect("ensure_bail set it")
                }
            };
            self.emit_term(format!("  br label %{}", target));
        }

        if normal_br {
            // end의 유일한 선행자는 정상 경로 — phi 없이 슬롯 로드.
            self.start_block(end_l);
            let (slot, ty) = vslot.expect("normal path stored");
            let r = self.fresh();
            self.emit(format!("  {} = load {}, ptr {}", r, ty, slot));
            Ok(IrValue::new(region_v.ty, r))
        } else {
            // 정상 완료 경로가 없거나 finally가 항상 diverge —
            // try 표현식은 값을 생산하지 않는다.
            Ok(IrValue::new(VTy::I64, "0"))
        }
    }

    /// finally_stack[from..]을 팝하며 각 try의 finally 블록을 별도
    /// 트램펄린 블록으로 방출한다(안쪽→바깥쪽 순서). 각 트램펄린은
    /// finally 본문을 실행한 뒤 다음 블록으로 br한다 — 호출부는 체인
    /// 마지막 블록에서 최종 종료(ret/br)를 방출한다. 컴파일 타임
    /// 상태(스코프/핸들러/finally_stack)는 복원된다 — 이어지는 코드는
    /// 도달 불가지만 이름 해석은 정상 스코프에서 이뤄져야 한다.
    /// finally 안의 중첩 exit은 남은 (바깥) ctx만 보고 재귀 언와인드.
    fn emit_finally_unwind(&mut self, from: usize) -> Result<()> {
        let exit_snap = self.snap_locals();
        let mut saved: Vec<FinallyCtx> = Vec::new();
        let mut popped_handlers: Vec<String> = Vec::new();
        while self.finally_stack.len() > from {
            let ctx = self.finally_stack.pop().expect("len checked");
            let lbl = self.fresh_label("fin.tramp");
            self.emit_term(format!("  br label %{}", lbl));
            self.start_block(lbl);
            // finally 안의 throw는 이 try의 핸들러가 아니라 바깥
            // 핸들러로 가야 하므로 스택을 try 진입 깊이로 절단한다.
            while self.try_handlers.len() > ctx.handler_depth {
                popped_handlers.push(self.try_handlers.pop().expect("len checked"));
            }
            // finally는 try 진입 스코프에서 이름을 해석한다.
            self.apply_scope_snap(ctx.snap.clone());
            let _ = self.emit_value_block(&ctx.finally, true)?;
            saved.push(ctx);
            if self.terminated() {
                break; // finally가 diverge — 나머지 체인은 도달 불가
            }
        }
        for h in popped_handlers.into_iter().rev() {
            self.try_handlers.push(h);
        }
        for ctx in saved.into_iter().rev() {
            self.finally_stack.push(ctx);
        }
        self.apply_scope_snap(exit_snap);
        Ok(())
    }

    /// try/catch 코드젠(T5) — 전역 예외 상태 1개(`@\"co:exc_value\"`, 박스
    /// ptr 또는 null)와 컴파일 타임 핸들러 레이블 스택으로 구현한다.
    ///
    /// - throw: 값을 박싱해 전역에 저장 → 현재 핸들러로 br(같은 함수),
    ///   없으면 bail 블록으로 `ret i64 0`(상위 전파).
    /// - 호출 후: 사용자 함수 호출마다 전역 검사 — 세팅돼 있으면 현재
    ///   핸들러로 분기(포착)하거나 bail로 전파한다.
    /// - 미포획: 프로그램 끝까지 전파되면 `@main`이 `co:die`로 exit 1.
    ///
    /// catch 바인딩은 `catch name`/`catch _`/무인자 외에 match와 같은
    /// 패턴(Wild/Lit/Or/Range/Binding)을 지원한다 — 패턴 불일치는 예외를
    /// 외부 핸들러로 재전파한다(인터프리터의 match_pattern 실패와 동일
    /// 의미). Tuple/Constructor 패턴은 미지원 오류.
    fn compile_try_catch(
        &mut self,
        body: &HBlock,
        catch_pat: Option<&HPattern>,
        handler: &HBlock,
    ) -> Result<IrValue> {
        self.pre_promote_try(body, Some(handler), None);
        let complex_catch = matches!(
            catch_pat,
            Some(p) if !matches!(p, HPattern::Wild(_) | HPattern::Binding { .. })
        );
        let catch_name = match catch_pat {
            None => None,
            Some(HPattern::Wild(_)) => None,
            Some(HPattern::Binding { name, .. }) => Some(*name),
            _ => None,
        };
        self.uses_try = true;
        self.uses_rt = true;
        self.ensure_bail();

        let handler_l = self.fresh_label("exc.handler");
        let end_l = self.fresh_label("exc.end");
        // 혼합 타입 arm 통일 슬롯 — 각 arm이 자연값을 박스해 저장하고,
        // arm 타입이 엇갈리면 end에서 로드해 Value로 통일한다
        // (tree/VM의 동적 타이핑과 동일 의미론). 동일 타입이면 phi
        // fast path를 쓰고 슬롯 저장은 dead code로 남는다.
        let mix_slot = self.fresh();
        self.emit_alloca(&mix_slot, "ptr");
        self.try_handlers.push(handler_l.clone());

        // 본문 — 도중에 핸들러/ bail로 점프할 수 있다.
        let body_v = self.emit_value_block(body, true)?;
        let body_end = self.current().label.clone();
        let body_br = !self.terminated();
        if body_br {
            let bb = self.box_value(body_v.clone())?;
            self.emit(format!("  store ptr {}, ptr {}", bb.reg, mix_slot));
            self.emit_term(format!("  br label %{}", end_l));
        }
        self.try_handlers.pop();

        // 핸들러 진입 — throw/전파가 예외 값을 전역에 남긴 채 온다.
        self.start_block(handler_l.clone());
        let exc = self.fresh();
        self.emit(format!("  {} = load ptr, ptr @\"co:exc_value\"", exc));
        self.emit("  store ptr null, ptr @\"co:exc_value\"");
        // 에러 종류도 함께 소비 — 패턴 불일치 재전파 시 복원해야
        // async 태스크 경계의 throw/런타임 구분이 유지된다.
        let exc_kind = self.fresh();
        self.emit(format!("  {} = load i64, ptr @\"co:exc_thrown\"", exc_kind));
        self.emit("  store i64 0, ptr @\"co:exc_thrown\"");
        // catch 바인딩은 핸들러 스코프 — 핸들러 종료 시 복원한다.
        let saved_locals = self.locals.clone();
        if let Some(sym) = catch_name {
            let alloca = self.fresh();
            self.emit_alloca(&alloca, "ptr");
            self.emit(format!("  store ptr {}, ptr {}", exc, alloca));
            self.locals.insert(
                sym,
                Slot {
                    alloca,
                    ty: VTy::Value,
                },
            );
        }

        // 복합 catch 패턴 — 예외 값을 패턴 테스트로 걸러 pass에서만
        // 핸들러를 실행하고, 불일치 시 fail 블록에서 예외를 복원해
        // 외부 핸들러/bail로 재전파한다.
        let mut catch_fail: Option<(String, String)> = None;
        if complex_catch {
            let pass_l = self.fresh_label("exc.pass");
            let fail_l = self.fresh_label("exc.fail");
            let exc_v = IrValue::new(VTy::Value, exc.clone());
            // `catch None`도 match와 동일하게 Option(None) 변형 패턴으로 해석.
            let none_pat;
            let cpat = match catch_pat.expect("complex catch") {
                HPattern::Binding { name, span } if self.symbols.resolve(*name) == "None" => {
                    none_pat = HPattern::Constructor {
                        name: *name,
                        fields: Vec::new(),
                        span: *span,
                    };
                    &none_pat
                }
                p => p,
            };
            self.emit_pattern_test(&exc_v, cpat, &pass_l, &fail_l)?;
            self.start_block(pass_l);
            // catch 페이로드 타입은 알 수 없다(던져진 값의 정적 타입 부재).
            self.bind_pattern(cpat, &exc_v, None, None)?;
            catch_fail = Some((fail_l, exc));
        }

        // arm 값 — coerce하지 않고 자연값을 슬롯에 박스로 저장한다.
        // 타입 통일은 end 블록에서 결정한다(동일 타입 phi / 혼합 Value).
        let handler_raw = self.emit_value_block(handler, true)?;
        let handler_div = self.terminated();
        if !handler_div {
            let hb = self.box_value(handler_raw.clone())?;
            self.emit(format!("  store ptr {}, ptr {}", hb.reg, mix_slot));
        }
        let handler_end = self.current().label.clone();
        let handler_br = !self.terminated();
        if handler_br {
            self.emit_term(format!("  br label %{}", end_l));
        }
        self.locals = saved_locals;

        // 패턴 불일치 — 예외 값을 전역에 복원하고 외부 핸들러(없으면
        // bail)로 재전파한다. 이 try의 핸들러는 이미 pop된 상태다.
        if let Some((fail_l, exc_reg)) = catch_fail {
            self.start_block(fail_l);
            self.emit(format!("  store ptr {}, ptr @\"co:exc_value\"", exc_reg));
            self.emit(format!("  store i64 {}, ptr @\"co:exc_thrown\"", exc_kind));
            let target = match self.try_handlers.last().cloned() {
                Some(h) => h,
                None => {
                    self.ensure_bail();
                    self.fn_bail.clone().expect("ensure_bail set it")
                }
            };
            self.emit_term(format!("  br label %{}", target));
        }

        self.start_block(end_l);
        // phi 선행자는 실제로 end에 분기한 블록만 나열한다(검증기 규약).
        // arm 타입이 동일하면 phi fast path, 엇갈리면 슬롯에서 박스 값을
        // 로드해 Value로 통일한다 — coerce 강제는 "cannot coerce" 오류와
        // lossy 변환(fptosi 절단)을 유발하므로 쓰지 않는다.
        match (body_br, handler_br) {
            (true, true) => {
                if body_v.ty == handler_raw.ty {
                    let result = self.fresh();
                    self.emit(format!(
                        "  {} = phi {} [ {}, %{} ], [ {}, %{} ]",
                        result,
                        body_v.ty.ir(),
                        body_v.reg,
                        body_end,
                        handler_raw.reg,
                        handler_end
                    ));
                    Ok(IrValue::new(body_v.ty, result))
                } else {
                    let res = self.fresh();
                    self.emit(format!("  {} = load ptr, ptr {}", res, mix_slot));
                    Ok(IrValue::new(VTy::Value, res))
                }
            }
            (true, false) => Ok(body_v),
            (false, true) => Ok(handler_raw),
            (false, false) => {
                self.emit_term("  unreachable");
                Ok(IrValue::new(VTy::I64, "0"))
            }
        }
    }

    /// 현재 함수의 전파용 bail 블록을 보장한다.
    fn ensure_bail(&mut self) {
        if self.fn_bail.is_none() {
            let bail = self.fresh_label("exc.bail");
            self.fn_bail = Some(bail);
        }
    }

    /// 예외 전파 검사 — 사용자 함수 호출 직후에 호출한다. 예외가 세팅돼
    /// 있으면 현재 핸들러로 분기(포착)하거나 bail로 즉시 반환(전파)한다.
    fn emit_exc_check(&mut self) {
        if !self.uses_try {
            return;
        }
        let exv = self.fresh();
        self.emit(format!("  {} = load ptr, ptr @\"co:exc_value\"", exv));
        let has = self.fresh();
        self.emit(format!("  {} = icmp ne ptr {}, null", has, exv));
        let cont = self.fresh_label("exc.cont");
        let target = match self.try_handlers.last().cloned() {
            Some(h) => h,
            None => {
                self.ensure_bail();
                self.fn_bail.clone().expect("ensure_bail set it")
            }
        };
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            has, target, cont
        ));
        self.start_block(cont);
    }

    /// `co:raise` 직후 전용 디버트 — raise가 반환했다는 것은 armed=1로
    /// exc_value가 세팅됐다는 뜻이므로 검사 없이 현재 핸들러/bail로
    /// 바로 분기한다(인터프리터/VM의 즉시 오류와 동일 지점 포착).
    fn emit_raise_divert(&mut self) {
        let target = match self.try_handlers.last().cloned() {
            Some(h) => h,
            None => {
                self.ensure_bail();
                self.fn_bail.clone().expect("ensure_bail set it")
            }
        };
        self.emit_term(format!("  br label %{}", target));
    }

    /// 람다 → 클로저 객체 생성 + 합성 함수 예약.
    ///
    /// 객체 레이아웃: `{ ptr fn, <captures...> }`를 `co:alloc`으로 힙
    /// 할당한다(필드당 최대 8바이트·정렬 8 가정 → 8*(n+1) 바이트면
    /// 항상 충분). 캡처 의미론: ByValue는 값을 복사(박스는 깊은 복제),
    /// ByRef/ByMutRef는 호출자 alloca 포인터를 그대로 넘겨 참조 의미론을
    /// 유지한다 — 합성 함수 안에서는 그 ptr이 alloca처럼 쓰인다.
    /// 합성 함수 본문은 `pending_lambdas`에 들어가 현재 함수 종료 후
    /// `emit_lambda_function`으로 방출된다(중첩도 drain 루프가 처리).
    fn compile_lambda(
        &mut self,
        params: &[(co_symbol::SymbolId, TypeId)],
        body: &HBlock,
        captures: &[co_hir::Capture],
        span: co_span::Span,
    ) -> Result<IrValue> {
        self.uses_rt = true;
        // 캡처 정보 — 현재 지역의 슬롯 타입을 그대로 쓴다.
        let mut cap_infos = Vec::with_capacity(captures.len());
        for c in captures {
            let slot = match self.locals.get(&c.name).cloned() {
                Some(s) => s,
                None => {
                    // 빌트인 callee(`len(xs)` 등)는 변수가 아니라 이름
                    // 디스패치로 해석된다 — 캡처 목록에 있어도 본문 호출은
                    // compile_call의 builtin 분기가 처리하므로 캡처 자체가
                    // 불필요하다. 캡처하면 locals에 없어 여기서 실패한다
                    // ("cannot capture unknown variable 'len'").
                    // 사용자가 같은 이름의 지역을 만들었다면 locals에
                    // 존재해 이 분기에 오지 않는다.
                    let raw_name = self.symbols.resolve(c.name);
                    let canon_name = self.canonical_builtin_name(raw_name);
                    if is_builtin_callee_name(raw_name) || is_builtin_callee_name(canon_name) {
                        continue;
                    }
                    // 전역은 캡처하지 않는다 — 합성 함수 본문의 Var
                    // 컴파일이 mutable_globals/global_values 경로로
                    // 해석한다. 인터프리터/VM의 late-binding(호출 시점
                    // 전역 조회)과 동일한 의미론.
                    if self.mutable_globals.contains_key(&c.name)
                        || self.global_values.contains_key(&c.name)
                    {
                        continue;
                    }
                    // 사용자 fn/async fn도 캡처하지 않는다 — 본문의
                    // 호출은 compile_call이 funcs/async_fns 맵으로
                    // 이름 해석한다(전역과 동일한 late-binding).
                    let fname = self.symbols.resolve(c.name).to_string();
                    if self.funcs.contains_key(&fname) || self.async_fns.contains(&fname) {
                        continue;
                    }
                    return Err(LlvmError::UnknownFunction(format!(
                        "cannot capture unknown variable '{}'",
                        self.symbols.resolve(c.name)
                    )));
                }
            };
            // 재선언/대입으로 dyn 슬롯이 된 지역은 ByValue 캡처라도
            // 셀을 참조해야 최신 바인딩이 보인다(interp/VM 환경 공유
            // parity). 읽기 전용 캡처는 기존 값 복사 의미를 유지한다.
            let by_ref = c.kind != co_hir::CaptureKind::ByValue || self.dyn_syms.contains(&c.name);
            cap_infos.push(ClosureCaptureInfo {
                name: c.name,
                by_ref,
                storage_ty: if by_ref { VTy::Ptr } else { slot.ty },
                inner_ty: slot.ty,
            });
        }

        let idx = self.closures.len();
        let mangled = format!("@\"co:lambda.{}\"", idx);
        let param_tys = params
            .iter()
            .map(|(_, t)| self.vt_of(*t))
            .collect::<Result<Vec<_>>>()?;
        self.closures.push(ClosureInfo {
            mangled: mangled.clone(),
            captures: cap_infos.clone(),
            param_tys,
        });
        self.pending_lambdas.push(PendingLambda {
            info: idx,
            params: params.to_vec(),
            body: body.clone(),
        });

        // 객체 생성 — { magic, arity, fn ptr, captures... } 리터럴 struct.
        // 클로저 값은 객체 주소의 i64 표현이라 함수 인자/반환값을
        // 타입 변환 없이 흐를 수 있다(간접 호출은 magic+arity로 검증).
        let nfields = 3 + cap_infos.len();
        let obj = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:alloc\"(i64 {})",
            obj,
            8 * nfields as i64
        ));
        let stype = closure_struct_type(&cap_infos);
        let magicp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {}, ptr {}, i32 0, i32 0",
            magicp, stype, obj
        ));
        self.emit(format!("  store i64 {}, ptr {}", CLOSURE_MAGIC, magicp));
        let arityp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {}, ptr {}, i32 0, i32 1",
            arityp, stype, obj
        ));
        self.emit(format!(
            "  store i64 {}, ptr {}",
            params.len() as i64,
            arityp
        ));
        let fptr = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {}, ptr {}, i32 0, i32 2",
            fptr, stype, obj
        ));
        self.emit(format!("  store ptr {}, ptr {}", mangled, fptr));
        for (i, cap) in cap_infos.iter().enumerate() {
            let c = cap;
            let fld = self.fresh();
            self.emit(format!(
                "  {} = getelementptr {}, ptr {}, i32 0, i32 {}",
                fld,
                stype,
                obj,
                i as i32 + 3
            ));
            if cap.by_ref {
                // ByRef 캡처 — 지역 슬롯을 힙 셀로 승격한다. alloca는
                // 클로저가 생성 함수를 벗어나면(반환값/인자 경유) 죽지만
                // co:alloc 셀은 살아남고, 지역 슬롯도 같은 셀을 가리키게
                // 바꾸므로 이후 읽기/쓰기와 클로저 변이가 모두 공유된다.
                self.promote_local_to_cell(c.name);
                let cell = self
                    .locals
                    .get(&c.name)
                    .expect("capture checked above")
                    .alloca
                    .clone();
                self.emit(format!("  store ptr {}, ptr {}", cell, fld));
            } else {
                let var = HExpr::Var {
                    name: c.name,
                    type_id: TypeId::ERROR,
                    span,
                };
                let v = self.compile_expr(&var)?;
                let v = if v.ty == VTy::Value {
                    self.clone_box(&v)?
                } else {
                    v
                };
                let v = self.coerce(v, cap.storage_ty)?;
                self.emit(format!(
                    "  store {} {}, ptr {}",
                    cap.storage_ty.ir(),
                    v.reg,
                    fld
                ));
            }
        }
        // 클로저 값 = 레지스트리 인덱스 — 임의 i64가 핸들 위치에 와도
        // co:closure_lookup 범위 검사로 걸러진다(이전엔 객체 주소의
        // i64 표현이라 `let f = 5; f(1)`이 inttoptr 세그폴트였다).
        // 인자/반환/컬렉션 슬롯을 i64로 그대로 통과시킨다.
        // clos는 알려진 호출 최적화용.
        let addr = self.fresh();
        self.emit(format!(
            "  {} = call i64 @\"co:closure_register\"(ptr {})",
            addr, obj
        ));
        let mut v = IrValue::new(VTy::I64, addr);
        v.clos = Some(idx as u32);
        Ok(v)
    }

    /// 클로저 간접 호출 — 슬롯의 i64 핸들에서 객체를 복원해
    /// `fn(env_ptr, args...)`로 호출한다(env 포인터 규약 — 캡처는
    /// 객체 안에 있으므로 인자로 전달하지 않는다).
    fn emit_closure_call(
        &mut self,
        sym: co_symbol::SymbolId,
        cidx: u32,
        args: &[IrValue],
    ) -> Result<IrValue> {
        let info = self.closures[cidx as usize].clone();
        let slot = self.locals.get(&sym).cloned().ok_or_else(|| {
            LlvmError::UnknownFunction(format!("closure variable '{}'", self.symbols.resolve(sym)))
        })?;
        let addr = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", addr, slot.alloca));
        // 핸들은 레지스트리 인덱스 — 정적 추적 경로라 lookup은
        // 항상 유효 객체를 반환한다(null이면 레지스트리 손상).
        let obj = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:closure_lookup\"(i64 {})",
            obj, addr
        ));
        // fn ptr은 헤더 { i64 magic, i64 arity, ptr fn }의 field 2.
        let fpslot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {{ i64, i64, ptr }}, ptr {}, i32 0, i32 2",
            fpslot, obj
        ));
        let fp = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", fp, fpslot));

        if info.param_tys.len() != args.len() {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        // boxed 파라미터 ABI — 모든 인자를 %co.value 박스 ptr로 통일
        // (람다/네임드-fn thunk 모두 동일 규약). 스칼라는 box_value가
        // 감싸고, 이미 박스인 값은 그대로 전달한다.
        let mut call_args = vec![format!("ptr {}", obj)];
        for arg in args {
            let a = self.coerce(arg.clone(), VTy::Value)?;
            call_args.push(format!("ptr {}", a.reg));
        }
        let out = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}({})",
            out,
            fp,
            call_args.join(", ")
        ));
        self.emit_exc_check();
        // boxed 채널 — 클로저/lambda 반환은 %co.value 박스의 ptrtoint.
        // inttoptr로 VTy::Value를 복원해 스칼라/컬렉션 혼합 반환이 산다.
        let boxp = self.fresh();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", boxp, out));
        Ok(IrValue::new(VTy::Value, boxp))
    }

    /// 정적 추적이 없는 클로저 값(i64 핸들)의 간접 호출 —
    /// 매개변수·반환값·임의 식을 통해 흐른 클로저를 호출한다.
    /// magic 검증으로 비클로저 i64는 "not a function"으로 명시 실패.
    /// 파라미터 타입 정보가 없으므로 인자는 모두 i64로 coerce한다
    /// (비-i64 파라미터를 가진 람다의 동적 호출은 미지원).
    /// 네임드 함수를 값으로 — 클로저 ABI `{ i64 magic, ptr fn }` 객체를
    /// 만들어 i64로 반환한다. fnptr은 `co:thunk.N` 합성 함수로, 호출 시
    /// 실제 함수에 위임한다(캡처 없음 — thunk 인자는 전부 i64).
    /// 클로저 규약 객체 `{ i64 magic, i64 arity, ptr fn }`를 할당·
    /// 등록하고 i64 핸들(IrValue, clos=인덱스)을 반환한다.
    /// emit_fn_value(네임드 함수 thunk)와 emit_builtin_value(빌트인
    /// thunk)가 공유한다.
    fn emit_closure_object(
        &mut self,
        fnptr_label: &str,
        arity: usize,
        param_tys: Vec<VTy>,
    ) -> IrValue {
        self.uses_rt = true;
        let obj = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:alloc\"(i64 24)", obj));
        let mp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {{ i64, i64, ptr }}, ptr {}, i32 0, i32 0",
            mp, obj
        ));
        self.emit(format!("  store i64 {}, ptr {}", CLOSURE_MAGIC, mp));
        let ap = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {{ i64, i64, ptr }}, ptr {}, i32 0, i32 1",
            ap, obj
        ));
        self.emit(format!("  store i64 {}, ptr {}", arity as i64, ap));
        let fp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {{ i64, i64, ptr }}, ptr {}, i32 0, i32 2",
            fp, obj
        ));
        self.emit(format!("  store ptr {}, ptr {}", fnptr_label, fp));
        // 핸들은 레지스트리 인덱스 — ptrtoint 주소 표현은 폐기
        // (co:closure_register 참조).
        let pi = self.fresh();
        self.emit(format!(
            "  {} = call i64 @\"co:closure_register\"(ptr {})",
            pi, obj
        ));
        // 클로저 정보로 등록 — let 바인딩 전파·emit_closure_call 최적화·
        // box_value의 태그13 클로저 박스 경로가 모두 이 인덱스를 쓴다.
        self.closures.push(ClosureInfo {
            mangled: fnptr_label.to_string(),
            captures: Vec::new(),
            param_tys,
        });
        let cidx = (self.closures.len() - 1) as u32;
        let mut v = IrValue::new(VTy::I64, pi);
        v.clos = Some(cidx);
        v
    }

    fn emit_fn_value(&mut self, fname: &str) -> Result<IrValue> {
        let (tidx, is_new) = match self.fn_thunks.iter().position(|f| f == fname) {
            Some(i) => (i, false),
            None => {
                self.fn_thunks.push(fname.to_string());
                (self.fn_thunks.len() - 1, true)
            }
        };
        let param_tys = self.fn_params.get(fname).cloned().unwrap_or_default();
        let label = format!("@\"co:thunk.{}\"", tidx);
        if is_new {
            self.closure_display_pairs
                .push((label.clone(), format!("fn({fname})")));
        }
        Ok(self.emit_closure_object(&label, param_tys.len(), param_tys))
    }

    /// async fn을 값으로 — 호출 시 태스크를 만드는 taskmaker thunk
    /// (`co:athunk.N`)을 가리키는 클로저 객체를 반환한다. thunk ABI는
    /// 일반 fn thunk와 동일(boxed 파라미터)이라 emit_closure_call/
    /// emit_indirect_call/spawn 값 경로가 그대로 동작하고, 본문만
    /// emit_task_new와 동일한 argbuf+co:task_new 시퀀스로 태스크를
    /// 만든다 — `f(args)` ≡ `work(args)`(태스크 반환) 의미론.
    fn emit_async_fn_value(&mut self, fname: &str) -> Result<IrValue> {
        self.uses_async = true;
        self.uses_rt = true;
        let (tidx, is_new) = match self.async_thunks.iter().position(|f| f == fname) {
            Some(i) => (i, false),
            None => {
                self.async_thunks.push(fname.to_string());
                (self.async_thunks.len() - 1, true)
            }
        };
        let param_tys = self.fn_params.get(fname).cloned().unwrap_or_default();
        let label = format!("@\"co:athunk.{}\"", tidx);
        if is_new {
            self.closure_display_pairs
                .push((label.clone(), format!("fn({fname})")));
        }
        Ok(self.emit_closure_object(&label, param_tys.len(), param_tys))
    }

    /// 빌트인 이름의 값 참조 — `let f = char`, `[1,2].map(len)` 등.
    /// interp BuiltinFunction/VM builtin 값과 동일하게 호출 가능
    /// 클로저 객체를 만든다. thunk 본문은 emit_builtin_thunks가
    /// emit_builtin_by_canon 디스패치로 방출한다.
    fn emit_builtin_value(&mut self, canon: &str) -> Result<IrValue> {
        let arity = Self::builtin_value_arity(canon).ok_or_else(|| {
            LlvmError::Unsupported(format!("builtin '{}' cannot be used as a value", canon))
        })?;
        let (tidx, is_new) = match self.builtin_thunks.iter().position(|(c, _)| c == canon) {
            Some(i) => (i, false),
            None => {
                self.builtin_thunks.push((canon.to_string(), arity));
                (self.builtin_thunks.len() - 1, true)
            }
        };
        let label = format!("@\"co:bthunk.{}\"", tidx);
        if is_new {
            self.closure_display_pairs
                .push((label.clone(), format!("builtin({canon})")));
        }
        // 모든 파라미터는 %co.value 박스 — thunk 시그니처와 동일 ABI.
        Ok(self.emit_closure_object(&label, arity, vec![VTy::Value; arity]))
    }

    /// 값 위치에서 사용 가능한 builtin의 선언 인자 수 — spawn/__co_*
    /// (raw 인자 규약)를 제외한 builtin 전부. thunk 시그니처는
    /// (ptr env, ptr %co.value 박스...)라 인자는 항상 박스 채널로 온다.
    /// VM BuiltinFunction 값 테이블과 동일 집합.
    fn builtin_value_arity(canon: &str) -> Option<usize> {
        Some(match canon {
            "len" | "int" | "float" | "str" | "bool" | "char" | "abs" | "sqrt" | "sort"
            | "reverse" | "pop" | "assert" | "print" | "println" | "cancel" | "is_done"
            | "select" => 1,
            "min" | "max" | "pow" | "range" | "get" | "contains" | "split" | "join" | "push"
            | "append" | "map" | "filter" | "send" | "any" | "all" => 2,
            "reduce" => 3,
            "input" | "channel" => 0,
            "recv" | "try_recv" | "close" | "is_closed" => 1,
            "stream" => 1,
            // 수학 확장 — 단항 1, atan2/hypot 2.
            "floor" | "ceil" | "round" | "trunc" | "exp" | "ln" | "log2" | "log10" | "sin"
            | "cos" | "tan" | "asin" | "acos" | "atan" | "sinh" | "cosh" | "tanh" | "asinh"
            | "acosh" | "atanh" | "sign" | "radians" | "degrees" => 1,
            "atan2" | "hypot" => 2,
            "gcd" | "lcm" => 2,
            "clamp" => 3,
            // 수학 확장 3차 — is_prime/next_prime/digits 전부 1인자.
            "is_prime" | "next_prime" | "digits" => 1,
            // 수학 확장 4차 — is_nan/is_inf/cbrt 1인자, round_to 2인자.
            "is_nan" | "is_inf" | "cbrt" => 1,
            "round_to" => 2,
            // 문자열 함수형 래퍼 — 첫 인자가 수신자.
            "upper" | "lower" | "trim" | "chars" | "to_int" | "lines" | "words" | "capitalize"
            | "title" => 1,
            "find" | "index_of" | "starts_with" | "ends_with" | "repeat" | "pad" | "center"
            | "count" | "pad_start" | "partition" | "rpartition" => 2,
            // 문자열 배치1 — char_at(s, i) 2인자, substring(sub 별칭) 3인자.
            "char_at" => 2,
            "substring" => 3,
            // 수학 배치3 — random 0인자, randint 1인자.
            "random" => 0,
            "randint" => 1,
            "sub" | "slice" | "replace" => 3,
            // 컬렉션 확장 — any/all은 술어 인자로 2인자(위 2인자 arm).
            // 컬렉션 배치2 — concat/remove_at 2인자, mean 1인자.
            "concat" | "remove_at" => 2,
            "mean" => 1,
            "sum" | "product" | "flatten" | "enumerate" | "unique" => 1,
            // 파일 IO — read_file/file_exists/remove_file/file_size 1인자,
            // write_file/append_file 2인자.
            "read_file" | "file_exists" | "remove_file" | "file_size" => 1,
            "write_file" | "append_file" => 2,
            // 컬렉션 2차 — zip/take/drop/chunk 전부 2인자.
            "zip" | "take" | "drop" | "chunk" => 2,
            // 맵 유틸 — items 1, merge 2, get_or 3.
            "items" => 1,
            "merge" => 2,
            "get_or" => 3,
            // 수학 확장 5차 — fmod/copysign 2인자, 나머지 1인자.
            "fmod" | "copysign" => 2,
            "exp2" | "expm1" | "log1p" => 1,
            // 문자열 확장 5차 — strip_* 2인자, is_* 1인자.
            "strip_prefix" | "strip_suffix" => 2,
            "is_alpha" | "is_digit" | "is_alnum" | "is_space" => 1,
            // 컬렉션 확장 3차 — 전부 2인자.
            "flat_map" | "take_while" | "drop_while" | "intersect" | "union" | "difference" => 2,
            // 컬렉션 확장 4차 — 전부 2인자.
            "intersperse" | "find_index" | "count_if" | "min_by" | "max_by" | "sort_by" => 2,
            // 컬렉션 확장 5차 — scan 3인자, detect/windows/rotate 2인자,
            // minimum/maximum 1인자.
            "scan" => 3,
            "detect" | "windows" | "rotate" => 2,
            "minimum" | "maximum" => 1,
            // 컬렉션 6차 — group_by/partition_if/chunks_exact 전부 2인자.
            "group_by" | "partition_if" | "chunks_exact" => 2,
            // 파일 IO 3차 — write_lines/copy_file 2인자, 나머지 1인자.
            "write_lines" | "copy_file" | "rename_file" => 2,
            "read_lines" | "is_dir" | "is_file" | "list_dir" | "make_dir" | "remove_dir" => 1,
            // 수학 확장 6차 — popcount/clz/ctz 1인자, fma 3인자.
            "popcount" | "clz" | "ctz" => 1,
            "fma" => 3,
            // 문자열 확장 6차 — 전부 수신자만.
            "trim_start" | "trim_end" | "chomp" | "swapcase" => 1,
            // 수학 확장 7차 — fract/recip 1인자, log/div_euclid/rem_euclid 2인자.
            "fract" | "recip" => 1,
            "log" | "div_euclid" | "rem_euclid" => 2,
            // 문자열 확장 7차 — is_* 1인자, expandtabs 2인자.
            "is_upper" | "is_lower" | "is_ascii" => 1,
            "expandtabs" => 2,
            // 문자열 확장 8차 — 케이스 변환 1인자, 공통 접두/접미사 2인자.
            "snake_case" | "camel_case" | "pascal_case" | "kebab_case" => 1,
            "common_prefix" | "common_suffix" => 2,
            // 수학 확장 8차 — 전부 1인자.
            "round_ties_even" | "is_finite" | "signbit" | "next_up" | "next_down" => 1,
            // 파일 확장 5차 — current_dir 0인자, path_join 2인자.
            "current_dir" => 0,
            "path_join" => 2,
            "base_name" | "dir_name" | "is_link" => 1,
            _ => return None,
        })
    }

    /// canonical builtin 이름 → emit_builtin_* 디스패치.
    /// compile_call의 builtin match와 동일 매핑(호출 위치 컨텍스트
    /// 의존인 rebind/메서드 변형은 제외 — 값 thunk는 항상 값 의미론).
    fn emit_builtin_by_canon(&mut self, canon: &str, compiled: &[IrValue]) -> Result<IrValue> {
        match canon {
            "len" => self.emit_builtin_len(compiled, true),
            "abs" => self.emit_builtin_abs(compiled),
            "min" => self.emit_builtin_minmax(compiled, true),
            "max" => self.emit_builtin_minmax(compiled, false),
            "bool" => self.emit_builtin_bool(compiled),
            "range" => self.emit_builtin_range(compiled),
            "sqrt" => self.emit_builtin_sqrtpow(compiled, true),
            "pow" => self.emit_builtin_sqrtpow(compiled, false),
            "floor" | "ceil" | "round" | "trunc" | "exp" | "ln" | "log2" | "log10" | "sin"
            | "cos" | "tan" | "asin" | "acos" | "atan" | "sinh" | "cosh" | "tanh" | "asinh"
            | "acosh" | "atanh" | "atan2" | "hypot" | "sign" | "radians" | "degrees" | "gcd"
            | "lcm" | "clamp" | "is_prime" | "next_prime" | "digits" | "is_nan" | "is_inf"
            | "round_to" | "cbrt" | "fmod" | "copysign" | "exp2" | "expm1" | "log1p"
            | "popcount" | "clz" | "ctz" | "fma" | "fract" | "recip" | "log" | "div_euclid"
            | "rem_euclid" | "round_ties_even" | "is_finite" | "signbit" | "next_up"
            | "next_down" => self.emit_builtin_math(canon, compiled),
            // 문자열 함수형 래퍼 — 값 위치 thunk에서도 동일 디스패치.
            "upper" | "lower" | "trim" | "chars" | "to_int" | "find" | "index_of"
            | "starts_with" | "ends_with" | "sub" | "slice" | "repeat" | "replace" | "lines"
            | "char_at" | "substring"
            | "words" | "pad" | "center" | "capitalize" | "count" | "pad_start" | "title"
            | "partition" | "rpartition" | "strip_prefix" | "strip_suffix" | "is_alpha"
            | "is_digit" | "is_alnum" | "is_space" | "trim_start" | "trim_end" | "chomp"
            | "swapcase" | "is_upper" | "is_lower" | "is_ascii" | "expandtabs" | "snake_case"
            | "camel_case" | "pascal_case" | "kebab_case" | "common_prefix" | "common_suffix" => {
                self.emit_string_fn(canon, compiled)
            }
            "push" | "append" => self.emit_builtin_list_push(compiled),
            "pop" => self.emit_builtin_list_pop(compiled),
            "get" => self.emit_builtin_get(compiled),
            "contains" => self.emit_builtin_contains(compiled),
            "reverse" => self.emit_builtin_reverse(compiled),
            "split" => self.emit_builtin_split(compiled, false),
            "sort" => self.emit_builtin_sort(compiled, false),
            "int" => self.emit_builtin_convert(compiled, "int"),
            "float" => self.emit_builtin_convert(compiled, "float"),
            "char" => self.emit_builtin_convert(compiled, "char"),
            "str" => self.emit_builtin_str(compiled),
            "join" => self.emit_builtin_join(compiled),
            "map" | "filter" | "reduce" => self.emit_builtin_hof(canon, compiled),
            "sum" | "product" | "flatten" | "enumerate" | "unique" | "any" | "all" | "zip"
            | "take" | "drop" | "chunk" | "flat_map" | "take_while" | "drop_while"
            | "intersect" | "union" | "difference" | "intersperse" | "find_index" | "count_if"
            | "min_by" | "max_by" | "sort_by" | "scan" | "detect" | "windows" | "rotate"
            | "minimum" | "maximum" | "group_by" | "partition_if" | "chunks_exact"
            // 컬렉션 배치2 — 동일 디스패치.
            | "concat" | "mean" | "remove_at" => {
                self.emit_builtin_coll(canon, compiled)
            }
            "random" | "randint" => self.emit_builtin_random(canon, compiled),
            "read_file" | "write_file" | "file_exists" | "append_file" | "remove_file"
            | "file_size" | "read_lines" | "write_lines" | "copy_file" | "is_dir" | "is_file"
            | "list_dir" | "make_dir" | "remove_dir" | "rename_file" | "current_dir"
            | "path_join" | "base_name" | "dir_name" | "is_link" => {
                self.emit_builtin_fileio(canon, compiled)
            }
            "items" | "get_or" | "merge" => self.emit_builtin_maputil(canon, compiled),
            // 부수효과 builtin도 thunk 가능 — 섀도 전역의 미대입 폴백과
            // `let f = print` 같은 값 참조가 인쇄/검증 builtin을
            // 그대로 호출한다(interp BuiltinFunction 값과 동일 집합).
            // spawn/__co_*는 raw 인자 규약이라 제외.
            "input" => self.emit_builtin_input(compiled),
            "assert" => self.emit_builtin_assert(compiled),
            "print" => self.emit_native(NativeFn::Print, compiled),
            "println" => self.emit_native(NativeFn::Println, compiled),
            "cancel" => self.emit_co_cancel(compiled),
            "is_done" => self.emit_co_is_done(compiled),
            "select" => self.emit_co_select(compiled),
            "channel" | "send" | "recv" | "try_recv" | "close" | "is_closed" => {
                self.emit_chan_builtin(canon, compiled)
            }
            // stream은 값 위치에서도 동작 — f가 이미 Value 박스로
            // 평가됐으므로 간접 호출 경로만 사용한다(fn 이름 정적
            // 해석은 compile_call의 raw 경로 전용).
            "stream" => self.emit_stream_compiled(compiled),
            _ => Err(LlvmError::Unsupported(format!(
                "builtin '{}' cannot be used as a value",
                canon
            ))),
        }
    }

    /// 전역 초기화 함수 `co:init_globals` — 엔트리 래퍼가 main 호출 전에
    /// 실행한다. 인터프리터의 전역 선언 순차 평가와 동일하게 각 전역을
    /// 순서대로 컴파일해 스토리지(@co:gN)에 store한다.
    /// 반환: [init fn def, ...pending lambda defs].
    fn emit_global_init(&mut self) -> Result<Vec<String>> {
        if self.global_init_exprs.is_empty() {
            return Ok(Vec::new());
        }
        self.locals.clear();
        self.local_closures.clear();
        self.heap_cells.clear();
        self.local_types.clear();
        self.local_elem_types.clear();
        self.local_payload_types.clear();
        self.local_let_depths.clear();
        self.scope_depth = 0;
        self.loop_stack.clear();
        self.blocks.clear();
        self.deferred_allocas.clear();
        self.entry_alloca_pos = None;
        self.try_handlers.clear();
        self.finally_stack.clear();
        self.fn_bail = None;
        self.bail_is_void = true;
        self.tmp = 0;
        self.block_idx = 0;
        self.cur_fn_boxed_ret = false;
        self.argbuf_mode = false;
        // 초기화 식 안의 let/블록 대입 대상 — `static X = { let y = 1;
        // y = "s"; y }` 같은 동적 재할당도 Value 슬롯으로 처리한다.
        // (전역 자체는 항상 Value 슬롯이라 본 항목과 무관.)
        self.dyn_syms = {
            let mut s = std::collections::HashSet::new();
            for (_, _, e) in &self.global_init_exprs {
                hir_assigned_syms_expr(e, &mut s);
                hir_add_captured_redecls_expr(e, &mut s);
            }
            s
        };

        let head = "define void @\"co:init_globals\"() {\n".to_string();
        self.start_block("entry".to_string());
        // 초기화 진행 플래그 — 초기화 도중 호출된 함수의 전역 로드가
        // 아직 미초기화(ord >= idx) 전역을 읽으면 런타임 오류로 종료.
        self.emit("  store i64 1, ptr @\"co:gi_active\"");
        self.entry_alloca_pos = Some(self.blocks.first().map(|b| b.lines.len()).unwrap_or(0));
        let exprs = self.global_init_exprs.clone();
        for (name, gi, expr) in exprs {
            self.emit(format!("  store i64 {}, ptr @\"co:gi_idx\"", gi));
            self.global_init_active = Some(gi);
            let v = self.compile_expr(&expr);
            self.global_init_active = None;
            let v = v?;
            let (_, gname, gty) = self.mutable_globals[&name].clone();
            let v = if gty == VTy::Value && v.ty == VTy::Value {
                self.clone_box(&v)?
            } else {
                self.coerce(v, gty)?
            };
            self.emit(format!("  store {} {}, ptr {}", gty.ir(), v.reg, gname));
            // 초기화 중 런타임 오류(co:raise) — try 이전 단계라 catch
            // 불가. 인터프리터의 전역 평가 오류와 동일하게 즉시 종료.
            if self.uses_try {
                let exv = self.fresh();
                self.emit(format!("  {} = load ptr, ptr @\"co:exc_value\"", exv));
                let exh = self.fresh();
                self.emit(format!("  {} = icmp ne ptr {}, null", exh, exv));
                let bad_l = self.fresh_label("gi.exc.bad");
                let ok_l = self.fresh_label("gi.exc.ok");
                self.emit_term(format!(
                    "  br i1 {}, label %{}, label %{}",
                    exh, bad_l, ok_l
                ));
                self.start_block(bad_l);
                let msgp = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:exc_payload_str\"(ptr {})",
                    msgp, exv
                ));
                self.emit(format!("  call void @\"co:die\"(ptr {})", msgp));
                self.emit_term("  unreachable");
                self.start_block(ok_l);
            }
        }
        self.emit("  store i64 0, ptr @\"co:gi_active\"");
        self.emit("  ret void");
        let mut out = vec![self.render_function_tail(head)];
        // 전역 초기값의 람다는 합성 함수로 큐잉된다 — 이어서 방출.
        while !self.pending_lambdas.is_empty() {
            let pl = self.pending_lambdas.remove(0);
            out.push(self.emit_lambda_function(&pl)?);
        }
        Ok(out)
    }

    /// 빌트인 thunk 함수 방출 — 시그니처 `i64 (ptr %env, ptr %co.value
    /// 박스...)`, 본문은 emit_builtin_by_canon 디스패치 + 결과 박스.
    /// emit_fn_thunks 이후 호출 — thunk 본문은 순수 builtin IR이라
    /// 재귀적으로 새 thunk를 만들지 않는다.
    fn emit_builtin_thunks(&mut self) -> Result<()> {
        let thunks = std::mem::take(&mut self.builtin_thunks);
        for (tidx, (canon, arity)) in thunks.iter().enumerate() {
            // emit_lambda_function과 동일한 함수 로컬 상태 리셋.
            self.locals.clear();
            self.local_closures.clear();
            self.heap_cells.clear();
            self.local_types.clear();
            self.local_elem_types.clear();
            self.local_payload_types.clear();
            self.local_let_depths.clear();
            self.scope_depth = 0;
            self.loop_stack.clear();
            self.blocks.clear();
            self.deferred_allocas.clear();
            self.entry_alloca_pos = None;
            self.try_handlers.clear();
            self.finally_stack.clear();
            self.fn_bail = None;
            self.bail_is_void = false;
            self.tmp = 0;
            self.block_idx = 0;
            self.argbuf_mode = false;
            self.cur_fn_boxed_ret = false;

            self.start_block("entry".to_string());
            // 파라미터는 이미 %co.value 박스 ptr — builtin 인자로 그대로.
            let compiled: Vec<IrValue> = (0..*arity)
                .map(|i| IrValue::new(VTy::Value, format!("%a{}", i)))
                .collect();
            let res = self.emit_builtin_by_canon(canon, &compiled)?;
            let boxed = self.box_value(res)?;
            let pi = self.fresh();
            self.emit(format!("  {} = ptrtoint ptr {} to i64", pi, boxed.reg));
            self.emit_term(format!("  ret i64 {}", pi));

            let mut sig = String::from("ptr %env");
            for i in 0..*arity {
                sig.push_str(&format!(", ptr %a{}", i));
            }
            let src = self
                .render_function_tail(format!("define i64 @\"co:bthunk.{}\"({}) {{\n", tidx, sig));
            self.fn_defs.push(src);
        }
        Ok(())
    }

    /// 대기 중인 네임드 함수 thunk를 IR 함수로 방출한다.
    /// 시그니처 `i64 (ptr env, i64 arg...)` — emit_indirect_call의
    /// 호출 규약과 동일. 각 인자는 원 함수 파라미터 타입으로 변환한다.
    /// thunk 본문은 raw IR이라 새 thunk를 만들지 않는다 — take()로
    /// 인덱스(삽입 순서)를 보존한 채 방출한다.
    fn emit_fn_thunks(&mut self) -> Result<()> {
        let thunks = std::mem::take(&mut self.fn_thunks);
        for (tidx, fname) in thunks.iter().enumerate() {
            let param_tys = self
                .fn_params
                .get(fname)
                .cloned()
                .ok_or_else(|| LlvmError::UnknownFunction(fname.clone()))?;
            let mangled = self
                .funcs
                .get(fname)
                .cloned()
                .ok_or_else(|| LlvmError::UnknownFunction(fname.clone()))?;
            // boxed 파라미터 ABI — 모든 thunk는 (ptr env, ptr box...)
            // 시그니처로 통일하고, 본문에서 대상 함수의 파라미터 타입에
            // 맞게 언박스한다(emit_closure_call/emit_indirect_call/
            // HOF의 호출 규약과 동일). 컬렉션 파라미터 함수를 fn-value로
            // 넘기는 경로도 이제 동작한다.
            self.uses_rt = true;
            let mut sig = String::from("ptr %env");
            for i in 0..param_tys.len() {
                sig.push_str(&format!(", ptr %a{}", i));
            }
            // 각 %aN(%co.value 박스)을 대상 파라미터 타입으로 언박스.
            let mut unbox_ir = String::new();
            let mut call_args = Vec::new();
            for (i, ty) in param_tys.iter().enumerate() {
                let arg = format!("%a{}", i);
                match ty {
                    VTy::Value => call_args.push(format!("ptr {}", arg)),
                    VTy::Ptr => {
                        // 문자열 박스 — field2가 바이트 포인터
                        // (coerce Value→Ptr와 동일 규약).
                        unbox_ir.push_str(&format!(
                            "  %th.p{} = getelementptr %co.value, ptr {}, i64 0, i32 2\n  %th.s{} = load ptr, ptr %th.p{}\n",
                            i, arg, i, i
                        ));
                        call_args.push(format!("ptr %th.s{}", i));
                    }
                    VTy::F64 => {
                        unbox_ir.push_str(&format!(
                            "  %th.u{} = call double @\"co:unbox_f64\"(ptr {})\n",
                            i, arg
                        ));
                        call_args.push(format!("double %th.u{}", i));
                    }
                    VTy::I1 => {
                        unbox_ir.push_str(&format!(
                            "  %th.b{} = call i64 @\"co:unbox_i64\"(ptr {})\n  %th.t{} = icmp ne i64 %th.b{}, 0\n",
                            i, arg, i, i
                        ));
                        call_args.push(format!("i1 %th.t{}", i));
                    }
                    VTy::I32 => {
                        unbox_ir.push_str(&format!(
                            "  %th.c{} = call i64 @\"co:unbox_i64\"(ptr {})\n  %th.w{} = trunc i64 %th.c{} to i32\n",
                            i, arg, i, i
                        ));
                        call_args.push(format!("i32 %th.w{}", i));
                    }
                    VTy::I64 => {
                        unbox_ir.push_str(&format!(
                            "  %th.n{} = call i64 @\"co:unbox_i64\"(ptr {})\n",
                            i, arg
                        ));
                        call_args.push(format!("i64 %th.n{}", i));
                    }
                }
            }
            let call = format!("  %th.r = call i64 {}({})\n", mangled, call_args.join(", "));
            // 반환 채널 통일 — 모든 thunk는 %co.value 박스의 ptrtoint을
            // i64로 돌려준다(emit_indirect_call이 inttoptr로 복원).
            // boxed-return 대상은 이미 ptrtoint 박스라 그대로 반환하고,
            // i64 반환 함수는 box_i64로 감싼다.
            let body = if self.fn_ret_boxed.contains(fname) {
                format!("{}{}  ret i64 %th.r\n", unbox_ir, call)
            } else {
                format!(
                    "{}{}  %th.b = call ptr @\"co:box_i64\"(i64 %th.r)\n  %th.pi = ptrtoint ptr %th.b to i64\n  ret i64 %th.pi\n",
                    unbox_ir, call
                )
            };
            self.fn_defs.push(format!(
                "define i64 @\"co:thunk.{}\"({}) {{\nentry:\n{}\n}}\n",
                tidx, sig, body
            ));
        }
        Ok(())
    }

    /// async fn 값 thunk(`co:athunk.N`) 방출 — emit_fn_thunks 직후 호출.
    /// 본문은 emit_task_new와 동일 시퀀스: 박스 인자를 argbuf 슬롯 규약
    /// (읽기 측 conv의 역방향 — I64 raw/F64 bitcast/I1·I32 trunc 대응/
    /// Ptr·Value ptrtoint)으로 패킹하고 co:task_new로 태스크를 만든다.
    /// 반환은 태스크 박스의 ptrtoint — boxed 채널 규약과 동일.
    fn emit_async_thunks(&mut self) -> Result<()> {
        let thunks = std::mem::take(&mut self.async_thunks);
        for (tidx, fname) in thunks.iter().enumerate() {
            let param_tys = self
                .fn_params
                .get(fname)
                .cloned()
                .ok_or_else(|| LlvmError::UnknownFunction(fname.clone()))?;
            let mangled = self
                .funcs
                .get(fname)
                .cloned()
                .ok_or_else(|| LlvmError::UnknownFunction(fname.clone()))?;
            self.uses_async = true;
            self.uses_rt = true;
            let n = param_tys.len() as i64;
            let mut sig = String::from("ptr %env");
            for i in 0..param_tys.len() {
                sig.push_str(&format!(", ptr %a{}", i));
            }
            let mut body = format!("  %ath.buf = call ptr @\"co:alloc\"(i64 {})\n", n * 8);
            for (i, ty) in param_tys.iter().enumerate() {
                // %ai(%co.value 박스) → argbuf i64 슬롯 비트.
                let bits = match ty {
                    VTy::Value => format!("%ath.b{} = ptrtoint ptr %a{} to i64\n", i, i),
                    VTy::Ptr => format!(
                        "  %ath.f{} = getelementptr %co.value, ptr %a{}, i64 0, i32 2\n  %ath.s{} = load ptr, ptr %ath.f{}\n  %ath.b{} = ptrtoint ptr %ath.s{} to i64\n",
                        i, i, i, i, i, i
                    ),
                    VTy::F64 => format!(
                        "  %ath.d{} = call double @\"co:unbox_f64\"(ptr %a{})\n  %ath.b{} = bitcast double %ath.d{} to i64\n",
                        i, i, i, i
                    ),
                    VTy::I1 => format!(
                        "  %ath.u{} = call i64 @\"co:unbox_i64\"(ptr %a{})\n  %ath.t{} = icmp ne i64 %ath.u{}, 0\n  %ath.b{} = zext i1 %ath.t{} to i64\n",
                        i, i, i, i, i, i
                    ),
                    VTy::I32 => format!(
                        "  %ath.u{} = call i64 @\"co:unbox_i64\"(ptr %a{})\n  %ath.w{} = trunc i64 %ath.u{} to i32\n  %ath.b{} = sext i32 %ath.w{} to i64\n",
                        i, i, i, i, i, i
                    ),
                    VTy::I64 => format!(
                        "  %ath.b{} = call i64 @\"co:unbox_i64\"(ptr %a{})\n",
                        i, i
                    ),
                };
                body.push_str(&bits);
                body.push_str(&format!(
                    "  %ath.g{} = getelementptr i64, ptr %ath.buf, i64 {}\n  store i64 %ath.b{}, ptr %ath.g{}\n",
                    i, i, i, i
                ));
            }
            let name_label = self.intern_str(fname);
            body.push_str(&format!(
                "  %ath.bufpi = ptrtoint ptr %ath.buf to i64\n  %ath.res = ptrtoint ptr {} to i64\n  %ath.t = call ptr @\"co:task_new\"(i64 %ath.res, i64 %ath.bufpi, i64 {}, ptr {})\n  %ath.pi = ptrtoint ptr %ath.t to i64\n  ret i64 %ath.pi\n",
                mangled, n, name_label
            ));
            self.fn_defs.push(format!(
                "define i64 @\"co:athunk.{}\"({}) {{\nentry:\n{}\n}}\n",
                tidx, sig, body
            ));
        }
        Ok(())
    }

    fn emit_indirect_call(&mut self, v: IrValue, args: &[IrValue]) -> Result<IrValue> {
        // 태그8(enum 생성자 값)은 클로저가 아니다 — 언박스/i64 경로에 넣으면
        // co:unbox_i64가 죽으므로 호출 전에 런타임 태그로 분기해
        // co:enum_ctor_call이 인자를 받아 tag10 변형을 만들게 한다.
        let mut ctor_merge: Option<(String, String, String)> = None;
        let v = if v.ty == VTy::Value {
            self.uses_rt = true;
            let done_l = self.fresh_label("icall.done");
            let ctor_l = self.fresh_label("icall.ctor");
            let norm_l = self.fresh_label("icall.norm");
            let tp = self.fresh();
            self.emit(format!(
                "  {} = getelementptr %co.value, ptr {}, i64 0, i32 0",
                tp, v.reg
            ));
            let tg = self.fresh();
            self.emit(format!("  {} = load i64, ptr {}", tg, tp));
            let is8 = self.fresh();
            self.emit(format!("  {} = icmp eq i64 {}, 8", is8, tg));
            self.emit_term(format!(
                "  br i1 {}, label %{}, label %{}",
                is8, ctor_l, norm_l
            ));

            self.start_block(ctor_l.clone());
            let al = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:list_new\"(i64 {})",
                al,
                args.len() as i64
            ));
            for (i, arg) in args.iter().enumerate() {
                let arg = if arg.ty == VTy::Value {
                    self.clone_box(arg)?
                } else {
                    arg.clone()
                };
                let a = self.coerce(arg, VTy::Value)?;
                self.emit(format!(
                    "  call void @\"co:list_store\"(ptr {}, i64 {}, ptr {})",
                    al, i as i64, a.reg
                ));
            }
            let cr = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:enum_ctor_call\"(ptr {}, ptr {})",
                cr, v.reg, al
            ));
            self.emit_term(format!("  br label %{}", done_l));
            ctor_merge = Some((done_l, ctor_l, cr));

            self.start_block(norm_l);
            // 박스된 호출자(리스트/맵/반환값 경유 클로저·함수값) — tag0 Int
            // 페이로드가 클로저 객체 포인터의 i64 표현이다. 비수치 태그는
            // co:unbox_i64가 명시 오류로 끝낸다.
            let u = self.fresh();
            self.emit(format!(
                "  {} = call i64 @\"co:unbox_i64\"(ptr {})",
                u, v.reg
            ));
            IrValue::new(VTy::I64, u)
        } else {
            v
        };
        if v.ty != VTy::I64 {
            return Err(LlvmError::Unsupported(
                "indirect call on non-scalar value".into(),
            ));
        }
        self.uses_rt = true;
        // 핸들은 레지스트리 인덱스 — 범위 밖 i64는 lookup이 null을
        // 반환해 inttoptr 역참조 없이 "not a function"으로 끝난다
        // (이전엔 `let f = 5; f(1)`이 주소 5를 읽다 세그폴트였다).
        let obj = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:closure_lookup\"(i64 {})",
            obj, v.reg
        ));
        let isnull = self.fresh();
        self.emit(format!("  {} = icmp eq ptr {}, null", isnull, obj));
        let call_l = self.fresh_label("clos.call");
        let bad_l = self.fresh_label("clos.notfn");
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            isnull, bad_l, call_l
        ));

        self.start_block(bad_l);
        self.emit("  call void @\"co:raise\"(ptr @\"co:rt.msg.notfn\")");
        self.emit_raise_divert();

        self.start_block(call_l);
        // magic 검증 — { i64 magic, i64 arity, ptr fn } 헤더를 읽는다.
        // (lookup 통과 값은 항상 레지스트리 등록 객체지만 이중 확인.)
        let mp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {{ i64, i64, ptr }}, ptr {}, i32 0, i32 0",
            mp, obj
        ));
        let magic = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", magic, mp));
        let ok = self.fresh();
        self.emit(format!(
            "  {} = icmp eq i64 {}, {}",
            ok, magic, CLOSURE_MAGIC
        ));
        let call_l = self.fresh_label("clos.call");
        let bad_l = self.fresh_label("clos.notfn");
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            ok, call_l, bad_l
        ));

        self.start_block(bad_l);
        self.emit("  call void @\"co:raise\"(ptr @\"co:rt.msg.notfn\")");
        self.emit_raise_divert();

        self.start_block(call_l);
        // arity 검증 — 클로저 객체 field1에 선언 인자 수를 저장한다.
        // 불일치 시 co:fn_arity_die로 명시 오류(이전엔 인자 부족 호출이
        // 쓰레기 레지스터를 읽어 세그폴트였다 — spawn/리스트 경유
        // 간접 호출 전부에 적용).
        let ap = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {{ i64, i64, ptr }}, ptr {}, i32 0, i32 1",
            ap, obj
        ));
        let arity = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", arity, ap));
        let arity_ok = self.fresh();
        self.emit(format!(
            "  {} = icmp eq i64 {}, {}",
            arity_ok,
            arity,
            args.len() as i64
        ));
        let aok_l = self.fresh_label("clos.arity");
        let abad_l = self.fresh_label("clos.badarity");
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            arity_ok, aok_l, abad_l
        ));
        self.start_block(abad_l);
        self.emit(format!(
            "  call void @\"co:fn_arity_die\"(i64 {}, i64 {})",
            arity,
            args.len() as i64
        ));
        self.emit_term("  unreachable".to_string());
        self.start_block(aok_l);
        let fpslot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {{ i64, i64, ptr }}, ptr {}, i32 0, i32 2",
            fpslot, obj
        ));
        let fp = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", fp, fpslot));

        let mut call_args = vec![format!("ptr {}", obj)];
        for arg in args {
            // 값 의미론 — 박스 인자는 깊은 복제 후 boxed 채널로 전달.
            // 클로저/thunk ABI는 %co.value 박스 ptr 통일이라 공유 박스가
            // 새면 callee의 컬렉션 변형이 호출자에게 새어나간다
            // (call_user_fn/pack_argbuf와 동일 규약).
            let arg = if arg.ty == VTy::Value {
                self.clone_box(arg)?
            } else {
                arg.clone()
            };
            let a = self.coerce(arg, VTy::Value)?;
            call_args.push(format!("ptr {}", a.reg));
        }
        let out = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}({})",
            out,
            fp,
            call_args.join(", ")
        ));
        self.emit_exc_check();
        // boxed 채널 — 클로저/thunk 반환은 %co.value 박스의 ptrtoint.
        let boxp = self.fresh();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", boxp, out));
        if let Some((done_l, ctor_l, cr)) = ctor_merge {
            let norm_end = self.current().label.clone();
            self.emit_term(format!("  br label %{}", done_l));
            self.start_block(done_l);
            let res = self.fresh();
            self.emit(format!(
                "  {} = phi ptr [ {}, %{} ], [ {}, %{} ]",
                res, cr, ctor_l, boxp, norm_end
            ));
            return Ok(IrValue::new(VTy::Value, res));
        }
        Ok(IrValue::new(VTy::Value, boxp))
    }

    /// 지역 슬롯 값을 호출자로 쓰는 간접 호출 — 지역/매개변수 바인딩이
    /// builtin·사용자 fn보다 우선할 때 compile_call이 사용한다.
    /// I64/Value는 기존 간접 호출 경로(비호출 값 → co:raise), 그 외
    /// 타입은 Value 박스로 coerce해 태그 검사가 오류를 내게 한다.
    fn emit_slot_indirect_call(&mut self, slot: Slot, args: &[IrValue]) -> Result<IrValue> {
        match slot.ty {
            VTy::I64 => {
                let r = self.fresh();
                self.emit(format!("  {} = load i64, ptr {}", r, slot.alloca));
                self.emit_indirect_call(IrValue::new(VTy::I64, r), args)
            }
            VTy::Value => {
                let r = self.fresh();
                self.emit(format!("  {} = load ptr, ptr {}", r, slot.alloca));
                self.emit_indirect_call(IrValue::new(VTy::Value, r), args)
            }
            ty => {
                let r = self.fresh();
                self.emit(format!("  {} = load {}, ptr {}", r, ty.ir(), slot.alloca));
                let v = self.coerce(IrValue::new(ty, r), VTy::Value)?;
                self.emit_indirect_call(v, args)
            }
        }
    }

    /// builtin/native 이름의 bare 대입(`len = 5`)용 섀도 전역 —
    /// 인터프리터 env.assign가 builtin 바인딩을 덮어쓰는 의미론을
    /// 재현한다. 첫 사용 시 Value 박스 전역(@co:gN, zeroinitializer)을
    /// 만들어 mutable_globals에 등록하고 슬롯을 반환한다.
    /// 미대입(null) 상태의 읽기/호출은 emit_shadow_value가 builtin
    /// thunk로 폴백하므로 함수 컴파일 순서와 무관하게 정확하다.
    /// thunk로 표현 불가한 이름(spawn/__co_*/미지원 builtin)이면 None.
    fn builtin_shadow_slot(&mut self, name: co_symbol::SymbolId) -> Option<Slot> {
        let fname = self.symbols.resolve(name).to_string();
        // 폴백 thunk의 canonical 이름 — emit_builtin_by_canon 키.
        // native(print 계열)는 "print"/"println", CJK 별칭은 canonical로.
        let canon = if let Some(n) = native_builtin(&fname) {
            n.name().to_string()
        } else {
            match self.canonical_builtin_name(&fname) {
                "길이" | "長さ" | "length" => "len".to_string(),
                c => c.to_string(),
            }
        };
        Self::builtin_value_arity(&canon)?;
        if let Some((_, gname, gty)) = self.mutable_globals.get(&name) {
            return Some(Slot {
                alloca: gname.clone(),
                ty: *gty,
            });
        }
        self.uses_rt = true;
        // gi는 mutable_globals.len() — 엔트리는 제거되지 않으므로
        // 선언 전역(0..N-1)과 충돌하지 않는 유일값이 된다.
        let gi = self.mutable_globals.len();
        let gname = format!("@\"co:g{}\"", gi);
        self.mutable_globals
            .insert(name, (gi, gname.clone(), VTy::Value));
        self.shadow_globals.push(gname.clone());
        self.shadow_gis.insert(gi);
        self.shadow_canon.insert(name, canon);
        Some(Slot {
            alloca: gname,
            ty: VTy::Value,
        })
    }

    /// 섀도 전역 로드 — 저장된 박스 ptr이 null(아직 대입 전)이면
    /// builtin thunk 값으로 폴백한다. 인터프리터/VM의 동적 env 조회와
    /// 동일하게 "대입 실행 전에는 builtin, 후에는 대입 값"이 된다.
    /// 반환은 항상 VTy::Value(%co.value 박스).
    fn emit_shadow_value(&mut self, name: co_symbol::SymbolId) -> Result<IrValue> {
        let canon = self.shadow_canon.get(&name).cloned().ok_or_else(|| {
            LlvmError::UnknownFunction(format!("unknown variable '{}'", self.symbols.resolve(name)))
        })?;
        let gname = self.mutable_globals[&name].1.clone();
        self.uses_rt = true;
        let g = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", g, gname));
        let done = self.fresh_label("shv.done");
        let hit_l = self.fresh_label("shv.hit");
        let miss_l = self.fresh_label("shv.miss");
        let isnull = self.fresh();
        self.emit(format!("  {} = icmp eq ptr {}, null", isnull, g));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            isnull,
            miss_l.clone(),
            hit_l.clone()
        ));
        // hit — 대입된 값.
        self.start_block(hit_l.clone());
        self.emit_term(format!("  br label %{}", done.clone()));
        let hit_from = hit_l;
        // miss — builtin thunk를 만들어 태그13 박스로 폴백.
        self.start_block(miss_l.clone());
        let th = self.emit_builtin_value(&canon)?;
        let boxed = self.box_value(th)?;
        let miss_from = self.current().label.clone();
        self.emit_term(format!("  br label %{}", done));
        self.start_block(done);
        let phi = self.fresh();
        self.emit(format!(
            "  {} = phi ptr [ {}, %{} ], [ {}, %{} ]",
            phi, g, hit_from, boxed.reg, miss_from
        ));
        Ok(IrValue::new(VTy::Value, phi))
    }

    fn compile_map_literal(&mut self, entries: &[(HExpr, HExpr)]) -> Result<IrValue> {
        self.uses_rt = true;
        let n = entries.len() as i64;
        let m = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:map_new\"(i64 {})", m, n));
        for (k_expr, v_expr) in entries {
            let k = self.compile_expr(k_expr)?;
            let kreg = match k.ty {
                VTy::Ptr => k.reg,
                _ => {
                    let kb = self.box_value(k)?;
                    let out = self.fresh();
                    self.emit(format!(
                        "  {} = call ptr @\"co:key_bytes\"(ptr {})",
                        out, kb.reg
                    ));
                    out
                }
            };
            let v = self.compile_expr(v_expr)?;
            let b = self.box_value(v)?;
            self.emit(format!(
                "  call void @\"co:map_put\"(ptr {}, ptr {}, ptr {})",
                m, kreg, b.reg
            ));
        }
        let out = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:wrap_map\"(ptr {})", out, m));
        Ok(IrValue::new(VTy::Value, out))
    }

    fn compile_logical(&mut self, is_or: bool, lhs: &HExpr, rhs: &HExpr) -> Result<IrValue> {
        self.pre_promote_logical_rhs(rhs);
        let rhs_l = self.fresh_label("logical.rhs");
        let end_l = self.fresh_label("logical.end");

        let l = self.compile_expr(lhs)?;
        let l = self.emit_to_i1(l)?;
        let entry_pred = self.current().label.clone();
        let true_target = if is_or { end_l.clone() } else { rhs_l.clone() };
        let false_target = if is_or { rhs_l.clone() } else { end_l.clone() };
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            l.reg, true_target, false_target
        ));

        self.start_block(rhs_l);
        let r = self.compile_expr(rhs)?;
        let r = self.emit_to_i1(r)?;
        let rhs_end = self.current().label.clone();
        if !self.terminated() {
            self.emit_term(format!("  br label %{}", end_l));
        }

        self.start_block(end_l);
        let result = self.fresh();
        // Short-circuit: `or` is true when lhs short-circuits (lhs=true),
        // `and` is false when lhs short-circuits (lhs=false).
        self.emit(format!(
            "  {} = phi i1 [ {}, %{} ], [ {}, %{} ]",
            result,
            if is_or { "1" } else { "0" },
            entry_pred,
            r.reg,
            rhs_end
        ));
        Ok(IrValue::new(VTy::I1, result))
    }

    /// `+` 연산의 전체 의미론 — 인터프리터 add와 동일:
    /// Ptr+Ptr→str_concat, 문자열/박스 관련→co:add_box
    /// (String+other display 연결, Char+Char, List+List, 수치),
    /// 나머지 스칼라는 emit_arith(I64/F64/I32-char 경로).
    fn emit_add(&mut self, l: IrValue, r: IrValue) -> Result<IrValue> {
        if l.ty == VTy::Ptr && r.ty == VTy::Ptr {
            return self.emit_arith(HBinOp::Add, l, r);
        }
        if l.ty == VTy::Value || r.ty == VTy::Value || l.ty == VTy::Ptr || r.ty == VTy::Ptr {
            let l = self.box_value(l)?;
            let r = self.box_value(r)?;
            self.uses_rt = true;
            let out = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:add_box\"(ptr {}, ptr {})",
                out, l.reg, r.reg
            ));
            return Ok(IrValue::new(VTy::Value, out));
        }
        self.emit_arith(HBinOp::Add, l, r)
    }

    fn emit_arith(&mut self, op: HBinOp, l: IrValue, r: IrValue) -> Result<IrValue> {
        // 문자열 `+` 연결 — 인터프리터/VM의 Str+Str concat과 동일.
        // Ptr끼리의 Add만 허용하고 나머지 연산은 기존 오류 경로 유지.
        if op == HBinOp::Add && l.ty == VTy::Ptr && r.ty == VTy::Ptr {
            self.uses_rt = true;
            let out = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:str_concat\"(ptr {}, ptr {})",
                out, l.reg, r.reg
            ));
            return Ok(IrValue::new(VTy::Ptr, out));
        }
        // 문자열 반복 — `"ab"*3`/`3*"ab"`. 인터프리터/VM의
        // String*Int repeat 규약과 동일(음수는 런타임 명시 오류).
        if op == HBinOp::Mul
            && ((l.ty == VTy::Ptr && r.ty == VTy::I64) || (l.ty == VTy::I64 && r.ty == VTy::Ptr))
        {
            self.uses_rt = true;
            let (s, n) = if l.ty == VTy::Ptr {
                (l.reg, r.reg)
            } else {
                (r.reg, l.reg)
            };
            let out = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:str_repeat\"(ptr {}, i64 {})",
                out, s, n
            ));
            return Ok(IrValue::new(VTy::Ptr, out));
        }
        // Char+Char → 2글자 문자열 — 인터프리터/VM의 char concat 규약과 동일.
        if op == HBinOp::Add && l.ty == VTy::I32 && r.ty == VTy::I32 {
            self.uses_rt = true;
            let ba = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:box_char\"(i32 {})",
                ba, l.reg
            ));
            let bb = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:box_char\"(i32 {})",
                bb, r.reg
            ));
            let sa = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:display_str\"(ptr {})",
                sa, ba
            ));
            let sb = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:display_str\"(ptr {})",
                sb, bb
            ));
            let out = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:str_concat\"(ptr {}, ptr {})",
                out, sa, sb
            ));
            return Ok(IrValue::new(VTy::Ptr, out));
        }
        // 비트 연산 — VM 의미론: Int×Int→Int, Bool×Bool→Bool(shift 제외),
        // 그 외 명시 오류. 수치 강제 변환(Float/Char→Int)은 하지 않는다.
        if matches!(
            op,
            HBinOp::BitAnd | HBinOp::BitOr | HBinOp::BitXor | HBinOp::Shl | HBinOp::Shr
        ) {
            return self.emit_bitwise(op, l, r);
        }
        let (l, r) = match (l.ty, r.ty) {
            (VTy::F64, VTy::F64) => (l, r),
            (VTy::F64, VTy::I64) => (l, self.i64_to_f64(r)?),
            (VTy::I64, VTy::F64) => (self.i64_to_f64(l)?, r),
            (VTy::I64, VTy::I64) => (l, r),
            // 비수치 조합(Char/Bool/문자열 리터럴 Ptr 등)은 인터프리터/
            // VM에서 런타임 TypeMismatch — 컴파일 오류 대신 catchable raise.
            _ => {
                return Ok(self.emit_type_error("type mismatch: expected numeric, got incompatible"))
            }
        };

        // 나눗셈/나머지는 제수 0 검사가 필요 — co:idiv/irem/fdiv/frem
        // 헬퍼가 인터프리터 DivisionByZero와 동일하게 명시 오류로 끝낸다.
        let checked = matches!(op, HBinOp::Div | HBinOp::Rem | HBinOp::Mod);
        let (inst, ty) = match l.ty {
            VTy::I64 => (
                match op {
                    HBinOp::Add => "add",
                    HBinOp::Sub => "sub",
                    HBinOp::Mul => "mul",
                    HBinOp::Div => "sdiv",
                    HBinOp::Rem | HBinOp::Mod => "srem",
                    HBinOp::BitAnd => "and",
                    HBinOp::BitOr => "or",
                    HBinOp::BitXor => "xor",
                    HBinOp::Shl => "shl",
                    HBinOp::Shr => "ashr",
                    _ => return Err(LlvmError::Unsupported(format!("operator {:?}", op))),
                },
                "i64",
            ),
            VTy::F64 => (
                match op {
                    HBinOp::Add => "fadd",
                    HBinOp::Sub => "fsub",
                    HBinOp::Mul => "fmul",
                    HBinOp::Div => "fdiv",
                    HBinOp::Rem | HBinOp::Mod => "frem",
                    _ => return Err(LlvmError::Type(format!("bitwise op on float ({:?})", op))),
                },
                "double",
            ),
            _ => return Err(LlvmError::Type("arithmetic on non-numeric".into())),
        };
        let out = self.fresh();
        if checked {
            self.uses_rt = true;
            let fname = match (l.ty, op) {
                (VTy::I64, HBinOp::Div) => "co:idiv",
                (VTy::I64, _) => "co:irem",
                (VTy::F64, HBinOp::Div) => "co:fdiv",
                _ => "co:frem",
            };
            let retty = if l.ty == VTy::I64 { "i64" } else { "double" };
            self.emit(format!(
                "  {} = call {} @\"{}\"({} {}, {} {})",
                out, retty, fname, retty, l.reg, retty, r.reg
            ));
        } else if l.ty == VTy::I64 && matches!(op, HBinOp::Add | HBinOp::Sub | HBinOp::Mul) {
            // i64 덧셈/뺄셈/곱셈은 오버플로 검사 헬퍼 경유 — 나머지 백엔드의
            // "integer overflow" 명시 오류와 동일 의미론(LLVM 기본 연산은
            // 랩어라운드라 조용히 잘못된 값을 낸다).
            self.uses_rt = true;
            let fname = match op {
                HBinOp::Add => "co:iadd",
                HBinOp::Sub => "co:isub",
                _ => "co:imul",
            };
            self.emit(format!(
                "  {} = call i64 @\"{}\"(i64 {}, i64 {})",
                out, fname, l.reg, r.reg
            ));
        } else {
            self.emit(format!("  {} = {} {} {}, {}", out, inst, ty, l.reg, r.reg));
        }
        Ok(IrValue::new(l.ty, out))
    }

    /// 비트 연산 전용 경로 — VM `binary_bitwise`와 동일 규약:
    /// Int×Int → i64 연산(and/or/xor + checked shl/ashr),
    /// Bool×Bool → i1 논리 연산(shift는 명시 오류),
    /// Float/Char/혼합 → 명시 오류.
    fn emit_bitwise(&mut self, op: HBinOp, l: IrValue, r: IrValue) -> Result<IrValue> {
        match (l.ty, r.ty) {
            (VTy::I64, VTy::I64) => {
                let fname = match op {
                    HBinOp::BitAnd => {
                        let out = self.fresh();
                        self.emit(format!("  {} = and i64 {}, {}", out, l.reg, r.reg));
                        return Ok(IrValue::new(VTy::I64, out));
                    }
                    HBinOp::BitOr => {
                        let out = self.fresh();
                        self.emit(format!("  {} = or i64 {}, {}", out, l.reg, r.reg));
                        return Ok(IrValue::new(VTy::I64, out));
                    }
                    HBinOp::BitXor => {
                        let out = self.fresh();
                        self.emit(format!("  {} = xor i64 {}, {}", out, l.reg, r.reg));
                        return Ok(IrValue::new(VTy::I64, out));
                    }
                    HBinOp::Shl => "co:shl",
                    HBinOp::Shr => "co:shr",
                    _ => unreachable!("emit_bitwise op"),
                };
                self.uses_rt = true;
                let out = self.fresh();
                self.emit(format!(
                    "  {} = call i64 @\"{}\"(i64 {}, i64 {})",
                    out, fname, l.reg, r.reg
                ));
                Ok(IrValue::new(VTy::I64, out))
            }
            (VTy::I1, VTy::I1) => match op {
                HBinOp::BitAnd | HBinOp::BitOr | HBinOp::BitXor => {
                    let inst = match op {
                        HBinOp::BitAnd => "and",
                        HBinOp::BitOr => "or",
                        _ => "xor",
                    };
                    let out = self.fresh();
                    self.emit(format!("  {} = {} i1 {}, {}", out, inst, l.reg, r.reg));
                    Ok(IrValue::new(VTy::I1, out))
                }
                _ => Ok(self.emit_type_error("shift expects integers")),
            },
            _ => Ok(self.emit_type_error("bitwise operation expects integers or bools")),
        }
    }

    fn emit_comparison(&mut self, op: HBinOp, l: IrValue, r: IrValue) -> Result<IrValue> {
        // 문자열 비교 — co:strcmp(i32) 결과를 0 기준 부호로 판정.
        // 인터프리터/VM의 문자열 사전식 비교와 동일 의미론.
        if l.ty == VTy::Ptr && r.ty == VTy::Ptr {
            self.uses_rt = true;
            let cmp = self.fresh();
            self.emit(format!(
                "  {} = call i32 @\"co:strcmp\"(ptr {}, ptr {})",
                cmp, l.reg, r.reg
            ));
            let pred = match op {
                HBinOp::Eq => "eq",
                HBinOp::Ne => "ne",
                HBinOp::Lt => "slt",
                HBinOp::Gt => "sgt",
                HBinOp::Le => "sle",
                HBinOp::Ge => "sge",
                _ => return Err(LlvmError::Unsupported(format!("operator {:?}", op))),
            };
            let out = self.fresh();
            self.emit(format!("  {} = icmp {} i32 {}, 0", out, pred, cmp));
            return Ok(IrValue::new(VTy::I1, out));
        }
        // 박스 값 동등 비교 — co:value_eq가 태그별 깊은 동등성
        // (컬렉션 재귀, 문자열 내용, enum 페이로드)을 판정한다.
        // 인터프리터/VM의 == / != 와 동일 의미론. 순서 비교(<,>)는
        // 런타임이 지원하지 않으므로 명시 오류를 유지한다.
        if l.ty == VTy::Value && r.ty == VTy::Value {
            match op {
                HBinOp::Eq | HBinOp::Ne => {
                    self.uses_rt = true;
                    let eq = self.fresh();
                    self.emit(format!(
                        "  {} = call i1 @\"co:value_eq\"(ptr {}, ptr {})",
                        eq, l.reg, r.reg
                    ));
                    let out = self.fresh();
                    if op == HBinOp::Ne {
                        self.emit(format!("  {} = xor i1 {}, true", out, eq));
                    } else {
                        self.emit(format!("  {} = add i1 {}, false", out, eq));
                    }
                    return Ok(IrValue::new(VTy::I1, out));
                }
                // co:val_order가 태그별 동적 디스패치(수치 상호/문자열/
                // 문자/불리언, NaN·혼합·비스칼라는 raise) — 인터프리터
                // cmp()와 동일 의미론. op 코드: Lt=0 Gt=1 Le=2 Ge=3.
                _ => {
                    self.uses_rt = true;
                    let opc = match op {
                        HBinOp::Lt => 0,
                        HBinOp::Gt => 1,
                        HBinOp::Le => 2,
                        HBinOp::Ge => 3,
                        _ => unreachable!(),
                    };
                    let out = self.fresh();
                    self.emit(format!(
                        "  {} = call i1 @\"co:val_order\"(ptr {}, ptr {}, i64 {})",
                        out, l.reg, r.reg, opc
                    ));
                    return Ok(IrValue::new(VTy::I1, out));
                }
            }
        }
        // 이종 타입 동등 비교 — `1 == "1"`, `1 == true` 등은 인터프리터/VM과
        // 동일하게 항상 false(Eq)/true(Ne). 수치 혼합(Int↔Float)과 동일
        // 타입 조합만 아래 비교 경로로 진행한다.
        if matches!(op, HBinOp::Eq | HBinOp::Ne) {
            // clos 추적 클로저(i64 핸들)는 인터프리터 PartialEq의
            // `_ => false` 규약 — 동일 객체 `f == f`도 false. 박스 경로
            // (co:value_eq 태그13)와 동일 의미론을 비박스 경로에도 적용.
            let comparable = l.clos.is_none()
                && r.clos.is_none()
                && matches!(
                    (l.ty, r.ty),
                    (VTy::I64, VTy::I64)
                        | (VTy::I64, VTy::F64)
                        | (VTy::F64, VTy::I64)
                        | (VTy::F64, VTy::F64)
                        | (VTy::I1, VTy::I1)
                        | (VTy::I32, VTy::I32)
                );
            if !comparable {
                let out = self.fresh();
                let c = if op == HBinOp::Eq { "false" } else { "true" };
                self.emit(format!("  {} = add i1 {}, false", out, c));
                return Ok(IrValue::new(VTy::I1, out));
            }
        }
        // 클로저/함수값(i64 핸들 + clos 마커)의 순서 비교 — 인터프리터/VM은
        // "expected comparable"/"cannot apply numeric operation to closure"
        // 오류지만 i64 핸들 icmp로 조용히 비교되던 발산을 명시 오류로.
        // (== / != 는 위 comparable 검사에서 false/true 상수로 이미 처리.)
        if l.clos.is_some() || r.clos.is_some() {
            return Ok(self.emit_type_error("type mismatch: ordered comparison on function value"));
        }
        let (l, r) = match (l.ty, r.ty) {
            (VTy::F64, VTy::F64) => (l, r),
            (VTy::F64, VTy::I64) => (l, self.i64_to_f64(r)?),
            (VTy::I64, VTy::F64) => (self.i64_to_f64(l)?, r),
            (VTy::I64, VTy::I64) | (VTy::I1, VTy::I1) | (VTy::I32, VTy::I32) => (l, r),
            // 혼합 순서 비교(문자열<정수, char<정수 등)는 인터프리터/
            // VM에서 런타임 TypeMismatch — catchable raise로 전환.
            _ => {
                return Ok(
                    self.emit_type_error("type mismatch: expected comparable, got incompatible")
                )
            }
        };

        let out = self.fresh();
        match l.ty {
            VTy::F64 => {
                let pred = match op {
                    HBinOp::Eq => "oeq",
                    // IEEE 754 `!=`는 une(unordered or not equal) — `one`은
                    // ordered 전제라 NaN != NaN이 false가 돼 VM/인터프리터와
                    // 발산한다.
                    HBinOp::Ne => "une",
                    HBinOp::Lt => "olt",
                    HBinOp::Gt => "ogt",
                    HBinOp::Le => "ole",
                    HBinOp::Ge => "oge",
                    _ => return Err(LlvmError::Unsupported(format!("operator {:?}", op))),
                };
                self.emit(format!(
                    "  {} = fcmp {} double {}, {}",
                    out, pred, l.reg, r.reg
                ));
            }
            _ => {
                // i1은 signed 값이 0/-1이라 slt 등 signed 술어가 뒤집힌다
                // (`icmp slt i1 0, 1` = 0 < -1 = false). i1 비교는 unsigned
                // 술어로 — 인터프리터/VM의 Bool 순서 비교(false<true)와 동일.
                let pred = match (op, l.ty) {
                    (HBinOp::Eq, _) => "eq",
                    (HBinOp::Ne, _) => "ne",
                    (HBinOp::Lt, VTy::I1) => "ult",
                    (HBinOp::Gt, VTy::I1) => "ugt",
                    (HBinOp::Le, VTy::I1) => "ule",
                    (HBinOp::Ge, VTy::I1) => "uge",
                    (HBinOp::Lt, _) => "slt",
                    (HBinOp::Gt, _) => "sgt",
                    (HBinOp::Le, _) => "sle",
                    (HBinOp::Ge, _) => "sge",
                    _ => return Err(LlvmError::Unsupported(format!("operator {:?}", op))),
                };
                self.emit(format!(
                    "  {} = icmp {} {} {}, {}",
                    out,
                    pred,
                    l.ty.ir(),
                    l.reg,
                    r.reg
                ));
            }
        }
        Ok(IrValue::new(VTy::I1, out))
    }

    fn compile_unary(&mut self, op: HUnOp, operand: &HExpr) -> Result<IrValue> {
        let v = self.compile_expr(operand)?;
        match op {
            HUnOp::Neg => match v.ty {
                VTy::I64 => {
                    // checked — i64::MIN 부정은 co:isub(0, v)가
                    // "integer overflow"로 거부해 tree/VM과 parity.
                    self.uses_rt = true;
                    let out = self.fresh();
                    self.emit(format!(
                        "  {} = call i64 @\"co:isub\"(i64 0, i64 {})",
                        out, v.reg
                    ));
                    Ok(IrValue::new(VTy::I64, out))
                }
                VTy::F64 => {
                    let out = self.fresh();
                    self.emit(format!("  {} = fneg double {}", out, v.reg));
                    Ok(IrValue::new(VTy::F64, out))
                }
                // 박스 피연산자: 태그 검사 언박스 후 산술 — -m[0] 형태 지원.
                VTy::Value => {
                    let i = self.coerce(v, VTy::I64)?;
                    self.uses_rt = true;
                    let out = self.fresh();
                    self.emit(format!(
                        "  {} = call i64 @\"co:isub\"(i64 0, i64 {})",
                        out, i.reg
                    ));
                    Ok(IrValue::new(VTy::I64, out))
                }
                _ => Ok(self.emit_type_error("type mismatch: expected numeric, got incompatible")),
            },
            HUnOp::Not => {
                let b = self.emit_to_i1(v)?;
                let out = self.fresh();
                self.emit(format!("  {} = xor i1 {}, 1", out, b.reg));
                Ok(IrValue::new(VTy::I1, out))
            }
            HUnOp::BitNot => match v.ty {
                VTy::I64 => {
                    let out = self.fresh();
                    self.emit(format!("  {} = xor i64 {}, -1", out, v.reg));
                    Ok(IrValue::new(VTy::I64, out))
                }
                _ => Ok(self.emit_type_error("type mismatch: expected integer, got incompatible")),
            },
            _ => Err(LlvmError::Unsupported(format!("unary operator {:?}", op))),
        }
    }

    fn compile_call(&mut self, func: &HExpr, args: &[HExpr]) -> Result<IrValue> {
        // __co_suspend는 두 번째 인자가 세그먼트 함수 "이름"이라 일반
        // expr 컴파일이 불가 — 인자를 선택적으로 컴파일하는 전용 경로.
        if let HExpr::Var { name, .. } = func {
            let fname0 = self.symbols.resolve(*name).to_string();
            // 지역/전역 바인딩이 `spawn`/`__co_suspend`를 섀도하면
            // 인터프리터처럼 일반 호출 경로(간접 호출 → not-a-function
            // 오류)로 보낸다.
            let shadowed =
                self.locals.contains_key(name) || self.mutable_globals.contains_key(name);
            if fname0 == "__co_suspend" && !shadowed {
                return self.emit_co_suspend(args);
            }
            // spawn(f, args...) — 첫 인자가 함수 "이름"이라 동일 이유로
            // raw args 경로를 쓴다.
            if fname0 == "spawn" && !shadowed {
                return self.emit_co_spawn(args);
            }
            // stream(f) — 채널+producer 래퍼. spawn과 동일하게 첫 인자의
            // 함수 이름 해석이 필요해 raw args 경로를 쓴다.
            if fname0 == "stream" && !shadowed {
                return self.emit_co_stream(args);
            }
        }
        // 인자 평가 후 즉시 exc 검사 — `println(1/0)`처럼 실패한 인자가
        // 더미 값을 만들고 호출이 그대로 실행되는 것을 막아 인터프리터의
        // "인자 평가 중 오류 → 호출 미실행" 의미론과 맞춘다.
        let mut compiled: Vec<IrValue> = Vec::with_capacity(args.len());
        for a in args {
            let v = self.compile_expr(a)?;
            if !self.terminated() {
                self.emit_exc_check();
            }
            compiled.push(v);
        }

        if let HExpr::Var { name, .. } = func {
            let sym = *name;
            // 클로저 변수 호출 — `local_closures`에 등록된 지역은
            // 객체에서 fn ptr을 로드해 간접 호출한다(직접 호출보다 우선 —
            // 같은 이름의 builtin/함수보다 지역 바인딩이 우선한다).
            // 정적 경로는 raw i64 핸들 슬롯 전용 — 재할당 대상 바인딩의
            // Value 박스 슬롯은 emit_closure_call의 `load i64`가
            // ptr alloca와 타입이 안 맞으므로 동적 간접 호출로 보낸다
            // (tag13 박스/비함수 값의 "not a function" 오류 모두 처리).
            if let Some(&cidx) = self.local_closures.get(&sym) {
                if self.locals.get(&sym).is_some_and(|s| s.ty == VTy::I64) {
                    return self.emit_closure_call(sym, cidx, &compiled);
                }
            }
            // 지역/매개변수 바인딩은 builtin·native·사용자 fn보다 우선 —
            // interp/VM의 env 우선순위와 동일하다(`let len = 5; len(x)`는
            // 비함수 호출 오류). 호출 불가 값이면 간접 호출 경로가
            // co:raise("not a function")로 끝낸다.
            if let Some(slot) = self.locals.get(&sym).cloned() {
                return self.emit_slot_indirect_call(slot, &compiled);
            }
            // 가변/섀도 전역 — `len = 5` 후 `len(...)`은 전역 값을
            // 호출해 비함수 오류(interp env 섀도와 동일). 사용자 fn보다도
            // 우선 — `fn len` + `len = 5` 재바인딩도 인터프리터처럼
            // 나중 바인딩이 이긴다. 섀도는 미대입 시 builtin thunk로
            // 폴백하는 동적 값이라 호출 순서와 무관하게 정확하다.
            if self.shadow_canon.contains_key(&sym) {
                let v = self.emit_shadow_value(sym)?;
                return self.emit_indirect_call(v, &compiled);
            }
            if let Some((_, gname, gty)) = self.mutable_globals.get(&sym) {
                return self.emit_slot_indirect_call(
                    Slot {
                        alloca: gname.clone(),
                        ty: *gty,
                    },
                    &compiled,
                );
            }
            let fname = self.symbols.resolve(sym).to_string();
            // 사용자 async fn/일반 fn은 builtin·native보다 우선 —
            // interp/VM의 fn_names-우선 규약과 동일(`fn len`이 내장
            // len을 섀도한다). canonical 별칭은 builtin 디스패치에만 적용.
            if self.async_fns.contains(&fname) {
                return self.emit_task_new(&fname, compiled);
            }
            if self.funcs.contains_key(&fname) {
                return self.call_user_fn(&fname, compiled);
            }
            // 현지화 빌트인 별칭(정렬→sort) — builtin 디스패치만 canonical로
            // 해석한다. 사용자 함수/비동기 fn/native는 원본 이름을 유지
            // (interp/VM의 fn_names-우선 규약과 동일하게 builtin 표에만 적용).
            let canon = self.canonical_builtin_name(&fname).to_string();
            // async 런타임 헬퍼 — desugar가 방출하는 __co_* 호출.
            match canon.as_str() {
                "__co_istask" => return self.emit_co_istask(&compiled),
                "__co_await" => return self.emit_co_await(&compiled),
                "cancel" => return self.emit_co_cancel(&compiled),
                "is_done" => return self.emit_co_is_done(&compiled),
                "select" => return self.emit_co_select(&compiled),
                "len" | "길이" | "長さ" => return self.emit_builtin_len(&compiled, true),
                "abs" => return self.emit_builtin_abs(&compiled),
                "min" => return self.emit_builtin_minmax(&compiled, true),
                "max" => return self.emit_builtin_minmax(&compiled, false),
                "bool" => return self.emit_builtin_bool(&compiled),
                "range" => return self.emit_builtin_range(&compiled),
                "sqrt" => return self.emit_builtin_sqrtpow(&compiled, true),
                "pow" => return self.emit_builtin_sqrtpow(&compiled, false),
                "floor" | "ceil" | "round" | "trunc" | "exp" | "ln" | "log2" | "log10" | "sin"
                | "cos" | "tan" | "asin" | "acos" | "atan" | "sinh" | "cosh" | "tanh" | "asinh"
                | "acosh" | "atanh" | "atan2" | "hypot" | "sign" | "radians" | "degrees"
                | "gcd" | "lcm" | "clamp" | "is_prime" | "next_prime" | "digits" | "is_nan"
                | "is_inf" | "round_to" | "cbrt" | "fmod" | "copysign" | "exp2" | "expm1"
                | "log1p" | "popcount" | "clz" | "ctz" | "fma" | "fract" | "recip" | "log"
                | "div_euclid" | "rem_euclid" | "round_ties_even" | "is_finite" | "signbit"
                | "next_up" | "next_down" => return self.emit_builtin_math(&canon, &compiled),
                // 문자열 함수형 래퍼 — 첫 인자가 수신자.
                "upper" | "lower" | "trim" | "chars" | "to_int" | "find" | "index_of"
                | "starts_with" | "ends_with" | "sub" | "slice" | "repeat" | "replace"
                | "lines" | "words" | "pad" | "center" | "capitalize" | "count" | "pad_start"
                | "char_at" | "substring"
                | "title" | "partition" | "rpartition" | "strip_prefix" | "strip_suffix"
                | "is_alpha" | "is_digit" | "is_alnum" | "is_space" | "trim_start" | "trim_end"
                | "chomp" | "swapcase" | "is_upper" | "is_lower" | "is_ascii" | "expandtabs"
                | "snake_case" | "camel_case" | "pascal_case" | "kebab_case" | "common_prefix"
                | "common_suffix" => return self.emit_string_fn(&canon, &compiled),
                "push" | "append" | "pop" => {
                    // 함수형 push/pop(변수, ...) 재바인딩 — interp
                    // try_mutating_builtin parity. canonical이 정확히
                    // "push"/"pop"이고 첫 인자가 대입 가능한 지역 변수면
                    // 변형 결과를 그 변수에 재저장한다. 프로파일이
                    // push→append로 별칭한 경우(canonical "append")와
                    // 비-Path 첫 인자는 값 의미론을 유지한다.
                    if (canon == "push" || canon == "pop") && !args.is_empty() {
                        if let Some(slot) = self.rebind_local_slot(&args[0]) {
                            return self.emit_builtin_list_rebind(canon == "push", slot, &compiled);
                        }
                    }
                    return if canon == "pop" {
                        self.emit_builtin_list_pop(&compiled)
                    } else {
                        self.emit_builtin_list_push(&compiled)
                    };
                }
                "get" => return self.emit_builtin_get(&compiled),
                "contains" => return self.emit_builtin_contains(&compiled),
                "reverse" => return self.emit_builtin_reverse(&compiled),
                "split" => return self.emit_builtin_split(&compiled, false),
                "sort" => return self.emit_builtin_sort(&compiled, false),
                "int" => return self.emit_builtin_convert(&compiled, "int"),
                "float" => return self.emit_builtin_convert(&compiled, "float"),
                "char" => return self.emit_builtin_convert(&compiled, "char"),
                "str" => return self.emit_builtin_str(&compiled),
                "join" => return self.emit_builtin_join(&compiled),
                "assert" => return self.emit_builtin_assert(&compiled),
                "input" => return self.emit_builtin_input(&compiled),
                "map" | "filter" | "reduce" => return self.emit_builtin_hof(&canon, &compiled),
                "sum" | "product" | "flatten" | "enumerate" | "unique" | "any" | "all" | "zip"
                | "take" | "drop" | "chunk" | "flat_map" | "take_while" | "drop_while"
                | "intersect" | "union" | "difference" | "intersperse" | "find_index"
                | "count_if" | "min_by" | "max_by" | "sort_by" | "scan" | "detect" | "windows"
                | "rotate" | "minimum" | "maximum" | "group_by" | "partition_if"
                | "chunks_exact"
                // 컬렉션 배치2 — 동일 디스패치.
                | "concat" | "mean" | "remove_at" => {
                    return self.emit_builtin_coll(&canon, &compiled)
                }
                "random" | "randint" => {
                    return self.emit_builtin_random(&canon, &compiled)
                }
                "read_file" | "write_file" | "file_exists" | "append_file" | "remove_file"
                | "file_size" | "read_lines" | "write_lines" | "copy_file" | "is_dir"
                | "is_file" | "list_dir" | "make_dir" | "remove_dir" | "rename_file"
                | "current_dir" | "path_join" | "base_name" | "dir_name" | "is_link" => {
                    return self.emit_builtin_fileio(&canon, &compiled)
                }
                "items" | "get_or" | "merge" => {
                    return self.emit_builtin_maputil(&canon, &compiled)
                }
                "channel" | "send" | "recv" | "try_recv" | "close" | "is_closed" => {
                    return self.emit_chan_builtin(&canon, &compiled)
                }
                _ => {}
            }
            // Native builtins — 사용자 fn/지역보다 뒤에 오는 최하위 우선순위.
            // canonical로 조회한다 — 프로파일 별칭(imprimir_linea→println
            // 등)은 위 builtin 표에 없고 native_builtin의 하드코딩
            // CJK 표에도 없어 "undefined variable"로 새던 발산 해소.
            // 별칭 없는 원시 CJK 이름(출력후 등)은 canon이 원본을
            // 유지하므로 기존 하드코딩 arm이 그대로 매칭된다.
            if let Some(native) = native_builtin(&canon) {
                return self.emit_native(native, &compiled);
            }
            // 해석 실패 호출 — 인터프리터/VM은 UndefinedVariable 런타임
            // 오류(catchable). 인자는 이미 평가됐으므로 raise로 전환.
            return Ok(self.emit_type_error(&format!("undefined variable: {fname}")));
        }

        // 비-Var 피호출자 — 호출 결과(`make()(x)`), 인덱스 등.
        // i64 값이면 클로저 핸들로 간접 호출, 그 외는 명시적 미지원.
        let fv = self.compile_expr(func)?;
        self.emit_indirect_call(fv, &compiled)
    }

    /// 이름이 확정된 사용자 함수/메서드의 직접 호출 — 인자 수·타입 검사,
    /// coerce, 예외 전파 검사까지 공통 처리한다.
    fn call_user_fn(&mut self, fname: &str, compiled: Vec<IrValue>) -> Result<IrValue> {
        // argbuf 규약 함수(async fn/세그먼트)는 단일 i64 argbuf 인자로
        // 호출해야 한다 — 타입화된 직접 호출 규약이 아니다.
        if self.async_fns.contains(fname) || fname.starts_with("__co_async_") {
            return self.emit_argbuf_call(fname, compiled);
        }
        let mangled = self
            .funcs
            .get(fname)
            .cloned()
            .ok_or_else(|| LlvmError::UnknownFunction(fname.to_string()))?;
        let param_tys = self
            .fn_params
            .get(fname)
            .cloned()
            .ok_or_else(|| LlvmError::UnknownFunction(fname.to_string()))?;
        if param_tys.len() != compiled.len() {
            return Ok(self.emit_type_error("wrong argument count"));
        }

        let mut call_args = Vec::new();
        for (arg, ty) in compiled.into_iter().zip(&param_tys) {
            let arg = self.coerce(arg, *ty)?;
            // 값 의미론: 박스 인자는 깊은 복제해 넘긴다 — 인터프리터/VM이
            // 바인딩 경계에서 Value를 복제하는 것과 동일. 복제하지 않으면
            // callee의 `xs[i] = v`/`p.x = v`가 호출자의 컬렉션을 변형한다.
            // 태그13 클로저는 clone_slot의 scalar 경로라 객체 포인터가
            // 보존돼 `f == f` 아이덴티티가 유지된다.
            let arg = if *ty == VTy::Value && arg.ty == VTy::Value {
                self.clone_box(&arg)?
            } else {
                arg
            };
            call_args.push(format!("{} {}", ty.ir(), arg.reg));
        }
        let out = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}({})",
            out,
            mangled,
            call_args.join(", ")
        ));
        // 예외 전파 검사(T5) — 사용자 함수가 예외를 세팅하고 돌아왔으면
        // 현재 핸들러로 포착하거나 bail로 전파한다.
        self.emit_exc_check();
        if self.fn_ret_boxed.contains(fname) {
            // boxed-return — i64 채널의 ptrtoint을 박스 ptr로 복원한다.
            let boxp = self.fresh();
            self.emit(format!("  {} = inttoptr i64 {} to ptr", boxp, out));
            return Ok(IrValue::new(VTy::Value, boxp));
        }
        Ok(IrValue::new(VTy::I64, out))
    }

    // ---------- async 태스크 런타임 호출 ----------

    /// 빈 튜플 박스(unit 표현) — display "()"·falsy·깊은 동등성 지원.
    /// boxed-return 함수의 bare `return`/꼬리 없는 본문에서 사용한다.
    fn emit_unit_box(&mut self) -> Result<IrValue> {
        self.uses_rt = true;
        let h = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:list_new\"(i64 0)", h));
        let out = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:wrap_tuple\"(ptr {})",
            out, h
        ));
        Ok(IrValue::new(VTy::Value, out))
    }

    /// 반환 타입이 i64 채널을 그대로 쓸 수 있는지 — INT64/ERROR(무주석)/
    /// NEVER만 비박스. UNIT도 박스해 "()" 표시와 falsy 의미론을 보존한다.
    fn needs_boxed_ret(ty: TypeId) -> bool {
        !matches!(ty, TypeId::INT64 | TypeId::ERROR | TypeId::NEVER)
    }

    /// 본문이 unit으로 떨어질 수 있는지 — emit_value_block의 꼬리
    /// 규약과 동일 판정: `block.expr`도 없고 값-생산 문(Expr/Match)이
    /// 하나도 없으면 꼬리 값은 unit이다. 스칼라 반환 타입 함수가
    /// 이런 본문을 가지면 i64 채널로 `ret i64 0`을 돌려줘 interp/VM의
    /// `()` 반환과 발산한다(예: `fn f()->Int { if c {} }` — 꼬리 if는
    /// 문장이라 값이 없다). boxed-return로 등록하면 꼬리 없는 본문이
    /// unit 박스를 반환하고 호출부가 VTy::Value로 복원해 관측 의미론이
    /// 일치한다. 값을 실제로 생산하는 함수에 과적용해도 호출 규약이
    /// 투명하므로 안전하다(보수적 판정).
    fn body_falls_through_to_unit(body: &HBlock) -> bool {
        // 마지막 문장이 무조건 return이면 꼬리 unit으로 떨어지지 않는다.
        // 이 검사가 없으면 `fn main() -> Int { return 7 }`도 박스 반환으로
        // 등록돼 종료 코드가 CO_UNIT 포인터 하위 비트가 된다.
        !matches!(body.statements.last(), Some(HStmt::Return { .. }))
            && body.expr.is_none()
            && !body
                .statements
                .iter()
                .any(|s| matches!(s, HStmt::Expr { .. } | HStmt::Match { .. }))
    }

    /// argbuf 규약 함수의 반환 — 값을 %co.value 박스로 만들어
    /// ptrtoint i64로 돌려준다(태스크 결과/서스펜드 마커 공통 표현).
    fn emit_argbuf_ret(&mut self, v: IrValue) -> Result<()> {
        let boxed = self.coerce(v, VTy::Value)?;
        let pi = self.fresh();
        self.emit(format!("  {} = ptrtoint ptr {} to i64", pi, boxed.reg));
        self.emit_term(format!("  ret i64 {}", pi));
        Ok(())
    }

    /// 값을 raw i64 비트 표현으로 변환 — argbuf 슬롯 저장용.
    /// F64는 bitcast(손실 없음), Ptr/Value는 ptrtoint.
    fn vt_to_i64(&mut self, v: IrValue) -> Result<IrValue> {
        let out = self.fresh();
        match v.ty {
            VTy::I64 => Ok(v),
            VTy::F64 => {
                self.emit(format!("  {} = bitcast double {} to i64", out, v.reg));
                Ok(IrValue::new(VTy::I64, out))
            }
            VTy::I1 => {
                self.emit(format!("  {} = zext i1 {} to i64", out, v.reg));
                Ok(IrValue::new(VTy::I64, out))
            }
            VTy::I32 => {
                self.emit(format!("  {} = sext i32 {} to i64", out, v.reg));
                Ok(IrValue::new(VTy::I64, out))
            }
            VTy::Ptr | VTy::Value => {
                self.emit(format!("  {} = ptrtoint ptr {} to i64", out, v.reg));
                Ok(IrValue::new(VTy::I64, out))
            }
        }
    }

    /// async fn 호출 → `co:task_new`로 태스크 박스 생성. 인자는 argbuf에
    /// 패킹하고 resume 주소는 함수 포인터의 ptrtoint다.
    fn emit_task_new(&mut self, fname: &str, compiled: Vec<IrValue>) -> Result<IrValue> {
        self.uses_async = true;
        self.uses_rt = true;
        let mangled = self
            .funcs
            .get(fname)
            .cloned()
            .ok_or_else(|| LlvmError::UnknownFunction(fname.to_string()))?;
        let param_tys = self
            .fn_params
            .get(fname)
            .cloned()
            .ok_or_else(|| LlvmError::UnknownFunction(fname.to_string()))?;
        if param_tys.len() != compiled.len() {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        let n = compiled.len() as i64;
        let bufpi = self.pack_argbuf(compiled, &param_tys)?;
        let resume = self.fresh();
        self.emit(format!("  {} = ptrtoint ptr {} to i64", resume, mangled));
        let nreg = self.fresh();
        self.emit(format!("  {} = add i64 {}, 0", nreg, n));
        // 태스크 이름 — 데드락 진단이 wait-for 엣지를 표시할 때 사용.
        let name_label = self.intern_str(fname);
        let t = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:task_new\"(i64 {}, i64 {}, i64 {}, ptr {})",
            t, resume, bufpi, nreg, name_label
        ));
        self.emit_exc_check();
        Ok(IrValue::new(VTy::Value, t))
    }

    /// 인자를 argbuf 규약(raw i64 슬롯 배열)에 패킹하고 buf의 i64 표현을
    /// 반환한다 — emit_task_new와 emit_argbuf_call이 공유한다.
    /// 슬롯 규약: 원래 파라미터는 선언 타입 비트, Value/Ptr는 ptrtoint.
    fn pack_argbuf(&mut self, compiled: Vec<IrValue>, param_tys: &[VTy]) -> Result<String> {
        let n = compiled.len() as i64;
        let buf = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:alloc\"(i64 {})", buf, n * 8));
        for (i, (arg, ty)) in compiled.into_iter().zip(param_tys).enumerate() {
            let arg = self.coerce(arg, *ty)?;
            // 값 의미론 — call_user_fn과 동일하게 박스 인자는 깊은 복제.
            // argbuf는 ptrtoint로 박스를 공유하므로 복제하지 않으면 태스크가
            // 스폰된 뒤에도 호출자의 컬렉션을 변형할 수 있다.
            let arg = if *ty == VTy::Value && arg.ty == VTy::Value {
                self.clone_box(&arg)?
            } else {
                arg
            };
            let bits = self.vt_to_i64(arg)?;
            let slot = self.fresh();
            self.emit(format!(
                "  {} = getelementptr i64, ptr {}, i64 {}",
                slot, buf, i
            ));
            self.emit(format!("  store i64 {}, ptr {}", bits.reg, slot));
        }
        let bufpi = self.fresh();
        self.emit(format!("  {} = ptrtoint ptr {} to i64", bufpi, buf));
        Ok(bufpi)
    }

    /// argbuf 규약 함수(async fn/`__co_async_*` 세그먼트)의 직접 호출 —
    /// 태스크를 만들지 않고 동기적으로 실행한다. 반환 i64는 박스의
    /// ptrtoint이므로 VTy::Value로 복원한다(서스펜드 마커도 같은
    /// %co.value 표현이라 그대로 상위로 전파된다).
    fn emit_argbuf_call(&mut self, fname: &str, compiled: Vec<IrValue>) -> Result<IrValue> {
        self.uses_async = true;
        self.uses_rt = true;
        let mangled = self
            .funcs
            .get(fname)
            .cloned()
            .ok_or_else(|| LlvmError::UnknownFunction(fname.to_string()))?;
        let param_tys = self
            .fn_params
            .get(fname)
            .cloned()
            .ok_or_else(|| LlvmError::UnknownFunction(fname.to_string()))?;
        if param_tys.len() != compiled.len() {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        let bufpi = self.pack_argbuf(compiled, &param_tys)?;
        let out = self.fresh();
        self.emit(format!("  {} = call i64 {}(i64 {})", out, mangled, bufpi));
        let boxp = self.fresh();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", boxp, out));
        self.emit_exc_check();
        Ok(IrValue::new(VTy::Value, boxp))
    }

    /// `is_done(t)` — 태스크 완료 여부 조회. 비태스크는 0 반환
    /// (인터프리터/VM은 타입 오류지만 LLVM의 동적 값 채널에서는
    /// 태그 검사로 0을 돌려준다 — 차이는 docs/async.md에 기록).
    fn emit_co_is_done(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if compiled.len() != 1 {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_async = true;
        self.uses_rt = true;
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        let r = self.fresh();
        self.emit(format!("  {} = call i1 @\"co:is_done\"(ptr {})", r, v.reg));
        Ok(IrValue::new(VTy::I1, r))
    }

    /// `select([t1, ...])` — 먼저 완료된 태스크의 인덱스(i64 반환).
    /// 태그 검증/스케줄링/데드락은 co:select가 수행한다.
    fn emit_co_select(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if compiled.len() != 1 {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_async = true;
        self.uses_rt = true;
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        let r = self.fresh();
        self.emit(format!("  {} = call i64 @\"co:select\"(ptr {})", r, v.reg));
        Ok(IrValue::new(VTy::I64, r))
    }

    /// `len(v)` — 문자열/리스트/맵/튜플 길이(i64 반환). 태그 판별과
    /// 에러는 co:len이 수행한다. `strict`는 함수형 `len(x)` 경로 —
    /// 인터프리터/VM의 len 빌트인은 enum 변형·생성자를 거부하므로
    /// co:len_fn을 쓴다(메서드 `.len()`은 필드 수 의미론으로 co:len).
    fn emit_builtin_len(&mut self, compiled: &[IrValue], strict: bool) -> Result<IrValue> {
        // strict(함수형 len(xs))는 정확히 1인자, 메서드(xs.len(...))는
        // 인터프리터/VM처럼 여분 인자를 무시하는 최소 인자 규약.
        if compiled.is_empty() || (strict && compiled.len() != 1) {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        let r = self.fresh();
        let f = if strict { "co:len_fn" } else { "co:len" };
        self.emit(format!("  {} = call i64 @\"{}\"(ptr {})", r, f, v.reg));
        Ok(IrValue::new(VTy::I64, r))
    }

    /// 빌트인 인자 수 검사 공통 — false 반환 시 호출자가
    /// emit_type_error로 런타임 WrongArity(catchable)로 전환한다
    /// (인터프리터/VM은 인자 평가 후 호출 단계에서 오류 — dead code에
    /// compiled[..n] 슬라이스가 남지 않도록 조기 반환이 필요).
    fn builtin_arity(&self, _name: &str, args: &[IrValue], n: usize) -> Result<bool> {
        Ok(args.len() == n)
    }

    /// 박스드 %co.value 인자 n개로 런타임 함수를 호출하는 공통 경로.
    /// 각 인자를 Value로 coerce한 뒤 `call <ret> @"<rt>"(ptr ...)`를 방출한다.
    fn emit_rt_call(
        &mut self,
        rt: &str,
        ret_ty: VTy,
        ret_ir: &str,
        args: &[IrValue],
    ) -> Result<IrValue> {
        self.uses_rt = true;
        let mut regs = Vec::with_capacity(args.len());
        for a in args {
            let v = self.coerce(a.clone(), VTy::Value)?;
            regs.push(v.reg);
        }
        let params = regs
            .iter()
            .map(|r| format!("ptr {}", r))
            .collect::<Vec<_>>()
            .join(", ");
        let out = self.fresh();
        if ret_ir == "void" {
            self.emit(format!("  call void @\"{}\"({})", rt, params));
            return Ok(IrValue::new(VTy::I64, "0"));
        }
        self.emit(format!(
            "  {} = call {} @\"{}\"({})",
            out, ret_ir, rt, params
        ));
        Ok(IrValue::new(ret_ty, out))
    }

    /// `abs(x)` — int/float 절댓값. 태그 판별·오류는 co:abs_box.
    fn emit_builtin_abs(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if !self.builtin_arity("abs", compiled, 1)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.emit_rt_call("co:abs_box", VTy::Value, "ptr", &compiled[..1])
    }

    /// `min(a,b)`/`max(a,b)` — 수치 비교 후 작은/큰 쪽 박스를 반환.
    fn emit_builtin_minmax(&mut self, compiled: &[IrValue], is_min: bool) -> Result<IrValue> {
        let name = if is_min { "min" } else { "max" };
        if !self.builtin_arity(name, compiled, 2)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let a = self.coerce(compiled[0].clone(), VTy::Value)?;
        let b = self.coerce(compiled[1].clone(), VTy::Value)?;
        let flag = self.fresh();
        self.emit(format!(
            "  {} = add i64 {}, 0",
            flag,
            if is_min { 1 } else { 0 }
        ));
        let r = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:minmax_box\"(ptr {}, ptr {}, i64 {})",
            r, a.reg, b.reg, flag
        ));
        Ok(IrValue::new(VTy::Value, r))
    }

    /// `bool(x)` — truthiness. i1을 반환해 Bool 리터럴과 같은 표현을 쓴다.
    fn emit_builtin_bool(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if !self.builtin_arity("bool", compiled, 1)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        let r = self.fresh();
        // co:truthy — is_truthy 전체 의미론(Option/Result 재귀, Range 제외
        // 근사). co:bool_box는 tag10을 무조건 true로 처리해 bool(None)이
        // 틀어졌다.
        self.emit(format!("  {} = call i1 @\"co:truthy\"(ptr {})", r, v.reg));
        Ok(IrValue::new(VTy::I1, r))
    }

    /// `range(start, end)` — [start, end) 정수 리스트.
    fn emit_builtin_range(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if !self.builtin_arity("range", compiled, 2)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let s = self.coerce(compiled[0].clone(), VTy::I64)?;
        let e = self.coerce(compiled[1].clone(), VTy::I64)?;
        let r = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:range_list\"(i64 {}, i64 {})",
            r, s.reg, e.reg
        ));
        Ok(IrValue::new(VTy::Value, r))
    }

    /// `sqrt(x)`/`pow(x,y)` — llvm 내장 부동소수점 intrinsic 직접 호출.
    fn emit_builtin_sqrtpow(&mut self, compiled: &[IrValue], is_sqrt: bool) -> Result<IrValue> {
        let name = if is_sqrt { "sqrt" } else { "pow" };
        if !self.builtin_arity(name, compiled, if is_sqrt { 1 } else { 2 })? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        let mut args = Vec::new();
        for a in compiled {
            args.push(self.coerce(a.clone(), VTy::F64)?);
        }
        let r = self.fresh();
        if is_sqrt {
            self.emit(format!(
                "  {} = call double @llvm.sqrt.f64(double {})",
                r, args[0].reg
            ));
        } else {
            self.emit(format!(
                "  {} = call double @llvm.pow.f64(double {}, double {})",
                r, args[0].reg, args[1].reg
            ));
        }
        Ok(IrValue::new(VTy::F64, r))
    }

    /// 수학 확장(P2 stdlib) — f64 인자를 `llvm.<fn>.f64` intrinsic으로
    /// 평가한다(sqrtpow와 동일 coerce 경로). `ln`은 llvm.log.f64,
    /// `atan2`는 (y, x) 인자 순서를 유지한다. 반환은 항상 F64.
    fn emit_builtin_math(&mut self, canon: &str, compiled: &[IrValue]) -> Result<IrValue> {
        // 수학 확장 2차 — gcd/lcm은 int 도메인(to_int_strict) + i64
        // 결과, clamp/sign/radians/degrees는 f64.
        if matches!(canon, "gcd" | "lcm") {
            if !self.builtin_arity(canon, compiled, 2)? {
                return Ok(self.emit_type_error("wrong argument count"));
            }
            self.uses_rt = true;
            let mut ns = Vec::new();
            for a in compiled {
                let v = self.coerce(a.clone(), VTy::Value)?;
                let p = self.fresh();
                self.emit(format!(
                    "  {} = call i64 @\"co:to_int_strict\"(ptr {})",
                    p, v.reg
                ));
                ns.push(p);
            }
            self.emit_exc_check();
            let r = self.fresh();
            self.emit(format!(
                "  {} = call i64 @\"co:gcdlcm\"(i64 {}, i64 {}, i64 {})",
                r,
                ns[0],
                ns[1],
                if canon == "lcm" { 1 } else { 0 }
            ));
            self.emit_exc_check();
            let b = self.fresh();
            self.emit(format!("  {} = call ptr @\"co:box_i64\"(i64 {})", b, r));
            return Ok(IrValue::new(VTy::Value, b));
        }
        // 수학 확장 3차 — is_prime/next_prime/digits는 to_int 도메인
        // 1인자. is_prime/next_prime은 i64→box_i64, digits는 리스트
        // 헤더를 직접 만든 co:digits_list가 wrap_list Value를 반환.
        if matches!(canon, "is_prime" | "next_prime" | "digits") {
            if !self.builtin_arity(canon, compiled, 1)? {
                return Ok(self.emit_type_error("wrong argument count"));
            }
            self.uses_rt = true;
            let v = self.coerce(compiled[0].clone(), VTy::Value)?;
            let n = self.fresh();
            self.emit(format!(
                "  {} = call i64 @\"co:to_int_strict\"(ptr {})",
                n, v.reg
            ));
            self.emit_exc_check();
            if canon == "digits" {
                let r = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:digits_list\"(i64 {})", r, n));
                return Ok(IrValue::new(VTy::Value, r));
            }
            let fname = if canon == "is_prime" {
                "co:is_prime"
            } else {
                "co:next_prime"
            };
            let r = self.fresh();
            self.emit(format!("  {} = call i64 @\"{}\"(i64 {})", r, fname, n));
            self.emit_exc_check();
            if canon == "is_prime" {
                // Bool 결과 — interp/VM의 true/false 표시와 parity.
                let c = self.fresh();
                self.emit(format!("  {} = icmp ne i64 {}, 0", c, r));
                let b = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:box_bool\"(i1 {})", b, c));
                return Ok(IrValue::new(VTy::Value, b));
            }
            let b = self.fresh();
            self.emit(format!("  {} = call ptr @\"co:box_i64\"(i64 {})", b, r));
            return Ok(IrValue::new(VTy::Value, b));
        }
        // 수학 확장 4차 — is_nan/is_inf는 fcmp→box_bool(Bool 반환),
        // round_to는 to_int 도메인 자리수 + llvm.pow/round, cbrt는
        // 하단 일반 intrinsic 경로(llvm.cbrt.f64)가 처리한다.
        if matches!(canon, "is_nan" | "is_inf") {
            if !self.builtin_arity(canon, compiled, 1)? {
                return Ok(self.emit_type_error("wrong argument count"));
            }
            let x = self.coerce(compiled[0].clone(), VTy::F64)?;
            let c = self.fresh();
            if canon == "is_nan" {
                // fcmp uno — unordered(NaN)일 때만 true.
                self.emit(format!("  {} = fcmp uno double {}, 0.0", c, x.reg));
            } else {
                // ±inf 비트 패턴과의 oeq 비교 후 or.
                let pi = self.fresh();
                let ni = self.fresh();
                self.emit(format!(
                    "  {} = fcmp oeq double {}, 0x7FF0000000000000",
                    pi, x.reg
                ));
                self.emit(format!(
                    "  {} = fcmp oeq double {}, 0xFFF0000000000000",
                    ni, x.reg
                ));
                self.emit(format!("  {} = or i1 {}, {}", c, pi, ni));
            }
            let b = self.fresh();
            self.emit(format!("  {} = call ptr @\"co:box_bool\"(i1 {})", b, c));
            return Ok(IrValue::new(VTy::Value, b));
        }
        if canon == "round_to" {
            if !self.builtin_arity(canon, compiled, 2)? {
                return Ok(self.emit_type_error("wrong argument count"));
            }
            let x = self.coerce(compiled[0].clone(), VTy::F64)?;
            // 자리수 n은 to_int 도메인 — gcd와 같은 Value 박스 +
            // to_int_strict 경로.
            self.uses_rt = true;
            let v = self.coerce(compiled[1].clone(), VTy::Value)?;
            let n = self.fresh();
            self.emit(format!(
                "  {} = call i64 @\"co:to_int_strict\"(ptr {})",
                n, v.reg
            ));
            self.emit_exc_check();
            // n을 [-300, 300]으로 클램프 — 10^n이 f64 범위를 넘지 않게.
            let lo = self.fresh();
            self.emit(format!(
                "  {} = call i64 @llvm.smax.i64(i64 {}, i64 -300)",
                lo, n
            ));
            let hi = self.fresh();
            self.emit(format!(
                "  {} = call i64 @llvm.smin.i64(i64 {}, i64 300)",
                hi, lo
            ));
            let nd = self.fresh();
            self.emit(format!("  {} = sitofp i64 {} to double", nd, hi));
            let p = self.fresh();
            self.emit(format!(
                "  {} = call double @llvm.pow.f64(double 10.0, double {})",
                p, nd
            ));
            let xp = self.fresh();
            self.emit(format!("  {} = fmul double {}, {}", xp, x.reg, p));
            let rr = self.fresh();
            self.emit(format!(
                "  {} = call double @llvm.round.f64(double {})",
                rr, xp
            ));
            let res = self.fresh();
            self.emit(format!("  {} = fdiv double {}, {}", res, rr, p));
            return Ok(IrValue::new(VTy::F64, res));
        }
        // 수학 확장 6차 — popcount/clz/ctz는 to_int 도메인 1인자 i64
        // 결과(gcd와 같은 박스 경로), fma는 f64 3인자 단일 라운딩.
        if matches!(canon, "popcount" | "clz" | "ctz") {
            if !self.builtin_arity(canon, compiled, 1)? {
                return Ok(self.emit_type_error("wrong argument count"));
            }
            self.uses_rt = true;
            let v = self.coerce(compiled[0].clone(), VTy::Value)?;
            let n = self.fresh();
            self.emit(format!(
                "  {} = call i64 @\"co:to_int_strict\"(ptr {})",
                n, v.reg
            ));
            self.emit_exc_check();
            let intr = match canon {
                "popcount" => "ctpop",
                "clz" => "ctlz",
                _ => "cttz",
            };
            // ctlz/cttz의 두 번째 인자는 zero-is-undef — false면
            // 0 입력에 bitwidth(64)를 반환해 Rust count_zeros와 일치.
            let arg2 = if canon == "popcount" {
                String::new()
            } else {
                ", i1 false".to_string()
            };
            let r = self.fresh();
            self.emit(format!(
                "  {} = call i64 @llvm.{}.i64(i64 {}{})",
                r, intr, n, arg2
            ));
            let b = self.fresh();
            self.emit(format!("  {} = call ptr @\"co:box_i64\"(i64 {})", b, r));
            return Ok(IrValue::new(VTy::Value, b));
        }
        if canon == "fma" {
            if !self.builtin_arity(canon, compiled, 3)? {
                return Ok(self.emit_type_error("wrong argument count"));
            }
            let mut ds = Vec::new();
            for a in compiled {
                ds.push(self.coerce(a.clone(), VTy::F64)?);
            }
            let r = self.fresh();
            self.emit(format!(
                "  {} = call double @llvm.fma.f64(double {}, double {}, double {})",
                r, ds[0].reg, ds[1].reg, ds[2].reg
            ));
            return Ok(IrValue::new(VTy::F64, r));
        }
        // 수학 확장 7차 — fract/recip/log(x,base)는 f64 인라인 연산,
        // div_euclid/rem_euclid는 to_int 도메인 + co:int_euclid.
        if matches!(canon, "fract" | "recip") {
            if !self.builtin_arity(canon, compiled, 1)? {
                return Ok(self.emit_type_error("wrong argument count"));
            }
            let x = self.coerce(compiled[0].clone(), VTy::F64)?;
            let r = self.fresh();
            if canon == "recip" {
                self.emit(format!("  {} = fdiv double 1.0, {}", r, x.reg));
            } else {
                // fract = x - trunc(x) (Rust f64::fract와 동일).
                let t = self.fresh();
                self.emit(format!(
                    "  {} = call double @llvm.trunc.f64(double {})",
                    t, x.reg
                ));
                self.emit(format!("  {} = fsub double {}, {}", r, x.reg, t));
            }
            return Ok(IrValue::new(VTy::F64, r));
        }
        if canon == "log" {
            if !self.builtin_arity(canon, compiled, 2)? {
                return Ok(self.emit_type_error("wrong argument count"));
            }
            let a = self.coerce(compiled[0].clone(), VTy::F64)?;
            let bse = self.coerce(compiled[1].clone(), VTy::F64)?;
            let la = self.fresh();
            let lb = self.fresh();
            self.emit(format!(
                "  {} = call double @llvm.log.f64(double {})",
                la, a.reg
            ));
            self.emit(format!(
                "  {} = call double @llvm.log.f64(double {})",
                lb, bse.reg
            ));
            let r = self.fresh();
            self.emit(format!("  {} = fdiv double {}, {}", r, la, lb));
            return Ok(IrValue::new(VTy::F64, r));
        }
        if matches!(canon, "div_euclid" | "rem_euclid") {
            if !self.builtin_arity(canon, compiled, 2)? {
                return Ok(self.emit_type_error("wrong argument count"));
            }
            self.uses_rt = true;
            let mut ns = Vec::new();
            for a in compiled {
                let v = self.coerce(a.clone(), VTy::Value)?;
                let p = self.fresh();
                self.emit(format!(
                    "  {} = call i64 @\"co:to_int_strict\"(ptr {})",
                    p, v.reg
                ));
                ns.push(p);
            }
            self.emit_exc_check();
            let r = self.fresh();
            self.emit(format!(
                "  {} = call i64 @\"co:int_euclid\"(i64 {}, i64 {}, i64 {})",
                r,
                ns[0],
                ns[1],
                if canon == "rem_euclid" { 1 } else { 0 }
            ));
            self.emit_exc_check();
            let b = self.fresh();
            self.emit(format!("  {} = call ptr @\"co:box_i64\"(i64 {})", b, r));
            return Ok(IrValue::new(VTy::Value, b));
        }
        // 수학 확장 8차 — round_ties_even은 llvm.roundeven( ties-to-even
        // rint), next_up/down은 co:math_nextafter 비트 조작, is_finite/
        // signbit는 fcmp/bitcast → box_bool.
        if canon == "round_ties_even" {
            if !self.builtin_arity(canon, compiled, 1)? {
                return Ok(self.emit_type_error("wrong argument count"));
            }
            let x = self.coerce(compiled[0].clone(), VTy::F64)?;
            let r = self.fresh();
            self.emit(format!(
                "  {} = call double @llvm.roundeven.f64(double {})",
                r, x.reg
            ));
            return Ok(IrValue::new(VTy::F64, r));
        }
        if canon == "is_finite" {
            if !self.builtin_arity(canon, compiled, 1)? {
                return Ok(self.emit_type_error("wrong argument count"));
            }
            let x = self.coerce(compiled[0].clone(), VTy::F64)?;
            // 유한 = NaN 아님(uno 아님) AND ±inf 아님.
            let nn = self.fresh();
            self.emit(format!("  {} = fcmp ord double {}, {}", nn, x.reg, x.reg));
            let pi = self.fresh();
            let ni = self.fresh();
            self.emit(format!(
                "  {} = fcmp oeq double {}, 0x7FF0000000000000",
                pi, x.reg
            ));
            self.emit(format!(
                "  {} = fcmp oeq double {}, 0xFFF0000000000000",
                ni, x.reg
            ));
            let isinf = self.fresh();
            self.emit(format!("  {} = or i1 {}, {}", isinf, pi, ni));
            // fin = not-NaN AND not-inf.
            let ninf = self.fresh();
            self.emit(format!("  {} = xor i1 {}, true", ninf, isinf));
            let fin = self.fresh();
            self.emit(format!("  {} = and i1 {}, {}", fin, nn, ninf));
            let b = self.fresh();
            self.emit(format!("  {} = call ptr @\"co:box_bool\"(i1 {})", b, fin));
            return Ok(IrValue::new(VTy::Value, b));
        }
        if canon == "signbit" {
            if !self.builtin_arity(canon, compiled, 1)? {
                return Ok(self.emit_type_error("wrong argument count"));
            }
            let x = self.coerce(compiled[0].clone(), VTy::F64)?;
            // 부호 비트 = i64 최상위 비트 — -0.0과 음수 NaN도 true.
            let bits = self.fresh();
            self.emit(format!("  {} = bitcast double {} to i64", bits, x.reg));
            let sg = self.fresh();
            self.emit(format!("  {} = lshr i64 {}, 63", sg, bits));
            let c = self.fresh();
            self.emit(format!("  {} = icmp ne i64 {}, 0", c, sg));
            let b = self.fresh();
            self.emit(format!("  {} = call ptr @\"co:box_bool\"(i1 {})", b, c));
            return Ok(IrValue::new(VTy::Value, b));
        }
        if matches!(canon, "next_up" | "next_down") {
            if !self.builtin_arity(canon, compiled, 1)? {
                return Ok(self.emit_type_error("wrong argument count"));
            }
            self.uses_rt = true;
            let x = self.coerce(compiled[0].clone(), VTy::F64)?;
            let dir = if canon == "next_up" { 1 } else { -1 };
            let r = self.fresh();
            self.emit(format!(
                "  {} = call double @\"co:math_nextafter\"(double {}, i64 {})",
                r, x.reg, dir
            ));
            return Ok(IrValue::new(VTy::F64, r));
        }
        let want = match canon {
            "atan2" | "hypot" | "fmod" | "copysign" => 2,
            "clamp" => 3,
            _ => 1,
        };
        if !self.builtin_arity(canon, compiled, want)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        if canon == "clamp" {
            // clamp(x, lo, hi) = minnum(maxnum(x, lo), hi) — Rust
            // f64::max/min의 NaN-무시 의미론과 동일.
            let mut ds = Vec::new();
            for a in compiled {
                ds.push(self.coerce(a.clone(), VTy::F64)?);
            }
            let hi = self.fresh();
            self.emit(format!(
                "  {} = call double @llvm.maxnum.f64(double {}, double {})",
                hi, ds[0].reg, ds[1].reg
            ));
            let r = self.fresh();
            self.emit(format!(
                "  {} = call double @llvm.minnum.f64(double {}, double {})",
                r, hi, ds[2].reg
            ));
            return Ok(IrValue::new(VTy::F64, r));
        }
        if canon == "sign" {
            // f64::signum 의미론 — ±0도 ±1.0, NaN만 NaN.
            // copysign(1.0, x)가 부호비트로 ±1을 만들고,
            // NaN은 uno 검사 select로 입력을 그대로 선택한다.
            let x = self.coerce(compiled[0].clone(), VTy::F64)?;
            let cs = self.fresh();
            self.emit(format!(
                "  {} = call double @llvm.copysign.f64(double 1.0, double {})",
                cs, x.reg
            ));
            let un = self.fresh();
            self.emit(format!("  {} = fcmp uno double {}, {}", un, x.reg, x.reg));
            let r = self.fresh();
            self.emit(format!(
                "  {} = select i1 {}, double {}, double {}",
                r, un, x.reg, cs
            ));
            return Ok(IrValue::new(VTy::F64, r));
        }
        if matches!(canon, "radians" | "degrees") {
            // x * (π/180) / x * (180/π) — 상수 곱셈.
            let x = self.coerce(compiled[0].clone(), VTy::F64)?;
            let r = self.fresh();
            let k = if canon == "radians" {
                "0x3F91DF46A2529D39" // π/180
            } else {
                "0x404CA5DC1A63C1F8" // 180/π
            };
            self.emit(format!("  {} = fmul double {}, {}", r, x.reg, k));
            return Ok(IrValue::new(VTy::F64, r));
        }
        // llvm intrinsic이 없는 libm 함수 — asinh/acosh/atanh/hypot는
        // Intrinsics.td에 없으므로 bare libc 호출로 내린다(네이티브는
        // libm/msvcrt, wasm은 wasi-libc가 제공 — 프렐류드에 declare 있음).
        // 수학 5차: fmod/expm1/log1p도 libm(exp2는 llvm.exp2.f64,
        // copysign은 llvm.copysign.f64 intrinsic이라 일반 경로).
        let libm = matches!(
            canon,
            "asinh" | "acosh" | "atanh" | "hypot" | "cbrt" | "fmod" | "expm1" | "log1p"
        );
        let intr = if canon == "ln" { "log" } else { canon };
        let mut args = Vec::new();
        for a in compiled {
            args.push(self.coerce(a.clone(), VTy::F64)?);
        }
        let callargs = args
            .iter()
            .map(|a| format!("double {}", a.reg))
            .collect::<Vec<_>>()
            .join(", ");
        let r = self.fresh();
        if libm {
            self.emit(format!("  {} = call double @{}({})", r, intr, callargs));
        } else {
            self.emit(format!(
                "  {} = call double @llvm.{}.f64({})",
                r, intr, callargs
            ));
        }
        Ok(IrValue::new(VTy::F64, r))
    }

    /// `push(list, elem)`/`append` — 비파괴적: 원본을 복제해 뒤에 붙인
    /// 새 리스트를 반환한다(co:list_push 내부에서 복사).
    fn emit_builtin_list_push(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if !self.builtin_arity("push", compiled, 2)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.emit_rt_call("co:list_push", VTy::Value, "ptr", &compiled[..2])
    }

    /// `pop(list)` — 마지막 원소를 복제해 반환(리스트 자체는 불변).
    fn emit_builtin_list_pop(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if !self.builtin_arity("pop", compiled, 1)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.emit_rt_call("co:list_pop", VTy::Value, "ptr", &compiled[..1])
    }

    /// `push(변수, elems...)`/`pop(변수)` 재바인딩 — interp
    /// `try_mutating_builtin` parity. `xs.pop()` 메서드와 동일한
    /// co:list_pop + co:list_take + 슬롯 재저장 패턴을 함수형 호출에
    /// 적용한다. compiled[0]은 첫 인자(변수)의 현재 박스 값.
    fn emit_builtin_list_rebind(
        &mut self,
        is_push: bool,
        slot: Slot,
        compiled: &[IrValue],
    ) -> Result<IrValue> {
        if compiled.is_empty() {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let cur = self.coerce(compiled[0].clone(), VTy::Value)?.reg;
        if is_push {
            // elems... 전부 이어붙인 새 리스트를 슬롯에 재저장, Unit 반환.
            let mut boxp = cur;
            for av in &compiled[1..] {
                let av = self.coerce(av.clone(), VTy::Value)?;
                let np = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:list_push\"(ptr {}, ptr {})",
                    np, boxp, av.reg
                ));
                self.emit_exc_check();
                boxp = np;
            }
            self.emit(format!("  store ptr {}, ptr {}", boxp, slot.alloca));
            return self.emit_unit_box();
        }
        // pop — popped = 마지막 원소, newlist = 앞 len-1개 → 슬롯 재저장.
        let popped = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:list_pop\"(ptr {})",
            popped, cur
        ));
        self.emit_exc_check();
        let len = self.fresh();
        self.emit(format!("  {} = call i64 @\"co:len\"(ptr {})", len, cur));
        let nl = self.fresh();
        self.emit(format!("  {} = sub i64 {}, 1", nl, len));
        let newlist = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:list_take\"(ptr {}, i64 {})",
            newlist, cur, nl
        ));
        self.emit_exc_check();
        self.emit(format!("  store ptr {}, ptr {}", newlist, slot.alloca));
        Ok(IrValue::new(VTy::Value, popped))
    }

    /// 첫 인자가 대입 가능한 지역 변수 슬롯이면 Some — 함수형
    /// push/pop 재바인딩 대상 판정(interp의 Expr::Path 단일 세그먼트
    /// 요건 + env.assign 가능 범위에 대응). 지역이 아니거나 Value
    /// 타입이 아니면 None → 값 의미론 폴백.
    fn rebind_local_slot(&self, arg: &HExpr) -> Option<Slot> {
        let HExpr::Var { name, .. } = arg else {
            return None;
        };
        self.locals
            .get(name)
            .filter(|s| s.ty == VTy::Value)
            .cloned()
    }

    /// `get(coll, key)` — 리스트 인덱스/맵 키/문자열 문자 조회.
    /// 태그별 디스패치는 co:get이 수행한다.
    fn emit_builtin_get(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if !self.builtin_arity("get", compiled, 2)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.emit_rt_call("co:get", VTy::Value, "ptr", &compiled[..2])
    }

    /// `contains(coll, key)` — 리스트 원소/문자열 부분문자열·문자/맵 키.
    fn emit_builtin_contains(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if !self.builtin_arity("contains", compiled, 2)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.emit_rt_call("co:contains", VTy::Value, "ptr", &compiled[..2])
    }

    /// `coll.contains(x)` 메서드형 — 인터프리터 lookup_method 규약.
    /// 문자열/맵 수신자는 needle을 display 문자열로 정규화해
    /// `"abc".contains(5)`→false, `{"5":1}.contains(5)`→true가 되고,
    /// 리스트 수신자는 원시 값 동등 비교를 유지한다. 수신자 태그로 선택.
    fn emit_builtin_contains_method(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        // 메서드 호출 최소 인자 규약 — 여분 인자 무시.
        if compiled.len() < 2 {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let c = self.coerce(compiled[0].clone(), VTy::Value)?;
        let k_raw = self.coerce(compiled[1].clone(), VTy::Value)?;
        let tg = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 0, i32 0",
            tg, c.reg
        ));
        let tag = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", tag, tg));
        let is4 = self.fresh();
        self.emit(format!("  {} = icmp eq i64 {}, 4", is4, tag));
        let is6 = self.fresh();
        self.emit(format!("  {} = icmp eq i64 {}, 6", is6, tag));
        let cond = self.fresh();
        self.emit(format!("  {} = or i1 {}, {}", cond, is4, is6));
        // display 정규화 needle — emit_builtin_str이 임의 타입을
        // display_str로 문자열화해 박스한다(문자열 수신자도 substring
        // 검색에 그대로 사용 가능).
        let k_disp = self.emit_builtin_str(&[compiled[1].clone()])?;
        let k_sel = self.fresh();
        self.emit(format!(
            "  {} = select i1 {}, ptr {}, ptr {}",
            k_sel, cond, k_disp.reg, k_raw.reg
        ));
        let two = vec![
            IrValue::new(VTy::Value, c.reg.clone()),
            IrValue::new(VTy::Value, k_sel),
        ];
        self.emit_rt_call("co:contains", VTy::Value, "ptr", &two)
    }

    /// `m.has(k)` — 맵 전용. 수신자 태그가 6(맵)이 아니면 명시 오류
    /// (인터프리터/VM의 "no method `has`"에 대응). 맵이면 co:contains의
    /// 맵 분기(키 정규화 + co:map_has)로 위임한다.
    fn emit_builtin_has(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        // 메서드 호출 최소 인자 규약 — 여분 인자 무시.
        if compiled.len() < 2 {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let c = self.coerce(compiled[0].clone(), VTy::Value)?;
        let k = self.coerce(compiled[1].clone(), VTy::Value)?;
        let tg = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 0, i32 0",
            tg, c.reg
        ));
        let tag = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", tag, tg));
        let is_map = self.fresh();
        self.emit(format!("  {} = icmp eq i64 {}, 6", is_map, tag));
        let ok_l = self.fresh_label("has.ok");
        let bad_l = self.fresh_label("has.bad");
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            is_map, ok_l, bad_l
        ));
        self.start_block(bad_l);
        self.emit("  call void @\"co:raise\"(ptr @\"co:rt.msg.hasmap\")".to_string());
        self.emit_raise_divert();
        self.start_block(ok_l);
        self.emit_rt_call("co:contains", VTy::Value, "ptr", &[c, k])
    }

    /// `input()` — stdin 한 줄을 문자열로 읽는다(인터프리터 builtin_input과
    /// 동일: 개행/EOF까지, 끝의 \r 하나 제거). 프롬프트 인자는 인터프리터
    /// 규약상 허용하지 않는다(0-arity).
    fn emit_builtin_input(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if !compiled.is_empty() {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let r = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:input\"()", r));
        Ok(IrValue::new(VTy::Value, r))
    }

    /// 파일 IO 빌트인 — read_file/write_file/file_exists. 인자는 모두
    /// 문자열이라 co:req_str로 ptr을 얻고, 결과는 Value 박스/스칼라로
    /// 돌려준다. 런타임 오류는 co:file_* 내부의 co:raise가 처리한다
    /// (wasm은 미지원 raise 스텁).
    fn emit_builtin_fileio(&mut self, canon: &str, compiled: &[IrValue]) -> Result<IrValue> {
        let need = match canon {
            "current_dir" => 0,
            "write_file" | "append_file" | "write_lines" | "copy_file" | "rename_file"
            | "path_join" => 2,
            _ => 1,
        };
        if compiled.len() != need {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let mut strs = Vec::new();
        for (i, a) in compiled.iter().enumerate() {
            let v = self.coerce(a.clone(), VTy::Value)?;
            // write_lines의 두 번째 인자는 문자열이 아니라 리스트
            // 박스 — req_str를 거치지 않고 Value로 그대로 넘긴다.
            if canon == "write_lines" && i == 1 {
                strs.push(v.reg);
                continue;
            }
            let p = self.fresh();
            self.emit(format!("  {} = call ptr @\"co:req_str\"(ptr {})", p, v.reg));
            strs.push(p);
        }
        match canon {
            "read_file" => {
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:file_read\"(ptr {})",
                    r, strs[0]
                ));
                self.emit_exc_check();
                let b = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:box_str\"(ptr {})", b, r));
                Ok(IrValue::new(VTy::Value, b))
            }
            "write_file" => {
                self.emit(format!(
                    "  call i64 @\"co:file_write\"(ptr {}, ptr {})",
                    strs[0], strs[1]
                ));
                self.emit_exc_check();
                let u = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:unit_box\"()", u));
                Ok(IrValue::new(VTy::Value, u))
            }
            "file_exists" => {
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call i64 @\"co:file_exists\"(ptr {})",
                    r, strs[0]
                ));
                let nz = self.fresh();
                self.emit(format!("  {} = icmp ne i64 {}, 0", nz, r));
                let b = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:box_bool\"(i1 {})", b, nz));
                Ok(IrValue::new(VTy::Value, b))
            }
            "append_file" => {
                self.emit(format!(
                    "  call i64 @\"co:file_append\"(ptr {}, ptr {})",
                    strs[0], strs[1]
                ));
                self.emit_exc_check();
                let u = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:unit_box\"()", u));
                Ok(IrValue::new(VTy::Value, u))
            }
            "remove_file" => {
                self.emit(format!("  call i64 @\"co:file_remove\"(ptr {})", strs[0]));
                self.emit_exc_check();
                let u = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:unit_box\"()", u));
                Ok(IrValue::new(VTy::Value, u))
            }
            "file_size" => {
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call i64 @\"co:file_size\"(ptr {})",
                    r, strs[0]
                ));
                self.emit_exc_check();
                let b = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:box_i64\"(i64 {})", b, r));
                Ok(IrValue::new(VTy::Value, b))
            }
            // 파일 IO 3차 — read_lines는 이미 박스된 리스트를 반환,
            // write_lines/copy_file은 Unit, is_dir/is_file은 Bool.
            "read_lines" => {
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:file_read_lines\"(ptr {})",
                    r, strs[0]
                ));
                self.emit_exc_check();
                Ok(IrValue::new(VTy::Value, r))
            }
            "write_lines" => {
                self.emit(format!(
                    "  call i64 @\"co:file_write_lines\"(ptr {}, ptr {})",
                    strs[0], strs[1]
                ));
                self.emit_exc_check();
                let u = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:unit_box\"()", u));
                Ok(IrValue::new(VTy::Value, u))
            }
            "copy_file" => {
                self.emit(format!(
                    "  call i64 @\"co:file_copy\"(ptr {}, ptr {})",
                    strs[0], strs[1]
                ));
                self.emit_exc_check();
                let u = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:unit_box\"()", u));
                Ok(IrValue::new(VTy::Value, u))
            }
            "is_dir" | "is_file" => {
                let fname = if canon == "is_dir" {
                    "co:file_is_dir"
                } else {
                    "co:file_is_file"
                };
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call i64 @\"{}\"(ptr {})",
                    r, fname, strs[0]
                ));
                let nz = self.fresh();
                self.emit(format!("  {} = icmp ne i64 {}, 0", nz, r));
                let b = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:box_bool\"(i1 {})", b, nz));
                Ok(IrValue::new(VTy::Value, b))
            }
            // 파일 IO 4차 — list_dir은 이미 박스된 리스트, 나머지는 Unit.
            "list_dir" => {
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:file_list_dir\"(ptr {})",
                    r, strs[0]
                ));
                self.emit_exc_check();
                Ok(IrValue::new(VTy::Value, r))
            }
            "make_dir" | "remove_dir" | "rename_file" => {
                let fname = match canon {
                    "make_dir" => "co:file_make_dir",
                    "remove_dir" => "co:file_remove_dir",
                    _ => "co:file_rename",
                };
                if canon == "rename_file" {
                    self.emit(format!(
                        "  call i64 @\"{}\"(ptr {}, ptr {})",
                        fname, strs[0], strs[1]
                    ));
                } else {
                    self.emit(format!("  call i64 @\"{}\"(ptr {})", fname, strs[0]));
                }
                self.emit_exc_check();
                let u = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:unit_box\"()", u));
                Ok(IrValue::new(VTy::Value, u))
            }
            // 파일 확장 5차 — current_dir/path_join/base_name/dir_name은
            // 문자열, is_link는 Bool.
            "current_dir" | "path_join" | "base_name" | "dir_name" => {
                let fname = match canon {
                    "current_dir" => "co:file_current_dir",
                    "path_join" => "co:file_path_join",
                    "base_name" => "co:file_base_name",
                    _ => "co:file_dir_name",
                };
                let r = self.fresh();
                if canon == "current_dir" {
                    self.emit(format!("  {} = call ptr @\"{}\"()", r, fname));
                } else if canon == "path_join" {
                    self.emit(format!(
                        "  {} = call ptr @\"{}\"(ptr {}, ptr {})",
                        r, fname, strs[0], strs[1]
                    ));
                } else {
                    self.emit(format!(
                        "  {} = call ptr @\"{}\"(ptr {})",
                        r, fname, strs[0]
                    ));
                }
                self.emit_exc_check();
                let b = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:box_str\"(ptr {})", b, r));
                Ok(IrValue::new(VTy::Value, b))
            }
            "is_link" => {
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call i64 @\"co:file_is_link\"(ptr {})",
                    r, strs[0]
                ));
                let nz = self.fresh();
                self.emit(format!("  {} = icmp ne i64 {}, 0", nz, r));
                let b = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:box_bool\"(i1 {})", b, nz));
                Ok(IrValue::new(VTy::Value, b))
            }
            _ => unreachable!(),
        }
    }

    /// `xs.first()`/`xs.last()` — 리스트(태그5) 전용. 다른 타입은
    /// 인터프리터/VM의 "메서드 없음"에 대응하는 명시 오류.
    fn emit_builtin_first_last(&mut self, name: &str, compiled: &[IrValue]) -> Result<IrValue> {
        if compiled.is_empty() {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let c = self.coerce(compiled[0].clone(), VTy::Value)?;
        let tg = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 0, i32 0",
            tg, c.reg
        ));
        let tag = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", tag, tg));
        let is_list = self.fresh();
        self.emit(format!("  {} = icmp eq i64 {}, 5", is_list, tag));
        let ok_l = self.fresh_label("fl.ok");
        let bad_l = self.fresh_label("fl.bad");
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            is_list, ok_l, bad_l
        ));
        self.start_block(bad_l);
        self.emit("  call void @\"co:raise\"(ptr @\"co:rt.msg.firstlast\")".to_string());
        self.emit_raise_divert();
        self.start_block(ok_l);
        let idx = if name == "first" { "0" } else { "-1" };
        let two = vec![c, IrValue::new(VTy::I64, idx)];
        self.emit_builtin_get(&two)
    }

    /// `s.to_string()` — 문자열(태그4) 전용 항등 메서드. 인터프리터/VM의
    /// Str.to_string과 동일하게 인자를 무시하고 수신자 박스를 그대로
    /// 반환한다. 비문자열 수신자는 런타임 오류.
    fn emit_str_to_string(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if compiled.is_empty() {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let c = self.coerce(compiled[0].clone(), VTy::Value)?;
        let tg = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 0, i32 0",
            tg, c.reg
        ));
        let tag = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", tag, tg));
        let is_str = self.fresh();
        self.emit(format!("  {} = icmp eq i64 {}, 4", is_str, tag));
        let ok_l = self.fresh_label("tostr.ok");
        let bad_l = self.fresh_label("tostr.bad");
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            is_str, ok_l, bad_l
        ));
        self.start_block(bad_l);
        self.emit("  call void @\"co:raise\"(ptr @\"co:rt.msg.tostr\")");
        self.emit_raise_divert();
        self.start_block(ok_l);
        Ok(IrValue::new(VTy::Value, c.reg))
    }

    /// `reverse(x)` — 문자열이면 UTF-8 문자 단위로, 리스트면 원소 순서를
    /// 뒤집는다. 런타임 태그로 경로를 선택한다(박스 문자열도 지원).
    fn emit_builtin_reverse(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if !self.builtin_arity("reverse", compiled, 1)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        // 태그 검사: 4=문자열 → str_reverse, 5=리스트 → list_reverse.
        let tg = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 0, i32 0",
            tg, v.reg
        ));
        let tag = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", tag, tg));
        let is4 = self.fresh();
        self.emit(format!("  {} = icmp eq i64 {}, 4", is4, tag));
        let str_l = self.fresh_label("rev.str");
        let rest_l = self.fresh_label("rev.rest");
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            is4, str_l, rest_l
        ));

        // 문자열 경로 — 페이로드 포인터를 꺼내 str_reverse 후 box_str.
        self.start_block(str_l);
        let sp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 0, i32 2",
            sp, v.reg
        ));
        let s = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", s, sp));
        let buf = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:str_reverse\"(ptr {})",
            buf, s
        ));
        let boxed = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:box_str\"(ptr {})",
            boxed, buf
        ));
        let end_l = self.fresh_label("rev.end");
        let cur = self.current().label.clone();
        if !self.terminated() {
            self.emit_term(format!("  br label %{}", end_l));
        }

        // 리스트 경로 — 나머지 태그는 list_reverse가 검증한다.
        self.start_block(rest_l);
        let lv = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:list_reverse\"(ptr {})",
            lv, v.reg
        ));
        let cur2 = self.current().label.clone();
        if !self.terminated() {
            self.emit_term(format!("  br label %{}", end_l));
        }

        self.start_block(end_l);
        let r = self.fresh();
        self.emit(format!(
            "  {} = phi ptr [ {}, %{} ], [ {}, %{} ]",
            r, boxed, cur, lv, cur2
        ));
        Ok(IrValue::new(VTy::Value, r))
    }

    /// `xs.reverse()` 메서드형 — 리스트 전용. 함수형 `reverse(s)`는
    /// 문자열도 받지만 인터프리터/VM의 메서드 테이블은 리스트만
    /// 허용하므로 문자열 수신자는 co:list_reverse의 태그 검사가
    /// 명시 오류로 처리한다.
    fn emit_builtin_reverse_method(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        // 메서드 호출 최소 인자 규약 — 여분 인자 무시.
        if compiled.is_empty() {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        self.emit_rt_call("co:list_reverse", VTy::Value, "ptr", &compiled[..1])
    }

    /// `split(s, sep)` — 문자열을 구분자로 나눈 리스트. 두 인자 모두
    /// 원시 문자열 포인터로 푼다(박스 문자열의 페이로드 추출 포함).
    /// `method` — 메서드 호출(`s.split(sep, ...)`)은 인터프리터/VM처럼
    /// 여분 인자를 무시하는 최소 인자 규약, 함수형은 정확히 2인자.
    fn emit_builtin_split(&mut self, compiled: &[IrValue], method: bool) -> Result<IrValue> {
        let arity_ok = if method {
            compiled.len() >= 2
        } else {
            compiled.len() == 2
        };
        if !arity_ok {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let s = self.coerce(compiled[0].clone(), VTy::Ptr)?;
        let sep = self.coerce(compiled[1].clone(), VTy::Ptr)?;
        let r = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:split_str\"(ptr {}, ptr {})",
            r, s.reg, sep.reg
        ));
        Ok(IrValue::new(VTy::Value, r))
    }

    /// `sort(list)` — 동질 원소 리스트의 정렬 사본(원본 불변).
    /// 혼합 타입은 co:list_sort_mode가 명시 오류로 보고한다.
    /// `sort(list, cmp)` — 사용자 비교자 기반 안정 정렬(반환 부호).
    /// `ignore_extra` — 메서드 호출(`xs.sort(cmps...)`)은 인터프리터/VM처럼
    /// 3번째 이후 인자를 무시한다. 함수형 `sort(list, extra)`은 정확히 2인자.
    fn emit_builtin_sort(&mut self, compiled: &[IrValue], ignore_extra: bool) -> Result<IrValue> {
        if compiled.is_empty() || (!ignore_extra && compiled.len() > 2) {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        if compiled.len() == 2 {
            return self.emit_builtin_sort_cmp(compiled);
        }
        self.emit_rt_call("co:list_sort", VTy::Value, "ptr", &compiled[..1])
    }

    /// `sort(list, cmp)` — hof_prologue로 콜백 arity 2를 검증하고
    /// co:list_sort_cmp가 박스 ptr 채널로 안정 삽입 정렬을 수행한다.
    fn emit_builtin_sort_cmp(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        let (_, _, obj, fp) = self.hof_prologue(&compiled[0], &compiled[1], 2)?;
        let r = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:list_sort_cmp\"(ptr {}, ptr {}, ptr {})",
            r, v.reg, obj, fp
        ));
        self.emit_exc_check();
        Ok(IrValue::new(VTy::Value, r))
    }

    /// `int(v)`/`float(v)`/`char(v)` — 태그 디스패치 변환.
    /// 파서는 co:parse_i64/parse_f64, fptosi는 포화 클램프.
    fn emit_builtin_convert(&mut self, compiled: &[IrValue], which: &str) -> Result<IrValue> {
        if !self.builtin_arity(which, compiled, 1)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        let r = self.fresh();
        match which {
            "int" => {
                self.emit(format!("  {} = call i64 @\"co:to_int\"(ptr {})", r, v.reg));
                Ok(IrValue::new(VTy::I64, r))
            }
            "float" => {
                self.emit(format!(
                    "  {} = call double @\"co:to_float\"(ptr {})",
                    r, v.reg
                ));
                Ok(IrValue::new(VTy::F64, r))
            }
            _ => {
                self.emit(format!("  {} = call i32 @\"co:to_char\"(ptr {})", r, v.reg));
                Ok(IrValue::new(VTy::I32, r))
            }
        }
    }

    /// `str(v)` — 임의 값을 인터프리터 display 형식 문자열로.
    /// co:display_str가 재귀적으로 조립하고 box_str로 감싼다.
    fn emit_builtin_str(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if !self.builtin_arity("str", compiled, 1)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        let s = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:display_str\"(ptr {})",
            s, v.reg
        ));
        let b = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:box_str\"(ptr {})", b, s));
        Ok(IrValue::new(VTy::Value, b))
    }

    /// `join(list, sep)` — 원소 display + 구분자 연결 문자열.
    fn emit_builtin_join(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if !self.builtin_arity("join", compiled, 2)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        let sep = self.coerce(compiled[1].clone(), VTy::Value)?;
        let s = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:join_list\"(ptr {}, ptr {})",
            s, v.reg, sep.reg
        ));
        // join_list는 이미 box_str된 값을 반환한다 — 재박스 금지.
        Ok(IrValue::new(VTy::Value, s))
    }

    /// `xs.join(sep)` 메서드형 — sep을 str()로 정규화한 뒤
    /// co:join_list에 전달한다(interp `sep.display_in`, VM
    /// `arg1_display`와 동일 규약 — 함수형 join과 달리 비문자열
    /// 구분자를 허용한다).
    fn emit_builtin_join_method(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        // 메서드 호출 최소 인자 규약 — 여분 인자 무시.
        if compiled.len() < 2 {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        let sep_str = self.emit_builtin_str(&[compiled[1].clone()])?;
        let sep = self.coerce(sep_str, VTy::Value)?;
        let s = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:join_list\"(ptr {}, ptr {})",
            s, v.reg, sep.reg
        ));
        Ok(IrValue::new(VTy::Value, s))
    }

    /// `assert(cond)` — falsy면 "assertion failed: <display>"로 co:die.
    /// 인터프리터 builtin_assert / VM Builtin::Assert와 동일 의미론.
    /// 성공 시 unit 프록시(빈 튜플 박스)를 반환한다.
    fn emit_builtin_assert(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if !self.builtin_arity("assert", compiled, 1)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        let cond = compiled[0].clone();
        let t = self.emit_to_i1(cond.clone())?;
        let ok_l = self.fresh_label("assert.ok");
        let bad_l = self.fresh_label("assert.bad");
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            t.reg, ok_l, bad_l
        ));

        self.start_block(bad_l);
        self.uses_rt = true;
        let bv = self.coerce(cond.clone(), VTy::Value)?;
        let ds = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:display_str\"(ptr {})",
            ds, bv.reg
        ));
        let prefix = self.intern_str("assertion failed: ");
        let plen = "assertion failed: ".len() + 1;
        let gp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr inbounds [{} x i8], ptr {}, i64 0, i64 0",
            gp, plen, prefix
        ));
        let msg = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:str_concat\"(ptr {}, ptr {})",
            msg, gp, ds
        ));
        // assert 실패는 인터프리터/VM처럼 catch 가능한 예외 —
        // 문자열 메시지를 박스해 co:exc_value에 넣고 현재 핸들러
        // (없으면 bail 전파)로 점프한다. co:die 직행은 try/catch가
        // 잡지 못해 백엔드 간 발산이었다.
        self.uses_try = true;
        let sbox = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:box_str\"(ptr {})",
            sbox, msg
        ));
        self.emit(format!("  store ptr {}, ptr @\"co:exc_value\"", sbox));
        self.emit("  store i64 2, ptr @\"co:exc_thrown\"");
        if let Some(h) = self.try_handlers.last().cloned() {
            self.emit_term(format!("  br label %{}", h));
        } else {
            self.ensure_bail();
            self.emit_term(format!(
                "  br label %{}",
                self.fn_bail.clone().expect("set above")
            ));
        }

        self.start_block(ok_l);
        // unit 프록시 — emit_value_block의 빈 튜플 표현과 동일.
        let h = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:list_new\"(i64 0)", h));
        let out = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:wrap_tuple\"(ptr {})",
            out, h
        ));
        Ok(IrValue::new(VTy::Value, out))
    }

    /// `map`/`filter`/`reduce` — 리스트 + 콜백(클로저 i64 핸들) 고차
    /// 빌트인. 콜백은 { magic, fn ptr, captures } 객체의 fn ptr을
    /// `call i64 %fp(ptr %obj, i64 args...)` 규약으로 반복 호출한다.
    /// 원소는 스칼라 i64 채널만 지원(비스칼라는 unbox_i64 명시 오류).
    fn emit_builtin_hof(&mut self, fname: &str, compiled: &[IrValue]) -> Result<IrValue> {
        let want = if fname == "reduce" { 3 } else { 2 };
        if !self.builtin_arity(fname, compiled, want)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        let cb_arity = if fname == "reduce" { 2 } else { 1 };
        let (len, elems, obj, fp) = self.hof_prologue(&compiled[0], &compiled[1], cb_arity)?;
        match fname {
            "map" => self.emit_hof_map(len, elems, obj, fp),
            "filter" => self.emit_hof_filter(len, elems, obj, fp),
            _ => self.emit_hof_reduce(len, elems, obj, fp, compiled),
        }
    }

    /// 컬렉션 확장 빌트인 — sum/product/flatten/enumerate/unique는
    /// co:coll_* 런타임 헬퍼(iter_collect 경유로 모든 iterable 수용),
    /// any/all은 술어 호출이 필요해 emit_builtin_anyall 인라인 루프.
    /// 인터프리터 eval.rs의 builtin_* 분기와 동일 의미론.
    fn emit_builtin_coll(&mut self, fname: &str, compiled: &[IrValue]) -> Result<IrValue> {
        let want = if fname == "scan" {
            3
        } else if fname == "concat" || fname == "remove_at" {
            // 컬렉션 배치2 — 2인자.
            2
        } else if fname == "mean" {
            1
        } else if matches!(
            fname,
            "any"
                | "all"
                | "zip"
                | "take"
                | "drop"
                | "chunk"
                | "flat_map"
                | "take_while"
                | "drop_while"
                | "intersect"
                | "union"
                | "difference"
                | "intersperse"
                | "find_index"
                | "count_if"
                | "min_by"
                | "max_by"
                | "sort_by"
                | "detect"
                | "windows"
                | "rotate"
                | "group_by"
                | "partition_if"
                | "chunks_exact"
        ) {
            2
        } else {
            1
        };
        if !self.builtin_arity(fname, compiled, want)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        if matches!(fname, "any" | "all") {
            return self.emit_builtin_anyall(fname, compiled);
        }
        // 컬렉션 3차 — flat_map/take_while/drop_while은 콜백 루프가
        // 필요해 전용 emitter, intersect/union/difference는 런타임
        // 헬퍼 co:coll_setop(mode 0/1/2)이 깊은 동등으로 처리한다.
        if matches!(
            fname,
            "flat_map"
                | "take_while"
                | "drop_while"
                | "find_index"
                | "count_if"
                | "min_by"
                | "max_by"
                | "sort_by"
                | "detect"
                | "group_by"
                | "partition_if"
        ) {
            return self.emit_builtin_coll_hof(fname, compiled);
        }
        // 컬렉션 5차 — scan(xs, f, init)은 3인자 HOF(콜백 arity 2),
        // windows/rotate는 두 번째 인자가 개수(i64), minimum/maximum는
        // 1인자. 모두 iterable 정규화 후 런타임 헬퍼/전용 루프로 처리.
        if fname == "scan" {
            let v = self.coerce(compiled[0].clone(), VTy::Value)?;
            let h = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:iter_collect\"(ptr {})",
                h, v.reg
            ));
            self.emit_exc_check();
            let wb = self.fresh();
            self.emit(format!("  {} = call ptr @\"co:wrap_list\"(ptr {})", wb, h));
            let list_iv = IrValue::new(VTy::Value, wb);
            let (len, elems, obj, fp) = self.hof_prologue(&list_iv, &compiled[1], 2)?;
            return self.emit_coll_scan(len, elems, obj, fp, &compiled[2]);
        }
        if matches!(
            fname,
            "windows" | "rotate" | "minimum" | "maximum" | "chunks_exact"
        ) {
            let v = self.coerce(compiled[0].clone(), VTy::Value)?;
            let h = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:iter_collect\"(ptr {})",
                h, v.reg
            ));
            self.emit_exc_check();
            let wb = self.fresh();
            self.emit(format!("  {} = call ptr @\"co:wrap_list\"(ptr {})", wb, h));
            let r = self.fresh();
            match fname {
                "windows" | "rotate" | "chunks_exact" => {
                    let nv = self.coerce(compiled[1].clone(), VTy::Value)?;
                    let n = self.fresh();
                    self.emit(format!(
                        "  {} = call i64 @\"co:to_int_strict\"(ptr {})",
                        n, nv.reg
                    ));
                    let helper = match fname {
                        "windows" => "co:coll_windows",
                        "chunks_exact" => "co:coll_chunks_exact",
                        _ => "co:coll_rotate",
                    };
                    self.emit(format!(
                        "  {} = call ptr @\"{}\"(ptr {}, i64 {})",
                        r, helper, wb, n
                    ));
                }
                _ => {
                    let wantmax = if fname == "maximum" { 1 } else { 0 };
                    self.emit(format!(
                        "  {} = call ptr @\"co:list_extreme_self\"(ptr {}, i64 {})",
                        r, wb, wantmax
                    ));
                }
            }
            self.emit_exc_check();
            return Ok(IrValue::new(VTy::Value, r));
        }
        // 컬렉션 4차 — intersperse는 순수 런타임 헬퍼. iterable 정규화는
        // coll_hof와 동일(iter_collect → wrap_list) 후 태그5 박스를 넘긴다.
        if fname == "intersperse" {
            let v = self.coerce(compiled[0].clone(), VTy::Value)?;
            let h = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:iter_collect\"(ptr {})",
                h, v.reg
            ));
            self.emit_exc_check();
            let wb = self.fresh();
            self.emit(format!("  {} = call ptr @\"co:wrap_list\"(ptr {})", wb, h));
            let sep = self.coerce(compiled[1].clone(), VTy::Value)?;
            let r = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:list_intersperse\"(ptr {}, ptr {})",
                r, wb, sep.reg
            ));
            self.emit_exc_check();
            return Ok(IrValue::new(VTy::Value, r));
        }
        if matches!(fname, "intersect" | "union" | "difference") {
            let va = self.coerce(compiled[0].clone(), VTy::Value)?;
            let vb = self.coerce(compiled[1].clone(), VTy::Value)?;
            let mode = match fname {
                "intersect" => "0",
                "union" => "1",
                _ => "2",
            };
            let r = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:coll_setop\"(ptr {}, ptr {}, i64 {})",
                r, va.reg, vb.reg, mode
            ));
            self.emit_exc_check();
            return Ok(IrValue::new(VTy::Value, r));
        }
        // 컬렉션 2차 — zip은 두 iterable, take/drop/chunk는 두 번째
        // 인자가 개수(i64, to_int_strict 도메인 — 문자열 거부).
        if matches!(fname, "zip" | "take" | "drop" | "chunk") {
            let va = self.coerce(compiled[0].clone(), VTy::Value)?;
            let vb = self.coerce(compiled[1].clone(), VTy::Value)?;
            let r = self.fresh();
            match fname {
                "zip" => {
                    self.emit(format!(
                        "  {} = call ptr @\"co:coll_zip\"(ptr {}, ptr {})",
                        r, va.reg, vb.reg
                    ));
                }
                "take" | "drop" => {
                    let n = self.fresh();
                    self.emit(format!(
                        "  {} = call i64 @\"co:to_int_strict\"(ptr {})",
                        n, vb.reg
                    ));
                    self.emit(format!(
                        "  {} = call ptr @\"co:coll_take_drop\"(ptr {}, i64 {}, i64 {})",
                        r,
                        va.reg,
                        n,
                        if fname == "take" { 1 } else { 0 }
                    ));
                }
                _ => {
                    let n = self.fresh();
                    self.emit(format!(
                        "  {} = call i64 @\"co:to_int_strict\"(ptr {})",
                        n, vb.reg
                    ));
                    self.emit(format!(
                        "  {} = call ptr @\"co:coll_chunk\"(ptr {}, i64 {})",
                        r, va.reg, n
                    ));
                }
            }
            self.emit_exc_check();
            return Ok(IrValue::new(VTy::Value, r));
        }
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        // 컬렉션 배치2 — concat(2인자)/mean/remove_at(2인자) 전용 런타임 헬퍼.
        if matches!(fname, "concat" | "remove_at") {
            let vb = self.coerce(compiled[1].clone(), VTy::Value)?;
            let r = self.fresh();
            if fname == "concat" {
                self.emit(format!(
                    "  {} = call ptr @\"co:coll_concat\"(ptr {}, ptr {})",
                    r, v.reg, vb.reg
                ));
            } else {
                let n = self.fresh();
                self.emit(format!(
                    "  {} = call i64 @\"co:to_int_strict\"(ptr {})",
                    n, vb.reg
                ));
                self.emit(format!(
                    "  {} = call ptr @\"co:coll_remove_at\"(ptr {}, i64 {})",
                    r, v.reg, n
                ));
            }
            self.emit_exc_check();
            return Ok(IrValue::new(VTy::Value, r));
        }
        if fname == "mean" {
            let r = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:coll_mean\"(ptr {})",
                r, v.reg
            ));
            self.emit_exc_check();
            return Ok(IrValue::new(VTy::Value, r));
        }
        let r = self.fresh();
        match fname {
            "sum" | "product" => {
                self.emit(format!(
                    "  {} = call ptr @\"co:coll_sumprod\"(ptr {}, i64 {})",
                    r,
                    v.reg,
                    if fname == "product" { 1 } else { 0 }
                ));
            }
            "flatten" => {
                self.emit(format!(
                    "  {} = call ptr @\"co:coll_flatten\"(ptr {})",
                    r, v.reg
                ));
            }
            "enumerate" => {
                self.emit(format!(
                    "  {} = call ptr @\"co:coll_enumerate\"(ptr {})",
                    r, v.reg
                ));
            }
            _ => {
                self.emit(format!(
                    "  {} = call ptr @\"co:coll_unique\"(ptr {})",
                    r, v.reg
                ));
            }
        }
        self.emit_exc_check();
        Ok(IrValue::new(VTy::Value, r))
    }

    /// 맵 유틸 — items(1)/get_or(3)/merge(2). co:map_* 런타임 헬퍼.
    /// 수학 배치3 — random()/randint(n). xorshift64* 런타임 헬퍼 호출.
    /// interp builtin arity 정확 일치 규약과 동일.
    fn emit_builtin_random(&mut self, fname: &str, compiled: &[IrValue]) -> Result<IrValue> {
        self.uses_rt = true;
        if fname == "random" {
            if !compiled.is_empty() {
                return Ok(self.emit_type_error("wrong argument count"));
            }
            let r = self.fresh();
            self.emit(format!("  {} = call ptr @\"co:random\"()", r));
            self.emit_exc_check();
            return Ok(IrValue::new(VTy::Value, r));
        }
        // randint — 1인자, 양의 정수 바운드(to_int_strict 도메인).
        if compiled.len() != 1 {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        let n = self.fresh();
        self.emit(format!(
            "  {} = call i64 @\"co:to_int_strict\"(ptr {})",
            n, v.reg
        ));
        let r = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:randint\"(i64 {})", r, n));
        self.emit_exc_check();
        Ok(IrValue::new(VTy::Value, r))
    }

    fn emit_builtin_maputil(&mut self, canon: &str, compiled: &[IrValue]) -> Result<IrValue> {
        let want = match canon {
            "get_or" => 3,
            "merge" => 2,
            _ => 1,
        };
        if !self.builtin_arity(canon, compiled, want)? {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let r = self.fresh();
        match canon {
            "items" => {
                let v = self.coerce(compiled[0].clone(), VTy::Value)?;
                self.emit(format!(
                    "  {} = call ptr @\"co:map_items\"(ptr {})",
                    r, v.reg
                ));
            }
            "get_or" => {
                let v = self.coerce(compiled[0].clone(), VTy::Value)?;
                let k = self.coerce(compiled[1].clone(), VTy::Value)?;
                let d = self.coerce(compiled[2].clone(), VTy::Value)?;
                self.emit(format!(
                    "  {} = call ptr @\"co:map_get_or\"(ptr {}, ptr {}, ptr {})",
                    r, v.reg, k.reg, d.reg
                ));
            }
            _ => {
                let v1 = self.coerce(compiled[0].clone(), VTy::Value)?;
                let v2 = self.coerce(compiled[1].clone(), VTy::Value)?;
                self.emit(format!(
                    "  {} = call ptr @\"co:map_merge\"(ptr {}, ptr {})",
                    r, v1.reg, v2.reg
                ));
            }
        }
        self.emit_exc_check();
        Ok(IrValue::new(VTy::Value, r))
    }

    /// any/all(xs, pred) — iterable을 co:iter_collect로 리스트화한 뒤
    /// 술어를 원소당 최대 1회 호출하며 truthy 조기 종료한다.
    /// 빈 리스트: any=false, all=true. 결과는 bool 박스.
    fn emit_builtin_anyall(&mut self, fname: &str, compiled: &[IrValue]) -> Result<IrValue> {
        let want_any = fname == "any";
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        // iterable → 리스트 헤더 → 태그5 박스로 정규화해 hof_prologue의
        // 기존 검증(리스트 태그·콜백 magic·arity)을 재사용한다.
        let h = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:iter_collect\"(ptr {})",
            h, v.reg
        ));
        self.emit_exc_check();
        let wb = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:wrap_list\"(ptr {})", wb, h));
        let list_iv = IrValue::new(VTy::Value, wb);
        let (len, elems, obj, fp) = self.hof_prologue(&list_iv, &compiled[1], 1)?;

        let loop_l = self.fresh_label("anyall.loop");
        let body_l = self.fresh_label("anyall.body");
        let hit_l = self.fresh_label("anyall.hit");
        let step_l = self.fresh_label("anyall.step");
        let fin_l = self.fresh_label("anyall.fin");
        let merge_l = self.fresh_label("anyall.merge");
        let prev = self.current().label.clone();
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(loop_l.clone());
        let i = self.fresh();
        let i2 = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            i, prev, i2, step_l
        ));
        let done = self.fresh();
        self.emit(format!("  {} = icmp sge i64 {}, {}", done, i, len));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            done, fin_l, body_l
        ));

        self.start_block(body_l);
        let slot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            slot, elems, i
        ));
        let res = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}(ptr {}, ptr {})",
            res, fp, obj, slot
        ));
        self.emit_exc_check();
        let bp = self.fresh();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", bp, res));
        let truthy = self.fresh();
        self.emit(format!("  {} = call i1 @\"co:truthy\"(ptr {})", truthy, bp));
        // any는 truthy에서, all은 falsy에서 조기 종료 —
        // 둘 다 "truthy == want_any" 조건으로 통일된다.
        let hit = self.fresh();
        self.emit(format!("  {} = icmp eq i1 {}, {}", hit, truthy, want_any));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            hit, hit_l, step_l
        ));

        self.start_block(hit_l.clone());
        self.emit_term(format!("  br label %{}", merge_l));

        self.start_block(step_l);
        self.emit(format!("  {} = add i64 {}, 1", i2, i));
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(fin_l.clone());
        self.emit_term(format!("  br label %{}", merge_l));

        self.start_block(merge_l);
        // hit 도달 시 want_any, 끝까지 미발견 시 !want_any.
        let rv = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ {}, %{} ], [ {}, %{} ]",
            rv,
            if want_any { 0 } else { 1 },
            fin_l,
            if want_any { 1 } else { 0 },
            hit_l
        ));
        let b1 = self.fresh();
        self.emit(format!("  {} = trunc i64 {} to i1", b1, rv));
        let boxed = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:box_bool\"(i1 {})",
            boxed, b1
        ));
        Ok(IrValue::new(VTy::Value, boxed))
    }

    /// HOF 공통 프롤로그 — 리스트 인자 태그5 검증 + 헤더/길이/원소 배열
    /// 추출 + 콜백 클로저 magic 검증 + fn ptr 로드를 수행하고
    /// (len, elems, obj, fp) 레지스터명을 반환한다. map/filter/reduce와
    /// `xs.reduce(f)` 메서드 폴드가 공유한다.
    fn hof_prologue(
        &mut self,
        list_arg: &IrValue,
        cb_arg: &IrValue,
        want_arity: i64,
    ) -> Result<(String, String, String, String)> {
        self.uses_rt = true;

        // 리스트 인자 — 태그 5 검증 후 헤더/길이/원소 배열을 꺼낸다.
        let list = self.coerce(list_arg.clone(), VTy::Value)?;
        let tg = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 0, i32 0",
            tg, list.reg
        ));
        let tag = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", tag, tg));
        let is5 = self.fresh();
        self.emit(format!("  {} = icmp eq i64 {}, 5", is5, tag));
        let ok_l = self.fresh_label("hof.list");
        let bad_l = self.fresh_label("hof.badlist");
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            is5, ok_l, bad_l
        ));
        self.start_block(bad_l);
        self.emit("  call void @\"co:raise\"(ptr @\"co:rt.msg.hof\")");
        self.emit_raise_divert();
        self.start_block(ok_l);

        let hp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 0, i32 2",
            hp, list.reg
        ));
        let h = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", h, hp));
        let lenp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.list, ptr {}, i64 0, i32 0",
            lenp, h
        ));
        let len = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", len, lenp));
        let ep = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.list, ptr {}, i64 0, i32 1",
            ep, h
        ));
        let elems = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", elems, ep));

        // 콜백 검증 + fn ptr 로드(루프 밖 1회) — 핸들은 레지스트리
        // 인덱스. 범위 밖 i64는 lookup이 null을 반환해 명시 오류로
        // 끝난다(이전엔 `[1,2].map(5)`가 주소 5를 읽다 세그폴트였다).
        // 헤더는 { i64 magic, i64 arity, ptr fn }.
        //
        // 콜백은 먼저 Value 박스로 받아 태그를 본다 — 태그8(enum 생성자
        // 값, `let f = Some; xs.map(f)`)은 클로저 레지스트리에 없으므로
        // interp/VM call_value와 동일하게 callable로 취급해야 한다.
        // co:cshim.N shim 클로저({magic, arity, fnptr, ctor box})로
        // 정규화해 아래 공통 lookup 경로에 합류시킨다.
        let cbv = self.coerce(cb_arg.clone(), VTy::Value)?;
        let cbt = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 0, i32 0",
            cbt, cbv.reg
        ));
        let cbtag = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", cbtag, cbt));
        let is8 = self.fresh();
        self.emit(format!("  {} = icmp eq i64 {}, 8", is8, cbtag));
        let ctor_l = self.fresh_label("hof.ctor");
        let norm_l = self.fresh_label("hof.norm");
        let merge_l = self.fresh_label("hof.cbmerge");
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            is8, ctor_l, norm_l
        ));

        self.start_block(norm_l.clone());
        let cbn = self.coerce(cbv.clone(), VTy::I64)?;
        self.emit_term(format!("  br label %{}", merge_l));

        self.start_block(ctor_l.clone());
        let cbh_ctor = self.emit_ctor_shim_closure(want_arity, &cbv.reg);
        self.emit_term(format!("  br label %{}", merge_l));

        let norm_end = norm_l.clone();
        self.start_block(merge_l);
        let cb = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ {}, %{} ], [ {}, %{} ]",
            cb, cbn.reg, norm_end, cbh_ctor, ctor_l
        ));
        let obj = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:closure_lookup\"(i64 {})",
            obj, cb
        ));
        let cbnull = self.fresh();
        self.emit(format!("  {} = icmp eq ptr {}, null", cbnull, obj));
        let cbad_l = self.fresh_label("hof.notfn");
        let cok_l = self.fresh_label("hof.cb");
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            cbnull, cbad_l, cok_l
        ));
        self.start_block(cbad_l);
        self.emit("  call void @\"co:raise\"(ptr @\"co:rt.msg.hof\")");
        self.emit_raise_divert();
        self.start_block(cok_l);
        let mp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {{ i64, i64, ptr }}, ptr {}, i32 0, i32 0",
            mp, obj
        ));
        let magic = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", magic, mp));
        let mok = self.fresh();
        self.emit(format!(
            "  {} = icmp eq i64 {}, {}",
            mok, magic, CLOSURE_MAGIC
        ));
        let cbad_l = self.fresh_label("hof.notfn");
        let cok_l = self.fresh_label("hof.cb");
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            mok, cok_l, cbad_l
        ));
        self.start_block(cbad_l);
        self.emit("  call void @\"co:raise\"(ptr @\"co:rt.msg.hof\")");
        self.emit_raise_divert();
        self.start_block(cok_l);
        // HOF 콜백 arity 검증 — map/filter는 원소 1개, reduce는
        // (acc, elem) 2개로 호출한다. 불일치 시 co:fn_arity_die로
        // 명시 오류(이전엔 잘못된 arity 클로저가 쓰레기 인자를 읽어
        // 크래시했다 — emit_indirect_call과 동일 검증).
        let ap = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {{ i64, i64, ptr }}, ptr {}, i32 0, i32 1",
            ap, obj
        ));
        let arity = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", arity, ap));
        let aok = self.fresh();
        self.emit(format!("  {} = icmp eq i64 {}, {}", aok, arity, want_arity));
        let haok_l = self.fresh_label("hof.arity");
        let habad_l = self.fresh_label("hof.badarity");
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            aok, haok_l, habad_l
        ));
        self.start_block(habad_l);
        self.emit(format!(
            "  call void @\"co:fn_arity_die\"(i64 {}, i64 {})",
            arity, want_arity
        ));
        self.emit_term("  unreachable");
        self.start_block(haok_l);
        let fpslot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {{ i64, i64, ptr }}, ptr {}, i32 0, i32 2",
            fpslot, obj
        ));
        let fp = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", fp, fpslot));

        Ok((len, elems, obj, fp))
    }

    /// 컬렉션 3차 콜백 빌트인 — flat_map(xs, f)/take_while(xs, pred)/
    /// drop_while(xs, pred). hof_prologue로 (len, elems, obj, fp)를 얻은
    /// 뒤 콜백 규약 `call i64 fp(ptr obj, ptr %co.value 슬롯)`을 원소당
    /// 호출한다. take/drop_while는 첫 거짓에서 조기 종료해 인터프리터의
    /// "술어는 첫 거짓 원소까지 정확히 1회씩" 호출 횟수와 일치시킨다.
    fn emit_builtin_coll_hof(&mut self, fname: &str, compiled: &[IrValue]) -> Result<IrValue> {
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        // iterable → 리스트 헤더 → 태그5 박스 정규화(any/all과 동일).
        let h = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:iter_collect\"(ptr {})",
            h, v.reg
        ));
        self.emit_exc_check();
        let wb = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:wrap_list\"(ptr {})", wb, h));
        let list_iv = IrValue::new(VTy::Value, wb);
        let (len, elems, obj, fp) = self.hof_prologue(&list_iv, &compiled[1], 1)?;
        match fname {
            "flat_map" => self.emit_coll_flatmap(len, elems, obj, fp),
            "take_while" | "drop_while" => {
                self.emit_coll_takewhile(len, elems, obj, fp, fname == "take_while")
            }
            "find_index" => self.emit_coll_findindex(len, elems, obj, fp),
            "count_if" => self.emit_coll_countif(len, elems, obj, fp),
            "detect" => self.emit_coll_detect(len, elems, obj, fp),
            "partition_if" => self.emit_coll_partition(len, elems, obj, fp),
            "group_by" => self.emit_coll_groupby(len, elems, obj, fp),
            // min_by/max_by/sort_by — 키 추출 후 런타임 헬퍼.
            _ => self.emit_coll_bykeys(&list_iv.reg, len, elems, obj, fp, fname),
        }
    }

    /// take_while/drop_while — 공통 스캔 루프. take는 truthy 원소를
    /// dst[0..cnt]에 복사하다 첫 거짓에서 종료, drop은 첫 거짓까지
    /// 건너뛴 뒤 나머지 접미사를 통째로 복사한다. dst는 len 용량으로
    /// 잡고 종료 시 실제 길이로 헤더를 고친다(list_new는 cap=len 기록).
    /// done_l의 phi가 두 종료 경로(루프 소진/첫 거짓)에서 카운트를 합류.
    fn emit_coll_takewhile(
        &mut self,
        len: String,
        elems: String,
        obj: String,
        fp: String,
        is_take: bool,
    ) -> Result<IrValue> {
        let dst = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:list_new\"(i64 {})",
            dst, len
        ));
        let dp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.list, ptr {}, i64 0, i32 1",
            dp, dst
        ));
        let delems = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", delems, dp));

        let loop_l = self.fresh_label("cwh.loop");
        let body_l = self.fresh_label("cwh.body");
        let keep_l = self.fresh_label("cwh.keep");
        let rest_l = self.fresh_label("cwh.rest");
        let step_l = self.fresh_label("cwh.step");
        let fin_l = self.fresh_label("cwh.fin");
        let done_l = self.fresh_label("cwh.done");
        // done_l로 들어오는 (카운트 값, predecessor 라벨) 쌍.
        let mut incomings: Vec<(String, String)> = Vec::new();
        let prev = self.current().label.clone();
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(loop_l.clone());
        let i = self.fresh();
        let i2 = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            i, prev, i2, step_l
        ));
        let done = self.fresh();
        self.emit(format!("  {} = icmp sge i64 {}, {}", done, i, len));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            done, fin_l, body_l
        ));

        self.start_block(body_l);
        let slot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            slot, elems, i
        ));
        let res = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}(ptr {}, ptr {})",
            res, fp, obj, slot
        ));
        self.emit_exc_check();
        let bp = self.fresh();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", bp, res));
        let truthy = self.fresh();
        self.emit(format!("  {} = call i1 @\"co:truthy\"(ptr {})", truthy, bp));
        if is_take {
            // take_while — truthy면 보존 후 계속, 첫 거짓에서 fin.
            self.emit_term(format!(
                "  br i1 {}, label %{}, label %{}",
                truthy, keep_l, fin_l
            ));
            self.start_block(keep_l);
            let sv = self.fresh();
            self.emit(format!("  {} = load %co.value, ptr {}", sv, slot));
            let dslot = self.fresh();
            self.emit(format!(
                "  {} = getelementptr %co.value, ptr {}, i64 {}",
                dslot, delems, i
            ));
            self.emit(format!("  store %co.value {}, ptr {}", sv, dslot));
            self.emit_term(format!("  br label %{}", step_l));
        } else {
            // drop_while — truthy면 건너뛰기, 첫 거짓에서 rest로.
            self.emit_term(format!(
                "  br i1 {}, label %{}, label %{}",
                truthy, step_l, rest_l
            ));
            // rest — i부터 len까지의 접미사를 dst[0..]에 복사.
            self.start_block(rest_l.clone());
            let cl = self.fresh_label("cwh.copy");
            let cb = self.fresh_label("cwh.copy.body");
            let cs = self.fresh_label("cwh.copy.step");
            let cf = self.fresh_label("cwh.copy.fin");
            self.emit_term(format!("  br label %{}", cl));
            self.start_block(cl.clone());
            let j = self.fresh();
            let w = self.fresh();
            let j2 = self.fresh();
            let w2 = self.fresh();
            self.emit(format!(
                "  {} = phi i64 [ {}, %{} ], [ {}, %{} ]",
                j, i, rest_l, j2, cs
            ));
            self.emit(format!(
                "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
                w, rest_l, w2, cs
            ));
            let cdone = self.fresh();
            self.emit(format!("  {} = icmp sge i64 {}, {}", cdone, j, len));
            self.emit_term(format!("  br i1 {}, label %{}, label %{}", cdone, cf, cb));
            self.start_block(cb);
            let sslot = self.fresh();
            self.emit(format!(
                "  {} = getelementptr %co.value, ptr {}, i64 {}",
                sslot, elems, j
            ));
            let csv = self.fresh();
            self.emit(format!("  {} = load %co.value, ptr {}", csv, sslot));
            let cdst = self.fresh();
            self.emit(format!(
                "  {} = getelementptr %co.value, ptr {}, i64 {}",
                cdst, delems, w
            ));
            self.emit(format!("  store %co.value {}, ptr {}", csv, cdst));
            self.emit(format!("  {} = add i64 {}, 1", j2, j));
            self.emit(format!("  {} = add i64 {}, 1", w2, w));
            self.emit_term(format!("  br label %{}", cs));
            self.start_block(cs);
            self.emit_term(format!("  br label %{}", cl));
            self.start_block(cf.clone());
            // 접미사 길이 = len - i.
            let rem = self.fresh();
            self.emit(format!("  {} = sub i64 {}, {}", rem, len, i));
            incomings.push((rem, cf.clone()));
            self.emit_term(format!("  br label %{}", done_l));
        }

        self.start_block(step_l);
        self.emit(format!("  {} = add i64 {}, 1", i2, i));
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(fin_l.clone());
        // take: 카운트=i(첫 거짓 인덱스 또는 len). drop: 루프 종료는
        // 전 원소 truthy → 빈 리스트.
        let cnt0 = if is_take { i.clone() } else { "0".to_string() };
        incomings.push((cnt0, fin_l.clone()));
        self.emit_term(format!("  br label %{}", done_l));

        // done_l — 카운트 합류 → len 기록 → wrap.
        self.start_block(done_l);
        let cnt = if incomings.len() == 1 {
            incomings[0].0.clone()
        } else {
            let c = self.fresh();
            let mut phi = String::new();
            for (k, (v, l)) in incomings.iter().enumerate() {
                if k > 0 {
                    phi.push_str(", ");
                }
                phi.push_str(&format!("[ {}, %{} ]", v, l));
            }
            self.emit(format!("  {} = phi i64 {}", c, phi));
            c
        };
        let lp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.list, ptr {}, i64 0, i32 0",
            lp, dst
        ));
        self.emit(format!("  store i64 {}, ptr {}", cnt, lp));
        let w = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:wrap_list\"(ptr {})", w, dst));
        Ok(IrValue::new(VTy::Value, w))
    }

    /// flat_map(xs, f) — f(원소)가 iterable을 반환하면 그 원소들을
    /// 모두 이어 붙인다. 1패스에서 원소마다 콜백 1회 + iter_collect로
    /// %co.list 헤더를 얻어 hdrs[i64*] 배열에 저장하고, 런타임 헬퍼
    /// co:coll_flatten_hdrs가 총 길이 계산 후 한 번에 복사한다.
    /// hdrs는 co:alloc 블록 — SSA 값으로 살아 있어 보수적 GC가
    /// 배열 안의 헤더 포인터들을(그리고 그 페이로드를) 마크한다.
    fn emit_coll_flatmap(
        &mut self,
        len: String,
        elems: String,
        obj: String,
        fp: String,
    ) -> Result<IrValue> {
        let bytes = self.fresh();
        self.emit(format!("  {} = mul i64 {}, 8", bytes, len));
        let hdrs = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:alloc\"(i64 {})",
            hdrs, bytes
        ));

        let loop_l = self.fresh_label("cfm.loop");
        let body_l = self.fresh_label("cfm.body");
        let step_l = self.fresh_label("cfm.step");
        let fin_l = self.fresh_label("cfm.fin");
        let prev = self.current().label.clone();
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(loop_l.clone());
        let i = self.fresh();
        let i2 = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            i, prev, i2, step_l
        ));
        let done = self.fresh();
        self.emit(format!("  {} = icmp sge i64 {}, {}", done, i, len));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            done, fin_l, body_l
        ));

        self.start_block(body_l);
        let slot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            slot, elems, i
        ));
        let res = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}(ptr {}, ptr {})",
            res, fp, obj, slot
        ));
        self.emit_exc_check();
        let bp = self.fresh();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", bp, res));
        // f 결과는 boxed %co.value — iter_collect가 iterable 태그를
        // 검증하고 리스트 헤더를 반환한다(비iterable은 명시 raise).
        let coll = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:iter_collect\"(ptr {})",
            coll, bp
        ));
        self.emit_exc_check();
        let sp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr ptr, ptr {}, i64 {}",
            sp, hdrs, i
        ));
        self.emit(format!("  store ptr {}, ptr {}", coll, sp));
        self.emit(format!("  {} = add i64 {}, 1", i2, i));
        self.emit_term(format!("  br label %{}", step_l));

        self.start_block(step_l);
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(fin_l.clone());
        let r = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:coll_flatten_hdrs\"(ptr {}, i64 {})",
            r, hdrs, len
        ));
        self.emit_exc_check();
        Ok(IrValue::new(VTy::Value, r))
    }

    /// find_index(xs, pred) — 처음 pred가 참인 원소의 인덱스, 없으면 -1.
    /// 콜백 호출 규약·조기 종료는 any/all과 동일. 결과는 i64(Int).
    fn emit_coll_findindex(
        &mut self,
        len: String,
        elems: String,
        obj: String,
        fp: String,
    ) -> Result<IrValue> {
        let loop_l = self.fresh_label("cfi.loop");
        let body_l = self.fresh_label("cfi.body");
        let hit_l = self.fresh_label("cfi.hit");
        let step_l = self.fresh_label("cfi.step");
        let fin_l = self.fresh_label("cfi.fin");
        let merge_l = self.fresh_label("cfi.merge");
        let prev = self.current().label.clone();
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(loop_l.clone());
        let i = self.fresh();
        let i2 = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            i, prev, i2, step_l
        ));
        let done = self.fresh();
        self.emit(format!("  {} = icmp sge i64 {}, {}", done, i, len));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            done, fin_l, body_l
        ));

        self.start_block(body_l);
        let slot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            slot, elems, i
        ));
        let res = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}(ptr {}, ptr {})",
            res, fp, obj, slot
        ));
        self.emit_exc_check();
        let bp = self.fresh();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", bp, res));
        let truthy = self.fresh();
        self.emit(format!("  {} = call i1 @\"co:truthy\"(ptr {})", truthy, bp));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            truthy, hit_l, step_l
        ));

        self.start_block(hit_l.clone());
        self.emit_term(format!("  br label %{}", merge_l));

        self.start_block(step_l);
        self.emit(format!("  {} = add i64 {}, 1", i2, i));
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(fin_l.clone());
        self.emit_term(format!("  br label %{}", merge_l));

        self.start_block(merge_l);
        // hit은 첫 truthy 인덱스 i, fin(소진)은 -1.
        let rv = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ {}, %{} ], [ -1, %{} ]",
            rv, i, hit_l, fin_l
        ));
        Ok(IrValue::new(VTy::I64, rv))
    }

    /// count_if(xs, pred) — pred가 참인 원소 수. 전 원소를 순회하며
    /// truthy 카운트를 누적한다(조기 종료 없음 — 인터프리터와 동일).
    fn emit_coll_countif(
        &mut self,
        len: String,
        elems: String,
        obj: String,
        fp: String,
    ) -> Result<IrValue> {
        let loop_l = self.fresh_label("cci.loop");
        let body_l = self.fresh_label("cci.body");
        let step_l = self.fresh_label("cci.step");
        let fin_l = self.fresh_label("cci.fin");
        let prev = self.current().label.clone();
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(loop_l.clone());
        let i = self.fresh();
        let i2 = self.fresh();
        let cnt = self.fresh();
        let cnt2 = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            i, prev, i2, step_l
        ));
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            cnt, prev, cnt2, step_l
        ));
        let done = self.fresh();
        self.emit(format!("  {} = icmp sge i64 {}, {}", done, i, len));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            done, fin_l, body_l
        ));

        self.start_block(body_l);
        let slot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            slot, elems, i
        ));
        let res = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}(ptr {}, ptr {})",
            res, fp, obj, slot
        ));
        self.emit_exc_check();
        let bp = self.fresh();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", bp, res));
        let truthy = self.fresh();
        self.emit(format!("  {} = call i1 @\"co:truthy\"(ptr {})", truthy, bp));
        let inc = self.fresh();
        self.emit(format!("  {} = select i1 {}, i64 1, i64 0", inc, truthy));
        self.emit(format!("  {} = add i64 {}, {}", cnt2, cnt, inc));
        self.emit(format!("  {} = add i64 {}, 1", i2, i));
        self.emit_term(format!("  br label %{}", step_l));

        self.start_block(step_l);
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(fin_l);
        Ok(IrValue::new(VTy::I64, cnt))
    }

    /// detect(xs, pred) — 처음 pred가 참인 원소를 Some으로, 없으면
    /// None(Option). find_index의 원소 버전 — 발견 즉시 조기 종료.
    /// Some 페이로드는 원소의 깊은 복제(clone_slot)라 반환 후 원본
    /// 리스트 변형과 무관하다.
    fn emit_coll_detect(
        &mut self,
        len: String,
        elems: String,
        obj: String,
        fp: String,
    ) -> Result<IrValue> {
        let loop_l = self.fresh_label("cdt.loop");
        let body_l = self.fresh_label("cdt.body");
        let hit_l = self.fresh_label("cdt.hit");
        let step_l = self.fresh_label("cdt.step");
        let fin_l = self.fresh_label("cdt.fin");
        let merge_l = self.fresh_label("cdt.merge");
        let prev = self.current().label.clone();
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(loop_l.clone());
        let i = self.fresh();
        let i2 = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            i, prev, i2, step_l
        ));
        let done = self.fresh();
        self.emit(format!("  {} = icmp sge i64 {}, {}", done, i, len));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            done, fin_l, body_l
        ));

        self.start_block(body_l);
        let slot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            slot, elems, i
        ));
        let res = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}(ptr {}, ptr {})",
            res, fp, obj, slot
        ));
        self.emit_exc_check();
        let bp = self.fresh();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", bp, res));
        let truthy = self.fresh();
        self.emit(format!("  {} = call i1 @\"co:truthy\"(ptr {})", truthy, bp));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            truthy, hit_l, step_l
        ));

        self.start_block(hit_l.clone());
        // %slot은 body_l에서 정의 — hit_l의 유일한 전임이라 dominance OK.
        let cv = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:clone_slot\"(ptr {})",
            cv, slot
        ));
        let sv = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:option_some\"(ptr {})",
            sv, cv
        ));
        self.emit_term(format!("  br label %{}", merge_l));

        self.start_block(step_l);
        self.emit(format!("  {} = add i64 {}, 1", i2, i));
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(fin_l.clone());
        let nv = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:option_none\"()", nv));
        self.emit_term(format!("  br label %{}", merge_l));

        self.start_block(merge_l);
        let rv = self.fresh();
        self.emit(format!(
            "  {} = phi ptr [ {}, %{} ], [ {}, %{} ]",
            rv, sv, hit_l, nv, fin_l
        ));
        Ok(IrValue::new(VTy::Value, rv))
    }

    /// partition_if(xs, pred) — (참인 원소 리스트, 나머지 리스트) 튜플.
    /// 두 누적기는 박스드 리스트 + co:list_push(비파괴 append)로
    /// 쌓고, 루프 종료 후 co:list_new(2)+wrap_tuple으로 합친다.
    fn emit_coll_partition(
        &mut self,
        len: String,
        elems: String,
        obj: String,
        fp: String,
    ) -> Result<IrValue> {
        let z = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:list_new\"(i64 0)", z));
        let zw = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:wrap_list\"(ptr {})", zw, z));
        let z2 = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:list_new\"(i64 0)", z2));
        let zw2 = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:wrap_list\"(ptr {})",
            zw2, z2
        ));

        let loop_l = self.fresh_label("cpt.loop");
        let body_l = self.fresh_label("cpt.body");
        let hit_l = self.fresh_label("cpt.hit");
        let miss_l = self.fresh_label("cpt.miss");
        let step_l = self.fresh_label("cpt.step");
        let fin_l = self.fresh_label("cpt.fin");
        let prev = self.current().label.clone();
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(loop_l.clone());
        let i = self.fresh();
        let i2 = self.fresh();
        let yes = self.fresh();
        let yes2 = self.fresh();
        let no = self.fresh();
        let no2 = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            i, prev, i2, step_l
        ));
        self.emit(format!(
            "  {} = phi ptr [ {}, %{} ], [ {}, %{} ]",
            yes, zw, prev, yes2, step_l
        ));
        self.emit(format!(
            "  {} = phi ptr [ {}, %{} ], [ {}, %{} ]",
            no, zw2, prev, no2, step_l
        ));
        let done = self.fresh();
        self.emit(format!("  {} = icmp sge i64 {}, {}", done, i, len));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            done, fin_l, body_l
        ));

        self.start_block(body_l);
        let slot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            slot, elems, i
        ));
        let res = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}(ptr {}, ptr {})",
            res, fp, obj, slot
        ));
        self.emit_exc_check();
        let bp = self.fresh();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", bp, res));
        let truthy = self.fresh();
        self.emit(format!("  {} = call i1 @\"co:truthy\"(ptr {})", truthy, bp));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            truthy, hit_l, miss_l
        ));

        self.start_block(hit_l.clone());
        let yh = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:list_push\"(ptr {}, ptr {})",
            yh, yes, slot
        ));
        self.emit_term(format!("  br label %{}", step_l));

        self.start_block(miss_l.clone());
        let nm = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:list_push\"(ptr {}, ptr {})",
            nm, no, slot
        ));
        self.emit_term(format!("  br label %{}", step_l));

        self.start_block(step_l);
        // step_l의 두 전임(hit_l/miss_l)에서 합류하는 누적기 phi —
        // yes2/no2는 loop_l 헤더 phi의 back-edge 입력이 된다.
        self.emit(format!(
            "  {} = phi ptr [ {}, %{} ], [ {}, %{} ]",
            yes2, yh, hit_l, yes, miss_l
        ));
        self.emit(format!(
            "  {} = phi ptr [ {}, %{} ], [ {}, %{} ]",
            no2, no, hit_l, nm, miss_l
        ));
        self.emit(format!("  {} = add i64 {}, 1", i2, i));
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(fin_l);
        // 종료 시점의 누적기는 loop_l phi(yes/no) — fin_l의 유일한
        // 전임이 loop_l이라 dominance OK.
        let th = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:list_new\"(i64 2)", th));
        self.emit(format!(
            "  call void @\"co:list_store\"(ptr {}, i64 0, ptr {})",
            th, yes
        ));
        self.emit(format!(
            "  call void @\"co:list_store\"(ptr {}, i64 1, ptr {})",
            th, no
        ));
        let tw = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:wrap_tuple\"(ptr {})",
            tw, th
        ));
        Ok(IrValue::new(VTy::Value, tw))
    }

    /// group_by(xs, f) — f(elem)을 키로 원소를 그룹핑한 맵.
    /// 키는 co:display_str로 문자열화(맵 리터럴의 키 정규화와 동일),
    /// 첫 등장 순서 보존. 값은 원소 리스트 — 기존 그룹은
    /// co:list_push로 비파괴 append 후 map_put으로 교체.
    fn emit_coll_groupby(
        &mut self,
        len: String,
        elems: String,
        obj: String,
        fp: String,
    ) -> Result<IrValue> {
        let m = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:map_new\"(i64 {})", m, len));

        let loop_l = self.fresh_label("cgb.loop");
        let body_l = self.fresh_label("cgb.body");
        let new_l = self.fresh_label("cgb.new");
        let have_l = self.fresh_label("cgb.have");
        let step_l = self.fresh_label("cgb.step");
        let fin_l = self.fresh_label("cgb.fin");
        let prev = self.current().label.clone();
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(loop_l.clone());
        let i = self.fresh();
        let i2 = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            i, prev, i2, step_l
        ));
        let done = self.fresh();
        self.emit(format!("  {} = icmp sge i64 {}, {}", done, i, len));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            done, fin_l, body_l
        ));

        self.start_block(body_l);
        let slot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            slot, elems, i
        ));
        let kres = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}(ptr {}, ptr {})",
            kres, fp, obj, slot
        ));
        self.emit_exc_check();
        let kbp = self.fresh();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", kbp, kres));
        let kstr = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:display_str\"(ptr {})",
            kstr, kbp
        ));
        let fslot = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:map_find\"(ptr {}, ptr {})",
            fslot, m, kstr
        ));
        let isnull = self.fresh();
        self.emit(format!("  {} = icmp eq ptr {}, null", isnull, fslot));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            isnull, new_l, have_l
        ));

        self.start_block(new_l);
        let nh = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:list_new\"(i64 1)", nh));
        let nep = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.list, ptr {}, i64 0, i32 1",
            nep, nh
        ));
        let nee = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", nee, nep));
        let cv = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:clone_slot\"(ptr {})",
            cv, slot
        ));
        let cvv = self.fresh();
        self.emit(format!("  {} = load %co.value, ptr {}", cvv, cv));
        let d0 = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 0",
            d0, nee
        ));
        self.emit(format!("  store %co.value {}, ptr {}", cvv, d0));
        let lw = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:wrap_list\"(ptr {})", lw, nh));
        self.emit(format!(
            "  call void @\"co:map_put\"(ptr {}, ptr {}, ptr {})",
            m, kstr, lw
        ));
        self.emit_term(format!("  br label %{}", step_l));

        self.start_block(have_l);
        // fslot은 엔트리의 %co.value 슬롯 — list_push가 읽는
        // vbox 규약과 정확히 일치한다.
        let pushed = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:list_push\"(ptr {}, ptr {})",
            pushed, fslot, slot
        ));
        self.emit(format!(
            "  call void @\"co:map_put\"(ptr {}, ptr {}, ptr {})",
            m, kstr, pushed
        ));
        self.emit_term(format!("  br label %{}", step_l));

        self.start_block(step_l);
        self.emit(format!("  {} = add i64 {}, 1", i2, i));
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(fin_l);
        let w = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:wrap_map\"(ptr {})", w, m));
        Ok(IrValue::new(VTy::Value, w))
    }

    /// scan(xs, f, init) — reduce와 같은 2인자 콜백(acc, item)이지만
    /// 각 단계의 누적값을 모은 리스트를 반환한다(초기값은 미포함,
    /// 빈 입력은 빈 리스트). 누적기는 boxed 채널 — emit_hof_reduce와
    /// 동일하게 ptr phi로 추적한다.
    fn emit_coll_scan(
        &mut self,
        len: String,
        elems: String,
        obj: String,
        fp: String,
        init: &IrValue,
    ) -> Result<IrValue> {
        let initv = self.coerce(init.clone(), VTy::Value)?;
        let dst = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:list_new\"(i64 {})",
            dst, len
        ));
        let dp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.list, ptr {}, i64 0, i32 1",
            dp, dst
        ));
        let delems = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", delems, dp));

        let loop_l = self.fresh_label("csc.loop");
        let body_l = self.fresh_label("csc.body");
        let step_l = self.fresh_label("csc.step");
        let fin_l = self.fresh_label("csc.fin");
        let prev = self.current().label.clone();
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(loop_l.clone());
        let i = self.fresh();
        let i2 = self.fresh();
        let acc = self.fresh();
        let acc2 = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            i, prev, i2, step_l
        ));
        self.emit(format!(
            "  {} = phi ptr [ {}, %{} ], [ {}, %{} ]",
            acc, initv.reg, prev, acc2, step_l
        ));
        let done = self.fresh();
        self.emit(format!("  {} = icmp sge i64 {}, {}", done, i, len));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            done, fin_l, body_l
        ));

        self.start_block(body_l);
        let slot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            slot, elems, i
        ));
        let cres = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}(ptr {}, ptr {}, ptr {})",
            cres, fp, obj, acc, slot
        ));
        self.emit_exc_check();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", acc2, cres));
        // 각 단계의 누적값을 결과 리스트 슬롯에 기록 — 콜백 반환은
        // ptrtoint된 %co.value 박스라 언박스 후 구조체를 복사한다.
        let av = self.fresh();
        self.emit(format!("  {} = load %co.value, ptr {}", av, acc2));
        let dslot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            dslot, delems, i
        ));
        self.emit(format!("  store %co.value {}, ptr {}", av, dslot));
        self.emit(format!("  {} = add i64 {}, 1", i2, i));
        self.emit_term(format!("  br label %{}", step_l));

        self.start_block(step_l);
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(fin_l);
        let w = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:wrap_list\"(ptr {})", w, dst));
        Ok(IrValue::new(VTy::Value, w))
    }

    /// min_by/max_by/sort_by 공통 — 콜백을 원소당 1회 호출해 키 리스트를
    /// 만든 뒤 런타임 헬퍼에 위임한다. 키 추출은 co:list_new(len) 슬롯에
    /// 직접 기록하고(list_new가 len=cap 기록), 비교·정렬·동률 규약은
    /// co:list_sort_mode/co:val_lt/co:list_extreme_by가 인터프리터
    /// sort_key_mode/cmp_sort_keys와 동일 규칙으로 처리한다.
    fn emit_coll_bykeys(
        &mut self,
        list_reg: &str,
        len: String,
        elems: String,
        obj: String,
        fp: String,
        fname: &str,
    ) -> Result<IrValue> {
        let kh = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:list_new\"(i64 {})", kh, len));
        let kp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.list, ptr {}, i64 0, i32 1",
            kp, kh
        ));
        let ke = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", ke, kp));

        let loop_l = self.fresh_label("cbk.loop");
        let body_l = self.fresh_label("cbk.body");
        let step_l = self.fresh_label("cbk.step");
        let fin_l = self.fresh_label("cbk.fin");
        let prev = self.current().label.clone();
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(loop_l.clone());
        let i = self.fresh();
        let i2 = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            i, prev, i2, step_l
        ));
        let done = self.fresh();
        self.emit(format!("  {} = icmp sge i64 {}, {}", done, i, len));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            done, fin_l, body_l
        ));

        self.start_block(body_l);
        let slot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            slot, elems, i
        ));
        let res = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}(ptr {}, ptr {})",
            res, fp, obj, slot
        ));
        self.emit_exc_check();
        let bp = self.fresh();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", bp, res));
        let kv = self.fresh();
        self.emit(format!("  {} = load %co.value, ptr {}", kv, bp));
        let kslot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            kslot, ke, i
        ));
        self.emit(format!("  store %co.value {}, ptr {}", kv, kslot));
        self.emit(format!("  {} = add i64 {}, 1", i2, i));
        self.emit_term(format!("  br label %{}", step_l));

        self.start_block(step_l);
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(fin_l);
        let kwb = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:wrap_list\"(ptr {})",
            kwb, kh
        ));
        let r = self.fresh();
        if fname == "sort_by" {
            self.emit(format!(
                "  {} = call ptr @\"co:list_sort_by\"(ptr {}, ptr {})",
                r, list_reg, kwb
            ));
        } else {
            let wantmax = if fname == "max_by" { 1 } else { 0 };
            self.emit(format!(
                "  {} = call ptr @\"co:list_extreme_by\"(ptr {}, ptr {}, i64 {})",
                r, list_reg, kwb, wantmax
            ));
        }
        self.emit_exc_check();
        Ok(IrValue::new(VTy::Value, r))
    }

    /// 태그8 enum 생성자 콜백을 HOF 호출 규약의 클로저 핸들로 정규화 —
    /// {magic, arity=want_arity, fnptr=co:cshim.N, cap0=생성자 박스}
    /// 32바이트 객체를 만들어 레지스트리에 등록하고 i64 핸들을 반환한다.
    /// shim 본문(emit_ctor_shim)은 박스 인자를 %co.list로 모아
    /// co:enum_ctor_call에 넘긴다 — interp/VM call_value의 생성자
    /// 호출과 동일 의미론(생성자 자체 arity 검사는 enum_ctor_call이
    /// "expects N field(s), got M"으로 수행).
    fn emit_ctor_shim_closure(&mut self, want_arity: i64, ctor_reg: &str) -> String {
        self.uses_rt = true;
        self.ensure_ctor_shim(want_arity);
        let shim = format!("@\"co:cshim.{}\"", want_arity);
        let obj = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:alloc\"(i64 32)", obj));
        // { i64 magic, i64 arity, ptr fn, ptr ctor } — 앞 3필드는
        // closure_struct_type과 동일 레이아웃이라 기존 판독자와 호환.
        let f0 = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {{ i64, i64, ptr, ptr }}, ptr {}, i64 0, i32 0",
            f0, obj
        ));
        self.emit(format!("  store i64 {}, ptr {}", CLOSURE_MAGIC, f0));
        let f1 = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {{ i64, i64, ptr, ptr }}, ptr {}, i64 0, i32 1",
            f1, obj
        ));
        self.emit(format!("  store i64 {}, ptr {}", want_arity, f1));
        let f2 = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {{ i64, i64, ptr, ptr }}, ptr {}, i64 0, i32 2",
            f2, obj
        ));
        self.emit(format!("  store ptr {}, ptr {}", shim, f2));
        let f3 = self.fresh();
        self.emit(format!(
            "  {} = getelementptr {{ i64, i64, ptr, ptr }}, ptr {}, i64 0, i32 3",
            f3, obj
        ));
        self.emit(format!("  store ptr {}, ptr {}", ctor_reg, f3));
        let h = self.fresh();
        self.emit(format!(
            "  {} = call i64 @\"co:closure_register\"(ptr {})",
            h, obj
        ));
        h
    }

    /// `co:cshim.N` shim 함수 방출(1회) — env 객체 field3의 생성자
    /// 박스를 꺼내 박스 인자 N개를 %co.list로 만들어 co:enum_ctor_call.
    /// 반환은 변형 박스의 ptrtoint(boxed 채널 규약).
    fn ensure_ctor_shim(&mut self, n: i64) {
        if !self.ctor_shims.insert(n) {
            return;
        }
        let mut params = String::from("ptr %env");
        let mut stores = String::new();
        for i in 0..n {
            params.push_str(&format!(", ptr %a{}", i));
            stores.push_str(&format!(
                "  call void @\"co:list_store\"(ptr %args, i64 {}, ptr %a{})\n",
                i, i
            ));
        }
        self.fn_defs.push(format!(
            "define i64 @\"co:cshim.{}\"({}) {{\nentry:\n  %cp = getelementptr {{ i64, i64, ptr, ptr }}, ptr %env, i64 0, i32 3\n  %ctor = load ptr, ptr %cp\n  %args = call ptr @\"co:list_new\"(i64 {})\n{}  %r = call ptr @\"co:enum_ctor_call\"(ptr %ctor, ptr %args)\n  %pi = ptrtoint ptr %r to i64\n  ret i64 %pi\n}}\n",
            n, params, n, stores
        ));
    }

    /// map(list, f) — 각 원소를 unbox→콜백→box해 같은 길이의 새 리스트.
    /// map(list, f) — 각 원소를 unbox→콜백→box해 같은 길이의 새 리스트.
    fn emit_hof_map(
        &mut self,
        len: String,
        elems: String,
        obj: String,
        fp: String,
    ) -> Result<IrValue> {
        let dst = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:list_new\"(i64 {})",
            dst, len
        ));
        let dp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.list, ptr {}, i64 0, i32 1",
            dp, dst
        ));
        let delems = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", delems, dp));

        let loop_l = self.fresh_label("hof.map");
        let body_l = self.fresh_label("hof.map.body");
        let step_l = self.fresh_label("hof.map.step");
        let fin_l = self.fresh_label("hof.map.fin");
        let prev = self.current().label.clone();
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(loop_l.clone());
        let i = self.fresh();
        let i2 = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            i, prev, i2, step_l
        ));
        let done = self.fresh();
        self.emit(format!("  {} = icmp sge i64 {}, {}", done, i, len));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            done, fin_l, body_l
        ));

        self.start_block(body_l);
        let slot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            slot, elems, i
        ));
        // boxed 파라미터 ABI — 원소의 %co.value 박스 ptr을 그대로
        // 전달한다(비-Int 원소도 언박스 없이 보존).
        let res = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}(ptr {}, ptr {})",
            res, fp, obj, slot
        ));
        self.emit_exc_check();
        // 콜백은 boxed 채널 — ptrtoint된 %co.value 박스를 그대로 복원해
        // 리스트 원소로 저장한다(스칼라/문자열/컬렉션 반환 모두 보존).
        let bp = self.fresh();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", bp, res));
        let vv = self.fresh();
        self.emit(format!("  {} = load %co.value, ptr {}", vv, bp));
        let dslot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            dslot, delems, i
        ));
        self.emit(format!("  store %co.value {}, ptr {}", vv, dslot));
        self.emit(format!("  {} = add i64 {}, 1", i2, i));
        self.emit_term(format!("  br label %{}", step_l));

        self.start_block(step_l);
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(fin_l);
        let w = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:wrap_list\"(ptr {})", w, dst));
        Ok(IrValue::new(VTy::Value, w))
    }

    /// filter(list, f) — 1패스로 콜백 결과(i64 truthy 플래그)를 배열에
    /// 저장하며 개수를 세고, 2패스에서 통과 원소만 새 리스트에 복사한다.
    /// 콜백은 원소당 정확히 1회 호출된다.
    fn emit_hof_filter(
        &mut self,
        len: String,
        elems: String,
        obj: String,
        fp: String,
    ) -> Result<IrValue> {
        let flags = self.fresh();
        let bytes = self.fresh();
        self.emit(format!("  {} = mul i64 {}, 8", bytes, len));
        self.emit(format!(
            "  {} = call ptr @\"co:alloc\"(i64 {})",
            flags, bytes
        ));

        let loop1 = self.fresh_label("hof.f1");
        let body1 = self.fresh_label("hof.f1.body");
        let step1 = self.fresh_label("hof.f1.step");
        let fin1 = self.fresh_label("hof.f1.fin");
        let prev = self.current().label.clone();
        self.emit_term(format!("  br label %{}", loop1));

        self.start_block(loop1.clone());
        let i = self.fresh();
        let i2 = self.fresh();
        let cnt = self.fresh();
        let cnt2 = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            i, prev, i2, step1
        ));
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            cnt, prev, cnt2, step1
        ));
        let done = self.fresh();
        self.emit(format!("  {} = icmp sge i64 {}, {}", done, i, len));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            done, fin1, body1
        ));

        self.start_block(body1);
        let slot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            slot, elems, i
        ));
        // boxed 파라미터 ABI — 원소 박스 ptr을 그대로 전달.
        let res = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}(ptr {}, ptr {})",
            res, fp, obj, slot
        ));
        self.emit_exc_check();
        // 콜백은 boxed 채널 — ptrtoint된 %co.value 박스를 복원해
        // 인터프리터 is_truthy와 동일 의미론의 co:truthy로 판정한다.
        let bp = self.fresh();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", bp, res));
        let truthy = self.fresh();
        self.emit(format!("  {} = call i1 @\"co:truthy\"(ptr {})", truthy, bp));
        let zext = self.fresh();
        self.emit(format!("  {} = zext i1 {} to i64", zext, truthy));
        let fslot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr i64, ptr {}, i64 {}",
            fslot, flags, i
        ));
        self.emit(format!("  store i64 {}, ptr {}", zext, fslot));
        self.emit(format!("  {} = add i64 {}, {}", cnt2, cnt, zext));
        self.emit(format!("  {} = add i64 {}, 1", i2, i));
        self.emit_term(format!("  br label %{}", step1));

        self.start_block(step1);
        self.emit_term(format!("  br label %{}", loop1));

        self.start_block(fin1);
        let dst = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:list_new\"(i64 {})",
            dst, cnt
        ));
        let dp = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.list, ptr {}, i64 0, i32 1",
            dp, dst
        ));
        let delems = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", delems, dp));

        let loop2 = self.fresh_label("hof.f2");
        let fchk = self.fresh_label("hof.f2.chk");
        let yes_l = self.fresh_label("hof.f2.yes");
        let no_l = self.fresh_label("hof.f2.no");
        let step2 = self.fresh_label("hof.f2.step");
        let fin2 = self.fresh_label("hof.f2.fin");
        let prev2 = self.current().label.clone();
        self.emit_term(format!("  br label %{}", loop2));

        self.start_block(loop2.clone());
        let i3 = self.fresh();
        let i4 = self.fresh();
        let j = self.fresh();
        let jnext = self.fresh();
        let jyes = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            i3, prev2, i4, step2
        ));
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            j, prev2, jnext, step2
        ));
        let done2 = self.fresh();
        self.emit(format!("  {} = icmp sge i64 {}, {}", done2, i3, len));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            done2, fin2, fchk
        ));

        self.start_block(fchk);
        let fl = self.fresh();
        self.emit(format!(
            "  {} = getelementptr i64, ptr {}, i64 {}",
            fl, flags, i3
        ));
        let fv = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", fv, fl));
        let keep = self.fresh();
        self.emit(format!("  {} = icmp ne i64 {}, 0", keep, fv));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            keep, yes_l, no_l
        ));

        self.start_block(yes_l.clone());
        let sslot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            sslot, elems, i3
        ));
        let sv = self.fresh();
        self.emit(format!("  {} = load %co.value, ptr {}", sv, sslot));
        let dslot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            dslot, delems, j
        ));
        self.emit(format!("  store %co.value {}, ptr {}", sv, dslot));
        self.emit(format!("  {} = add i64 {}, 1", jyes, j));
        self.emit_term(format!("  br label %{}", step2));

        self.start_block(no_l.clone());
        self.emit_term(format!("  br label %{}", step2));

        self.start_block(step2);
        self.emit(format!(
            "  {} = phi i64 [ {}, %{} ], [ {}, %{} ]",
            jnext, jyes, yes_l, j, no_l
        ));
        self.emit(format!("  {} = add i64 {}, 1", i4, i3));
        self.emit_term(format!("  br label %{}", loop2));

        self.start_block(fin2);
        let w = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:wrap_list\"(ptr {})", w, dst));
        Ok(IrValue::new(VTy::Value, w))
    }

    /// reduce(list, f, init) — acc = f(acc, x) 체인. 결과를 box해 반환.
    fn emit_hof_reduce(
        &mut self,
        len: String,
        elems: String,
        obj: String,
        fp: String,
        compiled: &[IrValue],
    ) -> Result<IrValue> {
        // boxed 파라미터 ABI — 누산기도 %co.value 박스 ptr로 통일해
        // 비-Int 누산(문자열 연결 등)이 동작한다.
        let init = self.coerce(compiled[2].clone(), VTy::Value)?;
        let loop_l = self.fresh_label("hof.red");
        let body_l = self.fresh_label("hof.red.body");
        let step_l = self.fresh_label("hof.red.step");
        let fin_l = self.fresh_label("hof.red.fin");
        let prev = self.current().label.clone();
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(loop_l.clone());
        let i = self.fresh();
        let i2 = self.fresh();
        let acc = self.fresh();
        let res = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ 0, %{} ], [ {}, %{} ]",
            i, prev, i2, step_l
        ));
        self.emit(format!(
            "  {} = phi ptr [ {}, %{} ], [ {}, %{} ]",
            acc, init.reg, prev, res, step_l
        ));
        let done = self.fresh();
        self.emit(format!("  {} = icmp sge i64 {}, {}", done, i, len));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            done, fin_l, body_l
        ));

        self.start_block(body_l);
        let slot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            slot, elems, i
        ));
        let cres = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}(ptr {}, ptr {}, ptr {})",
            cres, fp, obj, acc, slot
        ));
        self.emit_exc_check();
        // 콜백은 boxed 채널 — ptrtoint 박스를 inttoptr로 복원해 다음
        // 누산기로 넘긴다.
        self.emit(format!("  {} = inttoptr i64 {} to ptr", res, cres));
        self.emit(format!("  {} = add i64 {}, 1", i2, i));
        self.emit_term(format!("  br label %{}", step_l));

        self.start_block(step_l.clone());
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(fin_l);
        // acc phi는 이미 %co.value 박스 ptr — 그대로 반환.
        Ok(IrValue::new(VTy::Value, acc))
    }

    /// `xs.reduce(f)` 메서드 — 초기값 없이 첫 원소를 acc로 접는 폴드
    /// (인터프리터/VM의 리스트 reduce 메서드와 동일 의미론; init이
    /// 필요한 형태는 빌트인 reduce(xs, f, init) 함수 호출).
    /// 빈 리스트는 "reduce of empty list" 오류.
    fn emit_hof_reduce_fold(
        &mut self,
        len: String,
        elems: String,
        obj: String,
        fp: String,
    ) -> Result<IrValue> {
        // 빈 리스트 검사 — interp/VM의 "reduce of empty list"와 동일.
        let empty = self.fresh();
        self.emit(format!("  {} = icmp eq i64 {}, 0", empty, len));
        let ok_l = self.fresh_label("hof.rf.ok");
        let bad_l = self.fresh_label("hof.rf.bad");
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            empty, bad_l, ok_l
        ));
        self.start_block(bad_l);
        self.emit("  call void @\"co:raise\"(ptr @\"co:rt.msg.redempty\")");
        self.emit_raise_divert();
        self.start_block(ok_l);

        // acc 초기값 = 첫 원소의 %co.value 슬롯 ptr(박스 그 자체).
        let acc0 = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 0",
            acc0, elems
        ));

        let loop_l = self.fresh_label("hof.rf");
        let body_l = self.fresh_label("hof.rf.body");
        let step_l = self.fresh_label("hof.rf.step");
        let fin_l = self.fresh_label("hof.rf.fin");
        let prev = self.current().label.clone();
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(loop_l.clone());
        let i = self.fresh();
        let i2 = self.fresh();
        let acc = self.fresh();
        let res = self.fresh();
        self.emit(format!(
            "  {} = phi i64 [ 1, %{} ], [ {}, %{} ]",
            i, prev, i2, step_l
        ));
        self.emit(format!(
            "  {} = phi ptr [ {}, %{} ], [ {}, %{} ]",
            acc, acc0, prev, res, step_l
        ));
        let done = self.fresh();
        self.emit(format!("  {} = icmp sge i64 {}, {}", done, i, len));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            done, fin_l, body_l
        ));

        self.start_block(body_l);
        let slot = self.fresh();
        self.emit(format!(
            "  {} = getelementptr %co.value, ptr {}, i64 {}",
            slot, elems, i
        ));
        let cres = self.fresh();
        self.emit(format!(
            "  {} = call i64 {}(ptr {}, ptr {}, ptr {})",
            cres, fp, obj, acc, slot
        ));
        self.emit_exc_check();
        self.emit(format!("  {} = inttoptr i64 {} to ptr", res, cres));
        self.emit(format!("  {} = add i64 {}, 1", i2, i));
        self.emit_term(format!("  br label %{}", step_l));

        self.start_block(step_l.clone());
        self.emit_term(format!("  br label %{}", loop_l));

        self.start_block(fin_l);
        Ok(IrValue::new(VTy::Value, acc))
    }

    /// `cancel(t)` — 태스크 박스에 취소 플래그를 세우고 핸들을 반환한다.
    /// 비태스크 값은 co:cancel이 런타임 오류로 보고한다.
    fn emit_co_cancel(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        self.uses_async = true;
        self.uses_rt = true;
        if compiled.len() != 1 {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        let r = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:cancel\"(ptr {})", r, v.reg));
        self.emit_exc_check();
        Ok(IrValue::new(VTy::Value, r))
    }

    /// 채널 빌트인 — channel/send/recv/try_recv/close/is_closed를
    /// co:chan_* 런타임 헬퍼 호출로 방출한다(인터프리터/VM builtin과
    /// 동일 의미론). 인자는 %co.value 박스로 coerce한다.
    fn emit_chan_builtin(&mut self, canon: &str, compiled: &[IrValue]) -> Result<IrValue> {
        self.uses_rt = true;
        let want = match canon {
            "channel" => 0,
            "send" => 2,
            _ => 1,
        };
        if compiled.len() != want {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        let rtname = match canon {
            "channel" => "co:chan_new",
            "send" => "co:chan_send",
            "recv" => "co:chan_recv",
            "try_recv" => "co:chan_try_recv",
            "close" => "co:chan_close",
            _ => "co:chan_is_closed",
        };
        let mut args = String::new();
        for (i, a) in compiled.iter().enumerate() {
            let v = self.coerce(a.clone(), VTy::Value)?;
            if i > 0 {
                args.push_str(", ");
            }
            args.push_str(&format!("ptr {}", v.reg));
        }
        let r = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"{}\"({})",
            r,
            rtname,
            if args.is_empty() { String::new() } else { args }
        ));
        // 채널 연산의 raise(타입 오류/닫힌 채널 send)를 catchable하게 전파.
        self.emit_exc_check();
        Ok(IrValue::new(VTy::Value, r))
    }

    /// `__co_istask(v)` → 태스크 박스 여부 (tag 11 검사).
    fn emit_co_istask(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        self.uses_async = true;
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        let r = self.fresh();
        self.emit(format!("  {} = call i64 @\"co:istask\"(ptr {})", r, v.reg));
        Ok(IrValue::new(VTy::I64, r))
    }

    /// `__co_await(v)` → 태스크 완료까지 스케줄, 결과 박스 반환.
    /// 태스크가 아니면 그대로 반환(eager 폴백).
    fn emit_co_await(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        self.uses_async = true;
        self.uses_rt = true;
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        let r = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:await\"(ptr {})", r, v.reg));
        // 태스크 에러는 exc 채널로 전파 — 호출 후 검사.
        self.emit_exc_check();
        Ok(IrValue::new(VTy::Value, r))
    }

    /// `__co_suspend(av, resume_fn, args_array)` — 서스펜드 마커 박스 생성.
    /// 두 번째 인자는 세그먼트 함수 "이름"(Var)이라 직접 함수 포인터로
    /// 변환하고, 세 번째 인자는 carried 값들의 배열 리터럴이다.
    fn emit_co_suspend(&mut self, args: &[HExpr]) -> Result<IrValue> {
        self.uses_async = true;
        self.uses_rt = true;
        if args.len() != 3 {
            return Err(LlvmError::Unsupported("__co_suspend expects 3 args".into()));
        }
        // av — 대기 대상 태스크 박스.
        let av = self.compile_expr(&args[0])?;
        let av = self.coerce(av, VTy::Value)?;
        // resume — Var("__co_async_f_N") → 함수 포인터 ptrtoint.
        // 세그먼트의 파라미터 타입도 함께 가져온다 — argbuf 슬롯은
        // 타입별 raw 비트 규약이라 orig 파라미터(I64 등)는 박스화하면
        // 안 되고, carried 값(Value)만 박스 ptrtoint다.
        let (resume_pi, seg_param_tys) = match &args[1] {
            HExpr::Var { name, .. } => {
                let fname = self.symbols.resolve(*name).to_string();
                let mangled = self
                    .funcs
                    .get(&fname)
                    .cloned()
                    .ok_or_else(|| LlvmError::UnknownFunction(fname.clone()))?;
                let pts = self
                    .fn_params
                    .get(&fname)
                    .cloned()
                    .ok_or_else(|| LlvmError::UnknownFunction(fname.clone()))?;
                let r = self.fresh();
                self.emit(format!("  {} = ptrtoint ptr {} to i64", r, mangled));
                (r, pts)
            }
            _ => {
                return Err(LlvmError::Unsupported(
                    "__co_suspend resume arg must be a function name".into(),
                ))
            }
        };
        // args 배열 — carried 값들을 argbuf에 패킹. 마지막 슬롯은 av
        // 자리표시자(재개 시 자식 결과로 덮어쓴다).
        let elements = match &args[2] {
            HExpr::Array { elements, .. } => elements.clone(),
            _ => {
                return Err(LlvmError::Unsupported(
                    "__co_suspend args must be an array literal".into(),
                ))
            }
        };
        let n = elements.len() as i64;
        let buf = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:alloc\"(i64 {})", buf, n * 8));
        for (i, e) in elements.iter().enumerate() {
            let v = self.compile_expr(e)?;
            // 타겟 파라미터 타입으로 coerce 후 raw i64 비트로 변환 —
            // orig 파라미터는 선언 타입, carried/await 슬롯은 Value.
            let ty = seg_param_tys.get(i).copied().unwrap_or(VTy::Value);
            let v = self.coerce(v, ty)?;
            let bits = self.vt_to_i64(v)?;
            let slot = self.fresh();
            self.emit(format!(
                "  {} = getelementptr i64, ptr {}, i64 {}",
                slot, buf, i
            ));
            self.emit(format!("  store i64 {}, ptr {}", bits.reg, slot));
        }
        let bufpi = self.fresh();
        self.emit(format!("  {} = ptrtoint ptr {} to i64", bufpi, buf));
        let nreg = self.fresh();
        self.emit(format!("  {} = add i64 {}, 0", nreg, n));
        let s = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:suspend\"(ptr {}, i64 {}, i64 {}, i64 {})",
            s, av.reg, resume_pi, bufpi, nreg
        ));
        Ok(IrValue::new(VTy::Value, s))
    }

    /// `spawn(f, args...)` — 첫 인자가 async 함수 이름이면 태스크를
    /// 생성하고, 동기 함수면 즉시 호출한다(인터프리터/VM spawn과 동일
    /// 의미론). 함수 값/클로저 경유는 `co:istask` 판별 후 값 경로로
    /// 처리한다(태스크 값은 그대로 반환, 그 외 callable은 call_value).
    fn emit_co_spawn(&mut self, args: &[HExpr]) -> Result<IrValue> {
        if args.is_empty() {
            return self.emit_arity_error(args);
        }
        let is_fn_name = matches!(&args[0], HExpr::Var { name, .. }
            if self.funcs.contains_key(self.symbols.resolve(*name)));
        if !is_fn_name {
            // 첫 인자가 함수 "이름"이 아니면 값 경로 — 인터프리터 spawn은
            // Task 값을 그대로 반환하고, 그 외 callable(클로저·함수값)은
            // call_value로 즉시 호출한다(동기 fn은 spawn=즉시 실행).
            // 비callable은 간접 호출의 magic 검사/태그 분기가 명시 오류로
            // 끝낸다 — 인터프리터의 call_value 오류와 동일 계열.
            self.uses_async = true;
            self.uses_rt = true;
            // 인자는 인터프리터와 동일하게 분기 전에 전부 평가한다 —
            // 태스크 패스스루여도 args[1..]의 부수효과는 실행된다.
            let v = self.compile_expr(&args[0])?;
            let call_args: Vec<IrValue> = args[1..]
                .iter()
                .map(|a| self.compile_expr(a))
                .collect::<Result<_>>()?;
            let vb = self.coerce(v.clone(), VTy::Value)?;
            let chk = self.fresh();
            self.emit(format!(
                "  {} = call i64 @\"co:istask\"(ptr {})",
                chk, vb.reg
            ));
            let is_task = self.fresh();
            self.emit(format!("  {} = icmp ne i64 {}, 0", is_task, chk));
            let task_l = self.fresh_label("spawn.task");
            let call_l = self.fresh_label("spawn.call");
            self.emit_term(format!(
                "  br i1 {}, label %{}, label %{}",
                is_task, task_l, call_l
            ));
            let done_l = self.fresh_label("spawn.done");
            self.start_block(task_l.clone());
            self.emit_term(format!("  br label %{}", done_l));
            self.start_block(call_l);
            let res = self.emit_indirect_call(vb.clone(), &call_args)?;
            let call_end = self.current().label.clone();
            self.emit_term(format!("  br label %{}", done_l));
            self.start_block(done_l);
            let out = self.fresh();
            self.emit(format!(
                "  {} = phi ptr [ {}, %{} ], [ {}, %{} ]",
                out, vb.reg, task_l, res.reg, call_end
            ));
            return Ok(IrValue::new(VTy::Value, out));
        }
        let fname = match &args[0] {
            HExpr::Var { name, .. } => self.symbols.resolve(*name).to_string(),
            _ => unreachable!("is_fn_name guarantees Var"),
        };
        let compiled: Vec<IrValue> = args[1..]
            .iter()
            .map(|a| self.compile_expr(a))
            .collect::<Result<_>>()?;
        if self.async_fns.contains(&fname) {
            self.emit_task_new(&fname, compiled)
        } else {
            // 동기 함수 — spawn은 즉시 실행과 동일(태스크 아님).
            self.call_user_fn(&fname, compiled)
        }
    }

    /// `co:chan_new()` 호출 → %co.value(tag14) 박스. stream 전용 헬퍼.
    fn emit_chan_new_box(&mut self) -> Result<IrValue> {
        self.uses_rt = true;
        let r = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:chan_new\"()", r));
        self.emit_exc_check();
        Ok(IrValue::new(VTy::Value, r))
    }

    /// `stream(f)` — 채널을 만들고 f(ch)를 호출한 뒤 채널을 반환한다
    /// (설계 §7.6 — 채널 위의 얇은 producer 래퍼). async fn은 태스크로,
    /// 동기/값 callable은 즉시 호출한다(spawn과 동일한 call_value 의미론).
    /// 반환된 태스크/결과는 버린다 — 소비자는 await recv(ch)로 순회.
    fn emit_co_stream(&mut self, args: &[HExpr]) -> Result<IrValue> {
        if args.len() != 1 {
            return self.emit_arity_error(args);
        }
        self.uses_async = true;
        self.uses_rt = true;
        // 함수 "이름" 경로 — spawn의 정적 해석과 동일(인자 평가 없음).
        if let HExpr::Var { name, .. } = &args[0] {
            let fname = self.symbols.resolve(*name).to_string();
            if self.funcs.contains_key(&fname) {
                let ch = self.emit_chan_new_box()?;
                if self.async_fns.contains(&fname) {
                    let _t = self.emit_task_new(&fname, vec![ch.clone()])?;
                } else {
                    let _r = self.call_user_fn(&fname, vec![ch.clone()])?;
                    self.emit_exc_check();
                }
                return Ok(ch);
            }
        }
        // 값 경로 — f를 먼저 평가한다(평가 순서 parity: 인자 → 채널 생성).
        let fv = self.compile_expr(&args[0])?;
        if !self.terminated() {
            self.emit_exc_check();
        }
        self.emit_stream_compiled(&[fv])
    }

    /// 값 위치 `stream` — f가 이미 %co.value로 평가된 상태.
    /// fn 이름 정적 해석은 불가하므로 항상 동적 간접 호출로 보낸다
    /// (async fn 값은 태스크를, 동기 callable은 즉시 결과를 반환 —
    /// 어느 쪽이든 버리고 채널을 돌려준다).
    fn emit_stream_compiled(&mut self, compiled: &[IrValue]) -> Result<IrValue> {
        if compiled.len() != 1 {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_async = true;
        self.uses_rt = true;
        let ch = self.emit_chan_new_box()?;
        let f = self.coerce(compiled[0].clone(), VTy::Value)?;
        let _res = self.emit_indirect_call(f, std::slice::from_ref(&ch))?;
        self.emit_exc_check();
        Ok(ch)
    }

    /// impl 블록 메서드 호출 — desugar가 해석한 `resolved_impl`의
    /// (impl_index, method_index)로 합성 함수 `__co_impl_{i}_{j}`를 직접
    /// 호출한다. 수신자를 첫 인자(`self`)로 넘긴다.
    /// 미해석 호출(내장 메서드·동적 수신자)은 명시적 오류로 거절한다.
    fn compile_method(
        &mut self,
        receiver: &HExpr,
        method: co_symbol::SymbolId,
        args: &[HExpr],
        resolved_impl: Option<co_hir::desugar::MethodTarget>,
    ) -> Result<IrValue> {
        // desugar 해석이 없는 경우 — HIR type_id가 ERROR_TY라 실전
        // 파이프라인에서는 항상 None이다. `let p = Point{..}` 추적으로
        // 지역 변수 수신자의 구조체 타입 이름을 얻어 impl 테이블에서
        // 이름으로 해석한다(타입 이름 심볼 → TypeId = 900_000 + sym).
        let mut target = match resolved_impl {
            Some(t) => Some(t),
            None => self
                .resolve_method_by_local_type(receiver, method)
                // 비Var 수신자(`mk().m()`, `p.f().m()`)도 표현식 타입
                // 추론으로 impl을 해석한다.
                .or_else(|| {
                    let ty_sym = self.expr_type_name_sym(receiver)?;
                    self.find_impl_target(TypeId(900_000u32.wrapping_add(ty_sym.0)), method)
                }),
        };
        // enum 수신자의 len/get은 필드 내장(enum len=필드 수, get=인덱스
        // 페이로드)이 impl보다 우선 — VM call_builtin_method→user 폴백
        // 순서와 동일 의미론. len 내장은 항상 성공해 impl에 도달 불가,
        // get은 인자 0개일 때만 내장이 arity 오류로 impl에 폴백한다.
        // 구조체는 반대로 impl 우선(기존 동작 유지).
        if let Some(t) = &target {
            let is_enum_target = self
                .impls
                .get(t.impl_index)
                .and_then(|imp| self.type_name_sym(imp.target))
                .map(|s| self.enum_types.contains(&s))
                .unwrap_or(false);
            if is_enum_target {
                let mname0 = self.symbols.resolve(method).to_string();
                match mname0.as_str() {
                    "len" | "길이" | "長さ" => target = None,
                    "get" if !args.is_empty() => target = None,
                    _ => {}
                }
            }
        }
        if let Some(t) = target {
            let key = format!("__co_impl_{}_{}", t.impl_index, t.method_index);
            let mut compiled = vec![self.compile_expr(receiver)?];
            for a in args {
                compiled.push(self.compile_expr(a)?);
            }
            return self.call_user_fn(&key, compiled);
        }
        // 내장 메서드 — impl 미해석 호출의 폴백. 인터프리터 lookup_method의
        // 내장 디스패치와 동일하게 (수신자, 인자...)를 대응 빌트인 호출로
        // 재작성한다. mutating 메서드(push/append/pop/insert)는 Var
        // 수신자 슬롯에 결과를 다시 저장해 env.assign과 동일 의미론.
        let mname = self.symbols.resolve(method).to_string();
        match mname.as_str() {
            "push" | "append" | "pop" | "insert" | "remove" => {
                self.compile_mutating_method(receiver, &mname, args)
            }
            "len" | "길이" | "長さ" | "contains" | "reverse" | "sort" | "split" | "join"
            | "map" | "filter" | "reduce" | "first" | "last" | "keys" | "values" | "has"
            | "get" | "index_of" | "indexOf" | "to_string" | "slice" | "unwrap" | "unwrap_or"
            // 컬렉션 배치2 메서드형 — 함수형과 동일 디스패치로 라우팅.
            | "concat" | "mean" | "remove_at"
            | "unwrap_err" | "is_some" | "is_none" | "is_ok" | "is_err" | "or" | "and_then"
            | "map_err" => {
                let mut compiled = vec![self.compile_expr(receiver)?];
                for a in args {
                    compiled.push(self.compile_expr(a)?);
                }
                match mname.as_str() {
                    "len" | "길이" | "長さ" => self.emit_builtin_len(&compiled, false),
                    "contains" => self.emit_builtin_contains_method(&compiled),
                    // 컬렉션 배치2 — 함수형 런타임 헬퍼 재사용(수신자가 첫 인자).
                    "concat" | "mean" | "remove_at" => {
                        self.emit_builtin_coll(&mname, &compiled)
                    }
                    "reverse" => self.emit_builtin_reverse_method(&compiled),
                    "sort" => self.emit_builtin_sort(&compiled, true),
                    "split" => self.emit_builtin_split(&compiled, true),
                    // join 메서드 — 인터프리터/VM은 구분자를 display로
                    // 정규화해 임의 값을 받는다(`xs.join(5)` → "5").
                    // 함수형 join은 문자열 구분자만 허용하므로 별도 경로.
                    "join" => self.emit_builtin_join_method(&compiled),
                    // map/filter 메서드는 콜백 1개 — 인터프리터처럼
                    // 추가 인자는 무시한다(엄격 검사는 VM과의 잔여 차이).
                    "map" | "filter" => {
                        if compiled.len() < 2 {
                            return Ok(self.emit_type_error("wrong argument count"));
                        }
                        // 태그10(enum)이면 Option/Result 콜백 경로,
                        // 아니면 리스트 HOF — 동적 태그로 분기한다.
                        let two = vec![compiled[0].clone(), compiled[1].clone()];
                        self.emit_enum_or_list_hof(&mname, &two)
                    }
                    // Option/Result 전용 콜백 메서드 — 리스트에는 없음.
                    "and_then" | "map_err" => {
                        if compiled.len() < 2 {
                            return Ok(self.emit_type_error("wrong argument count"));
                        }
                        self.emit_enum_hof(&mname, compiled[0].clone(), compiled[1].clone(), None)
                    }
                    // xs.reduce(f) — init 없는 폴드(첫 원소가 acc).
                    // 빌트인 reduce(xs,f,init)과 의미가 다르므로 전용 경로.
                    "reduce" => {
                        if compiled.len() < 2 {
                            return Ok(self.emit_type_error("wrong argument count"));
                        }
                        let (len, elems, obj, fp) =
                            self.hof_prologue(&compiled[0], &compiled[1], 2)?;
                        self.emit_hof_reduce_fold(len, elems, obj, fp)
                    }
                    // first()/last() — 리스트 전용 메서드(인터프리터/VM은
                    // 문자열·맵·튜플의 first/last를 메서드 없음으로 거부).
                    // 태그5 검증 후 get(c, 0)/get(c, -1)로 재작성.
                    // 빈 리스트는 co:get의 index out of bounds와 동일.
                    // 메서드 인자는 무시(interp와 동일).
                    "first" | "last" => self.emit_builtin_first_last(&mname, &compiled),
                    // index_of — 문자열(문자 인덱스)과 리스트(요소 위치)를
                    // 수신자 태그로 동적 디스패치(co:index_of_any).
                    "index_of" | "indexOf" => {
                        // 메서드 호출 최소 인자 규약 — 여분 인자 무시.
                        if compiled.len() < 2 {
                            return Ok(self.emit_type_error("wrong argument count"));
                        }
                        self.uses_rt = true;
                        let c = self.coerce(compiled[0].clone(), VTy::Value)?;
                        let k = self.coerce(compiled[1].clone(), VTy::Value)?;
                        let r = self.fresh();
                        self.emit(format!(
                            "  {} = call i64 @\"co:index_of_any\"(ptr {}, ptr {})",
                            r, c.reg, k.reg
                        ));
                        self.emit_exc_check();
                        Ok(IrValue::new(VTy::I64, r))
                    }
                    // has는 맵 전용 메서드 — 인터프리터/VM은 리스트·문자열의
                    // has를 "메서드 없음"으로 거부한다. contains(다형)와 달리
                    // 태그6(맵)이 아니면 명시 오류로 보낸다.
                    "has" => self.emit_builtin_has(&compiled),
                    // m.get(k) — 맵은 미존재 키에 unit, 비맵은 co:get 엄격
                    // 조회로 위임(리스트 get과 동일). 문자열은 명시 오류.
                    "get" => {
                        // 메서드 호출 최소 인자 규약 — 여분 인자 무시.
                        if compiled.len() < 2 {
                            return Ok(self.emit_type_error("wrong argument count"));
                        }
                        self.uses_rt = true;
                        let c = self.coerce(compiled[0].clone(), VTy::Value)?;
                        let k = self.coerce(compiled[1].clone(), VTy::Value)?;
                        let r = self.fresh();
                        self.emit(format!(
                            "  {} = call ptr @\"co:get_soft\"(ptr {}, ptr {})",
                            r, c.reg, k.reg
                        ));
                        self.emit_exc_check();
                        Ok(IrValue::new(VTy::Value, r))
                    }
                    // slice — 문자열·리스트 공용. `xs[a:b]` 인덱스 슬라이스의
                    // desugar 대상. 수신자를 Value 박스로 coerce하고 인자를
                    // co:to_int_strict로 변환해 co:slice_value가 태그로 디스패치
                    // (문자열→str_sub, 리스트→부분 깊은 복사, 그 외→raise).
                    "slice" => {
                        // 메서드 호출 최소 인자 규약 — 여분 인자 무시.
                        if compiled.len() < 3 {
                            return Ok(self.emit_type_error("wrong argument count"));
                        }
                        self.uses_rt = true;
                        let c = self.coerce(compiled[0].clone(), VTy::Value)?;
                        let a = self.coerce(compiled[1].clone(), VTy::Value)?;
                        let b = self.coerce(compiled[2].clone(), VTy::Value)?;
                        let ai = self.fresh();
                        self.emit(format!(
                            "  {} = call i64 @\"co:to_int_strict\"(ptr {})",
                            ai, a.reg
                        ));
                        self.emit_exc_check();
                        let bi = self.fresh();
                        self.emit(format!(
                            "  {} = call i64 @\"co:to_int_strict\"(ptr {})",
                            bi, b.reg
                        ));
                        self.emit_exc_check();
                        let r = self.fresh();
                        self.emit(format!(
                            "  {} = call ptr @\"co:slice_value\"(ptr {}, i64 {}, i64 {})",
                            r, c.reg, ai, bi
                        ));
                        self.emit_exc_check();
                        Ok(IrValue::new(VTy::Value, r))
                    }
                    // keys/values — 맵 엔트리 순회로 리스트 생성.
                    "keys" | "values" => {
                        // 메서드 호출 최소 인자 규약 — 여분 인자 무시.
                        if compiled.is_empty() {
                            return Ok(self.emit_type_error("wrong argument count"));
                        }
                        self.uses_rt = true;
                        let fname = if mname == "keys" {
                            "co:map_keys"
                        } else {
                            "co:map_values"
                        };
                        let c = self.coerce(compiled[0].clone(), VTy::Value)?;
                        let h = self.fresh();
                        self.emit(format!("  {} = call ptr @\"{}\"(ptr {})", h, fname, c.reg));
                        self.emit_exc_check();
                        let w = self.fresh();
                        self.emit(format!("  {} = call ptr @\"co:wrap_list\"(ptr {})", w, h));
                        Ok(IrValue::new(VTy::Value, w))
                    }
                    // to_string — 문자열(태그4) 전용 항등 메서드. VM/interp의
                    // Str.to_string과 동일; 비문자열 수신자는 런타임 오류.
                    "to_string" => self.emit_str_to_string(&compiled),
                    // Option/Result 비콜백 메서드 — 변형명 비교와 페이로드
                    // 추출은 런타임(any_unwrap 계열/enum_var_is)이 수행.
                    "unwrap" | "unwrap_or" | "unwrap_err" | "is_some" | "is_none" | "is_ok"
                    | "is_err" | "or" => self.emit_enum_method(&mname, &compiled, args),
                    _ => unreachable!(),
                }
            }
            // 문자열 내장 메서드 — 인터프리터 lookup_method의 String 분기와
            // 동일 집합. 수신자는 co:req_str로 바이트 포인터를 얻는다.
            "upper" | "lower" | "trim" | "find" | "starts_with" | "startsWith" | "ends_with"
            | "endsWith" | "sub" | "chars" | "to_int" | "repeat" | "replace" | "char_at"
            | "charAt" | "substring" => {
                self.emit_string_method(receiver, &mname, args)
            }
            _ => match self.try_dyn_impl_dispatch(receiver, &mname, args)? {
                Some(v) => Ok(v),
                // impl 후보도 없는 미해석 호출 — 인터프리터/VM은 수신자·
                // 인자 평가 후 런타임 UnknownMethod로 실패한다(catchable).
                // 컴파일 오류로 죽이지 않고 동일하게 런타임 raise를 방출.
                None => self.emit_missing_method(receiver, &mname, args),
            },
        }
    }

    /// 미해석 메서드 호출의 동적 impl 디스패치 — 수신자 박스의
    /// 런타임 타입명(co:dyn_type_name)을 impl 대상 타입명과 strcmp로
    /// 비교해 일치하는 `__co_impl_{i}_{j}`를 호출한다. 후보가 없거나
    /// 런타임에 어느 타입명과도 불일치하면 None/런타임 오류.
    /// inherent impl을 trait impl보다 먼저 검사해 find_impl_target과
    /// 동일 우선순위를 유지한다. 결과는 VTy::Value 박스로 병합한다.
    fn try_dyn_impl_dispatch(
        &mut self,
        receiver: &HExpr,
        mname: &str,
        args: &[HExpr],
    ) -> Result<Option<IrValue>> {
        // 후보 수집 — (타입명 문자열, __co_impl 키). inherent 우선.
        let mut cands: Vec<(String, String)> = Vec::new();
        for pass in [true, false] {
            for (ii, imp) in self.impls.iter().enumerate() {
                if imp.is_inherent_impl() != pass || imp.target.0 < 900_000 {
                    continue;
                }
                let ty_sym = co_symbol::SymbolId(imp.target.0 - 900_000);
                let ty_name = self.symbols.resolve(ty_sym).to_string();
                for (mi, m) in imp.methods.iter().enumerate() {
                    if self.symbols.resolve(m.name) == mname {
                        cands.push((ty_name.clone(), format!("__co_impl_{}_{}", ii, mi)));
                    }
                }
            }
        }
        if cands.is_empty() {
            return Ok(None);
        }
        self.uses_rt = true;
        let recv_raw = self.compile_expr(receiver)?;
        let recv = self.coerce(recv_raw, VTy::Value)?;
        let mut argvs = Vec::with_capacity(args.len());
        for a in args {
            argvs.push(self.compile_expr(a)?);
        }
        let tn = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:dyn_type_name\"(ptr {})",
            tn, recv.reg
        ));
        // 어느 후보와도 불일치 → co:raise(catchable) 후 핸들러/bail.
        let slot = self.fresh();
        self.emit_alloca(&slot, "ptr");
        let end_l = self.fresh_label("dynimp.end");
        let nomatch_l = self.fresh_label("dynimp.nomatch");
        // strcmp 체인 — 첫 일치 후보로 분기.
        let mut checks = Vec::with_capacity(cands.len());
        for (ty_name, _) in &cands {
            let cs = self.str_ptr(ty_name);
            let sc = self.fresh();
            self.emit(format!(
                "  {} = call i32 @\"co:strcmp\"(ptr {}, ptr {})",
                sc, tn, cs.reg
            ));
            let eq = self.fresh();
            self.emit(format!("  {} = icmp eq i32 {}, 0", eq, sc));
            checks.push(eq);
        }
        // 분기 블록 쌍 — hit(호출)/cont(다음 검사 또는 nomatch).
        let mut blocks = Vec::with_capacity(cands.len());
        for (i, (_, key)) in cands.iter().enumerate() {
            let hit_l = self.fresh_label("dynimp.hit");
            let cont_l = if i + 1 == cands.len() {
                nomatch_l.clone()
            } else {
                self.fresh_label("dynimp.next")
            };
            blocks.push((hit_l, cont_l, key.clone()));
        }
        for (i, (hit_l, cont_l, _)) in blocks.iter().enumerate() {
            self.emit_term(format!(
                "  br i1 {}, label %{}, label %{}",
                checks[i], hit_l, cont_l
            ));
            self.start_block(hit_l.clone());
            let key = blocks[i].2.clone();
            let mut call_args = vec![recv.clone()];
            call_args.extend(argvs.iter().cloned());
            let res = self.call_user_fn(&key, call_args)?;
            let vb = self.coerce(res, VTy::Value)?;
            self.emit(format!("  store ptr {}, ptr {}", vb.reg, slot));
            self.emit_term(format!("  br label %{}", end_l));
            self.start_block(cont_l.clone());
        }
        // nomatch — 런타임에 impl 타입과 불일치. 인터프리터/VM은 여기서
        // 필드-콜러블 폴백(C6)을 시도한다 — `B{f: |x|..}`에서 `A::f` impl이
        // 있어도 수신자 타입이 다르면 필드 `f`를 호출한다. 필드 부재·
        // 비콜러블은 필드 로드/간접 호출 내부의 런타임 raise로 끝난다.
        let mkey = self.str_ptr(mname);
        let fv = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:field_load\"(ptr {}, ptr {})",
            fv, recv.reg, mkey.reg
        ));
        self.emit_exc_check();
        let fres = self.emit_indirect_call(IrValue::new(VTy::Value, fv), &argvs)?;
        let fvb = self.coerce(fres, VTy::Value)?;
        self.emit(format!("  store ptr {}, ptr {}", fvb.reg, slot));
        self.emit_term(format!("  br label %{}", end_l));
        self.start_block(end_l);
        let rb = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", rb, slot));
        Ok(Some(IrValue::new(VTy::Value, rb)))
    }

    /// 정적 타입 조합이 인터프리터/VM에서는 런타임 타입 오류가 되는
    /// 연산(비수치 산술·잘못된 비트연산·혼합 순서 비교·비수치 부정 등).
    /// 피연산자 평가 코드는 이미 방출됐으므로 실패 지점에서 co:raise로
    /// 전환 — try/catch 포획·dead branch 미도달이 인터프리터와 동일해진다.
    /// 반환 값은 도달 불가 더미(raise가 항상 divert).
    fn emit_type_error(&mut self, msg: &str) -> IrValue {
        self.uses_rt = true;
        let m = self.str_ptr(msg);
        self.emit(format!("  call void @\"co:raise\"(ptr {})", m.reg));
        self.emit_raise_divert();
        let dead_l = self.fresh_label("tyerr.dead");
        self.start_block(dead_l);
        self.emit_term("  unreachable");
        let cont_l = self.fresh_label("tyerr.cont");
        self.start_block(cont_l);
        let r = self.fresh();
        self.emit(format!("  {} = inttoptr i64 0 to ptr", r));
        IrValue::new(VTy::Value, r)
    }

    /// arity 불일치 — 인터프리터/VM은 인자 평가 후 호출 단계에서
    /// WrongArity 런타임 오류를 내므로(catchable), 미컴파일 HExpr
    /// 인자가 있으면 먼저 평가 코드를 방출한 뒤 raise한다.
    fn emit_arity_error(&mut self, args: &[HExpr]) -> Result<IrValue> {
        for a in args {
            let _ = self.compile_expr(a)?;
        }
        Ok(self.emit_type_error("wrong argument count"))
    }

    /// impl 후보가 전혀 없는 미해석 메서드 호출 — 인터프리터 규약상
    /// 수신자·인자를 먼저 평가한 뒤 필드-콜러블 폴백을 시도하고, 실패 시
    /// 런타임 오류(catchable)가 난다. 컴파일 타임에 죽이지 않고 동일
    /// 순서로 평가 코드를 방출한다.
    fn emit_missing_method(
        &mut self,
        receiver: &HExpr,
        mname: &str,
        args: &[HExpr],
    ) -> Result<IrValue> {
        let recv_raw = self.compile_expr(receiver)?;
        if !self.terminated() {
            self.emit_exc_check();
        }
        let mut compiled = Vec::with_capacity(args.len());
        for a in args {
            let v = self.compile_expr(a)?;
            if !self.terminated() {
                self.emit_exc_check();
            }
            compiled.push(v);
        }
        // 필드-콜러블 폴백(C6) — `h.f(7)`/`m.f(1)`은 Call{func: Field}로
        // 내려와 수신자의 필드 `f`가 콜러블이면 그 값을 호출한다
        // (인터프리터/VM의 UnknownMethod→eval_field 폴백과 동일).
        // 필드 부재·비콜러블·필드 접근 불가 타입은 런타임 raise로 끝난다.
        self.uses_rt = true;
        let recv = self.coerce(recv_raw, VTy::Value)?;
        let key = self.str_ptr(mname);
        let fv = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:field_load\"(ptr {}, ptr {})",
            fv, recv.reg, key.reg
        ));
        self.emit_exc_check();
        self.emit_indirect_call(IrValue::new(VTy::Value, fv), &compiled)
    }

    /// 문자열 내장 메서드 — impl 미해석 호출의 폴백. 수신자는 co:req_str로
    /// 바이트 포인터를 얻고(비문자열은 런타임 오류), 문자열 인자는
    /// 인터프리터 display_in 규약에 맞춰 co:display_str로 변환한다.
    /// 정수 인자(sub/repeat)는 co:to_int_strict(문자열 파싱 없음).
    fn emit_string_method(
        &mut self,
        receiver: &HExpr,
        method: &str,
        args: &[HExpr],
    ) -> Result<IrValue> {
        let need = match method {
            "upper" | "lower" | "trim" | "chars" | "to_int" => 0,
            "find" | "index_of" | "starts_with" | "startsWith" | "ends_with" | "endsWith"
            | "repeat" => 1,
            "sub" | "slice" => 2,
            "replace" => 2,
            // 문자열 배치1 — char_at(s, i) 1인자, substring(sub 별칭) 2인자.
            "char_at" | "charAt" => 1,
            "substring" => 2,
            _ => unreachable!(),
        };
        // 메서드 호출 최소 인자 규약 — 인터프리터/VM처럼 여분 인자를
        // 무시하고 부족할 때만 arity 오류(부족 인자는 eval 전 검사).
        if args.len() < need {
            return self.emit_arity_error(args);
        }
        self.uses_rt = true;
        let recv_e = self.compile_expr(receiver)?;
        let recv = self.coerce(recv_e, VTy::Value)?;
        let sp = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:req_str\"(ptr {})",
            sp, recv.reg
        ));
        // 문자열 인자 → display 바이트 포인터
        let mut str_args: Vec<String> = Vec::new();
        // 정수 인자 → i64
        let mut int_args: Vec<String> = Vec::new();
        for a in args {
            match method {
                "sub" | "slice" | "repeat" | "expandtabs" | "char_at" | "charAt" | "substring" => {
                    let ae = self.compile_expr(a)?;
                    let v = self.coerce(ae, VTy::Value)?;
                    let r = self.fresh();
                    // 인자 변환은 엄격판 — interp/VM의 to_int/int_of는
                    // 문자열을 거부한다(int() 내장만 파싱 허용).
                    self.emit(format!(
                        "  {} = call i64 @\"co:to_int_strict\"(ptr {})",
                        r, v.reg
                    ));
                    int_args.push(r);
                }
                _ => {
                    let ae = self.compile_expr(a)?;
                    let v = self.coerce(ae, VTy::Value)?;
                    let r = self.fresh();
                    self.emit(format!(
                        "  {} = call ptr @\"co:display_str\"(ptr {})",
                        r, v.reg
                    ));
                    str_args.push(r);
                }
            }
        }
        self.emit_str_op(method, sp, str_args, int_args)
    }

    /// 문자열 함수형 래퍼 — `upper("x")` 형태의 호출. 첫 인자가 수신자.
    /// emit_string_method와 동일한 co:str_* 헬퍼를 쓰되 인자는 이미
    /// 컴파일된 IrValue다. arity는 interp/VM builtin의 정확 일치 규약.
    fn emit_string_fn(&mut self, method: &str, compiled: &[IrValue]) -> Result<IrValue> {
        let need = match method {
            "upper" | "lower" | "trim" | "chars" | "to_int" | "lines" | "words" | "capitalize"
            | "title" | "is_alpha" | "is_digit" | "is_alnum" | "is_space" | "trim_start"
            | "trim_end" | "chomp" | "swapcase" | "is_upper" | "is_lower" | "is_ascii"
            | "snake_case" | "camel_case" | "pascal_case" | "kebab_case" => 1,
            "find" | "index_of" | "starts_with" | "ends_with" | "repeat" | "pad" | "center"
            | "count" | "pad_start" | "partition" | "rpartition" | "strip_prefix"
            | "strip_suffix" | "expandtabs" | "common_prefix" | "common_suffix" => 2,
            // 문자열 배치1 — char_at(s, i) 2인자, substring(sub 별칭) 3인자.
            "char_at" => 2,
            "substring" => 3,
            "sub" | "slice" | "replace" => 3,
            _ => unreachable!(),
        };
        if compiled.len() != need {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let recv = self.coerce(compiled[0].clone(), VTy::Value)?;
        let sp = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:req_str\"(ptr {})",
            sp, recv.reg
        ));
        let mut str_args: Vec<String> = Vec::new();
        let mut int_args: Vec<String> = Vec::new();
        for a in &compiled[1..] {
            let v = self.coerce(a.clone(), VTy::Value)?;
            let r = self.fresh();
            if matches!(
                method,
                "sub"
                    | "slice"
                    | "repeat"
                    | "pad"
                    | "center"
                    | "pad_start"
                    | "expandtabs"
                    | "char_at"
                    | "substring"
            ) {
                // 인자 변환은 엄격판 — interp/VM의 to_int/int_of는
                // 문자열을 거부한다(int() 내장만 파싱 허용).
                self.emit(format!(
                    "  {} = call i64 @\"co:to_int_strict\"(ptr {})",
                    r, v.reg
                ));
                int_args.push(r);
            } else {
                self.emit(format!(
                    "  {} = call ptr @\"co:display_str\"(ptr {})",
                    r, v.reg
                ));
                str_args.push(r);
            }
        }
        self.emit_str_op(method, sp, str_args, int_args)
    }

    /// co:str_* 호출 방출 공통부 — 수신자 포인터 sp와 분류된 인자
    /// (문자열 포인터/정수 i64 레지스터명)로 결과 Value를 만든다.
    fn emit_str_op(
        &mut self,
        method: &str,
        sp: String,
        str_args: Vec<String>,
        int_args: Vec<String>,
    ) -> Result<IrValue> {
        // 바이트 결과 → box_str Value
        let box_str = |this: &mut Self, fname: &str, cargs: &str| -> IrValue {
            let r = this.fresh();
            this.emit(format!("  {} = call ptr @\"{}\"({})", r, fname, cargs));
            let b = this.fresh();
            this.emit(format!("  {} = call ptr @\"co:box_str\"(ptr {})", b, r));
            IrValue::new(VTy::Value, b)
        };
        match method {
            "upper" => Ok(box_str(self, "co:str_case", &format!("ptr {}, i64 1", sp))),
            "lower" => Ok(box_str(self, "co:str_case", &format!("ptr {}, i64 0", sp))),
            "trim" => Ok(box_str(self, "co:str_trim", &format!("ptr {}", sp))),
            "sub" | "slice" | "substring" => Ok(box_str(
                self,
                "co:str_sub",
                &format!("ptr {}, i64 {}, i64 {}", sp, int_args[0], int_args[1]),
            )),
            // char_at(s, i) — 음수 인덱스는 len+i 보정 후 str_sub로 1문자열.
            // 보정 후에도 범위 밖이면 str_sub의 oob raise가 그대로 오류가 된다.
            "char_at" | "charAt" => {
                let idx = &int_args[0];
                let cl = self.fresh();
                self.emit(format!("  {} = call i64 @\"co:str_chars\"(ptr {})", cl, sp));
                let neg = self.fresh();
                self.emit(format!("  {} = icmp slt i64 {}, 0", neg, idx));
                let sum = self.fresh();
                self.emit(format!("  {} = add i64 {}, {}", sum, cl, idx));
                let adj = self.fresh();
                self.emit(format!(
                    "  {} = select i1 {}, i64 {}, i64 {}",
                    adj, neg, sum, idx
                ));
                let end = self.fresh();
                self.emit(format!("  {} = add i64 {}, 1", end, adj));
                let s1 = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:str_sub\"(ptr {}, i64 {}, i64 {})",
                    s1, sp, adj, end
                ));
                let b = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:box_str\"(ptr {})", b, s1));
                Ok(IrValue::new(VTy::Value, b))
            }
            "repeat" => Ok(box_str(
                self,
                "co:str_repeat",
                &format!("ptr {}, i64 {}", sp, int_args[0]),
            )),
            "replace" => Ok(box_str(
                self,
                "co:str_replace",
                &format!("ptr {}, ptr {}, ptr {}", sp, str_args[0], str_args[1]),
            )),
            "find" | "index_of" => {
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call i64 @\"co:str_find_idx\"(ptr {}, ptr {})",
                    r, sp, str_args[0]
                ));
                Ok(IrValue::new(VTy::I64, r))
            }
            "to_int" => {
                let r = self.fresh();
                self.emit(format!("  {} = call i64 @\"co:str_to_int\"(ptr {})", r, sp));
                Ok(IrValue::new(VTy::I64, r))
            }
            "starts_with" | "startsWith" | "ends_with" | "endsWith" => {
                let fname = if method.starts_with("starts") {
                    "co:str_starts_at"
                } else {
                    "co:str_ends_with"
                };
                let call_args = if fname == "co:str_starts_at" {
                    format!("ptr {}, i64 0, ptr {}", sp, str_args[0])
                } else {
                    format!("ptr {}, ptr {}", sp, str_args[0])
                };
                let r = self.fresh();
                self.emit(format!("  {} = call i1 @\"{}\"({})", r, fname, call_args));
                let b = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:box_bool\"(i1 {})", b, r));
                Ok(IrValue::new(VTy::Value, b))
            }
            "chars" => {
                let h = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:str_chars_list\"(ptr {})",
                    h, sp
                ));
                let w = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:wrap_list\"(ptr {})", w, h));
                Ok(IrValue::new(VTy::Value, w))
            }
            // 문자열 2차 — lines/words는 리스트, pad/center/capitalize는 문자열.
            "lines" | "words" => {
                let fname = if method == "lines" {
                    "co:str_lines"
                } else {
                    "co:str_words"
                };
                let h = self.fresh();
                self.emit(format!("  {} = call ptr @\"{}\"(ptr {})", h, fname, sp));
                let w = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:wrap_list\"(ptr {})", w, h));
                Ok(IrValue::new(VTy::Value, w))
            }
            "pad" | "center" | "pad_start" => {
                // mode: 0=pad(우측), 1=center, 2=pad_start(좌측).
                let mode = match method {
                    "pad" => "0",
                    "center" => "1",
                    _ => "2",
                };
                Ok(box_str(
                    self,
                    "co:str_pad",
                    &format!("ptr {}, i64 {}, i64 {}", sp, int_args[0], mode),
                ))
            }
            "capitalize" => Ok(box_str(self, "co:str_capitalize", &format!("ptr {}", sp))),
            // 문자열 3차 — count는 i64, title은 문자열.
            "count" => {
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call i64 @\"co:str_count\"(ptr {}, ptr {})",
                    r, sp, str_args[0]
                ));
                Ok(IrValue::new(VTy::I64, r))
            }
            "title" => Ok(box_str(self, "co:str_title", &format!("ptr {}", sp))),
            // 문자열 확장 6차 — trim_*은 co:str_trim_edge(mode 0/1),
            // chomp/swapcase는 전용 헬퍼.
            "trim_start" | "trim_end" => {
                let mode = if method == "trim_start" { "0" } else { "1" };
                Ok(box_str(
                    self,
                    "co:str_trim_edge",
                    &format!("ptr {}, i64 {}", sp, mode),
                ))
            }
            "chomp" => Ok(box_str(self, "co:str_chomp", &format!("ptr {}", sp))),
            "swapcase" => Ok(box_str(self, "co:str_swapcase", &format!("ptr {}", sp))),
            // 문자열 확장 7차 — is_upper/is_lower는 co:str_is_case,
            // is_ascii는 co:str_is_ascii(빈 문자열 true), expandtabs는
            // co:str_expandtabs(탭 정지 열, n<1은 런타임 raise).
            "is_upper" | "is_lower" | "is_ascii" => {
                let (fname, mode) = match method {
                    "is_upper" => ("co:str_is_case", "0"),
                    "is_lower" => ("co:str_is_case", "1"),
                    _ => ("co:str_is_ascii", ""),
                };
                let cargs = if mode.is_empty() {
                    format!("ptr {}", sp)
                } else {
                    format!("ptr {}, i64 {}", sp, mode)
                };
                let r = self.fresh();
                self.emit(format!("  {} = call i64 @\"{}\"({})", r, fname, cargs));
                let c = self.fresh();
                self.emit(format!("  {} = icmp ne i64 {}, 0", c, r));
                let b = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:box_bool\"(i1 {})", b, c));
                Ok(IrValue::new(VTy::Value, b))
            }
            "expandtabs" => {
                // 두 번째 인자는 emit_string_fn이 to_int_strict로
                // int_args[0]에 넣는다 — n<1은 co:str_expandtabs가 raise.
                Ok(box_str(
                    self,
                    "co:str_expandtabs",
                    &format!("ptr {}, i64 {}", sp, int_args[0]),
                ))
            }
            // 문자열 4차 — partition/rpartition은 (before, sep, after)
            // 3-튜플을 wrap_tuple한 %co.value를 그대로 반환.
            "partition" | "rpartition" => {
                let mode = if method == "partition" { "0" } else { "1" };
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:str_partition\"(ptr {}, ptr {}, i64 {})",
                    r, sp, str_args[0], mode
                ));
                self.emit_exc_check();
                Ok(IrValue::new(VTy::Value, r))
            }
            // 문자열 확장 5차 — strip_*은 co:str_strip(mode 0/1) 문자열,
            // is_*는 co:str_is(mode 1-4)의 i64 0/1을 box_bool로.
            "strip_prefix" | "strip_suffix" => {
                let mode = if method == "strip_prefix" { "0" } else { "1" };
                Ok(box_str(
                    self,
                    "co:str_strip",
                    &format!("ptr {}, ptr {}, i64 {}", sp, str_args[0], mode),
                ))
            }
            "is_alpha" | "is_digit" | "is_alnum" | "is_space" => {
                let mode = match method {
                    "is_alpha" => "1",
                    "is_digit" => "2",
                    "is_alnum" => "3",
                    _ => "4",
                };
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call i64 @\"co:str_is\"(ptr {}, i64 {})",
                    r, sp, mode
                ));
                let c = self.fresh();
                self.emit(format!("  {} = icmp ne i64 {}, 0", c, r));
                let b = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:box_bool\"(i1 {})", b, c));
                Ok(IrValue::new(VTy::Value, b))
            }
            // 문자열 확장 8차 — 케이스 변환은 co:str_to_case(mode
            // 0=snake 1=camel 2=pascal 3=kebab), common_prefix/suffix는
            // 문자 경계 보정된 바이트 비교.
            "snake_case" | "camel_case" | "pascal_case" | "kebab_case" => {
                let mode = match method {
                    "snake_case" => "0",
                    "camel_case" => "1",
                    "pascal_case" => "2",
                    _ => "3",
                };
                Ok(box_str(
                    self,
                    "co:str_to_case",
                    &format!("ptr {}, i64 {}", sp, mode),
                ))
            }
            "common_prefix" | "common_suffix" => {
                let fname = if method == "common_prefix" {
                    "co:str_common_prefix"
                } else {
                    "co:str_common_suffix"
                };
                Ok(box_str(
                    self,
                    fname,
                    &format!("ptr {}, ptr {}", sp, str_args[0]),
                ))
            }
            _ => unreachable!(),
        }
    }

    /// Option/Result 비콜백 메서드 — unwrap/unwrap_or/unwrap_err/is_*.
    /// 콜백 메서드(map/and_then/filter/or/map_err)는 미지원(명시 오류).
    fn emit_enum_method(
        &mut self,
        method: &str,
        compiled: &[IrValue],
        args: &[HExpr],
    ) -> Result<IrValue> {
        let need = if method == "unwrap_or" || method == "or" {
            1
        } else {
            0
        };
        // 메서드 호출 최소 인자 규약 — 여분 인자 무시.
        if args.len() < need {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        self.uses_rt = true;
        let v = self.coerce(compiled[0].clone(), VTy::Value)?;
        match method {
            "is_some" | "is_none" | "is_ok" | "is_err" => {
                let (cname, sz) = match method {
                    "is_some" => ("co:rt.s.vsome", 5),
                    "is_none" => ("co:rt.s.vnone", 5),
                    "is_ok" => ("co:rt.s.vok", 3),
                    _ => ("co:rt.s.verr", 4),
                };
                let cp = self.fresh();
                self.emit(format!(
                    "  {} = getelementptr inbounds [{} x i8], ptr @\"{}\", i64 0, i64 0",
                    cp, sz, cname
                ));
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call i1 @\"co:enum_var_is\"(ptr {}, ptr {})",
                    r, v.reg, cp
                ));
                let b = self.fresh();
                self.emit(format!("  {} = call ptr @\"co:box_bool\"(i1 {})", b, r));
                Ok(IrValue::new(VTy::Value, b))
            }
            "unwrap" => {
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:any_unwrap\"(ptr {})",
                    r, v.reg
                ));
                self.emit_exc_check();
                Ok(IrValue::new(VTy::Value, r))
            }
            "unwrap_or" => {
                let d = self.coerce(compiled[1].clone(), VTy::Value)?;
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:any_unwrap_or\"(ptr {}, ptr {})",
                    r, v.reg, d.reg
                ));
                self.emit_exc_check();
                Ok(IrValue::new(VTy::Value, r))
            }
            "unwrap_err" => {
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:any_unwrap_err\"(ptr {})",
                    r, v.reg
                ));
                self.emit_exc_check();
                Ok(IrValue::new(VTy::Value, r))
            }
            // x.or(other) — Some→x, None→other. Result는 런타임이 거부.
            "or" => {
                let d = self.coerce(compiled[1].clone(), VTy::Value)?;
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:opt_or\"(ptr {}, ptr {})",
                    r, v.reg, d.reg
                ));
                self.emit_exc_check();
                Ok(IrValue::new(VTy::Value, r))
            }
            _ => unreachable!(),
        }
    }

    /// enum 박스 동적 생성 — co:wrap_enum 규약(elems[0]=변형명,
    /// elems[1]=타입명, elems[2]=필드). field가 None이면 2원소 변형.
    fn emit_wrap_enum(
        &mut self,
        type_name: &str,
        variant: &str,
        field: Option<IrValue>,
    ) -> Result<IrValue> {
        self.uses_rt = true;
        let n = if field.is_some() { 3 } else { 2 };
        let h = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:list_new\"(i64 {})", h, n));
        for (s, i) in [(variant, 0usize), (type_name, 1)] {
            let cp = self.str_ptr(s);
            let bb = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:box_str\"(ptr {})",
                bb, cp.reg
            ));
            self.emit(format!(
                "  call void @\"co:list_store\"(ptr {}, i64 {}, ptr {})",
                h, i as i64, bb
            ));
        }
        if let Some(f) = field {
            let fb = self.coerce(f, VTy::Value)?;
            self.emit(format!(
                "  call void @\"co:list_store\"(ptr {}, i64 2, ptr {})",
                h, fb.reg
            ));
        }
        let w = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:wrap_enum\"(ptr {})", w, h));
        Ok(IrValue::new(VTy::Value, w))
    }

    /// bare 생성자 값(태그8) — co:wrap_enum_ctor 규약: f1=arity,
    /// f2=list 핸들(elems[0]=변형명, elems[1]=타입명). 호출하면
    /// co:enum_ctor_call이 인자를 받아 변형(tag10)을 만든다.
    fn emit_enum_ctor_value(
        &mut self,
        type_name: co_symbol::SymbolId,
        variant: co_symbol::SymbolId,
        arity: usize,
    ) -> Result<IrValue> {
        self.uses_rt = true;
        let h = self.fresh();
        self.emit(format!("  {} = call ptr @\"co:list_new\"(i64 2)", h));
        for (s, i) in [
            (self.symbols.resolve(variant).to_string(), 0usize),
            (self.symbols.resolve(type_name).to_string(), 1),
        ] {
            let cp = self.str_ptr(&s);
            let bb = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:box_str\"(ptr {})",
                bb, cp.reg
            ));
            self.emit(format!(
                "  call void @\"co:list_store\"(ptr {}, i64 {}, ptr {})",
                h, i as i64, bb
            ));
        }
        let w = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:wrap_enum_ctor\"(ptr {}, i64 {})",
            w, h, arity as i64
        ));
        Ok(IrValue::new(VTy::Value, w))
    }

    /// Option/Result 콜백 메서드 — map/and_then/filter/map_err.
    /// co:enum_variant로 변형을 판별해 적용/전파/오류를 분기한다.
    /// map: Some/Ok→wrap(f(x)), None/Err→자기 자신.
    /// and_then: Some/Ok→f(x) 그대로(이미 Option/Result), None/Err→자신.
    /// filter(Option만): Some→truthy(f(옵션 전체))?자신:None, None→자신.
    /// map_err(Result만): Err→Err(f(e)), Ok→자신.
    fn emit_enum_hof(
        &mut self,
        method: &str,
        recv: IrValue,
        f: IrValue,
        _other: Option<IrValue>,
    ) -> Result<IrValue> {
        self.uses_rt = true;
        let recv = self.coerce(recv, VTy::Value)?;
        let vc = self.fresh();
        self.emit(format!(
            "  {} = call i64 @\"co:enum_variant\"(ptr {})",
            vc, recv.reg
        ));
        // 결과 병합 슬롯 — 모든 생존 분기가 박스 ptr을 저장한다.
        let slot = self.fresh();
        self.emit_alloca(&slot, "ptr");
        let end_l = self.fresh_label("ehof.end");
        let apply_l = self.fresh_label("ehof.apply");
        let ident_l = self.fresh_label("ehof.ident");
        let bad_l = self.fresh_label("ehof.bad");
        let dispatch_l = self.fresh_label("ehof.dispatch");
        // 적용/전파 변형 집합 — 나머지(0 또는 교차 타입)는 bad.
        // map/and_then: apply={1,3} ident={2,4}; filter: apply={1}
        // ident={2}; map_err: apply={4} ident={3}.
        let eq = |s: &mut Self, n: i64| -> String {
            let c = s.fresh();
            s.emit(format!("  {} = icmp eq i64 {}, {}", c, vc, n));
            c
        };
        let (apply_conds, ident_conds): (Vec<String>, Vec<String>) = match method {
            "map" | "and_then" => (
                vec![eq(self, 1), eq(self, 3)],
                vec![eq(self, 2), eq(self, 4)],
            ),
            "filter" => (vec![eq(self, 1)], vec![eq(self, 2)]),
            "map_err" => (vec![eq(self, 4)], vec![eq(self, 3)]),
            _ => unreachable!(),
        };
        let or_chain = |s: &mut Self, parts: &[String]| -> String {
            let mut it = parts.iter();
            let mut acc = it.next().unwrap().clone();
            for p in it {
                let o = s.fresh();
                s.emit(format!("  {} = or i1 {}, {}", o, acc, p));
                acc = o;
            }
            acc
        };
        let apply_c = or_chain(self, &apply_conds);
        let ident_c = or_chain(self, &ident_conds);
        // bad = !(apply || ident)
        let any = self.fresh();
        self.emit(format!("  {} = or i1 {}, {}", any, apply_c, ident_c));
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            any, dispatch_l, bad_l
        ));

        // dispatch: apply vs ident
        self.start_block(dispatch_l);
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            apply_c, apply_l, ident_l
        ));

        // ident — 자기 자신 전파.
        self.start_block(ident_l);
        self.emit(format!("  store ptr {}, ptr {}", recv.reg, slot));
        self.emit_term(format!("  br label %{}", end_l));

        // bad — enum 타입 아님 또는 교차 메서드.
        self.start_block(bad_l);
        self.emit("  call void @\"co:raise\"(ptr @\"co:rt.msg.enumty\")");
        self.emit_raise_divert();

        // apply — 메서드별 작업.
        self.start_block(apply_l);
        match method {
            "map" => {
                // 페이로드 추출 → f(x) → 같은 변형으로 재포장.
                let payload = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:enum_field0\"(ptr {})",
                    payload, recv.reg
                ));
                let res =
                    self.emit_indirect_call(f.clone(), &[IrValue::new(VTy::Value, payload)])?;
                // vc==1 → Option/"Some", vc==3 → Result/"Ok".
                let is_some = self.fresh();
                self.emit(format!("  {} = icmp eq i64 {}, 1", is_some, vc));
                let w1_l = self.fresh_label("ehof.wsome");
                let w2_l = self.fresh_label("ehof.wok");
                let wend_l = self.fresh_label("ehof.wend");
                self.emit_term(format!(
                    "  br i1 {}, label %{}, label %{}",
                    is_some, w1_l, w2_l
                ));
                self.start_block(w1_l);
                let w = self.emit_wrap_enum("Option", "Some", Some(res.clone()))?;
                self.emit(format!("  store ptr {}, ptr {}", w.reg, slot));
                self.emit_term(format!("  br label %{}", wend_l));
                self.start_block(w2_l);
                let w = self.emit_wrap_enum("Result", "Ok", Some(res.clone()))?;
                self.emit(format!("  store ptr {}, ptr {}", w.reg, slot));
                self.emit_term(format!("  br label %{}", wend_l));
                self.start_block(wend_l);
                let rb = self.fresh();
                self.emit(format!("  {} = load ptr, ptr {}", rb, slot));
                self.emit_term(format!("  br label %{}", end_l));
            }
            "and_then" => {
                // 페이로드 → f(x) 결과가 이미 Option/Result — 그대로 전파.
                let payload = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:enum_field0\"(ptr {})",
                    payload, recv.reg
                ));
                let res =
                    self.emit_indirect_call(f.clone(), &[IrValue::new(VTy::Value, payload)])?;
                self.emit(format!("  store ptr {}, ptr {}", res.reg, slot));
                self.emit_term(format!("  br label %{}", end_l));
            }
            "filter" => {
                // Some(o) → truthy(f(o))?자신:None. interp는 옵션 전체를 전달.
                let truth_l = self.fresh_label("ehof.ftruth");
                let fals_l = self.fresh_label("ehof.ffals");
                let fend_l = self.fresh_label("ehof.fend");
                let res = self.emit_indirect_call(f.clone(), std::slice::from_ref(&recv))?;
                let tr = self.fresh();
                self.emit(format!(
                    "  {} = call i1 @\"co:truthy\"(ptr {})",
                    tr, res.reg
                ));
                self.emit_term(format!(
                    "  br i1 {}, label %{}, label %{}",
                    tr, truth_l, fals_l
                ));
                self.start_block(truth_l);
                self.emit(format!("  store ptr {}, ptr {}", recv.reg, slot));
                self.emit_term(format!("  br label %{}", fend_l));
                self.start_block(fals_l);
                let w = self.emit_wrap_enum("Option", "None", None)?;
                self.emit(format!("  store ptr {}, ptr {}", w.reg, slot));
                self.emit_term(format!("  br label %{}", fend_l));
                self.start_block(fend_l);
                let rb = self.fresh();
                self.emit(format!("  {} = load ptr, ptr {}", rb, slot));
                self.emit_term(format!("  br label %{}", end_l));
            }
            "map_err" => {
                // Err(e) → Err(f(e)), Ok는 ident로 이미 처리.
                let payload = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:enum_field0\"(ptr {})",
                    payload, recv.reg
                ));
                let res =
                    self.emit_indirect_call(f.clone(), &[IrValue::new(VTy::Value, payload)])?;
                let w = self.emit_wrap_enum("Result", "Err", Some(res.clone()))?;
                self.emit(format!("  store ptr {}, ptr {}", w.reg, slot));
                self.emit_term(format!("  br label %{}", end_l));
            }
            _ => unreachable!(),
        }

        self.start_block(end_l);
        let rb = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", rb, slot));
        Ok(IrValue::new(VTy::Value, rb))
    }

    /// `xs.map(f)`/`xs.filter(f)` 동적 디스패치 — 수신자 태그가 10(enum)이면
    /// Option/Result 콜백 경로, 아니면 리스트 HOF. 결과는 박스 ptr 슬롯으로
    /// 병합한다(if 표현식의 mix_slot과 동일 규약).
    fn emit_enum_or_list_hof(&mut self, method: &str, compiled: &[IrValue]) -> Result<IrValue> {
        self.uses_rt = true;
        let recv = self.coerce(compiled[0].clone(), VTy::Value)?;
        let tg = self.fresh();
        self.emit(format!(
            "  {} = getelementptr inbounds %co.value, ptr {}, i32 0, i32 0",
            tg, recv.reg
        ));
        let tag = self.fresh();
        self.emit(format!("  {} = load i64, ptr {}", tag, tg));
        let is_enum = self.fresh();
        self.emit(format!("  {} = icmp eq i64 {}, 10", is_enum, tag));
        let slot = self.fresh();
        self.emit_alloca(&slot, "ptr");
        let enum_l = self.fresh_label("ehof.denum");
        let list_l = self.fresh_label("ehof.dlist");
        let end_l = self.fresh_label("ehof.dend");
        self.emit_term(format!(
            "  br i1 {}, label %{}, label %{}",
            is_enum, enum_l, list_l
        ));

        self.start_block(enum_l);
        let ev = self.emit_enum_hof(method, recv.clone(), compiled[1].clone(), None)?;
        let evb = self.coerce(ev, VTy::Value)?;
        self.emit(format!("  store ptr {}, ptr {}", evb.reg, slot));
        self.emit_term(format!("  br label %{}", end_l));

        self.start_block(list_l);
        let lv = self.emit_builtin_hof(method, compiled)?;
        let lvb = self.coerce(lv, VTy::Value)?;
        self.emit(format!("  store ptr {}, ptr {}", lvb.reg, slot));
        self.emit_term(format!("  br label %{}", end_l));

        self.start_block(end_l);
        let rb = self.fresh();
        self.emit(format!("  {} = load ptr, ptr {}", rb, slot));
        Ok(IrValue::new(VTy::Value, rb))
    }

    /// mutating 내장 메서드 — `xs.push(v)`/`xs.pop()`/`m.insert(k,v)`.
    /// 인터프리터 try_mutating_method와 동일하게 Var 수신자의 바인딩을
    /// 재작성한다: 리스트는 co:list_push/list_take의 새 박스를 슬롯에
    /// 저장하고(값 의미론 — clone-on-write), 맵은 clone_box 깊은 복제
    /// 뒤 co:map_put으로 갱신한다. 비Var 수신자는 명시 오류.
    fn compile_mutating_method(
        &mut self,
        receiver: &HExpr,
        method: &str,
        args: &[HExpr],
    ) -> Result<IrValue> {
        // 비Var 수신자 — 인터프리터 lookup_method의 함수형 폴백과 동일:
        // push/append는 새 리스트를 "반환"하고(변수 갱신 없음), pop/insert는
        // lookup_method에 없어 오류. pop/insert는 아래 match의 비Var 분기에서
        // 명시 오류로 처리한다.
        let HExpr::Var { name, .. } = receiver else {
            if method == "push" || method == "append" {
                let v = self.compile_expr(receiver)?;
                let v = self.coerce(v, VTy::Value)?;
                let mut boxp = v.reg;
                for a in args {
                    let av = self.compile_expr(a)?;
                    let av = self.coerce(av, VTy::Value)?;
                    let np = self.fresh();
                    self.emit(format!(
                        "  {} = call ptr @\"co:list_push\"(ptr {}, ptr {})",
                        np, boxp, av.reg
                    ));
                    self.emit_exc_check();
                    boxp = np;
                }
                return Ok(IrValue::new(VTy::Value, boxp));
            }
            return Err(LlvmError::Unsupported(format!(
                "mutating method '{}' on non-variable receiver",
                method
            )));
        };
        // 지역 슬롯 또는 가변 전역 저장소(@co:gN) — 대입 경로와 동일하게
        // `load/store ty, ptr <name>` 규약이라 Slot으로 통합한다.
        // 전역 미해석 시에만 builtin 섀도 슬롯을 시도한다.
        let slot = match self.locals.get(name).cloned() {
            Some(s) => s,
            None => {
                let mut gs = self.mutable_globals.get(name).map(|(_, gname, gty)| Slot {
                    alloca: gname.clone(),
                    ty: *gty,
                });
                if gs.is_none() {
                    gs = self.builtin_shadow_slot(*name);
                }
                match gs {
                    Some(s) => s,
                    None => {
                        return Err(LlvmError::UnknownFunction(format!(
                            "unknown variable '{}'",
                            self.symbols.resolve(*name)
                        )))
                    }
                }
            }
        };
        if slot.ty != VTy::Value {
            // 비컬렉션 수신자의 변형 메서드 — 인터프리터는 인자를
            // 평가한 뒤 메서드 조회에서 실패하므로 부수효과 보존을
            // 위해 args를 먼저 컴파일하고 raise.
            for a in args {
                let _ = self.compile_expr(a)?;
            }
            return Ok(self.emit_type_error(&format!(
                "mutating method '{}' on non-collection value",
                method
            )));
        }
        // 현재 박스 로드 — 컬렉션 Value 슬롯은 ptr to %co.value.
        // builtin 섀도 전역(미선언 builtin 이름 대입)은 미대입 시 null —
        // builtin 값이라 mutating method가 성립하지 않는다. 인터프리터/
        // VM의 "no method" 런타임 오류와 동일하게 null 경로에 raise를 둔다
        // (null 박스를 co:list_push 등에 넘기면 세그폴트).
        let cur = if self.shadow_canon.contains_key(name) {
            let gv = self.fresh();
            self.emit(format!("  {} = load ptr, ptr {}", gv, slot.alloca));
            let isnull = self.fresh();
            self.emit(format!("  {} = icmp eq ptr {}, null", isnull, gv));
            let null_l = self.fresh_label("shm.null");
            let ok_l = self.fresh_label("shm.ok");
            self.emit_term(format!(
                "  br i1 {}, label %{}, label %{}",
                isnull, null_l, ok_l
            ));
            self.start_block(null_l);
            let _ = self.emit_type_error(&format!(
                "mutating method '{}' on non-collection value",
                method
            ));
            self.emit_term("  unreachable");
            self.start_block(ok_l);
            gv
        } else {
            let c = self.fresh();
            self.emit(format!("  {} = load ptr, ptr {}", c, slot.alloca));
            c
        };
        match method {
            "push" | "append" => {
                // 다중 인자 — co:list_push는 새 리스트를 반환하므로 체인.
                let mut boxp = cur;
                for a in args {
                    let av = self.compile_expr(a)?;
                    let av = self.coerce(av, VTy::Value)?;
                    let np = self.fresh();
                    self.emit(format!(
                        "  {} = call ptr @\"co:list_push\"(ptr {}, ptr {})",
                        np, boxp, av.reg
                    ));
                    self.emit_exc_check();
                    boxp = np;
                }
                self.emit(format!("  store ptr {}, ptr {}", boxp, slot.alloca));
                self.emit_unit_box()
            }
            "pop" => {
                if !args.is_empty() {
                    return self.emit_arity_error(args);
                }
                self.uses_rt = true;
                // popped = 마지막 원소 복제, newlist = 앞 len-1개.
                let popped = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:list_pop\"(ptr {})",
                    popped, cur
                ));
                self.emit_exc_check();
                let len = self.fresh();
                self.emit(format!("  {} = call i64 @\"co:len\"(ptr {})", len, cur));
                let nl = self.fresh();
                self.emit(format!("  {} = sub i64 {}, 1", nl, len));
                let newlist = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:list_take\"(ptr {}, i64 {})",
                    newlist, cur, nl
                ));
                self.emit_exc_check();
                self.emit(format!("  store ptr {}, ptr {}", newlist, slot.alloca));
                Ok(IrValue::new(VTy::Value, popped))
            }
            "insert" => {
                if args.len() != 2 {
                    return self.emit_arity_error(args);
                }
                self.uses_rt = true;
                // 키는 인터프리터 expr_display_key와 동일하게 str() 정규화.
                let keyv = self.compile_expr(&args[0])?;
                let keyv = self.coerce(keyv, VTy::Value)?;
                let keystr = self.emit_builtin_str(&[keyv])?;
                let keyptr = self.coerce(keystr, VTy::Ptr)?;
                let valv = self.compile_expr(&args[1])?;
                let valv = self.coerce(valv, VTy::Value)?;
                // co:map_insert가 깊은 복제+구조체 거부+삽입을 수행 —
                // 반환된 새 박스를 슬롯에 저장한다(값 의미론).
                let newbox = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:map_insert\"(ptr {}, ptr {}, ptr {})",
                    newbox, cur, keyptr.reg, valv.reg
                ));
                self.emit_exc_check();
                self.emit(format!("  store ptr {}, ptr {}", newbox, slot.alloca));
                self.emit_unit_box()
            }
            // m.remove(k) — 맵 전용(인터프리터 try_mutating_method와 동일).
            // co:map_remove_box가 키를 뺀 새 맵 박스를, co:map_removed_val이
            // 제거된 값을 반환 — 둘 다 원본을 변경하지 않는 순수 함수라
            // 두 번 호출해도 안전하다.
            "remove" => {
                // 메서드 호출 최소 인자 규약 — 여분 인자 무시
                // (인터프리터 try_mutating_method의 first() 규약과 동일).
                if args.is_empty() {
                    return self.emit_arity_error(args);
                }
                self.uses_rt = true;
                let keyv = self.compile_expr(&args[0])?;
                let keyv = self.coerce(keyv, VTy::Value)?;
                let keystr = self.emit_builtin_str(&[keyv])?;
                let keyptr = self.coerce(keystr, VTy::Ptr)?;
                let newbox = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:map_remove_box\"(ptr {}, ptr {})",
                    newbox, cur, keyptr.reg
                ));
                self.emit_exc_check();
                let removed = self.fresh();
                self.emit(format!(
                    "  {} = call ptr @\"co:map_removed_val\"(ptr {}, ptr {})",
                    removed, cur, keyptr.reg
                ));
                self.emit_exc_check();
                self.emit(format!("  store ptr {}, ptr {}", newbox, slot.alloca));
                Ok(IrValue::new(VTy::Value, removed))
            }
            _ => Err(LlvmError::Unsupported(format!(
                "mutating method '{}' unsupported",
                method
            ))),
        }
    }

    /// 표현식의 구조체 타입명 심볼을 정적으로 추론한다 —
    /// StructLiteral은 직접, Var는 local_types, Call/Method는 반환
    /// 타입의 named/pseudo TypeId를 통해 해석한다. 미해석 메서드
    /// 호출의 impl 해석과 `let` 바인딩의 타입 전파가 공유한다.
    fn expr_type_name_sym(&self, e: &HExpr) -> Option<co_symbol::SymbolId> {
        match e {
            HExpr::StructLiteral { name, .. } => Some(*name),
            // `Color::Red.m()` / `Color::Rgb(..).m()` — enum 생성자
            // 표현식의 수신자 타입은 선언된 enum 이름.
            HExpr::EnumConstruct { type_name, .. } => Some(*type_name),
            HExpr::Var { name, .. } => self
                .local_types
                .get(name)
                .copied()
                // 전역 변수 — `static c: Counter`의 `c.m()` 해석용.
                .or_else(|| {
                    self.global_type_ids
                        .get(name)
                        .and_then(|t| self.type_name_sym(*t))
                }),
            // `r[0].m()` / `m["k"].m()` — 인덱스 결과의 타입은 컨테이너의
            // 원소 타입과 같다(Array/Map 리터럴·local_elem_types 경유).
            // `o.inner.m()` — 필드 접근 결과의 타입. Field.type_id는
            // HIR이 채우지 않는 경우가 있어 struct_fields 선언 테이블을
            // 우선하고, 없으면 type_id로 폴백한다.
            HExpr::Field {
                object,
                field,
                type_id,
                ..
            } => {
                let obj = self.expr_type_name_sym(object)?;
                self.struct_fields
                    .get(&(obj, *field))
                    .copied()
                    .or(Some(*type_id))
                    .and_then(|t| self.type_name_sym(t))
            }
            HExpr::Index { object, .. } => self.expr_elem_type_name_sym(object),
            HExpr::Call { func, .. } => match func.as_ref() {
                HExpr::Var { name, .. } => {
                    let key = self.symbols.resolve(*name).to_string();
                    self.fn_ret_ty
                        .get(&key)
                        .and_then(|t| self.type_name_sym(*t))
                }
                _ => None,
            },
            HExpr::Method {
                receiver,
                method,
                resolved_impl,
                ..
            } => {
                let t = (*resolved_impl)
                    .or_else(|| self.resolve_method_by_local_type(receiver.as_ref(), *method))
                    // 수신자가 비Var 표현식(`mk().m()`, 체인)이어도
                    // 재귀적으로 타입을 추론해 impl을 해석한다.
                    .or_else(|| {
                        let ty_sym = self.expr_type_name_sym(receiver.as_ref())?;
                        self.find_impl_target(TypeId(900_000u32.wrapping_add(ty_sym.0)), *method)
                    });
                t.and_then(|mt| {
                    self.impls
                        .get(mt.impl_index)
                        .and_then(|imp| imp.methods.get(mt.method_index))
                        .and_then(|m| self.type_name_sym(m.return_type))
                })
            }
            _ => None,
        }
    }

    /// 컬렉션 표현식의 "원소" 구조체 타입 심볼 — `let ps = [Pt{..}]`의
    /// ps, `for p in ps`의 p에 대해 원소 타입을 추적한다. Array 리터럴은
    /// 첫 원소의 타입, Var는 local_elem_types 전파, Call/Method는 반환
    /// TypeId가 List/Array/Slice면 원소 TypeId를 분해한다.
    fn expr_elem_type_name_sym(&self, e: &HExpr) -> Option<co_symbol::SymbolId> {
        match e {
            // 원소 타입은 모든 원소가 같은 구조체 타입일 때만 기록한다 —
            // 이종 리스트 `[P{..}, Q{..}]`의 첫 원소 타입으로 정적 디스패치
            // 하면 `e.show()`가 런타임 타입과 무관하게 첫 impl로 고정되어
            // 인터프리터/VM의 동적 디스패치와 발산한다(미기록 → dyn 경로).
            HExpr::Array { elements, .. } => {
                let mut it = elements.iter().map(|el| self.expr_type_name_sym(el));
                match it.next() {
                    Some(first @ Some(_)) if it.all(|s| s == first) => first,
                    _ => None,
                }
            }
            // 맵 인덱스(`m["k"].m()`)의 값 타입 — 모든 엔트리 값이
            // 같은 구조체 타입일 때만 첫 엔트리 값으로 추론(배열과 동일 규칙).
            HExpr::Map { entries, .. } => {
                let mut it = entries.iter().map(|(_, v)| self.expr_type_name_sym(v));
                match it.next() {
                    Some(first @ Some(_)) if it.all(|s| s == first) => first,
                    _ => None,
                }
            }
            HExpr::Var { name, .. } => self
                .local_elem_types
                .get(name)
                .copied()
                // 전역 List<Struct>의 원소 타입 — `static ps: List<P>`의
                // `ps[0].m()` 해석용.
                .or_else(|| {
                    self.global_type_ids
                        .get(name)
                        .and_then(|t| self.ret_ty_elem_name_sym(*t))
                }),
            HExpr::Call { func, .. } => match func.as_ref() {
                HExpr::Var { name, .. } => {
                    let key = self.symbols.resolve(*name).to_string();
                    self.fn_ret_ty
                        .get(&key)
                        .and_then(|t| self.ret_ty_elem_name_sym(*t))
                }
                _ => None,
            },
            HExpr::Method {
                receiver,
                method,
                resolved_impl,
                ..
            } => {
                let mt = (*resolved_impl)
                    .or_else(|| self.resolve_method_by_local_type(receiver.as_ref(), *method))
                    .or_else(|| {
                        let ty_sym = self.expr_type_name_sym(receiver.as_ref())?;
                        self.find_impl_target(TypeId(900_000u32.wrapping_add(ty_sym.0)), *method)
                    })?;
                let ret_ty = self
                    .impls
                    .get(mt.impl_index)
                    .and_then(|imp| imp.methods.get(mt.method_index))
                    .map(|m| m.return_type)?;
                self.ret_ty_elem_name_sym(ret_ty)
            }
            _ => None,
        }
    }

    /// Option/Result 생성자(`Some(x)`/`Ok(x)`)의 페이로드 구조체 타입
    /// 심볼 — `let o = Some(P{..})`의 o를 `match o { Some(p) => .. }`에서
    /// p의 타입으로 쓴다. `Err`는 에러 타입이라 성공 페이로드와 달라
    /// 추적하지 않는다(잘못된 impl 해석 방지). Var는
    /// local_payload_types 전파.
    fn expr_payload_type_name_sym(&self, e: &HExpr) -> Option<co_symbol::SymbolId> {
        match e {
            HExpr::EnumConstruct { variant, args, .. }
                if args.len() == 1 && matches!(self.symbols.resolve(*variant), "Some" | "Ok") =>
            {
                self.expr_type_name_sym(&args[0])
            }
            HExpr::Var { name, .. } => self.local_payload_types.get(name).copied(),
            _ => None,
        }
    }

    /// 반환/컬렉션 TypeId가 List/Array/Slice면 원소 TypeId의 타입명 심볼.
    fn ret_ty_elem_name_sym(&self, ty: TypeId) -> Option<co_symbol::SymbolId> {
        // ERROR(u32::MAX)·의사 TypeId(>=900_000)는 TypeTable 범위 밖 —
        // get()이 패닉하므로 먼저 걸러낸다.
        if ty == TypeId::ERROR || ty.0 >= 900_000 {
            return None;
        }
        let table = self.types_table?;
        let elem = match &table.get(ty).data {
            co_type::TypeData::List(e)
            | co_type::TypeData::Slice(e)
            | co_type::TypeData::Array(e, _) => *e,
            _ => return None,
        };
        self.type_name_sym(elem)
    }

    /// TypeId → 타입명 심볼 — impl.target/StructLiteral의 의사
    /// TypeId(>=900_000)는 직접 환산하고, TypeTable named TypeId는
    /// types_table이 주어졌을 때 이름 문자열로 심볼을 조회한다.
    fn type_name_sym(&self, ty: TypeId) -> Option<co_symbol::SymbolId> {
        if ty == TypeId::ERROR {
            return None;
        }
        if ty.0 >= 900_000 {
            return Some(co_symbol::SymbolId(ty.0 - 900_000));
        }
        let table = self.types_table?;
        match &table.get(ty).data {
            co_type::TypeData::Named { name, .. } => self.symbols.get(name),
            _ => None,
        }
    }

    /// `local_types`에 기록된 수신자 지역의 구조체 타입으로 impl을 찾아
    /// MethodTarget을 합성한다. inherent impl 우선, trait impl은 후순위 —
    /// desugar::resolve_trait_methods와 동일한 우선순위 규칙.
    fn resolve_method_by_local_type(
        &self,
        receiver: &HExpr,
        method: co_symbol::SymbolId,
    ) -> Option<co_hir::desugar::MethodTarget> {
        let HExpr::Var { name, .. } = receiver else {
            return None;
        };
        // 지역 타입 우선, 없으면 전역 선언 타입 — `static c: Counter`의
        // `c.m()`도 impl을 이름으로 해석한다.
        let ty_sym = self.local_types.get(name).copied().or_else(|| {
            self.global_type_ids
                .get(name)
                .and_then(|t| self.type_name_sym(*t))
        })?;
        // HIR lower의 의사 TypeId 규약: TypeId(900_000 + type_name_sym).
        self.find_impl_target(TypeId(900_000u32.wrapping_add(ty_sym.0)), method)
    }

    /// 의사 TypeId(900_000 + 타입명 심볼)와 메서드명으로 impl 테이블을
    /// 검색한다 — inherent 우선, trait impl 후순위(desugar와 동일 규칙).
    fn find_impl_target(
        &self,
        target_ty: TypeId,
        method: co_symbol::SymbolId,
    ) -> Option<co_hir::desugar::MethodTarget> {
        let find = |inherent: bool| {
            self.impls.iter().enumerate().find_map(|(i, imp)| {
                let matches = imp.target == target_ty
                    && imp.is_inherent_impl() == inherent
                    && imp.find_method_index(method).is_some();
                matches.then(|| co_hir::desugar::MethodTarget {
                    impl_index: i,
                    method_index: imp.find_method_index(method).unwrap(),
                })
            })
        };
        find(true).or_else(|| find(false))
    }

    /// `co:closure_display_name(i64 idx) -> ptr` — 클로저 레지스트리
    /// 인덱스로 객체를 찾아 fnptr(field 2)을 알려진 thunk/builtin-thunk
    /// 함수 주소와 비교한다. 매칭되면 인터프리터 display 문자열
    /// (`fn(name)`/`builtin(name)`)의 상수 포인터를, 아니면 null을
    /// 반환한다 — 호출부는 null을 "closure"로 폴백한다.
    fn closure_display_helper_ir(&self) -> String {
        let pairs = &self.closure_display_pairs;
        let mut out = String::new();
        // 표시 문자열 상수 — str_globals 플러시 이후라 자체
        // 네임스페이스(co:cdisp.N)를 쓴다.
        let mut globs = String::new();
        let mut checks = String::new();
        for (i, (fnptr, text)) in pairs.iter().enumerate() {
            let bytes = escape_bytes(text);
            let len = text.len() + 1;
            globs.push_str(&format!(
                "@\"co:cdisp.{}\" = private unnamed_addr constant [{} x i8] c\"{}\\00\"\n",
                i, len, bytes
            ));
            checks.push_str(&format!(
                "  %m{} = icmp eq ptr %cfn, {}\n  br i1 %m{}, label %r{}, label %nc{}\n",
                i, fnptr, i, i, i
            ));
            checks.push_str(&format!(
                "r{}:\n  %g{} = getelementptr [{} x i8], ptr @\"co:cdisp.{}\", i64 0, i64 0\n  ret ptr %g{}\nnc{}:\n",
                i, i, len, i, i, i
            ));
        }
        out.push_str(&globs);
        out.push_str(
            "define ptr @\"co:closure_display_name\"(i64 %idx) {\nentry:\n  %clen = load i64, ptr @\"co:clo.len\"\n  %cneg = icmp slt i64 %idx, 0\n  %coob = icmp uge i64 %idx, %clen\n  %cbad = or i1 %cneg, %coob\n  br i1 %cbad, label %cnull, label %cget\ncget:\n  %ctab = load ptr, ptr @\"co:clo.tab\"\n  %cslot = getelementptr i64, ptr %ctab, i64 %idx\n  %cpi = load i64, ptr %cslot\n  %cobj = inttoptr i64 %cpi to ptr\n  %cfp = getelementptr { i64, i64, ptr }, ptr %cobj, i64 0, i32 2\n  %cfn = load ptr, ptr %cfp\n",
        );
        out.push_str(&checks);
        out.push_str("  ret ptr null\ncnull:\n  ret ptr null\n}\n");
        out
    }

    fn emit_native(&mut self, native: NativeFn, args: &[IrValue]) -> Result<IrValue> {
        if args.len() != 1 {
            return Ok(self.emit_type_error("wrong argument count"));
        }
        let arg = &args[0];

        // 클로저 값은 i64 객체 핸들 — co:closure_display_name이
        // thunk/builtin thunk의 fnptr을 해석해 `fn(name)`/`builtin(name)`
        // 을 반환하고, 람다/미등록 callable은 null → "closure" 폴백
        // (interp/VM display와 동일 규약). Value 박스는 아래 print_value의
        // tag13 경로가 동일 출력을 만들므로 i64 핸들만 이 경로를 탄다.
        if arg.ty == VTy::I64 && arg.clos.is_some() {
            self.uses_rt = true;
            let cn = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:closure_display_name\"(i64 {})",
                cn, arg.reg
            ));
            let has = self.fresh();
            self.emit(format!("  {} = icmp ne ptr {}, null", has, cn));
            let clo = self.intern_str("closure");
            let cp = self.fresh();
            self.emit(format!(
                "  {} = getelementptr inbounds [8 x i8], ptr {}, i64 0, i64 0",
                cp, clo
            ));
            let sel = self.fresh();
            self.emit(format!(
                "  {} = select i1 {}, ptr {}, ptr {}",
                sel, has, cn, cp
            ));
            if self.is_wasm() {
                let nl: i32 = if native.is_println() { 1 } else { 0 };
                self.emit(format!(
                    "  call void @\"co:print\"(ptr {}, i32 {})",
                    sel, nl
                ));
            } else {
                let fmt_text = if native.is_println() { "%s\n" } else { "%s" };
                let fmtg = self.intern_str(fmt_text);
                let fmtp = self.fresh();
                self.emit(format!(
                    "  {} = getelementptr inbounds [{} x i8], ptr {}, i64 0, i64 0",
                    fmtp,
                    fmt_text.len() + 1,
                    fmtg
                ));
                let r = self.fresh();
                self.emit(format!(
                    "  {} = call i32 (ptr, ...) @printf(ptr {}, ptr {})",
                    r, fmtp, sel
                ));
            }
            return self.emit_unit_box();
        }

        // 동적 값 박스 출력: 런타임 헬퍼가 태그별로 포맷한다.
        if arg.ty == VTy::Value {
            self.uses_rt = true;
            let nl: i32 = if native.is_println() { 1 } else { 0 };
            self.emit(format!(
                "  call void @\"co:print_value\"(ptr {}, i32 {})",
                arg.reg, nl
            ));
            return self.emit_unit_box();
        }

        // WASM mode: route through the WASI fd_write helpers.
        if self.is_wasm() {
            let nl: i32 = if native.is_println() { 1 } else { 0 };
            match arg.ty {
                VTy::Ptr => {
                    self.emit(format!(
                        r#"  call void @"co:print"(ptr {}, i32 {})"#,
                        arg.reg, nl
                    ));
                }
                VTy::I64 => {
                    self.emit(format!(
                        r#"  call void @"co:print_int"(i64 {}, i32 {})"#,
                        arg.reg, nl
                    ));
                }
                VTy::I1 => {
                    // select between "true"/"false" string globals, then print_str.
                    let true_s = if native.is_println() {
                        "true\n"
                    } else {
                        "true"
                    };
                    let false_s = if native.is_println() {
                        "false\n"
                    } else {
                        "false"
                    };
                    let true_g = self.intern_str(true_s);
                    let false_g = self.intern_str(false_s);
                    let tp = self.fresh();
                    self.emit(format!(
                        "  {} = getelementptr inbounds [{} x i8], ptr {}, i64 0, i64 0",
                        tp,
                        true_s.len() + 1,
                        true_g
                    ));
                    let fp = self.fresh();
                    self.emit(format!(
                        "  {} = getelementptr inbounds [{} x i8], ptr {}, i64 0, i64 0",
                        fp,
                        false_s.len() + 1,
                        false_g
                    ));
                    let sel = self.fresh();
                    self.emit(format!(
                        "  {} = select i1 {}, ptr {}, ptr {}",
                        sel, arg.reg, tp, fp
                    ));
                    self.emit(format!(r#"  call void @"co:print"(ptr {}, i32 0)"#, sel));
                }
                VTy::I32 => {
                    // char — co:box_char로 태그3 박스 후 print_value에
                    // 맡긴다. print_value의 pchar가 UTF-8 인코딩하므로
                    // 비ASCII도 인터프리터와 동일하게 출력된다.
                    self.uses_rt = true;
                    let cbox = self.fresh();
                    self.emit(format!(
                        "  {} = call ptr @\"co:box_char\"(i32 {})",
                        cbox, arg.reg
                    ));
                    self.emit(format!(
                        "  call void @\"co:print_value\"(ptr {}, i32 {})",
                        cbox, nl
                    ));
                }
                VTy::F64 => {
                    self.uses_rt = true;
                    let s = self.fresh();
                    self.emit(format!(
                        "  {} = call ptr @\"co:dtoa\"(double {})",
                        s, arg.reg
                    ));
                    self.emit(format!(r#"  call void @"co:print"(ptr {}, i32 {})"#, s, nl));
                }
                // Value는 위의 조기 분기에서 처리되지만 매치 완전성을 위해 유지.
                VTy::Value => {
                    self.uses_rt = true;
                    self.emit(format!(
                        r#"  call void @"co:print_value"(ptr {}, i32 {})"#,
                        arg.reg, nl
                    ));
                }
            }
            return self.emit_unit_box();
        }

        // Bool: select between "true"/"false" strings and print directly.
        if arg.ty == VTy::I1 {
            let true_g = self.intern_str(if native.is_println() {
                "true\n"
            } else {
                "true"
            });
            let false_g = self.intern_str(if native.is_println() {
                "false\n"
            } else {
                "false"
            });
            let tp = self.fresh();
            self.emit(format!(
                "  {} = getelementptr inbounds [{} x i8], ptr {}, i64 0, i64 0",
                tp,
                if native.is_println() {
                    "true\n".len() + 1
                } else {
                    "true".len() + 1
                },
                true_g
            ));
            let fp = self.fresh();
            self.emit(format!(
                "  {} = getelementptr inbounds [{} x i8], ptr {}, i64 0, i64 0",
                fp,
                if native.is_println() {
                    "false\n".len() + 1
                } else {
                    "false".len() + 1
                },
                false_g
            ));
            let sel = self.fresh();
            self.emit(format!(
                "  {} = select i1 {}, ptr {}, ptr {}",
                sel, arg.reg, tp, fp
            ));
            let r = self.fresh();
            self.emit(format!(
                "  {} = call i32 (ptr, ...) @printf(ptr {})",
                r, sel
            ));
            return self.emit_unit_box();
        }

        // F64 네이티브 — %f 고정소수(6자리) 대신 co:ftoa 최단 왕복 표현.
        // 인터프리터/VM의 Rust Display와 동일한 결과를 낸다.
        if arg.ty == VTy::F64 {
            self.uses_rt = true;
            let s = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:ftoa\"(double {})",
                s, arg.reg
            ));
            let fmt_str: &str = if native.is_println() { "%s\n" } else { "%s" };
            let g = self.intern_str(fmt_str);
            let fmt_reg = self.fresh();
            self.emit(format!(
                "  {} = getelementptr inbounds [{} x i8], ptr {}, i64 0, i64 0",
                fmt_reg,
                fmt_str.len() + 1,
                g
            ));
            let r = self.fresh();
            self.emit(format!(
                "  {} = call i32 (ptr, ...) @printf(ptr {}, ptr {})",
                r, fmt_reg, s
            ));
            return self.emit_unit_box();
        }

        // Char(I32) 네이티브 — printf("%c")는 하위 1바이트만 출력해
        // 비ASCII가 깨진다. co:char_utf8로 UTF-8 인코딩 후 co:print.
        if arg.ty == VTy::I32 {
            self.uses_rt = true;
            let buf = self.fresh();
            self.emit(format!("  {} = call ptr @\"co:alloc\"(i64 8)", buf));
            let cp = self.fresh();
            self.emit(format!("  {} = sext i32 {} to i64", cp, arg.reg));
            self.emit(format!(
                "  call void @\"co:char_utf8\"(ptr {}, i64 {})",
                buf, cp
            ));
            // co:print는 WASM 전용 — 네이티브는 printf("%s") 사용.
            let fmt_str: &str = if native.is_println() { "%s\n" } else { "%s" };
            let g = self.intern_str(fmt_str);
            let fmt_reg = self.fresh();
            self.emit(format!(
                "  {} = getelementptr inbounds [{} x i8], ptr {}, i64 0, i64 0",
                fmt_reg,
                fmt_str.len() + 1,
                g
            ));
            let r = self.fresh();
            self.emit(format!(
                "  {} = call i32 (ptr, ...) @printf(ptr {}, ptr {})",
                r, fmt_reg, buf
            ));
            return self.emit_unit_box();
        }

        let fmt_str: &str = match (arg.ty, native.is_println()) {
            (VTy::I64, true) => "%lld\n",
            (VTy::I64, false) => "%lld",
            (VTy::Ptr, true) => "%s\n",
            (VTy::Ptr, false) => "%s",
            _ => return Err(LlvmError::Type("cannot print value".into())),
        };
        let g = self.intern_str(fmt_str);
        let fmt_reg = self.fresh();
        self.emit(format!(
            "  {} = getelementptr inbounds [{} x i8], ptr {}, i64 0, i64 0",
            fmt_reg,
            fmt_str.len() + 1,
            g
        ));
        let r = self.fresh();
        self.emit(format!(
            "  {} = call i32 (ptr, ...) @printf(ptr {}, {} {})",
            r,
            fmt_reg,
            arg.ty.ir(),
            arg.reg
        ));
        self.emit_unit_box()
    }

    // ---------- conversions & helpers ----------

    fn coerce(&mut self, v: IrValue, target: VTy) -> Result<IrValue> {
        if v.ty == target {
            return Ok(v);
        }
        match (v.ty, target) {
            (VTy::I64, VTy::F64) => self.i64_to_f64(v),
            (VTy::F64, VTy::I64) => {
                let out = self.fresh();
                self.emit(format!("  {} = fptosi double {} to i64", out, v.reg));
                Ok(IrValue::new(VTy::I64, out))
            }
            (VTy::I1, VTy::I64) => {
                let out = self.fresh();
                self.emit(format!("  {} = zext i1 {} to i64", out, v.reg));
                Ok(IrValue::new(VTy::I64, out))
            }
            (VTy::I32, VTy::I64) => {
                let out = self.fresh();
                self.emit(format!("  {} = sext i32 {} to i64", out, v.reg));
                Ok(IrValue::new(VTy::I64, out))
            }
            // 동적 값 박스 → 스칼라 언박스. 런타임 태그 검사로 float가
            // 섞인 컬렉션에서도 정확히 변환한다.
            (VTy::Value, VTy::I64) => {
                self.uses_rt = true;
                let out = self.fresh();
                self.emit(format!(
                    "  {} = call i64 @\"co:unbox_i64\"(ptr {})",
                    out, v.reg
                ));
                Ok(IrValue::new(VTy::I64, out))
            }
            (VTy::Value, VTy::F64) => {
                self.uses_rt = true;
                let out = self.fresh();
                self.emit(format!(
                    "  {} = call double @\"co:unbox_f64\"(ptr {})",
                    out, v.reg
                ));
                Ok(IrValue::new(VTy::F64, out))
            }
            (VTy::Value, VTy::I1) => {
                let i = self.coerce(v, VTy::I64)?;
                let out = self.fresh();
                self.emit(format!("  {} = icmp ne i64 {}, 0", out, i.reg));
                Ok(IrValue::new(VTy::I1, out))
            }
            (VTy::Value, VTy::I32) => {
                let i = self.coerce(v, VTy::I64)?;
                let out = self.fresh();
                self.emit(format!("  {} = trunc i64 {} to i32", out, i.reg));
                Ok(IrValue::new(VTy::I32, out))
            }
            // 박스 → 문자열: f2 필드의 바이트 포인터(태그 4 가정).
            (VTy::Value, VTy::Ptr) => {
                self.uses_rt = true;
                let out = self.fresh();
                self.emit(format!(
                    "  {} = getelementptr %co.value, ptr {}, i64 0, i32 2",
                    out, v.reg
                ));
                let s = self.fresh();
                self.emit(format!("  {} = load ptr, ptr {}", s, out));
                Ok(IrValue::new(VTy::Ptr, s))
            }
            // 스칼라 → 박스 (컬렉션 슬롯에 대입될 때).
            (_, VTy::Value) => self.box_value(v),
            _ => Err(LlvmError::Type(format!(
                "cannot coerce {:?} to {:?}",
                v.ty, target
            ))),
        }
    }

    /// 스칼라/박스 값을 런타임 값 박스(%co.value ptr)로 만든다. 이미 박스인
    /// 값은 그대로 통과 — 복제는 값 의미론이 필요한 바인딩 지점에서
    /// clone_slot으로 명시적으로 수행한다.
    fn box_value(&mut self, v: IrValue) -> Result<IrValue> {
        if v.ty == VTy::Value {
            return Ok(v);
        }
        self.uses_rt = true;
        // 정적으로 클로저로 확인된 i64 핸들 — 태그13 박스로 싸서
        // display("closure")와 아이덴티티 동등성이 태그0 Int와 구분되게 한다.
        // clos 미추적 경로(동적 흐름)는 태그0으로 남아 unbox_i64 호출은
        // 계속 동작한다(태그13도 unbox_i64 허용).
        if v.ty == VTy::I64 && v.clos.is_some() {
            let out = self.fresh();
            self.emit(format!(
                "  {} = call ptr @\"co:box_closure\"(i64 {})",
                out, v.reg
            ));
            return Ok(IrValue::new(VTy::Value, out));
        }
        let helper = match v.ty {
            VTy::I64 => "co:box_i64",
            VTy::F64 => "co:box_f64",
            VTy::I1 => "co:box_bool",
            VTy::I32 => "co:box_char",
            VTy::Ptr => "co:box_str",
            VTy::Value => unreachable!(),
        };
        let out = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"{}\"({} {})",
            out,
            helper,
            v.ty.ir(),
            v.reg
        ));
        Ok(IrValue::new(VTy::Value, out))
    }

    /// 값 의미론 유지: 공유될 수 있는 박스(변수 로드 등)를 깊은 복제한다.
    /// 리터럴이 만든 새 박스를 다시 복제하는 낭비는 정확성을 위해 허용.
    fn clone_box(&mut self, v: &IrValue) -> Result<IrValue> {
        self.uses_rt = true;
        let out = self.fresh();
        self.emit(format!(
            "  {} = call ptr @\"co:clone_slot\"(ptr {})",
            out, v.reg
        ));
        Ok(IrValue::new(VTy::Value, out))
    }

    fn i64_to_f64(&mut self, v: IrValue) -> Result<IrValue> {
        let out = self.fresh();
        self.emit(format!("  {} = sitofp i64 {} to double", out, v.reg));
        Ok(IrValue::new(VTy::F64, out))
    }

    /// `v`를 i1로 변환하는 IR을 방출한다(값을 소비·재기술하므로 `to_` 접두사 대신
    /// `emit_` 접두사를 쓴다 — `wrong_self_convention` 회피).
    fn emit_to_i1(&mut self, v: IrValue) -> Result<IrValue> {
        match v.ty {
            VTy::I1 => Ok(v),
            VTy::Value => {
                // 박스 값의 진리값은 태그별 의미론이 필요 — co:truthy가
                // 인터프리터 is_truthy와 동일 규약(None/빈 컬렉션/빈
                // 문자열/0/0.0 → false, Some(x)/Ok(x)는 필드 재귀)을 구현.
                self.uses_rt = true;
                let out = self.fresh();
                self.emit(format!("  {} = call i1 @\"co:truthy\"(ptr {})", out, v.reg));
                Ok(IrValue::new(VTy::I1, out))
            }
            VTy::I64 => {
                let out = self.fresh();
                self.emit(format!("  {} = icmp ne i64 {}, 0", out, v.reg));
                Ok(IrValue::new(VTy::I1, out))
            }
            VTy::F64 => {
                let out = self.fresh();
                self.emit(format!("  {} = fcmp une double {}, 0.0", out, v.reg));
                Ok(IrValue::new(VTy::I1, out))
            }
            VTy::Ptr => {
                // 문자열 진리값은 "비어있지 않음" — NUL 종료 UTF-8의
                // 첫 바이트가 0이면 빈 문자열(falsy). 인터프리터의
                // !s.is_empty()와 동일 규약(비어있지 않으면 첫 바이트는
                // UTF-8 선두바이트라 0이 될 수 없다).
                let c = self.fresh();
                self.emit(format!("  {} = load i8, ptr {}", c, v.reg));
                let out = self.fresh();
                self.emit(format!("  {} = icmp ne i8 {}, 0", out, c));
                Ok(IrValue::new(VTy::I1, out))
            }
            _ => Err(LlvmError::Type("cannot convert to bool".into())),
        }
    }
}

/// compile_call의 builtin/native 디스패치와 동일한 이름 집합 —
/// 클로저 캡처 분석에서 "변수가 아닌 이름 디스패치 callee"를 식별할 때
/// 사용한다. 여기 없는 이름은 캡처가 필요하다(사용자 함수/변수).
fn is_builtin_callee_name(name: &str) -> bool {
    matches!(
        name,
        "__co_istask"
            | "__co_await"
            | "cancel"
            | "is_done"
            | "select"
            | "len"
            | "length"
            | "길이"
            | "長さ"
            | "input"
            | "abs"
            | "min"
            | "max"
            | "bool"
            | "range"
            | "sqrt"
            | "pow"
            | "push"
            | "append"
            | "pop"
            | "get"
            | "contains"
            | "reverse"
            | "split"
            | "sort"
            | "int"
            | "float"
            | "char"
            | "str"
            | "join"
            | "assert"
            | "map"
            | "filter"
            | "reduce"
            | "print"
            | "println"
            | "출력"
            | "출력후"
            | "표시"
            | "表示"
            | "spawn"
            | "__co_suspend"
            | "channel"
            | "send"
            | "recv"
            | "try_recv"
            | "close"
            | "is_closed"
            | "stream"
            | "floor"
            | "ceil"
            | "round"
            | "trunc"
            | "exp"
            | "ln"
            | "log2"
            | "log10"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "sinh"
            | "cosh"
            | "tanh"
            | "asinh"
            | "acosh"
            | "atanh"
            | "atan2"
            | "hypot"
            | "sign"
            | "radians"
            | "degrees"
            | "gcd"
            | "lcm"
            | "clamp"
            | "upper"
            | "lower"
            | "trim"
            | "chars"
            | "to_int"
            | "find"
            | "index_of"
            | "starts_with"
            | "ends_with"
            | "sub"
            | "slice"
            | "char_at"
            | "substring"
            | "repeat"
            | "replace"
            | "lines"
            | "words"
            | "pad"
            | "center"
            | "capitalize"
            | "sum"
            | "product"
            | "flatten"
            | "enumerate"
            | "unique"
            | "any"
            | "all"
            | "zip"
            | "take"
            | "drop"
            | "chunk"
            | "read_file"
            | "write_file"
            | "file_exists"
            | "append_file"
            | "remove_file"
            | "file_size"
            | "items"
            | "get_or"
            | "merge"
            | "is_prime"
            | "next_prime"
            | "digits"
            | "count"
            | "pad_start"
            | "title"
            | "is_nan"
            | "is_inf"
            | "round_to"
            | "cbrt"
            | "partition"
            | "rpartition"
            | "fmod"
            | "copysign"
            | "exp2"
            | "expm1"
            | "log1p"
            | "strip_prefix"
            | "strip_suffix"
            | "is_alpha"
            | "is_digit"
            | "is_alnum"
            | "is_space"
            | "flat_map"
            | "take_while"
            | "drop_while"
            | "intersect"
            | "union"
            | "difference"
            | "intersperse"
            | "find_index"
            | "count_if"
            | "min_by"
            | "max_by"
            | "sort_by"
            | "scan"
            | "detect"
            | "windows"
            | "rotate"
            | "minimum"
            | "maximum"
            | "group_by"
            | "partition_if"
            | "chunks_exact"
            | "list_dir"
            | "make_dir"
            | "remove_dir"
            | "rename_file"
            | "read_lines"
            | "write_lines"
            | "copy_file"
            | "is_dir"
            | "is_file"
            | "popcount"
            | "clz"
            | "ctz"
            | "fma"
            | "trim_start"
            | "trim_end"
            | "chomp"
            | "swapcase"
            | "fract"
            | "recip"
            | "log"
            | "div_euclid"
            | "rem_euclid"
            | "is_upper"
            | "is_lower"
            | "is_ascii"
            | "expandtabs"
            | "snake_case"
            | "camel_case"
            | "pascal_case"
            | "kebab_case"
            | "common_prefix"
            | "common_suffix"
            | "round_ties_even"
            | "is_finite"
            | "signbit"
            | "next_up"
            | "next_down"
            | "current_dir"
            | "path_join"
            | "base_name"
            | "dir_name"
            | "is_link"
    )
}

// ===== 인덱스 키 =====

/// `compile_index_key`의 결과 — 정적 키는 (keybytes, intidx) 쌍으로
/// 기존 `co:index_load`/`co:index_slot_insert`에 그대로 전달한다.
/// 동적 키는 `%co.value` 박스를 `co:index_load_key`/`co:index_slot_key`에
/// 넘겨 런타임이 대상 태그에 따라 해석하게 한다 — 인터프리터 eval_index의
/// "객체 타입이 키 해석을 결정" 규약을 정적 VTy만으로는 표현할 수 없어
/// char/bool/float/Value 키를 여기로 보낸다(`l[char(1)]`, `m[true]`,
/// `l[k]`가 각각 위치 인덱스/문자열 키로 올바르게 해석된다).
enum IndexKey {
    /// (keybytes cstr 또는 null, intidx) — null keybytes는 순수 정수 키.
    Static(IrValue, IrValue),
    /// `%co.value` 박스 키 — 런타임이 맵(display)/위치(to_int)로 분기.
    Dyn(IrValue),
}

// ===== 재귀 람다 자기 참조 =====

/// `let name = init`의 init 안에서 `name`의 자유 참조 위치를 분류한다.
/// VM(co-bytecode compile.rs의 scan_let_init)과 동일 규약 — HIR은
/// 디시거 후 트리라 Var 노드/Statement 구조가 다를 뿐 스캔 논리는 같다.
#[derive(Default)]
struct HirSelfRef {
    /// 람다 본문 안의 자유 참조 — 선행 슬롯 등록이 필요한 경우.
    lambda_free: bool,
    /// 람다 밖(init 평가 시점)의 자유 참조 — 선행 등록하면 이 참조가
    /// 미초기화 alloca를 보게 돼 `let x = x` 의미론이 깨진다.
    outside_free: bool,
}

fn hir_scan_let_init(value: &HExpr, name: co_symbol::SymbolId) -> HirSelfRef {
    let mut scan = HirSelfRef::default();
    hir_scan_expr(value, name, &mut scan, 0, false);
    scan
}

fn hir_note_ref(hit: bool, sh: bool, ld: u32, scan: &mut HirSelfRef) {
    if hit && !sh {
        if ld > 0 {
            scan.lambda_free = true;
        } else {
            scan.outside_free = true;
        }
    }
}

fn hir_scan_expr(e: &HExpr, name: co_symbol::SymbolId, scan: &mut HirSelfRef, ld: u32, sh: bool) {
    match e {
        HExpr::Literal { .. } | HExpr::Error(_) => {}
        HExpr::Var { name: n, .. } => hir_note_ref(*n == name, sh, ld, scan),
        HExpr::Binary { lhs, rhs, .. } => {
            hir_scan_expr(lhs, name, scan, ld, sh);
            hir_scan_expr(rhs, name, scan, ld, sh);
        }
        HExpr::Unary { operand, .. } => hir_scan_expr(operand, name, scan, ld, sh),
        HExpr::Call { func, args, .. } => {
            hir_scan_expr(func, name, scan, ld, sh);
            for a in args {
                hir_scan_expr(a, name, scan, ld, sh);
            }
        }
        HExpr::Method { receiver, args, .. } => {
            hir_scan_expr(receiver, name, scan, ld, sh);
            for a in args {
                hir_scan_expr(a, name, scan, ld, sh);
            }
        }
        HExpr::Field { object, .. } => hir_scan_expr(object, name, scan, ld, sh),
        HExpr::Index { object, index, .. } => {
            hir_scan_expr(object, name, scan, ld, sh);
            hir_scan_expr(index, name, scan, ld, sh);
        }
        HExpr::Tuple { elements, .. } | HExpr::Array { elements, .. } => {
            for el in elements {
                hir_scan_expr(el, name, scan, ld, sh);
            }
        }
        HExpr::Map { entries, .. } => {
            for (k, v) in entries {
                hir_scan_expr(k, name, scan, ld, sh);
                hir_scan_expr(v, name, scan, ld, sh);
            }
        }
        HExpr::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            hir_scan_expr(condition, name, scan, ld, sh);
            hir_scan_block(then_branch, name, scan, ld, sh);
            if let Some(el) = else_branch {
                hir_scan_block(el, name, scan, ld, sh);
            }
        }
        HExpr::Match {
            scrutinee, arms, ..
        } => {
            hir_scan_expr(scrutinee, name, scan, ld, sh);
            hir_scan_arms(arms, name, scan, ld, sh);
        }
        HExpr::Block { block, .. } => hir_scan_block(block, name, scan, ld, sh),
        HExpr::Lambda { params, body, .. } => {
            let sh2 = sh || params.iter().any(|(n, _)| *n == name);
            hir_scan_block(body, name, scan, ld + 1, sh2);
        }
        HExpr::Range { start, end, .. } => {
            if let Some(s) = start {
                hir_scan_expr(s, name, scan, ld, sh);
            }
            if let Some(en) = end {
                hir_scan_expr(en, name, scan, ld, sh);
            }
        }
        HExpr::Try {
            body,
            catch_pat,
            handler,
            finally,
            ..
        } => {
            hir_scan_block(body, name, scan, ld, sh);
            let sh2 = sh || catch_pat.as_ref().is_some_and(|p| hir_pat_binds(p, name));
            if let Some(h) = handler {
                hir_scan_block(h, name, scan, ld, sh2);
            }
            if let Some(f) = finally {
                hir_scan_block(f, name, scan, ld, sh);
            }
        }
        HExpr::Throw { value, .. } => hir_scan_expr(value, name, scan, ld, sh),
        HExpr::StructLiteral { fields, .. } => {
            for (_, fv) in fields {
                hir_scan_expr(fv, name, scan, ld, sh);
            }
        }
        HExpr::EnumConstruct { args, .. } => {
            for a in args {
                hir_scan_expr(a, name, scan, ld, sh);
            }
        }
    }
}

fn hir_scan_block(
    b: &HBlock,
    name: co_symbol::SymbolId,
    scan: &mut HirSelfRef,
    ld: u32,
    mut sh: bool,
) {
    for s in &b.statements {
        if let HStmt::Let { name: n, value, .. } = s {
            // let 값은 바인딩 전에 평가 — 값 스캔 후 나머지에 바인딩 반영.
            hir_scan_expr(value, name, scan, ld, sh);
            if *n == name {
                sh = true;
            }
            continue;
        }
        hir_scan_stmt(s, name, scan, ld, sh);
    }
    if let Some(e) = &b.expr {
        hir_scan_expr(e, name, scan, ld, sh);
    }
}

fn hir_scan_stmt(s: &HStmt, name: co_symbol::SymbolId, scan: &mut HirSelfRef, ld: u32, sh: bool) {
    match s {
        HStmt::Let { value, .. } => hir_scan_expr(value, name, scan, ld, sh),
        HStmt::Assign { target, value, .. } => {
            hir_scan_expr(target, name, scan, ld, sh);
            hir_scan_expr(value, name, scan, ld, sh);
        }
        HStmt::Expr { expr, .. } => hir_scan_expr(expr, name, scan, ld, sh),
        HStmt::Return { value, .. } => {
            if let Some(v) = value {
                hir_scan_expr(v, name, scan, ld, sh);
            }
        }
        HStmt::Break { .. } | HStmt::Continue { .. } => {}
        HStmt::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            hir_scan_expr(condition, name, scan, ld, sh);
            hir_scan_block(then_branch, name, scan, ld, sh);
            if let Some(el) = else_branch {
                hir_scan_block(el, name, scan, ld, sh);
            }
        }
        HStmt::While {
            condition, body, ..
        } => {
            hir_scan_expr(condition, name, scan, ld, sh);
            hir_scan_block(body, name, scan, ld, sh);
        }
        HStmt::For {
            variable,
            iterator,
            body,
            ..
        } => {
            hir_scan_expr(iterator, name, scan, ld, sh);
            hir_scan_block(body, name, scan, ld, sh || *variable == name);
        }
        HStmt::Loop { body, .. } => hir_scan_block(body, name, scan, ld, sh),
        HStmt::Match {
            scrutinee, arms, ..
        } => {
            hir_scan_expr(scrutinee, name, scan, ld, sh);
            hir_scan_arms(arms, name, scan, ld, sh);
        }
        HStmt::Block { block, .. } => hir_scan_block(block, name, scan, ld, sh),
    }
}

fn hir_scan_arms(
    arms: &[MatchArm],
    name: co_symbol::SymbolId,
    scan: &mut HirSelfRef,
    ld: u32,
    sh: bool,
) {
    for arm in arms {
        hir_scan_pat(&arm.pattern, name, scan, ld, sh);
        let sh2 = sh || hir_pat_binds(&arm.pattern, name);
        if let Some(g) = &arm.guard {
            hir_scan_expr(g, name, scan, ld, sh2);
        }
        hir_scan_expr(&arm.body, name, scan, ld, sh2);
    }
}

/// 패턴의 Range 경계 식은 바인딩 스코프 밖에서 평가된다.
fn hir_scan_pat(p: &HPattern, name: co_symbol::SymbolId, scan: &mut HirSelfRef, ld: u32, sh: bool) {
    match p {
        HPattern::Range { lo, hi, .. } => {
            hir_scan_expr(lo, name, scan, ld, sh);
            hir_scan_expr(hi, name, scan, ld, sh);
        }
        HPattern::Tuple(pats, _) | HPattern::Or(pats, _) => {
            for p in pats {
                hir_scan_pat(p, name, scan, ld, sh);
            }
        }
        HPattern::Constructor { fields, .. } => {
            for p in fields {
                hir_scan_pat(p, name, scan, ld, sh);
            }
        }
        _ => {}
    }
}

fn hir_pat_binds(p: &HPattern, name: co_symbol::SymbolId) -> bool {
    match p {
        HPattern::Binding { name: n, .. } => *n == name,
        HPattern::Tuple(pats, _) | HPattern::Or(pats, _) => {
            pats.iter().any(|p| hir_pat_binds(p, name))
        }
        HPattern::Constructor { fields, .. } => fields.iter().any(|p| hir_pat_binds(p, name)),
        _ => false,
    }
}

/// 블록 안 람다들의 ByRef/ByMutRef 캡처 이름을 `out`에 모은다 —
/// `pre_promote_loop_captures`의 HIR 워크. 중첩 람다 본문도 순회한다
/// (안쪽 캡처는 바깥 람다 캡처로 병합되지만, 이름이 현재 locals에
/// 있으면 승격이 필요하므로 수집해도 무해하다).
/// 블록 안 `let` 바인딩 심볼별 출현 횟수 — 같은 이름이 클로저에
/// 캡처된 채 두 번 이상 `let`되면 dyn 승격(Value 셀 재사용) 대상이다.
fn hir_let_binding_counts_block(
    b: &HBlock,
    out: &mut std::collections::HashMap<co_symbol::SymbolId, usize>,
) {
    for s in &b.statements {
        hir_let_binding_counts_stmt(s, out);
    }
    if let Some(e) = &b.expr {
        hir_let_binding_counts_expr(e, out);
    }
}

fn hir_add_captured_redecls_block(
    b: &HBlock,
    out: &mut std::collections::HashSet<co_symbol::SymbolId>,
) {
    let mut caps = Vec::new();
    hir_collect_captures_block(b, &mut caps);
    let mut counts = std::collections::HashMap::new();
    hir_let_binding_counts_block(b, &mut counts);
    for c in caps {
        if counts.get(&c).copied().unwrap_or(0) > 1 {
            out.insert(c);
        }
    }
}

fn hir_add_captured_redecls_expr(
    e: &HExpr,
    out: &mut std::collections::HashSet<co_symbol::SymbolId>,
) {
    let mut caps = Vec::new();
    hir_collect_captures_expr(e, &mut caps);
    let mut counts = std::collections::HashMap::new();
    hir_let_binding_counts_expr(e, &mut counts);
    for c in caps {
        if counts.get(&c).copied().unwrap_or(0) > 1 {
            out.insert(c);
        }
    }
}

fn hir_let_binding_counts_stmt(
    s: &HStmt,
    out: &mut std::collections::HashMap<co_symbol::SymbolId, usize>,
) {
    match s {
        HStmt::Let { name, value, .. } => {
            *out.entry(*name).or_insert(0) += 1;
            hir_let_binding_counts_expr(value, out);
        }
        HStmt::Assign { target, value, .. } => {
            hir_let_binding_counts_expr(target, out);
            hir_let_binding_counts_expr(value, out);
        }
        HStmt::Expr { expr, .. } => hir_let_binding_counts_expr(expr, out),
        HStmt::Return { value, .. } | HStmt::Break { value, .. } => {
            if let Some(e) = value {
                hir_let_binding_counts_expr(e, out);
            }
        }
        HStmt::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            hir_let_binding_counts_expr(condition, out);
            hir_let_binding_counts_block(then_branch, out);
            if let Some(el) = else_branch {
                hir_let_binding_counts_block(el, out);
            }
        }
        HStmt::While {
            condition, body, ..
        } => {
            hir_let_binding_counts_expr(condition, out);
            hir_let_binding_counts_block(body, out);
        }
        HStmt::For { iterator, body, .. } => {
            hir_let_binding_counts_expr(iterator, out);
            hir_let_binding_counts_block(body, out);
        }
        HStmt::Loop { body, .. } => hir_let_binding_counts_block(body, out),
        HStmt::Match {
            scrutinee, arms, ..
        } => {
            hir_let_binding_counts_expr(scrutinee, out);
            for arm in arms {
                if let Some(g) = &arm.guard {
                    hir_let_binding_counts_expr(g, out);
                }
                hir_let_binding_counts_expr(&arm.body, out);
            }
        }
        HStmt::Block { block, .. } => hir_let_binding_counts_block(block, out),
        HStmt::Continue { .. } => {}
    }
}

fn hir_let_binding_counts_pat(
    p: &HPattern,
    out: &mut std::collections::HashMap<co_symbol::SymbolId, usize>,
) {
    match p {
        HPattern::Range { lo, hi, .. } => {
            hir_let_binding_counts_expr(lo, out);
            hir_let_binding_counts_expr(hi, out);
        }
        HPattern::Tuple(pats, _) | HPattern::Or(pats, _) => {
            for p in pats {
                hir_let_binding_counts_pat(p, out);
            }
        }
        HPattern::Constructor { fields, .. } => {
            for p in fields {
                hir_let_binding_counts_pat(p, out);
            }
        }
        _ => {}
    }
}

fn hir_let_binding_counts_expr(
    e: &HExpr,
    out: &mut std::collections::HashMap<co_symbol::SymbolId, usize>,
) {
    match e {
        HExpr::Literal { .. } | HExpr::Var { .. } | HExpr::Error(_) => {}
        HExpr::Binary { lhs, rhs, .. } => {
            hir_let_binding_counts_expr(lhs, out);
            hir_let_binding_counts_expr(rhs, out);
        }
        HExpr::Unary { operand, .. } => hir_let_binding_counts_expr(operand, out),
        HExpr::Call { func, args, .. } => {
            hir_let_binding_counts_expr(func, out);
            for a in args {
                hir_let_binding_counts_expr(a, out);
            }
        }
        HExpr::Method { receiver, args, .. } => {
            hir_let_binding_counts_expr(receiver, out);
            for a in args {
                hir_let_binding_counts_expr(a, out);
            }
        }
        HExpr::Field { object, .. } => hir_let_binding_counts_expr(object, out),
        HExpr::Index { object, index, .. } => {
            hir_let_binding_counts_expr(object, out);
            hir_let_binding_counts_expr(index, out);
        }
        HExpr::Tuple { elements, .. } | HExpr::Array { elements, .. } => {
            for e in elements {
                hir_let_binding_counts_expr(e, out);
            }
        }
        HExpr::Map { entries, .. } => {
            for (k, v) in entries {
                hir_let_binding_counts_expr(k, out);
                hir_let_binding_counts_expr(v, out);
            }
        }
        HExpr::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            hir_let_binding_counts_expr(condition, out);
            hir_let_binding_counts_block(then_branch, out);
            if let Some(el) = else_branch {
                hir_let_binding_counts_block(el, out);
            }
        }
        HExpr::Match {
            scrutinee, arms, ..
        } => {
            hir_let_binding_counts_expr(scrutinee, out);
            for arm in arms {
                if let Some(g) = &arm.guard {
                    hir_let_binding_counts_expr(g, out);
                }
                hir_let_binding_counts_expr(&arm.body, out);
            }
        }
        HExpr::Block { block, .. } => hir_let_binding_counts_block(block, out),
        HExpr::Lambda { body, .. } => hir_let_binding_counts_block(body, out),
        HExpr::Range { start, end, .. } => {
            if let Some(s) = start {
                hir_let_binding_counts_expr(s, out);
            }
            if let Some(e) = end {
                hir_let_binding_counts_expr(e, out);
            }
        }
        HExpr::Try {
            body,
            catch_pat,
            handler,
            finally,
            ..
        } => {
            hir_let_binding_counts_block(body, out);
            if let Some(p) = catch_pat {
                hir_let_binding_counts_pat(p, out);
            }
            if let Some(h) = handler {
                hir_let_binding_counts_block(h, out);
            }
            if let Some(f) = finally {
                hir_let_binding_counts_block(f, out);
            }
        }
        HExpr::Throw { value, .. } => hir_let_binding_counts_expr(value, out),
        HExpr::StructLiteral { fields, .. } => {
            for (_, v) in fields {
                hir_let_binding_counts_expr(v, out);
            }
        }
        HExpr::EnumConstruct { args, .. } => {
            for a in args {
                hir_let_binding_counts_expr(a, out);
            }
        }
    }
}

fn hir_collect_captures_block(b: &HBlock, out: &mut Vec<co_symbol::SymbolId>) {
    for s in &b.statements {
        hir_collect_captures_stmt(s, out);
    }
    if let Some(e) = &b.expr {
        hir_collect_captures_expr(e, out);
    }
}

fn hir_collect_captures_stmt(s: &HStmt, out: &mut Vec<co_symbol::SymbolId>) {
    match s {
        HStmt::Let { value, .. } => hir_collect_captures_expr(value, out),
        HStmt::Assign { target, value, .. } => {
            hir_collect_captures_expr(target, out);
            hir_collect_captures_expr(value, out);
        }
        HStmt::Expr { expr, .. } => hir_collect_captures_expr(expr, out),
        HStmt::Return { value, .. } => {
            if let Some(e) = value {
                hir_collect_captures_expr(e, out);
            }
        }
        HStmt::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            hir_collect_captures_expr(condition, out);
            hir_collect_captures_block(then_branch, out);
            if let Some(el) = else_branch {
                hir_collect_captures_block(el, out);
            }
        }
        HStmt::While {
            condition, body, ..
        } => {
            hir_collect_captures_expr(condition, out);
            hir_collect_captures_block(body, out);
        }
        HStmt::For { iterator, body, .. } => {
            hir_collect_captures_expr(iterator, out);
            hir_collect_captures_block(body, out);
        }
        HStmt::Loop { body, .. } => hir_collect_captures_block(body, out),
        HStmt::Match {
            scrutinee, arms, ..
        } => {
            hir_collect_captures_expr(scrutinee, out);
            hir_collect_captures_arms(arms, out);
        }
        HStmt::Block { block, .. } => hir_collect_captures_block(block, out),
        HStmt::Break { .. } | HStmt::Continue { .. } => {}
    }
}

fn hir_collect_captures_arms(arms: &[MatchArm], out: &mut Vec<co_symbol::SymbolId>) {
    for arm in arms {
        hir_collect_captures_pat(&arm.pattern, out);
        if let Some(g) = &arm.guard {
            hir_collect_captures_expr(g, out);
        }
        hir_collect_captures_expr(&arm.body, out);
    }
}

/// 패턴의 Range 경계 식만 평가식을 가진다(바인딩 자체는 캡처하지 않음).
fn hir_collect_captures_pat(p: &HPattern, out: &mut Vec<co_symbol::SymbolId>) {
    match p {
        HPattern::Range { lo, hi, .. } => {
            hir_collect_captures_expr(lo, out);
            hir_collect_captures_expr(hi, out);
        }
        HPattern::Tuple(pats, _) | HPattern::Or(pats, _) => {
            for p in pats {
                hir_collect_captures_pat(p, out);
            }
        }
        HPattern::Constructor { fields, .. } => {
            for p in fields {
                hir_collect_captures_pat(p, out);
            }
        }
        _ => {}
    }
}

fn hir_collect_captures_expr(e: &HExpr, out: &mut Vec<co_symbol::SymbolId>) {
    match e {
        HExpr::Literal { .. } | HExpr::Var { .. } | HExpr::Error(_) => {}
        HExpr::Binary { lhs, rhs, .. } => {
            hir_collect_captures_expr(lhs, out);
            hir_collect_captures_expr(rhs, out);
        }
        HExpr::Unary { operand, .. } => hir_collect_captures_expr(operand, out),
        HExpr::Call { func, args, .. } => {
            hir_collect_captures_expr(func, out);
            for a in args {
                hir_collect_captures_expr(a, out);
            }
        }
        HExpr::Method { receiver, args, .. } => {
            hir_collect_captures_expr(receiver, out);
            for a in args {
                hir_collect_captures_expr(a, out);
            }
        }
        HExpr::Field { object, .. } => hir_collect_captures_expr(object, out),
        HExpr::Index { object, index, .. } => {
            hir_collect_captures_expr(object, out);
            hir_collect_captures_expr(index, out);
        }
        HExpr::Tuple { elements, .. } | HExpr::Array { elements, .. } => {
            for e in elements {
                hir_collect_captures_expr(e, out);
            }
        }
        HExpr::Map { entries, .. } => {
            for (k, v) in entries {
                hir_collect_captures_expr(k, out);
                hir_collect_captures_expr(v, out);
            }
        }
        HExpr::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            hir_collect_captures_expr(condition, out);
            hir_collect_captures_block(then_branch, out);
            if let Some(el) = else_branch {
                hir_collect_captures_block(el, out);
            }
        }
        HExpr::Match {
            scrutinee, arms, ..
        } => {
            hir_collect_captures_expr(scrutinee, out);
            hir_collect_captures_arms(arms, out);
        }
        HExpr::Block { block, .. } => hir_collect_captures_block(block, out),
        HExpr::Lambda { body, captures, .. } => {
            // ByValue도 포함한다 — 캡처된 지역이 이후 재선언으로
            // 타입이 바뀌면 dyn 승격 대상이므로 이름 수집이 필요하다.
            // ByValue 캡처 자체는 생성 시 값 복사라 선승격해도 의미는
            // 같다(셀은 지역 슬롯 저장소일 뿐).
            for c in captures {
                if !out.contains(&c.name) {
                    out.push(c.name);
                }
            }
            hir_collect_captures_block(body, out);
        }
        HExpr::Range { start, end, .. } => {
            if let Some(s) = start {
                hir_collect_captures_expr(s, out);
            }
            if let Some(e) = end {
                hir_collect_captures_expr(e, out);
            }
        }
        HExpr::Try {
            body,
            handler,
            finally,
            ..
        } => {
            hir_collect_captures_block(body, out);
            if let Some(h) = handler {
                hir_collect_captures_block(h, out);
            }
            if let Some(f) = finally {
                hir_collect_captures_block(f, out);
            }
        }
        HExpr::Throw { value, .. } => hir_collect_captures_expr(value, out),
        HExpr::StructLiteral { fields, .. } => {
            for (_, v) in fields {
                hir_collect_captures_expr(v, out);
            }
        }
        HExpr::EnumConstruct { args, .. } => {
            for a in args {
                hir_collect_captures_expr(a, out);
            }
        }
    }
}

/// 루프 본문 안에서 바인딩되는 이름 집합 — let/for 변수/매치 패턴
/// 바인딩/람다 파라미터. 중첩 루프 내부까지 내려간다(그 안의 바인딩도
/// 이 루프 입장에서는 "내부 바인딩"이라 선승격 대상이 아니다 — 안쪽
/// 루프의 자체 pre-pass가 처리한다). `extra`는 for 순회 변수처럼
/// 본문 바깥에서 루프가 직접 바인딩하는 이름.
fn hir_loop_bound_names(
    body: &HBlock,
    extra: &[co_symbol::SymbolId],
) -> std::collections::HashSet<co_symbol::SymbolId> {
    let mut out: std::collections::HashSet<co_symbol::SymbolId> = extra.iter().copied().collect();
    hir_bound_names_block(body, &mut out);
    out
}

fn hir_bound_names_block(b: &HBlock, out: &mut std::collections::HashSet<co_symbol::SymbolId>) {
    for s in &b.statements {
        hir_bound_names_stmt(s, out);
    }
    if let Some(e) = &b.expr {
        hir_bound_names_expr(e, out);
    }
}

fn hir_bound_names_stmt(s: &HStmt, out: &mut std::collections::HashSet<co_symbol::SymbolId>) {
    match s {
        HStmt::Let { name, value, .. } => {
            out.insert(*name);
            hir_bound_names_expr(value, out);
        }
        HStmt::Assign { target, value, .. } => {
            hir_bound_names_expr(target, out);
            hir_bound_names_expr(value, out);
        }
        HStmt::Expr { expr, .. } => hir_bound_names_expr(expr, out),
        HStmt::Return { value, .. } => {
            if let Some(e) = value {
                hir_bound_names_expr(e, out);
            }
        }
        HStmt::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            hir_bound_names_expr(condition, out);
            hir_bound_names_block(then_branch, out);
            if let Some(el) = else_branch {
                hir_bound_names_block(el, out);
            }
        }
        HStmt::While {
            condition, body, ..
        } => {
            hir_bound_names_expr(condition, out);
            hir_bound_names_block(body, out);
        }
        HStmt::For {
            variable,
            iterator,
            body,
            ..
        } => {
            out.insert(*variable);
            hir_bound_names_expr(iterator, out);
            hir_bound_names_block(body, out);
        }
        HStmt::Loop { body, .. } => hir_bound_names_block(body, out),
        HStmt::Match {
            scrutinee, arms, ..
        } => {
            hir_bound_names_expr(scrutinee, out);
            for arm in arms {
                hir_bound_names_pat(&arm.pattern, out);
                if let Some(g) = &arm.guard {
                    hir_bound_names_expr(g, out);
                }
                hir_bound_names_expr(&arm.body, out);
            }
        }
        HStmt::Block { block, .. } => hir_bound_names_block(block, out),
        HStmt::Break { .. } | HStmt::Continue { .. } => {}
    }
}

fn hir_bound_names_pat(p: &HPattern, out: &mut std::collections::HashSet<co_symbol::SymbolId>) {
    match p {
        HPattern::Binding { name, .. } => {
            out.insert(*name);
        }
        HPattern::Tuple(pats, _) | HPattern::Or(pats, _) => {
            for p in pats {
                hir_bound_names_pat(p, out);
            }
        }
        HPattern::Constructor { fields, .. } => {
            for p in fields {
                hir_bound_names_pat(p, out);
            }
        }
        HPattern::Range { lo, hi, .. } => {
            hir_bound_names_expr(lo, out);
            hir_bound_names_expr(hi, out);
        }
        _ => {}
    }
}

fn hir_bound_names_expr(e: &HExpr, out: &mut std::collections::HashSet<co_symbol::SymbolId>) {
    match e {
        HExpr::Literal { .. } | HExpr::Var { .. } | HExpr::Error(_) => {}
        HExpr::Binary { lhs, rhs, .. } => {
            hir_bound_names_expr(lhs, out);
            hir_bound_names_expr(rhs, out);
        }
        HExpr::Unary { operand, .. } => hir_bound_names_expr(operand, out),
        HExpr::Call { func, args, .. } => {
            hir_bound_names_expr(func, out);
            for a in args {
                hir_bound_names_expr(a, out);
            }
        }
        HExpr::Method { receiver, args, .. } => {
            hir_bound_names_expr(receiver, out);
            for a in args {
                hir_bound_names_expr(a, out);
            }
        }
        HExpr::Field { object, .. } => hir_bound_names_expr(object, out),
        HExpr::Index { object, index, .. } => {
            hir_bound_names_expr(object, out);
            hir_bound_names_expr(index, out);
        }
        HExpr::Tuple { elements, .. } | HExpr::Array { elements, .. } => {
            for e in elements {
                hir_bound_names_expr(e, out);
            }
        }
        HExpr::Map { entries, .. } => {
            for (k, v) in entries {
                hir_bound_names_expr(k, out);
                hir_bound_names_expr(v, out);
            }
        }
        HExpr::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            hir_bound_names_expr(condition, out);
            hir_bound_names_block(then_branch, out);
            if let Some(el) = else_branch {
                hir_bound_names_block(el, out);
            }
        }
        HExpr::Match {
            scrutinee, arms, ..
        } => {
            hir_bound_names_expr(scrutinee, out);
            for arm in arms {
                hir_bound_names_pat(&arm.pattern, out);
                if let Some(g) = &arm.guard {
                    hir_bound_names_expr(g, out);
                }
                hir_bound_names_expr(&arm.body, out);
            }
        }
        HExpr::Block { block, .. } => hir_bound_names_block(block, out),
        HExpr::Lambda { params, body, .. } => {
            for (n, _) in params {
                out.insert(*n);
            }
            hir_bound_names_block(body, out);
        }
        HExpr::Range { start, end, .. } => {
            if let Some(s) = start {
                hir_bound_names_expr(s, out);
            }
            if let Some(e) = end {
                hir_bound_names_expr(e, out);
            }
        }
        HExpr::Try {
            body,
            handler,
            finally,
            ..
        } => {
            hir_bound_names_block(body, out);
            if let Some(h) = handler {
                hir_bound_names_block(h, out);
            }
            if let Some(f) = finally {
                hir_bound_names_block(f, out);
            }
        }
        HExpr::Throw { value, .. } => hir_bound_names_expr(value, out),
        HExpr::StructLiteral { fields, .. } => {
            for (_, v) in fields {
                hir_bound_names_expr(v, out);
            }
        }
        HExpr::EnumConstruct { args, .. } => {
            for a in args {
                hir_bound_names_expr(a, out);
            }
        }
    }
}

/// 대입 대상 바인딩 심볼 수집 — `x = v`/`x op= v`의 Var 대상을 모은다.
/// interp/VM은 대입으로 바인딩의 런타임 타입이 자유롭게 바뀌는 동적
/// 언어 의미론이라, LLVM도 해당 슬롯을 VTy::Value 박스로 만들어야
/// 동일하게 동작한다(정적 슬롯은 coerce 실패/묵시적 절단으로 발산).
/// 중첩 람다 본문까지 내려간다 — 외부 변수를 클로저가 대입하면 외부
/// 슬롯도 동적이어야 하기 때문(`let x = 1; || { x = "s" }`).
fn hir_assigned_syms_block(b: &HBlock, out: &mut std::collections::HashSet<co_symbol::SymbolId>) {
    for s in &b.statements {
        hir_assigned_syms_stmt(s, out);
    }
    if let Some(e) = &b.expr {
        hir_assigned_syms_expr(e, out);
    }
}

fn hir_assigned_syms_stmt(s: &HStmt, out: &mut std::collections::HashSet<co_symbol::SymbolId>) {
    match s {
        HStmt::Let { value, .. } => hir_assigned_syms_expr(value, out),
        HStmt::Assign { target, value, .. } => {
            if let HExpr::Var { name, .. } = target {
                out.insert(*name);
            }
            hir_assigned_syms_expr(target, out);
            hir_assigned_syms_expr(value, out);
        }
        HStmt::Expr { expr, .. } => hir_assigned_syms_expr(expr, out),
        HStmt::Return { value, .. } => {
            if let Some(e) = value {
                hir_assigned_syms_expr(e, out);
            }
        }
        HStmt::Break { value, .. } => {
            if let Some(e) = value {
                hir_assigned_syms_expr(e, out);
            }
        }
        HStmt::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            hir_assigned_syms_expr(condition, out);
            hir_assigned_syms_block(then_branch, out);
            if let Some(el) = else_branch {
                hir_assigned_syms_block(el, out);
            }
        }
        HStmt::While {
            condition, body, ..
        } => {
            hir_assigned_syms_expr(condition, out);
            hir_assigned_syms_block(body, out);
        }
        HStmt::For { iterator, body, .. } => {
            hir_assigned_syms_expr(iterator, out);
            hir_assigned_syms_block(body, out);
        }
        HStmt::Loop { body, .. } => hir_assigned_syms_block(body, out),
        HStmt::Match {
            scrutinee, arms, ..
        } => {
            hir_assigned_syms_expr(scrutinee, out);
            for arm in arms {
                hir_assigned_syms_pat(&arm.pattern, out);
                if let Some(g) = &arm.guard {
                    hir_assigned_syms_expr(g, out);
                }
                hir_assigned_syms_expr(&arm.body, out);
            }
        }
        HStmt::Block { block, .. } => hir_assigned_syms_block(block, out),
        HStmt::Continue { .. } => {}
    }
}

fn hir_assigned_syms_pat(p: &HPattern, out: &mut std::collections::HashSet<co_symbol::SymbolId>) {
    match p {
        HPattern::Range { lo, hi, .. } => {
            hir_assigned_syms_expr(lo, out);
            hir_assigned_syms_expr(hi, out);
        }
        HPattern::Tuple(pats, _) | HPattern::Or(pats, _) => {
            for p in pats {
                hir_assigned_syms_pat(p, out);
            }
        }
        HPattern::Constructor { fields, .. } => {
            for p in fields {
                hir_assigned_syms_pat(p, out);
            }
        }
        _ => {}
    }
}

fn hir_assigned_syms_expr(e: &HExpr, out: &mut std::collections::HashSet<co_symbol::SymbolId>) {
    match e {
        HExpr::Literal { .. } | HExpr::Var { .. } | HExpr::Error(_) => {}
        HExpr::Binary { op, lhs, rhs, .. } => {
            // 표현식 위치 대입(`(x = v)`/`x += v`)도 동일 규칙 —
            // lhs가 Var면 대입 대상.
            if op.is_assignment() {
                if let HExpr::Var { name, .. } = lhs.as_ref() {
                    out.insert(*name);
                }
            }
            hir_assigned_syms_expr(lhs, out);
            hir_assigned_syms_expr(rhs, out);
        }
        HExpr::Unary { operand, .. } => hir_assigned_syms_expr(operand, out),
        HExpr::Call { func, args, .. } => {
            hir_assigned_syms_expr(func, out);
            for a in args {
                hir_assigned_syms_expr(a, out);
            }
        }
        HExpr::Method { receiver, args, .. } => {
            hir_assigned_syms_expr(receiver, out);
            for a in args {
                hir_assigned_syms_expr(a, out);
            }
        }
        HExpr::Field { object, .. } => hir_assigned_syms_expr(object, out),
        HExpr::Index { object, index, .. } => {
            hir_assigned_syms_expr(object, out);
            hir_assigned_syms_expr(index, out);
        }
        HExpr::Tuple { elements, .. } | HExpr::Array { elements, .. } => {
            for e in elements {
                hir_assigned_syms_expr(e, out);
            }
        }
        HExpr::Map { entries, .. } => {
            for (k, v) in entries {
                hir_assigned_syms_expr(k, out);
                hir_assigned_syms_expr(v, out);
            }
        }
        HExpr::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            hir_assigned_syms_expr(condition, out);
            hir_assigned_syms_block(then_branch, out);
            if let Some(el) = else_branch {
                hir_assigned_syms_block(el, out);
            }
        }
        HExpr::Match {
            scrutinee, arms, ..
        } => {
            hir_assigned_syms_expr(scrutinee, out);
            for arm in arms {
                hir_assigned_syms_pat(&arm.pattern, out);
                if let Some(g) = &arm.guard {
                    hir_assigned_syms_expr(g, out);
                }
                hir_assigned_syms_expr(&arm.body, out);
            }
        }
        HExpr::Block { block, .. } => hir_assigned_syms_block(block, out),
        HExpr::Lambda { body, .. } => hir_assigned_syms_block(body, out),
        HExpr::Range { start, end, .. } => {
            if let Some(s) = start {
                hir_assigned_syms_expr(s, out);
            }
            if let Some(e) = end {
                hir_assigned_syms_expr(e, out);
            }
        }
        HExpr::Try {
            body,
            catch_pat,
            handler,
            finally,
            ..
        } => {
            hir_assigned_syms_block(body, out);
            if let Some(p) = catch_pat {
                hir_assigned_syms_pat(p, out);
            }
            if let Some(h) = handler {
                hir_assigned_syms_block(h, out);
            }
            if let Some(f) = finally {
                hir_assigned_syms_block(f, out);
            }
        }
        HExpr::Throw { value, .. } => hir_assigned_syms_expr(value, out),
        HExpr::StructLiteral { fields, .. } => {
            for (_, v) in fields {
                hir_assigned_syms_expr(v, out);
            }
        }
        HExpr::EnumConstruct { args, .. } => {
            for a in args {
                hir_assigned_syms_expr(a, out);
            }
        }
    }
}

/// init 식의 결과가 클로저(i64 핸들)로 확정될 수 있는 형태만 인식 —
/// Lambda/꼬리가 클로저인 Block/모든 분기가 클로저인 If/Match.
/// 그 외 형태(콜 반환 등)는 타입을 확정할 수 없어 선행 등록을 포기한다.
fn hir_closure_result_ty(e: &HExpr) -> Option<VTy> {
    match e {
        HExpr::Lambda { .. } => Some(VTy::I64),
        HExpr::Block { block, .. } => block.expr.as_deref().and_then(hir_closure_result_ty),
        HExpr::If {
            then_branch,
            else_branch,
            ..
        } => {
            let t = then_branch.expr.as_deref().and_then(hir_closure_result_ty);
            let el = else_branch
                .as_ref()?
                .expr
                .as_deref()
                .and_then(hir_closure_result_ty);
            match (t, el) {
                (Some(a), Some(b)) if a == b => Some(a),
                _ => None,
            }
        }
        HExpr::Match { arms, .. } => {
            let mut it = arms.iter();
            let first = it.next()?;
            let ty = hir_closure_result_ty(&first.body)?;
            if it.all(|a| hir_closure_result_ty(&a.body) == Some(ty)) {
                Some(ty)
            } else {
                None
            }
        }
        _ => None,
    }
}
