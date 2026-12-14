# Linux ABI L3-D — VFS-backed executable loading (D43 static VFS executable slice)

Date: 2026-11-28

## Goal

Move Linux `execve` executable bytes from an embedded-only registry to the
persistent FAT32 VFS while preserving L2-B failed-execve and image-replacement
semantics.

## Implemented source slice

- `/bin/aera-l2b-child` resolves to `/L2BCHLD.ELF` on the mounted VFS.
- `root_stat` validates that the path is a regular file and supplies its size.
- `root_read` fills a bounded 16 KiB scratch image; short reads are handled and
  premature EOF is rejected.
- The existing static ET_EXEC ELF validator checks the image before PT_LOAD
  segments are copied into a new address space.
- An atomic guard serializes the scratch buffer; the address space owns the
  loaded pages before the scratch buffer is made available again.
- The generated FAT32 test image stores the 6 KiB child ELF across clusters
  6->7, and the host verifier checks the ELF header and chain.

## Verification

On Fedora 45, run:

```bash
bash build-linux-l3-d.sh
```

The acceptance gate retains all L2-A/L2-B/L3-A/L3-B/L3-C checks and additionally
requires:

```text
[LINUX-ABI] PASS: execve loaded 6144 bytes from persistent VFS path /L2BCHLD.ELF.
```

The D43 run required the L2-B child process and L3-C PID 14 to exit/reap,
absence of process/stack/scheduler fatal markers, and host-side disk
verification. The user's D43 run reported:
`AERA Linux ABI L3-C + D43 VFS-EXEC ACCEPTED in QEMU.`

## Deliberate limits

Static ET_EXEC only in the D43 slice; 16 KiB maximum image; one root FAT32
mount; no PT_INTERP, ET_DYN, dynamic relocations, shared libraries,
file-backed mmap, general argv/envp, file growth or directory mutation. D44's
follow-on PT_INTERP handoff is described in `LINUX-L3-D-PT-INTERP.md`; neither
slice claims glibc compatibility.
