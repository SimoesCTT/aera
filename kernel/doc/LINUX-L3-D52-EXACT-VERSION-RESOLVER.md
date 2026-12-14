# D52 exact GNU symbol-version resolver — source candidate

## Implemented in this candidate

`SymbolMetadata` now retains a bounded copy of the version information needed
by relocation resolution:

- the file offset of the `DT_VERSYM` array;
- `DT_VERNEED` entries indexed by `vna_other`, retaining `vna_hash` and the
  NUL-terminated version name;
- `DT_VERDEF` entries indexed by `vd_ndx`, retaining `vd_hash` and the primary
  `Verdaux` version name;
- bounded validation of the dependency filename in each `Verneed` record,
  auxiliary offsets/chains, version-index uniqueness and VERSYM-to-record
  correspondence.

The parser remains allocation-free. It caps each version table at 32 records,
version names at 64 bytes, and dynamic symbols at 128. `VER_FLG_BASE` index 1 is
accepted and validated but is not treated as a versioned export.

Main-image and dependency-side `GLOB_DAT`/`JUMP_SLOT` relocation now share the
same selector:

- A versioned import must match both the required version name and GNU version
  hash. Matching only the ELF symbol name is insufficient.
- An unversioned import can bind an unversioned definition or a default
  versioned definition.
- A definition whose VERSYM hidden bit marks it non-default is not eligible
  for an unversioned import.
- The first eligible definition in dependency search order wins, preserving
  the loader's current interposition order.
- An unresolved exact-version requirement returns an error. The existing
  dependency-relocation and main-relocation error paths destroy the complete
  in-progress address space before returning, so partially applied mappings
  are not committed as a runnable image.

## Unit-test coverage added

The D52 test module now covers bounded VERSYM indexes, version-name bounds,
VERNEED and VERDEF mapping retention, malformed VERNEED auxiliary offsets,
incomplete metadata pairs, exact name/hash matching, exact-version mismatch,
default versus hidden non-default definitions, first-match interposition and
unversioned definitions.

The D52 build runner explicitly requires all 11 D52 unit tests in addition to
the inherited D51 lifecycle tests and complete workspace suite.

## R3/R4 Ring-3 guest fixtures and workload handoff (runtime not yet verified)

The R3 candidate installs three deterministic ELF fixtures on the persistent
FAT32 test disk; R4 connects them to the existing PID 13 workload:

- `/D52MAIN.ELF` imports `aera_version_probe@VER_1` and an unversioned
  `aera_version_probe`. Its dependency exports `VER_1` as hidden/non-default
  and `VER_2` as default. The guest calls both relocated function pointers and
  checks return values `0x1111` and `0x2222`, respectively.
- `/AERAVERS.SO` contains two `DT_VERDEF` records and a `DT_VERSYM` table with
  index 2 hidden and index 3 default. The two same-name functions return
  distinct values so the guest can distinguish the selected implementation.
- `/D52BAD.ELF` requires `VER_MISSING`, which the dependency does not define.
  The existing PID 13 workload reaches D52 by having the D50 main execute
  `/D52MAIN.ELF` with `execve`. The already-running D52 main executes this
  negative image with `execve`; the call must fail, after which the original
  image emits a second success marker and continues into the established D45
  interpreter test. This reuses PID 13 and does not consume another PCB slot.

The R3 candidate also fixes the shared `parse_dynamic_table` tag filter so it
accepts the five GNU version tags that `parse_symbol_metadata` separately
validates. Without this, versioned dynamic images would be rejected before
symbol-version resolution could run.

The D50 fixture now chains into `/D52MAIN.ELF` after its D50 checks; D52
then performs its negative `execve` and chains to D45. The D52 sequence reuses
the already scheduled PID 13, so it does not require an additional process
slot. The build runner regenerates and byte-compares all assembly payloads,
requires the exact/default and mismatch/rollback guest markers, fails on any
D52 guest failure marker, and extends the FAT32 verifier to validate the
VERNEED/VERDEF hashes, indexes, hidden/default flags, file contents and cluster
chains. Host assembly, Python syntax, disk generation and disk verification
have passed in the editing environment. Cargo formatting/tests, release build,
and Fedora 45/QEMU execution have **not** been run here. D52 remains unaccepted
until those gates pass on the Fedora host and the resulting logs are reviewed.


## R5 runtime diagnosis

The R4 serial capture did not contain either D52 guest marker. PID 13 emitted
the D50 success marker and later exited/reaped, so the exact/default resolver
and mismatch rollback were not exercised. R5 changes the Linux `execve` error
path to print the exact `load_linux_exec_image` rejection before returning the
existing errno, and adds a D50 guest-side failure marker if the D52 handoff
returns. The D52 resolver is not marked runtime verified.


## R6 CR3-safe rollback and dependency diagnostics

The R5 serial log proves the D50-to-D52 execve handoff occurs. The loader
returns `D47 dependency discovery failed and address-space rollback failed`.
The rollback half is explained by the syscall entry: it switches to a kernel
stack but does not switch CR3, whereas `AddressSpace::destroy` requires the
permanent kernel root. R6 adds `AddressSpace::destroy_inactive`, which takes the
address-space lock, switches to the kernel root for destruction, then restores
the caller's process root. Dynamic-loader error paths use this helper and log
cleanup failures separately while preserving the primary error. D47 now logs
the exact dependency path and parser/VFS error before returning.

R6 also corrects an ELF fixture layout defect: the three-entry DT_SYMTAB at
0x1980 occupies 72 bytes through 0x19C7, so the old DT_VERSYM address 0x19C0
overlapped the final symbol's `st_size`. The table is moved to 0x19C8, and the
host verifier now rejects any overlap. These changes are source-level fixes,
not runtime acceptance. The R6 Fedora workspace tests, release build, ISO and
four-vCPU QEMU run remain required.


## R7 FAT 8.3 dependency path repair

The R6 serial log identified `/AERAVERS.SO` as missing from the VFS. Inspection
found that its FAT directory entry was encoded with a space between the
eight-byte basename and extension (`AERAVERS SO`), making the extension ` SO`.
R7 corrects the raw 11-byte alias to `AERAVERSSO ` and makes the disk verifier
assert that it resolves to `AERAVERS.SO`. The R6 run's 79 passing workspace
tests and inherited runtime checks remain evidence for those checks only;
D52 still requires a fresh guest run through exact `VER_1`, default `VER_2`,
and `VER_MISSING` rollback.
