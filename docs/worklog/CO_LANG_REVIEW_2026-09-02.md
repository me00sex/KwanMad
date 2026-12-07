# Co lang 전수 리뷰 및 구현계획 (2026-09-02)

> 전임 문서: `IMPROVEMENT_PLAN.md` (2026-09-01, P0~P3 대부분 완료, 564 테스트)
> 본 문서: 나나 리뷰 전체 파이프라인 — **검사하지 않은 파일 포함 전 크레이트 재검사** 결과와
> 이어지는 자율 구현 계획. 모든 항목은 file:line 증거를 갖는다.

## 1. 검사 범위와 방법

- **기준선**: `cargo check --workspace --all-targets` 통과, `cargo test --workspace` **564 passed / 0 failed** (70 바이너리).
- **검사 방법**: (1) 워크스페이스 31 크레이트 전수 grep 스캔(마커·미지원·크레이트 간 연결),
  (2) examples 25개 실실행(end-to-end), (3) FFI/wasm/JNI export ↔ 헤더/co.js/CMake 정합성 대조,
  (4) 파이프라인 배선 분석(co-cli가 실제 소비하는 크레이트 vs 섬(island) 크레이트),
  (5) 버그 격리 재현(재귀 스택 오버플로우 임계점 측정).
- ※ 서브에이전트 6회 투입 실패(APIError) → 메인 세션 직접 검토로 전환(nana 무한루프 보호 규칙).

## 2. 발견 목록

### P0 — 치명적 버그 (즉시 수정)

| # | 발견 | 증거 | 재현 |
|---|------|------|------|
| A-1 | **재귀 깊이 ~8 이상에서 네이티브 스택 오버플로우 무음 크래시**. co-cli가 1MB 기본 스택의 main 스레드에서 트리 인터프리터(eval.rs `call_value` 재귀)를 실행. 디버그 빌드 프레임 비용이 커서 fib(8)부터 0xC00000FD 크래시. **단순 재귀 count(100)도 크래시** — 실용 코드 전멸급 버그. fib_o0/fib_o2.exe 잔재가 이 문제 디버깅 흔적으로 추정. | co-cli/src/main.rs:157 `fn main` 직접 실행, co-interpreter/src/eval.rs:938-993 | `co run examples/fib.dokdo` → exit 0xC00000FD, fib(7)=ok/fib(8)=crash, count(100)=crash |

### P1 — 핵심 기능/버그

| # | 발견 | 증거 |
|---|------|------|
| B-1 | **바이트코드 VM 실행 루프 부재** — co-bytecode(컴파일러 51 opcode 완성, 14 테스트 통과)와 co-vm(힙/GC/값모델/오류만 구현)이 미연결. co-vm 스스로 "실행 루프(fetch/dispatch)는 아직 없다"고 명시. CLI에도 bytecode 백엔드 진입점 없음. | co-vm/src/lib.rs:7-11, co-bytecode/src/opcode.rs(51 opcode), co-cli/src/main.rs:35(tree|llvm만) |
| B-2 | **examples/hello_ko_py.dokdo가 `你好`(중국어)를 출력** — 한국어 프로파일 예제의 내용 오류. | examples/hello_ko_py.dokdo:2 |
| B-3 | `co run`이 테스트 전용 파일에서 혼란스러운 오류("no functions found in the program") — `co test` 안내가 빠짐. test_demo.dokdo가 그 사례. | co-cli/src/lib.rs:319-323, examples/test_demo.dokdo |

### P2 — 일반 기능/불일치

| # | 발견 | 증거 |
|---|------|------|
| C-1 | **LSP에 hover / definition(goto) 미구현** — references/rename/semantic-tokens/signature-help/code-action/formatting/completion은 구현돼 있으나 hover·definition 핸들러 없음. | co-lsp/src/lib.rs (grep "hover"/"definition" 0건) |
| C-2 | C 백엔드 미지원 노드 다수(명시 Err — 방향은 맞음): index assignment, 일부 stmt/binop/expr. | co-cli/src/lib.rs:1540,1582,1612,1658 |
| C-3 | bytecode 백엔드 컴파일러가 거절하는 노드 다수: method calls, try/catch, break with value, call blocks, tuple-struct patterns, qualified paths, compound assign 일부. | co-bytecode/src/compile.rs:220,851,953,992,1018,1046,1084,1100,1151,1201,1323 |
| C-4 | **Pipeline::run이 MIR을 만들고 폐기** (`let _ = mir;`) — MIR은 lint의 borrow 분석 외 소비자가 없음. 관찰 도구(mir dump) 부재. | co-cli/src/pipeline.rs:35-39 |
| C-5 | 껍데기 크레이트 3종 (co-debug/co-convert/co-package) — 허위완료 주석은 정정돼 있으나 미구현 지속. | crates/co-{debug,convert,package}/src/lib.rs |

### P3 — 품질/정리

| # | 발견 | 증거 |
|---|------|------|
| D-1 | 컴파일 경고 ~30건: dead_code(parse_tokens, sort_values, fn_with_return, TypeIdExt, look_back, proto_idx, PrattParser.profile/last_span, Lexer.source, parse_error_message), unused import/variable 다수. | cargo check 출력 전반 (co-cli:278, co-interpreter/eval.rs:1417, co-hir/lib.rs:915, co-lexer/lib.rs:68,131, co-lsp/lib.rs:1241-1249, co-udl/profile_file.rs:37,589,720, co-vm/error.rs:3 등) |
| D-2 | co-cli/tests/cli.rs 등 일부 한글 주석 인코딩 손상(mojibake). | co-cli/tests/cli.rs:479-481,486,491,498 |
| D-3 | 리포 루트 빌드 산출물 잔재(c_ok.obj, hello_*.obj, isomorph_*.obj, test_native.obj, fib_o0.exe, fib_o2.exe, dbg.txt) + .gitignore에 *.obj/*.exe/dbg.txt 패턴 부재. | co-lang/ 루트, .gitignore:1-11 |
| D-4 | README 낙후: 명령 7/14 표기, 크레이트 9/31 표기, spanish-kotlin 등 dokdo 프로파일 미안내, "다음 단계"에 이미 완료된 항목(HIR/MIR/LLVM/LSP) 존재. | README.md:21-31,48-81 |
| D-5 | examples/isomorph_es.dokdo는 `--profile spanish-kotlin` 필요하나 파일 내 안내 없음. | examples/isomorph_es.dokdo |

### 확인된 정상 (회귀 방지 보호 대상)

- 564 테스트 전부 통과. examples 25개 중 17개 기본 프로파일 실행 성공, `_py`(5개)/`_es`(1개)는 지정 프로파일에서 성공.
- FFI 정합: co_ffi.h 5개 함수 ↔ co-ffi export 일치. wasm: co.js 요구 4종 ↔ co-wasm no_mangle 4종 일치.
- JNI: CMakeLists 주석 기대 심볼 ↔ co-jni export 일치. co test/lint/fmt/LSP 코어/repl/doctor 정상.
- co-borrow는 lint 경로에 연결됨(co-cli/src/lib.rs:925). co-semantic은 check_file에 연결됨.

## 3. 구현계획 (자율 실행 순서)

### Phase A — P0/P1 즉시 수정 (이번 세션 최우선)
1. **A1 스택 오버플로우 픽스**: co-cli/src/main.rs의 명령 디스패치를 256MB 스택 스레드로 래핑(`thread::Builder::stack_size`). exit code 전파 유지. co-ffi `co_eval_string`도 동일 래퍼 적용(가능하면). 회귀 테스트: cli.rs에 깊은 재귀(depth 5000) 서브프로세스 테스트 추가.
2. **A2 hello_ko_py.dokdo 내용 수정**: `你好` → `안녕하세요` (파일이 한국어 예제임).
3. **A3 `co run` 오류 메시지 개선**: main/test_* 존재 검사 후 — test 함수만 있으면 "`co test` 사용 안내" 메시지로 교체.
4. **A4 회귀 검증**: 전체 564 테스트 재실행 + examples 재실행(fib.dokdo 포함 25개 전부).

### Phase B — 바이트코드 VM 실동작화 (B-1)
1. co-vm에 `interpreter.rs` 신설: Frame{func,ip,base} + 값 스택 + globals + open_upvalues, 51 opcode 전체 dispatch, 재귀 한도(VM 레벨 10,000 → VmError::StackOverflow, 네이티브 크래시 아님), 예외 핸들러(PushHandler/PopHandler/Throw), builtins 24종(map/filter/reduce는 클로저 호출 지원 포함).
2. co-cli에 `--backend bytecode` 연결: `co run <file> --backend bytecode` (parse → compile_program → VM 실행). main.rs help 갱신.
3. 테스트: co-vm VM 유닛테스트(산술/제어/함수/클로저/컬렉션/예외) + cli.rs e2e(`--backend bytecode`로 fib, deep recursion — VM은 스택 크래시 없이 count(50000) 동작해야 함).

### Phase C — 관찰성/품질 정리
1. **C-1 해소**: `co mir <file>` 서브커맨드 추가(pipeline.rs MIR 덤프 — Debug 출력). MIR 폐기(C-4) 경로 관찰 가능화.
2. **D-1 경고 정리**: unused import/variable는 직접 수정, dead_code는 헬퍼 성격 확인 후 `#[allow(dead_code)]`+주석 또는 제거.
3. **D-2 mojibake 주석 복구**: cli.rs 손상 한글 주석 원문 복원.
4. **D-3 .gitignore 보강**: `*.obj`, `*.exe`, `dbg.txt` 추가(산출물 파일 삭제는 보존 원칙상 하지 않음).
5. **D-4 README 갱신**: 전체 명령 14종, 크레이트 31종 요약, 내장+도쿄도 프로파일 표, 실행 예제 프로파일 안내.
6. **D-5 isomorph_es.dokdo 헤더 주석**에 실행 명령 안내 추가.

### Phase D — LSP hover/definition 최소 구현 (C-1, 여력 시)
- hover: 커서 위치 심볼 → 선언 타입/함수 시그니처 표시. definition: 같은 파일 내 선언 위치 → Location 응답. co-lsp 기존 인덱싱(references 구현) 재사용.

### 검증 정책
- 각 Phase 완료 시: `cargo test --workspace` 전부 통과 유지(564+α), examples 전수 실행 스크립트 통과.
- 기존 기능 회귀 금지 — 신규 백엔드/기능은 기본값을 바꾸지 않음(tree 유지).
- 완료 선언 전 본 문서의 체크리스트 대조.

## 4. 진행 기록

| 시각 | 단계 | 상태 |
|------|------|------|
| 2026-09-02 | 리뷰 전수 검사 | ✅ 완료 (본 문서 §2) |
| 2026-09-02 | **Phase A** — P0 스택 픽스(512MiB 워커 스레드), hello_ko_py.dokdo 수정, `co run` 안내 메시지, 회귀 테스트 2종 | ✅ 완료 (566 테스트) |
| 2026-09-02 | **Phase B** — co-vm 실행 루프 신설(`interpreter.rs`, 51 opcode 전체), `co run --backend bytecode` 연결, **컴파일러 잠복 버그 6건 수정**(Return 미emit, emit_fn_tail LoadNil 덮음, for 루프 len 미호출, GetBuiltin/Call 피연산자 역순, 패턴 peek/pop 불일치, Pat::Tuple len 비교 오류), 튜플 패턴 파서 추가, FunctionProto.slot_count 사전 할당 | ✅ 완료 (595 테스트, fib(10)=55, 재귀 50,000 depth 통과) |
| 2026-09-02 | **Phase C** — `co mir` 서브커맨드 신설(C-4 해소), 컴파일 경고 15종 → 0종(D-1), cli.rs mojibake 주석 복구(D-2), .gitignore 보강(D-3), README 전면 갱신(D-4), isomorph_es.dokdo 실행 안내(D-5) | ✅ 완료 |
| 2026-09-02 | 최종 검증 — `cargo test --workspace` 595 passed / 0 failed, examples 25개 전수 실행(24 성공 + test_demo는 개선된 `co test` 안내) | ✅ 완료 |

### 남은 과제 — 후속 수행 결과 (2026-09-02, 2차 세션)

| 항목 | 우선순위 | 결과 |
|------|----------|------|
| co-ffi/co-jni eval 경로의 big-stack 스레드 래퍼 | P1 후속 | ✅ **완료** — CoEngine/eval_payload가 상태를 유지하지 않아 unsafe 없이 소유 데이터만 워커 스레드로 이동. co-ffi/co-jni 회귀 테스트 각 1종 추가 |
| bytecode try/catch | P2 (C-3) | ✅ **완료** — Try/Throw를 PushHandler/Throw/PopHandler로 하강. 런타임 오류도 catch(route_error), Return/Break의 stale 핸들러 정리(컴파일 try_depth + VM retain 가드). 회귀 8종 |
| bytecode 메서드 호출 | P2 (C-3) | ✅ **완료** — 신규 opcode `MethodCall`(51) + VM 메서드 테이블(문자열 17/리스트 16/맵 7/튜플 4종). 파서의 Call{func: Field} 형태를 컴파일러에서 변환. 회귀 6종 |
| LSP hover/definition | P2 (C-1) | ✅ **완료** — 기존 구현이 이미 존재했으나(1차 리뷰 오탐) 미비점 보강: hover가 지역 변수 선언행 표시, definition이 let/for 바인딩 점프 지원. 회귀 3종 |
| 단항 마이너스 우선순위 | P3 | ✅ **완료** — prefix_prec 11→14. `-3 + 1` = `(-3) + 1` = -2 (23개 참조 언어 표준). 회귀 없이 표준화 |
| co-debug/co-convert/co-package 실동작화 | P2 (C-5) | ◐ **부분** — co-package에 잠금 파일 슬라이스 구현(`co lock` → co.dokgo.lock, FNV-1a 해시 변경 감지, 회귀 6+1종). co-debug(DAP 서버)와 co-convert(외부 언어 파서군)는 각각 별도 대형 프로젝트라 이번 세션에서 허위 구현을 만들지 않고 껍데기 유지 |
| bytecode 구조체/열거형 선언 | P2 (C-3) | ◐ **열거형 완료 (2026-09-02 3차 세션)** — 신규 opcode `NewEnumType`(52)·`CheckVariant`(53), VM 값 모델 확장(Obj::EnumCtor/EnumVariant + GC 추적 + display/equality), 생성자 호출(프레임 없음), 변형 패턴 매칭(호출 안 된 유닛 생성자 포함), `.0`/`.1` 필드 접근(Str("0") 키 호환), `len`/`get` 메서드, 맵 폴백 호출(인터프리터 C6 폴백 동일). 구조체는 **트리 인터프리터에도 런타임이 없어**(exec_item `_ => {}`) 언어 수준 격차 — 후속 과제에서 인터프리터+VM 동시 구현 필요 |

### 4차 세션 후속 수행 (2026-09-02)

| 항목 | 결과 |
|------|------|
| 구조체 런타임 (인터프리터+VM) | ✅ **완료** — 신규 opcode `MakeStruct`(54), VM `Obj::Struct`(필드 순서 보존 + GC 추적 + display/equality), 파서에 postfix 구조체 리터럴 `Point { x: 1, y: 2 }` 추가(lookahead `Identifier :` 가드 — match/if 충돌 회피), AST `Expr::StructLiteral` + 전 크레이트 매치 사이트 처리(interp/typecheck/semantic/fmt/lint/hir/bytecode). 인터프리터 `Value::Struct`는 기존 존재 — 생성 경로만 신설. HIR/LLVM은 Error 강등(Try/Throw와 동일 규약). 회귀: VM 5종 + 인터프리터 1종 |
| co-convert | ◐ **하위셋 실동작화** — `co convert json|csv|python`: JSON→Co 맵/리터럴(직접 파서, 유니코드/이스케이프), CSV→Co 리스트(RFC 4180 따옴표 규칙), Python 근사 변환(def/if/elif/else/while/for-range/print/return/대입 — 미지원 라인은 `Co-CONVERT` 주석 표시). Rust/C/JS는 미구현. 회귀 12종 + CLI 실측 |

**4차 세션 최종 검증**: `cargo test --workspace` **654 passed / 0 failed** (3차 636 → +18; 누적 564 → 654).
`co convert json|csv` 실측 통과. 구조체는 트리 인터프리터·bytecode 양쪽에서 생성/필드 접근/비교 동작.

**최종 검증**: `cargo test --workspace` **621 passed / 0 failed** (기준선 564 → 2차 세션 621, 순증 57).
examples 25개: fib가 트리/bytecode 양쪽 백엔드에서 `fib(10)=55`, 전수 실행 24/25 성공(test_demo.dokdo는 개선된 `co test` 안내).
