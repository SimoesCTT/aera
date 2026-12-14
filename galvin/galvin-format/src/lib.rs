#![no_std]
#![forbid(unsafe_code)]

//! **Galvin (`.gvn`) Binary Package Format & Cryptographic Engine**
//!
//! Deterministic, zero-allocation, zero-FFI binary format aligned 1:1 with AERA's
//! `abi::CapRights` and `abi::Syscall` architecture.
//!
//! ## Wire Layout (Little-Endian, 8-byte aligned)
//! - `[0x00..0x04]`: Magic bytes `b"GVN\0"`
//! - `[0x04..0x06]`: Format version (`u16`, currently `1`)
//! - `[0x06..0x08]`: Flags (`u16`, bit 0 = `GVN_FLAG_SIGNED`)
//! - `[0x08..0x10]`: Capability bitmask (`u64` — `abi::CapRights` in bits `0..=5` + extended Galvin capability bits)
//! - `[0x10..0x14]`: Package name length (`u32`, max 64 bytes)
//! - `[0x14..0x18]`: Payload (ELF64 binary) offset (`u32`, 8-byte aligned)
//! - `[0x18..0x20]`: Payload length (`u64`)
//! - `[0x20..0x40]`: SHA-256 payload digest (`[u8; 32]`)
//! - `[0x40..0x80]`: Ed25519 detached signature (`[u8; 64]`) over `[0x00..0x40] || [0x80..0xC0] || payload`
//! - `[0x80..0xC0]`: Fixed 64-byte UTF-8 package name buffer (zero-padded)

pub mod ed25519;
pub mod sha512;

pub const GVN_MAGIC: [u8; 4] = *b"GVN\0";
pub const GVN_VERSION_1: u16 = 1;
pub const GVN_HEADER_SIZE: usize = 192; // 0xC0 bytes
pub const GVN_MAX_NAME_LEN: usize = 64;

/// Package flag indicating an Ed25519 signature is populated at `[0x40..0x80]`.
pub const GVN_FLAG_SIGNED: u16 = 1 << 0;

/// Capability rights bitmask matching AERA's `abi::CapRights` 1:1 in bits `0..=5`,
/// plus extended Galvin capability domains in upper bits.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilityMask(pub u64);

impl CapabilityMask {
    pub const NONE: Self = Self(0);
    // Direct 1:1 mapping with AERA `abi::CapRights`
    pub const READ: Self = Self(1 << 0);
    pub const WRITE: Self = Self(1 << 1);
    pub const EXECUTE: Self = Self(1 << 2);
    pub const GRANT: Self = Self(1 << 3);
    pub const DEVICE_IO: Self = Self(1 << 4);
    pub const GRAPHICS_SUBMIT: Self = Self(1 << 5);

    // Extended capability domains for AERA subsystems
    pub const IPC_SEND: Self = Self(1 << 8);
    pub const IPC_RECV: Self = Self(1 << 9);
    pub const THELEVEL_ALLOC: Self = Self(1 << 10);
    pub const SPAWN_CHILD: Self = Self(1 << 11);

    /// Every capability bit defined by Galvin format version 1.
    pub const ALL_KNOWN: Self = Self(
        Self::READ.0
            | Self::WRITE.0
            | Self::EXECUTE.0
            | Self::GRANT.0
            | Self::DEVICE_IO.0
            | Self::GRAPHICS_SUBMIT.0
            | Self::IPC_SEND.0
            | Self::IPC_RECV.0
            | Self::THELEVEL_ALLOC.0
            | Self::SPAWN_CHILD.0,
    );

    /// Bits that map directly to AERA's current `abi::CapRights`.
    pub const AERA_CAP_RIGHTS: Self = Self(
        Self::READ.0
            | Self::WRITE.0
            | Self::EXECUTE.0
            | Self::GRANT.0
            | Self::DEVICE_IO.0
            | Self::GRAPHICS_SUBMIT.0,
    );

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Whether this mask contains only capability bits defined by this format.
    pub const fn has_only_known_bits(self) -> bool {
        (self.0 & !Self::ALL_KNOWN.0) == 0
    }

    /// Extract the `abi::CapRights` representation for AERA's kernel capability
    /// table. Extended Galvin bits remain in `requested_caps`; they are not
    /// valid current `CapRights` values and must not leak into this field.
    pub const fn aera_cap_rights_bits(self) -> u32 {
        (self.0 & Self::AERA_CAP_RIGHTS.0) as u32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GvnError {
    BufferTooSmall,
    InvalidMagic,
    UnsupportedVersion(u16),
    InvalidNameLength(u32),
    InvalidNameUtf8,
    UnalignedPayloadOffset(u32),
    PayloadOutOfBounds,
    DigestMismatch,
    UnsignedPackage,
    InvalidSignature,
}

/// Zero-copy view over a `.gvn` package header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GvnHeader<'a> {
    pub version: u16,
    pub flags: u16,
    pub capabilities: CapabilityMask,
    pub name: &'a str,
    pub payload_offset: usize,
    pub payload_len: usize,
    pub digest: &'a [u8; 32],
    pub signature: &'a [u8; 64],
}

/// Zero-copy view over a complete `.gvn` package buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GvnPackage<'a> {
    pub header: GvnHeader<'a>,
    pub payload: &'a [u8],
    raw: &'a [u8],
}

impl<'a> GvnPackage<'a> {
    /// Parse and validate structural bounds of a `.gvn` byte slice without any heap allocation.
    pub fn parse(buf: &'a [u8]) -> Result<Self, GvnError> {
        if buf.len() < GVN_HEADER_SIZE {
            return Err(GvnError::BufferTooSmall);
        }

        if buf[0..4] != GVN_MAGIC {
            return Err(GvnError::InvalidMagic);
        }

        let version = u16::from_le_bytes([buf[4], buf[5]]);
        if version != GVN_VERSION_1 {
            return Err(GvnError::UnsupportedVersion(version));
        }

        let flags = u16::from_le_bytes([buf[6], buf[7]]);
        let cap_bits = u64::from_le_bytes([
            buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
        ]);
        let capabilities = CapabilityMask(cap_bits);

        let name_len_u32 = u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]);
        let name_len = name_len_u32 as usize;
        if name_len == 0 || name_len > GVN_MAX_NAME_LEN {
            return Err(GvnError::InvalidNameLength(name_len_u32));
        }

        let payload_offset_u32 = u32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]);
        let payload_offset = payload_offset_u32 as usize;
        if payload_offset < GVN_HEADER_SIZE || (payload_offset % 8) != 0 {
            return Err(GvnError::UnalignedPayloadOffset(payload_offset_u32));
        }

        let payload_len_u64 = u64::from_le_bytes([
            buf[24], buf[25], buf[26], buf[27], buf[28], buf[29], buf[30], buf[31],
        ]);
        let payload_len = usize::try_from(payload_len_u64).map_err(|_| GvnError::PayloadOutOfBounds)?;

        let end = payload_offset
            .checked_add(payload_len)
            .ok_or(GvnError::PayloadOutOfBounds)?;
        if end > buf.len() {
            return Err(GvnError::PayloadOutOfBounds);
        }

        let digest: &[u8; 32] = buf[32..64]
            .try_into()
            .map_err(|_| GvnError::BufferTooSmall)?;
        let signature: &[u8; 64] = buf[64..128]
            .try_into()
            .map_err(|_| GvnError::BufferTooSmall)?;

        let name_bytes = &buf[128..128 + name_len];
        let name = core::str::from_utf8(name_bytes).map_err(|_| GvnError::InvalidNameUtf8)?;

        let payload = &buf[payload_offset..end];

        Ok(Self {
            header: GvnHeader {
                version,
                flags,
                capabilities,
                name,
                payload_offset,
                payload_len,
                digest,
                signature,
            },
            payload,
            raw: &buf[..end],
        })
    }

    /// Verify both SHA-256 payload digest and Ed25519 signature against `public_key`.
    pub fn verify_cryptographic_trust(&self, public_key: &[u8; 32]) -> Result<(), GvnError> {
        if (self.header.flags & GVN_FLAG_SIGNED) == 0 {
            return Err(GvnError::UnsignedPackage);
        }

        let computed_digest = sha256_digest(self.payload);
        if computed_digest != *self.header.digest {
            return Err(GvnError::DigestMismatch);
        }

        let parts = [&self.raw[0x00..0x40], &self.raw[0x80..0xC0], self.payload];
        if !ed25519::verify_parts(public_key, self.header.signature, &parts) {
            return Err(GvnError::InvalidSignature);
        }

        Ok(())
    }
}

/// Deterministic SHA-256 implementation in 100% pure Rust (`#![no_std]`, zero-FFI).
pub struct PureSha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffer_len: usize,
    total_bits: u64,
}

impl PureSha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    pub const fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            buffer: [0u8; 64],
            buffer_len: 0,
            total_bits: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_bits = self.total_bits.wrapping_add((data.len() as u64) * 8);
        while !data.is_empty() {
            let space = 64 - self.buffer_len;
            let take = if data.len() < space { data.len() } else { space };
            self.buffer[self.buffer_len..self.buffer_len + take].copy_from_slice(&data[..take]);
            self.buffer_len += take;
            data = &data[take..];
            if self.buffer_len == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buffer_len = 0;
            }
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        self.buffer[self.buffer_len] = 0x80;
        self.buffer_len += 1;
        if self.buffer_len > 56 {
            while self.buffer_len < 64 {
                self.buffer[self.buffer_len] = 0;
                self.buffer_len += 1;
            }
            let block = self.buffer;
            self.compress(&block);
            self.buffer_len = 0;
        }
        while self.buffer_len < 56 {
            self.buffer[self.buffer_len] = 0;
            self.buffer_len += 1;
        }
        self.buffer[56..64].copy_from_slice(&self.total_bits.to_be_bytes());
        let block = self.buffer;
        self.compress(&block);

        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(Self::K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

pub fn sha256_digest(data: &[u8]) -> [u8; 32] {
    let mut hasher = PureSha256::new();
    hasher.update(data);
    hasher.finalize()
}

/// Serialize and cryptographically sign a `.gvn` package into `out` without heap allocation.
pub fn serialize_signed_into(
    out: &mut [u8],
    name: &str,
    capabilities: CapabilityMask,
    extra_flags: u16,
    payload: &[u8],
    signing_seed: Option<&[u8; 32]>,
) -> Result<usize, GvnError> {
    let name_bytes = name.as_bytes();
    if name_bytes.is_empty() || name_bytes.len() > GVN_MAX_NAME_LEN {
        return Err(GvnError::InvalidNameLength(name_bytes.len() as u32));
    }

    let payload_offset = GVN_HEADER_SIZE;
    let total_len = payload_offset
        .checked_add(payload.len())
        .ok_or(GvnError::PayloadOutOfBounds)?;
    if out.len() < total_len {
        return Err(GvnError::BufferTooSmall);
    }

    let flags = if signing_seed.is_some() {
        extra_flags | GVN_FLAG_SIGNED
    } else {
        extra_flags & !GVN_FLAG_SIGNED
    };

    let digest = sha256_digest(payload);

    out[0..4].copy_from_slice(&GVN_MAGIC);
    out[4..6].copy_from_slice(&GVN_VERSION_1.to_le_bytes());
    out[6..8].copy_from_slice(&flags.to_le_bytes());
    out[8..16].copy_from_slice(&capabilities.0.to_le_bytes());
    out[16..20].copy_from_slice(&(name_bytes.len() as u32).to_le_bytes());
    out[20..24].copy_from_slice(&(payload_offset as u32).to_le_bytes());
    out[24..32].copy_from_slice(&(payload.len() as u64).to_le_bytes());
    out[32..64].copy_from_slice(&digest);
    out[64..128].fill(0);

    out[128..192].fill(0);
    out[128..128 + name_bytes.len()].copy_from_slice(name_bytes);
    out[payload_offset..total_len].copy_from_slice(payload);

    if let Some(seed) = signing_seed {
        let parts = [&out[0x00..0x40], &out[0x80..0xC0], &out[payload_offset..total_len]];
        let sig = ed25519::sign_parts(seed, &parts);
        out[64..128].copy_from_slice(&sig);
    }

    Ok(total_len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc8032_ed25519_test_vector_1() {
        // RFC 8032 Section 7.1 TEST 1 (empty message)
        let seed: [u8; 32] = [
            0x9d, 0x61, 0xb1, 0x9d, 0xef, 0xfd, 0x5a, 0x60,
            0xba, 0x84, 0x4a, 0xf4, 0x92, 0xec, 0x2c, 0xc4,
            0x44, 0x49, 0xc5, 0x69, 0x7b, 0x32, 0x69, 0x19,
            0x70, 0x3b, 0xac, 0x03, 0x1c, 0xae, 0x7f, 0x60,
        ];
        let expected_pk: [u8; 32] = [
            0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7,
            0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64, 0x07, 0x3a,
            0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25,
            0xaf, 0x02, 0x1a, 0x68, 0xf7, 0x07, 0x51, 0x1a,
        ];
        let expected_sig: [u8; 64] = [
            0xe5, 0x56, 0x43, 0x00, 0xc3, 0x60, 0xac, 0x72,
            0x90, 0x86, 0xe2, 0xcc, 0x80, 0x6e, 0x82, 0x8a,
            0x84, 0x87, 0x7f, 0x1e, 0xb8, 0xe5, 0xd9, 0x74,
            0xd8, 0x73, 0xe0, 0x65, 0x22, 0x49, 0x01, 0x55,
            0x5f, 0xb8, 0x82, 0x15, 0x90, 0xa3, 0x3b, 0xac,
            0xc6, 0x1e, 0x39, 0x70, 0x1c, 0xf9, 0xb4, 0x6b,
            0xd2, 0x5b, 0xf5, 0xf0, 0x59, 0x5b, 0xbe, 0x24,
            0x65, 0x51, 0x41, 0x43, 0x8e, 0x7a, 0x10, 0x0b,
        ];

        let pk = ed25519::public_key_from_seed(&seed);
        assert_eq!(pk, expected_pk);

        let sig = ed25519::sign_parts(&seed, &[b""]);
        assert_eq!(sig, expected_sig);
        assert!(ed25519::verify_parts(&pk, &sig, &[b""]));
    }

    #[test]
    fn signed_gvn_package_roundtrip_and_tamper_rejection() {
        let seed = [0x42u8; 32];
        let pk = ed25519::public_key_from_seed(&seed);
        let payload = b"\x7fELF_AERA_SOVEREIGN_APP_V2";
        let caps = CapabilityMask(CapabilityMask::READ.0 | CapabilityMask::EXECUTE.0 | CapabilityMask::GRAPHICS_SUBMIT.0);
        let mut buf = [0u8; 512];

        let len = serialize_signed_into(&mut buf, "aera-compositor", caps, 0, payload, Some(&seed)).unwrap();
        let pkg = GvnPackage::parse(&buf[..len]).unwrap();
        assert_eq!(pkg.header.capabilities.aera_cap_rights_bits(), (1 << 0) | (1 << 2) | (1 << 5));
        assert_eq!(pkg.verify_cryptographic_trust(&pk), Ok(()));

        // Tamper 1 byte in capability mask -> signature verification must fail
        buf[8] ^= 0x01;
        let tampered = GvnPackage::parse(&buf[..len]).unwrap();
        assert_eq!(tampered.verify_cryptographic_trust(&pk), Err(GvnError::InvalidSignature));
    }
}
