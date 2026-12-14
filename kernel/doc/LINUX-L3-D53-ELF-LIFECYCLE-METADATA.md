# D53 — ELF lifecycle metadata validation foundation

## Scope and current implementation state

The D53 foundation parses bounded lifecycle metadata. R2-R2-R2 publishes a
validated read-only manifest to the Ring-3 interpreter; R2-R2-R3 adds
constructor dispatch; R2-R2-R4 adds process-exit finalizer dispatch. D53-R2-R2-R4
is accepted from the supplied 2026-11-29 Fedora 45 run: 95/95 workspace tests,
constructor and finalizer ordering, interpreter completion and process reaping
passed with inherited D45-D52/D51 gates. D54 hardening is tracked separately in
`LINUX-L3-D54-LIFECYCLE-HARDENING.md`.

D53 parses the ELF dynamic lifecycle tags:

- `DT_INIT` and `DT_FINI`
- `DT_INIT_ARRAY` / `DT_INIT_ARRAYSZ`
- `DT_FINI_ARRAY` / `DT_FINI_ARRAYSZ`

The parser is applied to the PT_INTERP main image, ET_DYN interpreter and
each dependency object. It rejects duplicate lifecycle tags, missing
address/size pairs, unterminated PT_DYNAMIC tables, unaligned array sizes,
arrays above 256 entries, arrays outside file-backed PT_LOAD memory, and
nonzero function targets outside executable PT_LOAD ranges. The loader then
validates relocated runtime targets against the owning object's executable
PT_LOAD ranges before publishing the read-only manifest.

The D53 tests cover metadata parsing, invalid function/array targets,
incomplete and duplicate tags, dependency post-order, manifest bounds,
relocated-address overflow, and exactly-once finalizer claiming. The runner
retains the D52 versioned guest fixtures and inherited D45-D51 QEMU workload
gates.

## Privilege boundary and lifecycle path

The kernel **does not call constructors or destructors**. Application lifecycle
functions execute in Ring 3 under the ELF interpreter/runtime. The kernel
validates metadata, publishes the read-only manifest and redirects the first
Linux `SYS_EXIT` to the interpreter's finalizer entry. A per-process guard is
claimed before returning to Ring 3; the interpreter traverses records in
reverse order, dispatches `DT_FINI_ARRAY` backwards and then `DT_FINI`, and
issues `SYS_EXIT` again for ordinary kernel cleanup. Successful `execve`
replacement installs the new manifest/finalizer pair and resets the guard.
The interpreter switches to a dedicated 20 KiB RW `PT_LOAD` region with a 16 KiB usable stack whose
coverage is validated before the image is committed; it does not trust the
exiting application's current RSP.

The manifest is bounded to the existing dependency graph plus the main
object. Each lifecycle array is bounded to 256 file-backed entries. Runtime
callback pointers must land in executable PT_LOAD memory. The finalizer
trampoline uses a fixed offset in the D45 interpreter fixture. Fault recovery
during a callback, `exit_group`, thread-group semantics, future interpreter
re-entry and dynamic-loading reference counts remain outside R2-R2-R4.

## Verification status

R2-R2-R2 is accepted from the supplied Fedora 45 run: 92/92 workspace tests,
read-only manifest publication, interpreter auxv handoff and inherited
four-vCPU QEMU regressions passed. R2-R2-R3 is accepted from the supplied
2026-11-29 Fedora 45 run: 92/92 tests, constructor dispatch and the guest
 dependency-before-main marker passed with inherited D45-D52/D51 gates.

R2-R2-R4 is runtime accepted from the supplied Fedora 45 run: 95/95 workspace
tests, the D53 finalizer-order marker, interpreter dispatch marker, successful
L2-B process reaping and inherited runtime gates passed. D54 source checks and
Fedora 45 runtime verification are tracked in the separate D54 hardening note.

## Remaining D53 lifecycle work

D54 defines the first finalization fault/abort policy and protects the
interpreter finalizer mappings. A deliberate guest callback-fault injection
fixture is still required to runtime-verify that policy. Failed-load
non-execution coverage and exactly-once semantics for future interpreter
re-entry and dynamic loading remain future work.

## D53-R2-R1 — dependency constructor-order groundwork (source candidate)

The next source increment now records a separate bounded dependency lifecycle
order while preserving the existing pre-order dependency mapping slots. Each
unique dependency is appended only after its children have been discovered,
so the resulting DFS post-order is suitable as the dependency portion of a
constructor sequence. Duplicate references are coalesced by the existing graph
walk and cannot be appended twice; cycles still fail before mapping. Two new
unit tests cover post-order insertion, duplicate rejection, index bounds and
capacity bounds. The loader checks that the order covers every unique
 dependency before it proceeds to map objects.

This is deliberately only ordering groundwork. The order is currently
internal to the kernel loader and is not yet passed to the Ring-3 interpreter.
The interpreter still receives no lifecycle manifest, no post-relocation
runtime function-pointer validation is performed, and no constructor or
finalizer is executed. Main-object ordering, array runtime addresses,
exactly-once dispatch, and teardown finalization remain open. Do not treat this
increment as D53-R2 runtime completion.

Verification status for this archive: source-level edits and static inspection
only. No `cargo fmt`, `cargo test`, release build, fresh ISO, or QEMU run was
possible in the packaging environment because the Rust toolchain and QEMU are
not installed here. The accepted D53 runner is `build-linux-l3-d53.sh`; the next hardening runner is `build-linux-l3-d54.sh`.


## D53-R2-R2-R1 — runtime manifest contract (source candidate)

The next source increment defines a fixed-layout Ring-3 manifest descriptor
and checked conversion from ELF virtual lifecycle addresses to load-biased
runtime addresses. Array metadata now retains its ELF virtual address after
source-image bounds and pre-relocation target validation. The descriptor is
bounded to the maximum dependency count plus the main object.

The descriptor is not wired into loading yet. The loader must still retain
per-object lifecycle metadata, build records in dependency post-order followed
by the main object, validate array pointers after relocations against mapped
executable ranges, map the manifest read-only, and publish its pointer using a
custom auxv tag. The Ring-3 interpreter must then dispatch constructors and
provide a teardown path for reverse-order finalizers. The kernel must never
call application lifecycle functions.


## D53-R2-R2-R2 — populated manifest handoff (accepted)

The loader now constructs the runtime manifest from the resolved dependency
graph using the already-validated DFS post-order. Each dependency record uses
its stable pre-order mapping slot to recover its load bias; the main executable
is appended after all dependencies. After dependency and main-image relocations,
the loader reads each mapped init/fini-array entry and checks every nonzero
function pointer against the corresponding object's biased executable
`PT_LOAD` ranges. Direct `DT_INIT`/`DT_FINI` addresses receive the same runtime
range check.

The manifest is copied into a dedicated user mapping at
`0x00007fff_ffff_d000`, then changed to read-only and non-executable. Its
address is published in the interpreter's initial auxiliary vector under
private tag `0x6fff0001`. The kernel does not invoke application lifecycle
functions. The minimal Ring-3 interpreter fixture consumes the auxv tag and validates the
manifest magic, version, object-count bound and main-last record before
transferring to the main image. It does not yet execute constructors;
process-exit finalization is also not implemented.

New tests cover load-biased executable-range validation, dependency-post-order
plus main-last record ordering, and unaligned lifecycle-array address rejection.
The supplied Fedora 45 run passed 92/92 workspace tests and inherited QEMU
gates, including the manifest-publication and interpreter-handoff markers.
This accepted scope did not execute non-empty lifecycle arrays.


## D53-R2-R2-R3 — Ring-3 constructor dispatch (accepted)

The interpreter now consumes the populated manifest and dispatches each
object's direct `DT_INIT` callback followed by its `DT_INIT_ARRAY` entries in
forward order. Manifest records are already dependency DFS post-order with the
main executable last, so the callback sequence is dependency-first and
main-last. Null and reserved `-1` array entries are skipped; each array count
is checked against the existing 256-entry bound before iteration. All callback
calls execute in Ring 3; the kernel remains a validator and manifest publisher.

The D52 guest fixture now exercises both callback forms and proves ordering.
`AERAVERS.SO`'s direct `DT_INIT` changes a shared marker from zero to one; its
relocated `DT_INIT_ARRAY` callback requires one and changes it to `0x11`. The
main executable's `DT_INIT_ARRAY` callback requires `0x11` and changes it to
`0x22`. The main entry point refuses to continue unless it observes `0x22`,
then prints `AERA D53 constructor order dependency->main PASS`. The dependency
array slot is populated through the existing D48 `R_X86_64_RELATIVE` path in a
separate RW `PT_LOAD`, preserving W^X. The fixture disk's dependency file grows
to 16 KiB and uses FAT32 clusters 28–31; the disk verifier checks the new
geometry, tags, relocation record and array contents.

The runner also requires the interpreter's
`AERA D53 Ring-3 constructor dispatch PASS` marker and retains the D45–D52,
D51 drain/idle, and persistent-disk gates. This archive is a source candidate:
assembly and host fixture checks can be run in the packaging environment, but
Rust formatting/tests, release build, fresh ISO and QEMU acceptance must still
be performed on Fedora 45. No process-exit finalizers, reverse-order teardown,
or general exactly-once guard for interpreter re-entry were claimed in R3.

The supplied 2026-11-29 Fedora 45 R2-R2-R3 run accepted constructor dispatch:
92/92 workspace tests passed, and the guest emitted both the interpreter
dispatch marker and the dependency-before-main marker. D51 process drain,
BSP idle/IRQ wakeup and inherited D45-D52 regressions also passed.

## D53-R2-R2-R4 — Ring-3 finalizer dispatch (runtime accepted)

The first Linux `SYS_EXIT` for a dynamically linked process is intercepted by
the Linux syscall path and redirected to a fixed, executable entry inside the
Ring-3 interpreter. The kernel supplies the read-only manifest address and
preserves the requested exit status. A process-owned lifecycle guard is
claimed before returning to Ring 3; a second exit request therefore cannot
re-enter the finalizer path. Successful `execve` replacement installs the new
image's manifest/finalizer pair and resets the guard.

The interpreter traverses manifest records backwards (main executable first,
then dependencies in reverse post-order). For each object it traverses
`DT_FINI_ARRAY` entries backwards, skips null and reserved `-1` entries, then
calls `DT_FINI`. Only after all callbacks return does it print the dispatch
marker and issue the second `SYS_EXIT` for the existing kernel cleanup path.
No application finalizer is called from kernel mode.

The new `/D53FINI.ELF` fixture uses `/AERAVERS.SO`. Constructors establish the
shared marker sequence `0 -> 1 -> 0x11 -> 0x22`. Finalizers must then advance
`0x22 -> 0x33 -> 0x44 -> 0x55 -> 0x66`, proving main fini-array, main DT_FINI,
dependency fini-array and dependency DT_FINI ordering. The dependency's two
array slots are populated by separate `R_X86_64_RELATIVE` records targeting
its RW `PT_LOAD`; callback code remains in RX memory. Three new Rust tests
cover exactly-once claiming, reset after image replacement and rejection of
an incomplete manifest/finalizer pair.

The supplied 2026-11-29 Fedora 45 run accepted this increment: 95/95
workspace tests passed, the guest emitted
`AERA D53 finalizer order main->dependency PASS` and
`AERA D53 Ring-3 finalizer dispatch PASS`, and the L2-B execve process was
successfully reaped. Inherited D45-D52 and D51 drain/idle/IRQ gates passed.
