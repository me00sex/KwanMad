//! 로컬 디렉터리 기반 패키지 레지스트리.
//!
//! 레이아웃: `<root>/<name>/<version>/` — 각 버전 디렉터리는 완전한
//! 패키지 소스 트리(`co.dokdo` 매니페스트 + `*.dokdo` 파일)를 담는다.
//! 네트워크 프로토콜은 없으며 `CO_REGISTRY` 환경 변수로 루트를 지정한다.
//!
//! 버전 요구사항은 Cargo 스타일 부분 집합이다:
//! `*`(전체), `1.2.3`(정확), `1.2.x`/`1.x`(와일드카드), `1.2`(접두사 =
//! `1.2.x` 계열). 비교는 점 구분 숫자 컴포넌트의 어휘 순서다.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use super::fnv1a64;

/// 레지스트리 오류 — 호출자가 사용자에게 그대로 보여줄 수 있는 문자열.
pub type RegistryResult<T> = Result<T, String>;

/// 발견된 패키지 한 버전.
#[derive(Debug, Clone)]
pub struct Package {
    pub name: String,
    pub version: String,
    /// `<root>/<name>/<version>` 디렉터리.
    pub path: PathBuf,
}

/// `co add`가 vendor/에 설치한 결과.
#[derive(Debug, Clone)]
pub struct Installed {
    pub name: String,
    pub version: String,
    /// `<project>/vendor/<name>` 설치 위치.
    pub path: PathBuf,
    /// 설치된 트리의 자문용 해시(매니페스트 + 파일 목록/내용의 FNV-1a).
    pub hash: u64,
}

/// 디렉터리 기반 로컬 레지스트리.
#[derive(Debug, Clone)]
pub struct LocalRegistry {
    pub root: PathBuf,
}

impl LocalRegistry {
    /// 명시적 루트로 연다. 디렉터리가 없어도 된다 — `versions`가 빈 목록을
    /// 반환할 뿐이다.
    pub fn open(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// `CO_REGISTRY` 환경 변수가 가리키는 레지스트리.
    /// 미설정 또는 디렉터리 부재 시 `None` — 호출자는 선언 전용 동작으로
    /// 폴백할 수 있다.
    pub fn from_env() -> Option<Self> {
        let root = std::env::var_os("CO_REGISTRY")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
                    .map(|h| h.join(".dokdo").join("registry"))
            })?;
        if root.is_dir() {
            Some(Self::open(root))
        } else {
            None
        }
    }

    /// `<root>/<name>/` 아래의 모든 버전 디렉터리를 `(version, path)`로
    /// 반환한다. 버전 정렬은 `cmp_version` 기준 오름차순.
    pub fn versions(&self, name: &str) -> Vec<(String, PathBuf)> {
        let dir = self.root.join(name);
        let mut out = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    if let Some(v) = p.file_name().and_then(|n| n.to_str()) {
                        out.push((v.to_string(), p));
                    }
                }
            }
        }
        out.sort_by(|a, b| cmp_version(&a.0, &b.0));
        out
    }

    /// 버전 요구사항에 맞는 최고 버전을 고른다. yanked 버전은 제외한다.
    pub fn resolve(&self, name: &str, req: &str) -> RegistryResult<Package> {
        let matches: Vec<(String, PathBuf)> = self
            .versions(name)
            .into_iter()
            .filter(|(v, _)| version_matches(req, v) && !self.is_yanked(name, v))
            .collect();
        let Some((version, path)) = matches.into_iter().last() else {
            return Err(format!(
                "package '{name}' has no version matching '{req}' in registry {}",
                self.root.display()
            ));
        };
        Ok(Package {
            name: name.to_string(),
            version,
            path,
        })
    }

    /// 패키지를 `<dest>/<name>`로 재귀 복사하고 설치 정보를 반환한다.
    /// dest가 이미 있으면 덮어쓰기 전에 제거한다.
    pub fn install(&self, name: &str, req: &str, dest: &Path) -> RegistryResult<Installed> {
        let pkg = self.resolve(name, req)?;
        let target = dest.join(name);
        self.install_at(name, &pkg.version, &target)
    }

    /// 정확한 버전을 `target` 디렉터리로 복사한다 — 다중 버전 설치는
    /// `vendor/<name>/<version>` 같은 호출자 지정 경로를 쓴다.
    /// `install`의 `dest/<name>` 규약과 달리 target이 최종 위치다.
    pub fn install_version(
        &self,
        name: &str,
        version: &str,
        target: &Path,
    ) -> RegistryResult<Installed> {
        self.install_at(name, version, target)
    }

    /// `install`/`install_version` 공용 — pkg_path를 target에 복사.
    fn install_at(&self, name: &str, version: &str, target: &Path) -> RegistryResult<Installed> {
        let Some((_, pkg_path)) = self.versions(name).into_iter().find(|(v, _)| v == version)
        else {
            return Err(format!(
                "package '{name}' has no version '{version}' in registry {}",
                self.root.display()
            ));
        };
        if target.exists() {
            std::fs::remove_dir_all(target)
                .map_err(|e| format!("cannot replace {}: {e}", target.display()))?;
        }
        copy_dir_all(&pkg_path, target)?;
        let hash = hash_tree(target)?;
        Ok(Installed {
            name: name.to_string(),
            version: version.to_string(),
            path: target.to_path_buf(),
            hash,
        })
    }

    /// yanked 마커 경로 — `<root>/<name>/<version>.yanked`.
    /// 버전 디렉터리 "밖"의 sibling 파일이라 `versions()` 목록과
    /// `install`의 재귀 복사에 영향을 주지 않는다.
    fn yank_marker(&self, name: &str, version: &str) -> PathBuf {
        self.root.join(name).join(format!("{version}.yanked"))
    }

    /// 해당 버전이 yanked인지 — 마커 파일 존재 여부.
    pub fn is_yanked(&self, name: &str, version: &str) -> bool {
        self.yank_marker(name, version).is_file()
    }

    /// 버전을 yanked 처리한다. 마커에 이유와 UTC 날짜를 기록한다.
    /// 버전 디렉터리가 없으면 오류.
    pub fn yank(&self, name: &str, version: &str, reason: Option<&str>) -> RegistryResult<()> {
        if !self.versions(name).iter().any(|(v, _)| v == version) {
            return Err(format!(
                "package '{name}' has no version '{version}' in registry {}",
                self.root.display()
            ));
        }
        let marker = self.yank_marker(name, version);
        let day = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() / 86400)
            .unwrap_or(0);
        let mut body = format!("yanked_unix_day = {day}\n");
        if let Some(r) = reason.map(str::trim).filter(|r| !r.is_empty()) {
            body.push_str(&format!("reason = \"{}\"\n", r.replace('"', "'")));
        }
        // 원자적 쓰기 — 부분 기록된 마커가 남으면 yank 상태가 손상 해석된다.
        super::registry_http::atomic_write(&marker, body.as_bytes())
            .map_err(|e| format!("cannot write {}: {e}", marker.display()))
    }

    /// yanked 해제 — 마커 파일 제거. 마커가 없어도 성공(멱등).
    pub fn unyank(&self, name: &str, version: &str) -> RegistryResult<()> {
        let marker = self.yank_marker(name, version);
        if marker.exists() {
            std::fs::remove_file(&marker)
                .map_err(|e| format!("cannot remove {}: {e}", marker.display()))?;
        }
        Ok(())
    }

    /// yanked 버전 목록 — `(version, reason)` (이유 없으면 빈 문자열).
    pub fn yanked_versions(&self, name: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (v, _) in self.versions(name) {
            let marker = self.yank_marker(name, &v);
            if marker.is_file() {
                let reason = std::fs::read_to_string(&marker)
                    .ok()
                    .and_then(|s| {
                        s.lines()
                            .find_map(|l| {
                                l.strip_prefix("reason = \"")
                                    .and_then(|r| r.strip_suffix('"'))
                            })
                            .map(str::to_string)
                    })
                    .unwrap_or_default();
                out.push((v, reason));
            }
        }
        out
    }
}

/// 버전 요구사항 매칭 — `*`, 정확 버전, `x`/`*` 와일드카드, 접두사,
/// `^`(caret), `~`(tilde), 비교 연산자(`>=`,`<=`,`>`,`<`), 쉼표 AND 절.
/// Cargo 규약: `^1.2.3` = `>=1.2.3, <2.0.0`(0.x는 <0.(y+1).0),
/// `~1.2.3` = `>=1.2.3, <1.3.0`.
pub fn version_matches(req: &str, version: &str) -> bool {
    let req = req.trim();
    if req.is_empty() || req == "*" {
        return true;
    }
    // 쉼표로 구분된 AND 절 — 각 절이 모두 만족해야 한다.
    if req.contains(',') {
        return req
            .split(',')
            .all(|part| version_matches(part.trim(), version));
    }
    if let Some(rest) = req.strip_prefix('^') {
        return caret_matches(rest.trim(), version);
    }
    if let Some(rest) = req.strip_prefix('~') {
        return tilde_matches(rest.trim(), version);
    }
    for op in [">=", "<=", ">", "<"] {
        if let Some(rest) = req.strip_prefix(op) {
            let ord = cmp_version(version, rest.trim());
            return match op {
                ">=" => ord != Ordering::Less,
                "<=" => ord != Ordering::Greater,
                ">" => ord == Ordering::Greater,
                _ => ord == Ordering::Less,
            };
        }
    }
    let req_parts: Vec<&str> = req.split('.').collect();
    let ver_parts: Vec<&str> = version.split('.').collect();
    for (i, rp) in req_parts.iter().enumerate() {
        if *rp == "x" || *rp == "*" {
            continue;
        }
        let Some(vp) = ver_parts.get(i) else {
            return false;
        };
        if *rp != *vp {
            return false;
        }
    }
    true
}

fn version_nums(v: &str) -> Vec<u64> {
    v.split('.')
        .map(|p| p.parse::<u64>().unwrap_or(0))
        .collect()
}

/// `^req` 매칭 — 하한은 req, 상한은 가장 왼쪽의 0이 아닌 컴포넌트 전진.
fn caret_matches(req: &str, version: &str) -> bool {
    if cmp_version(version, req) == Ordering::Less {
        return false;
    }
    let nums = version_nums(req);
    // 상한: req의 major>0이면 major+1.0.0, major==0이고 minor>0이면 0.(minor+1).0,
    // 모두 0이면 0.0.(patch+1).
    let upper = if nums.first().copied().unwrap_or(0) > 0 {
        format!("{}.0.0", nums[0].saturating_add(1))
    } else if nums.get(1).copied().unwrap_or(0) > 0 {
        format!("0.{}.0", nums[1].saturating_add(1))
    } else {
        format!(
            "0.0.{}",
            nums.get(2).copied().unwrap_or(0).saturating_add(1)
        )
    };
    cmp_version(version, &upper) == Ordering::Less
}

/// `~req` 매칭 — 하한 req, 상한은 minor 전진(major 고정).
fn tilde_matches(req: &str, version: &str) -> bool {
    if cmp_version(version, req) == Ordering::Less {
        return false;
    }
    let nums = version_nums(req);
    let major = nums.first().copied().unwrap_or(0);
    let upper = if nums.len() <= 1 {
        format!("{}.0.0", major.saturating_add(1))
    } else {
        format!("{}.{}.0", major, nums[1].saturating_add(1))
    };
    cmp_version(version, &upper) == Ordering::Less
}

/// 점 구분 숫자 버전의 어휘 비교. 숫자가 아닌 컴포넌트는 문자열 비교로
/// 폴백한다(프리릴리스 태그 등).
pub fn cmp_version(a: &str, b: &str) -> Ordering {
    let mut ai = a.split('.');
    let mut bi = b.split('.');
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(xn), Ok(yn)) => xn.cmp(&yn),
                    _ => x.cmp(y),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

/// 디렉터리 트리의 자문용 해시 — 상대 경로 + 내용의 FNV-1a 체인.
pub fn hash_tree(root: &Path) -> RegistryResult<u64> {
    let mut files: Vec<PathBuf> = Vec::new();
    collect_files(root, &mut files)?;
    files.sort();
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for f in files {
        let rel = f.strip_prefix(root).unwrap_or(&f);
        h = fnv1a64(&format!("{}\0", rel.display()))
            .wrapping_add(h)
            .rotate_left(5);
        let data = std::fs::read(&f).map_err(|e| format!("cannot read {}: {e}", f.display()))?;
        for b in data {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Ok(h)
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) -> RegistryResult<()> {
    for e in std::fs::read_dir(dir)
        .map_err(|e| format!("cannot list {}: {e}", dir.display()))?
        .flatten()
    {
        let p = e.path();
        if p.is_dir() {
            collect_files(&p, out)?;
        } else {
            out.push(p);
        }
    }
    Ok(())
}

/// 프로젝트 디렉터리를 로컬 레지스트리의 `<root>/<name>/<version>/`에
/// 게시한다. `vendor/`, `target/`, `.git/`, `*.lock`은 제외한다.
/// 이미 같은 버전이 있으면 교체한다.
pub fn publish_local(
    root: &Path,
    name: &str,
    version: &str,
    src: &Path,
) -> RegistryResult<PathBuf> {
    if !crate::valid_dep_name(name) {
        return Err(format!("invalid package name '{name}'"));
    }
    if !crate::valid_dep_version(version) {
        return Err(format!("invalid package version '{version}'"));
    }
    let dest = root.join(name).join(version);
    if dest.exists() {
        std::fs::remove_dir_all(&dest)
            .map_err(|e| format!("cannot replace {}: {e}", dest.display()))?;
    }
    copy_publish_tree(src, &dest)?;
    Ok(dest)
}

/// publish용 재귀 복사 — 산출물 디렉터리와 잠금 파일을 건너뛴다.
fn copy_publish_tree(src: &Path, dst: &Path) -> RegistryResult<()> {
    const SKIP_DIRS: [&str; 3] = ["vendor", "target", ".git"];
    std::fs::create_dir_all(dst).map_err(|e| format!("cannot create {}: {e}", dst.display()))?;
    for e in std::fs::read_dir(src)
        .map_err(|e| format!("cannot list {}: {e}", src.display()))?
        .flatten()
    {
        let s = e.path();
        let fname = e.file_name();
        let fname_str = fname.to_string_lossy();
        // 심볼릭 링크는 따라가지 않는다 — 패키지 밖 파일이 레지스트리
        // 스냅샷으로 새는 것을 막는다(HTTP tar의 엔트리 타입 검증과 동일 취지).
        let ft = std::fs::symlink_metadata(&s)
            .map_err(|e| format!("cannot stat {}: {e}", s.display()))?
            .file_type();
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if SKIP_DIRS.contains(&fname_str.as_ref()) {
                continue;
            }
            copy_publish_tree(&s, &dst.join(&fname))?;
        } else {
            if fname_str.ends_with(".lock") {
                continue;
            }
            std::fs::copy(&s, dst.join(&fname))
                .map_err(|e| format!("cannot copy {}: {e}", s.display()))?;
        }
    }
    Ok(())
}

fn copy_dir_all(src: &Path, dst: &Path) -> RegistryResult<()> {
    std::fs::create_dir_all(dst).map_err(|e| format!("cannot create {}: {e}", dst.display()))?;
    for e in std::fs::read_dir(src)
        .map_err(|e| format!("cannot list {}: {e}", src.display()))?
        .flatten()
    {
        let s = e.path();
        let d = dst.join(e.file_name());
        // 심볼릭 링크는 따라가지 않는다 — 로컬 레지스트리 패키지가
        // vendor/ 밖 파일을 가리키는 링크를 품고 있으면 설치 시
        // 그대로 복사된다. HTTP tar 경로는 엔트리 타입을 이미 검증한다.
        let ft = std::fs::symlink_metadata(&s)
            .map_err(|e| format!("cannot stat {}: {e}", s.display()))?
            .file_type();
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            copy_dir_all(&s, &d)?;
        } else {
            std::fs::copy(&s, &d).map_err(|e| format!("cannot copy {}: {e}", s.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_tilde_upper_bound_overflow_is_safe() {
        // u64::MAX 근처 요구도 패닉 없이(디버그 빌드 회귀) 정상 결과.
        // saturating 상한의 한계: ^MAX는 상한=MAX가 되어 MAX 자체도
        // 매칭하지 못한다 — u64로 표현 불가능한 상한의 수용 가능한 절충.
        assert!(!version_matches("^18446744073709551615", "1.0.0"));
        assert!(version_matches(
            "^18446744073709551614",
            "18446744073709551614"
        ));
        assert!(!version_matches("~18446744073709551615", "1.0.0"));
        assert!(version_matches(
            "~18446744073709551614",
            "18446744073709551614"
        ));
        assert!(!version_matches(
            "^18446744073709551615",
            "99999999999999999999.0.0"
        ));
    }

    #[test]
    fn version_matches_rules() {
        assert!(version_matches("*", "1.2.3"));
        assert!(version_matches("", "0.0.1"));
        assert!(version_matches("1.2.3", "1.2.3"));
        assert!(!version_matches("1.2.3", "1.2.4"));
        assert!(version_matches("1.2.x", "1.2.9"));
        assert!(version_matches("1.x", "1.99.0"));
        assert!(!version_matches("1.x", "2.0.0"));
        assert!(version_matches("1.2", "1.2.7"));
        assert!(!version_matches("1.2", "1.3.0"));
        // semver 연산자 (P2)
        assert!(version_matches("^1.2.3", "1.9.0"));
        assert!(!version_matches("^1.2.3", "2.0.0"));
        assert!(version_matches("^0.2.3", "0.2.9"));
        assert!(!version_matches("^0.2.3", "0.3.0"));
        assert!(version_matches("~1.2.3", "1.2.9"));
        assert!(!version_matches("~1.2.3", "1.3.0"));
        assert!(version_matches(">=1.0, <2.0", "1.5.0"));
        assert!(!version_matches(">=1.0, <2.0", "2.0.0"));
        assert!(version_matches(">1.0", "1.0.1"));
        assert!(!version_matches(">1.0.0", "1.0.0"));
    }

    #[test]
    fn cmp_version_orders_dotted() {
        assert_eq!(cmp_version("1.2.3", "1.2.3"), Ordering::Equal);
        assert_eq!(cmp_version("1.2.10", "1.2.9"), Ordering::Greater);
        assert_eq!(cmp_version("1.10", "1.9"), Ordering::Greater);
        assert_eq!(cmp_version("2.0", "1.9.9"), Ordering::Greater);
        assert_eq!(cmp_version("1.2", "1.2.0"), Ordering::Less);
    }

    #[test]
    fn resolve_picks_highest_match() {
        let tmp = std::env::temp_dir().join("co-pkg-reg-test");
        let _ = std::fs::remove_dir_all(&tmp);
        for v in ["1.0.0", "1.2.0", "2.0.0"] {
            std::fs::create_dir_all(tmp.join("co-http").join(v)).unwrap();
        }
        let reg = LocalRegistry::open(&tmp);
        let pkg = reg.resolve("co-http", "1.x").expect("resolve");
        assert_eq!(pkg.version, "1.2.0");
        let pkg = reg.resolve("co-http", "*").expect("resolve");
        assert_eq!(pkg.version, "2.0.0");
        assert!(reg.resolve("co-http", "3.x").is_err());
        assert!(reg.resolve("co-missing", "*").is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn publish_local_rejects_path_traversal_name() {
        // 클론한 악성 프로젝트의 [package] name/version이 레지스트리
        // 루트 밖으로 나가지 못하게 한다(I1).
        let src = std::env::temp_dir().join("co-pub-trav-src");
        let _ = std::fs::create_dir_all(&src);
        let root = std::env::temp_dir().join("co-pub-trav-root");
        let _ = std::fs::remove_dir_all(&root);
        let err =
            publish_local(&root, "../evil", "1.0.0", &src).expect_err("traversal name rejected");
        assert!(err.contains("invalid"), "got: {err}");
        let err = publish_local(&root, "co-x", "../../evil", &src)
            .expect_err("traversal version rejected");
        assert!(err.contains("invalid"), "got: {err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn install_copies_tree_and_hashes() {
        let tmp = std::env::temp_dir().join("co-pkg-install-test");
        let _ = std::fs::remove_dir_all(&tmp);
        let src = tmp.join("registry").join("co-math").join("0.1.0");
        std::fs::create_dir_all(src.join("src")).unwrap();
        std::fs::write(src.join("co.dokdo"), "[package]\nname = \"co-math\"\n").unwrap();
        std::fs::write(
            src.join("src/lib.dokdo"),
            "fn double(x: Int) -> Int { return x * 2; }\n",
        )
        .unwrap();
        let reg = LocalRegistry::open(tmp.join("registry"));
        let inst = reg
            .install("co-math", "*", &tmp.join("vendor"))
            .expect("install");
        assert_eq!(inst.version, "0.1.0");
        assert!(inst.path.join("src/lib.dokdo").is_file());
        assert!(inst.hash != 0);
        // 재설치도 성공해야 한다(기존 디렉터리 교체).
        reg.install("co-math", "*", &tmp.join("vendor"))
            .expect("reinstall");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn yank_excludes_version_from_resolution() {
        let tmp = std::env::temp_dir().join("co-pkg-yank-test");
        let _ = std::fs::remove_dir_all(&tmp);
        for v in ["1.0.0", "1.2.0", "2.0.0"] {
            std::fs::create_dir_all(tmp.join("co-http").join(v)).unwrap();
        }
        let reg = LocalRegistry::open(&tmp);

        // 미존재 버전 yank는 오류.
        assert!(reg.yank("co-http", "9.9.9", None).is_err());

        reg.yank("co-http", "2.0.0", Some("bad release")).unwrap();
        assert!(reg.is_yanked("co-http", "2.0.0"));
        assert!(!reg.is_yanked("co-http", "1.2.0"));
        // yanked 목록에 이유가 기록된다.
        let yanked = reg.yanked_versions("co-http");
        assert_eq!(
            yanked,
            vec![("2.0.0".to_string(), "bad release".to_string())]
        );

        // "*" resolve는 yanked 2.0.0 대신 1.2.0을 골라야 한다 —
        // "1.x"는 원래 1.2.0이라 변화 없음을 함께 확인.
        assert_eq!(reg.resolve("co-http", "*").unwrap().version, "1.2.0");
        assert_eq!(reg.resolve("co-http", "1.x").unwrap().version, "1.2.0");

        // unyank은 멱등 — 마커가 없어도 성공.
        reg.unyank("co-http", "2.0.0").unwrap();
        reg.unyank("co-http", "2.0.0").unwrap();
        assert!(!reg.is_yanked("co-http", "2.0.0"));
        assert_eq!(reg.resolve("co-http", "*").unwrap().version, "2.0.0");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
