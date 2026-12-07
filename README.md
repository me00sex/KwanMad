# Co lang

범용 다국어·다중문법 프로그래밍 언어 플랫폼 (Rust 구현)

## 빠른 시작

```bash
# 빌드
cargo build --release

# 실행 (영어+Rust 스타일, 기본)
co run examples/hello_en.dokdo

# 한국어+Rust 스타일
co run examples/isomorph_ko.dokdo --profile korean

# 한국어+Python 스타일 (들여쓰기 문법)
co run examples/hello_ko_py.dokdo --profile korean-python

# 스페인어+Kotlin (도쿄도 프로파일, profiles/spanish-kotlin.dokdoprofile 필요)
co run examples/isomorph_es.dokdo --profile spanish-kotlin

# 바이트코드 VM 백엔드 (co-vm 스택 머신 — 힙 프레임이라 깊은 재귀도 안전)
co run examples/fib.dokdo --backend bytecode
```

## 지원 명령

```
co run <file>        실행 (--backend tree|bytecode|llvm, --release)
co check <file>      파싱 + 타입 체크만
co ast <file>        표준 AST 덤프 (--normalize로 식별자 정규화)
co mir <file>        MIR 덤프 (HIR → MIR 하강 결과 관찰)
co build <file>      네이티브 컴파일 (--backend c|llvm|wasm, --target, -O0..3)
co fmt [path]        포맷팅 (--check / --write)
co lint [path]       린트 (co-lint 9규칙 + co-borrow 소유권 검사)
co test [path]       테스트 실행 (--filter, -v)
co repl              REPL
co lsp               언어 서버 (LSP over stdio)
co ai [serve|context|tools]  AI 코딩 지원 (MCP stdio 서버 / 에이전트 컨텍스트 / 도구 목록)
co udl list|new      UDL 프로파일 관리
co new <name>        새 프로젝트 생성
co doctor            툴체인 진단
co add|remove <dep>  co.dokgo 의존성 관리
co lock              co.dokgo 스냅샷 → co.dokgo.lock
co publish           현재 프로젝트를 레지스트리에 게시
co yank|unyank       로컬 레지스트리 버전 yank/해제
co debug <file>      DAP 디버거 (stdio — launch/중단점/stackTrace/variables)
co convert <fmt>     외부 변환: json|csv|python|rust|c|js ↔ Co 소스 (- 로 stdin, --reverse)
```

## 언어 프로파일

| 프로파일 | 자연어 | 문법 |
|----------|--------|------|
| english (english-rust) | English | Rust |
| english-python | English | Python |
| korean | 한국어 | Rust |
| korean-python | 한국어 | Python |
| spanish-kotlin | Español | Kotlin (도쿄도 파일) |

프로파일은 `profiles/*.dokdoprofile` 파일로 확장 가능 (`co udl new <natural>-<syntax>`).

## 예제

- `examples/hello_en.dokdo` — English + Rust
- `examples/isomorph_ko.dokdo` — 한국어 + Rust
- `examples/hello_ko_py.dokdo` — 한국어 + Python (들여쓰기)
- `examples/fib.dokdo` — 재귀 피보나치 (세 백엔드 공통)
- `examples/test_demo.dokdo` — `co test` 데모
- `examples/gui_demo.dokdo` — Win32 네이티브 GUI (tree/bytecode)

## Crate 구조 (32 crates)

```
crates/
├── co-source       # 소스 파일 관리
├── co-span         # Span (위치 추적)
├── co-symbol       # Symbol interning
├── co-token        # Token 타입 정의
├── co-lexer        # Unicode Lexer (UDL 키워드 매핑, 들여쓰기)
├── co-udl          # Universal User-Defined Language (프로파일 시스템)
├── co-parser       # Universal Parser (Pratt + 메모이제이션)
├── co-ast          # Co AST
├── co-type         # 타입 테이블
├── co-typecheck    # 타입 체커
├── co-semantic     # Resolver (스코프/정의 검사)
├── co-hir          # HIR + desugar (for→while, 클로저 캡처)
├── co-mir          # MIR (SSA, drop glue)
├── co-borrow       # 소유권/차용 검사 (move 분석)
├── co-interpreter  # Tree-walking Interpreter
├── co-bytecode     # AST→바이트코드 컴파일러 (51 opcode)
├── co-vm           # 스택 VM (힙 프레임 + mark-sweep GC)
├── co-runtime-embedded # no_std 임베디드 런타임
├── co-gui          # Win32 네이티브 GUI 빌트인 (tree/bytecode 공용)
├── co-llvm         # LLVM 백엔드 (IR 생성)
├── co-cbackend     # AST → C11 트랜스파일러
├── co-cli          # CLI binary (co)
├── co-lsp          # 언어 서버
├── co-fmt          # 포매터
├── co-lint         # 린터
├── co-driver       # FFI/JNI/WASM 공용 소스 평가 드라이버
├── co-ffi          # C FFI (iOS/SPM)
├── co-jni          # Java/Android 바인딩
├── co-wasm         # 웹 바인딩 (C ABI wasm 모듈)
├── co-debug        # DAP 디버거 — 중단점(조건/함수/히트/로그), 스테핑, evaluate 구현
├── co-convert      # 외부 변환 — json/csv/python/rust/c/js 양방향 근사 변환
└── co-package      # 패키지 매니저 — 잠금 파일, 로컬·HTTP sparse 레지스트리, ed25519 인덱스 검증
```

## 백엔드

| 백엔드 | 명령 | 상태 |
|--------|------|------|
| tree (기본) | `co run <file>` | 전 기능 (try/catch, 메서드, 열거형 포함) |
| bytecode | `co run <file> --backend bytecode` | 스택 VM — impl 메서드·try/catch·구조체/enum/trait 선언 지원 |
| llvm | `co run <file> --backend llvm` / `co build --backend llvm` | 네이티브(Windows x64) — match·async·컬렉션 포함 대부분 지원, 동적 메서드·일부 컬렉션 메서드는 명시 오류 |
| c | `co build --backend c` | C11 트랜스파일 + C 컴파일러 — 인덱스 대입·For/Match·try/finally·async 지원, GUI는 명시 오류 |
| wasm | `co build --backend wasm` | WASI 모듈 생성 |

## GUI (Windows)

`co-gui`는 Win32 공용 컨트롤을 감싼 네이티브 GUI 빌트인을 제공한다.
`gui_window`/`gui_create`/`gui_run`처럼 `gui_` 접두사를 쓰며, 값은
정수·문자열·리스트·맵만 오가므로 tree 인터프리터와 바이트코드 VM이 같은
구현을 공유한다.

```bash
co run examples/gui_demo.dokdo --backend tree
# 또는
co run examples/gui_demo.dokdo --backend bytecode
```

- GUI는 현재 Windows(Win32)에서만 실제 위젯을 만든다. 다른 OS는 명시적
  오류를 반환한다.
- LLVM/WASM/C 빌드는 GUI를 지원하지 않는다. 해당 백엔드로 실행하면
  코드젠 이전에 지원 백엔드를 안내하는 오류가 난다.
- `gui_*` 빌트인의 전체 목록과 인자는 `co-gui`의 `BUILTINS`와
  `examples/gui_demo.dokdo`를 참조한다.

## AI 코딩 지원 (MCP)

`co ai`는 코드 에이전트가 Co lang 소스를 직접 검사·수정·실행할 수 있게 하는
MCP stdio 서버다. `co check`/`co run`과 같은 로더·타입체커·백엔드를 사용하므로
에이전트가 받는 진단과 실제 CLI 결과가 일치한다.

```json
{
  "mcpServers": {
    "co-lang": {
      "command": "co",
      "args": ["ai"]
    }
  }
}
```

도구: `co_check`, `co_lint`, `co_format`, `co_ast`, `co_run`,
`co_capabilities`. 소스 기반 도구는 `source`(임시 `.dokdo`) 또는 `path`(기존
파일)를 받으며, `profile`을 생략하면 `english-rust`를 쓴다. 모듈 `use`가
있는 프로젝트는 `path`를 사용한다. `co_run`은 사용자 권한으로 코드를
실행하므로 신뢰하는 에이전트에만 연결한다.

```bash
co ai context   # 에이전트 지침/설정 Markdown
co ai tools     # MCP 도구 카탈로그 JSON
```

## 테스트

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace   # 워크스페이스 전체 테스트
```

Windows CI는 위 세 명령을 LLVM과 함께 모두 실행한다. Linux/macOS CI는
`cargo check --workspace --all-targets --all-features`와 `co-llvm` 네이티브
런타임에 의존하지 않는 테스트를 실행한다. LLVM 백엔드는 현재 Windows
x64 전용이며, POSIX 이식은 `docs/worklog/TODO.md`의 "플랫폼 지원" 항목으로 남아 있다.

## 감사 수정 내역 (2026-12-02)

32개 crate를 실제 실행 결과 기준으로 감사하고, 백엔드마다 다르게 동작하거나
크래시·미구현으로 남아 있던 항목을 수정했다. 전체 항목과 회귀 테스트 이름은
`docs/worklog/TODO.md`에 있으며, 사용자 관점의 주요 변경은 다음과 같다.

### 백엔드 의미론 통일 (tree / bytecode / LLVM / WASM)

- **수치·비교**: 혼합 수치 연산(`7.0 / 2`, `1 + 2.5`)을 조용히 잘못
  계산하던 경로를 IEEE 연산 또는 명시적 타입 오류로 통일했다. `i64::MIN`
  부정 오버플로, Bool 순서 비교, NaN 비교, `truthy` 판정(Option/Result/Range
  포함), 복합 대입식의 값 규약도 백엔드별로 일치시켰다.
- **제어흐름·값**: 꼬리 `match` 문의 값 반환, 비수치 arm을 가진 `if`
  표현식, 표현식 위치 루프의 값, 블록 스코프/섀도잉, Unit 값 프록시를
  수정했다.
- **패턴·열거형**: or-pattern이 VM에서 항상 불일치하던 버그, 튜플 패턴의
  타입 게이트 누락, 0-인자 enum 변형, 중첩 enum 생성자 desugar, enum 타입
  주석 파라미터 전달을 고쳤다.
- ** 문자열·컬렉션**: 문자열 인덱싱과 유니코드 char 출력, 문자열 `for-in`
  순회, range 인덱싱/표시, 맵의 비정수 키와 char 키, 리스트 HOF 메서드,
  `len`/`get`/`index_of`의 타입별 의미론을 백엔드 공통으로 맞췄다.
- **LLVM**: boxed 인자/반환 ABI와 람다·클로저·thunk 전달, 중첩 람다
  캡처, 보수적 GC, catch 가능한 런타임 오류, 내장 메서드 디스패치,
  문자열/맵/Option/Result 메서드, 링커 실행 경로를 수정했다. 단일
  9,565줄 파일은 8개 모듈로 분리했다.
- **VM**: `impl` 메서드, `try/catch`, 구조체/enum/trait 선언, 가변 메서드
  (`push`/`insert`/`remove` 등), 중첩 `exec_until` unwinding, `main` 없는
  파일 진입점 검사를 구현·수정했다. 실패한 태스크가 throw 원본 값을
  보존하도록 `TaskError.thrown`/`pending_thrown` 경로를 추가했다.
- **비동기**: `await` 중첩·비태스크·재await, `select`, `is_done`, 태스크
  인터리빙 FIFO 순서, WASM uncaught 예외 출력을 검증하고 수정했다.

### C 트랜스파일

- 리스트 `push`/`pop`/`+=`와 비동종 리스트 concat 이후 `println`/`for-in`이
  변경 전 원소 타입을 계속 가정하던 표시 오류를 수정했다. 런타임 시그니처
  폴백과 동종 원소 분류 재계산으로 tree/VM과 출력·순회가 일치한다.
- 리스트/맵 인덱스 대입, For/Match, try/catch/finally, async는
  `c_backend_*` 회귀 테스트로 검증한다. GUI는 지원 백엔드를 안내하는
  명시 오류다.

### 프런트엔드·중간 표현

- `for`/`for-in`의 MIR lower와 `IterNext` 종료자, match lowering, drop
  glue, 빌트인 메서드 호출 lowering을 완성했다.
- 타입 체커의 혼합 수치 거부, 비수치 `+`/`*` 거부, enum 인식 3건,
  복합 타입 어노테이션 붕괴를 수정했다.
- 파서가 `{`의 맵/블록 재시도 중 오류를 삼키던 문제, `let`/`match` 등
  문장 위치 아이템 키워드의 모호성을 수정했다.
- 사용되지 않던 `co-runtime`, `co-grammar` crate를 제거하고 의존성을
  정리했다.

### GUI (Win32)

- 네이티브 위젯을 보강했다: `static`, `frame`, `vseparator`,
  `commandlink`, `splitbutton`, `number`, `readonly`, `url`/`hyperlink`,
  `balloon` tooltip.
- `selected`/`selection`에 `-1`을 주면 combobox/listbox/tab/listview의
  선택을 해제한다. 기존 구현은 음수를 0으로 clamp해 첫 항목을 선택했다.
  `-2` 이하와 listview 음수 인덱스는 명시적 오류다.
- slider/trackbar 초기 범위가 `[100, 0]`으로 뒤집혀 있던 문제를 고쳤고,
  `TBM_SETRANGE`의 16비트 packing 대신 `TBM_SETRANGEMIN/MAX`를 써서 음수
  및 32비트 범위를 보존한다. `min > max`는 거부한다.
- `readonly`/`max_length`는 edit 계열 컨트롤에서만 허용하고, 음수
  `max_length`는 거부한다.

### 도구·패키징

- LSP stdio E2E, DAP 중단점/스테핑/evaluate, MCP `co_ai` 도구
  (`co_check`, `co_lint`, `co_format`, `co_ast`, `co_run`,
  `co_capabilities`)를 실제 프로세스로 검증하는 테스트를 추가했다.
- `co run/build --backend`의 미지원 이름이 조용히 다른 백엔드로
  폴백하던 문제를 명시적 오류로 바꿨다.
- `co build --backend wasm -o foo.wasm`은 `foo.wasm`, `foo_run.js`,
  `foo_demo.html`을 만든다(`foo.wasm_run.js` 아님).
- 패키지 레지스트리 resolver, sparse HTTP, lock v2, ed25519 인덱스 검증,
  FFI/JNI/WASM 바인딩을 정비했다.

### 대표 회귀 테스트

`task_throw_binds_original_value`, `await_nested_and_non_task_values`,
`async_interleaving_order_matches_across_backends`,
`is_done_reports_task_completion`, `wasm_uncaught_exception_prints_message`,
`c_backend_*`, `selection_clear_and_range_validation`,
`every_registered_widget_can_be_created`.
