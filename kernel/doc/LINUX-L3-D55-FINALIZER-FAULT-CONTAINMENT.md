# AERA D55 — Ring-3 finalizer fault-containment verification

## Baseline

D55 builds on the D54 source changes and the supplied 2026-11-29 guest serial
evidence. That run showed all five protected-mapping requests rejected and
retained the D53 finalizer order and interpreter dispatch markers. The serial
file did not include the host post-QEMU disk-verifier output, so this note does
not claim that separate persistence gate passed.

## Fault-injection design

The D53 dependency's finalizer array callback advances the shared fixture
marker from `0x44` to `0x55`; its direct `DT_FINI` callback requires `0x55`,
advances it to `0x66`, and emits the existing
`AERA D53 finalizer order main->dependency PASS` marker. After the interpreter
has completed every callback and emitted
`AERA D53 Ring-3 finalizer dispatch PASS`, D55 checks for the unique `0x66`
state, emits `AERA D55 deliberate finalizer fault injected`, and executes
`ud2` (CPL3 invalid-opcode exception, vector 6).

The D54 IDT path should recognize the active per-process one-shot lifecycle
claim, log `[LINUX-ABI] D54 finalizer fault contained`, and jump to the existing
independent process-exit trampoline. The fault occurs after all callbacks
return, so it tests containment without suppressing the D53 order proof.
Exactly-once counts for the order, dispatch, injection and containment markers,
plus the PID-reaped marker, detect accidental callback replay or a stranded
process. NMI, double fault and machine check remain fatal.

## Acceptance

Run on Fedora 45:

```bash
bash build-linux-l3-d55.sh
```

The runner retains the 98-test D54 workspace gate and inherited D45-D54 guest
checks. It additionally requires exactly one D55 deliberate-fault marker,
exactly one vector-6 containment marker, exactly one D53 finalizer-order
marker, exactly one D53 dispatch-completion marker and successful reaping of
the L2-B execve process. It then performs the independent post-QEMU disk
verification.

## Current verification status

Source candidate only. In this packaging environment, shell syntax, Python
syntax, GNU assembly fixture equivalence and host disk verification can be
checked. Cargo, rustc, rustfmt and QEMU are unavailable, so Rust formatting,
98 workspace tests, release build, fresh ISO, guest exception containment
and post-QEMU persistence remain to be verified on Fedora 45.
