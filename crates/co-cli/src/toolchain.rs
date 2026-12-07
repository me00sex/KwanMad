//! LLVM/C 툴체인 탐지와 네이티브 링크 — `co doctor`, `co build`,
//! `co run --backend llvm`이 같은 판정을 공유한다.

use std::fs;
use std::path::{Path, PathBuf};

use crate::CliError;

/// Locate the LLVM toolchain (llc/lli) — native backend builds.
pub fn find_llvm_bin() -> Option<PathBuf> {
    // 1) 명시적 override — CI/사용자 설치 위치.
    if let Some(dir) = std::env::var_os("CO_LLVM_BIN") {
        let p = PathBuf::from(dir);
        if llvm_tool(&p, "llc").is_some() {
            return Some(p);
        }
    }
    // 2) PATH — Windows는 .exe, Unix는 확장자 없는 이름.
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if llvm_tool(&dir, "llc").is_some() {
                return Some(dir);
            }
        }
    }
    // 3) Windows 기본 설치 경로.
    const CANDIDATES: [&str; 4] = [
        r"C:\LLVM22\bin",
        r"C:\LLVM\bin",
        r"C:\Program Files\LLVM\bin",
        r"C:\Program Files (x86)\LLVM\bin",
    ];
    for c in CANDIDATES {
        let p = PathBuf::from(c);
        if llvm_tool(&p, "llc").is_some() {
            return Some(p);
        }
    }
    None
}

/// LLVM 도구 실행 파일 경로 — Windows `.exe`와 Unix 무확장자를 모두
/// 탐색한다. 존재하지 않으면 None.
pub fn llvm_tool(dir: &Path, name: &str) -> Option<PathBuf> {
    let exe = dir.join(format!("{name}.exe"));
    if exe.is_file() {
        return Some(exe);
    }
    let bare = dir.join(name);
    if bare.is_file() {
        return Some(bare);
    }
    None
}

/// C 백엔드가 사용할 C 컴파일러를 찾는다.
///
/// Windows의 `.exe` 후보와 Unix의 무확장자 후보를 순서대로 실행해
/// `--version`이 성공하는 첫 이름을 반환한다. `co doctor`와
/// `co build --backend c`가 같은 판정을 공유하도록 탐색은 여기서만 한다.
pub fn find_c_compiler() -> Option<&'static str> {
    const CANDIDATES: [&str; 6] = ["cl.exe", "clang.exe", "gcc.exe", "clang", "gcc", "cc"];
    for cc in CANDIDATES {
        let ok = std::process::Command::new(cc)
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            return Some(cc);
        }
    }
    None
}

/// PATH에서 이름이 일치하는 실행 파일을 찾는다. Windows `.exe`와 Unix
/// 무확장자를 모두 처리하기 위해 호출부가 후보 이름을 명시한다.
fn find_in_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

// ---------------------------------------------------------------------------
// Interpreter pipeline
// ---------------------------------------------------------------------------

/// Link an `llc` object into a native executable.
///
/// Windows uses MSVC `link.exe` (static CRT); Unix hosts use the same C
/// compiler as the C backend (`clang`/`gcc`/`cc`) plus libm. Discovery stays
/// in `find_*` helpers so `co doctor` and the build paths agree.
#[cfg(windows)]
pub(crate) fn link_llvm_native(obj_path: &Path, out_name: &str) -> Result<(), CliError> {
    // MSVC link.exe를 vswhere로 탐색 — PATH의 `link`가 Git coreutils의
    // link(하드링크 도구)일 수 있어 이름만으로는 신뢰할 수 없다.
    // LIB 경로(MSVC lib + Windows SDK ucrt/um)도 함께 전달한다.
    let (link_exe, libpaths) =
        find_msvc_link().unwrap_or_else(|| (PathBuf::from("link.exe"), Vec::new()));
    let mut link_args: Vec<String> = vec![
        obj_path.to_string_lossy().as_ref().to_string(),
        "/NOLOGO".to_string(),
        format!("/OUT:{}", out_name),
    ];
    for lp in &libpaths {
        link_args.push(format!("/LIBPATH:{}", lp.display()));
    }
    link_args.extend([
        "libcmt.lib".to_string(),
        "libucrt.lib".to_string(),
        "libvcruntime.lib".to_string(),
        // co-llvm 런타임의 ftoa가 쓰는 _snprintf는 UCRT의 legacy 정의에
        // 있다 — 이 lib이 없으면 LNK2019(unresolved _snprintf)로 링크 실패.
        "legacy_stdio_definitions.lib".to_string(),
        "kernel32.lib".to_string(),
        "/SUBSYSTEM:CONSOLE".to_string(),
        // 스택 예약 — link.exe 기본값 1MB는 깊은 재귀에서 co:check_stack
        // 가드(8MB 임계)가 발동하기 전에 스택이 소진돼 크래시한다.
        // 32MB 예약으로 가드가 먼저 "stack overflow"로 종료하게 한다.
        "/STACK:33554432,1048576".to_string(),
    ]);
    let link_out = std::process::Command::new(&link_exe)
        .args(&link_args)
        .output()
        .map_err(|e| CliError::Other(format!("linker not found: {}", e)))?;
    if !link_out.status.success() {
        let stderr = String::from_utf8_lossy(&link_out.stderr);
        let stdout = String::from_utf8_lossy(&link_out.stdout);
        return Err(CliError::Other(format!(
            "linking failed\n{}{}",
            stdout,
            if stderr.is_empty() {
                String::new()
            } else {
                format!("\n{}", stderr)
            }
        )));
    }
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn link_llvm_native(obj_path: &Path, out_name: &str) -> Result<(), CliError> {
    let cc = find_c_compiler().ok_or_else(|| {
        CliError::Other(
            "C compiler not found (clang/gcc/cc) — required to link LLVM output".to_string(),
        )
    })?;
    let link_out = std::process::Command::new(cc)
        .arg(obj_path)
        .arg("-o")
        .arg(out_name)
        .arg("-lm")
        .output()
        .map_err(|e| CliError::Other(format!("C linker not found: {}", e)))?;
    if !link_out.status.success() {
        let stderr = String::from_utf8_lossy(&link_out.stderr);
        let stdout = String::from_utf8_lossy(&link_out.stdout);
        return Err(CliError::Other(format!(
            "linking failed\n{}{}",
            stdout,
            if stderr.is_empty() {
                String::new()
            } else {
                format!("\n{}", stderr)
            }
        )));
    }
    Ok(())
}

/// MSVC link.exe와 LIB 검색 경로를 찾는다 — vswhere로 최신 VC Tools
/// 설치를 조회하고 MSVC lib + Windows SDK(ucrt/um) lib 디렉터리를
/// 수집한다. 실패 시 None.
#[cfg(windows)]
pub(crate) fn find_msvc_link() -> Option<(PathBuf, Vec<PathBuf>)> {
    let vswhere =
        Path::new(r"C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe");
    if !vswhere.exists() {
        return None;
    }
    let out = std::process::Command::new(vswhere)
        .args([
            "-latest",
            "-products",
            "*",
            "-requires",
            "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            "-property",
            "installationPath",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let inst = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if inst.is_empty() {
        return None;
    }
    let inst = PathBuf::from(inst);
    let msvc_dir = inst.join("VC").join("Tools").join("MSVC");
    let mut vers: Vec<PathBuf> = fs::read_dir(&msvc_dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    vers.sort();
    let ver = vers.last()?.clone();
    let link = ver.join("bin").join("Hostx64").join("x64").join("link.exe");
    if !link.exists() {
        return None;
    }
    let mut libpaths = vec![ver.join("lib").join("x64")];
    // Windows SDK — 최신 버전의 ucrt/um lib (kernel32.lib 등).
    let sdk_lib = Path::new(r"C:\Program Files (x86)\Windows Kits\10\Lib");
    if let Ok(rd) = fs::read_dir(sdk_lib) {
        let mut sdks: Vec<PathBuf> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        sdks.sort();
        if let Some(sdk) = sdks.last() {
            for sub in ["ucrt", "um"] {
                let p = sdk.join(sub).join("x64");
                if p.is_dir() {
                    libpaths.push(p);
                }
            }
        }
    }
    Some((link, libpaths))
}

pub(crate) fn find_rust_lld() -> Option<PathBuf> {
    // 1순위: rustup 툴체인 bin의 rust-lld — Windows는 `.exe`, Unix는
    // 무확장자다.
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        let rustup = PathBuf::from(home).join(".rustup").join("toolchains");
        if let Ok(rd) = fs::read_dir(&rustup) {
            for entry in rd.filter_map(|e| e.ok()) {
                let bin = entry.path().join("bin");
                for name in ["rust-lld.exe", "rust-lld"] {
                    let lld = bin.join(name);
                    if lld.is_file() {
                        return Some(lld);
                    }
                }
            }
        }
    }
    // 2순위: PATH의 wasm-ld/lld — wasi-sdk나 LLVM 배포본. `where`는
    // Windows 전용이므로 PATH를 직접 순회한다.
    for name in [
        "wasm-ld.exe",
        "wasm-ld",
        "lld.exe",
        "lld",
        "rust-lld.exe",
        "rust-lld",
    ] {
        if let Some(lld) = find_in_path(name) {
            return Some(lld);
        }
    }
    None
}

// C 백엔드는 crates/co-cbackend로 분리됨 — `co build --backend c` 경로에서
// `co_cbackend::emit_c_program`을 호출한다.

// ---------------------------------------------------------------------------
// new_project
// ---------------------------------------------------------------------------
