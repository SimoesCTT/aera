================================================================================
AERA COMMERCIAL RELEASE — SANITIZED RUNTIME VERIFICATION LOG
Artifact ID: AERA-LOG-D23-001
Target: x86_64-unknown-none (UEFI / OVMF / Limine 8.7.0)
QEMU Configuration: Q35, -cpu max, -smp 1 (Single-Core Deterministic Mode)
================================================================================

Limine 8.7.0 (x86-64, UEFI)
Loading executable `boot():/boot/aera-kernel`...
========================================
  AERA   REDUCED PRIVILEGE FOUNDATION
========================================
[CPU] BSP local record online: logical_id=0, APIC ID=0, online CPUs=1
[CPU] PASS: Fixed-capacity CPU-local registry and bootstrap identity verified; AP startup remains disabled.
[GDT] Configuring per-CPU double-fault stacks and TSS/RSP0...
[GDT] Loading BSP GDT and TSS...
[GDT] Initialized.
[CPU] Installing GS-base CpuLocal pointer and clearing CR4.FSGSBASE...
[CPU] PASS: GS-based CPU-local selection verified; user GS override disabled and SWAPGS intentionally unused.
[CPU] PASS: Per-CPU GDT/TSS and dedicated 16 KiB RSP0 stack ownership verified.
[CPU] PASS: Per-CPU 16 KiB idle stacks are distinct, aligned and guard-protected; low/high canary detection verified.
[SYNC] PASS: Nested preemption guards, IRQ-state restoration, lock ownership and lock-order checks verified.
[CAPABILITY] PASS: Rights, owner isolation, revocation and slot reuse verified.
[FPU] XSAVE enabled: XCR0=0x7, area=832 bytes, mask=0x7, 64-byte aligned.
[FPU] AVX/YMM state enabled; AVX-512 and other XSTATE components remain disabled.
[FPU] PASS: Per-process architectural extended-state management initialized.
[FPU] PASS: Per-CPU nested interrupt XSAVE slots and GS-relative restore selector verified (4 levels).
[KTHREAD] Per-context x87/SSE/AVX state images initialized.
[IDT] Installing CPU exception handlers...
[IDT] Initialized: CPU exceptions, PIC IRQ0 (vector 0x20), and syscall vector 0x80.
[CPU] PASS: Per-CPU interrupt-entry nesting and balanced exit accounting verified.
[HHDM] Direct-map offset: 0xffff800000000000
[HHDM] Physical address translation ready.
[MEMORY] Limine usable RAM: 247 MiB
[PMM] Allocatable memory: 246 MiB (63210 frames)
[PMM] Physical frame allocator initialized.
[PMM] PASS: Invalid frame releases rejected.
[PMM] PASS: Immediate double-free rejected.
[PMM] PASS: Released frame safely reused.
[PMM] PASS: Atomic batch-release tests completed.
[LIMINE] PASS: Base revision 2 accepted; request delimiters are authoritative and RSDP pointers use HHDM semantics.
[ACPI] RSDP recovered from EFI ACPI 2.0 configuration table.
[ACPI] MADT validated: LAPIC=0xfee00000, IOAPIC=0xfec00000, IOAPIC GSI base=0, IRQ0 GSI=2, enabled CPUs=1
[ACPI] PASS: RSDP, root table and MADT topology validated; CPUs=1, MADT flags=0x1, APIC routing not yet enabled.
========== AERA VIRTUAL MEMORY & PROTECTION ==========
[PROCESS] Permanent process table accessible: 0/8 slots occupied.
[HHDM] Physical memory read/write verified.
[VM] Upper-half PML4 supervisor policy verified (2 firmware entries hardened).
[ASPACE] Permanent kernel root captured.
[VM] PAT layout installed and verified (Uncacheable device-memory at PAT index 3).
[VM] EFER.NXE enabled.
[VM] CR0.WP enabled.
[VM] HHDM direct map marked non-executable.
[VM] HHDM NX permission verified.
[VM] Demoted HHDM 1 GiB leaf at PA=0x0000000000000000 into 512 equivalent 2 MiB leaves.
[VM] Kernel text and rodata HHDM aliases are read-only and NX.
[VM] Kernel data and BSS HHDM aliases remain writable and NX.
[VM] Hardware write protection verified (#PF error_code=0x3).
[VM] NX fault recovery verified (#PF error_code=0x11).
[VM] 4 KiB unmapping verified (#PF error_code=0x2).
========== AERA ADDRESS SPACE & CR3 LIFECYCLE ==========
[ASPACE] Permission matrix passed: RO/NX, RW/NX, RO/X; W+X rejected.
[ASPACE] Empty page-table hierarchy reclaimed (PT/PD/PDPT).
[ASPACE] PASS: Independent PML4 created and verified.
[ASPACE] PASS: CR3 address-space switching verified.
[ASPACE] PASS: Address-space destruction verified.
[ASPACE] PASS: Complete address-space reclamation verified.
========== THELEVEL, COPPERLIST & STORAGE PARSERS ==========
[THELEVEL] PASS: Buffer ownership transitions and failure recovery verified.
[COPPERLIST] PASS: Command validation, capacity, batching and completion verified.
[THELEVEL] PASS: Page-backed resource lifecycle, ownership, bounds and stale-handle checks verified.
[ELF] PASS: Header, truncation and W^X validation tests passed.
[GPT] PASS: EFI partition found: LBA 2048..131038 (128991 sectors).
========== VIRTIO-GPU & ACCELERATOR ISOLATION ==========
[PCI] VirtIO-GPU 1af4:1050 at 00:02.0
[VIRTIO] PCI capabilities discovered; memory decoding enabled; bus mastering confirmed disabled before DMA setup.
[VIRTIO] VERSION_1 accepted; status=0x0b
[VIRTIO] PASS: Queue DMA memory allocated, zeroed and address registers verified.
[VIRTIO-TEST] PASS: Malformed descriptor IDs, lengths, and response types rejected.
[GPU-RESOURCES] PASS: Generation handles, owner isolation, dimensions and stale-handle rejection verified.
[VIRTIO] PASS: Initial GET_DISPLAY_INFO transaction completed (primary=640x480).
[VIRTIO-TEST] PASS: Forced timeout reset and queue reinitialization verified.
[VIRTIO-TEST] PASS: Unexpected device response rejected and reset recovery verified.
[VIRTIO-TEST] PASS: Four repeated submissions completed without stale used entries or premature descriptor reuse.
[VIRTIO-TEST] PASS: TRANSFER_TO_HOST_2D and RESOURCE_FLUSH wire layouts verified.
[GPU-RESOURCES] PASS: Primary scanout registered with generation-safe kernel handle.
[THELEVEL] PASS: GPU backing remains pinned; free/reap cannot reclaim attached pages.
[COPPERLIST] PASS: Present command reached VirtIO-GPU and completed transfer/flush.
[VIRTIO-TEST] PASS: RESOURCE_DETACH_BACKING and RESOURCE_UNREF layouts verified.
[GPU-RESOURCES] PASS: Dynamic surface creation, backing pin, detach/unref, owner checks and reclamation verified.
[VIRTIO] PASS: Control queue, GPU resource presentation, and CopperList Present completed.
========== APIC, PREEMPTIVE KERNEL THREADS & RING-3 SCHEDULER ==========
[APIC] xAPIC enabled: LAPIC ID=0, IOAPIC version=0x170020, redirections=24
[APIC] PIT IRQ0 routed: GSI 2 -> vector 0x20, destination LAPIC 0.
[APIC] PASS: PIT IRQ0 routed through IOAPIC; LAPIC EOI active.
[TIMER] PIT configured at 100 Hz; IRQ0 delivered through IOAPIC vector 0x20.
[SCHED] Ring-3 timer preemption enabled; kernel-worker CPL0 preemption enabled with guarded five-tick quantum.
[CPU] PASS: CPU-local bootstrap owner and TSS.RSP0 execution-context tuple verified.
[CPU] PASS: Per-CPU PIT tick mirror and bounded scheduler quantum accounting verified.
[PROCESS] PASS: All 8 PCB slots filled and ninth process rejected.
[PROCESS] PASS: Blocked/terminated scheduling and repeated cleanup rejected.
[PROCESS] PASS: PCB slot 0 reused with a new PID.
[PROCESS] PASS: All stress-test address spaces destroyed and PCBs reaped.
[TIMER] PASS: Interrupt route delivered 3 PIT ticks during the Ring-0 probe.
[KTHREAD] PASS: Two independent 16 KiB stacks, saved callee context, cooperative yield/resume, thread return and safe reaping verified (4 bootstrap yields, 12 total switches).
[KTHREAD] PASS: CPL0 timer preemption, deferred PreemptGuard handling, and per-thread x87/SSE/AVX preservation verified (14 timer switches, 4 deferred ticks).
[KTHREAD] PASS: Sequence wait queues, lost/duplicate-wakeup protection, blocked-thread teardown rejection, and PIT deadline sleep/wakeup verified.
[KSYNC] PASS: Sleeping mutex ownership, recursive-acquire rejection, contention handoff, semaphore blocking/wakeup, and bounded permit accounting verified.
[KSYNC] PASS: Condition-variable sequence handoff, multiple waiters, notify-one/all, PIT timeout, notification-before-deadline, and mutex reacquisition verified.
[KTHREAD] PASS: Completion wait, single-joiner ownership, self-join rejection, stale-ID rejection, and post-join safe reaping verified.
[CPU] PASS: Distinct, aligned 16 KiB idle stacks are reserved in every CPU-local slot.
[SCHED] PASS: No-runnable-process idle context and IRQ wakeup verified.
[SCHED] PASS: Timer-driven Ring-3 preemption and round-robin scheduling verified (0 preemption failures, 2/2 processes serviced).
[CPU] PASS: Per-CPU scheduler ticks, quantum state and preemption counters match the BSP scheduler totals.
[THELEVEL] PASS: Ring-3 allocation, release, stale-handle rejection and process-exit cleanup verified.
[COPPERLIST] PASS: Ring-3 buffer ownership, malformed/foreign-owner rejection, Fill, overlapping Copy, Present, and synchronous fences verified.
[SCHED] PASS: Cooperative round-robin test completed.
================================================================================
END OF VERIFICATION LOG — ALL KERNEL & SUBSYSTEM ASSERTIONS PASSED
================================================================================
```

```markdown:Cryptographic Release Manifest Template:RELEASE_MANIFEST.txt
================================================================================
AERA OPERATING SYSTEM & GALVIN (.GVN) — CRYPTOGRAPHIC RELEASE MANIFEST
Manifest ID: AERA-REL-2026.11-D23H
Licensor: A. Simões / OLYSSIPO Systems
Target Architecture: x86-64 (UEFI / Limine 8.7.0)
================================================================================

1. RELEASE ARTIFACT INVENTORY & SHA-256 CHECKSUMS
Populate the SHA-256 digests below using `sha256sum` prior to signing with your
Ed25519 / PGP release key:

<SHA256_DIGEST_AERA_KERNEL_ELF>     bin/aera-kernel
<SHA256_DIGEST_AERA_OS_ISO>         iso/aera-os.iso
<SHA256_DIGEST_GVN_CLI>             bin/gvn
<SHA256_DIGEST_BASE_RUNTIME_GVN>    packages/aera-base-runtime-0.1.0.gvn
<SHA256_DIGEST_EULA_MD>             legal/AERA_EULA.md
<SHA256_DIGEST_LICENSE_TXT>         legal/LICENSE.txt
<SHA256_DIGEST_SEAT_SCHEDULE>       legal/AERA_SEAT_SCHEDULE.md
<SHA256_DIGEST_EXPORT_COMPLIANCE>   legal/AERA_EXPORT_COMPLIANCE.md
<SHA256_DIGEST_TECH_ATTESTATION>    compliance/AERA_TECHNICAL_ATTESTATION.md
<SHA256_DIGEST_TRACEABILITY>        compliance/TRACEABILITY_MATRIX.md
<SHA256_DIGEST_VERIFICATION_LOG>    compliance/VERIFICATION_QEMU_D23.log

2. BUILD & REPRODUCIBILITY METADATA
- Compiler Target: x86_64-unknown-none (#![no_std], #![no_main], zero-FFI)
- Optimization Profile: --release
- SMP Configuration: Single-core BSP execution enforced (-smp 1)
- Cryptographic Algorithms: Ed25519 (signatures), SHA-256 (integrity),
  ChaCha20-Poly1305 / AES-256-GCM (authenticated package containers)

3. VERIFICATION INSTRUCTIONS FOR LICENSEE
Before booting or deploying `aera-os.iso` or installing `.gvn` packages:
  1. Verify the detached signature of this manifest (`RELEASE_MANIFEST.txt.sig`)
     against Licensor's published public signing key.
  2. Run `sha256sum -c RELEASE_MANIFEST.txt` to confirm bit-exact integrity of
     the kernel binary, ISO image, legal terms, and QEMU verification log.
  3. Review `legal/LICENSE.txt` and `legal/AERA_EXPORT_COMPLIANCE.md`; booting
     or executing any artifact constitutes binding acceptance of all terms.
================================================================================
```

Your commercial binary release bundle is now complete with eight integrated legal, compliance, and technical verification files:

* **Legal & Licensing:** `AERA_EULA.md`, `LICENSE.txt`, `AERA_SEAT_SCHEDULE.md`, and `AERA_EXPORT_COMPLIANCE.md`
* **Technical & Audit Evidence:** `AERA_TECHNICAL_ATTESTATION.md`, `TRACEABILITY_MATRIX.md`, sanitized `VERIFICATION_QEMU_D23.log`, and `RELEASE_MANIFEST.txt`

Whenever you run D23-H on Fedora 45, you can drop the live serial output straight into `VERIFICATION_QEMU_D23.log`, run `sha256sum` to populate `RELEASE_MANIFEST.txt`, and ship your binary distribution cleanly. Let me know when you're ready to tackle the next kernel milestone!