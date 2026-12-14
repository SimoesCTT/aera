# AERA D53-R2-R2-R1 package notes

This is a source correction to the D53-R2-R2-R0 lifecycle-manifest candidate, prompted by the Fedora 45 compiler output supplied by the user.

## Compile defect corrected

The prior candidate changed `LifecycleMetadata.init_array` and `fini_array` to `Option<u64>` ELF virtual addresses but left the local `validate_array` return type as `Option<usize>`. That caused the three reported `E0308` mismatches at `kernel/src/elf.rs` around lines 989 and 1016-1018. The helper now returns `Result<(Option<u64>, usize), ...>`, retaining the validated ELF virtual address while continuing to use the file offset only to inspect the source array bytes. The resulting variables are named `init_array_address` and `fini_array_address`.

## Scope retained

- Lifecycle array metadata retains ELF virtual addresses, not file offsets.
- The fixed-layout (`repr(C)`) manifest and record contract remains bounded.
- Runtime records apply each object's load bias using checked arithmetic.
- Manifest insertion rejects duplicate load biases and capacity overflow.
- Kernel code still does not execute application constructors or finalizers.

## Deliberate boundary

This is still manifest-contract groundwork, not active lifecycle dispatch. The manifest is not populated from the loaded dependency graph, mapped into the new address space, or passed through auxv. Relocated array entries are not validated against mapped executable segments. The interpreter does not yet invoke constructors, and process exit does not yet run finalizers. Existing guest fixtures do not prove constructor or destructor order.

## Verification status

The supplied Fedora 45 run failed during workspace test compilation with three `E0308` type mismatches in the prior R2-R2-R0 archive. This source correction addresses those exact type mismatches by making the helper return the virtual-address type required by `LifecycleMetadata`. The packaging environment has no `cargo`, `rustc`, `rustfmt` or QEMU binary, so this correction has **not** been compiled or tested here. Run `bash build-linux-l3-d53.sh` on Fedora 45. D53-R2-R1 remains the last user-runtime-verified baseline (86/86 workspace tests and inherited QEMU regression gates).
