//! Pure-Rust, `#![no_std]`, `#![forbid(unsafe_code)]`, zero-FFI RFC 8032 Ed25519
//! signing and verification over Twisted Edwards Curve25519 ($-x^2 + y^2 = 1 + d x^2 y^2$).
//!
//! Uses 5x51-bit radix field arithmetic over $p = 2^{255} - 19$ and 256-bit scalar
//! reduction modulo $L = 2^{252} + 27742317777372353535851937790883648493$.

use crate::sha512::PureSha512;

/// Field element modulo $p = 2^{255} - 19$ in radix $2^{51}$ (5 limbs).
#[derive(Clone, Copy)]
struct Fe([u64; 5]);

const MASK51: u64 = (1u64 << 51) - 1;

impl Fe {
    const ZERO: Self = Self([0, 0, 0, 0, 0]);
    const ONE: Self = Self([1, 0, 0, 0, 0]);

    /// Curve constant $d = -121665 / 121666 mod p$
    const D: Self = Self([
        0x00034dca135978a3,
        0x0001a8283b156ebd,
        0x0005e7a26001c029,
        0x000739c663a03cbb,
        0x00052036cee2b6ff,
    ]);

    /// $2d mod p$
    const D2: Self = Self([
        0x00069b9426b2f159,
        0x00035050762add7a,
        0x0003cf44c0038052,
        0x0006738cc7407977,
        0x0002406d9dc56dff,
    ]);

    /// $\sqrt{-1} = 2^{(p-1)/4} mod p$
    const SQRT_M1: Self = Self([
        0x00061b274a0ea0b0,
        0x0000d5a5fc8f189d,
        0x0007ef5e9cbd0c60,
        0x00078595a6804c9e,
        0x0002b8324804fc1d,
    ]);

    fn from_bytes(s: &[u8; 32]) -> Self {
        let load8 = |off: usize| -> u64 {
            u64::from_le_bytes([
                s[off],
                s[off + 1],
                s[off + 2],
                s[off + 3],
                s[off + 4],
                s[off + 5],
                s[off + 6],
                s[off + 7],
            ])
        };
        let t0 = load8(0);
        let t1 = load8(6) >> 3;
        let t2 = load8(12) >> 6;
        let t3 = load8(19) >> 1;
        let t4 = load8(24) >> 12;

        Self([
            t0 & MASK51,
            t1 & MASK51,
            t2 & MASK51,
            t3 & MASK51,
            t4 & MASK51,
        ])
    }

    fn to_bytes(self) -> [u8; 32] {
        let mut h = self.0;
        // Carry chain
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

        // Canonical reduction mod 2^255 - 19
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
        out[0..8].copy_from_slice(&(h[0] | (h[1] << 51)).to_le_bytes());
        out[8..16].copy_from_slice(&((h[1] >> 13) | (h[2] << 38)).to_le_bytes());
        out[16..24].copy_from_slice(&((h[2] >> 26) | (h[3] << 25)).to_le_bytes());
        out[24..32].copy_from_slice(&((h[3] >> 39) | (h[4] << 12)).to_le_bytes());
        out
    }

    fn add(self, rhs: Self) -> Self {
        Self([
            self.0[0] + rhs.0[0],
            self.0[1] + rhs.0[1],
            self.0[2] + rhs.0[2],
            self.0[3] + rhs.0[3],
            self.0[4] + rhs.0[4],
        ])
    }

    fn reduce_weak(self) -> Self {
        let mut h = self.0;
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
        Self(h)
    }

    fn sub(self, rhs: Self) -> Self {
        let a = self.reduce_weak();
        let b = rhs.reduce_weak();
        const P4_0: u64 = (4 << 51) - 76;
        const P4_1234: u64 = (4 << 51) - 4;
        Self([
            (a.0[0] + P4_0) - b.0[0],
            (a.0[1] + P4_1234) - b.0[1],
            (a.0[2] + P4_1234) - b.0[2],
            (a.0[3] + P4_1234) - b.0[3],
            (a.0[4] + P4_1234) - b.0[4],
        ])
        .reduce_weak()
    }

    fn neg(self) -> Self {
        Self::ZERO.sub(self)
    }

    fn mul(self, rhs: Self) -> Self {
        let a0 = self.0[0] as u128;
        let a1 = self.0[1] as u128;
        let a2 = self.0[2] as u128;
        let a3 = self.0[3] as u128;
        let a4 = self.0[4] as u128;

        let b0 = rhs.0[0] as u128;
        let b1 = rhs.0[1] as u128;
        let b2 = rhs.0[2] as u128;
        let b3 = rhs.0[3] as u128;
        let b4 = rhs.0[4] as u128;

        let b1_19 = b1 * 19;
        let b2_19 = b2 * 19;
        let b3_19 = b3 * 19;
        let b4_19 = b4 * 19;

        let mut r0 = a0 * b0 + a1 * b4_19 + a2 * b3_19 + a3 * b2_19 + a4 * b1_19;
        let mut r1 = a0 * b1 + a1 * b0 + a2 * b4_19 + a3 * b3_19 + a4 * b2_19;
        let mut r2 = a0 * b2 + a1 * b1 + a2 * b0 + a3 * b4_19 + a4 * b3_19;
        let mut r3 = a0 * b3 + a1 * b2 + a2 * b1 + a3 * b0 + a4 * b4_19;
        let mut r4 = a0 * b4 + a1 * b3 + a2 * b2 + a3 * b1 + a4 * b0;

        let c0 = r0 >> 51;
        r0 &= MASK51 as u128;
        r1 += c0;
        let c1 = r1 >> 51;
        r1 &= MASK51 as u128;
        r2 += c1;
        let c2 = r2 >> 51;
        r2 &= MASK51 as u128;
        r3 += c2;
        let c3 = r3 >> 51;
        r3 &= MASK51 as u128;
        r4 += c3;
        let c4 = r4 >> 51;
        r4 &= MASK51 as u128;
        r0 += c4 * 19;
        let c0_2 = r0 >> 51;
        r0 &= MASK51 as u128;
        r1 += c0_2;

        Self([r0 as u64, r1 as u64, r2 as u64, r3 as u64, r4 as u64])
    }

    fn sq(self) -> Self {
        self.mul(self)
    }

    /// Compute $z^{(p-5)/8} = z^{2^{252}-3}$ for square root / inversion.
    fn pow22523(self) -> Self {
        let mut t0 = self.sq();
        let mut t1 = t0.sq().sq();
        t1 = self.mul(t1);
        t0 = t0.mul(t1);
        t0 = t0.sq();
        t0 = t1.mul(t0);
        t1 = t0.sq();
        for _ in 1..5 {
            t1 = t1.sq();
        }
        t0 = t1.mul(t0);
        t1 = t0.sq();
        for _ in 1..10 {
            t1 = t1.sq();
        }
        t1 = t1.mul(t0);
        let mut t2 = t1.sq();
        for _ in 1..20 {
            t2 = t2.sq();
        }
        t1 = t2.mul(t1);
        t1 = t1.sq();
        for _ in 1..10 {
            t1 = t1.sq();
        }
        t0 = t1.mul(t0);
        t1 = t0.sq();
        for _ in 1..50 {
            t1 = t1.sq();
        }
        t1 = t1.mul(t0);
        t2 = t1.sq();
        for _ in 1..100 {
            t2 = t2.sq();
        }
        t1 = t2.mul(t1);
        t1 = t1.sq();
        for _ in 1..50 {
            t1 = t1.sq();
        }
        t0 = t1.mul(t0);
        t0 = t0.sq().sq();
        t0.mul(self)
    }

    /// Modular inverse $z^{p-2} mod p$.
    fn invert(self) -> Self {
        let t0 = self.sq();
        let mut t1 = t0.sq().sq();
        t1 = self.mul(t1);
        let t2 = t0.mul(t1);
        let t3 = t2.sq().mul(t1);
        let mut t4 = t3.sq();
        for _ in 1..5 {
            t4 = t4.sq();
        }
        let t5 = t4.mul(t3);
        let mut t6 = t5.sq();
        for _ in 1..10 {
            t6 = t6.sq();
        }
        let t7 = t6.mul(t5);
        let mut t8 = t7.sq();
        for _ in 1..20 {
            t8 = t8.sq();
        }
        let t9 = t8.mul(t7);
        let mut t10 = t9.sq();
        for _ in 1..10 {
            t10 = t10.sq();
        }
        let t11 = t10.mul(t5);
        let mut t12 = t11.sq();
        for _ in 1..50 {
            t12 = t12.sq();
        }
        let t13 = t12.mul(t11);
        let mut t14 = t13.sq();
        for _ in 1..100 {
            t14 = t14.sq();
        }
        let t15 = t14.mul(t13);
        let mut t16 = t15.sq();
        for _ in 1..50 {
            t16 = t16.sq();
        }
        let t17 = t16.mul(t11);
        let mut t18 = t17.sq();
        for _ in 1..5 {
            t18 = t18.sq();
        }
        t18.mul(t2)
    }

    fn is_negative(self) -> u8 {
        self.to_bytes()[0] & 1
    }

    fn ct_eq(self, other: Self) -> bool {
        let a = self.to_bytes();
        let b = other.to_bytes();
        let mut diff = 0u8;
        for i in 0..32 {
            diff |= a[i] ^ b[i];
        }
        diff == 0
    }
}

/// Extended Twisted Edwards coordinates $(X : Y : Z : T)$ with $x = X/Z, y = Y/Z, xy = T/Z$.
#[derive(Clone, Copy)]
struct ExtPoint {
    x: Fe,
    y: Fe,
    z: Fe,
    t: Fe,
}

impl ExtPoint {
    const IDENTITY: Self = Self {
        x: Fe::ZERO,
        y: Fe::ONE,
        z: Fe::ONE,
        t: Fe::ZERO,
    };

    /// RFC 8032 Ed25519 base point $B$.
    fn basepoint() -> Self {
        // y = 4/5 mod p
        let mut y_bytes = [0u8; 32];
        y_bytes[0] = 4;
        let four = Fe::from_bytes(&y_bytes);
        y_bytes[0] = 5;
        let five = Fe::from_bytes(&y_bytes);
        let y = four.mul(five.invert());
        let mut enc = y.to_bytes();
        // x is positive (even)
        enc[31] &= 0x7f;
        Self::from_bytes(&enc).expect("canonical Ed25519 basepoint must decompress")
    }

    fn from_bytes(bytes: &[u8; 32]) -> Option<Self> {
        let sign = (bytes[31] >> 7) & 1;
        let mut y_bytes = *bytes;
        y_bytes[31] &= 0x7f;
        let y = Fe::from_bytes(&y_bytes);
        // Reject non-canonical y >= p
        if y.to_bytes() != y_bytes {
            return None;
        }

        let y2 = y.sq();
        let u = y2.sub(Fe::ONE);
        let v = y2.mul(Fe::D).add(Fe::ONE);
        let v3 = v.sq().mul(v);
        let v7 = v3.sq().mul(v);

        let mut x = u.mul(v3).mul(u.mul(v7).pow22523());
        let vx2 = v.mul(x.sq());
        if !vx2.ct_eq(u) {
            if vx2.ct_eq(u.neg()) {
                x = x.mul(Fe::SQRT_M1);
            } else {
                return None;
            }
        }

        if x.is_negative() == 0 && sign == 1 && x.ct_eq(Fe::ZERO) {
            return None;
        }
        if x.is_negative() != sign {
            x = x.neg();
        }

        Some(Self {
            x,
            y,
            z: Fe::ONE,
            t: x.mul(y),
        })
    }

    fn to_bytes(self) -> [u8; 32] {
        let z_inv = self.z.invert();
        let x = self.x.mul(z_inv);
        let y = self.y.mul(z_inv);
        let mut out = y.to_bytes();
        out[31] |= x.is_negative() << 7;
        out
    }

    fn double(self) -> Self {
        let a = self.x.sq();
        let b = self.y.sq();
        let c = self.z.sq().add(self.z.sq());
        let h = a.add(b);
        let e = h.sub(self.x.add(self.y).sq());
        let g = a.sub(b);
        let f = c.add(g);

        Self {
            x: e.mul(f),
            y: g.mul(h),
            z: f.mul(g),
            t: e.mul(h),
        }
    }

    fn add(self, other: Self) -> Self {
        let a = self.y.sub(self.x).mul(other.y.sub(other.x));
        let b = self.y.add(self.x).mul(other.y.add(other.x));
        let c = self.t.mul(Fe::D2).mul(other.t);
        let d = self.z.add(self.z).mul(other.z);
        let e = b.sub(a);
        let f = d.sub(c);
        let g = d.add(c);
        let h = b.add(a);

        Self {
            x: e.mul(f),
            y: g.mul(h),
            z: f.mul(g),
            t: e.mul(h),
        }
    }

    /// Scalar multiplication $[s]P$ for 256-bit little-endian scalar `s`.
    fn scalar_mul(self, s: &[u8; 32]) -> Self {
        let mut acc = Self::IDENTITY;
        for byte_idx in (0..32).rev() {
            for bit in (0..8).rev() {
                acc = acc.double();
                if ((s[byte_idx] >> bit) & 1) == 1 {
                    acc = acc.add(self);
                }
            }
        }
        acc
    }
}

/// Group order $L = 2^{252} + 27742317777372353535851937790883648493$ in little-endian bytes.
const L_BYTES: [u8; 32] = [
    0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58,
    0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10,
];

fn scalar_is_canonical(s: &[u8; 32]) -> bool {
    for i in (0..32).rev() {
        if s[i] < L_BYTES[i] {
            return true;
        }
        if s[i] > L_BYTES[i] {
            return false;
        }
    }
    false
}

/// Reduce a 512-bit little-endian integer modulo $L$.
fn scalar_reduce_512(input: &[u8; 64]) -> [u8; 32] {
    // Schoolbook Barrett / repeated subtraction using u128 limbs (base 2^32, 16 limbs)
    let mut x = [0u128; 17];
    for i in 0..16 {
        x[i] = u32::from_le_bytes([
            input[i * 4],
            input[i * 4 + 1],
            input[i * 4 + 2],
            input[i * 4 + 3],
        ]) as u128;
    }

    let mut l = [0u128; 8];
    for i in 0..8 {
        l[i] = u32::from_le_bytes([
            L_BYTES[i * 4],
            L_BYTES[i * 4 + 1],
            L_BYTES[i * 4 + 2],
            L_BYTES[i * 4 + 3],
        ]) as u128;
    }

    // Reduce from top limb down to limb 8 using 2^256 mod L = 2^256 - 16*L + ...
    // Specifically, L = 2^252 + c where c < 2^125, so 2^256 = 16*L - 16*c.
    // Even simpler: standard multi-precision division remainder mod L.
    for shift in (0..=260).rev() {
        let word_shift = shift / 32;
        let bit_shift = shift % 32;

        // Build shifted L
        let mut sl = [0u128; 17];
        for i in 0..8 {
            let val = l[i] << bit_shift;
            if i + word_shift < 17 {
                sl[i + word_shift] += val & 0xffff_ffff;
            }
            if i + word_shift + 1 < 17 {
                sl[i + word_shift + 1] += val >> 32;
            }
        }

        // Compare x >= sl
        let mut ge = true;
        for i in (0..17).rev() {
            if x[i] > sl[i] {
                ge = true;
                break;
            }
            if x[i] < sl[i] {
                ge = false;
                break;
            }
        }

        if ge {
            let mut borrow = 0i128;
            for i in 0..17 {
                let diff = (x[i] as i128) - (sl[i] as i128) - borrow;
                if diff < 0 {
                    x[i] = (diff + (1i128 << 32)) as u128;
                    borrow = 1;
                } else {
                    x[i] = diff as u128;
                    borrow = 0;
                }
            }
        }
    }

    let mut out = [0u8; 32];
    for i in 0..8 {
        out[i * 4..(i + 1) * 4].copy_from_slice(&(x[i] as u32).to_le_bytes());
    }
    out
}

/// Compute $(r + k \cdot s) mod L$ for 256-bit little-endian scalars.
fn scalar_mul_add(k: &[u8; 32], s: &[u8; 32], r: &[u8; 32]) -> [u8; 32] {
    let mut wide = [0u128; 16];
    for i in 0..8 {
        wide[i] = u32::from_le_bytes([
            r[i * 4],
            r[i * 4 + 1],
            r[i * 4 + 2],
            r[i * 4 + 3],
        ]) as u128;
    }

    for i in 0..8 {
        let ki = u32::from_le_bytes([
            k[i * 4],
            k[i * 4 + 1],
            k[i * 4 + 2],
            k[i * 4 + 3],
        ]) as u128;
        let mut carry = 0u128;
        for j in 0..8 {
            let sj = u32::from_le_bytes([
                s[j * 4],
                s[j * 4 + 1],
                s[j * 4 + 2],
                s[j * 4 + 3],
            ]) as u128;
            let prod = wide[i + j] + ki * sj + carry;
            wide[i + j] = prod & 0xffff_ffff;
            carry = prod >> 32;
        }
        wide[i + 8] += carry;
    }

    let mut bytes = [0u8; 64];
    for i in 0..16 {
        bytes[i * 4..(i + 1) * 4].copy_from_slice(&(wide[i] as u32).to_le_bytes());
    }
    scalar_reduce_512(&bytes)
}

fn expand_secret_key(seed: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let mut h = PureSha512::new();
    h.update(seed);
    let digest = h.finalize();

    let mut scalar = [0u8; 32];
    scalar.copy_from_slice(&digest[0..32]);
    scalar[0] &= 248;
    scalar[31] &= 127;
    scalar[31] |= 64;

    let mut prefix = [0u8; 32];
    prefix.copy_from_slice(&digest[32..64]);
    (scalar, prefix)
}

/// Derive a 32-byte Ed25519 public key from a 32-byte secret seed.
pub fn public_key_from_seed(seed: &[u8; 32]) -> [u8; 32] {
    let (scalar, _) = expand_secret_key(seed);
    let a = ExtPoint::basepoint().scalar_mul(&scalar);
    a.to_bytes()
}

/// Sign a multi-part message using RFC 8032 Ed25519 without heap allocation.
pub fn sign_parts(seed: &[u8; 32], parts: &[&[u8]]) -> [u8; 64] {
    let (s, prefix) = expand_secret_key(seed);
    let a_bytes = ExtPoint::basepoint().scalar_mul(&s).to_bytes();

    let mut h_r = PureSha512::new();
    h_r.update(&prefix);
    for part in parts {
        h_r.update(part);
    }
    let r = scalar_reduce_512(&h_r.finalize());
    let r_point = ExtPoint::basepoint().scalar_mul(&r);
    let r_bytes = r_point.to_bytes();

    let mut h_k = PureSha512::new();
    h_k.update(&r_bytes);
    h_k.update(&a_bytes);
    for part in parts {
        h_k.update(part);
    }
    let k = scalar_reduce_512(&h_k.finalize());
    let s_sig = scalar_mul_add(&k, &s, &r);

    let mut sig = [0u8; 64];
    sig[0..32].copy_from_slice(&r_bytes);
    sig[32..64].copy_from_slice(&s_sig);
    sig
}

/// Verify an RFC 8032 Ed25519 signature over multi-part message slices without heap allocation.
pub fn verify_parts(public_key: &[u8; 32], signature: &[u8; 64], parts: &[&[u8]]) -> bool {
    let mut r_bytes = [0u8; 32];
    r_bytes.copy_from_slice(&signature[0..32]);
    let mut s_bytes = [0u8; 32];
    s_bytes.copy_from_slice(&signature[32..64]);

    if !scalar_is_canonical(&s_bytes) {
        return false;
    }

    let a_point = match ExtPoint::from_bytes(public_key) {
        Some(p) => p,
        None => return false,
    };
    let r_point = match ExtPoint::from_bytes(&r_bytes) {
        Some(p) => p,
        None => return false,
    };

    let mut h_k = PureSha512::new();
    h_k.update(&r_bytes);
    h_k.update(public_key);
    for part in parts {
        h_k.update(part);
    }
    let k = scalar_reduce_512(&h_k.finalize());

    // Check [s]B == R + [k]A
    let sb = ExtPoint::basepoint().scalar_mul(&s_bytes);
    let rhs = r_point.add(a_point.scalar_mul(&k));
    sb.to_bytes() == rhs.to_bytes()
}
