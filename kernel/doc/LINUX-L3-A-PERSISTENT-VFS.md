# Linux ABI L3-A — persistent VFS and per-process descriptors

**Status:** source implementation candidate; not build- or QEMU-accepted.

## Baseline

This milestone is based on the supplied `AERA-Linux-L2-B-D37CR7-BUILD-FIX5`
archive. The user's FIX5 host output reported 55 workspace tests passing,
successful release compilation and ISO reconstruction, and
`AERA Linux ABI L2-B ACCEPTED in QEMU.` L2-B is retained as the accepted
baseline; no L2-B selector or execve behavior is intentionally changed here.

## Implementation

1. The FAT32 filesystem created by the existing AHCI/GPT boot probe is moved
   into a persistent root-mount slot after the existing FAT32 content and
   long-filename checks. The filesystem remains owned by AERA after the probe
   scope ends.
2. The persistent root uses the existing `vfs::FileSystem` abstraction. It
   exposes serialized root `stat` and `read` operations; it does not add a
   second filesystem implementation.
3. Every process PCB owns a fixed-capacity descriptor table. Slots 0–2 are
   reserved for standard streams; regular-file descriptors are allocated from
   slots 3–15. A descriptor stores a bounded path and its independent read
   offset.
4. Linux `openat` supports `AT_FDCWD` and `O_RDONLY` against the root mount.
   Relative paths are rooted at `/` until current-working-directory and
   directory-descriptor semantics are implemented. Only regular files can be
   opened. Each open creates a holder-bound `ObjectType::File` capability with
   `READ` rights; the descriptor stores that opaque capability handle and
   object identity.
5. Linux `read` validates the complete bounded destination range before
   reading, uses a kernel staging buffer, copies only returned bytes to user
   memory, and advances only the descriptor that performed the read.
6. Linux `close` releases the holder-owned file capability and descriptor slot.
   The capability table validates holder PID, object type, object identity and
   `READ` rights on every read. PCB teardown revokes remaining capabilities
   through the existing owner-revocation path. `execve` preserves descriptors;
   no close-on-exec descriptor flag is supported yet.

## Deliberate limits

- Root mount is the FAT32 partition already discovered by the AHCI/GPT boot
  probe. No persistent mount exists when no suitable SATA disk is present.
- The first implementation is read-only. `write` to regular files and
  writable/create/truncate open flags are not accepted.
- `openat` accepts only `AT_FDCWD`; `O_RDONLY` only. No `O_CLOEXEC`.
- No `lseek`, `dup`, `fstat`, `newfstatat`, `readlink`, directory iteration
  through Linux descriptors, file-backed `mmap`, or VFS-backed `execve`.
- Access serialization is suitable only for the current BSP-only Ring-3
  scheduler. It is not an SMP filesystem lock design.
- This is AERA's own VFS and FAT32 driver exposed through a Linux ABI adapter;
  it is not a Linux kernel or a parallel Linux filesystem.

## Required verification

On Fedora 45:

```bash
cargo fmt --all
cargo fmt --all -- --check
cargo test --workspace
cargo build --release -p aera-kernel --target x86_64-unknown-none
```

The `build-linux-l3-a.sh` gate creates a deterministic sparse 512 MiB GPT/FAT32
SATA fixture automatically when no `AERA_DATA_DISK` override is supplied. The
fixture contains `/AERA.TXT` and the long-filename regression file. It is created
under the project root and is never overwritten. Require the serial marker:

```text
[LINUX-VFS] PASS: Persistent FAT32 root mounted; filesystem ownership retained beyond boot probe.
```

That marker proves mount retention only. Before marking L3-A QEMU-accepted,
add and run a Ring-3 Linux ELF regression that performs:
- `openat(AT_FDCWD, "/AERA.TXT", O_RDONLY)`;
- `read` and compare the expected bytes;
- a second `read` proving the independent file offset/EOF behavior;
- `close`, followed by a `read` proving `EBADF`;

Record the exact serial/debugcon output and command line. A compile or boot
without the Ring-3 descriptor regression is not full L3-A acceptance.

## User-supplied runtime acceptance record — 2026-11-28

The user supplied `serial.log` and `debugcon.log` from the Fedora 45 L3-A
QEMU run. The serial evidence records AHCI initialization and a 512 MiB SATA
disk, GPT/FAT32 mount, successful `AERA.TXT` and long-filename reads, the
persistent-root VFS marker, and `AERA Linux ABI L3-A: openat/read/close PASS`.
PID 14 subsequently exited and was reaped. The L3-A read-only smoke scope is
therefore recorded as accepted on the user's QEMU host. The debugcon capture
contains raw PS/2 keyboard/mouse diagnostic events and is not the primary
filesystem acceptance stream.
