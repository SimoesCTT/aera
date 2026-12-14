# D32 — QRE Implementation Notes and Scientific Scope

## Purpose

The AERA Quantum / Retrocausal Engine (QRE) is a bounded, deterministic, pure-Rust numerical simulation library. Its D32 role is to provide a small foundation for exploring quantum-state mathematics and two-boundary conditional-probability models. It is not a quantum processor driver and is not a kernel execution service.

## D32 implementation recorded in the project specification

- Workspace crate: `aera-qre`.
- `no_std`, no external dependencies, and no allocator.
- Fixed state-vector capacity: at most 10 qubits, 1,024 complex amplitudes, and 16 KiB for amplitude storage.
- Complex amplitudes, basis states, normalization, and basis probabilities.
- Hadamard, Pauli-X, and CNOT gates.
- Computational-basis projection with probability calculation and renormalization.
- Deterministic xorshift64* sampling for reproducible simulation. This is not cryptographic randomness and is not physical quantum randomness.
- Two-boundary conditional probabilities over intermediate computational-basis projectors. The caller supplies the forward-evolved initial state and backward-evolved final boundary state.

## Two-boundary calculation

For an intermediate basis projector \(P_m\), the unnormalized weight is:

\[
w_m = |\langle f| U_2 P_m U_1 |i\rangle|^2.
\]

The conditional probability is:

\[
p(m \mid i,f) = \frac{w_m}{\sum_j w_j},
\]

provided the denominator is nonzero.

The implementation's API uses the factorized basis-projector form from the forward-evolved initial amplitude vector \(U_1|i\rangle\) and the backward-evolved final-boundary amplitude vector \(U_2^\dagger|f\rangle\).

The final state is a mathematical boundary condition used to condition the probability distribution. This is not a message transmitted into the past and does not provide controllable backward-in-time signalling.

## Scientific and engineering limits

- This is classical numerical simulation of quantum-state mathematics, not execution on quantum hardware.
- D32 does not establish physical retrocausality experimentally.
- Conditioning on a future outcome is not a mechanism for controllable backward-in-time communication.
- State-vector storage grows exponentially as \(2^n\); D32 caps the state at 10 qubits to bound memory and runtime.
- Deterministic sampling is intended for repeatable tests, not security, cryptography, or claims about physical quantum measurement randomness.
- D32 does not add a kernel syscall, Ring-3 QRE service, scheduler hook, IPC message type, TheLevel allocator integration, or CopperList renderer.
- Consequently, a successful AERA QEMU boot is platform regression evidence, not evidence that the QRE crate ran inside the guest.

## Intended architectural direction — not D32 functionality

A future milestone may expose QRE through a capability-protected Ring-3 service. The kernel should broker bounded requests and memory ownership; numerical workloads should not execute in interrupt handlers or kernel scheduling paths. If the service is placed inside AERA's Ring-4 “Husk” isolation domain, all requests must be brokered through Ring-3 capability proxies. The Husk remains a software containment domain, not an x86 hardware privilege ring.

Any future integration should define explicit limits for qubits, operation count, memory, execution time, cancellation, and result transfer. It should not grant a QRE workload direct kernel syscalls or shared-memory access.
