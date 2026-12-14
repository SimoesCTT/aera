# AERA Linux ABI L3-C — `newfstatat` metadata and `readlink` path semantics

Date: 2026-11-28

## Goal

Extend the accepted persistent FAT32 VFS and writable descriptor layer with
Linux x86-64 pathname metadata queries. This milestone does not add a second
filesystem implementation or claim symlink support where the FAT32 VFS has no
symlink object model.

## Implemented source scope

1. `linux-abi` defines the 144-byte x86-64 Linux `struct stat` wire layout and
   verifies its size and key field offsets.
2. VFS metadata now includes a stable filesystem object number. FAT32 derives
   it from the containing directory cluster and physical directory-entry slot;
   the root inode is derived from the root cluster. UDF supplies its ICB logical
   block identity so the common metadata structure remains complete.
3. `newfstatat(262)` supports `AT_FDCWD`, non-empty root-relative/absolute paths,
   flags `0` and `AT_SYMLINK_NOFOLLOW`, regular files and directories. It fills
   file type, FAT read-only-aware mode bits, UID/GID zero, inode, size, link
   count convention, 512-byte block count and device block size. Timestamps are
   currently zero because FAT timestamps are not exported by this metadata path.
4. The kernel validates the complete user output range before writing the
   `struct stat`, and uses an unaligned write so the Linux ABI does not impose an
   undocumented alignment requirement on the caller.
5. `readlink(89)` resolves the requested path. A missing path returns `ENOENT`;
   an existing ordinary FAT32 file or directory returns `EINVAL`, as required
   when the object is not a symbolic link. FAT32 symlink creation/storage and
   target copying are not implemented.
6. The Ring-3 fixture reruns the accepted L3-A and L3-B tests, then checks file
   and root-directory metadata, inode presence, size/block values, supported
   no-follow flags, missing paths, unsupported dirfd/flags, invalid stat output
   pointer, and readlink error behavior.

## Deliberate limits

- Only `AT_FDCWD` is supported; the current working directory is the mounted
  VFS root. Directory descriptors and `AT_EMPTY_PATH` are not implemented.
- Only flags `0` and `AT_SYMLINK_NOFOLLOW` are accepted.
- FAT32 has no symlink object support in this VFS layer. `readlink` therefore
  reports `EINVAL` for existing ordinary nodes and `ENOENT` for missing paths.
- atime/mtime/ctime fields are zero; FAT timestamp extraction/conversion is a
  later metadata increment. Directory link count is the base value 2; child
  directory traversal is not performed to compute a larger count.
- FAT cluster allocation/file growth, create/truncate, directory mutation,
  file-backed mappings, VFS-backed `execve`, ELF interpreter/shared-library
  loading and glibc remain future milestones.
- Persistent filesystem access remains BSP-serialized.

## Fedora 45 verification

From the extracted project root:

```bash
bash build-linux-l3-c.sh
```

The script uses `doc/mk-linux-l3-c-disk.py` and
`doc/verify-linux-l3-c-disk.py` for a self-contained GPT/FAT32 SATA fixture. It
verifies the checked-in assembly fixture, runs formatting and all workspace tests, builds the bare-metal kernel, reconstructs the UEFI ISO, and
boots four-vCPU QEMU with a separate GPT/FAT32 SATA fixture. It retains the
L2-A/L2-B/L3-A/L3-B regression markers and requires:

```text
AERA Linux ABI L3-C: newfstatat/readlink PASS
```

After QEMU closes the data image, the host verifier independently checks that
the earlier L3-B `WRITE.TXT` payload remains persisted. The final
`AERA Linux ABI L3-C ACCEPTED in QEMU.` line is the package acceptance gate.
The wrapper also matches the L3-C process PID and requires its exit and reap
markers, rather than accepting an earlier process's generic exit marker. The
serial log is emitted with CRLF line endings on the current QEMU setup, so the
PID parser removes carriage returns before constructing the exact marker
strings. A source archive, successful compile, or guest marker without the
host-side verification is not formal acceptance. A `[SCHED] FATAL:` marker
blocks the overall QEMU acceptance result even when the L3-C fixture itself
completed successfully.

## Separate scheduler observation

The L3-C serial run confirms the metadata/readlink marker, PID 14 Linux exit,
and PID 14 reaping. It then reports `[SCHED] FATAL: timer preemption failed:
Process ID zero is reserved for the kernel context`. This is separate from the
L3-C filesystem/syscall assertions but blocks overall QEMU acceptance. The
follow-up source adds a bounded process-table snapshot if `mark_running(0)` is
attempted, so the next run can identify whether a zero-PID PCB has appeared and
show its slot/state/context. This is diagnostic instrumentation, not a claimed
scheduler fix.

The first D40 acceptance-script failure was a CRLF parsing defect: `sed`
returned the L3-C PID with a trailing carriage return, which was then embedded
inside the exact grep pattern. The parser now normalizes carriage returns
before extracting the PID. The script also reports the L3-C functional pass
separately and refuses to print the overall acceptance marker if a scheduler
fatal exists in the same serial log.


## D42 acceptance update (2026-11-28)

The user's D42 Fedora 45 run reached `AERA Linux ABI L3-C ACCEPTED in QEMU.`
The L3-C functional marker, PID 14 exit/reap, and post-QEMU L3-B disk
persistence verification all passed. The uploaded serial trace shows the
process-stack pool addresses distinct from PCB storage and no recurrence of
the earlier PID-zero scheduler fatal in this run. D42 therefore validates the
previously failing lifecycle path for this acceptance run.
