# Co lang — VS Code Extension

Co lang 언어 지원 확장: 구문강조, 자동완성, 진단, 호버, 정의 이동.

## 설치

### 1. `co` CLI 설치 (필수)

```bash
cargo build --release
# target/release/co.exe 가 PATH에 있거나
# VS Code 설정에서 coLang.serverPath 에 전체 경로 지정
```

### 2. 확장 설치

**방법 A — 개발자 모드:**
```bash
# 확장 디렉터리를 %USERPROFILE%\.vscode\extensions\keelcode.co-lang-0.1.0 로 복사
# 또는: VS Code → 확장 패널 → "VSIX 설치" (vsce package 로 생성한 vsix)
```

**방법 B — vsce로 패키징:**
```bash
npm i -g @vscode/vsce
cd co-vscode && vsce package
code --install-extension co-lang-0.1.0.vsix
```

## 제공 기능

| 기능 | 구현 |
|---|---|
| 구문강조 | `syntax/co.tmLanguage.json` — 영어/한국어 키워드, 타입, 내장함수, 연산자, 주석(//, /* */, #), 문자열, 숫자 |
| 자동완성 | LSP (`co lsp`) — 키워드/타입/내장함수 + 문서 내 사용자 식별자 |
| 진단 | LSP — 파싱 오류 + 타입 검사 오류 (실시간 publishDiagnostics) |
| 호버 | LSP — 함수 시그니처, 내장함수 설명 |
| 정의 이동 | LSP — 함수 정의 위치 |
| 아웃라인 | LSP — 최상위 함수 |

## 설정

```json
{
  "coLang.serverPath": "co",          // co 실행 파일 경로
  "coLang.profile": "korean-python"   // 기본 UDL 프로파일 (.dokdoprofile 경로 가능)
}
```

## LSP 서버 직접 실행 (테스트)

```bash
co lsp
# stdin/stdout 으로 JSON-RPC 3.17 프레임(Content-Length) 통신
```

지원 메서드: initialize, textDocument/didOpen|didChange|didClose,
textDocument/completion|hover|definition|documentSymbol, publishDiagnostics
