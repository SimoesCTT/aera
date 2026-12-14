# AERA D53-R2-R1 package notes

This archive continues the D53 ELF lifecycle work from the D53 metadata-validation source candidate.

## Included source increment

- Keeps dependency load-slot assignment in the existing discovery pre-order.
- Records a separate bounded DFS post-order for unique dependencies, suitable as the dependency portion of future Ring-3 constructor order.
- Rejects duplicate lifecycle-order entries, invalid indexes and capacity overflow.
- Verifies lifecycle-order coverage matches the unique dependency count before mapping begins.
- Adds two focused unit tests for post-order insertion and bounds.
- Updates root and architecture documentation and the consolidated roadmap.

## Important scope boundary

This is not complete constructor/destructor support. The order is not yet sent to the interpreter. There is no runtime lifecycle manifest, post-relocation function-pointer validation, constructor execution, exactly-once execution proof, or teardown finalizer path. No guest lifecycle-order fixtures are included yet.

## Verification

Only static source/document checks and `bash -n build-linux-l3-d53.sh` were available in the packaging environment. `cargo fmt`, `cargo test --workspace`, release build, fresh ISO build and QEMU execution were not run because `cargo`, `rustc` and `qemu-system-x86_64` are unavailable here. Run `bash build-linux-l3-d53.sh` on Fedora 45 before treating this candidate as build- or runtime-verified.
