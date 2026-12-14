# Linux ABI L3-D — D45 PT_DYNAMIC and RELATIVE relocation

## Purpose

D45 replaces the D44 handoff-only interpreter fixture with an ELF interpreter
that contains a real `PT_DYNAMIC` table and a `DT_RELA` relocation. The kernel
parses the dynamic table, validates the relocation table against file-backed
`PT_LOAD` memory, maps the ET_DYN interpreter, and applies the relocation to a
writable user mapping before the interpreter starts.

## Implemented path

- The VFS-backed `ET_EXEC` main image contains both `PT_INTERP` and
  `PT_DYNAMIC`. Its dynamic table terminates with `DT_NULL` and declares no
  relocations.
- `/AERALD.SO` is an `ET_DYN` interpreter with separate RX, R, and RW
  `PT_LOAD` segments plus `PT_DYNAMIC`.
- The interpreter dynamic table contains `DT_RELA`, `DT_RELASZ`,
  `DT_RELAENT`, and `DT_NULL`.
- The single ELF64 Rela record is symbol-free `R_X86_64_RELATIVE`, targeting
  interpreter-relative address `0x3000` with addend `0x1234`.
- At fixed load bias `0x40000000`, the loader writes
  `0x40001234` to `0x40003000` using an address-space-owned writable user page.
- The interpreter reads that relocated value, validates the initial auxv,
  and only then transfers to the main executable through `AT_ENTRY`.
- The main executable emits the D45 PASS marker and exits; the same process
  must be reaped. Host verification checks the ELF metadata, relocation record,
  and four-cluster FAT32 chain independently.

## Relocation contract and rejection policy

D45 currently accepts only `R_X86_64_RELATIVE` with symbol index zero. It
requires one bounded `PT_DYNAMIC`, a terminating `DT_NULL`, a complete
`DT_RELA`/`DT_RELASZ`/`DT_RELAENT` tuple, 24-byte Rela entries, aligned targets
inside writable `PT_LOAD` memory, and file-backed relocation-table bytes.
Unsupported dynamic tags are rejected. In particular, `DT_NEEDED`, symbol
tables, PLT relocations, `GLOB_DAT`, `JUMP_SLOT`, TLS relocations, and unknown
loader directives are not silently ignored.

## Fedora 45 acceptance gate

```bash
bash build-linux-l3-d45.sh
```

The gate runs formatting, workspace tests, release build, UEFI ISO
reconstruction, four-vCPU QEMU, previous L2/L3 regressions, D43 static VFS
execution, the D45 dynamic-table/relocation/interpreter test, process
exit/reaping, fatal-marker checks, and post-QEMU disk verification.

Required new serial markers:

```text
[LINUX-ABI] PASS: PT_DYNAMIC parsed; 1 R_X86_64_RELATIVE relocation(s) applied at bias 0x40000000.
AERA Linux ABI L3-D: PT_DYNAMIC + RELATIVE relocation + PT_INTERP PASS
```

Final gate marker:

```text
AERA Linux ABI L3-C + D45 PT_DYNAMIC/RELA ACCEPTED in QEMU.
```

The script creates a new disk at `aera-linux-l3-d-d45-data.img`; it does not
reuse or overwrite the D44 disk. An alternate new image may be selected with
`AERA_D45_DATA_DISK=/path/to/new-disk.img`.

## Limits

D45 is a real but intentionally bounded dynamic-relocation stage, not a
complete dynamic linker. It does not yet resolve symbols or load dependencies:
`DT_NEEDED`, symbol lookup, `R_X86_64_GLOB_DAT`, `R_X86_64_JUMP_SLOT`, PLT,
multiple shared objects, ET_DYN main executables, TLS relocations, ASLR, real
`ld-linux`, and glibc remain future work. The VFS limits documented by L3-C
and D43 remain unchanged.

## Status

Accepted by the user's Fedora 45 four-vCPU QEMU run on 2026-11-28. The supplied
terminal output reports release build, ISO reconstruction, D45 runtime marker,
process exit/reaping and post-QEMU disk fixture verification. The uploaded
serial log showed the PT_DYNAMIC/RELA and interpreter handoff markers and no
`FATAL` marker. D46 extends this accepted baseline.
