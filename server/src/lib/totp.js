'use strict';
// RFC 6238 TOTP (HMAC-SHA1, 6 digits, 30 s). Same rules as agent/src/core/totp.rs.

const crypto = require('crypto');

const ALPHA = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
const PERIOD = 30;

function base32Encode(buf) {
  let bits = 0, value = 0, out = '';
  for (const b of buf) {
    value = (value << 8) | b; bits += 8;
    while (bits >= 5) { out += ALPHA[(value >>> (bits - 5)) & 31]; bits -= 5; }
  }
  if (bits > 0) out += ALPHA[(value << (5 - bits)) & 31];
  return out;
}

function base32Decode(str) {
  const s = String(str).toUpperCase().replace(/[\s=]/g, '');
  let bits = 0, value = 0; const out = [];
  for (const c of s) {
    const v = ALPHA.indexOf(c);
    if (v < 0) return null;
    value = (value << 5) | v; bits += 5;
    if (bits >= 8) { out.push((value >>> (bits - 8)) & 255); bits -= 8; }
  }
  return out.length ? Buffer.from(out) : null;
}

function hotp(key, counter, digits = 6) {
  const msg = Buffer.alloc(8);
  msg.writeBigUInt64BE(BigInt(counter));
  const h = crypto.createHmac('sha1', key).update(msg).digest();
  const o = h[19] & 0x0f;
  const bin = ((h[o] & 0x7f) << 24) | (h[o + 1] << 16) | (h[o + 2] << 8) | h[o + 3];
  return String(bin % 10 ** digits).padStart(digits, '0');
}

const stepAt = (unixSec) => Math.floor(unixSec / PERIOD);

function codeAt(secretB32, unixSec) {
  return hotp(base32Decode(secretB32), stepAt(unixSec));
}

// Returns the matching step (current ±1) or null. Constant work per step.
function matchStep(secretB32, code, unixSec) {
  if (!/^\d{6}$/.test(String(code))) return null;
  const key = base32Decode(secretB32);
  if (!key) return null;
  const cur = stepAt(unixSec);
  let found = null;
  for (const s of [cur - 1, cur, cur + 1]) {
    const ok = crypto.timingSafeEqual(Buffer.from(hotp(key, s)), Buffer.from(String(code)));
    if (ok && found === null) found = s;
  }
  return found;
}

function newSecret() {
  return base32Encode(crypto.randomBytes(20));
}

function otpauthUri(secretB32, label = 'parent', issuer = 'PC Parent Control') {
  return `otpauth://totp/${encodeURIComponent(issuer)}:${encodeURIComponent(label)}` +
    `?secret=${secretB32}&issuer=${encodeURIComponent(issuer)}&algorithm=SHA1&digits=6&period=30`;
}

module.exports = { base32Encode, base32Decode, hotp, stepAt, codeAt, matchStep, newSecret, otpauthUri, PERIOD };
