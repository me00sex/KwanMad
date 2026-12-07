# Co lang — SDD (Software Design Document)

> **문서 메타**
> - 상태: 현재 버전 기준 기준선 (v0.1.0)
> - 기준 코드: `D:\androide\keelcode\language\ko-lang` 워크스페이스
> - 작성 기준: 2026년 12월 (`cargo test --workspace` 1170 passed / 0 failed)
> - 언어: 본문은 한국어, 명령·타입·식별자는 원문 유지

---

## 1. 아키텍처 개요

Co lang은 단일 언어 체계에서 **프로파일(자연어 + 문법)** 을 교체 가능하게 구성한
다중 백엔드 컴파일러다. 핵심 원칙:

> 한 번 파싱한 AST를 모든 백엔드가 공유한다. 백엔드는 동일 AST를 입력받아
> 각자 의미론을 구현하고, 의미론 회귀는 4백엔드 비교 회귀 테스트로 방어한다.

### 1.1 전체 파이프라인

```
source (.dokdo)
   │
   ▼
co-source ─── co-span (Span) ─── co-symbol (interning)
   │
   ▼
co-lexer ───── co-token ─── UDL 프로파일 키워드 매핑 (들여쓰기/유니코드 식별자)
   │
   ▼
co-parser ──── Pratt + 메모이제이션
   │
   ▼
co-ast ─────── 표준 AST (Try/Throw, Match, Closure, Async 포함)
   │
   ├── co-hir ─ HIR lowering (for→while, 클로저 캡처, desugar)
   │
   ├── co-typecheck ── co-type (HM 경량 추론, arity 체크)
   ├── co-semantic ── Resolver (스코프/정의 검사)
   ├── co-borrow ─── 소유권/차용 검사 (move 분석)
   │
   ├── co-mir ─── MIR (SSA, drop glue, lint 입력)
   │
   ▼
┌──────────────┬──────────────┬──────────────┬──────────────┬──────────────┐
│ co-interpreter │ co-bytecode  │ co-llvm      │ co-cbackend  │ co-wasm      │
│ (tree)        │ → co-vm      │ (native)     │ (C11)        │ (WASI)       │
└──────────────┴──────────────┴──────────────┴──────────────┴──────────────┘
   │
   ▼
co-driver ─── FFI/JNI/WASM 공용 소스 평가 드라이버
```

### 1.2 컴포넌트 역할

| 영역 | crate | 역할 |
|------|-------|------|
| 소스/위치 | co-source, co-span, co-symbol, co-token | 소스 관리, Span 추적, Symbol interning, Token 정의 |
| 프런트엔드 | co-lexer, co-parser, co-ast | Unicode 렉서(UDL 키워드, 들여쓰기, 문자열 보간), Pratt 파서, AST |
| 프로파일 | co-udl | Universal User-Defined Language — 프로파일 시스템 (내장 5종 + `.dokdoprofile`) |
| 타입 | co-type, co-typecheck, co-semantic, co-borrow | 타입 테이블, HM 경량 추론, Resolver, 소유권 검사 |
| IR | co-hir, co-mir | HIR (desugar), MIR (SSA, drop glue, lint 입력) |
| 런타임 | co-interpreter, co-bytecode, co-vm | 트리 인터프리터, 바이트코드 컴파일러, 스택 VM (힙 프레임 + GC) |
| 백엔드 | co-llvm, co-cbackend, co-wasm | LLVM 네이티브, C11 트랜스파일, WASM 모듈 |
| 도구 | co-cli, co-lsp, co-fmt, co-lint, co-debug, co-driver | CLI, LSP, 포매터, 린터, DAP, FFI/JNI/WASM 드라이버 |
| 바인딩 | co-ffi, co-jni, co-wasm, co-runtime-embedded | iOS FFI, Android JNI, 웹 WASM, no_std 임베디드 |
| 도구 | co-convert, co-package, co-bench | 외부 변환(json/csv/python/rust/c/js), 패키지 매니저, 벤치마크 |
| GUI | co-gui | Win32 네이티브 컨트롤 빌트인 (tree/bytecode 공용) |

---

## 2. 백엔드 설계

### 2.1 tree 인터프리터 (`co-interpreter`)

- 트리-월킹 평가기, 전 기능 지원 (try/catch, 메서드, 열거형 포함)
- `co-cli::build_interpreter`에서 프로파일 별칭 해석 시 설치
- GUI 빌트인(`gui_*`)도 tree/bytecode 공용 구현

### 2.2 바이트코드 VM (`co-bytecode` + `co-vm`)

- AST → 바이트코드 컴파일러 (51 opcode)
- 힙 프레임 스택 (깊은 재귀 안전)
- mark-sweep GC (generational 옵션, 1024 threshold)
- `impl` 메서드·try/catch·구조체/enum/trait 선언 지원
- LLVM/C와 출력 비교 회귀 테스트 의무화

### 2.3 LLVM 네이티브 (`co-llvm`)

- LLVM IR 생성, `--release` 시 Host O2
- Windows x64 전용 (POSIX 이식 후속)
- `match`·async·컬렉션 대부분 지원, 동적 메서드·일부 컬렉션 메서드는 명시 오류
- 단일 파일 9,565줄 → 8개 모듈로 분리 (리팩터링 완료)

### 2.4 C 트랜스파일러 (`co-cbackend`)

- AST → C11 트랜스파일
- 인덱스 대입·For/Match·try/finally·async 지원
- GUI는 명시 오류 (지원 백엔드 안내)

### 2.5 WASM (`co-wasm`)

- C ABI wasm 모듈 생성
- WASI 모듈, 브라우저 데모 (`web/co.js`)

---

## 3. 프로파일 시스템 (UDL)

### 3.1 핵심 설계

`co-udl`은 "자연어 키워드 ↔ 문법 스타일" 조합을 데이터로 정의한다.
프로파일은 `NaturalLanguageProfile` (언어 키워드/함수 이름)과
`SyntaxProfile` (문법: 중괄호/들여쓰기, Rust/Python/Kotlin 스타일)로 분리된다.

### 3.2 내장 프로파일

| 프로파일 | 자연어 | 문법 |
|----------|--------|------|
| english-rust | English | Rust |
| english-python | English | Python |
| korean-rust | 한국어 | Rust |
| korean-python | 한국어 | Python |
| spanish-kotlin | Español | Kotlin (도쿄도 파일) |

### 3.3 별칭 해석 흐름

```
소스 "출력(x)" → co-lexer (프로파일 키워드)
   → co-parser (표준 AST)
   → co-driver::add_profile_aliases
        (프로파일 functions 맵 → canonical → runtime)
   → 인터프리터 (alias → canonical builtin)
```

- 프로파일 `functions` 맵: `"출력" → BuiltinId::Print`
- `builtin_to_canonical` / `builtin_from_canonical`: canonical 이름 왕복
- `co-cli::builtin_type_signature`: 타입 체커용 시그니처 (arity, 반환 타입)
- `co-cli::cmd_ast`: `co ast` 덤프 시 canonical 이름 정규화

### 3.4 에러 처리 (미지원 프로파일)

- `japanese`, `japanese-c`, `ja`, `ja-jp`, `chinese`, `zh`, `zh-cn`, `zh-hans`, `zh-hant`, `chinese-c`
- `resolve_profile` → `Result<LanguageProfile, CliError>` — `UnsupportedProfile(String)`
- 메시지: `profile '{n}' is not supported: Japanese and Chinese are not available in Co lang.`
- FFI(`builtin_profile`): `None` → `CO_ERR_UNKNOWN_PROFILE`
- **침묵 폴백 없음** — 명시적 에러만 반환

### 3.5 `.dokdoprofile` 파일

- `co udl new <natural>-<syntax>`로 신규 프로파일 생성
- `profiles/*.dokdoprofile` 로딩 (`co-udl/src/profile_file.rs`)

---

## 4. 타입 시스템

### 4.1 타입 표현

`co-type`은 `TypeData` 유니온을 제공한다:

| 타입 | 설명 |
|------|------|
| Int/Float/Bool/String/Char | 기본 스칼라 |
| List/Map/Set | 컬렉션 |
| Option/Result | 에러 처리 |
| Tuple/Struct/Enum | 복합 타입 |
| Range | 범위 타입 |
| Func | 함수 타입 |
| Named/Generic | 명명 타입 + 제약 |

### 4.2 타입 체커 (`co-typecheck`)

- 단일 패스 경량 HM 추론 (완전한 제약 기반 추론 아님)
- generic은 arity 체크만 (제약 기반 해결 미구현)
- 혼합 수치 거부 (Int/Float 혼합 연산)
- enum exhaustiveness 제한적 검사
- 결과: `co check`는 파싱 + 타입 체크 후 `OK (no errors, N item(s) parsed, types check)`

### 4.3 스코프/정의 검사 (`co-semantic`)

- 선언/본문 두 패스 (Resolver)
- `use`는 경로 문자열을 기록할 뿐 해석하지 않음 (단일 파일 한정, 경고 발생)

### 4.4 소유권 검사 (`co-borrow`)

- MIR 기반 move 분석 (`co lint`에 통합)
- 소유권/차용 검사 — 미지원 패턴 명시 오류

---

## 5. 동시성 (Async/await)

### 5.1 설계 원칙

- HIR 레벨 상태기계 desugar (4개 백엔드 공통)
- 협조적 태스크 (round-robin 스케줄러)
- `async fn` 호출 = 태스크 생성, `await t` = 태스크 완료 대기

### 5.2 지원 기능

- `async fn`/`await`/`spawn`/`channel`/`select`/`is_done`
- `throw` 원본 값 보존 (`TaskError.thrown`)
- drain 시 fire-and-forget 실행
- 데드락 명시 오류 (`deadlock: no runnable async tasks`)

### 5.3 백엔드 지원

- tree/bytecode/llvm/wasm — 의미론 parity (테스트 의무화)
- `co run --backend llvm` 네이티브 실행 지원

---

## 6. 메모리 관리 (GC)

### 6.1 VM (`co-vm`)

- mark-sweep 추적 (generational 옵션, 1024 threshold)
- 루트: VM stack/globals/open upvalues
- 1024+ 할당 재현 테스트로 temporary-root 결함 수정 완료

### 6.2 LLVM

- 보수적 GC (LLVM 백엔드)

### 6.3 MIR drop glue

- `co-mir/src/drop_glue.rs::insert_drop_glue` — unit-tested helper
- production caller 미연결 (MIR 미완성 — 별도 설계)

---

## 7. 도구 계층

### 7.1 CLI (`co-cli`)

- `co` 바이너리 (33개 명령)
- 로더/타입체커/백엔드를 `co check`/`co run`과 공유
- `co doctor` — 툴체인 진단

### 7.2 LSP (`co-lsp`)

- stdio LSP 서버
- 진단/완성/홀버 (builtin 문서 포함)

### 7.3 MCP (`co-cli::ai`)

- `co ai serve` — MCP stdio 서버
- 도구: `co_check`, `co_lint`, `co_format`, `co_ast`, `co_run`, `co_capabilities`
- 소스 기반 도구는 `source`(임시 `.dokdo`) 또는 `path`(기존 파일)

### 7.4 DAP (`co-debug`)

- stdio DAP: launch/중단점/스테핑/stackTrace/variables/evaluate
- 조건/함수/히트/로그 중단점 지원

### 7.5 포매터/린터

- `co-fmt` — 포매터 (`--check`/`--write`)
- `co-lint` — 9개 규칙 + `co-borrow` 소유권 검사

---

## 8. GUI (`co-gui`)

- Win32 공용 컨트롤 빌트인 (`gui_window`/`gui_create`/`gui_run` 등 `gui_` 접두사)
- tree 인터프리터와 바이트코드 VM 공용 구현
- Windows(Win32) 전용 — 다른 OS는 명시적 오류
- LLVM/WASM/C 빌드는 GUI 미지원 (명시적 오류)
- 회귀: `every_registered_widget_can_be_created`, `selection_clear_and_range_validation`

---

## 9. 패키징 / 레지스트리 (`co-package`)

- `co.dokgo` 의존성 선언
- `co.dokgo.lock` v2 스냅샷 (`co lock`)
- 로컬·HTTP sparse 레지스트리
- ed25519 인덱스 검증
- `co publish`/`co yank`/`co unyank`
- **미구현**: 파일/패키지 기반 모듈 로딩 (현재 `use`는 경로 기록만)

---

## 10. 바인딩

| 바인딩 | crate | 대상 | 산출물 |
|--------|-------|------|--------|
| C FFI | co-ffi | iOS/SPM | `include/co_ffi.h` |
| JNI | co-jni | Android | `libco.so` + JNI |
| WASM | co-wasm | 브라우저 | `web/co.js` + wasm 모듈 |
| 임베디드 | co-runtime-embedded | no_std | `co_ffi.h` 스타일 런타임 |

---

## 11. 테스트 전략

### 11.1 단위/통합 테스트

- 1170 tests (워크스페이스 전체)
- 각 crate에 `#[cfg(test)]` 단위 테스트
- `co-cli/tests/cli.rs` — 4백엔드 비교 회귀 (tree/bytecode/llvm/c 출력 일치)

### 11.2 비교 회귀 테스트

- 4백엔드 동일 출력 비교 (`c build`/`llvm`/`bytecode`/`tree`)
- 표준 빌트인 4백엔드 패리티 (`stdlib_*.dokdo`)
- 지역화 별칭 회귀 (`math_extension_builtins_resolve`)

### 11.3 CI

- Windows: `cargo fmt --check` + `clippy -D warnings` + `test --workspace`
- Unix: `cargo check --workspace` + `co-llvm` 제외 테스트

---

## 12. 알려진 제한 사항

| 영역 | 제한 | 상태 |
|------|------|------|
| LLVM | Windows x64 전용 | POSIX 이식 후속 |
| LLVM | match/finally/복합 catch 일부 미지원 | 명시적 오류 |
| MIR | assign/expression lowering 불완전, drop glue 미연결 | 별도 설계 |
| 타입 추론 | 제약 기반 generic 미구현 (arity 체크) | 명시적 한계 |
| 모듈 | 파일/패키지 기반 로딩 미구현 | 경고 발생 |
| GUI | Windows 전용 | 명시적 오류 |
| C 백엔드 | GUI 미지원 | 명시적 오류 |
| 자체 호스팅 | 본격 재작성 미완성 | 부트스트랩 프로토타입만 |
| 백엔드 의미론 | VM 전용 기능 일부 차이 | 회귀 테스트로 방어 |

---

## 13. 부록

- 요구사항: `docs/PRD.md`
- 감사 결과: `docs/worklog/findings.md`
- TODO: `docs/worklog/TODO.md`
- 설계 상세: `docs/async-runtime-design.md`, `docs/gc-design.md`, `docs/registry-protocol-design.md`
