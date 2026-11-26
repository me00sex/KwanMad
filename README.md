# KO Lang

범용 다국어·다중문법 프로그래밍 언어 플랫폼 (Rust 구현)

## 빠른 시작

```bash
# 빌드
cargo build --release

# 실행 (영어+Rust 스타일, 기본)
ko run examples/hello_en.ko

# 한국어+Rust 스타일
ko run examples/isomorph_ko.ko --profile korean

# 일본어+C 스타일
ko run examples/isomorph_ja.ko --profile japanese

# 한국어+Python 스타일 (들여쓰기 문법)
ko run examples/hello_ko_py.ko --profile korean-python

# 스페인어+Kotlin (도쿄도 프로파일, profiles/spanish-kotlin.dokdo 필요)
ko run examples/isomorph_es.ko --profile spanish-kotlin

# 바이트코드 VM 백엔드 (ko-vm 스택 머신 — 힙 프레임이라 깊은 재귀도 안전)
ko run examples/fib.ko --backend bytecode
```

## 지원 명령

```
ko run <file>        실행 (--backend tree|bytecode|llvm, --release)
ko check <file>      파싱 + 타입 체크만
ko ast <file>        표준 AST 덤프 (--normalize로 식별자 정규화)
ko mir <file>        MIR 덤프 (HIR → MIR 하강 결과 관찰)
ko build <file>      네이티브 컴파일 (--backend c|llvm|wasm, --target, -O0..3)
ko fmt [path]        포맷팅 (--check / --write)
ko lint [path]       린트 (ko-lint 10규칙 + ko-borrow 소유권 검사)
ko test [path]       테스트 실행 (--filter, -v)
ko repl              REPL
ko lsp               언어 서버 (LSP over stdio)
ko udl list|new      UDL 프로파일 관리
ko new <name>        새 프로젝트 생성
ko doctor            툴체인 진단
ko add|remove <dep>  ko.dokgo 의존성 관리
ko lock              ko.dokgo 스냅샷 → ko.dokgo.lock
ko debug <file>      DAP 디버거 (stdio — launch/중단점/stackTrace/variables)
ko convert <fmt>     외부 변환: json|csv|python → KO 소스 (- 로 stdin)
```

## 언어 프로파일

| 프로파일 | 자연어 | 문법 |
|----------|--------|------|
| english (english-rust) | English | Rust |
| english-python | English | Python |
| korean | 한국어 | Rust |
| korean-python | 한국어 | Python |
| japanese | 日本語 | C |
| spanish-kotlin | Español | Kotlin (도쿄도 파일) |

프로파일은 `profiles/*.dokdo` 파일로 확장 가능 (`ko udl new <natural>-<syntax>`).

## 예제

- `examples/hello_en.ko` — English + Rust
- `examples/isomorph_ko.ko` — 한국어 + Rust
- `examples/isomorph_ja.ko` — 日本語 + C
- `examples/hello_ko_py.ko` — 한국어 + Python (들여쓰기)
- `examples/fib.ko` — 재귀 피보나치 (세 백엔드 공통)
- `examples/test_demo.ko` — `ko test` 데모

## Crate 구조 (31 crates)

```
crates/
├── ko-source       # 소스 파일 관리
├── ko-span         # Span (위치 추적)
├── ko-symbol       # Symbol interning
├── ko-token        # Token 타입 정의
├── ko-lexer        # Unicode Lexer (UDL 키워드 매핑, 들여쓰기)
├── ko-grammar      # PEG 파싱 엔진 (메모이제이션)
├── ko-udl          # Universal User-Defined Language (프로파일 시스템)
├── ko-parser       # Universal Parser (Pratt)
├── ko-ast          # KO AST
├── ko-type         # 타입 테이블
├── ko-typecheck    # 타입 체커
├── ko-semantic     # Resolver (스코프/정의 검사)
├── ko-hir          # HIR + desugar (for→while, 클로저 캡처)
├── ko-mir          # MIR (SSA, drop glue)
├── ko-borrow       # 소유권/차용 검사 (move 분석)
├── ko-interpreter  # Tree-walking Interpreter
├── ko-bytecode     # AST→바이트코드 컴파일러 (51 opcode)
├── ko-vm           # 스택 VM (힙 프레임 + mark-sweep GC)
├── ko-runtime      # C 런타임 (LLVM 백엔드 링크용)
├── ko-runtime-embedded # no_std 임베디드 런타임
├── ko-llvm         # LLVM 백엔드 (IR 생성)
├── ko-cli          # CLI binary (ko)
├── ko-lsp          # 언어 서버
├── ko-fmt          # 포매터
├── ko-lint         # 린터
├── ko-ffi          # C FFI (iOS/SPM)
├── ko-jni          # Java/Android 바인딩
├── ko-wasm         # 웹 바인딩 (C ABI wasm 모듈)
├── ko-debug        # DAP 디버거 — launch/중단점/stackTrace 구현, evaluate/watch 미지원
├── ko-convert      # 외부 변환 — json/csv/python-subset → KO (Rust/C/JS 미구현)
└── ko-package      # 패키지 매니저 — 잠금 파일(ko lock) 구현, 레지스트리/서명은 미구현
```

## 백엔드

| 백엔드 | 명령 | 상태 |
|--------|------|------|
| tree (기본) | `ko run <file>` | 전 기능 (try/catch, 메서드, 열거형 포함) |
| bytecode | `ko run <file> --backend bytecode` | 스택 VM — impl 메서드·try/catch·구조체/enum/trait 선언 지원 |
| llvm | `ko run <file> --backend llvm` / `ko build --backend llvm` | 네이티브 — match 문·일부 표현식은 미지원 |
| c | `ko build --backend c` | 트랜스파일 + cl.exe — 인덱스 대입·For/Match 등 미지원 |
| wasm | `ko build --backend wasm` | WASI 모듈 생성 |

## 테스트

```bash
cargo test --workspace   # 590+ 테스트
```
