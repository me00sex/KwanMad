# 릴리스 절차 (Release Process)

Co lang의 버전 정책과 배포 절차. `docs/worklog/TODO.md`의 "릴리스" 항목을
대체한다.

## 버전 정책 — 워크스페이스 공유 버전

현재 모든 크레이트는 `[workspace.package] version`을 상속한다
(`version.workspace = true`). 32개 크레이트가 하나의 컴파일러 파이프라인으로
함께 출시되므로, 개별 버전 관리 비용 대비 이점이 없다 — Cargo 워크스페이스
표준 방식인 **공유 버전**을 유지한다.

개별 버전이 필요해지는 시점(예: co-lsp 라이브러리만 외부에 배포)에는:

1. 해당 크레이트의 `Cargo.toml`에서 `version.workspace = true`를 제거하고
   명시적 버전을 선언한다.
2. 이 문서의 절차는 동일 — 태그만 `co-cli/v0.3.0`처럼 크레이트별로 붙인다.

## 릴리스 체크리스트 (0.2.0 예시)

1. **CHANGELOG 정리** — `CHANGELOG.md`의 `[Unreleased]`를
   `## [0.2.0] — YYYY-MM-DD`로 교체. 누락된 변경을 이 시점에 채운다.
2. **버전 상향** — 루트 `Cargo.toml`의 `[workspace.package] version`을
   `0.2.0`으로.
   ```bash
   cargo check --workspace  # lock 파일 갱신 확인
   ```
3. **게이트 통과** — 배포 전 필수:
   ```bash
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets --all-features -- -D warnings
   cargo test --workspace
   cargo audit
   RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --workspace
   ```
   CI의 5개 job(Windows 풀테스트, Unix 코어, 크로스플랫폼 check+bench 컴파일,
   docs, security-audit)이 전부 녹색이면 동일하다.
4. **커밋 & 태그** — "release: 0.2.0" 커밋 후:
   ```bash
   git tag -a v0.2.0 -m "Co lang 0.2.0"
   git push origin v0.2.0   # 태그 푸시는 사용자가 직접 수행
   ```
5. **패키지 게시(선택)** — `co publish`는 현재 로컬 디렉터리
   레지스트리(`CO_REGISTRY`)만 지원한다. HTTP write API는
   `docs/registry-protocol-design.md`의 P3 이후 과제다.
6. **docs.rs** — crates.io에 게시하면 rustdoc이 자동 생성된다. 로컬
   확인은 `cargo doc --no-deps --workspace --open`.

## 게이트 중 하나라도 실패하면

릴리스 진행 금지. 실패한 게이트를 수정한 뒤 1번부터 다시. `Unreleased`에
있는 내용이 릴리스에 들어가지 않아도 되면 항목을 다음 릴리스로 미루고
CHANGELOG에서 분리한다.
