# Linux ABI L3-D — D46 bounded DT_NEEDED and dynamic symbol resolution

## Purpose

D46 extends the D45 PT_DYNAMIC/DT_RELA loader with one persistent-VFS-backed
ET_DYN dependency and eager resolution of two x86-64 RELA relocation types:
`R_X86_64_GLOB_DAT` and `R_X86_64_JUMP_SLOT`. D45's symbol-free
`R_X86_64_RELATIVE` interpreter relocation remains a required regression.

## Implemented path

1. The L2-B child replaces itself with `/bin/aera-d46-dynamic-test`, resolved
to `/D46MAIN.ELF` on the mounted FAT32 root.
2. The D46 ET_EXEC main image contains PT_INTERP `/AERALD.SO`, PT_DYNAMIC,
one DT_NEEDED entry naming `AERALIB.SO`, DT_HASH/DT_STRTAB/DT_SYMTAB metadata,
and two DT_RELA records.
3. The loader bounds the SysV DT_HASH bucket/chain table, symbol count,
string table, symbol table, dependency name and relocation table against
file-backed PT_LOAD bytes. It accepts exactly one root-level dependency.
4. `/AERALIB.SO` is loaded as ET_DYN at fixed bias `0x50000000`. Its one
exported global STT_FUNC symbol `aera_dep_probe` is collected into a bounded
kernel-side export table.
5. The main image's undefined global function symbol is resolved by exact
name. The loader eagerly writes the resolved address to both writable main
image relocation targets: one GLOB_DAT and one JUMP_SLOT.
6. The main image reads back the GLOB_DAT result, calls the JUMP_SLOT result,
and the dependency function writes its execution marker. The main image then
prints the D46 PASS marker and execves the D45 test image.
7. The D45 interpreter still applies its R_X86_64_RELATIVE relocation, checks
auxv, transfers to the D45 main executable, and exits. The process must be
reaped. The host verifier checks both D46 ELF files and FAT32 chains after QEMU.

## Strict bounds and rejection policy

- Exactly one DT_NEEDED dependency, loaded from the FAT32 root directory.
- Exactly one ET_DYN dependency, fixed load bias `0x50000000`.
- SysV DT_HASH only; 1–128 dynamic symbols, at most 32 collected exported
  global functions, and symbol names shorter than 64 bytes.
- DT_STRTAB is limited to 4096 bytes; DT_SYMENT must be 24 bytes.
- Only default/protected global or weak function exports are collected; the
  main image may reference undefined global/weak function symbols.
- Only RELA R_X86_64_RELATIVE (symbol index zero), R_X86_64_GLOB_DAT and
  R_X86_64_JUMP_SLOT are accepted in the main executable. Relocation targets
  must be aligned and wholly inside writable main PT_LOAD memory.
- Dependency-side relocations, nested DT_NEEDED, multiple dependencies,
  unresolved symbols, unsupported dynamic tags and unsupported relocation
  types fail closed.
- The dependency is required to have an executable entry point and the
  supported exported function must reside in an executable PT_LOAD segment.

## Fedora 45 acceptance gate

```bash
bash build-linux-l3-d46.sh
```

The script performs fixture reproducibility checks, `cargo fmt`, workspace
tests, release kernel build, ISO rebuild, four-vCPU QEMU, all previous L2/L3
regressions, D46 dependency loading and both symbol relocation checks, the D45
RELATIVE/interpreter regression, process exit/reaping, and post-QEMU FAT32 disk
verification.

Required D46 serial markers:

```text
[LINUX-ABI] PASS: D46 loaded one VFS dependency /AERALIB.SO at 0x50000000 (1 PT_LOAD segment(s), 1 exported function(s)).
[LINUX-ABI] PASS: D46 resolved 2 symbol relocation(s) (GLOB_DAT/JUMP_SLOT) from one DT_NEEDED object.
[D46] dependency function executed
AERA Linux ABI L3-D46: DT_NEEDED + GLOB_DAT + JUMP_SLOT PASS
```

Final acceptance marker:

```text
AERA Linux ABI L3-C + D46 DT_NEEDED/GLOB_DAT/JUMP_SLOT ACCEPTED in QEMU.
```

A new disk is generated at `aera-linux-l3-d-d46-data.img`; it does not
overwrite the D45 disk. An alternate new disk may be selected with
`AERA_D46_DATA_DISK=/path/to/new-disk.img`.

## Explicit limitations

D46 is not a general-purpose ELF dynamic linker. It does not implement GNU
hash, symbol versioning, dependency search paths, multiple shared objects,
recursive DT_NEEDED, weak-symbol fallback, lazy PLT binding, COPY relocations,
TLS relocations, ET_DYN main executables, ASLR, relocation processing inside
the dependency, real `ld-linux`, or glibc. The current PT_INTERP is still the
small AERA test interpreter, not Fedora's dynamic loader. General argv/envp,
file-backed mmap, and the previously documented FAT32/VFS limitations remain
unchanged.

## Status

D46 source candidate. The shell script syntax, Python fixture generation,
assembly fixture reproducibility, and host-side D46 fixture bytes/FAT32 chain
checks were checked in the assistant environment. A Rust toolchain is not
available in that environment, so `cargo fmt`, workspace tests, release
compilation, QEMU execution, serial-log checks and post-QEMU persistence must
be completed on the Fedora 45 host before acceptance.

## D46 build correction — 2026-11-28

The first Fedora 45 build exposed a Rust ownership error in the dependency
load diagnostic: `ExportTable` was moved into `dep_exports` and its `len`
field was then referenced by the following log statement. The corrected
source snapshots `table.len` into `exported_functions` before moving `table`,
then logs the saved count. This is a compile-only correction; it does not
change the loader's accepted ELF metadata, relocation behavior, fixture, or
acceptance criteria. Re-run the complete build script from the corrected
source package; D46 remains a candidate until all gates pass.
