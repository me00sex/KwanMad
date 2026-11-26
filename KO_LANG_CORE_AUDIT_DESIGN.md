# KO Lang 핵심 언어 영역 정밀 감사 설계

- 작성일: 2026-09-29
- 상태: **감사 설계 승인됨 (2026-09-29); 구현 계획 승인 대기**
- 범위 선택: 12개 영역 감사 + 재현 가능한 결함 수정

## 목표

KO Lang의 핵심 언어 기능에서 문서·타입·CLI·백엔드가 주장하는 기능과 실제 소스→실행 경로의 차이를 확인한다. 영역마다 선언, 구현 경로, 지원 한계, 테스트 근거를 연결해 “선언 대비 구현 격차 + 미구현 + 하드코딩 의심 지점” 목록을 만든다. 실제로 재현/검증한 결함은 회귀 테스트와 함께 최소 변경으로 수정한다.

## 감사 범위

1. Lexical Analysis — `ko-lexer`, token/span
2. Parsing — `ko-parser`, `ko-ast`
3. Semantic Analysis — resolver, type checker, borrow checker, CLI `check`/`lint` wiring
4. Code Generation — HIR/MIR, bytecode/VM, LLVM, C/WASM build paths
5. Interpreter/Runtime — tree interpreter, bytecode VM, runtime and embedding paths
6. Standard Library — UDL builtin declarations and interpreter/VM/backend implementations
7. Type System — `ko-type`, type checking, HIR lowering, backend type representation
8. Concurrency — async/await, channels, actors, scheduler/runtime support
9. Memory Management — borrow analysis, drop/MIR, VM GC, runtime allocation
10. Module System — `use`/path parsing, resolution, package/lock behavior
11. Error Handling — parse/runtime errors and try/catch/throw across backends
12. Pattern Matching — parser/AST/HIR patterns, interpreter and backend matching

## 증거 및 분류 규칙

각 findings 행에는 다음을 기록한다.

- **상태:** 구현됨 / 부분 구현 / 미구현 / 하드코딩 의심 / 결함 확인
- **선언 근거:** 문서, public API, AST/type/command/backend help 등
- **실제 경로:** 입력이 어디서 생성되어 어느 구현까지 도달하는지
- **차이/영향:** 실행 사용자에게 관찰되는 부족 동작/오류
- **검증:** 테스트명 또는 작은 재현, 실행 명령과 결과
- **우선순위:** P0–P3, 근거와 영향 범위 포함

키워드 `TODO`, `Unsupported`, 문서 주석만으로 누락이라고 판정하지 않는다. 호출 경로와 소비자를 추적한다. “하드코딩 의심”은 사용자 입력/프로파일/실행 조건에서 고정 동작이 영향을 주는지 확인한 뒤에만 확인 결함으로 승격한다. 미지원 동작이 사용자에게 명시적 오류를 반환하면 “미구현/부분 구현”으로 기록하되 조용한 성공으로 가장하는 동작과 구분한다.

## 작업 방식과 수정 경계

- 먼저 언어 경로를 구성별로 추적하고 `findings.md`에 증거를 누적한다.
- 설계 문서의 사용자 검토가 끝난 뒤, 감사 결과를 바탕으로 별도 수정 계획을 작성하고 다시 검토한다.
- 구현 시 사용자 추가 승인 없이 async/channel/actor, 새 모듈 모델 또는 새 표준 라이브러리 계약 같은 대형 언어 기능을 임의 설계하지 않는다. 해당 영역은 실제 부재가 확인되면 범위·의존성·선택지를 적어 후속 작업으로 남긴다.
- 수정 우선순위는 빌드/테스트 차단, 조용한 오동작, 선언된 핵심 동작 불일치, 그 밖의 제한 순으로 정한다.
- 테스트는 가능한 경우 먼저 사용자 관찰 가능한 경계(CLI, 공개 API, 프로그램 입력/출력)에서 실패를 재현한 뒤 수정한다. 내부 구현 테스트는 해당 경계로 격리할 수 없는 경우에 한해 쓴다.
- 기존 사용자 변경과 미관련 파일은 건드리지 않고, 확인한 버그를 고치는 최소한의 파일만 수정한다.
- 감사 설계는 승인됐지만 이 문서에 제시할 구현 범위/계획은 별도 승인 전까지 코드 변경을 시작하지 않는다.

## 현재 기준선 (검증 완료)

- `cargo check --workspace --all-targets`는 `ko-llvm/src/lib.rs` 컴파일 오류 7건으로 실패: 존재하지 않는 `crate::desugar` 및 `crate::Pattern` 경로 참조, `str_ptr`와 `compile_struct_literal` 중복 정의, HIR Assign destructuring에서 `span` 필드 누락.
- `cargo test --workspace`는 같은 `ko-llvm` 컴파일 실패로 테스트 실행에 진입하지 못했다.
- `cargo test -p ko-vm`: 58 passed, 0 failed.
- 독립 실행 가능한 crate 테스트 합계(lexer/parser/semantic/typecheck/HIR/MIR/interpreter/bytecode/VM/package/debug): 349 passed, 0 failed.
- 이 baseline은 영역 전체의 회귀 검증 결과가 아니다. LLVM 빌드 차단을 수리해야 workspace 전체와 CLI 통합을 검증할 수 있다.

## 조사 시작 시점의 검증 후보 (확정 finding 아님)

1. VM 컬렉션 생성 시 GC 루트 경계: NewList/NewMap/NewTuple에서 자식 값이 VM stack에서 임시 로컬로 이동한 뒤 `alloc_gc`가 호출되는 것으로 보인다. collector가 실제 실행 중인 구성 값에 도달하지 못하는지 GC threshold를 넘는 공개 프로그램으로 재현한다.
2. CLI backend/release 처리: `run_file` 인자는 release 값을 받으나 현재 본문에서 무시되는 것으로 보이며, `llvm`/`bytecode` 이외 backend 문자열이 tree 경로로 흐를 가능성이 보인다. CLI help·문서 계약을 확인하고 사용자 관찰 가능한 테스트로 검증한다.
3. HIR for-loop increment: `counter + 1` 하강의 정수 경계 동작을 언어 의미 계약과 대조한다.

후보는 재현 확인 전 최종 보고서의 확정 버그로 세지 않는다.

## 검증 계획

1. 기준선 오류를 정리하여 `cargo check --workspace --all-targets`가 실행 가능한 상태로 만든다.
2. 각 수정별 실패 재현 및 해당 crate 테스트를 실행한다.
3. 최종에 `cargo check --workspace --all-targets`와 `cargo test --workspace`를 다시 실행하고 실제 출력/통과 수를 보고한다.
4. 외부 툴체인/플랫폼 때문에 특정 기능을 실행하지 못한 경우 이를 통과로 간주하지 않고 제한 사항으로 기록한다.

## 문서 산출물

- `findings.md`: 12개 영역 감사 증거 및 우선순위 finding 목록
- `KO_LANG_CORE_AUDIT_DESIGN.md`: 본 감사·수정 범위의 설계와 사용자 검토 기록
- `task_plan.md` 및 `progress.md`: 지속 진행 상황, 검증 명령, 오류 및 후속 과제
