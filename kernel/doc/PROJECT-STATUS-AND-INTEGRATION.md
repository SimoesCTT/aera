# AERA D56 — unified project and integration status

**Snapshot date:** 2026-11-29 (UTC)  
**Canonical source root:** this `AERA/` directory.  
**Project boundary:** AERA only; FerriFirm remains separate.

## D56 outcome

AERA now has one authoritative source tree and one Cargo workspace. The
workspace contains four crates: `kernel`, `abi`, `quantum`, and `linux-abi`.
The active D53, D54 and D55 runners, shared ELF/FAT32 fixtures, architecture
documentation, milestone history, source-lineage patches, recovered runtime
evidence and the boot-media seed used by the D55 runner are kept under this
root. There is no nested project checkout or competing kernel source root.

D56 reconciles and packages the cumulative project; it does not claim to have
completed the OS, implemented absent userspace services, or changed the kernel
implementation. No Rust kernel source was rewritten during consolidation.

## Source reconciliation

Inputs compared:

- `AERA-COMPREHENSIVE-UNIFIED-2026-11-29.zip` — SHA-256
  `d85fa15e17be23ee`…`6e70fd08` (4,176,340 bytes).
- `AERA-D55-RING3-FINALIZER-FAULT-CONTAINMENT-SOURCE-CANDIDATE.zip` — SHA-256
  `fdad8cefb472454df71757d1e218631961e3a8021944c884cf54d97951f0573f`
  (1,758,458 bytes).

The D55 candidate contained 282 files. All 282 relative paths were present in
the cumulative archive; 280 matched byte-for-byte. The only differing common
files were the top-level `README.md` and `AERA-README.md`, which were reconciled
with the D55 versions and updated to record the supplied D55 run. The cumulative
archive contained 37 additional files: source inventories/checksums, the
integration report, D52-R7→D55 source diffs and binary manifests, source-lineage
notes, D37/D53/D54/package-validation evidence, historical NMI artifacts, and
the R7 ISO boot tree. These were retained rather than discarded.

The source-lineage patches and binary manifests remain under
`doc/history/source-diffs/`. The D55 package's original notes remain as a
historical description of the source candidate at packaging time; the later
Fedora runtime result is recorded separately in `evidence/D55/` and the D55
technical note.

## Canonical layout

- `kernel/` — the one AERA kernel source tree
- `abi/` — shared native ABI crate
- `linux-abi/` — Linux x86-64 ABI definitions
- `quantum/` — QRE crate
- `doc/` — architecture, Linux ABI design, roadmap, milestone history and
  source-lineage diffs
- `evidence/` — original D37, D53, D54 and D55 run evidence plus package checks
- `history/` — historical artifacts retained for provenance
- `iso_root-r7/`, `aera-nmi-r7.iso`, `OVMF_VARS_R7.fd` — boot-media seed and
  variable template required by the D55 runner
- `build-linux-l3-d53.sh`, `build-linux-l3-d54.sh`,
  `build-linux-l3-d55.sh` — retained milestone runners; D55 is the current
  comprehensive acceptance runner
- `scripts/verify-d56-consolidation.sh` — static project-integrity check

There is one root `[workspace]` declaration and four member crate manifests.
No `target/`, nested `.git`, or generated Python cache files are part of D56.
The R7 ISO is intentionally retained because the D55 runner consumes it as
its base ISO; it is not represented as a newly built D55 ISO.

## Verification ledger

| Scope | Supplied evidence | D56 status |
|---|---|---|
| D37-C-R7 NMI/IST2 | Historical R7 evidence and acceptance records | Accepted for recorded four-vCPU QEMU scope |
| D43–D50 Linux ABI | Cumulative milestone records and inherited D55 guest regressions | Previously accepted at their recorded scopes |
| D51 service drain/idle | D55 serial log: broker and clients reaped, process table empty, BSP idle and hardware IRQ wakeup | Runtime PASS |
| D52 symbol versions | D55 serial log retains exact-version resolution and missing-version rejection | Runtime regression PASS |
| D53 lifecycle | D55 serial log: manifest handoff, finalizer order and Ring-3 dispatch | Runtime regression PASS |
| D54 mapping hardening | D55 serial log: all five mapping-change attempts rejected and immutable marker emitted | Guest/runtime PASS; post-QEMU disk transcript not supplied |
| D55 fault containment | 98 workspace tests; deliberate CPL3 `ud2`; vector-6 containment; PID 13 reaped; inherited service drain/idle/IRQ gates | Workspace and guest-runtime PASS; post-QEMU disk transcript not supplied |
| D56 consolidation | Source-path/hash comparison, one-workspace inspection, static verifier and archive checks | Source consolidation complete; Fedora rebuild still required |

### D55 test and guest details

The supplied workspace test log reports ABI 6, kernel 53, Linux ABI 6 and QRE
33: **98 passed, 0 failed**. The serial log contains exactly once each:

- `AERA D54 finalizer mappings immutable PASS`
- `AERA D53 finalizer order main->dependency PASS`
- `AERA D53 Ring-3 finalizer dispatch PASS`
- `AERA D55 deliberate finalizer fault injected`
- `[LINUX-ABI] D54 finalizer fault contained: PID 13 vector=6 RIP=0x400014e3 error=0x0`
- `[PROCESS] PID 13 exited and was reaped; scheduling next runnable context.`

The run also confirms three APs completed the D25 SMP workload with the
scheduler remaining BSP-only, PS/2 IRQ1 make/break events, D51 input-service
shutdown, zero remaining processes, permanent BSP idle and successful hardware
IRQ wakeup. The compiler emitted 37 non-fatal warnings.

The user supplied serial, debugcon and workspace-test logs; no separate
post-QEMU host disk-verifier transcript was included. Do not mark that
postflight disk gate passed without its output.

## Canonical Fedora 45 validation

From this project root, run:

```bash
bash scripts/verify-d56-consolidation.sh
bash build-linux-l3-d55.sh
```

The D55 runner performs formatting, workspace tests, the bare-metal release
build, fresh UEFI ISO creation, four-vCPU QEMU acceptance and post-QEMU disk
verification. It writes runtime evidence under `linux-l3-d-d55-logs/`. The
D56 static verifier does not substitute for any Rust or QEMU test.

The consolidation environment has no Cargo, rustc, rustfmt or QEMU; therefore
no D56-local Rust test, release build, fresh ISO or QEMU result is claimed.
The supplied Fedora D55 tests/runtime are preserved as evidence, not silently
re-run or re-labelled as a D56 build.

## Storage boundary

The recovered archives did not contain the user's older persistent
`aera-data.img` / `aera-disk.img`. No user-data disk has been fabricated,
replaced or included. The deterministic 512-MiB GPT/FAT32 D55 test disk can be
regenerated from the checked-in fixtures by the D55 runner. Keep the test disk
separate from any personal persistent disk.

## Product boundary and next work

AERA is a bootable bare-metal Rust kernel with substantial native services and
incremental Linux x86-64 ABI compatibility. It is not yet a completed Fedora
replacement or a finished desktop OS. Real `ld-linux`/glibc, broader Linux
threading/runtime semantics, Fedora userspace, complete persistent VFS service
semantics, terminal/shell, desktop, device breadth and physical-PC compatibility
remain future work. QEMU acceptance is not physical hardware certification.

D57 (2026-12-14, host-tested source milestone; no QEMU run claimed) implements
process-owned file and directory handles on the persistent FAT32 root:
directory descriptors with `getdents64`, directory-relative
`openat`/`newfstatat`, `AT_EMPTY_PATH`, `fstat`, `dup2`/`dup3`, `fcntl`
descriptor/status flags, `O_APPEND`/`O_CLOEXEC`/`O_NONBLOCK`/`O_DIRECTORY`/
`O_LARGEFILE`, exec-time CLOEXEC closing, and teardown descriptor clearing.
See `LINUX-L3-D57-PROCESS-FILE-HANDLES.md` for semantics and the future
QEMU guest acceptance checklist.

D58 (2026-12-14, host-tested source milestone; no QEMU run claimed) adds
FAT32 cluster allocation and file growth: writes crossing EOF extend
existing regular files (`O_APPEND` grows files), empty files gain a first
cluster, sparse gaps are zero-filled, growth is all-or-nothing against
free space (`ENOSPC`/`EFBIG` before any change), FAT mirroring and FSInfo
invalidation are honoured, and the directory entry is published last.
See `LINUX-L3-D58-FAT32-FILE-GROWTH.md`.

D59 (2026-12-15, host-tested source milestone; no QEMU run claimed) adds
the first directory-mutation slice: `O_CREAT`/`O_EXCL` create regular
files in existing directories (FAT 8.3 entries only; longer names are
`ENAMETOOLONG`), reusing deleted slots, re-terminating converted
terminators, and growing a full directory by one cluster; `O_TRUNC`
truncates regular files and frees their chains, publishing the entry
before freeing. See `LINUX-L3-D59-CREATE-TRUNCATE.md`.

D60 (2026-12-16, host-tested source milestone; no QEMU run claimed) adds
`unlinkat` (and legacy `unlink`) for regular files: the short entry and
its validated preceding LFN sequence are marked deleted entry-first,
then the whole cluster chain is freed with FAT mirroring and FSInfo
invalidation honoured; directories are `EISDIR`, read-only files
`EROFS`, and `AT_REMOVEDIR` is rejected until rmdir lands. See
`LINUX-L3-D60-UNLINK.md`.

D61 (2026-12-17, host-tested source milestone; no QEMU run claimed)
adds `renameat2` (plus `renameat` and legacy `rename`) for regular
files within/across existing directories: 8.3 destination names,
Linux replace semantics (destination slot reused, its LFN sequence
deleted and chain freed), `RENAME_NOREPLACE` honoured and
`RENAME_EXCHANGE`/`RENAME_WHITEOUT` rejected, publish-first ordering
with both chains validated before any change; directories are
`EISDIR` and read-only files `EROFS`. See
`LINUX-L3-D61-RENAME.md`.

D62 (2026-12-18, host-tested source milestone; no QEMU run claimed)
adds `mkdirat` (plus legacy `mkdir`) and `unlinkat` with
`AT_REMOVEDIR` (plus legacy `rmdir`): mkdir allocates and zeroes one
cluster with `.`/`..` entries (`..` = 0 for a root parent) and
publishes the parent entry last, growing a full parent and
pre-counting clusters so `ENOSPC` changes nothing; rmdir removes
only empty directories entry-first, deleting any LFN sequence and
freeing the chain, with non-empty `ENOTEMPTY`, file `ENOTDIR`,
root/`.`/`..` `EINVAL`, and read-only `EROFS`. See
`LINUX-L3-D62-MKDIR-RMDIR.md`.

D63 (2026-12-19, host-tested source milestone; no QEMU run claimed)
completes the rename family: `renameat2` (plus `renameat` and legacy
`rename`) renames directories within/across existing directories —
same-directory in place, cross-parent publish-first with the moved
directory's `..` entry fixed up to the new parent (0 for the root),
renaming into its own subtree refused `EINVAL` by `..`-chain
ancestry, an empty-directory destination replaced with its chain
freed and LFN sequence deleted, a non-empty destination
`ENOTEMPTY`, directory onto file `ENOTDIR`, file onto directory
`EISDIR`, root/`.`/`..` `EINVAL`, and read-only
source/destination/parent directories `EROFS` (extending D61's
parent check to file renames too). See
`LINUX-L3-D63-DIRECTORY-RENAME.md`.

D64 (2026-12-20, host-tested source milestone; no QEMU run claimed)
adds long-name creation: `O_CREAT`, `mkdirat`, and `renameat2`
destinations accept VFAT long names up to 255 UTF-16 units,
publishing an LFN entry sequence plus a deterministic generated
8.3 alias collision-checked against short entries, volume labels,
and existing long names, while 8.3 names keep short-only entries.
Slot runs are contiguous (deleted/terminator/post-terminator
slots, re-termination), directory growth is multi-cluster with
`ENOSPC` pre-counted byte-identical, and rename reuses a replaced
destination's or source's LFN sequence tail when long enough.
See `LINUX-L3-D64-LONG-NAME-CREATION.md`.

D65 (2026-12-21, host-tested source milestone; no QEMU run
claimed) adds a per-process working directory: `chdir`/`fchdir`/
`getcwd`, with `AT_FDCWD` and every other relative path
(including legacy syscalls, `readlink`, and relative `execve`)
resolving against the process cwd instead of the fixed VFS
root. The stored cwd is the normalised absolute path, preserved
across `execve`. See `LINUX-L3-D65-PER-PROCESS-CWD.md`.
Descriptors and the cwd remain path-based (an unlinked, renamed,
or removed open node or cwd is not followed).

D66 (2026-12-22, host-tested source milestone; no QEMU run
claimed) adds console stdin, the first terminal/shell slice:
`read` on fd 0 returns canonical lines from the PS/2 keyboard
queue through a fixed line discipline with serial echo
(Backspace/DEL, Ctrl-W/Ctrl-U editing, Ctrl-C discarding the
pending line, Ctrl-D partial-line flush and one-shot EOF, one
line per read). Blocking reads wait in the syscall dispatcher
with `sti; hlt; cli` outside the process-manager lock (the
reader stays Running on the BSP; Linux syscall frames cannot be
parked yet), and `O_NONBLOCK` reads return `EAGAIN`. No termios
or signals yet. See `LINUX-L3-D66-CONSOLE-STDIN.md`.

D67 (2026-12-23, host-tested source milestone; no QEMU run
claimed) adds pipes, the second terminal/shell slice: `pipe2`
(plus legacy `pipe`) creates a bounded 16 KiB in-kernel pipe
whose ends are ordinary descriptors (dup/fcntl/close/execve
CLOEXEC/teardown semantics, open-end counts derived from the
descriptor tables), with EOF when every write end closes,
`EPIPE` when every read end closes (no `SIGPIPE` yet),
`PIPE_BUF`-atomic writes, and `EAGAIN` for a read/write that
cannot progress — with or without `O_NONBLOCK`, a documented
deviation because a dispatcher wait would deadlock while the
counterpart process cannot be scheduled. See
`LINUX-L3-D67-PIPES.md`.

D68 (2026-12-24, host-tested source milestone; no QEMU run
claimed) adds fork, the third terminal/shell slice: `fork`
deep-copies the address space (no copy-on-write), inherits the
descriptor table with fresh child-PID capabilities so file
offsets and pipe ends are shared with the parent, inherits
cwd/brk/mmap cursor/FS base/live FPU image, records the parent
PID for `getppid`, and publishes a Ready child returning 0 at
the SYSCALL return address while the parent returns the child
PID. Table-full is `EAGAIN` before allocating, capability
exhaustion `EMFILE` with rollback, copy failure `ENOMEM`; no
partial child is published. `clone`/`vfork` stay `ENOSYS`. See
`LINUX-L3-D68-FORK.md`.

D69 (2026-12-25, host-tested source milestone; no QEMU run
claimed) adds wait4/zombie retention, the fourth terminal/shell
slice: `exit`/`exit_group` record the masked exit status, a
child with a live parent is retained as a zombie (resources and
descriptors already released, slot held, never schedulable)
until `wait4` reaps it by specific PID or any child, with
`WNOHANG`, `ECHILD`, pointer validation before reaping
(`EFAULT` retains the zombie), and a zeroed `rusage`. Orphans
free immediately and an exiting process frees its zombie
children (no reparenting yet). Blocking wait was `EAGAIN` at
D69, the D67 deviation. See `LINUX-L3-D69-WAIT4-ZOMBIE.md`.

D70 (2026-12-26, host-tested source milestone; no QEMU run
claimed) adds syscall-frame parking/wait queues, the fifth
terminal/shell slice: a blocking `wait4`, pipe read/write, or
console stdin read parks the process in the scheduler with a
`LinuxWaitReason` and retries the whole syscall when the
counterpart event (child zombification, pipe data/space/
last-end close, queued keyboard input) wakes it, retiring the
D67/D69 `EAGAIN` deviation and the D66 dispatcher console wait.
`O_NONBLOCK`/`WNOHANG` are unchanged; exactly one wait
mechanism may be armed (audit-enforced); fork/execve/teardown
clear wait state; unsatisfiable waiters deadlock in idle as on
Linux. Host-tested at 192/192 workspace tests. See
`LINUX-L3-D70-SYSCALL-PARKING.md`.

D71 (2026-12-27, host-tested source milestone; no QEMU run
claimed) adds clone and vfork, the sixth terminal/shell
slice: `clone` creates the exact D68 fork child with an
optional child stack, `CLONE_SETTLS` FS base,
`CLONE_PARENT_SETTID`/`CLONE_CHILD_SETTID` PID writes
(validated before publication), `CLONE_CHILD_CLEARTID`
clearing at teardown (no futex wake yet), and a recorded
exit signal (0/`SIGCHLD`, no delivery yet); sharing/thread/
namespace flags are `EINVAL`. `vfork` creates the same
deep-copy child (not a shared address space) and parks the
parent in `VforkWait` until the child execve's successfully
or exits/tears down, resuming after the syscall with the
child PID, never retrying. Host-tested at 200/200 workspace
tests. See `LINUX-L3-D71-CLONE-VFORK.md`.

D72 (2026-12-28, host-tested source milestone; no QEMU run
claimed) adds the signals first slice, the seventh
terminal/shell slice: per-process pending/blocked masks,
dispositions, and a stopped flag with Linux fork/execve
inheritance; `rt_sigaction`/`rt_sigprocmask` for
`SIG_DFL`/`SIG_IGN` only (a handler address is `EINVAL`,
never stored — handler delivery with `rt_sigreturn` does
not exist yet); `kill` for `pid > 0` (group/broadcast forms
`EINVAL`, no process groups; no `EPERM`, single-user); the
Linux default-action table for signals 1–31 including a
minimal stopped state resumed by `SIGCONT`; `SIGCHLD`
generation honouring the recorded exit signal with
`SIG_IGN`/`SA_NOCLDWAIT` auto-reap; `SIGPIPE` on a
readerless pipe write; console Ctrl-C `SIGINT` to the
reader; and signal-death `wait4` statuses. No handlers and
therefore no `EINTR` yet. Host-tested at 211/211 workspace
tests. See `LINUX-L3-D72-SIGNALS.md`.

D73 (2026-12-29, host-tested source milestone; no QEMU run
claimed) adds signal handler delivery, the eighth
terminal/shell slice, superseding the D72 handler limit:
`rt_sigaction` accepts handler dispositions with
`SA_RESTORER` (supported flags each have their Linux
effect; `SA_ONSTACK`/unknown bits are `EINVAL`); delivery
builds the real Linux-layout `rt_sigframe` on the user
stack at the syscall-return and dispatch (preemption
return) points and wakes parked blocking calls at
generation; `rt_sigreturn` restores only a validated
context (user RIP/RSP, sanitised RFLAGS/mask, selectors
never from the frame; forged frames die by `SIGSEGV`);
interrupted wait4/pipe/console calls return `EINTR` or
retry under `SA_RESTART`; FPU state is preserved
kernel-side on a bounded stash. Host-tested at 219/219
workspace tests. See `LINUX-L3-D73-SIGNAL-HANDLERS.md`.

D74 (2026-12-30, host-tested source milestone; no QEMU run
claimed) adds execve argv/envp stack packing, the ninth
terminal/shell slice: argv/envp are copied out of the old
address space into bounded staging before loading (bad
pointers `EFAULT`, over 64/64 entries or 1536 string bytes
`E2BIG`, old image intact either way; NULL/empty argv
becomes one empty `argv[0]`, as on current Linux), and the
new image's initial stack is the Linux x86-64 layout —
argc, argv + NULL, envp + NULL, auxv with only genuinely
known values (`AT_PHDR`/`AT_PHENT`/`AT_PHNUM` when mapped,
`AT_PAGESZ`, `AT_ENTRY`, plus `AT_BASE` and the lifecycle
tag on the dynamic path; no invented uid/`AT_RANDOM`
entries), zero padding, strings at the top, entry `rsp`
16-byte aligned above a 1024-byte reserve on the one stack
page. The D45/D55 interpreter fixtures walk the vectors
generically. Host-tested at 226/226 workspace tests. See
`LINUX-L3-D74-EXECVE-ARGV-ENVP.md`.
D75 (2026-12-31, host-tested source milestone; no QEMU run
claimed) adds the shell first slice, the tenth terminal/shell
slice: `aera-sh`, a new workspace crate with a pure
allocation-free `no_std` core (line parsing with quotes,
escapes, and `#` comments; built-in classification; fixed
`PATH=/bin` resolution; `wait4` status decoding) and a
freestanding binary on raw Linux x86-64 syscalls — prompt on
fd 1, buffered console lines from fd 0, built-ins `cd` (bare
`cd` to `/`; no home model yet), `pwd`, `exit [0-255]`, and
`help`, and external commands through `fork`/`execve`/`wait4`
with argv as typed and the fixed environment `PATH=/bin`,
`TERM=aera`. Caps are a 512-byte line, 32 tokens, and a
256-byte resolved path, all in fixed BSS buffers. No pipes,
redirection, job control, globbing, variables, history, or
termios yet, and no signal handlers are installed, so Ctrl-C
kills the shell. The shell builds as a static `ET_EXEC` image
in the shape the loader accepts, and the kernel gained the
execve alias `/bin/aera-sh` → `/AERASH.ELF`, but the binary
is not installed on any disk image and no boot path launches
it yet. Host-tested at 242/242 workspace tests. See
`LINUX-L3-D75-SHELL.md`.
Next focus: install and launch the shell in QEMU.
