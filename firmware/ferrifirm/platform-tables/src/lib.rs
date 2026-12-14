#![no_std]

//! Bounds-checked parsers for firmware-discovered ACPI and SMBIOS tables.
//! These routines parse caller-supplied byte slices; they never dereference
//! physical addresses or assume a particular firmware transport.

#[cfg(test)]
extern crate std;

pub const RSDP_V1_SIZE: usize = 20;
pub const RSDP_V2_MIN_SIZE: usize = 36;
pub const SDT_HEADER_SIZE: usize = 36;
pub const MAX_ROOT_ENTRIES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableError {
    Truncated,
    BadSignature,
    BadChecksum,
    InvalidLength,
    UnsupportedRevision,
    MisalignedEntries,
    TooManyEntries,
    InvalidEntryPoint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rsdp {
    pub revision: u8,
    pub rsdt_address: u32,
    pub xsdt_address: u64,
    pub length: u32,
}

fn sum8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte))
}

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn le64(bytes: &[u8]) -> u64 {
    u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ])
}

/// Parse an ACPI RSDP (ACPI 1.0 or 2.0+), including both checksums.
pub fn parse_rsdp(bytes: &[u8]) -> Result<Rsdp, TableError> {
    if bytes.len() < RSDP_V1_SIZE {
        return Err(TableError::Truncated);
    }
    if &bytes[..8] != b"RSD PTR " {
        return Err(TableError::BadSignature);
    }
    if sum8(&bytes[..RSDP_V1_SIZE]) != 0 {
        return Err(TableError::BadChecksum);
    }

    let revision = bytes[15];
    let rsdt_address = le32(&bytes[16..20]);

    if revision == 0 {
        return Ok(Rsdp {
            revision,
            rsdt_address,
            xsdt_address: 0,
            length: RSDP_V1_SIZE as u32,
        });
    }

    if revision < 2 {
        return Err(TableError::UnsupportedRevision);
    }
    if bytes.len() < RSDP_V2_MIN_SIZE {
        return Err(TableError::Truncated);
    }

    let length = le32(&bytes[20..24]) as usize;
    if length < RSDP_V2_MIN_SIZE || length > bytes.len() {
        return Err(TableError::InvalidLength);
    }
    if sum8(&bytes[..length]) != 0 {
        return Err(TableError::BadChecksum);
    }

    Ok(Rsdp {
        revision,
        rsdt_address,
        xsdt_address: le64(&bytes[24..32]),
        length: length as u32,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SdtHeader {
    pub signature: [u8; 4],
    pub length: u32,
    pub revision: u8,
    pub checksum: u8,
}

/// Validate an entire ACPI System Description Table buffer.
pub fn parse_sdt(bytes: &[u8]) -> Result<SdtHeader, TableError> {
    if bytes.len() < SDT_HEADER_SIZE {
        return Err(TableError::Truncated);
    }
    let length = le32(&bytes[4..8]) as usize;
    if length < SDT_HEADER_SIZE || length != bytes.len() {
        return Err(TableError::InvalidLength);
    }
    if sum8(bytes) != 0 {
        return Err(TableError::BadChecksum);
    }

    Ok(SdtHeader {
        signature: [bytes[0], bytes[1], bytes[2], bytes[3]],
        length: length as u32,
        revision: bytes[8],
        checksum: bytes[9],
    })
}

/// Visit root-table physical addresses after validating the root SDT.
/// `entry_width` must be 4 for RSDT or 8 for XSDT.
pub fn root_entries(
    bytes: &[u8],
    entry_width: usize,
    output: &mut [u64],
) -> Result<usize, TableError> {
    if entry_width != 4 && entry_width != 8 {
        return Err(TableError::InvalidLength);
    }
    let header = parse_sdt(bytes)?;
    if header.signature != *b"RSDT" && header.signature != *b"XSDT" {
        return Err(TableError::BadSignature);
    }
    if header.signature == *b"RSDT" && entry_width != 4
        || header.signature == *b"XSDT" && entry_width != 8
    {
        return Err(TableError::InvalidLength);
    }

    let payload = &bytes[SDT_HEADER_SIZE..];
    if payload.len() % entry_width != 0 {
        return Err(TableError::MisalignedEntries);
    }
    let count = payload.len() / entry_width;
    if count > MAX_ROOT_ENTRIES || count > output.len() {
        return Err(TableError::TooManyEntries);
    }

    for (index, chunk) in payload.chunks_exact(entry_width).enumerate() {
        output[index] = if entry_width == 4 {
            le32(chunk) as u64
        } else {
            le64(chunk)
        };
    }
    Ok(count)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmbiosEntry {
    pub major: u8,
    pub minor: u8,
    pub doc_revision: u8,
    pub table_length: u16,
    pub table_address: u32,
    pub structure_count: u16,
    pub bcd_revision: u8,
}

/// Validate an SMBIOS 2.x 32-bit entry point (`_SM_`).
pub fn parse_smbios2_entry(bytes: &[u8]) -> Result<SmbiosEntry, TableError> {
    if bytes.len() < 0x1F {
        return Err(TableError::Truncated);
    }
    if &bytes[..4] != b"_SM_" {
        return Err(TableError::BadSignature);
    }
    let length = bytes[5] as usize;
    if length < 0x1F || length > bytes.len() {
        return Err(TableError::InvalidLength);
    }
    if sum8(&bytes[..length]) != 0 {
        return Err(TableError::BadChecksum);
    }
    if &bytes[0x10..0x15] != b"_DMI_" {
        return Err(TableError::BadSignature);
    }
    if sum8(&bytes[0x10..0x1F]) != 0 {
        return Err(TableError::BadChecksum);
    }

    Ok(SmbiosEntry {
        major: bytes[6],
        minor: bytes[7],
        doc_revision: bytes[8],
        table_length: u16::from_le_bytes([bytes[0x16], bytes[0x17]]),
        table_address: le32(&bytes[0x18..0x1C]),
        structure_count: u16::from_le_bytes([bytes[0x1C], bytes[0x1D]]),
        bcd_revision: bytes[0x1E],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;
    use std::vec::Vec;

    fn checksum_range(bytes: &mut [u8], start: usize, end: usize, at: usize) {
        assert!(start <= at && at < end && end <= bytes.len());
        bytes[at] = 0;
        let sum = sum8(&bytes[start..end]);
        bytes[at] = 0u8.wrapping_sub(sum);
    }

    fn checksum(bytes: &mut [u8], at: usize) {
        let end = bytes.len();
        checksum_range(bytes, 0, end, at);
    }

    fn make_rsdp_v1() -> [u8; 20] {
        let mut b = [0u8; 20];
        b[..8].copy_from_slice(b"RSD PTR ");
        b[15] = 0;
        b[16..20].copy_from_slice(&0x1234_5000u32.to_le_bytes());
        checksum(&mut b, 8);
        b
    }

    fn make_rsdp_v2() -> [u8; 36] {
        let mut b = [0u8; 36];
        b[..8].copy_from_slice(b"RSD PTR ");
        b[15] = 2;
        b[16..20].copy_from_slice(&0x1234_5000u32.to_le_bytes());
        b[20..24].copy_from_slice(&36u32.to_le_bytes());
        b[24..32].copy_from_slice(&0x1234_5678_9ABC_DEF0u64.to_le_bytes());
        checksum_range(&mut b, 0, 20, 8);
        checksum_range(&mut b, 0, 36, 32);
        b
    }

    fn make_sdt(signature: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; SDT_HEADER_SIZE + payload.len()];
        b[..4].copy_from_slice(signature);
        let table_len = b.len() as u32;
        b[4..8].copy_from_slice(&table_len.to_le_bytes());
        b[8] = 1;
        b[SDT_HEADER_SIZE..].copy_from_slice(payload);
        checksum(&mut b, 9);
        b
    }

    #[test]
    fn parses_acpi_10_rsdp() {
        let b = make_rsdp_v1();
        let parsed = parse_rsdp(&b).unwrap();
        assert_eq!(parsed.revision, 0);
        assert_eq!(parsed.rsdt_address, 0x1234_5000);
        assert_eq!(parsed.xsdt_address, 0);
    }

    #[test]
    fn parses_acpi_20_rsdp_and_extended_checksum() {
        let b = make_rsdp_v2();
        let parsed = parse_rsdp(&b).unwrap();
        assert_eq!(parsed.revision, 2);
        assert_eq!(parsed.xsdt_address, 0x1234_5678_9ABC_DEF0);
        let mut corrupt = b;
        corrupt[35] ^= 1;
        assert_eq!(parse_rsdp(&corrupt), Err(TableError::BadChecksum));
    }

    #[test]
    fn rejects_bad_rsdp_signature_and_checksum() {
        let mut b = make_rsdp_v1();
        b[0] = b'X';
        assert_eq!(parse_rsdp(&b), Err(TableError::BadSignature));
        let mut b = make_rsdp_v1();
        b[9] ^= 1;
        assert_eq!(parse_rsdp(&b), Err(TableError::BadChecksum));
    }

    #[test]
    fn validates_sdt_header_and_checksum() {
        let b = make_sdt(b"APIC", &[1, 2, 3, 4]);
        assert_eq!(parse_sdt(&b).unwrap().signature, *b"APIC");
        let mut corrupt = b;
        corrupt[36] ^= 1;
        assert_eq!(parse_sdt(&corrupt), Err(TableError::BadChecksum));
    }

    #[test]
    fn parses_xsdt_entries() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&0x1000u64.to_le_bytes());
        payload.extend_from_slice(&0x2000u64.to_le_bytes());
        let b = make_sdt(b"XSDT", &payload);
        let mut out = [0u64; 4];
        assert_eq!(root_entries(&b, 8, &mut out), Ok(2));
        assert_eq!(&out[..2], &[0x1000, 0x2000]);
    }

    #[test]
    fn parses_rsdt_entries() {
        let payload = [0x00, 0x10, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00];
        let b = make_sdt(b"RSDT", &payload);
        let mut out = [0u64; 4];
        assert_eq!(root_entries(&b, 4, &mut out), Ok(2));
        assert_eq!(&out[..2], &[0x1000, 0x2000]);
    }

    #[test]
    fn rejects_wrong_root_width_and_misaligned_payload() {
        let b = make_sdt(b"XSDT", &[1, 2, 3]);
        let mut out = [0u64; 4];
        assert_eq!(
            root_entries(&b, 8, &mut out),
            Err(TableError::MisalignedEntries)
        );
        let b = make_sdt(b"XSDT", &[]);
        assert_eq!(
            root_entries(&b, 4, &mut out),
            Err(TableError::InvalidLength)
        );
    }

    #[test]
    fn parses_smbios2_entry_point() {
        let mut b = [0u8; 0x1F];
        b[..4].copy_from_slice(b"_SM_");
        b[5] = 0x1F;
        b[6] = 3;
        b[7] = 5;
        b[0x10..0x15].copy_from_slice(b"_DMI_");
        b[0x16..0x18].copy_from_slice(&0x100u16.to_le_bytes());
        b[0x18..0x1C].copy_from_slice(&0x2000u32.to_le_bytes());
        b[0x1C..0x1E].copy_from_slice(&10u16.to_le_bytes());
        checksum_range(&mut b, 0x10, 0x1F, 0x15);
        checksum_range(&mut b, 0, 0x1F, 4);
        let e = parse_smbios2_entry(&b).unwrap();
        assert_eq!((e.major, e.minor), (3, 5));
        assert_eq!(e.table_address, 0x2000);
        assert_eq!(e.structure_count, 10);
    }

    #[test]
    fn rejects_bad_smbios_entry_checksums() {
        let mut b = [0u8; 0x1F];
        b[..4].copy_from_slice(b"_SM_");
        b[5] = 0x1F;
        b[0x10..0x15].copy_from_slice(b"_DMI_");
        checksum_range(&mut b, 0x10, 0x1F, 0x15);
        checksum_range(&mut b, 0, 0x1F, 4);
        b[0x18] ^= 1;
        assert_eq!(parse_smbios2_entry(&b), Err(TableError::BadChecksum));
    }
}
