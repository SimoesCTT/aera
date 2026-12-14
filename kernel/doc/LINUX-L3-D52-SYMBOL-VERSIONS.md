# D52 — ELF symbol-version metadata

D52 extends the existing bounded ELF64 dynamic metadata parser with GNU symbol
version metadata validation:

- `DT_VERSYM`
- `DT_VERNEED` / `DT_VERNEEDNUM`
- `DT_VERDEF` / `DT_VERDEFNUM`

The parser is allocation-free, limits the dynamic symbol count to 128 and
version records to 32, checks duplicate/incomplete tag pairs, validates
version-index bounds, and walks the Verneed/Verdef linked records with checked
arithmetic. Version names are validated against the mapped, bounded
`DT_STRTAB`, including NUL termination, UTF-8 validity and a 64-byte name limit.
Existing unversioned D45–D51 metadata remains accepted when no version tags are
present.

## Current verification evidence

The supplied Fedora 45 workspace test log reports 79 passing tests:

- ABI: 6
- Kernel: 34, including the D52 parser/resolver unit tests
- Linux ABI: 6
- QRE: 33

The latest R2 four-vCPU QEMU log passes the inherited D45–D51 dynamic-link,
VFS, input lifecycle, process drain, permanent BSP idle and hardware-IRQ
wakeup gates. It does not include versioned guest fixtures and therefore does
not yet verify D52 runtime symbol selection.

R3 adds three FAT32-backed Ring-3 fixtures for exact hidden `VER_1` selection,
unversioned default `VER_2` selection, and `VER_MISSING` rejection with
failed-`execve` preservation of the original process image. The host-side
assembly comparison, disk generation and extended disk verifier pass. Cargo
and Fedora 45/QEMU have not yet been run on R3.

## Remaining D52 acceptance gates

1. Run `bash build-linux-l3-d52.sh` on Fedora 45 with the full workspace test
   suite and release kernel build.
2. Confirm the guest emits both exact/default and mismatch/rollback success
   markers, and the kernel emits the exact-version mismatch teardown marker.
3. Confirm the inherited D45–D51 QEMU gates, process drain, BSP idle IRQ
   wakeup, keyboard IRQ input, and post-QEMU persistent-disk verifier pass.
4. Review the resulting workspace, serial and debugcon logs before accepting
   D52. A source candidate or host-side fixture check is not runtime acceptance.

Until those gates pass, D52 remains in progress. The active build entry point is
`build-linux-l3-d52.sh`; it preserves the accepted D45–D51 regression gates.
