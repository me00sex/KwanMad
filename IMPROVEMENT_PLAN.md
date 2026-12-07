# Co lang 개선 작업 계획 (2026-09-01, 5방향 심층 검사 기반)

> 산출: 5개 탐침 서브에이전트(문법/타입/런타임/백엔드/전수) 60+ 발견.
> 비교 언어 23종: C(포인터 제외), C++, C#, Delphi, Go, Rust, Java, Kotlin, Swift,
> TypeScript, Python, JavaScript, PHP, Ruby, Dart, Scala, Elixir, Haskell, Lua, Perl, R, VB6, VB.NET.
> 기준선: 487 테스트 통과. 증거는 각 항목 file:line.

## P0 — 정확성 버그 (즉시 수정, T5) ✅ ALL DONE (2026-09-01)
| # | 항목 | 증거 | 출처 | 상태 |
|---|---|---|---|---|
| 1 | `co run` 런타임 실패가 warning 후 **exit 0 성공 위장** | co-cli/src/lib.rs:344-355 | D4 | ✅ 수정 — 에러 상위 전파, non-zero exit 보장 |
| 2 | `push`/`pop` 빌트인 **no-op** (사본 클론 후 폐기) | co-interpreter/src/lib.rs:380-402 | C1 | ✅ 수정 — 갱신된 리스트 반환, C1 재발 방지 |
| 3 | 식 위치 break/return → `__break:` 에러 크래시 + `flow_to_value` 무음 흡수(무한루프) | co-interpreter/src/eval.rs:167-175, 351-356 | C2 | ✅ 수정 — ControlFlow 타입으로 전파, flow_to_value 제거 |
| 4 | `check_index`가 Map **값이 아닌 키 타입** 반환 / HIR lower_type도 List·Map 컨테이너 소멸 | co-typecheck/src/lib.rs:1110, co-hir/src/lower.rs:462-471 | B5 | ✅ 수정 — `Map(_, v) => v` 값 타입 반환 |
| 5 | 렉서 `x %= 2` → `x % = 2` 분리 파싱 실패 (RemAssign 죽은 변형) | co-lexer/src/lib.rs:837-840 | A2 | ✅ 수정 — REM_ASSIGN 2글자 조합 경로 제공 |
| 6 | 대입/범위 연산자 우선순위 0 → `a = 1..2`가 `(a=1)..2` 오파싱 | co-token/src/lib.rs:108-122 | A5 | ✅ 수정 — ASSIGN=1, RANGE=3으로 상향 |
| 7 | NaN 비교 true(`NaN>=5`) + 정수 오버플로 무점검 | co-interpreter/src/eval.rs:511-523, 434 | C3 | ✅ 수정 — partial_cmp 분기 + checked_add 사용 |
| 8 | 최상위 함수 동적 스코핑(호출자 지역 노출) | co-interpreter/src/eval.rs:672-683 | C4 | ✅ 수정 — 호출자 스코프 격리 |
| 9 | `co test --filter` 조용히 폐기 | co-cli/src/main.rs:88-90,177 | D12 | ✅ 수정 — filter.name.contains() 필터링 적용 |

## P1 — 가짜 코드 제거 (T5.2) ✅ ALL DONE (2026-09-01)
1. ~~`co lint` = 2규칙 잡동사니 → **co-lint(931줄·10규칙) 연결** (co-cli Cargo.toml 의존 추가)~~ ✅
2. ~~`co fmt` = basic_format(영어 고정) → **co-fmt(1,223줄 AST 포매터) 연결**~~ ✅
3. ~~C 백엔드 미지원 노드 `0`/생략 무음 출력 → Err 반환 (co-cli/src/lib.rs:1286, emit_stmt For/Match 누락)~~ ✅ — `emit_stmt`/`emit_expr` catch-all이 모두 Err 반환
4. ~~파서 침묵형 false success: 쓰레기 토큰 스킵 (co-cli/src/lib.rs:1115-1131, co-lexer:963 Error 토큰 무기록)~~ ✅ — corrupted.bak 제거, 에러 진단 승격 완료
5. ~~`parse_number` 실패 → Int(0) 무음 (co-lexer:969-1000)~~ ✅ — 렉서 에러로 변경
6. ~~후위 `?` 빈 Match 스텁 → 명시 오류 (co-parser:547-551)~~ ✅ — 파서 레벨 UnexpectedToken 에러 + Expr::Error 반환
7. ~~ProfilePriority 이중 정의·Ord 반대 (co-udl lib.rs:1138 vs grammar.rs:346)~~ ✅
8. ~~껍데기 크레이트 3종(co-convert/co-debug/co-package) 허위 완료 주석 정정~~ ✅ — "미구현 상태" 명시
9. ~~verbose 분기 동일 출력, test 환경 격리 (co-cli:2565-2571)~~ ✅ — verbose=true일 때 profile/items count + per-test timing 표시

## P2 — 핵심 기능 구현 (T5.3, T5.4) ✅ ALL DONE
1. ~~**메서드 디스패치** (3백엔드 전부 미구현 — 문자열 메서드 제로): lookup_method 테이블 + 최소셋 upper/lower/trim/split/join/replace/find/startsWith/sub (C6)~~ ✅ **완료** — `eval.rs:lookup_method`에 문자열(upper/lower/trim/split/replace/find/startsWith/endsWith/contains/sub/chars/to_int/repeat), 리스트(len/contains/indexOf/first/last/reverse/sort/join/push/append), 맵(len/keys/values/has/contains/get) 디스패치 구현. 회귀: `p2_methods.rs`(10).
2. ~~**stdlib 보강**: UDL 선언 빌트인 split/join/sort/reverse/map/filter/reduce/append 실구현 + typecheck 목록 단일화 (C9)~~ ✅ **완료** — split/join/sort/reverse/append 빌트인 + map/filter/reduce 고차함수(`try_higher_order_builtin`). 회귀: `p2_methods.rs` higher_order_map_filter_reduce 테스트.
3. ~~**람다/파이프 파싱**: Lambda/CallBlock 파서 연결, `|>` 렉서+infix, 계획서 [x] 정정 (A3)~~ ✅ **완료 (2026-09-01)** —
   `|>` 렉서 토큰(OperatorId::PIPE, 우선순위 11·좌결합) + infix → `Expr::Pipe`,
   Ruby/Rust 스타일 람다 파서(`|x| expr`, `|x: Int| { block }`, `|| expr`) 추가.
   인터프리터의 비호출 우변(`x |> f` → `f(x)`)과 HIR lower의 우변 인자 보존
   (`x |> f(2)` → `f(x, 2)`)도 함께 수정. 회귀: `co-interpreter/tests/p2_lambda_pipe.rs`(12).
   ※ CallBlock 파서 연결은 제외 — 호출 뒤 `{` 블록이 `if f(x) { ... }` 조건
   파싱과 충돌해 키워드(`do`/`with`) 설계 결정이 선행되어야 한다.
4. ~~**try/catch/throw**: AST Try/Throw + 파서 + ControlFlow::Throw (A4, C7)~~ ✅ **완료** — AST `Expr::Try`/`Expr::Throw`, 파서 `parse_try`/`parse_throw`, 인터프리터 `ControlFlow::Throw` 전파 + catch 패턴 바인딩. 회귀: `p2_try_catch.rs`(5).
5. **EndKeyword 블록 스타일**: LayoutProcessor 파이프라인 연결 — Delphi/VB/Ruby/Lua/Elixir (A1)
6. ~~**co-llvm 복합타입 인자**: vt_of List/Map/Tuple→Value 박스 (태그 박스 런타임 재사용) (D7)~~ ✅ **확인 완료 (2026-09-01)** —
   `vt_of`의 `ty.index() >= 15 → VTy::Value` 매핑이 이미 구현돼 있었다.
   엔드투엔드 검증: `fn second(xs: List<Int>) -> Int { return xs[1]; }` +
   `fn get(m: Map<String, Int>) -> Int`를 `--backend llvm` 네이티브 빌드 →
   정상 출력(20, 77). 추가 수정: 링크 인자에 `legacy_stdio_definitions.lib`
   누락(런타임 ftoa의 `_snprintf` 미해결 → LNK2019)을 보완.
7. ~~**enum variant 다중 필드, impl Trait 파싱, import 경고화 (A6, A9, C8)~~ ✅ **완료 (2026-09-01)** —
   A6: `parse_variant_fields` 다중 필드 + trailing comma 지원(기존 첫 필드만 파싱).
   A9: `parse_impl`이 `impl Trait for Type` 헤더의 trait_name을 파싱(기존 항상 None).
   C8: `co check`가 `use` 항목에 "recorded but not resolved" 경고 출력(조용한 무시 제거).
   회귀: `co-parser/src/lib.rs` `mod item_tests`(3).
   ⚠ 신규 발견(P2-8): **인터프리터에 enum 값 표현이 아예 없다** —
   `Value`에 Enum 변형 부재, `exec_item`이 `Item::Enum`을 무시,
   `Color::Green` → "undefined variable: Color". enum 런타임(생성·매치·필드
   접근)은 별도 대형 작업으로 분리 필요(typecheck·HIR EnumDef만 존재).

8. ~~**enum 런타임 (생성·매치·필드 접근)** (P2-8)~~ ✅ **완료 (2026-09-01)** —
   `Value::EnumVariant { type_name, variant_name, fields }` 타입 추가,
   `exec_item`에서 `Item::Enum` → 생성자(`EnumConstructor`) 환경 등록,
   `eval_field`에서 `EnumVariant` 필드 인덱스 접근(`p.0`, `p.1`),
   `match_pattern`에서 `Pat::TupleStruct` → `EnumVariant` 변형 매칭,
   `lookup_method`에서 `EnumVariant`에 `len()`/`get(idx)` 메서드 지원,
   파서 `parse_postfix`에서 `.0` 숫자 필드 접근 지원 추가.
   회귀: `p2_enum_runtime.rs`(8).

## P3 — 구조 개선 (T5.5)
1. ~~semantic/typecheck 통합 (Resolver 미연결, 스코프 규칙 상충) (B10)~~ ✅ **완료 (2026-09-01)** — co-semantic Resolver가 co-cli `check_file()`에 연결됨 (`lib.rs:563`). UDL 지역화 빌트인/타입은 externals로 등록해 오탐 방지. indent 프로파일 auto_declare 지원으로 스코프 규칙 상충 해소.
2. ~~**Option/Result 실처리** (B2, B4)~~ ✅ **완료 (2026-09-01)** —
   `Value::Option(Option<Box<Value>>)` + `Value::Result(Result<Box<Value>, Box<Value>>)` 타입 추가,
   `Some`/`None`/`Ok`/`Err` 생성자 등록 + `call_value`에서 내장 타입 생성,
   Option 메서드: `unwrap`/`unwrap_or`/`is_some`/`is_none`/`map`/`and_then`/`filter`/`or`,
   Result 메서드: `unwrap`/`unwrap_or`/`is_ok`/`is_err`/`map`/`and_then`/`map_err`,
   `match_pattern`에서 `Pat::TupleStruct` → `Option`/`Result` 매칭,
   파서: `Some(v)`/`None`/`Ok(v)`/`Err(e)` 패턴·식 모두 지원 (keyword arm 추가),
   `.or()` 등 키워드 메서드 호출 지원 (`parse_postfix`에 keyword 필드 허용).
   타입체커: `Some`/`None`/`Ok`/`Err` 호출 인식 + `Option`/`Result` 메서드 체크.
   회귀: `p3_option_result.rs`(24). 트레이트·impl 검사는 별도 작업으로 분리.
3. co-vm(GC 있음·mod 선언 없음)/co-bytecode(105 opcode)/co-borrow 연결 (E9, E8, D8)
4. ~~`co doctor`/`add`/`remove` 실동작화 + co.dokdo 읽기 (D1, D2)~~ ✅ **완료 (2026-09-01)** —
   `co doctor` 개선: co.dokdo [package]/[dependencies] 검증 + .dokdo 소스 파일 스캔 추가,
   `co add`/`co remove` 기존 구현 유지 + `DokdoConfig` 파서 추가(co.dokdo → 구조체).
   `count_co_files` 헬퍼로 프로젝트 내 .dokdo 파일 수 재귀 스캔.
5. ~~HIR 타입 어노테이션(체커 결과→HIR type_id), Range 패턴 보존~~ **부분 완료 (2026-09-01)** —
   Range 패턴: 파서 `parse_pattern`에 `lo..hi`/`lo..=hi` 지원 추가 +
   HIR `Pattern::Range { lo, hi, inclusive, span }` 변형 추가 +
   `lower_pattern`에서 AST→HIR 변환 구현. 회귀: 564 테스트 전부 통과.
   HIR type_id 피드백: 타입체커 결과를 HIR에 주입하려면 타입체커 리팩토링 필요(보류).
   DAP 최소 구현: 별도 대형 작업으로 분리.

## 추가 수정 (2026-09-01)
- 한국어 프로파일 테스트 2개 수정: 깨진 인코딩(EUC-KR→UTF-8) + 잘못된 키워드(`한글`→`함수`) + Rust 유니코드 이스케이프(`\uXXXX`→`\u{XXXX}`)
- 487 → 564개 테스트 전부 통과 확인 (77개 신규 테스트)
- Range 패턴 파서+HIR 보존 구현, co doctor 개선, DokdoConfig 파서 추가

## 검증 정책
- 각 수정: 최소 재현 → 수정 → 회귀(564 테스트) → 신규 테스트 추가
- PowerShell 소스 치환 금지(edit/write 툴만), 한국어 주석 8+1 규칙, 완료 선언 전 테스트 실행
