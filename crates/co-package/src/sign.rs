//! 선택적 패키지 인덱스 서명 검증 (docs/registry-protocol-design.md P3).
//!
//! index의 각 JSON 라인(버전 엔트리)은 ed25519로 서명할 수 있다.
//! `signatures: ["ed25519:<base64>"]` 필드에 detached signature가 들어가고,
//! 서명 대상은 **개행을 제외한 라인 원문 바이트**다.
//!
//! 신뢰 키는 프로젝트 매니페스트의 `[registry]` 테이블에서 온다:
//!
//! ```toml
//! [registry]
//! url = "https://registry.example.com"
//! require-signatures = true
//! trusted-keys = ["ed25519:<base64-32byte-pubkey>", ...]
//! ```
//!
//! 정책: `trusted-keys`가 비어 있지 않으면 서명 검증이 활성화된다 —
//! 검증에 실패하거나 서명이 없는 엔트리는 resolve 후보에서 제외된다
//! (yanked와 동일 취급). `require-signatures = true`이면 서명 없는
//! 패키지를 아예 받지 않는다(현재는 제외와 동일 — 후보가 없으면
//! resolve가 명시적 오류를 반환한다).

use base64::Engine;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};

use super::registry::RegistryResult;

/// 인덱스 서명 정책.
#[derive(Debug, Clone, Default)]
pub struct SignaturePolicy {
    /// 모든 패키지가 서명을 가져야 함을 요구. trusted key가 없어도
    /// 활성이다 — 명시 요구인데 검증할 키가 없으면 모든 엔트리가
    /// fail-closed로 제외된다.
    pub require_signatures: bool,
    /// `ed25519:<base64-pubkey>` 목록.
    pub trusted_keys: Vec<String>,
}

impl SignaturePolicy {
    pub fn is_active(&self) -> bool {
        self.require_signatures || !self.trusted_keys.is_empty()
    }
}

/// co.dokdo 텍스트에서 `[registry]` 테이블의 서명 정책을 읽는다.
/// TOML 파싱 실패 시: `[registry]` 섹션이 보이면 fail-closed
/// (require-signatures, 키 없음 → 모든 엔트리 제외), 아니면 빈 정책.
pub fn policy_from_manifest(content: &str) -> SignaturePolicy {
    let v = match content.parse::<toml::Value>() {
        Ok(v) => v,
        Err(_) => {
            // TOML 파싱 실패여도 registry_url_from_manifest 등은 라인
            // 기반으로 [registry] url을 추출해 레지스트리를 그대로 쓴다 —
            // 이때 검증을 끄면 fail-open 다운그레이드가 된다. [registry]
            // 섹션이 보이면 require-signatures로 fail-closed 처리한다
            // (trusted key가 없으면 모든 엔트리가 제외돼 resolve 실패).
            let has_registry = content.lines().any(|l| l.trim() == "[registry]");
            return SignaturePolicy {
                require_signatures: has_registry,
                trusted_keys: Vec::new(),
            };
        }
    };
    let Some(reg) = v.get("registry") else {
        return SignaturePolicy::default();
    };
    // trusted-keys는 배열이 정석이지만 스칼라 문자열 하나도 관대하게 받는다
    // (TOML 오타로 검증이 조용히 꺼지는 것보다 낫다).
    let trusted_keys = reg
        .get("trusted-keys")
        .map(|x| match x {
            toml::Value::Array(arr) => arr
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect(),
            toml::Value::String(s) => vec![s.clone()],
            _ => Vec::new(),
        })
        .unwrap_or_default();
    SignaturePolicy {
        require_signatures: reg
            .get("require-signatures")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        trusted_keys,
    }
}

/// 한 index 라인의 서명을 검증한다.
/// `signatures`의 각 `ed25519:<b64>` 항목 중 trusted key로 유효한 것이
/// 하나라도 있으면 `Ok(true)`. 형식이 잘못된 항목은 무시한다.
pub fn verify_line(
    raw_line: &str,
    signatures: &[String],
    policy: &SignaturePolicy,
) -> RegistryResult<bool> {
    if !policy.is_active() {
        return Ok(true);
    }
    let msg = raw_line.as_bytes();
    for sig_str in signatures {
        let Some(b64) = sig_str.strip_prefix("ed25519:") else {
            continue;
        };
        let Ok(sig_bytes) = base64::engine::general_purpose::STANDARD.decode(b64) else {
            continue;
        };
        let Ok(sig_arr): Result<[u8; 64], _> = sig_bytes.try_into() else {
            continue;
        };
        let sig = Signature::from_bytes(&sig_arr);
        for key_str in &policy.trusted_keys {
            let Some(kb64) = key_str.strip_prefix("ed25519:") else {
                continue;
            };
            let Ok(kbytes) = base64::engine::general_purpose::STANDARD.decode(kb64) else {
                continue;
            };
            let Ok(karr): Result<[u8; 32], _> = kbytes.try_into() else {
                continue;
            };
            let Ok(vk) = VerifyingKey::from_bytes(&karr) else {
                continue;
            };
            if vk.verify(msg, &sig).is_ok() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// 테스트/툴링용 — 임의 메시지의 ed25519 서명과 공개키를 생성한다.
#[cfg(test)]
pub fn sign_for_test(msg: &str) -> (String, String) {
    use ed25519_dalek::{Signer, SigningKey};
    let sk = SigningKey::from_bytes(&[7u8; 32]);
    let sig = sk.sign(msg.as_bytes());
    let vk = sk.verifying_key();
    (
        format!(
            "ed25519:{}",
            base64::engine::general_purpose::STANDARD.encode(sig.to_bytes())
        ),
        format!(
            "ed25519:{}",
            base64::engine::general_purpose::STANDARD.encode(vk.to_bytes())
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_parses_manifest() {
        let m = "[package]\nname=\"x\"\n\n[registry]\nurl=\"https://r\"\nrequire-signatures=true\ntrusted-keys=[\"ed25519:AAAA\"]\n";
        let p = policy_from_manifest(m);
        assert!(p.require_signatures);
        assert_eq!(p.trusted_keys, vec!["ed25519:AAAA"]);
        assert!(p.is_active());
        assert!(!SignaturePolicy::default().is_active());
    }

    #[test]
    fn verify_accepts_valid_signature() {
        let line = "{\"name\":\"x\",\"vers\":\"1.0.0\"}";
        let (sig, key) = sign_for_test(line);
        let policy = SignaturePolicy {
            require_signatures: true,
            trusted_keys: vec![key],
        };
        assert!(verify_line(line, &[sig], &policy).unwrap());
    }

    #[test]
    fn verify_rejects_wrong_key_and_tampered_line() {
        let line = "{\"name\":\"x\",\"vers\":\"1.0.0\"}";
        let (sig, key) = sign_for_test(line);
        let policy = SignaturePolicy {
            require_signatures: true,
            trusted_keys: vec![key],
        };
        // 다른 메시지로 서명된 것 → 실패.
        assert!(!verify_line("{\"name\":\"y\"}", std::slice::from_ref(&sig), &policy).unwrap());
        // 서명 없음 → 실패.
        assert!(!verify_line(line, &[], &policy).unwrap());
    }

    #[test]
    fn inactive_policy_accepts_everything() {
        assert!(verify_line("anything", &[], &SignaturePolicy::default()).unwrap());
    }
}
