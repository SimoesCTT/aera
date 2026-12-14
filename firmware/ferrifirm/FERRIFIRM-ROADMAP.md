# FerriFirm roadmap

## F0 — SEC/A20 and current QEMU boot path

- [x] Reset vector and SEC entry path.
- [x] Fast A20 gate enable/readback.
- [x] PEI QEMU `fw_cfg` E820 discovery.
- [x] HOB construction and DXE validation.
- [x] DXE page allocator exercise.
- [x] QEMU ROM layout verification.
- [x] Allocator host tests: 13/13 passed (user-reported).
- [ ] Formatting check with pinned nightly `rustfmt`.
- [ ] Full clean rebuild and repeat QEMU acceptance after F1 changes.

## F1 — Defensive memory-map normalization

- [x] Separate `no_std` memory-map crate shared by firmware code and host tests.
- [x] Validate zero-length and overflowing physical ranges.
- [x] Sort regions deterministically.
- [x] Treat unknown E820 types as reserved, never usable.
- [x] Round usable ranges inward to whole pages.
- [x] Round reserved ranges outward to whole pages.
- [x] Merge overlapping reserved ranges conservatively.
- [x] Reject overlapping usable/contradictory ranges.
- [x] Reject maps with no usable memory.
- [ ] Run new host test suite on Fedora.
- [ ] Verify unchanged QEMU HOB and DXE acceptance with sanitized E820 map.

## F2 — Platform discovery portability

### F2-A — Standards-table parser foundation (implemented; host tests passed)

- [x] Add a firmware-transport-independent `no_std` parser crate.
- [x] Validate ACPI 1.0 RSDP signature and checksum.
- [x] Validate ACPI 2.0+ RSDP length and extended checksum.
- [x] Validate ACPI SDT lengths and checksums.
- [x] Parse bounded RSDT/XSDT entry arrays.
- [x] Validate SMBIOS 2.x 32-bit entry-point checksums and fields.
- [x] Run platform-table parser host tests on Fedora 45 (9 passed).

### F2-B1 — Memory discovery provider boundary (verified)

- [x] Add a `no_std` provider contract for raw physical memory-map acquisition.
- [x] Distinguish QEMU `fw_cfg`, UEFI configuration-table, legacy BIOS E820, and native-platform source identities.
- [x] Validate provider result counts before memory-map normalization.
- [x] Route the existing PEI QEMU implementation through the provider contract.
- [x] Emit an explicit emulator-only diagnostic for the active QEMU provider.
- [x] Run host library tests (36 passed), release build, ROM verification and QEMU regression on Fedora 45.

### Remaining F2 work

- [ ] Add SMBIOS 3.x entry-point validation and SMBIOS structure walking.
- [ ] Add ACPI table-specific parsers (MADT, HPET, FADT, MCFG).
- [ ] Add PCI/PCIe configuration-space discovery abstraction.
- [ ] Discover RSDP/SMBIOS entry points from UEFI configuration tables and legacy BIOS scan regions.
- [ ] Implement real UEFI-loaded and legacy-BIOS chainloaded discovery providers (distinct from independent reset-vector mode).
- [ ] Design and implement native platform-family initialization and DRAM discovery for independent reset-vector mode; do not assume E820/UEFI services exist.
- [ ] Replace QEMU-only `fw_cfg` as the only memory-discovery source.
- [ ] Establish UEFI and legacy-platform boot strategy and document required silicon initialization.
- [ ] Build a physical-machine compatibility matrix.

## F3 — Versioned AERA handoff

- [ ] Define stable versioned boot information ABI.
- [ ] Include normalized memory map, ACPI, SMBIOS, framebuffer, boot device and entropy sources.
- [ ] Transfer control to a native AERA entry point.
- [ ] Keep Limine path available during integration.

## Hardware support policy

QEMU is a development and regression environment, not the definition of supported hardware. FerriFirm targets standards-based x86-64 PC portability. Platform-specific silicon initialization, firmware signing policies, and undocumented vendor behavior must be identified as explicit compatibility constraints; no QEMU-only interface may be treated as a universal PC standard.


## F1 regression correction

The first F1 host-test run exposed a fixture error: the reserved-range merge test supplied no usable RAM, while the sanitizer correctly rejects maps without usable memory. The fixture now includes a separate usable range and asserts that the two overlapping reserved ranges merge without changing that usable range. This is a test correction, not a relaxation of memory-map validation. Re-run the host tests and firmware/QEMU checks before treating F1 as accepted.


## F2 architecture constraint

A provider interface is not hardware support. `UefiConfigurationTables` and `LegacyBiosE820` remain unimplemented source identities until their corresponding execution environments and contracts are implemented. Independent reset-vector firmware must initialize the platform and discover DRAM without relying on services supplied by the firmware it is replacing. QEMU `fw_cfg` remains a test backend only.

## F2-B1 — Discovery Provider Boundary: VERIFIED

Verification performed on Fedora 45:

- Host library tests: 36 passed, 0 failed.
  - ferrifirm-allocator: 13 passed
  - ferrifirm-memory-map: 10 passed
  - ferrifirm-platform-discovery: 4 passed
  - ferrifirm-platform-tables: 9 passed
- Release build: passed (`x86_64-unknown-none`).
- ROM generation: passed.
- ROM layout verification: passed.
- ROM size: 1,048,576 bytes (1 MiB).
- QEMU reset-vector → SEC → PEI → DXE regression: passed.
- HOB validation: passed.
- DXE allocator tracking, double-free protection, page reuse and reclamation: passed.

Verified ROM SHA-256:
`1a8847573293da817f177b2bf627ad419c8bbad58018916c4cbd3836298372ae`

QEMU was terminated by the intentional 10-second timeout (exit 124)
after the final allocator diagnostic. The firmware trace showed no failure.

Scope limitation: QEMU fw_cfg is still the only implemented runtime
platform-discovery provider. UEFI configuration-table, legacy BIOS and
native hardware providers are not yet implemented. This milestone verifies
the provider boundary, not independent physical-PC platform discovery.

Host testing note: use `cargo test --workspace --lib` for the host library
suite. Testing the bare-metal firmware binary as a host test target produces
a duplicate panic_impl because the firmware defines its own panic handler.

## F2-B2.2 — ACPI Root Table Validation

**Status: IMPLEMENTED — HOST TESTED — QEMU BOOT VERIFIED**

### Implemented
- ACPI RSDP discovery through the bounded legacy physical-memory scanner.
- XSDT selection for ACPI revision 2+ when available, with RSDT fallback.
- Root SDT signature, length and checksum validation.
- Bounded root entry parsing.
- Validation of referenced SDT headers, lengths and checksums.
- Incremental checksum reads using a fixed-size buffer.
- Rejection of invalid, unaligned, overflowing and out-of-range table addresses.
- EBDA scan clamped to the conventional-memory boundary at `0xA0000`.
- PEI diagnostic integration; ACPI discovery failures do not block SMBIOS scanning or DXE handoff.

### Verification
- 51 host tests passed before PEI integration.
- Firmware release build passed after PEI integration.
- ROM layout verification passed; ROM size is 1 MiB.
- QEMU completed SEC → PEI → DXE.
- PEI and DXE HOB validation passed.
- DXE allocator initialization, allocation tracking, double-free protection, page reuse and memory reclamation passed.
- QEMU did not expose ACPI RSDP or SMBIOS 2.x tables in this configuration. Positive firmware-time ACPI root discovery remains pending a QEMU configuration that supplies those tables.

### ROM SHA-256
`a8f0e9bbc214cec2cfc688d75b8aff4bf30725495eca3599762c85fe7b373ab10`

Both `ferrifirm.bin` and `ferrifirm.rom` produced this identical hash.
