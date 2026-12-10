//! Offline RFC 8032 Ed25519 signature verification for domain packages.
//!
//! Uses `sha2::Sha512` (already in the dependency tree) with constant-width radix-2^51
//! field arithmetic over GF(2^255 - 19) and extended twisted Edwards coordinates.
//! Signatures cover a canonical sorted manifest digest of every ZIP entry except
//! `domain.sig.json`, making verification immune to ZIP timestamp/compression metadata
//! while detecting any single-byte file tamper, addition, or removal.
use super::*;
use base64::Engine as _;
use sha2::Sha512;

pub const SIGNATURE_FILE: &str = "domain.sig.json";
pub const SIGNING_DOMAIN: &[u8] = b"devdesk-domain-package-v3\n";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageSignature {
    pub algorithm: String,
    pub key_id: String,
    pub publisher: String,
    pub public_key: String,
    pub payload_digest: String,
    pub signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrustedKey {
    pub key_id: String,
    pub publisher: String,
    pub public_key: String,
    pub added_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignatureReport {
    /// `"trusted"` | `"self_signed"` | `"unsigned"`
    pub status: String,
    pub payload_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_at: Option<String>,
}

/// Canonical SHA-256 digest of all non-signature entries sorted by path.
pub fn canonical_payload_digest(files: &BTreeMap<String, Vec<u8>>) -> String {
    let mut hasher = Sha256::new();
    for (path, bytes) in files {
        if path == SIGNATURE_FILE {
            continue;
        }
        let file_hash = hex::encode(Sha256::digest(bytes));
        hasher.update(path.as_bytes());
        hasher.update(b"\0");
        hasher.update(bytes.len().to_string().as_bytes());
        hasher.update(b"\0");
        hasher.update(file_hash.as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

/// Validates a base64-encoded 32-byte Ed25519 public key and returns its decoded bytes.
pub fn decode_public_key(public_key_b64: &str) -> Result<[u8; 32]> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(public_key_b64.trim())
        .map_err(|_| err("invalid_params", "Ed25519 公钥必须是合法 Base64"))?;
    require(raw.len() == 32, "Ed25519 公钥长度必须为 32 字节")?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&raw);
    if decompress_point(&out).is_none() {
        return Err(err("invalid_params", "Ed25519 公钥不是合法曲线点"));
    }
    Ok(out)
}

/// Verifies `domain.sig.json` if present against `files` and `trusted_keys`.
/// Any malformed or cryptographically invalid signature is unconditionally rejected.
pub fn verify_package_signature(
    files: &BTreeMap<String, Vec<u8>>,
    trusted_keys: &[TrustedKey],
) -> Result<SignatureReport> {
    let computed_digest = canonical_payload_digest(files);
    let Some(sig_bytes) = files.get(SIGNATURE_FILE) else {
        return Ok(SignatureReport {
            status: "unsigned".into(),
            payload_digest: computed_digest,
            key_id: None,
            publisher: None,
            public_key: None,
            signed_at: None,
        });
    };
    let sig: PackageSignature = serde_json::from_slice(sig_bytes).map_err(|e| {
        err(
            "domain_signature_invalid",
            format!("领域包签名文件格式无效：{e}"),
        )
    })?;
    if sig.algorithm != "ed25519" {
        return Err(err(
            "domain_signature_invalid",
            format!("不支持的领域包签名算法：{}", sig.algorithm),
        ));
    }
    if sig.payload_digest != computed_digest {
        return Err(err(
            "domain_signature_invalid",
            "领域包内容摘要与签名声明不符（包内容可能被篡改）",
        ));
    }
    let pk_raw = base64::engine::general_purpose::STANDARD
        .decode(sig.public_key.trim())
        .map_err(|_| err("domain_signature_invalid", "签名公钥 Base64 无效"))?;
    let sig_raw = base64::engine::general_purpose::STANDARD
        .decode(sig.signature.trim())
        .map_err(|_| err("domain_signature_invalid", "签名字节 Base64 无效"))?;
    if pk_raw.len() != 32 || sig_raw.len() != 64 {
        return Err(err(
            "domain_signature_invalid",
            "Ed25519 公钥或签名长度无效",
        ));
    }
    let mut pk = [0u8; 32];
    pk.copy_from_slice(&pk_raw);
    let mut signature = [0u8; 64];
    signature.copy_from_slice(&sig_raw);

    let mut message = Vec::with_capacity(SIGNING_DOMAIN.len() + computed_digest.len());
    message.extend_from_slice(SIGNING_DOMAIN);
    message.extend_from_slice(computed_digest.as_bytes());
    if !ed25519_verify(&pk, &message, &signature) {
        return Err(err(
            "domain_signature_invalid",
            "Ed25519 签名校验失败，拒绝加载该领域包",
        ));
    }
    let trusted_match = trusted_keys
        .iter()
        .find(|k| k.public_key.trim() == sig.public_key.trim());
    let (status, publisher, key_id) = match trusted_match {
        Some(trusted) => (
            "trusted".to_owned(),
            trusted.publisher.clone(),
            trusted.key_id.clone(),
        ),
        None => (
            "self_signed".to_owned(),
            sig.publisher.clone(),
            sig.key_id.clone(),
        ),
    };
    Ok(SignatureReport {
        status,
        payload_digest: computed_digest,
        key_id: Some(key_id),
        publisher: Some(publisher),
        public_key: Some(sig.public_key),
        signed_at: sig.signed_at,
    })
}

/// Pure-Rust RFC 8032 Ed25519 verification: verifies `sig` over `message` under `public_key`.
pub fn ed25519_verify(public_key: &[u8; 32], message: &[u8], sig: &[u8; 64]) -> bool {
    let Some(a_point) = decompress_point(public_key) else {
        return false;
    };
    let mut r_bytes = [0u8; 32];
    r_bytes.copy_from_slice(&sig[..32]);
    let Some(r_point) = decompress_point(&r_bytes) else {
        return false;
    };
    let mut s_bytes = [0u8; 32];
    s_bytes.copy_from_slice(&sig[32..]);
    if !scalar_is_canonical(&s_bytes) {
        return false;
    }

    let mut h = Sha512::new();
    h.update(r_bytes);
    h.update(public_key);
    h.update(message);
    let digest: [u8; 64] = h.finalize().into();
    let k = scalar_reduce_512(&digest);

    // Check [8](S*B) == [8](R + k*A) (cofactored RFC 8032 verification).
    let sb = scalar_mul(&BASE_POINT, &s_bytes);
    let ka = scalar_mul(&a_point, &k);
    let rhs = point_add(&r_point, &ka);
    let lhs8 = point_mul_by_8(&sb);
    let rhs8 = point_mul_by_8(&rhs);
    point_eq(&lhs8, &rhs8)
}

// ============================================================================
// Field arithmetic mod p = 2^255 - 19 using 5 x 51-bit limbs
// ============================================================================

#[derive(Clone, Copy)]
struct Fe([u64; 5]);

const MASK51: u64 = (1u64 << 51) - 1;

impl Fe {
    const ZERO: Fe = Fe([0, 0, 0, 0, 0]);
    const ONE: Fe = Fe([1, 0, 0, 0, 0]);

    fn from_bytes_canonical(bytes: &[u8; 32]) -> Option<Fe> {
        // Clear top bit (sign bit of x in RFC 8032 point encoding) before checking < p.
        let mut b = *bytes;
        b[31] &= 0x7f;
        // p = 2^255 - 19: little-endian bytes are [0xed, 0xff, ..., 0xff, 0x7f]
        let mut p = [0xffu8; 32];
        p[0] = 0xed;
        p[31] = 0x7f;
        // Reject non-canonical y >= p.
        for i in (0..32).rev() {
            if b[i] < p[i] {
                break;
            }
            if b[i] > p[i] {
                return None;
            }
            if i == 0 {
                return None; // y == p
            }
        }
        Some(Self::from_bytes_raw(&b))
    }

    fn from_bytes_raw(b: &[u8; 32]) -> Fe {
        let load8 = |i: usize| -> u64 {
            u64::from_le_bytes([
                b[i],
                b[i + 1],
                b[i + 2],
                b[i + 3],
                b[i + 4],
                b[i + 5],
                b[i + 6],
                b[i + 7],
            ])
        };
        let l0 = load8(0) & MASK51;
        let l1 = (load8(6) >> 3) & MASK51;
        let l2 = (load8(12) >> 6) & MASK51;
        let l3 = (load8(19) >> 1) & MASK51;
        let l4 = (load8(24) >> 12) & MASK51;
        Fe([l0, l1, l2, l3, l4])
    }

    fn to_bytes(self) -> [u8; 32] {
        let mut h = self.0;
        // Reduce carries twice.
        for _ in 0..2 {
            let c0 = h[0] >> 51;
            h[0] &= MASK51;
            h[1] += c0;
            let c1 = h[1] >> 51;
            h[1] &= MASK51;
            h[2] += c1;
            let c2 = h[2] >> 51;
            h[2] &= MASK51;
            h[3] += c2;
            let c3 = h[3] >> 51;
            h[3] &= MASK51;
            h[4] += c3;
            let c4 = h[4] >> 51;
            h[4] &= MASK51;
            h[0] += c4 * 19;
        }
        // Conditional subtraction of p = 2^255 - 19.
        let mut q = (h[0] + 19) >> 51;
        q = (h[1] + q) >> 51;
        q = (h[2] + q) >> 51;
        q = (h[3] + q) >> 51;
        q = (h[4] + q) >> 51;
        h[0] += 19 * q;
        let c0 = h[0] >> 51;
        h[0] &= MASK51;
        h[1] += c0;
        let c1 = h[1] >> 51;
        h[1] &= MASK51;
        h[2] += c1;
        let c2 = h[2] >> 51;
        h[2] &= MASK51;
        h[3] += c2;
        let c3 = h[3] >> 51;
        h[3] &= MASK51;
        h[4] = (h[4] + c3) & MASK51;

        let mut out = [0u8; 32];
        // Pack 5 x 51-bit limbs = 255 bits into 32 LE bytes.
        let mut bit = 0usize;
        for &limb in &h {
            for b in 0..51 {
                if (limb >> b) & 1 == 1 {
                    out[bit / 8] |= 1u8 << (bit % 8);
                }
                bit += 1;
            }
        }
        out
    }

    fn add(self, rhs: Fe) -> Fe {
        Fe([
            self.0[0] + rhs.0[0],
            self.0[1] + rhs.0[1],
            self.0[2] + rhs.0[2],
            self.0[3] + rhs.0[3],
            self.0[4] + rhs.0[4],
        ])
    }

    fn sub(self, rhs: Fe) -> Fe {
        // Add 2*p = [2*(2^51 - 19), 2*(2^51 - 1), ...] to keep all limbs non-negative.
        const P2_0: u64 = 0xfffffffffffda;
        const P2_N: u64 = 0xffffffffffffe;
        let a = [
            (self.0[0] + P2_0) - rhs.0[0],
            (self.0[1] + P2_N) - rhs.0[1],
            (self.0[2] + P2_N) - rhs.0[2],
            (self.0[3] + P2_N) - rhs.0[3],
            (self.0[4] + P2_N) - rhs.0[4],
        ];
        Self::reduce_limbs(a)
    }

    fn neg(self) -> Fe {
        Fe::ZERO.sub(self)
    }

    fn reduce_limbs(mut h: [u64; 5]) -> Fe {
        let c0 = h[0] >> 51;
        h[0] &= MASK51;
        h[1] += c0;
        let c1 = h[1] >> 51;
        h[1] &= MASK51;
        h[2] += c1;
        let c2 = h[2] >> 51;
        h[2] &= MASK51;
        h[3] += c2;
        let c3 = h[3] >> 51;
        h[3] &= MASK51;
        h[4] += c3;
        let c4 = h[4] >> 51;
        h[4] &= MASK51;
        h[0] += c4 * 19;
        let c0 = h[0] >> 51;
        h[0] &= MASK51;
        h[1] += c0;
        Fe(h)
    }

    fn mul(self, rhs: Fe) -> Fe {
        let a = self.0;
        let b = rhs.0;
        let b1_19 = (b[1] as u128) * 19;
        let b2_19 = (b[2] as u128) * 19;
        let b3_19 = (b[3] as u128) * 19;
        let b4_19 = (b[4] as u128) * 19;

        let t0 = (a[0] as u128) * (b[0] as u128)
            + (a[1] as u128) * b4_19
            + (a[2] as u128) * b3_19
            + (a[3] as u128) * b2_19
            + (a[4] as u128) * b1_19;
        let t1 = (a[0] as u128) * (b[1] as u128)
            + (a[1] as u128) * (b[0] as u128)
            + (a[2] as u128) * b4_19
            + (a[3] as u128) * b3_19
            + (a[4] as u128) * b2_19;
        let t2 = (a[0] as u128) * (b[2] as u128)
            + (a[1] as u128) * (b[1] as u128)
            + (a[2] as u128) * (b[0] as u128)
            + (a[3] as u128) * b4_19
            + (a[4] as u128) * b3_19;
        let t3 = (a[0] as u128) * (b[3] as u128)
            + (a[1] as u128) * (b[2] as u128)
            + (a[2] as u128) * (b[1] as u128)
            + (a[3] as u128) * (b[0] as u128)
            + (a[4] as u128) * b4_19;
        let t4 = (a[0] as u128) * (b[4] as u128)
            + (a[1] as u128) * (b[3] as u128)
            + (a[2] as u128) * (b[2] as u128)
            + (a[3] as u128) * (b[1] as u128)
            + (a[4] as u128) * (b[0] as u128);

        let m = MASK51 as u128;
        let mut r0 = t0 & m;
        let mut r1 = t1 + (t0 >> 51);
        let r2 = t2 + (r1 >> 51);
        r1 &= m;
        let r3 = t3 + (r2 >> 51);
        let r2 = r2 & m;
        let r4 = t4 + (r3 >> 51);
        let r3 = r3 & m;
        r0 += (r4 >> 51) * 19;
        let r4 = r4 & m;
        let r1 = r1 + (r0 >> 51);
        let r0 = r0 & m;
        Fe([r0 as u64, r1 as u64, r2 as u64, r3 as u64, r4 as u64])
    }

    fn sq(self) -> Fe {
        self.mul(self)
    }

    fn pow_p58(self) -> Fe {
        // Compute self^((p - 5) / 8) = self^(2^252 - 3).
        let t0 = self.sq();
        let t1 = t0.sq().sq();
        let t2 = self.mul(t1);
        let t3 = t0.mul(t2);
        let t4 = t3.sq();
        let t5 = t2.mul(t4);
        let mut t = t5;
        for _ in 0..5 {
            t = t.sq();
        }
        let t6 = t.mul(t5);
        t = t6;
        for _ in 0..10 {
            t = t.sq();
        }
        let t7 = t.mul(t6);
        t = t7;
        for _ in 0..20 {
            t = t.sq();
        }
        let t8 = t.mul(t7);
        t = t8;
        for _ in 0..10 {
            t = t.sq();
        }
        let t9 = t.mul(t6);
        t = t9;
        for _ in 0..50 {
            t = t.sq();
        }
        let t10 = t.mul(t9);
        t = t10;
        for _ in 0..100 {
            t = t.sq();
        }
        let t11 = t.mul(t10);
        t = t11;
        for _ in 0..50 {
            t = t.sq();
        }
        let t12 = t.mul(t9);
        t = t12.sq().sq();
        t.mul(self)
    }

    fn eq_mod_p(self, rhs: Fe) -> bool {
        self.to_bytes() == rhs.to_bytes()
    }
}

// d = -121665 / 121666 mod p
const EDWARDS_D: Fe = Fe([
    0x34dca135978a3,
    0x1a8283b156ebd,
    0x5e7a26001c029,
    0x739c663a03cbb,
    0x52036cee2b6ff,
]);

// 2 * d mod p
const EDWARDS_2D: Fe = Fe([
    0x69b9426b2f159,
    0x35050762add7a,
    0x3cf44c0038052,
    0x6738cc7407977,
    0x2406d9dc56dff,
]);

// sqrt(-1) = 2^((p - 1) / 4) mod p
const SQRT_M1: Fe = Fe([
    0x61b274a0ea0b0,
    0x0d5a5fc8f189d,
    0x7ef5e9cbd0c60,
    0x78595a6804c9e,
    0x2b8324804fc1d,
]);

// ============================================================================
// Extended Twisted Edwards Points (X : Y : Z : T)
// ============================================================================

#[derive(Clone, Copy)]
struct Point {
    x: Fe,
    y: Fe,
    z: Fe,
    t: Fe,
}

const IDENTITY: Point = Point {
    x: Fe::ZERO,
    y: Fe::ONE,
    z: Fe::ONE,
    t: Fe::ZERO,
};

// RFC 8032 Base point B (x_B, 4/5 mod p, 1, x_B * y_B)
const BASE_POINT: Point = Point {
    x: Fe([
        0x62d608f25d51a,
        0x412a4b4f6592a,
        0x75b7171a4b31d,
        0x1ff60527118fe,
        0x216936d3cd6e5,
    ]),
    y: Fe([
        0x6666666666658,
        0x4cccccccccccc,
        0x1999999999999,
        0x3333333333333,
        0x6666666666666,
    ]),
    z: Fe::ONE,
    t: Fe([
        0x68ab3a5b7dda3,
        0x00eea2a5eadbb,
        0x2af8df483c27e,
        0x332b375274732,
        0x67875f0fd78b7,
    ]),
};

fn decompress_point(bytes: &[u8; 32]) -> Option<Point> {
    let sign = (bytes[31] >> 7) & 1;
    let y = Fe::from_bytes_canonical(bytes)?;
    let y2 = y.sq();
    let u = y2.sub(Fe::ONE);
    let v = EDWARDS_D.mul(y2).add(Fe::ONE);
    let v3 = v.sq().mul(v);
    let v7 = v3.sq().mul(v);
    let mut x = u.mul(v3).mul(u.mul(v7).pow_p58());
    let check = v.mul(x.sq());
    if !check.eq_mod_p(u) {
        if check.eq_mod_p(u.neg()) {
            x = x.mul(SQRT_M1);
        } else {
            return None;
        }
    }
    let x_bytes = x.to_bytes();
    if x_bytes == [0u8; 32] && sign == 1 {
        return None;
    }
    if (x_bytes[0] & 1) != sign {
        x = x.neg();
    }
    Some(Point {
        x,
        y,
        z: Fe::ONE,
        t: x.mul(y),
    })
}

fn point_add(p: &Point, q: &Point) -> Point {
    // Unified extended twisted Edwards addition (a = -1), complete for all points.
    let a = p.y.sub(p.x).mul(q.y.sub(q.x));
    let b = p.y.add(p.x).mul(q.y.add(q.x));
    let c = p.t.mul(EDWARDS_2D).mul(q.t);
    let d = p.z.mul(q.z);
    let d = d.add(d);
    let e = b.sub(a);
    let f = d.sub(c);
    let g = d.add(c);
    let h = b.add(a);
    Point {
        x: e.mul(f),
        y: g.mul(h),
        z: f.mul(g),
        t: e.mul(h),
    }
}

fn point_double(p: &Point) -> Point {
    point_add(p, p)
}

fn point_mul_by_8(p: &Point) -> Point {
    let p2 = point_double(p);
    let p4 = point_double(&p2);
    point_double(&p4)
}

fn scalar_mul(base: &Point, scalar: &[u8; 32]) -> Point {
    let mut acc = IDENTITY;
    let mut addend = *base;
    for byte in scalar {
        for bit in 0..8 {
            if (byte >> bit) & 1 == 1 {
                acc = point_add(&acc, &addend);
            }
            addend = point_double(&addend);
        }
    }
    acc
}

fn point_eq(p: &Point, q: &Point) -> bool {
    p.x.mul(q.z).eq_mod_p(q.x.mul(p.z)) && p.y.mul(q.z).eq_mod_p(q.y.mul(p.z))
}

// ============================================================================
// Scalar arithmetic mod L = 2^252 + 27742317777372353535851937790883648493
// ============================================================================

const GROUP_ORDER_L: [u8; 32] = [
    0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10,
];

fn scalar_is_canonical(s: &[u8; 32]) -> bool {
    for i in (0..32).rev() {
        if s[i] < GROUP_ORDER_L[i] {
            return true;
        }
        if s[i] > GROUP_ORDER_L[i] {
            return false;
        }
    }
    false // s == L is not canonical
}

/// Reduces a 512-bit little-endian integer modulo L via bit-by-bit shift-subtract (exact & simple).
fn scalar_reduce_512(input: &[u8; 64]) -> [u8; 32] {
    let mut rem = [0u16; 33]; // 33 bytes to hold carry during shift
    for byte_idx in (0..64).rev() {
        for bit_idx in (0..8).rev() {
            // rem = rem * 2 + bit
            let mut carry = ((input[byte_idx] >> bit_idx) & 1) as u16;
            for limb in &mut rem {
                let v = (*limb << 1) | carry;
                *limb = v & 0xff;
                carry = v >> 8;
            }
            // If rem >= L, rem -= L
            let ge = if rem[32] > 0 {
                true
            } else {
                let mut cmp = true;
                for i in (0..32).rev() {
                    if rem[i] < GROUP_ORDER_L[i] as u16 {
                        cmp = false;
                        break;
                    }
                    if rem[i] > GROUP_ORDER_L[i] as u16 {
                        break;
                    }
                }
                cmp
            };
            if ge {
                let mut borrow = 0i32;
                for i in 0..32 {
                    let diff = rem[i] as i32 - GROUP_ORDER_L[i] as i32 - borrow;
                    if diff < 0 {
                        rem[i] = (diff + 256) as u16;
                        borrow = 1;
                    } else {
                        rem[i] = diff as u16;
                        borrow = 0;
                    }
                }
                rem[32] = (rem[32] as i32 - borrow) as u16;
            }
        }
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = rem[i] as u8;
    }
    out
}

mod hex {
    pub fn encode(bytes: impl AsRef<[u8]>) -> String {
        let mut out = String::with_capacity(bytes.as_ref().len() * 2);
        for b in bytes.as_ref() {
            out.push_str(&format!("{b:02x}"));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_hex<const N: usize>(s: &str) -> [u8; N] {
        assert_eq!(s.len(), N * 2);
        let mut out = [0u8; N];
        for i in 0..N {
            out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    }

    #[test]
    fn rfc8032_official_test_vectors_1_2_3_pass_and_reject_tamper() {
        // RFC 8032 Section 7.1 TEST 1 (empty message)
        let pk1 =
            decode_hex::<32>("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
        let sig1 = decode_hex::<64>(
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155\
             5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        );
        assert!(ed25519_verify(&pk1, b"", &sig1));
        assert!(!ed25519_verify(&pk1, b"x", &sig1));
        let mut bad_sig1 = sig1;
        bad_sig1[0] ^= 0x01;
        assert!(!ed25519_verify(&pk1, b"", &bad_sig1));

        // RFC 8032 Section 7.1 TEST 2 (1-byte message 0x72)
        let pk2 =
            decode_hex::<32>("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c");
        let sig2 = decode_hex::<64>(
            "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da\
             085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
        );
        assert!(ed25519_verify(&pk2, &[0x72], &sig2));
        assert!(!ed25519_verify(&pk2, &[0x73], &sig2));

        // RFC 8032 Section 7.1 TEST 3 (2-byte message 0xaf82)
        let pk3 =
            decode_hex::<32>("fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025");
        let sig3 = decode_hex::<64>(
            "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac\
             18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
        );
        assert!(ed25519_verify(&pk3, &[0xaf, 0x82], &sig3));
        assert!(!ed25519_verify(&pk3, &[0xaf, 0x83], &sig3));
    }

    #[test]
    fn base_point_decompresses_and_matches_constant() {
        let mut y_bytes = Fe([
            0x6666666666658,
            0x4cccccccccccc,
            0x1999999999999,
            0x3333333333333,
            0x6666666666666,
        ])
        .to_bytes();
        // RFC 8032: x_B is even (sign bit 0).
        y_bytes[31] &= 0x7f;
        let decompressed = decompress_point(&y_bytes).unwrap();
        assert!(point_eq(&decompressed, &BASE_POINT));
    }
}
