//! AERA x86_64 system-call ABI.
//!
//! Entry: int 0x80
//! RAX: syscall number / return value
//! RDI, RSI, RDX, R10, R8, R9: arguments

use core::sync::atomic::{compiler_fence, fence, AtomicU64, Ordering};

use abi::{CopperCommand, Errno, Syscall, SyscallArgs, SyscallResult};

use crate::{paging, serial::SerialPort};

// Linux x86-64 syscall entry is separate from AERA's native int 0x80 ABI.
// GS remains the protected CpuLocal base in CPL3 because FSGSBASE is disabled.
#[repr(C)]
struct LinuxSyscallFrame {
    r15: u64,
    r14: u64,
    r13: u64,
    r12: u64,
    r11: u64,
    r10: u64,
    r9: u64,
    r8: u64,
    rdi: u64,
    rsi: u64,
    rbp: u64,
    rdx: u64,
    rcx: u64,
    rbx: u64,
    rax: u64,
}

const IA32_EFER: u32 = 0xC000_0080;
const IA32_STAR: u32 = 0xC000_0081;
const IA32_LSTAR: u32 = 0xC000_0082;
const IA32_FMASK: u32 = 0xC000_0084;
const EFER_SCE: u64 = 1;
// SYSCALL uses CS=0x08/SS=0x10. In 64-bit mode SYSRET derives
// CS=(STAR[63:48]+16)|3 and SS=(STAR[63:48]+8)|3. With the
// user-data descriptor at GDT slot 3 and user-code at slot 4,
// STAR upper=0x10 yields CS=0x23 and SS=0x1B.
const LINUX_STAR: u64 = (0x10u64 << 48) | (0x08u64 << 32);
const LINUX_FMASK: u64 = (1 << 8) | (1 << 9) | (1 << 10) | (1 << 14) | (1 << 18);

#[inline]
fn read_msr(msr: u32) -> u64 {
    let low: u32;
    let high: u32;
    unsafe {
        core::arch::asm!("rdmsr", in("ecx") msr, out("eax") low, out("edx") high, options(nostack));
    }
    ((high as u64) << 32) | low as u64
}

#[inline]
fn write_msr(msr: u32, value: u64) {
    unsafe {
        core::arch::asm!("wrmsr", in("ecx") msr, in("eax") value as u32, in("edx") (value >> 32) as u32, options(nostack));
    }
}

/// Install and read back the Linux SYSCALL MSRs on the current CPU.
pub(crate) unsafe fn init_linux_syscall_cpu() -> Result<(), &'static str> {
    if crate::sync::interrupts_enabled() {
        return Err("Linux SYSCALL MSR setup requires interrupts disabled");
    }
    if core::arch::x86_64::__cpuid(0x8000_0000).eax < 0x8000_0001 {
        return Err("CPU does not expose extended SYSCALL feature flags");
    }
    if core::arch::x86_64::__cpuid(0x8000_0001).edx & (1 << 11) == 0 {
        return Err("CPU does not support x86-64 SYSCALL/SYSRET");
    }
    let entry = linux_syscall_entry as *const () as u64;
    if entry < 0xffff_8000_0000_0000 {
        return Err("Linux syscall entry is outside the kernel canonical range");
    }
    let efer = read_msr(IA32_EFER);
    write_msr(IA32_STAR, LINUX_STAR);
    write_msr(IA32_LSTAR, entry);
    write_msr(IA32_FMASK, LINUX_FMASK);
    write_msr(IA32_EFER, efer | EFER_SCE);
    if read_msr(IA32_STAR) != LINUX_STAR
        || read_msr(IA32_LSTAR) != entry
        || read_msr(IA32_FMASK) != LINUX_FMASK
        || read_msr(IA32_EFER) & EFER_SCE == 0
    {
        return Err("Linux SYSCALL MSR readback failed");
    }
    Ok(())
}

#[no_mangle]
extern "C" fn linux_syscall_dispatch(frame: *mut LinuxSyscallFrame) {
    let frame = unsafe { &mut *frame };
    let frame_address = frame as *mut LinuxSyscallFrame as u64;
    match crate::process::current_kernel_stack_bounds() {
        Some((_pid, stack_start, stack_end))
            if frame_address >= stack_start && frame_address < stack_end => {}
        Some((pid, stack_start, stack_end)) => {
            crate::kprintln!(
                "[SYSCALL-STACK] FATAL: PID {} entered syscall on foreign stack frame={:#018x} expected={:#018x}..{:#018x}",
                pid, frame_address, stack_start, stack_end
            );
            frame.rax = (-5i64) as u64;
            return;
        }
        None => {
            crate::kprintln!(
                "[SYSCALL-STACK] FATAL: syscall frame={:#018x} has no current process stack owner",
                frame_address
            );
            frame.rax = (-5i64) as u64;
            return;
        }
    }
    let result = match frame.rax {
        number if number == aera_linux_abi::Syscall::Openat as u64 => {
            let mut path_bytes = [0u8; 512];
            let path_len = match copy_linux_path(frame.rsi, &mut path_bytes) {
                Ok(length) => length,
                Err(errno) => {
                    frame.rax = errno as u64;
                    return;
                }
            };
            let path = match core::str::from_utf8(&path_bytes[..path_len]) {
                Ok(value) => value,
                Err(_) => {
                    frame.rax = (-22i64) as u64;
                    return;
                }
            };
            match crate::process::with_process_manager(|manager| {
                manager.linux_openat_current(frame.rdi as u32 as i32 as i64, path, frame.rdx)
            }) {
                Ok(Ok(fd)) => fd as i64,
                Ok(Err(errno)) => errno,
                Err(_) => -11, // EAGAIN
            }
        }
        number if number == aera_linux_abi::Syscall::Unlinkat as u64 => {
            let mut path_bytes = [0u8; 512];
            let path_len = match copy_linux_path(frame.rsi, &mut path_bytes) {
                Ok(length) => length,
                Err(errno) => {
                    frame.rax = errno as u64;
                    return;
                }
            };
            let path = match core::str::from_utf8(&path_bytes[..path_len]) {
                Ok(value) => value,
                Err(_) => {
                    frame.rax = (-22i64) as u64;
                    return;
                }
            };
            match crate::process::with_process_manager(|manager| {
                manager.linux_unlinkat_current(
                    frame.rdi as u32 as i32 as i64,
                    path,
                    frame.rdx,
                )
            }) {
                Ok(Ok(())) => 0,
                Ok(Err(errno)) => errno,
                Err(_) => -11, // EAGAIN
            }
        }
        number if number == aera_linux_abi::Syscall::Unlink as u64 => {
            // Legacy unlink(path): unlinkat against AT_FDCWD, no flags.
            let mut path_bytes = [0u8; 512];
            let path_len = match copy_linux_path(frame.rdi, &mut path_bytes) {
                Ok(length) => length,
                Err(errno) => {
                    frame.rax = errno as u64;
                    return;
                }
            };
            let path = match core::str::from_utf8(&path_bytes[..path_len]) {
                Ok(value) => value,
                Err(_) => {
                    frame.rax = (-22i64) as u64;
                    return;
                }
            };
            match crate::process::with_process_manager(|manager| {
                manager.linux_unlinkat_current(
                    aera_linux_abi::LINUX_AT_FDCWD as i64,
                    path,
                    0,
                )
            }) {
                Ok(Ok(())) => 0,
                Ok(Err(errno)) => errno,
                Err(_) => -11, // EAGAIN
            }
        }
        number if number == aera_linux_abi::Syscall::Mkdirat as u64
            || number == aera_linux_abi::Syscall::Mkdir as u64 =>
        {
            // mkdirat(dirfd, path, mode) and legacy mkdir(path, mode)
            // against AT_FDCWD (D62). The mode argument is not
            // plumbed through: FAT32 has no Unix permission bits.
            let legacy = number == aera_linux_abi::Syscall::Mkdir as u64;
            let (dirfd, path_ptr) = if legacy {
                (aera_linux_abi::LINUX_AT_FDCWD as i64, frame.rdi)
            } else {
                (frame.rdi as u32 as i32 as i64, frame.rsi)
            };
            let mut path_bytes = [0u8; 512];
            let path_len = match copy_linux_path(path_ptr, &mut path_bytes) {
                Ok(length) => length,
                Err(errno) => {
                    frame.rax = errno as u64;
                    return;
                }
            };
            let path = match core::str::from_utf8(&path_bytes[..path_len]) {
                Ok(value) => value,
                Err(_) => {
                    frame.rax = (-22i64) as u64;
                    return;
                }
            };
            match crate::process::with_process_manager(|manager| {
                manager.linux_mkdirat_current(dirfd, path)
            }) {
                Ok(Ok(())) => 0,
                Ok(Err(errno)) => errno,
                Err(_) => -11, // EAGAIN
            }
        }
        number if number == aera_linux_abi::Syscall::Rmdir as u64 => {
            // Legacy rmdir(path): unlinkat against AT_FDCWD with
            // AT_REMOVEDIR (D62).
            let mut path_bytes = [0u8; 512];
            let path_len = match copy_linux_path(frame.rdi, &mut path_bytes) {
                Ok(length) => length,
                Err(errno) => {
                    frame.rax = errno as u64;
                    return;
                }
            };
            let path = match core::str::from_utf8(&path_bytes[..path_len]) {
                Ok(value) => value,
                Err(_) => {
                    frame.rax = (-22i64) as u64;
                    return;
                }
            };
            match crate::process::with_process_manager(|manager| {
                manager.linux_unlinkat_current(
                    aera_linux_abi::LINUX_AT_FDCWD as i64,
                    path,
                    aera_linux_abi::LINUX_AT_REMOVEDIR,
                )
            }) {
                Ok(Ok(())) => 0,
                Ok(Err(errno)) => errno,
                Err(_) => -11, // EAGAIN
            }
        }
        number if number == aera_linux_abi::Syscall::Renameat2 as u64
            || number == aera_linux_abi::Syscall::Renameat as u64
            || number == aera_linux_abi::Syscall::Rename as u64 =>
        {
            // renameat2(olddirfd, old, newdirfd, new, flags),
            // renameat(olddirfd, old, newdirfd, new), and legacy
            // rename(old, new) against AT_FDCWD with no flags
            // (D61 files, D63 directories).
            let legacy = number == aera_linux_abi::Syscall::Rename as u64;
            let (old_dirfd, old_ptr, new_dirfd, new_ptr, flags) = if legacy {
                (
                    aera_linux_abi::LINUX_AT_FDCWD as i64,
                    frame.rdi,
                    aera_linux_abi::LINUX_AT_FDCWD as i64,
                    frame.rsi,
                    0,
                )
            } else {
                (
                    frame.rdi as u32 as i32 as i64,
                    frame.rsi,
                    frame.rdx as u32 as i32 as i64,
                    frame.r10,
                    if number == aera_linux_abi::Syscall::Renameat2 as u64 {
                        frame.r8
                    } else {
                        0
                    },
                )
            };
            let mut old_bytes = [0u8; 512];
            let old_len = match copy_linux_path(old_ptr, &mut old_bytes) {
                Ok(length) => length,
                Err(errno) => {
                    frame.rax = errno as u64;
                    return;
                }
            };
            let mut new_bytes = [0u8; 512];
            let new_len = match copy_linux_path(new_ptr, &mut new_bytes) {
                Ok(length) => length,
                Err(errno) => {
                    frame.rax = errno as u64;
                    return;
                }
            };
            let (old_path, new_path) = match (
                core::str::from_utf8(&old_bytes[..old_len]),
                core::str::from_utf8(&new_bytes[..new_len]),
            ) {
                (Ok(old_path), Ok(new_path)) => (old_path, new_path),
                _ => {
                    frame.rax = (-22i64) as u64;
                    return;
                }
            };
            match crate::process::with_process_manager(|manager| {
                manager.linux_renameat_current(old_dirfd, old_path, new_dirfd, new_path, flags)
            }) {
                Ok(Ok(())) => 0,
                Ok(Err(errno)) => errno,
                Err(_) => -11, // EAGAIN
            }
        }
        number if number == aera_linux_abi::Syscall::Newfstatat as u64 => {
            let mut path_bytes = [0u8; 512];
            let path_len = match copy_linux_path(frame.rsi, &mut path_bytes) {
                Ok(length) => length,
                Err(errno) => {
                    frame.rax = errno as u64;
                    return;
                }
            };
            let path = match core::str::from_utf8(&path_bytes[..path_len]) {
                Ok(value) => value,
                Err(_) => {
                    frame.rax = (-22i64) as u64;
                    return;
                }
            };
            if !validate_user_write(frame.rdx, core::mem::size_of::<aera_linux_abi::LinuxStat>()) {
                -14 // EFAULT: do not write a partial stat structure
            } else {
                match crate::process::with_process_manager(|manager| {
                    manager.linux_newfstatat_current(
                        frame.rdi as u32 as i32 as i64,
                        path,
                        frame.r10,
                    )
                }) {
                    Ok(Ok(stat)) => {
                        unsafe {
                            core::ptr::write_unaligned(
                                frame.rdx as *mut aera_linux_abi::LinuxStat,
                                stat,
                            );
                        }
                        0
                    }
                    Ok(Err(errno)) => errno,
                    Err(_) => -11,
                }
            }
        }
        number if number == aera_linux_abi::Syscall::Chdir as u64 => {
            // chdir(path) against the per-process cwd (D65).
            let mut path_bytes = [0u8; 512];
            let path_len = match copy_linux_path(frame.rdi, &mut path_bytes) {
                Ok(length) => length,
                Err(errno) => {
                    frame.rax = errno as u64;
                    return;
                }
            };
            let path = match core::str::from_utf8(&path_bytes[..path_len]) {
                Ok(value) => value,
                Err(_) => {
                    frame.rax = (-22i64) as u64;
                    return;
                }
            };
            match crate::process::with_process_manager(|manager| {
                manager.linux_chdir_current(path)
            }) {
                Ok(Ok(())) => 0,
                Ok(Err(errno)) => errno,
                Err(_) => -11, // EAGAIN
            }
        }
        number if number == aera_linux_abi::Syscall::Fchdir as u64 => {
            // fchdir(fd) to an open directory descriptor (D65).
            match crate::process::with_process_manager(|manager| {
                manager.linux_fchdir_current(frame.rdi)
            }) {
                Ok(Ok(())) => 0,
                Ok(Err(errno)) => errno,
                Err(_) => -11, // EAGAIN
            }
        }
        number if number == aera_linux_abi::Syscall::Getcwd as u64 => {
            // getcwd(buf, size): path plus NUL, returning the length
            // including the terminator; size 0 is EINVAL and a too
            // small size ERANGE, as on Linux (D65). Only the bytes
            // actually written are validated in user memory.
            let mut cwd_bytes = [0u8; 512];
            let cwd_len = match crate::process::with_process_manager(|manager| {
                manager.linux_getcwd_current(&mut cwd_bytes)
            }) {
                Ok(Ok(length)) => length,
                Ok(Err(errno)) => {
                    frame.rax = errno as u64;
                    return;
                }
                Err(_) => {
                    frame.rax = (-11i64) as u64;
                    return;
                }
            };
            let size = usize::try_from(frame.rsi).unwrap_or(usize::MAX);
            let mut encoded = [0u8; 513];
            match aera_linux_abi::encode_getcwd(&cwd_bytes[..cwd_len], size, &mut encoded) {
                Ok(length) => {
                    if !validate_user_write(frame.rdi, length) {
                        -14 // EFAULT: do not write a partial cwd
                    } else {
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                encoded.as_ptr(),
                                frame.rdi as *mut u8,
                                length,
                            );
                        }
                        length as i64
                    }
                }
                Err(errno) => -(errno as i64),
            }
        }
        number if number == aera_linux_abi::Syscall::Readlink as u64 => {
            let mut path_bytes = [0u8; 512];
            let path_len = match copy_linux_path(frame.rdi, &mut path_bytes) {
                Ok(length) => length,
                Err(errno) => {
                    frame.rax = errno as u64;
                    return;
                }
            };
            let path = match core::str::from_utf8(&path_bytes[..path_len]) {
                Ok(value) => value,
                Err(_) => {
                    frame.rax = (-22i64) as u64;
                    return;
                }
            };
            match crate::process::with_process_manager(|manager| {
                manager.linux_readlink_current(path)
            }) {
                Ok(Ok(())) => 0,
                Ok(Err(errno)) => errno,
                Err(_) => -11,
            }
        }
        number if number == aera_linux_abi::Syscall::Read as u64 => {
            let requested = usize::try_from(frame.rdx).unwrap_or(usize::MAX).min(4096);
            if requested != 0 && !validate_user_write(frame.rsi, requested) {
                -14 // EFAULT; do not consume file data on an invalid destination
            } else {
                // Blocking console stdin (D66): a WouldBlock (EAGAIN)
                // from a readable stdio descriptor without O_NONBLOCK
                // waits for the next interrupt — keyboard IRQ1 queues
                // the event, the timer also wakes the wait — and
                // retries. The wait runs outside the process-manager
                // lock, and the Linux syscall frame cannot be parked by
                // the scheduler yet, so the calling process stays
                // Running on the BSP for the duration; other processes
                // are not scheduled until the read completes or EOF.
                let console_blocking = requested != 0
                    && crate::process::with_process_manager(|manager| {
                        manager.linux_fd_is_console_read_blocking_current(frame.rdi)
                    })
                    .unwrap_or(false);
                let mut buffer = [0u8; 4096];
                loop {
                    match crate::process::with_process_manager(|manager| {
                        manager.linux_read_current(frame.rdi, &mut buffer[..requested])
                    }) {
                        Ok(Ok(count)) => {
                            if count != 0 {
                                unsafe {
                                    core::ptr::copy_nonoverlapping(
                                        buffer.as_ptr(),
                                        frame.rsi as *mut u8,
                                        count,
                                    );
                                }
                            }
                            break count as i64;
                        }
                        // A pipe read's EAGAIN (D67) is final here:
                        // waiting would deadlock, since no interrupt
                        // produces pipe data and the writer cannot be
                        // scheduled while this frame waits (pipe.rs).
                        Ok(Err(-11)) if console_blocking => wait_for_console_input(),
                        Ok(Err(errno)) => break errno,
                        Err(_) => break -11,
                    }
                }
            }
        }
        number if number == aera_linux_abi::Syscall::Pipe as u64
            || number == aera_linux_abi::Syscall::Pipe2 as u64 =>
        {
            // pipe/pipe2 (D67): validate the two-int output array
            // before creating anything, so EFAULT never leaks a pipe
            // or descriptors. Legacy pipe is pipe2 with flags 0.
            if !validate_user_write(frame.rdi, 2 * core::mem::size_of::<i32>()) {
                -14 // EFAULT
            } else {
                let flags = if number == aera_linux_abi::Syscall::Pipe2 as u64 {
                    frame.rsi
                } else {
                    0
                };
                match crate::process::with_process_manager(|manager| {
                    manager.linux_pipe2_current(flags)
                }) {
                    Ok(Ok((read_fd, write_fd))) => {
                        let ends = [read_fd as i32, write_fd as i32];
                        unsafe {
                            core::ptr::write_unaligned(
                                frame.rdi as *mut [i32; 2],
                                ends,
                            );
                        }
                        0
                    }
                    Ok(Err(errno)) => errno,
                    Err(_) => -11,
                }
            }
        }
        number if number == aera_linux_abi::Syscall::Close as u64 => {
            match crate::process::with_process_manager(|manager| {
                manager.linux_close_current(frame.rdi)
            }) {
                Ok(Ok(())) => 0,
                Ok(Err(errno)) => errno,
                Err(_) => -11,
            }
        }
        number if number == aera_linux_abi::Syscall::Write as u64 => {
            linux_write_dispatch(frame.rdi, frame.rsi, frame.rdx)
        }
        number if number == aera_linux_abi::Syscall::Lseek as u64 => {
            match crate::process::with_process_manager(|m| {
                m.linux_lseek_current(frame.rdi, frame.rsi as i64, frame.rdx)
            }) {
                Ok(Ok(offset)) => offset as i64,
                Ok(Err(errno)) => errno,
                Err(_) => -11,
            }
        }
        number if number == aera_linux_abi::Syscall::Dup as u64 => {
            match crate::process::with_process_manager(|m| m.linux_dup_current(frame.rdi)) {
                Ok(Ok(fd)) => fd as i64,
                Ok(Err(errno)) => errno,
                Err(_) => -11,
            }
        }
        number if number == aera_linux_abi::Syscall::Dup2 as u64 => {
            match crate::process::with_process_manager(|m| {
                m.linux_dup2_current(frame.rdi, frame.rsi)
            }) {
                Ok(Ok(fd)) => fd as i64,
                Ok(Err(errno)) => errno,
                Err(_) => -11,
            }
        }
        number if number == aera_linux_abi::Syscall::Dup3 as u64 => {
            match crate::process::with_process_manager(|m| {
                m.linux_dup3_current(frame.rdi, frame.rsi, frame.rdx)
            }) {
                Ok(Ok(fd)) => fd as i64,
                Ok(Err(errno)) => errno,
                Err(_) => -11,
            }
        }
        number if number == aera_linux_abi::Syscall::Fcntl as u64 => {
            match crate::process::with_process_manager(|m| {
                m.linux_fcntl_current(frame.rdi, frame.rsi, frame.rdx)
            }) {
                Ok(Ok(value)) => value as i64,
                Ok(Err(errno)) => errno,
                Err(_) => -11,
            }
        }
        number if number == aera_linux_abi::Syscall::Fstat as u64 => {
            if !validate_user_write(frame.rsi, core::mem::size_of::<aera_linux_abi::LinuxStat>()) {
                -14 // EFAULT
            } else {
                match crate::process::with_process_manager(|m| m.linux_fstat_current(frame.rdi)) {
                    Ok(Ok(stat)) => {
                        unsafe {
                            core::ptr::write_unaligned(
                                frame.rsi as *mut aera_linux_abi::LinuxStat,
                                stat,
                            );
                        }
                        0
                    }
                    Ok(Err(errno)) => errno,
                    Err(_) => -11,
                }
            }
        }
        number if number == aera_linux_abi::Syscall::Getdents64 as u64 => {
            // Stage at most 8 KiB per call; returning fewer records than
            // the user buffer could hold is valid getdents64 behaviour,
            // and the descriptor cookie resumes where this call stopped.
            let requested = usize::try_from(frame.rdx).unwrap_or(usize::MAX).min(8192);
            if requested != 0 && !validate_user_write(frame.rsi, requested) {
                -14 // EFAULT; do not consume directory entries
            } else {
                let mut buffer = [0u8; 8192];
                match crate::process::with_process_manager(|m| {
                    m.linux_getdents64_current(frame.rdi, &mut buffer[..requested])
                }) {
                    Ok(Ok(count)) => {
                        if count != 0 {
                            unsafe {
                                core::ptr::copy_nonoverlapping(
                                    buffer.as_ptr(),
                                    frame.rsi as *mut u8,
                                    count,
                                );
                            }
                        }
                        count as i64
                    }
                    Ok(Err(errno)) => errno,
                    Err(_) => -11,
                }
            }
        }
        number if number == aera_linux_abi::Syscall::Fsync as u64 => {
            match crate::process::with_process_manager(|m| m.linux_fsync_current(frame.rdi)) {
                Ok(Ok(())) => 0,
                Ok(Err(errno)) => errno,
                Err(_) => -11,
            }
        }
        number if number == aera_linux_abi::Syscall::Getpid as u64 => {
            match crate::process::current_pid() {
                Ok(pid) => pid as i64,
                Err(_) => -3, // ESRCH
            }
        }
        number if number == aera_linux_abi::Syscall::Getppid as u64 => {
            match crate::process::with_process_manager(|m| m.linux_getppid_current()) {
                Ok(Ok(ppid)) => ppid as i64,
                Ok(Err(errno)) => errno,
                Err(_) => -11, // EAGAIN
            }
        }
        number if number == aera_linux_abi::Syscall::Fork as u64 => {
            // D68 fork first slice. RCX is the SYSRET return address
            // and R11 the saved RFLAGS; the entry stub saved the
            // parent user RSP in the per-CPU record. The child is
            // published Ready and resumes there with RAX 0; this
            // parent returns the child PID. clone/vfork remain
            // ENOSYS in the default arm; wait4 is D69 below.
            let registers = crate::process::LinuxForkRegisters {
                r15: frame.r15,
                r14: frame.r14,
                r13: frame.r13,
                r12: frame.r12,
                r10: frame.r10,
                r9: frame.r9,
                r8: frame.r8,
                rdi: frame.rdi,
                rsi: frame.rsi,
                rbp: frame.rbp,
                rdx: frame.rdx,
                rbx: frame.rbx,
            };
            let user_rsp = crate::cpu::linux_user_rsp();
            match crate::process::with_process_manager(|manager| {
                manager.linux_fork_current(&registers, frame.rcx, frame.r11, user_rsp)
            }) {
                Ok(Ok(child_pid)) => child_pid as i64,
                Ok(Err(errno)) => errno,
                Err(_) => -11, // EAGAIN
            }
        }
        number if number == aera_linux_abi::Syscall::Wait4 as u64 => {
            // D69 wait4 first slice: reap a zombie child retained
            // at its exit. Pointers are validated here, before the
            // manager frees any slot; the manager consults the
            // validation only when a zombie would be reaped, so a
            // bad pointer is EFAULT with the zombie retained while
            // ECHILD/WNOHANG-0/EAGAIN ignore it, as on Linux.
            // rusage is written zeroed (no per-child accounting
            // yet). Blocking waits return EAGAIN until syscall
            // frames can park (D70); see linux_wait4_current.
            let status_writable = frame.rsi == 0
                || validate_user_write(frame.rsi, core::mem::size_of::<i32>());
            let rusage_writable = frame.r10 == 0
                || validate_user_write(
                    frame.r10,
                    core::mem::size_of::<aera_linux_abi::LinuxRusage>(),
                );
            match crate::process::with_process_manager(|manager| {
                manager.linux_wait4_current(
                    frame.rdi as i64,
                    frame.rdx,
                    status_writable,
                    rusage_writable,
                )
            }) {
                Ok(Ok(Some((child_pid, status)))) => {
                    if frame.rsi != 0 {
                        unsafe {
                            core::ptr::write_unaligned(frame.rsi as *mut i32, status);
                        }
                    }
                    if frame.r10 != 0 {
                        unsafe {
                            core::ptr::write_unaligned(
                                frame.r10 as *mut aera_linux_abi::LinuxRusage,
                                aera_linux_abi::LinuxRusage::default(),
                            );
                        }
                    }
                    child_pid as i64
                }
                Ok(Ok(None)) => 0, // WNOHANG, child still running
                Ok(Err(errno)) => errno,
                Err(_) => -11, // EAGAIN
            }
        }
        number if number == aera_linux_abi::Syscall::Mmap as u64 => {
            match crate::process::with_process_manager(|manager| {
                manager.linux_mmap_current(
                    frame.rdi, frame.rsi, frame.rdx, frame.r10, frame.r8, frame.r9,
                )
            }) {
                Ok(Ok(address)) => address as i64,
                Ok(Err(errno)) => errno,
                Err(_) => -11, // EAGAIN: process manager temporarily unavailable
            }
        }
        number if number == aera_linux_abi::Syscall::Mprotect as u64 => {
            match crate::process::with_process_manager(|manager| {
                manager.linux_mprotect_current(frame.rdi, frame.rsi, frame.rdx)
            }) {
                Ok(Ok(())) => 0,
                Ok(Err(errno)) => errno,
                Err(_) => -11,
            }
        }
        number if number == aera_linux_abi::Syscall::Munmap as u64 => {
            match crate::process::with_process_manager(|manager| {
                manager.linux_munmap_current(frame.rdi, frame.rsi)
            }) {
                Ok(Ok(())) => 0,
                Ok(Err(errno)) => errno,
                Err(_) => -11,
            }
        }
        number if number == aera_linux_abi::Syscall::Brk as u64 => {
            match crate::process::with_process_manager(|manager| {
                manager.linux_brk_current(frame.rdi)
            }) {
                Ok(value) if value != 0 => value as i64,
                _ => -12, // ENOMEM / no current process
            }
        }
        number if number == aera_linux_abi::Syscall::ArchPrctl as u64 => {
            match frame.rdi {
                0x1002 => match crate::process::with_process_manager(|manager| {
                    manager.linux_set_fs_base_current(frame.rsi)
                }) {
                    Ok(Ok(())) => 0,
                    Ok(Err(errno)) => errno,
                    Err(_) => -11,
                },
                0x1003 => {
                    if !validate_user_write(frame.rsi, core::mem::size_of::<u64>()) {
                        -14 // EFAULT
                    } else {
                        match crate::process::with_process_manager(|manager| {
                            manager.linux_get_fs_base_current()
                        }) {
                            Ok(Ok(value)) => {
                                unsafe {
                                    core::ptr::write_unaligned(frame.rsi as *mut u64, value);
                                }
                                0
                            }
                            Ok(Err(errno)) => errno,
                            Err(_) => -11,
                        }
                    }
                }
                _ => -38, // GS base remains reserved; other arch_prctl operations are not implemented.
            }
        }
        number if number == aera_linux_abi::Syscall::Execve as u64 => {
            let mut path_bytes = [0u8; 96];
            let path_len = match copy_linux_exec_path(frame.rdi, &mut path_bytes) {
                Ok(length) => length,
                Err(errno) => {
                    frame.rax = errno as u64;
                    return;
                }
            };
            // This L2-B slice accepts empty argv/envp vectors only. Non-empty
            // argument construction is a separately gated follow-up.
            if let Err(errno) = validate_linux_empty_vector(frame.rsi)
                .and_then(|_| validate_linux_empty_vector(frame.rdx))
            {
                frame.rax = errno as u64;
                return;
            }
            let path = match core::str::from_utf8(&path_bytes[..path_len]) {
                Ok(value) => value,
                Err(_) => {
                    frame.rax = (-22i64) as u64;
                    return;
                }
            };
            // Relative execve paths resolve against the per-process
            // cwd (D65); absolute paths (including the /bin aliases
            // the loader maps) pass through unchanged.
            let mut resolved_bytes = [0u8; 512];
            let path = if path.starts_with('/') {
                path
            } else if path.is_empty() {
                frame.rax = (-2i64) as u64; // ENOENT
                return;
            } else {
                let resolved_len = match crate::process::with_process_manager(|manager| {
                    manager.linux_resolve_cwd_current(path, &mut resolved_bytes)
                }) {
                    Ok(Ok(length)) => length,
                    Ok(Err(errno)) => {
                        frame.rax = errno as u64;
                        return;
                    }
                    Err(_) => {
                        frame.rax = (-11i64) as u64;
                        return;
                    }
                };
                match core::str::from_utf8(&resolved_bytes[..resolved_len]) {
                    Ok(value) => value,
                    Err(_) => {
                        frame.rax = (-22i64) as u64;
                        return;
                    }
                }
            };
            let loaded = match crate::elf::load_linux_exec_image(path) {
                Ok(value) => value,
                Err(error) => {
                    crate::kprintln!(
                        "[LINUX-ABI] FAIL: execve could not load {}: {}.",
                        path, error
                    );
                    frame.rax = (-2i64) as u64;
                    return;
                } // ENOENT in this bounded VFS execve slice
            };
            let new_entry = loaded.entry;
            let new_stack = loaded.stack_pointer;
            let lifecycle_manifest = loaded.lifecycle_manifest.unwrap_or(0);
            let lifecycle_finalizer = loaded.lifecycle_finalizer.unwrap_or(0);
            let mut replacement = Some(loaded.space);
            let result = crate::process::with_process_manager(|manager| {
                manager.linux_exec_replace_current(
                    replacement
                        .take()
                        .expect("execve address-space ownership invariant"),
                    new_entry,
                    new_stack,
                    lifecycle_manifest,
                    lifecycle_finalizer,
                )
            });
            match result {
                Ok(Ok(())) => {
                    // SYSRET consumes RCX/R11 as the new RIP/RFLAGS and the
                    // per-CPU saved user RSP as the new process stack pointer.
                    frame.r15 = 0;
                    frame.r14 = 0;
                    frame.r13 = 0;
                    frame.r12 = 0;
                    frame.r10 = 0;
                    frame.r9 = 0;
                    frame.r8 = 0;
                    frame.rdi = 0;
                    frame.rsi = 0;
                    frame.rbp = 0;
                    frame.rdx = 0;
                    frame.rbx = 0;
                    frame.rcx = new_entry;
                    frame.r11 = 0x202;
                    frame.rax = 0;
                    // The syscall-entry epilogue restores this scratch image;
                    // replace it too so the new image cannot inherit old SIMD state.
                    match crate::cpu::interrupt_fpu_scratch_ptr() {
                        Ok(scratch) => unsafe {
                            core::ptr::write(scratch, crate::fpu::initial_state());
                        },
                        Err(_) => {
                            crate::kprintln!("[LINUX-ABI] FATAL: cannot reset syscall XSAVE scratch during execve.");
                            loop {
                                unsafe {
                                    core::arch::asm!("cli; hlt", options(nomem, nostack));
                                }
                            }
                        }
                    }
                    unsafe {
                        core::arch::asm!(
                            "mov qword ptr gs:[{offset}], {value}",
                            offset = const crate::cpu::CPU_LOCAL_LINUX_USER_RSP_OFFSET,
                            value = in(reg) new_stack,
                            options(nostack, preserves_flags)
                        );
                    }
                    crate::kprintln!(
                        "[LINUX-ABI] PASS: execve replaced image for PID {}.",
                        crate::process::current_pid().unwrap_or(0)
                    );
                    return;
                }
                Ok(Err(_)) | Err(_) => {
                    frame.rax = (-11i64) as u64;
                    return;
                } // EAGAIN
            }
        }
        number if number == aera_linux_abi::Syscall::Exit as u64
            || number == aera_linux_abi::Syscall::ExitGroup as u64 =>
        {
            // exit_group is exit here: there are no threads yet, so
            // the group is the single process (D69). Record the
            // status before the finalizer redirect so a zombie
            // retained at teardown carries it; a finalizer exiting
            // again overwrites it with the final code.
            let exit_code = frame.rdi;
            if crate::process::record_linux_exit(exit_code).is_err() {
                frame.rax = (-3i64) as u64; // ESRCH
                return;
            }
            match crate::process::claim_linux_lifecycle_exit() {
                Ok(Some((manifest, finalizer_entry))) => {
                    crate::kprintln!(
                        "[LINUX-ABI] D53 PID {} exit redirected to Ring-3 finalizers (manifest={:#x}, entry={:#x}).",
                        crate::process::current_pid().unwrap_or(0), manifest, finalizer_entry
                    );
                    frame.rdi = manifest;
                    frame.rsi = exit_code;
                    frame.rcx = finalizer_entry;
                    frame.r11 = 0x202;
                    frame.rax = 0;
                    return;
                }
                Ok(None) => {}
                Err(_) => {
                    frame.rax = (-3i64) as u64;
                    return;
                }
            }
            let (stack, trampoline) = match crate::process::exit_target() {
                Ok(target) => target,
                Err(_) => {
                    frame.rax = (-3i64) as u64;
                    return;
                }
            };
            crate::kprintln!("[LINUX-ABI] PASS: PID {} invoked Linux exit; transferring to managed process cleanup.",
                crate::process::current_pid().unwrap_or(0));
            unsafe {
                // The shared process-exit trampoline consumes its dedicated
                // stack pointer from RDI (the native int 0x80 path sets the
                // same register in its saved interrupt frame). Do not rely on
                // LLVM choosing RDI for the `stack` input: pass it explicitly
                // before switching RSP and jumping to the trampoline.
                core::arch::asm!(
                    "mov rdi, {stack}",
                    "mov rsp, {stack}",
                    "jmp {trampoline}",
                    stack = in(reg) stack,
                    trampoline = in(reg) trampoline,
                    options(noreturn)
                );
            }
        }
        _ => -38, // ENOSYS
    };
    frame.rax = result as u64;
}

/// Wait for the next interrupt during a blocking console read (D66).
/// Syscall entry clears IF (FMASK), so re-enable it around `hlt` and
/// clear it again before returning to the dispatcher. `sti` inhibits
/// interrupt recognition until the following instruction, so the `hlt`
/// cannot be skipped by an interrupt that arrives in between.
fn wait_for_console_input() {
    unsafe {
        core::arch::asm!("sti; hlt; cli", options(nomem, nostack));
    }
}

fn linux_write_dispatch(fd: u64, address: u64, length: u64) -> i64 {
    // Console writes go to the serial port only while the descriptor is
    // still a writable stdio descriptor; after close/dup2 replacement the
    // descriptor table decides (file write, EISDIR, or EBADF).
    let console_write = crate::process::with_process_manager(|manager| {
        manager.linux_fd_is_console_write_current(fd)
    })
    .unwrap_or(false);
    if console_write {
        let value = sys_write(1, address, length).value();
        return if value >= 0 {
            value
        } else {
            linux_errno_from_aera(value)
        };
    }
    let requested = match usize::try_from(length) {
        Ok(v) => v.min(4096),
        Err(_) => return -7,
    };
    if requested != 0 && !validate_user_read(address, requested) {
        return -14;
    }
    let mut staging = [0u8; 4096];
    for i in 0..requested {
        staging[i] = unsafe { core::ptr::read_volatile((address as *const u8).add(i)) };
    }
    match crate::process::with_process_manager(|manager| {
        manager.linux_write_current(fd, &staging[..requested])
    }) {
        Ok(Ok(count)) => count as i64,
        Ok(Err(errno)) => errno,
        Err(_) => -11,
    }
}

fn copy_linux_path(address: u64, output: &mut [u8]) -> Result<usize, i64> {
    if address == 0 {
        return Err(-14);
    } // EFAULT
    for index in 0..output.len() {
        let current = address.checked_add(index as u64).ok_or(-14i64)?;
        if !validate_user_read(current, 1) {
            return Err(-14);
        }
        let byte = unsafe { core::ptr::read_volatile(current as *const u8) };
        if byte == 0 {
            // Empty paths are returned as length 0: openat/unlinkat/readlink map
            // them to ENOENT, newfstatat honours AT_EMPTY_PATH.
            return Ok(index);
        }
        output[index] = byte;
    }
    Err(-36) // ENAMETOOLONG
}

fn copy_linux_exec_path(address: u64, output: &mut [u8]) -> Result<usize, i64> {
    if address == 0 {
        return Err(-14);
    } // EFAULT
    for index in 0..output.len() {
        let current = address.checked_add(index as u64).ok_or(-14i64)?;
        if !validate_user_read(current, 1) {
            return Err(-14);
        }
        let byte = unsafe { core::ptr::read_volatile(current as *const u8) };
        if byte == 0 {
            if index == 0 {
                return Err(-2);
            }
            return Ok(index);
        }
        output[index] = byte;
    }
    Err(-36) // ENAMETOOLONG
}

fn validate_linux_empty_vector(address: u64) -> Result<(), i64> {
    if address == 0 {
        return Ok(());
    }
    if !validate_user_read(address, core::mem::size_of::<u64>()) {
        return Err(-14);
    }
    let first = unsafe { core::ptr::read_unaligned(address as *const u64) };
    if first == 0 {
        Ok(())
    } else {
        Err(-38)
    } // ENOSYS until argv/envp stack packing lands
}

#[inline]
fn linux_errno_from_aera(value: i64) -> i64 {
    match value {
        -9 => -9,   // EBADF
        -14 => -14, // EFAULT
        -7 => -7,   // E2BIG
        -3 => -22,  // EINVAL
        -2 => -3,   // ESRCH
        -5 => -12,  // ENOMEM
        -4 => -11,  // EAGAIN
        _ => -5,    // EIO
    }
}

core::arch::global_asm!(
    r#"
    .section .text
    .code64
    .global linux_syscall_entry
    .type linux_syscall_entry, @function
linux_syscall_entry:
    cld
    mov qword ptr gs:[{user_rsp}], rsp
    mov rsp, qword ptr gs:[{kernel_stack}]
    test rsp, rsp
    jz .Llinux_syscall_bad_stack
    push rax
    push rbx
    push rcx
    push rdx
    push rbp
    push rsi
    push rdi
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    // Match isr_common's per-CPU FPU scratch discipline.
    inc dword ptr gs:[{scratch_depth}]
    mov eax, dword ptr gs:[{scratch_depth}]
    cmp eax, {scratch_limit}
    ja .Llinux_syscall_fpu_overflow
    dec eax
    shl eax, 12
    mov r9, qword ptr gs:[0]
    add r9, {scratch_offset}
    add r9, rax
    mov rax, qword ptr [rip + AERA_XSAVE_ENABLED]
    test rax, rax
    jz .Llinux_save_fxstate
    mov eax, dword ptr [rip + AERA_XSAVE_MASK]
    mov edx, dword ptr [rip + AERA_XSAVE_MASK + 4]
    xsave64 [r9]
    jmp .Llinux_state_saved
.Llinux_save_fxstate:
    fxsave64 [r9]
.Llinux_state_saved:
    mov r12, rsp
    mov rdi, rsp
    and rsp, -16
    call linux_syscall_dispatch
    mov rsp, r12
    mov eax, dword ptr gs:[{scratch_depth}]
    dec eax
    shl eax, 12
    mov r8, qword ptr gs:[0]
    add r8, {scratch_offset}
    add r8, rax
    mov rax, qword ptr [rip + AERA_XSAVE_ENABLED]
    test rax, rax
    jz .Llinux_restore_fxstate
    mov eax, dword ptr [rip + AERA_XSAVE_MASK]
    mov edx, dword ptr [rip + AERA_XSAVE_MASK + 4]
    xrstor64 [r8]
    jmp .Llinux_state_restored
.Llinux_restore_fxstate:
    fxrstor64 [r8]
.Llinux_state_restored:
    dec dword ptr gs:[{scratch_depth}]
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rdi
    pop rsi
    pop rbp
    pop rdx
    pop rcx
    pop rbx
    pop rax
    // SYSRET must not restore privileged, direction, or single-step flags.
    btr r11, 8
    btr r11, 10
    btr r11, 12
    btr r11, 13
    btr r11, 14
    btr r11, 16
    btr r11, 17
    btr r11, 18
    or r11, 0x202
    mov rsp, qword ptr gs:[{user_rsp}]
    sysretq
.Llinux_syscall_fpu_overflow:
.Llinux_syscall_bad_stack:
    cli
1:  hlt
    jmp 1b
    "#,
    user_rsp = const crate::cpu::CPU_LOCAL_LINUX_USER_RSP_OFFSET,
    kernel_stack = const crate::cpu::CPU_LOCAL_KERNEL_STACK_TOP_OFFSET,
    scratch_depth = const crate::cpu::CPU_LOCAL_FPU_SCRATCH_DEPTH_OFFSET,
    scratch_limit = const crate::cpu::MAX_INTERRUPT_FPU_DEPTH,
    scratch_offset = const crate::cpu::CPU_LOCAL_FPU_SCRATCH_OFFSET,
);

extern "C" {
    fn linux_syscall_entry();
}

const SYS_YIELD: u64 = Syscall::Yield as u64;
const SYS_WRITE: u64 = Syscall::Write as u64;
const SYS_EXIT: u64 = Syscall::Exit as u64;
const SYS_ALLOCATE_CHIP_BUFFER: u64 = Syscall::AllocateChipBuffer as u64;
const SYS_RELEASE_CHIP_BUFFER: u64 = Syscall::ReleaseChipBuffer as u64;
const SYS_SYNC_CHIP_BUFFER: u64 = Syscall::SyncChipBuffer as u64;
const SYS_SUBMIT_COPPER_CHAIN: u64 = Syscall::SubmitCopperChain as u64;
const SYS_CREATE_GPU_SURFACE: u64 = Syscall::CreateGpuSurface as u64;
const SYS_DESTROY_GPU_SURFACE: u64 = Syscall::DestroyGpuSurface as u64;
const SYS_SLEEP_TICKS: u64 = Syscall::SleepTicks as u64;
const SYS_SEND_IPC: u64 = Syscall::SendIpc as u64;
const SYS_RECV_IPC: u64 = Syscall::RecvIpc as u64;
const SYS_RECV_IPC_WAIT: u64 = Syscall::RecvIpcWait as u64;
const SYS_READ_INPUT_EVENTS: u64 = Syscall::ReadInputEvents as u64;
const SYS_PUBLISH_INPUT_BATCH: u64 = Syscall::PublishInputBatch as u64;
const MAX_INPUT_BATCH: usize = 32;
static INPUT_EVENT_SEQUENCE: AtomicU64 = AtomicU64::new(1);
static INPUT_IPC_DELIVERED: AtomicU64 = AtomicU64::new(0);
static INPUT_IPC_DROPPED: AtomicU64 = AtomicU64::new(0);
static INPUT_IPC_DROP_REPORTED: AtomicU64 = AtomicU64::new(0);

const PAGE_SIZE: u64 = 4096;
const USER_LIMIT: u64 = 0x0000_8000_0000_0000;
const MAX_WRITE_LENGTH: usize = 256;

static SYSCALL_COUNT: AtomicU64 = AtomicU64::new(0);
static WRITE_OK_COUNT: AtomicU64 = AtomicU64::new(0);
static ENOSYS_COUNT: AtomicU64 = AtomicU64::new(0);
static EFAULT_COUNT: AtomicU64 = AtomicU64::new(0);
static EBADF_COUNT: AtomicU64 = AtomicU64::new(0);
static CHIP_ALLOC_OK_COUNT: AtomicU64 = AtomicU64::new(0);
static CHIP_RELEASE_OK_COUNT: AtomicU64 = AtomicU64::new(0);
static CHIP_STALE_REJECT_COUNT: AtomicU64 = AtomicU64::new(0);
static CHIP_SYNC_OK_COUNT: AtomicU64 = AtomicU64::new(0);
static COPPER_SUBMIT_OK_COUNT: AtomicU64 = AtomicU64::new(0);
static COPPER_SUBMIT_REJECT_COUNT: AtomicU64 = AtomicU64::new(0);
static IPC_SEND_OK_COUNT: AtomicU64 = AtomicU64::new(0);
static IPC_RECV_OK_COUNT: AtomicU64 = AtomicU64::new(0);
static IPC_RECV_WOULD_BLOCK_COUNT: AtomicU64 = AtomicU64::new(0);
static IPC_REJECT_COUNT: AtomicU64 = AtomicU64::new(0);

fn error(errno: Errno) -> SyscallResult {
    SyscallResult::from_errno(errno)
}

/// Return baseline syscall and Ring-3 TheLevel lifecycle totals.
pub(crate) fn graphics_summary() -> (u64, u64, u64) {
    (
        CHIP_SYNC_OK_COUNT.load(Ordering::SeqCst),
        COPPER_SUBMIT_OK_COUNT.load(Ordering::SeqCst),
        COPPER_SUBMIT_REJECT_COUNT.load(Ordering::SeqCst),
    )
}

pub(crate) fn test_summary() -> (u64, u64, u64, u64, u64, u64, u64, u64) {
    (
        SYSCALL_COUNT.load(Ordering::SeqCst),
        WRITE_OK_COUNT.load(Ordering::SeqCst),
        ENOSYS_COUNT.load(Ordering::SeqCst),
        EFAULT_COUNT.load(Ordering::SeqCst),
        EBADF_COUNT.load(Ordering::SeqCst),
        CHIP_ALLOC_OK_COUNT.load(Ordering::SeqCst),
        CHIP_RELEASE_OK_COUNT.load(Ordering::SeqCst),
        CHIP_STALE_REJECT_COUNT.load(Ordering::SeqCst),
    )
}

/// Ring-3 IPC syscall acceptance totals: sends, receives, empty receives, rejects.
pub(crate) fn ipc_summary() -> (u64, u64, u64, u64) {
    (
        IPC_SEND_OK_COUNT.load(Ordering::SeqCst),
        IPC_RECV_OK_COUNT.load(Ordering::SeqCst),
        IPC_RECV_WOULD_BLOCK_COUNT.load(Ordering::SeqCst),
        IPC_REJECT_COUNT.load(Ordering::SeqCst),
    )
}

/// Input broker IPC delivery totals; queue saturation is counted without
/// emitting a line for every dropped event.
pub(crate) fn input_ipc_summary() -> (u64, u64) {
    (
        INPUT_IPC_DELIVERED.load(Ordering::SeqCst),
        INPUT_IPC_DROPPED.load(Ordering::SeqCst),
    )
}

/// Convert a non-empty user byte range into its inclusive page bounds.
/// The helper performs all endpoint and overflow checks before a page-table
/// walk begins, so read and write validation share identical range semantics.
fn checked_user_page_range(address: u64, length: usize) -> Option<(u64, u64)> {
    if length == 0 {
        return Some((0, 0));
    }
    if address == 0 || address >= USER_LIMIT {
        return None;
    }
    let last = address.checked_add((length - 1) as u64)?;
    if last >= USER_LIMIT {
        return None;
    }
    Some((address & !(PAGE_SIZE - 1), last & !(PAGE_SIZE - 1)))
}

/// Targeted arithmetic-boundary checks for syscall pointer validation.
pub(crate) fn user_range_self_test() -> Result<(), &'static str> {
    if checked_user_page_range(0, 0) != Some((0, 0))
        || checked_user_page_range(0, 1).is_some()
        || checked_user_page_range(USER_LIMIT, 1).is_some()
        || checked_user_page_range(USER_LIMIT - 1, 2).is_some()
        || checked_user_page_range(u64::MAX, 2).is_some()
        || checked_user_page_range(0x400fff, 2) != Some((0x400000, 0x401000))
        || checked_user_page_range(USER_LIMIT - 1, 1)
            != Some((USER_LIMIT - PAGE_SIZE, USER_LIMIT - PAGE_SIZE))
    {
        return Err("user pointer range arithmetic boundary check failed");
    }
    if !validate_user_read(0, 0) || !validate_user_write(USER_LIMIT, 0) {
        return Err("zero-length user pointer compatibility changed");
    }
    Ok(())
}

/// Verify every page in a user-readable range.
pub fn validate_user_read(address: u64, length: usize) -> bool {
    if length == 0 {
        return true;
    }

    let (mut page, last_page) = match checked_user_page_range(address, length) {
        Some(range) => range,
        None => return false,
    };

    loop {
        let mapping = match paging::inspect(page) {
            Some(mapping) => mapping,
            None => return false,
        };

        if !mapping.user {
            return false;
        }

        if page == last_page {
            break;
        }

        page = match page.checked_add(PAGE_SIZE) {
            Some(value) => value,
            None => return false,
        };
    }

    true
}

/// Verify every page in a user-writable range before a kernel copy-out.
pub fn validate_user_write(address: u64, length: usize) -> bool {
    if length == 0 {
        return true;
    }
    let (mut page, last_page) = match checked_user_page_range(address, length) {
        Some(range) => range,
        None => return false,
    };
    loop {
        let mapping = match paging::inspect(page) {
            Some(mapping) => mapping,
            None => return false,
        };
        if !mapping.user || !mapping.writable {
            return false;
        }
        if page == last_page {
            break;
        }
        page = match page.checked_add(PAGE_SIZE) {
            Some(value) => value,
            None => return false,
        };
    }
    true
}

fn ipc_errno(error: crate::ipc::IpcError) -> Errno {
    use crate::ipc::IpcError;
    match error {
        IpcError::InvalidProcess => Errno::NoSuchProcess,
        IpcError::InvalidHandle | IpcError::EndpointClosed => Errno::BadFileDescriptor,
        IpcError::PermissionDenied => Errno::Permission,
        IpcError::InvalidMessageType => Errno::InvalidArgument,
        IpcError::QueueFull => Errno::WouldBlock,
        IpcError::TableFull => Errno::OutOfMemory,
        IpcError::LockFailure | IpcError::WaitQueueFull => Errno::WouldBlock,
    }
}

fn sys_send_ipc(endpoint: u64, message_type: u64, arg0: u64, arg1: u64) -> SyscallResult {
    let sender_pid = match crate::process::current_pid() {
        Ok(pid) => pid,
        Err(_) => return error(Errno::NoSuchProcess),
    };
    match crate::ipc::send(sender_pid, endpoint, message_type, arg0, arg1) {
        Ok(()) => SyscallResult::success(0),
        Err(ipc_error) => error(ipc_errno(ipc_error)),
    }
}

fn sys_recv_ipc(endpoint: u64, output_address: u64) -> SyscallResult {
    let output_length = core::mem::size_of::<abi::IpcMessage>();
    // Validate the entire destination before touching the queue. A bad user
    // pointer must never consume a message that the caller cannot receive.
    if !validate_user_write(output_address, output_length) {
        return error(Errno::Fault);
    }
    let receiver_pid = match crate::process::current_pid() {
        Ok(pid) => pid,
        Err(_) => return error(Errno::NoSuchProcess),
    };
    match crate::ipc::receive(receiver_pid, endpoint) {
        Ok(Some(message)) => {
            let wire_message = abi::IpcMessage {
                sender_pid: message.sender_pid,
                receiver_pid,
                msg_type: message.message_type,
                arg1: message.arg0,
                arg2: message.arg1,
                arg3: message.arg2,
            };
            unsafe {
                core::ptr::write_unaligned(output_address as *mut abi::IpcMessage, wire_message);
            }
            SyscallResult::success(0)
        }
        Ok(None) => error(Errno::WouldBlock),
        Err(ipc_error) => error(ipc_errno(ipc_error)),
    }
}

/// Blocking counterpart to D31's nonblocking `RecvIpc`. An empty queue
/// registers the receiver against the endpoint and parks the process. On wake,
/// the saved user RIP is rewound to the two-byte `int 0x80` instruction so the
/// syscall revalidates the destination and consumes the message exactly once.
fn sys_recv_ipc_wait(frame: &mut crate::idt::ExceptionFrame) -> *mut crate::idt::ExceptionFrame {
    let frame_ptr = frame as *mut crate::idt::ExceptionFrame;
    let output_address = frame.rsi;
    let output_length = core::mem::size_of::<abi::IpcMessage>();
    if !validate_user_write(output_address, output_length) {
        frame.rax = error(Errno::Fault).raw();
        return frame_ptr;
    }
    let receiver_pid = match crate::process::current_pid() {
        Ok(pid) => pid,
        Err(_) => {
            frame.rax = error(Errno::NoSuchProcess).raw();
            return frame_ptr;
        }
    };

    loop {
        match crate::ipc::receive(receiver_pid, frame.rdi) {
            Ok(Some(message)) => {
                let wire_message = abi::IpcMessage {
                    sender_pid: message.sender_pid,
                    receiver_pid,
                    msg_type: message.message_type,
                    arg1: message.arg0,
                    arg2: message.arg1,
                    arg3: message.arg2,
                };
                unsafe {
                    core::ptr::write_unaligned(
                        output_address as *mut abi::IpcMessage,
                        wire_message,
                    );
                }
                frame.rax = SyscallResult::success(0).raw();
                return frame_ptr;
            }
            Ok(None) => match crate::ipc::register_waiter(receiver_pid, frame.rdi) {
                Ok(Some(object_id)) => {
                    return match crate::process::schedule_ipc_wait(frame, object_id) {
                        Ok(next_frame) => next_frame,
                        Err(schedule_error) => {
                            let _ = crate::ipc::unregister_waiter(receiver_pid, frame.rdi);
                            crate::kprintln!(
                                "[IPC-WAIT] FATAL: scheduler could not park receiver: {}",
                                schedule_error
                            );
                            loop {
                                unsafe {
                                    core::arch::asm!("cli; hlt", options(nomem, nostack));
                                }
                            }
                        }
                    };
                }
                // A message appeared before waiter publication. Retry the
                // dequeue while still in the same interrupt-disabled syscall.
                Ok(None) => continue,
                Err(ipc_error) => {
                    frame.rax = error(ipc_errno(ipc_error)).raw();
                    return frame_ptr;
                }
            },
            Err(ipc_error) => {
                frame.rax = error(ipc_errno(ipc_error)).raw();
                return frame_ptr;
            }
        }
    }
}

/// Drain keyboard and mouse SPSC queues for the one authorized Ring-3 broker.
/// The entire destination is validated before any event is consumed.
fn sys_read_input_events(capability: u64, output_address: u64, capacity: u64) -> SyscallResult {
    let capacity = match usize::try_from(capacity) {
        Ok(value) if value != 0 && value <= MAX_INPUT_BATCH => value,
        _ => return error(Errno::InvalidArgument),
    };
    let byte_length = match capacity.checked_mul(core::mem::size_of::<abi::InputEvent>()) {
        Some(value) => value,
        None => return error(Errno::TooBig),
    };
    if !validate_user_write(output_address, byte_length) {
        return error(Errno::Fault);
    }
    let holder_pid = match crate::process::current_pid() {
        Ok(pid) => pid,
        Err(_) => return error(Errno::NoSuchProcess),
    };
    if !crate::capability::validate(
        holder_pid,
        capability,
        crate::capability::ObjectType::Device,
        crate::capability::INPUT_DEVICE_OBJECT,
        abi::CapRights::READ,
    ) {
        return error(Errno::Permission);
    }

    let mut written = 0usize;
    while written < capacity {
        // Alternate sources to avoid starving pointer events during sustained
        // keyboard traffic. The sequence is delivery order, not IRQ timestamp.
        let prefer_mouse = written & 1 != 0;
        let next = if prefer_mouse {
            crate::mouse::next_event()
                .map(|event| abi::InputEvent {
                    sequence: INPUT_EVENT_SEQUENCE.fetch_add(1, Ordering::Relaxed),
                    source: abi::INPUT_SOURCE_MOUSE,
                    kind: abi::INPUT_EVENT_POINTER,
                    buttons: event.buttons,
                    dx: event.dx,
                    dy: event.dy,
                    ..abi::InputEvent::default()
                })
                .or_else(|| {
                    crate::keyboard::next_event().map(|event| abi::InputEvent {
                        sequence: INPUT_EVENT_SEQUENCE.fetch_add(1, Ordering::Relaxed),
                        source: abi::INPUT_SOURCE_KEYBOARD,
                        kind: abi::INPUT_EVENT_KEY,
                        flags: event.pressed as u8,
                        modifiers: event.modifiers,
                        keycode: event.keycode,
                        ascii: event.ascii,
                        ..abi::InputEvent::default()
                    })
                })
        } else {
            crate::keyboard::next_event()
                .map(|event| abi::InputEvent {
                    sequence: INPUT_EVENT_SEQUENCE.fetch_add(1, Ordering::Relaxed),
                    source: abi::INPUT_SOURCE_KEYBOARD,
                    kind: abi::INPUT_EVENT_KEY,
                    flags: event.pressed as u8,
                    modifiers: event.modifiers,
                    keycode: event.keycode,
                    ascii: event.ascii,
                    ..abi::InputEvent::default()
                })
                .or_else(|| {
                    crate::mouse::next_event().map(|event| abi::InputEvent {
                        sequence: INPUT_EVENT_SEQUENCE.fetch_add(1, Ordering::Relaxed),
                        source: abi::INPUT_SOURCE_MOUSE,
                        kind: abi::INPUT_EVENT_POINTER,
                        buttons: event.buttons,
                        dx: event.dx,
                        dy: event.dy,
                        ..abi::InputEvent::default()
                    })
                })
        };
        let Some(event) = next else {
            break;
        };
        unsafe {
            core::ptr::write_unaligned(
                (output_address as *mut abi::InputEvent).add(written),
                event,
            );
        }
        written += 1;
    }
    SyscallResult::success(written as i64)
}

/// Publish events already read by the Ring-3 input broker. The broker must
/// hold WRITE authority for the destination endpoint; each complete 24-byte
/// event is copied from its validated user buffer into a 3-word IPC message.
fn sys_publish_input_batch(endpoint: u64, events_address: u64, count: u64) -> SyscallResult {
    let count = match usize::try_from(count) {
        Ok(value) if value != 0 && value <= MAX_INPUT_BATCH => value,
        _ => return error(Errno::InvalidArgument),
    };
    let byte_length = match count.checked_mul(core::mem::size_of::<abi::InputEvent>()) {
        Some(value) => value,
        None => return error(Errno::TooBig),
    };
    if !validate_user_read(events_address, byte_length) {
        return error(Errno::Fault);
    }
    let sender_pid = match crate::process::current_pid() {
        Ok(pid) => pid,
        Err(_) => return error(Errno::NoSuchProcess),
    };
    let mut delivered = 0usize;
    for index in 0..count {
        let event = unsafe {
            core::ptr::read_unaligned((events_address as *const abi::InputEvent).add(index))
        };
        // The payload words encode the exact C-layout event fields after the
        // sequence number. Reserved bytes are copied as zero by the producer.
        let word1 = u64::from_le_bytes([
            event.source,
            event.kind,
            event.flags,
            event.modifiers,
            event.buttons,
            event.reserved0,
            event.keycode as u8,
            (event.keycode >> 8) as u8,
        ]);
        let word2 = u64::from_le_bytes([
            event.ascii,
            event.reserved1,
            event.dx as u8,
            (event.dx >> 8) as u8,
            event.dy as u8,
            (event.dy >> 8) as u8,
            0,
            0,
        ]);
        match crate::ipc::publish_input_event(sender_pid, endpoint, event.sequence, word1, word2) {
            Ok((count, dropped)) => {
                delivered += count;
                INPUT_IPC_DROPPED.fetch_add(dropped as u64, Ordering::Relaxed);
            }
            Err(crate::ipc::IpcError::PermissionDenied | crate::ipc::IpcError::InvalidHandle) => {
                return error(Errno::Permission);
            }
            Err(_) => return error(Errno::WouldBlock),
        }
    }
    INPUT_IPC_DELIVERED.fetch_add(delivered as u64, Ordering::Relaxed);
    SyscallResult::success(delivered as i64)
}

fn sys_write(fd: u64, address: u64, length: u64) -> SyscallResult {
    if fd != 1 && fd != 2 {
        return error(Errno::BadFileDescriptor);
    }

    let length = match usize::try_from(length) {
        Ok(value) => value,
        Err(_) => return error(Errno::TooBig),
    };

    if length > MAX_WRITE_LENGTH {
        return error(Errno::TooBig);
    }

    if length == 0 {
        return SyscallResult::success(0);
    }

    if !validate_user_read(address, length) {
        return error(Errno::Fault);
    }

    let port = SerialPort;

    for offset in 0..length {
        let byte = unsafe { core::ptr::read_volatile((address as *const u8).add(offset)) };

        port.write_byte(byte);
    }

    SyscallResult::success(length as i64)
}

fn sys_allocate_chip_buffer(byte_len: u64) -> SyscallResult {
    if byte_len == 0 || byte_len > crate::thelevel_resources::MAX_BUFFER_BYTES {
        return error(Errno::InvalidArgument);
    }

    let owner_pid = match crate::process::current_pid() {
        Ok(pid) => pid,
        Err(_) => return error(Errno::NoSuchProcess),
    };

    match crate::thelevel_resources::allocate(owner_pid, byte_len) {
        Ok(handle) if handle <= i64::MAX as u64 => SyscallResult::success(handle as i64),
        Ok(handle) => {
            // This should be unreachable with generation bit 31 reserved.
            let _ = crate::thelevel_resources::free(handle, owner_pid);
            error(Errno::OutOfMemory)
        }
        Err(_) => error(Errno::OutOfMemory),
    }
}

fn sys_release_chip_buffer(handle: u64) -> SyscallResult {
    if handle == 0 {
        return error(Errno::BadFileDescriptor);
    }

    let owner_pid = match crate::process::current_pid() {
        Ok(pid) => pid,
        Err(_) => return error(Errno::NoSuchProcess),
    };

    match crate::thelevel_resources::free(handle, owner_pid) {
        Ok(()) => SyscallResult::success(0),
        Err(_) => error(Errno::BadFileDescriptor),
    }
}

fn sys_sync_chip_buffer(handle: u64) -> SyscallResult {
    if handle == 0 {
        return error(Errno::BadFileDescriptor);
    }
    let owner_pid = match crate::process::current_pid() {
        Ok(pid) => pid,
        Err(_) => return error(Errno::NoSuchProcess),
    };
    let byte_len = match crate::thelevel_resources::buffer_len(handle, owner_pid) {
        Ok(length) => length,
        Err(_) => return error(Errno::BadFileDescriptor),
    };
    if crate::thelevel_resources::validate_range(handle, owner_pid, 0, byte_len, false).is_err() {
        return error(Errno::InvalidArgument);
    }
    // x86-64 uses coherent CPU memory. This publishes CPU writes for either
    // the legacy staged scanout path or a kernel-pinned TheLevel GPU surface;
    // it never exposes a DMA mapping or device address to user mode.
    compiler_fence(Ordering::SeqCst);
    fence(Ordering::SeqCst);
    SyscallResult::success(0)
}

fn sys_create_gpu_surface(width: u64, height: u64) -> SyscallResult {
    let owner_pid = match crate::process::current_pid() {
        Ok(pid) => pid,
        Err(_) => return error(Errno::NoSuchProcess),
    };
    if !crate::capability::allows(owner_pid, abi::CapRights::GRAPHICS_SUBMIT) {
        return error(Errno::Permission);
    }
    let width = match u32::try_from(width) {
        Ok(v) => v,
        Err(_) => return error(Errno::InvalidArgument),
    };
    let height = match u32::try_from(height) {
        Ok(v) => v,
        Err(_) => return error(Errno::InvalidArgument),
    };
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return error(Errno::InvalidArgument);
    }
    match crate::virtio_gpu::create_surface(owner_pid, width, height) {
        Ok((surface_handle, backing_handle)) if backing_handle <= i64::MAX as u64 => {
            crate::kprintln!(
                "[GPU-SYSCALL] PASS: Ring-3 PID {} created managed surface {} with backing {} ({}x{}).",
                owner_pid, surface_handle, backing_handle, width, height
            );
            SyscallResult::success(backing_handle as i64)
        }
        Ok(_) => {
            crate::kprintln!("[GPU-SYSCALL] CreateGpuSurface returned an unrepresentable backing handle for PID {}.", owner_pid);
            error(Errno::OutOfMemory)
        }
        Err(reason) => {
            crate::kprintln!(
                "[GPU-SYSCALL] CreateGpuSurface failed for PID {} ({}x{}): {}",
                owner_pid,
                width,
                height,
                reason
            );
            error(Errno::OutOfMemory)
        }
    }
}

fn sys_destroy_gpu_surface(backing_handle: u64) -> SyscallResult {
    let owner_pid = match crate::process::current_pid() {
        Ok(pid) => pid,
        Err(_) => return error(Errno::NoSuchProcess),
    };
    if !crate::capability::allows(owner_pid, abi::CapRights::GRAPHICS_SUBMIT) {
        return error(Errno::Permission);
    }
    match crate::virtio_gpu::destroy_surface_by_backing(backing_handle, owner_pid) {
        Ok(()) => {
            crate::kprintln!(
                "[GPU-SYSCALL] PASS: Ring-3 PID {} destroyed its managed GPU surface.",
                owner_pid
            );
            SyscallResult::success(0)
        }
        Err(reason) => {
            crate::kprintln!(
                "[GPU-SYSCALL] DestroyGpuSurface failed for PID {}: {}",
                owner_pid,
                reason
            );
            error(Errno::BadFileDescriptor)
        }
    }
}

fn user_handle(raw: u64) -> Result<crate::copperlist::BufferHandle, SyscallResult> {
    crate::copperlist::BufferHandle::new(raw).ok_or(error(Errno::BadFileDescriptor))
}

fn validate_owned_range(
    handle: crate::copperlist::BufferHandle,
    owner_pid: u64,
    offset: u64,
    length: u64,
) -> Result<(), SyscallResult> {
    if crate::thelevel_resources::buffer_len(handle.raw(), owner_pid).is_err() {
        return Err(error(Errno::Permission));
    }
    crate::thelevel_resources::validate_range(handle.raw(), owner_pid, offset, length, false)
        .map_err(|_| error(Errno::InvalidArgument))
}

fn sys_submit_copper_chain(address: u64, count: u64) -> SyscallResult {
    if count == 0 || count > crate::copperlist::MAX_COMMANDS as u64 {
        return error(Errno::InvalidArgument);
    }
    let byte_length = match (count as usize).checked_mul(core::mem::size_of::<CopperCommand>()) {
        Some(length) => length,
        None => return error(Errno::TooBig),
    };
    if !validate_user_read(address, byte_length) {
        return error(Errno::Fault);
    }
    let owner_pid = match crate::process::current_pid() {
        Ok(pid) => pid,
        Err(_) => return error(Errno::NoSuchProcess),
    };
    if !crate::capability::allows(owner_pid, abi::CapRights::GRAPHICS_SUBMIT) {
        COPPER_SUBMIT_REJECT_COUNT.fetch_add(1, Ordering::SeqCst);
        return error(Errno::Permission);
    }

    // Copy and validate the entire untrusted array into a kernel-owned,
    // fixed-capacity CopperList before any backend operation can begin.
    let mut list = crate::copperlist::CopperList::new();
    let mut contains_managed_surface_present = false;
    for index in 0..count as usize {
        let command_address =
            match address.checked_add((index * core::mem::size_of::<CopperCommand>()) as u64) {
                Some(value) => value,
                None => return error(Errno::Fault),
            };
        let raw = unsafe { core::ptr::read_unaligned(command_address as *const CopperCommand) };
        if raw.reserved != 0 {
            COPPER_SUBMIT_REJECT_COUNT.fetch_add(1, Ordering::SeqCst);
            return error(Errno::InvalidArgument);
        }

        let result = match raw.opcode {
            abi::COPPER_OP_NOP => {
                if raw.source != 0
                    || raw.destination != 0
                    || raw.source_offset != 0
                    || raw.destination_offset != 0
                    || raw.length != 0
                    || raw.value != 0
                    || raw.width != 0
                    || raw.height != 0
                    || raw.pitch != 0
                {
                    Err(error(Errno::InvalidArgument))
                } else {
                    list.nop().map_err(|_| error(Errno::InvalidArgument))
                }
            }
            abi::COPPER_OP_FILL => {
                let destination = match user_handle(raw.destination) {
                    Ok(handle) => handle,
                    Err(result) => return result,
                };
                if raw.source != 0
                    || raw.source_offset != 0
                    || raw.width != 0
                    || raw.height != 0
                    || raw.pitch != 0
                {
                    Err(error(Errno::InvalidArgument))
                } else if let Err(result) =
                    validate_owned_range(destination, owner_pid, raw.destination_offset, raw.length)
                {
                    Err(result)
                } else {
                    list.fill(destination, raw.destination_offset, raw.length, raw.value)
                        .map_err(|_| error(Errno::InvalidArgument))
                }
            }
            abi::COPPER_OP_COPY => {
                let source = match user_handle(raw.source) {
                    Ok(handle) => handle,
                    Err(result) => return result,
                };
                let destination = match user_handle(raw.destination) {
                    Ok(handle) => handle,
                    Err(result) => return result,
                };
                if raw.value != 0 || raw.width != 0 || raw.height != 0 || raw.pitch != 0 {
                    Err(error(Errno::InvalidArgument))
                } else if let Err(result) =
                    validate_owned_range(source, owner_pid, raw.source_offset, raw.length)
                {
                    Err(result)
                } else if let Err(result) =
                    validate_owned_range(destination, owner_pid, raw.destination_offset, raw.length)
                {
                    Err(result)
                } else {
                    list.copy(
                        source,
                        destination,
                        raw.source_offset,
                        raw.destination_offset,
                        raw.length,
                    )
                    .map_err(|_| error(Errno::InvalidArgument))
                }
            }
            abi::COPPER_OP_PRESENT => {
                let source = match user_handle(raw.source) {
                    Ok(handle) => handle,
                    Err(result) => return result,
                };
                if raw.destination != 0
                    || raw.source_offset != 0
                    || raw.destination_offset != 0
                    || raw.length != 0
                    || raw.value != 0
                {
                    Err(error(Errno::InvalidArgument))
                } else {
                    let required = match (raw.pitch as u64).checked_mul(raw.height as u64) {
                        Some(value) if value != 0 => value,
                        _ => return error(Errno::InvalidArgument),
                    };
                    if let Err(result) = validate_owned_range(source, owner_pid, 0, required) {
                        Err(result)
                    } else {
                        list.present(source, raw.width, raw.height, raw.pitch)
                            .map_err(|_| error(Errno::InvalidArgument))
                    }
                }
            }
            abi::COPPER_OP_PRESENT_SURFACE => {
                let backing = match user_handle(raw.source) {
                    Ok(handle) => handle,
                    Err(result) => return result,
                };
                if raw.destination != 0
                    || raw.source_offset != 0
                    || raw.destination_offset != 0
                    || raw.length != 0
                    || raw.value != 0
                    || raw.width != 0
                    || raw.height != 0
                    || raw.pitch != 0
                {
                    Err(error(Errno::InvalidArgument))
                } else if crate::thelevel_resources::buffer_len(backing.raw(), owner_pid).is_err() {
                    Err(error(Errno::Permission))
                } else {
                    match list.present_surface(backing) {
                        Ok(()) => {
                            contains_managed_surface_present = true;
                            Ok(())
                        }
                        Err(_) => Err(error(Errno::InvalidArgument)),
                    }
                }
            }
            _ => Err(error(Errno::InvalidArgument)),
        };
        if let Err(result) = result {
            COPPER_SUBMIT_REJECT_COUNT.fetch_add(1, Ordering::SeqCst);
            return result;
        }
    }

    match crate::virtio_gpu::submit_process_copper_list(owner_pid, &list) {
        Ok(fence_id) if fence_id <= i64::MAX as u64 => {
            COPPER_SUBMIT_OK_COUNT.fetch_add(1, Ordering::SeqCst);
            if contains_managed_surface_present {
                crate::kprintln!("[COPPERLIST] PASS: Ring-3 PresentSurface reached VirtIO-GPU and completed synchronously (PID {}, fence {}).", owner_pid, fence_id);
            }
            SyscallResult::success(fence_id as i64)
        }
        Ok(_) => error(Errno::WouldBlock),
        Err(reason) => {
            crate::kprintln!(
                "[COPPER] Ring-3 batch submission failed for PID {}: {}",
                owner_pid,
                reason
            );
            error(Errno::WouldBlock)
        }
    }
}

pub(crate) fn dispatch(frame: &mut crate::idt::ExceptionFrame) -> *mut crate::idt::ExceptionFrame {
    let frame_ptr = frame as *mut crate::idt::ExceptionFrame;
    let frame_address = frame_ptr as u64;

    if frame.vector != 0x80
        || frame.error_code != 0
        || frame.cs != 0x23
        || frame.ss != 0x1B
        // The saved user RFLAGS must retain IF=1 so Ring-3 can receive
        // maskable timer IRQs. IDT vector 0x80 is an interrupt gate, so
        // the CPU clears the live IF bit before entering this dispatcher.
        // Do not confuse saved user IF with the handler's live IF state.
        || (!crate::gdt::is_ring0_stack_address(frame_address)
            && !crate::process::is_current_kernel_stack_address(frame_address))
    {
        crate::kprintln!("[SYSCALL] Invalid syscall entry frame.");
        crate::kprintln!(
            "[SYSCALL] frame={:#018x} vector={:#x} error={:#x} cs={:#x} ss={:#x} rflags={:#018x}",
            frame_address,
            frame.vector,
            frame.error_code,
            frame.cs,
            frame.ss,
            frame.rflags
        );

        loop {
            unsafe {
                core::arch::asm!("cli; hlt", options(nomem, nostack));
            }
        }
    }

    let number = frame.rax;

    let args = SyscallArgs {
        arg0: frame.rdi,
        arg1: frame.rsi,
        arg2: frame.rdx,
        arg3: frame.r10,
        arg4: frame.r8,
        arg5: frame.r9,
    };

    // Native AERA exit remains a direct kernel cleanup transition. Linux
    // dynamic-image finalization is handled by linux_syscall_dispatch above.
    if number == SYS_EXIT {
        // D69: a forked child leaving through the native path is
        // retained as a zombie like a Linux exit, with arg0 as its
        // exit code.
        let _ = crate::process::record_linux_exit(args.arg0);
        match crate::process::exit_target() {
            Ok((stack_top, trampoline)) => {
                frame.rdi = stack_top;
                frame.rip = trampoline;
                frame.cs = 0x08;
                frame.ss = 0x10;
                frame.rsp = stack_top;
                frame.rflags = 0x02;
                frame.rax = 0;
            }
            Err(_) => {
                frame.rax = error(Errno::NoSuchProcess).raw();
            }
        }
        return frame_ptr;
    }

    if number == SYS_SLEEP_TICKS {
        SYSCALL_COUNT.fetch_add(1, Ordering::SeqCst);
        let sleep_ticks = args.arg0;
        if sleep_ticks == 0 || sleep_ticks > crate::process::MAX_SLEEP_TICKS {
            frame.rax = error(Errno::InvalidArgument).raw();
            return frame_ptr;
        }
        return match crate::process::schedule_sleep(frame, sleep_ticks) {
            Ok(next_frame) => next_frame,
            Err(crate::process::SleepScheduleError::Fatal(message)) => {
                crate::kprintln!("[SCHED] FATAL: Sleep scheduling failed: {}", message);
                loop {
                    unsafe {
                        core::arch::asm!("cli; hlt", options(nomem, nostack));
                    }
                }
            }
        };
    }

    if number == SYS_YIELD {
        return match crate::process::schedule_yield(frame) {
            Ok(next_frame) => next_frame,
            Err(error) => {
                crate::kprintln!("[SCHED] FATAL: Yield failed: {}", error);
                loop {
                    unsafe {
                        core::arch::asm!("cli; hlt", options(nomem, nostack));
                    }
                }
            }
        };
    }

    if number == SYS_RECV_IPC_WAIT {
        SYSCALL_COUNT.fetch_add(1, Ordering::SeqCst);
        return sys_recv_ipc_wait(frame);
    }

    let result = match number {
        SYS_WRITE => sys_write(args.arg0, args.arg1, args.arg2),
        SYS_ALLOCATE_CHIP_BUFFER => sys_allocate_chip_buffer(args.arg0),
        SYS_RELEASE_CHIP_BUFFER => sys_release_chip_buffer(args.arg0),
        SYS_SYNC_CHIP_BUFFER => sys_sync_chip_buffer(args.arg0),
        SYS_SUBMIT_COPPER_CHAIN => sys_submit_copper_chain(args.arg0, args.arg1),
        SYS_CREATE_GPU_SURFACE => sys_create_gpu_surface(args.arg0, args.arg1),
        SYS_DESTROY_GPU_SURFACE => sys_destroy_gpu_surface(args.arg0),
        SYS_SEND_IPC => sys_send_ipc(args.arg0, args.arg1, args.arg2, args.arg3),
        SYS_RECV_IPC => sys_recv_ipc(args.arg0, args.arg1),
        SYS_READ_INPUT_EVENTS => sys_read_input_events(args.arg0, args.arg1, args.arg2),
        SYS_PUBLISH_INPUT_BATCH => sys_publish_input_batch(args.arg0, args.arg1, args.arg2),

        _ => error(Errno::NoSys),
    };

    SYSCALL_COUNT.fetch_add(1, Ordering::SeqCst);

    if number == SYS_SEND_IPC {
        if result.value() == 0 {
            IPC_SEND_OK_COUNT.fetch_add(1, Ordering::SeqCst);
        } else {
            IPC_REJECT_COUNT.fetch_add(1, Ordering::SeqCst);
        }
    } else if number == SYS_RECV_IPC {
        if result.value() == 0 {
            IPC_RECV_OK_COUNT.fetch_add(1, Ordering::SeqCst);
        } else if result.value() == Errno::WouldBlock as i64 {
            IPC_RECV_WOULD_BLOCK_COUNT.fetch_add(1, Ordering::SeqCst);
        } else {
            IPC_REJECT_COUNT.fetch_add(1, Ordering::SeqCst);
        }
    }

    // Count successful writes independently of the requested byte length.
    // D21-H extends the diagnostic message but must not change the syscall
    // acceptance count merely because the payload is longer.
    if number == SYS_WRITE && result.value() > 0 {
        WRITE_OK_COUNT.fetch_add(1, Ordering::SeqCst);
    } else if number != SYS_WRITE && result.value() == Errno::NoSys as i64 {
        ENOSYS_COUNT.fetch_add(1, Ordering::SeqCst);
    } else if number == SYS_WRITE && result.value() == Errno::Fault as i64 {
        EFAULT_COUNT.fetch_add(1, Ordering::SeqCst);
    } else if number == SYS_WRITE && result.value() == Errno::BadFileDescriptor as i64 {
        EBADF_COUNT.fetch_add(1, Ordering::SeqCst);
    } else if number == SYS_ALLOCATE_CHIP_BUFFER && result.value() > 0 {
        CHIP_ALLOC_OK_COUNT.fetch_add(1, Ordering::SeqCst);
    } else if number == SYS_RELEASE_CHIP_BUFFER && result.value() == 0 {
        CHIP_RELEASE_OK_COUNT.fetch_add(1, Ordering::SeqCst);
    } else if number == SYS_RELEASE_CHIP_BUFFER && result.value() == Errno::BadFileDescriptor as i64
    {
        CHIP_STALE_REJECT_COUNT.fetch_add(1, Ordering::SeqCst);
    } else if number == SYS_SYNC_CHIP_BUFFER && result.value() == 0 {
        CHIP_SYNC_OK_COUNT.fetch_add(1, Ordering::SeqCst);
    }

    // Successful syscall tracing is intentionally silent in normal boots.
    // Per-call logging made the idle syscall-15 input poll dominate serial logs;
    // acceptance counters and explicit error paths remain the observability API.

    frame.rax = result.raw();
    frame_ptr
}

#[cfg(test)]
mod linux_syscall_tests {
    use super::*;

    #[test]
    fn linux_syscall_frame_matches_saved_register_order() {
        assert_eq!(core::mem::size_of::<LinuxSyscallFrame>(), 15 * 8);
        assert_eq!(core::mem::offset_of!(LinuxSyscallFrame, r15), 0);
        assert_eq!(core::mem::offset_of!(LinuxSyscallFrame, rax), 14 * 8);
    }

    #[test]
    fn linux_errno_translation_uses_linux_numbers() {
        assert_eq!(linux_errno_from_aera(-9), -9); // EBADF
        assert_eq!(linux_errno_from_aera(-14), -14); // EFAULT
        assert_eq!(linux_errno_from_aera(-3), -22); // EINVAL
        assert_eq!(linux_errno_from_aera(-2), -3); // ESRCH
        assert_eq!(linux_errno_from_aera(-5), -12); // ENOMEM
        assert_eq!(linux_errno_from_aera(-4), -11); // EAGAIN
    }

    #[test]
    fn star_selectors_match_existing_gdt_user_descriptors() {
        let syscall_cs = (LINUX_STAR >> 32) as u16;
        let sysret_base = (LINUX_STAR >> 48) as u16;
        assert_eq!(syscall_cs, 0x08);
        assert_eq!(syscall_cs + 8, 0x10);
        // SYSRET loads SS from STAR.base+8 and CS from STAR.base+16.
        assert_eq!(sysret_base + 8, 0x18);
        assert_eq!(sysret_base + 16, 0x20);
        assert_eq!((sysret_base + 8) | 3, 0x1B);
        assert_eq!((sysret_base + 16) | 3, 0x23);
    }
}
