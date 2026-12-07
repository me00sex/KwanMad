# Progress

## Session 1 — 2026-09-29
- 사용자 범위 확인: 정밀 감사 + 검증된 결함 수정 승인.
- 설계 승인: 영역별 격차표, 증거 기반 결함만 수정, async/channel/actor 같은 대형 기능은 새로 추가하지 않고 후속 격차로 기록.
- 현재 구조 확인: 31개 Rust 크레이트 중심 Co lang 워크스페이스. 기존 `CO_LANG_REVIEW_2026-09-02.md`와 `IMPROVEMENT_PLAN.md`가 있으나 새 기준선으로 재검증 필요.
- 검증: `cargo check --workspace --all-targets`와 `cargo test --workspace` 모두 LLVM backend의 현재 컴파일 오류 7건으로 차단. `cargo test -p co-vm`은 58/58 통과.
- 발견 후보: VM GC에서 NewList/NewMap/NewTuple 구성요소가 collection 직전 로컬 변수로 이동됨. 재현을 확인해야 확정 가능.

## Session 2 — 2026-09-29
- 사용자가 감사 설계를 승인함. 설계 문서 상태를 “승인됨, 구현 계획 승인 대기”로 갱신.
- 12개 핵심 영역을 추적해 `findings.md`의 영역별 표·증거·범위 제한·검증 후보를 작성함.
- 독립 테스트 명령 실행: `cargo test -p co-lexer -p co-parser -p co-semantic -p co-typecheck -p co-hir -p co-mir -p co-interpreter -p co-bytecode -p co-vm -p co-package -p co-debug` — 테스트 합계 349 passed, 0 failed. LLVM 및 co-cli 통합 제외.
- 근거 기반 추가 결과: `async/await/yield`는 토큰/profile 선언까지만 있고 parser/runtime 경로 없음; resolver `use`를 no-op로 기록하고 CLI가 경고; `insert_drop_glue`는 unit tests 외 production caller 없음; MIR lower는 Assign/Expr/Break/Continue 의미를 일부 버림.
- 확인된/강한 소스 불일치: localized BuiltinId alias를 interpreter 및 checker가 일부만 연결; range pattern parser가 `..`와 `..=`를 동일 AST로 만들고 실행기는 inclusive로 처리하며 HIR은 exclusive로 고정; tree match guard는 pattern binding 전 실행되어 bytecode 경로와 순서가 다름.
- release flag가 `run_file`에서 무시되고 CLI help는 optimized LLVM `-O2`를 약속함. LLVM dispatcher/중복 코드 복구 후 회귀 가능하지만 사용자 승인이 필요한 P1 후보로 계획에만 남김.
- VM GC 임시 루트는 threshold 1024 경계 재현이 아직 없어 verified fix가 아님. 현재 VM GC survival tests는 300 loop allocations로 설정돼 있음.
- 진행 게이트: 사용자 “승인”은 앞서 승인 대기였던 감사 설계 승인으로 반영함. 구체적인 코드 수정 계획은 아직 검토/승인되지 않았으므로 제품 소스 변경은 하지 않음. `findings.md`의 우선순위 계획 승인 또는 조정을 요청한다.

## Session 3 — 2026-09-29
- 사용자 승인: P0/P1 최소 수정으로 진행, VM GC는 재현 테스트 확인 뒤에만 변경.
- P0 `co-llvm` 빌드 차단 컴파일 오류를 최소 수정; `cargo check -p co-llvm --all-targets`, `cargo check -p co-cli --all-targets`, 최종 `cargo check --workspace --all-targets` 통과.
- P1 exclusive/inclusive range 의미를 AST/parser/HIR/tree/bytecode/fmt/typecheck 경로로 보존. Tree 및 VM upper endpoint 회귀, parser 회귀 통과. Tree match guard binding 순서 수정 및 회귀 통과.
- P1 `--release`는 LLVM Host O2로 dispatch, 일반 LLVM run O0 selector를 결정론적으로 테스트. stale “LLVM 미지정이면 실패” 테스트 삭제.
- P1 localized builtin 매핑을 profile 기반으로 연결. Korean `추가` 및 `정수/실수/문자열/논리값` check/run 회귀 통과. checker 등록 중 `TypeId::ERROR` sentinel을 direct lookup해 panic하던 경로를 내부 `types.error()`로 바꿈.
- GC 승인 게이트 충족: >1024 allocation 뒤 constructor local child만 참조되는 VM 프로그램이 수정 전 `<corrupt string>` 출력으로 재현됨. `alloc_gc_with_roots`와 NewList/NewMap/NewTuple/MakeStruct/enum constructor/NewEnumType temporary roots를 더하고 난 뒤 단일 재현 및 `cargo test -p co-vm` 61/61 통과.
- LLVM 22 호환성 추가 수정: runtime named type definitions를 모든 helper/prelude보다 먼저 emit하도록 분리해 `%co.value` GEP type가 opaque로 남지 않게 함; `co:rt.msg.exc` 상수 배열 길이를 실제 문자열+NUL 길이로 교정.
- 최종 재검증: `cargo check --workspace --all-targets` 통과; `cargo test -p co-cli --test cli` 34/34 통과; `cargo test --workspace` 전체 통과(단 1 ignored doc test). 이전 native LLVM 컬렉션 GEP 실패 두 건 모두 해결됨.
- `cargo fmt --all -- --check`는 기존 다수 파일의 포맷 차이(AST, borrow, bytecode, VM 등 포함)로 실패; 전체 재포맷은 범위 확장이라 수행하지 않음.

## Session 4 — 2026-09-29 — MIR lowering continuation
- 나나 자율 작업은 이전 승인 설계/plan 범위에서 진행.
- `co-mir` lower: lexical locals/shadowing, call function-item operands/result destinations/continuations, valued return 및 Unit return, if/if-expression joins, while/loop backedges, nearest-loop break/continue, variable-rooted field/index projections, tuple/array/map/struct aggregate literals implemented. Short-circuit ops, `mod`, match, range, lambda/method/try/throw, globals and declaration metadata fail closed with span-aware errors.
- HIR builder has `TypeId::ERROR` for several not-typechecked composite expressions; avoid rejecting solely on type mismatch when either side is ERROR, but preserve concrete return mismatch checks.
- `Pipeline::lower_hir` now returns Result; `mir_file` and `lint_file` propagate errors before output/borrow analysis. `co mir` CLI integration regression confirms a return operand is shown and unsupported range is a nonzero diagnostic; lint likewise refuses unsupported MIR.
- `Constant::Function(SymbolId)` and `Constant::Symbol(SymbolId)` carry unresolved function items and struct field tags.
- drop marker helper now uses reachable CFG must-initialization propagation and conservative exclusions (branch-only init, moved, escaped return/call args, borrowed, overwrite, loop writes, partial projections, ambiguous nonprimitive copies). It is deliberately not connected to production CLI/pipeline.
- Regression issue found/fixed: linting `fib.dokdo` lowered a function callee as an unbound local and attempted to resolve its SymbolId against an empty symbol table. Calls now emit function-item constants and diagnostics avoid unsafe symbol resolution.
- Verification evidence before last small audit additions: `cargo test -p co-mir` 56 passed, `cargo test -p co-cli --test cli` 35 passed, `cargo check --workspace --all-targets` passed, and `cargo test --workspace` passed all executed tests including CLI/MIR/VM; one embedded-runtime doc test ignored. Existing workspace warnings remain.
- At this log update, a few final conservative drop tests and place/aggregate changes have been added after the verification commands. Re-run focused tests, workspace all-target check, and workspace tests before reporting completion.
- `docs/superpowers/specs/2026-09-29-mir-lowering-design.md` updated to reflect approved status, actual implementation subset, drop-glue deferral, and remaining HIR gaps.

## Session 5 — MIR/LLVM/WASM + modules + backend parity
- LLVM discovery: `find_llvm_bin()`에 `C:\LLVM\bin`, `C:\Program Files (x86)\LLVM\bin` 추가 (실제 설치는 LLVM 23.1.5 at C:\LLVM). 네이티브/WASM 테스트 경로 복구.
- WASM: `build_file_wasm`이 `<name>_demo.html`(base64 임베드 + WASI fd_write shim + `_start` 호출)도 생성 — wasm 테스트 통과.
- MIR: `Terminator::Throw` 추가, range/match/&&/||/%/compound-assign 등은 이미/이어서 하강 확인. `co-borrow` moves.rs에 Throw 처리 추가. co-mir 59/59, cli 38/38.
- Module system: `load_program()`/`ModuleLoader` — `use foo`, `use foo::bar`, `use foo::bar::item` 지원. sibling `.dokdo`/`mod.dokdo` 탐색, 단일 SymbolTable 공유, flat-namespace 이름 dedup, 순환 import 오류, alias는 명시적 미지원 오류. cli 진입점 10곳을 load_program으로 전환(fmt 제외), lint는 root source를 diagnostics용으로 유지. `use_declaration_*` 회귀 테스트 2건 추가.
- Backend parity: interpreter `exec_item`이 `Item::Impl` 메서드를 `env.methods[(type, name)]`에 등록, `lookup_method` `_` arm에서 사용자 메서드 폴백(수신자=첫 인자 self). bytecode compiler가 impl 메서드를 `Type::method` 함수로 컴파일, Item::Impl/Trait no-op. VM `call_method`→`call_builtin_method`+`call_user_method` 폴백. `impl_methods_work_on_interpreter_and_bytecode` 테스트 추가, README 백엔드 표 갱신.
- 검증: `cargo check --workspace --all-targets` 0 errors, `cargo test -p co-cli --test cli` 38/38, `cargo test -p co-vm -p co-bytecode -p co-interpreter` 전부 통과.
- 남은 MIR 갭(실측): lambda(클로저 표현 없음), try/catch 표현식 CFG. match는 tail-expression이 아닌 `return match` 형태만 값 반환(인터프리터와 동일 의미).
- 미착수: co-convert Rust/C/JS, LLVM match/finally/catch, async/generics/registry/debugger — 규모 검토 필요.
- co-convert: `rust_to_co`/`c_to_co`/`js_to_co` 추가 — python_to_ko와 동일한 "근사 변환 + Co-CONVERT 미지원 마커" 계약. `co convert rust|c|js` CLI 연결. Rust: fn(타입/`mut`/`&` 제거)/let/if/while/loop/for/println!(단일인자)/vec![]; C: #include 스킵/함수 정의/선언→let/printf→println/C-style for→range; JS: function/const·let·var/console.log/===·!==/null·undefined→None, `=>`·템플릿 리터럴은 조기 미지원 마커. split_args 공용 헬퍼(중첩·문자열 존중). 테스트 7건 추가, co-convert 19/19.
- co-convert: `rust_to_co`/`c_to_co`/`js_to_co` 추가 (외부→Co 근사 변환, Co-CONVERT 미지원 마커). `co convert rust|c|js` 연결. 테스트 7건, 19/19 통과.
- MIR try/catch: `BasicBlock.handler: Option<u32>` + `MirFunction.handlers: Vec<TryHandler>` 추가. `HExpr::Try` 하강 — body 블록을 핸들러로 보호, catch 바인딩(`catch e`/`catch _`만, 나머지 패턴 fail-closed)은 handler_block 진입 지역으로 표현. 중첩 try는 handler_stack으로 올바른 귀속.
- MIR 블록 값 버그 수정: `lower_block`이 `block.expr`(항상 None)만 보고 statements의 마지막 Expr 값은 버렸음 → 인터프리터 eval_block 규약(마지막 Expr 문의 값)대로 `tail_value` 추적 + `block.expr` 우선 지원. 이로써 if/try 수렴 분기·다이브 분기(if else가 throw)·블록 꼬리 값이 정상 하강. `HExpr::Block`/`assign_branch_value`는 type_id==ERROR를 Unit으로 완화(미타입검사 관용).
- 검증: co-mir 62/62(try 핸들러/다이브 if/블록 값 회귀 3건 추가), cli 38/38, workspace check 0 errors. `match`는 문장형(HStmt::Match)이라 값 반환 안 함 — `return match` 형태만 값 생산(인터프리터와 동일).
- MIR 남은 갭: lambda(클로저 표현·캡처를 위한 신규 Rvalue/합성 함수 필요 — 대형), drop_glue production 연결(보류 유지).

## Session 6 — MIR lambda closure representation
- `Rvalue::Closure { function: u32, captures: Vec<ClosureCapture> }` + `ClosureCapture { operand, kind: CaptureKind }` 추가 (co-mir lib.rs). `function`은 `MirProgram::functions` 안 합성 람다 함수 인덱스 — 호출 규약: 캡처가 선행 파라미터.
- `MirBuilder`: `pending_lambdas: Vec<(serial, HFunction)>`, `extra_functions: Vec<(serial, MirFunction)>`, `top_level_count`, `lambda_serial` 추가. 람다 본문은 캡처(HIR 순서, 타입 ERROR)++파라미터를 가진 합성 `HFunction`으로 큐잉, `lower_function` 종료 시 FIFO drain(중첩 재귀). `lower_program`이 serial 정렬 후 최상위 함수 뒤에 append — 중첩 람다의 post-order 완료가 인덱스를 깨지 않도록 serial 기준 정렬(초기 버그 수정).
- 캡처 lowering: ByValue는 변수 피연산자 그대로, ByRef/ByMutRef는 `Rvalue::Ref` 임시 지역을 거쳐 `Operand::Copy(tmp)`로 캡처. 생성 지점은 임시 지역에 `Rvalue::Closure` assign 후 `Operand::Copy` 반환 — `let f = |x| ...`와 `f(5)` 호출은 기존 Call terminator 경로를 그대로 탄다.
- 소비자 갱신: ssa rewrite_rvalue, drop_glue collect_moves/collect_nonprimitive_copies, co-borrow check_rvalue에 Closure arm 추가 — 캡처 operand들의 place 사용을 기존 규칙대로 처리.
- 테스트: co-mir 66/66 — 캡처 없는 람다/ByValue 캡처(선행 파라미터·본문이 지역0 참조)/ByRef(Ref 임시 지역)/중첩 람다 인덱스 순차 배정 4건 추가. cli 테스트 갱신: `mir` 명령이 lambda를 `Closure`+`captures`로 lowering함을 검증(38/38).
- E2E 확인: `fn main() { let x = 10; let f = |a| x + a; f(5) }` → `co mir`가 `Closure{function:1}` + 합성 함수 2개 출력. HIR desugar가 x를 ByRef로 캡처함을 확인.
- 남은 MIR 갭: drop_glue production 연결(보류). 클로저 호출 시 캡처 선행 전달 규약은 MIR 표현 계약 — co-vm/bytecode는 자체 클로저 경로를 쓰므로 영향 없음.

## Session 7 — LLVM 백엔드 match + 복합 catch 패턴
- `finally`는 언어에 존재하지 않음(HIR/파서에 구성요소 없음) — match와 catch만 구현.
- `compile_match` 추가(co-llvm): HStmt::Match/HExpr::Match 공용. 스크러티니 → 패턴 테스트 사슬(pass/fail 블록) → 바인딩 저장 → `when` 가드 → arm 본문 → join. 값 있는 match는 arm 값을 공통 타입으로 coerce 후 phi. 지원 패턴: Wild/Binding/Lit/Or/Range — MIR과 동일하게 Tuple/Constructor는 명시적 Unsupported. 비exhaustive는 `co:die("non-exhaustive match")` + unreachable(인터프리터 non-exhaustive 오류와 동일 의미).
- `emit_pattern_test`/`emit_lit_eq`/`bind_pattern_names`/`collect_match_bindings` 추가. 리터럴 비교: 문자열은 `co:strcmp` 내용 비교(Ptr/Value→Ptr), 스칼라는 scrutinee 타입 기준 coerce 후 emit_comparison — Value(박스) 스크러티니는 unbox 경로로 정수/문자열 리터럴과 비교 가능. Range는 lo/hi를 컴파일해 Ge + Le/Lt 2단 비교.
- `compile_try` 확장: `catch name`/`catch _`/무인자 외에 match 패턴 지원 — 핸들러 진입에서 패턴 테스트, 불일치 시 예외 전역 복원 후 외부 핸들러/bail로 재전파. 파서가 현재 `catch <ident>`만 생성하므로 소스에서는 도달 불가 — HIR 수준 방어적 parity(MIR/bytecode와 동일 확장 여지 확보).
- E2E 검증(co run --backend llvm, lli JIT): 리터럴/가드(`when`)/바인딩/범위(`..`,`..=`)/문자열/와일드카드, match 문+식 값, 리스트·맵 박스 원소 스크러티니, 비exhaustive die 모두 인터프리터와 동일 결과. bool 리터럴 패턴은 파서가 미생성(파서 갭, 백엔드 무관).
- 회귀: cli 테스트 `native_backend_match_statement_expression_guards_ranges_strings` 추가 — 39/39 통과, co-llvm 13/13, workspace check 0 errors.
- 남은 백엔드 갭: lambda(LLVM `Unsupported("lambdas")` — MIR 클로저 표현은 생겼으나 LLVM는 HIR 직행이라 별도 작업 필요), method calls, range 표현식(for 외), Tuple/Constructor 패턴, 파서의 bool/catch 복합 패턴 미생성.

## Session 8 — LLVM 백엔드 lambda/클로저
- `HExpr::Lambda` 지원 추가 — `Unsupported("lambdas")` 제거.
- 클로저 객체: `{ ptr fn, <captures...> }` 리터럴 struct를 `co:alloc` 힙 할당(필드당 ≤8B·정렬8 가정 → 8*(n+1)B). 생성 측(compile_lambda)과 호출 측(emit_closure_call)이 같은 `ClosureInfo`에서 `closure_struct_type`으로 레이아웃 생성 — 항상 일치.
- 합성 함수 `@"co:lambda.N"`: 파라미터 = 캡처(선행, MIR 규약과 동일) ++ 선언 파라미터. `pending_lambdas` 큐에 넣고 `emit_program_inner`가 각 함수 종료 후 drain — 중첩 람프도 재귀 처리. `emit_lambda_function`이 ByRef 캡처를 특수 처리: 인자 ptr이 호출자 alloca를 가리키므로 alloca를 새로 만들지 않고 그 ptr을 슬롯으로 사용 → **ByRef/ByMutRef 캡처가 실제 참조 의미론**(호출자 지역 변경이 클로저에 반영, `count` 증가 테스트로 검증).
- 캡처 의미론: ByValue는 값 복사(박스는 clone_box 깊은 복제), ByRef/ByMutRef는 alloca ptr 전달.
- 호출: `IrValue.clos: Option<u32>` + `local_closures: HashMap<SymbolId,u32>`로 지역→클로저 추적. `let`/`Assign`(문/식 양쪽)에서 전파, `Var` 로드 시 복원. `f(args)`는 객체에서 fn ptr+캡처 로드 후 `call i64 %fp(caps..., args...)` 간접 호출, emit_exc_check 유지.
- 리팩터: `render_function_tail` 추출 — emit_function/emit_lambda_function 공용 bail+블록 렌더.
- E2E(lli JIT): 무인자/다인자 람다, ByValue 캡처, 중첩 람다(안쪽이 바깥 파라미터 캡처), ByMutRef 캡처 변이(`count`→2), 별칭 `let g=f`, 재대입 `i=f` — 전부 인터프리터와 동일 결과.
- **한계(문서화)**: 클로저가 함수 인자/반환값/컬렉션으로 흐르면 ClosureId 추적이 끊겨 호출 불가(`unknown function`) — uniform ABI가 필요해 대형 작업. 모든 함수 반환이 i64라는 기존 백엔드 규약상 클로저도 i64 반환만 지원(컬렉션 반환 불가는 기존과 동일).
- 회귀: cli 40/40(`native_backend_lambda_closures_capture_and_call` 추가), co-llvm 13/13, workspace check 0 errors.
- 남은 백엔드 갭: method calls, for 외 range 표현식, Tuple/Constructor 패턴, 클로저의 고차 함수 흐름, 파서의 bool/catch 복합 패턴 미생성.

## catch 패턴 전 백엔드 parity + LLVM 예외 전역 수정 (이번 라운드)

- 파서: bool 리터럴 패턴, `|` Or 패턴, catch 전체 패턴 지원
- HIR: catch_pat을 lower_pattern으로 완전 하강
- MIR: 핸들러 진입 패턴 테스트 + 불일치 시 Terminator::Throw 재전파
- LLVM: `@co:exc_value`/`@co:exc_label` 비인용 전역 → `@"co:exc_value"` 인용 수정
  (LLVM 23에서 `:` 포함 비인용 이름은 invalid IR — 잠재 버그였음, lli 검증으로 발견)
- bytecode/VM: catch를 match용 compile_pattern 재사용 — Lit/Or/Str/Ident/범위 등
  전체 패턴 + 불일치 재전파 구현 (기존 `catch name` 전용 제한 제거)
- 인터프리터: 패턴 불일치 시 원래 throw 값 재전파; 최상위 도달 throw는
  ThrownError("uncaught thrown value")로 표면화 (기존 "uncaught control flow" 오표기 수정)
- CLI: bytecode 런타임 오류 시에도 실행 중 출력 보존
- 검증: interp/bytecode/llvm 동일 프로그램 4종 catch 패턴 일치, cli 40/40,
  관련 크레이트 전체 테스트 통과, workspace check 0 errors

## LLVM method calls + range 값 + 일반 for 순회 + 심볼 테이블 버그 수정

- **심볼 테이블 충돌 버그(심각)**: `Pipeline::new()`가 빈 SymbolTable을 만들어
  desugar의 `__co_for_*` 숨은 이름이 파서 심볼 id와 충돌 → for→while 재작성
  결과 `let brk`가 사용자 변수 슬롯을 덮어써 LLVM/MIR에서 잘못된 코드 생성.
  `Pipeline::with_symbols(parser_table)`로 수정 — 4개 호출 지점 갱신.
- **Call{func:Field} → HIR Method 재작성**(co-hir/lower): 파서가 `p.m()`를
  Call{func:Field}로 생성하는데 Method 노드로 바꿔 desugar의 impl 해석 경로에
  태움. `Color::Rgb()`는 Expr::Path라 영향 없음.
- **LLVM impl 메서드**: `__co_impl_{i}_{j}` 합성 함수 방출 + emit_function
  name_override. `self` 파라미터는 ERROR_TY→I64 대신 VTy::Value 강제.
  해석 우선순위: desugar resolved_impl → local_types(구조체 let/별칭/self 시드)
  이름 기반 impl 조회(inherent→trait). 미해석(내장/동적 메서드)은 명시 오류.
- **Range 값**: `co:range_new`(태그 9, {cur,end,flags}) + HExpr::Range·
  BinOp::Range/RangeInclusive 코드젠. 생략 경계는 0(인터프리터 동일).
- **일반 for 순회**: `co:iter_collect` 런타임 — list/tuple 그대로, map→(k,v)
  튜플 리스트, string→문자 리스트(바이트), range→정수 리스트. 리터럴
  `a..b`는 기존 i64 경로 유지, 나머지 이터러블은 collect→인덱스 루프.
  문자열 리터럴(VTy::Ptr)은 box_str로 래핑. break/continue 정상.
- 알려진 차이: 맵 순회 순서는 백엔드별 상이(비순서 의미론).
- 검증: cli 42/42, co-llvm 13/13, 관련 크레이트 통과, workspace 0 errors.

## LLVM Tuple 패턴 + 구조적 바인딩 (이번 라운드)
- `emit_pattern_test` Tuple: 태그 7 검사 → 길이 검사 → 요소별
  `co:index_load` 추출 후 재귀 테스트(중첩 튜플/리터럴/Or 지원).
  Constructor는 enum 값 미생성으로 명시적 Unsupported 유지.
- `bind_pattern_names` → `bind_pattern` 재작성: 바인딩을 패턴 구조에 맞춰
  요소별로 분해 바인딩(기존엔 모든 바인딩이 스크러티니 전체를 가리키던
  버그). Or는 각 대안을 같은 스크러티니에 재귀 적용.
- catch 패턴도 동일 경로 — `catch (a,b)` 동작. 불일치 재전파 확인.
- 검증: cli 43/43(튜플 패턴 회귀 추가), co-llvm 13/13, workspace 0 errors.
- 잔여: Constructor 패턴(enum 값 생성 지원 필요), 고차 클로저 흐름.

## enum 값 생성 + Constructor 패턴 전 백엔드 parity (이번 라운드)
- **HIR**: `HExpr::EnumConstruct{type_name, variant, args}` 추가.
  desugar `resolve_enum_constructors` — `Color::Rgb(...)`(Method 재작성형),
  `Color::Green`(Field), `Some/Ok/Err(x)`(Call), `None`(Var)을 생성자로
  재작성. 함수 단위 바운드 이름 수집으로 enum 동명 지역 섀도잉 회피.
- **LLVM**: 태그 10 enum 박스 — %co.list 호환 페이로드
  {len, elems}, elems[0]=변형명, [1]=타입명, [2..]=필드 → clone_slot/
  list_slot 재사용. `co:wrap_enum` 추가, print_value 네이티브/wasm에
  enum 출력(`T::V(f)` / `Some(x)`/`None` 특수 표기). Constructor 패턴:
  태그+길이+변형명 strcmp+필드 재귀. `None` 패턴은 Binding→Constructor
  환원(match/catch 공통). **match/catch arm·핸들러 바인딩 스코프 버그
  수정** — 패턴 바인딩 alloca가 arm 이후 locals에 남아 후속 `let`이
  비지배 블록 alloca를 재사용하던 invalid IR 수정(locals 스냅샷 복원).
- **bytecode/VM**: 스크립트 프리앰블에 Option/Result NewEnumType +
  변형 생성자 전역 바인딩(Some/None/Ok/Err) — `Some(5)` 미지원 해소.
  `None` 패턴을 CheckVariant로 매칭(기존엔 무조건 바인딩). VM display에
  Option/Result 특수 표기.
- **인터프리터 display 버그 수정**: Value::display가 SymbolId.0 숫자를
  출력하던 것 → `display_in(symbols)` 추가, eval/lib 경로 전환,
  print/println/str 내장은 call_value에서 symbols-aware로 가로챔.
- **CLI**: emit 경로가 desugar 전 symbols 클론을 쓰던 버그 수정 —
  pipeline.symbols(desugar가 Option/Result intern) 전달.
- 검증: cli 45/45, 관련 크레이트 전체 통과, workspace 0 errors.
  3개 백엔드 출력 완전 일치(Color::Rgb/Some/None/Ok).
- 잔여: MIR은 EnumConstruct를 명시적 미지원으로 유지(생성 rvalue 없음),
  VM Option/Result 메서드(unwrap 등) 미구현, 고차 클로저 흐름.

## LLVM 고차 클로저 흐름 — env 포인터 ABI (이번 라운드)
- **uniform ABI 전환**: 합성 람다 시그니처 `fn(ptr %env, 선언 파라미터...)`.
  %env = 클로저 객체 베이스 ptr, 캡처는 객체 필드에서 로드. 캡처를
  인자로 전달하던 구 규약 폐기.
- **클로저 값 = i64 객체 핸들**(ptrtoint): 함수 인자/반환값/별칭이
  타입 변환 없이 흐름. 객체 `{i64 magic, ptr fn, captures...}` —
  magic(0xC105ED)으로 간접 호출 시 비클로저 검증.
- **간접 호출**: `compile_call` 재구성 — local_closures(정적) →
  builtin → user fn → 지역 i64 변수/비-Var 피호출자 →
  `emit_indirect_call`(magic 검사 + `co:die("not a function")`).
  인자 타입 정보가 없으므로 i64 coerce(비-i64 파라미터 람다의
  동적 호출은 미지원).
- **ByRef 캡처 댕글링 수정(실제 버그)**: 캡처가 생성자 프레임의
  alloca를 가리켜 반환된 클로저가 크래시하던 것 → 캡처 시 지역
  슬롯을 co:alloc 힙 셀로 승격(값 복사 후 alloca→cell 교체).
  `heap_cells` 집합으로 재캡처 시 같은 셀 공유 — 다중 클로저 변이
  가시성 유지.
- **함수 꼬리 값 반환 수정(기존 갭)**: `fn f() { expr }`가 LLVM에서
  항상 0을 반환하던 것을 emit_value_block으로 교체 — 인터프리터의
  블록 규약과 parity.
- **클로저 출력**: println(f) → "closure"(주소 대신, 인터프리터 동일).
- 검증: cli 46/46(고차 클로저 회귀 추가), co-llvm 13/13,
  workspace 0 errors. hof.dokdo 6개 시나리오 인터프리터와 완전 일치.
- 한계(문서화): 컬렉션 경유 클로저 호출 명시적 미지원, 비클로저 i64
  호출은 wild 포인터 크래시 가능, `return |x|` 파서가 괄호 없는
  람다를 bare return으로 파싱(양쪽 백엔드 동일), 비-i64 파라미터
  람다의 동적 호출.

## 잔여 소규모 항목 + FFI 회귀 수정 (이번 라운드)
- **파서 `return |x|` 수정**: is_expr_start_token(2개 구현 모두)에
  BITOR/LOR 추가 — `return |x| x+n`이 bare return+데드 람다로
  파싱되던 것을 수정. 인터프리터/LLVM/bytecode 모두 동작.
- **MIR EnumConstruct**: `AggregateKind::Enum{type_name, variant}`
  추가 — operands는 위치 인자만. lower_expr arm + 회귀 테스트.
  ssa/drop_glue/borrow는 operands 제네릭 처리로 무수정 통과.
- **VM Option/Result 메서드**: call_enum_prelude_method — unwrap,
  unwrap_or, unwrap_err, is_some/is_none/is_ok/is_err, map,
  and_then, filter, or, map_err를 인터프리터 lookup_method와 동일
  의미론으로 구현(call_value로 클로저 호출). 미호출 0-필드
  EnumCtor(None 등)는 variant로 구체화해 디스패치.
  인터프리터에 unwrap_err 추가(parity).
- **co-ffi 회귀 수정(실제 버그)**: eval.rs의 print/println/str
  symbols-aware 가로채기가 name만 비교해 FFI 캡처 내장까지 우회
  → co_last_output 항상 빈 문자열(테스트 4건 실패). fn_addr_eq로
  기본 내장 함수 포인터 일치 시에만 가로채도록 수정 — 11/11 회복.
- 검증: 워크스페이스 전체 테스트 통과(cli 47, ffi 11, mir 68,
  vm/interpreter 전부), cargo check 0 errors.
- 남은 대형 항목(각각 멀티세션 규모, 설계 결정 필요):
  async/await(파서 토큰만 존재, 런타임 설계 필요), 제네릭 타입
  추론(제약 해결), 패키지 레지스트리(네트워크 프로토콜+포맷),
  디버거 evaluate/watch(인터프리터 계측 필요).

## 2026-XX — 대형 4개 항목 완료 (디버거/async/제네릭/레지스트리)

### 디버거 evaluate/variables
- `DebugSession`이 실행 후 interpreter+environment를 보존
- `evaluate(src)` — 표현식을 보존 환경에서 평가해 문자열 반환
- `variables()` — 환경 바인딩을 `Value::display_in`으로 렌더링
- DAP `evaluate` 실제 구현 + `supportsEvaluateForHovers` 활성화
- 테스트 7/7

### async/await (eager MVP)
- AST: `Function.is_async`, `Expr::Await`; HIR `Function.is_async` 보존
- 파서: `async fn` 아이템 디스패치, `await expr` 프리픽스, `is_expr_start_token`에 AWAIT(2구현), 한국어 별칭(비동기/기다림)은 UDL 프로파일 경유
- 의미론: **eager** — `await x` = `x` 즉시 평가, `async fn` = 일반 함수 (스케줄러/퓨처 없음, 문서화된 MVP)
- 전 소비자 위임 처리: semantic/lint/typecheck/fmt/bytecode/interpreter/hir
- 인터프리터/bytecode/LLVM e2e 동일 결과, 회귀 테스트 2건

### 제네릭 타입 추론
- `fn f<T>(x: T) -> T` 시그니처 수집 시 `TypeData::Generic{name,index}` 바인딩
- `generic_scope`로 본문/시그니처의 `T` 해석 일치
- `check_call`: 제네릭 함수는 `match_type` 구조 매칭으로 타입 인자 추론 → `subst_type`로 반환 타입 치환 (List<T>, (A,B), 중첩 포함)
- `generic_funcs` HashSet으로 제네릭 Func 타입 식별
- `ExprCategory`: Generic → Error (연산자 검사 관대 처리)
- 검증: `id(42)`/`id("hi")`/`pair(1,"x")` 통과, `let s: String = id(42)` 및 `same(1,"s")` 불일치 오류 검출
- 회귀 테스트 2건

### 패키지 레지스트리 (로컬 디렉터리)
- `co-package::registry`: `<root>/<name>/<version>/` 레이아웃, `CO_REGISTRY` env 또는 `~/.dokdo/registry`
- 버전 요구사항: `*`, 정확, `1.2.x`/`1.x` 와일드카드, 접두사; 최고 버전 선택
- `co add`: 레지스트리 있으면 `vendor/<name>`에 실제 설치(트리 해시 출력), 없으면 선언 전용 폴백
- `co remove`: vendor 사본도 함께 제거
- ModuleLoader: `use` 해결 실패 시 프로젝트 루트(co.dokdo 탐색)의 `vendor/` 폴백 — `use foo;`→`lib.dokdo|mod.dokdo|src/lib.dokdo`, `use foo::bar`→내부 모듈/단일 아이템; `co-math`→`co_math` 언더스코어 폴백
- **버그 수정**: `co lock`이 존재하지 않는 `co.dokgo`를 찾던 것 → `co.dokdo` 우선 + 레거시 폴백, 잠금 파일명도 매니페스트 따라감
- e2e 테스트: add→vendor 설치→`use co_math`→run→lock 전 과정

### 검증
- `cargo check --workspace`: 0 errors
- `cargo test --workspace`: 전체 통과 (cli 51, co-typecheck 67, co-package 10, 기타 전부, FAILED 0)

## 잔여 한계 해소 — 디버거 중단점 + WASM float 출력

### 디버거 실제 중단점
- `run_until_stop`이 `DebugSession` 실행 후 interpreter+environment를 보존하도록 재작성
- `breakpoint`/`function`/`line`/`instruction` 모두 interpreter 훅 경로에 연결 (기존은 합성 정지만 보고)
- **근본 원인 수정**: AST stmt span이 전부 `start: 0`이라 훅이 전부 무시 → `co-debug`가 spanned 토큰 경로(`LexerToken.span`) 사용하도록 전환
- `evaluate`는 보존된 환경에서 실제 평가, `variables`는 환경 전체 심볼 인식 렌더링
- 테스트 8/8 (launch/continue/breakpoint pause + live env/threads/scopes/variables/evaluate)

### WASM float 출력 (libc 없는 환경)
- `co:dtoa` 수동 포맷터를 `RT_PRELUDE_WASM`에 추가 — `%g` 유사: 부호 처리, nan/inf 문자열, 6자리 소수부 + 후행 0 제거, `co:itoa`/`co:alloc` 재사용, 2^63 클램프
- wasm print 경로의 `VTy::F64` Unsupported 오류 제거 → `co:dtoa` + `co:print` 호출, `uses_rt` 게이트 설정
- **버그 3건 수정**: `%len` SSA 중복 정의, i64→i8 trunc 누락, 소수 자릿수 저장 위치 역순(1.5→"1.000005")
- 네이티브 `format_float`의 `2e0` 형태 리터럴(LLVM 파스 실패)도 소수점 보장으로 수정
- e2e: `co build --backend wasm` → node 실행 `1.5/2/0.1/-3.25/0.333333/100` 정상
- 회귀 테스트 `wasm_float_printing_uses_dtoa` 추가 (cli 52)

### 기타
- 이전 "linking failed"는 `--backend llvm --target wasm32` 오용(native 경로) — 정식 경로는 `--backend wasm`
- `cargo test --workspace`: 전체 통과, `cargo check`: 0 errors

## 설계 문서 (미구현 — 아키텍처/프로토콜)
- `docs/async-runtime-design.md`: HIR 상태기계 desugar 방식의 cooperative async 런타임 — 백엔드 4개 parity, Phase P0–P5
- `docs/registry-protocol-design.md`: sparse HTTP index + sha256 + lock v2 + 선택적 ed25519 서명 + 권한 capability — Phase P1–P5, TLS 의존성 결정 필요

## 레지스트리 P1 — HTTP sparse index (구현)
- `ureq`(rustls, 순수 Rust TLS) + `flate2`/`tar`/`sha2` 의존성 추가 — co-package
- `co-package::registry_http`:
  - `HttpRegistry::open(base)` — http/https 검증, `from_env()`는 `CO_REGISTRY_URL` → `~/.dokdo/config.toml [registry] url`
  - sparse index `GET {base}/{name}` JSON-lines 파싱, yanked 제외 최고 버전 resolve
  - `config.json`의 `dl` 템플릿(`{crate}`/`{version}`) 지원, 없으면 `/{name}/{version}/download`
  - install: 다운로드 → `sha256:` cksum 검증 → tar.gz 안전 해제(최상위 디렉터리 제거, `..`/절대경로/symlink 거부) → `vendor/<name>`
  - `AnyRegistry` — HTTP 우선, `CO_REGISTRY` 로컬 폴백; `registry_url_from_manifest`로 co.dokdo `[registry] url` 파싱
- `co add` 우선순위: 매니페스트 `[registry] url` → env/config HTTP → 로컬 CO_REGISTRY → 선언 전용
- 테스트 17/17 — 실제 TcpListener HTTP 서버로 index→resolve→download→sha256→해제→vendor 설치 e2e + 체크섬 불일치 거부
- `cargo check --workspace` 0 errors, cli 52+24 통과

## 레지스트리 P2 — 재귀 resolver + semver + lock v2 (구현)
- `version_matches` 확장: `^`(caret, Cargo 0.x 규칙), `~`(tilde), `>=/<=/>/<`, 쉼표 AND 절 — 기존 `*`/정확/와일드카드/접두사와 공존
- `co-package::resolve`:
  - `DependencySource` trait — `candidates(name) -> Vec<Candidate{version,deps,source,cksum,yanked}>`
  - `HttpSource`(index deps 파싱), `LocalSource`(버전별 co.dokdo/co.dokgo [dependencies] 읽기)
  - `resolve_tree`: 직접 의존 → 전이 의존 재귀, 이름별 단일 버전 unify, 늦게 온 req로 재선택, 충돌/순환 시 명시적 오류
  - 알려진 한계: 백트래킹 없음 — 다른 버전 선택이 전이 의존 집합을 바꾸는 경우 과잉 근사(문서화)
- `LockV2` TOML — `version = 2`, `[[package]]` name/version/source/checksum/dependencies
- `co lock`: 레지스트리 설정 시 resolve_tree → v2 기록, 미설정 시 기존 v1 스냅샷 폴백
- e2e 검증: 로컬 레지스트리 `co-app→co-util ^1.0` → lock v2에 `co-util 1.2.0`(최고 버전) 기록 확인
- 테스트 22/22 (resolver 5건 + semver 연산자 + 기존)

## 레지스트리 P3–P5 — 서명/권한/캐시/offline/publish (구현)

### P4 캐시 + offline
- `HttpRegistry.cache_dir` = `~/.dokdo/index-cache/<fnv1a64(base)>/` — index/config.json 응답 캐시
- `get_cached`: 온라인은 네트워크 우선+실패 시 stale 캐시 폴백, offline은 캐시만(미스 시 명시 오류)
- offline + vendor에 이미 설치된 패키지는 재다운로드 없이 재사용
- `CO_OFFLINE=1|true|yes` env + `co add --offline`/`co lock --offline` 플래그

### P5 publish
- `co publish`: co.dokdo의 name/version을 로컬 레지스트리(`<root>/<name>/<version>/`)에 게시
- `publish_local` — vendor/target/.git/*.lock 제외 재귀 복사, 기존 버전 교체
- HTTP 레지스트리는 write API 미구현 → 명시적 오류(레지스트리 URL 안내)
- e2e: publish → `co add co-pub --version 0.3.0` → vendor 설치 확인

### P3 서명 + 권한
- 의존성: `ed25519-dalek 2`, `base64 0.22`
- `co-package::sign`: index 라인(개행 제외 원문)에 대한 ed25519 detached 서명 검증
  - `IndexEntry.signatures: ["ed25519:<b64>"]`, `raw_line` 보존
  - `[registry] trusted-keys`/`require-signatures`를 `policy_from_manifest`로 파싱
  - 정책 활성 시 미검증 엔트리는 yanked처럼 resolve 후보에서 제외
  - `co add`/`co lock`이 매니페스트 정책을 HttpRegistry에 주입
- `manifest_permissions`: `[permissions]` 테이블 파싱(`fs.read` 점 키 → 중첩 평탄화) — 런타임 강제는 std::fs/net API 도입 시 적용(문서화)
- 테스트 28/28 (서명 4건 + 권한 + offline 캐시 + 기존), cli 52+ 통과, workspace check 0 errors

## async P0 — 인터프리터 진짜 suspend/resume (구현)

설계(`docs/async-runtime-design.md`)의 첫 Phase. HIR desugar 대신
**AST 수준 세그먼트 체인 desugar**로 구현 — 인터프리터가 AST를 직접
실행하므로 HIR을 거치지 않는 경로에서도 동일하게 동작한다.

### 구조
- `co-interpreter/src/async_desugar.rs` — `async fn`을 세그먼트 함수
  체인으로 재작성. `f`(is_async=true, 세그먼트 0) + 각 await 경계마다
  `__co_async_f_N` 후속 함수 생성.
- 상태 전달: 후속 세그먼트 params = 원래 params ++ carried 바인딩
  (이전 let들 + 이전 await 슬롯) — **인자 목록 자체가 상태**.
  경계의 args = orig ++ carried ++ seg lets ++ `__co_avN`으로
  params와 정확히 같은 순서.
- await lowering: `let __co_avN = <operand>; if __co_istask(av)
  { return __co_suspend(av, segN, [args]) } else { return segN(args) }`
- `__co_suspend(task, cont, [args])` → `Value::Suspend{on, cont, args}`
  마커 반환, `__co_istask` → bool. 둘 다 예약 builtin.

### 런타임
- `Value::Task(TaskHandle)` / `Value::Suspend` / `Value::TaskRegistry`
  (value.rs) — TaskInner{cont, args, waiting_on, result, in_poll}.
- `call_value`: `is_async` Function 호출 → 본문 미실행, Task 생성 +
  전역 레지스트리 등록. cont는 `is_async:false` 복사본 — poll 시
  재귀적 Task 생성을 방지.
- `await_value`/`await_task`/`drive_task` (eval.rs): depth-first 순차
  구동. Suspend 마커 → waiting_on 설정, 자식 완료 시 args 마지막
  슬롯을 결과로 치환하고 cont 재개. `in_poll`로 순환 대기 감지
  ("deadlock: cyclic task dependency").
- `run()`: 엔트리 결과가 Task면 await_task로 구동; async main은
  call_value 경유로 Task 생성 후 동일하게 구동.
- `Expr::Await`: Task → await_task, 비-Task → 즉시 반환(eager 호환).
  최상위가 아닌 await(if/while 내부)는 desugar 대상이 아니지만
  await_value가 인라인으로 완료까지 구동 — 결과는 동일.

### 검증 (p3_async.rs 9/9)
- async fn 호출 → Task 값, await 체인, let 상태 carry,
  재귀 async(countdown), `return await`, 비-Task await=99,
  제어문 내부 await, 에러 전파, async main.
- E2E: 42+42=84, 중첩 50/14/boom, 재귀 5, carry 205, retawait 4.
- `cargo test --workspace` 전체 통과, check 0 errors.

### P0 한계 (명시적)
- depth-first 순차 구동 — 진정한 인터리빙/스케줄링 없음
  (round-robin은 P2+). 서로를 await하지 않는 두 태스크도 순차 완료.
- await는 함수 최상위 문장만 desugar — 표현식 내부/복합 문장 내부는
  인라인 drive(결과 동일, suspend 포인트 분할 없음).
- VM/LLVM/WASM 백엔드는 여전히 eager — desugar된 AST가 있는 경로에만
  적용. bytecode는 `Expr::Await`를 operand로 컴파일(기존 동작).

## async 스케줄러 — depth-first → round-robin (구현)

P0의 순차 재귀 구동을 **진정한 협조적 인터리빙**으로 교체.

- `await_task` → `schedule_until(target)`: 레지스트리의 모든 미완료
  태스크를 한 바퀴씩 `poll_task_step` — 태스크당 최대 1회 cont 호출.
  `await t`는 "t.result 나올 때까지 스케줄러 라운드 진행"으로 구현되어
  대상이 아닌 태스크들도 공평하게 실행된다.
- `poll_task_step`: `waiting_on` 자식 미완료 시 해당 턴 스킵(자식이
  자기 턴에 진행), 완료 시 args 마지막 슬롯을 결과로 치환 후 cont 호출.
  Suspend 마커 → waiting_on/cont/args 갱신, 일반 값 → result=Ok,
  오류 → result=Err(문자열) + 부모에게 전파.
- `in_poll` 플래그: 태스크가 자기 poll 안에서(제어문 내부 await 등)
  중첩 schedule_until을 재진입할 때 자기 자신을 스킵 — 순환 대기는
  "no runnable tasks" 데드락 오류로 표면화.
- `drain_tasks`: run() 종료 시 await되지 않은 태스크를 round-robin으로
  전부 실행 — fire-and-forget spawn과 동일 의미론. 첫 태스크 에러 전파.
- E2E 인터리빙 검증: `main → a1 → c1 → b1 → b1 → a2 → 10 → c2 → 11`
  (a/c가 b를 각자 await — b는 태스크별로 독립 생성·실행).
- fire-and-forget: `bg()` 미await 호출도 main 종료 후 drain에서 실행.
- 테스트 p3_async 11/11 (interleave/drain 케이스 추가), workspace 전체 통과.

남은 한계: VM/LLVM/WASM 백엔드는 여전히 eager — 인터프리터 전용.

## async P2 — VM/bytecode 포팅 (구현)

인터프리터와 동일한 세그먼트 desugar를 bytecode 경로에도 적용.

### 공유 desugar
- `async_desugar`를 `co-interpreter` → `co-ast`로 이동
  (`co_ast::async_desugar::desugar_program`) — AST→AST 변환이라
  모든 백엔드가 재사용 가능.
- `compile_program`: 심볼 테이블 clone 후 desugar → 컴파일
  (desugar의 신규 intern은 컴파일 내부 테이블에만 존재, 런타임은
  인덱스만 사용하므로 안전).

### VM 런타임 (co-vm)
- `Value::Task(u32)`/`Value::Suspend(u32)` + `Obj::Task(TaskState)`/
  `Obj::Suspend{on,cont,args}` — 인터프리터 TaskInner과 동일 규약.
- `FunctionProto.is_async` — fn/impl 메서드 모두 전파.
- `call_from_stack`/`call_value` 양쪽 호출 경로에 is_async 검사 —
  async fn 호출 → `spawn_task`(본문 미실행, Task 생성+레지스트리 등록).
  **초기 버그**: call_from_stack만 검사해 eager 실행되던 것을 수정.
- `call_cont`: 태스크 continuation 전용 — is_async 우회 직접 프레임 push.
- 빌트인 3종 추가 (id 24-26): `__co_istask`, `__co_suspend`,
  `__co_await` — `Expr::Await`는 GetBuiltin+Call로 컴파일.
- 스케줄러: `schedule_until`/`poll_task_step`/`drain_tasks` —
  인터프리터와 동일 round-robin. `run()` 종료 시 drain.
- **핸들러 격리**: 태스크 poll 동안 외부 try 핸들러를 take/restore —
  세그먼트 오류가 바깥 catch로 새는 것 방지 + `unwind_frames_to`로
  오류 시 프레임 정리 (초기 "no active frame" 크래시 수정).
- GC: Task/Suspend 객체 trace + `Vm.tasks`를 GC 루트에 추가.
- 에러 전파: `TaskError{message, thrown}` — throw 값 보존,
  await가 `UncaughtException`으로 재표면화 → catch가 "boom" 수신
  (인터프리터 TaskResult와 동일 의미론).

### 검증
- E2E 인터프리터와 동일 출력: 84, 인터리빙(main→a1→c1→b1→b1→a2→10→c2→11),
  재귀 5, carry 205, retawait 4, drain(bg), 에러 전파.
- co-vm 테스트 65/65 (async 4건 추가), workspace 전체 통과.

### 잔여
- LLVM/WASM(P3/P4): eager 의미론 유지 — 네이티브/wasm 코드젠에
  태스크 스케줄러 런타임이 필요해 별도 대형 작업. desugar를
  파이프라인에 적용하면 __co_* 미구현 오류가 나므로 적용하지 않음.
- VM catch의 에러 표현: 인터프리터는 throw 값("boom"), VM은
  "uncaught exception: boom" 표시 — 미세한 parity 차이.

## async P3/P4 — LLVM 네이티브 + WASM 태스크 런타임 (구현 완료)

### 아키텍처 (`co-llvm/src/lib.rs`)
- **argbuf 규약**: async fn/`__co_async_*` 세그먼트는 `i64 fn(i64 %argbuf)`
  — raw i64 슬롯 배열. 프롤로그가 슬롯별 unbox(orig 파라미터는 선언
  타입 비트, carried/await 슬롯은 %co.value 박스 ptr).
- **태스크 표현**: 핸들 = %co.value 박스 tag 11(field2=%co.task),
  서스펜드 마커 = tag 12(field2=%co.susp). 반환 i64 = ptrtoint(박스)로
  통일 — 스케줄러가 태그로 결과/서스펜드/태스크를 구분.
- **스케줄러**: `@"co:tasks"` 전역 레지스트스 round-robin —
  `co:pass`(한 바퀴)/`co:step`(태스크당 1스텝)/`co:await`/`co:drain`.
  인터프리터/VM과 동일 의미론: 자식 완료 시 argbuf 마지막 슬롯을
  결과 박스로 패치 후 같은 스텝 재개, 에러 자식은 errbox 전파,
  in_step 플래그로 실행 중 태스크 재진입 방지, 무진전 시 deadlock die.
- **desugar 통합**: `co-cli::pipeline::lower_ast`가 `co_ast::async_desugar`
  를 적용(인터프리터/VM과 동일 AST 변환 공유) + HIR `Await`→`__co_await`
  호출 lowering. carried 파라미터 타입은 `List(Unit)`→VTy::Value.
- async main은 엔트리 래퍼에서 task_new+await로 구동, 종료 시 co:drain.

### 검증
- 네이티브 E2E: 재귀 a(2)=5, 인터리빙(102,202,101,201), catch 전파
  (777,1), drain(888→555) — 인터프리터와 출력 완전 일치.
- WASM E2E: `co build --backend wasm` → node WASI 동일 출력.
- 회귀 테스트 `native_backend_async_await_tasks` 추가 (lli 실행 경로).
- cargo test --workspace 71그룹 전부 통과.

### 알려진 한계
- `await`는 뒤따르는 표현식 전체에 바인딩(`await f() + 1` = `await (f()+1)`) —
  파서 precedence로 인터프리터와 동일 동작.
- 태스크/서스펜드 박스의 println 표시는 태그 미지원(내부값).
- 네이티브 링크는 환경의 MSVC link.exe 필요(Git link.exe가 PATH를
  가리는 환경에서는 co build --backend llvm 링크 실패 — 기존 이슈).

## async P5 — spawn + await precedence + 태스크 표시

- `spawn(f, args...)` 빌트인: interpreter/VM/LLVM/WASM 4개 백엔드 parity.
  async fn → 태스크 핸들 반환, sync fn → 즉시 실행, Task 값 → 그대로.
  LLVM는 첫 인자가 함수 이름이어야 함(함수 값 경유는 명시 오류).
- `await` precedence 수정: `await f() + 1` → `(await f()) + 1`
  (피연산자 파싱을 parse_expr(10) → (14), 단항 수준).
- 태스크/서스펜드 값 println 표시: "task"/"suspend" (인터프리터·VM 기존
  유지 + LLVM/WASM print_value에 태그 11/12 분기 추가, "co:rt.s.task"/
  "co:rt.s.suspend" 상수).
- 문서화: docs/async.md — 사용법/spawn/await 규칙/에러/백엔드 구현/한계.
- 회귀 테스트: spawn_builtin_across_backends, await_binds_tighter_
  than_binary_operators (cli.rs, 3개 백엔드 공통).
- 검증: co-cli cli 55/55, co-vm 65/65, workspace 전체 통과, WASM spawn e2e.
- 잔여 한계: 태스크 핸들 상세 표시 없음, 데드락 진단은 태스크명 미포함,
  cancel API 없음 — docs/async.md 한계 섹션 참조.

## async 데드락 진단 강화

- 인터프리터: TaskInner.id 추가(등록 순번), deadlock_report/task_label —
  `task#<id> '<fn>' waits on task#<id> '<fn>'` wait-for 엣지 나열.
  `__co_async_*` 세그먼트명은 clean_segment_name으로 원함수명 표시.
- VM: 동일 — 태스크 id는 힙 인덱스, 이름은 module.functions 프로토명.
- LLVM/WASM: %co.task 필드 9에 함수명 C 문자열 추가(task_new 시그니처
  +name, alloc 72→80B), co:deadlock IR이 레지스트리 순회하며
  co:diag_puts/co:diag_wait로 엣지 출력 후 co:die. 네이티브는
  _snprintf+puts, wasm은 co:print 조각 이어붙이기. 상수는 RT_CORE 공유.
- E2E: 클로저 캡처 env 공유로 wait-cycle 구성 → interp/vm에서
  `task#0 'main' waits on task#1 'worker'` 등 정확히 출력 확인.
- 한계: LLVM은 i64 클로버 반환/Value→I64 언박스(태스크 태그→0)로
  사용자 수준 wait-cycle 표현 불가 — 진단 IR은 구현됐으나 발동 조건
  제한적. docs/async.md에 명시.
- 회귀: deadlock_reports_wait_for_edges (cli.rs, interp+vm).
  workspace 전체 통과.

## async cancel API (P5 잔여)

- `cancel(t)` 빌트인 — 4개 백엔드 parity. 협조적 취소: 플래그만 세우고
  다음 poll 경계(poll_task_step/co:step 진입부)에서 "cancelled" 에러
  결과로 종료. await 시 "task failed: cancelled" 표면화, drain도 동일.
- 인터프리터: TaskInner.cancelled + try_higher_order_builtin "cancel".
- VM: Builtin::Cancel=28, TaskState.cancelled, poll_task_step 선행 검사.
- LLVM/WASM: %co.task 필드 10 cancelled(88B), co:cancel(태그 검사+
  플래그), co:step cancelpath가 "task failed: cancelled" 문자열 박스를
  err로 기록. emit_co_cancel → VTy::Value 반환.
- 비태스크 인자: 인터프리터/VM 타입 오류, LLVM/WASM co:die — 메시지
  "cancel expects a task" parity.
- 추가 수정: co:unbox_i64/unbox_f64가 태그>3(문자열/컬렉션/태스크 등)을
  aux=0으로 조용히 반환하던 것을 co:rt.msg.unbox 명시 오류로 변경 —
  `let h=0; h=spawn(w)` 같은 타입 혼합 대입이 더 이상 0을 출력하지 않음.
- 회귀: cancel_task_across_backends (cli.rs). workspace 전체 통과.
- 알려진 한계: WASM uncaught 태스크 에러는 무출력(기존 throw 경로와
  동일 — 별도 과제), LLVM 출력 순서는 stdio 버퍼링 차이.

## WASM uncaught 예외 출력 수정

- 원인: `_start` 엔트리에 `co:exc_value` 검사가 없어 throw/태스크
  에러가 무출력·정상종료(exit 0)했다 — 네이티브 @main에는 있던 경로.
- 수정: `_start`에 uses_try||uses_async 게이트의 uncaught 검사 추가
  (exc_payload_str → co:die = print + unreachable 트랩).
  wasm용 `co:exc_payload_str`을 RT_PRELUDE_WASM에 추가(기존엔
  네이티브 전용이라 미정의 심볼이 될 뻔했다).
- 검증: 동기 throw "direct boom", 태스크 throw "boom",
  cancel "task failed: cancelled" 모두 wasm에서 메시지 출력 확인.
  회귀 테스트 wasm_uncaught_exception_prints_message 추가.
  workspace 전체 통과.

## 2026-XX 디버거 스테핑 + 크레이트 점검

- **디버거 스테핑**: next/stepIn/stepOut이 continue 승격 대신 "정지 줄을
  지나 다음 소스 줄의 문장에서 정지"로 동작(재실행 모델의 줄 단위 근사).
  stopOnEntry 직후 step은 첫 문장에서 정지. step_from 상태 + debug_hook의
  seen_stop 상태기로 구현. 회귀 테스트 2건.
- **크레이트 점검**: fmt/lint/ffi/jni/udl/runtime/runtime-embedded/lsp
  전부 테스트 존재·통과, 스모크(fmt/lint/debug) 정상. src 내
  todo!/unimplemented! 0건.
- **is_done(t)**: 4백엔드 parity 완료(이전 라운드).
- **LLVM async argbuf 직접호출 수정**: call_user_fn이 argbuf 규약 함수를
  타입화 호출로 내리던 ABI 불일치 → pack_argbuf/emit_argbuf_call로 교정.
  await 5, 중첩 await 세그폴트 해결.
- **C 백엔드**: async fn/await 명시 오류 추가.

## LLVM 빌트인 parity + 성능 프로파일링

- **`len` 빌트인**: LLVM/WASM에 co:len + co:str_bytes 추가 — 문자열
  (태그4, 바이트 길이)/리스트/맵/튜플(박스 aux 필드) 지원, 나머지 태그는
  명시 오류. len/길이/長さ 별칭. 회귀 테스트 len_builtin_across_backends.
- **성능 측정**: 수치 루프 interp/VM ~6.9s vs LLVM ~98ms(~70x),
  리스트 인덱싱 루프 ~822ms vs ~139ms(~6x) — 네이티브 백엔드 실질
  성능 우위 확인.
- **GC 설계 결론**: 정밀 GC는 섀도 스택 루팅 필요(대형), 보수적 GC는
  wasm 불가, refcounting은 drop 지점 부재 — mark-sweep 루트 등록
  설계로 보류(TODO.md 기록).
- **빌트인 잔여 parity**: range/int/float/str/bool/abs/min/max/sqrt/
  pow/push/pop/get/contains/split/join/sort/reverse/append — TODO.md.
