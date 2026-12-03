//! RFC 6238 TOTP (HMAC-SHA1, 6 digits, 30 s), compatible with Google Authenticator
//! and the server's implementation (server/src/totp.js).

use hmac::{Hmac, Mac};
use sha1::Sha1;

pub const PERIOD_SEC: i64 = 30;
pub const DIGITS: u32 = 6;

/// RFC 4648 base32 decode; ignores case, spaces and '=' padding.
pub fn base32_decode(s: &str) -> Option<Vec<u8>> {
    const ALPHA: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = Vec::new();
    let (mut buf, mut bits) = (0u64, 0u32);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = ALPHA.iter().position(|a| *a == c.to_ascii_uppercase())? as u64;
        buf = (buf << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    (!out.is_empty()).then_some(out)
}

pub fn hotp(key: &[u8], counter: u64, digits: u32) -> u32 {
    let mut mac = Hmac::<Sha1>::new_from_slice(key).expect("any key length");
    mac.update(&counter.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let o = (h[19] & 0x0f) as usize;
    let bin = ((h[o] as u32 & 0x7f) << 24)
        | ((h[o + 1] as u32) << 16)
        | ((h[o + 2] as u32) << 8)
        | h[o + 3] as u32;
    bin % 10u32.pow(digits)
}

pub fn step_at(unix_sec: i64) -> i64 {
    unix_sec.div_euclid(PERIOD_SEC)
}

pub fn code_at(key: &[u8], unix_sec: i64) -> String {
    format!("{:06}", hotp(key, step_at(unix_sec) as u64, DIGITS))
}

/// Find the step (current ±1) whose code equals `code`. Constant work per step.
pub fn match_step(key: &[u8], code: &str, unix_sec: i64) -> Option<i64> {
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let cur = step_at(unix_sec);
    let mut found = None;
    for s in [cur - 1, cur, cur + 1] {
        let expected = format!("{:06}", hotp(key, s as u64, DIGITS));
        let eq = expected.bytes().zip(code.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0;
        if eq && found.is_none() {
            found = Some(s);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 6238 Appendix B, SHA1 seed "12345678901234567890", 8 digits.
    const SEED: &[u8] = b"12345678901234567890";

    #[test]
    fn rfc6238_sha1_vectors() {
        for (t, expect) in [
            (59i64, 94287082u32),
            (1111111109, 7081804),
            (1111111111, 14050471),
            (1234567890, 89005924),
            (2000000000, 69279037),
        ] {
            assert_eq!(hotp(SEED, step_at(t) as u64, 8), expect, "t={t}");
        }
    }

    #[test]
    fn base32_roundtrip_of_rfc_seed() {
        // base32("12345678901234567890")
        assert_eq!(base32_decode("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ").unwrap(), SEED);
        assert_eq!(base32_decode("gezd gnbv gy3t qojq gezd gnbv gy3t qojq====").unwrap(), SEED);
        assert!(base32_decode("not*base32").is_none());
    }

    #[test]
    fn window_of_plus_minus_one_step() {
        let t = 1_796_900_000;
        let prev = format!("{:06}", hotp(SEED, (step_at(t) - 1) as u64, 6));
        let next = format!("{:06}", hotp(SEED, (step_at(t) + 1) as u64, 6));
        let far = format!("{:06}", hotp(SEED, (step_at(t) + 2) as u64, 6));
        assert_eq!(match_step(SEED, &code_at(SEED, t), t), Some(step_at(t)));
        assert_eq!(match_step(SEED, &prev, t), Some(step_at(t) - 1));
        assert_eq!(match_step(SEED, &next, t), Some(step_at(t) + 1));
        assert_eq!(match_step(SEED, &far, t), None);
        assert_eq!(match_step(SEED, "12345", t), None);
        assert_eq!(match_step(SEED, "12a456", t), None);
    }
}
