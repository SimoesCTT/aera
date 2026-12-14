//! **AERA Kernel M3 Bridge (`SYS_GVN_VERIFY_SPAWN = 14`)**
//!
//! Drop-in kernel handler matching AERA's D24-E `abi`, `syscall.rs`, `elf.rs`,
//! `capability.rs`, and `process.rs` interfaces.
//!
//! ## Integration Steps in AERA (`aera/abi/src/lib.rs` & `aera/kernel/src/syscall.rs`):
//! 1. In `abi/src/lib.rs`:
//!    - Add `GvnVerifySpawn = 14` to `pub enum Syscall`.
//!    - Add `pub struct GvnLoadRequest` (layout-identical to `galvin_installer::KernelLoadRequest`).
//! 2. In `kernel/src/syscall.rs`:
//!    - Route `SYS_GVN_VERIFY_SPAWN => sys_gvn_verify_spawn(args.arg0)` inside `dispatch()`.
//!    - Validate caller holds `CapRights::GRANT` (only authorized Ring-3 installers may spawn capability-granted processes).
//!    - Validate user-readable memory ranges for both `GvnLoadRequest` and `[elf_ptr..elf_ptr + elf_len]`.
//!    - Verify SHA-256 digest of the ELF slice matches `req.digest`.
//!    - Load ELF64 via `crate::elf::load(elf_slice)`, create PCB via `with_process_manager(|m| m.create(...))`,
//!      and bind `CapRights::from_bits_truncate(req.aera_cap_rights)` via `crate::capability::grant(pid, rights)`.

use abi::{CapRights, Errno, SyscallResult};

pub const MAX_GVN_ELF_SIZE: usize = 2 * 1024 * 1024; // 2 MiB bounded Ring-3 payload limit

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GvnLoadRequest {
    pub elf_ptr: usize,
    pub elf_len: usize,
    pub requested_caps: u64,
    pub aera_cap_rights: u32,
    pub flags: u16,
    pub reserved: u16,
    pub digest: [u8; 32],
    pub signature: [u8; 64],
}

/// Kernel syscall implementation for `Syscall::GvnVerifySpawn = 14`.
///
/// Enforces:
/// - Caller process holds `CapRights::GRANT` in `crate::capability`.
/// - User pointer bounds via `crate::syscall::validate_user_read`.
/// - ELF64 loading (`crate::elf::load`) into an isolated per-process PML4.
/// - Atomic PCB creation (`crate::process::with_process_manager`) + `crate::capability::grant`.
pub fn sys_gvn_verify_spawn(req_user_addr: u64) -> SyscallResult {
    // 1. Identify calling Ring-3 PID
    let caller_pid = match crate::process::with_process_manager(|m| m.current_pid()) {
        Ok(Some(pid)) => pid,
        _ => return SyscallResult::from_errno(Errno::NoSuchProcess),
    };

    // 2. Require caller to hold CapRights::GRANT so arbitrary user tasks cannot mint capabilities
    if !crate::capability::allows(caller_pid, CapRights::GRANT) {
        return SyscallResult::from_errno(Errno::Permission);
    }

    // 3. Validate user pointer for GvnLoadRequest struct
    let req_size = core::mem::size_of::<GvnLoadRequest>();
    if !crate::syscall::validate_user_read(req_user_addr, req_size) {
        return SyscallResult::from_errno(Errno::Fault);
    }

    let req = unsafe { core::ptr::read_unaligned(req_user_addr as *const GvnLoadRequest) };

    if req.elf_len == 0 || req.elf_len > MAX_GVN_ELF_SIZE {
        return SyscallResult::from_errno(Errno::InvalidArgument);
    }

    // 4. Validate user pointer range for ELF64 payload bytes
    if !crate::syscall::validate_user_read(req.elf_ptr as u64, req.elf_len) {
        return SyscallResult::from_errno(Errno::Fault);
    }

    let elf_slice = unsafe {
        core::slice::from_raw_parts(req.elf_ptr as *const u8, req.elf_len)
    };

    // 5. Verify SHA-256 payload integrity in kernel space before touching page tables
    let computed_digest = galvin_format::sha256_digest(elf_slice);
    if computed_digest != req.digest {
        return SyscallResult::from_errno(Errno::InvalidArgument);
    }

    // 6. Parse & map static ELF64 into a fresh isolated AddressSpace (W^X enforced by elf::load)
    let loaded = match crate::elf::load(elf_slice) {
        Ok(prog) => prog,
        Err(_) => return SyscallResult::from_errno(Errno::InvalidArgument),
    };

    let entry = loaded.entry;
    let stack_pointer = loaded.stack_pointer;
    let mut space_slot = Some(loaded.space);

    // 7. Create PCB in Ready state
    let pid = match crate::process::with_process_manager(|manager| {
        manager.create(
            space_slot
                .take()
                .expect("ELF address-space ownership invariant"),
            entry,
            stack_pointer,
        )
    }) {
        Ok(Ok(pid)) => pid,
        Ok(Err((mut failed_space, _))) => {
            let _ = failed_space.destroy();
            return SyscallResult::from_errno(Errno::OutOfMemory);
        }
        Err(_) => {
            if let Some(mut space) = space_slot {
                let _ = space.destroy();
            }
            return SyscallResult::from_errno(Errno::OutOfMemory);
        }
    };

    // 8. Grant requested CapRights to the newly spawned PID
    let rights = CapRights::from_bits_truncate(req.aera_cap_rights);
    if !rights.is_empty() {
        if crate::capability::grant(pid, rights).is_err() {
            let _ = crate::process::with_process_manager(|m| {
                let _ = m.terminate(pid);
                let _ = m.reap(pid);
            });
            return SyscallResult::from_errno(Errno::OutOfMemory);
        }
    }

    crate::kprintln!(
        "[GVN-KERNEL] Spawned PID {} via SYS_GVN_VERIFY_SPAWN (rights={:#x})",
        pid,
        rights.bits()
    );

    SyscallResult::success(pid as i64)
}
