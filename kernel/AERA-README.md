# AERA — Rust-native operating system

AERA is a bare-metal x86-64 operating system developed in Rust (`no_std`). Its kernel owns process execution, memory, scheduling, IPC, capabilities, storage, graphics and hardware. The deployment objective is debranded Fedora userspace running directly on AERA, with AERA replacing the Linux kernel. QEMU is the primary repeatable development/test environment; physical PCs are the real deployment target.

## Source layout

- `kernel/` — AERA kernel.
- `abi/` — native AERA ABI v4; syscall numbers and capability model remain stable.
- `linux-abi/` — separate Linux x86-64 ABI contract crate and Linux syscall definitions.
- `firmware/ferrifirm/` — Rust firmware project, built separately with its own linker script and toolchain.
- `quantum/` — AERA compute subsystem.
- `doc/` — architecture, roadmap, Linux ABI design notes, and the ELF/FAT32 fixtures used by the active regression runner.
- `doc/history/` — preserved historical milestone records, acceptance notes and technical design documents.
- `build-linux-l3-d52.sh` — the sole active Linux ABI build/acceptance entry point. Obsolete per-milestone build wrappers and duplicate runbooks have been removed from the source root.

## Current boot status

The supplied D37-C-R5 baseline boots AERA through UEFI → Limine. D37-C-R6 adds a dedicated guarded per-CPU NMI stack (TSS IST2) and an assembly-only NMI entry path. This D37-C-R7 source update adds a per-CPU assembly entry counter, a separate xAPIC NMI-delivery sender, and runtime acceptance that targets an online AP and the BSP. The AP test follows NMI entry with a maskable fixed IPI, so its acknowledgement demonstrates that execution resumed past IRETQ; both CPUs' IST2 pointers and canaries are checked. Fedora 45 formatting, workspace tests and release compilation passed. A freshly built UEFI ISO containing the exact R7 kernel was booted in four-CPU QEMU. Runtime acceptance PASSED: targeted AP and BSP vector-2 NMIs entered on guarded IST2 stacks; the AP resumed through IRETQ and acknowledged a subsequent fixed IPI; per-CPU entry counts and NMI stack canaries were verified. FerriFirm currently executes SEC → PEI → DXE validation/allocator checks and halts; it does not yet enter AERA. The Limine path must remain intact until a native FerriFirm handoff path passes the same acceptance suite.

## Build and test

On Fedora 45, use the pinned Rust toolchain and the existing scripts. The primary workspace commands are:

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo build --release --target x86_64-unknown-none
```

Run the existing QEMU and verifier scripts from the project root as documented in `doc/history/milestones/` and `scripts/`. FerriFirm has a separate build root:

```bash
cd firmware/ferrifirm
bash build_rom.sh
python3 verify.py
```

A successful build is not QEMU acceptance; QEMU acceptance is not physical-PC certification. Record those separately.

## Project invariants

Preserve AERA's scheduler, process/address-space isolation, capability ownership, IPC lifecycle, and TheLevel/CopperList resource model. Linux compatibility is a distinct ABI personality and must not replace AERA's native ABI. Ring 4 (“The Husk”) is a software isolation domain, not a hardware privilege ring.


## D37-C-R7 — Runtime NMI / IST2 acceptance (source status)

- Added `CpuLocal::nmi_entry_count` at the end of the `repr(C)` record; its assembly offset is derived with `offset_of!` and checked for displacement range and 64-bit alignment. Existing common-ISR scratch/restore offsets are unchanged.
- Split the early AP-transition NMI return stub from the full runtime NMI handler. Early tables remain GS-independent; the full handler performs only a locked GS-relative increment and `iretq`.
- Added a dedicated xAPIC NMI ICR sender using delivery mode `100b`, physical destination addressing, and bounded ICR delivery polling. The fixed-IPI sender is unchanged.
- Added AP and BSP runtime probes. The AP probe verifies the NMI count, then sends a D25 fixed wake IPI and waits for its acknowledgement to prove execution resumed after `iretq`. Both probes validate the selected CPU's IST2 pointer and canaries.
- **Verification state:** source changes made in this archive; not compiled or run here because the execution environment does not have the Rust toolchain. Run `cargo fmt --all`, verify with `cargo fmt --all -- --check`, run `cargo test --workspace`, build with `cargo build --release -p aera-kernel --target x86_64-unknown-none`, then rebuild the bootable image and run the QEMU acceptance test. Runtime NMI acceptance is complete for D37-C-R7; retain the `[SMP-NMI] PASS` serial evidence and ISO/kernel hashes with the milestone record.


## Linux ABI L1 and L2-A status

L1 was accepted on the user's Fedora/QEMU host on 2026-11-28: a static Linux x86-64 ELF used `getpid`, `write`, and `exit` through the Linux `SYSCALL` entry. The current source advances the test to L2-A: anonymous private `mmap`/`munmap`, `mprotect`, `brk`, and per-process FS-base `arch_prctl` (`ARCH_SET_FS`/`ARCH_GET_FS`). Run `bash build-linux-l2-a.sh` for formatting, workspace tests, release build, ISO reconstruction and QEMU acceptance. The L2-A source has not yet been compiled or runtime-accepted by the user.

L2-A is not full L2. `execve`, file-backed mappings, thread creation and remote TLB shootdown for Linux mappings remain open. L3 dynamic ELF/glibc loading and L4 Linux threading/futex/signals are also outstanding. Fedora userspace, Bash, coreutils, RPM and DNF are not yet running on AERA.


## Linux ABI compatibility progress (2026-11-28)

- **L1 source milestone:** static x86-64 ELF invokes Linux `getpid`, `write`, and `exit` through the architectural `SYSCALL` entry; user reported QEMU acceptance.
- **L2-A source milestone:** anonymous private `mmap`/`munmap`, `mprotect`, `brk`, and `ARCH_SET_FS`/`ARCH_GET_FS`; user reported QEMU acceptance.
- **L2-B:** constrained `execve` image replacement with an embedded static executable registry, PID preservation, old-address-space reclamation, and failed-lookup preservation; accepted by the user's FIX5 host-QEMU run.

These milestones are incremental Linux ABI compatibility on the AERA kernel, not a Linux kernel boot path. The L2-B embedded executable registry is not general VFS-backed execution; `argv`/`envp` packing, file-backed ELF loading, dynamic linking, clone/futex and Fedora userspace remain future work.

### Linux ABI L2-B log-driven correction (FIX1)

The first L2-B QEMU log reached Linux PID 12's `exit` syscall and then
double-faulted at `aera_process_exit_trampoline` while calling
`aera_process_exit_cleanup`. The shared trampoline obtains its cleanup stack
from RDI. The native AERA exit path populated RDI in its saved interrupt
frame, but the Linux SYSCALL exit path only switched RSP and jumped, relying
on an unspecified compiler register allocation. FIX1 explicitly moves the
cleanup-stack operand into RDI before switching RSP and entering the shared
trampoline. This is a source-level correction; rebuild and QEMU acceptance
must be rerun before L2-B can be marked accepted.

### Linux ABI L2-B log-driven correction (FIX2)

The FIX1 run removed the prior double fault: Linux PID 12 reached managed
exit cleanup. The new log then showed `ticks=0`, `dispatches=1`, and
`timer_preemptions=0`, followed by the scheduler benchmark's
`Process did not receive timer-driven scheduler service` rejection.
The process was a short-lived Linux ABI smoke-test workload, not one of
the two native processes whose timer-driven service is measured by that
benchmark. FIX2 marks both Linux ABI test processes as exempt from that
benchmark gate inside the process-creation manager transaction, before
either PID can be dispatched. Their normal address-space teardown,
process termination and reaping remain enabled. This is a source-level
correction only; compile, workspace tests and QEMU acceptance are still
required. L2-B remains unaccepted until the failed-`execve` preservation
and successful image-replacement markers are observed.

### Linux ABI L2-B selector correction and clean-up (FIX4/FIX5)

The FIX4 QEMU serial log confirmed the SYSRET selector correction. The GDT
layout is kernel code `0x08`, kernel data `0x10`, user data `0x1B`, and user
code `0x23`. `IA32_STAR` uses upper selector base `0x10`, because 64-bit
SYSRET derives SS from base + 8 and CS from base + 16. The captured Ring-3
return frames used `CS=0x23` and `SS=0x1B`; the loaded GDT and live TSS
validators passed. The L2-A memory/TLS regression marker passed, followed by
the L2-B failed-`execve` preservation and successful PID-preserving image
replacement markers. The test processes exited and were reaped, and the
input-broker replacement lifecycle continued afterward without a recorded
exception in the supplied serial log.

FIX5 removes the temporary FIX3 selected-IRET-frame tracing and verbose
FIX4 GDT descriptor dumps. It retains the functional selector correction,
loaded-GDT/active-selector/TSS validation, and SYSRET selector regression
assertions. The QEMU acceptance script now requires the stable GDT validation
marker instead of requiring diagnostic trace output. This is a source-only
clean-up package; Fedora 45 formatting, workspace tests, bare-metal build,
and the complete QEMU acceptance script must still be run locally.

At the time this FIX4 note was written, the supplied serial/debugcon logs did
not include the FIX5 build wrapper's final acceptance line. The subsequent
FIX5 host run supplied by the user reported `AERA Linux ABI L2-B ACCEPTED in
QEMU.`; the current status is recorded in the L2-B acceptance and L3-A update
below.


## Linux ABI L2-B acceptance and L3-A source update (2026-11-28)

The supplied FIX5 build output reports 55 workspace tests passed, a successful
bare-metal release build, successful UEFI ISO reconstruction, and the final
`AERA Linux ABI L2-B ACCEPTED in QEMU.` marker. L2-B is therefore recorded as
host-QEMU accepted for the constrained `execve` implementation described in
`LINUX-L2-B-BUILD.md`.

The current L3-A source update begins the filesystem/descriptor layer:

- Retains the validated FAT32 root mount after boot-time probing instead of
  dropping the mounted driver at the end of the probe scope.
- Adds serialized persistent-root `stat` and `read` access through the existing
  AERA `FileSystem` trait and FAT32 driver.
- Adds a bounded per-process Linux descriptor table (FDs 3–15; 0–2 remain
  reserved for standard streams).
- Implements Linux x86-64 `openat(AT_FDCWD, ..., O_RDONLY)`, `read`, and
  `close` for regular files on the persistent root. Every open creates a
  holder-bound AERA `ObjectType::File` capability with `READ` rights; every
  read revalidates that capability. Close releases it, and process teardown
  revokes remaining file capabilities.
- Keeps descriptors across `execve`, matching the default Linux inheritance
  rule. No close-on-exec flag is accepted yet.
- The first implementation is read-only: writable opens, `write` to files,
  directory-relative `openat`, `dup`, `lseek`, `fstat`, `newfstatat`, `readlink`,
  file-backed `mmap`, and dynamic ELF loading are not implemented.
- Persistent FAT32 access is serialized for the current BSP-only Ring-3
  scheduler. SMP filesystem concurrency is not claimed.

**Verification status:** this archive contains source changes only. The FIX5
L2-B results do not verify these L3-A changes. Run formatting, all workspace
tests, the bare-metal build, then boot with the self-generated GPT/FAT32 SATA
test fixture (or supply a compatible image through `AERA_DATA_DISK`) and confirm
`[LINUX-VFS] PASS`. A further Ring-3 Linux
`openat`/`read`/`close` smoke executable is still required before L3-A can be
called QEMU accepted.

## Linux ABI L3-A acceptance and initial L3-B source milestone (historical; superseded below)

The user-supplied L3-A serial/debugcon run reached the persistent FAT32 root
mount marker, read both deterministic FAT32 files (including the long filename),
and printed `AERA Linux ABI L3-A: openat/read/close PASS`. The same serial log
shows the L3-A process exited and was reaped. L3-A is recorded as accepted for
its read-only `openat`/`read`/`close` scope. The supplied debugcon file contains
raw PS/2 keyboard and mouse event diagnostics; the serial log is the relevant
filesystem acceptance evidence.

The L3-B source milestone adds bounded writes to existing FAT32 files:

- `BlockDevice` gains sector-write and flush operations, with safe failing
  defaults for devices that do not implement writes.
- AHCI adds `WRITE DMA EXT` with the command-header host-to-device direction bit
  and `FLUSH CACHE EXT` for Linux `fsync`.
- FAT32 adds checked read-modify-write for existing regular-file bytes and
  rejects directory writes, read-only files, invalid chains and invalid LBAs.
- Linux `openat` accepts `O_RDONLY`, `O_WRONLY` and `O_RDWR`; `write`, `lseek`,
  `dup` and `fsync` are implemented for process-owned descriptors. Duplicates
  share offsets while retaining separately revocable capability handles.
- A Ring-3 regression fixture exercises write, flush, seek, duplicate/shared
  offset behavior, close/reopen persistence and write-right rejection on a
  read-only descriptor. L2-A, L2-B and L3-A smoke markers remain required.

**Historical status at initial package creation:** L3-B was source-only at that point. Its subsequent Fedora 45 acceptance is recorded below. Run `bash build-linux-l3-b.sh` to reproduce the accepted gate. It creates a separate
`aera-linux-l3-b-data.img` fixture, preserving the existing L3-A image, and
requires the `AERA Linux ABI L3-B ACCEPTED in QEMU.` marker.

L3-B intentionally does not yet extend files or allocate FAT clusters. Writes
are bounded to the existing file size; no `O_CREAT`, `O_TRUNC`, append mode,
create/delete/rename, file-size updates, or cluster-chain growth is present.
Those operations are the next filesystem milestone. Filesystem dispatch remains
BSP-serialized, and dynamic ELF loading/glibc/Fedora userspace remain future
work.


## L3-B FIX1 run diagnosis and FIX2 instrumentation (historical; later accepted) (2026-11-28)

The supplied FIX1 run stopped during the deliberate VirtIO-GPU unexpected-
response recovery test. Debugcon progress markers prove the second PCI
bus-master-clear routine returned, but the serial log ends before the next
feature-negotiation success marker; AHCI and filesystem tests were not reached.
The exact stop between queue-memory clearing and feature renegotiation remains
unproven. FIX2 adds phase and per-DMA-page diagnostics without changing the
recovery path or acceptance criteria. The later FIX2 Fedora 45 run and D39
acceptance are recorded in the section below. See
`doc/LINUX-L3-B-FIX2-DIAGNOSTICS.md` for the historical diagnostics.


## Linux ABI L3-B acceptance and L3-C source milestone (2026-11-28)

The user-supplied Fedora 45 terminal output reports successful formatting, all
workspace tests (6 ABI + 12 kernel + 5 Linux ABI + 33 QRE tests), release kernel
build, UEFI ISO reconstruction, four-vCPU QEMU execution, post-shutdown
`WRITE.TXT` disk-image verification, and the final
`AERA Linux ABI L3-B ACCEPTED in QEMU.` marker. L3-B is accepted for its
documented bounded-write scope. The prior uploaded serial log also showed a
subsequent scheduler timer-preemption fatal after the L3-B process exited; that
separate scheduler issue is not covered by the L3-B filesystem acceptance
marker and must not be interpreted as fixed by this milestone.

L3-C source changes add:

- A fixed-layout 144-byte Linux x86-64 `struct stat` ABI record with compile-time
  unit assertions for size and important field offsets.
- `newfstatat(AT_FDCWD, path, statbuf, flags)` for regular files and directories
  on the persistent FAT32 root, including file type, permissions, size, allocated 512-byte
  block accounting, link-count convention and stable directory-entry inode.
- `AT_SYMLINK_NOFOLLOW` acceptance. Invalid/non-directory descriptors and unsupported flags
  return Linux `EBADF`/`ENOTDIR`/`EINVAL` errors; user stat-buffer validation occurs before the
  kernel writes the structure.
- `readlink` path resolution with Linux `ENOENT` for missing paths and `EINVAL`
  for existing ordinary FAT32 nodes. FAT32 symlinks are not implemented.
- Ring-3 regression coverage for regular-file and root-directory metadata, inode
  presence, size/block values, missing paths, invalid pointers, unsupported
  dirfd/flags, `AT_SYMLINK_NOFOLLOW`, and readlink error behavior. L2-A, L2-B,
  L3-A and L3-B regressions remain required.

**L3-C verification status: accepted in the supplied Fedora 45 QEMU run.**
The D42 run completed the release build and ISO reconstruction, printed the
L3-A/L3-B/L3-C guest markers, exited and reaped PID 14, passed the host-side
L3-B `WRITE.TXT` persistence check, and printed
`AERA Linux ABI L3-C ACCEPTED in QEMU.` The serial trace also shows distinct
per-process kernel-stack ranges and no PCB/stack or scheduler fatal marker.
This validates the D42 process-stack isolation candidate along the previously
failing process-exit path; it is not a proof against all concurrency/lifetime
bugs. See `doc/history/milestones/D42-PROCESS-STACK-ISOLATION.md`.

Known limits: FAT32 symlinks do not exist in this VFS slice; timestamps are
reported as zero until FAT timestamp export is implemented; only `AT_FDCWD` is
supported; directory descriptors, `AT_EMPTY_PATH`, file growth/allocation,
directory mutation, file-backed mappings and dynamic ELF loading remain future
work. Filesystem access remains BSP-serialized.

## D41 — process-table corruption investigation (2026-11-28)

The latest D41 trace run caught the first invalid entry earlier than the
previous PID-zero scheduler snapshot. PID 12 was reaped from slot 1 and its
post-reap audit passed. During PID 13 termination, slot 1 had unexpectedly
become occupied again with PID 0 / raw state 0. The L3-C PID 14 fixture did
not run in this attempt; therefore the host verifier found the original
`AERA FAT32 INIT FILE OK` payload. This is an early kernel abort, not evidence
of a FAT32 write regression.

Source inspection found each 16 KiB writable kernel stack embedded inside its
`ProcessControlBlock`; the D41 trace showed the stack base equal to the PCB
object address. D42 separates the fixed per-process stack pool from the
`Option<ProcessControlBlock>` table, clears stacks on allocation/reaping,
rejects reaping an active stack, audits stack/PCB and stack/stack overlap, and
checks Linux SYSCALL frames against their current process stack. This removes
a concrete aliasing hazard but remains a source-level candidate fix until
verified on Fedora 45. See
`doc/history/milestones/D41-PROCESS-TABLE-CORRUPTION-TRACE.md` and
`doc/history/milestones/D42-PROCESS-STACK-ISOLATION.md`.

Historical D40 status (superseded): L3-C was pending while D40/D41 diagnosed
the scheduler/process-table failure. The D42 Fedora 45 run subsequently
reached `AERA Linux ABI L3-C ACCEPTED in QEMU.`, confirmed post-QEMU
`WRITE.TXT` persistence, and completed the PID 14 exit/reap path without the
former PCB/stack or scheduler fatal marker.


## D43 — VFS-backed static ELF execution (2026-11-28)

D43 removes the embedded-only executable dependency from the L2-B `execve`
child path. Run `bash build-linux-l3-d.sh` on Fedora 45 for its acceptance gate. The test disk now contains a 6 KiB ELF64
image at `/L2BCHLD.ELF` spanning FAT32 clusters 6->7. The kernel obtains its
metadata and bytes through the persistent VFS, reads it into a bounded 16 KiB
BSP-serialized scratch buffer, validates it with the existing static ET_EXEC
loader, and copies its PT_LOAD segments into a fresh address space before the
scratch buffer is released. The ABI-visible `/bin/aera-l2b-child` path maps to
that VFS fixture. The host verifier independently checks the ELF header and
FAT32 cluster chain.

D43 was accepted in the user's Fedora 45 D43 run: release build and ISO
reconstruction succeeded; the VFS child loaded, the L3-C fixture exited and
was reaped, and the host verifier confirmed the persistent L3-B payload plus
ELF fixture bytes/FAT chain.

## D44 — PT_INTERP interpreter handoff (2026-11-28)

D44 preserves the D43 static VFS executable test, then has that child execute a
second VFS-backed `ET_EXEC` main image with one `PT_INTERP` path. The kernel
loads a bounded `ET_DYN` interpreter at fixed base `0x40000000` into the same
address space and builds a minimal initial stack with `AT_PHDR`, `AT_PHENT`,
`AT_PHNUM`, `AT_PAGESZ`, `AT_BASE`, `AT_ENTRY`, and `AT_NULL`. The test
interpreter validates those values and jumps to the main image at `0x401000`.

D44 was accepted in the user's Fedora 45 QEMU run on 2026-11-28: release
build, ISO reconstruction, D43/D44 process exit and reap, persistent WRITE.TXT
verification, and VFS ELF/FAT32 fixture verification all passed. The uploaded
serial log contains the PT_INTERP/AT_ENTRY marker and no PCB, process, or
scheduler fatal marker. D44's historical scope was only the interpreter
handoff; it did not process `PT_DYNAMIC` or relocations.

## D45 — PT_DYNAMIC and RELATIVE relocation (accepted)

D45 was accepted in the user's Fedora 45 four-vCPU QEMU run on 2026-11-28.
The main ET_EXEC and ET_DYN interpreter both use real PT_DYNAMIC metadata;
the interpreter applies a bounded symbol-free `R_X86_64_RELATIVE` relocation,
validates the initial auxv and transfers through `AT_ENTRY`. The user's run
also passed process exit/reaping and post-QEMU disk/ELF/FAT32 fixture checks.
D45 does not implement symbol lookup or shared-object dependencies. See
`doc/LINUX-L3-D45-DYNAMIC-RELOCATION.md`.


## D45 verification commands

On Fedora 45, from the extracted `AERA-NMI-TESTFIX` directory:

```bash
bash build-linux-l3-d45.sh
```

The script creates a separate `aera-linux-l3-d-d45-data.img`, rebuilds the
kernel/UEFI ISO, and runs four-vCPU QEMU. An alternate new disk path can be
provided with `AERA_D45_DATA_DISK=/path/to/new-disk.img`; an explicitly named
missing disk is not silently created. D45 remains an accepted regression baseline. D46 and D47 build on it.

## D46 — bounded DT_NEEDED and dynamic symbol resolution (accepted)

D46 was accepted by the user's Fedora 45 four-vCPU QEMU run on 2026-11-28.
It loaded one VFS-backed ET_DYN dependency, parsed bounded SysV
DT_HASH/DT_STRTAB/DT_SYMTAB metadata, resolved GLOB_DAT/JUMP_SLOT function
relocations, executed the dependency function, preserved the D45 RELATIVE and
PT_INTERP regression, reaped the process and passed post-QEMU disk/ELF/FAT32
fixture verification. The corrected FIX1 source saved the export count before
moving the export table. See `doc/LINUX-L3-D46-DYNAMIC-SYMBOLS.md`.

## D47 — bounded multi-dependency ELF loading (accepted)

D47 adds up to four unique VFS-backed ET_DYN objects, depth-first dependency
graph discovery, duplicate-reference coalescing, cycle rejection, deterministic
16-MiB load slots, aggregate function exports, fail-closed duplicate-export
handling and address-space rollback. Its fixture has two direct dependencies;
the second also references the first, testing duplicate coalescing. The gate is
`bash build-linux-l3-d47.sh`; the scope and limitations are in
`doc/LINUX-L3-D47-MULTI-DEPENDENCY.md`. D47 was accepted by the user's Fedora
45 four-vCPU QEMU run on 2026-11-28: two unique dependencies, transitive
duplicate coalescing, symbol relocations, process reaping and post-QEMU
FAT32/ELF fixture verification passed.


## D48 — dependency-side RELA relocations (accepted, 2026-11-28)

D48 applies dependency-side `R_X86_64_RELATIVE`, `R_X86_64_GLOB_DAT` and
`R_X86_64_JUMP_SLOT` records after all D47 graph objects are mapped. The user's
Fedora 45 four-vCPU QEMU run executed the dependency relocation fixture, passed
L3-A/B/C and D45 regressions, reaped both Linux test processes, and passed the
post-QEMU disk/ELF/FAT32 verifier. Workspace unit-test execution was blocked
separately by the host's `Permission denied (os error 13)` when launching the
generated ABI test binary; it is not recorded as passed. See
`doc/LINUX-L3-D48-DEPENDENCY-RELOCATIONS.md`.

## D49 — bounded GNU hash metadata validation (accepted)

The user's 2026-11-28 Fedora 45 four-vCPU QEMU run passed bounded GNU-hash
bloom/bucket/chain validation against the SysV `DT_HASH` symbol-count baseline,
D45/D48 relocation and interpreter regressions, dependency execution, process
exit/reaping, all 61 workspace tests, and post-QEMU disk/ELF/FAT32 verification.
GNU-hash-only objects were not yet supported at D49.

## D50 — bounded GNU-hash-only dynamic symbol metadata (accepted)

D50 allows a dynamically linked object to omit `DT_HASH` when a bounded
`DT_GNU_HASH` table is present. It derives the dynamic-symbol count from bucket
and chain terminators, validates complete symbol coverage and bloom/hash
metadata, and retains dual-hash count cross-checks for D49 regressions. The
user's 2026-11-28 Fedora 45 four-vCPU run passed the D50 GNU-hash-only
`AERASEC.SO` fixture, D49 dual-hash regression, D48 dependency-side RELA, D45
interpreter, L2/L3 regressions, all 64 workspace tests, process exit/reaping,
and post-QEMU disk/ELF/FAT32 verification. The main image and `AERALIB.SO`
retain both hash tables. GNU-hash-only lookup semantics beyond bounded symbol
count and metadata validation remain outside this milestone.

## D51 — orderly test-workload drain and permanent BSP idle (accepted)

D51 implements cooperative shutdown of the bounded boot-time Ring-3 test
workload. The initial broker exits after one bounded input poll; the
replacement broker sleeps between empty polls and exits through the normal
Ring-3 Exit syscall when shutdown is requested. Once non-input processes
have been reaped, the kernel notifies the input clients, reaps both clients,
shuts down the replacement broker, verifies an empty process table and
enters permanent BSP idle. A hardware IRQ must wake the final idle context.

The user's R4 Fedora 45 four-vCPU QEMU evidence passed all 68 workspace
tests, broker/client teardown, zero process-table occupancy, syscall
aggregate checks and final BSP idle IRQ wakeup. This validates the bounded
boot-time test workload, not a general service manager or SMP scheduler
drain.

## D51 acceptance update — 2026-11-28

The user's R4 Fedora 45 four-vCPU QEMU evidence supersedes the earlier source-candidate status: all 68 workspace tests passed; the initial broker, replacement broker and both Ring-3 clients exited and were reaped; the process table reached zero; the BSP entered permanent idle and resumed after a hardware IRQ; and the corrected syscall aggregate acceptance passed. The D51 R4 debugcon capture reported `IRQ1 EMPTY`; that particular run did not demonstrate a physical PS/2 keyboard event. The subsequent D52 regression capture did record IRQ1 scan codes and decoded input events. The final idle-wakeup hardware IRQ gate is a separate test. QEMU acceptance is not physical-PC certification.

## D52 — bounded ELF symbol-version metadata (in progress)

The latest supplied Fedora 45 workspace run passed 79 tests: ABI 6, kernel
34, Linux ABI 6 and QRE 33. The kernel suite includes the D52 symbol-version
metadata and resolver unit fixtures.

The latest R2 four-vCPU QEMU run passed the inherited post-execve D45–D51
workload, input lifecycle, process-table drain, permanent BSP idle and
hardware-IRQ wakeup checks. It did not contain versioned guest ELF fixtures,
so it is inherited-regression evidence, not D52 runtime acceptance.

D52 source retains bounded `DT_VERSYM`, `DT_VERNEED` and `DT_VERDEF` metadata,
requires exact version-name/hash matches for versioned imports, permits
unversioned definitions and default versioned definitions for unversioned
imports, excludes hidden non-default definitions from unversioned lookup, and
preserves dependency-order interposition. Relocation errors flow through the
existing full in-progress address-space teardown path.

### D52-R2 — stack headroom and LAPIC diagnostic

R2 increases process and exit kernel-stack capacity from 16 KiB to 64 KiB and
adds an EOI fail-stop diagnostic for the unexpected `ACTIVE=true`,
`LAPIC_BASE=0` state. The R2 QEMU run recovered and completed inherited
regressions. This does not prove stack exhaustion was the original cause; the
stack change and EOI diagnostic both changed the observed failure behavior.

### D52-R3/R4 — guest fixtures and PID 13 workload handoff (not yet runtime verified)

R3 adds FAT32-backed Ring-3 ELF fixtures that exercise the resolver rather than
only its unit-test helper. R4 connects those fixtures to the PID 13 execve chain:

- `/D52MAIN.ELF` requires hidden/non-default `VER_1` for one import and uses an
  unversioned import for the same symbol. It checks that the first pointer
  invokes the `VER_1` function (`0x1111`) and the second invokes default
  `VER_2` (`0x2222`).
- `/AERAVERS.SO` supplies both same-name definitions, a two-record `DT_VERDEF`
  chain and `DT_VERSYM` values marking `VER_1` hidden and `VER_2` default.
- `/D52BAD.ELF` requires `VER_MISSING`. The running D52 main calls `execve` on
  it, requires failure, emits a rollback success marker from the original
  image, and continues into the D45 interpreter regression.

The first R3 Fedora run revealed that the fixtures were present on disk but
were not launched: the D50 guest still execve'd directly to D45. R4 corrects the actual
workload chain: D50 now execve's `/D52MAIN.ELF`; D52 validates exact hidden
`VER_1` and unversioned default `VER_2`, attempts the missing-version image,
verifies failed-execve preservation, then chains to D45. This reuses PID 13
and preserves the eight-slot process-table limit. The runner rebuilds and
compares all fixture code, requires both guest success markers, rejects D52
failure markers, and extends the persistent-disk verifier to check version
metadata hashes/indexes/flags and FAT32 chains. It
also fixes `parse_dynamic_table` to allow the GNU version tags for subsequent
validation by `parse_symbol_metadata`.

The supplied R4 Fedora run passed 79/79 workspace tests and the inherited
D45-D51 QEMU regressions, but its serial log shows PID 13 exiting after D50;
neither D52 guest marker appeared. The R4 `execve` syscall discarded the
loader's internal error and returned a generic ENOENT, obscuring the actual
reason. R5 adds the exact `load_linux_exec_image` error to serial output and an
explicit D50 guest-side handoff-failure marker. This is diagnostic
instrumentation, not a claim that the runtime defect is fixed. Host assembly,
Python syntax, FAT32 image generation and the extended disk verifier pass in
the editing environment. Cargo tests, release build and Fedora/QEMU execution
for R5 have not been run here.

### D52-R6 — CR3-safe rollback and dependency diagnostics (not yet runtime verified)

The supplied R5 serial log proves the D50 guest reaches `execve("/D52MAIN.ELF")`,
but the loader rejects `/AERAVERS.SO` during D47 dependency discovery. R5 also
reported that rollback failed. The syscall assembly confirms that the caller's
CR3 remains active during dispatch, while `AddressSpace::destroy` requires the
permanent kernel root. R6 adds `destroy_inactive`, which switches temporarily
to the kernel root to destroy an inactive candidate address space and restores
the caller's CR3. Loader rollback now logs cleanup failures without hiding the
original discovery error, and D47 prints the exact dependency path and parser
error. The AERAVERS.SO fixture also moves DT_VERSYM from 0x19C0 to 0x19C8 so it
no longer overlaps the complete three-entry DT_SYMTAB range; the disk verifier
checks this separation. R6 has only host-side source/fixture checks until the
Fedora 45 workspace, release, ISO and four-vCPU QEMU run is supplied. D52 is
not runtime verified or accepted.


### D52-R7 — FAT 8.3 dependency pathname repair

The R6 Fedora run passed all 79 workspace tests and removed the prior CR3
rollback failure, but the guest still could not open `/AERAVERS.SO`. The cause
was the D52 FAT32 root-directory alias: the builder emitted `AERAVERS SO`,
which encodes an extension of ` SO`, not `SO`. The correct 11-byte FAT 8.3
entry is `AERAVERSSO ` (eight basename bytes followed by three extension
bytes). R7 corrects the directory entry and strengthens the host verifier to
reconstruct and assert the canonical `/AERAVERS.SO` path, rather than merely
checking the file's cluster chain and contents. This is a disk-fixture repair;
it does not change the Rust loader or establish D52 runtime acceptance.


## D52 acceptance update — 2026-11-29

The supplied R7 Fedora 45 run closes D52 for its bounded symbol-version
scope. The workspace log reports 79/79 tests (ABI 6, kernel 34, Linux ABI 6,
QRE 33). The serial log confirms exact hidden VER_1 and default VER_2 guest
relocations, rejection of VER_MISSING with the in-progress address space
destroyed, and successful continuation of the original Ring-3 image. The same
run passed the inherited D45-D51 dynamic-link, VFS, input lifecycle, process
reaping, empty process table, permanent BSP idle and hardware-IRQ wakeup gates.
The D52 R7 FAT32 alias repair is included. This is Fedora 45/QEMU evidence,
not physical-PC certification.

## D53 — ELF lifecycle metadata validation foundation

D53 adds bounded parsing of `DT_INIT`, `DT_FINI`, `DT_INIT_ARRAY` and
`DT_FINI_ARRAY` metadata for the PT_INTERP main image, ET_DYN interpreter and
loaded dependency objects. It validates duplicate/incomplete tags,
termination, array geometry and bounds, and nonzero function pointers against
executable PT_LOAD ranges. The kernel never invokes application constructors
or destructors; lifecycle callbacks execute only in the Ring-3 ELF interpreter.

The later D53-R2-R2-R2 increment is accepted from the supplied Fedora 45 run:
92/92 workspace tests and inherited four-vCPU QEMU regressions passed,
including post-relocation validation, read-only manifest publication and
interpreter auxv handoff. That run did not execute non-empty lifecycle arrays.
The supplied 2026-11-29 Fedora 45 R2-R2-R3 run is accepted: 92/92 workspace
tests passed and the D52 guest fixture verified dependency direct-init,
dependency array and main-array order. D53-R2-R2-R4 is accepted from the
supplied 2026-11-29 Fedora 45 run:
95/95 workspace tests passed, the guest verified main-before-dependency
finalizer order, Ring-3 interpreter dispatch completed, and the L2-B process
was reaped with inherited D45-D52 and D51 regressions intact. D54 mapping-protection guest checks passed in the supplied serial log; the
post-QEMU disk verifier was not included in that evidence. D55 is the current
source candidate; see `doc/LINUX-L3-D55-FINALIZER-FAULT-CONTAINMENT.md`.


### D53-R2-R1 — dependency lifecycle order groundwork (source candidate)

The D53-R2-R1 source increment keeps dependency mapping slots in their existing
pre-order but records a separate bounded DFS post-order for unique dependencies.
Each dependency is recorded after its children, and duplicate object entries,
out-of-range indexes and capacity overflow are rejected. The loader checks that
the order covers the complete unique dependency set before mapping begins. Two
new unit tests cover the order container's post-order insertion and bounds.

This order is not yet exported to the Ring-3 interpreter. No constructors or
finalizers run, no post-relocation lifecycle pointer validation is in place, and
main-object ordering and process-teardown finalization remain incomplete. This
archive is source-only and has not been run through Cargo, release build, ISO or
QEMU in the packaging environment.


### D53-R2-R2-R1 — Ring-3 lifecycle manifest contract (source candidate)

Building on the user-verified R2-R2-R1 run (89/89 workspace tests plus inherited
QEMU regression gates), this increment changes retained init/fini array
locations to ELF virtual addresses and defines a bounded `repr(C)` lifecycle
manifest contract. Runtime records apply each object's load bias with checked
arithmetic. The manifest enforces a fixed maximum object count and rejects
duplicate load biases. Three unit tests cover address relocation, overflow,
duplicate records and capacity.

This is not yet an active manifest: the loader does not populate it from the
main/dependency graph, map it into userspace or publish it through auxv. It
does not validate relocated array entries, execute constructors or run
finalizers during exit. No build or runtime verification was possible in the
packaging environment; the Fedora 45 `build-linux-l3-d53.sh` run is required.


### D53-R2-R2-R2 — populated Ring-3 lifecycle manifest handoff (accepted)

The next source increment builds runtime records from the loaded object graph
in the existing bounded dependency DFS post-order, appending the main object
last. It validates relocated `DT_INIT`/`DT_FINI` and init/fini-array targets
against each object's biased executable `PT_LOAD` ranges, reading array
entries from the mapped address space after relocation. The manifest is copied
into a dedicated user page, changed to read-only/non-executable, and its
address is published to the Ring-3 interpreter using auxv tag
`0x6fff0001`. The minimal interpreter fixture validates the magic, version,
object-count bound and main-last record before transferring to the main image.
The kernel remains a metadata validator and never calls these application
functions.

Three new unit tests cover biased executable-range validation, manifest
ordering/main-last placement and unaligned array-address rejection. The
interpreter validates the descriptor but does not yet dispatch constructors,
prove exactly-once execution, or perform process-exit finalization. It is unverified until
`bash build-linux-l3-d53.sh` passes on Fedora 45 and the runtime log confirms
manifest publication plus all inherited regression gates.


### D53-R2-R2-R3 — Ring-3 constructor dispatch (accepted)

This increment consumes the read-only lifecycle manifest in the Ring-3
interpreter. For each manifest record, the interpreter calls direct `DT_INIT`
first, then walks `DT_INIT_ARRAY` entries forward. Since the kernel publishes
records in dependency DFS post-order with the main executable last, callbacks
run dependency-first and main-last. Null and `-1` array entries are skipped,
and the interpreter rejects array counts above 256 before dispatch. No
application callback is invoked from kernel mode.

The positive D52 guest fixture proves the order rather than relying only on a
log line: the dependency's `DT_INIT` changes a shared marker from zero to one;
the dependency's relocated init-array callback requires one and changes it to
`0x11`; the main object's init-array callback requires `0x11` and changes it
to `0x22`. The main entry verifies `0x22` before continuing exact/default
GNU-version and failed-execve rollback tests. The dependency array slot is
relocated with D48 `R_X86_64_RELATIVE` into a separate RW `PT_LOAD`, preserving
W^X. The persistent FAT32 fixture now stores the 16 KiB dependency over
clusters 28–31 and the host verifier checks the new tags and relocation.

The supplied 2026-11-29 Fedora 45 run passed 92/92 workspace tests and emitted
both the interpreter dispatch marker and the guest
`AERA D53 constructor order dependency->main PASS` marker. The same run
retained the D45-D52 regressions, D51 process drain and final BSP IRQ wakeup.

### D53-R2-R2-R4 — Ring-3 finalizer dispatch (runtime accepted)

The first Linux `SYS_EXIT` for a dynamically linked process is intercepted by
the Linux syscall path and redirected to a fixed, executable entry inside the
Ring-3 interpreter. The kernel supplies the read-only manifest address and
preserves the requested exit status. A process-owned lifecycle guard is
claimed before returning to Ring 3; a second exit request therefore cannot
re-enter the finalizer path. Successful `execve` replacement installs the new
image's manifest/finalizer pair and resets the guard.

The interpreter traverses manifest records backwards (main executable first,
then dependencies in reverse post-order). For each object it traverses
`DT_FINI_ARRAY` entries backwards, skips null and reserved `-1` entries, then
calls `DT_FINI`. Only after all callbacks return does it issue the second
`SYS_EXIT` for the existing kernel cleanup path. No application finalizer is
called from kernel mode.

The new `/D53FINI.ELF` fixture uses `/AERAVERS.SO`. Constructors establish the
shared marker sequence `0 -> 1 -> 0x11 -> 0x22`. Finalizers then advance
`0x22 -> 0x33 -> 0x44 -> 0x55 -> 0x66`, proving main fini-array, main DT_FINI,
dependency fini-array and dependency DT_FINI ordering. The dependency's two
array slots are populated by separate `R_X86_64_RELATIVE` records targeting
its RW `PT_LOAD`; callback code remains RX. The supplied 2026-11-29 Fedora 45
run passed 95/95 workspace tests, constructor/finalizer guest ordering,
interpreter completion, L2-B process reaping and inherited D45-D52/D51 gates.

### D54 — Ring-3 lifecycle finalizer hardening (guest/runtime accepted; disk gate unconfirmed)

D54 protects the read-only lifecycle manifest page, interpreter finalizer
text page and dedicated 16-KiB finalizer stack from overlapping Linux
`munmap`/`mprotect` requests. Synchronous user exceptions during an active
finalizer are redirected to the independent process-exit cleanup trampoline;
NMI, double fault and machine check remain fatal. The supplied Fedora 45 serial
run rejected all five mapping-change attempts and retained the D53 callback
order and Ring-3 dispatch markers. The D54 workspace run passed 98/98 tests.
The separate post-QEMU disk-verifier transcript was not supplied, so that
persistence gate remains unconfirmed.

### D55 — Ring-3 finalizer fault containment (guest/runtime accepted)

D55 adds a deterministic guest fault after the full D53 reverse-order
finalizer sequence has returned. The dependency direct `DT_FINI` callback
leaves the shared fixture marker at `0x66`; only that exact state triggers a
Ring-3 `ud2` in the interpreter after it has emitted the D53 dispatch-complete
marker. The D54 IDT exception path recognizes the active one-shot lifecycle
claim, logs vector 6, switches to the independent process-exit trampoline and
reaps the process.

The supplied 2026-11-29 Fedora 45 run passed all 98 workspace tests (ABI 6,
kernel 53, Linux ABI 6, QRE 33). The serial log contains exactly once the D54
mapping-protection marker, D53 finalizer-order marker, D53 dispatch marker,
D55 deliberate-fault marker, D54 vector-6 containment marker and PID 13
reaping marker. It also confirms the D51 service drain, empty process table,
permanent BSP idle and successful hardware-IRQ wakeup. Three APs completed the
D25 SMP workload while the scheduler remained BSP-only. The debugcon log shows
PS/2 IRQ1 make/break events.

The supplied files do not include the host-side post-QEMU disk-verifier
transcript; therefore D55 guest runtime and workspace tests are accepted, but
the separate postflight persistence check remains unconfirmed. Original logs
are retained under `evidence/D55/`.

### D56 — Unified AERA project consolidation (source consolidation)

D56 establishes this directory as the one authoritative AERA project root.
It reconciles the cumulative unified source archive with the D55 source
candidate, preserves the single Cargo workspace (`kernel`, `abi`, `quantum`,
`linux-abi`), retains the D53–D55 runners and boot-media seed they require,
collects D55 runtime evidence, preserves source-lineage patches and historical
acceptance records, and removes generated Python cache files. No kernel Rust
implementation was rewritten.

The D56 static verifier checks the one-workspace layout, required source and
fixture paths, executable runner permissions, absence of nested Git/target
trees and absence of Python cache artifacts. Rust formatting/tests, release
build, ISO rebuild and QEMU must still be rerun from this consolidated root on
Fedora 45 before D56 can be called fully build-verified.

The next implementation focus after consolidation was persistent VFS service
completion and process-owned file handles, followed by the terminal/shell and
userspace environment. D57 (2026-12-14) implements the process-owned
file/directory handle increment — directory descriptors, `getdents64`,
directory-relative lookup, `dup2`/`dup3`, `fcntl`, and
`O_CLOEXEC`/`O_APPEND` semantics — host-tested at 104/104 workspace tests
with no QEMU run claimed; see `doc/LINUX-L3-D57-PROCESS-FILE-HANDLES.md`.
D58 (2026-12-14) adds FAT32 cluster allocation and file growth — writes
crossing EOF extend existing files, `O_APPEND` grows files, sparse gaps
are zero-filled, and growth is all-or-nothing against free space —
host-tested at 110/110 workspace tests with no QEMU run claimed; see
`doc/LINUX-L3-D58-FAT32-FILE-GROWTH.md`. D59 (2026-12-15) adds the first
directory-mutation slice — `O_CREAT`/`O_EXCL`/`O_TRUNC` for regular files
(8.3 entry creation, deleted-slot reuse, full-directory growth,
chain-freeing truncate) — host-tested at 115/115 workspace tests with no
QEMU run claimed; see `doc/LINUX-L3-D59-CREATE-TRUNCATE.md`.
D60 (2026-12-16) adds `unlinkat` (and legacy `unlink`) for regular
files — entry plus validated LFN sequence deleted entry-first, chain
freed — host-tested at 120/120 workspace tests with no QEMU run
claimed; see `doc/LINUX-L3-D60-UNLINK.md`. D61 (2026-12-17) adds
`renameat2` (plus `renameat`/legacy `rename`) for regular files —
within/across directories, Linux replace semantics,
`RENAME_NOREPLACE` honoured — host-tested at 125/125 workspace tests
with no QEMU run claimed; see `doc/LINUX-L3-D61-RENAME.md`. D62
(2026-12-18) adds `mkdirat`/`mkdir` and `AT_REMOVEDIR`/`rmdir` —
subdirectory creation with `.`/`..` entries and empty-directory
removal freeing the chain — host-tested at 131/131 workspace tests
with no QEMU run claimed; see `doc/LINUX-L3-D62-MKDIR-RMDIR.md`. D63
(2026-12-19) completes the rename family with directory rename —
cross-parent moves with `..` fix-up, own-subtree refusal, and
empty-directory destination replacement — host-tested at 137/137
workspace tests with no QEMU run claimed; see
`doc/LINUX-L3-D63-DIRECTORY-RENAME.md`. D64 (2026-12-20) adds
long-name creation — `O_CREAT`/`mkdirat`/`renameat2` destinations
accept VFAT long names with a generated 8.3 alias, contiguous
slot-run allocation, and multi-cluster directory growth —
host-tested at 144/144 workspace tests with no QEMU run claimed;
see `doc/LINUX-L3-D64-LONG-NAME-CREATION.md`. D65 (2026-12-21)
adds a per-process working directory — `chdir`/`fchdir`/`getcwd`,
relative paths resolving against the process cwd — host-tested
at 148/148 workspace tests with no QEMU run claimed; see
`doc/LINUX-L3-D65-PER-PROCESS-CWD.md`. D66 (2026-12-22) adds
console stdin — canonical line discipline on fd 0 from the
keyboard queue, with echo, Ctrl-C/D/U/W editing, and
blocking/`O_NONBLOCK` reads — host-tested at 155/155 workspace
tests with no QEMU run claimed; see
`doc/LINUX-L3-D66-CONSOLE-STDIN.md`. D67 (2026-12-23) adds
pipes — `pipe2`/legacy `pipe` with a bounded 16 KiB in-kernel
buffer, descriptor-integrated ends, EOF/`EPIPE`, `PIPE_BUF`
atomicity, and `EAGAIN` instead of a deadlocking dispatcher
wait — host-tested at 165/165 workspace tests with no QEMU run
claimed; see `doc/LINUX-L3-D67-PIPES.md`. D68 (2026-12-24) adds
fork — deep-copied address space with no copy-on-write, exact
descriptor inheritance with fresh child capabilities so file
offsets and pipe ends are shared, inherited cwd/FS base/live
FPU image, recorded parent for `getppid`, table-full `EAGAIN`,
capability-exhaustion `EMFILE`, copy-failure `ENOMEM`, no
partial child published — host-tested at 173/173 workspace
tests with no QEMU run claimed; see `doc/LINUX-L3-D68-FORK.md`.
D69 (2026-12-25) adds wait4/zombie retention — exit status
recorded at `exit`/`exit_group`, zombie children retained
(resources/descriptors already released, slot held) until the
parent reaps them, `WNOHANG`/`ECHILD`/`EFAULT`-retains-zombie,
orphans freed immediately, blocking wait `EAGAIN` until
syscall-frame parking — host-tested at 185/185 workspace tests
with no QEMU run claimed; see `doc/LINUX-L3-D69-WAIT4-ZOMBIE.md`.
D70 (2026-12-26) adds syscall-frame parking/wait queues — a
blocking `wait4`, pipe read/write, or console read parks in the
scheduler and retries the syscall on the counterpart event,
retiring the `EAGAIN` deviation — host-tested at 192/192
workspace tests with no QEMU run claimed; see
`doc/LINUX-L3-D70-SYSCALL-PARKING.md`.
D71 (2026-12-27) adds clone (fork-equivalent first slice:
optional child stack, `CLONE_SETTLS`, parent/child settid,
child cleartid at teardown, recorded exit signal;
sharing/thread/namespace flags `EINVAL`) and vfork (deep-copy
child, parent parked until the child execve's or exits,
resuming with the child PID, never retrying) — host-tested
at 200/200 workspace tests with no QEMU run claimed; see
`doc/LINUX-L3-D71-CLONE-VFORK.md`. D72 (2026-12-28) adds
the signals first slice — per-process pending/blocked
masks, dispositions, and stopped flag, `rt_sigaction`/
`rt_sigprocmask` for `SIG_DFL`/`SIG_IGN` only (handler
addresses `EINVAL`, never stored: no handler delivery yet),
`kill`, the Linux default-action table with stop/`SIGCONT`
resume, `SIGCHLD`/`SIGPIPE`/Ctrl-C `SIGINT` generation, and
signal-death wait statuses — host-tested at 211/211
workspace tests with no QEMU run claimed; see
`doc/LINUX-L3-D72-SIGNALS.md`. D73 (2026-12-29) adds
signal handler delivery — handler dispositions with
`SA_RESTORER`, Linux-layout `rt_sigframe` delivery on the
syscall-return and dispatch paths, validated
`rt_sigreturn`, and `EINTR`/`SA_RESTART` for interrupted
blocking calls — host-tested at 219/219 workspace tests
with no QEMU run claimed; see
`doc/LINUX-L3-D73-SIGNAL-HANDLERS.md`. D74 (2026-12-30)
adds execve argv/envp stack packing — bounded copy-out
from the old image (`EFAULT`/`E2BIG` leave it intact,
NULL/empty argv becomes one empty `argv[0]`), Linux
initial-stack layout with known-values-only auxv, entry
`rsp` 16-byte aligned — host-tested at 226/226 workspace
tests with no QEMU run claimed; see
`doc/LINUX-L3-D74-EXECVE-ARGV-ENVP.md`. D75 (2026-12-31)
adds the shell first slice, `aera-sh` — a new `shell/`
workspace crate with a pure `no_std` parsing/built-in core
and a freestanding raw-syscall binary (console prompt,
built-in `cd`/`pwd`/`exit`/`help`, external commands
through fork/execve/wait4 with fixed `PATH=/bin` lookup;
no pipes/redirection/job control yet, binary built but
not installed on a disk image) — host-tested at 242/242
workspace tests with no QEMU run claimed; see
`doc/LINUX-L3-D75-SHELL.md`. Installing and launching the
shell in QEMU next.


## Unified project package

See `doc/PROJECT-STATUS-AND-INTEGRATION.md` and `D56-CONSOLIDATION-REPORT.md` for the authoritative source tree, lineage comparison and verification ledger. The current Fedora 45 regression runner is `bash build-linux-l3-d55.sh`; FerriFirm remains a separate project.
