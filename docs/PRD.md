# Co lang — PRD (Product Requirements Document)

> **문서 메타**
> - 상태: 현재 버전 기준 기준선 (v0.1.0)
> - 기준 코드: `D:\androide\keelcode\language\ko-lang` 워크스페이스
> - 작성 기준: 2026년 12월 (워크스페이스 기준선, `cargo test --workspace` 1170 passed / 0 failed)
> - 언어: 본문은 한국어, 명령·타입·식별자는 원문 유지

---

## 1. 개요

**Co lang**은 범용 다국어·다중문법 프로그래밍 언어 플랫폼이다. 한 가지 문법 체계로
다양한 자연어 키워드와 문법 스타일을 지원하며, 동일한 소스에서 tree 인터프리터,
바이트코드 VM, LLVM 네이티브, WASM, C 트랜스파일러의 5개 백엔드로 실행·컴파일할 수
있다.

### 1.1 제품 비전

> "한 언어, 모든 문법, 모든 백엔드"
> — 개발자는 한 가지 코딩 방식(문법)과 한 가지 자연어(키워드)를 선택하고,
> Co lang이 나머지(파서, 타입체커, 코드젠, 런타임)를 자동 구성한다.

### 1.2 대상 사용자

| 사용자 | 요구 |
|--------|------|
| CLI 개발자 | 빠른 실행/검증, 강력한 타입 체크, `co check`/`co lint` 정적 분석 |
| 한국어 사용자 | 한국어 키워드(`함수`, `반환`, `출력` 등)와 Rust/Python 문법 조합 |
| 웹 개발자 | WASM 모듈 생성, 브라우저 데모 |
| 모바일 개발자 | iOS(C FFI / SPM), Android(JNI) 바인딩 |
| 데스크톱 개발자 (Windows) | Win32 네이티브 GUI 빌드인 |
| AI 코딩 에이전트 | MCP stdio 서버(`co ai`)로 소스 검사·실행 |
| 임베디드/WASM 개발자 | no_std 임베디드 런타임, WASM 백엔드 |

---

## 2. 문제 정의

1. **언어/문법 다양성의 비용**: 언어마다 파서·타입체커·코드젠을 따로 만들기 어렵고,
   문법 스타일을 바꿀 때마다 도구를 갈아야 한다.
2. **다중 백엔드 유지보수**: 인터프리터/VM/네이티브/WASM/C는 각자 의미론이 달라
   버그가 백엔드별로 재현된다.
3. **자연어 사용자 경험**: 한국어 개발자는 한국어 키워드로 코딩하고 싶지만,
   인기 언어들은 언어 단위로 분리되어 있다.
4. **에이전트 시대 검증 비용**: AI 에이전트가 소스 변경 후 검증하려면 매번 전체
   툴체인을 호출해야 한다.

---

## 3. 목표와 성공 지표

### 3.1 제품 목표

| # | 목표 | 측정 기준 |
|---|------|-----------|
| G1 | 5개 백엔드 간 의미론 통일 | tree/bytecode/llvm/wasm/c 출력 비교 회귀 테스트 |
| G2 | 자연어 프로파일 시스템 | UDL 프로파일 로딩 + 별칭 해석 + 에러 처리 |
| G3 | 실사용 CLI 툴체인 | `co run/check/build/lint/fmt/test/debug/ai` 33개 명령 |
| G4 | 범용성 | 웹(WASM)/모바일(FFI·JNI)/데스크톱(GUI)/CLI 지원 |
| G5 | 에이전트 친화성 | MCP 도구 6종, LSP 지원 |

### 3.2 현황 지표 (기준선)

- 워크스페이스 테스트: **1170 passed / 0 failed**
- 클립피: 0 errors (warnings 다수, 모두 기존 escaped-newline 경고)
- 32+1 crate, 5개 백엔드, 5개 내장 프로파일(+ `.dokdoprofile` 확장)
- 완료율: ~80–85% (TODO.md 기준)

---

## 4. 기능 요구사항

### 4.1 언어 기능

- 변수(`let`/`var`/`val`/`walrus`), 함수(`fn`), 클로저, 재귀
- 타입: Int/Float/Bool/String/Char/List/Map/Tuple/Set/Option/Result/Range/Struct/Enum
- 제어흐름: `if/else`, `while`, `for`(range/list/map/string 순회), `match`(패턴/guard/or/range), `try/catch/finally`(일부 백엔드)
- 비동기: `async fn`/`await`/`spawn`/`channel`/`select`/`is_done` (협조적 태스크, 4개 백엔드 의미론 parity)
- 모듈: `use`(단일 파일 한정, 패키지 로딩은 후속)

### 4.2 백엔드 (5종)

| 백엔드 | 명령 | 상태 |
|--------|------|------|
| tree | `co run <file>` | 전 기능 (try/catch, 메서드, 열거형 포함) |
| bytecode | `co run <file> --backend bytecode` | 스택 VM (힙 프레임 + mark-sweep GC) |
| llvm | `co run <file> --backend llvm` / `co build --backend llvm` | 네이티브 (Windows x64 전용) |
| wasm | `co build --backend wasm` | WASM 모듈 생성 (WASI) |
| c | `co build --backend c` | C11 트랜스파일 |

### 4.3 언어 프로파일 (UDL)

- 내장 프로파일: `english-rust`, `english-python`, `korean-rust`, `korean-python`, `spanish-kotlin`(도쿄도 파일)
- `.dokdoprofile` 파일로 신규 프로파일 정의 (`co udl new <natural>-<syntax>`)
- 프로파일 별칭 해석: 자연어 키워드/함수 이름 → canonical → runtime (tree/bytecode/llvm/c 공통)
- 지원하지 않는 프로파일(`japanese`, `chinese`)은 **명시적 에러** 반환

### 4.4 CLI 명령 (33개)

| 명령 | 설명 |
|------|------|
| `co run` | 실행 (`--backend tree\|bytecode\|llvm`, `--release`) |
| `co check` | 파싱 + 타입 체크 |
| `co ast` | 표준 AST 덤프 (`--normalize`) |
| `co mir` | MIR 덤프 |
| `co build` | 네이티브 컴파일 (`--backend c\|llvm\|wasm`, `--target`, `-O0..3`) |
| `co fmt` | 포매터 (`--check`/`--write`) |
| `co lint` | 린터 (co-lint 9규칙 + co-borrow 소유권 검사) |
| `co test` | 테스트 실행 (`--filter`, `-v`) |
| `co repl` | REPL |
| `co lsp` | LSP 언어 서버 (stdio) |
| `co ai` | AI 코딩 지원 (MCP stdio 서버 / `context` / `tools`) |
| `co udl list\|new` | UDL 프로파일 관리 |
| `co new` | 새 프로젝트 생성 |
| `co doctor` | 툴체인 진단 |
| `co add\|remove` | co.dokgo 의존성 관리 |
| `co lock` | co.dokgo 스냅샷 → co.dokgo.lock |
| `co publish` | 현재 프로젝트를 레지스트리에 게시 |
| `co yank\|unyank` | 레지스트리 버전 yank/해제 |
| `co debug` | DAP 디버거 (stdio) |
| `co convert` | json/csv/python/rust/c/js ↔ Co 소스 양방향 근사 변환 |

### 4.5 GUI (Windows, Win32)

- `gui_*` 빌트인 (Win32 네이티브 컨트롤, tree/bytecode 공용)
- 현재 Windows 전용 — 다른 OS는 명시적 오류
- LLVM/WASM/C 빌드는 GUI 미지원 (명시적 오류)

### 4.6 AI 코딩 지원 (MCP)

- `co ai serve` — MCP stdio 서버: `co_check`, `co_lint`, `co_format`, `co_ast`, `co_run`, `co_capabilities`
- `co ai context` — 에이전트 지침/설정 Markdown
- `co ai tools` — MCP 도구 카탈로그 JSON

### 4.7 패키징 / 레지스트리

- `co.dokgo` 의존성 선언, `co.dokgo.lock` v2 스냅샷
- 로컬·HTTP sparse 레지스트리, ed25519 인덱스 검증
- `co publish`/`co yank`/`co unyank` (로컬 레지스트리)

### 4.8 바인딩

- **C FFI** (`co-ffi`) — iOS/SPM (`include/co_ffi.h`)
- **JNI** (`co-jni`) — Android
- **WASM** (`co-wasm`) — 브라우저 (`web/co.js`)

---

## 5. 비기능 요구사항

### 5.1 성능

- 인터프리터/VM은 로컬 개발 루프(실행 ~10ms) 목표
- LLVM 백엔드는 `--release` 시 O2 최적화
- 바이트코드 VM은 힙 프레임 스택으로 깊은 재귀 지원

### 5.2 플랫폼 / 이식성

- 기본 지원: **Windows x64** (LLVM 백엔드 포함)
- POSIX: tree/bytecode/wasm/c 백엔드 + `co-llvm` 제외 테스트
- GUI: Windows(Win32) 전용
- LLVM: Windows x64 전용 (POSIX 이식은 후속)

### 5.3 신뢰성 / 테스트

- 워크스페이스 1170 tests (unit + integration + 4백엔드 비교 회귀)
- CI: Windows 전체(`fmt`/`clippy`/`test --workspace`), Unix는 `co-cli` 제외

### 5.4 보안 / 안전성

- ed25519 인덱스 검증 (레지스트리 게시물 무결성)
- 미지원 프로파일 명시적 에러 (침묵 폴백 금지)
- 백엔드 미지원 명령 명시적 오류 (침묵 폴백 금지)

### 5.5 사용성

- CLI 출력은 사람이 읽기 좋은 한국어/영어 진단
- 에이전트 친화적: MCP/LSP/DAP 프로토콜

---

## 6. 범위 (Scope)

### 6.1 포함 (In-scope)

- 5개 백엔드 의미론 통일 + 회귀 테스트
- UDL 프로파일 시스템 (내장 5종 + `.dokdoprofile` 확장)
- 33개 CLI 명령, MCP/LSP/DAP 도구
- async/await 협조적 태스크 (4개 백엔드)
- 컬렉션/수학/문자열/파일 IO 표준 빌트인 (~90종)
- Win32 GUI, C FFI/JNI/WASM 바인딩
- 로컬·HTTP sparse 레지스트리

### 6.2 제외 (Out-of-scope, 후속)

- 전체 컴파일러의 Co 자기 호스팅 재작성 (현재 부트스트랩 프로토타입만)
- LLVM match/finally/복합 catch 완전 지원
- LLVM POSIX 이식
- 파일/패키지 기반 모듈 로딩 (현재 `use`는 기록만, 해석은 후속)
- 제약 기반 generic 추론 (현재 arity 체크)
- JIT/Native 프로파일의 동적 로딩

---

## 7. 로드맵

| 단계 | 항목 | 상태 |
|------|------|------|
| MVP | 5개 백엔드 + 5개 내장 프로파일 + 33개 CLI 명령 | ✅ |
| 안정화 | 의미론 통일 + 회귀 테스트 + GUI/async 완성 | ✅ (2026-12) |
| 확장 | 표준 빌트인 확대 (수학 배치 10종) | ✅ (진행) |
| 확장 | 부트스트랩 프로토타입 (`examples/bootstrap_mini.dokdo`) | ✅ (진행) |
| 후속 | Co 자기 호스팅 본격 재작성 | 🔲 |
| 후속 | LLVM POSIX 이식 | 🔲 |
| 후속 | 모듈 로딩/레지스트리 완성 | 🔲 |

---

## 8. 리스크

| 리스크 | 영향 | 완화 |
|--------|------|------|
| LLVM Windows x64 전용 | POSIX 사용자 제한 | POSIX 이식 계획 문서화 |
| 모듈 로딩 미구현 | 멀티 파일 프로젝트 제한 | `.dokdoprofile` + `use` 경고 단계적 강화 |
| 타입 추론 제한 | generic 추론 불가 | arity 체크 + 명시 어노테이션 |
| 백엔드 수 | 의미론 회귀 | 4백엔드 비교 회귀 테스트 의무화 |
| 자체 호스팅 미완성 | Co 자기 개발 불가 | 부트스트랩 프로토타입 + 단계적 전환 |

---

## 9. 부록

- 설계 상세: `docs/SDD.md`
- 감사 결과: `docs/worklog/findings.md`
- TODO: `docs/worklog/TODO.md`
- 백엔드 의미론 통일: `README.md` "감사 수정 내역"
