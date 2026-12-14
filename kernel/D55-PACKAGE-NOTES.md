# AERA D55 source-candidate package notes

D55 adds a deliberate CPL3 invalid-opcode exception after the complete D53
Ring-3 finalizer callback sequence. It validates the D54 exception path using
the one-shot finalizer claim and independent process-exit trampoline. The
fixture's unique shared-state marker (`0x66`) prevents unrelated interpreter
uses from triggering the deliberate fault.

The runner is `build-linux-l3-d55.sh` (mode 0755). It expects 98 workspace
tests and retains D45-D54 regressions, D51 service drain/idle/IRQ checks,
four-vCPU QEMU and post-QEMU disk verification. The disk verifier checks the
D55 injection bytes are present in the interpreter image.

This is a source candidate. No Rust test, bare-metal build, ISO or QEMU result
is claimed from the packaging environment because Cargo, rustc, rustfmt and
QEMU are unavailable. Run `bash build-linux-l3-d55.sh` on Fedora 45.

The prior D54 runner and source changes are retained. Preserve executable mode
for both `build-linux-l3-d54.sh` and `build-linux-l3-d55.sh`.
