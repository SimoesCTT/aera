# AERA REQUIREMENTS TRACEABILITY & HARDWARE-BOUNDS MATRIX

* **Document ID:** `AERA-TECH-005`
* **Companion Attestation:** `AERA_TECHNICAL_ATTESTATION.md` (`AERA-TECH-004`)
* **Target Architecture:** x86-64 (`x86_64-unknown-none`, UEFI → Limine 8.7.0 → AERA Kernel)
* **Verification Baseline:** Milestone D22-F / D23-G (with D23-H Guard Canary Specification)

## 1. Purpose

This matrix maps AERA's core security, memory, concurrency, and device-isolation invariants directly to observable runtime verification markers in `VERIFICATION_QEMU_D23.log`, alongside explicit architectural scope boundaries. It allows enterprise evaluators to audit deterministic system behavior from compiled binary evidence alone.

## 2. Subsystem Verification Matrix

| Req ID | Architectural Guarantee | Enforcement Mechanism | Runtime Log Evidence (`VERIFICATION_QEMU_D23.log`) | Verified Scope Boundary |
| :--- | :--- | :--- | :--- | :--- |
| **REQ-01** | **Per-CPU Isolation & GS-Base Integrity** | 64-byte-aligned `CpuLocal` records addressed via `IA32_GS_BASE`; `CR4.FSGSBASE` cleared; `SWAPGS` omitted. | `[CPU] PASS: GS-based CPU-local selection verified; user GS override disabled and SWAPGS intentionally unused.` | Single-core BSP execution (`-smp 1`); AP startup intentionally deferred. |
| **REQ-02** | **Per-CPU Stack & Guard Boundary Integrity** | Dedicated 16 KiB `RSP0`, `IST1` double-fault, and canary-guarded idle stacks per CPU slot. | `[CPU] PASS: Per-CPU GDT/TSS and dedicated 16 KiB RSP0 stack ownership verified.`<br>`[CPU] PASS: Per-CPU 16 KiB idle stacks are distinct, aligned and guard-protected; low/high canary detection verified.` | Detects boundary canary corruption prior to `TSS.RSP0` load; not hardware guard pages. |
| **REQ-03** | **Deterministic Locking & Preemption Guards** | Nestable `PreemptGuard` and strictly rank-ordered `IrqSpinLock<T>` with IF-state restoration. | `[SYNC] PASS: Nested preemption guards, IRQ-state restoration, lock ownership and lock-order checks verified.` | Single-vCPU lock rank & preemption depth tracking. |
| **REQ-04** | **Kernel Thread Preemption & XSTATE Preservation** | Guarded 5-tick CPL0 preemption with 64-byte-aligned 4096-byte `XSAVE`/`XRSTOR` (`XCR0=0x7`) per thread. | `[FPU] PASS: Per-CPU nested interrupt XSAVE slots and GS-relative restore selector verified (4 levels).`<br>`[KTHREAD] PASS: CPL0 timer preemption, deferred PreemptGuard handling, and per-thread x87/SSE/AVX preservation verified` | Covers x87, SSE, and AVX/YMM state; AVX-512 remains disabled. |
| **REQ-05** | **Deadlock-Free Blocking & Thread Reclamation** | Sequence wait queues, ownership-checked `KernelMutex`, bounded `KernelSemaphore`, `KernelCondvar`, and single-joiner reclamation. | `[KSYNC] PASS: Sleeping mutex ownership, recursive-acquire rejection, contention handoff, semaphore blocking/wakeup, and bounded permit accounting verified.`<br>`[KTHREAD] PASS: Completion wait, single-joiner ownership, self-join rejection, stale-ID rejection, and post-join safe reaping verified.` | Fixed-capacity 8-slot kernel thread table; static lifetime wait queues. |
| **REQ-06** | **Hardware Memory & W^X Protection** | `CR0.WP`, `EFER.NXE`, 1 GiB HHDM leaf demotion, RO/NX `.text`/`.rodata` alias hardening, and `#PF` interception. | `[VM] HHDM NX permission verified.`<br>`[VM] Read-only and NX hardware enforcement verified.`<br>`[ELF] PASS: Header, truncation and W^X validation tests passed.` | 4-level (`PML4`) x86-64 paging; 5-level (`LA57`) not enabled. |
| **REQ-07** | **Address-Space Isolation & Frame Reclamation** | Independent per-process `PML4` roots, `CR3` switching, and atomic frame/page-table reclamation. | `[ASPACE] PASS: Independent PML4 created and verified.`<br>`[ASPACE] PASS: Complete address-space reclamation verified.` | Fixed-capacity 8-slot PCB table (`0/8` baseline). |
| **REQ-08** | **DMA Lifetime & GPU Resource Isolation** | Generation-checked `TheLevel` handles, pinned device backing pages, PID ownership checks, and VirtIO reset recovery. | `[THELEVEL] PASS: GPU backing remains pinned; free/reap cannot reclaim attached pages.`<br>`[GPU-RESOURCES] PASS: Dynamic surface creation, backing pin, detach/unref, owner checks and reclamation verified.` | Validated on VirtIO-GPU `1af4:1050` (scanout 0, 2D BGRA); IOMMU remapping deferred. |
| **REQ-09** | **Capability-Gated Syscall Boundary** | `int 0x80` ABI validation, user-pointer bounds verification, and `GRAPHICS_SUBMIT` capability enforcement. | `[CAPABILITY] PASS: Rights, owner isolation, revocation and slot reuse verified.` | Kernel-issued PID-bound capabilities; Ring-3 delegation deferred. |
| **REQ-10** | **APIC Interrupt Routing & Ring-3 Preemption** | ACPI MADT topology validation, xAPIC/IOAPIC PIT IRQ0 routing (`GSI 2 -> 0x20`), and 5-tick Ring-3 preemption. | `[APIC] PASS: PIT IRQ0 routed through IOAPIC; LAPIC EOI active.`<br>`[SCHED] PASS: Timer-driven Ring-3 preemption and round-robin scheduling verified.` | Single IOAPIC and xAPIC mode; x2APIC fallback to PIC retained. |

## 3. Known Environmental Boundaries

* **Storage Controller Discovery:** On QEMU configurations without an attached virtual SATA image, AHCI controller `8086:2922` enumerates cleanly and logs `[AHCI] ERROR: Controller found but disk initialization failed: No ready SATA ATA disk found`. This is expected behavior when booting strictly from ISO/OVMF media.
* **Privilege Model Mapping:** Hardware enforces CPL0 (kernel) and CPL3 (user applications/proxies), while Ring 4 (**The Husk**) is enforced via capability-gated proxy isolation.