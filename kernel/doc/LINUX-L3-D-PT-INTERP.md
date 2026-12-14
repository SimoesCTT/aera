# Linux ABI L3-D — PT_INTERP handoff (D44 accepted)

## Purpose

D44 advances the D43 VFS-backed executable path from a static-only child to a
bounded ELF interpreter handoff. The exec path reads both the main executable
and its interpreter from the persistent FAT32 VFS, maps them into one new user
address space, builds a Linux-style initial stack, and begins execution at the
interpreter entry. The interpreter fixture validates the auxiliary vector and
jumps to the main executable's `AT_ENTRY`.

## Implementation

- `/bin/aera-l2b-child` still resolves to `/L2BCHLD.ELF`; this static `ET_EXEC`
  runs first and prints the L2-B regression marker, preserving D43 coverage.
- That child then calls `execve("/bin/aera-d44-interp-test", [], [])`.
- The main image resolves to `/D44MAIN.ELF`, is `ET_EXEC`, and contains one
  absolute, NUL-terminated `PT_INTERP` path: `/AERALD.SO`.
- `/AERALD.SO` resolves through the VFS to an `ET_DYN` interpreter image.
  D44 maps it at the fixed load bias `0x40000000` in the same address space as
  the main executable.
- The initial stack contains `argc=0`, empty `argv`/`envp`, and these auxv
  entries: `AT_PHDR`, `AT_PHENT`, `AT_PHNUM`, `AT_PAGESZ`, `AT_BASE`,
  `AT_ENTRY`, and `AT_NULL`.
- The interpreter fixture checks the expected values (`AT_PHDR=0x400040`,
  `AT_PHENT=56`, `AT_PHNUM=2`, `AT_PAGESZ=4096`, `AT_BASE=0x40000000`) and
  transfers to `AT_ENTRY=0x401000`. The main image emits the D44 PASS marker
  and exits; the existing process cleanup path must reap the same PID.
- Both ELF images are bounded to 16 KiB and read sequentially through the
  existing BSP-serialized VFS scratch buffer. The new address space is rolled
  back if the main image, interpreter, or initial stack cannot be completed.

## Acceptance gate

Run on the Fedora 45 host:

```bash
bash build-linux-l3-d.sh
```

The gate checks formatting, workspace tests, release build, ISO reconstruction,
all previous L2/L3 regression markers, the static D43 VFS child, the PT_INTERP
handoff marker, exact process exit/reap, absence of process/scheduler/PCB fatal
markers, and post-QEMU FAT32 disk/ELF fixture verification.

Expected D44 serial markers:

```text
[LINUX-ABI] PASS: PT_INTERP /AERALD.SO loaded at 0x40000000; AT_ENTRY=0x401000 placed on initial stack.
AERA Linux ABI L3-D: PT_INTERP handoff + AT_ENTRY PASS
```

Final build marker:

```text
AERA Linux ABI L3-C + D44 PT_INTERP HANDOFF ACCEPTED in QEMU.
```

## Explicit limits

This is an interpreter-entry proof, not yet a usable glibc dynamic-linker
implementation. The D44 main image and interpreter fixture deliberately omit
`PT_DYNAMIC`; D44 does not process dynamic tables or relocations. The
interpreter fixture is a small static `ET_DYN` image, not `ld-linux`. The load
bias is fixed (no ASLR). Only one `PT_INTERP` path is accepted; nested
interpreters are rejected. `ET_DYN` main executables, `DT_NEEDED`, symbol
resolution, REL/RELA relocations, TLS relocations, shared libraries, glibc,
non-empty `argv`/`envp`, and general executable permissions remain unsupported.
The FAT32/VFS limits from L3-C/D43 remain in force.

## Status

Accepted by the user's Fedora 45 host-QEMU run on 2026-11-28. The user's
terminal output confirms release build, ISO reconstruction, D43/D44 process
exit/reap, persistent WRITE.TXT verification and exact VFS ELF/FAT32 fixture
verification. The uploaded serial log contains the PT_INTERP/AT_ENTRY PASS
marker and no PCB/process/scheduler fatal markers. D45 supersedes this
handoff-only implementation with PT_DYNAMIC and RELATIVE relocation support.
