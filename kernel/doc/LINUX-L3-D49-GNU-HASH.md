# Linux ABI L3-D49 — bounded GNU hash metadata validation

## Goal

D49 extends the accepted D48 dynamic dependency path with validation of the
ELF64 `DT_GNU_HASH` index. It cross-checks GNU hash metadata against the
existing SysV `DT_HASH` symbol-count baseline before symbol exports or
relocations are trusted.

## Implemented source behavior

- Parses one `DT_GNU_HASH` dynamic tag per symbol-bearing main/dependency image.
- Bounds bucket count to 128, bloom words to 8, and dynamic symbol indexes to
  the existing 128-symbol ceiling.
- Validates `symoffset`, power-of-two bloom geometry, bloom shift, bucket starts,
  file-backed chain entries, chain termination, symbol-name termination, GNU
  djb2 hash values, bucket assignment, bloom-filter bits, and duplicate chain
  membership.
- Keeps `DT_HASH` as the authoritative bounded symbol-count source and requires
  the GNU index to be present alongside it for D49 symbol-bearing objects.
- Runs the same validation for the ET_EXEC main image and each ET_DYN dependency.
- Preserves D48 dependency-side RELATIVE/GLOB_DAT/JUMP_SLOT execution and the
  D45 interpreter/RELATIVE regression.

## Fixture and host-side checks

The D49 fixture adds GNU hash metadata to the existing `/D48MAIN.ELF` main image, AERALIB.SO and
AERASEC.SO. It exercises a valid empty GNU index for a main image with only
undefined imports, a one-symbol export index, and a second dependency whose
exported symbol starts after an undefined dynsym entry. The independent FAT32
verifier checks the exact fixture bytes, GNU hash headers, symbol offsets,
buckets and chain terminal bits.

The assistant-side source preparation ran Python syntax checks, shell syntax
checks, fixture assembly/comparison, GPT/FAT32 image generation and the host
verifier. These are not Rust compilation or QEMU acceptance. The available
assistant environment does not provide the Fedora 45 Rust/QEMU toolchain.

## Fedora 45 acceptance gate

From the extracted `AERA-NMI-D48` directory, run the normal complete workflow:

```bash
bash build-linux-l3-d49.sh
```

The script regenerates and verifies the default D49 disk from the current
fixtures, formats/tests the workspace, builds the release kernel, creates a
fresh UEFI ISO from that build, boots four-vCPU QEMU, checks D48/D45/L2/L3
regressions, and verifies the disk after the guest run. The known host-side
workspace test-binary `Permission denied (os error 13)` case is reported
separately; other workspace test failures remain fatal.

Required new guest marker:

```text
[LINUX-ABI] PASS: D49 validated bounded DT_GNU_HASH bloom, bucket and chain metadata against DT_HASH symbols.
AERA Linux ABI L3-D49: GNU hash validation + dependency RELATIVE + GLOB_DAT + JUMP_SLOT PASS
```

## Explicit limits

D49 is dual-index validation, not a general GNU-hash dynamic linker. SysV
`DT_HASH` remains required for symbol-count discovery. GNU-hash-only objects,
GNU hash as the sole lookup/index path, symbol versions (`DT_VERSYM`,
`DT_VERDEF`, `DT_VERNEED`), symbol interposition, weak fallback, constructors
and destructors, lazy PLT, COPY/TLS relocations, ET_DYN main executables,
ASLR, `ld-linux`, and glibc remain unsupported. D48's dependency graph and
relocation bounds remain unchanged.

## Status

D49 is a source candidate only. Host fixture and script checks passed in the
assistant preparation environment; Fedora 45 Rust workspace/build and QEMU
runtime acceptance are pending the user's run.
