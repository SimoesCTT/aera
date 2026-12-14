# Recovered verification evidence

- `D37-C-R7/`: original R7 NMI/IST2 serial and debugcon evidence from the R7 source archive.
- `D53/`: 2026-11-29 03:09 UTC serial, debugcon and workspace-test logs for the D53 run.
- `D54/`: 2026-11-29 03:24 UTC serial, debugcon and workspace-test logs. The serial log also carries inherited D51/D52/D53 runtime regressions.

The logs are original recovered files, not regenerated or edited. Their exact
filenames and SHA-256 hashes are included in `SHA256SUMS.txt`.

- `package-validation/`: D55 host disk-fixture generation/verification and byte-for-byte assembly-fixture checks rerun during consolidation. These are host-side checks, not Rust or QEMU acceptance.

- `D55/`: original 2026-11-29 07:24 UTC serial, debugcon and workspace-test logs, plus an exact marker-count audit. D55 passed 98 workspace tests and the supplied guest fault-containment run; the post-QEMU host disk-verifier transcript was not supplied.
- `package-validation/D56-assembly-fixture-check.log`: D45-D52 and D55 assembly fixtures regenerated and byte-compared against checked-in binaries from the consolidated source root.
- `package-validation/D56-host-disk-fixture-check.log`: fresh 512-MiB D55 GPT/FAT32 test image generated and passed the host-side verifier before QEMU. This is a fixture check, not post-QEMU persistence evidence.
