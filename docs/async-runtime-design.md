# Co lang — Async/await 런타임 아키텍처 설계

상태: 설계안 (미구현). 현재 `async fn`/`await`는 eager MVP — `await x`는 `x`를
즉시 평가하고 `async fn`은 일반 함수와 동일하게 동작한다
(`crates/co-interpreter/src/eval.rs` `Expr::Await` 위임,
`crates/co-bytecode/src/compile.rs` 동일, `crates/co-llvm` 동일).

## 1. 목표와 비목표

목표:
- `async fn f() -> T`가 `Future<T>` 값을 반환하고, `await fut`가 실제로
  제어를 양보(suspend/resume)하는 단일 스레드 cooperative 동시성.
- 인터프리터 / 바이트코드+VM / LLVM 네이티브 / WASM 네 백엔드에서 의미론 parity.
- 기존 eager MVP 코드가 깨지지 않도록 점진 도입(기능 플래그/에디션).

비목표 (명시적 제외):
- 멀티 스레드/병렬 실행, work-stealing 스케줄러.
- `select!`, 스트림, cancellation token, `spawn` API의 완전한 일반화.
  (최소 `spawn`/`block_on`만 제공)
- LLVM 백엔드의 네이티브 스레드 기반 실행.

## 2. 핵심 결정: 상태기계 desugar (HIR 레벨)

세 가지 후보 중 **HIR desugar**를 선택한다:

| 방식 | 판정 |
|---|---|
| A. 인터프리터 전용 Future 값 + 백엔드별 개별 구현 | 기각 — 4개 백엔드에 각각 상태기계/코루틴 구현 필요, parity 유지 비용 큼 |
| B. LLVM 코루틴 intrinsics (`llvm.coro.*`) | 기각 — wasm32 타깃 미지원, 네이티브만 가능해 parity 불가 |
| C. **HIR/MIR 레벨 상태기계 desugar** | 채택 — 일반 제어흐름(for/while/match/try)으로 표현되므로 기존 코드젠 전부 재사용 |

### 2.1 desugar 결과물

`async fn fetch(n: Int) -> Int { let a = g(); await h(); a + n }`는
다음과 동치인 일반 HIR로 재작성된다:

```
fn fetch$async(frame: Ptr, n: Int) -> Int   ; frame = {state:i64, locals...}
  loop {
    switch frame.state {
      0 => { let a = g(); frame.a = a;
             frame.state = 1; yield; }        ; await h() 직전 suspend
      1 => { let r = h(); frame.r = r;
             frame.state = 2;
             return frame.a + n }
    }
  }
fn fetch(n: Int) -> Future { return Future{ fn: fetch$async, frame: alloc() } }
```

- **suspend 포인트 = `await` 위치마다 state 번호 부여**. await 대상이
  Future이면 완료될 때까지, 일반 값이면 한 번 yield 후 즉시 재개.
- **locals/frame**: await를 가로지르는 모든 지역·임시값은 heap frame에
  spill. frame은 `co:alloc`(LLVM)/`Rc<RefCell>` 슬롯(interpreter)/
  Value::List 슬롯(VM) 등 백엔드 기존 할당 경로 재사용.
- **재진입**: 스케줄러가 `future.fn(frame, args...)`를 호출. 각 호출은
  "다음 suspend까지 실행" 후 frame.state를 갱신하고 반환값으로
  `Pending`/`Ready(v)` 태그를 돌려준다.

### 2.2 왜 이 방식인가

- 상태기계는 **이미 검증된 코드젠 경로**(match/while/heap alloc)만 사용 —
  백엔드별 신규 개념이 없다.
- `try/catch`, `match`, `for`, 클로저 캡처가 suspend를 가로질러도 frame에
  locals가 있으므로 자연스럽게 동작 (클로저가 frame을 캡처하는 경우는
  frame이 heap 객체라 문제없음).
- 디버거/LSP도 일반 함수로 보이므로 추가 작업 최소.

## 3. 값 표현과 타입

### 3.1 `Future<T>` 표현

- HIR 타입: `TypeData::Named { name: "Future", params: [T] }` — 기존
  `Option`/`Result`와 동일한 generic named 처리.
- 런타임 값: 태그드 박스 `{ tag=FUTURE, fn_ptr, frame_ptr, result_slot }`.
  - 인터프리터: `Value::Future(Rc<RefCell<FutureState>>)` 신규 variant.
  - VM: `Value::Future` variant + `MakeFuture`/`PollFuture` opcode.
  - LLVM: 기존 `%co.value` 박스 + tag 번호 신규 할당(현재 tag 10=enum까지
    사용 중 — 다음 빈 번호 사용, wasm 네이티브 공용).
  - WASM: 동일 IR이 wasm32로 내려가므로 자동 parity.

### 3.2 `await` 의미론

`await e`는 다음 순서로 평가:
1. `e` 평가. `Future`가 아니면 값을 그대로 사용(단 한 번의 양보 — 공정성).
2. `Future`면 스케줄러에 현재 태스크를 재등록하고 `Pending` 반환.
3. 스케줄러가 다른 준비된 태스크를 실행. future가 `Ready`가 되면 대기
   태스크를 재등록.
4. 재개 시 `await` 식의 값은 future의 결과(또는 전파된 예외).

예외: future 내부에서 throw → await 지점에서 동일 예외 재전파.
현재 태스크의 frame은 폐기.

## 4. 스케줄러 (co-runtime + 백엔드별 얇은 어댑터)

```
struct Scheduler {
    queue: VecDeque<Task>,        // 준비된 태스크
    current: Option<Task>,        // 실행 중 태스크
    block_on: Option<oneshot>,    // 최상위 future 대기
}
struct Task { future: Value, frame: Frame, waiters: Vec<TaskId> }
```

- `poll(task)` → `Ready(v)`/`Pending`. Pending이면 큐 뒤로 (round-robin).
- `block_on(fut)`: 큐가 비고 current도 없을 때까지 루프; 최종 결과 반환.
  교착(모두 Pending + 외부 이벤트 없음)은 명시적 오류 `deadlock detected`.
- 최상위 `co run` 진입점: 프로그램에 async main이 있으면 `block_on`
  경유, 아니면 기존 eager 경로 유지(하위호환).

백엔드 매핑:
- **인터프리터**: `Env`/`Value`에 Future variant 추가, `eval_expr(Await)`가
  스케줄러 hook 호출. desugar된 상태기계는 일반 AST로 eval.
- **VM/bytecode**: `MakeFuture`/`PollFuture` opcode 2개 추가. 스케줄러는
  `co-vm`의 interpreter 루프 바깥에 위치 — VM은 이미 suspend/resume이
  필요 없는 구조라 태스크별 VM 인스턴스 or 명시적 재진입으로 구현.
  *구현 난이도 상: VM이 단일 call stack이라 태스크 전환 시 stack 분리가
  필요 — frame 구조를 태스크별로 복제하는 방식 채택.*
- **LLVM**: 상태기계는 일반 함수로 컴파일되므로 스케줄러만 C/IR로 구현.
  `co:sched_poll` 런타임 헬퍼 + 태스크 큐는 `%co.value` 리스트 재사용.
- **WASM**: 동일 IR → wasm32, `co:alloc` 힙 프레임 사용. 단일 스레드라
  모델 그대로 성립.

## 5. 단계별 도입 계획

| Phase | 내용 | 검증 |
|---|---|---|
| P0 | HIR desugar + `Future` 값 + 인터프리터 스케줄러 | `async fn` 두 개가 번갈아 출력 |
| P1 | `await` 체이닝/예외 전파/`block_on` | 인터프리터 e2e |
| P2 | bytecode `MakeFuture`/`PollFuture` + VM 태스크 큐 | VM e2e parity |
| P3 | LLVM 상태기계 + `co:sched_*` 런타임 | 네이티브 e2e |
| P4 | WASM 검증 (P3 IR 재사용) | wasm e2e |
| P5 | `spawn` 최소 API, deadlock 진단, 문서 | 전체 회귀 |

각 Phase는 독립 머지 가능 — P0만으로도 인터프리터에서 진짜 suspend가
동작하고, 나머지는 백엔드 포팅이다.

## 6. 리스크와 완화

- **VM 스택 분리 복잡도** — P2에서 가장 큰 작업. 태스크별 stack segment를
  할당하는 대신, desugar된 상태기계가 모든 locals를 frame에 두므로
  VM stack은 poll 호출 동안만 사용 → 태스크 전환 시 stack을 저장/복원
  하는 것으로 단순화 가능.
- **재진입 시 인자 보존** — frame에 args도 spill. 캡처된 클로저와의
  상호작용은 frame이 heap라 안전.
- **디버깅** — 상태기계는 일반 코드라 기존 breakpoint가 suspend/resume
  경계에서 자연스럽게 동작. 스택 트레이스는 "async fn 심볼"로 표시.
- **동작 변화** — MVP eager 의미론과 결과가 달라지는 프로그램 존재
  가능(순서 의존). `co.toml`/매니페스트에 `edition = "async-v2"` 같은
  게이트 권장.
# Co lang — Async/await 런타임 아키텍처 설계

상태: 설계안 (미구현). 현재 `async fn`/`await`는 eager MVP — `await x`는 `x`를
즉시 평가하고 `async fn`은 일반 함수와 동일하게 동작한다
(`crates/co-interpreter/src/eval.rs` `Expr::Await` 위임,
`crates/co-bytecode/src/compile.rs` 동일, `crates/co-llvm` 동일).

## 1. 목표와 비목표

목표:
- `async fn f() -> T`가 `Future<T>` 값을 반환하고, `await fut`가 실제로
  제어를 양보(suspend/resume)하는 단일 스레드 cooperative 동시성.
- 인터프리터 / 바이트코드+VM / LLVM 네이티브 / WASM 네 백엔드에서 의미론 parity.
- 기존 eager MVP 코드가 깨지지 않도록 점진 도입(기능 플래그/에디션).

비목표 (명시적 제외):
- 멀티 스레드/병렬 실행, work-stealing 스케줄러.
- `select!`, 스트림, cancellation token, `spawn` API의 완전한 일반화.
  (최소 `spawn`/`block_on`만 제공)
- LLVM 백엔드의 네이티브 스레드 기반 실행.

## 2. 핵심 결정: 상태기계 desugar (HIR 레벨)

세 가지 후보 중 **HIR desugar**를 선택한다:

| 방식 | 판정 |
|---|---|
| A. 인터프리터 전용 Future 값 + 백엔드별 개별 구현 | 기각 — 4개 백엔드에 각각 상태기계/코루틴 구현 필요, parity 유지 비용 큼 |
| B. LLVM 코루틴 intrinsics (`llvm.coro.*`) | 기각 — wasm32 타깃 미지원, 네이티브만 가능해 parity 불가 |
| C. **HIR/MIR 레벨 상태기계 desugar** | 채택 — 일반 제어흐름(for/while/match/try)으로 표현되므로 기존 코드젠 전부 재사용 |

### 2.1 desugar 결과물

`async fn fetch(n: Int) -> Int { let a = g(); await h(); a + n }`는
다음과 동치인 일반 HIR로 재작성된다:

```
fn fetch$async(frame: Ptr, n: Int) -> Int   ; frame = {state:i64, locals...}
  loop {
    switch frame.state {
      0 => { let a = g(); frame.a = a;
             frame.state = 1; yield; }        ; await h() 직전 suspend
      1 => { let r = h(); frame.r = r;
             frame.state = 2;
             return frame.a + n }
    }
  }
fn fetch(n: Int) -> Future { return Future{ fn: fetch$async, frame: alloc() } }
```

- **suspend 포인트 = `await` 위치마다 state 번호 부여**. await 대상이
  Future이면 완료될 때까지, 일반 값이면 한 번 yield 후 즉시 재개.
- **locals/frame**: await를 가로지르는 모든 지역·임시값은 heap frame에
  spill. frame은 `co:alloc`(LLVM)/`Rc<RefCell>` 슬롯(interpreter)/
  Value::List 슬롯(VM) 등 백엔드 기존 할당 경로 재사용.
- **재진입**: 스케줄러가 `future.fn(frame, args...)`를 호출. 각 호출은
  "다음 suspend까지 실행" 후 frame.state를 갱신하고 반환값으로
  `Pending`/`Ready(v)` 태그를 돌려준다.

### 2.2 왜 이 방식인가

- 상태기계는 **이미 검증된 코드젠 경로**(match/while/heap alloc)만 사용 —
  백엔드별 신규 개념이 없다.
- `try/catch`, `match`, `for`, 클로저 캡처가 suspend를 가로질러도 frame에
  locals가 있으므로 자연스럽게 동작 (클로저가 frame을 캡처하는 경우는
  frame이 heap 객체라 문제없음).
- 디버거/LSP도 일반 함수로 보이므로 추가 작업 최소.

## 3. 값 표현과 타입

### 3.1 `Future<T>` 표현

- HIR 타입: `TypeData::Named { name: "Future", params: [T] }` — 기존
  `Option`/`Result`와 동일한 generic named 처리.
- 런타임 값: 태그드 박스 `{ tag=FUTURE, fn_ptr, frame_ptr, result_slot }`.
  - 인터프리터: `Value::Future(Rc<RefCell<FutureState>>)` 신규 variant.
  - VM: `Value::Future` variant + `MakeFuture`/`PollFuture` opcode.
  - LLVM: 기존 `%co.value` 박스 + tag 번호 신규 할당(현재 tag 10=enum까지
    사용 중 — 다음 빈 번호 사용, wasm 네이티브 공용).
  - WASM: 동일 IR이 wasm32로 내려가므로 자동 parity.

### 3.2 `await` 의미론

`await e`는 다음 순서로 평가:
1. `e` 평가. `Future`가 아니면 값을 그대로 사용(단 한 번의 양보 — 공정성).
2. `Future`면 스케줄러에 현재 태스크를 재등록하고 `Pending` 반환.
3. 스케줄러가 다른 준비된 태스크를 실행. future가 `Ready`가 되면 대기
   태스크를 재등록.
4. 재개 시 `await` 식의 값은 future의 결과(또는 전파된 예외).

예외: future 내부에서 throw → await 지점에서 동일 예외 재전파.
현재 태스크의 frame은 폐기.

## 4. 스케줄러 (co-runtime + 백엔드별 얇은 어댑터)

```
struct Scheduler {
    queue: VecDeque<Task>,        // 준비된 태스크
    current: Option<Task>,        // 실행 중 태스크
    block_on: Option<oneshot>,    // 최상위 future 대기
}
struct Task { future: Value, frame: Frame, waiters: Vec<TaskId> }
```

- `poll(task)` → `Ready(v)`/`Pending`. Pending이면 큐 뒤로 (round-robin).
- `block_on(fut)`: 큐가 비고 current도 없을 때까지 루프; 최종 결과 반환.
  교착(모두 Pending + 외부 이벤트 없음)은 명시적 오류 `deadlock detected`.
- 최상위 `co run` 진입점: 프로그램에 async main이 있으면 `block_on`
  경유, 아니면 기존 eager 경로 유지(하위호환).

백엔드 매핑:
- **인터프리터**: `Env`/`Value`에 Future variant 추가, `eval_expr(Await)`가
  스케줄러 hook 호출. desugar된 상태기계는 일반 AST로 eval.
- **VM/bytecode**: `MakeFuture`/`PollFuture` opcode 2개 추가. 스케줄러는
  `co-vm`의 interpreter 루프 바깥에 위치 — VM은 이미 suspend/resume이
  필요 없는 구조라 태스크별 VM 인스턴스 or 명시적 재진입으로 구현.
  *구현 난이도 상: VM이 단일 call stack이라 태스크 전환 시 stack 분리가
  필요 — frame 구조를 태스크별로 복제하는 방식 채택.*
- **LLVM**: 상태기계는 일반 함수로 컴파일되므로 스케줄러만 C/IR로 구현.
  `co:sched_poll` 런타임 헬퍼 + 태스크 큐는 `%co.value` 리스트 재사용.
- **WASM**: 동일 IR → wasm32, `co:alloc` 힙 프레임 사용. 단일 스레드라
  모델 그대로 성립.

## 5. 단계별 도입 계획

| Phase | 내용 | 검증 |
|---|---|---|
| P0 | HIR desugar + `Future` 값 + 인터프리터 스케줄러 | `async fn` 두 개가 번갈아 출력 |
| P1 | `await` 체이닝/예외 전파/`block_on` | 인터프리터 e2e |
| P2 | bytecode `MakeFuture`/`PollFuture` + VM 태스크 큐 | VM e2e parity |
| P3 | LLVM 상태기계 + `co:sched_*` 런타임 | 네이티브 e2e |
| P4 | WASM 검증 (P3 IR 재사용) | wasm e2e |
| P5 | `spawn` 최소 API, deadlock 진단, 문서 | 전체 회귀 |

각 Phase는 독립 머지 가능 — P0만으로도 인터프리터에서 진짜 suspend가
동작하고, 나머지는 백엔드 포팅이다.

## 6. 리스크와 완화

- **VM 스택 분리 복잡도** — P2에서 가장 큰 작업. 태스크별 stack segment를
  할당하는 대신, desugar된 상태기계가 모든 locals를 frame에 두므로
  VM stack은 poll 호출 동안만 사용 → 태스크 전환 시 stack을 저장/복원
  하는 것으로 단순화 가능.
- **재진입 시 인자 보존** — frame에 args도 spill. 캡처된 클로저와의
  상호작용은 frame이 heap라 안전.
- **디버깅** — 상태기계는 일반 코드라 기존 breakpoint가 suspend/resume
  경계에서 자연스럽게 동작. 스택 트레이스는 "async fn 심볼"로 표시.
- **동작 변화** — MVP eager 의미론과 결과가 달라지는 프로그램 존재
  가능(순서 의존). `co.toml`/매니페스트에 `edition = "async-v2"` 같은
  게이트 권장.


## 구현 상태 (2026-02 갱신)

- **P0 완료** — HIR desugar 대신 AST 수준 세그먼트 체인 desugar로
  구현. 인터프리터 `Value::Task`/`Suspend`/`TaskRegistry`.
- **P1 완료** — round-robin 스케줄러(`schedule_until`/`poll_task_step`/
  `drain_tasks`)로 진정한 협조적 인터리빙. await되지 않은 태스크도
  종료 시 drain.
- **P2 완료** — bytecode/VM 포팅. desugar는 `co_ast::async_desugar`로
  공유, VM에 `Value::Task`/`Suspend` + `Obj::Task`/`Suspend` +
  빌트인 3종 + 동일 스케줄러 + try 핸들러 격리. 인터프리터와 출력
  parity 확인.
- **P3/P4 미착수** — LLVM/WASM은 eager 의미론 유지. 네이티브/wasm
  코드젠에 태스크 스케줄러 런타임(태스크 객체 + suspend 마커 +
  폴링 루프 + 연속체 호출 ABI)이 필요 — 최대 잔여 작업.
- P5(spawn API/문서)는 미착수 — 현재 fire-and-forget 호출이
  spawn과 동일 의미론.

## P3 구현 청사진 (LLVM/WASM — 다음 세션용 확정안)

### 값/객체 표현
- `%co.value = { i64 tag, i64 aux, ptr payload }` (24B) 재사용.
  새 태그: `11=Task`, `12=Suspend`.
- `%co.task = type { i64 tag, ptr resume, ptr args, ptr waiting_on,
  ptr result, ptr next }` — resume은 `ptr (ptr)` 시그니처의
  per-segment 래퍼 함수 포인터, args는 `%co.list`, next는 레지스트리
  연결리스트.
- `%co.suspend = type { ptr on, ptr resume, ptr args }`.

### 세그먼트 resume 래퍼 (핵심 ABI)
- desugar된 각 `__co_async_f_N(params...)`에 대해 이미터가 추가로
  `define ptr @"__co_res_N"(ptr %t)` 생성: 태스크의 args 리스트에서
  i번째 %co.value를 꺼내 각 파라미터 타입으로 unbox(i64/double/ptr)
  → segN 호출 → 결과를 box해 반환. **타입은 이미터가 아니까 래퍼도
  정적으로 생성 가능** — 동적 호출 문제 해결.
- 태스크 생성: async fn 호출 사이트에서 `co:task_new(resume_ptr,
  args_list)` — 인자는 이미 평가된 %co.value들 → `co:list_new`+store.

### 런타임 함수 (IR 프렐류드, co:alloc 등과 동일 패턴)
- `co:task_new(ptr resume, ptr args) -> ptr`
- `co:istask(ptr v) -> i64` — tag==11 검사
- `co:suspend(ptr task, ptr resume, ptr args) -> ptr` — 태그 12 생성
- `co:await(ptr v) -> ptr` — Task면 스케줄 루프:
  레지스트리 순회, 각 태스크 poll 1회/라운드(round-robin).
  waiting_on 자식 미완료 시 스킵, 완료 시 args 마지막 슬롯을
  자식 result로 패치 후 resume 호출. Suspend 마커 반환 시
  waiting_on/resume/args 갱신, Task 아니면 그대로 반환.
- 데드락: runnable 없는 라운드 → `co:die("deadlock: ...")`.
- `uses_rt` 게이트에 async 사용 플래그 추가.

### 코드젠 변경점
- `co_ast::async_desugar`를 LLVM 파이프라인 AST→HIR 전에 적용
  (bytecode와 동일 — 멱등).
- HIR `Await` 소실 문제: `lower.rs`의 `AE::Await`를 operand 대신
  `__co_await(operand)` call로 lowering하거나 HExpr::Await 유지 —
  MIR/LLVM 매치 영향 검토 필요. **권장**: lower.rs에서 Await를
  Path("__co_await") Call로 재작성 (HIR 변경 0).
- `__co_istask`/`__co_suspend`/`__co_await` 이름 → 런타임 함수로
  해석 (builtin_id 테이블 확장 또는 emitter 이름 테이블).
- `is_async` 함수 호출 사이트: HIR resolved name → async 집합
  확인 → `call` 대신 `co:task_new`+래퍼 포인터 방출.
- async fn 자체는 일반 함수로 방출(세그먼트0=원래 시그니처) —
  호출되지 않고 resume 래퍼로만 진입.

### 에러 전파
- 태스크 실패: result에 에러 박스 저장. `co:await`가 실패 태스크를
  기다리면 `@co:exc_value`에 박스를 store하고 현재 핸들러 라벨로
  분기 — 기존 try/catch 경로 재사용(throw 값 parity).
- 주의: poll 중 핸들러 격리는 네이티브에서 불가 — 태스크 세그먼트의
  throw가 바깥 catch를 오염시키지 않도록 resume 래퍼가 자체
  landingpad/에러 채널을 가짐 (세그먼트 반환값으로 에러 표시하는
  채널 설계 필요 — Suspend와 구분되는 Err 마커 태그 13 권장).

### 검증 순서
1. `async fn` await 없는 경우 (즉시 완료 태스크)
2. 단일 await 체인
3. 중첩/재귀/carry
4. 인터리빙 2태스크
5. try/catch 에러 전파
6. WASM 동일 IR 재사용 확인

## 7. 채널/스트림 후속 설계 (채택안, 미구현)

> 본 섹션은 §2~§6의 원안이 아니라 **실제 구현된 아키텍처**
> (AST 세그먼트 체인 desugar + `Value::Suspend{on,cont,args}` +
> `TaskInner{cont,args,waiting_on,result,in_poll}` round-robin
> 스케줄러 — 인터프리터/VM/LLVM/WASM 전부 동작 중)를 기준으로 한다.

### 7.1 채널 값 표현

- 신규 값: `Value::Channel` — 모든 백엔드의 값 표현에 태그/variant 추가.
  - 인터프리터: `Value::Channel(Rc<RefCell<ChannelInner>>)` —
    `ChannelInner { queue: VecDeque<Value>, closed: bool }`.
  - VM: `Obj::Channel` variant (태스크 객체와 동일한 heap 객체 경로).
  - LLVM/WASM: `%co.value` 신규 태그(현재 13까지 사용 — 14 권장) +
    `co:channel_new/send/recv` 런타임 함수. 채널 객체는 `%co.channel`
    = `{ ptr queue_head, i64 closed }` — 큐는 `%co.list` 재사용.
- 채널은 **unbounded MPMC** — `send`는 절대 블록하지 않는다
  (무한 버퍼, 메모리 한계까지). 블록은 `recv` 쪽에만 존재.
  단순성 우선 — bounded 채널은 `try_send`/`select`와 함께 후속.

### 7.2 빌트인 표면

| 함수 | 의미 |
|---|---|
| `channel()` | 새 채널 생성 |
| `send(ch, v)` | 큐에 추가 — 항상 즉시 반환 `()` |
| `recv(ch)` | 값 수신 — **비동기 컨텍스트에서만 블록** (§7.3) |
| `try_recv(ch)` | 비어있으면 `None`, 아니면 `Some(v)` — 즉시 반환 |
| `close(ch)` | 채널 닫기 — 이후 send는 오류, recv는 잔여 소진 후 `None` |
| `is_closed(ch)` | 닫힘 여부 |

`recv`의 블록 의미론은 `await`와 동일한 suspend 경로를 탄다 —
`let x = await recv(ch)` 형태가 1차 표면. `recv` 단독 호출은
desugar가 `await recv(ch)`로 정규화하거나, 채널 대기를 나타내는
마커 값을 반환해 `await`가 인식하게 한다(§7.3-b 권장).

### 7.3 블로킹 recv — 대기 대상 일반화 (핵심 설계 결정)

현재 `waiting_on: Option<TaskHandle>`은 **태스크에만** 대기를
표현한다. 채널 대기는 태스크가 아니므로 두 경로가 있다:

**(a) 도어벨 태스크 (비권장)** — 채널이 수신자별 가짜 TaskInner를
소유하고 send가 result를 채운다. `waiting_on` 변경 없이 동작하지만
수신자 큐·재무장(re-arm)·태스크 레지스트리 오염 등 상태가 복잡하고
데드락 리포트가 태스크가 아닌 것을 "태스크"로 표시해 진단이 나빠진다.

**(b) 대기 대상 일반화 (권장)** — `waiting_on`을 열거형으로 확장:

```rust
enum WaitTarget {
    Task(TaskHandle),
    Chan(ChannelHandle),   // 채널 큐가 비어있지 않으면 runnable
}
```

- `TaskInner.waiting_on: Option<WaitTarget>` (또는 별도
  `waiting_chan` 필드 — 태스크/채널은 상호 배타이므로 단일 enum이 깔끔).
- `poll_task_step`의 skip 조건: `WaitTarget::Chan(ch)`이면
  `ch.queue.is_empty()` 동안 skip — **값을 꺼내지 않는다**.
  깨어난 세그먼트가 `recv(ch)`를 다시 실행해 pop — 단일 스레드라
  경합 없고, 대기 자체는 "게이트"일 뿐 값 이전이 아니다.
- `Value::Suspend` 확장: `on: Option<TaskHandle>` 대신
  `wait: WaitTarget`를 싣거나, 채널용 `SuspendChan{ch,cont,args}`
  변형 추가. desugar된 `await recv(ch)` lowering이 마커를 만들고
  poll이 `WaitTarget::Chan`으로 변환한다.
- **데드락 감지가 공짜로 정확해진다**: 모든 태스크가 빈 채널을
  기다리고 sender가 없으면 runnable=0 → 기존 `deadlock_report`가
  "task#N waits on channel" 형태로 보고 (wait-for 엣지 표시도
  TaskHandle이 아닌 채널 id로 확장).
- 취소: `cancel(t)`는 기존 경로 그대로 — 채널 대기 중 태스크도
  다음 poll 경계에서 종료. 채널 닫힘은 대기 해제가 아니다 —
  `close` 후 잔여 소진 → `recv`는 `None` 반환(§7.2), 닫힌 빈 채널의
  `await recv`는 즉시 `None`을 받으므로 블록하지 않는다.

### 7.4 desugar/lowering 변경

- `await recv(ch)`는 기존 `let x = await e` 패턴에 그대로 탄다 —
  `e = recv(ch)`가 빈 채널에서 `ChanWait` 마커를 반환하도록
  builtin `recv`를 async 인지형으로 만든다.
- `async_desugar`의 await 인식: 현재 `Expr::Await{expr}`만 본다 —
  `recv(ch)`를 `await` 없이 쓰는 경우(동기 fn 내부)는 즉시
  `try_recv` 의미론으로 둘지 오류로 둘지 결정 필요. **권장**:
  채널 `recv`는 awaitable 값(`ChanWait`)을 반환하고, `await`가
  아닌 위치에서는 "비동기 대기 불가" 명시 오류 — 동기/비동기
  문맥 구분을 타입검사가 강제(§7.5).
- 세그먼트 resume: 채널 깨어남은 자식 result 주입이 아니라
  **await 식 재평가**다 — `Suspend{on:Task}`은 args 마지막 슬롯에
  결과를 넣지만 `WaitTarget::Chan`은 cont 재호출 시 `recv(ch)`가
  다시 실행돼 pop한다. desugar lowering에서 await 식이 순수
  (재평가 안전)해야 함 — `recv(ch)`는 pop 부수효과가 있으나
  "비어있지 않을 때만 깨어나므로 정확히 1회 pop"이라 안전.
  일반 await 대상(Task)이 재평가되지 않는 것과의 비대칭을
  lowering 규약에 명시해야 한다.

### 7.5 백엔드별 작업 분해

| 백엔드 | 작업 |
|---|---|
| 인터프리터 | `Value::Channel`/`ChanWait` variant, `WaitTarget` enum, `poll_task_step` skip 조건, `deadlock_report` 채널 표시, builtin 6종, `await_value`의 ChanWait→Suspend 변환 |
| VM/bytecode | `Obj::Channel`, 신규 opcode 또는 builtin id 확장, VM 측 TaskInner 상당 구조의 WaitTarget 일반화, 동일 스케줄러 의미론 |
| LLVM/WASM | `%co.value` 태그 14, `co:channel_new/send/recv/try_recv/close/is_closed` IR 런타임, task 구조체에 wait-kind 필드, `co:await`의 채널 게이트 분기 — C 런타임(`co_runtime_c.c`)과 IR 양쪽 포팅 |

공통 선행: `WaitTarget` 개념을 co-ast/co-hir 레벨 타입으로 승격할지,
백엔드 내부 표현으로 둘지 결정 — **권장**: 언어 표면은 `await
recv(ch)` 하나이므로 백엔드 내부 구현 디테일로 두고, desugar는
`Expr::Await`의 operand가 `ChanWait` 마커를 만들 수 있음을
문서화하는 수준.

### 7.6 스트림 (후속 — 채널 위의 얇은 계층)

스트림은 별도 스케줄러 없이 채널로 표현한다:

- `stream(f)` = 채널 + producer 태스크 래퍼 — `f`가 yield하는
  대신 `send` 호출. `for x in stream` 문법은 파서 확장이 필요해
  2단계로 미룬다.
- `range_stream`/`map_stream` 같은 어댑터는 채널 조합으로
  라이브러리 레벨에서 구현 가능 — 코어는 채널만 정확하면 된다.

### 7.7 열린 결정 사항

1. `recv` 단독(비-await) 호출의 처리 — 오류 vs `try_recv` 별칭.
2. bounded 채널(`channel(cap)`) — 초기 버전은 unbounded만.
3. `select`와 채널 통합 — `select([tasks])`는 태스크 전용 유지,
   채널 대기는 `select` 확장 없이 await로만.
4. 채널 닫힘 전파 — send 측이 닫힌 채널에 send → 즉시 오류 vs
   무시 후 try_recv None. **권장**: 오류 (Rust와 동일하게 명시적).
