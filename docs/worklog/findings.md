# Co lang 핵심 영역 감사 findings

> 감사 기준: 선언(문서/API/CLI/AST) → 실제 파싱·호출 경로 → 관찰 가능한 한계 → 테스트/빌드 근거. 소스에서 직접 확인한 불일치와 동적 재현 완료 여부를 구분한다. P0/P1 승인 항목은 최소 수정 및 검증을 마쳤다.

## 감사 상태
- 설계 문서 및 P0/P1 최소 수정안 사용자 승인: 2026-09-29.
- 12개 영역의 주요 경로를 조사했다. 조사되지 않은 플랫폼·임베딩 조합은 별도 제한으로 표시한다.
- 승인된 P0/P1 fixes were implemented; VM GC was changed only after the regression reproduced reliably. Async/modules/MIR and LLVM match remain out of scope.

## 분류
- **구현됨**: 핵심 경로와 테스트 근거가 확인됨.
- **부분 구현**: 제한된 구문/백엔드/타입 하위집합만 구현됨.
- **미구현**: 표면 선언 일부는 있으나 실행·소비 경로가 없음.
- **확인 결함**: 계약과 실제 동작의 불일치가 소스 경로로 입증됨. 동적 재현이 없는 항목은 별도 명시한다.
- **검증 후보**: 결함 가능성이 구체적이나 사용자 경계 재현이 아직 없어 수정 대상으로 확정하지 않음.

## 기준선·검증
- Baseline `cargo check --workspace --all-targets` was blocked by seven LLVM compile errors; after the approved P0 restoration, the final `cargo check --workspace --all-targets` passes.
- After separating LLVM runtime named type declarations from helper bodies (so `%co.value` is defined before GEP use) and correcting the exception-message global's byte-array length, final `cargo test -p co-cli --test cli` passes 34/34 and `cargo test --workspace` passes (one ignored doc test). The previous two lli collection IR failures are resolved.
- `cargo fmt --all -- --check` reports pre-existing formatting drift across many workspace files; a workspace-wide rewrite was avoided to preserve scope.
- `cargo test -p co-lexer -p co-parser -p co-semantic -p co-typecheck -p co-hir -p co-mir -p co-interpreter -p co-bytecode -p co-vm -p co-package -p co-debug`: 통과. 실행된 테스트 합계 **349 passed, 0 failed**(테스트 바이너리와 doc-test 포함; LLVM/CLI 테스트 미포함).
- GC regression now crosses the 1024 allocation threshold and reliably exposed `<corrupt string>` before the fix; temporary roots fixed the issue. The targeted test and all 61 VM tests pass.


## 12개 영역 감사표

| # | 영역 / 상태 | 선언·실제 경로의 근거 | 결과 및 한계 |
|---|---|---|---|
| 1 | Lexical Analysis — **부분 구현** | `crates/co-token/src/lib.rs`에는 `ASYNC/AWAIT/YIELD`가 있고 `co-udl` 프로파일 키워드 표에도 등록된다. `co-lexer/src/lib.rs`는 프로파일 키워드, 유니코드 식별자, 문자열 보간, 들여쓰기와 숫자 변환 오류 경로를 구현한다. 렉서 단위 테스트 28개 통과. | 실제 렉싱 기능은 확인됨. 그러나 async 계열 키워드는 토큰화될 뿐 소비자가 없고(영역 2/8), `u64`에서 `i64`로 캐스팅되는 큰 리터럴 의미는 별도 검증이 필요하다. |
| 2 | Parsing — **부분 구현** | `co-parser/src/lib.rs`: `parse_program`은 예상치 못한 최상위 토큰에 `ExpectedItem`을 기록한다. `parse_nud_primary`는 `try/throw` 등을 처리하지만 `ASYNC/AWAIT/YIELD` 분기는 없고, statement/item 시작 목록에도 없다. 패턴 파서는 literal/ident/tuple/tuple-struct/range를 처리한다. 파서 테스트 22개 통과. | async/await/yield 소스 구문은 현재 파서 실행 경로에서 받아들이지 않는다. AST에 `Pat::Or`/`Rest`가 있어도 파서가 이를 생성하는 분기는 확인되지 않았다. `..`와 `..=` 패턴도 AST에서 구별되지 않는다(영역 12). |
| 3 | Semantic Analysis — **부분 구현** | `co-semantic/src/lib.rs::Resolver::resolve`는 선언/본문 두 패스. `Item::Use`는 경로 문자열을 `imports`에 기록할 뿐이며 테스트 `resolver_use_recorded_as_noop`가 이를 명시한다. `co-cli::check_file`은 typechecker와 resolver를 호출하고 unresolved import를 경고한다. `co lint`는 MIR 기반 move 분석을 추가 수행한다. | 단일 파일 이름/타입 진단 경로는 연결돼 있다. import 자체는 해석·로딩되지 않는다. MIR lowering이 불완전하여 lint의 move 결과 범위도 MIR로 표현된 부분에 한정된다. |
| 4 | Code Generation — **부분 구현** | Bytecode 컴파일러와 VM의 컴파일·실행 테스트는 통과한다. 승인된 LLVM 복구 후 LLVM/workspace all-target check와 전체 workspace tests가 통과한다. LLVM은 match statement/expression 등 일부를 명시적 `Unsupported`로 거절한다(`co-llvm/src/lib.rs` 약 1830/2010). `co-mir`는 `co-cli::mir_file`과 `lint_file`에서 사용된다. | LLVM runtime type declaration 순서를 고쳐 `%co.value` GEP가 LLVM 22에서 typed로 인식되게 했고 예외 메시지 상수 길이 오류를 정정했다. MIR은 `lower.rs`에서 Assign target을 버리고, Expr rvalue를 결과 슬롯에 기록하지 않으며, Break/Continue를 `Unreachable`로 내린다. 따라서 범용 코드 생성 IR로는 미완성이다. |
| 5 | Interpreter/Runtime — **구현됨(트리/VM 별도 범위)** | 트리 인터프리터에는 함수·클로저·컬렉션·구조체/열거형·Option/Result 및 try/throw 구현이 있다. VM은 프레임 실행, 스택/전역/upvalue GC 루트 및 예외 핸들러를 가진다. 관련 crate 테스트: interpreter 통합 46개 및 VM 61개 통과. | 두 실행기는 넓은 기능 하위집합을 실행하지만 독립 구현으로 동작이 완전히 같다고 볼 수 없다(영역 6/11/12). VM collection constructor의 temporary-root 문제는 threshold-crossing test로 재현돼 수정됐다. |
| 6 | Standard Library — **부분 구현 / locale alias 수정됨** | UDL `BuiltinId`에는 24개 항목이 있고 tree interpreter/VM/bytecode/typechecker가 각각 별도 표를 유지한다. `co-cli::build_interpreter` 및 `check_file`에서 profile-declared builtin alias를 canonical/runtime name 및 checker signature에 연결했다. `co-cli` 회귀에서 Korean `추가`와 conversion aliases `정수/실수/문자열/논리값`이 check/run 된다. | 승인된 범위의 CLI profile aliases는 연결됐다. 이 수정은 신규 builtin 의미를 추가하지 않고 기존 implementation을 alias로 노출한다. 표준 builtin 전체의 backend별 parity는 별도 한계로 유지된다. |
| 7 | Type System — **부분 구현** | `co-type`은 Tuple/Array/List/Map/Set/Option/Result/Ref/Func/Named/Generic의 `TypeData`를 제공한다. `co-typecheck` 문서는 HM 완전 추론이 아니라 단일 패스 경량 추론이며 generic은 arity만 확인한다고 명시한다. `co-hir/src/lower.rs::lower_type`은 List/Map을 인터닝하지만 Set을 List로 낮추고 Option은 내부 타입만 반환하며 나머지(예: Result)는 `ERROR_TY`. | 타입 표·체커는 존재하나 HIR 경계에서 구별 정보가 소실된다. 상위 backend에서 실제 오동작하는 프로그램은 별도 사용자 경계 재현 없이 결함 확정/수정 대상으로 승격하지 않는다. 제약 기반 generic/type inference는 설계상 미구현으로 보고한다. |
| 8 | Concurrency — **미구현** | 토큰 ID와 UDL keyword profile은 async/await/yield 이름만 선언한다. lexer는 프로파일 등록 키워드를 Keyword 토큰으로 만든다. 파서/AST에 대응 노드, runtime scheduler/channel/actor 소비 경로는 검색/소스 조사에서 확인되지 않았다. | 키워드 토큰화는 동시성 기능 구현이 아니다. async/await/yield 문법·실행, channel/actor/scheduler는 격차로 기록한다. 새 설계·구현은 이번 범위에 포함하지 않는다. |
| 9 | Memory Management — **부분 구현 / 재현된 GC 결함 수정됨** | `co-vm/src/heap.rs` mark-sweep threshold는 기본 1024, generational 옵션은 스케줄링 threshold 256이며 실제 별도 nursery라고 주장하지 않는다. 루트는 VM stack/globals/open upvalues. `co-mir/drop_glue.rs::insert_drop_glue`는 unit-tested helper지만 production caller 검색 결과 없음. `Pipeline::run`은 MIR을 생성 후 버린다. | MIR drop pass는 production 경로에 연결되지 않는다. VM constructor children were moved from stack into local vectors before collection, omitting live handles from roots. A 1024+ allocation test reproduced corrupted string output; scoped temporary roots now cover list/map/tuple/struct/enum construction. VM tests pass 61/61. |
| 10 | Module System — **단일 파일 한정 / 모듈 로딩 미구현** | Parser는 `use`를 AST로 만든다. Resolver는 경로를 기록만 하고, CLI `check_file`은 각 `use`에 “recorded but not resolved” 경고를 낸다. `co-package` 자체 문서와 `co-cli/project.rs`는 registry 미구현, 의존성 선언 편집/lock-file slice만 구현됐다고 적는다. | 패키지 선언·잠금 일부와 실제 module resolution/import binding은 구분해야 한다. 파일 간 로딩, 레지스트리 resolve/download/signature는 미구현. |
| 11 | Error Handling — **부분 구현 / backend 차이** | AST에 Try/Throw가 있고 `finally`는 명시적으로 미지원. Tree evaluator는 사용자 throw와 runtime error를 catch한다. Bytecode compiler는 try/throw를 handler opcode로 내리고 catch name/wild만 지원, 그 외 패턴은 명시적으로 거절한다. LLVM에는 Try/Throw lowering이 있으나 LLVM 빌드 차단 및 catch name/wild 외 복합 패턴 거절이 있다. | 핵심 예외 경로는 여러 실행기에서 구현됐지만 finally 및 복합 catch 패턴의 지원이 backend별로 다르다. Tree `eval_match`에서 패턴을 적용하되 boolean 결과를 무시하는 부분과 try catch의 패턴 미일치 처리도 확인이 필요하다(후보 아래). |
| 12 | Pattern Matching — **부분 구현 / P1 의미 수정 완료** | Parser AST는 Wild/Lit/Ident/Tuple/TupleStruct/Range/Or/Rest. P1 changes preserve range inclusivity through parser, AST, HIR, tree/bytecode matching, and formatter. The tree evaluator now binds a successful pattern before evaluating its guard. LLVM match is explicitly unsupported. Typechecker checks known enum exhaustiveness in a limited way. | `lo..hi` excludes and `lo..=hi` includes the upper endpoint; parser/tree/VM regression tests pass. Guard bindings are verified in tree and VM. Broader patterns and LLVM match remain unsupported or partial. |

## 승인된 수정 및 잔여 우선순위 사항

| 우선순위 | 결함 | 소스 근거 / 영향 | 제안할 최소 작업 및 검증 |
|---|---|---|---|
| P0 — 완료 | LLVM 컴파일 기준선 차단 | 위 baseline 7개 오류가 workspace/CLI 전체 빌드를 막았음. | desugar helper/HIR Pattern 경로, Assign span, 중복 메서드를 최소 복구. 최종 workspace all-target check 통과. |
| P1 — 완료 | `co run --release` 인자가 무시됨 | `main.rs` help는 LLVM `-O2`를 약속하지만 이전 `run_file`은 release 값을 사용하지 않고 LLVM 실행도 O0 고정. | Release를 LLVM Host O2로 연결하고 `release_run_selects_llvm_o2` 회귀 추가. 일반 LLVM run은 O0을 유지. |
| P1 — 완료 | 지역화된 표준 builtin alias 불완전 | UDL profile의 BuiltinId 선언이 CLI interpreter/typechecker alias 표에서 일부만 처리됐음. | Profile-driven runtime 매핑 및 checker signature 등록. Korean `추가`와 conversion aliases의 `co check`/tree `co run` 테스트 통과. `TypeId::ERROR` sentinel은 checker 내부 `types.error()`로 등록. |
| P1 — 완료 | Match 범위의 exclusive/inclusive 의미가 사라짐 | 이전 parser가 두 연산자를 같은 AST로 낮추고 실행기 의미도 달랐음. | AST/parser/HIR/tree/bytecode/formatter 경로에 inclusivity 보존. Parser/tree/VM upper-bound 회귀 테스트 통과; LLVM match는 별도 지원 범위로 유지. |
| P1 — 완료 | Tree match guard에서 패턴 바인딩 사용 불가 | 이전 tree evaluator는 guard를 pattern binding보다 먼저 평가했음. | Pattern match/binding을 guard 평가보다 먼저 수행하고 false guard scope를 정리. Tree/VM binding regression 통과. |
| GC — 재현 후 완료 | VM GC constructor temporary roots | Constructor child handles were held only in local vectors when a threshold-triggered collection ran. | Added a deterministic >1024 allocation reproducer; it emitted `<corrupt string>` before the fix. Temporary root slices now cover collection and enum constructors. The reproducer and full VM suite pass. |
| P2 | MIR lowering/drop glue 생산성 제한 | assign/expression/break/continue 의미 손실, drop-glue production caller 없음. | 범용 MIR을 이번 수정에 무리하게 완성하지 않는다. 명령형 범위와 lint 안전성을 좁은 테스트로 확인한 뒤 별도 승인 설계로 분리. |

## 명시적 미구현/후속 격차 (이번 구현에 포함하지 않음)
- async/await/yield, channels, actors, scheduler.
- 파일/패키지 기반 module resolution 및 package registry/download/signature.
- LLVM의 match statement/expression, finally 및 복합 catch 지원.
- Debugger evaluate/watch/함수·조건부 breakpoint. `co-debug/src/lib.rs`는 line-based 시작점 근사라고 명시한다.
- generic constraint/type-variable solving은 typechecker 문서상 arity check를 넘어서 미구현.
- Type/HIR/MIR 변환 보존성과 production drop semantics는 별도 설계가 필요하다.

## 보류 중인 검증 후보
1. **try catch 복합 패턴**: HIR은 식별자 외 패턴을 버리고, bytecode/LLVM은 거절하며, tree는 `match_pattern` false여도 handler로 진행한다. unmatched catch의 언어 의미 계약을 정하기 전에 일관성 결함으로 확정하지 않음.
2. **CLI 미지 backend**: `run_file`은 `llvm/native`, `bytecode` 외의 모든 문자열을 tree 경로로 보낸다. help의 선택지 밖 입력이므로 명시 거절이 타당해 보이나 별도 회귀/CLI 계약 확인이 필요.
3. **C build의 사전 실행**: 기본 C `build_file`은 C emit/compile 전에 `interpret_program`을 호출한다. build 중 사용자 프로그램이 실행돼 side effect가 발생할 수 있다. 의도적 preflight인지 확인 전 수정 대상 확정하지 않음.
4. **Catch pattern mismatch**: tree try 경로는 pattern boolean 결과를 무시한다. 현재 문법/설명상 catch binding 위주지만 parser는 다른 pattern도 수용한다. catch 패턴 의미 계약과 함께 검증 필요.
