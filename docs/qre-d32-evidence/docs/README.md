# D32-R2 — QRE Documentation and Evidence Index

**Evidence date:** 2026-11-26  
**Platform reported by operator:** Fedora 45, x86-64, QEMU with four vCPUs  
**Scope:** AERA Quantum / Retrocausal Engine (QRE), plus separately identified AERA platform-regression evidence.

## Evidence classification

This dossier deliberately separates three kinds of evidence:

1. **QRE library verification** — host-side Rust unit tests and a `no_std` compile check. These directly exercise or compile the `aera-qre` crate.
2. **AERA platform regression** — release kernel build, ISO assembly, and QEMU boot. These show that the surrounding AERA system continues to boot and pass its existing regression markers.
3. **QRE-in-kernel runtime integration** — **not demonstrated by this D32-R2 run**. The QEMU output contains no QRE execution marker, syscall, Ring-3 QRE service, or kernel QRE workload. D32 explicitly keeps QRE as a standalone workspace library, not a kernel dependency.

Do not merge category 2 into category 3 or describe the QEMU boot as proof that QRE executed inside AERA.

## Evidence files

- `QRE-IMPLEMENTATION-AND-SCIENTIFIC-SCOPE.md` — what D32 implements and what it does not claim.
- `QRE-TEST-AND-BUILD-REPORT.md` — direct crate test and no-std evidence, plus build status.
- `AERA-QEMU-PLATFORM-REGRESSION.md` — QEMU/platform observations, including the D31 IPC marker and final idle state.
- `evidence/raw/D32-R2-Fedora45-terminal-and-QEMU-transcript.txt` — byte-preserved operator transcript supplied for this report.

## Result at a glance

| Gate | Result | Evidence boundary |
|---|---|---|
| `cargo test -p aera-qre` | PASS, 7/7 | Direct QRE host-side unit tests |
| `cargo check -p aera-qre --no-default-features` | PASS | Direct QRE no-default-features compile check |
| Kernel release build via `mkiso.sh` | PASS | Whole AERA kernel compiled |
| UEFI ISO generation | PASS | ISO assembled successfully |
| QEMU platform boot | PASS to permanent idle | Existing AERA regression path |
| D32 verifier | NOT RUN | `Permission denied` when invoked directly |
| QRE execution inside QEMU/AERA | NOT TESTED | No QRE runtime integration or marker in this milestone |

## Reproduction commands

From the AERA workspace root:

```bash
cargo test -p aera-qre
cargo check -p aera-qre --no-default-features
bash ./scripts/verify-d32.sh
./scripts/mkiso.sh
./run-qemu.sh
```

The `bash` invocation avoids relying on the verifier's executable bit. The operator had to add execute permission to `mkiso.sh` and `run-qemu.sh` before the build/launch commands would run. No permission restriction was applied to project files by this dossier.

For a log-aware verifier run, use the exact serial log produced by the current QEMU run, for example:

```bash
bash ./scripts/verify-d32.sh logs/qemu-20261126-231721.log
```

Only run this after confirming that this is the serial log from the D32-R2 execution being assessed.

## Acceptance statement

D32-R2 has direct host-side QRE test and `no_std` compile evidence, and the supplied terminal transcript reports a successful AERA release build, ISO generation, and QEMU regression boot. The D32 verifier was not executed in the supplied transcript. This evidence does not establish QRE execution under QEMU, physical quantum computation, or experimentally demonstrated retrocausality.
