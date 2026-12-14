# D55 Fedora 45 runtime evidence — 2026-11-29 07:24 UTC

These are the original user-supplied logs from the D55 run. They are copied
without editing.

## Workspace tests

- ABI: 6 passed
- Kernel: 53 passed
- Linux ABI: 6 passed
- QRE: 33 passed
- Total: **98 passed, 0 failed**
- Kernel test build emitted 37 non-fatal warnings.

## Guest acceptance markers

The serial log contains exactly once each:

- `AERA D54 finalizer mappings immutable PASS`
- `AERA D53 finalizer order main->dependency PASS`
- `AERA D53 Ring-3 finalizer dispatch PASS`
- `AERA D55 deliberate finalizer fault injected`
- `[LINUX-ABI] D54 finalizer fault contained: PID 13 vector=6 RIP=0x400014e3 error=0x0`
- `[PROCESS] PID 13 exited and was reaped; scheduling next runnable context.`
- `[SCHED-D51] PASS: process table empty, no current or Ready process, input services drained; BSP may enter permanent idle.`
- `[SCHED-D51] PASS: final BSP idle context received a hardware IRQ and resumed safely.`

The same run reports three APs completing the D25 SMP workload and the BSP
retaining the sole scheduler role. The debugcon log contains PS/2 IRQ1
keyboard make/break events.

## Verification boundary

These files prove the workspace-test results and guest serial/debugcon
behavior. The separately emitted host-side post-QEMU disk-verifier transcript
was not included in the supplied files, so that final persistence gate is
not claimed here.

## SHA-256

- `1e6c1347cc93697106c349270362d859211550b88d48486f9839dcfe4aa1d568`  `serial(20261129-072408).log`
- `ba71ca0a75669700293707b5148afbd44dea7814e3de2e0566f7568a8c71fb4d`  `debugcon(20261129-072408).log`
- `7eb2adf84503383bb01b1f8b97933cb81f99d2e9d40299cadfe7b5fb10c97fe0`  `workspace-tests(20261129-072408).log`
