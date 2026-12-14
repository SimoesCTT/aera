# D32-R2 — QRE Test and Build Report

**Source:** Operator-supplied Fedora 45 terminal transcript dated 2026-11-26.  
**Raw transcript SHA-256:** `8e4cdec1df1b1a8b884ade8fb04455755983c272d3d937c6bab8bbd44068bd9a`

## 1. Direct QRE unit tests

Command:

```bash
cargo test -p aera-qre
```

Reported result:

```text
running 7 tests
test tests::basis_projection_renormalizes ... ok
test tests::no_std_square_root_handles_normalization_range ... ok
test tests::deterministic_sampling_repeats_for_same_seed ... ok
test tests::postselection_zero_probability_is_rejected ... ok
test tests::size_and_index_limits_are_enforced ... ok
test tests::bell_state_is_normalized_and_correlated ... ok
test tests::two_boundary_conditioning_is_normalized ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured
```

This is direct test evidence for the QRE crate's covered behaviors. It is not a formal verification of the complete quantum formalism and does not test physical quantum hardware.

## 2. `no_std` compile check

Command:

```bash
cargo check -p aera-qre --no-default-features
```

Reported result:

```text
Checking aera-qre v0.1.0 (.../quantum)
Finished `dev` profile [unoptimized + debuginfo]
```

This supports the claim that the crate compiles with its default features disabled in the reported environment. It does not by itself prove integration into the bare-metal kernel.

## 3. D32 verifier status

The transcript shows:

```text
bash: ./scripts/verify-d32.sh: Permission denied
```

Therefore the D32 verifier did **not** run in this transcript. The seven tests and no-std check above are independent successes and should not be represented as verifier success.

To run it without relying on the executable bit:

```bash
bash ./scripts/verify-d32.sh
```

For serial-log checks, pass the actual D32-R2 serial log path as the optional argument, as documented by the script.

## 4. Kernel release build and ISO

After the operator added execute permission to `scripts/mkiso.sh` and `run-qemu.sh`, `./scripts/mkiso.sh` completed:

- Release kernel compilation finished successfully.
- The build reported **17 warnings**:
  - 2 dead-code warnings (`load_early_pre_gdt`, `dispatch_error_code`).
  - 15 direct function-item-to-integer cast warnings in `kernel/src/idt.rs`.
- `xorriso` produced a 2,621-sector ISO.
- The script reported: `[SUCCESS] Pure-UEFI Aera ISO generated: aera-os.iso`.

The warnings are build warnings, not reported build failures. They remain outstanding cleanup items unless independently resolved in a later source revision.

## 5. Evidence limitations

- The transcript contains no successful D32 verifier invocation.
- The transcript does not provide a QRE-specific QEMU execution marker.
- The QEMU portion is evidence for the existing AERA kernel regression boot, not guest execution of QRE.
- No claim is made here that the assistant independently ran Cargo, built the ISO, or launched QEMU; these are operator-supplied results.
