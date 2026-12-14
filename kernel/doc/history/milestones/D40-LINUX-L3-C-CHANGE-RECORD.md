# D40 — Linux ABI L3-C metadata and readlink source change record

Date: 2026-11-28

## Scope

- Add the 144-byte Linux x86-64 `struct stat` layout and ABI size/offset tests.
- Extend native VFS metadata with stable inode identity and allocated 512-byte
  block counts. FAT32 inode IDs derive from the containing directory cluster
  and physical directory-entry slot; the root inode derives from the root
  cluster. UDF supplies its ICB identity and size-based block count.
- Implement Linux `newfstatat(262)` for `AT_FDCWD`, regular files and
  directories, flags `0` and `AT_SYMLINK_NOFOLLOW`, user output-range
  validation, file type/permission/size/link/inode/block fields.
- Implement `readlink(89)` path resolution with `ENOENT` for missing paths and
  `EINVAL` for existing ordinary FAT32 nodes. Symlinks remain unsupported.
- Extend the Ring-3 fixture while preserving the L2-A/L2-B/L3-A/L3-B tests.
- Add `build-linux-l3-c.sh`, separate GPT/FAT32 fixture creation and host-side
  disk verification (including the L3-B persisted write regression), README and roadmap updates.

## Verification performed while preparing the source package

- `bash -n build-linux-l3-c.sh` passed.
- Python syntax compilation of the reused FAT32 disk generator/verifier passed.
- GNU `as`, `ld` and `objcopy` regenerated the L3-C Ring-3 fixture; the result
  matched the checked-in binary (1,370 bytes).
- Rust compilation, `cargo fmt`, workspace tests, release build and QEMU were
  not run in the package-authoring environment because Cargo/rustc/rustfmt are
  unavailable. D40 remains source-only until the Fedora 45 acceptance script
  completes and its output/logs are reviewed.


## D40 follow-up — acceptance parser and scheduler diagnostics

The first Fedora 45 run produced the L3-C metadata/readlink marker, Linux exit
for the L3-C process (PID 14), and managed reaping for PID 14. The host-side
L3-B payload persistence verifier also passed. The wrapper nevertheless
reported that the L3-C process had not exited.

Root cause of that wrapper false negative: the serial file uses CRLF line
endings. The `sed` extraction left `\r` attached to the captured PID, so the
subsequent exact `grep` pattern searched for `PID 14\r invoked` rather than
`PID 14 invoked`. The parser now strips carriage returns before extraction.

The same serial log then records a distinct scheduler fatal:
`[SCHED] FATAL: timer preemption failed: Process ID zero is reserved for the
kernel context`. `ProcessManager::mark_running` now emits a bounded snapshot of
occupied PCB slots, PIDs, states, and saved context addresses if PID zero is
selected. The build script records the L3-C fixture/process pass but blocks the
overall acceptance marker whenever a scheduler fatal appears. This is
instrumentation and honest gating; it is not a scheduler fix or D40 acceptance.

Static checks for this follow-up: shell syntax validation and a CRLF regression
check against the captured serial log. Rust formatting/tests/build/QEMU have
not been run in this authoring environment; Fedora 45 rerun is required.
