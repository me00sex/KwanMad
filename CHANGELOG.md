# Changelog

형식: [Keep a Changelog](https://keepachangelog.com/co/1.1.0/) 1.1.0.
버전: [SemVer](https://semver.org/lang/co/) — 워크스페이스 전 크레이트가 동일 버전을 공유한다.

## [Unreleased]

### 2026-12-04 심층 리뷰 반영

- **수정** — `co check`/`run`/`fmt`/`lint`에서 한국어·일본어 소스의 파스 진단이
  멀티바이트 문자 경계에서 패닉하던 결함 제거 (`co-cli::line_col`).
- **수정** — `co convert python`의 `elif`/`else` 변환이 파싱 불가능한
  출력(`}`와 `else` 분리)을 만들던 결함 제거. 닫는 중괄호 들여쓰기도
  여는 규칙과 일치시켰다.
- **수정** — `co convert rust`가 `rfind(')')`로 한 줄 본문(`fn f() { … }`)과
  튜플 타입 매개변수(`p: (i32, i32)`)를 잘못 해석하던 결함 제거 —
  미지원 입력은 망가뜨리지 않고 경고로 처리.
- **변경** — LLVM 백엔드 치명적 런타임 오류(`co:die`) 메시지를
  tree/bytecode 백엔드와 동일한 `error: interpreter error: <msg>` 형식으로 통일.
  catchable 예외 페이로드에는 적용하지 않는다.
- **리팩터** — `co-cbackend`(22k 줄)를 `emit_stmt`/`emit_expr`/`runtime_prelude`
  모듈로 분리하고 생성 C 불변식 직접 테스트 4개 추가.
- **리팩터** — `co-cli`에서 진단 유틸(`diag`)과 툴체인 탐지(`toolchain`) 모듈 분리.
- **문서** — 루트 작업 문서(TODO, progress, 감사 보고서 등)를 `docs/worklog/`로 이동.
- **추가** — `LICENSE-MIT`/`LICENSE-APACHE`(매니페스트 선언과 일치), 본 CHANGELOG,
  `rust-toolchain.toml` 툴체인 고정, CI `security-audit` job.
- **추가** — criterion 벤치마크(`crates/co-bench`: lex/parse/interpret/vm),
  프로퍼티 테스트(파서·co-convert 임의 입력 패닉 금지, 유효 JSON→Co 파싱,
  CSV 행 보존). 프로퍼티 테스트에서 `co-lexer` 미종결 백틱 문자열 패닉을
  발견해 수정했다.
- **추가** — `docs/RELEASE.md` 릴리스 절차(공유 버전 정책 + 0.2.0 체크리스트),
  CI `docs` job(rustdoc `-D warnings` — 28건 경고 모두 수정),
  크로스플랫폼 job에 벤치마크 컴파일 검증.

## [0.1.0] — 2026-12-01

- Co lang 멀티백엔드 컴파일러 워크스페이스 초기 공개:
  렉서→파서→타입체크→인터프리터/바이트코드 VM/C·LLVM·WASM 백엔드,
  CLI(fmt/lint/test/debug/LSP/REPL), UDL 프로파일, 패키지 레지스트리.
