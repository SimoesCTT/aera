# D52 Fedora 45 build and acceptance

Run from the repository root:

```bash
bash build-linux-l3-d52.sh
```

The script formats and runs the complete workspace test suite (any Cargo test
execution failure stops the build), builds the `x86_64-unknown-none` kernel,
reconstructs a fresh UEFI ISO from the retained Limine boot-media seed, boots
four-vCPU QEMU, injects a deterministic key-A make/break event through the QEMU
monitor, checks the decoded IRQ1 scan-code and event markers plus inherited
D45–D51 acceptance markers, runs the D52 exact-version/default-version and
mismatch/rollback guest fixtures in the existing PID 13 execve chain (D50 ->
D52 -> D45), and verifies the persistent FAT32 disk after
QEMU exits.

Logs are written to `linux-l3-d-d52-logs/`:

- `workspace-tests.log`
- `serial.log`
- `debugcon.log` (must contain the injected IRQ1 key-A make/break events)

The retained `aera-nmi-r7.iso` and `OVMF_VARS_R7.fd` are the only baseline
boot-media assets. The extracted ISO tree and obsolete intermediate build
scripts are intentionally not included.

## D52 scope status

The R3 Fedora logs showed that the fixtures were on disk but were not launched:
the D50 guest still execve'd directly into D45. R4 repairs that missing workload
handoff by making D50 execve `/D52MAIN.ELF`; the D52 guest then performs the
negative `execve` and chains to D45. This reuses PID 13 and preserves the
existing eight-slot process-table test. The current working source retains
bounded `DT_VERSYM`, `DT_VERNEED` and `DT_VERDEF` index/hash/name mappings and uses them for exact-version symbol
provider selection in main-image and dependency-side relocations. Unversioned
imports select the first unversioned/default-version definition; hidden
non-default definitions are excluded. Exact-version mismatch returns an error and follows the existing address-space
teardown path. Unit fixtures cover metadata retention and selection. R3 adds
Ring-3 fixtures for hidden exact `VER_1`, unversioned default `VER_2`, and a
missing-version `execve` failure that must leave the original process image
runnable. The host-side FAT32 builder/verifier has passed; Cargo and Fedora
45/QEMU acceptance remain outstanding. D52 is not accepted until the full
runner passes on the Fedora host.


## R5 diagnostic update

The R4 Fedora/QEMU evidence passed 79/79 workspace tests and inherited D45-D51
runtime gates, but PID 13 exited immediately after D50; no D52 guest marker was
observed. R4 `execve` returned a generic `ENOENT` to the guest while discarding
the underlying loader error. R5 logs that exact error in serial output and
adds a guest-side D50-to-D52 handoff failure marker. This is intended to expose
the precise loader rejection on the next Fedora run; it is not D52 runtime
acceptance. The host-side disk generator/verifier still passes its D52 fixture
metadata and FAT32-chain checks.


## R6 diagnostic and rollback changes

The supplied R5 serial log confirms that PID 13 executes the D52 execve handoff,
but `/AERAVERS.SO` is rejected during D47 dependency discovery. It also exposed
that rollback was attempted while the caller's process CR3 remained active. R6
adds CR3-safe destruction for inactive candidate address spaces, reports the
primary dependency-discovery error separately from rollback errors, and
corrects the versioned dependency fixture's overlapping DT_SYMTAB/DT_VERSYM
layout (DT_VERSYM is now at 0x19C8). The disk verifier checks the non-overlap.
R6 is not accepted until the complete Fedora 45 runner passes all workspace,
release-build, ISO, four-vCPU QEMU, D52 guest and post-QEMU disk checks.


## R7 FAT directory alias correction

The R6 Fedora run passed 79/79 workspace tests and reached the D52 handoff,
but serial output reported `VFS executable path was not found` for
`/AERAVERS.SO`. The root-directory short entry was incorrectly encoded as
`AERAVERS SO` (space in the first extension byte). R7 writes the correct
FAT 8.3 alias `AERAVERSSO ` and extends the verifier to check that the alias
canonicalizes to the exact VFS path `/AERAVERS.SO`. This repair has host-side
verification only; rerun the Fedora 45 build and QEMU gates before claiming
D52 runtime success.
