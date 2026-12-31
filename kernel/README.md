# AERA — unified Rust-native x86-64 operating-system project

**For systems builders:** this is the kernel tree of AERA OS, a bare-metal
x86-64 operating system in Rust (`no_std`) for people who build kernels,
firmware, and low-level systems — and want the evidence in-tree, not just
the claims. It is bootable research software, **not a finished desktop OS
and not physical-PC certified**: it boots via Limine (UEFI) in QEMU, the
companion FerriFirm firmware does not yet hand off to it, and the latest
increments (D57–D75) are host-tested with no QEMU run claimed. The proof
so far: **242/242 kernel workspace host tests** at D75, Galvin 3/3,
FerriFirm host subcrates 51/51, D56 consolidation verifier PASS, and the
D55 QEMU guest runtime accepted at its recorded scope (98/98 then). A
passing host test is not QEMU acceptance, and QEMU acceptance is not
physical-PC certification.

**Current consolidation milestone: D56 — Unified Project Consolidation.**
**Latest source increment: D75 — shell first slice (`aera-sh`)**
(host-tested 2026-12-31, 242/242 workspace tests; no QEMU run claimed —
see `doc/LINUX-L3-D75-SHELL.md`). D74 added execve argv/envp
stack packing, D73 added signal
handler delivery, D72 added signals
(first slice), D71 added clone/vfork,
D70 added syscall-frame
parking/wait queues, D69 wait4/zombie retention, D68 fork, D67 pipes,
D66 console stdin, D65 the
per-process working directory, D64 long-name
creation, D63 completed
directory rename, D62 added
`mkdirat`/`rmdir`, D61 `renameat2` for
regular files, D60 `unlinkat`, D59 the first
directory-mutation slice (`O_CREAT`/`O_EXCL`/`O_TRUNC`), D58 FAT32
cluster allocation/file growth, and D57 process-owned file/directory
handles.

This directory is the single authoritative AERA source tree. It contains one
Cargo workspace, one kernel source tree, the ABI/QRE/Linux-ABI crates, the
active D53–D55 acceptance runners, the shared ELF/FAT32 fixtures, architecture
documentation, milestone history, source-lineage patches and recovered runtime
evidence. It is not a collection of separate milestone projects.

Start here:

- `AERA-README.md` — architecture, project scope and milestone history
- `doc/PROJECT-STATUS-AND-INTEGRATION.md` — D56 source reconciliation,
  verification ledger, known omissions and canonical build path
- `doc/CONSOLIDATED-ROADMAP.md` — next development stages
- `D56-CONSOLIDATION-REPORT.md` — exact D55-to-unified source comparison and
  D56 acceptance scope
- `build-linux-l3-d55.sh` — current comprehensive Fedora 45 regression runner
- `scripts/verify-d56-consolidation.sh` — static single-project integrity check

## Current verified state

D55 guest runtime and workspace tests are accepted at the supplied scope:
98/98 tests passed; the guest completed the D53 finalizer order and dispatch,
injected a CPL3 invalid-opcode fault, contained vector 6, reaped PID 13, drained
the input services, entered BSP idle and resumed after a hardware IRQ. The
separate post-QEMU host disk-verifier transcript was not supplied and remains
an explicit outstanding evidence item. See `evidence/D55/`.

D56 is a source consolidation milestone, not a new kernel feature milestone.
No Rust kernel implementation was rewritten as part of this consolidation.
The D55 runner remains the canonical full Fedora 45 build/test/QEMU path until
a later milestone replaces it.

## Build and verify on Fedora 45

```bash
bash scripts/verify-d56-consolidation.sh
bash build-linux-l3-d55.sh
```

The second command runs formatting, workspace tests, the bare-metal release
build, fresh UEFI ISO creation, four-vCPU QEMU regressions and the host-side
post-QEMU disk verifier. Preserve executable permissions on all build scripts.

The R7 ISO and OVMF variable template are retained because the D55 runner uses
them as its boot-media seed. The user's older persistent `aera-data.img` /
`aera-disk.img` was not present in the recovered archives and is not fabricated
or replaced by the deterministic D55 test disk. FerriFirm remains a separate
project and is intentionally not included.
