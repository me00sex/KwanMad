# Co lang — 패키지 레지스트리 프로토콜 설계

상태: 설계안 (미구현). 현재 `co-package`는 `CO_REGISTRY` 로컬 디렉터리
레지스트리만 제공한다(`crates/co-package/src/registry.rs` —
`<root>/<name>/<version>/` 레이아웃, `*`/`1.2.x`/정확 버전 매칭).

목표: Cargo sparse registry 수준의 HTTP 레지스트리를 추가하되,
로컬 디렉터리 레지스트리를 같은 trait의 오프라인 구현으로 유지한다.

## 1. 핵심 결정

| 항목 | 결정 | 이유 |
|---|---|---|
| 프로토콜 | HTTP(S) JSON-over-HTTP (sparse index) | git index 대비 단순, CDN 캐시 가능, Cargo와 동일 생태계 경험 |
| 패키지 포맷 | `.dokdo.tar.gz` (tar+gzip) | std만으로 구현 가능, 플랫폼 중립 |
| 무결성 | SHA-256 (index에 기록) | 현재 FNV-1a lock 해시를 업그레이드 — 충돌 저항 |
| 서명 | 선택적 — index에 `signatures` 필드, 정책은 프로젝트가 선택 | 초기엔 hash-only 허용, 서명은 후속 Phase |
| 권한 | 매니페스트 `[permissions]` 선언 + 런타임 capability 검사 | 네트워크/FS 접근을 패키지 단위로 제한 |
| 인증 | `~/.dokdo/credentials` 토큰 + `Authorization: Bearer` | private registry 지원, 비밀은 저장소 밖 |

## 2. 레지스트리 API (v1)

베이스 URL은 프로젝트 매니페스트 또는 전역 설정에서 지정:

```toml
# co.dokdo
[registry]
url = "https://registry.co-lang.dev"   # sparse index 루트
default = true                          # `co add` 기본 레지스트리
```

전역 fallback: `CO_REGISTRY_URL` env → `~/.dokdo/config.toml`의 `registry.url`.

### 2.1 엔드포인트

```
GET {base}/config.json                  레지스트리 기능/정책 광고
GET {base}/{name}                       sparse index — 버전당 1 JSON 라인
GET {base}/{name}/{version}/download    → .dokdo.tar.gz 바이트
GET {base}/{name}/{version}/co.dokdo    → 매니페스트 (선택, index에 없을 때)
```

이름 규칙: 소문자, `[a-z0-9_-]` — HTTP path에 그대로 사용.

### 2.2 `config.json`

```json
{
  "dl": "https://static.co-lang.dev/api/v1/crates",
  "api": "https://registry.co-lang.dev",
  "auth-required": false,
  "max-package-size": 52428800
}
```

### 2.3 sparse index (`GET /{name}`)

파일 끝에 개행으로 구분된 JSON 라인 — 각 라인이 한 버전:

```json
{"name":"co-math","vers":"0.1.0","deps":[],"cksum":"sha256:...",
 "features":{},"yanked":false,"links":null,"v":2}
{"name":"co-math","vers":"0.2.0","deps":[{"name":"co-util","req":"^1.0"}],
 "cksum":"sha256:...","features":{},"yanked":false,"v":2}
```

- `cksum`: `sha256:<hex>` — 다운로드 바이트의 해시, lock 파일에 기록.
- `yanked`: true면 신규 resolve에서 제외(기존 lock은 유지).
- 마지막 줄에 `{"v":2}` 같은 메타는 불필요 — 각 줄이 독립 JSON.

### 2.4 download

`GET {dl}/{name}/{version}/download` → `application/gzip` tar.
내부 구조:

```
co-math-0.1.0/
  co.dokdo          # 매니페스트 (필수)
  src/lib.dokdo        # 엔트리포인트 (co.dokdo의 [package] entry 또는 lib.dokdo|mod.dokdo|src/lib.dokdo 탐색)
  ...
```

설치는 `vendor/<name>/<version>` 경로에 압축 해제(구현됨 — 다중 버전
공존을 위해 버전 경로 필수). `co add`는 매니페스트 전체 의존을
resolve_tree로 풀어 인스턴스별로 설치하고, 임포터별 dep 바인딩을
`vendor/.co-deps`(INI: `[root]` + `[name@version]` 섹션)에 기록한다.
`use` 해석은 임포터 파일 경로로 컨텍스트를 결정해 올바른 버전
디렉터리를 고른다 — vendor 패키지 자체의 `co.dokdo`는 프로젝트로
오인되지 않도록 vendor/ 유무로 구분한다. dep 맵이 없으면 레거시
`vendor/<name>` flat 조회로 폴백한다.

**인스턴스별 심볼 네임스페이스**: dep 맵에 같은 패키지 이름의
인스턴스가 2개 이상이면 모듈 로더가 해당 인스턴스 파일의 최상위
아이템을 정의 시점에 `name@version::item`으로 리네임하고 파일
내부 참조를 재작성한다(`co-cli/src/symremap.rs`). 임포터는
`use`로 노출되는 아이템(bare use는 모듈 자체 정의 아이템만 —
비공개 임포트 비재수출, Rust와 동일 의미론)에 대해 유효 이름→
실제 선언 심볼 매핑을 받아 자신의 참조를 재작성하므로, a→c@1과
b→c@2가 같은 `c_ver`를 export해도 각자 올바른 버전에 바인딩된다.
전이적 임포트 아이템은 참조 해결용으로 항상 포함되지만 임포터의
평문 이름을 점유하지 않는다. 임포터 관점에서 유효 이름이 둘
이상의 인스턴스에 걸리거나 로컬 선언과 충돌하면 `ambiguous
symbol` 명시 오류로 수렴한다 — 조용한 오버라이딩은 없다.
단일 인스턴스 패키지와 비패키지 모듈은 리네임 없이 기존 동작을
유지한다. 잔여 한계: enum 변형 패턴의 한정자는 파서가 보존하지
않아 변형명 자체는 네임스페이스되지 않는다(기존 제약과 동일).

## 3. 해석(resolution)과 lock

### 3.1 요구사항 문법 확장

현재: `*`, `1.2.3`, `1.2.x`, `1.2`(접두사). 추가:

| 문법 | 의미 |
|---|---|
| `^1.2.3` | `>=1.2.3, <2.0.0` (Cargo 기본) |
| `~1.2.3` | `>=1.2.3, <1.3.0` |
| `>=1.2, <2.0` | 명시 범위 |
| `1.2.3 - 2.0.0` | inclusive 범위 (선택) |

기존 와일드카드는 그대로 — 하위호환.

### 3.2 resolver

1. `co.dokdo`의 직접 의존 수집 → 각 이름의 index fetch.
2. 후보 = req 매칭 && !yanked, 최고 버전 선택 (현재 `LocalRegistry::resolve`와 동일 규칙).
3. 선택된 버전의 `deps`를 재귀적으로 resolve — dep 엣지별로 요구를
   만족하는 기존 인스턴스를 우선 공유하고, 없으면 새 인스턴스를 높은
   버전부터 생성한다. **다중 버전 공존**: 같은 이름이라도 엣지별 요구가
   교차하지 않으면 서로 다른 버전의 인스턴스가 공존한다(구현됨 —
   `resolve.rs`의 인스턴스 그래프 resolver). unify는 "기존 인스턴스
   공유 우선" 휴리스틱으로 유지되며, 바인딩된 엣지의 재탐색은 하지
   않으므로 최적 인스턴스 수보다 많아질 수 있다(정확성에는 영향 없음).
4. 전이 의존의 req도 검증 — lock에 전체 그래프 기록.

### 3.3 lock 파일 (`co.dokgo.lock` → `co.lock` v3)

현재 FNV-1a 해시만 기록 → v3 포맷(구현됨 — 다중 버전 인스턴스 그래프):

```toml
version = 3
manifest_hash = "sha256:..."

[[package]]
name = "co-math"
version = "0.1.0"
source = "registry:https://registry.co-lang.dev"
checksum = "sha256:..."
dependencies = [
  { name = "co-util", version = "1.4.0" },
]

[metadata]
resolved_at = "2026-..."
```

`dependencies` 엣지는 `{ name, version }` 인라인 테이블로 바인딩된
인스턴스를 명시한다 — 같은 이름의 여러 버전이 공존할 때 이름만으로는
대상을 특정할 수 없기 때문. 인스턴스 키는 `name@version` 조합으로
유일하다.

`co lock`은 네트워크 없이 index 캐시(`~/.dokdo/index-cache/<name>`)만으로
가능 — `--offline` 플래그로 강제 가능.

## 4. 무결성/서명/권한

### 4.1 무결성 (Phase 1부터 필수)

- 다운로드 후 `sha256` 검증 — 불일치 시 설치 거부 + 명시적 오류.
- lock의 checksum과 재다운로드 해시 비교 — 변조 탐지.
- 로컬 `hash_tree`(FNV-1a)는 진단용으로 유지하되 보안 경계는 SHA-256.

### 4.2 서명 (Phase 3, 선택적)

index에 `signatures: ["ed25519:<b64>"]` 필드 추가 가능 — 검증자는
`~/.dokdo/registry-keys`의 공개키로 index 라인 자체를 검증.
정책은 프로젝트별:

```toml
[registry]
require-signatures = false   # true면 서명 없는 패키지 거부
trusted-keys = ["ed25519:ABC..."]
```

### 4.3 권한 (Phase 2)

패키지 매니페스트에 선언:

```toml
[permissions]
fs.read = ["./data/**"]
fs.write = []
net = false
```

- 인터프리터: FS 접근 시 capability 검사 — 현재 인터프리터에 FS API가
  없으므로, 향후 `std::fs` 바인딩 추가 시 이 계약을 따른다.
- `net = true` 패키지가 HTTP fetch를 쓰려면 별도 opt-in.
- 위반 시 `permission denied: package 'x' requires fs.write` 명시 오류.

## 5. 구현 단계

| Phase | 내용 | 파일 |
|---|---|---|
| P1 | `Registry` trait 추출 + `HttpRegistry` (index fetch, download, sha256 검증) | `co-package/src/registry_http.rs` |
| P2 | semver 확장(`^`,`~`,`범위`) + 재귀 resolver + lock v2 | `co-package/src/resolve.rs` |
| P3 | 서명 검증(선택) + credentials + `[permissions]` 선언 파싱 | `co-package/src/sign.rs`, `co-lint` 권한 검사 |
| P4 | 캐시 계층(`~/.dokdo/index-cache`, `~/.dokdo/cache`) + `co add --offline` | `co-package/src/cache.rs` |
| P5 | `co publish` 최소 구현(로컬 레지스트리 push) — 원격 publish는 인증 정책 확정 후 | `co-cli` |

HTTP 클라이언트는 새 의존성 없이 `std::net::TcpStream` + TLS는 플랫폼
SCHANNEL/보안 채널 또는 `ureq`/`reqwest` 중 택1 — **의존성 추가 전
프로젝트 정책 확인 필요**(현재 workspace는 외부 HTTP 클라이언트 없음).

## 6. 호환성/마이그레이션

- `LocalRegistry`는 `Registry` trait 구현체로 유지 — 기존 `CO_REGISTRY`
  디렉터리와 테스트가 그대로 동작.
- lock v1(FNV) 읽기 → v2로 자동 업그레이드, 쓰기는 v2만.
- `co add`는 기본 레지스트리 순서: 프로젝트 `[registry]` → env →
  `~/.dokdo/config.toml` → 로컬 `CO_REGISTRY` 디렉터리(오프라인 폴백).
- vendor/ 설치 경로와 `use` 해석은 변경 없음 — 백엔드 영향 0.

## 7. 리스크

- **TLS 의존성** — std만으로 HTTPS 불가. `ureq`(rustls) vs OS 네이티브
  채널 vs 외부 `curl` 호출 중 택일 필요. 오프라인/내부 레지스트리가
  주 용도면 HTTP-only + 배포 시 TLS termination도 허용 가능.
- **버전 충돌** — 다중 버전 허용 여부가 lock 포맷과 resolver 복잡도를
  좌우. v1은 단일 버전 unify(충돌 시 오류)로 단순화.
- **신뢰 모델** — 서명 없이 hash만이면 index 자체가 오염되면 공격 가능.
  `require-signatures`를 프로덕션 기본값으로 할지는 별도 결정.
