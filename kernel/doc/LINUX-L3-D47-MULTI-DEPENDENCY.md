# Linux ABI L3-D47 — bounded multi-dependency ELF loading and linker hardening

## Goal and implementation boundary

D47 extends the D45/D46 VFS-backed ELF path from one `DT_NEEDED` object to a
bounded dependency graph. The main image remains `ET_EXEC` with the AERA test
`PT_INTERP`; dependencies are root-level `ET_DYN` objects loaded from the
persistent FAT32 VFS.

## Implemented loader behavior

1. Parse up to four `DT_NEEDED` entries from the main image and from each
   dependency. Resolve every dependency name through the bounded file-backed
   `DT_STRTAB` range; reject path separators, empty names, unterminated names,
   invalid UTF-8 and names exceeding the fixed bound.
2. Discover the graph depth-first. A node is recorded before its outgoing
   edges are traversed. An edge to a node in the active recursion ancestry is
   rejected as a cycle. An edge to an already discovered but inactive node is
   treated as a duplicate reference, preventing a second load of the same
   object.
3. Complete graph discovery and metadata validation before mapping any
   dependency. Missing files, unsupported dependency interpreters, invalid
   symbol metadata, cycles and graph-bound violations therefore fail before
   dependency pages are installed.
4. Load each unique object once, in deterministic discovery order, at
   `0x50000000 + index * 0x01000000`. Every `PT_LOAD` must fit wholly inside
   its 16-MiB slot; segment permissions, file ranges, alignment, user bounds,
   stack exclusion and interpreter-reservation exclusion are checked.
5. Merge the supported exported function symbols into one bounded export
   table. Duplicate global function definitions across distinct dependencies
   are rejected rather than selected nondeterministically.
6. Resolve the main executable's eager `R_X86_64_GLOB_DAT` and
   `R_X86_64_JUMP_SLOT` records against the aggregate export table. Relocation
   targets must be aligned and lie wholly within writable main-image memory.
7. If dependency loading, export collection, main relocation, interpreter
   loading or stack installation fails, destroy the partially constructed
   address space. D45 `R_X86_64_RELATIVE`, interpreter auxv and handoff remain
   required regressions.

## D47 positive fixture

`D46MAIN.ELF` now names both `AERALIB.SO` and `AERASEC.SO`. `AERASEC.SO` also
names `AERALIB.SO`, creating a transitive duplicate edge. The graph must
therefore contain exactly two unique objects, not three loads. Three focused
Rust unit tests cover duplicate-edge coalescing, active-ancestry cycle rejection
and insertion of an unseen node; the positive guest fixture exercises the
transitive duplicate case. The main image
still resolves and calls `aera_dep_probe` from the first object. The second
object exports a distinct function and must be loaded in the second deterministic
slot. The host verifier independently checks the main image, both dependency
ELFs, their FAT32 chains and the persisted L3-B file.

## Bounds and fail-closed policy

- At most four unique dependency objects and four graph levels.
- Root-directory filenames only; no search paths, path traversal or subdirs.
- SysV `DT_HASH` only; 1–128 symbols per object, `DT_STRTAB` at most 4096 bytes,
  `DT_SYMENT` exactly 24 bytes, symbol names shorter than 64 bytes.
- At most 32 aggregate exported functions. Only supported default/protected
  global or weak `STT_FUNC` exports are collected. Duplicate export names
  across objects fail closed.
- Deterministic 16-MiB dependency slots; any segment escaping its slot fails.
- Dependency-side relocations and dependency `PT_INTERP` are unsupported.
  Main-image RELA support remains limited to `R_X86_64_RELATIVE`,
  `R_X86_64_GLOB_DAT` and `R_X86_64_JUMP_SLOT`.
- Unsupported dynamic tags, malformed metadata, unresolved symbols, duplicate
  exports, missing files, graph overflow and cycles fail closed.

## Fedora 45 acceptance gate

Run from the project root:

```bash
bash build-linux-l3-d47.sh
```

The gate checks fixture reproducibility, formatting, workspace tests, the
bare-metal release build, ISO reconstruction, four-vCPU QEMU, L2/L3 and D45
regressions, two unique dependency loads, transitive duplicate coalescing,
both D46 symbol relocation kinds, process exit/reaping and post-QEMU FAT32
fixture/persistence verification.

Required serial markers:

```text
[LINUX-ABI] PASS: D47 dependency graph resolved 2 unique object(s), 2 exported function(s); duplicate references coalesced and cycles rejected.
[LINUX-ABI] PASS: D47 resolved 2 symbol relocation(s) (GLOB_DAT/JUMP_SLOT) across the dependency graph.
[D47] dependency function executed
AERA Linux ABI L3-D47: multi-dependency graph + GLOB_DAT + JUMP_SLOT PASS
```

Final acceptance marker:

```text
AERA Linux ABI L3-C + D47 DT_NEEDED/GLOB_DAT/JUMP_SLOT ACCEPTED in QEMU.
```

A new D47 test disk is created at `aera-linux-l3-d-d47-data.img`. It does not
overwrite earlier D45/D46 disks. Set `AERA_D47_DATA_DISK=/path/to/new-disk.img`
to select a different new disk; an explicitly selected missing disk is an error.

## Not implemented

D47 is still a deliberately bounded linker, not a production ELF dynamic
linker. It does not implement GNU hash, symbol versioning, symbol interposition
rules, full weak-symbol fallback, lazy PLT binding, `DT_RPATH`/`DT_RUNPATH`,
`DT_SONAME`, dependency-side relocations, `R_X86_64_COPY`, TLS relocations,
`ET_DYN` main executables, ASLR, multiple namespaces, real `ld-linux`, glibc,
or Fedora userspace. The interpreter remains the AERA test interpreter.
General `argv`/`envp`, file-backed mmap and previously documented FAT32/VFS
limitations are unchanged.

## Status

D47 is a source candidate. Host-side fixture generation, shell syntax and
post-QEMU verifier fixture checks were exercised in the assistant container.
That environment has no Rust toolchain or QEMU, so no Rust build, workspace
test, ISO boot or guest acceptance is claimed. Fedora 45 host execution of
`bash build-linux-l3-d47.sh` is the acceptance authority.
