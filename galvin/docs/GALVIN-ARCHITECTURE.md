# Galvin (GVN) v0.3.0 — Complete Sovereign Package Manager & Kernel Loader for AERA

## Complete Architecture (M1 + M2 + M3)
1. **`galvin-format` (`#![no_std]`, `#![forbid(unsafe_code)]`, zero dependencies):**
   - Deterministic 192-byte (`0xC0`) binary `.gvn` format with zero-copy `GvnPackage::parse(&[u8])`.
   - Pure-Rust `PureSha256`, `PureSha512`, and RFC 8032 `ed25519` signing & verification.
   - 1:1 `CapabilityMask` alignment with AERA `abi::CapRights`.
2. **`galvin-packager` (Host/Target CLI):**
   - `galvin-packager pubkey <seed.key>`: derives 32-byte Ed25519 public key.
   - `galvin-packager pack <name> <input.elf> <output.gvn> --caps ... --key <seed.key>`: builds & signs `.gvn` artifacts.
3. **`galvin-installer` (`#![no_std]` Ring-3 Capability Loader):**
   - Validates structural bounds, enforces local capability ceilings, verifies SHA-256 + Ed25519 trust, and invokes AERA's `int 0x80` gate (`SYS_GVN_VERIFY_SPAWN = 14`) via `LiveAeraRing3Bridge` (enabled with `--features aera-ring3`).
4. **`kernel-patch/aera_gvn_kernel_bridge.rs` (M3 Kernel Integration):**
   - Drop-in `sys_gvn_verify_spawn` handler for AERA `kernel/src/syscall.rs` integrating `crate::capability::allows(CapRights::GRANT)`, `crate::syscall::validate_user_read`, `crate::elf::load`, `crate::process::with_process_manager`, and `crate::capability::grant`.
