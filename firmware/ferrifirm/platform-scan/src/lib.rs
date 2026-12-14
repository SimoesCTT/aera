#![no_std]

//! Bounded legacy physical-memory scanning for ACPI and SMBIOS.
//!
//! The scanner never dereferences physical addresses directly. All reads
//! go through a caller-supplied reader. The firmware implementation must
//! separately guarantee that the requested physical range is mapped.

use ferrifirm_platform_tables::{
    parse_rsdp, parse_sdt, parse_smbios2_entry, root_entries, Rsdp, SmbiosEntry, TableError,
    MAX_ROOT_ENTRIES, SDT_HEADER_SIZE,
};

pub const PHYSICAL_LIMIT: u64 = 0x1_0000_0000;

const BDA_EBDA_SEGMENT: u64 = 0x40E;
const EBDA_MIN: u64 = 0x400;
const EBDA_MAX: u64 = 0xA0000;
const EBDA_SCAN_LENGTH: u64 = 1024;

const ACPI_SCAN_START: u64 = 0xE0000;
const SMBIOS_SCAN_START: u64 = 0xF0000;
const LEGACY_SCAN_END: u64 = 0x100000;
const SCAN_ALIGNMENT: u64 = 16;

const RSDP_V1_SIZE: usize = 20;
const RSDP_V2_HEADER_SIZE: usize = 36;
const RSDP_MAX_SIZE: usize = 4096;
const SMBIOS_MAX_ENTRY_SIZE: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanError {
    AddressOutOfRange,
    AddressOverflow,
    ReadFailed,
    InvalidTableAddress,
    InvalidTable(TableError),
    TableTooLarge,
}

impl ScanError {
    /// Stable numeric diagnostic code for firmware debug output.
    pub const fn code(self) -> u64 {
        match self {
            Self::AddressOutOfRange => 1,
            Self::AddressOverflow => 2,
            Self::ReadFailed => 3,
            Self::InvalidTableAddress => 4,
            Self::InvalidTable(error) => match error {
                TableError::Truncated => 0x100,
                TableError::BadSignature => 0x101,
                TableError::BadChecksum => 0x102,
                TableError::InvalidLength => 0x103,
                TableError::UnsupportedRevision => 0x104,
                TableError::MisalignedEntries => 0x105,
                TableError::TooManyEntries => 0x106,
                TableError::InvalidEntryPoint => 0x107,
            },
            Self::TableTooLarge => 5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Discovery<T> {
    Found(T),
    NotFound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcpiRsdp {
    pub physical_address: u64,
    pub parsed: Rsdp,
}

/// Summary of a validated ACPI root table and its referenced SDTs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcpiRoot {
    pub physical_address: u64,
    pub signature: [u8; 4],
    pub entry_count: usize,
    pub validated_table_count: usize,
}

/// Maximum accepted size for an individual referenced SDT.
pub const MAX_SDT_LENGTH: u32 = 16 * 1024 * 1024;
const CHECKSUM_CHUNK_SIZE: usize = 256;
const MAX_ROOT_SDT_SIZE: usize = SDT_HEADER_SIZE + MAX_ROOT_ENTRIES * 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Smbios2 {
    pub physical_address: u64,
    pub parsed: SmbiosEntry,
}

/// A physical-memory reader.
///
/// Implementations must copy exactly `output.len()` bytes from the requested
/// physical address or return an error. They must not read outside the
/// requested range.
pub trait PhysicalMemoryReader {
    fn read(&self, physical_address: u64, output: &mut [u8]) -> Result<(), ScanError>;
}

fn checked_read<R: PhysicalMemoryReader>(
    reader: &R,
    address: u64,
    output: &mut [u8],
) -> Result<(), ScanError> {
    let length = output.len() as u64;
    let end = address
        .checked_add(length)
        .ok_or(ScanError::AddressOverflow)?;

    if address >= PHYSICAL_LIMIT || end > PHYSICAL_LIMIT {
        return Err(ScanError::AddressOutOfRange);
    }

    reader.read(address, output)
}

fn aligned_start(start: u64, alignment: u64) -> Option<u64> {
    let remainder = start % alignment;
    if remainder == 0 {
        Some(start)
    } else {
        start.checked_add(alignment - remainder)
    }
}

fn candidate_rsdp<R: PhysicalMemoryReader>(
    reader: &R,
    address: u64,
) -> Result<Option<AcpiRsdp>, ScanError> {
    let mut first = [0u8; RSDP_V1_SIZE];
    checked_read(reader, address, &mut first)?;

    if &first[..8] != b"RSD PTR " {
        return Ok(None);
    }

    let revision = first[15];
    let parsed = if revision == 0 {
        match parse_rsdp(&first) {
            Ok(value) => value,
            Err(_) => return Ok(None),
        }
    } else {
        if revision < 2 {
            return Ok(None);
        }

        let mut header = [0u8; RSDP_V2_HEADER_SIZE];
        checked_read(reader, address, &mut header)?;

        let declared_length =
            u32::from_le_bytes([header[20], header[21], header[22], header[23]]) as usize;

        if !(RSDP_V2_HEADER_SIZE..=RSDP_MAX_SIZE).contains(&declared_length) {
            return Ok(None);
        }

        let mut full = [0u8; RSDP_MAX_SIZE];
        checked_read(reader, address, &mut full[..declared_length])?;

        match parse_rsdp(&full[..declared_length]) {
            Ok(value) => value,
            Err(_) => return Ok(None),
        }
    };

    Ok(Some(AcpiRsdp {
        physical_address: address,
        parsed,
    }))
}

fn scan_rsdp_range<R: PhysicalMemoryReader>(
    reader: &R,
    start: u64,
    end: u64,
) -> Result<Discovery<AcpiRsdp>, ScanError> {
    let mut address = aligned_start(start, SCAN_ALIGNMENT).ok_or(ScanError::AddressOverflow)?;

    while address
        .checked_add(RSDP_V1_SIZE as u64)
        .ok_or(ScanError::AddressOverflow)?
        <= end
    {
        if let Some(found) = candidate_rsdp(reader, address)? {
            return Ok(Discovery::Found(found));
        }

        address = address
            .checked_add(SCAN_ALIGNMENT)
            .ok_or(ScanError::AddressOverflow)?;
    }

    Ok(Discovery::NotFound)
}

/// Locate and validate an ACPI RSDP.
///
/// The EBDA is searched first, followed by the conventional ACPI BIOS area.
/// Invalid candidate signatures/checksums are skipped. Physical read failures
/// are returned to the caller.
pub fn find_acpi_rsdp<R: PhysicalMemoryReader>(
    reader: &R,
) -> Result<Discovery<AcpiRsdp>, ScanError> {
    let mut ebda_segment = [0u8; 2];
    checked_read(reader, BDA_EBDA_SEGMENT, &mut ebda_segment)?;

    let ebda_base = u16::from_le_bytes(ebda_segment) as u64 * 16;

    if (EBDA_MIN..EBDA_MAX).contains(&ebda_base) {
        let ebda_end = ebda_base
            .checked_add(EBDA_SCAN_LENGTH)
            .ok_or(ScanError::AddressOverflow)?
            .min(EBDA_MAX);

        if let Discovery::Found(found) = scan_rsdp_range(reader, ebda_base, ebda_end)? {
            return Ok(Discovery::Found(found));
        }
    }

    scan_rsdp_range(reader, ACPI_SCAN_START, LEGACY_SCAN_END)
}

/// Validate a referenced SDT using bounded, incremental checksum reads.
fn validate_child_sdt<R: PhysicalMemoryReader>(reader: &R, address: u64) -> Result<(), ScanError> {
    if address == 0 || address % 4 != 0 {
        return Err(ScanError::InvalidTableAddress);
    }
    if address >= PHYSICAL_LIMIT {
        return Err(ScanError::AddressOutOfRange);
    }

    let mut header = [0u8; SDT_HEADER_SIZE];
    checked_read(reader, address, &mut header)?;

    let length = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    if length < SDT_HEADER_SIZE as u32 {
        return Err(ScanError::InvalidTable(TableError::InvalidLength));
    }
    if length > MAX_SDT_LENGTH {
        return Err(ScanError::TableTooLarge);
    }

    let mut offset = 0u64;
    let mut sum = 0u8;
    let mut chunk = [0u8; CHECKSUM_CHUNK_SIZE];

    while offset < length as u64 {
        let count = core::cmp::min(length as u64 - offset, CHECKSUM_CHUNK_SIZE as u64) as usize;

        let current = address
            .checked_add(offset)
            .ok_or(ScanError::AddressOverflow)?;

        checked_read(reader, current, &mut chunk[..count])?;

        for byte in &chunk[..count] {
            sum = sum.wrapping_add(*byte);
        }

        offset = offset
            .checked_add(count as u64)
            .ok_or(ScanError::AddressOverflow)?;
    }

    if sum != 0 {
        return Err(ScanError::InvalidTable(TableError::BadChecksum));
    }

    Ok(())
}

/// Validate the RSDT or XSDT referenced by an already validated RSDP.
///
/// XSDT is preferred for ACPI revision 2 or later when its pointer is nonzero.
/// Root entries and referenced SDTs are bounded and validated independently.
pub fn validate_acpi_root<R: PhysicalMemoryReader>(
    reader: &R,
    rsdp: &AcpiRsdp,
) -> Result<Discovery<AcpiRoot>, ScanError> {
    let (root_address, entry_width, expected_signature) =
        if rsdp.parsed.revision >= 2 && rsdp.parsed.xsdt_address != 0 {
            (rsdp.parsed.xsdt_address, 8usize, *b"XSDT")
        } else if rsdp.parsed.rsdt_address != 0 {
            (rsdp.parsed.rsdt_address as u64, 4usize, *b"RSDT")
        } else {
            return Ok(Discovery::NotFound);
        };

    if root_address == 0 || root_address % 4 != 0 {
        return Err(ScanError::InvalidTableAddress);
    }
    if root_address >= PHYSICAL_LIMIT {
        return Err(ScanError::AddressOutOfRange);
    }

    let mut header = [0u8; SDT_HEADER_SIZE];
    checked_read(reader, root_address, &mut header)?;

    let signature = [header[0], header[1], header[2], header[3]];
    if signature != expected_signature {
        return Err(ScanError::InvalidTable(TableError::BadSignature));
    }

    let root_length = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;

    let maximum_length = SDT_HEADER_SIZE + MAX_ROOT_ENTRIES * entry_width;
    if root_length < SDT_HEADER_SIZE {
        return Err(ScanError::InvalidTable(TableError::InvalidLength));
    }
    if root_length > maximum_length || root_length > MAX_ROOT_SDT_SIZE {
        return Err(ScanError::TableTooLarge);
    }

    let mut root_bytes = [0u8; MAX_ROOT_SDT_SIZE];
    checked_read(reader, root_address, &mut root_bytes[..root_length])?;

    let parsed = parse_sdt(&root_bytes[..root_length]).map_err(ScanError::InvalidTable)?;

    if parsed.signature != expected_signature {
        return Err(ScanError::InvalidTable(TableError::BadSignature));
    }

    let mut addresses = [0u64; MAX_ROOT_ENTRIES];
    let entry_count = root_entries(&root_bytes[..root_length], entry_width, &mut addresses)
        .map_err(ScanError::InvalidTable)?;

    let mut validated_table_count = 0usize;

    for address in addresses[..entry_count].iter().copied() {
        validate_child_sdt(reader, address)?;
        validated_table_count += 1;
    }

    Ok(Discovery::Found(AcpiRoot {
        physical_address: root_address,
        signature: expected_signature,
        entry_count,
        validated_table_count,
    }))
}

/// Locate and validate an SMBIOS 2.x entry point in the legacy scan region.
pub fn find_smbios2<R: PhysicalMemoryReader>(reader: &R) -> Result<Discovery<Smbios2>, ScanError> {
    let mut address = SMBIOS_SCAN_START;

    while address + SMBIOS_MAX_ENTRY_SIZE as u64 <= LEGACY_SCAN_END {
        let mut prefix = [0u8; 6];
        checked_read(reader, address, &mut prefix)?;

        if &prefix[..4] == b"_SM_" {
            let declared_length = prefix[5] as usize;

            if (0x1F..=SMBIOS_MAX_ENTRY_SIZE).contains(&declared_length) {
                let mut entry = [0u8; SMBIOS_MAX_ENTRY_SIZE];
                checked_read(reader, address, &mut entry[..declared_length])?;

                if let Ok(parsed) = parse_smbios2_entry(&entry[..declared_length]) {
                    return Ok(Discovery::Found(Smbios2 {
                        physical_address: address,
                        parsed,
                    }));
                }
            }
        }

        address = address
            .checked_add(SCAN_ALIGNMENT)
            .ok_or(ScanError::AddressOverflow)?;
    }

    Ok(Discovery::NotFound)
}

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;
    use std::vec::Vec;

    struct FakeMemory {
        bytes: Vec<u8>,
    }

    impl FakeMemory {
        fn new() -> Self {
            Self {
                bytes: vec![0; LEGACY_SCAN_END as usize],
            }
        }

        fn put(&mut self, address: usize, data: &[u8]) {
            self.bytes[address..address + data.len()].copy_from_slice(data);
        }
    }

    impl PhysicalMemoryReader for FakeMemory {
        fn read(&self, physical_address: u64, output: &mut [u8]) -> Result<(), ScanError> {
            let start =
                usize::try_from(physical_address).map_err(|_| ScanError::AddressOutOfRange)?;
            let end = start
                .checked_add(output.len())
                .ok_or(ScanError::AddressOverflow)?;

            let source = self.bytes.get(start..end).ok_or(ScanError::ReadFailed)?;

            output.copy_from_slice(source);
            Ok(())
        }
    }

    fn checksum(bytes: &mut [u8], at: usize) {
        bytes[at] = 0;
        let sum = bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b));
        bytes[at] = 0u8.wrapping_sub(sum);
    }

    fn rsdp_v1() -> [u8; 20] {
        let mut bytes = [0u8; 20];
        bytes[..8].copy_from_slice(b"RSD PTR ");
        bytes[15] = 0;
        bytes[16..20].copy_from_slice(&0x1234_5000u32.to_le_bytes());
        checksum(&mut bytes, 8);
        bytes
    }

    fn smbios2_entry() -> [u8; 0x1F] {
        let mut bytes = [0u8; 0x1F];
        bytes[..4].copy_from_slice(b"_SM_");
        bytes[5] = 0x1F;
        bytes[6] = 2;
        bytes[7] = 8;
        bytes[0x10..0x15].copy_from_slice(b"_DMI_");
        bytes[0x16..0x18].copy_from_slice(&0x100u16.to_le_bytes());
        bytes[0x18..0x1C].copy_from_slice(&0xF1000u32.to_le_bytes());
        bytes[0x1C..0x1E].copy_from_slice(&4u16.to_le_bytes());
        checksum(&mut bytes[0x10..], 5);
        checksum(&mut bytes, 4);
        bytes
    }

    fn make_sdt(signature: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0u8; SDT_HEADER_SIZE + payload.len()];
        let length = bytes.len() as u32;
        bytes[..4].copy_from_slice(signature);
        bytes[4..8].copy_from_slice(&length.to_le_bytes());
        bytes[8] = 1;
        bytes[SDT_HEADER_SIZE..].copy_from_slice(payload);
        checksum(&mut bytes, 9);
        bytes
    }

    fn rsdp_for_root(revision: u8, rsdt: u32, xsdt: u64) -> AcpiRsdp {
        AcpiRsdp {
            physical_address: 0xE0000,
            parsed: Rsdp {
                revision,
                rsdt_address: rsdt,
                xsdt_address: xsdt,
                length: if revision >= 2 { 36 } else { 20 },
            },
        }
    }

    #[test]
    fn validates_xsdt_and_referenced_sdt() {
        let mut memory = FakeMemory::new();
        let child_address = 0x81000u64;
        let root_address = 0x80000u64;

        let child = make_sdt(b"TEST", &[]);
        memory.put(child_address as usize, &child);
        let root = make_sdt(b"XSDT", &child_address.to_le_bytes());
        memory.put(root_address as usize, &root);

        assert_eq!(
            validate_acpi_root(&memory, &rsdp_for_root(2, 0, root_address)),
            Ok(Discovery::Found(AcpiRoot {
                physical_address: root_address,
                signature: *b"XSDT",
                entry_count: 1,
                validated_table_count: 1,
            }))
        );
    }

    #[test]
    fn validates_rsdt_fallback_for_acpi_v1() {
        let mut memory = FakeMemory::new();
        let child_address = 0x81000u32;
        let root_address = 0x80000u32;

        let child = make_sdt(b"TEST", &[]);
        memory.put(child_address as usize, &child);
        let root = make_sdt(b"RSDT", &child_address.to_le_bytes());
        memory.put(root_address as usize, &root);

        assert_eq!(
            validate_acpi_root(&memory, &rsdp_for_root(0, root_address, 0),),
            Ok(Discovery::Found(AcpiRoot {
                physical_address: root_address as u64,
                signature: *b"RSDT",
                entry_count: 1,
                validated_table_count: 1,
            }))
        );
    }

    #[test]
    fn rejects_bad_root_checksum() {
        let mut memory = FakeMemory::new();
        let root_address = 0x80000u64;
        let mut root = make_sdt(b"XSDT", &[]);
        root[9] ^= 0x80;
        memory.put(root_address as usize, &root);

        assert_eq!(
            validate_acpi_root(&memory, &rsdp_for_root(2, 0, root_address)),
            Err(ScanError::InvalidTable(TableError::BadChecksum))
        );
    }

    #[test]
    fn rejects_unaligned_child_address() {
        let mut memory = FakeMemory::new();
        let root_address = 0x80000u64;
        let root = make_sdt(b"XSDT", &0x81001u64.to_le_bytes());
        memory.put(root_address as usize, &root);

        assert_eq!(
            validate_acpi_root(&memory, &rsdp_for_root(2, 0, root_address)),
            Err(ScanError::InvalidTableAddress)
        );
    }

    #[test]
    fn rejects_xsdt_child_above_four_gib_without_truncating() {
        let mut memory = FakeMemory::new();
        let root_address = 0x80000u64;
        let child_address = 0x1_0000_1000u64;
        let root = make_sdt(b"XSDT", &child_address.to_le_bytes());
        memory.put(root_address as usize, &root);

        assert_eq!(
            validate_acpi_root(&memory, &rsdp_for_root(2, 0, root_address)),
            Err(ScanError::AddressOutOfRange)
        );
    }

    #[test]
    fn rejects_bad_referenced_sdt_checksum() {
        let mut memory = FakeMemory::new();
        let child_address = 0x81000u64;
        let root_address = 0x80000u64;

        let mut child = make_sdt(b"TEST", &[]);
        child[9] ^= 0x40;
        memory.put(child_address as usize, &child);

        let root = make_sdt(b"XSDT", &child_address.to_le_bytes());
        memory.put(root_address as usize, &root);

        assert_eq!(
            validate_acpi_root(&memory, &rsdp_for_root(2, 0, root_address)),
            Err(ScanError::InvalidTable(TableError::BadChecksum))
        );
    }

    #[test]
    fn returns_not_found_when_rsdp_has_no_root_pointer() {
        let memory = FakeMemory::new();

        assert_eq!(
            validate_acpi_root(&memory, &rsdp_for_root(2, 0, 0)),
            Ok(Discovery::NotFound)
        );
    }

    #[test]
    fn rejects_reads_outside_identity_mapped_window() {
        let memory = FakeMemory::new();
        let mut output = [0u8; 8];

        assert_eq!(
            checked_read(&memory, PHYSICAL_LIMIT - 4, &mut output),
            Err(ScanError::AddressOutOfRange)
        );
    }

    #[test]
    fn rejects_physical_address_overflow() {
        let memory = FakeMemory::new();
        let mut output = [0u8; 8];

        assert_eq!(
            checked_read(&memory, u64::MAX - 2, &mut output),
            Err(ScanError::AddressOverflow)
        );
    }

    #[test]
    fn finds_acpi_rsdp_in_ebda() {
        let mut memory = FakeMemory::new();
        let ebda = 0x80000usize;

        memory.put(0x40E, &0x8000u16.to_le_bytes());
        memory.put(ebda + 0x20, &rsdp_v1());

        let result = find_acpi_rsdp(&memory).unwrap();
        match result {
            Discovery::Found(found) => {
                assert_eq!(found.physical_address, (ebda + 0x20) as u64);
                assert_eq!(found.parsed.revision, 0);
            }
            Discovery::NotFound => panic!("expected ACPI RSDP"),
        }
    }

    #[test]
    fn finds_acpi_rsdp_in_bios_region_when_ebda_absent() {
        let mut memory = FakeMemory::new();
        memory.put(0xE0000 + 0x30, &rsdp_v1());

        let result = find_acpi_rsdp(&memory).unwrap();
        match result {
            Discovery::Found(found) => {
                assert_eq!(found.physical_address, 0xE0030);
            }
            Discovery::NotFound => panic!("expected ACPI RSDP"),
        }
    }

    #[test]
    fn ignores_invalid_acpi_checksum() {
        let mut memory = FakeMemory::new();
        let mut bad = rsdp_v1();
        bad[9] ^= 0x80;
        memory.put(0xE0000, &bad);

        assert_eq!(find_acpi_rsdp(&memory).unwrap(), Discovery::NotFound);
    }

    #[test]
    fn finds_smbios2_entry_point() {
        let mut memory = FakeMemory::new();
        memory.put(0xF0000 + 0x40, &smbios2_entry());

        let result = find_smbios2(&memory).unwrap();
        match result {
            Discovery::Found(found) => {
                assert_eq!(found.physical_address, 0xF0040);
                assert_eq!(found.parsed.major, 2);
                assert_eq!(found.parsed.minor, 8);
                assert_eq!(found.parsed.table_address, 0xF1000);
            }
            Discovery::NotFound => panic!("expected SMBIOS 2.x entry"),
        }
    }

    #[test]
    fn ignores_invalid_smbios_checksum() {
        let mut memory = FakeMemory::new();
        let mut bad = smbios2_entry();
        bad[6] ^= 1;
        memory.put(0xF0000, &bad);

        assert_eq!(find_smbios2(&memory).unwrap(), Discovery::NotFound);
    }

    #[test]
    fn returns_not_found_for_empty_legacy_memory() {
        let memory = FakeMemory::new();

        assert_eq!(find_acpi_rsdp(&memory).unwrap(), Discovery::NotFound);
        assert_eq!(find_smbios2(&memory).unwrap(), Discovery::NotFound);
    }
}
