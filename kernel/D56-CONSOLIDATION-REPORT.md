# D56 — AERA unified project consolidation report

**Date:** 2026-11-29  
**Status:** Source consolidation assembled; Fedora rebuild acceptance pending.

## Objective

Stop maintaining milestone snapshots as separate development projects. This
package establishes one canonical AERA project root and one Cargo workspace,
while retaining the source lineage and acceptance evidence needed to audit
previously accepted work.

## Reconciliation performed

The D55 candidate archive had 282 files. The cumulative unified archive had
319 files. Every D55 relative path existed in the cumulative tree. Of those,
280 files were byte-identical; only `README.md` and `AERA-README.md` differed.
The D55 versions of those two files were used as the baseline and then updated
to reflect the actual supplied D55 runtime result and D56 status.

The cumulative-only records were retained: project inventory/checksums,
integration status, D52-R7→D55 source diffs and binary manifests, source
lineage, D37/D53/D54 and package-validation evidence, legacy NMI artifacts, and
the R7 boot-media seed tree. No D55 source path was dropped.

The D55 source comparison also preserved the already-verified byte identity
of the D54 runner and interpreter/IDT compatibility noted in the D55 package
lineage. The D53, D54 and D55 runners remain present and executable.

## Canonical workspace

The root `Cargo.toml` defines one workspace with four members: `kernel`,
`abi`, `quantum` and `linux-abi`. The kernel source lives once at `kernel/`.
The build and regression path remains `build-linux-l3-d55.sh`; this avoids
introducing a second build pipeline during consolidation.

The D55 runner's R7 ISO and OVMF variable template are retained because the
runner reads them as boot inputs. Generated `target/`, nested `.git`,
Python `__pycache__`/`.pyc`, and transient disk images are excluded. Historical
ISO material remains under `history/` where appropriate.

## D55 evidence carried into the canonical tree

The supplied Fedora 45 workspace log reports 98/98 tests: ABI 6, kernel 53,
Linux ABI 6, QRE 33. The serial log confirms exactly once each of the D54
mapping-protection marker, D53 main-before-dependency finalizer-order marker,
D53 Ring-3 dispatch marker, D55 deliberate-fault injection marker, D54
vector-6 containment marker for PID 13, and the process-reaped marker.

The same serial log records three APs completing the D25 SMP workload with
BSP-only scheduling, the D51 broker/client drain, an empty process table,
permanent BSP idle and a hardware IRQ wakeup. The debugcon log records PS/2
IRQ1 keyboard make/break events. The compiler emitted 37 non-fatal warnings.

The host-side post-QEMU disk-verifier transcript was not supplied with these
logs. Therefore the D55 guest/runtime and workspace-test gates are recorded
as passed, while the separate postflight disk verification remains open.

## D56 checks and limits

`bash scripts/verify-d56-consolidation.sh` checks the single workspace, four
crate manifests, canonical source/docs/evidence paths, executable milestone
runners, and absence of nested Git/target/Python cache artifacts. In this
consolidation pass, all four shell scripts passed `bash -n`, all 20 Python
files passed `py_compile`, the inherited D45-D52/D55 assembly fixtures were
reproduced byte-for-byte, and a fresh 512-MiB D55 GPT/FAT32 fixture passed the
host verifier before QEMU. These checks do not replace the missing post-QEMU
disk verification or the Fedora Rust/QEMU rerun.

The packaging environment does not have Cargo, rustc, rustfmt or QEMU. D56
therefore does not claim a fresh Rust test run, release build, ISO rebuild or
QEMU run from this consolidated tree. Those must be performed on Fedora 45 by
running the static verifier and then the full D55 runner.

## Important exclusions

- FerriFirm remains a separate project and is not merged into AERA.
- The user's prior persistent `aera-data.img` / `aera-disk.img` was not present
  in the recovered archives. It is not fabricated or replaced.
- The deterministic D55 FAT32 disk is a test fixture, not a personal data disk.
- D56 is consolidation, not a claim that AERA is already a finished Fedora
  replacement, terminal, desktop or hardware-certified OS.

## Next development focus

After D56 is rebuilt and accepted from Fedora 45, resume implementation with
persistent VFS service completion and process-owned file handles. Then build
the terminal/shell and userspace environment on the unified project.
