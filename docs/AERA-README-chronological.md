# AERA — A Rust-Native Operating System

**AERA is an experimental bare-metal x86-64 operating system built around explicit execution domains, process isolation, a purpose-built cooperative and timer-preemptive scheduler, and a CPU/GPU shared-resource architecture.**

> AERA is not a Linux distribution, a desktop environment layered over another operating system, or a conventional graphics stack port. It is an operating-system research and engineering project whose kernel, ABI, memory ownership model, process lifecycle, and accelerator interfaces are being developed as one coherent system.

**Project status:** active experimental development  
**Documentation status:** living technical specification  
**Last updated:** 2026-11-25 (D23-L runtime acceptance and historical test chronology)
**Primary implementation language:** Rust (`no_std`, `no_main`)  
**Initial architecture target:** x86-64  
**Boot path:** UEFI → Limine → AERA kernel  
**Primary test environment:** QEMU with OVMF on Fedora 45

## Chronological verification history — reconstructed from retained records

This section restores the test record in the order the work was established. It is
reconstructed from retained Fedora build transcripts, QEMU serial logs, source
snapshots and the later milestone notes. Where an exact first-run date or a
complete log was not retained, the entry says so rather than inventing a date or
claiming a test that the evidence does not show. Later milestones supersede early
limitations; the older entries remain here because they describe what was tested
at that stage.

### 0. Earliest subsystem/contract checks — 2026-11-22

The retained early project record reports the `thelevel-rs` contract tests as
PASS and the `reach`, `copperlist` and `phase-forge` checks as PASS. The GPU
benchmark was explicitly not run. These are recorded as early repository or
subsystem checks, not as QEMU hardware tests; the available record does not
preserve their full command lines or individual assertion output.

### 1. Initial Rust kernel and UEFI boot bring-up — 2026-11-23 and earlier

The earliest retained project notes establish a Rust `no_std`/`no_main`
`x86_64-unknown-none` kernel, a UEFI → Limine boot path, and successful QEMU
entry into AERA. The first bring-up checks recorded were:

- Kernel image loads through Limine under OVMF/UEFI.
- Kernel entry and serial/debug diagnostics execute.
- GDT and TSS load successfully.
- A dedicated Ring-0 stack is configured for privilege transitions.
- IDT exception vectors are installed; the double-fault IST stack is configured
  in the later CPU-foundation snapshot.
- Limine HHDM and memory-map responses are discovered and physical-to-virtual
  translation is initialized.

**Build record:** a Fedora release build for `x86_64-unknown-none` was reported
successful on 2026-11-23, with 37 compiler warnings. This is compile evidence;
it is not itself a QEMU runtime test. Address-space destruction work was being
added at that point, but the retained note does not include the resulting QEMU
acceptance output.

**Evidence qualification:** the surviving early notes confirm successful boot
and GDT/TSS initialization, but do not preserve the very first raw serial log or
an exact timestamp for every individual check. These are recorded as initial
bring-up results, not as a claim that every CPU exception vector was individually
fault-injected at that earliest stage.

### 2. Physical memory and page-table foundation — early QEMU tests

The first retained detailed memory-test output establishes the following
sequence:

- Limine usable/reserved/reclaimable memory regions are enumerated and usable
  ranges are passed to the physical frame allocator.
- Physical frame allocation and HHDM read/write access are exercised.
- Invalid frame release and immediate double-free are rejected.
- A released frame is safely reused.
- Atomic batch release rejects an invalid batch without releasing any frames,
  rejects duplicate entries without partial release, and completes the batch
  release test.
- Page-table inspection reports the active CR3, kernel entry, current stack and
  HHDM test mapping.
- PAT support and an uncacheable device-memory PAT index are checked in later
  memory-protection runs.
- NX support, EFER.NXE, CR0.WP, supervisor permissions and HHDM NX policy are
  enabled and read back.
- Expected supervisor write-protection, NX instruction-fetch and non-present
  page faults are deliberately triggered, checked by error code, recovered, and
  followed by verification that protected contents and retained physical frames
  are unchanged.
- 4 KiB mapping, permission change and unmapping paths are exercised.

The first full retained baseline logs are from 2026-11-24; earlier source/build
work predates those logs. The 2026-11-25 runs continue to exercise the same
allocator and protection regressions.

### 3. Independent address spaces and CR3 lifecycle — early QEMU tests

The first retained address-space suite checks, in order:

- Independent PML4 creation and kernel text/HHDM alias mappings.
- Private user mapping at `0x400000` and RW/NX permission.
- Permission matrix RO/NX, RW/NX and RO/X; W+X is rejected.
- User unmap while retaining the physical frame, followed by explicit release
  and allocator reuse.
- Page-table hierarchy retention while populated and reclamation of empty
  PT/PD/PDPT levels.
- Lower-half isolation and address-space ownership.
- CR3 activation of Space A and Space B, private reads, same-virtual-address
  isolation, and restoration of the kernel root after each switch.
- Active-space destruction rejection, independent destruction of A and B,
  root/data-frame reuse, reclamation of mapped and retained-unmapped frames, and
  repeated-destruction rejection.

These checks were present before the later D23 CPU-local and stack-ownership
work; D23 did not replace this base address-space suite.

### 4. ELF, process table, syscall and cooperative scheduler bring-up

The early process tests establish:

- ELF64 header, truncation and W^X validation.
- Loading a two-`PT_LOAD` ELF test image with entry `0x400000` and a user stack.
- Eight PCB slots can be filled; a ninth process is rejected.
- Blocked/terminated state transitions and repeated cleanup are validated.
- A freed PCB slot is reused with a new PID.
- Stress-test address spaces are destroyed and PCBs reaped.
- A first process can be created, validated, terminated and reaped.
- Two Ring-3 processes run in independent address spaces and on separate kernel
  stacks.
- `int 0x80` write succeeds; unknown syscall, invalid descriptor and invalid
  user pointer are rejected with the expected errors (`ENOSYS`, `EBADF`,
  `EFAULT`).
- Cooperative round-robin yield works, including the no-ready-peer case.

At this stage the scheduler was explicitly cooperative and hardware timer
interrupts were disabled. That historical limitation was later superseded by
D21 timer preemption and D22 kernel-thread preemption.

### 5. GPT, native storage and filesystem reader tests — 2026-11-24

An early storage test used a QEMU SATA disk image and recorded AHCI controller
and native SATA disk initialization, GPT EFI/data partition discovery, UDF 1.02
mount, nested-directory metadata and root-directory enumeration, plus FAT32
mount, short-name file reading, long-name file reading and long-name directory
listing.

**Important historical failure retained:** the 2026-11-24 11:57 transcript
reports `[UDF] FAIL: hello.txt mismatch; read 28 bytes`, even though UDF mount,
nested-directory metadata and root-directory enumeration passed. The FAT32
checks in that same transcript passed. The README's earlier blanket phrase
“UDF ... file-content verification” was too broad for that particular run. The
retained records inspected for this update do not include a later QEMU line
explicitly proving that exact `hello.txt` content assertion passed, so it is
listed as an observed early failure / follow-up item rather than silently
converted into a PASS.

A later QEMU launch that did not attach a SATA image reported the AHCI
controller but no ready ATA disk. This is a different test configuration and
does not erase the earlier successful SATA-image initialization.

### 6. PCI and first VirtIO-GPU discovery — 2026-11-24

The early graphics/device sequence progressed through these separately
verifiable stages:

1. PCI enumeration finds VirtIO-GPU `1af4:1050`.
2. The 64-bit BAR4 and common, notify, ISR and device configuration capabilities
   are decoded and mapped.
3. `VIRTIO_F_VERSION_1` is negotiated and `FEATURES_OK` is checked.
4. Control/cursor queue sizes and notification offsets are discovered.
5. Six DMA pages for descriptor/available/used areas are allocated, zeroed,
   programmed and read back.
6. A later milestone enables PCI bus mastering only after DMA preparation and
   completes `GET_DISPLAY_INFO`; the response reports one 640×480 scanout.

The first queue-memory-only run did **not** enable the queue or PCI bus mastering
and did not create a GPU resource. The later control-queue completion is a
separate milestone and must not be backdated to that first discovery run.

### 7. Reusable GPU transport and first visible presentation — 2026-11-24

The following tests were added and later confirmed in QEMU:

- Malformed descriptor IDs, lengths and response types are rejected.
- A forced zero-poll timeout exercises reset/reinitialization and queue recovery.
- An unexpected/unknown device response is rejected and recovery succeeds.
- Four repeated `GET_DISPLAY_INFO` submissions complete without stale used
  entries or premature descriptor reuse.
- VirtIO-GPU 2D resource creation, TheLevel backing attachment, scanout binding,
  transfer-to-host and flush complete.
- A first transfer/flush encoding returned `ERR_INVALID_RESOURCE_ID`; D16
  corrected the wire-field order, after which both operations returned success.
- CopperList `Present` completes through the VirtIO path and the user confirmed
  visible test graphics in QEMU.

The forced zero-poll test is a deterministic timeout-path test; it is not a
simulation of a physically hung GPU. QEMU evidence does not establish physical
GPU compatibility or IOMMU isolation.

### 8. Ring-3 graphics, capabilities and managed GPU surfaces — 2026-11-24

The later graphics milestones added and exercised:

- Ring-3 TheLevel allocation/release and process-exit cleanup against a captured
  resource baseline, preserving the persistent kernel-owned scanout resource.
- CopperList Fill/Copy/Present through the CPU-side TheLevel operations and the
  synchronous VirtIO Present backend.
- Malformed command and foreign-owner rejection; overlapping Copy uses
  memmove-style semantics.
- Capability registry rights checks, owner isolation, revocation and slot reuse.
- Kernel-managed GPU surface generation handles, PID ownership, dimensions and
  stale-handle rejection.
- 64×64 and 32×32 process surface creation/destruction, backing pinning,
  detach/unref ordering and reclamation only after validated device completion.

**Coverage boundary:** the retained D20 run does not invoke the newly added
Ring-3 `CreateGpuSurface`/`DestroyGpuSurface` syscalls directly. The GPU resource
manager's kernel-side tests and the earlier Ring-3 staging CopperList path are
verified; direct Ring-3 use of those new syscalls is not established by that
run. The capability registry's contract test passes, but the retained log does
not show a Ring-3 submission deliberately attempted after its
`GRAPHICS_SUBMIT` right was revoked. The syscall gate is source-integrated;
that exact end-to-end negative test remains open.

### 9. Interrupt, scheduler and kernel execution progression — 2026-11-24 to 2026-11-25

The historical scheduler record proceeds in this order:

- D21-A/B/C: PIC/PIT IRQ0, 100 Hz tick source, normalized interrupt entry and
  Ring-3 timer preemption. The first complete accepted run reports 6,557 PIT
  ticks, 1,310 timer-driven process switches and zero failures.
- D21-D: per-process ticks/dispatches/preemptions; both processes must receive
  timer service.
- D21-E: ACPI RSDP/MADT parsing, xAPIC/IOAPIC setup, IRQ0 override routing and
  LAPIC EOI. Later full runs verify the IOAPIC path and actual tick delivery.
- D21-F/G: absolute-deadline Ring-3 sleep, IRQ wakeup and dedicated idle context.
- D21-H/I: x87/SSE then XSAVE/XRSTOR and AVX/YMM context preservation; the
  initial FXSAVE stage is retained as a historical milestone, superseded by
  XSAVE-capable state management.
- D22-A: preemption guards, IRQ-save spin locks, rank ordering and rejection of
  recursive/inverted lock acquisition.
- D22-B/C: cooperative kernel threads, saved context/stack isolation, safe
  reaping, guarded CPL0 timer preemption and per-thread x87/SSE/AVX preservation.
- D22-D/E/F: sequence-based wait queues, timed worker sleep, sleeping mutexes,
  counting semaphores, condition variables, timeout/notification handoff and
  single-joiner thread completion.
- D23-A/B: fixed-capacity CPU-local registry and GS-based current-CPU lookup.
- D23-C/D/E: per-CPU GDT/TSS/RSP0 and IST reservations, interrupt nesting and
  extended-state scratch, execution-owner and active-stack consistency.
- D23-F/G: per-CPU scheduler counters, idle stacks and idle transition counts.
- D23-H/I/J/K: idle/RSP0/IST canaries, runtime guard enforcement, TSS alignment
  and CPU-local active-stack cross-checks.
- D23-L: transactional TSS.RSP0 update with local interrupts masked, paired
  TSS/CPU-local readback, rollback and invalid-candidate rejection.

Every stage remains single-vCPU. The current QEMU launcher uses `-smp 1`; the
presence of multiple enabled-CPU entries in an ACPI MADT is topology discovery,
not evidence of AP startup or SMP execution.

---

## Engineering activity log

### 2026-11-25 — D20 graphics runtime validation recorded; D21-A/B/C timer preemption source implementation added

**Objective:** remove the fixed-primary-resource assumption for new graphics clients while preserving the working D19 staged CopperList path and the kernel-owned primary scanout.

**D20 source implementation:**
- Added a fixed-capacity (16-entry), allocation-free GPU resource registry in `kernel/src/virtio_gpu.rs`. Entries track generation, owning PID, private VirtIO resource ID, dimensions, 32-bit pitch, TheLevel backing handle, scanout binding, and lifecycle state. User processes receive only TheLevel handles; device IDs, physical page addresses, queue memory, and MMIO remain kernel-private.
- Added generation-tagged opaque GPU surface handles, per-process ownership validation, stale-handle rejection, and monotonic device resource IDs. The registry's primary scanout entry is registered separately from process-owned surfaces.
- Added `create_surface(owner_pid, width, height)`: validates dimensions and checked byte arithmetic, allocates a process-owned TheLevel pixel backing, pins its pages, creates a VirtIO-GPU 2D resource, attaches the non-contiguous physical pages, and publishes the surface only after validated command completions. The single-page request DMA limit is enforced before device creation.
- Added `present_surface`: binds the selected surface to scanout 0, records scanout ownership immediately after the device acknowledgement, orders CPU writes before DMA transfer, and performs transfer/flush. This path uses the pinned TheLevel backing directly and avoids the old CPU staging copy.
- Added `unpresent_surface` and `destroy_surface`: scanout is unbound before teardown; backing is detached and the GPU resource unreferenced before TheLevel unpin/free. Any uncertain device result moves the resource to quarantine and retains its backing rather than risking DMA use-after-free.
- Added `release_owner_surfaces` to process teardown before generic TheLevel owner cleanup. A process cannot be reaped while a GPU resource remains device-active or quarantined.
- Extended CopperList with `PresentSurface`, plus ABI opcode `COPPER_OP_PRESENT_SURFACE`. Ring-3 can create a surface, use existing CopperList `Fill`/`Copy` against its backing handle, and submit `PresentSurface` without receiving a GPU ID or physical address.
- Appended ABI syscalls 11 (`CreateGpuSurface`) and 12 (`DestroyGpuSurface`). Existing syscall numbers, `CopperCommand` 64-byte layout, and ABI version 2 remain unchanged. `CreateGpuSurface` returns the process-owned TheLevel backing handle; `DestroyGpuSurface` accepts that handle.
- Replaced the one-off secondary-resource lifecycle test with a managed-surface regression: create a 64×64 process-owned surface, verify ownership and pinning, fill it through CopperList, present it directly, unbind it, restore the primary surface, detach/unref, and verify both stale-surface and reclaimed-backing rejection.

**D20 safety rules:**
- Never free a page while a VirtIO resource may still reference it.
- Publish a registry entry as ready only after CREATE and ATTACH completions have been validated.
- Do not clear scanout ownership until SET_SCANOUT(resource_id=0) completes.
- If detach, unref, or transport recovery is uncertain, retain/quarantine the backing and fail process teardown rather than freeing DMA-visible memory.
- GPU surface creation/presentation/destruction requires the process-bound `GRAPHICS_SUBMIT` capability.

**Scope boundaries:** D20 adds multiple simultaneously managed 2D resources but still has one physical scanout (scanout 0), a fixed 32-bit BGRA format, a fixed 16-entry kernel registry, synchronous control-queue completion, and a 254-page maximum per attached surface due to the current one-page request buffer. CopperList Fill/Copy remain bounded CPU operations. The legacy `Present` command still uses the original 320×240 staging path; `PresentSurface` is the new direct-backing path. This is not yet a window manager, compositor, multi-monitor mode-setting stack, asynchronous fence scheduler, 3D renderer, IOMMU/DMA isolation layer, or physical-hardware certification.

**Runtime verification:** user-supplied Fedora/QEMU serial output (2026-11-24 19:37 UTC) confirms the D20 boot-time GPU registry tests and the existing graphics regression sequence:
- `[GPU-RESOURCES] PASS: Generation handles, owner isolation, dimensions and stale-handle rejection verified.`
- Display discovery reports one enabled 640×480 scanout.
- Primary scanout resource creation, TheLevel backing attachment, transfer, flush, and CopperList presentation complete successfully.
- The managed 64×64 and 32×32 surface lifecycle tests complete; detach/unref and backing reclamation checks pass.
- `[GPU-RESOURCES] PASS: Dynamic surface creation, backing pin, detach/unref, owner checks and reclamation verified.`
- The Ring-3 legacy CopperList Fill/Copy/Present, malformed/foreign-owner rejection, TheLevel cleanup, and cooperative round-robin tests remain green.

**Important test-coverage qualification:** the uploaded QEMU run does not invoke the newly added Ring-3 `CreateGpuSurface`/`DestroyGpuSurface` syscalls. It validates the resource manager and its kernel-side test path, plus the established Ring-3 CopperList staging path. Direct Ring-3 use of the new surface syscalls remains a required follow-up. The single physical scanout, synchronous queue, fixed pixel format, registry capacity, and single-page request-buffer limit remain scope boundaries. D20 is runtime-validated for the paths actually exercised, not certified as a complete desktop graphics stack.

**Current scheduler status (2026-11-25):** D21-A through D21-H are runtime-verified by the user's Fedora 45/QEMU runs. The xAPIC/IOAPIC PIT route has previously delivered real IRQ0 ticks; two Ring-3 processes are timer-preempted, deadline-sleep/wakeup works, the dedicated kernel idle context wakes a task when no ordinary process is Ready, and per-process x87/MMX/SSE state survives preemption, sleep/wakeup and cooperative Yield. The latest D21-I run reports `CPU extended-state PASS` for both processes and completes the scheduler/resource suite. Its supplied capture starts at the VM diagnostics and omits the FPU initialization banner, so it does not establish whether this run selected XSAVE+AVX (`XCR0=0x7`) or the FXSAVE/XSAVE-without-AVX fallback.

**Outstanding platform issues:** the latest D21-I run reports HHDM alias-protection failure because the HHDM contains a 1 GiB PDPTE leaf, and APIC setup falls back to PIC/PIT because the MMIO alias remover does not yet demote that 1 GiB mapping. A source follow-up now demotes 1 GiB leaves into equivalent 2 MiB leaves and then the target 2 MiB leaf into 4 KiB PTEs, preserving mapping attributes. This correction still needs Fedora build/QEMU verification. AHCI controller `8086:2922` is detected, but the current QEMU launcher attaches no SATA disk, so no ready ATA disk is found. The scheduler remains single-core and kernel-mode preemption remains disabled; multicore is explicitly deferred. AVX-512 remains disabled; FS/GS base switching, debug-register state, and other architectural thread state remain future work. The design and acceptance plan is maintained in `doc/D21-INTERRUPTS-SCHEDULER-PLAN.md`.

---



### 2026-11-25 — D21-C runtime pass recorded; D21-D accounting and D21-E ACPI discovery added

**D21-C runtime verification:** the user's complete Fedora/QEMU serial output (2026-11-24 20:48:56 UTC) confirms the D21-C implementation actually ran. It reports 6,557 delivered PIT ticks, 1,310 timer-driven process switches, and zero timer-preemption failures. Both Ring-3 processes completed their syscall, TheLevel, CopperList, and process-exit paths. This closes the earlier incomplete-log ambiguity: the line printed during setup saying interrupts remained disabled was misleading, because the Ring-3 `iretq` frames restore IF and the later timer counters prove IRQ delivery and preemption.

**D21-D source changes:** the process table now records per-process Ring-3 timer ticks, dispatch count, and timer-preemption count. IRQ0 charges a tick to the currently running Ring-3 process using the fixed process table and a non-blocking single-core guard. A process is counted as scheduler-serviced only if it received timer ticks, at least two dispatches, and at least one timer preemption. Final test acceptance requires both processes to satisfy that condition. The old misleading setup message is replaced with an explanation that kernel IF is clear during setup and Ring-3 IRET enables timer interrupts; cooperative Yield remains available.

**D21-E source progress:** added a Limine RSDP request and a bounded ACPI RSDP/RSDT/XSDT/SDT/MADT parser. It validates signatures, table lengths, checksums, and MADT entry bounds, and extracts Local APIC address, first I/O APIC address/GSI base, IRQ0 source override, enabled processor count, and MADT flags. Added xAPIC MMIO mapping, IA32_APIC_BASE enable/readback, IOAPIC GSI range and electrical-mode validation, masked redirection-table setup, PIT IRQ0 routing to vector 0x20, LAPIC EOI, a no-EOI spurious vector, and legacy PIC masking only after the IOAPIC route is live. Any pre-routing discovery/setup failure leaves the PIC/PIT fallback available. This is source-integrated only and has not yet been tested on QEMU.

**Verification boundary:** D21-C is runtime-verified by the supplied log. D21-D accounting and D21-E ACPI/APIC routing are source-integrated but have not yet been compiled or run in a fresh QEMU session. This environment has no Cargo/rustc toolchain. The next Fedora run must confirm per-process scheduler accounting, ACPI MADT discovery, and either successful IOAPIC routing or an explicit PIC/PIT fallback. With APIC active, IRQ0 must increment timer ticks and preempt Ring-3 tasks with LAPIC EOI; the same scheduler pass criteria must still hold.

**Remaining D21 work:** confirm the exact D21-I XSAVE/AVX mode and verify the 1 GiB HHDM/APIC MMIO correction. Later single-core context work includes FS/GS base and debug-register state. Per-CPU data, interrupt-safe synchronization, AP startup, and per-CPU run queues are future work; multicore execution is deliberately deferred. The updated launcher uses QEMU `-smp 1`. Kernel-mode preemption remains disabled.

### 2026-11-25 — D21-I first runtime run; 1 GiB HHDM demotion and capture correction prepared

The user-supplied D21-I console capture reports `CPU extended-state PASS` for both PID 11 and PID 12. It also reports PID 11 with 3,493 ticks / 699 dispatches / 697 timer preemptions; PID 12 with 3,480 ticks / 699 dispatches / 695 timer preemptions; 6,986 delivered PIT ticks; 1,392 timer-driven switches; zero preemption failures; service to 2/2 processes; two deadline sleep calls/two wakeups; one idle entry/IRQ wakeup; and passing TheLevel, syscall, CopperList, timer, sleep, idle, and permanent-idle results. The aggregate syscall tuple is `(22, 2, 2, 2, 2, 3, 2, 1)`. This is runtime evidence that the generic extended-state probes and existing scheduler/resource suite passed.

The supplied capture begins at the VM memory-protection section and omits the earlier FPU initialization lines. Therefore it does not show whether the CPU selected XSAVE+AVX (`XCR0=0x7`), XSAVE without AVX (`XCR0=0x3`), or the legacy FXSAVE fallback. D21-I AVX-specific acceptance remains open until a complete start-to-finish log contains the `[FPU] XSAVE enabled` and `[FPU] AVX/YMM state enabled` lines.

The same run exposes the concrete page-table issue: `split_hhdm_2m()` rejects a huge PDPTE with `HHDM PDPT entry missing or unexpectedly huge`, while the APIC MMIO alias-removal path reports `Unsupported huge HHDM mapping for MMIO page`. The HHDM walker already recognizes 1 GiB leaves, but the mutators handled only 2 MiB leaves. Limine's HHDM therefore supplied a 1 GiB PDPTE leaf that could not be edited at 4 KiB granularity.

**Source correction:** add `split_hhdm_1g()`, which replaces a 1 GiB PDPTE leaf with a newly allocated page directory containing 512 equivalent 2 MiB PDE leaves. Preserve the original physical base progression, RW/US/NX policy, PWT/PCD, accessed/dirty, global/software bits, and large-page PAT bit. The parent PDPTE becomes a supervisor/user-policy-preserving table pointer. `split_hhdm_2m()` now demotes a containing 1 GiB leaf before creating a 4 KiB PT; both kernel text/rodata alias protection and MMIO alias removal use this path. `remove_hhdm_alias()` explicitly accepts 1 GiB leaves. The expected result is that kernel section aliases can be protected and APIC MMIO pages can be removed from the WB HHDM alias before being mapped UC.

**Logging correction:** `run-qemu.sh` now starts timestamped `tee` capture before checking OVMF, the ISO, or QEMU prerequisites, so early exits are logged too. It captures all launcher and QEMU stdout/stderr in `logs/qemu-YYYYMMDD-HHMMSS.log`, prints the absolute path, and records the QEMU exit status. QEMU's debug trace remains a separate timestamped file when `AERA_QEMU_TRACE=1`. The launcher now configures one virtual CPU (`-smp 1`) until AP startup and per-CPU synchronization are implemented; SMP remains deliberately disabled.

**Verification boundary:** the user run demonstrates the generic Ring-3 extended-state probes and scheduler/resource suite. The 1 GiB split, HHDM protection, APIC MMIO mapping, APIC IRQ delivery after this fix, and explicit AVX mode are not yet runtime-verified. No Cargo/rustc toolchain is available in this environment; source inspection, shell syntax, and archive integrity are checked only. Multicore is not part of this change.

### 2026-11-25 — D21-E APIC MMIO page-table fix prepared; D21-F runtime log incomplete

The latest user-supplied QEMU excerpt retains the previously verified address-space, CR3-switching, TheLevel, CopperList, ELF, and VirtIO-GPU checks. It then reports:

```text
[APIC] INFO: Missing or user-accessible PML4 entry; retaining PIC/PIT fallback.
```

This is not the earlier Limine-RSDP-null failure: `apic::init()` reached the MMIO mapping path, which means usable MADT addresses were available to that path. The excerpt omits the earlier ACPI discovery banner, so it does not establish which RSDP source was used. The concrete failure is in `vm::unmap_4k_with_attributes()` while removing the HHDM alias before installing an uncached APIC MMIO mapping. The old walker rejected any U/S bit at any level, even though x86 user accessibility is the conjunction of U/S across all paging levels. The old boot root also did not explicitly harden all upper-half PML4 entries to supervisor-only before it was captured.

The next source snapshot therefore:

- Clears U/S on every present upper-half PML4 entry before capturing the permanent kernel root, flushes translations if any entry changed, and verifies the resulting supervisor-only policy.
- Changes the unmap walker to reject a mapping only when it is effectively user-accessible across all four paging levels, while still requiring every level to be present and rejecting unsupported huge-page leaves.
- Preserves the HHDM mapping itself for supervisor access; this changes permission, not the physical mapping or its ownership.

The supplied runtime excerpt ends immediately after `[PROCESS] Entering PID 11 ...`. It contains no timed-sleep call/wakeup counters and no final scheduler PASS/FAIL lines. D21-F is therefore still runtime-unverified. The supplied `run-qemu.sh` launches OVMF, the ISO, and VirtIO-GPU but attaches no SATA disk; the AHCI “No ready SATA ATA disk found” message is expected for that launcher and is unrelated.

**Verification boundary:** the source-level correction and archive structure are checked; Cargo/rustc are unavailable in this environment, so no compilation or QEMU pass is claimed. The next Fedora 45 run must show the supervisor-policy verification, APIC MMIO mapping and IOAPIC route activation (or a more specific fallback reason), followed by the complete scheduler/sleep acceptance output.

---

## D21 — Interrupt, PIT clock, and Ring-3 preemption (D21-A/B/C/D/E/F/G/H runtime-verified; D21-I partial runtime evidence; HHDM/APIC follow-up pending)

**Status:** D21-A through D21-H are runtime-verified. Prior QEMU runs validated xAPIC/IOAPIC PIT delivery, Ring-3 preemption, per-process accounting, deadline sleep/wakeup, idle dispatch, and FXSAVE/FXRSTOR preservation. The latest D21-I run reports both processes passing the generic extended-state probe and completes the scheduler/resource suite (6,986 PIT ticks, 1,392 timer-driven switches, zero preemption failures, two sleep/wakeups, and one idle entry/wakeup). However, the supplied capture omits the FPU initialization banner, so it does not prove that XSAVE+AVX was selected. It also reveals a separate 1 GiB HHDM huge-page handling bug that prevents kernel HHDM alias hardening and causes APIC MMIO setup to fall back to PIC/PIT. The new source correction is pending Fedora verification.

D21-A/B/C adds the legacy PIC/PIT interrupt path and an initial single-core, Ring-3-only preemptive scheduler. D21-C is runtime-verified by the user's complete QEMU log: 6,557 PIT ticks, 1,310 timer-driven process switches, zero preemption failures, and successful completion of both Ring-3 process test paths. D21-D accounting and D21-E ACPI topology discovery are newer source changes and still require a fresh Fedora build and QEMU run.

Implemented in this source snapshot:

- IDT vector `0x20` is installed for the remapped legacy PIC IRQ0 timer interrupt.
- An assembly IRQ0 stub enters the existing register-preserving common interrupt path.
- IRQ0 dispatch increments an allocation-free `AtomicU64` tick counter and sends exactly one controller EOI: LAPIC EOI when xAPIC routing is active, otherwise one master-PIC EOI.
- The PIT channel 0 is programmed in rate-generator mode for 100 Hz (divisor derived from 1,193,182 Hz).
- The PIC is remapped to vectors `0x20`/`0x28`; only master IRQ0 is unmasked and all slave IRQs remain masked.
- Initial user contexts set RFLAGS.IF, allowing timer interrupts while Ring-3 code executes. Kernel boot and kernel execution remain with interrupts disabled; the interrupt gate clears IF while the handler runs.
- IRQ0 increments an atomic monotonic tick counter and acknowledges the master PIC exactly once.
- Every five Ring-3 timer ticks, the IRQ path checks for another Ready process. If one exists, it validates the current frame's owning kernel stack, saves every GPR plus RIP/CS/RFLAGS/RSP/SS (including the interrupted RAX), deactivates the current address space, marks the old process Ready, selects the next process, updates TSS.RSP0, activates the next CR3, and returns the next process's IRET frame.
- If no other process is Ready, the interrupted frame is returned unchanged. Kernel-mode preemption remains disabled; the timer interrupt gate clears IF while kernel handlers execute.
- The syscall/yield path remains intact and resets quantum accounting. Timer switching uses a separate function so it does not inherit `schedule_yield`'s intentional `RAX=0` syscall-return behavior.
- Both embedded Ring-3 test payloads now begin with a long CPU-bound loop with no syscall or yield. This makes the QEMU run exercise preemption rather than merely count interrupts during cooperative work.
- Final process cleanup reports delivered PIT ticks, timer-driven process switches, and preemption failures; the aggregate scheduler pass now requires non-zero ticks and at least one timer-driven switch.

**D21-A/B/C verification status:** the saved-RFLAGS/IF validator conflict was corrected. The complete user-supplied QEMU log then reports 6,557 PIT ticks, 1,310 timer-driven process switches, and zero preemption failures. Both Ring-3 processes complete the syscall, TheLevel, CopperList, and cleanup tests. D21-C is runtime-verified for the tested QEMU configuration. The later D21-D per-process accounting and D21-E ACPI parser have not yet been runtime-verified.

**Explicit limitations:** the scheduler remains a single-core Ring-3 preemption implementation, not a complete production scheduler. Kernel-mode preemption, SMP, priority classes, and load balancing are not implemented. D21-F deadline-based `SleepTicks` and D21-G dedicated idle/wakeup are runtime-verified. xAPIC/IOAPIC PIT delivery is runtime-verified; x2APIC and multiple-IOAPIC routing are unsupported. The timer quantum is fixed at five PIT ticks (nominally 50 ms). D21-H's 512-byte FXSAVE model has been superseded by D21-I's 4096-byte, 64-byte-aligned per-process state image. D21-I selects XSAVE/XRSTOR with XCR0=x87+SSE+AVX when supported and retains an FXSAVE fallback. AVX-512, FS/GS base state, debug-register state, PKRU, and other unselected architectural thread state remain unsupported. The cooperative `int 0x80` yield path remains available.

**Next D21 gate:** first verify the 1 GiB HHDM demotion fix: kernel text/rodata HHDM aliases must become read-only/NX without a VM error, APIC MMIO pages must be mapped uncached, and the xAPIC/IOAPIC PIT route plus the bounded IRQ-delivery probe must pass. The same run must include the complete FPU startup banner and show whether XCR0=0x7/AVX is active; both Ring-3 extended-state probes and all prior scheduler/resource acceptance must remain green. Only after these single-core gates pass should work proceed to per-CPU state and interrupt-safe synchronization. AP startup and parallel execution remain explicitly deferred until those foundations are complete.

## D21 — Interrupt infrastructure and preemptive scheduling (design reference)

**Purpose:** this section records the original D21 architecture decisions and acceptance plan. The current source implementation status is recorded in the preceding D21 section and the activity log above; that status supersedes the original plan-only wording below. Source integration is not equivalent to a successful Fedora build or QEMU runtime pass.

### Architecture decisions

1. **Interrupt-controller progression**
   - Keep the existing 8259 PIC as the initial compatibility fallback for the first uniprocessor timer milestone.
   - Add ACPI RSDP/ MADT discovery and validated Local APIC / I/O APIC routing as the target interrupt architecture.
   - Use CPUID feature detection and read back APIC enable/configuration state before routing interrupts.
   - Do not switch the machine to APIC mode until the MADT, LAPIC address, I/O APIC ranges, interrupt source overrides, and controller mappings have been validated.
   - Preserve a deliberate PIC fallback for QEMU configurations without usable ACPI/APIC data.

2. **IDT and interrupt ABI**
   - Add dedicated IRQ vectors outside CPU exception and syscall vectors; reserve a documented vector allocation table.
   - Normalize all interrupt stubs to one well-defined saved-register frame and distinguish CPU-error-code exceptions from hardware IRQs.
   - Keep exception, IRQ, and syscall dispatch paths separate.
   - Acknowledge the correct controller (PIC EOI or LAPIC EOI) exactly once, including spurious IRQ handling.
   - Install interrupt gates with interrupts disabled; enable IF only after every required handler, stack, controller route, and EOI path is ready.

3. **Timer source**
   - Stage 1: PIT channel 0 at a configurable rate for deterministic QEMU bring-up and PIC fallback.
   - Stage 2: Local APIC timer, calibrated from a reliable source (prefer invariant TSC/CPUID and ACPI PM timer or HPET when available); retain PIT fallback.
   - Maintain monotonic kernel ticks and convert to time using an explicit calibrated frequency. Avoid assuming that a requested PIT divisor equals an exact wall-clock frequency.
   - Timer IRQ work is bounded: increment tick counters, update scheduler quantum/accounting, set reschedule-needed, and EOI. No heap allocation, device I/O, lengthy logging, or blocking locks in hard-IRQ context.

4. **Preemptive context switching**
   - Reuse the existing interrupt-frame return mechanism only after proving the frame layout for both CPL3→CPL0 and same-CPL interrupts.
   - Initially preempt only Ring-3 execution. If a timer fires while executing kernel code, acknowledge it and defer rescheduling until a safe return-to-user boundary; do not switch away from arbitrary kernel critical sections.
   - Save the interrupted process frame on its own kernel stack, validate stack ownership, mark it Ready, select the next Ready process, switch CR3, update TSS.RSP0, and return through the selected process's saved IRET frame.
   - Preserve all user-visible registers, RIP, RSP, RFLAGS, segment selectors, and syscall return values across timer preemption. Timer preemption must not apply the cooperative-yield behavior of clearing RAX.
   - Retain explicit cooperative `Yield` and process `Exit` semantics.

5. **Scheduler policy and blocking**
   - Start with fixed-priority round-robin and a configurable tick quantum; keep the existing CTT scheduler experiment isolated until its policy has measurable correctness and latency evidence.
   - Add `Blocked` wait reasons and timer deadlines as separate state from Ready/Running/Terminated.
   - Add race-safe wakeup paths for sleep deadlines and future I/O wait queues. Do not add a `Sleep` syscall until deadline ordering, cancellation, and wakeup races are tested.
   - Use a per-CPU run queue only when SMP is introduced; D21 remains single-core scheduling even when QEMU is configured with multiple vCPUs.

6. **Concurrency and safety**
   - Define interrupt-safe locking rules. Never take a lock in IRQ context if the interrupted path can hold it; use atomics or deferred work for tick accounting.
   - Keep device interrupts masked until their drivers register handlers and acknowledge correctly.
   - Keep DMA/GPU command completion synchronous in this milestone; do not combine GPU asynchronous queues with first-time preemption.
   - Add a kernel preemption-depth counter or equivalent critical-section discipline before considering kernel-mode preemption.
   - Do not enable SMP, kernel preemption, or user-controlled interrupt routing as part of the first D21 delivery.

### Rust crate reuse policy

Use maintained `no_std` crates where they remove protocol/CPU boilerplate without taking ownership away from AERA:
- `x86_64`: use selectively for CPUID/register/descriptor/paging helpers after checking the crate's MSRV and feature flags; do not replace AERA's tested page-table ownership model wholesale.
- `acpi`: parse RSDP and MADT using a bounded physical-memory mapper backed by the existing HHDM; validate every table length, checksum, and address before mapping.
- `pic8259`: evaluate for PIC remapping/EOI, but do not introduce it if the existing small `pic.rs` remains clearer and its tests cover all required cases.
- `spin`: use only if a real lock is required and its interrupt-masking semantics are explicitly integrated; a generic spin mutex alone is not IRQ-safe.
- `raw-cpuid`: optional feature discovery helper; direct CPUID wrappers are also acceptable for the small set of required bits.
- Do not add a crate merely to avoid a few lines of audited port I/O. Pin versions, inspect `no_std`/feature/MSRV compatibility, check transitive dependencies, and keep the target build reproducible.

### D21 delivery phases and acceptance gates

| Phase | Deliverable | Required evidence |
|---|---|---|
| D21-A | Vector map, normalized IRQ stubs, PIC fallback, spurious IRQ handling | IDT layout assertions; IRQ0 reaches handler; exactly one EOI |
| D21-B | PIT clock, monotonic ticks, bounded IRQ accounting | Stable tick count over a measured interval; no lost/double EOI |
| D21-C | Ring-3 preemption and context preservation | Two CPU-bound Ring-3 tasks progress without `Yield`; register/RIP/RSP integrity tests |
| D21-D | Quantum accounting, Ready/Running transitions, idle behavior | Round-robin fairness and no runnable-task deadlock |
| D21-E | ACPI MADT parsing and LAPIC/IOAPIC routing | QEMU ACPI tests; route override and LAPIC EOI tests; PIC fallback still passes |
| D21-F | Sleep deadlines and interrupt-driven wakeup foundation | Deadline ordering, early/late wakeup, cancellation and race tests |

**D21 exit criteria:** boot-time CPU exceptions remain correct; the timer IRQ runs continuously; two CPU-bound Ring-3 processes are preempted without cooperative yields; process frames remain on their own kernel stacks; CR3 and TSS.RSP0 track the selected process; all existing memory, capability, TheLevel, CopperList, GPU, process-exit, and cooperative-yield tests remain green; the PIT/PIC fallback remains available; no IRQ path allocates or blocks.

**Explicitly out of scope:** SMP scheduling, kernel-mode preemption, full POSIX signals, user-space drivers, advanced priority inheritance, asynchronous GPU fences, and a complete wall-clock/RTC service. These are later milestones.

**D21 design status:** the original D21 acceptance specification is complete. D21-A through D21-H, including timer preemption, APIC/PIT delivery, per-process accounting, timed sleep/idle wakeup, and x87/SSE context preservation, are runtime-verified. D21-I's generic extended-state probes pass in the latest user run, but the supplied output omits the XSAVE/AVX initialization banner, so AVX-mode acceptance is incomplete. The 1 GiB HHDM demotion and APIC MMIO correction is now source-integrated and awaits Fedora verification. SMP remains deferred until per-CPU state and shared-kernel synchronization are implemented.


### 2026-11-25 — D19 capability enforcement and full prior graphics/scheduler regression suite confirmed in QEMU

**Input:** user-supplied Fedora/QEMU serial output from the D19 ISO run (2026-11-24 18:33 UTC).

**Result: PASS — the new capability boot contract test and the previously established kernel, graphics, Ring-3, and cooperative-scheduler test sequence completed.**

The supplied run begins with:
```text
[CAPABILITY] PASS: Rights, owner isolation, revocation and slot reuse verified.
```

It then reports successful checks for:
- GDT/TSS and IDT setup; HHDM and Limine memory-map discovery.
- Physical frame allocator invalid-release, double-free, reuse, and atomic batch-release tests.
- Kernel section and HHDM alias protections; CR0.WP, NX, W^X, expected page-fault recovery, and 4 KiB unmapping.
- Independent address spaces, CR3 switching, same-VA isolation, destruction, and frame/page-table reclamation.
- TheLevel resource ownership and lifecycle; CopperList validation, batching, completion, and Ring-3 ownership checks.
- VirtIO-GPU control queue, timeout recovery, malformed-response rejection, repeated submissions, primary 320×240 resource presentation, secondary 64×64 resource creation/attachment/detachment/destruction, and backing reclamation only after detach/unref completion.
- Ring-3 syscall, TheLevel allocation/release, CopperList Fill/Copy/Present, fence completion, process cleanup, and cooperative round-robin scheduler tests.

The run ends with:
```text
[THELEVEL] PASS: Ring-3 allocation, release, stale-handle rejection and process-exit cleanup verified.
[COPPERLIST] PASS: Ring-3 buffer ownership, malformed/foreign-owner rejection, Fill, overlapping Copy, Present, and synchronous fences verified.
[SCHED] PASS: Cooperative round-robin test completed.
```

**D19 interpretation:** the boot-time capability registry contract passed, and the graphics/syscall regression suite remained operational. The supplied log does not independently demonstrate a Ring-3 attempt with its `GRAPHICS_SUBMIT` capability deliberately revoked; the syscall gate is source-integrated, while the capability module's rights/owner/revocation/slot-reuse contract is runtime-tested. The current policy still grants `GRAPHICS_SUBMIT` to each newly created process, so least-privilege policy selection and user-controlled delegation remain future work.

**Outstanding runtime issue:** AHCI controller `8086:2922` is discovered at `00:1f.2`, but initialization still reports `No ready SATA ATA disk found`. This run does not demonstrate successful SATA disk I/O.

**Scheduler boundary:** the log explicitly says hardware interrupts remain disabled. The scheduler test is cooperative round-robin only; timer-driven preemption, interrupt-driven blocking/wakeup, and SMP are not demonstrated.

**Verification boundary:** this is user-supplied QEMU evidence, not a QEMU run performed in this environment. The user's earlier Fedora release build succeeded with 37 warnings; this log validates the booted D19 image's reported tests but does not show a fresh build transcript for the exact ISO. Physical hardware compatibility and general DMA/IOMMU safety remain unproven.

**Next milestone (D20):** replace the single-primary-scanout service's hard-coded resource metadata with a kernel-owned graphics resource registry. Each entry should track generation-safe handle, owning process/service, VirtIO resource ID, dimensions, pixel format, backing handle, pin state, and lifecycle state. Creation, attach, scanout binding, transfer/flush, detach, and unref must update the registry only after validated device completions. Failed/uncertain teardown must quarantine and retain backing pages rather than reclaiming memory the device may still access. Then expose opaque per-process resource handles under capability checks; do not expose GPU IDs, physical addresses, or MMIO to Ring-3.

---

### 2026-11-25 — D19 process-bound graphics capability enforcement implemented in source

**Input:** the supplied D18 runtime log, which confirms successful Ring-3 CopperList submissions, TheLevel ownership checks, GPU presentation, and process cleanup, plus the uploaded source snapshot.

**D19 source changes:**
- Added a fixed-capacity, allocation-free kernel capability registry. Each record has a monotonically allocated opaque ID, an owning PID, and an explicit rights mask.
- Added the stable ABI right `GRAPHICS_SUBMIT` (`1 << 5`) without changing the 64-bit ABI version marker or any existing structure layout.
- New processes receive an initial PID-bound `GRAPHICS_SUBMIT` capability during process creation. A failed grant aborts process creation before its PCB is installed.
- The `SubmitCopperChain` syscall now checks the current process's capability before copying or validating the untrusted command array. A missing right returns `EPERM` and increments the rejected-submission counter.
- Process address-space teardown revokes all capabilities belonging to that PID after TheLevel resources and the address space have been successfully destroyed. Reaping cannot leave a live graphics authority behind.
- Added a boot-time capability contract test covering rights inclusion/exclusion, cross-PID isolation, revocation, and slot reuse with a newer capability ID.

**Security boundary:** the capability is currently kernel-issued and PID-bound; its opaque ID is not yet passed to Ring-3 or transferable between processes. The initial policy grants graphics-submit authority to every newly created process to preserve the current ABI/test behavior. This is an explicit authorization layer, but not yet user-controlled delegation, per-resource capabilities, or least-privilege policy selection. It does not expose GPU resource IDs, physical addresses, or MMIO to user mode.

**Verification boundary at the time of this source update:** source-level inspection confirmed that process creation grants before PCB publication, the syscall checks the right before reading the command array, and teardown revokes after resource/address-space cleanup. ABI layout remained unchanged and the new rights bit was asserted. This was later superseded by the D19 capability boot-contract PASS in the user's 2026-11-24 QEMU run and subsequent D20/D23 regression runs. Those runs verify the registry's rights, owner-isolation, revocation and slot-reuse self-test, but do not show a Ring-3 submission deliberately attempted after revocation.

**Next milestone:** D20 should replace the fixed scanout-specific backend with a kernel graphics-resource registry supporting multiple live GPU resources, per-resource dimensions/format, explicit process ownership, and detach/unref completion before TheLevel unpin/reclamation. Only after that should AERA add transferable capability handles and asynchronous fence wait/poll semantics.


This log records substantive project-review, implementation, and verification work. It distinguishes source inspection from successful compilation and runtime evidence.

### 2026-11-25 — Ring-3 graphics ABI and process-authorised CopperList path implemented in source

**Runtime baseline supplied by the user:** the latest D17 QEMU log confirms the secondary GPU resource was created, attached, detached, and unreferenced successfully; its TheLevel pages were reclaimed only after both device acknowledgements. Ring-3 resource accounting returned to `process_remaining=0` with `global_active=1` and `baseline=1`, and the cooperative scheduler and syscall tests passed. This establishes the D17 source changes against the user's QEMU run.

**D18 source implementation:**
- Advanced the shared ABI marker to version 2 (`AERAABI2`) and added a stable 64-byte `#[repr(C)]` `abi::CopperCommand` wire record with explicit `NOP`, `FILL`, `COPY`, and `PRESENT` opcodes and convenience constructors. It is separate from the kernel's Rust enum; no user-supplied Rust enum layout is trusted.
- Activated the existing `SyncChipBuffer` syscall as an ownership/range validation plus x86-64 memory-ordering barrier. It does not expose DMA mappings or grant user mode device ownership.
- Activated `SubmitCopperChain`: validates a non-empty command count up to `CopperList::MAX_COMMANDS`, verifies the complete user-readable command-array range, copies each record unaligned into a kernel-owned fixed-capacity CopperList, checks reserved/unused fields, validates opaque handles against the current PID, and validates every range before backend execution.
- Added TheLevel page-aware `fill_range` and `copy_range`. Fill requires aligned 32-bit ranges; copy supports non-contiguous pages and overlapping same-buffer ranges with memmove semantics. The TheLevel self-test now checks fill/copy results, overlap behavior, and foreign-owner rejection.
- Extended the VirtIO CopperList backend to accept a process owner. `Fill` and `Copy` execute as checked CPU-side TheLevel operations; `Present` stages the process-owned buffer into the persistent kernel-owned/pinned scanout backing, then performs `TRANSFER_TO_HOST_2D` and `RESOURCE_FLUSH`.
- Added monotonically allocated completion-fence identifiers and a 4 MiB per-batch CPU memory-work budget to bound cooperative-kernel Fill/Copy/Present work. The current control queue is synchronous: the syscall returns only after transfer/flush completions and backend fence wait have succeeded. This is not yet an asynchronous multi-in-flight fence service.
- Added a Ring-3 test program that allocates a 320×240 TheLevel buffer, submits `Fill` plus `Present`, verifies malformed-opcode rejection (`EINVAL`), deliberately attempts to use the kernel-owned scanout handle and verifies PID-owner rejection (`EPERM`), submits an overlapping same-buffer `Copy` with memmove semantics, presents again, and releases its staging buffer. An earlier ordinary process allocation is left live to keep testing exit-time cleanup.
- Updated Ring-3 aggregate checks to expect the new graphics syscall activity while still requiring process-owned resources to return to the pre-process baseline.

**Architecture and scope boundaries:** this first user graphics path uses one fixed 320×240 scanout and a CPU staging copy from a process-owned TheLevel buffer into the persistent kernel scanout backing. It is a safe initial staged-copy backend, not yet zero-copy user-to-GPU backing, not per-process independent GPU resources, and not a capability-delegation system. PID ownership is the current authorization boundary. `Fill` and `Copy` are CPU-side operations, not GPU-accelerated commands. The returned fence is already complete when the syscall returns; asynchronous submissions, durable fence wait syscalls, mode negotiation, multiple process-owned GPU resources, and capability grants/revocation remain future work.

**Static/source validation performed in this environment:** assembled the embedded Ring-3 test payload with GNU `as` and verified it has no relocations; checked the user-code jump target, stack command-record offsets, 64-byte ABI record size/field order, command count and bounds, expected syscall counters, and owner-check paths; verified shell-script syntax and source whitespace/delimiter checks. The environment has no Cargo, rustc, rustfmt, or QEMU, so this D18 revision has not been compiled or booted here. Rust build and QEMU runtime validation are the next step on Fedora 45.

**Expected D18 QEMU evidence:** TheLevel fill/copy self-test passes; the Ring-3 graphics test returns one successful sync, three successful CopperList submissions (Fill+Present, overlapping Copy, Present), and two rejected submissions (malformed opcode and foreign owner); the GPU reports transfer and flush `OK_NODATA`; the QEMU window shows the process-submitted solid-color 320×240 surface; the process releases its staging buffer and exits with zero process-owned resources remaining. Aggregate expected syscall totals are `(20, 2, 2, 2, 2, 3, 2, 1)` and graphics totals are `(1, 3, 2)`.

**Next milestone after D18 validation:** D19 adds the initial PID-bound graphics-submit capability gate. The following D20 milestone generalizes the fixed scanout service into a kernel graphics-resource table with process-owned resource IDs/handles, explicit attach/detach/unref lifetime, per-resource dimensions, and completion-safe backing pins. Then add transferable capability delegation and asynchronous fence tracking before enabling multiple in-flight submissions or direct user backing attachment.

---

### 2026-11-25 — First visible GPU presentation confirmed; resource lifecycle and Ring-3 accounting advanced

**Runtime evidence supplied by the user:** the latest Fedora/QEMU serial log confirms successful timeout/reset recovery, malformed-response rejection, four repeated control-queue submissions, 320×240 resource creation, 75-page TheLevel backing attachment, scanout binding, transfer-to-host, resource flush, and CopperList `Present` completion. The user also confirmed that graphics are visible in the QEMU display. This is the first reported end-to-end visible AERA GPU presentation milestone.

**Regression diagnosed:** the same log ended with Ring-3 resource accounting reporting `remaining=1` and failing its expected-zero check. The remaining object is the persistent kernel-owned 320×240 scanout backing, which is intentionally pinned while the GPU resource remains attached. The old process test incorrectly compared the global TheLevel table against zero after graphics initialization. It did not establish a PID 11 or PID 12 leak.

**Source changes made for the next milestone:**
- Capture the global TheLevel active-resource baseline immediately before entering the Ring-3 test processes. The final process-cleanup check now requires the global resource count to return to that baseline, rather than requiring kernel-owned GPU resources to disappear. It still checks the exact syscall allocation/release/stale-handle totals.
- Add a second off-screen VirtIO-GPU resource (ID 2) while the primary visible scanout resource (ID 1) remains active.
- Exercise resource creation, TheLevel backing pinning and attachment, rejection of premature backing reclamation, `RESOURCE_DETACH_BACKING`, and `RESOURCE_UNREF`.
- Unpin and free the secondary TheLevel pages only after both detach and unref commands receive validated successful completions.
- Encode detach/unref bodies as the protocol-defined 8-byte resource-ID-plus-padding structures and add a wire-layout self-test.
- Synchronize the caller's local VirtIO transport snapshot after CopperList submission so the next command does not overwrite newer ring indices with stale state.
- Make `run-qemu.sh` create `OVMF_VARS.aera.fd` automatically from a standard Fedora OVMF variables template when the writable copy is absent; an existing user variables store is preserved.

**Verification boundary:** the user's QEMU log confirms the primary visible presentation and CopperList `Present`, but also confirms the old Ring-3 accounting assertion failed. The baseline correction and secondary-resource lifecycle test are new source changes and have not yet been compiled or run. This environment has no Cargo/rustc/rustfmt/QEMU toolchain, so no build or runtime success is claimed for these changes. The secondary lifecycle test deliberately retains its pinned backing on any uncertain command failure; a safe leak is preferred to premature DMA reclamation.

**Next milestone:** after this resource-lifecycle test passes on Fedora/QEMU, implement process-authorized Ring-3 graphics handles and CopperList submission with explicit capability checks. Do not expose physical addresses, GPU resource IDs, or MMIO registers to user processes.

---

### 2026-11-25 — VirtIO-GPU transfer/flush wire-layout correction and CopperList Present readiness

**Input:** the user's Fedora/QEMU serial log after the D14/D15 source implementation. The log confirms timeout/reset recovery, malformed-response rejection, repeated queue submissions, resource creation, backing attachment, and scanout binding. `TRANSFER_TO_HOST_2D` then returned response `0x1203` (`ERR_INVALID_RESOURCE_ID`), causing the transport to reset and command initialization to stop.

**Diagnosis:** the transfer and flush command bodies were encoded in the wrong field order. VirtIO-GPU `TRANSFER_TO_HOST_2D` places the rectangle first, then the 64-bit backing offset, then `resource_id` and padding. `RESOURCE_FLUSH` places the rectangle first, then `resource_id` and padding. The previous code put `resource_id` at the beginning of both bodies; the device therefore read resource ID zero from the transfer request, explaining the exact `0x1203` response. Resource creation, backing attachment, and `SET_SCANOUT` had already returned `OK_NODATA` in the supplied run.

**Source changes made:**
- Added dedicated transfer and flush request encoders that follow the VirtIO-GPU wire-structure field order exactly.
- Replaced both initial resource setup encodings and CopperList `Present` encodings with those shared helpers, preventing the two paths from drifting apart.
- Added a boot-time wire-layout self-test that checks the encoded rectangle, offset, resource ID, and padding at their protocol offsets before resource creation begins.
- Kept the existing one-resource, 320×240 TheLevel-backed path, persistent backing pin, synchronous transfer/flush fence, and explicit rejection of GPU `Fill`/`Copy` unchanged.

**Static/source checks:** source assertions confirm that every transfer and flush call site uses the shared encoders, the transfer body is 32 bytes, the flush body is 24 bytes, and the layout self-test checks the resource ID at the protocol-defined offsets. Delimiter-balance and whitespace checks pass. This environment has no Cargo/rustc/rustfmt/QEMU, so this revision has not been compiled or run here.

**Next runtime acceptance:** the user's next QEMU run must show `TRANSFER_TO_HOST_2D` and `RESOURCE_FLUSH` both returning `0x1100`, followed by the CopperList Present fence completion and visible 320×240 test pattern. Until then, graphics presentation remains source-implemented, not runtime-verified.

**Next milestone after first visible presentation:** implement GPU resource detach/unref and safe teardown, then generalize resource IDs/handles and process-authorized Ring-3 graphics submission. The current fixed kernel test resource must not be mistaken for a general graphics service.

---

### 2026-11-25 — VirtIO recovery, persistent resources, and CopperList Present implemented in source

**Input:** the source snapshot containing the runtime-verified single `GET_DISPLAY_INFO` transaction and the user's request to complete timeout/reset handling, malformed-response handling, DMA lifetime protection, repeated queue submissions, GPU resource creation/backing/transfer/flush, and then advance to the next milestone before another download.

**Source changes made:**
- Replaced the one-shot control submission with a serialized reusable control-queue path. It tracks 16-bit available/used indices, uses modulo queue slots, checks for stale indices before each submission, and reuses descriptor IDs 0/1 only after the matching used-ring completion.
- Retained queue, request, and response DMA pages for the transport lifetime. The driver does not return them to the PMM on a timeout, malformed completion, or uncertain device state.
- Added reset recovery that waits for device status zero, verifies PCI bus mastering is disabled, clears queue/request/response pages only after that proof, renegotiates VERSION_1, reprograms both queue address sets, and reactivates control queue 0. If reset or bus-master shutdown cannot be confirmed, the transport is quarantined and all DMA pages remain retained.
- Added completion validation for used descriptor ID, exact response length, and response type, plus boot-time negative tests for malformed IDs, lengths, and response types.
- Added a forced zero-poll-deadline request to exercise the published-request timeout/reset/reinitialization path, and an unknown-command request expected to produce `ERR_UNSPEC` (`0x1200`) to exercise rejection of a device error response and subsequent recovery.
- Added four repeated `GET_DISPLAY_INFO` submissions after recovery to exercise ring-index advancement, stale-completion checks, and safe serialized descriptor reuse.
- Added TheLevel device-backing pin counts and kernel-only pinned-page access. `free()` and `release_owner()` reject pinned resources; the TheLevel self-test verifies both rejections before unpinning and freeing its test resource.
- Added a 320×240 `B8G8R8A8_UNORM` VirtIO-GPU 2D resource, 75-page TheLevel backing attachment, scanout-0 binding, transfer-to-host, and resource flush for a deterministic color/checker pattern. The backing remains pinned while attached.
- Advanced the next milestone with an initial real CopperList backend that preflights complete batches and implements `Present` through VirtIO transfer/flush. `Fill` and `Copy` are explicitly rejected as not GPU-accelerated; process-aware graphics authorization and general resource handles are not yet implemented.
- Explicitly disable and verify GPU PCI bus mastering before DMA setup; require queue size at least two for the request/response descriptor chain.

**Static/source checks:** delimiter counts balance in both edited Rust files; scripted source assertions confirm the zero-deadline recovery path, reset-before-disable ordering, ring-slot modulo arithmetic, available-ring entry/index offsets, persistent DMA allocations, ERR_UNSPEC test, resource command set, and CopperList Present backend. Existing shell scripts pass `bash -n`.

**Verification boundary:** this environment has no Cargo, rustc, rustfmt, or QEMU executable. These changes have **not** been Rust-compiled or runtime-tested in this environment. The zero-poll test is a deterministic forced software deadline after publishing/notifying a valid command; it exercises reset/reinitialization but is not evidence of a physically hung device. The malformed-field checks are validator self-tests; the unknown-command path exercises a real device error response if QEMU returns the specified `ERR_UNSPEC`. GPU resource creation, attachment, transfer, flush, visible pixels, and CopperList submission are source-implemented but await the user's Fedora build and QEMU run. Current direct physical-address DMA assumes the tested QEMU configuration; a general IOMMU/DMA mapping layer remains unfinished.

---

### 2026-11-25 — VirtIO-GPU control-queue transaction implemented in source

**Input:** the uploaded `aera-source-reviewed.zip` source snapshot and the user's request to implement the next engineering step before producing another download.

**Source changes made:**
- Added explicit PCI bus-master enable/disable helpers that write only the PCI command word and verify the resulting bit.
- Extended the transport state with the VirtIO-GPU PCI function identity so bus mastering is enabled for the correct device only after DMA memory has been prepared.
- Selected and read back the driver queue size before programming queue addresses.
- Added page-backed request and response buffers for `VIRTIO_GPU_CMD_GET_DISPLAY_INFO` (`0x0100`) and its expected response (`0x1101`).
- Added a two-descriptor chain: a 24-byte request descriptor followed by a device-writable 408-byte display-info response descriptor.
- Published descriptor head 0 at `avail.ring[0]` (offset 4), then advanced `avail.idx` (offset 2) with ordering barriers. This preserves the distinction between the ring entry and the index field.
- Enabled PCI bus mastering only after queue memory, request/response pages, descriptor contents, and ring publication were prepared. Enabled control queue 0, set `DRIVER_OK`, notified the queue using the device-provided notify multiplier, and left cursor queue 1 disabled.
- Added bounded used-ring completion polling, descriptor-ID and response-length checks, response-type validation, scanout-field validation, and scanout dimension logging.
- Added reset-and-stop recovery. Request/response buffers are reclaimed after a timeout only when device reset is confirmed; if reset cannot be confirmed, DMA pages are deliberately retained to avoid reuse while the device may still access them.

**Static checks:** source-level checks confirm the queue publication offsets/order, two-descriptor chain, response size, queue-0-only activation, PCI command-word writes, and updated call site. Shell syntax checks pass for the existing build/run scripts.

**Verification boundary at the time of this source-edit entry:** this environment has no `cargo`, `rustc`, `rustfmt`, or QEMU executable. The edited Rust source had not yet been compiled or run in QEMU during that edit. The subsequent runtime result is recorded in the next activity-log entry.

---

### 2026-11-25 — First VirtIO-GPU control-queue transaction completed in QEMU

**Input:** user-supplied serial output from a fresh graphical QEMU run using the updated AERA ISO.

**Result: PASS — `VIRTIO_GPU_CMD_GET_DISPLAY_INFO` completed and its response was validated.**

The supplied runtime log reports:
```text
[VIRTIO] PCI bus mastering enabled after DMA preparation.
[VIRTIO] Control completion: used_idx=1 descriptor=0 length=408 response=0x1101
[VIRTIO] Scanout 0: 640x480 at (0, 0)
[VIRTIO] GET_DISPLAY_INFO complete: 1 enabled scanout(s), primary=640x480
[VIRTIO] PASS: Control-queue transaction and response validation verified.
[VIRTIO] Cursor queue remains disabled; no framebuffer resource created.
[VIRTIO] PASS: GET_DISPLAY_INFO control-queue transaction completed.
```

**What this establishes:**
- The device accepted the prepared control queue and the kernel enabled PCI bus mastering after DMA preparation.
- The control queue completed one request: used index `1`, returned descriptor ID `0`, and reported a 408-byte response.
- Response type `0x1101` matches `VIRTIO_GPU_RESP_OK_DISPLAY_INFO`.
- Scanout 0 was reported enabled at 640×480 with origin `(0, 0)`.
- The request/response path therefore works at runtime in the supplied QEMU configuration; this is the first demonstrated GPU command completion, not merely PCI discovery or queue setup.

**Still not demonstrated:** cursor-queue operation, GPU resource creation, backing attachment, transfer/flush, scanout binding, presentation, or visible AERA pixels. The run explicitly reports that no framebuffer resource was created and the cursor queue remains disabled. The black/empty display remains expected at this stage.

**Other runtime observations:** the rest of the supplied log reaches the cooperative scheduler test completion. The AHCI controller is still discovered but reports `No ready SATA ATA disk found`. Hardware interrupts remain disabled and scheduling remains cooperative.

**Verification boundary:** these are results from the user's supplied QEMU serial log, not a QEMU execution performed in this environment. The log proves this command path in the booted ISO and QEMU configuration; it does not prove physical-GPU compatibility, arbitrary-platform DMA safety, timeout/reset recovery, repeated queue submissions, or graphics presentation. No separate `cargo build` transcript for this exact ISO was supplied in this turn.

---

### 2026-11-25 — QEMU runtime baseline confirmed after release build

**Input:** user-supplied QEMU/serial boot log from 2026-11-24 16:19 UTC.

**Result: PASS — kernel boot and the reported runtime test sequence completed.**

The supplied log shows Limine 8.7.0 loading the AERA UEFI kernel, followed by successful initialization and test output for:
- GDT/TSS and exception IDT setup; HHDM and the Limine physical memory map.
- Physical frame allocator validation, including invalid release, double-free, reuse, and atomic batch-release checks.
- Kernel page protections, CR0.WP, NX, W^X, expected supervisor write/NX/non-present page faults, and 4 KiB unmapping.
- Independent address spaces, CR3 switching, isolation, destruction, and frame/page-table reclamation.
- TheLevel ownership/resource lifecycle and CopperList command validation tests.
- ELF validation, GPT EFI-partition discovery, process table lifecycle, and two Ring-3 processes completing syscall and cooperative round-robin tests.
- VirtIO-GPU `1af4:1050` discovery at `00:02.0`, capability-region mapping, `VIRTIO_F_VERSION_1` negotiation, control/cursor queue discovery, six DMA queue-page allocations, queue-address programming/readback, and common configuration inspection.

**VirtIO-GPU boundary:** the log explicitly reports that queue enable remains disabled and PCI bus mastering remains disabled. It contains no descriptor submission, queue notification, used-ring completion, `GET_DISPLAY_INFO` response, GPU resource creation, or visible presentation. The hardware command path therefore remains the next implementation milestone.

**Other observed limitation:** AHCI controller `8086:2922` is discovered at `00:1f.2`, but initialization reports `No ready SATA ATA disk found`. This does not invalidate the separate GPT/filesystem test results, which are reported elsewhere in the log.

**Scheduler boundary:** the log explicitly states that hardware interrupts remain disabled and scheduling is cooperative. This run does not demonstrate timer-driven preemption or SMP scheduling.

**Verification boundary:** these are results reported by the supplied QEMU log, not a fresh QEMU execution performed in this environment. The log is evidence of the exercised QEMU configuration only; it does not establish physical-hardware compatibility, general DMA safety, a working GPU command path, or a graphical desktop.

---

### 2026-11-25 — Fedora release build confirmed

**Build command**
```bash
cargo build --release --target x86_64-unknown-none
```

**Result: PASS — user-reported local Fedora build.**

The terminal output supplied on 2026-11-25 (Singapore time) ends with:
```text
warning: `aera-kernel` (bin "aera-kernel") generated 39 warnings
Finished `release` profile [optimized] target(s) in 0.04s
```

- The `aera-kernel` release target compiled successfully for `x86_64-unknown-none`.
- No Rust compilation errors were reported.
- The compiler reported 39 kernel warnings and one additional workspace-manifest warning about the unused `workspace.package.license` field.
- Warning categories include unused fields/methods, unnecessary `unsafe` blocks, an unnecessary `mut`, and a function-item-to-integer cast.
- At that earlier build revision, several warnings reflected the then-current integration boundary: VirtIO transport fields were not yet consumed by a command path; TheLevel device transitions and `DeviceBackend` were not yet called; CopperList still had unused API/error variants. These were not build failures. The later control-queue implementation and runtime result are recorded separately; resource integration remains unfinished.

**Verification boundary:** this confirms compilation only. It does not establish that the new binary has been booted in QEMU, that a virtqueue command completes, that DMA is safe on arbitrary hardware, or that a GPU frame is displayed. The successful release build is now the accepted source baseline for the next implementation stage.

---

### 2026-11-25 — Uploaded workspace intake and architecture audit

**Input and baseline**
- Reviewed the uploaded `aera.zip` workspace, including the Rust kernel, shared ABI crate, linker/build configuration, boot scripts, documentation, and existing Git metadata.
- The archive contains Git commit `9bdfac0` (`AERA baseline - pre-integration checkpoint`) on branch `main`.
- The uploaded archive also contains generated build output, an ISO root, a 4 MiB ISO, and generated disk/firmware images. These are not required to edit or compile the source and are excluded from the clean source deliverable.
- Preserved the existing source and experimental files. No existing Rust module was deleted or replaced during this review.

**Current implementation confirmed by source inspection**
- The kernel already contains TheLevel's fixed-capacity, page-backed resource manager and CopperList's bounded command-list core.
- At the time of this intake audit, the VirtIO-GPU transport and queue-memory setup described in the then-supplied QEMU log were runtime-confirmed, while the one-shot control-queue `GET_DISPLAY_INFO` transaction had only just been added to source.
- That earlier 2026-11-24 QEMU log predates the control-queue transaction and correctly reports queue enable and GPU PCI bus mastering disabled. The later successful transaction is recorded in the subsequent activity-log entry; no GPU resource or visible frame has been established.
- TheLevel does not yet have in-flight device pin/reference tracking. Physical page addresses are not yet proven to be universally valid DMA addresses.
- The PCI AHCI discovery path currently enables memory decoding and bus mastering as a side effect of discovery. This should be separated into an explicit device-start step before broadening DMA use.

**Verification boundary**
- The supplied AERA QEMU log (2026-11-24 16:19 UTC) reports successful boot, memory-protection and address-space tests, TheLevel and CopperList tests, process/syscall/cooperative-scheduler tests, VirtIO VERSION_1 negotiation, queue discovery, DMA-page allocation/zeroing, and queue-address readback. The same log reports that AHCI disk initialization failed because no ready SATA ATA disk was found. These are user-supplied runtime results, not a fresh execution performed during this intake.
- This execution environment does not currently provide `cargo`, `rustc`, `rustup`, `qemu-system-x86_64`, or `xorriso`. Consequently, no fresh Rust build, test run, ISO build, or QEMU boot could be performed during this review. No build success is claimed.

**Changes and checks completed in this review**
- Updated this README to match the implementation that is present in the uploaded source and the previously reported QEMU results.
- No Rust source code was changed in this intake pass. This avoids making uncompiled kernel changes without a Rust toolchain.
- `bash -n` passed for `scripts/mkiso.sh`, `scripts/mkimg.sh`, and `run-qemu.sh`.
- `git diff --check` passed for the README changes.
- Created and integrity-checked a clean source ZIP containing the workspace manifests, 33 Rust source files, build scripts, Limine binaries, documentation source, and experiments.
- The clean ZIP omits `.git` so that it can be extracted over the existing local repository without replacing the user's Git history. It also omits generated `target/` trees, `iso_root/`, ISO/disk/firmware images, and generated documentation outputs.

**Next engineering sequence**
1. Build this exact source on the Fedora development machine with `cargo build --release --target x86_64-unknown-none`.
2. Exercise timeout/reset and malformed-response recovery; confirm no DMA page is reused while device access is uncertain.
3. Repeat control-queue submissions and add descriptor free-list/ownership management.
4. Finish PCI BAR-size discovery and validate every VirtIO capability against the real BAR aperture.
5. Establish DMA addressability and teardown guarantees beyond the current QEMU configuration.
6. Add TheLevel in-flight pin/reference tracking before attaching TheLevel pages to device resources.
7. Implement VirtIO-GPU resource creation, backing attachment, transfer, flush, scanout, and visible presentation.
8. Connect CopperList to the hardware backend only after device command completion and resource lifetime rules are proven.

---

## Contents

1. [Project vision](#1-project-vision)
2. [What makes AERA different](#2-what-makes-aera-different)
3. [Engineering principles](#3-engineering-principles)
4. [System architecture](#4-system-architecture)
5. [Execution and privilege model](#5-execution-and-privilege-model)
6. [Memory architecture](#6-memory-architecture)
7. [Processes and scheduling](#7-processes-and-scheduling)
8. [System ABI and system calls](#8-system-abi-and-system-calls)
9. [TheLevel — shared resource ownership](#9-thelevel--shared-resource-ownership)
10. [CopperList — command sequencing](#10-copperlist--command-sequencing)
11. [GPU and accelerator architecture](#11-gpu-and-accelerator-architecture)
12. [Storage and filesystems](#12-storage-and-filesystems)
13. [Boot process](#13-boot-process)
14. [Build and run](#14-build-and-run)
15. [Repository map](#15-repository-map)
16. [Verification and test philosophy](#16-verification-and-test-philosophy)
17. [Current limitations](#17-current-limitations)
18. [Research direction](#18-research-direction)
19. [Documentation and future paper](#19-documentation-and-future-paper)
20. [License](#20-license)
21. [DONE — implemented and verified](#done--implemented-and-verified)
22. [TO BE DONE — engineering roadmap](#to-be-done--engineering-roadmap)

---

## 1. Project vision

AERA is being developed as a Rust-native operating system for exploring a different way to organize execution, memory, processes, and accelerator access.

The central idea is that CPU execution, process isolation, shared memory, and GPU command submission should not be unrelated subsystems connected by ad-hoc interfaces. They should be designed around explicit ownership, clear privilege boundaries, stable contracts, and measurable completion.

AERA's long-term direction combines five themes:

- **A structured execution model:** multiple logical trust and execution domains, with explicit transitions and enforceable permissions.
- **A purpose-built scheduler:** scheduling policy designed around AERA's process and execution model rather than inherited as an opaque subsystem.
- **Capability-oriented resource access:** processes should receive authority to use resources through controlled interfaces rather than being given unrestricted physical addresses.
- **TheLevel:** a shared-resource and memory-ownership layer intended to make CPU/GPU data exchange explicit and minimize unnecessary copying.
- **CopperList:** a compact, vendor-independent command-sequencing interface for batching work and requesting presentation or accelerator operations.

The initial implementation is an x86-64 kernel. The architectural interfaces should avoid unnecessary dependence on a single GPU vendor or a single graphics API.

AERA is experimental. The goals in this document are not claims that every planned feature is already implemented. The status sections distinguish tested mechanisms from work still in progress.

## 2. What makes AERA different

### 2.1 Execution is an architectural concern

AERA is intended to make execution domains, authority, and resource ownership explicit. The five-level model described below is a logical architecture; it must be implemented using the privilege mechanisms actually provided by the target CPU plus software-enforced domains.

### 2.2 The scheduler belongs to the system design

AERA's scheduler is being developed alongside process lifecycle and address-space ownership. The current implementation is cooperative round-robin scheduling. It is not timer-preemptive, and hardware interrupts remain disabled in the current boot configuration.

### 2.3 Memory is a managed resource, not just an address

TheLevel represents buffers as opaque, generation-checked handles. The kernel retains the physical-page ownership records. A user process should not need to know physical addresses in order to request a resource operation.

### 2.4 CPU/GPU sharing is a first-class design goal

TheLevel is intended to manage memory that can be used by CPU code and accelerator devices. Ownership transitions, device synchronization, reachability, and completion must be represented explicitly. The long-term objective is zero-copy-oriented sharing where the hardware and memory topology permit it—not a blanket promise that every device and every buffer can always be zero-copy.

### 2.5 Commands are separated from device implementation

CopperList describes operations through a vendor-neutral command interface. A backend is responsible for validating and executing those commands on a particular device. This separation allows AERA's application-facing model to remain stable while hardware backends evolve.

---

## 3. Engineering principles

### 3.1 Rust-first kernel

The kernel is written primarily in Rust and targets `x86_64-unknown-none`. It uses `no_std` and a bare-metal entry path. Architecture-specific assembly is appropriate where required for CPU state transitions, syscall entry, context switching, and other low-level mechanisms.

The objective is to keep the native kernel and its core interfaces Rust-based, without making a C/C++ graphics or operating-system stack a prerequisite for AERA's architecture.

### 3.2 Own the architecture; reuse established components judiciously

AERA should implement the mechanisms that define its security model and architecture: privilege transitions, process lifecycle, address-space ownership, syscall validation, resource authority, scheduling policy, and device ownership.

Established Rust libraries may be appropriate for well-defined formats, parsers, algorithms, and protocol details. A dependency must be evaluated for `no_std` compatibility, allocator assumptions, unsafe code, maintenance, licensing, target compatibility, and integration cost. Reuse is a technical decision, not an end in itself.

### 3.3 Explicit ownership and failure recovery

Resources must have identifiable owners and defined release paths. A device must not retain access to memory after the kernel has returned that memory to a process or the physical allocator. Failed transitions must leave the resource in a known state.

### 3.4 Verify behavior, not just compilation

A successful build is necessary but insufficient. Important mechanisms should have unit-style kernel tests, adversarial validation tests, and QEMU runtime verification where possible. Hardware claims must be limited to what has actually been exercised on a device or emulator.

### 3.5 Keep interfaces independent of hardware vendors

The application-facing resource and command interfaces should not encode Intel-, AMD-, NVIDIA-, or VirtIO-specific assumptions. Hardware-specific details belong behind backend interfaces.

### 3.6 Preserve working milestones

AERA is developed incrementally. Changes should be small enough to diagnose, tested against existing milestones, and should not silently replace a working subsystem with an unverified rewrite.

---

## 4. System architecture

AERA is organized around a small privileged kernel foundation and a set of explicit subsystem contracts.

```text
                 AERA APPLICATIONS (Ring 3)
                           │
                    AERA system ABI
                           │
             ┌─────────────┴─────────────┐
             │                           │
       Process / IPC                CopperList
       and scheduler                command lists
             │                           │
             └─────────────┬─────────────┘
                           │
                    TheLevel resources
                 handles / ownership / pages
                           │
                Native device-backend layer
                           │
                 VirtIO-GPU (initial target)
                           │
                       GPU device
```

This diagram describes the intended relationship between the components. The VirtIO-GPU path has runtime evidence for MMIO setup, feature negotiation, queue preparation, and one completed `GET_DISPLAY_INFO` transaction. The current source now adds serialized recovery, TheLevel-pinned backing, 2D resource commands, and an initial CopperList Present backend; these additions still require a fresh QEMU run and visible-pixel verification.

### 4.1 Kernel responsibilities

The kernel is responsible for:

- CPU initialization and privileged execution.
- Physical and virtual memory management.
- Address spaces and user/kernel isolation.
- Process lifecycle and scheduling.
- System-call entry and validation.
- Resource ownership and capability enforcement.
- Interrupt and exception handling.
- Device discovery and trusted hardware access.
- Enforcement of the ABI and resource contracts.

### 4.2 Services and user space

The longer-term design is to move functionality that does not require permanent kernel privilege into isolated services or user processes. Device services, filesystem services, user-facing tools, and application runtimes should use narrow kernel interfaces rather than expand the trusted kernel without a clear need.

### 4.3 Hardware independence

The first GPU backend is VirtIO-GPU because it provides a practical, inspectable device for QEMU development. It is a bring-up target, not the definition of AERA's graphics architecture. TheLevel and CopperList should remain usable with future hardware backends.

---

## 5. Execution and privilege model

AERA's architectural direction includes five **logical** execution levels. This must be understood precisely on x86-64: the architecture defines four hardware privilege levels, commonly called CPL 0 through CPL 3. There is no hardware CPL 4.

AERA's fifth logical level therefore has to be represented by a software-enforced domain, capability policy, isolation boundary, or another explicit mechanism. It must not be described as a fifth hardware ring.

| AERA logical level | Intended responsibility | Implementation status |
|---|---|---|
| Level 0 | Kernel core and direct privileged hardware control | Kernel executes at x86 CPL 0 |
| Level 1 | Highly trusted system services | Architectural target; not a separate hardware CPL |
| Level 2 | Intermediate system services and controlled facilities | Architectural target; enforcement incomplete |
| Level 3 | Applications and ordinary user processes | x86 Ring 3 execution is implemented and tested |
| Level 4 | Additional restricted or isolated software domain | Design target; must be software-enforced |

The table is a design map, not a claim that five independently enforced levels are already operational.

### 5.1 Ring-3 execution

AERA has executed user code at CPL 3. The current path uses a dedicated kernel stack configured through the TSS and a software interrupt syscall entry (`int 0x80`). User memory is validated before kernel code accesses it.

### 5.2 Security boundary objectives

The intended security model includes:

- Separate user address spaces.
- A protected shared kernel mapping.
- Validated syscall arguments and user pointers.
- Opaque resource handles rather than user-visible physical addresses.
- Process ownership checks on resources.
- Explicit rights and capability validation as that subsystem is implemented.
- Safe cleanup when a process exits or a resource is released.

---

## 6. Memory architecture

Memory management is one of AERA's foundational subsystems.

### 6.1 Physical memory manager

The physical memory manager consumes the Limine memory map and constructs ranges of allocatable physical frames. It provides frame allocation and release, including batch release with validation before allocator state is changed.

The current allocator is a single-core design. Its comments and call sites assume interrupts are disabled; it is not an SMP-safe allocator.

### 6.2 Higher-half direct map

The HHDM module records the direct-map offset supplied by Limine and translates physical addresses into their corresponding direct-map virtual addresses. Translation alone does not prove that an arbitrary physical region is mapped or suitable for a particular kind of access; callers remain responsible for validating the region.

### 6.3 Virtual memory and address spaces

AERA has tested:

- Independent address spaces.
- CR3 activation and restoration.
- Different mappings at the same virtual address in different spaces.
- User and kernel mapping separation.
- Address-space destruction.
- Reclamation of page-table and mapped data frames.
- Rejection of destruction while an address space is active.
- Rejection of repeated destruction.

Page-table inspection supports the current four-level x86-64 page-table walk and recognizes 1 GiB, 2 MiB, and 4 KiB mappings. The current `paging` inspection interface is read-only; it is not yet a general-purpose MMIO mapping API.

### 6.4 Protection policy

AERA's memory work includes NX and write-protection configuration, user/kernel permission checks, and W^X validation in executable loading. W^X means that a mapping should not be writable and executable at the same time. The policy must be preserved across future loaders, mappings, and device interfaces.

### 6.5 Device memory is not ordinary RAM

A PCI BAR is a physical device resource, not an ordinary RAM allocation. A safe driver must validate BAR type, assignment, size, capability bounds, addressability, and mapping attributes before dereferencing it. A physical-to-virtual HHDM conversion must not be used as a substitute for a deliberate MMIO mapping policy.

---

## 7. Processes and scheduling

### 7.1 Process model

AERA has a fixed-capacity process-control-block store. The current implementation has eight PCB slots and tests that all slots can be filled, that an additional process is rejected, and that a released slot can be reused with a new PID.

Processes have independent address spaces and kernel stacks. Lifecycle tests cover creation, validation, blocking/termination states, cleanup, address-space destruction, and PCB reaping.

### 7.2 ELF process loading

The current ELF64 path validates executable headers and load segments, rejects malformed or truncated inputs, and enforces W^X-related constraints. QEMU output has confirmed loading an ELF image with two `PT_LOAD` segments, an entry point at `0x400000`, and a user stack.

This is an early executable-loading path. It should not be mistaken for a complete dynamic linker, full POSIX process environment, or mature application runtime.

### 7.3 Scheduler

The current scheduler is **cooperative round-robin**. Processes yield explicitly; the scheduler selects another Ready process. A test covers the case where a process yields with no other Ready process and execution continues safely.

The scheduler is not preemptive. Hardware interrupts remain disabled in the current boot configuration, and no timer-driven preemption is claimed. Interrupt routing, timer support, interrupt-safe synchronization, and preemption are future work.

### 7.4 Single-core assumptions

The memory allocator, TheLevel resource manager, and current scheduling path are developed around a single-core, interrupts-disabled model. QEMU may be configured with multiple virtual CPUs, but that does not mean AERA has implemented SMP. Before enabling concurrent execution, shared state, ownership transitions, queues, and allocators require appropriate synchronization and per-CPU design.

---

## 8. System ABI and system calls

The workspace contains a shared `abi` crate intended to define the contract between kernel and user programs.

The ABI includes definitions for versioning and identity, syscall identifiers, error values, argument/result structures, and preliminary IPC and capability-related types.

### 8.1 Current syscall path

The current x86-64 syscall path uses `int 0x80`. The syscall number and arguments follow the AERA ABI register convention implemented in the kernel. The shared ABI defines the argument and result structures; syscall numbers already in use must remain stable.

Verified behaviors include:

- Serial write from Ring 3.
- Unknown syscall rejection with `ENOSYS` (`-38`).
- Invalid file descriptor rejection with `EBADF` (`-9`).
- Invalid user pointer rejection with `EFAULT` (`-14`).
- Process exit and cleanup.
- TheLevel allocation and release syscalls.

The current observed syscall numbers include `7` for write, `9` for TheLevel buffer allocation, and `10` for TheLevel buffer release. These are existing ABI facts and must not be renumbered casually.

### 8.2 Defined does not mean implemented

The ABI may define identifiers or types for IPC, telemetry, process creation, accelerator synchronization, or command submission before the corresponding kernel dispatch path is complete. Documentation and callers must distinguish a declared ABI element from a fully implemented and tested syscall.

### 8.3 ABI stability

Every new syscall should have:

- A documented number and argument layout.
- Explicit ownership and permission checks.
- Defined error behavior.
- User-memory validation.
- Tests for success, invalid input, unauthorized access, and resource cleanup.

---

## 9. TheLevel — shared resource ownership

**TheLevel is AERA's resource and memory-ownership layer for buffers that may be used by CPU code and hardware devices.** It is designed to keep resource identity separate from physical and virtual addresses.

### 9.1 Current implementation

The current kernel implementation is fixed-capacity and `no_std`, with no heap allocation in the resource manager:

- Up to 128 resource slots.
- Up to 256 pages per resource.
- 4 KiB pages.
- A maximum buffer size of 1 MiB per resource.
- Page-backed resources may be physically non-contiguous.
- Opaque handles encode a slot and generation.
- Resources record their owning process, length, page chain, and state.

The resource states currently include:

- `CpuOwned`
- `PreparingDevice`
- `DeviceOwned`
- `ReturningCpu`

The manager validates owner identity, bounds, stale handles, page chains, and lifecycle operations. Tests have verified allocation, page-backed resource lifecycle, ownership checks, stale-handle rejection, and process-exit cleanup.

### 9.2 Device backend contract

The `DeviceBackend` interface defines synchronization hooks for:

- Preparing physical pages for device access.
- Waiting for device completion.
- Synchronizing pages back for CPU access.

The page list supplied to the backend contains physical page bases, not automatically valid DMA addresses. A real backend must establish device reachability, address translation or mapping, alignment, address-width constraints, and any cache-coherency requirements before programming hardware.

### 9.3 Safety requirements still to implement

Before asynchronous GPU use is enabled, TheLevel needs a completion-safe lifetime model. In particular:

- A resource must remain pinned while a device can access it.
- Freeing or reassigning a page must be impossible while a device operation is outstanding.
- Device completion and timeout/error paths must be explicit.
- Failed submission must roll back ownership safely.
- Process exit must not free pages still referenced by hardware.
- Device reset and queue teardown must release outstanding references safely.

The manager now has persistent device-backing pins that block `free()` and owner cleanup, with a kernel self-test for those rejections. These pins do not yet provide a general asynchronous in-flight reference/fence model or DMA address translation.

### 9.4 Intended role

Applications should hold TheLevel handles. The kernel and trusted device backend resolve those handles to physical pages and validated device mappings. User processes should not receive unrestricted physical addresses or direct control over arbitrary device registers.

---

## 10. CopperList — command sequencing

**CopperList is AERA's vendor-independent command-list interface.** It describes work in a bounded batch and delegates execution to a backend.

### 10.1 Current command model

The current implementation has a fixed capacity of 64 commands and includes:

- `Nop` — internal unused-slot value.
- `Fill` — fill a byte range in a destination buffer with a 32-bit value.
- `Copy` — copy a byte range between buffers.
- `Present` — request presentation of a source buffer with width, height, and pitch.

The core validates command capacity, non-zero ranges, arithmetic overflow, dimensions, and minimum 32-bit pixel pitch. Buffer references are opaque handles rather than raw addresses.

### 10.2 Backend contract

A backend receives a command slice as one batch and returns a fence. A separate wait operation observes completion. The test backend verifies batching and fence completion. The current source also includes an initial VirtIO backend for `Present` on one fixed, pinned TheLevel resource; it returns a synchronous fence after transfer/flush. That backend is not yet process-authorized or generalized to arbitrary resources.

### 10.3 Hardware execution strategy

The current source implements the first VirtIO-GPU 2D resource path: resource creation, TheLevel backing attachment, scanout binding, transfer-to-host, flush, and a CopperList `Present` adapter. This path awaits a fresh Fedora build and QEMU runtime validation. `Fill` and `Copy` are explicitly rejected by the initial GPU backend and are not described as GPU-accelerated.

### 10.4 Validation boundary

A hardware backend must validate that each handle belongs to the submitting process, that the resource is in an appropriate ownership state, and that every offset and length fits the actual resource. CopperList's structural validation alone does not authorize access to arbitrary resources.

---

## 11. GPU and accelerator architecture

The accelerator architecture is one of AERA's principal long-term goals. The latest supplied QEMU run confirms a completed `GET_DISPLAY_INFO` control-queue transaction and a 640×480 scanout report. The current source adds queue recovery/reuse, a TheLevel-backed 2D resource path, and an initial CopperList `Present` backend, but these additions have not yet been compiled or run in QEMU. No visible frame has yet been demonstrated, so this is not a completed graphics subsystem.

### 11.1 Initial backend: modern VirtIO-GPU

QEMU is configured to expose a modern VirtIO-GPU PCI function. AERA has successfully enumerated:

- Vendor/device ID: `1af4:1050`.
- A PCI function whose BDF varies with the QEMU machine/device layout (observed at `00:02.0` and `00:03.0` in different runs).
- A 64-bit MMIO BAR4.
- VirtIO common configuration, notify, ISR, and device configuration capabilities.

The current QEMU run reported BAR4 base `0xC000000000`, with these capability regions:

| Region | BAR | Offset | Reported length | Additional data |
|---|---:|---:|---:|---|
| Common configuration | 4 | `0x0000` | `0x1000` | — |
| ISR | 4 | `0x1000` | `0x1000` | — |
| Device configuration | 4 | `0x2000` | `0x1000` | — |
| Notify | 4 | `0x3000` | `0x1000` | multiplier `0x4` |

These values are observations from the current QEMU configuration, not hard-coded platform constants. PCI addresses and BAR assignments can change with machine configuration and firmware.

The capability parser correctly treats VirtIO PCI capability types 1–4 as BAR-backed regions and does not incorrectly interpret type 5 (`PCI_CFG`) as a BAR-backed MMIO region.

### 11.2 Current transport and queue-memory milestone

The latest successful QEMU output and the uploaded source show that AERA can:

- Find the VirtIO-GPU PCI function and traverse its conventional PCI capability list.
- Decode the 64-bit BAR base and discover common, notify, ISR, and device configuration regions.
- Map those regions through `vm::map_mmio_range`, which installs supervisor-only, non-executable UC mappings.
- Access registers with volatile operations and explicit compiler/CPU ordering fences.
- Reset the device and verify the reset status.
- Negotiate `VIRTIO_F_VERSION_1` and verify `FEATURES_OK`.
- Discover the control and cursor queue sizes and notification offsets.
- Allocate and zero six page-backed queue-memory pages, program the queue descriptor/available/used physical addresses, and verify register readback.

The earlier QEMU baseline predates the control-queue transaction and correctly reported queue enable clear and GPU PCI bus mastering disabled. The subsequent supplied QEMU run reports that PCI bus mastering was enabled after DMA preparation, control queue 0 completed `GET_DISPLAY_INFO` (`used_idx=1`, descriptor 0, length 408, response `0x1101`), and scanout 0 reported 640×480. Cursor queue 1 remains disabled; no GPU resource has been created and no pixels have been presented.

The current mapping path does not replace the need for PCI BAR-size discovery. Capability offsets and lengths must be checked against the actual BAR aperture before the driver is considered hardened.

### 11.3 Required driver stages

The remaining bring-up sequence is:

1. Determine and validate the actual size and type of BAR4.
2. Validate each capability's `offset + length` and required register layout against that BAR size.
3. Retain the existing UC MMIO mapping and volatile-access path, and harden its alias/rollback behavior.
4. Add descriptor free-list/ownership management for repeated and concurrent submissions.
5. Preserve a build record for the exact source revision and ISO used in the successful QEMU transaction test.
6. Harden timeout, reset, and queue teardown/reinitialization, including failure injection.
7. Establish device-visible DMA addressability and safe DMA mappings beyond the current QEMU configuration.
8. Add TheLevel pin/reference tracking before device resources can reference TheLevel pages.
9. Implement VirtIO-GPU 2D resource creation, backing attachment, transfer, flush, scanout, and presentation.
10. Connect CopperList batches and fences to the real backend.
11. Expose restricted, process-authorized graphics operations to Ring-3 applications.

### 11.4 DMA and zero-copy constraints

A physical page address is not automatically a valid DMA address. The driver must account for the device's address width, any IOMMU or translation requirements, physical-memory reachability, alignment, and cache-coherency rules. TheLevel's page lists are physical page bases; the backend is responsible for making them device-accessible.

The design aims to avoid unnecessary copies by sharing suitable backing pages between CPU and device. Whether a particular allocation can be used directly depends on the device and platform. AERA will report and enforce those constraints rather than promise universal zero-copy behavior.

### 11.5 Vendor-independent future

VirtIO-GPU is the first backend. The long-term architecture should permit additional GPU backends without changing the TheLevel ownership model or CopperList's public command model. Backend-specific acceleration capabilities should be discovered and represented explicitly.

---

## 12. Storage and filesystems

AERA has been developing storage abstractions and filesystem readers independently of the current GPU work.

### 12.1 Verified filesystem work

Recent QEMU logs have demonstrated:

- GPT partition discovery, including an EFI partition range.
- Native UDF 1.02 mount and file-content verification.
- Nested directory metadata and root directory enumeration.
- FAT32 mount and file reading.
- FAT32 short and long filename handling.
- Directory listing that returns long filenames.

These results verify filesystem parsing and read paths exercised by the tests. They do not by themselves prove that every physical storage controller and disk path is operational.

### 12.2 AHCI status

AERA detects the QEMU AHCI controller (`8086:2922`) and reads its BAR5 assignment. The repository's current `run-qemu.sh` attaches OVMF firmware and the boot ISO, but does not attach a separate SATA disk image or pass through a host SSD. Therefore, in that launcher configuration, finding the chipset AHCI controller but no ready SATA device is expected; it is not evidence that AERA failed to detect the host SSD. A host SSD is not automatically exposed inside the guest. To test AHCI, QEMU must be given a virtual disk explicitly attached to its SATA/AHCI controller, or the physical device must be deliberately passed through (which is a separate host-storage and safety decision).

The latest boot reports:

```text
[AHCI] ERROR: Controller found but disk initialization failed:
No ready SATA ATA disk found
```

Therefore AHCI controller discovery is working, but a ready SATA ATA disk has not yet been initialized in the current test configuration. This remains an open hardware/storage task.

### 12.3 Storage roadmap

The storage roadmap includes a robust block-device contract, reliable AHCI initialization, NVMe support, partition handling, filesystem integration, file handles, and user-space file services. Hardware drivers and filesystem parsing should remain separate layers.

---

## 13. Boot process

The current development boot path is:

```text
QEMU / physical x86-64 platform
              │
             UEFI
              │
       OVMF (QEMU firmware)
              │
          Limine bootloader
              │
       AERA x86-64 kernel ELF
              │
     CPU tables and exception setup
              │
       Limine memory responses
              │
        HHDM and PMM setup
              │
       Virtual-memory inspection
              │
      Kernel subsystem initialization
              │
     Tests / process execution path
```

Limine supplies boot-time information such as the memory map and HHDM response. AERA initializes its kernel structures and subsystems after entry. QEMU serial output is used for deterministic diagnostics and test results. The user has now confirmed visible output from the initial 320×240 VirtIO-GPU test resource through CopperList `Present`. A complete display service, compositor, input integration, and process-authorized graphics API are still future work.

---

## 14. Build and run

### 14.1 Development environment

The current development environment is Fedora 45 on x86-64, with Rust, QEMU, OVMF, and the ISO creation tools.

Required components include:

- Rust toolchain and Cargo.
- `x86_64-unknown-none` Rust target.
- Limine bootloader files used by the ISO script.
- QEMU x86-64 system emulator.
- OVMF UEFI firmware.
- `xorriso` and the other tools checked by `scripts/mkiso.sh`.

Install the target if it is not already installed:

```bash
rustup target add x86_64-unknown-none
```

### 14.2 Build the kernel

From the repository root:

```bash
cargo build --release --target x86_64-unknown-none
```

### 14.3 Build the UEFI ISO

```bash
bash scripts/mkiso.sh
```

The ISO script rebuilds the kernel and reconstructs the generated ISO root and `aera-os.iso`. Treat those as generated build outputs; inspect the script before modifying its cleanup behavior, and do not place irreplaceable user data in generated directories.

### 14.4 Run QEMU

```bash
./run-qemu.sh
```

The current run script uses Q35, OVMF, the AERA ISO, serial output, a GTK display, and a VirtIO-GPU PCI device. It creates a writable `OVMF_VARS.aera.fd` from a standard Fedora OVMF variables template when one is not already present; existing user variables are preserved. OVMF firmware paths may need adjustment on distributions with a different package layout.

### 14.5 Build and runtime expectations

A successful build establishes that the kernel compiles for the target. A successful QEMU boot establishes only the behaviors exercised by that boot. Consult the DONE and TO BE DONE lists at the end of this document for the current verified boundary.

---

## 15. Repository map

The current source tree includes the following principal areas:

```text
.
├── Cargo.toml                 # Workspace definition
├── Cargo.lock
├── abi/                       # Shared kernel/user ABI crate
├── kernel/
│   └── src/
│       ├── address_space.rs   # Address-space lifecycle and mappings
│       ├── ahci.rs            # AHCI controller work
│       ├── block.rs           # Block-device abstractions
│       ├── copperlist.rs      # Vendor-neutral command lists
│       ├── elf.rs             # ELF64 validation/loading
│       ├── fat32.rs           # FAT32 support
│       ├── fat32_lfn.rs       # FAT long filenames
│       ├── framebuffer.rs     # Framebuffer metadata/access foundation
│       ├── gdt.rs             # GDT and TSS
│       ├── gpt.rs             # GPT parsing
│       ├── hhdm.rs            # Limine HHDM translation
│       ├── idt.rs             # Exception/interrupt descriptor setup
│       ├── iso9660.rs         # ISO9660 support
│       ├── main.rs            # Kernel initialization and tests
│       ├── memory.rs          # Physical frame allocator
│       ├── paging.rs          # Page-table inspection
│       ├── pci.rs             # PCI enumeration and VirtIO capability parsing
│       ├── process.rs         # Process table and lifecycle
│       ├── scheduler.rs       # Cooperative scheduling
│       ├── syscall.rs         # System-call dispatch and validation
│       ├── thelevel.rs        # TheLevel buffer API
│       ├── thelevel_resources.rs # Page-backed resource manager
│       ├── udf.rs             # UDF filesystem support
│       ├── usermode.rs        # Ring-3 entry and execution
│       ├── vfs.rs             # Virtual filesystem layer
│       └── vm.rs              # Virtual-memory mechanisms
├── scripts/
│   └── mkiso.sh               # UEFI ISO build script
├── run-qemu.sh                # QEMU launch configuration
└── README.md                  # This document
```

The tree is a guide to the current modules, not a promise that every file is a complete production subsystem. The implementation status is described below.

---

## 16. Verification and test philosophy

AERA uses runtime diagnostics and explicit pass/fail tests to verify foundational mechanisms. The latest supplied QEMU output for this source snapshot is
`qemu-20261125-221110.log` (D23-L). It confirms the current regression groups;
the earlier dated records above preserve the sequence in which the foundation
was established:

### 16.1 Address spaces

- CR3 activation and private reads in two spaces.
- Independent mappings at the same virtual address.
- Restoration of the kernel root after switches.
- Rejection of active-space destruction.
- Address-space destruction and frame reuse.
- Reclamation of mapped and retained-unmapped frames.
- Rejection of repeated destruction.

### 16.2 TheLevel and CopperList

- TheLevel buffer ownership transitions and failure recovery.
- CopperList command validation, capacity, batching, and completion using its test backend.
- Page-backed resource lifecycle, ownership, bounds, and stale-handle checks.
- Ring-3 allocation/release, stale-handle rejection, and process-exit cleanup.

### 16.3 Executables, processes, and syscalls

- ELF header, truncation, and W^X validation.
- Loading of an ELF64 image with two loadable segments.
- Process table capacity and rejection of an excess process.
- Blocked/terminated state handling and repeated-cleanup rejection.
- PCB slot reuse with a new PID.
- Address-space destruction and PCB reaping.
- Ring-3 write success.
- Unknown syscall, invalid descriptor, and invalid user-pointer rejection.
- Cooperative yield behavior, including no-ready-peer handling.

### 16.4 Filesystems and device discovery

- GPT EFI partition discovery.
- UDF 1.02 mount and file/directory verification.
- FAT32 mount, short/long filename reading, and directory listing.
- AHCI PCI controller discovery.
- VirtIO-GPU PCI function discovery and capability parsing.

### 16.5 Test interpretation

The test backend for CopperList is not a GPU. PCI capability discovery is not a functioning GPU driver. AHCI controller discovery is not successful disk initialization. A filesystem test against an image is not proof that the corresponding physical controller works. A cooperative scheduler test is not proof of preemption or SMP.

AERA's documentation uses these distinctions deliberately so that progress is measurable and engineering claims remain reproducible.

---

## 17. Current limitations (status as of 2026-11-25 D23-L)

AERA remains an experimental, single-vCPU kernel. The following are the
current verified boundaries; older statements in the chronological activity
log describe the state at their recorded date and are not current status:

- **SMP is not implemented.** QEMU remains `-smp 1`. CPU-local slots and
  per-CPU stacks are reservations/foundations; only the BSP is online. AP
  startup, IPI delivery, remote TLB shootdown, per-CPU run queues and
  SMP-safe device/resource synchronization remain future work.
- **Interrupt-driven scheduling is implemented for the tested single CPU.**
  PIC/PIT fallback and xAPIC/IOAPIC PIT routing have runtime evidence. Ring-3
  timer preemption, timed sleep/wakeup and idle wakeup pass. Managed CPL0
  kernel-thread timer preemption, blocking, mutexes, semaphores, condition
  variables and join have runtime evidence. This is not an SMP scheduler.
- **Synchronization remains single-CPU scoped.** D22 primitives and kernel
  synchronization objects have QEMU self-tests, but this does not establish
  multiprocessor correctness or priority inheritance.
- **Privilege model:** x86 hardware execution uses CPL0 and CPL3. AERA's
  logical outer Ring-4/The Husk is a software containment domain, not an x86
  hardware privilege ring; full Wasm/bytecode or nested-virtualization
  containment and mandatory Ring-3 capability proxies remain future work.
- **Capabilities:** the registry rights/owner/revocation/slot-reuse contract
  passes. Least-privilege grant policy and a Ring-3 attempt after deliberate
  `GRAPHICS_SUBMIT` revocation are not yet demonstrated.
- **GPU:** VirtIO-GPU transport, queue recovery, malformed-response rejection,
  repeated submissions, TheLevel-backed resources, transfer/flush, CopperList
  presentation, surface lifecycle and backing reclamation pass in the tested
  QEMU configuration. Limits include one scanout, fixed 32-bit BGRA, a
  fixed-capacity surface table, synchronous control queue, and bounded DMA
  request size. Direct Ring-3 use of the new surface-creation/destruction
  syscalls is not established by the retained D20 run. No IOMMU isolation,
  physical-GPU certification, compositor, multi-monitor stack or 3D renderer
  is claimed.
- **Storage:** GPT and filesystem readers have been exercised. One earlier
  SATA-image run initialized an AHCI disk and found GPT partitions; a later
  launcher without a SATA image found the controller but no ready ATA disk.
  The early UDF `hello.txt` content assertion mismatch remains explicitly
  recorded until a later successful content-verification log is retained.
- **User environment:** no complete service manager, POSIX environment,
  networking stack, USB stack, power-management implementation or desktop
  compositor is claimed.
- **Hardware scope:** QEMU evidence does not certify arbitrary physical
  platforms, DMA isolation, IOMMU behavior or all device implementations.

## 18. Research direction

AERA is intended to be a platform for exploring the relationship between execution, memory ownership, and accelerator access.

### 18.1 Logical privilege domains

The five-level model is an architectural question: how should a kernel express multiple degrees of trust and authority when the CPU's hardware privilege levels are fewer than the desired logical domains? The implementation must make the mapping from logical levels to hardware and software enforcement explicit and auditable.

### 18.2 Scheduler design

The scheduler should be evaluated in the context of AERA's process model, IPC, resource waits, and device completion. The present cooperative scheduler is a verified starting point, not the final scheduling design.

### 18.3 Shared CPU/GPU resources

TheLevel aims to make resource ownership and device reachability visible to the kernel and applications. A future implementation should be able to express whether a resource is CPU-owned, device-owned, in transition, pinned for an outstanding operation, or ready for reuse.

### 18.4 Command sequencing

CopperList is intended to provide a small, bounded, inspectable command layer. It should make command validation, batching, resource references, and completion explicit while allowing different device backends to implement the operations.

### 18.5 Measurable systems engineering

The project should record not only whether an operation succeeds, but also its ownership transitions, failure modes, latency, synchronization cost, and copy behavior. This is especially important when evaluating claims about shared memory and accelerator performance.

---

## 19. Documentation and future paper

This README is the living technical record for the current engineering phase. Its structure is intentionally suitable for later migration into a formal LaTeX paper.

The future paper should separate:

1. Motivation and research questions.
2. AERA's logical execution and authority model.
3. Kernel architecture and implementation environment.
4. Address spaces, process lifecycle, and scheduler design.
5. TheLevel resource model and ownership transitions.
6. CopperList command model and backend architecture.
7. VirtIO-GPU implementation and hardware methodology.
8. Verification strategy and reproducible test results.
9. Performance measurements and comparisons, once available.
10. Limitations, threat model, and future work.

Claims in the paper must be supported by implementation details, test artifacts, or measured results. Planned features must remain clearly identified as planned. The README should be updated as milestones are verified so that it remains a trustworthy engineering record rather than promotional material.

---

## 20. License

The Cargo workspace declares `MIT OR Apache-2.0`. Confirm that source files and any future third-party components retain compatible licensing and attribution before redistribution.

---

# DONE — implemented and verified

This list records work that has implementation and verification evidence at the current checkpoint. “Verified” refers to the tests and QEMU output described in this README; it does not imply production readiness on all physical machines.

## D1. Bare-metal boot and CPU foundation

**Status: implemented and boot-tested.**

- AERA builds for `x86_64-unknown-none` as a Rust bare-metal kernel.
- UEFI boot through Limine and OVMF/QEMU works.
- Kernel initialization reaches the AERA test sequence.
- GDT and TSS are initialized.
- Dedicated Ring-0 stack support is present for syscall entry.
- IDT exception handling is installed, and exception paths are exercised by the kernel's tests.
- Serial diagnostics provide a reproducible record of boot and test results.

**Notes:** hardware interrupts are still disabled in the current configuration. Exception handling must not be confused with a fully enabled interrupt-controller and timer subsystem.

## D2. Physical memory and HHDM foundation

**Status: implemented and runtime-tested.**

- Limine memory-map discovery.
- Conservative usable-frame range construction.
- Physical frame allocation and release.
- Batch release validation before commit.
- Frame reuse and invalid/double-release rejection tests.
- Limine HHDM response handling and physical-to-virtual translation.

**Notes:** the allocator is currently single-core and unsynchronized. HHDM translation is only valid for physical regions actually covered by the direct map.

## D3. Address spaces and CR3 switching

**Status: implemented and runtime-tested.**

- Independent process address spaces.
- CR3 activation and restoration.
- Independent mappings at identical virtual addresses.
- User/kernel mapping separation.
- Address-space destruction and page-table reclamation.
- Rejection of active-space destruction and repeated destruction.
- Reuse of released root and data frames.

**Notes:** future DMA and MMIO work must integrate with the existing paging architecture without weakening address-space isolation or assuming that every physical region is already mapped.

## D4. Ring-3 execution and syscall validation

**Status: implemented and runtime-tested.**

- User code executes at x86 CPL 3.
- TSS.RSP0 supplies the dedicated kernel entry stack.
- The `int 0x80` syscall path enters the kernel and returns to user mode.
- User pointers and descriptors are validated.
- Write, unknown syscall, invalid descriptor, and invalid pointer behaviors are tested.

**Notes:** this verifies the current syscall path, not a complete POSIX ABI or complete application runtime.

## D5. Process lifecycle and cooperative scheduler

**Status: implemented and runtime-tested.**

- Fixed-capacity process table with eight PCB slots.
- PID allocation and reuse with a new identifier.
- Independent address spaces and kernel stacks for test processes.
- Process creation, state validation, termination, cleanup, and reaping.
- Rejection of a ninth process when all slots are occupied.
- Cooperative round-robin scheduling.
- Yield behavior when no other process is Ready.
- Stress tests for address-space destruction and PCB cleanup.

**Notes:** the scheduler is cooperative, not preemptive. Timer scheduling, interrupt-driven preemption, and SMP are not complete.

## D6. ELF64 validation and process image loading

**Status: implemented and runtime-tested at the current foundation level.**

- ELF64 header validation.
- Truncation and malformed-input rejection.
- Load-segment validation.
- W^X-related permission checks.
- QEMU loading of a test image with two `PT_LOAD` segments.
- User entry point and stack setup for the test process.

**Notes:** dynamic linking, shared libraries, relocations beyond the current loader scope, and a complete executable environment remain future work.

## D7. Shared ABI and TheLevel syscalls

**Status: implemented and runtime-tested for the current operations.**

- Shared `abi` crate.
- Stable ABI identifiers and syscall argument/result types.
- Ring-3 TheLevel buffer allocation and release operations.
- Process ownership validation.
- Stale-handle rejection.
- Resource cleanup on process exit.

**Notes:** declarations for future ABI operations do not mean that their kernel implementations are complete. Existing syscall numbers must remain stable. The latest QEMU run also exposed that the Ring-3 cleanup test's old global-zero assertion counted the persistent kernel-owned GPU scanout resource; the source now captures and checks a pre-Ring-3 resource baseline, pending rebuild and retest.

## D8. TheLevel page-backed resource manager

**Status: implemented and kernel-test verified.**

- Fixed-capacity resource manager.
- Opaque generation-checked handles.
- Process ownership checks.
- Page-backed resources, including non-contiguous physical pages.
- Bounds and page-chain validation.
- CPU/device transition states and backend synchronization contract.
- Free rejection while a resource is not CPU-owned.
- Failure recovery and stale-handle tests.

**Notes:** persistent device-backing pins are now implemented and self-tested. General DMA mappings, outstanding-operation references, asynchronous fence tracking, and hardware completion-safe teardown remain unfinished.

## D9. CopperList command core

**Status: implemented and test-backend verified.**

- Fixed capacity of 64 commands.
- Fill, Copy, and Present command descriptions.
- Opaque buffer handles.
- Range overflow and zero-length validation.
- Presentation dimension and pitch validation.
- Batch submission interface and fence/wait contract.
- Test backend verifies command batching and completion.

**Notes:** the test backend is not a hardware accelerator. The initial VirtIO `Present` backend has now completed in QEMU and the user confirms visible output. It still supports only the fixed kernel-owned primary resource; general process-aware authorization and hardware Fill/Copy acceleration remain unfinished.

## D10. GPT and filesystem readers

**Status: implemented and runtime-tested on the exercised test media.**

- GPT partition discovery.
- UDF 1.02 mount and file-content verification.
- Nested directory metadata and root directory enumeration.
- FAT32 mount and file reading.
- FAT32 short and long filename support.
- Long-filename directory listing.

**Notes:** these results do not establish that the current AHCI physical disk path is fully operational.

## D11. PCI enumeration and VirtIO-GPU transport initialization

**Status: transport initialization and feature negotiation verified in QEMU; BAR hardening remains.**

- PCI configuration-space access through the conventional CF8/CFC mechanism.
- PCI enumeration identifies VirtIO-GPU `1af4:1050`; its BDF varies with the QEMU device layout.
- 64-bit BAR4 decoding and discovery of common, notify, ISR, and device configuration capabilities.
- Correct exclusion of PCI_CFG capability type 5 from BAR-backed MMIO parsing.
- UC MMIO mappings through the existing VM mapping API.
- Volatile register access and explicit ordering fences.
- Device reset/status progression and `VIRTIO_F_VERSION_1` negotiation.
- Verification that the device accepted `FEATURES_OK`.

**Notes:** actual BAR-size discovery and full capability-to-BAR bounds validation remain unfinished. PCI bus mastering was enabled for the first control-queue transaction after DMA preparation; the separate runtime milestone is recorded in D13.

## D12. VirtIO-GPU queue-memory configuration

**Status: queue discovery, DMA-page allocation, address programming, and readback verified in QEMU.**

- Control and cursor queue discovery, including maximum sizes and notify offsets.
- Six page-backed queue-memory allocations for descriptor, available, and used areas across two queues.
- DMA pages are zeroed and physical addresses are programmed into the VirtIO common configuration registers.
- Queue address register readback is verified.
- The supplied QEMU run left queue enable clear and GPU PCI bus mastering disabled.

**Notes:** the later source implementation adds queue-size selection, descriptor/ring publication, control-queue notification, and completion handling. Those additions are not covered by this earlier QEMU result.

## D13. Initial VirtIO-GPU control-queue transaction

**Status: implemented and runtime-verified in the supplied QEMU run.**

- Added explicit PCI bus-master control with readback verification.
- Added a two-descriptor `GET_DISPLAY_INFO` request/response chain using page-backed DMA buffers.
- Correctly publishes descriptor head 0 in `avail.ring[0]` at offset 4, then advances `avail.idx` at offset 2.
- Selects queue size, enables control queue 0 only, sets `DRIVER_OK` after queue preparation, and notifies using the device's notify offset and multiplier.
- Polls used index with a finite bound and validates used descriptor ID, response byte count, response type, and scanout fields.
- Keeps cursor queue 1 disabled and does not create a GPU resource or present pixels.
- Resets the device on transaction failure; DMA buffers are not reclaimed after an uncertain reset.
- QEMU runtime log confirms `used_idx=1`, descriptor ID `0`, used length `408`, response `0x1101`, and one enabled 640×480 scanout.

**Verification boundary:** the supplied QEMU run verifies one successful transaction in that QEMU configuration. Timeout/reset recovery, malformed responses, repeated submissions, physical hardware, DMA isolation, resource creation, and visible presentation remain unverified. No separate build transcript for the exact ISO was supplied with the runtime log.

---

## D14. Reusable VirtIO control queue and recovery

**Status: recovery, malformed-response rejection, and repeated submission runtime-confirmed in the user's QEMU run.**

- Serialized request submission tracks 16-bit available/used indices and ring slots.
- Stale index checks run before publication; descriptors 0/1 are reused only after completion.
- Persistent queue/request/response DMA pages are retained across failures.
- Timeout, unexpected completion, and malformed response paths reset the device, verify status zero and bus-master disable, then renegotiate/reprogram/re-enable queue 0.
- If reset or bus-master disable cannot be proven, the transport is quarantined and no DMA pages are reclaimed.
- Boot-time tests cover malformed descriptor IDs/lengths/response types, a forced zero-poll timeout, an unknown-command `ERR_UNSPEC` response, and four repeated `GET_DISPLAY_INFO` submissions.

**Verification boundary:** the forced zero-poll deadline exercises reset after publication/notification but does not simulate a physically hung device. The malformed-field checks include software validator tests; the unknown-command test exercises a real QEMU `ERR_UNSPEC` response. The supplied run confirms the exercised QEMU configuration only.

## D15. TheLevel-backed VirtIO resource and initial CopperList Present

**Status: resource creation, transfer/flush, CopperList Present, and visible test graphics runtime-confirmed in the user's QEMU run.**

- TheLevel resource records include device-backing pin counts. `free()` and `release_owner()` reject pinned resources; the kernel self-test verifies these protections.
- The VirtIO backend creates a 320×240 `B8G8R8A8_UNORM` resource, attaches 75 TheLevel pages, and binds scanout 0. The user's QEMU run confirmed these three commands returned success.
- The first QEMU transfer attempt returned `0x1203` (`ERR_INVALID_RESOURCE_ID`). D16 corrected the `TRANSFER_TO_HOST_2D` and `RESOURCE_FLUSH` body field order; the user's latest QEMU run then confirmed both commands returned `0x1100`.
- The attached primary backing remains pinned while the GPU resource is active; the user's log confirms TheLevel rejects free/reap while attached.
- The initial CopperList backend preflights the complete command batch and implements `Present` through transfer/flush with a synchronous fence. The user's log confirms `Present` completion and the user confirms visible graphics. `Fill` and `Copy` remain unsupported by the GPU backend.

**Verification boundary:** this confirms the tested QEMU setup and the initial fixed kernel-owned resource only. It does not establish a process-authorized graphics service, general resource manager, asynchronous fences, or support for other GPU devices.



## D16. VirtIO-GPU transfer/flush wire-layout correction

**Status: runtime verified as part of the first visible-presentation run.**

- Corrected `TRANSFER_TO_HOST_2D` to encode the rectangle, 64-bit backing
  offset, resource ID and padding in protocol order.
- Corrected `RESOURCE_FLUSH` to encode the rectangle, resource ID and padding.
- Added a wire-layout self-test for the 32-byte transfer and 24-byte flush
  request bodies.
- QEMU subsequently returned successful `OK_NODATA` completions for both
  operations and CopperList `Present` completed. The earlier
  `ERR_INVALID_RESOURCE_ID` is retained in the chronology as the defect that
  this milestone fixed.

## D17. GPU resource teardown and Ring-3 resource-baseline correction

**Status: resource teardown and baseline regression runtime-verified in the later D20 QEMU run.**

- Correct the Ring-3 cleanup test to compare the final global TheLevel resource count against the baseline captured immediately before Ring-3 execution. This preserves the intentionally pinned kernel-owned scanout resource while still detecting resources leaked by the tested processes.
- Create a secondary off-screen GPU resource with ID 2 while the primary resource ID 1 remains active.
- Attach a separately allocated and pinned TheLevel backing to resource 2.
- Verify that TheLevel rejects premature backing reclamation while the GPU resource references the pages.
- Detach backing with `RESOURCE_DETACH_BACKING`, then destroy the unbacked resource with `RESOURCE_UNREF`.
- Unpin and free the secondary backing only after both commands return validated `OK_NODATA` completions.
- Use the protocol-defined 8-byte resource-ID-plus-padding command bodies and verify their layout before submission.
- Synchronize the local transport snapshot after CopperList submission so subsequent commands retain the advanced virtqueue indices.
- Update `run-qemu.sh` to create a writable OVMF variables copy automatically when absent, without overwriting an existing copy.

**Runtime verification:** the later D20 QEMU run confirms the secondary 64×64 and 32×32 resource lifecycle, successful detach/unref ordering, and backing reclamation. The current D23-L regression log repeats those GPU resource tests. The implementation deliberately retains/quarantines backing if device teardown completion is uncertain; a safe leak is preferred to premature DMA reclamation.



## D18. Ring-3 CopperList graphics submission

**Status: Ring-3 staging path runtime-verified.**

- Ring-3 allocates a process-owned TheLevel buffer and submits CopperList
  Fill/Copy/Present operations through the syscall ABI.
- Malformed opcodes and foreign-owner buffer handles are rejected.
- Overlapping same-buffer Copy is tested with memmove semantics.
- Present stages process-owned data into the pinned kernel scanout resource,
  then waits for transfer/flush completion and returns a synchronous fence.
- Process-exit cleanup returns process-owned resources to the captured baseline.

**Limits:** this is the initial staged-copy path, not direct user-to-GPU zero-copy;
Fill/Copy are CPU-side operations, not GPU-accelerated. Fence completion is
synchronous. See the Ring-3 graphics activity-log entry for the exact test
counts and the D20 caveat about newer surface syscalls.

## D19. Process-bound graphics capability enforcement

**Status: capability registry contract runtime-verified; end-to-end revoked-right
submission test not demonstrated.**

- Fixed-capacity, allocation-free capability registry with owner PID, rights
  mask, generation/opaque identifier and revocation.
- Boot-time checks cover rights, owner isolation, revocation and slot reuse.
- `GRAPHICS_SUBMIT` is checked before CopperList command memory is consumed.
- The retained QEMU evidence does not show a Ring-3 process attempting graphics
  submission after deliberate revocation; that negative end-to-end test remains
  a coverage gap. The current policy grants the right to each newly created
  process, so least-privilege policy selection/delegation is not complete.

## D20. Kernel-managed GPU surface registry

**Status: kernel resource-manager lifecycle runtime-verified.**

- Generation-tagged surface handles, owner isolation, dimensions and stale
  handle rejection.
- TheLevel backing pages remain pinned while attached to VirtIO resources.
- 64×64 and 32×32 process-owned surfaces are created and destroyed; detach and
  unref complete before backing reclamation.
- Direct backing presentation is exercised through the kernel-managed path.

**Limits:** one physical scanout, fixed BGRA format, fixed-capacity registry,
synchronous control queue and bounded request-buffer/page count. The retained
D20 run does not directly exercise the new Ring-3 `CreateGpuSurface` and
`DestroyGpuSurface` syscalls. This is not a compositor, multi-monitor stack,
3D renderer, IOMMU isolation layer or physical-GPU certification.

---

# TO BE DONE — engineering roadmap

The following list is the active work queue and long-term roadmap. Items are not complete merely because an interface or type has been declared.

## T1. Harden VirtIO-GPU transport bring-up

**Priority: immediate. Partially implemented.**

**Already implemented and reported verified:**
- UC MMIO mapping through the existing VM API.
- Volatile common-configuration access and ordering fences.
- Device reset/status progression.
- `VIRTIO_F_VERSION_1` negotiation and `FEATURES_OK` readback.
- Queue count, size, and notify-offset discovery.

**Remaining:**
1. Add safe PCI BAR-size discovery and validate the complete BAR4 aperture.
2. Validate every capability's `offset + length` against the actual BAR size.
3. Validate required common/notify/ISR/device register lengths and alignment.
4. Review MMIO alias removal and rollback behavior, including large-page edge cases.
5. Keep device mappings supervisor-only and inaccessible to Ring-3 processes.
6. Add explicit transport failure/reset cleanup and tests for malformed capability ranges.

**Exit criteria:** AERA initializes the transport only after proving every mapped register lies within a validated BAR aperture, with deterministic cleanup on failure.

## T2. Implement VirtIO virtqueues

**Priority: immediate. Single-command completion is runtime-verified; serialized reuse and failure recovery are now implemented in source, pending a fresh build/QEMU run.**

**Implemented:**
- Discovery of control and cursor queues; allocation and zeroing of descriptor, available, and used DMA pages.
- Queue-size selection, physical address programming/readback, and queue-0-only activation.
- Persistent request/response DMA pages and a two-descriptor request/response chain.
- Correct available-ring publication (`ring[slot]` before `idx`), 16-bit index tracking, modulo ring-slot selection, stale-index checks, and serialized descriptor reuse only after completion.
- Bounded completion polling and exact used ID/length/response validation.
- Reset recovery with status-zero confirmation, verified PCI bus-master disable, queue-memory reconstruction, feature renegotiation, and queue reactivation.
- Quarantine behavior: if reset or bus-master disable cannot be confirmed, all DMA pages remain retained and the transport is marked unavailable.
- Source-level failure tests for malformed completion fields, a forced zero-poll deadline, and an unknown-command error response; four repeated display-info submissions exercise the reusable ring path.

**Remaining:**
1. Compile and run the new failure/recovery and repeated-submission tests in QEMU.
2. Add a controllable device-stall/fault-injection mechanism for a true device non-completion test, beyond the deterministic zero-poll deadline.
3. Add descriptor free-list management before allowing multiple in-flight requests or concurrency; current implementation intentionally serializes one request using descriptors 0/1.
4. Validate DMA reachability, IOMMU policy, and teardown beyond the QEMU configuration.

**Exit criteria:** repeated serialized control commands and failure recovery pass QEMU tests without stale completions or unsafe DMA-page reuse. Concurrent queue submissions remain out of scope.

## T3. Establish DMA-safe memory for devices

**Priority: immediate; required before real device access to TheLevel pages.**

1. Define the distinction between physical addresses, HHDM virtual addresses, and device-visible DMA addresses in code and documentation.
2. Validate the device DMA address width.
3. Establish identity or translated DMA mappings as appropriate for the platform.
4. Account for IOMMU presence and policy when supported.
5. Validate alignment, page boundaries, and backing lengths.
6. Define cache-coherency and synchronization rules.
7. Prevent freeing or reusing pages while descriptors or GPU resources reference them.

**Exit criteria:** the driver can prove that every page address programmed into a device is reachable and remains valid for the full hardware operation lifetime.

## T4. Make TheLevel safe for asynchronous hardware use

**Priority: immediate alongside queue implementation. Persistent backing pins are implemented and self-tested; full asynchronous in-flight references remain unfinished.**

1. Add resource pin/reference tracking for in-flight device operations. **Partial:** persistent device-backing pin counts now prevent `free()` and `release_owner()` from reclaiming attached pages.
2. Make invalid transitions return errors rather than relying on panic paths for ordinary invalid handles or states.
3. Define submission rollback and completion semantics.
4. Prevent `free`, process reaping, and owner cleanup while a device reference remains outstanding. **Partial:** pinned TheLevel resources are protected; process-aware graphics ownership is not yet integrated.
5. Define behavior for device reset, timeout, queue failure, and lost completion. **Partial:** transport DMA pages are retained and TheLevel backing stays pinned after reset/uncertain outcomes.
6. Add tests for concurrent-looking lifecycle sequences even while the kernel remains single-core. **Partial:** the TheLevel self-test verifies pin/free/release-owner rejection.
7. Preserve opaque handles and process ownership checks.

**Exit criteria:** a resource cannot be freed, reassigned, or returned to CPU ownership until the backend has established that the device no longer accesses it. A general asynchronous fence/refcount model is still required.

## T5. Implement VirtIO-GPU 2D resources and presentation

**Status: initial visible presentation runtime-confirmed; resource teardown and generalisation are the active follow-on work.**

**Implemented in source:**
1. Create a 320×240 `B8G8R8A8_UNORM` 2D resource.
2. Allocate 75 pages through TheLevel, fill a deterministic pixel pattern, and pin the backing pages.
3. Attach the page list with `RESOURCE_ATTACH_BACKING`.
4. Bind the resource to scanout 0 with `SET_SCANOUT`.
5. Submit `TRANSFER_TO_HOST_2D` and `RESOURCE_FLUSH` with completion validation.
6. Keep the backing pinned for the lifetime of the attached resource; reset/failure paths do not unpin it automatically.

**Runtime-confirmed in the user's latest QEMU run:**
- `RESOURCE_CREATE_2D`, `RESOURCE_ATTACH_BACKING`, and `SET_SCANOUT` returned `OK_NODATA`.
- `TRANSFER_TO_HOST_2D` and `RESOURCE_FLUSH` returned `OK_NODATA`.
- CopperList `Present` completed transfer/flush; the user confirmed visible graphics in the QEMU window.

**Remaining:**
- Validate the new secondary-resource detach/unref lifecycle test in QEMU.
- Add general resource-table bookkeeping, mode negotiation, and larger/multiple resource handling.
- Preserve backing pins across any uncertain completion or device reset.

**Exit criteria:** the supplied QEMU run shows the test pattern visibly and serial output confirms create, attach, scanout binding, transfer, and flush completions. Source implementation alone is not a presentation milestone.

## T6. Connect CopperList to the real GPU backend

**Status: kernel-side `Present` runtime-confirmed; initial process-authorised Ring-3 submission implemented in source, pending Fedora build/QEMU validation.**

**Implemented in source:**
- A VirtIO-specific CopperList backend preflights the full batch before issuing commands.
- `Present` is restricted to the one attached, pinned TheLevel resource and its exact 320×240 dimensions/pitch.
- `Present` maps to `TRANSFER_TO_HOST_2D` followed by `RESOURCE_FLUSH` and returns a synchronous completion fence.
- Process-owned `Fill` and `Copy` execute as checked CPU-side TheLevel operations; they are not claimed as GPU-accelerated.
- Process-owned `Present` stages a user buffer into the persistent kernel scanout backing and submits real VirtIO transfer/flush commands.
- A boot-time CopperList test and a Ring-3 `SubmitCopperChain` test exercise the real backend.

**Runtime-confirmed:** the user's QEMU log reports two control completions for CopperList `Present`, the explicit PASS message, and the user confirms visible graphics.

**Remaining:**
1. Validate the new Ring-3 ABI and ownership-rejection tests in Fedora/QEMU.
2. Add capability-based delegation/revocation; current authorization is strict PID ownership.
3. Map CopperList fences to durable hardware completion records for asynchronous operation.
4. Generalize resource teardown and multiple process-owned GPU resource bookkeeping.
5. Keep CPU Fill/Copy semantics explicit until a real accelerated implementation exists.

**Exit criteria:** an authorized Ring-3 process submits a CopperList and observes a completed visible presentation through the backend. Source implementation now includes this path and negative ownership tests; the next Fedora/QEMU run must verify it before this exit criterion is marked complete.

## T7. Validate GPU resource lifecycle and independent resource IDs

**Status: D17 secondary-resource lifecycle runtime-confirmed in the user's Fedora/QEMU log.**

1. Exercise a second independent GPU resource ID while preserving the active scanout resource.
2. Validate TheLevel pinning and premature-free rejection for the secondary resource.
3. Implement `RESOURCE_DETACH_BACKING` followed by `RESOURCE_UNREF` with protocol-correct request bodies.
4. Permit TheLevel unpin/free only after validated detach and unref completion.
5. Retain backing pages on timeout, malformed response, reset uncertainty, or partial teardown.
6. Generalize the boot-time proof into a persistent resource table with per-resource owner, dimensions, backing state, and device lifetime; add duplicate-teardown and partial-failure tests.

**Runtime-confirmed:** resource ID 2 was created and attached while resource ID 1 remained active; detach and unref both returned `OK_NODATA`; the four backing pages were reclaimed only after both acknowledgements. The supplied log reports the complete secondary-resource lifecycle PASS.

**Remaining:** generalize this boot-time test into a persistent resource table with per-resource owner, dimensions, backing state, and device lifetime; add duplicate-teardown and partial-failure tests.

**Exit criteria:** the current two-resource lifecycle proof is complete; general resource-table implementation remains a follow-on.

## T8. Expose safe graphics operations to Ring 3

**Status: initial process-owned buffer and CopperList syscall ABI implemented in source; runtime validation pending.**

**Implemented in source:**
1. Stable 64-byte `CopperCommand` ABI records for NOP, Fill, Copy, and Present.
2. `SyncChipBuffer` ownership/range validation and memory-ordering barrier.
3. `SubmitCopperChain` user-pointer validation, bounded copy into a kernel-owned list, strict field validation, per-PID TheLevel ownership checks, and complete-batch preflight.
4. CPU-side TheLevel Fill/Copy and staged Present through the real VirtIO-GPU transfer/flush backend.
5. Synchronous completion fence returned only after the backend wait succeeds.
6. Ring-3 negative tests for malformed opcodes and foreign-owner handles, plus process-exit cleanup.

**Remaining:**
1. Validate the new ABI and visible Ring-3 presentation in Fedora/QEMU.
2. Add capability-based delegation/revocation; current authorization is PID ownership only.
3. Add per-process GPU resource tables and asynchronous fence records.
4. Add independent process-owned GPU resource lifecycle and multiple scanout/resource handling.
5. Keep all physical addresses, DMA mappings, PCI configuration, and MMIO private to the kernel.

**Exit criteria:** isolated Ring-3 processes can request authorized graphics work without direct access to arbitrary physical memory or GPU registers; negative ownership tests and visible presentation must pass on QEMU.

## T9. Complete the five-level logical execution model

**Priority: architectural.**

1. Specify the authority and threat model for all five logical levels.
2. Map logical levels onto x86 CPL 0–3 plus software-enforced domains.
3. Define transitions, permitted operations, and resource authority.
4. Implement capability checks at syscall and service boundaries.
5. Add negative tests proving that lower-trust domains cannot exercise higher-trust authority.
6. Document how the model could map to other architectures without assuming x86's privilege layout.

**Exit criteria:** each logical level has a precise definition and testable enforcement rules; no documentation describes a nonexistent x86 hardware Ring 4.

## T10. Evolve scheduling and interrupt support

**Priority: foundational, after synchronization design.**

1. Add interrupt-controller and timer support.
2. Define interrupt-safe locking and critical-section rules.
3. Implement timer-driven scheduling only after process context and kernel stack transitions are robust.
4. Define blocking and wakeup semantics for IPC and device completion.
5. Add an idle process and well-defined no-ready-process behavior.
6. Design per-CPU state and synchronization before enabling SMP.
7. Preserve the existing cooperative scheduler as a tested baseline.

**Exit criteria:** preemption and interrupt handling are verified independently; SMP is not enabled until allocators, resource managers, and device queues are concurrency-safe.

## T11. Finish storage device initialization

**Priority: high.**

1. Diagnose why the detected QEMU AHCI controller has no ready SATA ATA disk.
2. Verify QEMU storage attachment and controller mode.
3. Complete AHCI command-list, FIS, and DMA setup with validated memory.
4. Add timeouts and recovery for device-not-ready conditions.
5. Connect the block-device interface to partition and filesystem readers.
6. Add an end-to-end test that reads a known file from a disk through the live controller path.
7. Evaluate NVMe support as a separate controller backend.

**Exit criteria:** AERA reads a known file from a QEMU-attached disk through the real AHCI or NVMe driver, not only from an in-memory/test image.

## T12. Complete IPC and capability enforcement

**Priority: core OS functionality.**

1. Implement IPC channels and message transfer.
2. Define endpoint ownership and lifetime.
3. Implement capability creation, validation, delegation, and revocation.
4. Define rights for processes, memory resources, devices, and services.
5. Add cross-process authorization and malformed-message tests.
6. Connect blocking and wakeup to scheduler semantics.

**Exit criteria:** processes communicate through a tested kernel-mediated interface with enforced authority and cleanup.

## T13. Expand user-space and filesystem services

**Priority: after storage and IPC foundations.**

1. Define a stable file-handle ABI.
2. Connect filesystem operations to the block-device layer.
3. Load persistent user programs from storage.
4. Add a minimal user-space runtime and initial service process.
5. Implement service discovery and lifecycle management.
6. Add a shell and diagnostic utilities.

**Exit criteria:** AERA boots, loads an application from persistent storage, and runs it as an isolated user process.

## T14. Build the display and graphics environment

**Priority: after T5–T7.**

1. Establish a stable display-mode and scanout interface.
2. Implement a minimal renderer using TheLevel resources and CopperList.
3. Add window/surface ownership and presentation synchronization.
4. Add input integration and compositor policy.
5. Keep the display service isolated from the kernel where practical.

**Exit criteria:** AERA can display and update a minimal user-space graphical surface through its own graphics path.

## T15. Broaden hardware support

**Priority: long-term.**

- Additional GPU backends behind the same accelerator interfaces.
- PCIe capability and resource management hardening.
- USB host-controller and device support.
- Audio device support.
- ACPI and power management.
- Network interface drivers and a network stack.
- IOMMU support and stronger DMA isolation.

Each backend must preserve the same ownership and authorization principles.

## T16. Reliability, security, and performance evaluation

**Priority: continuous.**

- Add repeatable build and QEMU test scripts.
- Preserve serial logs and test artifacts for significant milestones.
- Add fault-injection tests for allocation, queue, and device failures.
- Measure scheduler latency and process-switch overhead.
- Measure resource transition and synchronization costs.
- Measure copies versus shared-memory paths.
- Measure GPU submission and presentation latency.
- Document hardware and QEMU configurations for every reported result.
- Perform security review of syscall validation, capabilities, DMA, and resource lifetime rules.

**Exit criteria:** performance and security claims are supported by reproducible measurements and tests rather than assumptions.

## T17. Convert the engineering record into a LaTeX paper

**Priority: later, after enough mechanisms and measurements are stable.**

- Convert the architecture sections into formal system-design chapters.
- Add a precise threat model and terminology.
- Include diagrams for execution domains, address spaces, TheLevel, CopperList, and the device path.
- Document implementation methods and hardware configurations.
- Include test methodology, results, and measured performance.
- Separate implemented mechanisms from proposed mechanisms.
- Use `pdflatex` or an appropriate LaTeX toolchain to produce the paper.

**Exit criteria:** the paper describes a reproducible implementation and distinguishes demonstrated results from future research proposals.

---

*End of AERA README. This document is a living engineering specification; update the DONE list only when the corresponding behavior has been tested, and update the TO BE DONE list as work is completed or priorities change.*


## D21-D/E build correction (2026-11-25)

The first D21-D/E archive did not compile because the APIC module referenced `using_apic()` from the timer, IDT, main, and EOI paths without defining the accessor. The corrected source adds `pub fn using_apic() -> bool`, backed by the existing `ACTIVE: AtomicBool` and an Acquire load. `ACTIVE` remains false until APIC setup has completed and the legacy PICs have been masked, so the existing PIC/PIT fallback decision is preserved.

Also removed the module-level `#![no_std]` attribute from `pic.rs` (the crate root already sets it) and removed an unnecessary `unsafe` wrapper around `__cpuid` in `apic.rs`. The reported unused workspace manifest field and unrelated existing warnings are non-fatal.

**Verification:** source references to `using_apic()` now resolve to the exported APIC accessor; the archive was regenerated and integrity-checked. This environment does not have Cargo/rustc, so compilation and QEMU execution remain pending on the Fedora host. Do not consider D21-D/E runtime-verified until a successful `cargo build`, ISO build, and serial log confirm either APIC activation or explicit PIC fallback plus the D21-C scheduler acceptance lines.

## D21-D runtime confirmation and D21-E/F source update (2026-11-25)

### D21-D — per-process timer accounting: runtime verified

The supplied Fedora/QEMU `qemu-runtime.log` confirms the corrected D21-D build on the legacy PIC/PIT route:

- PID 11: `ticks=3258`, `dispatches=653`, `timer_preemptions=651`.
- PID 12: `ticks=3253`, `dispatches=653`, `timer_preemptions=650`.
- PIT ticks delivered: `6511`.
- Timer-driven process switches: `1301`.
- Timer-preemption failures: `0`.
- Processes receiving timer service: `2 / 2`.
- TheLevel, syscall, CopperList, and scheduler acceptance messages all report PASS.

This is runtime evidence for D21-D on PIC/PIT. It is not evidence that xAPIC/IOAPIC is active: the same log explicitly reports that no validated MADT topology was available and that PIC/PIT remained selected.

### D21-E — Limine/ACPI discovery correction

Inspection of the bundled bootloader identifies it as **Limine 8.7.0**. Its protocol specification supports base revision 2. The kernel had left the base-revision tag at revision 0, and the ACPI parser treated the Limine RSDP response address as a physical address. For Limine 8.x base revisions 0–2, response pointers are HHDM virtual addresses; adding the HHDM offset again is incorrect.

Source changes:

- Request Limine base revision 2 and log whether the bootloader accepted it (the bootloader clears the requested revision field on acceptance).
- Treat the Limine RSDP response address as an HHDM virtual address and validate it without applying the HHDM offset twice.
- Keep ACPI SDT pointers from the RSDP's RSDT/XSDT entries as physical addresses and translate those once through the HHDM.
- If the direct RSDP feature response is absent, inspect the Limine EFI System Table response and its bounded configuration-table array for the ACPI 2.0 or ACPI 1.0 GUID. Normalize a firmware table pointer whether it is already HHDM-mapped or still physical.
- Validate EFI System Table signature, header size, configuration-table count, pointer range, RSDP signature, and ACPI checksums before accepting MADT data.

The null RSDP response in the previous runtime log is therefore addressed with a protocol-correct direct path plus a UEFI configuration-table fallback. This is source-integrated, not runtime-verified yet. APIC activation must not be claimed until the next QEMU log reports a validated MADT and successful IOAPIC route, or an explicit fallback reason.

### D21-F — deadline-based Ring-3 sleep/wakeup: source integrated

- Added ABI syscall `SleepTicks = 13`; ABI version and magic are advanced to version 3.
- Added a per-process absolute PIT-tick deadline and an armed flag.
- `SleepTicks` validates a nonzero duration up to 60,000 ticks, saves the complete Ring-3 context with `RAX=0`, marks the caller Blocked, deactivates its address space, and dispatches another Ready process.
- IRQ0 performs a bounded scan of the fixed eight-entry process table and moves expired sleeping processes back to Ready. Deadline comparison is wrap-safe for the supported duration range.
- The syscall returns `EWOULDBLOCK` without changing process state if no other Ready process exists; this avoids stranding the CPU because a dedicated idle context is not yet implemented.
- Process teardown disarms any outstanding sleep deadline.
- The second Ring-3 test payload sleeps for ten PIT ticks while the other process runs, then explicitly checks that the resumed syscall result is zero. Final acceptance requires at least one successful sleep and one timer wakeup.

**D21-F limits:** no dedicated idle task, no sleep queue (the bounded PCB scan is used), no cancellation API, no SMP synchronization, and no wall-clock/RTC sleep. Sleep uses the monotonic PIT tick source. A request with no runnable peer returns `EWOULDBLOCK`.

### Verification boundary after this source update

- D21-A/B/C: runtime verified by earlier supplied logs.
- D21-D: runtime verified by the supplied 6,511-tick / 1,301-switch log and per-process counters above.
- D21-E: protocol correction and EFI fallback are source-integrated; runtime verification pending.
- D21-F: timed blocking and wakeup are source-integrated; runtime verification pending.
- No Cargo or rustc executable is available in the assistant environment. The new archive has not been compiled here, and no new QEMU PASS is claimed.


## D21-E APIC route runtime evidence (2026-11-25)

The latest user-supplied QEMU excerpt reports:

```text
[APIC] xAPIC enabled: LAPIC ID=0, IOAPIC version=0x170020, redirections=24
[APIC] PIT IRQ0 routed: GSI 2 -> vector 0x20, destination LAPIC 0.
[APIC] PASS: PIT IRQ0 routed through IOAPIC; LAPIC EOI active.
[TIMER] PIT configured at 100 Hz; IRQ0 delivered through IOAPIC vector 0x20.
```

This confirms that the prior high-half PML4/MMIO setup failure is resolved. The APIC driver enabled xAPIC, read the IOAPIC version/redirection count, installed and read back the IRQ0 override route (GSI 2), unmasked that route, and published the active state. The timer setup then selected the IOAPIC path.

The excerpt ends at `[PROCESS] Entering PID 11 at 0x0000000000400000`. It does **not** include delivered PIT tick totals, timer-preemption counts, per-process accounting, sleep-call/wakeup totals, or final PASS lines. Therefore:
- D21-E APIC/IOAPIC route initialization: **runtime verified**.
- D21-E sustained timer IRQ delivery and EOI under Ring-3 scheduling: **not yet established by this excerpt**.
- D21-F SleepTicks deadline/wakeup: **not yet established by this excerpt**.

The accompanying `run-qemu.sh` still starts QEMU without attaching a SATA disk image. The AHCI message `No ready SATA ATA disk found` is therefore expected and is not evidence of an AERA storage-driver regression.


## D21-E/F follow-up — supplied full-log inspection and IRQ-delivery probe (2026-11-25)

The latest uploaded `qemu-d21-ef-full.log` contains 412 lines and ends immediately after:

```text
[PROCESS] Entering PID 11 at 0x0000000000400000
```

The same run confirms Limine base revision 2 acceptance, EFI configuration-table RSDP recovery, checksum-validated MADT topology (two enabled CPUs), upper-half supervisor PML4 hardening, and successful xAPIC/IOAPIC initialization. The IOAPIC route is GSI 2 -> vector `0x20`, destination LAPIC 0. It does not contain any delivered-tick totals, scheduler switches, per-process counters, sleep/wakeup counters, or final test results. Therefore sustained APIC IRQ delivery and D21-F remain unverified; the log alone does not distinguish a stalled route from a run stopped before the first long CPU-bound Ring-3 probe completed.

The separate `qemu-d21-ef.log` contains only `bash: ./run-qemu.sh: Permission denied`. Inspection of the ZIP metadata showed that `run-qemu.sh` was packaged with mode `0644`, so direct execution failed. The source package now marks the launcher executable (`0755`); `bash run-qemu.sh` remains a valid alternative.

### Diagnostic source change

Added `timer::verify_irq_delivery()` and invoke it after the process-lifecycle self-test but before Ring-3 entry. With IF enabled on the boot CPU, it waits for three actual PIT IRQ0 ticks using a bounded allocation-free spin loop, then disables IF again. It reports a PASS with the observed tick count, or a clear FAIL and halts if the route does not deliver within the finite budget. This separates APIC route initialization from actual interrupt delivery without depending on Ring-3 scheduling.

The QEMU launcher also accepts `AERA_QEMU_TRACE=1` to enable `-d int,cpu_reset,guest_errors` and write `qemu-debug.log`; tracing remains off by default.

**Verification boundary:** the new probe and launcher changes are source-integrated and statically inspected. No Cargo/rustc is available here, so the source is not compile-verified. D21-E route initialization is runtime-verified by the supplied log; sustained IRQ delivery and D21-F remain pending the new probe and final scheduler output.


## D21-E/F runtime acceptance — verified (2026-11-25)

The latest completed Fedora/QEMU serial run (`qemu-d21-ef-probe(1).log`) confirms the ACPI/APIC timer route and the full D21-D/F Ring-3 scheduler suite:

- Limine base revision 2 accepted; EFI ACPI 2.0 configuration-table fallback recovered the RSDP; RSDT/XSDT and MADT validation succeeded.
- MADT topology: LAPIC `0xfee00000`, IOAPIC `0xfec00000`, IRQ0 override GSI 2, two enabled CPUs.
- xAPIC enabled; IOAPIC PIT route GSI 2 -> vector `0x20`, destination LAPIC 0.
- Bounded Ring-0 IRQ probe received three PIT ticks and passed.
- PID 11: 3,277 timer ticks, 656 dispatches, 654 timer preemptions.
- PID 12: 3,285 timer ticks, 656 dispatches, 654 timer preemptions.
- 6,565 PIT ticks, 1,308 timer-driven process switches, zero timer-preemption failures; both processes received timer service.
- One timed sleep and one deadline wakeup in the D21-F acceptance run.
- Ring-3 syscall, TheLevel ownership/cleanup, CopperList, and round-robin acceptance checks all passed.

The separate trace-enabled serial capture was shorter than the completed probe log. Its QEMU debug trace nevertheless contains thousands of IRQ0 deliveries and Ring-3 execution. Three recorded page faults are the expected deliberate VM write-protection/NX/unmapped-page tests; no triple fault was recorded.

## D21-G — dedicated kernel idle context (runtime verified)

D21-G adds a permanent, kernel-owned idle stack and an explicit CPL0 idle loop (`sti; hlt; cli; jmp`). A Ring-3 `SleepTicks` request now blocks and saves the process context even when there is no other Ready process, deactivates its address space, installs the idle stack in TSS.RSP0, and returns a synthetic same-privilege kernel interrupt frame. IRQ0 wakes expired sleepers and, when the CPU is in the idle context with no current PID, selects the first Ready process, installs its kernel stack, activates its address space, and resumes its saved Ring-3 frame.

The Ring-3 test payload now retains the original sleep-while-peer-runs test and adds a second no-peer yield followed by `SleepTicks(10)`. Process exit also checks for armed sleepers: if the last runnable process exits while another task remains blocked, it enters idle instead of treating the process table as finished. Acceptance requires two successful sleeps and wakeups, at least one idle entry and IRQ-driven idle wakeup, plus all previous syscall, scheduler, TheLevel and CopperList totals. The aggregate syscall count is therefore expected to increase from 21 to 22.

D21-G was clean-built and runtime-verified by the user on Fedora 45/QEMU on 2026-11-24. The accepted run reported 6,556 PIT ticks, 1,304 timer-driven process switches, zero preemption failures, two processes with timer service, two timed sleeps, two deadline wakeups, one idle entry, one IRQ wakeup, syscall totals `(22, 2, 2, 2, 2, 3, 2, 1)`, and all scheduler/TheLevel/CopperList PASS lines before entering the permanent kernel idle context. This remains single-core; SMP, extended architectural state beyond D21-H's legacy FXSAVE scope, FS/GS base state, cancellation, and a dedicated sleep queue remain outside D21-G.

### D21-G build correction (2026-11-25)

The first Fedora 45 compile exposed a nested-`Result` propagation error in `schedule_from_idle()`. The call was corrected to use `})??;`. The subsequent clean build and QEMU run passed D21-G: two sleep calls/wakeups, one idle entry/IRQ wakeup, 1,304 timer-driven switches, zero preemption failures, and all final scheduler/resource PASS messages. The workspace-license and unrelated `unused_unsafe`/`unused_mut` diagnostics were warnings, not build blockers.


## D21-H — x87/MMX/SSE context preservation (runtime accepted; superseded by D21-I)

D21-H introduced a per-PCB 512-byte, 16-byte-aligned FXSAVE image. The common interrupt entry captured the interrupted x87/MMX/SSE state before Rust dispatch; the dispatcher copied it to the current process or kernel context and selected the image belonging to the frame that would resume. Both the common ISR return and direct `aera_resume_frame` path restored the selected state immediately before GPR restore/IRETQ. New processes started from FNINIT/MXCSR `0x1f80` state.

The user's final QEMU run on 2026-11-24 printed `FPU/SSE context PASS` for both PID 11 and PID 12. It completed 6,567 PIT ticks, 1,306 timer-driven switches, zero preemption failures, two process sleep/wake cycles, and one idle entry/IRQ wakeup. The corrected independent acceptance checks all passed: TheLevel baseline equality, syscall tuple `(22, 2, 2, 2, 2, 3, 2, 1)`, CopperList totals `(1, 3, 2)`, timer preemption, sleep and idle wakeup. D21-H is therefore accepted; the FXSAVE-only storage is now superseded by D21-I's XSAVE-capable storage.

## D21-I — XSAVE/XRSTOR and AVX/YMM context preservation (generic probe runtime evidence; AVX mode and HHDM/APIC follow-up pending)

D21-I replaces the fixed 512-byte FXSAVE-only PCB image with a 4096-byte, 64-byte-aligned state area. CPU discovery checks CPUID XSAVE and AVX support plus the XCR0-supported state-component mask. When XSAVE is available, the kernel enables CR4.OSXSAVE, sets XCR0 to x87+SSE+AVX (`0x7`) when AVX is supported, or x87+SSE (`0x3`) otherwise, reads back XCR0, and validates the CPUID-reported save-area size against the aligned 4096-byte capacity. CPUs without XSAVE retain the legacy FXSAVE/FXRSTOR fallback. The kernel does not enable AVX-512 or other unselected state components.

The common ISR now saves GPRs before loading the XSAVE mask into EAX/EDX, then executes XSAVE64 (or FXSAVE64 fallback) before Rust dispatch. The return path restores the selected frame's state with XRSTOR64 (or FXRSTOR64 fallback) after Rust and immediately before GPR restore/IRETQ. The direct first-process/exit resume path uses the same policy. Process state copy and kernel state use 64-byte-aligned 4096-byte objects; the selected XSTATE mask and area size are immutable after initialization.

The Ring-3 probe retains the prior distinct XMM0 and x87 tests and adds YMM0 upper-half preservation. Each process initializes a distinct 256-bit repeated marker, runs the existing CPU-bound preemption/sleep workload, validates all eight 32-bit YMM lanes after timer service and after cooperative Yield, and traps on mismatch. The helper is installed at a fixed location in each process's executable page; on CPUs without AVX, the AVX helper entries are replaced with RET instructions so the same test remains safe with the FXSAVE/XSAVE x87+SSE path. No syscall numbers or aggregate syscall expectations change.

The QEMU launcher now defaults to `-cpu max` so AVX/XSAVE are exposed for the primary test, supports `AERA_QEMU_CPU` override, and writes every invocation to `logs/qemu-YYYYMMDD-HHMMSS.log` using `tee`; `AERA_QEMU_TRACE=1` writes a matching timestamped interrupt trace. Upload the resulting log rather than copying terminal output.

**D21-I runtime evidence and verification boundary:** the user's latest QEMU output prints `CPU extended-state PASS` for both Ring-3 processes and completes the existing scheduler/resource suite: 6,986 PIT ticks, 1,392 timer-driven switches, zero preemption failures, two sleep calls/two wakeups, one idle entry/IRQ wakeup, and all TheLevel/syscall/CopperList/timer/sleep/idle PASS messages. This verifies the generic extended-state test path. The supplied capture starts at the VM section and omits the earlier FPU initialization banner, so it does not prove whether XSAVE+AVX (`XCR0=0x7`), XSAVE without AVX (`XCR0=0x3`), or FXSAVE fallback was selected. The same run exposes the 1 GiB HHDM huge-page issue described in the D21-I follow-up activity entry. A source correction now demotes 1 GiB HHDM leaves before 2 MiB/4 KiB edits; the updated launcher captures even early prerequisite failures and runs QEMU with `-smp 1`. This environment has no Cargo/rustc, so the new Rust correction has not been compiled or runtime-verified here. The next user-side gate is a clean Fedora 45 build and a complete start-to-finish log showing the FPU policy banner, HHDM alias protection, APIC MMIO mapping, xAPIC/IOAPIC PIT delivery, and unchanged scheduler/resource acceptance.

**D21-I limitations:** single-core only; one global interrupt scratch area and one kernel FPU state are not SMP-safe. AVX-512, PKRU, AMX, supervisor XSTATE, FS/GS bases, debug registers, and other unselected architectural thread state are not saved. Kernel-mode preemption remains disabled. D21-I is not multicore readiness by itself; per-CPU state, interrupt-safe locks, AP startup and per-CPU run queues must precede parallel execution.


## D22-A — single-core synchronization foundation (runtime verified; deprecation cleanup included)

D22-A adds `kernel/src/sync.rs` and runs its boot-time self-test before the rest of kernel initialisation. The module provides:

- A nestable `PreemptGuard` and global preemption-disable depth. It increments/decrements with checked atomic operations while briefly masking interrupts. The guard itself does not keep interrupts disabled; it marks a region in which a future scheduler must defer task preemption, while preserving the IF state observed at guard drop.
- `IrqSpinLock<T>` with IRQ-save acquisition, an exclusive guard, acquire/release atomic ordering, and exact restoration of the caller's IF state on guard drop.
- A strictly increasing lock-rank rule. Rank zero is reserved for the unlocked state; nested acquisitions must have a greater rank. Rank inversion and recursive acquisition are rejected before they can silently deadlock. A non-blocking `try_lock_irqsave` variant is also available.
- Boot-time tests for nested preemption guards, depth restoration, interrupt-state preservation, nested lock acquisition, protected-value persistence, recursive acquisition rejection, lock-order inversion rejection, and lock-rank/depth cleanup.

The existing process-manager access guard is deliberately unchanged in D22-A. This keeps the first synchronization change isolated from the already runtime-verified D21 process/scheduler paths. The new primitives are not yet wired into all global registries; D22-B/C will migrate individual subsystems with explicit lock ordering and interrupt-context audits.

**Runtime verification:** Fedora/QEMU run `2026-11-25 07:47:15` reports `[SYNC] PASS: Nested preemption guards, IRQ-state restoration, lock ownership and lock-order checks verified.` The existing D21-I acceptance paths also pass in that run: AVX/YMM enabled, HHDM protections, APIC IRQ routing, address-space switching/reclamation, TheLevel/CopperList, Ring-3 preemption, sleep/wakeup and idle. The run uses one vCPU. A compiler deprecation warning identified `AtomicU32::fetch_update`; this archive changes that call to the compiler-recommended `try_update` API without changing the checked-increment semantics. The warning cleanup itself still requires a fresh Fedora build to confirm against the user's exact Rust toolchain.

**Single-core boundary:** `PREEMPT_DEPTH` and `HELD_LOCK_RANK` are global, not per-CPU. The lock design is suitable only for the current one-vCPU configuration. Do not enable SMP or AP startup from this milestone. Before SMP, make preemption depth and lock-rank stacks per-CPU, define NMI-safe policy, audit every shared subsystem, and validate inter-CPU lock ownership and scheduler/FPU/interrupt state.

**D22-A limitations:** this does not enable kernel-mode preemption, create kernel threads, add priority inheritance, provide a sleeping mutex, or make the kernel SMP-safe. `PreemptGuard` is currently a scheduler contract/diagnostic primitive; D22-C will make the timer path honor it when kernel-thread preemption is introduced.


## D22-B — cooperative kernel threads (runtime verified; duplicate invocation corrected)

D22-B introduces a fixed-capacity supervisor-thread subsystem in `kernel/src/kernel_threads.rs`, separate from the Ring-3 process manager. Slot 0 represents the boot/bootstrap context; the remaining seven slots can host worker threads. Every worker receives an independent 16 KiB, 16-byte-aligned kernel stack and a synthetic initial context.

The assembly context switch saves/restores RSP, RFLAGS, RBP, RBX and R12–R15 according to the SysV AMD64 callee-saved contract. Caller-saved registers follow the C ABI. `spawn`, cooperative `yield_now`, return-to-exit handling, state transitions (Empty/Ready/Running/Exited), dispatch accounting, and explicit `reap` are provided. The fixed thread table uses the D22-A IRQ-save lock at rank 30; the lock is dropped before switching stacks.

A boot-time self-test creates two workers. Each validates its own local stack address against its 16 KiB stack bounds, performs three increments separated by yields, verifies local state after each resume, returns, and is safely reaped. The test also checks non-overlapping stack ranges, dispatch counts, and that all worker slots return to the empty baseline. It runs once before the existing Ring-3 test payload.

**Runtime verification:** the user's Fedora/QEMU run `2026-11-25 08:18:36` reports two successful worker stacks, context save/restore, cooperative yield/resume, normal thread return and safe reaping. The first result reports 4 bootstrap yields and 12 total switches. All existing Ring-3 timer-preemption, sleep/wakeup, idle, TheLevel, CopperList and VirtIO-GPU tests also pass. The run explicitly reports XSAVE with `XCR0=0x7` and AVX/YMM state enabled, and uses one vCPU.

**Follow-up correction:** inspection of the runtime log exposed two identical `[KTHREAD] PASS` lines, with the second reporting 24 cumulative switches. The cause was a duplicate call to `kernel_threads::self_test()` in `kernel/src/main.rs`. This follow-up removes the duplicate invocation and changes the test's switch count to report the delta for the current test invocation, rather than the lifetime cumulative counter. The original run demonstrates that both invocations completed successfully; the corrected single-invocation output still requires a fresh Fedora build and QEMU run.

**Limits:** cooperative kernel scheduling only; CPL0 timer preemption remains disabled and is deferred to D22-C. This remains single-vCPU; no AP startup or SMP work is included. Kernel FPU/XSTATE remains a shared kernel context rather than per-thread state, and FS/GS bases/debug state are not yet thread-local. No blocking join, cancellation, priorities, or dynamic allocation is included. Existing Ring-3 process scheduling and graphics paths are unchanged.



## D22-C — guarded kernel-mode timer preemption (runtime verified)

D22-C extends the fixed-capacity D22-B kernel-thread scheduler to permit IRQ0-driven preemption of CPL0 worker threads. The interrupt dispatcher switches the suspended kernel call stack using the existing callee-saved context switch; it does not treat a same-CPL interrupt frame as if it contained user RSP/SS. A switch is permitted only for a managed kernel-thread context, with no `PreemptGuard` nesting and no ranked lock held. The kernel-thread quantum is five PIT ticks and is independent of the Ring-3 process quantum. If a `PreemptGuard` is active, the timer records a pending request and retries on a later tick after the guard is dropped. The lock acquisition path already masks local interrupts and therefore cannot be interrupted while its lock is held.

Each fixed thread slot now owns a 64-byte-aligned 4096-byte `FpuState`. The boot context and every worker are seeded from the architectural initial image. The ISR scratch image is copied into the currently running kernel context before Rust dispatch; cooperative switches save/restore the live image, and interrupt-driven switches resume through the saved interrupt-dispatch continuation. The CPL0 FPU restore selector resolves the currently running thread's image; Ring-3 process images remain separate. The boot-time D22-C probe uses assembly-held x87 and XMM0 (and YMM0 when AVX is enabled) across repeated HLT/IRQ wakeups, while a second worker competes for CPU time. The first worker holds a `PreemptGuard` across eight PIT ticks and verifies that no timer switch occurs until the guard is released.

**Important safety boundary:** kernel timer preemption is enabled only for managed kernel-thread workers, not arbitrary CPL0 boot code or the Ring-3 process manager's kernel/interrupt stacks. Shared kernel objects still require `IrqSpinLock` or explicit `PreemptGuard` protection. This is single-vCPU only; global preemption/lock-rank state, one ISR scratch image, and device drivers are not SMP-ready. No AP startup or multicore changes are included.

**Runtime acceptance:** the user's Fedora/QEMU run `qemu-20261125-084703.log` reports the D22-B cooperative test exactly once (12 switches) and D22-C CPL0 preemption with 14 timer switches and four deferred ticks. Both per-thread x87/SSE/AVX probes pass. Ring-3 scheduling reports 6,587 PIT ticks, 1,296 timer-driven switches, zero preemption failures, two sleep calls/wakeups, one idle entry/IRQ wakeup, and both processes serviced. The run ends in the permanent kernel idle context. The deliberately injected VirtIO-GPU timeout/malformed-response tests recover; AHCI reports no ready ATA disk because no SATA image was attached. This is runtime evidence from the user's build, not a build performed in this environment.


## D22-D — kernel-thread blocking, event wakeups and timed sleep (runtime verified; bootstrap fast-path correction pending runtime)

D22-D adds blocking primitives to the existing fixed-capacity kernel-thread scheduler without merging kernel workers into the Ring-3 process table:

- `KernelWaitQueue` is a static-lifetime, allocation-free event sequence. A waiter snapshots `sequence()`, checks its condition, and calls `wait_event(snapshot)`. A producer changes its condition and calls `wake_all()`. The sequence advances even when no waiter is present, so an event that arrives before the thread publishes its Blocked state is observed and the thread does not sleep through it.
- Wait publication is atomic with respect to local maskable interrupts: the caller saves its architectural state, disables IF, rechecks the event sequence, marks itself Blocked under the scheduler lock, selects a Ready context, drops the lock, and only then switches stacks.
- `wake_all()` advances the sequence and moves matching Blocked workers to Ready under the IRQ-save scheduler lock. `wake_one()` provides the one-waiter handoff required by D22-E mutexes and semaphores.
- `sleep_ticks(1..=60000)` blocks a managed worker until an absolute PIT deadline. IRQ0 calls `wake_deadlines()` to move expired workers to Ready.
- `active_workers()` counts Blocked workers as live, so a blocked worker cannot be mistaken for a completed/reapable thread. `reap()` remains restricted to non-current Exited workers.
- Blocking is rejected while a `PreemptGuard` or ranked lock is held, and the scheduler lock is never held across a context switch. Per-thread XSAVE/FXSAVE state is saved/restored across block and resume.

**Runtime acceptance:** the user's Fedora/QEMU run `qemu-20261125-085549.log` reports the D22-B cooperative thread test (12 switches), D22-C CPL0 timer preemption (14 timer switches and four deferred ticks), and the D22-D sequence wait-queue/lost-wakeup/duplicate-wakeup/blocked-reap/PIT-sleep acceptance line. The same run reports 6,635 PIT ticks, 1,306 Ring-3 timer-driven switches, zero Ring-3 preemption failures, both processes serviced, two Ring-3 sleep calls and wakeups, and one idle entry/IRQ wakeup. It reaches permanent kernel idle. VirtIO timeout and malformed-response messages are deliberate fault-injection tests followed by successful recovery. AHCI reports no ready SATA ATA disk. This is runtime evidence from the user's Fedora/QEMU build.

**Limits:** single-vCPU only; wait queues require static lifetime; this is an event-sequence primitive rather than a general condition-variable/join implementation. There is no priority inheritance, cancellation, timeout on arbitrary event waits, multi-waiter fairness guarantee, per-CPU wait queue, or SMP wake protocol. A worker cannot block if it is the last runnable context. No AP startup or `-smp` change is included.

**D22-E diagnostic correction (2026-11-25):** the next D22-E integration run stopped before printing the D22-D acceptance line, with `Blocking requires maskable interrupts enabled outside interrupt context`. Inspection showed the first event-before-wait probe runs on the bootstrap context with IF intentionally clear. `block_current()` checked IF before checking whether the queue sequence had already changed, so it rejected a non-blocking fast-path completion as though it were about to sleep. The implementation now checks an already-changed event sequence or expired deadline first; only if it must publish a Blocked state does it require IF=1. The second sequence/deadline check under CLI and the scheduler lock remains in place to close the lost-wakeup race. This is a source-level root-cause correction; a fresh Fedora/QEMU run must re-establish D22-D and then exercise D22-E.


## D22-E — sleeping mutexes and counting semaphores (runtime verified)

D22-E builds ownership-aware blocking synchronization on D22-D's event sequence and bounded thread table:

- `KernelMutex<T>` is an allocation-free sleeping mutex with an atomic held flag, explicit owning kernel-thread ID, and an embedded `KernelWaitQueue`. Contenders snapshot the wait sequence, attempt acquisition, and block only if the sequence remains unchanged. Unlock clears ownership and releases the mutex before waking one waiter.
- Recursive acquisition is rejected. `try_lock()` is non-blocking. The guard is `!Send` so safe Rust cannot transfer an ownership token to another execution context. Guard destruction checks the current thread ID and halts on an ownership invariant violation. The scheduler tracks the number of sleeping mutexes held by each worker, rejects blocking while any such mutex is held, and treats thread exit with a held mutex as a fatal invariant violation.
- `KernelSemaphore` is a bounded counting semaphore with blocking `down()`, non-blocking `try_down()`, and bounded `up()`. Each post wakes at most one waiter; the count cannot exceed the configured maximum. `up()` is allocation-free and safe for the current single-vCPU IRQ context; `down()` is restricted to managed kernel workers. Invalid initial/max configurations and overflow are reported.
- Sleeping synchronization objects require static lifetime because a blocked thread stores the wait-queue identity until it is awakened. Bootstrap context cannot block on these objects. Blocking operations require IF enabled and reject IRQ context, an IRQ spin lock, a `PreemptGuard`, or any already-held sleeping mutex.
- The boot self-test creates mutex contention, verifies a blocked waiter and owner handoff, rejects recursive locking, confirms blocking is refused while holding a mutex, checks owner identity, then parks two semaphore waiters and posts three permits. It verifies one-at-a-time wakeup, both waiters completing, and permit accounting/maximum enforcement.

**Limits:** single-vCPU only; no priority inheritance, robust owner-death recovery, recursive mutexes, reader/writer locks, condition variables, interruptible waits, fairness guarantee, or SMP support. A worker cannot block if no other runnable context exists. Mutex acquisition and semaphore `down()` are intended for managed kernel workers and static kernel objects, not Ring-3 processes or interrupt handlers. Semaphore `up()` and wait-queue wake operations are bounded and can be used by the current single-vCPU IRQ path. Do not acquire a sleeping mutex in an IRQ handler.

**Runtime acceptance:** the user's Fedora/QEMU run `qemu-20261125-093543.log` reports the D22-B, D22-C, D22-D and D22-E acceptance lines, including sleeping mutex ownership, recursive-acquire rejection, contention handoff, semaphore blocking/wakeup and bounded permit accounting. It also reports the HHDM 1 GiB demotion and alias protection, VM hardware protection, address-space/CR3 tests, TheLevel/CopperList/ELF/GPT checks, VirtIO-GPU surface lifecycle and presentation, xAPIC/IOAPIC PIT routing, Ring-3 FPU/AVX and syscall checks, 6,628 PIT ticks, 1,302 Ring-3 timer-driven switches, zero preemption failures, two sleep calls/wakeups, and one idle entry/IRQ wakeup. This is runtime evidence from the user's Fedora/QEMU build. AHCI detects the controller but no ready SATA ATA disk is attached.

**Verification boundary:** the bootstrap fast-path correction was included in the run above and D22-E is now accepted. The assistant environment does not have Cargo/rustc/QEMU, so later source packages are not represented as compiled or runtime-tested here.


## D22-F — condition variables and thread completion/join (runtime verified)

D22-F extends the D22-D/E blocking foundation without changing the Ring-3 ABI or enabling SMP:

- `KernelCondvar` provides `wait`, `wait_timeout`, `notify_one`, and `notify_all`. A waiter snapshots the condition sequence while holding a `KernelMutexGuard`, releases the mutex, and then waits on the sequence. A notification in the release-to-park interval changes the sequence, so the waiter takes the non-blocking fast path rather than losing the wakeup. The mutex is reacquired before a successful return.
- Timed condition waits accept 1–60,000 PIT ticks and use the existing absolute-deadline wake path. Each thread slot records whether its actual wake came from a queue notification or the PIT deadline scan, so a notification arriving after a timeout cannot retroactively change the result. If both are already observable before blocking, the changed condition sequence wins the fast path. Wait errors that occur after release return the reacquired guard where possible; a mutex reacquisition failure is surfaced separately.
- `kernel_threads::join(id)` waits for an Exited worker. Completion publication and joiner wakeup occur under the scheduler-table lock. A single joiner may claim a target; self-join, a second joiner, stale IDs, and duplicate joins are rejected. Bootstrap may join an already-Exited thread but cannot block waiting for a live one.
- `reap(id)` continues to require a non-current Exited slot and rejects reclamation while a join claim is pending. After successful join, the joiner can safely reap the target. If a joiner exits before reaping, its outstanding claims are released under the scheduler lock so another worker can collect the target. Existing D22-B/C/D/E tests retain their direct reap of already-Exited, unclaimed workers.
- Boot tests cover two condition waiters, notify-one followed by notify-all, predicate rechecking, mutex reacquisition/owner identity, PIT timeout, notification before timeout, join completion, competing joiners, self-join rejection, stale-ID rejection, and post-join reaping. The competing-join test parks the target on an explicit event gate so the claim/rejection ordering does not depend on PIT timing.

**Limits:** fixed-capacity and single-vCPU; condition variables and their mutexes must have static lifetime; one joiner per target; join returns no user-defined exit status because worker entries currently return `()`; no cancellation, detached-thread policy, priority inheritance, robust owner-death handling, condition-variable fairness guarantee, per-CPU completion queues, or SMP protocol. The completion queue is global and wakes all joiners to recheck their individual target state. No Ring-3 join ABI is added.

**Runtime acceptance (2026-11-25):** the user's complete Fedora 45/QEMU run `qemu-20261125-103031.log` confirms both D22-F tests and the complete earlier foundation. It reports:

```text
[KSYNC] PASS: Condition-variable sequence handoff, multiple waiters, notify-one/all, PIT timeout, notification-before-deadline, and mutex reacquisition verified.
[KTHREAD] PASS: Completion wait, single-joiner ownership, self-join rejection, stale-ID rejection, and post-join safe reaping verified.
```

The run also reports D22-B (12 total cooperative switches), D22-C (14 kernel timer switches, 4 deferred ticks, x87/SSE/AVX preservation), D22-D sequence waits/deadline sleep, D22-E mutex/semaphore contention, HHDM 1 GiB demotion and kernel alias protection, VM hardware write/NX/unmap enforcement, address-space/CR3 lifecycle, TheLevel/CopperList/ELF/GPT, VirtIO-GPU surface lifecycle/presentation and recovery, xAPIC/IOAPIC PIT routing, and Ring-3 scheduler/sleep/idle acceptance. Ring-3 totals: 6,597 PIT ticks, 1,296 timer-driven process switches, zero preemption failures, service to 2/2 processes, two sleep calls and two deadline wakeups, one idle entry and one IRQ wakeup. The kernel reaches permanent idle. AHCI controller `8086:2922` is detected but no ready SATA ATA disk is attached in this QEMU configuration.

The line `worker 23 could not join target 21: Kernel thread already has a joiner` is the expected rejection of the competing joiner; it is followed by the D22-F join PASS line. D22-F is therefore runtime verified, not merely source implemented.

**D22-F compiler correction (2026-11-25):** the first Fedora build exposed a missing `T: 'static` bound on `KernelCondvarWaitError<T>` and the two condition-wait methods that carry a `KernelMutexGuard<'static, T>`. The enum and methods now state that bound explicitly. The same correction pass removed the redundant `.intel_syntax noprefix` directive (Intel syntax is the default for `global_asm!`) and cleaned the seven non-fatal warnings reported in that build: nested `unsafe` in the HHDM smoke test, unnecessary `unsafe` around safe CPUID/`addr_of!` calls, and unnecessary `mut` bindings in TheLevel/process tests. The reported missing `aera-os.iso` was downstream: `scripts/mkiso.sh` stopped at the Rust compile error before reaching ISO assembly, so `run-qemu.sh` had no ISO to boot. This correction is source-only until a fresh successful Fedora build and QEMU run.

### D22-F compile correction follow-up

The first compile-fix package removed an unnecessary `mut` from the process
lifecycle self-test's full-table rejection branch. That binding must remain
mutable because `AddressSpace::destroy()` mutates the address-space value.
Restored `mut` only for `Err((mut space, "Process table is full"))`; the
separate generic error branch remains unchanged. This is a compiler-diagnostic
correction, not a runtime verification. Rebuild and QEMU acceptance remain
pending on the target Fedora environment.


### D22-F runtime finding and join-test correction (2026-11-25)

The user's `qemu-20261125-100947.log` confirms the ISO built and booted, and the D22-B/C/D/E acceptance lines plus the D22-F condition-variable acceptance line all passed. The first join test then reported a combined failure for completion, single-joiner, self-join, stale-ID, or safe-reap checks. The test did not expose which subcondition failed.

The source correction makes the join test deterministic: the target now parks on a dedicated static event gate; the bootstrap context waits until the target and one joiner are blocked and the competing joiner has been rejected; only then does it release the target. It also releases any outstanding join claims owned by a thread when that joiner exits before reaping, preventing abandoned claims from permanently pinning an Exited target. Diagnostic counters are emitted if acceptance still fails. This correction is source-only until a new Fedora 45 build and QEMU run verifies the join PASS line.

D22-F join diagnostic follow-up (2026-11-25): the next QEMU run reached the target gate (`target_waiters=1`) but ended setup with `completion_waiters=0`, `success=0`, `rejected=4`, `failures=0`, `active_workers=1`, and bootstrap `current=0`. Thus the target ran and parked, but neither joiner remained waiting; both joiner paths rejected the target join. The log does not include the underlying `join()` error string, so the exact return path was not yet proven.

The next source revision stages the test explicitly: spawn the target and yield until it parks; spawn the first joiner and yield until it blocks on completion; spawn the competing joiner and yield to it; then yield once more so the first joiner can re-check the spurious completion notification and park again. Join failures now print the exact `join()` error. This addresses the proposed explicit-yield test sequencing.

Scheduler note: `spawn()` already publishes a slot as `KernelThreadState::Ready` under the scheduler-table lock. This implementation does not have a separate run-queue object; `ThreadTable::next_ready()` scans the fixed slot table for Ready workers. The new test documents and checks that existing design rather than adding a redundant queue. This is source-only until a fresh Fedora 45 build and QEMU run verifies the join PASS line.

D22-F join correction: the join path snapshots the caller's IF state before acquiring the IRQ-save scheduler lock. Checking IF while holding that lock was invalid because lock acquisition deliberately disables interrupts, causing every live-target join to be rejected. The saved pre-lock state is consulted only when the target is still running and the caller would need to block; joining an already-Exited target remains nonblocking. The staged-yield test retains its explicit target/first-joiner/competing-joiner dispatch sequence. The user's `qemu-20261125-103031.log` now verifies the condition-variable and thread-join PASS lines; D22-F is accepted.


## D23-A — CPU-local data substrate (runtime verified, 2026-11-25)

D23-A introduces the first explicit CPU-local data model while preserving the
verified single-vCPU boot and scheduler configuration:

- New `kernel/src/cpu.rs` defines an eight-slot, fixed-capacity, 64-byte-aligned
  `CpuLocal` registry. Each record reserves logical/APIC identity, preemption
  depth, lock-rank state, interrupt nesting, current kernel-thread/process IDs,
  kernel stack top, FPU owner, and per-CPU scheduler tick accounting.
- The bootstrap CPU is identified with CPUID leaf 1's initial APIC ID and
  published as logical CPU 0. The registry exposes bounded lookup and online
  count; only slot 0 is initialized and published.
- `sync.rs` now stores `PreemptGuard` nesting and lock-rank tracking in the
  current `CpuLocal`, rather than module-global atomics. The existing IRQ-save
  lock semantics, rank ordering, and IF restoration behavior are unchanged.
- Boot diagnostics and a structural self-test verify BSP identity, registry
  bounds, one-CPU publication, and clean synchronization state.

**Runtime acceptance (2026-11-25):** the user's Fedora 45/QEMU run
`qemu-20261125-104317.log` reports:

```text
[CPU] BSP local record online: logical_id=0, APIC ID=0, online CPUs=1
[CPU] PASS: Fixed-capacity CPU-local registry and bootstrap identity verified; AP startup remains disabled.
[SYNC] PASS: Nested preemption guards, IRQ-state restoration, lock ownership and lock-order checks verified.
```

The same run passes D22-B through D22-F, HHDM/VM hardware protection,
address-space creation/switch/destruction/reclamation, TheLevel, CopperList,
ELF/GPT, VirtIO-GPU resource and surface lifecycle, xAPIC/IOAPIC PIT routing,
Ring-3 extended-state/syscall/scheduler/sleep/idle tests, and reaches permanent
kernel idle. It reports 6,609 PIT ticks, 1,298 Ring-3 timer-driven switches,
zero preemption failures, service to 2/2 processes, two sleep calls/wakeups,
and one idle entry/IRQ wakeup. AHCI detects controller `8086:2922` but no ready
SATA ATA disk is attached in this QEMU run.

**Important boundary:** D23-A is a CPU-local storage substrate, not SMP
support. Only the BSP record is published; AP records are reserved but not
initialized, AP startup is not implemented, and `run-qemu.sh` remains
`-smp 1`. Interrupt nesting, scheduler ownership, TSS/RSP0, FPU ownership,
process-manager state, timer state, and shared device/resource registries have
not yet been migrated to CPU-local or SMP-safe ownership. No claim of
multicore safety is made.

**Verification boundary:** this runtime result is from the user's Fedora/QEMU
log. The assistant environment does not have Cargo/rustc/QEMU and does not
claim to have independently compiled or booted the package.

## D23-B — GS-based current-CPU selection (runtime verified, 2026-11-25)

D23-B replaces the hot-path `CURRENT_CPU` pointer lookup with a direct GS-base
self-pointer while retaining the BSP-only execution model:

- `CpuLocal.self_pointer` is the first field at offset zero. The BSP record
  initializes it to its own static address.
- After GDT/TSS setup, `install_gs_base()` clears CR4.FSGSBASE, writes the
  CpuLocal address to `IA32_GS_BASE`, sets `IA32_KERNEL_GS_BASE` to zero, and
  verifies MSR/CR4 readback while maskable interrupts remain disabled.
- `cpu::current()` uses `GS:[0]` after the GS base is validated. The original
  static pointer remains only as a pre-install bootstrap fallback.
- Synchronization self-tests now run after GS installation, so preemption
  depth and lock-rank accesses exercise the GS-selected CpuLocal record.
- Boot tests verify the GS self pointer, logical CPU identity, APIC identity,
  MSR readback, and disabled user-mode FSGSBASE capability.

**GS/privilege contract:** this milestone deliberately does not execute
`SWAPGS`. The kernel GS base remains the protected CpuLocal pointer in both
CPL0 and CPL3; user mode cannot read the supervisor-only CpuLocal mapping,
cannot execute privileged WRMSR, and cannot use RDFSBASE/WRFSBASE/RDGSBASE/
WRGSBASE because CR4.FSGSBASE is kept clear. User GS is therefore reserved by
the AERA ABI; future user TLS must use FS. This avoids the NMI-sensitive
SWAPGS entry/exit window rather than claiming a partially audited transition
is safe. Interrupt stubs are unchanged and always enter with the kernel GS
base already active. Before enabling FSGSBASE or allowing user GS customization,
AERA must implement and test a fully audited, NMI-safe SWAPGS protocol for
interrupt, exception, and syscall paths.

**Runtime acceptance (2026-11-25):** the user's Fedora 45/QEMU run
`qemu-20261125-105254.log` reports:

```text
[CPU] PASS: GS-based CPU-local selection verified; user GS override disabled and SWAPGS intentionally unused.
[SYNC] PASS: Nested preemption guards, IRQ-state restoration, lock ownership and lock-order checks verified.
```

The same run passes D22-B through D22-F, VM/HHDM protection, address-space
lifecycle, TheLevel/CopperList, VirtIO-GPU recovery and surface tests,
xAPIC/IOAPIC PIT routing, Ring-3 extended-state/syscall/scheduler/sleep/idle
tests, and reaches permanent kernel idle. It reports 6,619 PIT ticks, 1,302
Ring-3 timer-driven switches, zero preemption failures, service to 2/2
processes, two sleep calls/wakeups and one idle entry/IRQ wakeup. AHCI detects
the controller but no ready SATA ATA disk is attached.

**Limits:** BSP only, one online CPU, no AP startup, no per-CPU TSS/RSP0,
interrupt-depth accounting, scheduler ownership, FPU ownership, process-manager
or resource-registry migration, no cross-core locks, and no SMP claim. `-smp 1`
remains mandatory. D23-B is runtime accepted on the user's Fedora/QEMU log;
the assistant environment does not independently compile or boot the source.



## D23-C — Per-CPU interrupt-entry and TSS/RSP0 ownership (runtime verified, 2026-11-25)

D23-C establishes per-logical-CPU GDT/TSS storage, a dedicated 16 KiB RSP0
stack and 16 KiB IST1 double-fault stack per CPU slot, CPU-local RSP0 tracking,
and common interrupt-entry nesting diagnostics. Only the BSP's GDT/TSS is
loaded; the other seven slots are reservations. The common dispatcher uses an
RAII depth guard for balanced entry/exit accounting. This does not mean that
maskable interrupts are nested under interrupt gates, which clear IF.

The first Fedora build exposed a linker symbol error: `exception_dispatch` was
referenced by assembly but `#[no_mangle]` had been mistakenly attached to the
`InterruptDepthGuard` struct. The correction moved `#[no_mangle]` onto the
`pub extern "C" fn exception_dispatch` entry point. The corrected build linked
and booted successfully.

**Runtime acceptance:** the user's Fedora 45/QEMU run
`qemu-20261125-125111.log` reports:

```text
[CPU] PASS: Per-CPU GDT/TSS and dedicated 16 KiB RSP0 stack ownership verified.
[CPU] PASS: Per-CPU interrupt-entry nesting and balanced exit accounting verified.
```

The same run passes D22-B through D22-F, D23-A/B, HHDM and W^X protections,
address-space/CR3 lifecycle, TheLevel/CopperList, VirtIO-GPU resource and
surface lifecycle/recovery, xAPIC/IOAPIC timer routing, Ring-3 extended-state,
syscall, scheduler, sleep/wakeup and idle tests. It records 8,065 PIT ticks,
1,590 timer-driven Ring-3 process switches, zero preemption failures, service
to 2/2 processes, two sleep calls/wakeups and one idle entry/IRQ wakeup, then
reaches permanent kernel idle. AHCI detects controller `8086:2922` but no ready
SATA ATA disk is attached.

**Limits:** BSP only, one online CPU, no AP startup, no cross-core locks, no
per-CPU scheduler/process/device-registry migration and no SMP claim.
`-smp 1` remains mandatory.

## D23-D — Per-CPU interrupt extended-state scratch (runtime verified, 2026-11-25)

D23-D removes the single global interrupt XSAVE scratch image and global
restore selector. They are now part of each `CpuLocal` record and are addressed
from the common interrupt entry using the protected GS base:

- Four 4 KiB-aligned `FpuState` scratch slots are reserved per CPU. The common
  assembly entry increments a CPU-local nesting depth before saving x87/SSE/AVX
  state, selects a distinct slot for each nesting level, and decrements the
  depth only after the selected context has been restored. A fifth nested entry
  halts rather than overwriting an outer frame.
- The Rust dispatcher copies the interrupted state from the current CPU's
  active scratch slot into the owning Ring-3 process or kernel-thread image.
- The selected resume-image pointer is stored in the current `CpuLocal` and
  loaded with a GS-relative access by both the common ISR return path and
  `aera_resume_frame`.
- Compile-time offset assertions bind the Rust `repr(C)` layout to the assembly
  offsets. Boot-time checks verify all four slots are aligned, contiguous,
  non-overlapping, and that the GS-relative restore selector round-trips.

The first QEMU run passed the new four-slot structural diagnostic but exposed
a regression in the existing D22-C kernel-worker timer-preemption/XSTATE test.
The cause was an assembly mode-selection error: the scratch offset in RAX is
zero for slot 0, and the code tested that offset instead of the immutable
`AERA_XSAVE_ENABLED` flag. Consequently the first-level save used FXSAVE while
the restore used XRSTOR. The follow-up source reloads the feature flag after
address calculation, ensuring matching save/restore formats. A fresh build and
full QEMU regression run are required before acceptance.

The XSAVE/XCR0 feature mask remains a boot-wide immutable policy in this
iteration; AP feature negotiation and per-CPU XCR0 differences are not yet
implemented. Four-deep scratch nesting protects the FPU images from nested
common entries, but does not claim that every exception/NMI handler, kernel
service, or stack path is generally NMI-safe. The common IDT, scheduler, process
manager, timer state and device/resource registries remain outside a full SMP
contract.

**Runtime acceptance:** the first Fedora/QEMU run exposed a save/restore mode
mismatch at nesting slot zero: its offset was zero and had incorrectly been
used as the XSAVE feature selector. The follow-up source uses the immutable
`AERA_XSAVE_ENABLED` flag for both save and restore. The user's subsequent run
`qemu-20261125-131530.log` confirms:

```text
[FPU] PASS: Per-CPU nested interrupt XSAVE slots and GS-relative restore selector verified (4 levels).
[KTHREAD] PASS: CPL0 timer preemption, deferred PreemptGuard handling, and per-thread x87/SSE/AVX preservation verified (14 timer switches, 4 deferred ticks).
```

D22-B through D22-F, D23-A through D23-C, HHDM/W^X, address-space/CR3,
TheLevel/CopperList, VirtIO-GPU resource/surface/recovery, xAPIC/IOAPIC,
Ring-3 extended-state/syscall/preemption/sleep/idle tests all pass. The run
records 7,437 PIT ticks, 1,464 Ring-3 timer-driven switches, zero timer
preemption failures, service to 2/2 processes, two sleep calls/wakeups and one
idle entry/IRQ wakeup, then reaches permanent kernel idle. AHCI detects the
controller but no ready SATA ATA disk is attached. D23-D is runtime accepted
from the user's Fedora 45/QEMU evidence; the assistant did not independently
compile or boot it. Keep `-smp 1`.


## D23-E — Per-CPU execution-owner and active-stack tracking (runtime verified, 2026-11-25)

D23-E migrates the *currently executing context identity* and active kernel
stack top into the GS-selected `CpuLocal` record. It does not yet migrate the
scheduler tables or enable APs.

### Implementation

- `CpuLocal.current_process` and `CpuLocal.current_kernel_thread` now form an
  exclusive execution-owner tuple: `(PID, 0)` for a Ring-3 process, `(0, TID)`
  for a managed kernel worker, and `(0, 0)` for bootstrap/idle. Publishing one
  owner clears the other.
- `cpu::validate_execution_context()` checks the owner tuple and the active
  `kernel_stack_top` mirror against the expected stack. `gdt::set_ring0_stack_top`
  already updates both the current BSP TSS.RSP0 and this CPU-local mirror.
- `ProcessManager::mark_running` publishes the selected PID;
  `detach_current` clears the process owner. The public current-PID accessor
  cross-checks the CPU-local PID against the process manager. Process launch,
  yield, sleep, idle wake, timer preemption and exit transitions validate the
  selected PID and stack after installing RSP0.
- Kernel-thread cooperative yield, blocking/wakeup, exit and timer preemption
  publish the selected TID and update TSS.RSP0 to the selected worker stack.
  The bootstrap stack top is captured after GDT/TSS initialization and restored
  whenever the bootstrap context is selected. `current_thread_id()` now reads
  the CPU-local TID and cross-checks it against the kernel-thread table.
- Boot acceptance checks the empty bootstrap owner and initial RSP0. Worker
  tests check that their CPU-local TID and TSS stack match their private stack;
  the return-to-bootstrap test checks that owner and stack are restored.

### Runtime acceptance (2026-11-25)

The user's Fedora 45/QEMU run `qemu-20261125-133753.log` reports:

```text
[CPU] PASS: CPU-local bootstrap owner and TSS.RSP0 execution-context tuple verified.
[KTHREAD] PASS: CPL0 timer preemption, deferred PreemptGuard handling, and per-thread x87/SSE/AVX preservation verified (13 timer switches, 5 deferred ticks).
[KTHREAD] PASS: Sequence wait queues, lost/duplicate-wakeup protection, blocked-thread teardown rejection, and PIT deadline sleep/wakeup verified.
[KSYNC] PASS: Sleeping mutex ownership, recursive-acquire rejection, contention handoff, semaphore blocking/wakeup, and bounded permit accounting verified.
[KSYNC] PASS: Condition-variable sequence handoff, multiple waiters, notify-one/all, PIT timeout, notification-before-deadline, and mutex reacquisition verified.
[KTHREAD] PASS: Completion wait, single-joiner ownership, self-join rejection, stale-ID rejection, and post-join safe reaping verified.
```

The same run passes D22-B through D22-F, D23-A through D23-D, HHDM/W^X,
address-space and CR3 lifecycle, TheLevel/CopperList, VirtIO-GPU resource,
surface and recovery tests, xAPIC/IOAPIC timer routing, Ring-3 extended-state,
syscall, preemption, sleep/wakeup and idle tests. It records 7,557 PIT ticks,
1,488 timer-driven Ring-3 switches, zero preemption failures and service to
2/2 processes, then reaches permanent kernel idle. AHCI detects the controller
but no ready SATA ATA disk is attached. D23-E is runtime accepted from the
user's Fedora 45/QEMU evidence; the assistant did not independently compile or
boot it.

### Boundaries

This is still a single-vCPU ownership migration, not an SMP scheduler. The
process manager, kernel-thread table, run-state selection, wait queues, timer
state, interrupt controller and device/resource registries remain global or
single-core-owned. Only the BSP GDT/TSS is loaded; no AP startup, IPI, remote
TLB shootdown, cross-core locking or concurrent run queues are included. Keep
QEMU at `-smp 1`. D23-E is runtime verified on the user's Fedora 45/QEMU run;
that evidence does not establish SMP safety or physical-hardware compatibility.


## D23-F — Per-CPU timer and scheduler-quantum accounting (runtime verified, 2026-11-25)

D23-F moves CPU-local scheduling counters out of module-global state and into
the GS-selected `CpuLocal`: delivered local scheduler ticks, five-tick quantum
progress, successful preemptions and failed preemption attempts. The global
PIT tick counter remains the authoritative monotonic timebase for absolute
sleep and timeout deadlines. On the current one-vCPU system, every IRQ0
updates both the global clock and the BSP local tick mirror.

The timer quantum and preemption accessors now operate on `CpuLocal`. A boot
probe verifies local tick/global clock equality and bounded quantum progress.
The final scheduler report emits the CPU-local accounting tuple and requires
local tick, preemption and failure counts to match the current BSP totals.
These equality checks are deliberately single-CPU assertions; before AP startup
they must become a per-CPU aggregation model.

**Expected diagnostics:**

```text
[CPU] PASS: Per-CPU PIT tick mirror and bounded scheduler quantum accounting verified.
[CPU] PASS: Per-CPU scheduler ticks, quantum state and preemption counters match the BSP scheduler totals.
```

**Runtime acceptance (2026-11-25):** the user's complete Fedora 45/QEMU run
`qemu-20261125-134455.log` confirms both diagnostics. It reports 7,238 PIT
ticks, 1,425 timer-driven Ring-3 switches, zero preemption failures, CPU-local
ticks=7,238, quantum progress 4/5, local preemptions=1,425 and failures=0.
Both Ring-3 processes received timer service and the run reached permanent
kernel idle. D22-B through D22-F and D23-A through D23-E regressions remain
green. AHCI detects the controller but no ready SATA ATA disk is attached.
D23-F is runtime accepted from the user's Fedora/QEMU evidence; the assistant
did not independently compile or boot it. See
`doc/D23-PER-CPU-SCHEDULER-ACCOUNTING.md`.


## D23-G — Per-CPU idle stack and idle-transition accounting (runtime verified, 2026-11-25)

D23-G removes the single global idle stack and idle transition counters.
Every fixed `CpuLocal` slot now contains its own permanently allocated,
16-byte-aligned 16 KiB idle stack plus local idle-entry and idle-wakeup
counters. `process::idle_stack_top()` resolves through the GS-selected current
CPU record. The synthetic idle interrupt frame is built on that CPU's stack;
when the idle loop is interrupted and a Ready process is selected, the
existing TSS.RSP0/CPU-local execution-owner transition is retained.

The boot self-test checks the size, alignment and pairwise non-overlap of all
eight reserved idle stacks. Idle-entry and idle-wakeup accounting now reads
and writes the current `CpuLocal`, rather than module-global atomics. The
single-vCPU runtime summary remains numerically equivalent to the previous
counters.

**Runtime acceptance (2026-11-25):** the user's complete Fedora 45/QEMU run
`qemu-20261125-205105.log` reports the per-CPU idle-stack PASS diagnostic,
then passes no-runnable-process idle dispatch and IRQ wakeup. The same run
passes the D22-B through D22-F and D23-A through D23-F regressions, with 8,032
PIT ticks, 1,583 timer-driven Ring-3 switches, zero preemption failures and
service to both Ring-3 processes. The VirtIO-GPU timeout and malformed-response
fault-injection paths recover successfully. AHCI detects the controller but no
ready SATA ATA disk is attached. D23-G is runtime accepted from user-supplied
QEMU evidence; it was not independently compiled or booted in this environment.

**Limits:** this reserves private idle stacks and counters but does not create
per-CPU run queues, AP idle loops, AP startup, IPI handling, remote wakeups,
per-CPU process/kernel-thread ownership, or SMP-safe scheduler locking. The
existing process and kernel-thread schedulers remain single-core structures.
Keep QEMU at `-smp 1`. The D22-B through D22-F and D23-A through D23-G suite
must remain green in the user's next complete Fedora 45/QEMU run. This source
snapshot has not been compiled or booted in the assistant environment.


## D23-H — Per-CPU idle-stack guard integrity (runtime verified, 2026-11-25)

D23-H surrounds each 16 KiB CPU-local idle stack with independent low- and
high-boundary canary words. The usable stack bounds now refer only to the byte
array; guard storage is excluded from the stack pointer range. The low guard
protects against downward stack overflow, while the high guard detects writes
past the initial stack top. The complete storage region, including both guards,
is used for the pairwise non-overlap test across all eight reserved CPU slots.

The idle-stack top accessor returns an invalid zero value if either guard is
damaged. Existing idle-transition paths pass that value to the TSS.RSP0 setter,
which rejects zero, preventing a corrupted stack from being installed. The boot
self-test validates every CPU slot's usable size, alignment, guard layout and
canary values. It also deliberately corrupts and restores one low and one high
BSP canary to prove both detection paths.

**Expected diagnostic:**

```text
[CPU] PASS: Per-CPU 16 KiB idle stacks are distinct, aligned and guard-protected; low/high canary detection verified.
```

**Runtime acceptance (2026-11-25):** the user's complete Fedora 45/QEMU run
`qemu-20261125-210728.log` prints the D23-H guard diagnostic and reaches
permanent kernel idle. The same run passes D22-B through D22-F and D23-A
through D23-G, with 7,482 PIT ticks, 1,472 timer-driven Ring-3 switches, zero
preemption failures, and timer service for both processes. D23-H is runtime
accepted from user-supplied QEMU evidence; it was not independently compiled
or booted in this environment.

**Limits:** canaries detect boundary corruption when checked; they are not
hardware guard pages and cannot guarantee detection of arbitrary in-bounds
stack corruption. No AP startup, per-CPU run queues, remote wakeups, IPI
handling, or SMP-safe scheduler locking is introduced. Keep QEMU at `-smp 1`.
See `doc/D23-PER-CPU-IDLE-STACK-GUARDS.md`.


## D23-I — Guarded per-CPU RSP0 and double-fault IST stacks (runtime verified, 2026-11-25)

D23-I extends D23-H's stack-boundary integrity model to both privileged stacks
owned by each CPU-local GDT/TSS slot: the bootstrap privilege stack selected by
TSS.RSP0 and the dedicated double-fault IST1 stack. Each 16 KiB usable stack is
surrounded by independent low/high canary pairs. Stack-top calculations exclude
guard storage; GDT/TSS setup refuses a stack whose canaries are already damaged.

The GDT self-test validates all eight reserved CPU slots for stack size,
alignment, guard placement, canary integrity and pairwise non-overlap across
RSP0 and IST storage. It verifies the live BSP TSS.RSP0 and IST1 values against
their usable stack tops, and deliberately corrupts/restores low and high
canaries on both BSP stacks to prove detection. Only the BSP GDT/TSS is loaded;
other slots remain reservations, not online processors.

**Expected diagnostic:**

```text
[CPU] PASS: Per-CPU RSP0 and double-fault IST stacks are distinct, aligned and guard-protected; low/high canary detection verified.
```

**Build correction:** the first D23-I package used an inline-const array
repetition expression that attempted to capture the `low` and `high` function
parameters inside an anonymous const block. Rust correctly rejected those
captures with E0435. The corrected initializer constructs each atomic
explicitly. The user's subsequent complete QEMU run `qemu-20261125-214845.log`
compiled and booted successfully and printed the expected D23-I diagnostic.
It also passed the D22-B through D22-F and D23-A through D23-H regression suite,
with 6,686 PIT ticks, 1,316 timer-driven Ring-3 switches, zero preemption
failures, and service to both Ring-3 processes. Runtime acceptance is based on
user-supplied QEMU evidence; it was not independently compiled or booted here.

**Limits:** canaries are software boundary sentinels, not unmapped hardware
guard pages. They detect boundary damage when checked and do not prevent every
possible overflow. This milestone does not add AP startup, per-CPU scheduler
run queues, IPI handling, remote TLB shootdown, or SMP-safe scheduler/device
synchronization. Keep QEMU at `-smp 1`. The corrected source snapshot still
requires user-side compilation and runtime verification. See
`doc/D23-PER-CPU-PRIVILEGE-STACK-GUARDS.md`.


## D23-J — Runtime stack-guard enforcement (runtime verified, 2026-11-25)

D23-J makes the D23-H/D23-I canaries part of the live stack policy rather than
only boot-time diagnostics. `gdt::validate_runtime_stack_guards()` validates
the current CPU's reserved RSP0, double-fault IST1 and idle-stack canaries,
and checks that the TSS IST1 still points to the guarded IST stack.
`set_ring0_stack_top()` validates the reserved stack guards before changing
TSS.RSP0, and double-fault IST setup validates the current guard state before
installing IST1. The common exception/IRQ dispatcher validates the guards at
every entry and halts on detected corruption before proceeding with interrupt
processing. The GDT self-test now corrupts and restores each low/high canary
and verifies that the same runtime policy function rejects the damaged state.

**Expected diagnostic:**

```text
[CPU] PASS: Per-CPU RSP0, double-fault IST and idle stack guards reject corruption at runtime stack-switch and interrupt-entry boundaries.
```

**Limits:** canaries are software sentinels, not hardware guard pages; checks
only detect corruption at defined validation points. A double fault caused by
stack exhaustion may occur before a normal dispatcher can inspect the canaries.
This remains a single-vCPU milestone; AP startup, per-CPU run queues, IPI
handling, remote TLB shootdown and SMP-safe scheduler/device synchronization
are not introduced. Keep QEMU at `-smp 1`. The user QEMU run `qemu-20261125-215816.log` printed the expected runtime
stack-guard diagnostic and reached permanent kernel idle. It also retained the
D22-B through D22-F and D23-A through D23-I passes, with 6,639 PIT ticks,
1,305 timer-driven Ring-3 switches, zero preemption failures, and service for
both processes. AHCI was detected but no ready SATA ATA disk was attached.
D23-J is accepted as runtime verified. See
`doc/D23-RUNTIME-STACK-GUARD-ENFORCEMENT.md`.


## D23-K — Complete runtime stack-policy cross-checks (runtime verified, 2026-11-25)

D23-K tightens D23-J's runtime policy in two ways. First, every nonzero
TSS.RSP0 must be 16-byte aligned and must match the current CPU-local active
kernel-stack top; IST1 must remain aligned and point to the reserved guarded
double-fault stack. This detects a corrupted TSS stack pointer rather than
merely checking that it is nonzero. Second, the GDT self-test now corrupts and
restores both idle-stack guard boundaries and proves that the same
`validate_runtime_stack_guards()` policy used on live interrupt entry rejects
them. D23-H had tested idle canaries locally, but D23-J's policy self-test had
not yet exercised idle canaries through the shared policy function.

**Expected diagnostic:**

```text
[CPU] PASS: Runtime stack policy rejects RSP0, IST1 and idle-stack guard corruption; TSS.RSP0 alignment and CPU-local active-stack agreement verified.
```

**Limits:** this remains software-canary enforcement, not hardware guard pages;
checks occur at defined validation boundaries and cannot prevent every stack
overflow. It remains single-vCPU only. Keep QEMU at `-smp 1`; AP startup,
per-CPU scheduler queues, IPI handling and remote TLB shootdown are not added.
The Fedora/QEMU run `qemu-20261125-220313.log` printed the expected D23-K
diagnostic, retained the D22-B through D22-F and D23-A through D23-J regression
passes, and reached permanent kernel idle with 6,642 PIT ticks, 1,306
timer-driven Ring-3 switches and zero preemption failures. Both Ring-3 processes
received timer service. AHCI was detected but no ready SATA ATA disk was attached.
D23-K is accepted as runtime verified. See
`doc/D23-RUNTIME-STACK-POLICY-CROSSCHECKS.md`.


## D23-L — Transactional TSS.RSP0 stack switching (runtime verified, 2026-11-25)

D23-L turns `gdt::set_ring0_stack_top()` into a local interrupt-masked
transaction. It validates the old guarded stack policy, snapshots the previous
TSS.RSP0 and CPU-local active-stack mirror, publishes the candidate to both,
reads both back, and restores the previous pair if readback or post-commit
policy validation fails. The caller's original IF state is restored on all
ordinary return paths. A boot self-test rejects zero and unaligned candidates
without mutating the active tuple, then republishes the current valid top to
exercise the successful write/readback path.

**Expected diagnostic:**

```text
[CPU] PASS: TSS.RSP0 stack switches commit with interrupts masked, read back both TSS and CPU-local state, and reject invalid candidates without changing the active tuple.
```

**Limits:** the routine requires an already mapped, writable, live, aligned
stack; it does not validate allocation lifetime or the full stack range. This
remains single-vCPU only. Keep QEMU at `-smp 1`. AP startup, remote stack
publication and SMP synchronization are not introduced. Build and QEMU
verification were completed by the user's Fedora/QEMU run
`qemu-20261125-221110.log`. The log prints the expected D23-L diagnostic,
retains D22-B through D22-F and D23-A through D23-K PASS results, and reaches
permanent kernel idle. It reports 6,623 PIT ticks, 1,302 timer-driven Ring-3
switches, zero preemption failures, timer service for both processes, two
sleep calls/two deadline wakeups, and one idle entry/IRQ wakeup. The CPU-local
scheduler counters match the BSP totals. VirtIO-GPU timeout and malformed
response recovery, repeated submissions, primary presentation, process-surface
creation/destruction and backing reclamation also pass. AHCI controller
`8086:2922` is detected, but this run has no ready SATA ATA disk attached.
D23-L is accepted as runtime verified from user-supplied QEMU evidence; this
environment did not independently build or boot it. See
`doc/D23-RSP0-TRANSACTIONAL-STACK-SWITCH.md`.
