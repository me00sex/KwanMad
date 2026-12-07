# Co lang async/await

`async fn`과 `await`는 4개 백엔드(interpreter, VM/bytecode, LLVM native,
WASM)에서 동일한 협조적 태스크 의미론을 제공한다.

## 기본 사용법

```co
async fn fetch(id: Int) -> Int {
    let a = await step1(id)
    let b = await step2(a)
    return a + b
}

async fn main() {
    let r = await fetch(1)   // 태스크 완료까지 스케줄
    println(r)
}
```

- `async fn` 호출은 **태스크를 생성**할 뿐 즉시 실행하지 않는다.
- `await t`는 태스크가 완료될 때까지 **round-robin 스케줄러**가 모든
  등록 태스크를 공정하게 한 스텝씩 poll한다 — 진정한 인터리빙.
- await하지 않은 태스크는 프로그램 종료 시 `drain`되어 실행된다
  (fire-and-forget = spawn과 동일).

## spawn

```co
async fn work(x: Int) -> Int { println(100 + x); return x * 2 }

async fn main() {
    let t = spawn(work, 21)   // 명시적 태스크 생성
    println(t)                // "task"
    let r = await t           // 42
    println(r)
}
```

- `spawn(f, args...)` — `f`가 async 함수(또는 함수 값)면 태스크 반환.
  이미 Task인 값은 그대로 반환, 동기 함수는 즉시 실행(태스크 아님).
- LLVM 백엔드는 `spawn`의 첫 인자가 **함수 이름**이어야 한다
  (함수 값/클로저 경유 spawn 미지원 — 명시적 오류).

## await 규칙

- `await`는 **단항 연산자**: `await f() + 1`은 `(await f()) + 1`.
- 태스크가 아닌 값의 `await`는 eager 폴백(그대로 반환).
- `return await f()` 지원.
- await는 최상위 문장뿐 아니라 임의 표현식 위치(`let x = await f()`,
  `if`/`try` 블록 내부 등)에서 동작한다 — 내부 위치는 인라인
  스케줄링으로 lowering된다.

## 에러 전파

- 태스크 안의 `throw`는 태스크 결과의 에러로 기록되고, `await`한
  쪽에서 예외로 재표면화된다 — `try/catch`가 정상 포착.
- 에러를 await하지 않은 태스크는 drain 시 에러가 보고된다.
- 순환 대기(서로를 await)는 데드락으로 명시 오류:
  `deadlock: no runnable async tasks (cyclic task dependency?)`

## 백엔드 구현

| 백엔드 | 태스크 표현 | 스케줄러 |
|---|---|---|
| interpreter | `Value::Task/Suspend` + `TaskRegistry` | `schedule_until`/`poll_task_step`/`drain_tasks` |
| VM/bytecode | `Obj::Task/Suspend` + heap | 동일 round-robin |
| LLVM/WASM | `%co.value` tag 11/12 + `%co.task`/`%co.susp` | `co:pass`/`co:step`/`co:await`/`co:drain` IR |

모든 백엔드가 `co_ast::async_desugar::desugar_program`으로 async fn을
세그먼트 체인(원래 fn + `__co_async_*` 연속체)으로 lowering한다.
LLVM/WASM은 추가로 argbuf 규약(`i64 fn(i64)`)과 태스크 런타임 IR을
사용한다 — `crates/co-llvm/src/lib.rs`의 `ASYNC_RT` 참조.

## cancel

```co
let t = spawn(work)
cancel(t)          // 협조적 취소 요청 — 태스크 핸들 반환
let r = await t    // "task failed: cancelled" 오류
```

- `cancel(t)`은 즉시 반환한다 — 실제 종료는 태스크의 **다음 poll 경계**에서
  일어나므로 실행 중인 세그먼트는 중간에 끊기지 않는다(협조적 취소).
- 취소된 태스크를 await하면 `"task failed: cancelled"` 오류가 표면화된다.
  await하지 않은 채 끝나면 drain에서 같은 오류가 보고된다.
- 태스크가 아닌 값에 `cancel`을 호출하면 명시적 타입 오류.
- 4개 백엔드 동일: 인터프리터/VM은 `cancelled` 플래그,
  LLVM/WASM은 `%co.task` 필드 10 + `co:cancel`/`co:step` cancelpath.

## is_done

```co
let t = spawn(work)
is_done(t)   // false — 아직 실행 전/실행 중
let r = await t
is_done(t)   // true — 완료(에러 종료 포함)
```

- 완료 여부를 non-blocking으로 조회한다. 에러/취소로 끝난 태스크도
  완료로 간주한다(`result` 존재 여부).
- 태스크가 아닌 값에 `is_done`을 호출하면 명시적 타입 오류
  (인터프리터/VM: `is_done expects a task`, LLVM/WASM: `co:die`).
- `await t` 자체가 join 역할을 하므로 별도 `join`은 두지 않는다.

## 데드락 진단

어느 태스크도 진행할 수 없는 상태(순환 대기)가 되면 스케줄러가
실패하기 전에 wait-for 관계를 출력한다:

```
deadlock: no runnable tasks — wait-for edges:
  task#0 'main' waits on task#1 'worker'
  task#1 'worker' waits on task#2 'worker'
  task#2 'worker' waits on task#1 'worker'
```

- 인터프리터/VM: `deadlock_report`가 레지스트리의 미완료 태스크마다
  `task#<id> '<함수명>' waits on task#<id> '<함수명>'`을 나열한다
  (`__co_async_*` 세그먼트명은 원래 함수명으로 표시).
- LLVM/WASM: `%co.task` 필드 9에 함수명 C 문자열을 저장하고
  `co:deadlock` IR이 같은 형식으로 출력한다.
- 참고: LLVM 백엔드는 값 채널 제약(i64 클로저 반환, `Value→I64`
  언박스)으로 태스크 핸들을 공유하는 wait-cycle을 사용자 수준에서
  표현하기 어렵다 — 진단 코드는 구현돼 있으나 발동 조건이 제한적.
  인터프리터/VM은 클로저 캡처 env 공유로 표현 가능하다.

## 한계

- 태스크 핸들의 `println`은 `"task"`/`"suspend"` 표시(세부 상태 없음).
- 데드락 진단은 태스크 id/함수명/대기 관계를 보여주지만, 스케줄러
  내부 상태(in_step 등)는 표시하지 않는다.
- 취소는 협조적 — 실행 중 세그먼트 완료 후 다음 await/재개 경계에서
  종료되며, 이미 완료된 태스크의 cancel은 무시된다(에러 없음).
