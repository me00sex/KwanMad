# 표준 라이브러리 배치 1 (문자열 10) 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans (Native) or superpowers:subagent-driven-development. Steps use checkbox (`- [ ]`) syntax.

**Goal:** 문자열 빌트인 10개(upper/lower/trim/replace/starts_with/ends_with/index_of/char_at/substring/repeat)를 4백엔드 패리티로 추가.

**Architecture:** 의미는 char 기반 단일 규격(설계 문서 표)이며 6개 터치 포인트가 같은 규격을 구현. 각 태스크가 한 터치 포인트를 담당하고 마지막 e2e 패리티 테스트가 규격 일치를 증명.

**Tech Stack:** Rust workspace, LLVM IR 문자열 런타임(runtime.rs), C 코드젠(co-cbackend), cargo test.

**Spec:** `docs/superpowers/specs/2026-12-01-stdlib-batch1-strings-design.md`

## Global Constraints

- 모든 의미는 설계 문서의 시그니처·엣지 표를 그대로 따른다(인덱스/오류/clamp 규격 변경 금지).
- char 기반 — byte 인덱스를 노출하는 어떤 경로도 만들지 않는다.
- 각 태스크 RED 확인 후 구현. `cargo test -p <crate>` 통과가 태스크 완료 조건.
- 최종: `cargo test --workspace` (기준선 1,064 passed 이상) + 4백엔드 e2e 동일 출력.
- 워크스페이스 재포맷 금지, 커밋 없음(사용자 지시 시만).

## Review Focus

- 한글/이모지 문자열: char_at·substring·index_of가 멀티바이트에서 char 단위로 동작하는가 (Task 2/3/5/6 공통 — Task 7의 e2e가 한글 케이스를 반드시 포함).
- 빈 문자열·범위 밖 인덱스·음수 count 등 엣지가 표 그대로 오류/빈값으로 분기하는가.
- VM의 Builtin enum 값 추가로 기존 opcode 대응 테이블(value.rs 24→..)이 밀리지 않는가.

---

### Task 1: co-udl — BuiltinId + 별칭 등록

**Files:**
- Modify: `crates/co-udl/src/lib.rs` (BuiltinId enum + english_rust/korean/japanese)
- Test: `crates/co-udl/src/lib.rs` 테스트 모듈

**Interfaces:**
- Produces: `BuiltinId::{Upper,Lower,Trim,Replace,StartsWith,EndsWith,IndexOf,CharAt,Substring,Repeat}`; english 이름 10개, korean 대문자/소문자/공백제거/바꾸기/시작하는가/끝나는가/찾기/글자/부분문자열/반복, japanese 上段 표기(実装자가既存 스타일에 맞춤).

- [ ] **Step 1: 실패 테스트** — 신규 10개 BuiltinId가 영어/한글 별칭으로 조회됨을 assert (korean 프로필에서 `대문자` → BuiltinId::Upper 등 3개 언어 샘플).
- [ ] **Step 2: RED** — `cargo test -p co-udl` FAIL
- [ ] **Step 3: 구현** — enum 변형 + functions.insert 3 프로필
- [ ] **Step 4: GREEN** — `cargo test -p co-udl` PASS

### Task 2: co-interpreter — 의미 구현

**Files:**
- Modify: `crates/co-interpreter/src/lib.rs` (등록), `crates/co-interpreter/src/eval.rs` (match arms)
- Test: eval.rs 테스트 모듈

- [ ] **Step 1: 실패 테스트** — 표의 정상 케이스 10개 + 엣지(char_at OOB 오류, char_at 음수, substring clamp, repeat n=0, replace 빈 from 오류, index_of -1, 한글 2바이트 문자열 char_at) ≥ 15 assert
- [ ] **Step 2: RED** — `cargo test -p co-interpreter` FAIL
- [ ] **Step 3: 구현** — `s.chars()` 기반 구현. 유니코드 대소문자는 `char::to_uppercase` 조립(문자열 직렬화 후 `to_uppercase` 재사용 가능)
- [ ] **Step 4: GREEN** — `cargo test -p co-interpreter` PASS

### Task 3: co-vm — Builtin enum + 의미

**Files:**
- Modify: `crates/co-vm/src/value.rs` (Builtin enum + 숫자 매핑 + 이름), `crates/co-vm/src/interpreter.rs` (테이블 + match arms)
- Test: interpreter.rs 테스트 모듈

- [ ] **Step 1: 실패 테스트** — VM 상에서 Task 2와 동일 어설션 세트
- [ ] **Step 2: RED** — `cargo test -p co-vm` FAIL
- [ ] **Step 3: 구현** — Task 2와 같은 규격 재구현(VM은 독립 실행기)
- [ ] **Step 4: GREEN** — `cargo test -p co-vm` PASS

### Task 4: co-typecheck — 서명

**Files:**
- Modify: `crates/co-typecheck/src/lib.rs` (빌트인 서명 테이블)
- Test: 테스트 모듈

- [ ] **Step 1: 실패 테스트** — `upper("a")` → Str, `index_of("a","b")` → Int, `substring("a",0,1)` → Str, arity 오류 1건
- [ ] **Step 2: RED → Step 3: 구현 → Step 4: GREEN** — `cargo test -p co-typecheck`

### Task 5: co-llvm — emitter + IR 런타임

**Files:**
- Modify: `crates/co-llvm/src/emitter.rs` (빌트인 디스패치 10개), `crates/co-llvm/src/runtime.rs` (RT_CORE 또는 신규 STR_RT 상수: char 슬라이싱/검색/인코딩 헬퍼 — UTF-8 스캔 기반)
- Test: `crates/co-llvm/src/tests.rs` + cli e2e

- [ ] **Step 1: 실패 테스트** — tests.rs의 lli 기반 기존 패턴으로 char_at/substring(한글 포함) 검증. (IR은 컴파일타임 검증 불가 — 런타임 테스트가 유일 증거)
- [ ] **Step 2: RED → Step 3: 구현 → Step 4: GREEN** — `cargo test -p co-llvm` + 대상 e2e

### Task 6: co-cbackend — C 방출

**Files:**
- Modify: `crates/co-cbackend/src/lib.rs` (빌트인 함수 방출 + C 런타임 헬퍼: char 기반 인덱싱은 UTF-8 decode 필요 — 기존 문자열 헬퍼 재사용)
- Test: cli.rs `c_backend_*` 패턴

- [ ] **Step 1: 실패 테스트(cli.rs)** — 10개 C 백엔드 실행 assert
- [ ] **Step 2: RED → Step 3: 구현 → Step 4: GREEN** — `cargo test -p co-cli --test cli`

### Task 7: 4백엔드 패리티 e2e

**Files:**
- Create: `examples/stdlib_strings.dokdo` (한글 포함, 10개 전부 사용, 결과 합산 출력)
- Modify: `crates/co-cli/tests/cli.rs` (패리티 테스트 1개 — 기존 패턴 재사용)

- [ ] **Step 1: e2e 프로그램 작성 + 패리티 테스트** — 인터프리터/VM/LLVM/C 출력 동일 assert
- [ ] **Step 2: RED(존재 확인 후) → Step 3: GREEN** — `cargo test -p co-cli --test cli`
- [ ] **Step 4: 전체 검증** — `cargo test --workspace` 1,064 passed 이상

## 실행 순서

Task 1→7 고정(각각 선행 인터페이스 소비). Native(인라인) 실행 추천.
