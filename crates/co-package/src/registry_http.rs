//! HTTP sparse-index 패키지 레지스트리 (`docs/registry-protocol-design.md` P1).
//!
//! 프로토콜:
//! - `GET {base}/config.json` — `dl` 다운로드 URL 템플릿 광고(선택)
//! - `GET {base}/{name}` — 버전당 1 JSON 라인의 sparse index
//! - `GET {dl}/{name}/{version}/download` — `.dokdo.tar.gz` 패키지 아카이브
//!
//! 무결성: index의 `cksum`(`sha256:<hex>`)과 다운로드 바이트를 대조한다.
//! 아카이브는 tar+gzip이며 최상위 디렉터리 컴포넌트는 벗겨서 설치한다.
//! `..`/절대경로 엔트리는 거부한다.
//!
//! TLS는 `ureq`(rustls) 경유 — 순수 Rust라 Windows/macOS/Linux 동일 동작.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::registry::{
    cmp_version, hash_tree, version_matches, Installed, LocalRegistry, RegistryResult,
};

/// HTTP 레지스트리 클라이언트.
#[derive(Debug, Clone)]
pub struct HttpRegistry {
    /// index 루트 — trailing slash 없이 정규화된다.
    pub base: String,
    /// `~/.dokdo/index-cache/<base-hash>/` — 비어 있으면 캐시 비활성.
    pub cache_dir: Option<PathBuf>,
    /// true면 네트워크 없이 캐시만 사용한다.
    pub offline: bool,
    /// 인덱스 서명 검증 정책 — 비어 있으면 검증 비활성.
    pub policy: super::sign::SignaturePolicy,
}

/// index의 한 버전 엔트리.
#[derive(Debug, Clone, Deserialize)]
pub struct IndexEntry {
    pub name: String,
    pub vers: String,
    /// `sha256:<hex>` — 다운로드 바이트의 해시.
    #[serde(default)]
    pub cksum: String,
    #[serde(default)]
    pub yanked: bool,
    /// 전이 의존 (resolver P2에서 사용 — 현재는 파싱만).
    #[serde(default)]
    pub deps: Vec<IndexDep>,
    /// `ed25519:<base64>` detached 서명 목록 (선택).
    #[serde(default)]
    pub signatures: Vec<String>,
    /// 서명 검증용 원본 라인 — 파싱 후 채운다.
    #[serde(skip)]
    pub raw_line: String,
}

/// index 엔트리의 의존 한 줄.
#[derive(Debug, Clone, Deserialize)]
pub struct IndexDep {
    pub name: String,
    #[serde(default)]
    pub req: String,
}

/// resolve 결과 — 아직 다운로드하지 않은 원격 패키지.
#[derive(Debug, Clone)]
pub struct RemotePackage {
    pub name: String,
    pub version: String,
    /// 다운로드 URL.
    pub url: String,
    /// `sha256:<hex>` 또는 비어 있음(검증 생략 — 로컬 테스트용).
    pub cksum: String,
}

/// `config.json`의 `dl` 템플릿 — `{crate}`/`{version}` 플레이스홀더 지원.
#[derive(Debug, Clone, Deserialize)]
struct RegistryConfig {
    #[serde(default)]
    dl: Option<String>,
}

impl HttpRegistry {
    /// 명시적 base URL로 연다. `http://`/`https://`만 허용한다.
    pub fn open(base: impl Into<String>) -> RegistryResult<Self> {
        let base = base.into().trim_end_matches('/').to_string();
        if !base.starts_with("http://") && !base.starts_with("https://") {
            return Err(format!(
                "registry url must start with http:// or https:// (got '{base}')"
            ));
        }
        // 평문 http는 경로상 공격자가 index와 cksum을 함께 위조할 수
        // 있다(sha256은 일관성만 검증). 서명 검증은 opt-in이므로
        // 최소한의 경고를 남긴다.
        if base.starts_with("http://") {
            eprintln!(
                "warning: registry '{base}' uses plaintext http — package integrity is not authenticated"
            );
        }
        let cache_dir = default_cache_dir(&base);
        Ok(Self {
            base,
            cache_dir,
            offline: false,
            policy: super::sign::SignaturePolicy::default(),
        })
    }

    /// 오프라인 모드 — 캐시만 사용, 네트워크 요청 금지.
    pub fn set_offline(&mut self, offline: bool) {
        self.offline = offline;
    }

    /// 서명 검증 정책 설정 — `[registry] trusted-keys`가 있으면 활성화.
    pub fn set_policy(&mut self, policy: super::sign::SignaturePolicy) {
        self.policy = policy;
    }

    fn get(&self, path: &str) -> RegistryResult<Vec<u8>> {
        let url = format!("{}{path}", self.base);
        let mut resp = ureq::get(&url)
            .call()
            .map_err(|e| format!("GET {url} failed: {e}"))?;
        read_body_capped(&mut resp.body_mut().as_reader(), MAX_BODY_BYTES)
            .map_err(|e| format!("reading {url} body failed: {e}"))
    }

    /// 캐시 가능한 GET — index/config.json 전용.
    /// offline이면 캐시만, 온라인이면 네트워크 우선 + 실패 시 캐시 폴백.
    fn get_cached(&self, cache_key: &str, path: &str) -> RegistryResult<Vec<u8>> {
        let cache_file = self.cache_dir.as_ref().map(|d| d.join(cache_key));
        if self.offline {
            let f = cache_file.ok_or("offline mode but no cache directory")?;
            return std::fs::read(&f).map_err(|e| {
                format!(
                    "offline mode: no cached index for '{cache_key}' ({}): {e}",
                    f.display()
                )
            });
        }
        match self.get(path) {
            Ok(bytes) => {
                if let Some(f) = &cache_file {
                    if let Some(parent) = f.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    // 원자적 쓰기 — 직접 쓰다 죽으면 캐시가 잘린 채 남아
                    // 다음 읽기가 손상 데이터를 반환할 수 있다.
                    let _ = atomic_write(f, &bytes);
                }
                Ok(bytes)
            }
            Err(net_err) => {
                if let Some(f) = &cache_file {
                    if let Ok(bytes) = std::fs::read(f) {
                        return Ok(bytes);
                    }
                }
                Err(net_err)
            }
        }
    }

    /// sparse index 전체를 가져와 파싱한다.
    pub fn index(&self, name: &str) -> RegistryResult<Vec<IndexEntry>> {
        let bytes = self.get_cached(&format!("index-{name}"), &format!("/{name}"))?;
        let text = String::from_utf8(bytes)
            .map_err(|e| format!("index for '{name}' is not UTF-8: {e}"))?;
        let mut out = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut entry: IndexEntry = serde_json::from_str(line)
                .map_err(|e| format!("index for '{name}' line {} is invalid JSON: {e}", i + 1))?;
            entry.raw_line = line.to_string();
            // 서명 정책 활성 시 미검증/위조 엔트리는 yanked처럼 제외한다.
            if self.policy.is_active()
                && !super::sign::verify_line(line, &entry.signatures, &self.policy)?
            {
                continue;
            }
            out.push(entry);
        }
        Ok(out)
    }

    /// 요구사항에 맞는 최고 버전의 다운로드 정보를 반환한다.
    /// yanked 버전은 제외한다.
    pub fn resolve(&self, name: &str, req: &str) -> RegistryResult<RemotePackage> {
        let entries = self.index(name)?;
        let mut best: Option<&IndexEntry> = None;
        for e in entries
            .iter()
            .filter(|e| !e.yanked && version_matches(req, &e.vers))
        {
            if best.is_none_or(|b| cmp_version(&e.vers, &b.vers) == std::cmp::Ordering::Greater) {
                best = Some(e);
            }
        }
        let Some(e) = best else {
            return Err(format!(
                "package '{name}' has no version matching '{req}' in registry {}",
                self.base
            ));
        };
        Ok(RemotePackage {
            name: name.to_string(),
            version: e.vers.clone(),
            url: self.download_url(name, &e.vers)?,
            cksum: e.cksum.clone(),
        })
    }

    /// `config.json`의 `dl` 템플릿을 반영한 다운로드 URL.
    /// config가 없거나 `dl`이 없으면 `{base}/{name}/{version}/download`.
    fn download_url(&self, name: &str, version: &str) -> RegistryResult<String> {
        let tpl = self
            .get_cached("config.json", "/config.json")
            .ok()
            .and_then(|b| serde_json::from_slice::<RegistryConfig>(&b).ok())
            .and_then(|c| c.dl);
        Ok(match tpl {
            Some(t) => t.replace("{crate}", name).replace("{version}", version),
            None => format!("{}/{name}/{version}/download", self.base),
        })
    }

    /// 아카이브 바이트를 받아 sha256을 검증하고 `dest/<name>`에 해제한다.
    pub fn install(&self, name: &str, req: &str, dest: &Path) -> RegistryResult<Installed> {
        let pkg = self.resolve(name, req)?;
        let target = dest.join(name);
        self.install_pkg(
            name,
            &pkg.version,
            &pkg.url,
            Some(pkg.cksum.as_str()),
            &target,
        )
    }

    /// 정확한 버전을 `target` 디렉터리에 해제한다 — 다중 버전 설치용.
    /// yanked는 신규 resolve만 막으므로 명시 버전 설치는 허용한다.
    pub fn install_version(
        &self,
        name: &str,
        version: &str,
        target: &Path,
    ) -> RegistryResult<Installed> {
        let entries = self.index(name)?;
        let Some(e) = entries.into_iter().find(|e| e.vers == version) else {
            return Err(format!(
                "package '{name}' has no version '{version}' in registry {}",
                self.base
            ));
        };
        let url = self.download_url(name, version)?;
        self.install_pkg(name, version, &url, Some(&e.cksum), target)
    }

    /// 다운로드→체크섬 검증→해제 공통 경로. `target`이 최종 위치다.
    fn install_pkg(
        &self,
        name: &str,
        version: &str,
        url: &str,
        cksum: Option<&str>,
        target: &Path,
    ) -> RegistryResult<Installed> {
        // 오프라인 + 이미 vendor에 설치돼 있으면 재다운로드 없이 재사용.
        if self.offline && target.is_dir() {
            let hash = hash_tree(target)?;
            return Ok(Installed {
                name: name.to_string(),
                version: version.to_string(),
                path: target.to_path_buf(),
                hash,
            });
        }
        let mut resp = ureq::get(url)
            .call()
            .map_err(|e| format!("GET {url} failed: {e}"))?;
        let bytes = read_body_capped(&mut resp.body_mut().as_reader(), MAX_BODY_BYTES)
            .map_err(|e| format!("reading {url} failed: {e}"))?;

        // 무결성은 fail-closed — `sha256:` 프리픽스가 없는 cksum(빈 문자열
        // 포함)은 원격 레지스트리에서 검증 우회이므로 거부한다.
        let Some(expected) = cksum.and_then(|c| c.strip_prefix("sha256:")) else {
            return Err(format!(
                "package '{name}-{version}': index entry has no sha256 checksum — refusing unverified install"
            ));
        };
        let actual = hex_sha256(&bytes);
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(format!(
                "checksum mismatch for '{name}-{version}': expected sha256:{expected}, got sha256:{actual}"
            ));
        }

        if target.exists() {
            std::fs::remove_dir_all(target)
                .map_err(|e| format!("cannot replace {}: {e}", target.display()))?;
        }
        extract_co_archive(&bytes, target, &format!("{name}-{version}"))?;
        let hash = hash_tree(target)?;
        Ok(Installed {
            name: name.to_string(),
            version: version.to_string(),
            path: target.to_path_buf(),
            hash,
        })
    }
}

/// 레지스트리 응답(인덱스·설정·아카이브) 본문의 상한 — 잘못되었거나
/// 악성 서버가 수 GB를 보내도 OOM하지 않게 한다.
const MAX_BODY_BYTES: u64 = 100 * 1024 * 1024;

/// `limit`까지 읽고, 그 이후 1바라도 남아 있으면 오류.
/// Content-Length가 없는 chunked 응답도 take 기반으로 커버한다.
/// 같은 디렉터리의 임시 파일에 쓴 뒤 rename — 크래시/중단 시 대상 파일이
/// 부분 기록 상태로 남지 않게 한다(rename은 같은 파일시스템에서 원자적).
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

fn read_body_capped(r: &mut dyn std::io::Read, limit: u64) -> RegistryResult<Vec<u8>> {
    use std::io::Read;
    let mut out = Vec::new();
    r.take(limit)
        .read_to_end(&mut out)
        .map_err(|e| format!("reading body failed: {e}"))?;
    let mut extra = [0u8; 1];
    if r.read(&mut extra)
        .map_err(|e| format!("reading body failed: {e}"))?
        == 1
    {
        return Err(format!("response body exceeds {limit} byte limit"));
    }
    Ok(out)
}

/// 아카이브 내부 상대경로의 안전성 검사 — 모든 컴포넌트가 `Normal`이어야 한다
/// (`..`, 루트, prefix, `.` 잔여가 있으면 `None`).
fn safe_rel(rel: &Path) -> Option<PathBuf> {
    if rel.components().all(|c| matches!(c, Component::Normal(_))) {
        Some(rel.to_path_buf())
    } else {
        None
    }
}

/// 해제 후 총 바이트 상한 — 다운로드는 MAX_BODY_BYTES(압축본)로 제한되지만
/// gzip bomb은 압축본이 작아도 수십 GB로 부풀 수 있으므로 해제 총량도 제한한다.
const MAX_EXTRACT_BYTES: u64 = 512 * 1024 * 1024;

/// `~/.dokdo/index-cache/<fnv1a64(base)>/` — 홈 디렉터리가 없으면 `None`.
fn default_cache_dir(base: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))?;
    Some(
        home.join(".dokdo")
            .join("index-cache")
            .join(format!("{:016x}", super::fnv1a64(base))),
    )
}

/// `CO_OFFLINE=1|true` 환경 변수 — CLI `--offline` 플래그의 env 폴백.
pub fn offline_env() -> bool {
    matches!(
        std::env::var("CO_OFFLINE").as_deref(),
        Ok("1") | Ok("true") | Ok("yes")
    )
}

fn hex_sha256(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut s = String::with_capacity(64);
    for b in digest {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// `.dokdo.tar.gz` 바이트를 `dest`에 안전하게 해제한다.
/// 최상위 디렉터리(`top`, `{name}-{version}`)가 실제로 있는지 확인하고 벗기며,
/// `..`·절대경로·심볼릭 링크 엔트리는 거부한다.
fn extract_co_archive(bytes: &[u8], dest: &Path, top: &str) -> RegistryResult<()> {
    let gz = flate2::read::GzDecoder::new(bytes);
    let mut ar = tar::Archive::new(gz);
    std::fs::create_dir_all(dest).map_err(|e| format!("cannot create {}: {e}", dest.display()))?;
    let mut budget = MAX_EXTRACT_BYTES;
    for entry in ar
        .entries()
        .map_err(|e| format!("invalid tar archive: {e}"))?
    {
        let mut entry = entry.map_err(|e| format!("tar entry error: {e}"))?;
        let header = entry.header();
        let kind = header.entry_type();
        let path = entry
            .path()
            .map_err(|e| format!("tar path error: {e}"))?
            .into_owned();
        // 최상위 `name-version/` 컴포넌트 검증 후 제거 — 엔트리에
        // 최상위 디렉터리가 없으면(예: `src/lib.dokdo`) 첫 컴포넌트가
        // 소스 경로라 벗기면 안 된다.
        let first = path
            .components()
            .next()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .unwrap_or_default();
        if first != top {
            return Err(format!(
                "archive top-level directory '{first}' does not match expected '{top}'"
            ));
        }
        let rel: PathBuf = path.components().skip(1).collect();
        let Some(rel) = safe_rel(&rel) else {
            return Err(format!("unsafe path in archive: {}", path.display()));
        };
        if rel.as_os_str().is_empty() {
            // `{top}/` 디렉터리 엔트리는 정상 — 벗길 대상이 없다.
            // 그러나 `{top}` 이름의 *파일* 엔트리는 rel이 비어
            // 추출 위치를 결정할 수 없으므로 조용히 버리지 않고 거부한다.
            if kind.is_dir() {
                continue;
            }
            return Err(format!(
                "archive entry '{}' is a file, not the top-level directory",
                path.display()
            ));
        }
        let out = dest.join(&rel);
        if kind.is_dir() {
            std::fs::create_dir_all(&out)
                .map_err(|e| format!("cannot create {}: {e}", out.display()))?;
        } else if kind.is_file() {
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
            let mut f = std::fs::File::create(&out)
                .map_err(|e| format!("cannot write {}: {e}", out.display()))?;
            // take(budget+1)로 복사해 상한 초과 여부를 정확히 판정한다 —
            // 경계값에서 정상 종료한 아카이브를 오탐하지 않기 위함.
            let n = std::io::copy(&mut (&mut entry).take(budget + 1), &mut f)
                .map_err(|e| format!("cannot write {}: {e}", out.display()))?;
            if n > budget {
                return Err(format!(
                    "archive exceeds {MAX_EXTRACT_BYTES} byte decompressed limit"
                ));
            }
            budget -= n;
        } else {
            return Err(format!(
                "unsupported entry type in archive: {}",
                path.display()
            ));
        }
    }
    Ok(())
}

/// 매니페스트 텍스트에서 `[registry] url = "..."`을 찾는다.
/// co.dokdo는 라인 기반 파서가 기본이므로 여기서도 같은 방식으로 읽는다.
pub fn registry_url_from_manifest(content: &str) -> Option<String> {
    let mut in_registry = false;
    for line in content.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_registry = t == "[registry]";
            continue;
        }
        if in_registry {
            if let Some((k, v)) = t.split_once('=') {
                if k.trim() == "url" {
                    return Some(v.trim().trim_matches('"').to_string());
                }
            }
        }
    }
    None
}

/// 매니페스트 텍스트에서 `[registry] mirrors`를 찾는다.
/// `mirrors = ["u1", "u2"]` 배열 또는 `mirrors = "u1, u2"` 쉼표 문자열
/// 둘 다 지원한다.
pub fn registry_mirrors_from_manifest(content: &str) -> Vec<String> {
    let mut in_registry = false;
    for line in content.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_registry = t == "[registry]";
            continue;
        }
        if in_registry {
            if let Some((k, v)) = t.split_once('=') {
                if k.trim() == "mirrors" {
                    let v = v.trim();
                    if v.starts_with('[') {
                        // 한 줄 배열 — 여러 줄 배열은 지원하지 않는다.
                        return v
                            .trim_start_matches('[')
                            .trim_end_matches(']')
                            .split(',')
                            .map(|s| s.trim().trim_matches('"').to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                    }
                    return v
                        .trim_matches('"')
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                }
            }
        }
    }
    Vec::new()
}

/// 순서 있는 HTTP 레지스트리 풀 — primary + 미러들.
/// 각 연산은 멤버를 앞에서부터 시도해 첫 성공을 사용한다(미러링).
/// index/config 캐시는 base별 디렉터리라 멤버 간 독립적으로 동작한다.
#[derive(Debug, Clone)]
pub struct RegistryPool {
    pub members: Vec<HttpRegistry>,
}

impl RegistryPool {
    /// primary URL + 미러 URL 목록으로 연다. 잘못된 URL의 미러는
    /// 건너뛴다(미러는 best-effort — primary 실패를 악화시키지 않는다).
    /// primary가 유효하지 않으면 오류.
    pub fn open(primary: impl Into<String>, mirrors: &[String]) -> RegistryResult<Self> {
        let primary = HttpRegistry::open(primary)?;
        let mut members = vec![primary];
        for m in mirrors {
            if let Ok(r) = HttpRegistry::open(m.clone()) {
                members.push(r);
            }
        }
        Ok(Self { members })
    }

    /// env/config에서 primary + 미러 목록을 찾아 연다.
    /// `CO_REGISTRY_URL`/config `[registry] url`이 primary,
    /// `CO_REGISTRY_MIRRORS`(쉼표 구분) 또는 config `[registry] mirrors`
    /// 배열이 미러다. primary가 없으면 `None`.
    pub fn from_env() -> Option<Self> {
        let (primary, config_mirrors) = registry_urls_from_config()?;
        let mut mirrors = config_mirrors;
        if let Ok(env) = std::env::var("CO_REGISTRY_MIRRORS") {
            mirrors.extend(
                env.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            );
        }
        Self::open(primary, &mirrors).ok()
    }

    /// 모든 멤버 base URL (진단/로그용).
    pub fn bases(&self) -> Vec<&str> {
        self.members.iter().map(|m| m.base.as_str()).collect()
    }

    fn try_each<T>(
        &self,
        what: &str,
        f: impl Fn(&HttpRegistry) -> RegistryResult<T>,
    ) -> RegistryResult<T> {
        let mut errs = Vec::new();
        for m in &self.members {
            match f(m) {
                Ok(v) => return Ok(v),
                Err(e) => errs.push(format!("{}: {e}", m.base)),
            }
        }
        Err(format!(
            "{what} failed on all {} registry mirror(s): {}",
            self.members.len(),
            errs.join("; ")
        ))
    }

    /// 첫 성공 멤버의 sparse index.
    pub fn index(&self, name: &str) -> RegistryResult<Vec<IndexEntry>> {
        self.try_each(&format!("index for '{name}'"), |m| m.index(name))
    }

    /// 첫 성공 멤버의 resolve 결과.
    pub fn resolve(&self, name: &str, req: &str) -> RegistryResult<RemotePackage> {
        self.try_each(&format!("resolve '{name}'"), |m| m.resolve(name, req))
    }

    /// 첫 성공 멤버의 install — 다운로드/체크섬/해제까지 멤버 단위로 시도.
    pub fn install(&self, name: &str, req: &str, dest: &Path) -> RegistryResult<Installed> {
        self.try_each(&format!("install '{name}'"), |m| m.install(name, req, dest))
    }

    /// 첫 성공 멤버의 정확 버전 설치 — target이 최종 위치.
    pub fn install_version(
        &self,
        name: &str,
        version: &str,
        target: &Path,
    ) -> RegistryResult<Installed> {
        self.try_each(&format!("install '{name}'"), |m| {
            m.install_version(name, version, target)
        })
    }

    pub fn set_offline(&mut self, offline: bool) {
        for m in &mut self.members {
            m.set_offline(offline);
        }
    }

    pub fn set_policy(&mut self, policy: super::sign::SignaturePolicy) {
        for m in &mut self.members {
            m.set_policy(policy.clone());
        }
    }
}

/// `CO_REGISTRY_URL`/`~/.dokdo/config.toml`에서 (primary, mirrors)를 읽는다.
/// 미러 목록도 함께 반환한다 (HttpRegistry에는 이제 from_env가 없다).
fn registry_urls_from_config() -> Option<(String, Vec<String>)> {
    if let Ok(url) = std::env::var("CO_REGISTRY_URL") {
        if !url.trim().is_empty() {
            return Some((url, Vec::new()));
        }
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))?;
    let cfg = home.join(".dokdo").join("config.toml");
    let text = std::fs::read_to_string(cfg).ok()?;
    let v: toml::Value = text.parse().ok()?;
    let reg = v.get("registry")?;
    let url = reg.get("url")?.as_str()?.to_string();
    let mirrors = reg
        .get("mirrors")
        .and_then(|m| m.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Some((url, mirrors))
}

/// `co add`용 레지스트리 선택 — HTTP가 설정돼 있으면 우선, 아니면 로컬.
pub enum AnyRegistry {
    Http(RegistryPool),
    Local(LocalRegistry),
}

impl AnyRegistry {
    /// env/config에서 HTTP URL(+미러)을 찾고, 없으면 `CO_REGISTRY` 로컬 디렉터리.
    pub fn from_env() -> Option<Self> {
        if let Some(pool) = RegistryPool::from_env() {
            return Some(Self::Http(pool));
        }
        LocalRegistry::from_env().map(Self::Local)
    }

    pub fn set_offline(&mut self, offline: bool) {
        match self {
            Self::Http(r) => r.set_offline(offline),
            Self::Local(_) => {}
        }
    }

    pub fn set_policy(&mut self, policy: super::sign::SignaturePolicy) {
        if let Self::Http(r) = self {
            r.set_policy(policy);
        }
    }

    pub fn install(&self, name: &str, req: &str, dest: &Path) -> RegistryResult<Installed> {
        match self {
            Self::Http(r) => r.install(name, req, dest),
            Self::Local(r) => r.install(name, req, dest),
        }
    }

    /// 정확 버전 설치 — target이 최종 위치(다중 버전 vendor 경로용).
    pub fn install_version(
        &self,
        name: &str,
        version: &str,
        target: &Path,
    ) -> RegistryResult<Installed> {
        match self {
            Self::Http(r) => r.install_version(name, version, target),
            Self::Local(r) => r.install_version(name, version, target),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_parses_json_lines() {
        let text = concat!(
            "{\"name\":\"co-math\",\"vers\":\"0.1.0\",\"cksum\":\"sha256:aa\",\"yanked\":false}\n",
            "{\"name\":\"co-math\",\"vers\":\"0.2.0\",\"cksum\":\"sha256:bb\",\"yanked\":true}\n",
            "\n",
        );
        // index()는 네트워크 경유이므로 파싱 로직만 별도 검증한다.
        let mut out = Vec::new();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            out.push(serde_json::from_str::<IndexEntry>(line).unwrap());
        }
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].vers, "0.1.0");
        assert_eq!(out[0].cksum, "sha256:aa");
        assert!(out[1].yanked);
    }

    #[test]
    fn open_rejects_non_http() {
        assert!(HttpRegistry::open("ftp://x").is_err());
        assert!(HttpRegistry::open("https://reg.example.com/").is_ok());
    }

    #[test]
    fn sha256_hex_known_vector() {
        // "abc"의 SHA-256 공표값.
        assert_eq!(
            hex_sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn safe_rel_rejects_traversal() {
        assert!(safe_rel(Path::new("../evil")).is_none());
        assert!(safe_rel(Path::new("a/../../b")).is_none());
        assert!(safe_rel(Path::new("/abs/path")).is_none());
        assert!(safe_rel(Path::new("src/lib.dokdo")).is_some());
        assert!(safe_rel(Path::new("a/b/c.txt")).is_some());
    }

    /// 최소 HTTP/1.0 서버 — 경로 → 응답 바이트 맵. 요청은 한 번에 처리.
    fn serve_once(routes: Vec<(String, Vec<u8>)>) -> (String, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            // install은 index + config.json + download로 연결 3개를 순차 사용한다.
            for _ in 0..8 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                use std::io::{BufRead, BufReader, Write};
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req = String::new();
                let mut line = String::new();
                // 요청 라인 + 헤더 소비.
                reader.read_line(&mut line).unwrap();
                req.push_str(&line);
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() {
                        break;
                    }
                }
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let body = routes
                    .iter()
                    .find(|(p, _)| p == &path)
                    .map(|(_, b)| b.clone())
                    .unwrap_or_default();
                let status = if body.is_empty() { "404" } else { "200" };
                let head = format!(
                    "HTTP/1.0 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(&body).unwrap();
            }
        });
        (format!("http://127.0.0.1:{port}"), handle)
    }

    fn make_co_tar_gz(files: &[(&str, &str)]) -> Vec<u8> {
        let mut ar = tar::Builder::new(Vec::new());
        for (path, content) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_entry_type(tar::EntryType::Regular);
            header.set_mode(0o644);
            header.set_cksum();
            ar.append_data(&mut header, *path, content.as_bytes())
                .unwrap();
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut gz, &ar.into_inner().unwrap()).unwrap();
        gz.finish().unwrap()
    }

    #[test]
    fn http_install_end_to_end() {
        let archive = make_co_tar_gz(&[
            ("co-net-0.1.0/co.dokdo", "[package]\nname = \"co-net\"\n"),
            (
                "co-net-0.1.0/src/lib.dokdo",
                "fn ping() -> Int { return 7; }\n",
            ),
        ]);
        let cksum = format!("sha256:{}", hex_sha256(&archive));
        let index = format!(
            "{{\"name\":\"co-net\",\"vers\":\"0.1.0\",\"cksum\":\"{cksum}\",\"yanked\":false}}\n"
        );
        let (base, _server) = serve_once(vec![
            ("/co-net".to_string(), index.into_bytes()),
            ("/co-net/0.1.0/download".to_string(), archive),
        ]);
        let reg = HttpRegistry::open(&base).unwrap();
        let tmp = std::env::temp_dir().join("co-http-e2e");
        let _ = std::fs::remove_dir_all(&tmp);
        let inst = reg.install("co-net", "*", &tmp).expect("install");
        assert_eq!(inst.version, "0.1.0");
        assert!(inst.path.join("src/lib.dokdo").is_file());
        assert!(inst.path.join("co.dokdo").is_file());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn http_install_rejects_checksum_mismatch() {
        let archive = make_co_tar_gz(&[("co-x-1.0/a.txt", "hi")]);
        let index =
            "{\"name\":\"co-x\",\"vers\":\"1.0.0\",\"cksum\":\"sha256:0000\",\"yanked\":false}\n";
        let (base, _server) = serve_once(vec![
            ("/co-x".to_string(), index.as_bytes().to_vec()),
            ("/co-x/1.0.0/download".to_string(), archive),
        ]);
        let reg = HttpRegistry::open(&base).unwrap();
        let tmp = std::env::temp_dir().join("co-http-bad");
        let err = reg.install("co-x", "*", &tmp).unwrap_err();
        assert!(err.contains("checksum mismatch"), "got: {err}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn pool_falls_back_to_mirror() {
        // primary는 모든 경로 404, mirror만 index+download를 제공.
        let archive = make_co_tar_gz(&[("co-m-1.0.0/a.txt", "mirror")]);
        let cksum = format!("sha256:{}", hex_sha256(&archive));
        let index = format!(
            "{{\"name\":\"co-m\",\"vers\":\"1.0.0\",\"cksum\":\"{cksum}\",\"yanked\":false}}\n"
        );
        let (dead_base, _dead) = serve_once(vec![]);
        let (mirror_base, _mirror) = serve_once(vec![
            ("/co-m".to_string(), index.into_bytes()),
            ("/co-m/1.0.0/download".to_string(), archive),
        ]);
        let pool = RegistryPool::open(&dead_base, std::slice::from_ref(&mirror_base)).unwrap();
        assert_eq!(pool.bases().len(), 2);

        // index/resolve/install 모두 미러로 폴백.
        let entries = pool.index("co-m").expect("index via mirror");
        assert_eq!(entries[0].vers, "1.0.0");
        let tmp = std::env::temp_dir().join("co-pool-e2e");
        let _ = std::fs::remove_dir_all(&tmp);
        let inst = pool.install("co-m", "*", &tmp).expect("install via mirror");
        assert_eq!(inst.version, "1.0.0");
        assert!(inst.path.join("a.txt").is_file());
        let _ = std::fs::remove_dir_all(&tmp);

        // 모든 멤버 실패 시 combined 오류.
        let err = pool.index("co-none").unwrap_err();
        assert!(err.contains("all 2 registry mirror"), "got: {err}");
    }

    #[test]
    fn pool_prefers_primary_when_healthy() {
        // primary와 mirror 모두 응답 — primary가 우선이어야 한다.
        let archive = make_co_tar_gz(&[("co-p-1.0.0/a.txt", "primary")]);
        let cksum = format!("sha256:{}", hex_sha256(&archive));
        let index = format!(
            "{{\"name\":\"co-p\",\"vers\":\"1.0.0\",\"cksum\":\"{cksum}\",\"yanked\":false}}\n"
        );
        let routes = || {
            vec![
                ("/co-p".to_string(), index.clone().into_bytes()),
                ("/co-p/1.0.0/download".to_string(), archive.clone()),
            ]
        };
        let (primary_base, _p) = serve_once(routes());
        let (mirror_base, _m) = serve_once(routes());
        let pool = RegistryPool::open(&primary_base, &[mirror_base]).unwrap();
        // index 성공 시 primary의 캐시가 쓰인다 — bases 순서 확인.
        assert_eq!(pool.bases()[0], primary_base);
        pool.index("co-p").expect("index");
    }

    #[test]
    fn offline_uses_index_cache() {
        let index = "{\"name\":\"co-c\",\"vers\":\"1.0.0\",\"cksum\":\"\",\"yanked\":false}\n";
        // 서버는 index만 응답 — 두 번째 요청부터는 connection refused가
        // 나도록 첫 요청 후 즉시 종료하는 대신, offline 모드가 네트워크를
        // 타지 않는지만 검증한다(존재하지 않는 포트의 base 사용).
        let (base, _server) = serve_once(vec![("/co-c".to_string(), index.as_bytes().to_vec())]);
        let mut reg = HttpRegistry::open(&base).unwrap();
        let cache = std::env::temp_dir().join("co-http-cache-test");
        let _ = std::fs::remove_dir_all(&cache);
        reg.cache_dir = Some(cache.clone());

        // 온라인: index fetch + 캐시 기록.
        let v = reg.index("co-c").unwrap();
        assert_eq!(v[0].vers, "1.0.0");
        assert!(cache.read_dir().unwrap().next().is_some());

        // offline + 존재하지 않는 레지스트리여도 캐시로 resolve 가능.
        let mut off = HttpRegistry::open("http://127.0.0.1:1").unwrap();
        off.cache_dir = Some(cache.clone());
        off.set_offline(true);
        let pkg = off.resolve("co-c", "*").unwrap();
        assert_eq!(pkg.version, "1.0.0");

        // 캐시 없는 offline은 명시적 오류.
        let mut cold = HttpRegistry::open("http://127.0.0.1:1").unwrap();
        cold.cache_dir = Some(std::env::temp_dir().join("co-http-cache-empty"));
        cold.set_offline(true);
        assert!(cold.index("co-c").is_err());
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn read_body_capped_enforces_limit() {
        let mut src = std::io::Cursor::new(vec![0u8; 11]);
        let err = read_body_capped(&mut src, 10).expect_err("over limit");
        assert!(err.contains("exceeds"), "got: {err}");

        let mut src = std::io::Cursor::new(vec![7u8; 10]);
        let v = read_body_capped(&mut src, 10).expect("at limit is fine");
        assert_eq!(v.len(), 10);

        let mut src = std::io::Cursor::new(vec![7u8; 5]);
        let v = read_body_capped(&mut src, 10).expect("under limit");
        assert_eq!(v.len(), 5);
    }

    #[test]
    fn archive_rejects_missing_or_wrong_top_dir() {
        // 최상위 디렉터리가 없는 아카이브(`src/lib.dokdo` 직접)는 거부한다 —
        // 첫 컴포넌트를 무조건 벗기면 src가 사라져 잘못 설치된다.
        let bytes = make_co_tar_gz(&[("src/lib.dokdo", "fn a() {}")]);
        let tmp = std::env::temp_dir().join("co-arch-bad-top");
        let _ = std::fs::remove_dir_all(&tmp);
        let err = extract_co_archive(&bytes, &tmp, "co-x-1.0")
            .expect_err("archive without top dir must be rejected");
        assert!(err.contains("does not match"), "got: {err}");
        let _ = std::fs::remove_dir_all(&tmp);

        // 최상위 디렉터리가 name-version과 다른 아카이브도 거부한다.
        let bytes = make_co_tar_gz(&[("co-y-2.0/src/lib.dokdo", "fn a() {}")]);
        let err = extract_co_archive(&bytes, &tmp, "co-x-1.0")
            .expect_err("mismatched top dir must be rejected");
        assert!(err.contains("does not match"), "got: {err}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn archive_strips_top_dir() {
        let mut ar = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(2);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_mode(0o644);
        header.set_cksum();
        ar.append_data(&mut header, "co-x-1.0/src/lib.dokdo", &b"fn"[..])
            .unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut gz, &ar.into_inner().unwrap()).unwrap();
        let bytes = gz.finish().unwrap();
        let tmp = std::env::temp_dir().join("co-http-archive-ok");
        let _ = std::fs::remove_dir_all(&tmp);
        extract_co_archive(&bytes, &tmp, "co-x-1.0").unwrap();
        assert!(tmp.join("src/lib.dokdo").is_file());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
