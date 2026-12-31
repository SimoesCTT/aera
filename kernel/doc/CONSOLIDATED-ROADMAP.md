# Consolidated roadmap

| Track | Current state | Next gate |
|---|---|---|
| D37 kernel | D37-C-R7 ACCEPTED: guarded per-CPU NMI IST2, GS-relative entry counters, xAPIC NMI injection, BSP/AP runtime probes, AP IRETQ return and follow-up IPI, and stack-canary verification passed in four-CPU QEMU | D37-C-R7 Fedora 45 formatting, 51 workspace tests, release build, exact-kernel ISO verification and `[SMP-NMI] PASS` QEMU runtime acceptance completed |
| FerriFirm | SEC/PEI/DXE source integrated under `firmware/ferrifirm`; current DXE halts | Versioned boot handoff + AERA native entry |
| Native boot | Limine is still the active AERA boot contract | Keep Limine path while implementing and testing FerriFirm handoff |
| Linux ABI | L1/L2-A/L2-B/L3-A/L3-B/L3-C and D43-D52 accepted by supplied Fedora 45 host-QEMU runs; D53-R2-R2-R4 accepted with 95 workspace tests and Ring-3 reverse-order finalization; D54 mapping-protection guest checks and D55 deliberate CPL3 #UD containment passed in supplied Fedora 45 serial evidence; D55 passed 98/98 workspace tests, while the post-QEMU disk-verifier transcript was not supplied; D56 consolidates the source into one authoritative project root | D57 process-owned file/directory handles, D58 FAT32 cluster allocation/file growth, and D59 O_CREAT/O_EXCL/O_TRUNC directory mutation (first slice) implemented and host-tested (115/115 workspace tests; see `LINUX-L3-D57-PROCESS-FILE-HANDLES.md`, `LINUX-L3-D58-FAT32-FILE-GROWTH.md`, and `LINUX-L3-D59-CREATE-TRUNCATE.md`); rerun the D55 full Fedora 45 build/test/ISO/QEMU/postflight gate plus the D57/D58/D59 guest checklists; unlink/rename/mkdir, long-name creation, and per-process cwd done as D60-D65 below; terminal/shell next |
| Fedora userspace | Not yet running on AERA | Build compatibility incrementally from static ELF to glibc/Bash/coreutils, then RPM/DNF and services |
| Physical PC | Not established by supplied QEMU evidence | UEFI/platform discovery and staged real-hardware matrix |

## Immediate sequence

1. D37-C-R7 NMI entry counter, APIC NMI sender and AP/BSP runtime probes are accepted in four-vCPU QEMU.
2. Preserve the exact accepted R7 kernel/ISO evidence while continuing the native firmware handoff work.
3. Keep physical-PC certification separate from QEMU acceptance; no physical-PC acceptance is claimed.
4. Design and implement a versioned FerriFirm boot-information ABI shared by firmware and kernel.
5. Add a second AERA entry path that consumes the new handoff; do not remove Limine yet.
6. L1 is host-QEMU accepted: static Linux ELF `write/getpid/exit`.
7. L2-A anonymous private `mmap`/`munmap`, `mprotect`, `brk`, and FS-base `arch_prctl` are user-reported host-QEMU accepted.
8. L2-B constrained `execve` is user-reported host-QEMU accepted. D43-D50 are accepted with their respective VFS/ELF/hash/relocation regressions. D51 orderly input-service teardown and BSP permanent-idle gate are accepted by the supplied R4 Fedora 45 run. D52 is runtime-verified by the supplied 2026-11-29 Fedora 45 run: 79 workspace tests, exact/default versioned guest binding, mismatch rejection with failed-execve preservation, and inherited D45-D51 four-vCPU QEMU gates. D53-R2-R2-R2 is accepted with 92/92 workspace tests and read-only manifest publication/auxv handoff; R2-R2-R3 is accepted with 92/92 tests and dependency-before-main constructor ordering. D53-R2-R2-R4 is accepted by the supplied 2026-11-29 Fedora 45 run: 95/95 workspace tests, main-before-dependency finalizers, Ring-3 interpreter completion, process reaping and inherited D45-D52/D51 gates. D54 protected-mapping guest checks passed: all five `munmap`/`mprotect` attempts were rejected; its post-QEMU disk-verifier transcript was not supplied. D55 then passed 98/98 workspace tests and the supplied guest run: after all D53 callbacks completed, the interpreter deliberately executed `ud2`; the D54 handler contained vector 6, PID 13 was reaped, and the inherited D51 drain/idle/IRQ gates passed. The separate post-QEMU disk-verifier transcript was not supplied. D56 consolidates the cumulative source, latest D55 code, source-lineage diffs, historical evidence and boot inputs into one Cargo workspace/project root; a fresh Fedora 45 build from that root remains the next verification gate.


## Linux ABI implementation update — 2026-11-28

- **L1:** user-reported QEMU acceptance for static ELF `getpid`/`write`/`exit`.
- **L2-A:** user-reported QEMU acceptance for anonymous private mappings, protection changes, `brk`, and FS-base TLS access.
- **L2-B:** FIX5 `execve` failure preservation and replacement into an embedded static ELF while preserving PID; accepted by the user's host-QEMU run.
- **D43 accepted:** the user's D43 Fedora 45 run confirms the static child ELF was loaded from `/L2BCHLD.ELF`; the process exited/reaped and host-side disk/ELF verification passed.
- **D44 accepted:** the user's Fedora 45 run confirms VFS-backed `ET_EXEC` + `PT_INTERP`, bounded `ET_DYN` interpreter mapping, Linux initial stack/auxv, transfer through `AT_ENTRY`, process exit/reap, and host-side FAT32/ELF fixture verification.
- **D45 accepted:** the user's 2026-11-28 Fedora 45 QEMU run confirmed PT_DYNAMIC/DT_RELA parsing, one symbol-free `R_X86_64_RELATIVE` relocation, interpreter auxv validation and transfer, process exit/reaping, and host-side persistent disk/ELF/FAT32 fixture checks.
- **D46 accepted:** the user’s Fedora 45 four-vCPU QEMU run passed one VFS-backed DT_NEEDED ET_DYN dependency, bounded SysV DT_HASH/STRTAB/SYMTAB parsing, eager GLOB_DAT/JUMP_SLOT function relocations, dependency function execution, D45 regression, process reaping and host-side disk/ELF/FAT32 verification.
- **D47 accepted:** the user's Fedora 45 four-vCPU QEMU run passed two unique VFS-backed ET_DYN objects, transitive duplicate coalescing, cycle-rejection checks, graph-wide symbol resolution, D45 regression, process reaping and post-QEMU FAT32 verification.
- **D48 accepted:** the user's FIX2 Fedora 45 run executed dependency-side RELATIVE/GLOB_DAT/JUMP_SLOT relocations, passed D45 and L3-A/B/C regressions, reaped PIDs 13 and 14, and passed post-QEMU disk verification. Workspace test execution was separately blocked by host `Permission denied (os error 13)` when launching the generated ABI test executable.
- **D49 accepted:** bounded GNU-hash bloom/bucket/chain validation alongside the existing SysV `DT_HASH` symbol-count baseline, all 61 workspace tests and post-QEMU disk verification.
- **D50 accepted:** GNU-hash-only dependency symbol-count derivation while retaining D49 dual-hash compatibility; all 64 workspace tests and post-QEMU disk verification.
- **D51 next:** cooperative input-service teardown, final process-table drain, BSP permanent idle and IRQ wakeup; then symbol versions, constructors/destructors, ET_DYN main executables, TLS relocations, general `argv`/`envp`, file-backed mappings, `clone`/thread lifecycle and `futex`; then real `ld-linux`, glibc and Fedora base userspace.


## Linux ABI L2-B acceptance and L3-A implementation update — 2026-11-28 (historical)

- **L2-B:** accepted by the supplied FIX5 host run: 55 workspace tests passed,
  the bare-metal release kernel built, the UEFI ISO was reconstructed, and
  `AERA Linux ABI L2-B ACCEPTED in QEMU.` was printed.
- **L3-A accepted:** the supplied serial log confirms the persistent FAT32
  root mount, FAT32 short/long filename reads, the Ring-3 `openat`/`read`/`close`
  marker, and managed process reaping.
- **L3-B source update at that time:** AHCI sector writes and `FLUSH CACHE EXT`,
  FAT32 read-modify-write within an existing file's current size, Linux writable
  descriptor rights, `write`, `fsync`, `lseek`, and `dup` with shared offsets.
  Its subsequent acceptance is recorded in the D39/D40 update below.
- **Next at that time:** FAT cluster allocation/file growth, directory mutation,
  `newfstatat`, `readlink`, file-backed mappings, then ELF interpreter/shared-
  library loading. Dynamic glibc and Fedora userspace remain future milestones.


## Linux ABI L3-B accepted / L3-C next (2026-11-28)

- **L3-B accepted:** user-supplied build output confirms 6 ABI, 12 kernel, 5
  Linux ABI and 33 QRE unit tests passed; release build and ISO reconstruction
  succeeded; QEMU reached the L3-B guest marker; host-side disk verification
  confirmed the fsync'd `WRITE.TXT` payload after QEMU shutdown; the script
  printed `AERA Linux ABI L3-B ACCEPTED in QEMU.`
- **Separate scheduler observation:** the previously supplied serial log
  contains `[SCHED] FATAL: timer preemption failed: Process ID zero is reserved
  for the kernel context` after the L3-B process exited. The filesystem test
  marker and host disk verifier passed, but this unrelated scheduler failure
  remains open and must be tracked independently.
- **L3-C source:** Linux `newfstatat` with 144-byte x86-64 `struct stat`, stable
  FAT32 directory-entry inode IDs, file/directory mode and size/allocated-block
  metadata, `AT_SYMLINK_NOFOLLOW`, plus `readlink` path resolution/error behavior.
- **L3-C limitations:** no FAT32 symlink objects, timestamps zero, `AT_FDCWD`
  only, no directory descriptors or `AT_EMPTY_PATH`.
- **Next after L3-C:** FAT cluster allocation/file growth and directory mutation,
  then file-backed mappings and VFS-backed executable loading with ELF
  interpreter/shared-library support. Dynamic glibc and Fedora userspace remain
  later milestones.


## D40 L3-C first-run diagnosis and follow-up (2026-11-28)

- The supplied L3-C serial log confirms `newfstatat/readlink PASS`, PID 14
  invoked Linux exit, and PID 14 was reaped. The post-QEMU disk verifier also
  confirmed the L3-B payload persisted.
- The initial wrapper failure was a CRLF parsing defect: `sed` captured the
  trailing carriage return with the PID, so exact marker matching failed. The
  script now strips carriage returns before PID extraction.
- The same QEMU serial log records a later timer-preemption fatal stating that
  process ID zero is reserved for the kernel context. The wrapper now blocks
  overall acceptance if any scheduler fatal is present, while preserving the
  positive L3-C functional result. `mark_running` emits a bounded PCB snapshot
  if PID zero is ever selected. This diagnostic change is not a scheduler fix;
  At the time of this historical D40 entry, acceptance was pending; the later D42 Fedora 45 run superseded that status and accepted L3-C.


## 2026-11-28 — D41/D42 process-table investigation

- D41's second Fedora 45 run found slot 1 re-published as `pid=0`,
  `raw_state=0` during PID 13 termination, after PID 12's successful reap.
  The L3-C PID 14 fixture did not execute in that run; the unchanged disk
  payload is therefore an expected consequence of early kernel abort.
- D42 separates per-process kernel stacks from the `Option<PCB>` array,
  adds stack ownership/range audits, refuses to reap an active stack, and
  validates Linux syscall frames against the active process stack.
- D42 was subsequently compiled and run by the user on Fedora 45: L3-C functional markers, PID 14 exit/reap, post-QEMU disk persistence and absence of the prior fatal were observed. L3-C is accepted for this QEMU scope.


## 2026-11-28 — L3-C accepted; D43 VFS-backed ELF source candidate

- **L3-C accepted:** the user's D42 Fedora 45 run reached the release build and
  ISO reconstruction, completed L3-A/L3-B/L3-C guest checks, reaped PID 14,
  passed the post-QEMU L3-B disk persistence verifier, and printed the L3-C
  acceptance marker. The uploaded serial log records distinct process-stack
  ranges and ends at `AERA INPUT READY` without the former PID-zero fatal.
- **D43 source change:** `/bin/aera-l2b-child` now resolves to the persistent
  FAT32 VFS fixture `/L2BCHLD.ELF`; the kernel reads a bounded 16 KiB static
  ET_EXEC image through `root_stat`/`root_read`, validates and loads it into a
  fresh address space, and releases the serialized scratch buffer. The test
  disk stores the 6 KiB ELF across clusters 6->7; the host verifier checks its
  ELF64 header and FAT chain as well as the L3-B persisted payload.
- **D43 status at initial handoff:** source-only candidate pending Fedora 45
  verification. The later D43 acceptance entry below supersedes that status.
- **At the D45 boundary (superseded by the D46 source candidate below):**
  symbol-based relocations, `DT_NEEDED`, dependency ordering, multiple shared
  objects, PLT, ET_DYN main executables, TLS relocations, ASLR, general
  `argv`/`envp`, file-backed mmap, real `ld-linux`, and glibc.


## 2026-11-28 — D43 through D50 accepted; D51 workload drain in progress

- **D43 accepted:** user-supplied terminal output reports release build, ISO
  reconstruction, VFS child load, L3-C process exit/reap, host-side WRITE.TXT
  persistence and ELF/FAT chain verification, ending with
  `AERA Linux ABI L3-C + D43 VFS-EXEC ACCEPTED in QEMU.`
- **D44 implementation:** retains the D43 static `/L2BCHLD.ELF` stage, then
  executes `/D44MAIN.ELF`, parses its single absolute `PT_INTERP` path, loads
  `/AERALD.SO` as a bounded `ET_DYN` image at fixed base `0x40000000`, and
  constructs `AT_PHDR`, `AT_PHENT`, `AT_PHNUM`, `AT_PAGESZ`, `AT_BASE`,
  `AT_ENTRY`, and `AT_NULL` on the initial stack. The fixture interpreter
  validates the auxv and jumps to the main executable.
- **D44 accepted:** the user's Fedora 45 terminal output reports successful
  release build, UEFI ISO reconstruction, D43/D44 process completion and reap,
  persistent WRITE.TXT verification, exact VFS ELF/FAT32 fixture verification,
  and `AERA Linux ABI L3-C + D44 PT_INTERP HANDOFF ACCEPTED in QEMU.` The
  uploaded serial log contains the PT_INTERP/AT_ENTRY PASS marker and no
  `[PCB-TRACE] CORRUPT`, `[PROCESS] FATAL`, or `[SCHED] FATAL` marker.
- **D45 accepted:** the user-supplied Fedora 45 run verifies PT_DYNAMIC/DT_RELA,
  symbol-free `R_X86_64_RELATIVE`, interpreter auxv/handoff, process reaping and
  host-side disk fixture integrity.
- **D46 accepted:** one VFS-backed `DT_NEEDED` ET_DYN dependency, bounded
  SysV hash/dynamic symbol metadata, and eager GLOB_DAT/JUMP_SLOT RELA
  resolution for global functions; the user's Fedora 45 run passed the D45
  interpreter regression and post-QEMU disk checks.
- **D47 accepted:** bounded multi-object dependency graph, duplicate
  coalescing, cycle detection, deterministic load slots, aggregate exports and
  rollback. The user's Fedora 45 four-vCPU QEMU run passed.
- **D48 accepted:** the user's 2026-11-28 Fedora 45 four-vCPU QEMU run
  applied dependency-side `R_X86_64_RELATIVE`, `GLOB_DAT` and `JUMP_SLOT`,
  executed the relocated dependency calls, passed L3-A/B/C and D45 regressions,
  reaped both test processes, and passed post-QEMU disk/ELF/FAT32 verification.
  Workspace unit-test execution was separately blocked by host `Permission
  denied (os error 13)` when launching the generated ABI test executable.
- **D49 accepted:** bounded `DT_GNU_HASH` bloom, bucket and chain validation
  against SysV `DT_HASH`; all 61 workspace tests, QEMU process exit/reaping and
  post-QEMU disk/ELF/FAT32 checks passed in the user's Fedora 45 run.
- **D50 accepted:** the user's Fedora 45 four-vCPU run passed GNU-hash-only
  symbol-count derivation in `AERASEC.SO`, D49 dual-hash compatibility, D48
  dependency RELA, D45 interpreter, all 64 workspace tests, process reaping,
  and post-QEMU disk/ELF/FAT32 checks.
- **D51 source candidate:** cooperative client/broker shutdown after the other
  test processes have been reaped, zero-PCB/no-current/no-Ready verification,
  permanent BSP idle and IRQ wakeup, and monitor-controlled QEMU shutdown.
- **Still unsupported after the D52 parser stage:** exact-version provider selection and interposition, constructors/destructors, full weak fallback, lazy PLT, COPY/TLS relocations, ET_DYN main, ASLR, general `argv`/`envp`, real `ld-linux`, and glibc.


## D48 — dependency-side dynamic relocation (accepted)

D48 applies each shared object's own `R_X86_64_RELATIVE`, `R_X86_64_GLOB_DAT` and `R_X86_64_JUMP_SLOT` records after all dependencies have been loaded and exports collected. The user's Fedora 45 four-vCPU QEMU run executed the relocated dependency calls, passed D45 and L3-A/B/C regressions, reaped PIDs 13 and 14, and passed post-QEMU disk/ELF/FAT32 verification. Workspace unit-test execution was blocked separately by the host's `Permission denied (os error 13)` when launching the generated ABI test executable.

## D49 — GNU hash metadata validation (accepted)

The user's 2026-11-28 Fedora 45 four-vCPU QEMU run passed bounded `DT_GNU_HASH` bloom, bucket and chain validation against SysV `DT_HASH`, all 61 workspace tests, process exit/reaping and post-QEMU disk/ELF/FAT32 verification.

## D50 — GNU-hash-only symbol-count derivation (accepted)

D50 makes `DT_HASH` optional when bounded `DT_GNU_HASH` is present. The dynamic-symbol count is derived from GNU bucket/chain terminators, with complete indexed-symbol coverage and bloom/hash validation. The user's Fedora 45 four-vCPU run passed the D50 `AERASEC.SO` GNU-hash-only fixture, D49 dual-hash regression, D48 dependency-side RELA, D45 interpreter, all 64 workspace tests, process exit/reaping, and post-QEMU disk/ELF/FAT32 verification.

## D51 — workload drain and permanent BSP idle (accepted)

D51 adds cooperative shutdown flags to the Ring-3 input clients and
replacement broker. The kernel requests client shutdown when the remaining
process set is the broker and its registered clients. Clients exit through
the normal syscall path; after both are reaped, the broker exits normally.
The final gate requires an empty process table, no current or Ready process,
all input service PIDs retired, permanent BSP idle, and a hardware IRQ
wakeup. The user's R4 Fedora 45 four-vCPU run passed this gate and all 68
workspace tests. This is a bounded boot-test lifecycle proof, not a general
service manager or SMP AP queue-drain proof.

## D52 — ELF symbol-version support (next implementation gate)

D51 is accepted for its bounded boot-time workload drain and BSP permanent-idle scope. D52 begins the next dynamic-linker compatibility increment: bounded ELF64 symbol-version metadata parsing and validation for `DT_VERSYM`, `DT_VERNEED`/`DT_VERNEEDNUM`, and `DT_VERDEF`/`DT_VERDEFNUM`. The implementation must validate linked-record bounds, version indexes, string-table references, record counts, and termination before any version metadata can influence symbol resolution. It must preserve unversioned D45-D51 fixtures. Version-aware provider selection and interposition policy are part of the D52 runtime gate; unsupported or ambiguous version requests must fail closed rather than silently fall back to a same-name export.

Required regressions: unversioned symbol resolution; exact version match; missing requested version; malformed/truncated Verneed and Verdef chains; invalid version indexes; duplicate/inconsistent version tags; bounded record count; dependency graph rollback on version-resolution failure; and all D45-D51 acceptance gates. D52 is not accepted until Fedora 45 formatting, the full workspace test suite, release build, fresh UEFI ISO, four-vCPU QEMU runtime markers, process reaping, and post-QEMU disk/ELF/FAT32 verification pass.

Not included in D52: constructors/destructors, TLS relocations, ET_DYN main executables, ASLR, generalized `argv`/`envp`, file-backed mappings, `clone`, `futex`, or real `ld-linux`/glibc execution. Those remain subsequent gates.


## D53 — ELF object lifecycle support

D53 adds bounded parsing of `DT_INIT`, `DT_FINI`, `DT_INIT_ARRAY` and
`DT_FINI_ARRAY` metadata for the main image, interpreter and dependency
objects. It rejects duplicate or incomplete tags, unterminated dynamic tables,
misaligned/oversized arrays, arrays outside file-backed PT_LOAD memory and
nonzero function targets outside executable PT_LOAD ranges. The kernel never
invokes lifecycle functions; callbacks execute in Ring 3.

D53-R2-R2-R2 is accepted at its stated scope from the supplied Fedora 45 run:
92/92 workspace tests and inherited QEMU gates passed, including populated
manifest construction, post-relocation pointer validation, read-only
publication and interpreter auxv handoff. That run did not exercise non-empty
lifecycle arrays or callback execution. R2-R2-R3 adds Ring-3 constructor
dispatch and a guest fixture that proves direct-init/array and
dependency-before-main order; its Fedora 45 acceptance is pending. Process-exit
finalizers, reverse-order teardown and a general exactly-once re-entry guard
remain future gates.


### D53-R2-R1 — dependency lifecycle ordering groundwork (not runtime verified)

Keep stable dependency mapping slots in graph-discovery pre-order while
recording a separate unique dependency post-order for future Ring-3 constructor
dispatch. Reject duplicate order entries, invalid indexes and capacity overflow.
The current loader validates order coverage but does not yet publish a runtime
manifest or execute any lifecycle function. Required next steps: retain each
object's runtime load bias and lifecycle ranges; validate relocated function
pointers against mapped executable PT_LOAD ranges; pass a bounded manifest to
the interpreter; dispatch init arrays/direct init in dependency-first order;
and arrange reverse-order finalization on normal process exit. Add guest fixtures
for constructor/finalizer order, shared dependencies, failed-load rollback and
teardown before claiming runtime lifecycle support.


### D53-R2-R2-R1 — lifecycle manifest ABI groundwork (source candidate)

- [x] Retain lifecycle array virtual addresses and define bounded runtime
  manifest/record layouts with checked load-bias conversion.
- [x] Add manifest bounds, duplicate-bias and overflow unit tests.
- [ ] Retain each dependency's metadata through relocation and populate the
  manifest in dependency post-order, main object last.
- [ ] Validate post-relocation array function pointers against mapped executable
  segments; map the manifest read-only and publish it through auxv.
- [ ] Implement Ring-3 constructor dispatch and prove exactly-once ordering.
- [ ] Route normal process exit through reverse-order Ring-3 finalizers.
- [ ] Add guest fixtures proving constructor order, duplicate suppression,
  failed-load non-execution and finalizer order.


### D53-R2-R2-R2 — populated manifest and validated Ring-3 handoff (accepted)

- [x] Populate records from the dependency graph in DFS post-order, with the main executable last.
- [x] Validate relocated direct init/fini targets and array entries against each object's biased executable `PT_LOAD` ranges after relocations.
- [x] Map the fixed-size manifest into a dedicated user page, make it read-only/NX, and publish its address with auxv tag `0x6fff0001`.
- [x] Add tests for biased executable-range validation, manifest ordering/main-last placement, and unaligned array-address rejection.
- [x] User-supplied Fedora 45 run: 92/92 workspace tests and inherited four-vCPU QEMU gates passed, including read-only publication and auxv handoff.
- [x] Teach the Ring-3 interpreter fixture to validate manifest magic, version, object-count bound and main-last record through auxv.
- [ ] Dispatch constructors exactly once from the validated manifest.
- [ ] Add process-owned lifecycle state and reverse-order finalization on normal exit.

The accepted run verifies manifest construction and handoff only; it did not
exercise non-empty lifecycle arrays or callback execution.


### D53-R2-R2-R3 — Ring-3 constructor dispatch (accepted)

- [x] Iterate the bounded read-only manifest in dependency DFS post-order,
  with the main executable last.
- [x] Dispatch direct `DT_INIT` before that object's `DT_INIT_ARRAY` entries.
- [x] Skip null and reserved `-1` array slots and reject counts above 256.
- [x] Add a D52 dependency fixture with direct init plus a relocated init-array
  callback; the main executable's array callback checks the dependency marker.
- [x] Preserve W^X by keeping the dependency array in a separate RW PT_LOAD
  and using D48 RELATIVE relocation for its callback pointer.
- [ ] Run formatting, all workspace tests, release build, fresh ISO, four-vCPU
  Fedora 45 QEMU regressions and post-QEMU FAT32 verification.
- [ ] Implement process-owned finalizer state and reverse-order finalization
  on normal process exit.
- [ ] Add finalizer-order, failed-load non-execution and re-entry/exactly-once
  tests before claiming complete ELF lifecycle support.

The supplied 2026-11-29 Fedora 45 run accepted this increment at its stated
scope: 92/92 workspace tests, the constructor dispatch marker and the
dependency-before-main guest marker passed, together with inherited D45-D52
and D51 drain/idle/IRQ regressions.

### D53-R2-R2-R4 — Ring-3 finalizer dispatch (runtime accepted)

- [x] Store a per-process lifecycle manifest/finalizer handoff and exactly-once
  claim bit; reset the state on successful `execve` image replacement.
- [x] Redirect the first Linux `SYS_EXIT` into the Ring-3 interpreter.
- [x] Walk lifecycle objects in reverse manifest order; dispatch
  `DT_FINI_ARRAY` in reverse entry order, followed by `DT_FINI`.
- [x] Prove main-before-dependency teardown through guest shared-state callbacks.
- [x] Supplied Fedora 45 run passed 95/95 workspace tests, finalizer dispatch,
  process reaping and inherited D45-D52/D51 runtime gates.

### D54 — Ring-3 lifecycle finalizer hardening (guest/runtime accepted; disk gate unconfirmed)

- [x] Protect lifecycle manifest, interpreter finalizer text and dedicated
  finalizer stack against overlapping Linux `munmap` and `mprotect` requests.
- [x] Reject all five guest mapping-change attempts; preserve D53 finalizer
  order and Ring-3 dispatch.
- [x] The supplied D54 workspace log reports 98/98 tests.
- [ ] Recover or rerun the separate post-QEMU disk-verifier transcript.

### D55 — Ring-3 finalizer fault containment (guest/runtime accepted)

- [x] Execute the deliberate CPL3 `ud2` only after all D53 finalizer callbacks
  return and the dispatch-complete marker is emitted.
- [x] Contain vector 6 through the D54 one-shot lifecycle fault path.
- [x] Reap PID 13 without replaying callbacks; preserve D53 order/dispatch
  markers.
- [x] Supplied Fedora 45 workspace run: 98/98 tests passed.
- [x] Supplied guest run: D54 mapping gate, D53 order/dispatch, D55 injection,
  D54 containment, process reaping and D51 drain/idle/IRQ gates passed.
- [ ] Recover or rerun the separate post-QEMU disk-verifier transcript.

### D56 — Unified AERA project consolidation

- [x] Reconcile the D55 source candidate against the cumulative unified archive
  by relative path and SHA-256; all 282 D55 paths were present, with 280
  byte-identical source files and only the two root readmes requiring update.
- [x] Retain the additional source diffs, manifests, history, boot seed and
  D37/D53/D54 evidence from the cumulative archive.
- [x] Establish one Cargo workspace with `kernel`, `abi`, `quantum` and
  `linux-abi`; preserve executable milestone runners.
- [x] Add D55 runtime logs and a static D56 project-integrity verifier.
- [ ] Run the D56 static verifier and the complete D55 build/test/ISO/QEMU
  runner from this consolidated root on Fedora 45.
- [ ] Reconcile the user's separate persistent data disk when it is available;
  do not replace it with the deterministic test disk.

### D57 — Process-owned file and directory handles (2026-12-14)

- [x] Directory descriptors: read-only `openat` of directories,
  `O_DIRECTORY`/`EISDIR`/`ENOTDIR` discipline, `getdents64` with exact
  `linux_dirent64` records, cookies, partial-buffer and rewind semantics.
- [x] Directory-relative `openat`/`newfstatat`, absolute-path dirfd
  ignoring, `AT_EMPTY_PATH`, and `fstat` (including console character
  device stat).
- [x] `O_APPEND`/`O_CLOEXEC`/`O_NONBLOCK`/`O_LARGEFILE` support with
  explicit `EINVAL` rejection of creation/truncation/mutation flags;
  `dup2`/`dup3`; `fcntl` `F_GETFD`/`F_SETFD`/`F_GETFL`/`F_SETFL`/
  `F_DUPFD`/`F_DUPFD_CLOEXEC`; shared open-file-description offset/status
  across duplicates; execve CLOEXEC closing; teardown descriptor clearing.
- [x] Host verification: 104/104 kernel workspace tests, Galvin 3/3,
  FerriFirm subcrates 51/51, D56 verifier pass.
- [ ] QEMU guest acceptance for D57 (checklist in
  `LINUX-L3-D57-PROCESS-FILE-HANDLES.md`); bare-metal/ISO/QEMU not run in
  the D57 environment.
- [x] Next: FAT cluster allocation/file growth — done as D58 below.
  Directory mutation, per-process cwd, then terminal/shell remain.

### D58 — FAT32 cluster allocation and file growth (2026-12-14)

- [x] Writes crossing EOF extend existing regular files, allocating
  FAT clusters; `O_APPEND` now grows files. Empty files gain a first
  cluster; sparse gaps and fresh clusters are zeroed before linking.
- [x] All-or-nothing free-space pre-check (`ENOSPC` before any change),
  `EFBIG` past the FAT32 size limit, whole-chain validation before
  writing, mirrored vs active-only FAT updates, FSInfo free-count
  invalidation, directory entry (size/first cluster) published last.
- [x] Host verification: 110/110 kernel workspace tests including six
  in-memory-volume FAT32 growth tests.
- [ ] QEMU guest acceptance for D58 (checklist in
  `LINUX-L3-D58-FAT32-FILE-GROWTH.md`); bare-metal/ISO/QEMU not run in
  the D58 environment.
- [x] D59 directory mutation, first slice: `O_CREAT`/`O_EXCL` create
  regular files in existing directories (8.3 entries, deleted-slot
  reuse, terminator re-termination, full-directory growth) and `O_TRUNC`
  truncates and frees the chain, entry published before freeing.
- [x] Host verification: 115/115 kernel workspace tests including five
  in-memory-volume FAT32 create/truncate tests.
- [ ] QEMU guest acceptance for D59 (checklist in
  `LINUX-L3-D59-CREATE-TRUNCATE.md`); bare-metal/ISO/QEMU not run in
  the D59 environment.
- [x] D60 unlink: `unlinkat` (and legacy `unlink`) deletes regular
  files — short entry plus validated preceding LFN sequence marked
  deleted (entry-first ordering), whole cluster chain freed, FAT
  mirroring/FSInfo honoured; directories `EISDIR`, read-only files
  `EROFS`, `AT_REMOVEDIR` rejected until rmdir lands.
- [x] Host verification: 120/120 kernel workspace tests including five
  in-memory-volume FAT32 unlink tests.
- [ ] QEMU guest acceptance for D60 (checklist in
  `LINUX-L3-D60-UNLINK.md`); bare-metal/ISO/QEMU not run in the D60
  environment.
- [x] D61 rename: `renameat2` (plus `renameat` and legacy `rename`)
  renames regular files within/across existing directories — 8.3
  destination names, Linux replace semantics reusing the destination
  slot and freeing its chain, `RENAME_NOREPLACE` honoured,
  `RENAME_EXCHANGE`/`RENAME_WHITEOUT` rejected, publish-first
  ordering, LFN source dropped / replaced LFN deleted; directories
  `EISDIR`, read-only files `EROFS`.
- [x] Host verification: 125/125 kernel workspace tests including five
  in-memory-volume FAT32 rename tests.
- [ ] QEMU guest acceptance for D61 (checklist in
  `LINUX-L3-D61-RENAME.md`); bare-metal/ISO/QEMU not run in the D61
  environment.
- [x] D62 mkdir/rmdir: `mkdirat` (plus legacy `mkdir`) creates a
  subdirectory — 8.3 name, one allocated zeroed cluster with
  `.`/`..` entries (`..` = 0 for a root parent), parent entry
  published last, full-parent growth, `ENOSPC` pre-counted
  unchanged — and `unlinkat` with `AT_REMOVEDIR` (plus legacy
  `rmdir`) removes an empty directory entry-first, freeing its
  chain and deleting its LFN sequence; non-empty `ENOTEMPTY`,
  file `ENOTDIR`, root/`.`/`..` `EINVAL`, read-only `EROFS`.
- [x] Host verification: 131/131 kernel workspace tests including six
  in-memory-volume FAT32 mkdir/rmdir tests.
- [ ] QEMU guest acceptance for D62 (checklist in
  `LINUX-L3-D62-MKDIR-RMDIR.md`); bare-metal release build passed
  (nightly-2026-11-21, x86_64-unknown-none), ISO/QEMU not run in the
  D62 environment.
- [x] D63 directory rename: `renameat2` (plus `renameat` and legacy
  `rename`) renames directories within/across existing directories,
  completing the rename family — same-directory in place,
  cross-parent publish with `..` fix-up (0 for a root parent),
  own-subtree refusal `EINVAL` by `..`-chain ancestry,
  empty-directory destination replacement (chain freed, LFN
  deleted), non-empty destination `ENOTEMPTY`, directory onto file
  `ENOTDIR`, file onto directory `EISDIR`, root/`.`/`..` `EINVAL`,
  read-only source/destination/parents `EROFS`, full destination
  growth with `ENOSPC` pre-counted unchanged.
- [x] Host verification: 137/137 kernel workspace tests including six
  in-memory-volume FAT32 directory-rename tests.
- [ ] QEMU guest acceptance for D63 (checklist in
  `LINUX-L3-D63-DIRECTORY-RENAME.md`); bare-metal release build
  passed (nightly-2026-11-21, x86_64-unknown-none), ISO/QEMU not
  run in the D63 environment.
- [x] D64 long-name creation: `O_CREAT`, `mkdirat`, and
  `renameat2` destinations accept VFAT long names (up to 255
  UTF-16 units) on the persistent FAT32 root, publishing an LFN
  entry sequence plus a deterministic generated 8.3 alias (`~n`
  collision-checked against short entries, volume labels, and
  existing long names); 8.3 names keep short-only entries.
  Contiguous slot-run allocation (deleted/terminator/post-
  terminator slots, re-termination), multi-cluster directory
  growth with `ENOSPC` pre-counted byte-identical, rename reusing
  a replaced destination's or source's LFN sequence tail when
  long enough, invalid/reserved names `EINVAL`, past 255 units
  `ENAMETOOLONG`.
- [x] Host verification: 144/144 kernel workspace tests including
  seven in-memory-volume FAT32 long-name tests.
- [ ] QEMU guest acceptance for D64 (checklist in
  `LINUX-L3-D64-LONG-NAME-CREATION.md`); bare-metal release build
  passed (nightly-2026-11-21, x86_64-unknown-none), ISO/QEMU not
  run in the D64 environment.
- [x] Next: per-process cwd — done as D65 below. Terminal/shell
  remains.

### D65 — per-process working directory (2026-12-21)

- [x] `chdir` (80), `fchdir` (81), and `getcwd` (79) on the
  persistent FAT32 root; each process starts at `/`, the cwd is
  preserved across `execve`, and `AT_FDCWD` plus every other
  relative path (legacy syscalls, `readlink`, relative
  `execve`) resolves against the process cwd instead of the
  fixed VFS root. The stored cwd is the normalised absolute
  path (`.`/`..`/duplicate slashes collapse); failed `chdir`
  leaves it unchanged; `getcwd` returns the length including
  the NUL, with `EINVAL` for size 0 and `ERANGE` when too small.
- [x] Host verification: 148/148 kernel workspace tests including
  four new cwd normalisation/getcwd/state tests.
- [ ] QEMU guest acceptance for D65 (checklist in
  `LINUX-L3-D65-PER-PROCESS-CWD.md`); bare-metal release build
  passed (nightly-2026-11-21, x86_64-unknown-none), ISO/QEMU not
  run in the D65 environment.
- [x] Next: terminal/shell, starting with console stdin — done
  as D66 below. Pipes/fork remain.

### D66 — console stdin (2026-12-22)

- [x] `read` on fd 0 (and duplicates) returns canonical lines
  from the PS/2 keyboard queue instead of `EBADF`, through a
  fixed line discipline (`kernel/src/console.rs`) with serial
  echo: Backspace/DEL, Ctrl-W, and Ctrl-U edit the pending
  line, Ctrl-C discards it (no signals yet), Ctrl-D flushes a
  partial line or queues a one-shot EOF, one line per read,
  short buffers split lines. Blocking reads wait in the syscall
  dispatcher (`sti; hlt; cli`, outside the process-manager
  lock; the reader stays Running on the BSP until a line
  completes — Linux syscall frames cannot be parked yet);
  `O_NONBLOCK` reads return `EAGAIN`.
- [x] Host verification: 155/155 kernel workspace tests
  including seven new console line-discipline tests.
- [ ] QEMU guest acceptance for D66 (checklist in
  `LINUX-L3-D66-CONSOLE-STDIN.md`); bare-metal release build
  passed (nightly-2026-11-21, x86_64-unknown-none), ISO/QEMU
  not run in the D66 environment.
- [x] Next: pipes — done as D67 below. Fork/clone remains.

### D67 — pipes (2026-12-23)

- [x] `pipe2` (293, plus legacy `pipe` 22) creates a bounded
  16 KiB in-kernel pipe (`kernel/src/pipe.rs`, at most 16 pipes)
  whose read/write ends are ordinary descriptors: `dup` family,
  `fcntl` (`O_NONBLOCK` shared per description, `O_APPEND`
  dropped), `close`, execve `O_CLOEXEC`, and teardown all apply,
  with open-end counts derived from the descriptor tables. EOF
  when every write end closes, `EPIPE` when every read end
  closes (no `SIGPIPE` — no signals yet), `PIPE_BUF`-atomic
  writes, partial writes past `PIPE_BUF`, invalid flags
  `EINVAL` (including packet-mode `O_DIRECT`), bad output
  pointer `EFAULT` creating nothing, fewer than two free
  descriptors `EMFILE` allocating nothing, full pipe table
  `ENFILE`. Blocking policy: a dispatcher wait would deadlock
  (no interrupt produces pipe data and the counterpart cannot be
  scheduled while the frame waits), so a read/write that cannot
  progress returns `EAGAIN` with or without `O_NONBLOCK` — a
  documented deviation until syscall frames can park.
- [x] Host verification: 165/165 kernel workspace tests
  including ten new pipe/descriptor/flag tests.
- [ ] QEMU guest acceptance for D67 (checklist in
  `LINUX-L3-D67-PIPES.md`); bare-metal release build passed
  (nightly-2026-11-21, x86_64-unknown-none), ISO/QEMU not run in
  the D67 environment.
- [x] Next: fork — done as D68 below. Clone/vfork remain ENOSYS.

### D68 — fork first slice (2026-12-24)

- [x] `fork` (57) duplicates the current Linux process with a
  deep-copied address space (no copy-on-write; every reachable
  table/data frame copied through the HHDM under the
  address-space lock, leaf flags replicated exactly including
  PROT_NONE, parent pre-validated, partial child destroyed on
  failure), an exact descriptor-table copy with fresh child-PID
  capabilities (shared object_id/pipe_id, so file offsets, pipe
  ends, and F_SETFL status are shared across parent/child;
  shared-offset/status updates now span every process table),
  inherited cwd/brk/mmap cursor/FS base/live FPU image/
  lifecycle state, recorded parent PID, and a Ready child
  resuming at the SYSCALL return address with RAX 0 while the
  parent returns the child PID. `getppid` (110) reports the
  recorded parent or 1. Errors: table full/PID exhaustion
  EAGAIN before allocating, capability exhaustion EMFILE with
  rollback, copy failure ENOMEM, no partial child published.
  The child's scheduler-service flag is false so short-lived
  children neither fail nor count toward the scheduler
  benchmark gate.
- [x] Host verification: 173/173 kernel workspace tests
  including eight new fork tests (entry-flag replication,
  child context/RFLAGS sanitisation, descriptor inheritance,
  cross-table shared offset/status, getppid, table-full
  decision). The page-table deep copy is bare-metal-only.
- [ ] QEMU guest acceptance for D68 (checklist in
  `LINUX-L3-D68-FORK.md`); bare-metal release build passed
  (nightly-2026-11-21, x86_64-unknown-none), ISO/QEMU not run in
  the D68 environment.
- [x] Next: wait4/zombie retention — done as D69 below
  (syscall-frame parking deferred to D70). Clone/vfork and
  signals after that.

### D69 — wait4 and zombie retention (2026-12-25)

- [x] `exit`/`exit_group` (231, as exit; no threads yet) record
  the masked exit status before any finalizer redirect; at
  teardown (address space, descriptors including pipe ends, and
  capabilities already released) a child with a live recorded
  parent is retained as a zombie (`ProcessState::Zombie`, PID/
  parent/status only, kernel stack zeroed, never schedulable,
  slot held against fork), while loader-created, orphan, and
  zombie-parent children free immediately and an exiting
  process frees its zombie children (no reparenting yet).
  `wait4` (61) reaps by specific PID or any child (lowest
  zombie slot), writes the `WEXITSTATUS` status and a zeroed
  144-byte `rusage`, validates both pointers before freeing
  (bad pointer `EFAULT`, zombie retained), supports `WNOHANG`
  only (other options `EINVAL`), process-group forms `EINVAL`,
  no matching child `ECHILD`. Blocking wait with only live
  children is `EAGAIN` — the D67 deviation; syscall-frame
  parking is deferred to D70. No `SIGCHLD` yet.
- [x] Host verification: 185/185 kernel workspace tests
  including twelve new wait/zombie tests (option/status/rusage
  contracts in linux-abi; retention, reap, selection, ECHILD/
  EINVAL/EFAULT, parent-exit freeing, slot holding, pipe-EOF
  teardown in the kernel).
- [ ] QEMU guest acceptance for D69 (checklist in
  `LINUX-L3-D69-WAIT4-ZOMBIE.md`); bare-metal release build
  passed (nightly-2026-11-21, x86_64-unknown-none), ISO/QEMU not
  run in the D69 environment.
- [x] Next: D70 syscall-frame parking/wait queues — done as
  D70 below. Clone/vfork, signals, and a shell after that.

### D70 — syscall-frame parking / wait queues (2026-12-26)

- [x] A blocking Linux syscall that cannot progress parks the
  process (`ProcessState::Blocked` + `LinuxWaitReason`:
  `ChildWait`, `PipeRead`, `PipeWrite`, `ConsoleRead`) and
  retries the whole `syscall` instruction when the counterpart
  event wakes it, retiring the D67/D69 `EAGAIN` deviation and
  the D66 dispatcher console wait. Blocking `wait4` wakes on a
  matching child's zombification (specific-PID waits are not
  woken by siblings); pipe readers wake on data or last-writer
  close (EOF), writers on space or last-reader close (`EPIPE`);
  console readers park and wake via the IRQ0 scan once
  keyboard input is queued. `O_NONBLOCK`/`WNOHANG` unchanged.
  Exactly one wait mechanism (sleep/IPC/Linux) may be armed,
  audit-enforced; fork/execve/teardown clear wait state;
  last-runnable exit with blocked waiters idles instead of
  reporting a drained workload, and an unsatisfiable waiter
  deadlocks in idle as on Linux. No signals/`EINTR` yet.
- [x] Host verification: 192/192 kernel workspace tests
  including seven new parking tests (wake matching, pipe/
  console park-vs-`EAGAIN` decisions, blocked-wait validation,
  retry context). The live park switch/retry is bare-metal-only.
- [ ] QEMU guest acceptance for D70 (checklist in
  `LINUX-L3-D70-SYSCALL-PARKING.md`); bare-metal release build
  passed (nightly-2026-11-21, x86_64-unknown-none), ISO/QEMU not
  run in the D70 environment.
- [x] Next: clone/vfork — done as D71 below. Signals and a
  shell after that.

### D71 — clone (fork-equivalent) and vfork (2026-12-27)

- [x] `clone` (56) creates the exact D68 fork child
  (deep-copied address space, shared descriptors/offsets/pipe
  ends, inherited cwd/brk/mmap cursor/FPU, `wait4`/zombie
  retention) with an optional child stack, `CLONE_SETTLS` FS
  base, `CLONE_PARENT_SETTID`/`CLONE_CHILD_SETTID` PID writes
  (pointers validated before publication, child write into
  the copied space via the HHDM), `CLONE_CHILD_CLEARTID`
  clearing at teardown before the space is destroyed (no
  futex wake yet), and a recorded exit signal (0/`SIGCHLD`,
  no delivery yet; 0-signal children still retained for
  `wait4`). Sharing/thread/namespace flags, `CLONE_VFORK`,
  other exit signals, and unknown bits are `EINVAL`, no child.
- [x] `vfork` (58) creates the same deep-copy child (not a
  shared address space — stronger than Linux, since the
  parked parent cannot observe it) and parks the parent in
  `VforkWait` until the child execve's successfully or
  exits/tears down (kernel-internal terminate included; a
  failed execve keeps it parked). The parent resumes after
  the syscall with RAX = child PID, never retrying; wake
  matching is exact to the named child; a pre-commit park
  failure returns the child PID unparked, logged.
- [x] Host verification: 200/200 kernel workspace tests
  including eight new D71 tests (clone flag parsing, vfork
  wake precision, resume context, stack/FS-base overrides,
  child context, clear-child-tid decision, blocked-wait
  audit). The deep copy, tid writes, park switch, and wake
  delivery are bare-metal-only.
- [ ] QEMU guest acceptance for D71 (checklist in
  `LINUX-L3-D71-CLONE-VFORK.md`); bare-metal release build
  passed (nightly-2026-11-21, x86_64-unknown-none), ISO/QEMU
  not run in the D71 environment.
- [x] Next: signals first slice — done as D72 below
  (without EINTR: no handlers yet). A shell after that.

### D72 — signals first slice (2026-12-28)

- [x] Per-process signal state (pending/blocked masks,
  dispositions, stopped flag) with Linux fork inheritance
  (blocked/dispositions inherited, pending empty) and
  execve reset (blocked/pending preserved, `SIG_IGN` stays,
  other dispositions reset to `SIG_DFL`).
  `rt_sigaction` (13) and `rt_sigprocmask` (14) accept only
  `SIG_DFL`/`SIG_IGN`: a handler address is `EINVAL`, never
  stored, because handler-frame delivery with
  `rt_sigreturn` is not implemented yet and accepting a
  handler that is never called would be worse than
  refusing. `sigsetsize` must be 8; pointers are validated
  before anything changes; `SIGKILL`/`SIGSTOP` cannot be
  caught, blocked, or ignored.
- [x] `kill` (62) for `pid > 0` and signal 0–31 (0 is the
  existence check); process-group/broadcast forms are
  `EINVAL` (no process groups), unknown PID is `ESRCH`, a
  zombie discards the signal, and there is no `EPERM`
  (single-user). The Linux default-action table for 1–31
  applies, including core signals terminating with no
  `WCOREDUMP` bit (no core dumps) and a minimal stopped
  state: stopped processes are never selected, a parked
  process retries its syscall only after `SIGCONT`, a
  self-stop parks resuming after the syscall, and
  `SIGCONT` always resumes (even blocked/ignored) and then
  acts on signals queued while stopped. No `WUNTRACED`
  job-control reporting yet.
- [x] Generated signals: `SIGCHLD` at child exit honouring
  the recorded clone exit signal (0 generates nothing and
  the child is still retained for `wait4`; a
  `SIG_IGN`/`SA_NOCLDWAIT` parent auto-reaps), `SIGPIPE` on
  a readerless pipe write (default kills the writer,
  `SIG_IGN`/blocked returns `EPIPE`), and console Ctrl-C
  `SIGINT` to the reading process (no foreground group).
  Signal deaths report `WIFSIGNALED`/`WTERMSIG` through
  `wait4`. Blocked/ignored/default-ignore signals never
  wake a parked process; there is no `EINTR` without
  handlers.
- [x] Host verification: 211/211 kernel workspace tests
  including eleven new D72 tests (signal table/mask/status
  contracts, sigaction/sigprocmask validation and delivery,
  generation decisions, kill targeting, fork/exec
  inheritance, SIGCHLD/SIGPIPE/SIGINT decisions, stop-park
  wake precision, pending ordering, signal-death reap).
  Live teardown/park/selection paths are bare-metal-only.
- [ ] QEMU guest acceptance for D72 (checklist in
  `LINUX-L3-D72-SIGNALS.md`); bare-metal release build
  passed (nightly-2026-11-21, x86_64-unknown-none), ISO/QEMU
  not run in the D72 environment.
- [x] Next: handler delivery — done as D73 below. execve
  argv/envp stack packing after that, then a shell.

### D73 — signal handler delivery (2026-12-29)

- [x] `rt_sigaction` accepts handler dispositions carrying
  `SA_RESTORER` with a user-range restorer (Linux x86-64
  requires it; glibc/musl always supply one). Supported
  flags each have their Linux effect (`SA_RESTART`,
  `SA_NODEFER`, `SA_RESETHAND`, `SA_SIGINFO`,
  `SA_NOCLDWAIT`; `SA_NOCLDSTOP` stored, no observable
  effect without `WUNTRACED`); `SA_ONSTACK` and unknown
  bits are `EINVAL`, never silently ignored. The D72
  handler limit is superseded.
- [x] Delivery builds the real Linux-layout 560-byte
  `rt_sigframe` (pretcode restorer, `ucontext`/`gregs`,
  `uc_sigmask`, `siginfo` with recorded `si_pid`) below
  the red zone, written through the target address space
  with all pages validated first. Delivery points:
  syscall return for the running process, dispatch
  (`mark_running`) for a Ready/parked/preempted process —
  the preemption-return point — and parked-syscall wake
  at generation time. Lowest-numbered pending caught
  signal first; signal blocked during the handler unless
  `SA_NODEFER`, plus `sa_mask`. FPU/SIMD preserved
  kernel-side on a bounded depth-4 PCB stash, never
  restored from a user image.
- [x] `rt_sigreturn` (15) validates the user frame before
  resuming it: user-range mapped-executable RIP, writable
  stack, RFLAGS sanitised to arithmetic flags plus IF,
  blocked mask sanitised, selectors never read from the
  frame. A forged/unreadable frame, or a frame that
  cannot be built on the syscall-return path, terminates
  the process with `SIGSEGV`; at dispatch the signal
  stays pending.
- [x] `EINTR` vs `SA_RESTART`: a blocking wait4/pipe/
  console call interrupted by a caught signal returns
  `EINTR` after the handler, or retries the `syscall`
  instruction under `SA_RESTART`, re-deciding the call
  with nothing transferred or reaped twice. Caught
  `SIGCHLD`/`SIGPIPE`/`SIGINT`/`SIGCONT`/stop signals all
  deliver; a vfork parent is not woken early and a
  stopped process waits for `SIGCONT`. Fork inherits
  handlers, execve resets them to `SIG_DFL`.
- [x] Host verification: 219/219 kernel workspace tests
  including eight new D73 tests (sigaction validation,
  frame layout/round trip, sigreturn forged-frame
  validation, caught generation, delivery selection/mask/
  resethand, EINTR vs restart, fork/exec inheritance).
  Live frame construction, redirection, FPU stash, and
  parked wake are bare-metal-only.
- [ ] QEMU guest acceptance for D73 (checklist in
  `LINUX-L3-D73-SIGNAL-HANDLERS.md`); bare-metal release
  build passed (nightly-2026-11-21, x86_64-unknown-none),
  ISO/QEMU not run in the D73 environment.
- [x] Next: execve argv/envp stack packing — done as D74
  below. Then a shell; synchronous fault signals and
  `sigaltstack` after that.

### D74 — execve argv/envp stack packing (2026-12-30)

- [x] `execve` copies argv/envp out of the old address
  space into bounded kernel staging before loading, so a
  bad pointer is `EFAULT` and an over-cap vector (64 argv /
  64 envp entries, 1536 total string bytes) is `E2BIG`,
  both leaving the old image intact. NULL/empty argv
  becomes `argc == 1`, `argv[0] == ""`, as on current
  Linux; NULL envp is an empty environment.
- [x] The initial stack is the Linux x86-64 layout: argc,
  argv pointers + NULL, envp pointers + NULL, auxv,
  zero padding, strings at the top; entry `rsp` 16-byte
  aligned, with a 1024-byte reserve below it on the one
  stack page. Auxv carries only known values: static
  `AT_PHDR`/`AT_PHENT`/`AT_PHNUM` (when the phdr table is
  mapped), `AT_PAGESZ`, `AT_ENTRY`; dynamic images keep
  their existing set including `AT_BASE` and the private
  lifecycle tag. No uid/`AT_RANDOM`/`AT_PLATFORM` entries
  are invented. The D45/D55 interpreter fixtures walk the
  vectors generically instead of assuming auxv at
  `rsp+24`; their `.bin` fixtures were regenerated.
- [x] Host verification: 226/226 kernel workspace tests
  including seven new D74 tests (layout/alignment/
  termination, empty-argv insertion, caps at the boundary,
  oversize rejection, padding/non-UTF-8, fits/pack
  agreement). Live copy-out and stack installation are
  bare-metal-only.
- [ ] QEMU guest acceptance for D74 (checklist in
  `LINUX-L3-D74-EXECVE-ARGV-ENVP.md`); bare-metal release
  build passed (nightly-2026-11-21, x86_64-unknown-none),
  ISO/QEMU not run in the D74 environment.
- [x] Next: a shell first slice — done as D75 below.
  Synchronous fault signals, `sigaltstack`, and a
  growable stack (lifting the D74 caps) after that.

### D75 — shell first slice, `aera-sh` (2026-12-31)

- [x] New workspace crate `shell/` (package `aera-sh`): a
  pure allocation-free `no_std` core (line parsing with
  single/double quotes, escapes, `#` comments at token
  start; built-in classification/validation; fixed
  `PATH=/bin` resolution; `wait4` status decoding) and a
  freestanding binary speaking raw Linux x86-64 syscalls.
  Prompt `aera$ ` on fd 1, buffered line input from fd 0
  (short reads accumulated, piped lines carried over, EOF
  forms handled), built-ins `cd` (bare `cd` to `/`; no
  home model yet), `pwd`, `exit [0-255]` (bare `exit` uses
  the last status), and `help`; external commands via
  `fork`/`execve`/`wait4` with argv as typed and the fixed
  environment `PATH=/bin`, `TERM=aera` (no invented
  `HOME`/`USER`). Caps: 512-byte line, 32 tokens, 256-byte
  resolved path; all buffers fixed BSS. No pipes,
  redirection, job control, globbing, variables, history,
  or termios; no signal handlers installed, so Ctrl-C
  kills the shell. The one kernel change is the execve
  alias `/bin/aera-sh` → `/AERASH.ELF`; the binary is
  built, not installed on any disk image, and no boot
  path launches it yet.
- [x] The shell builds as a static `ET_EXEC` image at
  `0x400000` with three readable, page-disjoint `PT_LOAD`
  segments (R+X/R/R+W), the shape the loader accepts. The
  kernel linker script moved from the workspace
  `.cargo/config.toml` into `kernel/build.rs` so each
  bare-metal binary passes its own script; kernel entry
  unchanged. The D56 verifier now expects five crates.
- [x] Host verification: 242/242 kernel workspace tests
  including 16 new `aera-sh` tests (parsing, quotes,
  escapes, comments, caps, built-ins, exit bounds, path
  resolution, wait decoding, fixed environment). The
  built bare-metal ELF was also run directly on the Linux
  host as a syscall-logic check; that is not guest
  evidence.
- [ ] QEMU guest acceptance for D75 (checklist in
  `LINUX-L3-D75-SHELL.md`); bare-metal release builds of
  kernel and shell passed (nightly-2026-11-21,
  x86_64-unknown-none), ISO/QEMU not run in the D75
  environment.
- [ ] Next: install/launch the shell (`/AERASH.ELF` on
  the FAT image, started as the console session) and
  prove it in QEMU; then shell pipes/redirection, job
  control after process groups; synchronous fault
  signals, `sigaltstack`, and a growable stack remain
  the kernel-side follow-ons.
