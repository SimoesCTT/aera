# Linux ABI L3-D48 — dependency-side ELF RELA relocation

## Goal

D48 extends the accepted D47 bounded dependency graph so that shared objects
are relocated themselves, not merely loaded and used as export providers.
Every dependency is mapped first; the complete export table is then available
before any dependency-side symbol relocation is applied.

## Implemented behavior

- Reuses D47's bounded VFS-backed `ET_DYN` dependency graph, duplicate
  coalescing, active-ancestry cycle rejection, deterministic 16-MiB slots,
  aggregate function exports and address-space rollback.
- Applies dependency-side `R_X86_64_RELATIVE` records using the object's load
  bias and signed addend.
- Applies dependency-side `R_X86_64_GLOB_DAT` and
  `R_X86_64_JUMP_SLOT` records using the fully loaded graph's export table.
- A defined function symbol binds to its own object after executable-segment
  validation. An undefined global/weak function symbol resolves through the
  graph-wide export table. Undefined local symbols, missing symbols, unsupported
  symbol kinds/visibility, unsupported relocation types, misaligned targets
  and targets outside writable `PT_LOAD` memory fail closed.
- Relocation pass ordering is deterministic: graph discovery order, then
  relocation-table order within each object. Main-image relocations follow the
  dependency relocation pass.
- Any dependency relocation failure destroys the partially constructed user
  address space before returning the error.

## FIX1 — regression launch-path correction (2026-11-28)

The first Fedora 45/QEMU attempt built the kernel and ISO and passed the
existing L2-B and L3-C workloads, but emitted no D43/D45/D47/D48 loader
markers. Source inspection identified the cause: `doc/linux-l2-b-child.S`
still execve'd `/bin/aera-d46-dynamic-test`. The D48 image no longer contains
`/D46MAIN.ELF`, so the dynamic regression chain was never entered.

FIX1 changes only that child fixture's second execve target to
`/bin/aera-d48-dynamic-test` (which maps to `/D48MAIN.ELF`). The child still
first runs after the L2-B parent has verified failed-execve preservation and
VFS-backed static image replacement. D48 then runs its dependency relocation
fixture and execve's the existing D45 regression, all in the same PID. The
build gate now reassembles `linux-l2-b-child.S` and compares the result with
the checked-in `.bin`, preventing this stale-path drift from recurring.

This is a source-level correction only. It does not establish that D48
relocations pass at runtime. Re-run `bash build-linux-l3-d48.sh` on Fedora 45;
acceptance remains pending until the full D43/D45/D47/D48 markers, process
reaping and post-QEMU disk verifier all pass.

## FIX2 — stale data-disk correction (2026-11-28)

The subsequent FIX1 QEMU attempt still showed only L2-B/L3-C and no D43/D45/
D47/D48 loader markers. The serial log showed PID 13 completed L2-B and exited;
it did not show a dynamic-loader failure. Inspection of the shipped
`aera-linux-l3-d-d48-data.img` with `verify-linux-l3-d48-disk.py` failed because
the on-disk `/L2BCHLD.ELF` did not match the FIX1 child fixture. The build script
had only created the disk when it was absent, so the stale pre-FIX1 image was
silently reused. This is the actual reason the FIX1 runtime chain was not
entered; the earlier claim that FIX1 alone repaired the complete launch path
was incomplete.

FIX2 always creates the default D48 disk in a temporary sibling directory,
verifies the exact FAT32 file bytes and cluster chains, and only then replaces
the stale default disk. An explicitly selected disk is never overwritten and
must pass the same verifier before the build proceeds. The build script then
creates a fresh D48 ISO using the just-built release kernel and performs the
four-vCPU QEMU acceptance sequence. If workspace test binaries compile but
cannot execute due to the host's `Permission denied (os error 13)`, that exact
host restriction is reported separately and runtime acceptance continues;
other test failures remain fatal.

## D48 end-to-end fixture

`D48MAIN.ELF` names `AERALIB.SO` and `AERASEC.SO`. `AERASEC.SO` has its own
`PT_DYNAMIC`/`DT_RELA` table and a separate writable `PT_LOAD` target segment.
It contains:
1. `R_X86_64_GLOB_DAT` for `aera_dep_probe` into slot `0x3000`;
2. `R_X86_64_JUMP_SLOT` for `aera_dep_probe` into slot `0x3008`;
3. `R_X86_64_RELATIVE` into slot `0x3010`, producing the address of its own
   function at `bias + 0x1000`.

The guest invokes the second dependency. It calls through both symbol-relocated
slots (executing the first dependency's function twice) and checks the relative
pointer before returning. The main image also resolves and calls the second
dependency's exported function. This makes all three dependency-side relocation
kinds observable in guest execution rather than merely parsed.

## Acceptance gate

Run on Fedora 45:

```bash
bash build-linux-l3-d48.sh
```

The gate rebuilds the D48 main/dependency fixtures, formats and tests the
workspace, builds the release kernel, reconstructs the UEFI ISO, boots four
vCPUs in QEMU, checks D45/D47/L2/L3 regressions, checks the D48 dependency
relocation markers, and verifies the independent GPT/FAT32 fixture image.

Required markers:

```text
[LINUX-ABI] PASS: D48 dependency graph resolved 2 unique object(s), 2 exported function(s); duplicate references coalesced and cycles rejected.
[LINUX-ABI] PASS: D48 applied 1 R_X86_64_RELATIVE and 2 GLOB_DAT/JUMP_SLOT relocation(s) inside dependency objects.
[LINUX-ABI] PASS: D48 resolved 3 main-image symbol relocation(s) (GLOB_DAT/JUMP_SLOT) across the dependency graph.
AERA Linux ABI L3-D48: dependency RELATIVE + GLOB_DAT + JUMP_SLOT PASS
AERA Linux ABI L3-D48 dependency-side RELA ACCEPTED in QEMU.
```

## Bounds and explicit non-goals

D48 retains D47 limits: at most four unique root-level `ET_DYN` objects and
four dependency levels; SysV `DT_HASH`; at most 128 symbols per object
and 32 aggregate exports; fixed deterministic slots; function symbols only;
and RELA relocation types `RELATIVE`, `GLOB_DAT`, and `JUMP_SLOT`.

It does not implement dependency constructors (`DT_INIT`/`DT_INIT_ARRAY`),
destructors, GNU hash (added as a D49 metadata validation layer), symbol versions, full ELF interposition or weak-symbol
fallback, `DT_NEEDED` search paths, lazy PLT binding, COPY/TLS relocations,
`ET_DYN` main executables, ASLR, multiple namespaces, real `ld-linux`, glibc,
or Fedora userspace. It is not a production dynamic linker.

## Status — accepted in the user's Fedora 45 QEMU run (2026-11-28)

The user's FIX2 run rebuilt the release kernel and fresh UEFI ISO, booted four
vCPUs for the 90-second harness window, and reached the D48 dependency-side
RELA acceptance gate. Serial evidence confirms two unique dependency objects,
three main-image symbol relocations, one dependency-side RELATIVE plus two
GLOB_DAT/JUMP_SLOT relocations, execution of the dependency functions, the
D45 interpreter/RELATIVE regression, L3-A/B/C regressions, and exit/reaping of
PIDs 13 and 14. The host verifier confirmed persistent WRITE.TXT and the
VFS-backed ELF/FAT32 fixtures.

The workspace test runner compiled the tests but Fedora denied execution of
the generated ABI test binary (`Permission denied`, os error 13). This is a
separate host test-execution blocker; workspace unit tests are not recorded as
passed. QEMU runtime and disk acceptance are established for D48. The uploaded
serial log is `serial(20261128-153207).log`.
