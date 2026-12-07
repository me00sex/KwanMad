//! 재귀 의존성 resolver + lock v2 (docs/registry-protocol-design.md P2).

//!

//! 직접 의존에서 시작해 각 선택 버전의 전이 의존을 index/매니페스트에서

//! 읽어 재귀 resolve한다. 같은 이름이라도 요구사항이 충돌하면 서로

//! 다른 버전의 인스턴스를 공존시킨다(다중 버전 그래프 — Cargo류

//! 패키지 매니저 의미론). 하나의 버전이 모든 요구를 만족하면 인스턴스를

//! 공유해 unify된다.

//!

//! 소스 추상화: [`DependencySource`]가 이름별 후보(버전·전이 의존·

//! 다운로드 URL·체크섬)를 제공하면 HTTP/로컬 레지스트리 모두에 동작한다.

use std::collections::BTreeMap;

use super::registry::{cmp_version, version_matches, RegistryResult};

/// resolver가 필요로 하는 패키지 후보 한 버전.

#[derive(Debug, Clone)]

pub struct Candidate {
    pub version: String,

    /// 전이 의존: 이름 → 버전 요구사항.
    pub deps: BTreeMap<String, String>,

    /// 다운로드/설치 위치 식별자(HTTP URL 또는 로컬 경로 표시용).
    pub source: String,

    /// `sha256:<hex>` — 비어 있으면 미검증.
    pub cksum: String,

    /// yanked — 신규 resolve에서 제외.
    pub yanked: bool,
}

/// 이름별 후보 목록을 제공하는 레지스트리 추상화.

pub trait DependencySource {
    /// 패키지의 모든 알려진 버전 후보(정렬 불필요).

    fn candidates(&self, name: &str) -> RegistryResult<Vec<Candidate>>;
}

/// resolve된 패키지 인스턴스 하나 — lock의 `[[package]]`에 대응.

/// 다중 버전 그래프에서는 같은 `name`이 여러 `version`으로 존재할 수

/// 있다(인스턴스 키 = `name@version`).

#[derive(Debug, Clone, PartialEq, Eq)]

pub struct ResolvedPackage {
    pub name: String,

    pub version: String,

    /// 레지스트리 출처 식별자 (`registry:<base>` 또는 `local:<root>`).
    pub source: String,

    pub checksum: String,

    /// 전이 의존 엣지 (의존 이름, 바인딩된 인스턴스 버전) — 정렬됨.

    /// 다중 버전에서는 이름만으로는 대상 인스턴스를 특정할 수 없어

    /// 엣지마다 버전을 명시한다.
    pub dependencies: Vec<(String, String)>,
}

/// 재귀 resolve 결과 — 인스턴스 목록 + 루트(직접 의존) 바인딩.

#[derive(Debug, Clone, Default)]

pub struct ResolveGraph {
    pub packages: Vec<ResolvedPackage>,

    /// 루트 매니페스트의 직접 의존 이름 → 바인딩된 인스턴스 버전.

    /// 모듈 해결/설치 매니페스트가 "루트의 `use d`는 어느 버전인가"를

    /// 알 수 있게 해준다.
    pub root_deps: BTreeMap<String, String>,
}

/// 직접 의존 맵을 재귀 resolve한다.

/// `roots`: 이름 → 버전 요구사항. 반환 그래프는 전이 의존을 모두 포함한다.

///

/// 다중 버전 의미론: dep 엣지 (부모 인스턴스 → 이름, 요구사항)마다

/// 요구를 만족하는 기존 인스턴스를 우선 공유하고, 없으면 새 인스턴스를

/// 높은 버전부터 생성한다. 같은 이름의 서로 다른 버전이 공존할 수 있다.

/// 해가 없으면 백트래킹으로 다른 바인딩을 시도한다.

pub fn resolve_tree<S: DependencySource + ?Sized>(
    source: &S,

    roots: &BTreeMap<String, String>,
) -> RegistryResult<ResolveGraph> {
    let mut failed = std::collections::HashSet::new();

    let mut path = std::collections::HashSet::new();

    let mut st = ResolveState::default();

    // 루트 엣지 — 가상 루트 인스턴스("" 키)의 deps로 취급한다.

    st.insts.insert(
        String::new(),
        Instance {
            name: String::new(),

            version: String::new(),

            source: String::new(),

            cksum: String::new(),

            deps: roots.clone(),

            bound: BTreeMap::new(),
        },
    );

    resolve_dfs(source, &mut st, &mut failed, &mut path, 0)?;

    // 순환 의존 최종 검사 — 이름 수준 dep 그래프의 사이클(인스턴스

    // 무관하게 패키지 이름 순환은 금지 — 구 unify resolver와 동일 규칙).

    let mut deps_of: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for inst in st.insts.values() {
        if inst.name.is_empty() {
            continue;
        }

        let ds: Vec<String> = inst
            .bound
            .values()
            .filter_map(|k| st.insts.get(k))
            .map(|c| c.name.clone())
            .collect();

        deps_of.entry(inst.name.clone()).or_default().extend(ds);
    }

    let mut color: BTreeMap<String, u8> = BTreeMap::new();

    fn visit(
        n: &str,

        deps_of: &BTreeMap<String, Vec<String>>,

        color: &mut BTreeMap<String, u8>,
    ) -> Result<(), String> {
        match color.get(n).copied().unwrap_or(0) {
            1 => return Err(format!("circular dependency involving '{n}'")),

            2 => return Ok(()),

            _ => {}
        }

        color.insert(n.to_string(), 1);

        if let Some(ds) = deps_of.get(n) {
            for d in ds {
                visit(d, deps_of, color)?;
            }
        }

        color.insert(n.to_string(), 2);

        Ok(())
    }

    for n in deps_of.keys() {
        visit(n, &deps_of, &mut color)?;
    }

    // 루트 가상 인스턴스의 바인딩 — dep 이름 → 인스턴스 버전.

    let root_deps: BTreeMap<String, String> = st
        .insts
        .get("")
        .map(|root| {
            root.bound
                .iter()
                .filter_map(|(d, k)| st.insts.get(k).map(|c| (d.clone(), c.version.clone())))
                .collect()
        })
        .unwrap_or_default();

    let packages = st
        .insts
        .values()
        .filter(|i| !i.name.is_empty())
        .map(|inst| ResolvedPackage {
            name: inst.name.clone(),

            version: inst.version.clone(),

            source: inst.source.clone(),

            checksum: inst.cksum.clone(),

            dependencies: inst
                .deps
                .keys()
                .filter_map(|d| {
                    inst.bound
                        .get(d)
                        .and_then(|k| st.insts.get(k).map(|c| (d.clone(), c.version.clone())))
                })
                .collect(),
        })
        .collect();

    Ok(ResolveGraph {
        packages,

        root_deps,
    })
}

/// 해석 중인 패키지 인스턴스 — 키는 `"<name>@<version>"`.

/// `bound`는 dep 이름 → 바인딩된 인스턴스 키.

#[derive(Debug, Clone)]

struct Instance {
    name: String,

    version: String,

    source: String,

    cksum: String,

    /// dep 이름 → 버전 요구사항(매니페스트/인덱스 선언 그대로).
    deps: BTreeMap<String, String>,

    /// dep 이름 → 선택된 인스턴스 키(`"name@version"`).
    bound: BTreeMap<String, String>,
}

#[derive(Debug, Default)]

struct ResolveState {
    /// 인스턴스 키 → 인스턴스. "" 키는 루트(직접 의존) 가상 인스턴스.
    insts: BTreeMap<String, Instance>,
}

impl ResolveState {
    fn key(name: &str, version: &str) -> String {
        format!("{name}@{version}")
    }

    /// 아직 바인딩되지 않은 첫 dep 엣지 — (부모 키, dep 이름, 요구사항).

    /// 결정적 순서: 루트("") → 인스턴스 키 오름차순 → dep 이름 오름차순.

    fn next_edge(&self) -> Option<(String, String, String)> {
        for (pkey, inst) in &self.insts {
            for (d, req) in &inst.deps {
                if !inst.bound.contains_key(d) {
                    return Some((pkey.clone(), d.clone(), req.clone()));
                }
            }
        }

        None
    }

    /// 현재 상태의 시그니처 — (인스턴스 키, 바인딩) 정렬 목록의 FNV-1a.

    fn signature(&self) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;

        let mut feed = |bytes: &[u8]| {
            for b in bytes {
                h ^= *b as u64;

                h = h.wrapping_mul(0x100000001b3);
            }

            h ^= 0xff;

            h = h.wrapping_mul(0x100000001b3);
        };

        for k in self.insts.keys() {
            feed(k.as_bytes());
        }

        for (p, inst) in &self.insts {
            for (d, t) in &inst.bound {
                feed(p.as_bytes());

                feed(d.as_bytes());

                feed(t.as_bytes());
            }
        }

        h
    }
}

/// 백트래킹 DFS — 모든 dep 엣지가 바인딩되면 Ok. 매 단계에서 아직

/// 바인딩되지 않은 첫 엣지를 골라 (1) 요구를 만족하는 기존 인스턴스 공유,

/// (2) 새 인스턴스 생성을 높은 버전부터 시도한다. `failed`는 실패한

/// 상태 시그니처(no-good), `path`는 현재 경로의 시그니처(순환 차단).

fn resolve_dfs<S: DependencySource + ?Sized>(
    source: &S,

    st: &mut ResolveState,

    failed: &mut std::collections::HashSet<u64>,

    path: &mut std::collections::HashSet<u64>,

    depth: usize,
) -> RegistryResult<()> {
    const MAX_DEPTH: usize = 512;

    if depth > MAX_DEPTH {
        return Err("dependency resolution too complex (depth limit)".to_string());
    }

    let Some((pkey, dname, req)) = st.next_edge() else {
        return Ok(());
    };

    // 전이 의존성 이름은 레지스트리 인덱스 JSON에서 오므로 매니페스트

    // 검증을 거치지 않는다 — 그래프 유입 치키 포인트에서 강제한다(C1).

    if !crate::valid_dep_name(&dname) {
        return Err(format!("invalid dependency name '{dname}'"));
    }

    let sig = st.signature();

    if failed.contains(&sig) || !path.insert(sig) {
        return Err(format!(
            "circular or repeated resolution state at '{dname}'"
        ));
    }

    // 후보: (a) 요구를 만족하는 기존 인스턴스(공유 — unify 우선,

    // 높은 버전 순), (b) 아직 인스턴스가 없는 레지스트리 버전(높은 순).

    let mut existing: Vec<String> = st
        .insts
        .values()
        .filter(|i| i.name == dname && version_matches(&req, &i.version))
        .map(ResolveState::key_of)
        .collect();

    existing.sort_by(|a, b| {
        let va = &st.insts.get(a).expect("instance").version;

        let vb = &st.insts.get(b).expect("instance").version;

        cmp_version(vb, va)
    });

    let mut cands = source.candidates(&dname)?;

    cands.retain(|c| {
        !c.yanked
            && version_matches(&req, &c.version)
            && !st
                .insts
                .contains_key(&ResolveState::key(&dname, &c.version))
    });

    cands.sort_by(|a, b| cmp_version(&b.version, &a.version));

    let mut last_err = format!("no version of '{dname}' satisfies requirement '{req}'");

    let mut tried = false;

    // (a) 기존 인스턴스 공유 — 새 인스턴스를 만들지 않고 엣지만 바인딩.

    for k in existing {
        tried = true;

        st.insts
            .get_mut(&pkey)
            .expect("parent instance")
            .bound
            .insert(dname.clone(), k.clone());

        match resolve_dfs(source, st, failed, path, depth + 1) {
            Ok(()) => {
                path.remove(&sig);

                return Ok(());
            }

            Err(e) => {
                last_err = e;

                st.insts
                    .get_mut(&pkey)
                    .expect("parent instance")
                    .bound
                    .remove(&dname);
            }
        }
    }

    // (b) 새 인스턴스 생성 — 후보 버전 순회.

    for cand in cands {
        tried = true;

        // 깨진 버전 문자열 하나가 전체 해석을 중단시키면 안 된다 —

        // 레지스트리 데이터 오류이므로 건너뛰고 다음 후보를 시도한다.

        // 전부 무효면 마지막 오류로 보고된다.

        if !crate::valid_dep_version(&cand.version) {
            last_err = format!("invalid version '{}' for package '{dname}'", cand.version);

            continue;
        }

        let key = ResolveState::key(&dname, &cand.version);

        st.insts.insert(
            key.clone(),
            Instance {
                name: dname.clone(),

                version: cand.version.clone(),

                source: cand.source.clone(),

                cksum: cand.cksum.clone(),

                deps: cand.deps.clone(),

                bound: BTreeMap::new(),
            },
        );

        st.insts
            .get_mut(&pkey)
            .expect("parent instance")
            .bound
            .insert(dname.clone(), key.clone());

        match resolve_dfs(source, st, failed, path, depth + 1) {
            Ok(()) => {
                path.remove(&sig);

                return Ok(());
            }

            Err(e) => {
                last_err = e;

                st.insts
                    .get_mut(&pkey)
                    .expect("parent instance")
                    .bound
                    .remove(&dname);

                st.insts.remove(&key);
            }
        }
    }

    path.remove(&sig);

    failed.insert(sig);

    if tried {
        Err(last_err)
    } else {
        Err(format!(
            "no version of '{dname}' satisfies requirement '{req}'"
        ))
    }
}

impl ResolveState {
    fn key_of(inst: &Instance) -> String {
        ResolveState::key(&inst.name, &inst.version)
    }
}

// ---------------------------------------------------------------------------

// DependencySource 구현체

// ---------------------------------------------------------------------------

/// index 엔트리를 Candidate 목록으로 변환한다.

fn candidates_from_entries(
    source_id: &str,

    entries: Vec<super::registry_http::IndexEntry>,
) -> Vec<Candidate> {
    entries
        .into_iter()
        .map(|e| Candidate {
            version: e.vers,

            deps: e.deps.into_iter().map(|d| (d.name, d.req)).collect(),

            source: source_id.to_string(),

            cksum: e.cksum,

            yanked: e.yanked,
        })
        .collect()
}

/// HTTP sparse index를 소스로 사용.

pub struct HttpSource<'a>(pub &'a super::registry_http::HttpRegistry);

impl DependencySource for HttpSource<'_> {
    fn candidates(&self, name: &str) -> RegistryResult<Vec<Candidate>> {
        let entries = self.0.index(name)?;

        let source_id = format!("registry:{}", self.0.base);

        Ok(candidates_from_entries(&source_id, entries))
    }
}

/// 미러 풀을 소스로 사용 — `RegistryPool::index`가 첫 성공 멤버를 고른다.

pub struct PoolSource<'a>(pub &'a super::registry_http::RegistryPool);

impl DependencySource for PoolSource<'_> {
    fn candidates(&self, name: &str) -> RegistryResult<Vec<Candidate>> {
        let entries = self.0.index(name)?;

        let source_id = format!("registry:{}", self.0.bases().join(","));

        Ok(candidates_from_entries(&source_id, entries))
    }
}

/// 로컬 디렉터리 레지스트리를 소스로 사용 — 각 버전의 co.dokdo

/// `[dependencies]`를 전이 의존으로 읽는다.

pub struct LocalSource<'a>(pub &'a super::registry::LocalRegistry);

impl DependencySource for LocalSource<'_> {
    fn candidates(&self, name: &str) -> RegistryResult<Vec<Candidate>> {
        Ok(self
            .0
            .versions(name)
            .into_iter()
            .map(|(version, path)| {
                let deps = read_manifest_deps(&path);

                let yanked = self.0.is_yanked(name, &version);

                Candidate {
                    version,

                    deps,

                    source: format!("local:{}", self.0.root.display()),

                    cksum: String::new(),

                    yanked,
                }
            })
            .collect())
    }
}

/// 패키지 디렉터리의 co.dokdo/co.dokgo `[dependencies]`를 읽는다.

/// 매니페스트가 없거나 파싱 실패 시 빈 deps(전이 의존 없음)로 본다.

fn read_manifest_deps(pkg_dir: &std::path::Path) -> BTreeMap<String, String> {
    for fname in ["co.dokdo", "co.dokgo"] {
        let p = pkg_dir.join(fname);

        if let Ok(content) = std::fs::read_to_string(&p) {
            return super::LockFile::from_dokdo(&content)
                .map(|l| l.dependencies)
                .unwrap_or_default();
        }
    }

    BTreeMap::new()
}

// ---------------------------------------------------------------------------

// lock v2

// ---------------------------------------------------------------------------

/// lock 파일 — 해석된 전체 패키지 그래프.

/// version = 3: 다중 버전 그래프 — `dependencies` 엣지가

/// `{ name, version }` 인라인 테이블로 바인딩된 인스턴스를 명시한다.

#[derive(Debug, Clone, Default)]

pub struct LockV3 {
    /// co.dokdo 매니페스트의 FNV-1a 64 해시.
    pub manifest_hash: u64,

    pub packages: Vec<ResolvedPackage>,
}

impl LockV3 {
    pub fn to_toml(&self) -> String {
        let mut out = String::from("# Generated by `co lock` — do not edit.\nversion = 3\n");

        out.push_str(&format!("manifest_hash = \"{}\"\n\n", self.manifest_hash));

        for p in &self.packages {
            out.push_str(&format!(
                "[[package]]\nname = \"{}\"\nversion = \"{}\"\nsource = \"{}\"\n",
                p.name, p.version, p.source
            ));

            if !p.checksum.is_empty() {
                out.push_str(&format!("checksum = \"{}\"\n", p.checksum));
            }

            if !p.dependencies.is_empty() {
                out.push_str("dependencies = [");

                for (i, (d, v)) in p.dependencies.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }

                    out.push_str(&format!("{{ name = \"{d}\", version = \"{v}\" }}"));
                }

                out.push_str("]\n");
            }

            out.push('\n');
        }

        out
    }
}

#[cfg(test)]

mod tests {

    use super::*;

    /// 테스트용 인메모리 소스.

    struct MemSource {
        pkgs: BTreeMap<String, Vec<Candidate>>,
    }

    impl DependencySource for MemSource {
        fn candidates(&self, name: &str) -> RegistryResult<Vec<Candidate>> {
            Ok(self.pkgs.get(name).cloned().unwrap_or_default())
        }
    }

    fn cand(v: &str, deps: &[(&str, &str)]) -> Candidate {
        Candidate {
            version: v.to_string(),

            deps: deps
                .iter()
                .map(|(n, r)| (n.to_string(), r.to_string()))
                .collect(),

            source: "test".to_string(),

            cksum: String::new(),

            yanked: false,
        }
    }

    #[test]

    fn rejects_path_traversal_transitive_dep_name() {
        // 레지스트리 인덱스 JSON의 전이 의존성 이름은 매니페스트를 거치지

        // 않는다 — resolve 단계에서도 이름 규칙을 강제해야 한다(C1).

        let mut pkgs = BTreeMap::new();

        pkgs.insert(
            "app-lib".to_string(),
            vec![cand("1.0.0", &[("../evil", "*")])],
        );

        let src = MemSource { pkgs };

        let roots = BTreeMap::from([("app-lib".to_string(), "*".to_string())]);

        let err = resolve_tree(&src, &roots).expect_err("traversal dep rejected");

        assert!(err.contains("invalid dependency name"), "got: {err}");
    }

    #[test]

    fn rejects_unsafe_candidate_version_as_path_component() {
        // 인덱스 vers는 vendor/<name>/<vers> 경로 컴포넌트로 쓰인다(C1).

        let mut pkgs = BTreeMap::new();

        pkgs.insert("app-lib".to_string(), vec![cand("../x", &[])]);

        let src = MemSource { pkgs };

        let roots = BTreeMap::from([("app-lib".to_string(), "*".to_string())]);

        let err = resolve_tree(&src, &roots).expect_err("path-unsafe version rejected");

        assert!(err.contains("invalid version"), "got: {err}");
    }

    #[test]

    fn resolves_direct_and_transitive() {
        let mut pkgs = BTreeMap::new();

        pkgs.insert(
            "app-lib".to_string(),
            vec![cand("1.0.0", &[("co-util", "^1.0")])],
        );

        pkgs.insert(
            "co-util".to_string(),
            vec![cand("1.2.0", &[]), cand("1.5.0", &[])],
        );

        let src = MemSource { pkgs };

        let roots = BTreeMap::from([("app-lib".to_string(), "*".to_string())]);

        let g = resolve_tree(&src, &roots).unwrap();

        assert_eq!(g.packages.len(), 2);

        let util = g.packages.iter().find(|p| p.name == "co-util").unwrap();

        assert_eq!(util.version, "1.5.0"); // 최고 버전 선택

        let app = g.packages.iter().find(|p| p.name == "app-lib").unwrap();

        assert_eq!(
            app.dependencies,
            vec![("co-util".to_string(), "1.5.0".to_string())]
        );
    }

    #[test]

    fn conflicting_reqs_coexist_as_multiple_versions() {
        // a→c 1.x, b→c 2.x — 구 unify resolver는 오류였지만 다중 버전

        // 의미론에서는 c@1.0.0과 c@2.0.0이 공존하고 각 엣지가 자기

        // 버전에 바인딩된다.

        let mut pkgs = BTreeMap::new();

        pkgs.insert("a".to_string(), vec![cand("1.0.0", &[("c", "1.x")])]);

        pkgs.insert("b".to_string(), vec![cand("1.0.0", &[("c", "2.x")])]);

        pkgs.insert(
            "c".to_string(),
            vec![cand("1.0.0", &[]), cand("2.0.0", &[])],
        );

        let src = MemSource { pkgs };

        let roots = BTreeMap::from([
            ("a".to_string(), "*".to_string()),
            ("b".to_string(), "*".to_string()),
        ]);

        let g = resolve_tree(&src, &roots).unwrap();

        let cs: Vec<&ResolvedPackage> = g.packages.iter().filter(|p| p.name == "c").collect();

        assert_eq!(cs.len(), 2, "expected two c instances: {g:?}");

        assert!(cs.iter().any(|p| p.version == "1.0.0"));

        assert!(cs.iter().any(|p| p.version == "2.0.0"));

        // 엣지 바인딩 — a는 c@1.0.0, b는 c@2.0.0을 가리켜야 한다.

        let a = g.packages.iter().find(|p| p.name == "a").unwrap();

        let b = g.packages.iter().find(|p| p.name == "b").unwrap();

        assert_eq!(a.dependencies, vec![("c".to_string(), "1.0.0".to_string())]);

        assert_eq!(b.dependencies, vec![("c".to_string(), "2.0.0".to_string())]);
    }

    #[test]

    fn multi_version_transitive_deps_resolve_independently() {
        // a→c 1.x→d 1.x, b→c 2.x→d 2.x — c의 두 인스턴스가 각각

        // 다른 d 버전을 끌어와야 한다(인스턴스별 독립 해석).

        let mut pkgs = BTreeMap::new();

        pkgs.insert("a".to_string(), vec![cand("1.0.0", &[("c", "1.x")])]);

        pkgs.insert("b".to_string(), vec![cand("1.0.0", &[("c", "2.x")])]);

        pkgs.insert(
            "c".to_string(),
            vec![
                Candidate {
                    version: "1.0.0".to_string(),

                    deps: BTreeMap::from([("d".to_string(), "1.x".to_string())]),

                    ..cand("1.0.0", &[])
                },
                Candidate {
                    version: "2.0.0".to_string(),

                    deps: BTreeMap::from([("d".to_string(), "2.x".to_string())]),

                    ..cand("2.0.0", &[])
                },
            ],
        );

        pkgs.insert(
            "d".to_string(),
            vec![cand("1.0.0", &[]), cand("2.0.0", &[])],
        );

        let src = MemSource { pkgs };

        let roots = BTreeMap::from([
            ("a".to_string(), "*".to_string()),
            ("b".to_string(), "*".to_string()),
        ]);

        let g = resolve_tree(&src, &roots).unwrap();

        let c1 = g
            .packages
            .iter()
            .find(|p| p.name == "c" && p.version == "1.0.0")
            .unwrap();

        let c2 = g
            .packages
            .iter()
            .find(|p| p.name == "c" && p.version == "2.0.0")
            .unwrap();

        assert_eq!(
            c1.dependencies,
            vec![("d".to_string(), "1.0.0".to_string())]
        );

        assert_eq!(
            c2.dependencies,
            vec![("d".to_string(), "2.0.0".to_string())]
        );

        assert_eq!(g.packages.iter().filter(|p| p.name == "d").count(), 2);
    }

    #[test]

    fn shared_instance_when_version_satisfies_all_edges() {
        // a→c "^1.0", b→c "1.x", d→c ">=1.2,<2" — 셋의 교집합을 만족하는

        // c@1.5.0 하나로 unify되어야 한다(불필요한 다중 버전 금지).

        let mut pkgs = BTreeMap::new();

        pkgs.insert("a".to_string(), vec![cand("1.0.0", &[("c", "^1.0")])]);

        pkgs.insert("b".to_string(), vec![cand("1.0.0", &[("c", "1.x")])]);

        pkgs.insert("d".to_string(), vec![cand("1.0.0", &[("c", ">=1.2, <2")])]);

        pkgs.insert(
            "c".to_string(),
            vec![cand("1.5.0", &[]), cand("1.9.0", &[]), cand("2.0.0", &[])],
        );

        let src = MemSource { pkgs };

        let roots = BTreeMap::from([
            ("a".to_string(), "*".to_string()),
            ("b".to_string(), "*".to_string()),
            ("d".to_string(), "*".to_string()),
        ]);

        let g = resolve_tree(&src, &roots).unwrap();

        let cs: Vec<&ResolvedPackage> = g.packages.iter().filter(|p| p.name == "c").collect();

        assert_eq!(cs.len(), 1, "expected unified c: {g:?}");

        assert_eq!(cs[0].version, "1.9.0"); // 최고 공유 버전
    }

    #[test]

    fn unify_picks_version_satisfying_all() {
        let mut pkgs = BTreeMap::new();

        pkgs.insert(
            "a".to_string(),
            vec![cand("1.0.0", &[("c", ">=1.0, <2.0")])],
        );

        pkgs.insert("b".to_string(), vec![cand("1.0.0", &[("c", "1.x")])]);

        pkgs.insert(
            "c".to_string(),
            vec![cand("1.5.0", &[]), cand("2.0.0", &[])],
        );

        let src = MemSource { pkgs };

        let roots = BTreeMap::from([
            ("a".to_string(), "*".to_string()),
            ("b".to_string(), "*".to_string()),
        ]);

        let g = resolve_tree(&src, &roots).unwrap();

        let c = g.packages.iter().find(|p| p.name == "c").unwrap();

        assert_eq!(c.version, "1.5.0");
    }

    #[test]

    fn re_resolves_when_late_req_excludes_choice() {
        // a는 c ">=1.0,<2.0"을, b는 c "<1.5"를 요구. c 후보 1.9/1.4/2.0 —

        // a의 엣지는 c@1.9.0을 만들지만 b의 "<1.5"는 이를 만족 못하므로

        // c@1.4.0 인스턴스가 추가로 생성된다(다중 버전 공존).

        let mut pkgs = BTreeMap::new();

        pkgs.insert(
            "a".to_string(),
            vec![cand("1.0.0", &[("c", ">=1.0, <2.0")])],
        );

        pkgs.insert("b".to_string(), vec![cand("1.0.0", &[("c", "<1.5")])]);

        pkgs.insert(
            "c".to_string(),
            vec![cand("1.9.0", &[]), cand("1.4.0", &[]), cand("2.0.0", &[])],
        );

        let src = MemSource { pkgs };

        let roots = BTreeMap::from([
            ("b".to_string(), "*".to_string()),
            ("a".to_string(), "*".to_string()),
        ]);

        let g = resolve_tree(&src, &roots).unwrap();

        let mut cvs: Vec<&str> = g
            .packages
            .iter()
            .filter(|p| p.name == "c")
            .map(|p| p.version.as_str())
            .collect();

        cvs.sort();

        assert_eq!(cvs, vec!["1.4.0", "1.9.0"]);

        // 엣지 바인딩 확인 — a→1.9.0, b→1.4.0.

        let a = g.packages.iter().find(|p| p.name == "a").unwrap();

        let b = g.packages.iter().find(|p| p.name == "b").unwrap();

        assert_eq!(a.dependencies, vec![("c".to_string(), "1.9.0".to_string())]);

        assert_eq!(b.dependencies, vec![("c".to_string(), "1.4.0".to_string())]);
    }

    #[test]

    fn backtracks_to_lower_version_when_deps_fail() {
        // a → c "^1.0". c 1.5.0은 d "2.x"를 요구하지만 d는 1.x만 존재

        // → greedy 최고 버전 선택이면 실패. 백트래킹으로 c 1.0.0(d "1.x")

        // 을 골라야 성공한다.

        let mut pkgs = BTreeMap::new();

        pkgs.insert("a".to_string(), vec![cand("1.0.0", &[("c", "^1.0")])]);

        pkgs.insert(
            "c".to_string(),
            vec![
                Candidate {
                    version: "1.5.0".to_string(),

                    deps: BTreeMap::from([("d".to_string(), "2.x".to_string())]),

                    ..cand("1.5.0", &[])
                },
                Candidate {
                    version: "1.0.0".to_string(),

                    deps: BTreeMap::from([("d".to_string(), "1.x".to_string())]),

                    ..cand("1.0.0", &[])
                },
            ],
        );

        pkgs.insert("d".to_string(), vec![cand("1.2.0", &[])]);

        let src = MemSource { pkgs };

        let roots = BTreeMap::from([("a".to_string(), "*".to_string())]);

        let g = resolve_tree(&src, &roots).unwrap();

        let c = g.packages.iter().find(|p| p.name == "c").unwrap();

        assert_eq!(c.version, "1.0.0"); // 1.5.0은 d 2.x 부재로 백트랙

        let d = g.packages.iter().find(|p| p.name == "d").unwrap();

        assert_eq!(d.version, "1.2.0");
    }

    #[test]

    fn circular_dependency_is_error() {
        let mut pkgs = BTreeMap::new();

        pkgs.insert("a".to_string(), vec![cand("1.0.0", &[("b", "*")])]);

        pkgs.insert("b".to_string(), vec![cand("1.0.0", &[("a", "*")])]);

        let src = MemSource { pkgs };

        let roots = BTreeMap::from([("a".to_string(), "*".to_string())]);

        let err = resolve_tree(&src, &roots).unwrap_err();

        assert!(err.contains("circular"), "got: {err}");
    }

    #[test]

    fn yanked_versions_skipped() {
        let mut pkgs = BTreeMap::new();

        let mut yanked = cand("2.0.0", &[]);

        yanked.yanked = true;

        pkgs.insert("x".to_string(), vec![cand("1.0.0", &[]), yanked]);

        let src = MemSource { pkgs };

        let roots = BTreeMap::from([("x".to_string(), "*".to_string())]);

        let g = resolve_tree(&src, &roots).unwrap();

        assert_eq!(g.packages[0].version, "1.0.0");
    }
}
