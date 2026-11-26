//! LLVM 백엔드 내부 타입 정의 — IR 값 표현과 코드젠 상태 조각.
//!
//! 이 모듈의 타입들은 `emitter` 코드젠과 `api`/`native` 계층 사이를
//! 오가는 내부 표현으로, 크레이트 외부에는 노출하지 않는다
//! (`pub(crate)` 한정).

use ko_hir::Block as HBlock;
use ko_type::TypeId;

/// LLVM scalar types used by the backend.
///
/// 코드를 값의 "모양"으로 분류하는 열거형 — `I64`/`F64`/`I1`/`I32`는
/// 스칼라, `Ptr`는 날 문자열 포인터, `Value`는 `%ko.value` 런타임
/// 박스 포인터다. `ir()`이 LLVM 타입 문자열을 돌려주며 `Value`와
/// `Ptr`이 둘 다 `"ptr"`이라 alloca/load/store 경로를 공유한다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VTy {
    I64,
    F64,
    I1,
    Ptr,
    I32,
    /// 런타임 값 박스(`%ko.value`)를 가리키는 ptr — 리스트/튜플/맵/박싱된
    /// 스칼라가 흐르는 동적 값 표현. ir()은 "ptr"이므로 슬롯 alloca·
    /// load/store는 기존 경로를 그대로 재사용한다.
    Value,
}

impl VTy {
    pub(crate) fn ir(self) -> &'static str {
        match self {
            VTy::I64 => "i64",
            VTy::F64 => "double",
            VTy::I1 => "i1",
            VTy::Ptr => "ptr",
            VTy::I32 => "i32",
            VTy::Value => "ptr",
        }
    }
}

/// An SSA value produced by compiling an expression.
#[derive(Clone, Debug)]
pub(crate) struct IrValue {
    pub(crate) ty: VTy,
    /// SSA register (e.g. "%t3") or inline constant (e.g. "42").
    pub(crate) reg: String,
    /// 클로저 생성 값이면 `closures` 인덱스 — 지역 바인딩 시
    /// `local_closures`에 전파돼 간접 호출을 가능하게 한다.
    pub(crate) clos: Option<u32>,
}

impl IrValue {
    pub(crate) fn new(ty: VTy, reg: impl Into<String>) -> Self {
        Self {
            ty,
            reg: reg.into(),
            clos: None,
        }
    }
}

/// 생성 중인 LLVM 기본 블록 하나 — 라벨과 본문 라인, 종결 여부.
///
/// `Emitter::blocks` 스택에 쌓여 `br`/`ret` 같은 종결자가 붙으면
/// `terminated`가 켜져 이후 emit이 새 블록을 시작하게 한다.
pub(crate) struct Block {
    /// 블록 라벨 — `entry`/`then`/`loop.cond` 같은 이름.
    pub(crate) label: String,
    /// 아직 방출되지 않은 LLVM IR 라인들.
    pub(crate) lines: Vec<String>,
    /// 종결자(`br`/`ret`/`unreachable`)가 이미 붙었는지.
    pub(crate) terminated: bool,
}

/// break/continue가 점프할 대상 라벨 — 반복문 중첩을 스택으로 추적.
pub(crate) struct LoopCtx {
    /// `continue`가 분기할 조건/증가 블록 라벨.
    pub(crate) continue_label: String,
    /// `break`가 분기할 탈출 블록 라벨.
    pub(crate) break_label: String,
    /// 표현식 위치 루프의 결과 슬롯 alloca — `break <expr>`가 값을
    /// 박스해 저장한다. 문장 위치 루프는 None(값은 평가 후 폐기).
    pub(crate) result_slot: Option<String>,
    /// 루프 진입 시점의 finally_stack 깊이 — 루프 안에서 열린 try의
    /// finally만 break/continue 언와인드가 실행한다.
    pub(crate) finally_depth: usize,
}

/// 지역 변수 슬롯 — LLVM `alloca` 포인터와 값 타입의 쌍.
/// `ty`는 load/store 시 사용할 LLVM 타입 결정에 쓰인다.
#[derive(Clone)]
pub(crate) struct Slot {
    /// alloca 결과 SSA 이름(`%v0` 등).
    pub(crate) alloca: String,
    /// 이 슬롯이 담는 값의 LLVM 타입.
    pub(crate) ty: VTy,
}

/// 클로저 캡처 하나의 코드젠 정보 — `storage_ty`는 클로저 객체 필드와
/// 합성 함수 파라미터의 LLVM 타입이다(ByRef/ByMutRef는 호출자 alloca를
/// 가리키는 ptr, ByValue는 값 복사).
#[derive(Clone)]
pub(crate) struct ClosureCaptureInfo {
    /// 캡처한 바깥 변수의 심볼.
    pub(crate) name: ko_symbol::SymbolId,
    /// 참조로 캡처했는지(ByRef/ByMutRef) — false면 값 복사.
    pub(crate) by_ref: bool,
    /// 클로저 객체 필드/합성 함수 파라미터의 LLVM 저장 타입.
    pub(crate) storage_ty: VTy,
    /// ByRef 바인딩 시 locals에 기록할 값 타입(ByValue는 storage_ty와 동일).
    pub(crate) inner_ty: VTy,
}

/// 컴파일된 클로저 하나 — 합성 함수 시그니처와 객체 레이아웃.
#[derive(Clone)]
pub(crate) struct ClosureInfo {
    /// mangled 합성 함수명 `@"ko:lambda.N"`.
    pub(crate) mangled: String,
    /// 캡처 — 합성 함수 파라미터 선행 순서와 객체 필드 순서(0번은 fn ptr).
    pub(crate) captures: Vec<ClosureCaptureInfo>,
    /// 선언된 람다 파라미터 타입(인자 수/타입 검사용).
    pub(crate) param_tys: Vec<VTy>,
}

/// emit 대기 중인 합성 람다 함수 — 본문은 현재 함수를 끝낸 뒤 방출한다.
#[derive(Clone)]
pub(crate) struct PendingLambda {
    /// `closures` 인덱스 — `ClosureInfo` 벡터 위치.
    pub(crate) info: usize,
    /// 람다 파라미터 (심볼, 선언 타입) 목록.
    pub(crate) params: Vec<(ko_symbol::SymbolId, TypeId)>,
    /// 람다 본문 블록 — 합성 함수로 그대로 옮겨 emit한다.
    pub(crate) body: HBlock,
}
