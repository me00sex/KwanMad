# KO Lang MIR lowering 단계별 완성 설계

- 상태: 사용자 승인됨; 부분 구현 및 후속 작업 추적 중
- 작성일: 2026-09-29
- 대상: `ko-mir` HIR→MIR lowering, `ko-cli` MIR pipeline 연결, 조건부 drop-glue 적용

## 목표

현재 HIR이 표현하는 실행 의미를 MIR에서 조용히 버리지 않고, MIR의 CFG와 데이터 흐름으로 보존한다. 대입·표현식 값·호출·반환을 먼저 완성하고, 분기·루프와 복합 표현을 순차 지원한 다음, 초기화·move/liveness 근거가 충분한 범위에서만 drop marker pass를 연결한다.

## 현재 상태 및 문제 근거

이 설계 작성 당시 `crates/ko-mir/src/lower.rs`의 `MirBuilder`는 assignment/return/call 결과를 버리고, CFG edge를 잘못 생성하며, lexical scope를 보존하지 않고, 모르는 표현식을 Unit으로 감췄다. `drop_glue::insert_drop_glue`는 모든 Return/Unreachable에 무조건 drop을 삽입했다. 해당 상태는 현 구현에서 수정 대상이 되었다.

## 승인된 접근

한 번에 lowering 전체를 교체하지 않고 독립 테스트 가능한 수직 단계로 진행한다.

1. MIR의 값 반환·호출·대입 표현을 정하고 basic block/terminator 생성 규칙을 확립한다.
2. scalar expression과 lvalue assignment를 지원하고 span 및 변수 binding을 보존한다.
3. if/while/loop 및 break/continue를 올바른 predecessor/successor CFG로 구성한다.
4. collection/struct/field/index 및 match 등 현재 HIR에 있는 복합 형태를 MIR aggregate/projection/switch/branch로 표현한다. 의미를 보존할 수 없는 HIR은 명시적 lowering error로 거절한다.
5. 소유권과 초기화 분석이 안전한 drop marker 배치를 뒷받침할 때만 pass를 pipeline 경계에 연결한다.

이 작업은 MIR lowering 및 marker 생성에 한정한다. MIR native/LLVM backend 구현, async/module system, type inference 개선, 언어 구문 추가는 포함하지 않는다. `Statement::Drop`은 현재 MIR상의 marker이며 실행 시점의 destructor를 새로 정의하지 않는다.

## 데이터 흐름 및 설계 기준

- 입력: `ko-cli::Pipeline::lower_ast`가 생성·desugar한 `ko_hir::Program`과 동일한 `SymbolTable`.
- 변환: fallible `MirBuilder`가 HIR function을 CFG로 낮춘다. source variable은 scope-aware binding map으로 `LocalId`에 대응하고, 임시값은 typed fresh local에 저장한다. 산출 MIR에 없는 HIR 의미는 명시적 오류로 보고한다.
- 출력: `MirProgram`은 locals, params, entry block, statements 및 terminators를 가진다. return value와 call destination은 MIR operand/place로 보존한다.
- Consumer: `ko-cli::mir_file`와 `lint_file`은 성공한 lowering 결과만 사용하며 lowering 오류를 CLI 오류로 전파한다.
- Drop glue: production pipeline에는 연결하지 않는다. standalone marker pass는 초기화 상태를 CFG forward dataflow로 교차하고, 부분 assignment, 불명확한 copy ownership, borrow, escape, loop writes, overwrite, 미초기화 상태는 보수적으로 제외한다.

## 단계별 구현 범위와 완료 조건

### Stage A — MIR 계약과 scalar data flow — 구현됨

- `Terminator::Return { value: Option<Operand>, span }` 및 `MirLowerError`를 추가.
- HIR variable scopes를 관리하고 let/name assignment, literal/variable/binary/unary subset 및 return/trailing values를 보존.
- unsupported HIR을 `Result` 오류로 반환.
- non-Unit fallthrough와 return type mismatch는 오류.

### Stage B — 호출 및 제어흐름 — 기본 subset 구현됨

- calls become `Terminator::Call { func, args, destination, target, span }` with continuation. Unbound variable in callee position is represented as `Constant::Function(SymbolId)`.
- if/else statement join, returning branches, while/loop backedges, nearest-loop break/continue implemented.
- if-expression 결과는 양쪽이 같은 destination에 쓰고 join한다.
- 검증은 call/if/loop CFG 회귀에서 수행.

### Stage C — aggregate, projections, match 및 나머지 HIR 표현 — 부분 구현

- tuple/array/map/struct literal은 `Rvalue::Aggregate`로, struct field names는 symbol constants로 보존.
- field/index read 및 variable-rooted field/index assignment는 place projections 사용.
- block/if expressions 구현.
- match statements/expressions, range, lambda, method, try/throw, short-circuit `&&`/`||`, HIR `mod` (별도 MIR operator 부재), compound assignment 등은 현재 명시적 lowering error.
- HIR program 내 globals, declarations (struct/enum/trait/impl), generic-instantiation metadata는 MIR 계약 미지원으로 명시적 오류.
- HIR→MIR이 사용하는 일부 복합 타입은 `ko-hir::lower`에서 `TypeId::ERROR`로 표시되므로 TypeId 기반 정합성 확인은 해당 sentinel을 건너뛴다.

### Stage D — drop-glue 분석 및 pipeline 연결 — standalone만, production 연결 보류

- `insert_drop_glue`는 reachable CFG에 대한 definitely-initialized/owned intersection으로 Return marker 후보를 제한.
- 미초기화, 한 branch에서만 초기화, branch-specific move, ambiguous nonprimitive copy/call escape, borrowed, loop-written, overwritten, return operand, projection 등은 conservative skip.
- Unreachable cleanup 없음; idempotence 및 해당 guard cases 테스트됨.
- pass의 분명한 긍정 사례도 테스트됨. Scope/liveness와 destructor/partial-move 계약이 완성되기 전까지 `ko-cli` production 경로에는 연결하지 않는다.

## 오류 처리 및 호환성

- `MirBuilder`/`Pipeline::lower_hir`는 `Result` 기반이며 오류에는 `Span`과 설명 포함.
- 지원되지 않는 operation은 `Unit`/`Unreachable`로 대체하지 않는다.
- 사용처인 `mir_file`, `lint_file`을 갱신하고 실패 시 partial MIR을 소비하지 않는다.
- dependency 추가, backend 기능 추가, interpreter 변경 없음.

## 검증 전략 및 현재 증거

- `cargo test -p ko-mir`: 56 passed, 0 failed (최종 변경 전 실행 결과; 이후 추가 수정이 있어 재실행 예정).
- `cargo test -p ko-cli --test cli`: 35 passed, 0 failed (최종 변경 전 실행 결과; 이후 추가 수정이 있어 재실행 예정).
- `cargo check --workspace --all-targets`: 통과 (최종 변경 전 실행 결과; 이후 추가 수정이 있어 재실행 예정).
- `cargo test --workspace`: 2026-09-29 실행, 전체 통과; ko-mir 56개, ko-cli CLI 35개, ko-vm 61개를 포함하고 ignored doc test 1개.
- workspace에는 변경 범위 밖의 기존 warning들이 출력된다.

## Self-review / 범위 제한

- 작업은 MIR lowering과 좁은 CLI consumer boundary로 제한.
- drop glue production 연결은 보류하여 불확실한 ownership에서 임의 marker가 생성되지 않음.
- 모든 HIR variant를 의미-preserving lowering으로 다루는 것은 미완료. 위 지원 목록이 현 상태이고 나머지는 fail-closed.
