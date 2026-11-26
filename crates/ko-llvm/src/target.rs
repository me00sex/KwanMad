//! Target machine selection and optimization levels for the LLVM backend.
//!
//! The backend shells out to `llc`; the target triple and optimization level
//! are plumbed through as flags:
//!
//! - `TargetTriple::Host`     → `llc` without `-mtriple` (host default),
//! - `TargetTriple::X86_64`   → `-mtriple=x86_64-pc-windows-msvc`,
//! - `TargetTriple::Aarch64`  → `-mtriple=aarch64-pc-windows-msvc`
//!   (or `-apple`/`-linux` variants via [`TargetTriple::custom`]),
//! - `TargetTriple::Wasm32`   → `-mtriple=wasm32-unknown-wasi`,
//! - `TargetTriple::custom()` → any explicit triple string.
//!
//! `OptLevel` maps to the standard `llc -O{0..3}` flags (`-O0` default,
//! `-O2` for `ko run --release`).

use std::fmt;
use std::str::FromStr;

/// Target machine triple for code emission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetTriple {
    /// The host's default triple (llc picks it automatically).
    Host,
    /// x86_64 PC, Windows MSVC ABI.
    X86_64,
    /// ARM64 (aarch64). Uses the Windows MSVC ABI by default on Windows
    /// hosts; use [`TargetTriple::custom`] for `-apple-darwin` or `-linux-gnu`.
    Aarch64,
    /// WebAssembly 32-bit (wasi preview1).
    Wasm32,
    /// Any explicit triple string (e.g. `aarch64-apple-darwin`).
    Custom(String),
}

impl TargetTriple {
    /// The triple string passed to `-mtriple` (`None` = host default).
    pub fn triple(&self) -> Option<&str> {
        match self {
            TargetTriple::Host => None,
            TargetTriple::X86_64 => Some("x86_64-pc-windows-msvc"),
            TargetTriple::Aarch64 => Some("aarch64-pc-windows-msvc"),
            TargetTriple::Wasm32 => Some("wasm32-unknown-wasi"),
            TargetTriple::Custom(s) => Some(s),
        }
    }

    /// Convenience constructor for the common aarch64-darwin cross target.
    pub fn custom_aarch64_darwin() -> Self {
        TargetTriple::Custom("aarch64-apple-darwin".to_string())
    }

    /// Build a triple from an explicit string, recognizing well-known ones.
    pub fn from_triple_string(s: &str) -> Self {
        match s {
            "host" | "" => TargetTriple::Host,
            "x86_64-pc-windows-msvc" => TargetTriple::X86_64,
            "aarch64-pc-windows-msvc" => TargetTriple::Aarch64,
            "wasm32-unknown-wasi" => TargetTriple::Wasm32,
            other => TargetTriple::Custom(other.to_string()),
        }
    }

    /// The host triple detected at compile time (Rust's build target — a
    /// good proxy for the llc host when no `-mtriple` override is given).
    pub fn detected_host() -> &'static str {
        if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
            "x86_64-pc-windows-msvc"
        } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            "aarch64-apple-darwin"
        } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
            "aarch64-unknown-linux-gnu"
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            "x86_64-unknown-linux-gnu"
        } else {
            "unknown"
        }
    }
}

impl fmt::Display for TargetTriple {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TargetTriple::Host => write!(f, "host"),
            other => write!(f, "{}", other.triple().unwrap_or("host")),
        }
    }
}

impl FromStr for TargetTriple {
    type Err = std::convert::Infallible;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(TargetTriple::from_triple_string(s))
    }
}

impl Default for TargetTriple {
    fn default() -> Self {
        TargetTriple::Host
    }
}

/// LLVM optimization level (`llc -O{level}`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum OptLevel {
    /// No optimization (`-O0`). Default for `ko run` (debug).
    O0,
    /// Light optimization (`-O1`).
    O1,
    /// Standard optimization (`-O2`). Used by `ko run --release`.
    O2,
    /// Aggressive optimization (`-O3`).
    O3,
}

impl OptLevel {
    /// The `llc` flag for this level (e.g. `"-O2"`).
    pub fn flag(self) -> &'static str {
        match self {
            OptLevel::O0 => "-O0",
            OptLevel::O1 => "-O1",
            OptLevel::O2 => "-O2",
            OptLevel::O3 => "-O3",
        }
    }

    /// Parse a numeric level (0-3) from CLI input; out-of-range clamps to O2.
    pub fn from_u8(level: u8) -> Self {
        match level {
            0 => OptLevel::O0,
            1 => OptLevel::O1,
            2 => OptLevel::O2,
            _ => OptLevel::O3,
        }
    }
}

impl Default for OptLevel {
    fn default() -> Self {
        OptLevel::O0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triple_strings() {
        assert_eq!(TargetTriple::Host.triple(), None);
        assert_eq!(
            TargetTriple::X86_64.triple(),
            Some("x86_64-pc-windows-msvc")
        );
        assert_eq!(
            TargetTriple::Aarch64.triple(),
            Some("aarch64-pc-windows-msvc")
        );
        assert_eq!(TargetTriple::Wasm32.triple(), Some("wasm32-unknown-wasi"));
        assert_eq!(
            TargetTriple::custom_aarch64_darwin().triple(),
            Some("aarch64-apple-darwin")
        );
    }

    #[test]
    fn parse_triples() {
        assert_eq!("host".parse::<TargetTriple>().unwrap(), TargetTriple::Host);
        assert_eq!(
            "wasm32-unknown-wasi".parse::<TargetTriple>().unwrap(),
            TargetTriple::Wasm32
        );
        assert_eq!(
            TargetTriple::from_triple_string("riscv64-unknown-elf"),
            TargetTriple::Custom("riscv64-unknown-elf".into())
        );
    }

    #[test]
    fn display() {
        assert_eq!(TargetTriple::Host.to_string(), "host");
        assert_eq!(TargetTriple::X86_64.to_string(), "x86_64-pc-windows-msvc");
    }

    #[test]
    fn opt_levels() {
        assert_eq!(OptLevel::default(), OptLevel::O0);
        assert_eq!(OptLevel::O2.flag(), "-O2");
        assert_eq!(OptLevel::O0.flag(), "-O0");
        assert_eq!(OptLevel::from_u8(0), OptLevel::O0);
        assert_eq!(OptLevel::from_u8(2), OptLevel::O2);
        assert_eq!(OptLevel::from_u8(9), OptLevel::O3);
    }

    #[test]
    fn host_detection() {
        let host = TargetTriple::detected_host();
        assert!(!host.is_empty());
        // This test binary is built on Windows x64 in CI/dev.
        if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
            assert_eq!(host, "x86_64-pc-windows-msvc");
        }
    }
}
