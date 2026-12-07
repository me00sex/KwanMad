# Co lang 남은 작업 TODO

> 기준: `progress.md` + `docs/async.md` 기준 전체 완료율 ~80-85%.
> 완료 표시 `[x]`는 실제 동작 검증(실행/테스트) 기준.

## 즉시 가치 높음 (실사용 버그/정확성)
- [x] **Win32 GUI 선택 해제·범위·속성 검증** — `selected`/`selection`에
  `-1`을 주면 combobox/listbox/tab/listview의 선택을 해제한다. 기존에는
  음수를 0으로 clamp해 첫 항목을 선택했고, `-2` 이하/listview 음수는
  명시적 오류로 거부한다. slider/trackbar 초기 범위가 `[100, 0]`으로
  뒤집혀 있던 것을 교정하고 `TBM_SETRANGE`의 16비트 packing 대신
  `TBM_SETRANGEMIN/MAX`로 음수·32비트 범위를 보존하며 `min > max`를
  거부한다. `readonly`/`max_length`는 edit 계열에서만 허용하고 음수
  `max_length`를 거부한다. 회귀 테스트 `selection_clear_and_range_validation`.
- [x] **WASM `-o` artifact 이름 불일치** — `co build --backend wasm -o
  foo.wasm`이 `foo.wasm_run.js`를 만들던 것을 `foo.wasm`/`foo_run.js`/
  `foo_demo.html`로 통일했다. 회귀 테스트
  `wasm_runner_loads_module_from_absolute_output_path`.

- [x] **태스크 throw 원본 값 보존** — VM이 태스크 실패 시 throw된
  Value를 버리고 표시 문자열만 저장해 `await` 재throw 시 catch가
  `"uncaught exception: neg"` 문자열을 받던 버그 수정: `TaskError.
  thrown`을 `Option<Value>`로 변경 + `pending_thrown` 채널로
  route_throw→poll_task_step→schedule_until→route_error까지 원본
  Value 운반, catch는 원본 바인딩(인터프리터 parity). 덤으로 LLVM의
  async Discard 슬롯 sentinel SymbolId(u32::MAX-1-i)가
  `symbols.resolve`를 패닉시키던 버그 수정 — `param_is_self` 헬퍼가
  intern 범위 검사. 회귀 테스트 task_throw_binds_original_value.
- [x] **WASM uncaught 예외/태스크 에러 출력** — `_start`에 exc_value
  검사 추가(네이티브 @main과 동일), wasm용 co:exc_payload_str 추가,
  co:die로 메시지 출력+unreachable. 회귀 테스트
  wasm_uncaught_exception_prints_message.
- [x] **await 중첩/복합 표현식 엣지 검증** — `await (await f())`,
  비태스크 await(`await 5`), await 결과의 재await, 제어문/루프 내부
  await 전 백엔드 통과 확인. **버그 수정**: LLVM의 argbuf 규약
  함수(async fn/`__co_async_*` 세그먼트) 직접 호출이 타입화된
  시그니처로 내려가 세그폴트하던 것을 `emit_argbuf_call`/`pack_argbuf`
  로 교정(call_user_fn이 argbuf 규약을 디스패치). 회귀 테스트
  await_nested_and_non_task_values. 제어문/try/컬렉션 리터럴/호출
  인자 내부 await 전 백엔드 통과 확인(await_edge*.dokdo 수동 검증).
  **인터리빙 순서 버그 수정**: LLVM 태스크 리스트가 prepend(LIFO)라
  poll 순서가 인터프리터(Vec FIFO)와 역순이었고, co:await가 패스
  단위로만 타겟 완료를 확인해 완료 후에도 다음 태스크를 poll했다.
  `co:tasks_tail` 추가해 FIFO append + co:await를 스텝 단위 타겟
  확인/진입 선검사/패스 스냅샷(꼬리 마커)으로 재작성 — spawn 2개
  인터리빙 출력이 3백엔드 완전 일치. 회귀 테스트
  async_interleaving_order_matches_across_backends.
- [x] **디버거 스테핑 정밀화** — DebugHook이 (오프셋, 호출 깊이)를
  받고 Environment.call_depth를 call_value 경계에서 유지. 스텝은
  전역 문장 시퀀스 번호로 "정지 문장 이후"를 식별(재실행 결정성
  활용)하고 깊이로 next(Over)/stepIn(In)/stepOut(Out)을 구분 —
  stepIn은 호출 내부 진입, stepOut은 호출 복귀 시 정확히 정지.
  회귀 테스트 step_advances_to_next_source_line,
  step_in_enters_and_step_out_leaves_call,
  step_from_entry_stops_at_first_statement. 잔여 한계: 비결정적
  실행(맵 순회 순서 등)에서 재실행 시퀀스 어긋남 가능, 출력 중복
  가능(재실행 모델 — 진짜 재개는 미지원).
  DAP 라인 규약 수정: setBreakpoints 입력(0-based)→내부(1-based)
  변환, stackTrace 출력도 0-based로 — 실제 DAP 클라이언트(VS Code
  등)와의 off-by-one 해소. 응답은 클라이언트가 보낸 라인을 그대로
  에코.

## 백엔드 패리티

- [x] **변환 백엔드(Rust/C/JS) async** — 조사 결과 Co→Rust/JS
  트랜스파일러는 존재하지 않음(`co-convert`는 외부언어→Co 방향만).
  Co→C(`c_emit_program`)는 raw AST를 쓰므로 async 미적용이었으나
  이제 명시 오류 추가: `async fn`/`await` 발견 시 "use --backend
  llvm or wasm" 거절 (이전엔 await가 판별자만 출력하는 불친절 오류).
- [x] **MIR 코드젠 경로 async** — MIR은 `lower_hir`까지만 존재하고
  코드젠 소비자가 없음(`_mir` 폐기). HIR 단계에서 Await가 이미
  `__co_await` 호출로 lowering되므로 MIR은 일반 호출만 봄 — 추가
  작업 불필요로 확인.
- [x] **LLVM boxed 반환 채널** — 해소: sync 사용자 함수·람다·간접
  호출·fn-value thunk·HOF(map/filter/reduce) 콜백의 반환을 전부
  %co.value 박스 ptrtoint 채널로 통일(`fn_ret_boxed`/`cur_fn_boxed_ret`,
  `emit_argbuf_ret` 재사용). bool→`true`, float→`1.5`, string/컬렉션
  반환, 혼합 타입 람다 반환(`|x| if c {"s"} else {-x}`)까지 3백엔드
  parity. `call_user_fn`/`emit_closure_call`/`emit_indirect_call`은
  inttoptr로 VTy::Value 복원, thunk는 비boxed 대상만 box_i64 래핑.
  후속: async fn/세그먼트의 미주석 파라미터도 argbuf 규약에서 Value
  박스로 승격해 컬렉션 파라미터 지원(아래 별도 항목 참조).
- [x] **LLVM boxed 파라미터 ABI(람다/클로저/thunk/HOF)** — 해소:
  람다 시그니처를 (ptr env, ptr %co.value 박스...)로 통일 —
  emit_lambda_function 전 파라미터 VTy::Value, emit_closure_call/
  emit_indirect_call 인자를 coerce→Value+ptr 전달, emit_fn_thunks는
  all-ptr 시그니처+본문 언박스(I64/F64는 co:unbox_*, I1/I32는
  unbox_i64 조합, Ptr는 문자열 field2, Value는 패스스루)로 컬렉션
  파라미터 fn-value도 지원. HOF는 원소 박스 ptr을 직접 전달(unbox
  제거)하고 reduce 누산기도 ptr phi로 전환 — 비-Int 원소/누산
  (map 문자열, reduce 문자열 연결)과 무주석 람다 컬렉션 파라미터
  (`|ys| ys[0]`)가 3백엔드 parity. llvm_boxed_lambda_abi_parity 회귀.
- [x] **LLVM 중첩 람다 캡처** — 해소: HIR `collect_expr_captures`가
  중첩 Lambda를 opaque로 취급해 외부 캡처 목록에 전파하지 않던 것을
  수정 — 중첩 클로저의 자유 변수를 재귀 수집해 외부 람다 캡처에 합산
  (내부 바운드는 제외). 이제 3단계 중첩까지 tree/VM/LLVM parity.
  기존 테스트 기대값 갱신(외부 람다가 함수 레벨 변수를 캡처).
- [x] **태스크 핸들 `is_done`/`join`** — `is_done(t)` 구현 완료
  (4백엔드 parity: interp/VM/LLVM/WASM, 완료 전 false·await 후 true,
  에러 종료도 완료, 비태스크는 명시 오류). `join`은 `await t`가
  이미 동일 역할이라 별도 API 없이 docs/async.md에 명시.
  회귀 테스트 is_done_reports_task_completion.

## 완성도/품질

- [x] **LSP 기본 기능 E2E 검증** — 실제 stdio 세션으로 확인:
  hover(함수 시그니처), definition(함수/let 바인딩 점프),
  references(선언+사용처), completion(131 항목), shutdown/exit
  핸드셰이크 전부 정상. 다중 파일/프로젝트 인식, 증분 동기화
  (현재 full sync만), enum/struct 전용 hover 등 확장 여지.
- [x] **fmt/lint/ffi/jni/udl/runtime-embedded/LSP 점검** — 전 크레이트
  테스트 존재·통과 확인(fmt 8, lint 18, ffi 11, jni 11, udl 38,
  runtime 7, runtime-embedded 11, lsp 20 + cli 통합 테스트).
  `co fmt`/`co lint` 스모크 정상, `co debug`(DAP)/`co lsp`/
  `co udl` 커맨드 존재·핸드셰이크 테스트 통과. 미구현 잔여는
  src 전체에 todo!/unimplemented! 0건 — 문서화된 한계만 남음.
- [x] **typecheck 혼합 수치 연산 거부 버그** — `7.0 / 2`,
  `2.5 % 2`, `1 < 2.5`가 `co check`에서 InvalidBinaryOp 오류였으나
  런타임(3백엔드)은 정상 지원 — check_binary_op이 동형 피연산자만
  허용하던 것을 Int↔Float 혼합 허용으로 교정(산술 결과 Float,
  순서 비교 Bool). 회귀 테스트 mixed_int_float_arithmetic_ok.
- [x] **typecheck `+`/`*` 비수치 의미론 거부 버그** — `co check`가
  `"a"+"b"`, `"x"+5`, `'p'+'q'`, `[1]+[2]`, `3*"z"` 전부
  InvalidBinaryOp로 거부했으나 4백엔드 런타임은 정상 지원 —
  check_binary_op을 인터프리터 add/mul 규약으로 재작성: Add는
  수치 혼합 + String+any(왼쪽만)→String + Char+Char→String +
  List+List→List, Mul은 수치 혼합 + Int*String/String*Int→String
  (Float*String은 런타임과 같이 거부). ExprCategory::List 신규 +
  TypeData::List/Array 모두 List로 분류(런타임 동일 값). Sub/Div/
  Rem은 수치 전용 유지. 회귀 테스트 add_mul_string_list_semantics_ok,
  invalid_add_mul_still_rejected.
- [x] **수치 의미론 parity 통일** — 세 가지 발산을 IEEE/명시 오류로
  통일: (1) 인터프리터 정수 오버플로가 "stack overflow"로 오표기되던
  것을 "integer overflow"로 교정(4개 checked 경로). (2) float
  나눗셈/나머지의 0.0 제수를 인터프리터·LLVM이 오류로 거부하던 것을
  IEEE 754(inf/NaN)로 통일 — VM과 동일, `co:fdiv`/`co:frem`의 제로
  검사 제거 + 네이티브 `co:ftoa`에 비유한 분기 추가(MSVC snprintf의
  `1.#INF`/`1.#QNAN` → `inf`/`NaN`/`-inf`). (3) LLVM i64
  add/sub/mul의 조용한 랩어라운드를 `co:iadd`/`co:isub`/`co:imul`
  (llvm.*.with.overflow intrinsics + co:die) checked 헬퍼로 교체 —
  "integer overflow" 명시 오류로 tree/VM과 parity. 검증: overflow·
  float-div-zero·정상 산술 3백엔드 일치, workspace 71그룹 통과.
  후속: **LLVM float 표시 지수→위치 10진 변환** — Rust f64
  Display(인터프리터/VM의 to_string)는 지수 표기를 쓰지 않는데
  네이티브 co:ftoa의 %g 출력이 "1e-006"/"1e+020"으로 발산하던 것을
  co:posify로 해소 — %g 문자열의 가수/지수를 파싱해 "1e+20"→
  "100000000000000000000", "1.5e-07"→"0.00000015"로 펼침(버퍼
  512, 부호/0.xxx/정수+0/...세 경우). 후속: **최단 왕복 자릿수
  parity** — %.15/16/17g 고정 시도는 5e-324·17자리 필요값에서
  15~17자리 비최단 표현을 출력했고, 원인은 JIT이 `_snprintf`을
  레거시 MSVCRT로 해석해 %g 마지막 자리 반올림이 UCRT와 어긋나는
  것(실측: %.16g "…986" vs UCRT "…985"). co:ftoa를 `_gcvt(x,N)`
  정밀도 1→17 체인으로 교체 — _gcvt는 올바른 반올림을 보장하고
  첫 왕복 성공 정밀도가 곧 최단 표현. posify passthru에 후행 '.'
  제거("0."→"0") 추가. 419+2000개 랜덤 double fuzz에서 3백엔드
  출력 바이트 일치 확인. wasm co:dtoa는 [1e-17, 9e18] 밖(서브노멀·
  거대값)을 호스트 `__fmt_f64`로 넘긴다 — JS Number.toString 최단
  자릿수를 지수→위치 표기로 전개. 잔여: JS/Rust의 최단 자릿수 tie
  선택 차이(2만 랜덤 중 1건, 양쪽 모두 왕복 유효). wasm은 run
  백엔드 아님. wasm_float_printing_uses_dtoa가 tree와 바이트 비교.
  float_display_shortest_roundtrip_parity 회귀.
- [x] **Bool 순서 비교 + NaN 비교 의미론 parity** — 스윕에서 3건 발견:
  (1) LLVM i1 비교가 `icmp slt` signed 술어라 true(=i1 all-ones=-1)가
  false보다 작게 평가돼 `false < true`→false로 뒤집힘 → i1은
  ult/ugt/ule/uge unsigned 술어로 교정(인터프리터 cmp의 Bool×Bool
  지원과 동일). (2) LLVM `!=`가 `fcmp one`(ordered 전제)이라
  NaN != NaN이 false → IEEE `une`으로 교정 — `nan != nan`→true,
  `nan != 5.0`→true로 VM/인터프리터와 일치. (3) VM binary_compare가
  Bool×Bool을 numeric 변환 오류로 거부하던 것을 `x.cmp(y)`로 교정,
  NaN partial_cmp 실패를 "cannot compare NaN" 오류에서 인터프리터와
  동일한 false 반환으로 교정. (4) float 진리값 `fcmp one`도 NaN을
  falsy로 처리하던 것을 `une`으로 교정 — `if nan`이 3백엔드 모두
  truthy. 회귀 테스트 bool_ordering_and_nan_comparison_parity.
- [x] **리스트 HOF 메서드 tree/VM parity** — VM이 지원하던
  `xs.map(f)`/`xs.filter(f)`/`xs.reduce(f)`(init 없는 fold)/`xs.get(i)`
  메서드가 tree lookup_method에 없어 "cannot access field" 오류 →
  동일 의미론으로 추가(call_value 경유, reduce는 첫 원소를 acc로
  접기·빈 리스트 "reduce of empty list", get은 음수 인덱스 래핑).
  init 있는 reduce는 빌트인 `reduce(xs,f,init)` 유지. LLVM은 동적
  메서드 미지원 명시 오류(문서화). 회귀 테스트
  list_hof_method_parity.
- [x] **`assert` 빌트인 3백엔드 parity + VM `split` 빈 구분자 버그** —
  assert가 tree 인터프리터 전용이라 VM "undefined variable"/LLVM
  "unknown function"이던 divergence 해소: VM에 Builtin::Assert=33
  추가(compile.rs BUILTIN_NAMES + lookup_global NAMES + call_builtin,
  "assertion failed: <display>" 메시지 tree와 동일), LLVM에
  emit_builtin_assert 추가(to_i1 판정, 실패 시 display_str+
  str_concat으로 co:die, 성공 시 unit 프록시 빈 튜플 반환).
  부수 수정: VM Builtin::Split이 빈 구분자를 거부하지 않아
  `split("ab","")`가 `[, a, b, ]`를 반환하던 것을 메서드 경로와
  동일하게 "split: empty separator" 명시 오류로 교정.
  회귀 테스트 assert_builtin_parity.
- [x] **문장 위치 아이템 키워드 명시 파스 오류** — fn 본문 안의
  `const`/`fn`/`struct` 등은 최상위 item 전용인데 parse_stmt이
  None을 반환해 토큰만 스킵 → "undefined variable: undefined: N"
  같은 혼란스러운 런타임 오류로 표면화되던 것을
  ParseErrorKind::ItemInStatement 신규 진단으로 승격(브레이스/들여쓰기
  두 parse_stmt 경로 모두). 최상위 `const NAME: Type = v;`는
  tree/VM 정상, LLVM "global variables" 명시 오류(문서화).
  회귀 테스트 item_keyword_in_statement_position_is_parse_error.
  후속: **LLVM const/static 전역 해소** — 값 표현식을 Var 사용
  지점에서 인라인 컴파일(global_values 테이블, 지역/함수보다
  후순위). 선언 순서 의미론은 global_ord+global_floor로 재현 —
  전역 평가 컨텍스트 안에서는 자신보다 앞선 전역만 참조 가능
  (순방향 참조는 "unknown variable" 명시 오류, 인터프리터의
  순차 평가와 동일). 순환 참조는 global_active 가드로 명시 오류.
  llvm_global_constants_inline_parity 회귀(7 출력 + 순방향 오류).
- [x] **LLVM if 표현식 비수치 arm 버그** — HIR lower가 if 표현식의
  type_id를 항상 ERROR로 채우는데 emitter가 vt_of(ERROR)=I64로
  강제 coerce해 `if c {"yes"} else {"no"}`가 "cannot coerce Ptr to
  I64"로 실패하던 것을 수정 — type_id==ERROR면 then arm의 자연
  타입(Ptr/I64/F64/Value)을 유지하고 else arm을 그 타입에 coerce
  (match arm의 동적 통일과 동일). 문자열/리스트/실수/정수 arm 전부
  3백엔드 parity. 혼합 타입 arm(if c {1} else {"s"}, {1} vs {2.5})도
  alloca 슬롯에 arm별 자연값을 박스 저장하고 타입이 엇갈리면 end에서
  로드해 Value로 통일 — coerce 강제 오류/손실 변환 없이 tree/VM
  동적 의미론과 동일하게 동작(동일 타입은 phi fast path 유지).
  회귀 테스트 if_expression_value_parity + try_expr_and_mixed_arm_parity.
- [x] **LLVM try 표현식 + throw 제어흐름 + 블록 값 규약 parity** —
  `try {10+20} catch e {0}`가 LLVM에서 "cannot coerce Ptr to I64"로
  실패하던 버그 수정: ① compile_try/if-expr이 arm의 HIR type_id
  (ERROR→I64)를 신뢰해 coerce하던 것을 arm 자연 타입 + 도달성 인식
  phi로 교체 — throw/return으로 끝난 arm의 데드 블록 dummy I64가
  실값으로 오인돼 coerce/phi를 오염시키던 문제 해소. ② HExpr::Throw가
  종결된 블록 뒤에 후속 코드를 emit해 invalid IR이 되던 것을 dead
  블록 + unreachable로 종결. ③ program_uses_try 프리스캔이 if/match
  분기 내부 throw를 놓쳐 @"co:exc_value" 전역 미선언되던 것을 throw
  경로의 uses_try 설정으로 보강. ④ emit_term 오용 수정 — co:die
  call(비종단)이 terminator로 마킹돼 unreachable이 데드 블록으로
  밀리던 invalid IR(match default 경로) 교정. ⑤ bytecode
  compile_block_value가 꼬리 "모든" 문을 값 생산으로 취급해
  `{ if c {7} else {8} }`가 nil 대신 7을 반환하던 것을 tree의
  "마지막 Expr/Match 문" 규약으로 통일 — `{5; while{}}`=5,
  `{if..}`=() 3백엔드 일치. LLVM emit_value_block도 Match 생산자
  감지를 rposition 기반으로 교정. 혼합 타입 try arm(try {5} catch
  {"s"})도 슬롯 Value 통일로 동작. match 표현식도 동일 수정 —
  첫 arm 타입 강제 coerce("cannot coerce I64 to Ptr")/손실 변환을
  alloca 슬롯 박스 값 Value 통일로 해소(동일 타입 phi fast path).
  회귀 테스트 try_expr_and_mixed_arm_parity +
  match_mixed_arm_type_parity, 71그룹 통과.
- [x] **람다 본문 빌트인 callee 캡처 버그** — `|x| len(xs)` 형태에서
  캡처 분석이 `len`을 자유 변수로 수집해 LLVM "cannot capture unknown
  variable 'len'". compile_lambda가 locals에 없는 캡처가 빌트인
  디스패치 이름(is_builtin_callee_name — compile_call의 builtin/
  native 디스패치와 동기화)이면 캡처 객체 필드에서 제외. cap_infos
  기준으로 객체 레이아웃/초기화 루프를 재작성해 스킵 정합성 확보.
  후속: 무주석 람다 파라미터의 컬렉션 수신도 해소 — 람다/클로저/thunk/
  HOF 파라미터 ABI를 %co.value 박스 ptr로 전면 통일(아래 별도 항목).
- [x] **LLVM 함수 인자 박스 별칭 누수 수정** — call_user_fn이 VTy::Value
  인자를 공유 박스 포인터로 넘겨 callee의 `p.x = v`/`xs[i] = v`가 호출자
  컬렉션을 변형하던 값 의미론 위반. clone_box 깊은 복제로 교정(태그13
  클로저는 scalar 경로라 아이덴티티 보존). 잔여: emit_argbuf_call
  (async)·emit_indirect_call(클로저/thunk) 경로는 아직 공유 — 해당
  경로도 해소 — pack_argbuf(spawn/async 호출 공용)와 emit_indirect_call
  (클로저/thunk i64 채널)에 동일 clone_box 적용. 후속으로 async fn의
  미주석 파라미터를 argbuf 규약에서 Value 박스로 승격(fn_params 등록부/
  emit_function 동일 규칙: argbuf_fn && ERROR_TY → VTy::Value) —
  컬렉션 파라미터 읽기/스칼라 언박스 모두 동작. 컬렉션 타입 람다
  파라미터는 `|ys: List<Int>|` 어노테이션으로 이미 동작.
  후속2: **미주석 파라미터 Value 통일 완료** — argbuf 한정을 넘어
  일반 fn/impl 메서드의 ERROR_TY 파라미터도 전부 VTy::Value로
  승격(fn_params 등록부·impl 등록부·emit_function 3곳 동일 규칙).
  `head([1,2,3])`/`id("hi")`/`apply(E::A,10,20)`(생성자 값 전달)/
  맵 파라미터가 이전 "cannot unbox"/"cannot coerce"에서 3백엔드
  parity로 전환 — 스칼라 인자는 호출부 coerce가 박스하고 본문
  사용부가 언박스해 의미론 불변. llvm_untyped_params_accept_
  boxed_values 회귀. 워크스페이스 71그룹 회귀 없음.
- [x] **struct 필드 대입 `p.x = v` 3백엔드 구현** — tree assign_to에
  Field 분기(update_field/field_assign: 구조체는 선언 필드만, 맵은 새 키
  허용 — eval_field의 맵 키 조회 규약과 동일), VM index_set에
  (Struct,Str) 분기 + bytecode compile_assign/compile_assign_op Field
  경로(Str 키 SetIndex/GetIndex 재사용), LLVM은 신규 co:field_slot
  런타임(구조체 `__struct__` 마커 감지 → 미선언 필드 "no such field"
  오류, 맵은 index_slot_insert append) + compile_target_slot/box Field
  분기 + Assign/복합대입/expr-Assign 디스패치. `o.inner.v = 42` 중첩
  대입과 `p.x += 5` 복합 대입도 지원. struct_field_assign_parity 회귀.
- [x] **블록 중첩 람다 캡처 분석 누락 + for 변수 클로저 호출** —
  `{ let n = 0; || n+1 }`, if/match/try arm 안의 람다가 LLVM에서
  "unknown variable"로 실패하던 버그: desugar의
  analyze_expr_captures/collect_expr_captures가 expr_children가
  덮지 않는 블록 중첩(Expression::Block/If/Match/Try)을 명시
  순회하도록 수정 — 캡처 분석 누락으로 captures=[]가 되던 문제
  해소(중첩 람다의 외부 캡처 합산 경로도 함께 교정). 또한 LLVM
  Var 호출 경로가 I64 슬롯만 간접 호출을 허용해 `for f in fs
  { f(x) }`의 Value 슬롯 클로저 호출이 "indirect call on
  non-scalar variable"로 실패하던 것을 VTy::Value 로드 분기
  추가로 지원. 참고: `{...}` 블록은 C식 세미콜론 구분 —
  `let n = 0
|| n+1`는 `0 || (n+1)`로 파싱되는 것이 정상
  문법(개행=공백). 회귀 테스트 nested_block_lambda_capture_parity,
  71그룹 통과.
- [x] **impl/trait 메서드 본문 람다 캡처 분석 누락(LLVM)** —
  `analyze_captures`가 prog.functions/globals만 순회하고
  impls/traits 메서드 본문을 건너뛰어 그 안의 람다가
  captures=[]로 남던 버그 — `self`뿐 아니라 일반 let 캡처까지
  LLVM에서 전부 "undefined variable" 런타임 오류(interp/VM은
  동적 환경이라 동작). analyze_captures에 traits.methods·
  impls.methods 본문 순회 추가 — `|x| x + base + self.n`가
  3백엔드 parity(1006/42). method_lambda_capture_parity 회귀.
- [x] **i64::MIN 부정 오버플로 parity** — `-9223372036854775808`
  (리터럴이 u64 경유 i64::MIN 래핑 + 단항 부정)가 인터프리터에서
  `-i` unchecked라 디버그 패닉, LLVM은 `sub i64 0` unchecked 랩,
  VM만 "integer overflow" 오류였던 3-way divergence 해소 —
  tree는 checked_neg, LLVM은 `co:isub(0,v)`(uses_rt 게이트 포함)
  checked 경로로 통일, 3백엔드 모두 "integer overflow" 명시 오류.
  참고: 양의 9223372036854775808 리터럴 자체는 u64→i64 랩 의미론으로
  3백엔드 일관(MIN 값). 회귀 테스트 int_min_negation_is_error_not_panic.
- [x] **진리값(truthiness) 3백엔드 통일** — if/!/&&/|| 판정이 백엔드마다
  달랐던 것을 인터프리터 `is_truthy` 규약으로 통일: (1) LLVM `to_i1`이
  Ptr을 non-null만 검사해 `""`가 truthy였고, Value(박스)를 coerce→i64로
  환원해 `![]`가 "cannot unbox" 오류였음 → 신규 런타임 `co:truthy`
  (태그별 판정, Option/Result는 Some/Ok 페이로드 재귀·None/Err 특수,
  빈 문자열 첫 바이트 검사, list/map/tuple 길이) + Ptr 첫 바이트
  검사로 교체 — `if`/`while`/`!`/`&&`/`||` 전 경로 커버. (2) VM
  `truthy`가 Option/Result/Range를 전부 true로 처리하던 것을 수정 —
  EnumVariant은 Some/Ok 페이로드 재귀·None→false, bare `None`은
  0-인자 EnumCtor로 평가되므로 별도 arm 추가, Range는 원소 존재 여부.
  검증: truthiness_parity_across_backends 회귀 테스트(tree=VM=LLVM
  줄 단위 일치) + workspace 71그룹 통과.
  후속: **Range truthiness 잔여 근사 해소** — LLVM co:truthy가 tag9를
  항상 true로 처리하던 것을 페이로드 {cur,end,flags} 원소 존재
  판정으로 수정(inclusive: cur<=end, 배타: cur<end). 인터프리터도
  exhausted 생성 규칙이 `s==e && !inclusive`라 `5..1`·`5..=1` 역방향이
  truthy로 VM과 발산하던 것을 `s>=e`/`s>e` 소진 규칙으로 정정 —
  3백엔드 "원소 ≥1개면 truthy"로 완전 통일. range_truthiness_
  parity_across_backends 회귀 테스트 추가.
- [x] **박스 값 깊은 동등성 LLVM 지원** — `[1,2]==[1,2]`, `{"a":1}==…`,
  `Some(1)==Some(1)` 등이 "cannot unbox non-scalar"로 실패하던 것을
  수정: 이항 연산 정규화가 양쪽 VTy::Value를 무조건 I64로 강제 언박스
  하던 것을 Eq/Ne 한정으로 우회하고, emit_comparison에 Value/Value
  분기를 추가해 기존 `co:value_eq`(태그별 깊은 동등성 — 컬렉션 재귀,
  문자열 내용, enum 페이로드)를 호출. boxed_equality_parity_across_
  backends 회귀 테스트 추가, workspace 71그룹 통과.
  후속: **박스 값 순서 비교 parity** — `t[0] < t[1]`(튜플 원소),
  `l[0] < l[1]`(리스트 원소) 등 (Value,Value) 순서 비교가 I64 강제
  언박스로 "cannot unbox non-scalar" 실패하던 발산을 해소. 신규
  런타임 `co:val_order`가 태그별 동적 디스패치 — 수치 태그(0/1) 상호
  비교·문자열 strcmp·문자/불리언 aux 비교, NaN 전부 false,
  비교 불가 조합(컬렉션/enum/혼합 타입)은 co:raise로 인터프리터
  TypeMismatch와 동일 메시지+catchable 채널. (Value,Value) 정규화도
  비교 연산은 박스 유지로 변경(산술만 I64 언박스 잔여). 부수 수정:
  클로저 i64 핸들의 순서 비교가 icmp로 조용히 평가되던 것을 명시
  타입 오류로. boxed_value_ordered_comparison_parity 회귀.
- [x] **LLVM/WASM range display** — `println(5..10)`이 LLVM에서 빈 줄이
  나오던 것(tag9 미처리)을 수정: 네이티브/WASM print_value에 prange
  케이스 추가, 페이로드 {cur,end,flags}에서 "cur..end"/"cur..=end"
  형식으로 출력 — 인터프리터 display와 동일. range_display_parity
  회귀 테스트 추가. 잔여: 반복 후 cur가 진행된 range의 표시 차이는
  기존 "range 상태 의미론" 항목과 동일 한계.
- [x] **LLVM unit 값 프록시 + 혼합 수치 동등** — `let f = for ...{}`·
  꼬리 없는 블록 표현식이 i64 0("0" 출력)이던 것을 수정:
  `emit_value_block`에 `unit_as_value` 플래그 추가, HExpr::Block만
  빈 튜플 박스(태그7 len0 — display "()"·falsy·깊은 동등성 동일 관측
  의미론)로 반환. fn/클로저 본문·if/try 분기는 i64 리턴 채널 규약
  유지 — fn 경계를 넘는 unit이 "0"으로 표시되는 것은 값 채널
  재설계의 문서화된 한계로 잔존. 또한 `==`/`!=`에서 박스↔스칼라 혼합
  비교를 co:value_eq로 승격하고, value_eq에 Int↔Float 태그 혼합의
  f64 비교 경로 추가(인터프리터 values_equal 규약) — `[1]==[1.0]`,
  `xs[0]==1`(float 원소 vs int 리터럴) 등 중첩 포함 정확히 판정.
  unit_block_value_and_mixed_eq_parity 회귀 테스트, 71그룹 통과.
- [x] **꼬리 match 문 값 반환 parity** — `fn f() { match s {...} }`처럼
  블록 꼬리의 match "문"이 arm 값을 반환해야 하는데 인터프리터는
  Stmt::Match의 값을 버려 ()를, LLVM은 want_value=false로 버려 0을
  반환하던 발산 수정: (1) 인터프리터 eval_block이 Stmt::Match를
  Stmt::Expr처럼 last 값으로 수집(중간 위치는 이후 Expr가 덮어씀).
  (2) LLVM emit_value_block이 마지막 문장이 Match이고 block.expr이
  없으면 compile_match(want_value=true)로 arm 값을 생산 — fn 리턴
  채널(i64)과 표현식 블록 모두 정확한 값 전달. match_stmt_tail_value
  _parity 회귀 테스트, 71그룹 통과. 잔여: LLVM struct 리터럴의
  `p.x` 필드 접근은 "field access on a non-collection value" 명시
  오류 — 구조체 값 채널 한계(값 채널 재설계 항목과 동일 뿌리).
- [x] **LLVM 복합 대입 치명 버그 + 문자열 반복** — `n += 5`가 LLVM에서
  `n = 5`로 컴파일되던 근본 원인 수정: 파서가 AssignOp.op에 산술
  연산자(Add/Sub/...)를 넣는데 HIR lower가 AddAssign "변형"을
  매칭해 `_`→HBinOp::Assign으로 강등시켰음. lower를 산술 op→
  복합대입 HBinOp 매핑으로 교정 — `+=`/`-=`/`*=`/`/=`/`%=` 전부
  정상. 또한 `"x"*3`/`3*"y"` 문자열 반복을 3백엔드에 구현:
  VM binary_arith에 (Int,Str)/(Str,Int)→repeat 추가(음수는 명시
  오류 — 인터프리터의 usize 캐스트 패닉 경로 대체), LLVM은
  co:str_repeat 런타임 + emit_arith Ptr↔I64 Mul 분기. 박스된
  문자열(Value tag4)의 반복은 여전히 미지원(값 채널 한계).
  compound_assign_and_str_repeat_parity 회귀 테스트, 71그룹 통과.
- [x] **LLVM `+` 전체 의미론 (co:add_box)** — 인터프리터 add 규약을
  LLVM에 이식: String+other display 연결(왼쪽 문자열만 — `5+"x"`는
  명시 오류), Char+Char→2글자 문자열, List+List→원소 clone_slot
  연결, 박스 수치(Int/Float 혼합) checked 연산. emit_add 헬퍼가
  Ptr/Value 피연산자를 box_value로 승격해 co:add_box(RT_DISPLAY
  신규)로 디스패치 — compile_binary 일반 경로와 복합 대입(`xs += ys`,
  `s += 7`, `m[0] += 3`) 경로 모두 적용. Ptr+Ptr는 기존 str_concat
  빠른 경로 유지, I32+I32 char+char는 emit_arith 분기. 에러는
  co:rt.msg.addtype "cannot add values of these types" 명시 종료.
  함께 수정된 tree/VM parity: VM binary_add에 String+display/
  Char+Char/List+List 추가, 인터프리터 `"x"*-1`의 usize 캐스트
  패닉을 "repeat: negative count" 명시 오류로, 파서 `return !expr`가
  LNOT을 식 시작으로 인식하지 못해 unit 반환하던 버그(is_expr_start
  2곳에 OperatorId::LNOT 추가). add_semantics_parity_across_backends
  회귀 테스트, workspace 71그룹 통과.
- [x] **LLVM 문자열 for-in 유니코드 깨짐 수정** — `co:iter_collect`의
  strcase가 바이트 단위로 순회해 "hé"의 é(2바이트 UTF-8)가 두 개의
  깨진 char로 출력되던 버그. co:str_chars(코드포인트 수) +
  co:str_char_at(코드포인트 디코드) 재사용으로 교체 — 인덱싱과 동일
  디코딩 경로. len/인덱싱과 함께 3백엔드 완전 일치. 회귀 테스트
  string_iteration_unicode_parity 추가.
- [x] **`co build --backend llvm` 링크 실패 수정** — `link.exe`를
  이름으로만 호출해 Git Bash의 `/usr/bin/link.exe`(coreutils 하드링크
  도구)가 해석되던 환경에서 "linking failed"만 출력하고 stderr를
  버리던 버그. `find_msvc_link()` 신규 — vswhere로 최신 VC Tools
  설치를 조회해 실제 MSVC link.exe 경로 + MSVC lib/Windows SDK
  (ucrt/um) LIBPATH를 수집, `/LIBPATH:` 인자로 전달. 실패 시
  stdout/stderr를 오류 메시지에 포함. 네이티브 바이너리 생성→실행
  검증(fib(10)=55). 회귀 테스트
  build_llvm_produces_working_native_binary. 잔여: C 백엔드
  (`--backend c`, 기본값)는 i64 전용 프로토타입 — For/Match/Try/
  AssignOp/컬렉션 미지원으로 명시 오류("use --backend llvm") 반환,
  llvm 백엔드가 전체 경로를 커버.
- [x] **`co test` throw 값 오표기 수정** — 테스트 함수의 `throw "boom"`이
  "uncaught control flow (break/continue/return escaped its context)"로
  보고되던 버그. `Interpreter::call_entry`가 eval_expr 결과의
  ControlFlow::Return만 회수하고 Throw는 그대로 반환 — eval 경계의
  ThrownError 변환과 동일하게 `ControlFlow::Throw(v)` →
  `ThrownError(v.display_in(symbols))` 매핑 추가. 이제 실패 테스트가
  실제 throw 값("uncaught thrown value: kaput"/"42")을 표시.
  test_runner_reports_thrown_value 회귀 테스트 추가.
- [x] **LLVM `str(range)` "?" 출력 수정** — `co:disp_into`의 태그
  디스패치에 tag9가 없어 `str(1..5)`/`"r=" + str(2..4)`/컬렉션 내
  range가 "?"로 표시되던 버그. print_value의 prange와 동일하게
  페이로드 {cur,end,flags}에서 "cur..end"/"cur..=end"를 itoa+sb_add로
  조립하는 rangev 분기 추가 — println(range)와 str(range) 형식 통일.
  str_of_range_parity_across_backends 회귀 테스트 추가.
- [x] **VM or-pattern 항상 불일치 + 튜플 패턴 타입 게이트 부재** —
  스윕에서 발견한 2건: (1) `1 | 2` or-pattern이 VM에서 어떤 값에도
  매칭되지 않음 — compile_pattern의 Pat::Or가 각 패턴 실패 점프를
  "다음 패턴 시작"이 아니라 루프 후 전체 실패(false 저장) 블록으로
  패치해 첫 패턴 실패 시 즉시 Or 실패. 실패 점프를 다음 반복 시작
  위치로 패치하도록 재작성 + 마지막 패턴의 잔여 bool Pop 정리.
  (2) Pat::Tuple이 len==n만 검사해 `[1,2]` 리스트가 `(a,b)` 패턴에
  오매칭 — 인터프리터는 Value::Tuple만 매칭. Op::IsTuple(58) 신규
  opcode 추가(직렬화/chunk inst_size/VM 디스패치), Pat::Tuple 선두에
  타입 게이트 emit. 매치 패턴 전 형태(or/guard/리터럴/튜플/와일드)
  3백엔드 완전 일치 확인. or_pattern_and_tuple_gate_parity 회귀
  테스트 추가.
- [x] **LLVM 맵 char 키 + 유니코드 비교 + 비정수 인덱스 키** — 스윕에서
  발견한 3건 수정: (1) `m['c']`가 코드포인트(99)를 키로 써 "c"와
  불일치 → compile_index_key의 VTy::I32(char)를 box_char→key_bytes
  (UTF-8) 경로로, co:key_bytes ischar도 i8 절단 대신 co:char_utf8로
  교체해 비ASCII char 키('é')도 정확. (2) co:strcmp의 i8 signed 뺄셈이
  0x80+ UTF-8 바이트를 음수로 해석해 `"日本" < "日本語"`가 false로
  뒤집힘 → zext unsigned 비교로 교정. (3) `xs["k"]`가 keybytes를
  무시하고 intidx=0을 읽어 첫 원소를 조용히 반환하던 divergence →
  co:index_slot/index_slot_insert의 seq 경로에 keybytes!=null 검사
  추가, "index key must be an integer" 명시 오류로 3백엔드 통일.
  잔여 기록: `xs['a']`(리스트 char 인덱스)는 인터프리터가 to_int으로
  코드포인트 인덱싱(97) — 재검증 결과 LLVM도 동일하게 97/98을 반환해
  3백엔드 parity 확인(이전 "LLVM 명시 오류" 메모는 stale, 후속
  keybytes 경로 수정으로 해소됨).
  map_char_keys_unicode_compare_and_bad_index_key_parity 회귀 테스트.
- [x] **파서 에러 삼킴 버그** — `{` 표현식의 맵/블록 판별 재시도가
  실패 시 `drain_errors()`로 스트림의 **전체** 누적 진단을 삭제 →
  앞선 진짜 파스 오류(예: `x if` 잘못된 매치 가드)가 사라지고
  "no main function found" 같은 무관한 오류로 번짐. TokenStream에
  `error_mark`/`truncate_errors` 추가해 시도 중에 생긴 진단만 폐기.
  이제 잘못된 문법은 항상 "parse error"로 보고됨(가드 Syntax는
  `when` 키워드 사용). parse_errors_are_not_swallowed_by_map_literal
  _probe 회귀 테스트.
- [x] **LLVM 섀도잉/블록 스코프 parity** — `{ let x = 2 }`가 외부 x를
  덮어쓰던 근본 원인 2건 수정: (1) HStmt::Let이 기존 바인딩의 alloca를
  재사용해 섀도잉이 대입으로 컴파일됨 → let은 항상 새 alloca+슬롯
  삽입으로 교정(Assign만 기존 슬롯 재사용). (2) emit_block/
  emit_value_block이 스코프 스냅샷 없이 블록을 컴파일해 if/for/
  중첩 블록의 바인딩이 함수 끝까지 누수 → 진입 시 스냅샷·종료 시
  복원 추가. for 순회 변수도 루프 종료 후 해제(emit_for/
  emit_for_collect). probe21(섀도잉·if·for·map·while·재귀 혼합)이
  3백엔드 완전 일치. let_shadowing_and_block_scope_parity 회귀
  테스트 추가.
- [x] **MIR `for`/`for-in` 지원 완료** — `Terminator::IterNext`
  프리미티브 추가(iter Operand, elem Place, has_next/done 블록).
  HIR `HStmt::For` lowering이 이터러블을 지역에 고정(Move 피연산자는
  Copy 강등 — 인터프리터 iter_to_vec 스냅샷 의미론상 원본 바인딩
  생존)하고 loop_bb 종결자로 IterNext를 방출, body_bb가 루프 본문,
  continue→loop_bb/break→exit_bb. 소비자 전부 갱신: co-borrow
  moves.rs(elem을 Call destination처럼 Owned 처리), co-mir
  ssa.rs/drop_glue.rs. `co mir`/`co lint`가 컬렉션 for-in(리스트/
  맵/문자열/중첩, break/continue 포함)을 정상 처리 — 이전엔
  "statement lowering is not implemented for for" 오류였고 lint의
  borrow 분석도 for-in 프로그램에서 실패했음. 참고: MIR은 여전히
  분석 전용(코드젠 소비자 없음) — IterNext는 실제 반복자 상태를
  모델링하지 않는 표현 프리미티브. mir_lowers_collection_for_in
  회귀.
- [x] **LLVM 네이티브 GC/메모리 회수** — 완료: 보수적 non-moving
  mark-sweep(docs/gc-design.md 권장안 구현). `co:alloc`이 1MB 청크
  범프 할레이터 + 16B 객체 헤더(nal/flags) 위에서 동작하고, 누적
  할당이 `co:gc.threshold`(초기 16MB, 수집 후 2×live로 재조정)를
  넘으면 `co:gc_collect`가 스톱-더-월드 수집한다. 루트는 (a) 스택
  전수 스캔([collect_sp, stack_hi) — @main이 llvm.stacksave로 상한
  기록), (b) co:gc.regs GP 16개(x86_64 인라인 asm, ATT 단일-%
  문법으로 COFF/ELF 양방언 통과), (c) co:gc.user_roots 배열
  (emitter가 mutable/shadow/예외/태스크/클로저 전역 슬롯 주소 나열).
  트레이서는 완전 보수적 — 전 객체 페이로드를 8B 워드로 스캔하고
  청크별 4KB 페이지 디렉터리(co:gc_build_pages)로 O(1) 블록 조회 +
  희소 전진 워크. 스윕은 미마크 블록을 프리리스트로 반환(16B 미만
  블록은 과소 블록으로 유지), 산 객체 0인 비현재 청크는 통째로
  free(). wasm은 스택 접근 불가로 GC 비활성(threshold=i64::MAX),
  비x86_64 네이티브도 동일하게 비활성. 검증: gcmin/gcstress/gcdeep
  스크립트가 interp·VM·LLVM·네이티브 exe 전부 parity, cli 234 +
  co-llvm 13 테스트 통과. 잔여 한계: 보수적 스캔 특성상 false
  positive는 과잉 유지(누수)로 수렴 — 크래시 아님. XMM 레지스터도
  루트 포함(후속 보강): co:gc.regs를 [16 x i64]→[48 x i64](384B)로
  확장해 GP 16개(0..128) 뒤에 xmm0-15를 movdqu로 저장(128..384),
  스캔 범위도 384B로 확장 — 더블 비트 패턴이 포인터 후보로 스캔돼
  false positive 가능하나 보수적 GC 특성상 과잉 유지로만 수렴.
- [x] **LLVM/WASM 빌트인 parity** — 완료: len, abs, min, max, bool,
  range(리스트 의미론), sqrt, pow, push, pop, append, get(리스트/맵/
  문자열+UTF-8 char_at), contains(리스트/문자열/맵, co:value_eq 깊은
  비교 — 맵 원소는 포인터 동일성 한계), reverse(리스트/문자열 UTF-8),
  char 출력 UTF-8 인코딩, 네이티브 float %.17g, split(두 패스 비겹침),
  sort(삽입 정렬, int/num/str/char 모드, 혼합 명시 오류, 원본 불변,
  선택 비교자 — 숫자 반환 부호, 안정 정렬),
  int/float/char 변환(co:parse_i64/parse_f64 순수 IR 파서 — f64는
  누적 근사라 ulp 차이 가능, fptosi 클램프, 서러게이트 검증),
  len 문자열 경로를 str_chars로 교정(문자 수 parity).
  잔여: map/filter/reduce 상위함수(콜백 루프 코드젠 필요 —
  emit_closure_call/emit_indirect_call 인프라는 존재).
  str/join 완료: co:display_str 재귀 display 엔진 + co:sb_*
  문자열 빌더, enum Option/Result 접두사 생략, 튜플 후행 ","/맵 ": "
  형식, 네이티브 float 최단 왕복 표현(_gcvt 1→17g+strtod, 상기
  항목 참조) — print_value 네이티브/wasm의 튜플·맵 표시도 함께
  교정. wasm float는 [1e-17, 9e18] 내 수동 dtoa, 극단값은 호스트
  `__fmt_f64`(지수→위치 전개) — tree와 바이트 parity 회귀.
  map/filter/reduce 완료: emit_builtin_hof — 클로저 객체 fn ptr을
  루프에서 간접 호출. i64 채널 제한: 스칼라(Int) 파라미터·반환만
  지원(문자열/컬렉션 원소는 unbox_i64 명시 오류). filter는 콜백
  결과를 i64 배열에 1회 저장 후 2패스로 채움(부수효과 1회 보장).
  → 빌트인 parity 26종 전부 완료. 잔여 한계: 비스칼라 콜백.
  에러 경로/arity 검증 완료(회귀 테스트 builtin_error_paths_-
  are_explicit_across_backends): 잘못된 인자 타입·인자 개수·
  혼합 sort·미정의 함수 모두 백엔드별 명시 오류(메시지 문구는
  상이하나 전부 실패 — 크래시/쓰레기 출력 없음). 캡처 클로저를
  map/reduce 콜백으로 사용 가능(4백엔드, 회귀 테스트
  captured_closures_in_hof_across_backends). 참고: parse_i64/
  parse_f64는 언어 빌트인이 아니라 LLVM 내부 IR 심볼 — 전 백엔드
  "undefined"로 일관 거부됨.
  후속: **문자열→수치 파싱 parity** — 네이티브 co:parse_f64를
  손수 파서(mantissa×10^k 근사)에서 strtod+endptr 검증으로 재작성:
  inf/infinity/nan(대소문자 무시), subnormal, 1e±308/999 오버플로,
  17자리+ 정확 반올림까지 Rust str::parse::<f64>와 완전 일치.
  strtod가 넓게 수용하는 16진 "0x.."·"nan(seq)"는 프리픽스 검사로
  거부. co:parse_i64는 자릿수 누적 시 부호별 한계(±i64::MAX/2^63)
  초과 검출 추가 — 기존 랩어라운드가 int()/to_int() 호출자로 새던
  것을 실패 처리해 f64 폴백 포화 경로와 일치("99999999999999999999"
  →i64::MAX, "-9223372036854775808"→i64::MIN 유지). RT_CORE를
  parse_f64 앞뒤로 분할해 PARSE_F64_NATIVE(strtod)/PARSE_F64_WASM
  (구 손수 파서 — wasm은 libc 부재)을 runtime_text가 선택 —
  wasm float 파싱의 근사·inf/nan 미지원은 문서화된 잔여로 유지.
  string_to_number_parsing_parity 회귀 테스트 추가(정상 21케이스
  3백엔드 동일 + 거부 6케이스 전부 실패).

- [x] struct/enum 타입 주석 파라미터 LLVM 전달 — co-hir lower_type이
  Named/Generic을 TypeTable::named로 intern(ERROR_TY 붕괴 제거).
  `fn f(s: Shape)` enum/struct 인자 정상 전달·match 동작.
  잔여 한계: 무주석 파라미터는 ERROR→I64 채널 유지(클로저 i64 핸들과
  충돌 방지) — 비스칼라 값을 무주석 파라미터로 받으면 명시 오류.
  근본 해결은 값 채널 재설계(태그 보존 i64 채널) 필요.
- [x] enum 타입 **파라미터** match → Unit "버그" 조사 완료 — 실제로는
  match/if가 문장 위치에서 Unit을 반환하는 언어 의미론. `-> Int`
  주석과 Unit 반환의 불일치는 타입 오류 코드에 대한 관용 차이
  (interp/vm `()`, LLVM `0`). 타입 체커 강화 영역.
- [x] `co check` enum 미인식 버그 3건 수정:
  co-semantic — enum 변형명을 바인딩으로 등록(match 패턴
  TupleStruct path의 "undefined variable" 오탐 해소);
  co-typecheck — `Type::Variant`가 Expr::Field로 파싱되는 것을
  인식해 타입명+변형 → enum 타입 반환, 변형 생성자 Call 처리;
  match 패턴 바인딩이 locals에 누수해 `let r = match{..r..}`가
  duplicate binding 오탐 → match 전후 locals 저장/복원.
- [x] 맵 리터럴 순회 순서 비결정성 — 인터프리터 `Value::Map`을
  IndexMap(삽입 순서)으로 전환해 VM(Vec pairs)/LLVM(%co.map
  entries)과 순회 순서 통일. 부수 수정: VM for-in이 맵에서
  MissingKey로 죽던 것을 `Op::IterGet`(for 전용 인덱스 — 맵은
  삽입 순서 (k,v) 튜플 열거, 명시적 m[0]은 기존 키 오류 유지)로
  해결. VM display_value 패리티 3건 수정: 맵 키/리스트 문자열
  따옴표 제거, float 최단 왕복(2.0→"2"), 1-원소 튜플 `(1,)`.
  회귀 테스트 map_iteration_order_is_deterministic_across_backends,
  vm_display_matches_interpreter_format.

## 장기/설계 과제

- [x] **네이티브 성능** — 프로파일링 결과 LLVM 백엔드가 인터프리터/
  VM 대비 실질적으로 빠름: 수치 루프(300만 회) 6.9s → 98ms(~70x,
  lli JIT 포함), 리스트 인덱싱 루프 822ms → 139ms(~6x). 추가
  최적화 여지는 있으나 핫 패스는 이미 유효.
- [x] **async `select`** — `select([t1, ...])` 빌트인: 먼저 완료된
  태스크의 인덱스를 반환(결과는 `await ts[i]`). 비어있는 리스트·
  비태스크 원소는 명시 오류, 완료 태스크의 에러는 전파.
  4백엔드 구현: 인터프리터 `schedule_until_any`, VM 동일 스케줄러,
  LLVM `co:sel_check`/`co:sel_scan`/`co:select` IR + 디스패치,
  WASM은 동일 생성 런타임 공유. LLVM `co:drain`은 태스크 에러를
  exc 채널로 전파(에러 태스크 drain 시 비정상 종료 — 인터프리터
  drain_tasks의 first_err와 동일). **드레인 오보 수정**: 초기
  구현은 태스크 리스트를 재스캔해 await로 이미 소비된 에러까지
  재보고했음 — `co:pass`가 스텝 직후 태스크 에러만 `co:drain_err`에
  기록하는 방식으로 교정(인터프리터가 완료 태스크를 폴링하지 않는
  의미론과 정확히 일치). 인터프리터 drain도 throw된 값을
  ControlFlow 문자열 대신 실제 값으로 보고하도록 수정
  (bytecode VM과 parity).
- [x] **`co run --backend` 이름 검증** — "vm"/"interp" 등 미지원
  이름이 조용히 tree 인터프리터로 폴백하던 버그 수정: 별칭
  (tree/interp→tree, vm/bytecode→bytecode, llvm/native→llvm)만
  허용하고 나머지는 명시 오류. 이로 인해 "vm"으로 실행되던 줄
  알았던 parity 테스트들이 실제 bytecode VM을 처음으로 검증하게
  됐고, 가려져 있던 VM 버그 8건을 발견·수정:
  - `push_call_frame_owned` resize 공식 오류 — `reserved > args.len`일 때
    `base+reserved-args.len`으로 truncate해 마지막 인자를 삭제
    (async 세그먼트 재개 시 로컬 슬롯이 operand 스택과 겹쳐
    `<builtin println>` 같은 쓰레기 값/BadSlot 오류). `base+reserved`로 교정.
  - `truthy`가 Bool(false)/Nil만 falsy로 판정 — 인터프리터
    is_truthy와 동일 규약(0, 0.0, 빈 문자열/컬렉션/구조체도 falsy)으로
    재작성(heap 인자 추가, `if 0`/`bool(0)` parity).
  - `reverse`가 원본을 제자리 변형 + 문자열 미지원 → 새 컬렉션
    반환·문자열 UTF-8 지원으로 교정.
  - `sort`가 원본 변형·int/float 혼합 거부·char 미지원 →
    인터프리터 sort_values_impl과 동일(혼합 수치 f64 키 정렬,
    타입 보존, 새 리스트 반환).
  - `reduce` 2인자(첫 원소 init)만 지원 → 인터프리터/LLVM과 동일한
    3인자 `reduce(list, fn, init)`로 교정(빈 리스트→init).
  - `get` 빌트인 부재 → Builtin::Get(31) 추가(리스트/문자열/맵,
    맵은 display 문자열 키 비교로 인터프리터 parity).
  - `int("3.9")` 파싱 실패 → i64 실패 시 f64 파싱 후 절하.
  - `float(bool)` 미지원, `char` 빌트인 부재 → 추가.
  - `spawn(f, args...)` 가변 인자 거부 → 수정.
  - 컴파일러가 로컬/업value보다 빌트인을 우선 해석해 `get` 같은
    이름의 파라미터가 get() 호출을 가로채던 것 → 로컬 우선으로 교정.
  - 데드락 리포트 태스크명이 `closure#N` → 함수명 해석.
- [x] **VM 중첩 exec_until 언와인드 버그** — try 안에서 던져진
  예외(throw/런타임 오류)가 일반 fn 호출·HOF 콜백 등 중첩
  exec_until을 관통해 catch로 라우팅된 뒤, 중첩 루프가 프레임
  소진 상태로 계속 스텝해 종료 시 "no active frame" 오류로
  실패하던 버그. `route_error`/`route_throw`가 핸들러 프레임
  인덱스를 `unwind_to`에 기록하고, `exec_until`이
  `frames.len() <= depth`(callee 프레임 소실) 감지 시 조기 반환,
  `exec_call_frame`이 `unwind_to < depth`이면 `VmError::Unwind`
  센티널을 반환해 route_error가 삼키고 핸들러 프레임을 외부
  루프가 이어서 구동. HOF 콜백 throw 시 map이 나머지 원소를
  계속 처리하던 문제도 함께 해소(Err 전파). callee 내부의
  자체 try/catch(unwind_to >= depth)는 정상 반환으로 구분.
  vm_unwind_through_nested_calls_parity 회귀(3백엔드).
- [x] **wasm `co:print_int` off-by-one** — `slen = 20 - startidx`가
  buf[20] 미초기화 바이트를 출력에 포함(리스트 표시 시 숫자 뒤 NUL
  바이트). `19 - startidx`로 교정 — `[11, 12, 13]` 정상 출력.
- [x] **wasm `env.fmod` 임포트 미공급** — f64 `%`는 wasm 명령어가
  없어 LLVM이 `env.fmod` libcall을 임포트로 남기는데 생성된 Node
  러너/브라우저 데모가 `wasi_snapshot_preview1.fd_write`만 공급해
  `2.5 % 2` 사용 프로그램이 인스턴스화 단계에서 실패. shim에
  `fmod(a,b)=a%b`(fmod와 동일 truncated 의미론) 추가해 두 런처
  모두 `env:{fmod}` 공급. 회귀 테스트
  `wasm_runner_supplies_fmod_and_matches_tree`(select/await/유니코드/
  중첩 인덱싱 포함 tree 줄 단위 비교).
- [x] **`co build --backend` 이름 검증** — 미지원 이름이 조용히 C
  백엔드로 폴백하던 것을 `c`/`llvm`/`wasm`만 허용하고 나머지 명시
  오류로 교정(run --backend와 동일 정책).
- [x] **VM 변형 메서드 parity** — `xs.push/append/pop`, `m.insert/remove`
  가 인터프리터 try_mutating_method 규약(제자리 변형, push/insert→Unit,
  pop→값, remove→값 또는 Unit)으로 동작. 기존엔 push가 새 리스트를
  반환해 `xs.push(9)`가 무효였고 pop/insert/remove는 미지원 오류.
  회귀 테스트 `mutating_methods_match_interpreter_across_backends`.
  **값 의미론 parity 달성**: `clone_value`(재귀 깊은 복사)를 도입해
  StoreLocal/DefineGlobal/SetIndex/MakeStruct/리터럴 생성/호출 인자/
  반환값/메서드 인자 경계에서 컬렉션을 독립 복사 — `let b = a` 후
  `a[0]=9`가 b에 새지 않고, `xs[0].push(1)` 같은 비-Path 수신자는
  신규 `Op::Clone`으로 rvalue 사본을 변형해 원본 불변(인터프리터의
  "Path 수신자만 변형 메서드 적용" 규약과 동일). 클로저/업value/태스크/
  문자열은 의도적 별칭 유지. 회귀 테스트
  `value_semantics_match_interpreter_across_backends`.
  unit 표시도 통일: VM `Nil`의 display를 `()`로, debug_kind를
  `"unit"`으로 변경(인터프리터 `Value::Unit`과 동일 개념 — `nil`
  리터럴은 언어에 없음). IndexOutOfBounds 메시지도 인터프리터 형식
  (`index {i}, size {n}`)으로 통일. **최적화**: 새로 할당된 값
  (리터럴/생성자/호출 결과/연결)을 받는 `let`은 `Op::StoreLocalOwned`/
  `Op::DefineGlobalOwned`로 방어적 깊은 복사를 생략(별칭 불가능이
  컴파일러에서 증명된 경우만). 참조식(`first()` 메서드, `await`,
  `let b = a`, 필드/인덱스)은 기존 복사 경로 유지 — 회귀 테스트
  `owned_binding_stores_preserve_value_semantics`,
  `repeated_await_returns_independent_results`.
- [x] **range 인덱싱 의미론 통일** — `r[i]`를 위치 인덱싱(시작+i)으로
  3백엔드 통일: 인터프리터는 인덱스를 무시하고 커서만 반환하던 스텁을
  VM 의미론(count=end-start+inclusive, 0<=i<count, 음수 거부)으로
  교체, LLVM은 `co:index_load`에 태그9 경로 추가(페이로드
  {cur,end,flags}에서 범위 계산·oob 검사·co:box_i64). 후속으로
  `len(range)` divergence도 해소: VM for-in이 `len()` 빌트인 호출로
  순회 길이를 얻던 것을 전용 `Op::IterLen`(length_of, Range 허용)으로
  분리하고 `Builtin::Len`은 Range를 명시 거부 — 3백엔드 모두
  `len(range)` 오류. 또한 `range(a,b)` 빌트인 divergence 수정:
  VM이 Value::Range를 반환하던 것을 인터프리터/LLVM과 같은
  `[a..b)` 리스트 반환으로 통일(to_int 변환 Int/Float/Char/Bool,
  arity 2 고정). range_indexing_parity_across_backends 회귀 테스트.
- [x] **co-llvm lib.rs 모듈 분리** — 9,565줄 단일 파일을 8개 모듈로
  분할: `types`(VTy/IrValue/블록·슬롯·클로저 타입), `runtime`(IR
  텍스트 상수 9종+runtime_text), `emitter`(Emitter+전체 impl,
  ~4,300줄), `api`(emit_program*), `native`(NativeFn), `util`
  (이스케이프/포맷/클로저 타입), `target`(기존), `tests`.
  모듈별 한국어 문서 + emitter 내부 구조 맵 주석 추가.
- [x] **LLVM 문자열 인덱싱 + 유니코드 char 출력** — `s[i]`가
  "indexing a non-collection value"로 거부되던 것을 `co:str_char_at`
  경로로 지원(UTF-8 코드포인트·음수 인덱스, 결과 i32 언박스).
  char 출력 3중 수정: 네이티브 print_value pchar의 i8 절단을
  `co:char_utf8`로, emit_native의 I32 `%c` printf를 UTF-8 인코딩으로,
  WASM I32의 1바이트 fd_write를 box_char+print_value로 —
  `println('é')`/`s[1]`이 3백엔드+WASM에서 동일 출력.
  회귀 테스트 `native_backend_string_index_and_unicode_char_print`.
  후속: `co:index_load`가 태그4 문자열을 `co:str_char_at`으로 라우팅해
  컬렉션 내부 문자열 인덱싱(`l[0][0]`, `m["k"][1]`)도 지원 —
  비정수 키는 명시 오류, index_store는 여전히 태그4를 거부(문자열
  원소 대입은 인터프리터도 미지원).
- [x] **비교/문자열 연산 parity** — 스윕에서 발견한 4건 수정:
  LLVM `emit_comparison`에 (Ptr,Ptr)→`co:strcmp` 부호 비교 추가
  (문자열 ==/!=/</>/<=/>= 지원), VM `binary_compare`에 (Char,Char)
  코드포인트 순서 비교 추가, LLVM `emit_arith`에 Ptr+Ptr→
  `co:str_concat`(RT_CORE 신규, UTF-8 바이트 concat) 추가,
  인터프리터 `rem`에 Int↔Float 혼합 fmod 암 추가 —
  `"abc"<"abd"`, `'a'<'b'`, `"a"+"b"`, `2.5%2` 전부 3백엔드+WASM 일치.
  회귀 테스트 `comparison_and_string_concat_parity_across_backends`.
  잔여: 박스된 문자열(Value tag4)과 Ptr의 혼합 `+`/비교는 미지원.
- [x] **LLVM assert 실패 catchable parity** — `try { assert(false) }
  catch e`가 interp/VM에서는 catch 가능("assertion failed: false"
  문자열 예외)인데 LLVM은 co:die 직행으로 catch 불가였던 발산.
  emit_builtin_assert의 bad 경로를 throw와 동일 채널로 변경 —
  co:str_concat 메시지 → co:box_str 박스 → co:exc_value 저장 →
  try_handlers/bail 점프. 미포획 시에도 동일 메시지로 exit 1.
  잔여: 인덱스 OOB/타입 불일치 등 나머지 co:die 런타임 오류는
  이후 "런타임 오류 catchable" 항목에서 전면 해소됨.
  llvm_assert_failure_is_catchable_parity 회귀.
- [x] **LLVM 런타임 오류 catchable (대형 항목 해소)** —
  `try { 100/0 } catch e` 등 런타임 오류가 LLVM에서 co:die 직행으로
  catch 불가였던 발산을 전면 해소. (1) `co:raise(ptr msg)` 런타임
  신규 — `@co:exc_armed`(try 사용 프로그램에만 1) 게이트로 armed=1이면
  메시지를 co:box_str 박스로 `@co:exc_value`에 저장(첫 오류 우선,
  연쇄 raise가 덮어쓰지 않음) 후 반환, armed=0이면 기존 co:die
  폴백 — try 없는 프로그램은 완전 무회귀. (2) runtime.rs의
  사용자 대면 co:die 75지점을 co:raise로 전환(RT_CORE/RT_DISPLAY
  전부 — OOB/타입/divzero/unbox/unwrap/conv 등), err 블록의
  `unreachable`을 함수 반환 타입별 `ret <zero>`로 교체. ptr 반환은
  `@co.dummy_val`(RT_TYPES의 정적 %co.value zeroinitializer,
  tag0=Int 0) — raise 후 언박스/연산이 크래시하지 않고 문장 경계
  검사가 포착. (3) emitter: emit_block/emit_value_block의 문장마다
  + compile_call 인자마다 emit_exc_check — `println(1/0)`도 인자
  평가 시점에 포착돼 호출 미실행(interp와 동일). (4) 인라인 emit
  사이트 10곳(notfn/hasmap/firstlast/hof×3/redempty/enumty)은
  `emit_raise_divert`(raise 반환=exc 세팅 보장 → 무조건 핸들러/bail
  분기)로 전환. (5) co:init_globals는 전역별 exc 검사로 초기화 오류를
  fatal 유지(catch 불가 의미론 보존). (6) co:die에 fflush 추가 —
  puts 메시지가 버퍼된 printf 출력을 앞지르던 순서 버그 완화.
  검증: divzero/OOB/unwrap/assert/hasmap/hof/reduce/enumty/중첩
  함수·HOF 콜백·match arm·catch 리터럴 패턴·async task 내부 오류·
  catch의 리스트 바인딩 전부 3백엔드 parity. 잔여: ① catch e의
  메시지 텍스트 미세 차이(VM "arithmetic error:" 접두, LLVM OOB는
  상세 인덱스 없음 — 문서화 부류) ② 동일 문장 내 raise 이후의
  부수효과(예: `f(1/0, side_effect())`의 평가 순서 잔여) ③
  ASYNC_RT 내부 die(cancel/is_done/select/deadlock)는 미전환
  ④ 비정상 종료 출력 순서(puts vs printf 버퍼)는 완화만 됨.
  llvm_runtime_errors_catchable_parity +
  llvm_uncaught_runtime_error_still_fatal 회귀.
  후속: 비철저 match default 분기도 동일 누락이었음 —
  compile_match의 default_l이 co:die 직행이라
  `try { match 99 {1=>..,2=>..} } catch e`가 LLVM만 비포획
  이탈하던 것을 co:raise+emit_raise_divert로 전환(미포획 시
  fatal 유지, 값 컨텍스트·클로저 내부 try에서도 핸들러 해석
  정상). non_exhaustive_match_is_catchable 회귀.
- [x] **LLVM 컴파일타임 타입 오류 vs 런타임 catchable 오류** —
  해소: emit_arith/emit_bitwise/emit_comparison/compile_unary의
  피연산자 타입 불일치를 emit_type_error(co:raise+divert)로 전환,
  WrongArity 28사이트도 emit_arity_error/callsite early-return으로
  catchable화 — `try { 1 + "a" } catch e` 등이 3백엔드 모두 포획.
  스칼라 정적 타입 설계의 잔여 한계: 박스 값 채널 재설계 없이
  정적 타입이 확정된 경로만 커버 — 런타임 태그 분기가 필요한
  동적 값은 기존 co:raise 런타임 경로가 담당.
- [x] **LLVM 내장 메서드 디스패치(부분)** — 해소: impl 미해석
  메서드 호출을 대응 빌트인으로 재작성 — len/first/last(get 재작성)/
  contains/reverse/sort/split/join/map/filter/reduce(HOF 공유
  hof_prologue). mutating 메서드 push/append(다중 인자 체인)/
  pop(co:list_pop+신규 co:list_take)/insert(신규 co:map_insert —
  깊은 복제+__struct__ 마커 거부)는 Var 수신자 슬롯 재저장으로
  인터프리터 env.assign과 동일 의미론. `xs.reduce(f)`는 init 없는
  폴드라 전용 emit_hof_reduce_fold(빈 리스트 "reduce of empty
  list"). 부수 수정: co:len이 맵 태그6에서 wrap 시점 스냅샷 f1이
  아닌 핸들의 live cnt를 읽도록 교정(m["k"]=v 후 len stale 버그).
  잔여: map keys/values/items/has/remove, Option/Result
  메서드(unwrap/map 등), enum get — 여전히 명시 오류.
  llvm_builtin_method_calls_parity 회귀.
- [x] **LLVM 문자열 메서드** — 해소: co:req_str(태그4 바이트 추출) +
  신규 런타임 co:str_case(ASCII 대소문자 — 비ASCII는 미변환, 문서화
  한계)/co:str_trim(ASCII 공백)/co:str_find_idx(문자 인덱스)/
  co:str_ends_with/co:str_sub(문자 슬라이스, oob 오류)/
  co:str_chars_list(UTF-8 디코드 문자 리스트)/co:str_to_int
  (정수 전용 파싱 — float 폴백 없음)/co:str_repeat(기존) +
  co:str_replace(비겹침 좌→우 치환, 빈 from은 문자 경계 삽입 —
  Rust 의미론). emit_string_method가 impl 미해석 문자열 메서드
  호출을 디스패치 — 문자열 인자는 interp display_in 규약대로
  co:display_str, 정수 인자는 co:to_int. find/to_int는 i64 반환,
  bool은 co:box_bool, 문자열은 box_str, chars는 wrap_list.
  llvm_string_methods_parity 회귀(13 출력 전 백엔드 일치).
- [x] **LLVM 맵/Option/Result 메서드** — 해소: 맵 keys/values
  (co:map_keys/values — __struct__ 마커 엔트리 건너뜀)/has(contains
  재사용)/get(co:get_soft — 미존재 키 unit, 비맵은 co:get 위임,
  문자열은 명시 오류)/remove(co:map_remove_box+map_removed_val —
  clone-on-write, 삽입 순서 보존 shift_remove). Option/Result
  비콜백 unwrap/unwrap_or/unwrap_err/is_some/is_none/is_ok/is_err
  (co:enum_var_is 변형명 strcmp + enum_field0 페이로드 추출 +
  any_unwrap 계열 — None/Err/Ok 오류는 명시 die). llvm_map_and_
  enum_methods_parity 회귀.
  잔여 없음: map items는 interp/VM/LLVM/C 모두 구현(회귀 스윕에서 확인).
  후속: enum get(변형 필드 인덱스 — get_soft 태그10 분기)과
  Option.or(co:opt_or — 타입명 "Option" 검사 포함) 해소.
  후속2: **Option/Result 콜백 메서드 해소** — emit_enum_hof가
  co:enum_variant(1=Some/2=None/3=Ok/4=Err)로 변형 판별 후
  map(→같은 변형 재포장, emit_wrap_enum 동적 enum 생성)/
  and_then(→f(x) 결과 그대로 전파)/filter(Some만, pred엔 옵션
  전체 전달 — interp 동일)/map_err(Err→Err(f(e))) 구현.
  emit_enum_or_list_hof가 수신자 태그10으로 enum/list HOF를
  동적 분기(alloca ptr 슬롯 병합). and_then/map_err는 enum
  전용 이름 추가. 비enum/교차 호출은 co:die(enumty) 명시 오류.
  llvm_enum_callback_methods_parity 회귀(15 출력 3백엔드 일치).
  잔여 미세 차이: 리스트에 and_then/map_err 호출 시 interp는
  "unknown method", LLVM은 "not an enum value" — 둘 다 명시 오류.
- [x] **LLVM impl 메서드 반환 타입 추적** — 해소: `let q = p.scale(2)`
  /`let s = mk()`처럼 호출 결과를 받는 바인딩의 구조체 타입을 추적해
  q/s의 메서드 호출도 impl을 이름으로 해석. fn_ret_ty 테이블
  (사용자 fn+impl 메서드의 선언 반환 TypeId) + type_name_sym
  (의사 TypeId 900_000+sym 직접 환산, TypeTable named TypeId는
  types_table로 이름→심볼 조회) + expr_type_name_sym(StructLiteral/
  Var/Call/Method 재귀 추론)으로 구성. emit_program_for_types
  신규 진입점으로 pipeline.types를 전달(emit_program_for는
  types=None으로 기존 동작). 비Var 수신자 `mk().scale(3).sum()`
  체인도 동일 경로로 해석. llvm_impl_method_return_type_
  tracking_parity 회귀(4 출력 3백엔드 일치).
  후속: trait 선언 파서 해소 — parse_trait_fn이 바디 없는
  시그니처(`fn m(self) -> Int`)를 빈 Block sig로 허용
  (기본 구현 바디 `{...}`도 파싱). `trait Shape { fn area(self)
  -> Int }` + `impl Shape for Sq` + `q.area()`가 3백엔드
  parity(trait_decl_and_impl_method_parity 회귀).
  후속2: **trait 디폴트 메서드 바디 3백엔드 구현** — 공통
  규약: `impl Trait for T`가 제공하지 않은 디폴트를 impl
  메서드로 "합성"해 기존 디스패치 경로를 재사용.
  - HIR: lower_program이 trait를 프리패스(선언 순서 무관),
    lower_trait이 비어있지 않은 바디만 TraitDef.methods에
    lowering, lower_impl이 trait_name 매칭 + 미override
    디폴트를 methods에 복제 → LLVM은 __co_impl_i_j 경로로
    자동 지원.
  - interp: exec_program이 Item::Trait 프리패스, exec_item이
    trait_defaults 테이블(env.trait_defaults) 등록 + impl
    처리 시 미override 디폴트를 insert_method로 합성.
  - VM: compile.rs가 trait_defaults 프리수집 후 impl의
    `T::method` 함수로 합성.
  override 우선·시그니처 전용 미제공은 미해석 오류 유지.
  trait_default_method_parity 회귀. 잔여 발산: 같은 메서드명의
  다중 trait 디폴트는 모호 — interp는 마지막 등록 우선,
  VM/LLVM은 첫 impl 우선(모호 프로그램이라 미정의로 기록).
  동적 디스패치(인터페이스 값 경유)는 여전히 미지원.
  후속3: **for-in/인덱스 수신자 타입 전파** — `for p in [Pt{..}]`/
  `for q in mk()`(List<Pt> 반환)/`r[0].m()`/`m["k"].m()`의 구조체
  메서드가 "method call without resolved impl"로 죽던 격차 해소.
  local_elem_types 맵 추가(let 바인딩의 Array 원소·Var 전파·
  Call/Method 반환 TypeId의 List/Array/Slice 분해 — ret_ty_
  elem_name_sym, ERROR/의사 TypeId 가드로 TypeTable 패닉 방지) +
  expr_elem_type_name_sym + expr_type_name_sym에 Index·Map
  원소 추론 arm + emit_for_collect가 순회 변수를 local_types에
  등록. scope_snapshot/restore가 4-튜플로 확장. 참고: `[Pt]`
  반환 어노테이션은 타입 문법이 `List<T>`라 ERROR TypeId —
  needs_boxed_ret이 비박스 i64 반환을 만들어 "for over
  non-collection"(interp는 어노테이션 무시로 동작 — 기존
  어노테이션 관용 차이). llvm_for_in_and_indexed_struct_
  method_parity 회귀.
- [x] **메서드 수신자 타입 추적 확장 + 중첩 enum 생성자 desugar** —
  스윕에서 발견된 3발산 해소.
  (1) desugar::rewrite_enum_expr가 `E::Add(...)` Method→EnumConstruct
  교체 시 조기 return으로 자식을 방문하지 않아 `E::Add(E::Num(1),
  E::Num(2))`처럼 중첩 생성자의 내부 Method가 미해석으로 남아
  LLVM이 "method call without resolved impl"로 죽던 버그 — 교체 후
  자식 재귀를 계속하도록 수정(interp/VM은 동적 해석이라 원래 동작).
  (2) impl 메서드 호출이 구조체 "파라미터"(`fn f(p: P){p.m()}`)와
  "match 패턴 바인딩"(`E::A(p,_)`/`Some(p)`/`Ok(v)`)에서 LLVM만
  미해석 builtin 폴백으로 떨어지던 발산 — interp/VM은 동적
  디스패치라 동작. local_types 시드를 파라미터(type_name_sym으로
  Named TypeId→타입명 심볼)와 match 바인딩으로 확장:
  enum_fields 테이블((enum,variant)→필드 TypeId) +
  bind_pattern의 ty_ctx/payload_ctx 인자 + local_payload_types
  (Some/Ok 페이로드 — Err는 에러 타입이라 제외해 잘못된 impl
  해석 방지) + scope_snapshot 6-튜플 확장. `self` 시드·let/for
  추적과 동일 규약.
  (3) VM에만 있던 메서드 별칭 `indexOf`(문자열/리스트)와
  `to_string`(문자열 항등, 인자 무시)을 interp lookup_method와
  LLVM emit_str_to_string(태그4 검사, 비문자열은 co:raise)에도
  추가 — 3백엔드 동일 집합으로 통일.
  method_receiver_type_tracking_parity +
  string_method_alias_parity 회귀.
  잔여: Option/Result "선언형" 파라미터(`fn f(o: Option<P>)`)의
  Some(p) 페이로드, enum 필드가 Option<Struct> 중첩, tuple
  패턴 원소 타입, catch 페이로드 타입은 미추적(동적 백엔드는
  원래 동작 — LLVM만 미해석 폴백).
- [x] **LLVM `index_of` 동적 디스패치** — 해소: 문자열(문자 인덱스,
  co:str_find_idx)과 리스트(요소 위치, co:value_eq 깊은 비교 —
  중첩 리스트도 일치)가 공유하는 메서드명. 이전엔 문자열 전용
  emit_string_method로 무조건 라우팅돼 리스트 수신자가
  "value is not a string"으로 죽던 버그. co:index_of_any
  런타임(태그4/5 분기, 인자는 display_in 규약)이 통합 처리.
  llvm_index_of_dynamic_dispatch_parity 회귀(5 출력).
  스윕 확인: `"s".contains(sub)`는 co:contains 태그4 경로로
  이미 정상, `Some(3).len()`은 interp와 동일하게 명시 오류
  (VM만 1 반환 — interp/VM 기존 발산, TODO 별도 기록 가치).
- [x] **len/get 타입별 의미론 3백엔드 통일** — 광범위 스윕으로
  발견된 다중 발산 해소. 통일 규약: 튜플 len=arity, Option
  len=Some?1:0·get(0)=페이로드/None=oob, Result len=1·
  get(0)=Ok값/Err값, 사용자 enum len=필드 수·get=엄격 인덱스,
  struct len=필드 수·keys/values=이름순 정렬(impl 메서드가
  내장보다 우선 — struct만, enum은 내장 우선).
  - 인터프리터: Tuple len + Option/Result len·get + struct
    len/keys/values 암 추가 — struct는 `_` fallback에서 impl
    조회 실패 후에만 내장 적용(impl 우선 유지). HashMap 순서
    비결정성은 이름 정렬로 해소.
  - VM: call_method가 Struct 수신자는 call_user_method를 먼저
    시도(기존엔 내장 우선으로 `impl P{fn len}`이 가려졌음 —
    interp/LLVM과 3방향 발산이던 것 수정). struct keys/values
    이름순 정렬, enum get을 norm_index(음수 래핑)에서 엄격
    usize 의미론으로 교정 — `E::A(5,9).get(-1)`이 VM만 9를
    반환하던 발산 해소(리스트 get의 음수 래핑은 유지).
  - LLVM: co:len에 태그10(enum) 분기(f1-2=필드 수) 추가 +
    태그6 구조체 맵의 `__struct__` 마커 엔트리를 len에서 제외
    (p.len()이 3을 반환하던 버그 — 실제 필드 2). struct
    keys/values는 리터럴 생성 시 이름순 저장이라 자연 정합.
  collection_and_enum_len_get_parity 회귀(13 출력+음수 oob).
  후속: **enum 생성자 arity 검증** — compile_enum_construct가
  hir.enums 프리스캔 테이블(enum_arity) + Option/Result 프렐류드
  규칙으로 args.len()을 검사. `E::A(1)`/`E::A(1,2,3)`이 LLVM에서
  묵인돼 잘못된 페이로드 변형을 만들던 실제 버그 해소 — 3백엔드
  모두 명시 오류. 부수 효과: bare `E::A` 참조도 args=0≠arity라
  명시 오류(이전엔 0필드 변형을 만들어 `.len()`이 틀린 0 반환).
  후속2: **enum 생성자 값 표현 완료** — HIR `EnumConstruct`에
  `bare: bool` 추가(desugar가 Var 수신자 `E::A`·`Some`/`Ok`/`Err`에
  bare=true, `None`·호출형은 false). LLVM은 bare+arity>0 참조를
  태그8 ctor 박스(co:wrap_enum_ctor: f1=arity, f2=list{변형명,
  타입명})로 생성 — co:len이 f1(=arity) 반환, display_str/
  print_value(native+wasm)가 "Type::Variant" 출력, co:value_eq는
  태그8을 항상 false(interp PartialEq `_ => false` 규약; VM은
  필드 비교 true — 기존 interp/VM 발산). emit_indirect_call이
  Value callee의 태그를 런타임 검사해 태그8이면 인자를 %co.list로
  모아 co:enum_ctor_call이 tag10 변형 생성(arity 불일치는
  "Type::Variant() expects N field(s), got M" — interp/VM 메시지
  규약과 동형). 0-인자 변형(`E::B`)은 태그10 변형으로 생성 —
  interp도 0-arity bare ref를 변형으로 평가하고 `b()` 호출은
  3백엔드 모두 명시 오류. 리스트/맵 경유 생성자 호출, 중첩
  display, str() 변환, truthy 모두 parity. 후속2: VM의 bare
  `None` 표시 발산 해소 — VM은 `None`을 전역 EnumCtor로 등록해
  str/표시가 "Option::None"이던 것을, 로드 지점(LoadGlobal/
  Local/Upvalue/Const)의 materialize_none이 interp eval_path
  규약대로 0-인자 Option::None 생성자를 EnumVariant로 구체화.
  Some/Ok/Err·사용자 0-인자 생성자는 생성자 값으로 유지.
  생성자 `==`도 VM을 interp 규약(항상 false, `f == f`도 false)으로
  정렬 — values_equal의 EnumCtor 쌍을 무조건 false로. vm_none_
  materializes_as_option_variant + enum_constructor_value_parity
  회귀. 후속: 미주석 파라미터 I64 규약 한계는 ERROR_TY→VTy::Value
  통일로 해소 — `apply(E::A,10,20)` 포함 박스값 전달 전부 parity.
- [x] **0-인자 enum 변형 값 의미론 통일** — `Color::Red`는 생성자
  "값"이 아니라 유닛 변형 값(interp/LLVM 규약). VM은 EnumCtor를
  EnumVariant로 구체화하는 materialize_none을 일반화(모든
  arity==0 생성자, Option::None 포함)하고 적용 지점을 확대:
  LoadGlobal/Local/Upvalue/Const + GetIndex/IterGet(`Color::Red`는
  enum 변형 맵의 GetIndex로 컴파일) + MethodCall 맵 폴백
  (`Color::Red()` 호출형). 효과: `c == Color::Red`→true,
  `Color::Red.is_bright()` 등 impl 메서드 디스패치, `Color::Red()`
  호출은 3백엔드 모두 런타임 오류로 통일(VM "cannot call a enum
  variant value", LLVM은 co:rt.msg.notfn die — HIR가 bare/call을
  구분하므로 compile_enum_construct에서 bare=false+want==0+
  args:[]를 die 처리, 단 desugar가 bare:false로 내리는 `None`
  값은 면제). LLVM expr_type_name_sym에 EnumConstruct arm 추가로
  `Color::Red.m()`/`Color::Rgb(..).m()` 수신자 impl 해석.
  zero_arity_enum_variant_value_parity 회귀.
- [x] **VM `xs.reduce(f, extra)` 인자 수** — 메서드 reduce가
  `need(1)`로 정확히 1인자만 받아 `xs.reduce(f, 100)`을 거부하던
  것을 인터프리터 의미론(args.first() — 첫 인자만 쓰고 나머지
  무시, 폴드 의미론)에 맞춰 수정. init 있는 폴드는 함수형
  `reduce(list, f, init)`(3인자 필수). 메서드 폼의 init 무시는
  interp/LLVM 공통의 기존 의미론 — 변경하지 않음. 참고: LLVM은
  빌트인 arity를 컴파일 타임에 검사해 잘못된 호출이 있는 프로그램을
  통째로 거부(interp/VM은 실행 중 해당 호출에서 오류) — 기존
  컴파일타임/런타임 오류 구분과 동류.
- [x] **복합 대입 식 값 parity** — `let y = x += 3`이 interp는
  `()`(AssignOp→Ok(Value::Unit))인데 VM/LLVM은 새 값 8을
  돌려주던 발산 해소. 단순 `x = v`는 대입값 반환 규약 유지.
  VM: compile_assign_op의 Path/Index/Field 3개 arm이 결과로
  LoadLocal tmp 대신 LoadNil 방출(Dup 제거). LLVM:
  compile_binary의 AddAssign~RemAssign Var 경로가 newv 대신
  emit_unit_box 반환, compile_index_arith 꼬리도 동일.
  `xs[0] += 10`/`p.x += 1` 대상도 유닛 확인. 스윕에서 함께
  확인: 숏서킷 and/or, 이스케이프(\n \" \\ 유니코드), 대입 식
  값, float 표시(위 항목) 전부 parity. compound_assign_expr_
  yields_unit_parity 회귀.
- [x] **LLVM 메서드 sort 추가 인자 무시 parity** — `xs.sort(cmp)`/
  `xs.sort(1,2,3)`이 interp/VM에서는 인자를 무시하고 오름차순
  정렬되는데 LLVM은 빌트인 arity 컴파일 타임 검사로 "wrong
  argument count" 거부하던 발산. emit_builtin_sort에
  ignore_extra 플래그 — 메서드 경로(5218)는 true(수신자만 사용),
  함수형 `sort(list, extra)` 경로(3876)는 false로 정확히 1인자
  유지(interp/VM의 함수형 arity 오류와 동일). 이후 커스텀 비교자
  정렬을 4백엔드에 구현: 메서드 `xs.sort(cmp)`는 정확히 1인자일
  때만 비교자, 함수형 `sort(list, cmp)`, 비교자 반환은 숫자 부호,
  안정 정렬(동률 원래 순서), 빈/단일/혼합 원소·float·캡처 비교자
  parity. 비숫자 반환은 4백엔드 명시 오류.
  llvm_sort_method_ignores_extra_args_parity / sort_comparator_parity
  회귀.
- [x] **HIR 타입 어노테이션 복합 타입 붕괴 + 제어문 표현식 +
  interp 스코프 누수** — 3건 연쇄 수정:
  1. `co-hir/lower.rs::lower_type` — `Option(inner)`가 내부
     TypeId로 붕괴(-> Option<Int>가 INT64 → LLVM i64 리턴 채널
     선택 → Some 박스 ptrtoint 절단, "cannot unbox"/match 패턴
     미바인딩), `Result`는 arm 부재로 ERROR_TY. Option/Result/
     Tuple/Array/Slice/Ref/Func arm 추가해 TypeTable 복합
     TypeId(>=15 → VTy::Value 박스 채널)로 intern. Set도
     types.set으로 정정.
  2. 같은 파일 — `return`/`break`/`continue`가 표현식 위치
     (match arm `=> return x` 등)에서 Expression::Error로
     붕괴해 LLVM "error expression". 해당 문을 담은 Block
     표현식(TypeId::NEVER)으로 낮춰 제어 흐름 보존.
  3. `co-interpreter/eval.rs::eval_block` — Stmt::Expr/Match
     경로의 `?`가 오류 전파 시 pop_scope를 건너뛰어 스코프 누수.
     match arm `=> return` 호출 후 `let i`가 누수 스코프에 묶여
     이후 "undefined variable". eval_block_inner 분리 + 래퍼가
     오류/제어 흐름에 pop 보장. 단 DebugBreak는 co-debug의
     라이브 환경 조회가 스코프 보존에 의존하므로 pop 생략.
  annotated_option_result_return_parity +
  match_arm_return_expr_parity 회귀.
- [x] **LLVM spawn callable 값 + 클로저 arity 검증** —
  `spawn(||{..})`/`spawn(f, args)`가 LLVM에서 "spawn expects a
  function name or task" 거부(interp/VM은 call_value로 즉시 호출).
  emit_co_spawn 비이름 경로를 istask 패스스루 + emit_indirect_call
  로 확장(인자는 분기 전 평가 — 태스크여도 부수효과 실행, interp
  규약). 부수 수정: 클로저 객체 레이아웃을 {magic, arity, fn,
  captures...}로 확장(util::closure_struct_type, 람다/fn-value
  생성자, 모든 fn ptr 판독자 idx1→idx2)하고 emit_indirect_call·
  hof_prologue(map/filter=1, reduce=2 인자)에 런타임 arity 검사
  추가 — 이전엔 인자 부족 간접 호출이 쓰레기 레지스터를 읽어
  세그폴트(-1073741819)였다. 신규 co:fn_arity_die가
  "wrong number of arguments: expected N, got M"(interp 메시지
  규약) 출력. llvm_spawn_callable_value_and_closure_arity_parity
  회귀.
- [x] **표현식 위치 루프 값 + HIR loop lowering 누락 + println
  반환값** — 3건:
  1. `co-hir/lower.rs` — `AE::Loop`가 표현식 위치에서 루프 자체를
     버리고 body만 Block으로 lowering해 `let r = loop{break}`가
     LLVM "break outside loop" 오류(While/For는 Statement 래핑이
     정상). Statement::Loop 래핑으로 수정.
  2. 루프 표현식 값 의미론 — interp는 loop=break 시점 본문 마지막
     값-생산 문 값, while=break 시에만 본문 값(조건 종료 Unit),
     for=마지막 반복 본문 값. VM은 compile_track_body(값-생산
     문마다 result_slot 저장)+loop_result_slot로 구현,
     compile_while은 조건/break 이중 종료 분리, compile_for는
     두 종료 모두 슬롯 값. LLVM은 HExpr::Block의
     `Block{[단일 루프 문]}` 패턴을 감지해 compile_loop_expr
     (emit_track_body + alloca 슬롯)로 라우팅, emit_for/
     emit_for_collect에 result_slot 파라미터 추가.
  3. LLVM emit_native(print/println)가 I64 "0"을 반환해
     `{ println("x") }`/`let p = println(..)`가 0으로 표시 —
     인터프리터/VM의 Unit 반환에 맞춰 emit_unit_box 반환으로
     변경(값 문맥 전반의 `()` parity도 함께 해소).
  잔여 미세 발산(기록): 사용자가 명시적으로 `{ loop{..} }` 블록을
  쓰면 LLVM도 값 의미론 적용(interp는 ()) — HIR가 두 형태를
  구분 못함; break 전 trailing 값-생산 문이 있는 본문은 이전
  반복 값을 반환할 수 있음(희귀); for 본문 continue 반복은
  interp가 result 미갱신이나 슬롯 리셋으로 Unit 가능.
  loop_expression_value_parity 회귀.
- [x] **VM no-main 진입점 검사 parity** — main 없는 파일
  (examples/test_demo.dokdo의 test_* 전용 파일 포함)을 `co run
  --backend vm`이 조용히 "Program ran successfully"로 끝내던
  발산 — interpret_program의 has_main 검사가 bytecode 경로에만
  없었다. run_file_bytecode에 동일 검사+안내 문구 추가.
  vm_no_main_entry_point_parity 회귀.
- [x] **MIR 빌트인 메서드 호출 lowering** — `co lint`/`co mir`가
  `.len()`/`.push()`/`.map()`/`.unwrap()` 등 impl 미해석(빌트인)
  메서드 호출에서 "method call could not be resolved to an impl
  method"로 실패 — 빌트인 메서드를 쓰는 모든 프로그램에서
  분석 경로가 죽었다. lower_method_call의 None 분기에서 메서드명
  심볼의 합성 Call terminator로 하강(수신자+인자 operand 흐름은
  impl 호출과 동일 — MIR은 분석 전용이라 실제 디스패치 불요).
  mir_lowers_builtin_method_calls 회귀.
- [x] **재귀 람다 자기 참조** — `let fact = |n| ... fact(n-1) ...`
  3백엔드 동작. (1) VM: Stmt::Let 컴파일 전 init 스캔
  (scan_let_init — 람다 내부 자유 참조=lambda_free, 람다 밖
  참조=outside_free)으로 자기 참조 감지 시 define_local을 init
  평가 전에 호출 — 열린 업밸류가 Nil 슬롯을 공유하다 StoreLocal로
  클로저 자신을 보게 됨. outside_free 시 선행 선언 포기(`let x = x`
  의미론 보호). (2) LLVM: 동일 스캔(hir_scan_let_init) +
  hir_closure_result_ty로 클로저 타입 확정 시 alloca/Slot을
  compile_expr 전에 등록 — ByRef 캡처의 힙 셀 승격이 StoreLocal을
  통해 자기 자신을 연결. (3) HIR collect_block_captures Let arm:
  람다 자유 참조가 있는 let 이름을 value 스캔 중 bound 처리해
  외부 람다 캡처로 전파 차단(안 하면 중첩 람다의 자기 참조가
  외부 클로저 캡처 목록에 새어 컴파일 실패).
  recursive_lambda_self_reference_parity 회귀(직접/중첩/섀도잉).
  후속 해소: 상호 재귀(`let even=..odd..; let odd=..even..`)와
  후방 바인딩 캡처(`let f = |x| x + g; let g = 1`)는 3-way 발산
  (interp=호출 시 성공/VM=런타임 undefined/LLVM=컴파일 거부)이라
  co-ast lambda_check 정적 검증을 load_program에 추가해 세 백엔드
  모두 "cannot capture unknown variable"로 수렴 — 람다 본문의 단일
  세그먼트 path가 그 지점까지 바인딩된 이름이거나 전역/builtin/
  프렐류드 variant가 아니면 거부. let 자기 이름은 RHS 스캔 전
  bound에 올려 자기 재귀 람다는 계속 허용. 미호출 람다의 미정의
  이름도 동일 규칙으로 거부(LLVM과 동일). 전역/빌트인 참조·for
  변수·match/catch 바인딩·중첩 람다 캡처는 허용. 잔여:
  람다 밖+안 동시 참조(`let f = f + (|x| f)`)는 양쪽 의미론이
  달라 명시 오류 수렴. init 결과가 비클로저 타입인 자기 참조
  (예: `let x = [|y| x]`)는 LLVM이 타입 확정 불가로 포기.
  lambda_late_binding_capture_rejected_parity 회귀.
  후속 수렴: 래핑된 자기 캡처(`let x = [|y| x]`,
  `let g = if c { |x| g } else {..}`, 튜플/맵/블록 래핑)도
  LLVM만 "cannot capture unknown variable"로 거부하고
  interp/VM은 동작하던 발산 — lambda_check가 let 자기 이름의
  사전 바인딩을 RHS가 람다 headed(Expr::Lambda, Paren 관통)일
  때만 허용하도록 강화해 3백엔드 균일 거부. 직접 람다 RHS의
  자기 재귀·중첩 람다 내부 자기 참조는 계속 허용.
- [x] **가변 전역 대입 (LLVM)** — `static COUNT: i64 = 0` 후
  `COUNT += 1`/`COUNT = v`가 LLVM에서 "assignment to unknown
  variable"로 거부되던 발산(const도 인터프리터/VM에서 대입
  가능). 값 있는 전역을 전부 `@co:gN` 스토리지로 방출하고
  `co:init_globals` 함수가 엔트리 래퍼에서 main/태스크 생성
  전에 선언 순서대로 초기화 — Var 읽기는 mutable_globals 로드,
  대입은 `Binary(Assign)`/`AddAssign` 계열/`HStmt::Assign`/
  `compile_target_slot`(인덱스·필드 대입, Value 타입 전용) 4경로에
  Slot 통합. ERROR/UNIT 타입 전역은 Value 박스로 저장해
  `const PI = 3.14` truncate 방지. 전역 초기화 순서 의미론:
  순방향/자기 참조는 컴파일 타임 오류(global_init_active),
  초기화 도중 호출된 함수의 미초기화 전역 읽기는
  `@co:gi_active`/`@co:gi_idx` 런타임 가드가 co:die로 차단 —
  interp/VM의 "undefined variable"과 동일 실패. 클로저의 전역
  참조는 캡처하지 않고 late-binding 로드(호출 시점 조회)로
  해석. 잔여: 초기화 중 전역 "쓰기"는 가드 없음(문서화),
  초기화 중 인라인 폴백 전역(global_values)은 순서 검사 우회
  가능(타입 해석 실패 시에만 해당하는 희소 경로).
  mutable_global_assignment_parity +
  global_init_order_parity 회귀.
- [x] **async 채널** — `channel()`/`send`/`recv`/`try_recv`/`close`/
  `is_closed` 빌트인 + `await recv(ch)` 블로킹 대기를 4백엔드
  (tree/bytecode/llvm 네이티브/llvm wasm) 전부 구현. 설계:
  `docs/async-runtime-design.md` §7. 공통 시맨틱: MPMC 큐,
  close 후 잔여 drain→None, 빈+close recv→즉시 None,
  try_recv→Some/None(블로킹 없음), send-on-closed 명시 오류,
  `select`는 chan_wait 거절("expects a list of tasks"),
  `println(ch)`→`channel#N`, str(ch) 동일, 채널 동등은 참조 동일성.
  - interp: Value::Channel(Rc<RefCell>)+ChanWait+SuspendChan,
    poll_task_step의 WaitTarget::Chan 게이트, deadlock_report 채널 엣지.
  - VM: Obj::Channel 힙 객체(GC 추적), TaskState.waiting_on을
    WaitTarget(Task|Chan)로 확장, BUILTIN_NAMES 44엔트리,
    await_value/await_channel, deadlock_report 채널 대기 표기.
  - LLVM: %co.chan 타입+co:chan_* 런타임(CHAN_RT), 태그
    14=channel/15=chan_wait/16=suspend_chan, co:suspend/co:step/
    co:await/co:deadlock 채널 분기, emit_chan_builtin, print_value
    네이티브/wasm 양쪽 태그 암 추가(channel#N/chan_wait/suspend_chan),
    value_eq/display 체인 대응.
  - wasm: CHAN_RT/ASYNC_RT 공유로 동기+비동기 채널 node 러너
    검증(60 출력). 부수 수정: wasm `env.__multi3` JS shim 추가 —
    co:imul의 i128 오버플로 체크가 wasm에서 libcall로 내려가
    모든 wasm 곱셈이 LinkError로 죽던 기존 버그 해소
    (co-cli lib.rs shim_js + env 임포트 2곳).
  - lambda_check BUILTIN_VALUE_NAMES에 채널 6종 추가 — 람다 내
    `recv(ch)` 호출이 "cannot capture unknown variable"로 죽던
    프론트엔드 발산 수정(3백엔드 공통).
  회귀 테스트 `channel_parity`(cli) 추가.
  **스트림 `stream(f)` 빌트인 완료**(설계 §7.6의 코어 — `for x in
  stream` 파서 확장은 여전히 2단계 과제로 보류): 채널 생성 후
  f(ch)를 spawn과 동일한 call_value 의미론으로 호출(async fn
  이름/값→태스크, 동기 fn/클로저→즉시 실행)하고 태스크 핸들은
  버린 채널을 반환 — 소비자는 `await recv(ch)` 순회. interp는
  eval 상위함수 디스패치, VM은 Builtin::Stream(42)+call_value,
  LLVM은 emit_co_stream(raw fn 이름 경로)+emit_stream_compiled
  (값 경로 — emit_indirect_call이 async fn 값을 태스크로 변환),
  bytecode BUILTIN_NAMES 45엔트리, lambda_check·wasm 포함 4백엔드
  검증(stream1/stream2 프로브 + node 러너). 회귀 테스트
  `stream_builtin_parity` 추가. 잔여: `for x in stream` 파서
  확장, 태스크 우선순위.
- [x] **패키지 레지스트리 고도화** — 백트래킹 resolver 완료:
  resolve_tree를 DFS 백트래킹 탐색으로 재작성(후보를 버전 내림차순
  시도, 전이 의존 실패 시 이전 선택으로 회귀). no-good 시그니처
  집합+경로 집합으로 순환/중복 탐색 차단, 깊이 제한 512, resolve 후
  이름 수준 dep 그래프 사이클 검사로 순환 의존 명시 오류.
  단일 버전 unify 의미론 유지(다중 버전은 여전히 미지원 — lock
  포맷/설치 경로 변경 필요한 대형 작업). yank 정책 완료:
  LocalRegistry에 `<version>.yanked` sibling 마커(이유+날짜,
  versions/install에 무영향) + `co yank`/`co unyank` CLI,
  resolve()/LocalSource 양쪽에서 yanked 제외(E2E: yank→lock이
  구버전 선택, unyank→최신 복귀 확인). 레지스트리 미러링 완료:
  RegistryPool(primary+미러 순서 시도, 첫 성공 사용, 전멸 시
  combined 오류) — co.dokdo `[registry] mirrors`(배열/쉼표 문자열),
  CO_REGISTRY_MIRRORS env, ~/.dokdo/config.toml `[registry] mirrors`
  지원, AnyRegistry::Http가 풀로 전환, resolver는 PoolSource 경유.
  다중 버전 resolver+lock v3 완료(부분): resolve.rs를 이름 unify
  DFS에서 인스턴스 그래프(`name@version` 키, dep 엣지별 바인딩)로
  재작성 — 충돌 요구(a→c 1.x, b→c 2.x)가 더 이상 오류가 아니라
  c@1.x+c@2.x 공존 인스턴스로 해석되고, 엣지는 (name,version)으로
  한정된다. 기존 인스턴스 공유 우선이라 unify 가능하면 단일 인스턴스
  유지(최적 인스턴스 수 보장은 아님 — 바인딩 엣지 재탐색 없음).
  LockV2→LockV3, lock 포맷 version=3 + `dependencies=[{name,version}]`
  인라인 테이블. E2E: 로컬 레지스트리 충돌 시나리오가 lock v3에
  두 c 인스턴스+정확한 엣지 바인딩 기록 확인. 회귀 테스트 3개 추가
  (공존/전이 독립해석/공유 unify).
  설치 경로+모듈 해결 컨텍스트 완료: `install_version`이
  Local/Http/RegistryPool/AnyRegistry 전 계층에 추가되고, `co add`가
  매니페스트 전체 [dependencies]를 resolve_tree로 풀어 인스턴스별
  `vendor/<name>/<version>`에 설치(실패 시 레거시 단일 설치 폴백).
  `vendor/.co-deps`(INI)가 [root] 직접 의존 + `[name@version]`별
  dep→버전 바인딩을 기록하고, resolve_use가 임포터 경로로 컨텍스트를
  결정한다 — 프로젝트 파일은 [root], vendor/<name>/<version>/ 아래
  파일은 해당 인스턴스 섹션, 맵 부재/불일치 시 flat vendor/<name>
  폴백(레거시 호환). vendor_root가 vendor 패키지 자체의 co.dokdo에서
  멈추던 것도 수정( vendor/ 없는 매니페스트는 계속 상위 탐색).
  모듈 로더의 중복 제거를 전역 emitted 집합에서 대상 프로그램 단위로
  변경 — 전역 집합은 중첩 모듈의 `use` 재수출 아이템을 유실시켜
  `use a` 경유 호출이 "undefined variable"로 죽던 선행 버그 수정
  (use가 사실상 전이적으로 동작하게 됨 — 3백엔드 공통 로더라 parity
  유지). E2E: a→c 1.x + b→c 2.x 공존 시 from_a()→"c-1.0.0",
  from_b()→"c-2.0.0"이 tree/bytecode/llvm 전부에서 확인.
  회귀 테스트 `package_registry_multi_version_vendor` 추가.
  **인스턴스별 심볼 네임스페이스 구현 완료** (`crates/co-cli/src/
  symremap.rs` 신규): dep 맵에 같은 패키지 이름의 인스턴스가 2개
  이상이면 해당 파일의 최상위 아이템을 정의 시점에
  `name@version::item`으로 리네임하고 파일 내부 참조 위치
  SymbolId를 같은 매핑으로 재작성한다(선언명·멤버명·패턴 바인더·
  let/for/람다/제네릭 파라미터는 제외 — 참조 위치만). 임포터
  측에서는 `use` 노출 아이템(bare use는 모듈 own 아이템만 —
  비공개 임포트 비재수출, Rust와 동일 의미론; 필터 use는 매칭
  아이템)의 유효 이름→실제 선언 심볼 맵을 만들어 임포터 자신의
  참조를 재작성한다. 전이적 임포트 아이템은 참조 해결용으로 항상
  밀어 넣되 맵에는 올리지 않아 `use a; use b`가 양쪽 버전의
  동명 export를 가져와도 충돌하지 않는다. 모호성은 명시 오류로
  수렴: 임포터가 보는 유효 이름이 둘 이상의 인스턴스에서 오면
  `ambiguous symbol` 오류, 로컬 선언과 같은 유효 이름의 임포트도
  오류. 바인더와 이름이 겹치는 심볼은 보수적으로 리라이트 제외
  (섀도잉 모호성 — 남은 참조는 평문으로 남아 호출 시 명시 오류).
  E2E: a→c@1 + b→c@2가 같은 `c_ver`를 export해도 from_a()→
  "c-1.0.0", from_b()→"c-2.0.0", 루트 `use c::c_ver`→루트
  바인딩 버전이 tree/bytecode/llvm 전부에서 확인. struct/enum/
  impl 메서드/const/fn 값/섀도잉/자기재귀도 인스턴스별 정확.
  `co build` 네이티브 바이너리 동일. 잔여 한계: enum 변형 패턴의
  한정자(`E::A`의 E)는 파서가 버리므로 변형 이름 자체는 네임
  스페이스되지 않음(기존과 동일 — 변형명 전역 충돌은 별도 과제).
  회귀 테스트 `package_registry_multi_version_symbol_
  namespacing`으로 교체(구 collision_errors는 이제 성공이 정답).
- [x] **LLVM 함수형 `len()` 엄격성 parity** — `len(Some(5))`/
  `len(enum)`이 interp/VM에서는 "type mismatch/cannot apply len"
  오류인데 LLVM `co:len` 런타임 함수가 태그8(enum 생성자)/태그10
  (enum 변형)을 받아들이던 발산. co:len_fn 신규(태그8/10 거부 후
  co:len 위임)를 emit_builtin_len의 두 호출 지점에 적용 —
  내부 pop 로직(6232)은 리스트 전용이라 co:len 유지.
  메서드 `.len()`은 별도 경로로 계속 허용(Option/enum 변형 포함).
- [x] **interp 재귀 깊이 명시 한도** — 깊은 재귀에서 interp가
  네이티브 스택 오버플로로 프로세스 크래시(`thread 'co-runtime'
  has overflowed its stack`, ~3500 깊이@512MiB)하던 것을
  MAX_CALL_DEPTH=8192 명시 한도로 StackOverflow 오류 반환하게
  수정(call_value 진입부 검사, Function/Closure arm의
  call_depth 카운터 재사용). co-runtime 스레드 스택 512MiB→
  2GiB 확장(예약만 커밋, RSS는 사용분만). 발산 기록: 깊이
  8193~100000은 interp만 오류, VM/LLVM은 성공 — Rust 재귀
  평가기의 스택 소비(~150KB/호급) 한계로 VM 한도(100000)와의
  parity는 비현실적. interp_deep_recursion_fails_gracefully 회귀.
- [x] **메서드 수신자 타입 엄격성 parity** — 스윕에서 발견한
  3건 수정: (1) LLVM `has`가 contains 다형 경로로 리스트/문자열의
  has까지 허용(`[1,2].has(1)`→true) — emit_builtin_has 신규로
  태그6(맵) 검증 후 co:contains 위임, 비맵은 "has expects a
  map" die. (2) LLVM `first`/`last`가 get 재작성으로 문자열·맵에도
  동작(`"abc".first()`→"a") — emit_builtin_first_last 신규로
  태그5(리스트) 검증, 비리스트는 "first/last expects a list" die.
  (3) VM 튜플이 get/first/last를 지원(`(1,2).first()`→1) —
  인터프리터는 튜플에 len만 허용하므로 튜플 arm에서 3개 메서드
  제거. method_receiver_type_strictness_parity 회귀(12 케이스).
  잔여 기록: `{"k":1}.remove("k")` 리터럴 수신자는 이후
  MethodCallRV로 해소 — rvalue 변형 메서드가 3백엔드 모두
  오류로 수렴(아래 rvalue_receiver_method_parity 항목).
- [x] **논리 연산 `&&`/`||`/`and`/`or` Bool 강제 parity** —
  인터프리터/LLVM은 결과를 항상 `Value::Bool`로 강제(`1 && 2`→
  true)하는데 VM은 JS식 피연산자 값 반환(`1 && 2`→2,
  `"a" or "b"`→"a", `"" and true`→"")이던 발산.
  compile_binary의 And/Or arm 끝에 `Op::Not; Op::Not` 추가 —
  숏서킷 점프 구조는 그대로 두고 머지 지점의 피연산자를
  truthy→Bool로 정규화. 조건/가드 문맥은 truthy 판정이라 무영향.
  logical_ops_return_bool_parity 회귀.
- [x] **`input()` 빌트인 3백엔드 parity** — LLVM은 "unknown
  function: input"이었고 VM은 0..1인자(프롬프트 출력)를 허용해
  interp(0-arity)와 발산. RT_PRINT_NATIVE에 co:input 런타임
  추가 — getchar 루프 + 필요 시 두 배 확장 malloc 버퍼,
  개행/EOF 종료·끝 \r 하나 제거(interp builtin_input과 동일),
  RT_PRELUDE_NATIVE에 `declare i32 @getchar()`. emit_builtin_input
  추가(0-arity 엄수). VM Builtin::Input의 프롬프트 인자 경로
  제거해 0-arity로 정렬. 500자 라인/CRLF/EOF 무개행/빈 stdin
  검증. input_builtin_parity 회귀.
- [x] **`bool()` truthiness 3백엔드 통일** — interp의 builtin_bool이
  is_truthy와 다른 부분 테이블(`_ => true`)을 써서 `bool(None)`→
  true, `bool(Some(0))`→true로 `if Some(0)`→else와 자기모순.
  is_truthy 위임으로 교체(Option/Result 페이로드 재귀, 빈
  Struct/Range 소진도 일치). LLVM은 emit_builtin_bool이
  co:bool_box(tag10 무조건 true)를 호출하던 것을 co:truthy
  (is_truthy 전체 포트)로 교체 — bool(None)/bool(Some(0))/
  bool(Ok(0)) 정합. bool_builtin_truthiness_parity 회귀.
  잔여 없음: 미사용 co:bool_box 및 구 typed unwrap/index_store 런타임
  헬퍼는 co-llvm runtime.rs에서 제거.
- [x] **맵 키 display 정규화 + contains parity** — 스윕에서
  연쇄 발산 수정: (1) VM 맵 키를 raw Value로 저장·비교해
  `{5:"x"}["5"]` 실패, `m[5]="x"` 후 `m["5"]` 미스 —
  NewMap/index_get/index_set/메서드 get·has·contains·
  Builtin::Contains 전 경로를 interp 규약(display 문자열
  키)으로 정규화. (2) VM 함수형 contains가 문자열 수신자의
  비문자열 needle을 lenient 처리(`contains("abc",5)`→false)
  — interp builtin_contains는 TypeMismatch 오류이므로 Str/Char
  엄격성 추가(메시지까지 일치). (3) LLVM co:contains 맵 분기가
  Str/Int/Char/Bool 키만 허용하고 나머지는 die — co:display_str
  로 임의 타입 키 정규화로 교체(기존 태그 캐스케이드 ~80줄
  삭제, `{"1.5":1}.contains(1.5)`→true 포함). (4) LLVM 메서드
  `"abc".contains(5)`/`{"a":1}.contains([1])`이 die —
  emit_builtin_contains_method 신규: 수신자 태그4/6이면 needle을
  emit_builtin_str로 display 정규화(select), 리스트는 원시값
  유지. has/get도 맵 분기 경유로 자동 정합. 13케이스 매트릭스
  + 엄격성 오류 3백엔드 일치.
  map_key_display_normalization_and_contains_parity 회귀.
  잔여 기록: `{"a":1}.remove("a")` 리터럴 수신자는 이후
  MethodCallRV로 해소 — rvalue 변형 메서드가 3백엔드 모두
  오류로 수렴(아래 rvalue_receiver_method_parity 항목).

## 완료된 주요 항목 (참고)

- [x] async/await P0~P5: desugar + round-robin 스케줄러 + 진짜
  인터리빙 + drain + 에러 전파 — interp/vm/llvm/wasm 4백엔드 parity
- [x] spawn/cancel 빌트인, 데드락 wait-for 진단 (interp/vm/llvm)
- [x] LLVM `spawn` 태스크 패스스루 — `spawn(work())`/`spawn(t)`처럼
  첫 인자가 함수명이 아닌 경우 인터프리터 의미론(Task 값 그대로
  반환)에 맞춰 compile_expr 결과를 `co:istask` 런타임 검사 후
  통과시킨다. 태스크 아닌 값은 "spawn expects a function name or
  task" 명시 오류. 함수 "값" 경유 호출(클로저 spawn)은 여전히
  LLVM 미지원 — 비-이름+추가 인자 조합도 명시 오류.
- [x] await precedence 수정 (`await f() + 1` = `(await f()) + 1`)
- [x] 패키지 레지스트리 P1~P5: HTTP sparse index + TLS + semver +
  재귀 resolver + lock v2 + 서명/권한 + 캐시/offline + publish
- [x] 패키지 진입점: `co new` 바이너리(src/main.dokdo)도 vendor 설치 후
  `use <pkg>`/`use <pkg>::item`으로 import 가능 (lib/mod → main.dokdo 폴백)
- [x] LLVM 함수값 지원 — `let f = add1`, `apply(add1, x)`가
  "unknown variable"이던 것을 thunk 객체({magic, co:thunk.N})로
  해소. emit_fn_value/emit_fn_thunks 신규 — thunk는 클로저 ABI
  `i64(ptr,i64...)`로 실제 함수에 위임(파라미터 타입별 i64 역변환).
  박스된 호출자(리스트/맵/반환값 경유 클로저·함수값)도
  emit_indirect_call이 co:unbox_i64로 언박스 후 magic 검증 호출.
  async fn/세그먼트는 argbuf 규약이라 명시적 제외 유지.
  function_values_and_boxed_callables_parity 회귀 테스트.
- [x] LLVM 클로저 전용 박스 태그13 — `co:box_closure`(aux=객체 i64,
  payload=객체 ptr)로 정적 추적된 클로저/함수값이 태그0 Int로 새지 않음.
  display "closure"(네이티브/WASM print_value + disp_into),
  unbox_i64 태그13 허용(간접 호출 유지). emit_fn_value가
  ClosureInfo 등록으로 emit_closure_call 최적화·let 전파와 연동.
  thunk 시그니처를 타입화(param_tys)로 교정.
  ※ 후속 수정: 함수값 동등성은 인터프리터 PartialEq `_ => false`
  규약으로 통일 — `f == f`도 false. co:value_eq 태그8·11·12·13
  조기 false + 비박스 clos i64 핸들 비교 비활성화,
  llvm_closure_display_and_identity_eq 회귀 테스트 갱신.
  잔여: 함수값 display 형식은 백엔드별 상이(tree `fn(name)`,
  VM `<closure fn #N>`, LLVM `closure`) — 통일은 별도 과제.
- [x] 비트 연산 의미론 3백엔드 통일 — 인터프리터 to_int 암묵 변환
  (`2.5 & 1`→0, `true & false`→Int 0) 제거, VM 규약으로 통일:
  Int×Int→Int, Bool×Bool→Bool(and/or/xor), shift는 Int 전용,
  Float/Char/혼합 명시 오류. LLVM emit_bitwise 신규(i1 논리 연산 +
  co:shl/co:shr checked 시프트 — b∉[0,64) 명시 오류),
  co check도 Bool×Bool 허용/Float 거부로 런타임과 일치.
  bitwise_semantics_parity 회귀 테스트.
- [x] 맵/구조체 깊은 동등성 + 구조체 display parity — LLVM
  co:value_eq 태그6 vacuous truth(서로 다른 맵도 true) 수정:
  co:map_find/co:struct_name 헬퍼 + mapeq 분기(키 집합+값 재귀),
  인터프리터 Value::Struct PartialEq 추가(기존 항상 false),
  VM struct eq 필드순서 무관 비교 + display 필드명 정렬,
  LLVM struct display `Name { k: v }`(struct_name 마커 감지,
  네이티브/WASM print_value + disp_into) + emitter 필드 삽입
  이름순 정렬. map_deep_eq_and_struct_parity 회귀 테스트.
- [x] 디버거 중단점/evaluate/variables/스테핑 (깊이 기반 stepIn/Over/Out)
- [x] MIR 클로저 표현/캡처 분석, enum lowering, 제네릭 추론
- [x] UDL 현지화 빌트인 별칭 LLVM/와스m 경로 완성 — VM은
  compile_program_with_aliases로 `정렬` 등이 해석됐으나 LLVM은
  emitter의 하드코딩 테이블(출력/출력후/길이/長さ만)만 지원해
  `정렬(xs)`가 "unknown function"이었다. Emitter에
  builtin_aliases 맵 추가 + api.rs의
  emit_program_for_types_with_aliases/emit_program_for_with_aliases
  신규, cli builtin_alias_map(profile) 헬퍼로 3경로 공유.
  compile_call의 builtin 디스패치만 canonical로 해석(사용자
  fn/async/native는 원본 이름 유지 — fn_names 우선 규약 동일),
  클로저 캡처 분석 is_builtin_callee_name도 별칭 해석.
- [x] 함수형 push/pop(단순변수) 재바인딩 3백엔드 parity —
  interp try_mutating_builtin은 `pop(xs)`/`push(xs,…)`가 첫 인자가
  단일 Path면 변형 결과를 변수에 재기록한다. 프로파일 의존:
  english-rust는 push→append 별칭이라 push는 값 의미론, korean-rust는
  push 미등록 raw builtin이라 변형+Unit 반환. VM은
  __co_push_rebind/__co_pop_rebind(id 34/35) 내부 빌트인이
  (새 리스트, ret) 튜플을 반환하고 컴파일러가 Dup/GetIndex/
  StoreLocal·DefineGlobal·StoreUpvalue로 재저장, LLVM은
  emit_builtin_list_rebind가 메서드형과 동일한
  co:list_push/list_pop+list_take+alloca 재저장 패턴 적용.
  비-Path 첫 인자·append 별칭·프로파일 미등록 이름은 값 의미론 유지.
  korean_builtin_aliases_and_rebind_parity 회귀 테스트.
  잔여(후속 해소): `let f = pop; f(xs)` 간접 호출은 interp만 변형
  (builtin 이름 기반 판정) — VM/LLVM은 값 의미론.
  후속: LLVM native_builtin 디스패치가 raw fname만 조회해
  하드코딩 CJK 표(출력/表示/출력후/표시)에 없는 프로파일 별칭
  (imprimir_linea→println 등)이 "undefined variable"로 죽던 것을
  canonical_builtin_name 결과로 조회하도록 수정 — 임의 .dokdoprofile
  프로파일의 println 계열 별칭 호출이 3백엔드 parity.
  VM load_name(값 위치 Path)도 LoadGlobal만 내리고
  lookup_global의 canonical 테이블에 별칭이 없어
  `let f = imprimir_linea`가 "undefined variable"이던 것을
  compile_callee와 동일 규약(별칭만 GetBuiltin, canonical은
  LoadGlobal 유지로 전역 섀도 보존)으로 수정. lambda_check의
  extra_globals(profile.natural.functions 키)가 별칭을 전역으로
  허용하므로 람다 안 별칭 참조도 함께 parity.
  localized_builtin_alias_parity 회귀(스페인어 프로파일:
  람다 내 별칭 캡처·별칭 호출·별칭 값 위치 3경로).
- [x] **first-class builtin 값 3백엔드 parity** — `let f = char`,
  `[1,2].map(char)`, fn 인자/반환/리스트/맵 저장, 클로저 캡처를
  3백엔드 통일: (1) LLVM은 Var 미해석 시 canonical builtin 표
  (builtin_value_arity — 순수 함수형 22종, print/input/assert/
  spawn 등 부수효과·가변 builtin 제외)를 확인해 emit_builtin_value가
  {magic, arity, co:bthunk.N} 클로저 객체 생성 — emit_fn_value의
  객체 생성을 emit_closure_object로 추출해 공유. emit_builtin_thunks가
  emit_builtin_by_canon 디스패치(compile_call의 builtin match와 동일
  매핑, 값 의미론 고정)로 thunk 본식 방출, 결과 box_value+
  ptrtoint 반환 — emit_indirect_call/emit_closure_call/HOF가
  그대로 소비. (2) VM lookup_global NAMES 테이블에 reduce 누락을
  보완(29종) — `let r = reduce`가 "undefined variable"이던 발산 해소.
  builtin_function_value_parity 회귀(15 출력 라인).
  잔여 기록: builtin 값 display는 3분기(interp `builtin(char)`/
  VM `<builtin char>`/LLVM `closure`) — 표현 차이라 완전 통일엔
  런타임 태그 재설계 필요. print/println/input/assert/
  spawn/cancel/is_done/select은 값 위치 미지원(3백엔드 중 interp/
  VM만 부분 지원 — spawn 계열은 호출 규약이 달라 제외).
- [x] **함수값 동등성 3백엔드 parity** — `f == f`, `add == add`,
  `f == char`, `char == char`가 interp만 false(PartialEq `_ =>
  false`)였고 VM은 id/builtin-id 비교, LLVM은 auxeq 아이덴티티
  비교로 true를 반환하던 발산 수정. (1) VM values_equal의
  Func/Closure/Builtin/Task/Suspend arm을 전부 false로 —
  EnumCtor의 기존 false 규약과 통일. (2) LLVM co:value_eq의
  태그8 조기 false 경로를 태그11(Task)/12(Suspend)/13(Closure)
  까지 확장. (3) LLVM 비박스 clos 추적 i64 핸들 비교
  (emit_comparison)에서 clos.is_some() 피연산자를 comparable에서
  제외 — 박스/비박스 경로 모두 동일 의미론. function_value_
  equality_parity 회귀(10 출력 라인 × 3백엔드).
- [x] **enum 숫자 필드 vs 인덱스 문법 3백엔드 구분** — `e.0` 필드
  접근은 허용하되 `e[0]`/`e["0"]` 인덱스 문법은 오류로 통일
  (인터프리터 eval_field/eval_index 구분). (1) VM은 신규 opcode
  `GetField`(59) 추가 — compile.rs의 Expr::Field 읽기 경로(표현식
  +복합 대입)만 GetField로 내리고, match 변형 패턴의 위치 필드
  추출도 Str("i")+GetField로 전환(사용자 `e[0]`와 구분 불가한
  GetIndex Int 키를 내부 경로에서 제거). index_get에 field_access
  플래그 — (EnumVariant,Str)는 field일 때만 위치 접근, 그 외
  (EnumVariant,Int/Str)는 BadIndexTarget. (2) LLVM은 신규 런타임
  `co:field_load` — tag10(enum variant)이면 keybytes 숫자 파싱으로
  elems[2..] 위치 접근(필드 수=len-2, 변형명/타입명 슬롯 제외),
  비숫자/빈 키는 co:rt.msg.enumfld 오류, 그 외 태그는 co:index_load
  위임 — `e[0]`/`e["0"]`은 "value is not indexable" 유지.
  emitter HExpr::Field만 co:field_load 호출. 검증: `e.0`/`e.1`/
  중첩 match/`Color::Rgb(1,2,3).is_bright()` 등 3백엔드 출력 일치,
  `e[0]`/`e["0"]`/`e.x`/`e.5`/`e.0=5` 전부 오류. 회귀 테스트
  enum_numeric_field_vs_index_parity.
- [x] **문자열 sub/repeat·리스트 get 인덱스 인자 to_int parity** —
  VM이 numeric_of(f64)로 인덱스 인자를 읽어 `"abc".sub(-1,2)`가
  -1.0→`as usize` 포화(0)로 "ab"를 반환하던 발산 수정. 신규
  `int_of` 헬퍼로 인터프리터 Value::to_int 의미론(Int/Float 절단/
  Char/Bool→i64) 통일 — 문자열 sub/slice·repeat·리스트 get·enum
  변형 get 5개 지점 적용. 부수효과로 Char/Bool 인자도 3백엔드
  일치(`[1,2,3].get(true)`→2, `"ab".repeat('x')`→120자). 음수는
  i64→usize 래핑 후 범위 검사 oob로 interp와 동일 오류.
  string_sub_repeat_int_arg_parity 회귀.
- [x] **같은 스코프 `let` 재선언의 클로저 캡처 parity** —
  `let b = 1; let f = || b; let b = 2`에서 interp/VM은 f()=2
  (env/슬롯 재바인딩 — 클로저가 이름 기준 최신 값 참조), LLVM은
  1(새 alloca — 캡처가 구 alloca 고정). (1) VM compile.rs
  define_local이 같은 block_depth의 동명 지역을 재사용 — 블록
  섀도잉은 새 슬롯 유지, match/for 바인딩도 동일 규약. (2) LLVM
  emitter에 scope_depth+local_let_depths 추가 — scope_snapshot/
  restore가 5튜플로 확장돼 let 바인딩 깊이를 추적, HStmt::Let이
  같은 깊이+동일 VTy면 기존 alloca에 store(재선언), 아니면 새
  alloca. 함수 경계 3곳에서 locals 클리어 시 depth도 리셋
  (local_elem_types 클리어 누락도 함께 수정). 검증: 직접 캡처·
  다중 캡처·블록 섀도잉·대입(`w = 41`) 전부 3백엔드 일치.
  let_redeclare_closure_capture_parity 회귀 (타입 변경 재선언과
  중첩 람다 조기 캡처 포함).
- [x] **float→i64 포화 캐스트 3백엔드 parity** — `int(1e20)`이
  LLVM에서 9200000000000000000을 반환하던 발산(co:to_int의
  9.2e18 클램프가 i64::MAX 9223372036854775807 미만 + fptosi
  오버플로 poison). 신규 `co:f64_to_i64_sat` 런타임 — Rust
  `f as i64` 의미론(범위 내 절단, >=2^63→i64::MAX, <-2^63→
  i64::MIN, NaN→0)을 fcmp+select로 구현해 fptosi poison을
  회피(범위 내에서만 fptosi 실행). co:to_int의 float·문자열→
  float 경로와 co:unbox_i64의 asfloat 언박스 3지점에 적용.
  경계값(±2^63, 9.2e18, NaN, -0.0, 문자열 "1e20") 전부
  3백엔드 일치. int_conversion_saturation_parity 회귀.
- [x] **bare 대입 미선언 오류 3백엔드 parity** — `x = 5`가 VM에서
  DefineGlobal 폴백으로 새 전역을 자동 선언하던 발산 수정
  (interp env.assign는 체인 미발견 시 UndefinedVariable, LLVM은
  컴파일 오류). store_name 폴백을 LoadGlobal 존재 검증+Pop+
  DefineGlobal 재정의로 변경 — 정상 전역/복합 대입(`x += v`)·
  push/pop 재바인딩 경로는 그대로 동작. `let`은 여전히 유일한
  선언 수단(최상위 let은 파서가 전 백엔드 거부 — 일관).
  bare_assign_undeclared_parity 회귀.
- [x] **호출 위치 이름 해석 우선순위 + builtin 재대입 3백엔드 parity** —
  interp/VM의 env 규약(지역/매개변수 > 사용자 fn(async 포함) >
  builtin > native)과 어긋나 LLVM이 builtin/native를 지역·사용자
  fn보다 먼저 매치하던 발산 일괄 수정.
  (1) `let len = 5`/`fn f(len)`/`fn len`/`fn print`/`async fn len`
  전부 — LLVM compile_call 재정렬(locals→mutable_globals→
  async_fns→funcs→builtin→native) + 신규 emit_slot_indirect_call
  (비스칼라 슬롯은 Value coerce 후 간접 호출 → co:raise).
  (2) 사용자 fn이 런타임 `co:*` 헬퍼와 심볼 충돌(`fn len`→`co:len`
  invalid redefinition, `fn get`/`fn raise` 등 잠재 전부) —
  mangle_fn 접두를 `co:`→`co:u.`로 변경(모든 참조가 funcs 맵
  경유라 일관).
  (3) builtin/native 이름의 bare 대입(`len = 5`, `print = 99`) —
  VM은 GetBuiltin이 globals를 우회해 `len(...)`가 섀도 후에도
  builtin을 호출하던 것을 compile_callee의 비별칭 builtin을
  LoadGlobal 경유로 교정 + lookup_global NAMES를 BUILTIN_NAMES
  전체(38)로 확장. LLVM은 builtin_shadow_slot이 assignable
  builtin/native 이름에 Value 박스 섀도 전역(@co:gN, null=미대입)을
  만들고, emit_shadow_value가 null 시 builtin thunk
  (emit_builtin_value)로 폴백 — 대입 실행 전후의 런타임 의미론이
  함수 컴파일 순서와 무관하게 정확. builtin_value_arity/
  emit_builtin_by_canon을 print/println/input/assert/cancel/
  is_done/select까지 확장(thunk ABI는 박스 채널).
  검증: `len=5` 후 읽기/호출/타입 변경/`+=`/print 재대입/함수 간
  순서(bb6 크래시 케이스 포함) 전부 3백엔드 의미론 일치.
  call_name_resolution_parity + builtin_rebind_parity 회귀.
  잔여 기록: 사용자 fn 이름 재대입(`helper = 5`)은 interp만 허용
  (env의 fn 바인딩을 덮어씀) — VM은 fn_names가 load_name보다
  우선이라 globals 폴백이 안 되고 LLVM도 funcs 우선 설계상
  미지원. spawn/__co_* 는 raw 인자 규약이라 섀도 제외.
- [x] **인덱스 키의 대상-의존 해석 3백엔드 parity** — 인터프리터
  eval_index는 객체 태그가 키 해석을 결정한다(맵=display 문자열
  정규화, 리스트/튜플/문자열/range=to_int — Int/Float/Char/Bool).
  VM은 Int 키만 받아 `l[true]`/`l[char(1)]`/`l[1.9]` 오류,
  `l[len]=v` append 발산. LLVM은 정적 VTy만으로 키 종류를
  정해야 해 `l[char(1)]` "index key must be an integer",
  `m[true]`→itoa(1)="1" 오조회, `m[1.9]`→"1" 오조회,
  `l[k]`(Value 박스 int) 오류로 발산.
  (1) VM index_get/index_set의 List/Tuple/Str/Range arm을
  Value::Int 매칭에서 임의 키+self.int_of(Int/Float/Char/Bool
  to_int 의미론)로 확장 — s[true]→s[1], l[char(2)]→l[2].
  List index_set의 `p==len → push` append도 제거 — 인터프리터
  index_assign은 len 위치를 OOB로 거절.
  (2) LLVM 신규 런타임 `co:key_to_int`(엄격 to_int — 문자열
  파싱 제외) + `co:index_load_key`/`co:index_slot_key` — 키
  박스와 대상 태그를 함께 봐 맵이면 display_str 정규화,
  아니면 key_to_int 위치 인덱스로 기존 index_load/
  index_slot_insert에 위임. emitter compile_index_key가
  IndexKey::{Static,Dyn} 반환 — Ptr/I64는 기존 정적 경로,
  I1/I32/F64/Value는 박스 후 Dyn. display_str 경유로
  비스칼라 키(리스트/맵 값)도 display 정규화돼 key_bytes의
  keytype 오류보다 parity가 넓어짐.
  검증: char/bool/float/Value 키 읽기·쓰기·문자열/튜플 인덱스
  전부 3백엔드 출력 일치, l["1"]·범위 밖 인덱스 오류 일관.
  dynamic_index_key_parity 회귀.
  잔여 기록: Dyn 키의 맵 분기는 display_str(전체 태그) 사용 —
  key_bytes(스칼라만)와 달리 리스트 키도 허용돼 interp의
  display_in 규약과 더 가까움. 정적 Ptr 키는 기존 keybytes
  경로 유지 — 비스칼라 정적 키는 VTy::Value로 이미 박스됨.
- [x] **`co run` LLVM 미포획 오류의 stdout 순서 수정** — `co:die`를
  printf+fflush 채널로 통일했으나 @main의 uncaught 블록이 자체
  `call i32 @puts`를 써서 lli JIT에서 여전히 메시지가 먼저
  출력되던 잔여 수정 — uncaught 경로를 co:die 호출로 교체
  (ret i32 1 대신 exit(1) — 종료 코드 동일). "before"→"bang"
  순서 보장. llvm_uncaught_error_stdout_order 회귀.
- [x] **`upper`/`lower` 라틴-1 보충 3백엔드 parity** — LLVM
  co:str_case가 ASCII만 변환해 "héllo".upper()→"HéLLO"
  발산(interp/VM의 Rust to_uppercase는 유니코드 전체).
  U+00C0–U+00FF은 UTF-8에서 lead 0xC3+trail 1바이트로
  인코딩되므로 lead==0xC3 감지 후 trail ±0x20 적용 —
  ×(0x97)/÷(0xB7)/ß(0x9F)/ÿ(0xBF, 대문자 Ÿ는 별도 코드포인트)는
  예외로 무변환. loop phi를 분기별 진입(ascii/latin1)으로
  재구성해 SSA 충돌 해소. 잔여: ß→"SS" 확장, Ÿ/İ 등
  Latin-1 밖 문자는 미지원(문서화).
  llvm_str_case_latin1_parity 회귀.
- [x] **interp `get` 메서드 초과 인자 거부 parity** — `m.get("a",9)`/
  `[1].get(0,5)`가 interp만 인자를 무시하고 값을 반환하던 발산 수정 —
  List/EnumVariant/Option/Result/Map 7개 get arm에 `args.len()!=1`
  가드 추가(VM/LLVM의 엄격 arity와 일치, 오류 메시지 형식 차이는
  기존 문서화 부류). get_parity 검증: Some(3).get(0)/m.get("a")
  정상 경로 무회귀.
  잔여 기록(문서화): interp는 builtin 메서드 전반에서 초과 인자를
  관용한다 — unwrap_or/or/map/filter/repeat/keys 등 ~31개
  args.first()/get() 사이트가 상한 미검사. VM은 엄격, LLVM은 대체로
  엄격하나 map은 관용. 리시버 타입별 arity 테이블 도입이 필요한
  별도 항목(사용자 impl 메서드와 이름 충돌 주의 — 전역 이름 테이블은
  불가, match arm 내부 검사가 필요).
  추가 잔여(해소됨): list.slice(a,b)·map.get 기본값은 이후
  3백엔드 모두 지원으로 확인 — slice(2,2)→""·역방위/음수 인덱스는
  균일 "index out of bounds"(메시지 텍스트 부류 차이만). 더 이상
  LLVM-상위집합 builtin 발산은 없다.
- [x] **메서드형 `.sort()` char 동질 리스트 3백엔드 parity** —
  함수형 sort(l)은 sort_values_impl/Builtin::Sort의 all_char
  분기로 char 리스트를 코드포인트 순 정렬했으나, 메서드형만
  인터프리터 eval.rs·VM interpreter.rs의 인라인 복사본에
  all_char 분기가 누락돼 "mixed" 오류로 거절하던 발산.
  양쪽 인라인 정렬에 all_char 분기 추가 — `[char(99),char(97)]
  .sort()`→[a,c] 메서드/함수형·3백엔드 일치. 혼합 계열 오류는
  기존대로. char_list_sort_method_parity 회귀.
- [x] **맵 리터럴 중복 키 3백엔드 parity** — `{"a":1,"b":2,"a":3}`
  에서 interp/LLVM은 첫 위치 유지+마지막 값 갱신({a:3,b:2})인데
  VM NewMap은 엔트리를 그대로 추가해 중복 보존·조회도 첫 값
  반환하던 발산. VM NewMap의 키 정규화 루프에 position 검색+
  값 교체 추가 — len/keys/순회/조회 전부 3백엔드 일치.
  map_literal_duplicate_key_parity 회귀.
  광범위 스윕 무발산 확인: Option/Result 메서드 전수, enum
  패턴/필드/동등성, impl 블록/상호 재귀, async spawn/await/
  cancel/throw 전파, assert 진위값·catchable, 범위 인덱싱/
  반복/경계, 문자열 유니코드 메서드(sub/find/len/chars/
  replace), 리터럴 이스케이프/진수 표기, input(), 맵 비문자열
  키·중첩 접근·삽입 순회, push/pop/append 변형, print/println
  표시(함수값 표기는 기존 문서화 3분기).
- [x] **튜플 인덱스 대입 3백엔드 parity** — `t[0] = 9`가 LLVM만
  허용(튜플을 변이)하던 발산 — interp index_assign("index-
  assignable (list or map)")·VM index_set은 거절. LLVM
  co:index_slot_insert의 seqI 분기를 tag5(리스트) 전용으로
  축소 — 태그7(튜플)은 badI "not indexable"로 거절. 읽기 경로
  co:index_slot/index_load는 튜플 계속 허용. co:index_store는
  호출자 없는 데드 코드 확인. 튜플 읽기·리스트 쓰기 무회귀.
- [x] **`env.assign` UndefinedVariable 메시지 교정** — `x = 5`
  (미선언 bare 대입) 오류가 "undefined variable: undefined: 1"
  (원시 SymbolId 노출)로 나오던 것을 assign_to에서
  symbols.resolve로 재해석해 "undefined variable: x"로 교정 —
  VM/LLVM 메시지와 일치. 정상 대입 경로 무회귀.
  광범위 스윕 무발산/일관 확인: 타입 변경 재대입은 기존 문서화
  (LLVM 정적 슬롯 거부), 루프 변수 스코프, match 부수효과/
  중첩 scrutinee, try 표현식의 리스트 리터럴 내부 사용·중첩
  재던지기, `??` 비문법 3백엔드 거부(VM만 () 관용 — 파서
  관용 잔여), let _/섀도잉, 비교 연산 전수(==/</<=/>=/!= 혼합
  타입), 비트 연산/시프트/단락 평가, 구조체 중첩 변이·필드
  오류, 메서드 arity, input(), assert 진위값.
- [x] **rvalue 수신자 변형 메서드 3백엔드 parity** —
  `[1,2].push(3)`/`{"a":1}.remove("a")`/`l[0].pop()` 등 비-Path
  수신자의 변형 메서드가 3분기였던 발산 해소. 인터프리터 규약:
  try_mutating_method는 단일 세그먼트 Path에만 적용 — rvalue는
  lookup_method로 내려가 push/append는 원본 불변의 함수형(새
  리스트 반환), pop/insert/remove는 메서드 없음 오류(맵은 키
  폴백 경유 "key not found"). VM은 Clone+MethodCall으로 사본만
  변형하고 Unit 반환(`[1,2].push(3)`→`()`)·`{"a":1}.remove` 성공·
  `l[0].pop()` 성공으로 발산.
  신규 opcode `MethodCallRV`(60) — compile_call의 Call{func:Field}
  경로와 Expr::MethodCall 경로 모두 비-Path 수신자를 MethodCallRV로
  하강(Clone 폐기). VM 디스패치는 수신자를 clone_value로 사본화 후
  call_method(rvalue=true): List push/append→새 리스트 반환,
  pop→unknown_method, Map insert/remove는 `if !rvalue` 가드로
  `_` 키 폴백으로 유도(키가 callable이면 호출 — interp와 동일).
  Path 수신자(`xs.push`/`m.insert`/`m.remove`) 변형 의미론 무회귀.
  struct 필드 수신자 `b.items.push(3)`·인덱스 수신자 `l[0].push(9)`도
  원본 불변 함수형으로 3백엔드 일치. LLVM은 rvalue 변형 메서드를
  컴파일 타임 거부(기존 문서화 부류 — 동작은 오류로 수렴).
  rvalue_receiver_method_parity 회귀.
- [x] **LLVM async 태스크 에러 래핑 parity** — 태스크 실패의
  await/drain 표면화가 3분기였던 발산 해소. 인터프리터 규약:
  await는 throw 값을 그대로 전달·런타임 오류는 "task failed: "+
  메시지로 래핑(task_result_into), drain은 throw에 "uncaught
  exception: " 추가(drain_tasks first_err). LLVM은 task err가
  박스 값뿐이라 throw/런타임 구분이 없어 await 런타임 오류가
  "division by zero"(래핑 없음)·drain throw가 "boom"으로 발산.
  추가로 try 미사용 프로그램에서 태스크 내 co:raise가
  exc_armed=0이라 co:die 즉시 종료해 태스크 에러 자체가
  기록되지 않던 문제도 함께 해소.
  구현: ① %co.task 필드11(err kind: 1=throw/2=런타임/3=취소
  사전래핑) + co:alloc 88→96, co:step errpath가 @co:exc_thrown을
  읽어 기록, patcherr(자식→부모 전파)도 kind 복사.
  ② @co:exc_thrown 전역 — emitter throw=1/assert·raise=2,
  catch 핸들러 진입 시 소비+클리어, 패턴 불일치 재전파 시 복원.
  ③ co:step이 resume 호출 동안 exc_armed를 저장/1설정/복원 —
  try 미사용 프로그램의 태스크 내 런타임 오류도 TaskResult::Err로
  기록(태스크 경계 자체가 핸들러).
  ④ co:task_wrap_err( await kind2 → "task failed: "+display 박스),
  co:drain_fmt(kind1 → "task failed: uncaught exception: "+display,
  kind2 → "task failed: "+display, kind3 → 원문) + @co:drain_err_kind.
  검증: await 런타임/throw/취소, drain throw(Int 42)/런타임,
  중첩 태스크 에러 전파, 태스크 내 try/catch, 정상 async —
  interp와 출력 완전 일치(VM은 div-zero 메시지 텍스트만 기존
  문서화 부류로 상이). llvm_async_task_error_wrapping_parity 회귀.
- [x] **LLVM 미해석 impl 메서드 동적 디스패치** — `self.m()`(impl
  메서드 내부 자기호출), `mk().m()`/`l[0].m()`/`o.unwrap().m()`
  등 정적 타입을 못 잡는 수신자의 impl 메서드 호출이 LLVM만
  "method call without resolved impl" 컴파일 오류로 죽던 발산
  해소 — interp/VM은 동적 디스패치라 원래 동작. builtin 이름
  매치 `_` 폴백 암에서 try_dyn_impl_dispatch 시도: impls 테이블의
  SymbolId>=900_000 타입 impl을 inherent 우선 2패스로 수집해
  (타입명, __co_impl_{i}_{j}) 후보 생성 → 수신자를 VTy::Value로
  박스 → 신규 런타임 co:dyn_type_name(구조체 tag6은
  co:struct_name, enum tag10은 elems[1] 타입명 박스, 그 외 빈
  문자열 @co:rt.empty) + co:strcmp 체인으로 런타임 타입명 비교,
  일치 후보의 __co_impl 키를 call_user_fn(수신자+인자). 결과는
  VTy::Value 박스로 alloca 슬롯 병합. 런타임 불일치 시
  co:raise(@co:rt.msg.nomethod)+emit_raise_divert — catchable
  "no method" 오류로 interp/VM의 lookup_method 실패와 수렴.
  union-typed 수신자(`if b {P} else {Q}`)는 런타임 타입명으로
  올바른 impl 선택. builtin/mutating 메서드명은 매치 암이 먼저
  잡으므로 기존 정적 경로 무회귀(impl 메서드가 builtin과 동명
  이면 builtin 의미론 유지 — 문서화 잔여). 미존재 메서드는 후보
  없음 → 기존 컴파일 오류 유지. dyn_impl_dispatch_parity 회귀.
- [x] **LLVM 미해석 메서드 호출의 런타임 오류화** — impl 후보가
  전혀 없는 메서드 호출(`m.entries()`, `p.nosuch()`)이 LLVM만
  컴파일 타임 Unsupported로 죽어 try/catch도 dead branch 회피도
  불가하던 발산 해소. interp 규약(수신자·인자 평가 → lookup_method
  실패 → UnknownMethod, catchable)에 맞춰 `_` 폴백 암의 None 경로를
  emit_missing_method로 교체: 수신자·인자 컴파일(부수효과 순서
  보존) → str_ptr("no method `{name}`") + co:raise +
  emit_raise_divert → 도달 불가 더미 값 반환. dyn dispatch의
  nomatch 경로도 정적 "no method `x`" 상수 대신 실제 메서드명
  인터닝으로 교체(@co:rt.msg.nomethod 제거). 미실행 분기의
  미해석 호출은 런타임에 도달하지 않아 오류 없음 — 인터프리터와
  동일. dyn_impl_dispatch_parity에 nosuch/catch/dead-branch
  케이스 추가.
- [x] **LLVM 연산자 타입 오류의 런타임화(catchable-ization)** —
  비수치 산술(`"ab"-"a"`, `'a'-'b'`), 잘못된 비트연산(`"a"*"b"`,
  `true&1`, `1.5<<1`, `~1.5`), 혼합 순서 비교(`1<"a"`, `'a'<100`,
  클로저 순서비교), 비수치 부정(`-"a"`, `~true`)이 LLVM만 컴파일
  타임 Type 오류로 죽어 try/catch·dead branch 회피가 불가하던
  발산 해소 — interp/VM은 전부 런타임 TypeMismatch(catchable).
  emit_type_error 헬퍼 추가: 피연산자 평가 코드는 이미 방출된
  상태에서 co:raise+emit_raise_divert → 도달 불가 더미 VTy::Value
  반환. emit_arith 타입 매치 `_` 암, emit_bitwise I1-shift·`_` 암,
  emit_comparison clos·`_` 암, compile_unary Neg·BitNot `_` 암
  총 7개 사이트를 컴파일 오류에서 런타임 raise로 전환.
  emit_missing_method와 동일 패턴(수신자/피연산자 평가 → raise).
  정상 연산(char concat·bool bitwise·혼합 수치·string repeat·
  list concat) 무회귀. 9케이스+dead branch+alive 3백엔드 출력
  완전 일치. type_error_catchable_parity 회귀.
- [x] **LLVM arity 오류의 런타임화(catchable-ization)** — 사용자
  fn/builtin/메서드/enum 생성자/클로저/네이티브의 인자 수 불일치가
  LLVM만 컴파일 타임 WrongArity로 죽어 try/catch·dead branch 회피가
  불가하던 발산 해소 — interp/VM은 인자 평가 후 런타임 WrongArity.
  emitter.rs의 WrongArity 사이트 28개 전수 전환: compiled 인자를
  받는 사이트는 emit_type_error 직접 반환, 미컴파일 HExpr args
  사이트(compile_enum_construct/emit_co_spawn/emit_string_method/
  compile_mutating_method)는 emit_arity_error로 인자 선평가 후
  raise(부수효과 순서 보존). builtin_arity 공통 검사는 bool 반환 +
  호출부 20곳 early-return으로 변경(emit-and-continue 시
  compiled[..n] 슬라이스 패닉 방지). `xs.push()` 0인자·print 가변
  인자 등 정상 경로 무회귀. arity_error_catchable_parity 회귀.
- [x] **LLVM 미정의 이름·필드 접근 오류의 런타임화 + 대입 평가 순서
  parity** — `nosuchfn()`/`nosuchvar`/`1.x`/`"s".x`/미선언 대입이
  LLVM만 UnknownFunction/Type 컴파일 오류로 죽던 발산 해소.
  compile_call 꼬리(미해석 호출)·Var 폴스루(미해석 변수)·Field
  비Value 수신자·Assign/AddAssign/compile_target_slot의
  "assignment to unknown variable" 3사이트를 emit_type_error로
  전환 — interp/VM의 UndefinedVariable 런타임 오류와 동일하게
  catchable. `=` 대입은 rhs 선컴파일 후 raise(interp Assign 규약),
  `+=`는 대상 선해석 실패라 rhs 미평가(interp AssignOp 규약) —
  부수효과 순서까지 일치시킴.
  추가로 VM compile_assign의 Index/Field arm 평가 순서를
  object→index→value에서 **value→object→index**로 수정 — interp
  Assign 규약(값 먼저 평가)과 불일치해 `xs[f()] = g()`의
  부수효과 순서가 뒤집히던 발산 해소(g()→f() 순으로 3백엔드 일치).
  정상 대입/복합 대입 무회귀. undefined_name_error_parity 회귀.
- [x] **LLVM 람다의 사용자 fn 캡처** — `|a,b| add(a,b)`처럼 람다 본문이
  사용자 fn/async fn을 참조하면 HIR 캡처 분석이 자유변수로 표시해
  "cannot capture unknown variable 'add'"로 죽던 발산 해소 —
  interp/VM은 호출 시점 이름 해석(late-binding)이라 원래 동작.
  compile_lambda의 캡처 스킵 목록에 funcs/async_fns 멤버십 검사
  추가(전역/builtin과 동일 규약 — 본문 호출은 compile_call이
  이름으로 해석). lambda_fn_capture_parity 회귀.
- [x] **rvalue/비변수 대입 대상의 3백엔드 parity** — `[1,2][0] = v`,
  `f()[i] = v`, `5 = v`, `p.x[0] = v`(Index 사슬 내 Field),
  `a::b = v` 및 `op=` 변형이 백엔드별로 3분기( interp 런타임 오류 /
  VM SetIndex가 임시 사본 변형으로 "성공" / LLVM 컴파일 오류)하던
  발산 해소. 근본 원인은 인터프리터 assign_to/update_indexed의
  대상 문법이 비대칭이라는 점 — Index 사슬의 object는 단일
  세그먼트 Path 또는 Index만 허용(Field 불가 — `p.x[0]=v`는
  "expected index target"), Field 사슬은 assign_to 재귀로
  Var/Index/Field 모두 허용.
  - co-bytecode: 신규 `Op::RuntimeError`(61, u16 상수 인덱스=
    메시지 문자열) — 컴파일 타임 판정 오류를 런타임 catchable
    오류로 방출. inst_size_at/disassembler/roundtrip 테스트 갱신.
  - co-vm: dispatch에 RuntimeError arm(const_name→VmError::Custom,
    route_error 경유로 catch 라우팅). compile_assign/compile_assign_op에
    index_obj_assignable/assign_target_ok predicate 추가 — 무효
    대상은 부수효과 보존 평가(값→인덱스→객체, op=는 읽기→값→연산→
    재평가) 후 RuntimeError 방출. `_` 대상(리터럴/Call/다중세그먼트
    Path)도 컴파일 오류 대신 동일 경로.
  - co-llvm: hir_index_chain_ok/hir_field_chain_ok/hir_assign_invalid/
    emit_invalid_assign_evals 추가 — compile_index_store(rhs 선평가
    후 raise), compile_index_arith(대상 읽기→rhs→연산 emit_add/
    emit_arith로 오류 우선순위 보존→재평가→raise), HStmt::Assign·
    HBinOp::Assign·복합대입 `_` 팔 3사이트를 emit_type_error로 전환.
    `p.x[0]=v`가 LLVM에서 허용되던 것도 interp 규약으로 교정.
  검증: `fv()[gi()] = gv()`의 값→인덱스→객체 부수효과 순서까지
  3백엔드 완전 일치, `mk().x += 1`의 연산-우선 오류, 유효 중첩
  (`xs[1][0]`, `o.inner.v`, `m["k"]["n"]`) 무회귀. 오류 메시지
  텍스트는 문서화 부류. rvalue_assign_target_parity 회귀.
  잔여 기록: 중첩 인덱스 대입(`ys[sa()][sb()] = sc()`)의 재평가
  횟수·순서는 인터프리터 copy-update 재귀(객체 사슬 재평가)와
  VM/LLVM 단일 평가가 구조적으로 상이 — 값 결과는 동일, 부수효과
  순서만 차이(대형 재설계 필요).
- [x] **스칼라 슬롯의 인덱스/필드 대입 세그폴트 (LLVM)** —
  `let x = 5; x.f = 1`/`x[0] = 1`(문자열·bool·float·스칼라 전역
  포함, `op=`·중첩 대상 변형)이 LLVM에서 `lli` 액세스 위반
  (0xC0000005)으로 크래시하던 버그. 근본 원인: `compile_target_slot`
  Var arm이 지역/전역 슬롯의 `ty`를 검사하지 않고 alloca를
  `load ptr` — i64 alloca의 비트를 포인터로 오독해 `co:field_slot`이
  쓰레기 주소를 역참조. ptr은 타입리스라 LLVM 검증기도 못 잡았다.
  - co-llvm: Var arm을 재구성 — locals는 `slot.ty != VTy::Value`면
    `emit_type_error("index/field assignment target is not a
    collection")`(catchable), Value 슬롯만 `load ptr`. 스칼라
    가변 전역도 동일 오류(기존엔 Value 필터에 걸려 "undefined
    variable"로 오보). shadow/builtin 섀도 경로는 Value 전용이라
    영향 없음.
  검증: 스칼라 4타입×(필드/인덱스)×(= / +=) + `x.f[0]` +
  `static G: i64` 전역 10케이스 + 유효 `xs[0]=7` 회귀 — 전부
  3백엔드 catchable 오류로 수렴(메시지 텍스트는 문서화 부류).
  인덱스 읽기(`x[0]`)/필드 읽기(`x.f`)/mutating 메서드(`x.push`)는
  기존에도 런타임 오류로 정상 — 동일 패턴 추가 경로 없음 확인.
  scalar_assign_target_is_catchable_parity 회귀.
- [x] **match 리터럴/range 패턴의 3백엔드 parity** — 두 축 발산 해소.
  (1) 리터럴 패턴: 박스(Value) 스크루티니에 리터럴 패턴을 쓰면 LLVM이
  coerce→unbox_*로 내려가 비문자열 박스는 명시 오류, 문자열 패턴은
  태그4 가정의 payload 포인터로 strcmp해 **세그폴트**(0xC0000005) —
  `match v { "a" => }`(v=int 박스), `match v { 1 => }`(v=문자열 박스)
  크래시. 신규 emit_boxed_lit_eq: %co.value 태그(field0)/aux(field1)/
  payload(field2)를 읽어 태그별 비교 — String은 tag4+select 가드
  strcmp(비tag4는 @co:rt.empty 폴백, speculation 안전), Int↔Float은
  bitcast+sitofp 교차 비교(인터프리터 Value PartialEq와 동일),
  Bool/Char은 태그 완전 일치. 스칼라 scrutinee도 종류 규칙으로 교정 —
  Bool!=Int/Char!=Int은 false, Int↔Float만 f64 교차 비교(기존은
  scrutinee 타입으로 coerce해 `match 1 {1.5=>}`가 fptosi 절단으로
  오매치, `match true {1=>}`가 zext 확장으로 오매치).
  (2) range 패턴: 인터프리터는 lo/hi 평가 후 scrutinee→lo→hi 순
  to_int 변환(Int/Float 절단·포화/Char/Bool→i64)해 정수 비교 —
  VM은 원시 Ge/Le로 Bool/Char scrutinee을 "cannot apply numeric
  operation" 오류, float 경계(-0.5 vs 0..1, 2.0 vs 1.5..2.5)에서
  의미론 발산, LLVM은 비수치 scrutinee 컴파일 오류 + 원시 타입 비교.
  - co-bytecode: 신규 `Op::ToInt`(62, 무피연산자) — VM dispatch가
    int_of(to_int 의미론)로 변환. compile_pattern Pat::Range를
    lo/hi 사전 슬롯 평가 + scrutinee→lo→hi 순 ToInt 후 정수 비교로
    재작성(hi 변환 불가도 인터프리터처럼 오류 — 단락 평가 스킵 방지).
  - co-llvm: emit_range_to_int — I64/F64(co:f64_to_i64_sat)/I1(zext)/
    I32(sext)/Value(co:unbox_i64, 태그0-3만)/Ptr(emit_type_error
    catchable) → i64 후 emit_comparison. 변환 순서 scrutinee→lo→hi로
    오류 우선순위 일치.
  검증: 박스 5타입×리터럴 + Int↔Float 교차(`2.0` 요소가 `2` 암에
  매치) + Bool!=Int + range float 경계/문자열 오류 + for-in 박스 —
  3백엔드 출력 완전 일치(비철저 오류 메시지도 수렴).
  match_literal_and_range_pattern_parity 회귀.
  잔여 기록: Pat::Lit의 비리터럴 식 평가 순서, unit `()` 패턴의
  LLVM 표현 차이(빈 튜플 박스)는 기존 문서화 부류.
- [x] **impl 메서드 self 값 의미론 parity (VM)** — `self.x = ...` 변형이
  호출자의 원본에 새던 VM 발산 해소. VM은 수신자를 힙 인덱스 그대로
  `self` 첫 인자로 전달해 `SetField`가 원본 `Obj::Struct`를 제자리
  변형 — `c.inc(); c.get()`이 VM만 10/11/11, interp/LLVM은 10/11/10.
  `call_user_method`에서 `clone_value(*receiver)`로 깊은 복사본을
  전달하도록 교정(인터프리터의 obj.clone()과 동일 규약). enum 수신자도
  clone_value가 재귀 복사하므로 동일 적용. 회귀 테스트
  method_self_is_by_value_parity.
  잔여 기록: self.items.push(x)처럼 self의 필드 경로 변형 메서드는
  "Path 수신자만 변형" 규약상 원본 미변형 — 3백엔드 동일 확인.
- [x] **for 순회 변수 의미론 + 루프 내 람다 캡처/alloca 호이스트 (LLVM)** —
  세 결함을 한 묶음으로 해소.
  (1) for 변수 재할당 발산: desugar_for_loop가 사용자 변수를 카운터로
  사용해 `for i in 0..3 { i = i + 10 }`이 LLVM만 10 출력 후 조기 종료
  (interp/VM은 10/11/12 — 순회 변수는 반복마다 새 바인딩). 숨은 카운터
  `__co_for_i_N` + while 본문 선두 `let v = cnt`(반복별 바인딩)로
  재작성 — continue 스텝도 카운터 대상. HIR desugar만 변경이라
  interp(AST)/VM(bytecode) 무영향.
  (2) 루프 내 람다 캡처 발산/무한루프: ByRef 캡처 승격이 본문 emit
  도중 일어나면 이미 출력된 조건 블록의 load가 옛 alloca를 읽어
  변이가 조건에 미반영 → `while i<2 { let f=|x|x+i; i=i+1 }` 무한루프.
  pre_promote_* 계열로 루프 진입 전 선승격을 추가하되, **루프 내부
  바인딩**(let/for 변수/매치 패턴 — hir_loop_bound_names 수집)은 제외:
  이들의 중간 승격은 셀 할당 IR이 루프 안에 위치해 자연히 반복별
  셀이 된다. 공유 셀(루프 밖 변수)은 계속 루프 전 승격 — while
  클로저가 반복 간 변이를 공유하는 interp 의미론 유지.
  (3) 분기 구조 dominance: if/match/try/`&&`/`||`의 분기 안에서 처음
  승격된 셀 SSA가 형제 분기·병합점을 지배하지 못해 "Instruction does
  not dominate all uses" — pre_promote_if/match/try/logical_rhs로
  분기 진입 전 선승격 추가.
  (4) **스택 오버플로**: `let`/매치 바인딩/혼합 슬롯 등의 alloca가
  루프 본문 안에 방출돼 반복마다 스택 소비 — 300만 회 `while`의
  `let x = i`가 LLVM만 0xC00000FD 크래시. 모든 비프롤로그 alloca를
  deferred_allocas로 모아 render_function_tail이 entry 블록
  프롤로그 직후(entry_alloca_pos)에 삽입 — 함수당 1회 할당.
  heap_cells를 HashSet→HashMap(name→cell SSA)으로 바꿔 scope_restore
  merge-back이 "현재 슬롯이 진짜 셀"일 때만 복원 — 블록 섀도가 같은
  SymbolId를 덮어쓴 경우 섀도 alloca를 셀로 오인하던 회귀 교정.
  검증: for 재할당(10/11/12), 반복별 캡처(3/4, 1/11/21, 중첩 0/1/10/11),
  while 공유 캡처(13×3), if/match/try/&&/|| 분기 캡처, 200만 회
  루프-let — 전부 3백엔드 출력 완전 일치.
  for_loop_binding_and_capture_parity + loop_let_alloca_hoisting_parity
  회귀.
  잔여 기록: 블록 스코프 안에서 승격된 변수가 루프를 벗어나면
  heap_cells에 stale 셀명이 남아 같은 이름의 후속 바인딩이 재승격을
  건너뜀(기존 HashSet 시절부터의 구조적 한계 — 드묾). 오류 메시지
  텍스트 차이는 문서화 부류.
- [x] **스칼라 반환 함수의 unit 꼬리 fallthrough parity (LLVM)** —
  꼬리 위치 `if`는 문장(Stmt::If)이라 값-생산 문이 아니므로,
  `fn f(n:Int)->Int { if c { return n } }`처럼 본문에 Expr/Match/
  block.expr가 없는 함수는 interp/VM에서 `()`를 반환한다. 과거 LLVM은
  이런 본문에 `ret i64 0`을 방출해 `()` 대신 0을 돌려줬고, 그 0이
  `fib(n-1)+fib(n-2)` 같은 산술에 흘러 재귀 함수가 조용히 "성공"하는
  3백엔드 발산이 있었다. fn_ret_boxed 등록부에
  `body_falls_through_to_unit`(emit_value_block 꼬리 규약과 동일
  판정: block.expr 없음 + Expr/Match 문 없음 → unit 가능) 조건을
  추가해 이런 함수도 boxed-return 규약을 타게 했다 — 꼬리 없는 본문이
  unit 박스(빈 튜플)를 반환하고 호출부가 VTy::Value로 복원하므로
  println "()"·산술 타입 오류·try/catch 포획이 interp/VM과 일치.
  명시적 `return expr` 경로도 emit_argbuf_ret로 박스되어 투명.
  일반/impl 메서드 등록부 모두 적용, 람다는 기존 boxed 규약.
  unit_tail_fallthrough_parity 회귀 테스트 — 조기 return·조건부
  fallthrough·메서드·`early()+1` 언박스·fib unit-산술 catchable 오류.
  cargo test --workspace 71그룹 통과.
- [x] **분해 let/for 패턴 언어 기능 추가 (파서 desugar)** —
  `let (a, b) = e`, `let [a, b] = e`, `for (k, v) in it`,
  `for (a, (b, c)) in it` 형태의 irrefutable 분해 패턴을 신규 지원.
  AST/백엔드 변경 없이 파서가 desugar한다:
  `let (a,b) = e` → `let __co_dst_N = e` + 잎별
  `let name = __co_dst_N[i][j]` let 문장들(값 1회 평가 보장).
  `for (k,v) in it` → 합성 순회 변수 `__co_forv_N` + 본문 선두에
  동일한 인덱스 바인딩 let 삽입(본문 블록이 반복마다 실행되므로
  반복별 새 바인딩 의미론 유지). 중첩 튜플·`_` 와일드카드·
  `let mut`·타입 주석(`: (Int, Int)`은 임시 변수에 부착)·후행
  콤마·빈 패턴 `()` 지원. for 표현식(`let r = for (a,b) in ...`)
  도 동일 desugar.
  구현: TokenStream에 pending_stmts(분해 let의 후속 let 보관)·
  fresh_ctr 추가, parse_dst_pattern/dst_leaves/dst_index_expr/
  dst_bind_stmts/destructure_let/parse_for_binding 공유 헬퍼 —
  PrattParser·ItemParser 양쪽 parse_let/parse_for/parse_for_expr에
  적용, 4개 블록 파싱 루프가 매 문장 뒤 pending_stmts를 drain.
  parse_stmt_source(REPL/단일 문장 API)는 후속 바인딩을 표현할 수
  없어 분해 let에 명시 ParseError 반환(for 패턴은 본문 내장이라
  정상 동작). 맵/블록 판별 백트래킹(restore)은 문장 파싱을 포함하지
  않아 pending 오염 없음.
  검증: 튜플/리스트 분해, 중첩, 와일드카드, 맵 순회 (k,v),
  비튜플 원소 순회 오류 catchable, 비튜플 RHS 오류 catchable —
  3백엔드 출력 완전 일치. destructuring_let_and_for_parity 회귀.
  cargo test --workspace 전부 통과.
  참고: match 가드(`when`)·문자열 보간(`${expr}`)은 기존에 이미
  3백엔드 동작 확인 — 추가 작업 불필요.
- [x] **삼항 연산자 `cond ? a : b` + `in` 멤버십 연산 언어 기능 추가** —
  둘 다 파서 수준 desugar이라 백엔드 변경 없이 3백엔드 parity.
  (1) 삼항: `?`는 OperatorId가 아닌 TokenKind::Question이라
  current_op 루프에 안 잡혔고, 후위 `?`는 미구현 try 연산자 자리라
  UnexpectedToken 오류만 냈다. 후위 `?` 암을 제거하고 parse_expr
  루프에 우선순위 2(대입=1 위·범위=3 아래)·우결합 분기를 추가해
  IfExpr로 desugar — then_branch는 Expr 문 하나의 Block,
  else_branch는 식 그대로(if-else-if 체인과 동일 표현). 중간 식은
  parse_expr(0)(`:`에서 자연 종료), else는 parse_expr(2)로
  우결합(`a ? b : c ? d : e` → `a ? b : (c ? d : e)`).
  `x = c ? a : b`→`x = (c?a:b)`, `a || c ? x : y`→`(a||c)?x:y`
  우선순위 검증. 채택되지 않은 분기 부수효과 미실행(if 의미론).
  `expr?` 단독은 삼항 중간 식 기대 ExpectedExpression으로 실패
  (기존 UnexpectedToken에서 메시지만 변경 — 여전히 파스 오류).
  (2) `x in coll` 멤버십: `coll.contains(x)` 메서드 호출로 desugar
  (contains는 리스트/맵/문자열에 이미 존재·3백엔드 동작 확인).
  우선순위는 비교 연산(==)과 동일(9)·좌결합 — `2 in xs == true`는
  `(2 in xs) == true`. `for x in it`의 IN은 바인딩 문법이 별도
  소비하므로 충돌 없고 for 본문 안 `in` 식도 정상.
  ternary_operator_parity + in_membership_operator_parity 회귀,
  cargo test --workspace 71그룹 통과(cli 194테스트).
- [x] **다중 대입 `a, b = rhs` 언어 기능 추가 (파서 desugar)** —
  `ident (, ident)* = rhs` 패턴의 식 문장을 `let __co_mt_N = (rhs)`
  + 대상별 `name = __co_mt_N[i]` 대입으로 desugar(pending_stmts
  경로 재사용 — 분해 let과 동일). 우변 쉼표 나열은 Expr::Tuple로
  감싸 `a, b = b, a` 스왑 지원, 단일 값(`c, d = pair()`)도 튜플
  인덱싱으로 동작. 대상 수 ≠ 튜플 길이면 인덱스 오류로 catchable.
  스캔은 토큰 위치 복원(mark/restore)으로 비패턴(`f(a), g(b)` 등)을
  일반 식으로 폴백 — 백엔드 변경 없이 3백엔드 parity.
  PrattParser::parse_expr_stmt/try_multi_assign 신규 — ItemParser의
  `_` arm도 동일 메서드 호출로 함수 본문·중첩 블록(if/while) 모두
  커버. multi_assign_parity 회귀.
- [x] **비교 연산 체인 `a < b < c` 언어 기능 추가 (파서 desugar)** —
  같은 우선순위 비교가 연속하면 `(a<b) && (b<c)`로 desugar
  (Python 의미론). `==`/`!=`(9)와 `<`계열(10)은 별도 우선순위라
  혼합(`a < b == c`)은 기존 규칙 유지 — 회귀 위험 차단.
  체인 중간 피연산자는 결과에 두 번 나타나므로 expr_is_pure
  화이트리스트(리터럴/경로/필드/인덱스/튜플·배열·맵/이항·단항/
  범위/람다 — 호출·대입·제어흐름·await 등 제외)로 순수성 검사,
  비순수면 기존 좌결합 `((a<b)<c)` 폴백으로 동일 AST 보장.
  rhs는 우선순위 11로 파싱해 비교 연산자가 중간 식에 흡수되지
  않게 함. 참고: 구 동작 `(a<b)<c`는 Bool<Int 비교라 사실상
  항상 타입 오류였으므로 의미 변경은 신규 기능 그 자체.
  comparison_chain_parity 회귀.
- [x] **`??` 널 병합 연산자 언어 기능 추가 (파서 desugar)** —
  QUEST_QUEST에 우선순위 2 부여(대입 위·범위 아래)·우결합.
  `a ?? b`를 `match a { Some(v) => v, _ => b }`로 desugar —
  unwrap_or 같은 메서드 호출은 인자를 eager 평가해 b의
  부수효과가 항상 실행되므로 부적합, match는 None일 때만 b를
  평가해 ?? 지연 의미론 보존. 비-Option 수신자는 `_` 팔이 b
  반환, Some(Some(x))는 한 단계만 언랩. `a ?? b ?? c` 우결합,
  `x = a ?? b`, `a ?? 2 + 3`(rhs가 `+` 포함) 검증.
  null_coalescing_parity 회귀.
- [x] **선행 보간 홀 버그 수정 — `"${a} ${b}"` 타입 오류** —
  문자열 보간은 청크를 `+`로 잇는 렉서 desugar인데, 문자열이 홀로
  시작하면 첫 토큰이 문자열 리터럴이 아니라 `Int + String` 연산이
  되어 3백엔드 모두 타입 오류("expected addable types" 등 — parity는
  있었으나 기능 자체가 깨져 있던 버그). `"x ${a} y"`는 선행 문자열
  청크가 있어 우연히 동작했고 `"${a}"` 단독은 String이 아닌 Int를
  산출하는 잠재 타입 버그도 있었다. scan_double_quoted 끝에서 첫
  토큰이 String 리터럴이 아니면 `"" +`를 앞에 붙여 보간 결과가
  항상 String이 되게 수정. co-lexer 테스트 2건(토큰 스트림 단정)
  새 동작에 맞게 갱신.
- [x] **`break <expr>` 값 전파 완성 + for-desugar 제거 (LLVM 무한루프 수정)** —
  `break(99)`가 for 루프 안에서 LLVM 타임아웃(exit 143)이던 근본 원인은
  HIR `desugar_for_loop`의 `rewrite_loop_jumps`가 `Statement::Break`를
  `{ __brk = true; break }`(value: None)로 재작성해 값을 버리고,
  done-flag 경로가 루프를 정상 이탈시키지 못한 것. for-desugar 자체가
  expr/stmt 구분을 지워 `let f = for i in 0..5 {...}`가 LLVM에서 `()`를
  반환하는 기존 결함도 있었다. LLVM `emit_for`/`emit_for_collect`가
  range·일반 이터러블을 네이티브 처리하고 MIR도 `HStmt::For`를
  IterNext로 하강하므로 desugar는 레거시 — `desugar_stmt`의 For arm이
  더 이상 `desugar_for_loop`를 호출하지 않게 하고 `desugar_for_loop`/
  `rewrite_loop_jumps`/`fresh_name`/`for_loops_desugared` 삭제.
  co-hir 테스트 4건을 For 보존 단정으로 갱신, co-mir 테스트의
  `HStmt::Break` 초기자에 `value: None` 추가, co-lint
  `unreachable_code_after_break_in_loop`는 `break;` 세미콜론 형태로
  갱신(`break\nprint(1)`은 `return`과 동일하게 다음 식을 break 값으로
  소비하는 기존 문법 특성). 추가로 LLVM `emit_for`(range 경로)가
  사용자 변수를 카운터로 직접 써 `i = i + 10` 본문 재할당이 반복을
  조기 종료시키던 발산을 숨은 `cnt_alloca` + 반복당 `store cnt→var`
  바인딩으로 교정(emit_for_collect와 동일 구조). lint
  `stmt_terminates`가 `Stmt::Expr(Expr::Break/Return)` 식 문장 형태도
  종료로 인식하도록 보강. break_value_parity 회귀 — for/while/loop·
  컬렉션 for·중첩·for-표현식 값·비-break 최종 반복 값 모두 3백엔드
  완전 일치. cargo test --workspace 73그룹 통과(cli 198테스트).
- [x] **VM GC가 태스크 Err.thrown 힙 값을 mark하지 않던 크래시 수정** —
  `async fn` 태스크가 `throw [1,2,3]`처럼 힙 객체를 던지고 완료된 뒤
  GC가 돌면(1024 할당 임계), mark-sweep이 `Obj::Task.result`의
  `Some(Err(TaskError{thrown}))` 페이로드를 추적하지 않아 throw된
  리스트가 sweep됨 → 이후 `await t` 재throw가 "dangling heap handle"
  패닉으로 VM 프로세스 크래시(재현: failer 태스크 + worker 태스크의
  5000회 리스트 할당 + await — 수정 전 co-vm heap.rs:59 패닉 확인,
  수정 후 3회 연속 정상). heap.rs의 Task mark arm을 Ok/Err 양쪽
  페이로드 추적으로 교정. co-vm heap 단위 테스트
  task_error_thrown_value_survives_gc + cli
  task_thrown_heap_value_survives_gc_across_backends 회귀(3백엔드
  "10000/[1, 2, 3]/1" 일치).
- [x] **인터프리터 try/catch가 비-throw 제어 흐름을 삼키던 발산 수정** —
  `break <expr>`/`continue`/`return` 같은 "식 위치" 제어문은
  `Err(RuntimeError::Control(...))`로 전파되는데(Stmt 위치는
  `Ok(ControlFlow)` 경로라 정상이었음), `Expr::Try` 평가의
  `Err(e)` catch-all이 Control(Break/Continue/Return)까지
  `e.to_string()`으로 변환해 catch 바인딩에 넘기고 핸들러 값을
  반환 — `try { break(77) } catch e { -1 }`이 루프를 탈출하지 않고
  `-1`을 내며 계속 진행(VM/LLVM은 정상 전파, 실제 출력 발산:
  interp `-1,10,12,...,()` vs vm/llvm `77`). Throw 전용 Err 암
  뒤에 `Err(RuntimeError::Control(cf)) => Err(...)` 재전파 암을
  추가해 비-Throw 제어 흐름은 catch를 우회. control_flow_
  through_try_parity 회귀 — try 내 return/continue, 중첩 try의
  break 값, catch 핸들러 내 break까지 3백엔드 라인 일치.
- [x] **인터프리터 break/continue의 함수 경계 누수 수정** —
  `fn f() { break 5 }`처럼 루프 없이 함수 본문에 break가 있으면
  VM/LLVM은 컴파일 타임에 거부하지만 인터프리터는
  `call_value` 경계가 `ControlFlow::Return`만 회수해 Break/Continue가
  호출자의 루프를 탈출(출력 발산). 두 가지로 수정:
  (1) `call_value`의 Func/Closure 경계에 Break/Continue →
  `RuntimeError::Other("break/continue outside of a loop")` 차단 암
  추가(런타임 안전망); (2) `control_flow_check` 모듈 신규 —
  exec_program에서 async_desugar **후**·실행 전에 프로그램 전체를
  순회하며 함수/람다 경계별 루프 깊이를 추적, depth 0의
  break/continue를 거부. 실행 전 실패라 try/catch로 포획 불가 —
  VM/LLVM 컴파일 오류와 동등 의미론(오류 메시지 텍스트만 상이).
  람다는 별도 경계(`|| break`는 바깥 루프 안에 정의돼도 거부),
  CallBlock은 인라인 평가라 같은 depth 유지, async+await 루프 내
  break는 desugar 후에도 정상 통과 확인. break_outside_loop_
  rejected_parity 회귀 — 5개 거부 케이스(함수 본문 break/continue,
  try 안 break, 람다 경계 break, 최상위 break) + 정상 케이스
  3백엔드 일치.
- [x] **숫자 리터럴 형태 확장** — `1_000_000` 언더스코어 구분자와
  `.5` 선행 소수점 float 추가(기존엔 3백엔드 동일 파스 오류):
  (1) co-lexer `read_number`가 숫자 사이 `_`를 진법별 후행 숫자
  검증과 함께 소비(1__2·1_·_1 거부 유지), `parse_number`가 `_`를
  제거 후 파싱 — 10진/16진/8진/2진/지수부 모두 지원(0xFF_AA,
  1_0.5_0e1_0). (2) `.5`는 렉서가 Dot+Int로 내므로 파서
  `parse_nud_primary`에 Dot arm 추가 — 표현식 시작 위치의
  Dot+Int를 LitKind::Float으로 합성. `e.0` enum 위치 필드 접근은
  parse_postfix 경로라 무영향(회귀 테스트로 확인), `is_expr_start`에
  Dot 추가해 `return .5`도 동작. numeric_literal_forms_parity 회귀.
- [x] **튜플 위치 필드 접근 `t.0`/`t.0.1`** — enum variant의 `.0`과
  동일 규칙으로 튜플 수신자도 숫자 필드명을 위치 인덱스로 해석:
  interp `eval_field`에 `Value::Tuple` 암(숫자→인덱스, 비숫자→
  "cannot access field on tuple" 오류), VM `index_get`에
  `(Tuple, Str)+field_access` 암 — 반드시 일반 `(Tuple, k)` 암보다
  앞에 배치(그 암은 int_of로 Str 키를 먼저 거부), LLVM
  `co:field_load`에 태그7 분기 + `co:parse_field_idx` 헬퍼 추가
  (RT_CORE 공유라 native/wasm 동시 적용, 비숫자 필드는
  `co:rt.msg.tupfld` raise). `t.0.1` 연쇄는 렉서가 `0.1`을 float로
  묶는 모호성이 있어 파서 `parse_postfix`가 float 텍스트를
  "정수부.소수부" 두 필드로 분해(`1.5e3` 등 비순수 소수부는 분해
  불가로 기존 동작 유지). `t.x`/`t.5`/`xs.0`(리스트는 여전히
  오류)/`t.0=9` 대입은 전부 오류로 수렴. tuple_positional_
  field_access_parity 회귀.
- [x] **리스트 슬라이스 `xs[a:b]` + `mut` 파라미터** — `xs[a:b]`는
  파서 desugar로 `xs.slice(a, b)` 메서드 호출(열린 끝은
  `xs.len()`/0 리터럴로 채움, `xs[a:b:c]` step은 파스 오류 유지).
  리스트 `.slice`는 interp eval.rs·VM interpreter.rs·LLVM
  `co:slice_value`(RT_CORE)에 추가 — 문자열은 co:str_sub 위임,
  리스트는 clone_slot 깊은 복사 부분 리스트, 부호 없는 비교로
  `as usize` 랩 의미론(음수→oob) 재현. `mut` 파라미터는 파서가
  수식자를 허용·무시(모든 바인딩 재할당 가능이라 의미 차이 없음).
  **수반 수정**: co:to_int이 문자열을 파싱해 `"x".sub("0","2")`·
  `xs["0":"2"]`가 LLVM만 성공하던 선행 발산 — `co:to_int_strict`
  (문자열 거부) 추가해 메서드 인자 경로(sub/slice/repeat/slice)에
  적용, `int("42")` 내장은 co:to_int 유지. list_slice_and_mut_param_parity,
  slice_error_parity 회귀.
- [x] **함수형 `len()` 엄격성 parity** — `len('a')`는 인터프리터만
  Char→1을 반환하던 발산(VM/LLVM은 거부)을 interp builtin_len의
  Char 암 제거로 해소. `len(struct)`는 LLVM만 tag6 맵의
  `__struct__` 마커를 빼고 필드 수를 반환하던 발산 — `co:len_fn`에
  구조체 마커 검사 추가(메서드 `.len()`은 co:len 그대로 필드 수
  반환 — 3백엔드 parity 유지). 잔여 한계: 사용자가 `__struct__`를
  첫 키로 가진 일반 맵을 만들면 LLVM이 구조체로 오인 — co:len/
  struct_name 등 기존 경로도 동일 휴리스틱이라 구조체=맵 표현의
  문서화된 제약(별도 struct 태그는 대형 리팩터). len_function_strictness_parity 회귀.
- [x] **이종 컬렉션 원소 동적 디스패치 parity** — LLVM
  `expr_elem_type_name_sym`이 Array/Map 리터럴의 **첫 원소** 타입만으로
  원소 타입을 추론해 `[P{..}, Q{..}]` 순회·인덱스 수신자의 `e.show()`가
  첫 impl로 정적 고정(출력 P,P)되던 발산 — 인터프리터/VM은 런타임
  타입별 동적 디스패치(P,Q). Array/Map arm을 "모든 원소가 같은 타입
  심볼일 때만" 기록으로 수정(이종·비추론 원소는 미기록 →
  try_dyn_impl_dispatch 폴백). 동질 `[P,P]`는 기존 정적 경로 유지.
  heterogeneous_list_dynamic_dispatch_parity 회귀(리스트 for/인덱스/
  동질 리스트/이종 맵 값 7라인).
- [x] **함수값 display 3백엔드 통일** — 구 표기(tree `fn(name)`/
  `closure`/`builtin(name)`, VM `<closure fn #N>`/`<fn #N>`/
  `<builtin name>`, LLVM 전부 `closure`)를 interp 규약으로 수렴.
  VM: `Obj::Closure`에 FunctionProto.name 스냅샷을 추가해
  `<lambda>`→`closure`, 네임드→`fn(name)`, Builtin→`builtin(name)`.
  LLVM: emitter가 `co:closure_display_name(i64 idx)` 헬퍼를 생성 —
  클로저 레지스트리 인덱스로 객체를 찾아 fnptr(field 2)을
  `co:thunk.N`/`co:bthunk.N` 주소와 icmp 비교해 `fn(name)`/
  `builtin(name)` 상수 반환, 람다/미등록은 null→"closure" 폴백.
  emit_fn_value/emit_builtin_value가 신규 thunk 큐잉 시
  closure_display_pairs에 (라벨, 표시문자열)을 기록
  (emit_*_thunks의 mem::take 이후에도 보존). print_value(네이티브/
  wasm)·display_str의 태그13 경로와 emit_native 직접 경로 모두
  동일 헬퍼 경유 — 리스트/맵/반환값 경유 박스 표시도 parity.
  function_value_display_parity 회귀(3백엔드 동일 출력 검증).
- [x] **VM 튜플 패턴 match 표현식 위치 스택 오염** —
  `co-bytecode` `compile_pattern`의 `Pat::Tuple` len 검사 후 stale
  `Op::Pop`("consume true" 주석)이 JumpIfFalse의 bool 소비 이후에도
  방출돼 호출자 스택을 하나 깎음 — `println(match (1,2){(a,b)=>..})`
  같은 표현식 위치에서 "cannot call a int value" 런타임 오류
  (문장 위치는 빈 스택 pop이 무시돼 잠복). Pop 제거로 해소 —
  튜플 패턴의 리터럴/중첩/다중 암/guard 없는 전체 경로 3백엔드 parity.
  tuple_pattern_match_expr_position_parity 회귀.
- [x] **LLVM 재귀 깊이 제한** — `deep(200000)`이 0xC00000FD 크래시하던
  것을 `co:check_stack` 가드로 해소. 방출 헤더(네이티브 전용,
  uses_rt 무관)에 `@co:stack_base`+`co:check_stack()` 정의 —
  `llvm.stacksave` 실측 SP를 첫 호출 기준선과 비교해 8MB 초과 시
  printf+exit(1) "stack overflow". emit_function/emit_lambda_function
  프롤로그가 매 호출 시 검사 — 예외 longjmp가 epilogue를 건너뛰어도
  SP는 자동 복원되므로 카운터 누수 없음. @exit declare를 prelude에서
  헤더로 이동(중복 declare는 llvm-as redefinition 오류). wasm은 자체
  스택 모델이라 미적용. lli 경로는 10MB 스택 예약, `co build` 링크는
  `/STACK:33554432,1048576` 추가로 가드가 크래시 전에 발동.
  실측: ~13만 프레임(프레임 ~64B)에서 clean 종료, 5만 재귀/상호
  재귀/람다 재귀/try-throw 5000중첩은 정상 — interp(8192)/VM
  한도와의 정확한 깊이 일치는 자원 차이로 문서화 유지.
  llvm_deep_recursion_fails_gracefully 회귀.
- [x] **LLVM 네이티브 println이 Windows에서 CRLF 출력** — 해소.
  UCRT 텍스트 모드 stdout이 printf의 \n을 \r\n으로 변환하던 것을,
  `main()` 프롤로그에서 `GetModuleHandleA("ucrtbase.dll")` →
  `GetProcAddress("_setmode")`로 `&glob0 = stdin/stdout/stderr`를
  반복하며 `_setmode(fd, 32768 /*_O_BINARY*/)` 호출 — UCRT lowio fd
  모드를 직접 전환해 printf 경로 포함 모든 출력이 LF로 통일. 직접
  `declare i32 @_setmode` 링크 방식은 라이브러리 미해석/ABI 문제로
  동적 해결로 우회. Windows 타깃만 방출(`is_windows_target`), wasm/
  Linux는 기존 경로 유지. `_setmode` 부재 시 무시(포팅성). 네이티브
  exe·`co run --backend llvm`(lli)·`--release`(-O2) 전부 od 검증으로
  `\n` 확인, 내장 개행 포함 문자열·async·try/catch 출력 무회귀.
  루프 SSA `%sr{i}` 이름이 `_setmode` 호출 결과 `%sr0`과 충돌해
  `crlfN`으로 개명.
- [x] **LLVM 전역 변수 mutating 메서드/메서드 수신자 parity** — 두 발산
  수정: (1) `static L: List<Int>`의 `L.push(v)`/`pop`/`append`/
  `m.insert`/`remove`가 LLVM에서 "unknown variable" —
  compile_mutating_method가 self.locals만 조회. 대입 경로와 동일하게
  mutable_globals→builtin_shadow_slot 폴백으로 Slot 통합(전역 저장소도
  `load/store ty, ptr @co:gN` 동일 규약). builtin 섀도 전역은 미대입
  시 null 박스 — null 가드 추가해 런타임 raise로 교정(이전엔
  세그폴트 -1073741819). (2) `static c: Counter`의 `c.m()` impl 메서드
  호출이 "wrong argument count" — expr_type_name_sym/
  resolve_method_by_local_type/expr_elem_type_name_sym의 Var 조회가
  local_types만 봐서 builtin get 폴백. global_type_ids 맵 신설
  (Global.type_id 등록, 지역 매핑 우선 폴백)로 해소 — const/elem/
  섀도잉 우선순위 모두 parity. global_mutating_method_and_method_
  receiver_parity + _unassigned_shadow_errors_parity 회귀.
- [x] **전역 초기화 식 HIR desugar 누락 + void init_globals bail** —
  두 겹의 버그: (1) `resolve_enum_constructors`/`resolve_trait_methods`/
  `analyze_captures`가 prog.functions만 순회해 `static X = Some(3)`·
  `static Z = E::A(5)`·`static M = P{..}.sum()`의 생성자/impl 해석이
  전역 init에 적용되지 않음 — 원시 Call/Method/Field가 남아 LLVM이
  "undefined variable"로 실패(interp/VM은 런타임 동적 해석으로 동작).
  세 패스 모두 prog.globals 순회 추가(enum은 bound=전역명∪내부 바인딩,
  trait은 value take/복원으로 공유 차용 회피). (2) 람다 호출 등 raise
  경로가 있는 init 식이 `co:init_globals`(define void) 안에
  `ret i64 0` bail을 방출해 lli "value doesn't match function result
  type 'void'" — bail_is_void 플래그 신설, void 컨텍스트의 bail은
  exc_value→co:exc_payload_str→co:die+unreachable로 변환(스토어 후
  검사와 동일 경로). global_init_expr_parity 회귀(생성자 4형/Result/
  impl 메서드/람다 호출/중첩 Some 8라인 3백엔드).
- [x] **전역/재할당 슬롯의 동적 타입 parity** — `static X: Int = "s"`가
  LLVM만 coerce 오류, `static X: Int = 1.5`는 LLVM이 fptosi로 **값을
  절단**(1.5→1 출력)하던 광범위 발산을 해소. 근본 원인: LLVM만
  바인딩 슬롯을 정적 타입(i64/ptr)으로 잡아 interp/VM의 동적 의미론과
  충돌. 해소 방식(인터프리터/VM 의미론에 수렴 — 타입 어노테이션은
  힌트일 뿐 런타임 강제 없음이 기존 `let x: Int = "s"` 동작과 일치):
  (1) `mutable_globals` 슬롯을 전부 VTy::Value 박스로 — 초기값/재할당
  모두 box_value라 어떤 타입이든 저장, 읽기는 기존 unbox 경로.
  (2) `dyn_syms` 수집기(hir_assigned_syms_*)가 함수/람다/전역초기화
  본문에서 `x = v`/`x op= v`의 Var 대상을 재귀 수집(중첩 람다 포함)해
  대입 대상 let/타입파라미터/매치바인딩/범위for변수/catch는 Value
  슬롯으로 할당 — 미대입 바인딩은 정적 슬롯 유지(성능 회귀 최소화).
  Or 패턴 공유 alloca·재귀 람다 early 등록·fn_params 등록부(호출부
  시그니처 일치)도 동일 규칙 적용. (3) 전역 초기화 순서 수렴 —
  `static H = later_fn()`/`static E = Color::Green`(선언 전방 참조)이
  인터프리터는 함수만 호이스트+enum은 소스순, VM은 enum도 소스순이라
  갈리던 것을: exec_program을 비평가 아이템(Function/Impl/Trait/Enum)
  우선+Const/Static 원본순 2패스로, bytecode 컴파일의 enum 등록을
  호이스트 패스로 변경 — 3백엔드 모두 전방 함수/enum 참조 허용,
  전방 "전역" 참조는 계속 거부(y4), 이름 충돌(`static E`+`enum E`)도
  3백엔드 `5`로 수렴. dynamic_reassignment_slot_parity/
  global_init_forward_reference_parity 회귀.
  후속(함수값 경로): dyn 슬롯화로 Value 박스를 들고 다니는 클로저
  값이 생기면서 raw i64 핸들 가정 3곳이 깨짐 — (a) Var 로드가 clos
  메타데이터를 무조건 부착해 emit_native의 `co:closure_display_name(i64)`
  가 ptr를 받아 invalid IR(w1), (b) emit_closure_call이 `load i64`를
  ptr alloca에 하드코딩, (c) `static f = add`의 전역 초기화가
  emit_fn_thunks(mem::take) 이후에 실행돼 thunk 큐가 0부터 재시작 —
  이미 방출된 thunk.N과 라벨 충돌로 엉뚱한 함수 디스패치(w7b)/
  미정의 라벨 크래시(w7a). clos 부착·emit_native 분기·emit_closure_call
  진입을 slot.ty==I64로 가드하고, emit_global_init을 thunk 방출보다
  먼저 컴파일하도록 파이프라인 순서 변경. fn_value_reassignment_
  parity/global_fn_value_thunk_ordering_parity 회귀 — 재할당된
  함수값의 호출/표시(`fn(sub)`/`fn(add)`)/비함수 호출 오류/
  람다 캡처 경유 호출 전부 3백엔드 동일.
  진전(이전): 타입체커가 const/static을 아예 몰라 `co check`가 함수
  본문의 전역 참조를 "undefined identifier" 오탐하던 것을 수정 —
  globals 테이블 신설, 선언 순서대로 초기화 식 검사(자기/전방 참조
  거부 — 런타임과 동일), let과 같은 Mismatch 규칙으로 선언 타입 강제.
  `co check`는 여전히 `static X: Int64 = "s"`를 지적한다 — 런타임은
  동적 허용이 의도 의미론이므로 check 경고와 run 동작의 차이는 유지.
- [x] **enum 변형명의 프렐류드 생성자 충돌 파스/의미론 수정** —
  `enum Opt { Some(Int), No }`의 `Opt::Some(1)`이 3중으로 깨지던 버그:
  (1) 표현식 파서의 `::` 후위 처리가 다음 토큰이 Identifier일 때만
  진행하고 Some/None/Ok/Err는 Keyword라 `::`만 삼킨 채 `Opt`와
  `Some(1)`이 별개 표현식으로 분리 — let 위치에선 `Opt`가 enum
  디스크립터 맵으로 평가돼 `{Some: Opt::Some, ...}` 출력, 다른 위치는
  파스 오류. (2) 패턴 파서의 `Opt::Some(v)`도 동일 삼킴 → ExpectedFatArrow.
  (3) 인터프리터 call_value의 EnumConstructor가 변형명만 보고
  "Some"→Value::Option으로 붕괴(type_name 미확인)해 `Opt::Some(1)`이
  `Some(1)`로 출력. 수정: 두 `::` 처리 모두 SOME/NONE/OK/ERROR 키워드
  허용(qualified 경로로 파스 → HIR desugar가 EnumConstruct로 변환),
  call_value는 (type_name, variant_name) 쌍으로만 Option/Result 붕괴,
  Pat::TupleStruct의 Some/Ok/Err 조기 return을 Option/Result 값일
  때만으로 제한해 사용자 enum 동명 변형 매칭 폴백(VM/LLVM의 변형명
  비교와 동일 의미론). `R::Ok(5)`/`E::None`/`E::Some` 등 전 조합 +
  qualified 패턴 + 동등 비교 3백엔드 parity. 프렐류드 `Some(5)`/
  `Ok(7)`/`None`/`Err` 무회귀. enum_variant_prelude_name_collision_
  parity 회귀.
- [x] **필드-콜러블 메서드 폴백(C6) 3백엔드 parity** — `h.f(7)`/
  `m.f(1)`은 Call{func: Field}로 내려와 메서드 디스패치 실패 시
  수신자의 필드 `f`가 콜러블이면 그 값을 호출하는 인터프리터
  폴백이 VM struct 수신자와 LLVM 전체 경로에 없던 발산 수정.
  VM: call_builtin_method의 Struct `_` 암에 맵 폴백과 동일한
  필드 조회+call_value 추가(impl>내장>필드 순서 유지).
  LLVM: emit_missing_method를 무조건 "no method" raise에서
  co:field_load+emit_indirect_call 경로로 교체(수신자/인자 평가·
  exc_check 순서 유지), try_dyn_impl_dispatch의 nomatch 블록도
  동일 폴백으로 교체 — `A::f` impl이 있어도 타입 불일치 수신자의
  필드 `f`가 호출된다. `m.Rgb(1,2,3)` enum 생성자 필드 호출도
  3백엔드 동작. 필드 부재/비콜러블/비필드 타입은 전부 런타임
  오류로 수렴(메시지 텍스트만 상이 — 문서화 부류), try/catch
  포획 가능. field_callable_method_fallback_parity 회귀.
- [x] **메서드 호출 여분 인자 관용 parity** — `xs.len(9)`,
  `"a,b".split(",", 99)`, `m.get("a", 9)`, `s.sub(0,1,2)` 등이
  인터프리터(lookup_method의 first()/무검사 패턴 = 최소 인자
  의미론)에서는 성공, VM need()/LLVM `!= N` 검사에서는 실패하던
  대발산 수정. 규약 통일: **메서드 호출은 최소 인자(여분 무시,
  부족 시 WrongArity)**, 함수형 빌트인(len(xs,9))과 pop(정확히
  0)/insert(정확히 2)는 3백엔드 모두 엄격 유지 — pop/insert는
  원래부터 3백엔드 strict-0/2로 균일했고 need(0)은 엄격 예외로
  보존. VM: call_builtin_method/call_enum_prelude_method의 need를
  `<`로(call_builtin 함수형 need는 `!=` 유지), insert 인라인은
  `!= 2` 원복. 인터프리터: lookup_method의 `!= N` 10곳을 `< N`/
  is_empty로(HOF/try_mutating_method의 pop·insert 정확 규약은
  불변). LLVM: emit_builtin_len(strict 플래그로 함수/메서드 구분),
  contains_method/has/reverse_method/join_method의 builtin_arity를
  최소 인자로, emit_builtin_split에 method 파라미터 추가(함수형은
  엄격), index_of/get/slice/keys/values 인라인 검사 `<`,
  emit_string_method/emit_enum_method의 `!= need`→`< need`,
  mutating remove `!= 1`→is_empty. 40케이스 출력 3백엔드 md5
  일치 + 부족 인자 전부 균일 오류. method_extra_arg_tolerance_
  parity 회귀.
- [x] **람다 캡처 분석의 바인딩 스코프 버그 수정** — co-hir
  desugar.rs의 collect_block_captures/collect_expr_captures가
  match 패턴 바인딩(`Some(v) => v`), for 변수, 블록/if 내부 let,
  catch 패턴을 bound에 올리지 않거나(캡처 누락 → "cannot capture
  unknown variable 'v'"/"undefined variable") 잘못 올려(블록 내부
  let이 바깥 스코프로 누수 → 바깥 동명 변수가 캡처 안 됨) LLVM만
  실패하던 발산. collect_block_captures가 진입 시 bound 길이를
  기록해 종료 시 truncate(모든 중첩 블록이 스코프 경계), for 변수는
  body 스캔 전 push+후 pop, collect_arm_captures 헬퍼로 match 암
  패턴 바인딩을 arm body/guard 스코프에만 바인딩(Range lo/hi 자유
  표현식은 바인딩 전에 캡처 스캔), Expression::Try의 catch_pat도
  handler 스코프에만 바인딩. 8개 재현 케이스 + 원본 매치-람다
  케이스 3백엔드 parity. lambda_capture_scope_parity 회귀.
- [x] **맵 키 정규화 3백엔드 통일 + 미선언 enum 변형 오류** —
  인터프리터/VM은 모든 키를 display_in 문자열로 정규화하는데
  LLVM co:key_bytes(맵 리터럴)·co:get·co:get_soft가 스칼라
  태그만 처리: `{(1,"x"):2}`·`{E::A(5):1}`·`{p:1}`(struct 키) 등이
  "unsupported map key type"으로 실패하고 `m.get(true)`·
  `get(m,1.5)`는 bool/float 키를 unbox_i64→itoa 쓰레기로 조회.
  co:key_bytes 비스칼라 분기를 co:display_str 폴백으로, co:get/
  co:get_soft 맵 분기를 display_str 단일 경로로 교체(index_load_key/
  contains/insert/remove는 이미 display_str라 이제 전 경로 일치).
  인터프리터 builtin_get/builtin_contains는 fn 포인터 내장이라
  심볼 테이블이 없어 display()가 enum 키를 "0::1"로 깨뜨리던 것을
  eval.rs의 symbols-aware 가로채기(print/str과 동일 패턴)로
  맵 수신자일 때 display_in 적용 — fn-form get/contains도
  m.get/m.has/m[k]와 동일 규약. 추가로 선언된 enum의 미선언 변형
  `E::C`/`E::C(9)`를 LLVM이 조용히 변형 값으로 만들던 것을
  compile_enum_construct에서 enum_types 미등록 변형을 co:raise
  (catchable "key not found")로 교정 — interp/VM의 디스크립터 맵
  조회 실패와 동일 의미론. 튜플/리스트/맵/struct/enum 키의
  리터럴·인덱스·get·m.get·has·contains·in·insert·remove·표시가
  3백엔드 완전 일치. collection_map_keys_and_unknown_variant_
  parity 회귀.
- [x] **LLVM async fn 값(taskmaker thunk)** — `let f = work`(async fn을
  값 위치에)가 LLVM에서 "undefined variable"로 실패하던 발산(interp/VM은
  호출 시 태스크 생성, 표시 `fn(work)`). compile_expr Var 경로가
  async_fns를 emit_fn_value 대상에서 제외하던 것을 `emit_async_fn_value`로
  교체 — `co:athunk.N` 클로저 객체(fn thunk와 동일 boxed ABI)를 만들고
  `emit_async_thunks`가 본문을 방출: emit_task_new와 동일 시퀀스
  (박스 인자 → argbuf 슬롯 규약 역방향 언박스: Value=ptrtoint,
  Ptr=field2, F64=bitcast, I1/I32=unbox+trunc/sext, I64=unbox_i64 →
  co:task_new → 태스크 박스 ptrtoint 반환). `f(args)`·`spawn(f, args)`·
  `[f][0](args)`·`apply(work, x)`·await/is_done/cancel 전부 3백엔드
  동일 — spawn 값 경로의 istask 패스스루가 태스크를 그대로 통과시켜
  추가 분기 불필요. `co build` 네이티브 바이너리도 동일 동작.
  async_fn_value_taskmaker_parity 회귀.
- [x] **LLVM HOF enum 생성자 콜백** — `[1,2].map(f)`의 f가 태그8 생성자
  값(`let f = Some`/`Pair::Mk`)일 때 hof_prologue가 콜백을 I64로
  coerce하며 unbox_i64 "cannot unbox non-scalar value"로 죽던 발산
  (interp/VM은 call_value가 생성자를 callable로 취급 — `f(5)` 직접
  호출은 emit_indirect_call의 tag8 분기로 이미 동작). hof_prologue에
  태그 분기 추가: 태그8이면 `emit_ctor_shim_closure`가
  {magic, arity=want_arity, fnptr=co:cshim.N, cap0=생성자 박스}
  32B 클로저를 만들어 레지스트리 등록 후 공통 lookup 경로에 합류.
  `ensure_ctor_shim`이 방출하는 co:cshim.N 본문은 env field3의 생성자
  박스를 꺼내 박스 인자를 %co.list로 모아 co:enum_ctor_call 호출 —
  생성자 자체 arity 오류("expects N field(s), got M")는 enum_ctor_call이
  수행해 interp/VM과 동일 의미론. map/filter(arity1)/reduce(arity2)
  메서드·함수형 전부 커버, Option.map 등 emit_enum_hof는 기존
  emit_indirect_call 경로라 영향 없음. llvm_hof_enum_ctor_callback_
  parity 회귀.
- [x] **LLVM 중첩 struct 필드 메서드 수신자** — `o.inner.m()`/`self.l2.l3.get()`
  처럼 필드 접근 표현식이 impl 메서드 수신자일 때 LLVM이 builtin get
  폴백으로 "wrong argument count" 실패하던 발산(interp/VM은 런타임
  타입 디스패치). expr_type_name_sym에 HExpr::Field 케이스 추가 —
  신규 struct_fields 테이블((struct명,필드명)→FieldDef.type_id,
  emit_program_inner에서 hir.structs로부터 채움)로 필드 선언 타입을
  해석하고 type_name_sym→find_impl_target으로 impl 해석. Field.type_id
  는 HIR이 비워두는 경우가 있어 선언 테이블 우선·type_id 폴백.
  깊이3 중첩·self 경유·필드값 let 바인딩 전부 3백엔드 parity.
  llvm_nested_struct_field_method_parity 회귀.
- [x] **enum 내장/impl 메서드 우선순위 3백엔드 수렴** — enum 수신자의
  `len`(필드 수)/`get`(인덱스 페이로드)은 필드 내장이 impl보다 우선이
  기준 의미론(VM call_builtin_method→user 폴백 순서, 구조체는 impl 우선).
  세 백엔드가 제각기 발산: 인터프리터 lookup_method는 (obj,name) 내장
  암이 impl 폴백(_ 암) 전에 Err를 즉시 반환해 `e.get()`이 arity 오류,
  LLVM은 impl 우선 디스패치라 `e.len()`이 impl 값을 반환. 수정:
  (1) interp — EnumVariant "get" 암을 내장 결과로 감싸 오류 시
  try_impl_method(env.get_method→call_value, self 첫 인자) 폴백,
  _ 암의 impl 조회도 동일 헬퍼로 추출(순서 보존). (2) LLVM —
  compile_method에서 impl target의 타입이 enum_types이면 len→내장
  강제, get은 인자 있을 때만 내장 강제(인자 0개는 내장 arity 오류→
  impl 폴백과 동일). 잔여: impl `get(self,i)`+OOB/비정수 인덱스는
  VM/인터프리터가 런타임 폴백으로 impl을 호출하지만 LLVM은 내장
  오류로 종료 — 런타임 폴백 채널이 없어 문서화 유지. `e.len()`/
  `e.get()`/`e.get(i)`/구조체 impl 전부 3백엔드 동일.
  enum_builtin_impl_method_precedence_parity 회귀.
- [x] **LLVM Or 패턴 혼합 arity 바인딩** — `match e { E::A(x) | E::B(x, y) => ... }`가
  A 값에 매치될 때 LLVM만 `index out of bounds`로 죽던 발산. 원인 2중:
  (1) bind_pattern의 Or가 모든 대안을 무조건 바인딩해 짧은 변형의
  list_slot 추출이 OOB, (2) 대안별 재검사로 고쳐도 같은 이름이 대안마다
  다른 alloca를 받아 미매치 대안 슬롯이 미초기화 쓰레기 포인터로 읽혀
  세그폴트. 수정: Or 케이스가 대안을 순서대로 재검사해 매치된 대안만
  바인딩하고, or_binding_names로 수집한 공유 alloca(or_bindings 스택,
  중첩 Or 대응)를 모든 대안이 재사용. 모든 대안에 없는 이름은 VM의
  unit 슬롯 관례에 맞춰 unit 박스/0으로 시드. 회귀:
  or_pattern_mixed_arity_parity. 잔여 문서화: 바인딩 집합이 다른 Or
  대안(`E::A(x)|E::B(x,y)|E::C`)에서 미바인딩 이름을 본문이 쓰면
  interp=undefined variable 오류 / VM=이전 슬롯 값 유지 / LLVM=unit
  — 언어 명세 부재 영역의 기존 의미론 차이(크래시 위험은 제거).
- [x] **struct["필드명"] 문자열 인덱스 parity** — `s["x"]` 읽기가
  VM/LLVM에서는 .필드 접근과 동일하게 동작하는데 인터프리터 eval_index가
  struct를 "expected indexable"로 거부하던 발산. eval_index/eval_index_assign에
  Value::Struct 암 추가(문자열 키만, 없는 키 KeyNotFound, 새 키 대입 거부 —
  VM index_get/index_set 의미론과 동일). 추가로 LLVM co:index_slot_insert가
  "__struct__" 마커를 검사하지 않아 `s["newkey"]=v`가 맵 append로 필드를
  추가하던 버그 수정 — appendI 진입 시 마커 스캔 후 co:rt.msg.key로 거절
  (동적 키 경로 co:index_slot_key도 동일 함수 경유로 함께 수렴).
  struct_string_index_parity 회귀.
- [x] **try/finally 언어 기능 전체 구현** — `try {B} [catch pat {C}] [finally {F}]`
  문법을 토큰(FINALLY=58)·UDL(영어 finally/한국어 마무리)·AST/HIR
  (catch_pat/handler/finally Option 필드)·파서까지 추가하고 네 백엔드에
  구현. 인터프리터는 finally를 try/catch/finally 중첩 의미론으로 직접
  평가(예외·break/continue/return 언와인드, finally 내 throw가 진행 중인
  예외 대체). 바이트코드는 새 opcode 없이 중첩 디슈거 — try-finally를
  외부 보호영역으로 감싸고 exit 지점은 try_ctxs 스택을 따라 finally를
  컴파일타임 인라인 복제. MIR은 분석 전용으로 finally_stack 언와인드 +
  핸들러 스택 절단 모델. LLVM은 ScopeSnap/FinallyCtx 트램펄린 —
  return/break/continue/예외 경로 모두 emit_finally_unwind로 finally를
  인라인 실행 후 원 제어흐름 재개. 전 AST/HIR 소비자(lambda_check,
  desugar 6곳, symremap, fmt, lint, semantic, typecheck, control_flow_check,
  emitter hir_scan 계열 4곳)에 finally 방문 추가 — wildcard 매치로
  finally 블록이 정적 분석에서 누락되던 위험 해소. UDL profile_file의
  canonical 키워드 테이블에 finally 추가(직렬화 round-trip 회귀 수정).
  회귀 테스트 try_finally_parity(3백엔드): 정상/catch/미포획 전파/
  중첩 순서/return·break·continue 언와인드/finally 내 throw 대체.
  C 트랜스파일 백엔드도 setjmp/longjmp 기반 try/catch/finally를 지원
  (try_finally_parity 회귀), wasm은 인터프리터 경유로 자동 지원.

## 플랫폼 지원
- [ ] **co-llvm 네이티브 런타임 POSIX 이식** — `co-llvm`의 네이티브
  런타임이 `_write`/`_snprintf`/`_gcvt`/`FindFirstFileA` 등 Win32·MSVC
  CRT 심볼과 `\\` 경로 구분자에 의존해 LLVM 백엔드는 Windows x64에서만
  동작한다. CI는 Linux/macOS에서 `--exclude co-cli` 코어 테스트와
  LLVM 비의존 CLI 테스트(`--test ai`, `--test p3_option_result`)만
  실행하고, 나머지 `co-cli/tests/cli.rs` LLVM 통합 테스트는 Windows에서
  수행한다. POSIX 런타임(파일 API·경로 구분자·`snprintf`/`gcvt`) 이식
  후 Unix CI에서 전체 `cargo test --workspace`를 복원한다.
