# D50 — bounded GNU-hash-only dynamic symbol metadata

## Goal

Remove the requirement that every dynamically linked ELF object carry a SysV
`DT_HASH` table. D50 derives the dynamic-symbol upper bound from the bounded
`DT_GNU_HASH` header, buckets and chain terminators, then validates the bloom
filter, bucket assignment, chain hashes and symbol-name references before the
existing D46/D48 relocation paths may consume the symbol table.

## Implementation

- `DT_HASH` remains supported as a legacy symbol-count source.
- When both hash formats are present, the GNU-derived count must equal the
  SysV `nchain` count; D49's dual-hash validation remains a regression.
- When `DT_HASH` is absent, `DT_GNU_HASH` supplies the bounded symbol count.
  The parser validates the GNU header geometry, bounds bucket starts and chain
  traversal to 128 symbols, derives the highest covered symbol index, checks
  that every indexed symbol is covered exactly once, and validates bloom bits,
  hash values, bucket assignment and NUL-terminated symbol names.
- The D50 `AERASEC.SO` fixture intentionally omits `DT_HASH` while retaining
  `DT_GNU_HASH`, `DT_STRTAB`, `DT_SYMTAB`, and dependency-side RELA records.
  `AERALIB.SO` and the main image retain dual-hash metadata to exercise D49
  compatibility in the same run.
- Dependency-side `R_X86_64_RELATIVE`, `GLOB_DAT`, and `JUMP_SLOT` behavior,
  graph traversal, duplicate coalescing, and D45 interpreter regressions remain
  enabled.

## Bounds and non-goals

The existing limits remain: four unique dependency objects/four levels, 128
symbols per object, 32 aggregate function exports, root-level dependency names,
fixed deterministic mapping slots, and eager RELA relocation. This does not add
symbol versions, GNU-hash lookup optimizations, constructors/destructors, weak
fallback, lazy PLT, COPY/TLS relocations, ET_DYN main executables, ASLR, a real
`ld-linux`, or glibc. The D50 fixture exercises GNU-hash-only metadata on a
shared object; the main executable continues to carry both hash formats.

## Fedora 45 acceptance

**Accepted:** the user's 2026-11-28 Fedora 45 four-vCPU run passed the GNU-hash-only `AERASEC.SO` dependency, D49 dual-hash regression, D48 dependency-side RELA, D45 interpreter, L2/L3 regressions, all 64 workspace tests, process exit/reaping, and post-QEMU disk/ELF/FAT32 verification. D50 is the accepted source/runtime baseline for D51.

The reproducible workflow is:

```bash
bash build-linux-l3-d50.sh
```

The script regenerates/verifies the GPT/FAT32 disk, reproduces assembly test
fixtures, formats and tests the workspace, builds the release kernel, creates
a fresh UEFI ISO, runs four-vCPU QEMU, checks D45/D48/D49/D50 and L2/L3
regression markers, and verifies the disk after QEMU exits. The known host
`Permission denied (os error 13)` test-binary execution case is reported as
blocked, not passed; unrelated test failures remain fatal.

The accepted Fedora 45 run supplied the required build, QEMU serial markers,
process exit/reaping and post-QEMU disk checks. The subsequent D51 work is
tracked separately in `LINUX-L3-D51-WORKLOAD-DRAIN.md`.
