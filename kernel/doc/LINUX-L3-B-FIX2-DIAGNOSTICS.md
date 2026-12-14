# Linux ABI L3-B D39 FIX2 — VirtIO recovery diagnostics

Date: 2026-11-28

## Evidence from the supplied FIX1 run

The user-supplied serial log reached the deliberate unknown VirtIO-GPU command
test and recorded:

```text
[VIRTIO] ERROR: control completion rejected: unexpected GPU response type (id=0, len=24, response=0x1200)
```

The corresponding debugcon bytes were:

```text
KQPRWwSTCcLM012mN345nI678iD9abdPRWwST
```

These are deliberate progress markers in `main.rs`, `virtio_gpu.rs`, and
`pci.rs`. The final `PRWwST` proves the second call to
`pci::disable_bus_mastering` reached its return marker. The serial log contains
no subsequent feature-negotiation marker, no AHCI initialization, and no L3-A
or L3-B filesystem/syscall markers. The available evidence narrows the stop to
after the PCI bus-master-clear call and before successful VirtIO recovery; it
does not yet distinguish a fault during queue-memory clearing from a fault or
stall during the next device reset/feature negotiation.

## FIX2 diagnostic changes

- Add serial phase markers around resource quarantine, device reset, PCI
  bus-master clear, queue-memory zeroing, and feature renegotiation.
- Add per-page markers around every queue/request/response DMA page clear.
- Add markers inside `negotiate_version_1` immediately after the reset request,
  after reset status reaches zero, and after reading the feature registers.
- Preserve the existing recovery logic and acceptance requirements; no test is
  skipped, weakened, or marked passed by this diagnostic patch.

## Verification status

FIX2 is a diagnostic source package only. It has not been compiled or run in
QEMU in the assistant environment. The next Fedora 45 run should retain the
full terminal output and upload `linux-l3-b-logs/serial.log` and
`linux-l3-b-logs/debugcon.log`. L3-B remains unaccepted until the complete
workspace/build/QEMU/host-disk verification gate succeeds.
