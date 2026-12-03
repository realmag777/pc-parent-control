//! Request/response signing shared with the server (server/src/auth.js).
//!
//! Request:  X-Signature = base64(HMAC-SHA256(key, METHOD\nPATH\nTS\nNONCE\nhex(sha256(body))))
//!           X-Timestamp = unix ms (server-corrected), X-Nonce = 16 random bytes, base64url
//! Response: X-Signature = base64(HMAC-SHA256(key, nonce || body))
//! The server tells devices apart by trying every device key.

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

pub fn sha256_hex(data: &[u8]) -> String {
    let d = Sha256::digest(data);
    d.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn canonical(method: &str, path: &str, ts_ms: i64, nonce: &str, body: &[u8]) -> String {
    format!("{}\n{}\n{}\n{}\n{}", method.to_uppercase(), path, ts_ms, nonce, sha256_hex(body))
}

pub fn sign(key: &[u8], message: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(key).expect("hmac accepts any key length");
    mac.update(message);
    STANDARD.encode(mac.finalize().into_bytes())
}

/// Constant-time check of a base64 HMAC over `message`.
pub fn verify(key: &[u8], message: &[u8], signature_b64: &str) -> bool {
    let Ok(sig) = STANDARD.decode(signature_b64.trim()) else { return false };
    let mut mac = HmacSha256::new_from_slice(key).expect("hmac accepts any key length");
    mac.update(message);
    mac.verify_slice(&sig).is_ok()
}

pub fn verify_response(key: &[u8], nonce: &str, body: &[u8], signature_b64: &str) -> bool {
    let mut msg = Vec::with_capacity(nonce.len() + body.len());
    msg.extend_from_slice(nonce.as_bytes());
    msg.extend_from_slice(body);
    verify(key, &msg, signature_b64)
}

pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    getrandom::getrandom(&mut b).expect("OS random source");
    b
}

pub fn new_nonce() -> String {
    URL_SAFE_NO_PAD.encode(random_bytes(16))
}

pub fn decode_key(b64url: &str) -> Option<Vec<u8>> {
    let k = URL_SAFE_NO_PAD.decode(b64url.trim().trim_end_matches('=')).ok()?;
    (k.len() >= 16).then_some(k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_sha256_rfc4231_case2() {
        // RFC 4231 test case 2: key "Jefe", data "what do ya want for nothing?"
        let sig = sign(b"Jefe", b"what do ya want for nothing?");
        let raw = STANDARD.decode(sig).unwrap();
        let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    }

    #[test]
    fn canonical_layout() {
        let c = canonical("post", "/v1/heartbeat", 1700000000000, "abc", b"");
        assert_eq!(
            c,
            "POST\n/v1/heartbeat\n1700000000000\nabc\ne3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn response_roundtrip_and_tamper() {
        let key = random_bytes(32);
        let nonce = new_nonce();
        let mut msg = nonce.as_bytes().to_vec();
        msg.extend_from_slice(b"{\"ok\":true}");
        let sig = sign(&key, &msg);
        assert!(verify_response(&key, &nonce, b"{\"ok\":true}", &sig));
        assert!(!verify_response(&key, &nonce, b"{\"ok\":false}", &sig));
        assert!(!verify_response(&key, "other", b"{\"ok\":true}", &sig));
        assert!(!verify_response(&key, &nonce, b"{\"ok\":true}", "not base64!"));
    }

    #[test]
    fn key_decoding() {
        let raw = random_bytes(32);
        let enc = URL_SAFE_NO_PAD.encode(&raw);
        assert_eq!(decode_key(&enc).unwrap(), raw);
        assert!(decode_key("c2hvcnQ").is_none()); // too short
    }
}
