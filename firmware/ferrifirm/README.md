# FerriFirm — AERA firmware platform

FerriFirm is AERA’s independent Rust-based x86-64 firmware project. It is kept as a separate Cargo build root because it has its own reset-vector linker script, ROM image layout, pinned toolchain and `x86_64-unknown-none` target configuration. It is part of this AERA source tree, but is not yet a workspace member or a completed AERA kernel handoff.

## Current implementation

- SEC entry and reset-vector diagnostic path.
- PEI memory discovery using the current QEMU `fw_cfg`/E820 path.
- A standalone `no_std` platform-table parser crate for ACPI RSDP/SDT/RSDT/XSDT and SMBIOS 2.x entry-point validation (F2-A implemented; 9 host tests passed).
- A standalone `no_std` memory-map normalization crate that sorts and validates regions, treats unknown types as reserved, rounds usable/reserved ranges conservatively to page boundaries, merges reserved overlaps, and rejects contradictory usable overlaps.
- HOB construction and DXE-side validation.
- DXE page allocator primitives and validation.
- Custom 1 MiB ROM link/build flow.

## Current boundary — important

The current `dxe_main()` validates the HOB list, exercises allocator checks, prints diagnostics and halts. It does **not** load or enter the AERA kernel. The current AERA kernel entry is Limine-specific and consumes Limine requests/responses for memory, framebuffer and SMP. A native FerriFirm boot therefore requires a defined platform handoff contract and corresponding AERA entry path before Limine can be removed.

The PEI transport currently uses QEMU `fw_cfg` ports and is not a generic physical-PC firmware discovery implementation. F1 hardens the map data after acquisition; it does not make the acquisition mechanism portable. Physical-PC support requires a real platform initialization and discovery strategy, ACPI/SMBIOS/PCI discovery, hardware drivers, any required silicon initialization, and testing on actual machines. QEMU success is not hardware certification.

## Build and verify on Fedora 45

```bash
cd ferrifirm
bash build_rom.sh
python3 verify.py
```

The build emits `ferrifirm.bin`, `ferrifirm.rom` and `ferrifirm.map` in this directory. These generated artifacts are intentionally excluded from the source archive.

## Hardware portability requirement

FerriFirm targets modern x86-64 PCs broadly. QEMU is a development and regression target only. Standards-based discovery and explicit handling of platform-specific silicon initialization, firmware signing policies, and vendor constraints are required before claiming physical-PC support. No QEMU-specific interface is considered a universal platform contract.

## Next integration gates

1. Define a versioned, validated FerriFirm → AERA boot information contract (memory map, ACPI RSDP, framebuffer, firmware tables, reserved regions, boot drive and entropy).
2. Implement a native AERA entry/trampoline that consumes that contract without Limine.
3. Replace QEMU-only PEI discovery dependencies with platform discovery suitable for physical UEFI/BIOS systems.
4. Prove both boot paths in QEMU, then establish a physical-hardware matrix before declaring installation support.


## F1 regression correction

The first F1 host-test run exposed a fixture error: the reserved-range merge test supplied no usable RAM, while the sanitizer correctly rejects maps without usable memory. The fixture now includes a separate usable range and asserts that the two overlapping reserved ranges merge without changing that usable range. This is a test correction, not a relaxation of memory-map validation. Re-run the host tests and firmware/QEMU checks before treating F1 as accepted.


## F2-A platform table parser boundary

The `platform-tables` crate parses caller-supplied byte slices and performs bounds, length, signature and checksum validation for ACPI RSDP/SDTs and SMBIOS 2.x entry points. It deliberately does not scan physical address space, access UEFI configuration tables, or claim runtime platform discovery. The current PEI path still obtains its memory map through QEMU `fw_cfg`; replacing that transport and adding UEFI/legacy entry-point discovery are separate F2 tasks.


## F2-B1 platform discovery provider boundary

The `platform-discovery` crate introduces an explicit `no_std` provider contract for obtaining raw physical memory regions. Each provider declares its source (`QemuFwCfg`, `UefiConfigurationTables`, `LegacyBiosE820`, or `NativePlatform`); collection validates the returned count before the caller normalizes the map. The current firmware PEI code implements only the QEMU `fw_cfg` provider and prints that it is emulator-only. The other source variants are architectural identifiers, not implemented providers. In particular, this milestone does not perform DRAM-controller/chipset initialization, UEFI configuration-table discovery, legacy BIOS scanning, or native physical-PC memory discovery.

This separation is intentional: `INT 15h E820` is only available when an existing legacy BIOS supplies that service, and UEFI configuration-table services are only available when FerriFirm is loaded by an existing UEFI implementation. Neither is a substitute for native platform initialization when FerriFirm owns the reset vector.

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
