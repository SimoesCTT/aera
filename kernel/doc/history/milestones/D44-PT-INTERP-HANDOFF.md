# D44 — PT_INTERP interpreter handoff

Date: 2026-11-28

Status: ACCEPTED by the user-supplied Fedora 45 QEMU run on 2026-11-28.

D44 preserves the D43 static VFS-backed child test, then performs a second
`execve` of a VFS-backed `ET_EXEC` main image containing `PT_INTERP`. The loader
reads the absolute interpreter path from the main ELF, loads a bounded `ET_DYN`
interpreter at fixed base `0x40000000` into the same address space, and builds a
minimal Linux initial stack with `AT_PHDR`, `AT_PHENT`, `AT_PHNUM`, `AT_PAGESZ`,
`AT_BASE`, `AT_ENTRY`, and `AT_NULL`.

The test interpreter validates the auxv values and jumps to the main entry at
`0x401000`. The main image emits `AERA Linux ABI L3-D: PT_INTERP handoff +
AT_ENTRY PASS` and exits. The build gate requires the original static VFS exec
marker, the D44 marker, process exit/reap for the same PID, all previous L2/L3
regressions, and host-side disk/ELF fixture verification.

The implementation deliberately does not support `PT_DYNAMIC`, dynamic
relocations, `DT_NEEDED`, symbol lookup, shared libraries, a real `ld-linux`,
ET_DYN main executables, ASLR, or glibc. This milestone proves the ELF
interpreter handoff contract only.

User-supplied acceptance evidence: release build and UEFI ISO reconstruction
completed; four-vCPU QEMU reached the D44 acceptance marker; the D43 static
VFS child and D44 interpreter/main process exited and were reaped; host-side
WRITE.TXT persistence and ELF/FAT32 fixture verification passed. The uploaded
serial log includes the PT_INTERP/AT_ENTRY marker and has no PCB corruption,
process fatal, or scheduler fatal marker. The QEMU run ended by timeout's
SIGINT after the test window, which the build gate treats as expected.

D44's scope remains intentionally historical: interpreter handoff only, no
PT_DYNAMIC or relocations. D45 supersedes it with PT_DYNAMIC/DT_RELA support.
