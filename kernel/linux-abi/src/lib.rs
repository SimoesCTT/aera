#![no_std]
//! Linux x86-64 userspace ABI constants and wire layouts for AERA.
//!
//! This crate deliberately contains no syscall dispatcher. Kernel-side
//! translation, pointer validation, process semantics and capability policy
//! are separate implementation milestones.

pub const LINUX_X86_64_SYSCALL_ABI: &str = "linux-x86_64";
pub const LINUX_SYSCALL_MAX_ERRNO: u64 = 4095;
pub const LINUX_AT_FDCWD: i32 = -100;
pub const LINUX_O_RDONLY: u64 = 0;
pub const LINUX_O_WRONLY: u64 = 1;
pub const LINUX_O_RDWR: u64 = 2;
pub const LINUX_O_ACCMODE: u64 = 0o3;
/// Creation/truncation flags implemented by D59. The remaining named
/// flags (O_NOCTTY, O_DSYNC, O_DIRECT, O_NOFOLLOW, O_SYNC, O_PATH) are
/// not implemented yet; they are named so the kernel can reject them
/// explicitly with EINVAL instead of silently ignoring a request it
/// cannot honour.
pub const LINUX_O_CREAT: u64 = 0o100;
pub const LINUX_O_EXCL: u64 = 0o200;
pub const LINUX_O_NOCTTY: u64 = 0o400;
pub const LINUX_O_TRUNC: u64 = 0o1000;
pub const LINUX_O_APPEND: u64 = 0o2000;
pub const LINUX_O_NONBLOCK: u64 = 0o4000;
pub const LINUX_O_DSYNC: u64 = 0o10000;
pub const LINUX_O_DIRECT: u64 = 0o40000;
pub const LINUX_O_LARGEFILE: u64 = 0o100000;
pub const LINUX_O_DIRECTORY: u64 = 0o200000;
pub const LINUX_O_NOFOLLOW: u64 = 0o400000;
pub const LINUX_O_CLOEXEC: u64 = 0o2000000;
pub const LINUX_O_SYNC: u64 = 0o4010000;
pub const LINUX_O_PATH: u64 = 0o10000000;

/// Errno values (positive) used by the pure helpers in this crate.
pub const LINUX_ECHILD: u64 = 10;
pub const LINUX_EAGAIN: u64 = 11;
pub const LINUX_EFAULT: u64 = 14;
pub const LINUX_EINVAL: u64 = 22;
pub const LINUX_ERANGE: u64 = 34;
pub const LINUX_ENAMETOOLONG: u64 = 36;

/// fcntl commands and descriptor flags implemented by D57.
pub const LINUX_F_DUPFD: u64 = 0;
pub const LINUX_F_GETFD: u64 = 1;
pub const LINUX_F_SETFD: u64 = 2;
pub const LINUX_F_GETFL: u64 = 3;
pub const LINUX_F_SETFL: u64 = 4;
pub const LINUX_F_DUPFD_CLOEXEC: u64 = 1030;
pub const LINUX_FD_CLOEXEC: u64 = 1;

pub const LINUX_SEEK_SET: u64 = 0;
pub const LINUX_SEEK_CUR: u64 = 1;
pub const LINUX_SEEK_END: u64 = 2;
pub const LINUX_MAP_FAILED: isize = -1;
pub const LINUX_PROT_NONE: u64 = 0;
pub const LINUX_PROT_READ: u64 = 1;
pub const LINUX_PROT_WRITE: u64 = 2;
pub const LINUX_PROT_EXEC: u64 = 4;
pub const LINUX_MAP_PRIVATE: u64 = 0x02;
pub const LINUX_MAP_ANONYMOUS: u64 = 0x20;
pub const LINUX_ARCH_SET_FS: u64 = 0x1002;
pub const LINUX_ARCH_GET_FS: u64 = 0x1003;

/// Linux x86-64 `struct stat` layout used by newfstatat (144 bytes).
/// Timestamp fields are zero until the filesystem exports FAT timestamps.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinuxStat {
    pub st_dev: u64,
    pub st_ino: u64,
    pub st_nlink: u64,
    pub st_mode: u32,
    pub st_uid: u32,
    pub st_gid: u32,
    pub __pad0: i32,
    pub st_rdev: u64,
    pub st_size: i64,
    pub st_blksize: i64,
    pub st_blocks: i64,
    pub st_atime: i64,
    pub st_atime_nsec: i64,
    pub st_mtime: i64,
    pub st_mtime_nsec: i64,
    pub st_ctime: i64,
    pub st_ctime_nsec: i64,
    pub __reserved: [i64; 3],
}

pub const LINUX_AT_SYMLINK_NOFOLLOW: u64 = 0x100;
/// unlinkat flag asking for directory removal instead of file unlink
/// (implemented by D62, together with legacy `rmdir`). Any other
/// unlinkat flag is rejected with EINVAL.
pub const LINUX_AT_REMOVEDIR: u64 = 0x200;
pub const LINUX_AT_EMPTY_PATH: u64 = 0x1000;
/// renameat2 flags (D61). Only RENAME_NOREPLACE is implemented;
/// RENAME_EXCHANGE and RENAME_WHITEOUT are named so the kernel can
/// reject them explicitly with EINVAL instead of silently ignoring a
/// request it cannot honour.
pub const LINUX_RENAME_NOREPLACE: u64 = 1;
pub const LINUX_RENAME_EXCHANGE: u64 = 2;
pub const LINUX_RENAME_WHITEOUT: u64 = 4;
pub const LINUX_S_IFMT: u32 = 0o170000;
pub const LINUX_S_IFDIR: u32 = 0o040000;
pub const LINUX_S_IFCHR: u32 = 0o020000;
pub const LINUX_S_IFIFO: u32 = 0o010000;
pub const LINUX_S_IFREG: u32 = 0o100000;

/// `d_type` values for linux_dirent64 records.
pub const LINUX_DT_UNKNOWN: u8 = 0;
pub const LINUX_DT_FIFO: u8 = 1;
pub const LINUX_DT_CHR: u8 = 2;
pub const LINUX_DT_DIR: u8 = 4;
pub const LINUX_DT_BLK: u8 = 6;
pub const LINUX_DT_REG: u8 = 8;
pub const LINUX_DT_LNK: u8 = 10;
pub const LINUX_DT_SOCK: u8 = 12;

/// linux_dirent64 fixed header: d_ino (u64), d_off (i64), d_reclen (u16),
/// d_type (u8), then the NUL-terminated name. Records are 8-byte aligned.
pub const LINUX_DIRENT64_HEADER_SIZE: usize = 19;
pub const LINUX_DIRENT64_OFF_INO: usize = 0;
pub const LINUX_DIRENT64_OFF_OFF: usize = 8;
pub const LINUX_DIRENT64_OFF_RECLEN: usize = 16;
pub const LINUX_DIRENT64_OFF_TYPE: usize = 18;
pub const LINUX_DIRENT64_OFF_NAME: usize = 19;

/// Aligned record length for a name, or None if it cannot be represented.
pub const fn dirent64_record_len(name_len: usize) -> Option<usize> {
    let raw = match LINUX_DIRENT64_HEADER_SIZE.checked_add(name_len) {
        Some(value) => match value.checked_add(1) {
            Some(value) => value,
            None => return None,
        },
        None => return None,
    };
    let aligned = match raw.checked_add(7) {
        Some(value) => value & !7,
        None => return None,
    };
    if aligned > u16::MAX as usize {
        None
    } else {
        Some(aligned)
    }
}

/// Encode one linux_dirent64 record into `buffer`. Returns the record
/// length, or None (writing nothing the caller may rely on) when the record
/// does not fit, the name is empty, or the name contains '/' or NUL.
pub fn encode_dirent64(
    buffer: &mut [u8],
    inode: u64,
    cookie: i64,
    d_type: u8,
    name: &[u8],
) -> Option<usize> {
    if name.is_empty() || name.contains(&0) || name.contains(&b'/') {
        return None;
    }
    let record_len = dirent64_record_len(name.len())?;
    if buffer.len() < record_len {
        return None;
    }
    let record = &mut buffer[..record_len];
    record.fill(0);
    record[LINUX_DIRENT64_OFF_INO..LINUX_DIRENT64_OFF_INO + 8]
        .copy_from_slice(&inode.to_le_bytes());
    record[LINUX_DIRENT64_OFF_OFF..LINUX_DIRENT64_OFF_OFF + 8]
        .copy_from_slice(&cookie.to_le_bytes());
    record[LINUX_DIRENT64_OFF_RECLEN..LINUX_DIRENT64_OFF_RECLEN + 2]
        .copy_from_slice(&(record_len as u16).to_le_bytes());
    record[LINUX_DIRENT64_OFF_TYPE] = d_type;
    record[LINUX_DIRENT64_OFF_NAME..LINUX_DIRENT64_OFF_NAME + name.len()].copy_from_slice(name);
    // The byte after the name and all alignment padding stay NUL.
    Some(record_len)
}

/// Validated openat flag set for the D57 process-file-handle slice,
/// extended by D59 with creation/truncation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenFlags {
    /// LINUX_O_RDONLY, LINUX_O_WRONLY, or LINUX_O_RDWR.
    pub access_mode: u64,
    pub append: bool,
    pub cloexec: bool,
    pub nonblock: bool,
    pub directory: bool,
    pub largefile: bool,
    /// O_CREAT: create the file if it does not exist.
    pub create: bool,
    /// O_EXCL: with O_CREAT, fail with EEXIST if the file exists.
    pub excl: bool,
    /// O_TRUNC: truncate an existing regular file to zero length.
    pub trunc: bool,
}

impl OpenFlags {
    pub const fn readable(&self) -> bool {
        self.access_mode == LINUX_O_RDONLY || self.access_mode == LINUX_O_RDWR
    }

    pub const fn writable(&self) -> bool {
        self.access_mode == LINUX_O_WRONLY || self.access_mode == LINUX_O_RDWR
    }

    /// Status flags reported by F_GETFL for this open file description.
    /// O_CREAT/O_EXCL/O_TRUNC are open-time actions, not status flags,
    /// and are never reported here.
    pub const fn status_flags(&self) -> u64 {
        let mut flags = self.access_mode;
        if self.append {
            flags |= LINUX_O_APPEND;
        }
        if self.nonblock {
            flags |= LINUX_O_NONBLOCK;
        }
        if self.largefile {
            flags |= LINUX_O_LARGEFILE;
        }
        flags
    }
}

/// Parse openat flags. Supported: access mode, O_APPEND, O_CLOEXEC,
/// O_NONBLOCK, O_DIRECTORY, O_LARGEFILE, and (D59) O_CREAT, O_EXCL,
/// O_TRUNC. Everything else — including O_NOFOLLOW/O_PATH/O_DIRECT/
/// O_SYNC and unknown bits — is rejected with EINVAL rather than
/// silently ignored. O_EXCL without O_CREAT is accepted and has no
/// effect, matching Linux behaviour for regular files.
pub const fn parse_open_flags(flags: u64) -> Result<OpenFlags, u64> {
    let access_mode = flags & LINUX_O_ACCMODE;
    if access_mode == 3 {
        return Err(LINUX_EINVAL);
    }
    let supported = LINUX_O_ACCMODE
        | LINUX_O_APPEND
        | LINUX_O_CLOEXEC
        | LINUX_O_NONBLOCK
        | LINUX_O_DIRECTORY
        | LINUX_O_LARGEFILE
        | LINUX_O_CREAT
        | LINUX_O_EXCL
        | LINUX_O_TRUNC;
    if flags & !supported != 0 {
        return Err(LINUX_EINVAL);
    }
    Ok(OpenFlags {
        access_mode,
        append: flags & LINUX_O_APPEND != 0,
        cloexec: flags & LINUX_O_CLOEXEC != 0,
        nonblock: flags & LINUX_O_NONBLOCK != 0,
        directory: flags & LINUX_O_DIRECTORY != 0,
        largefile: flags & LINUX_O_LARGEFILE != 0,
        create: flags & LINUX_O_CREAT != 0,
        excl: flags & LINUX_O_EXCL != 0,
        trunc: flags & LINUX_O_TRUNC != 0,
    })
}

/// Validate an F_SETFL argument. Only O_APPEND and O_NONBLOCK are mutable
/// status flags in this slice; access-mode bits are ignored as on Linux.
/// Returns (append, nonblock).
pub const fn parse_setfl_flags(flags: u64) -> Result<(bool, bool), u64> {
    let supported = LINUX_O_ACCMODE | LINUX_O_APPEND | LINUX_O_NONBLOCK;
    if flags & !supported != 0 {
        return Err(LINUX_EINVAL);
    }
    Ok((
        flags & LINUX_O_APPEND != 0,
        flags & LINUX_O_NONBLOCK != 0,
    ))
}

/// Validated `pipe2` flag set for the D67 pipes slice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pipe2Flags {
    /// O_CLOEXEC: both ends close on execve.
    pub cloexec: bool,
    /// O_NONBLOCK: both ends start non-blocking.
    pub nonblock: bool,
}

/// Parse `pipe2` flags. Supported: O_CLOEXEC and O_NONBLOCK.
/// Everything else is rejected with EINVAL rather than silently
/// ignored — including O_DIRECT, which on Linux selects packet
/// mode; packet mode is not implemented in this slice.
pub const fn parse_pipe2_flags(flags: u64) -> Result<Pipe2Flags, u64> {
    let supported = LINUX_O_CLOEXEC | LINUX_O_NONBLOCK;
    if flags & !supported != 0 {
        return Err(LINUX_EINVAL);
    }
    Ok(Pipe2Flags {
        cloexec: flags & LINUX_O_CLOEXEC != 0,
        nonblock: flags & LINUX_O_NONBLOCK != 0,
    })
}

/// `wait4` option flags (D69). Only `WNOHANG` is implemented;
/// `WUNTRACED`/`WCONTINUED` are named so the kernel can reject them
/// explicitly with EINVAL instead of silently ignoring a request it
/// cannot honour (there are no stopped/continued states yet: no
/// signals, no job control).
pub const LINUX_WNOHANG: u64 = 1;
pub const LINUX_WUNTRACED: u64 = 2;
pub const LINUX_WCONTINUED: u64 = 8;

/// Parse `wait4` options. Returns whether `WNOHANG` was requested.
/// Every other bit — including `WUNTRACED`, `WCONTINUED`, and the
/// internal `__WALL`/`__WCLONE` bits — is EINVAL.
pub const fn parse_wait4_options(options: u64) -> Result<bool, u64> {
    if options & !LINUX_WNOHANG != 0 {
        return Err(LINUX_EINVAL);
    }
    Ok(options & LINUX_WNOHANG != 0)
}

/// Encode a normal-exit wait status (D69): `WIFEXITED(status)` is
/// true and `WEXITSTATUS(status)` is the low byte of the exit code,
/// exactly as Linux masks the `exit`/`exit_group` argument.
pub const fn encode_wait_exit_status(exit_code: u64) -> i32 {
    ((exit_code & 0xff) << 8) as i32
}

/// `WIFEXITED`: the child terminated normally (low seven bits zero).
/// Signal statuses do not exist yet, so every status AERA reports
/// satisfies this; the predicate is the Linux one regardless.
pub const fn wait_exited(status: i32) -> bool {
    status & 0x7f == 0
}

/// `WEXITSTATUS`: the exit code byte of a normal-exit status.
pub const fn wait_exit_code(status: i32) -> u64 {
    ((status >> 8) & 0xff) as u64
}

/// Linux x86-64 `struct rusage` layout (144 bytes), written by
/// `wait4` when the caller passes a non-null rusage pointer. AERA
/// does not yet account per-child resource usage, so the kernel
/// writes the zeroed structure; the layout is exact so callers can
/// read every field safely.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinuxRusage {
    pub ru_utime_sec: i64,
    pub ru_utime_usec: i64,
    pub ru_stime_sec: i64,
    pub ru_stime_usec: i64,
    pub ru_maxrss: i64,
    pub ru_ixrss: i64,
    pub ru_idrss: i64,
    pub ru_isrss: i64,
    pub ru_minflt: i64,
    pub ru_majflt: i64,
    pub ru_nswap: i64,
    pub ru_inblock: i64,
    pub ru_oublock: i64,
    pub ru_msgsnd: i64,
    pub ru_msgrcv: i64,
    pub ru_nsignals: i64,
    pub ru_nvcsw: i64,
    pub ru_nivcsw: i64,
}

/// Join a directory-descriptor base path with a relative path into `out`.
/// An absolute `relative` path replaces the base entirely (Linux dirfd
/// semantics). Returns the joined length. Empty relative paths are EINVAL
/// here; callers handle AT_EMPTY_PATH/ENOENT policy before joining.
pub fn join_dir_path(base: &str, relative: &str, out: &mut [u8]) -> Result<usize, u64> {
    if relative.is_empty() {
        return Err(LINUX_EINVAL);
    }
    if relative.starts_with('/') {
        if relative.len() > out.len() {
            return Err(LINUX_ENAMETOOLONG);
        }
        out[..relative.len()].copy_from_slice(relative.as_bytes());
        return Ok(relative.len());
    }
    let base = base.trim_end_matches('/');
    let joined_len = base
        .len()
        .checked_add(1)
        .and_then(|value| value.checked_add(relative.len()))
        .ok_or(LINUX_ENAMETOOLONG)?;
    if joined_len > out.len() {
        return Err(LINUX_ENAMETOOLONG);
    }
    out[..base.len()].copy_from_slice(base.as_bytes());
    out[base.len()] = b'/';
    out[base.len() + 1..joined_len].copy_from_slice(relative.as_bytes());
    Ok(joined_len)
}

/// Normalise an absolute path for storage as a process working
/// directory (D65): duplicate slashes and `.` components collapse,
/// `..` pops the previous component (staying at the root), and a
/// trailing slash is dropped except for the root itself. The volume
/// has no symbolic links, so textual normalisation names the same
/// directory the filesystem walk reaches. Relative paths are EINVAL;
/// a result that does not fit `out` is ENAMETOOLONG. Returns the
/// normalised length; `out[..len]` is `/` or `/comp/...` with no
/// trailing slash.
pub fn normalize_absolute_path(path: &str, out: &mut [u8]) -> Result<usize, u64> {
    if !path.starts_with('/') {
        return Err(LINUX_EINVAL);
    }
    if out.is_empty() {
        return Err(LINUX_ENAMETOOLONG);
    }
    out[0] = b'/';
    let mut len = 1usize;
    for component in path.split('/').filter(|part| !part.is_empty()) {
        if component == "." {
            continue;
        }
        if component == ".." {
            if len > 1 {
                // Truncate to the slash before the last component;
                // a top-level component truncates back to the root.
                let mut index = len - 1;
                while out[index] != b'/' {
                    index -= 1;
                }
                len = if index == 0 { 1 } else { index };
            }
            continue;
        }
        let separator = usize::from(len > 1);
        let new_len = len
            .checked_add(separator)
            .and_then(|value| value.checked_add(component.len()))
            .ok_or(LINUX_ENAMETOOLONG)?;
        if new_len > out.len() {
            return Err(LINUX_ENAMETOOLONG);
        }
        if separator == 1 {
            out[len] = b'/';
        }
        out[len + separator..new_len].copy_from_slice(component.as_bytes());
        len = new_len;
    }
    Ok(len)
}

/// Encode a `getcwd` result (D65): the working-directory path plus a
/// NUL terminator, returning the length including the terminator, as
/// the Linux syscall does. A zero `size` is EINVAL and a `size` too
/// small for path plus terminator is ERANGE, matching Linux; nothing
/// is written on error.
pub fn encode_getcwd(cwd: &[u8], size: usize, out: &mut [u8]) -> Result<usize, u64> {
    if size == 0 {
        return Err(LINUX_EINVAL);
    }
    let needed = cwd.len().checked_add(1).ok_or(LINUX_ERANGE)?;
    if size < needed || out.len() < needed {
        return Err(LINUX_ERANGE);
    }
    out[..cwd.len()].copy_from_slice(cwd);
    out[cwd.len()] = 0;
    Ok(needed)
}

/// Linux x86-64 syscall numbers. Values follow the x86-64 syscall table.
#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syscall {
    Read = 0,
    Write = 1,
    Open = 2,
    Close = 3,
    Stat = 4,
    Fstat = 5,
    Lstat = 6,
    Poll = 7,
    Lseek = 8,
    Mmap = 9,
    Mprotect = 10,
    Munmap = 11,
    Brk = 12,
    RtSigaction = 13,
    RtSigprocmask = 14,
    Ioctl = 16,
    Pread64 = 17,
    Access = 21,
    Pipe = 22,
    Select = 23,
    SchedYield = 24,
    Mremap = 25,
    Dup = 32,
    Dup2 = 33,
    Msync = 26,
    Nanosleep = 35,
    Getpid = 39,
    Socket = 41,
    Connect = 42,
    Accept = 43,
    Sendto = 44,
    Recvfrom = 45,
    Sendmsg = 46,
    Recvmsg = 47,
    Shutdown = 48,
    Bind = 49,
    Listen = 50,
    Getsockname = 51,
    Getpeername = 52,
    Socketpair = 53,
    Clone = 56,
    Fork = 57,
    Vfork = 58,
    Execve = 59,
    Exit = 60,
    Wait4 = 61,
    Kill = 62,
    Uname = 63,
    Fcntl = 72,
    Fsync = 74,
    Getcwd = 79,
    Chdir = 80,
    Fchdir = 81,
    Rename = 82,
    Mkdir = 83,
    Rmdir = 84,
    Unlink = 87,
    Readlink = 89,
    Chmod = 90,
    Getuid = 102,
    Getgid = 104,
    Geteuid = 107,
    Getegid = 108,
    Getppid = 110,
    Getpgrp = 111,
    ArchPrctl = 158,
    Getdents64 = 217,
    SetTidAddress = 218,
    Futex = 202,
    ClockGettime = 228,
    ExitGroup = 231,
    Openat = 257,
    Mkdirat = 258,
    Newfstatat = 262,
    Unlinkat = 263,
    Renameat = 264,
    Dup3 = 292,
    Pipe2 = 293,
    SetRobustList = 273,
    Prlimit64 = 302,
    Renameat2 = 316,
    Getrandom = 318,
    Statx = 332,
}

/// Linux syscall return values in [-4095, -1] encode -errno.
#[inline]
pub const fn is_error_return(value: i64) -> bool {
    value < 0 && value >= -(LINUX_SYSCALL_MAX_ERRNO as i64)
}

/// x86-64 Linux syscall register convention: rax number/result; rdi,rsi,rdx,
/// r10,r8,r9 arguments. This record is descriptive, not a saved trap frame.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyscallArgs {
    pub number: u64,
    pub arg0: u64,
    pub arg1: u64,
    pub arg2: u64,
    pub arg3: u64,
    pub arg4: u64,
    pub arg5: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timespec {
    pub tv_sec: i64,
    pub tv_nsec: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Utsname {
    pub sysname: [u8; 65],
    pub nodename: [u8; 65],
    pub release: [u8; 65],
    pub version: [u8; 65],
    pub machine: [u8; 65],
    pub domainname: [u8; 65],
}

impl Default for Utsname {
    fn default() -> Self {
        Self {
            sysname: [0; 65],
            nodename: [0; 65],
            release: [0; 65],
            version: [0; 65],
            machine: [0; 65],
            domainname: [0; 65],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn syscall_numbers_match_linux_x86_64_contract() {
        assert_eq!(Syscall::Read as u64, 0);
        assert_eq!(Syscall::Write as u64, 1);
        assert_eq!(Syscall::Mmap as u64, 9);
        assert_eq!(Syscall::Clone as u64, 56);
        assert_eq!(Syscall::Execve as u64, 59);
        assert_eq!(Syscall::Exit as u64, 60);
        assert_eq!(Syscall::Futex as u64, 202);
        assert_eq!(Syscall::Openat as u64, 257);
        assert_eq!(Syscall::Read as u64, 0);
        assert_eq!(Syscall::Write as u64, 1);
        assert_eq!(Syscall::Close as u64, 3);
        assert_eq!(Syscall::Dup as u64, 32);
        assert_eq!(Syscall::Lseek as u64, 8);
        assert_eq!(Syscall::Fsync as u64, 74);
        assert_eq!(Syscall::Newfstatat as u64, 262);
        assert_eq!(Syscall::Readlink as u64, 89);
        assert_eq!(Syscall::Getrandom as u64, 318);
        assert_eq!(Syscall::Statx as u64, 332);
        assert_eq!(Syscall::Fstat as u64, 5);
        assert_eq!(Syscall::Dup2 as u64, 33);
        assert_eq!(Syscall::Fcntl as u64, 72);
        assert_eq!(Syscall::Getdents64 as u64, 217);
        assert_eq!(Syscall::Dup3 as u64, 292);
        // D60 unlink: legacy unlink and unlinkat.
        assert_eq!(Syscall::Unlink as u64, 87);
        assert_eq!(Syscall::Unlinkat as u64, 263);
        assert_eq!(LINUX_AT_REMOVEDIR, 0x200);
        // D61 rename: legacy rename, renameat, renameat2 and its flags.
        assert_eq!(Syscall::Rename as u64, 82);
        assert_eq!(Syscall::Renameat as u64, 264);
        assert_eq!(Syscall::Renameat2 as u64, 316);
        assert_eq!(LINUX_RENAME_NOREPLACE, 1);
        assert_eq!(LINUX_RENAME_EXCHANGE, 2);
        assert_eq!(LINUX_RENAME_WHITEOUT, 4);
        // D62 mkdir/rmdir: legacy mkdir/rmdir and mkdirat; AT_REMOVEDIR
        // is asserted with the D60 unlink numbers above.
        assert_eq!(Syscall::Mkdir as u64, 83);
        assert_eq!(Syscall::Rmdir as u64, 84);
        assert_eq!(Syscall::Mkdirat as u64, 258);
        // D67 pipes: legacy pipe and pipe2.
        assert_eq!(Syscall::Pipe as u64, 22);
        assert_eq!(Syscall::Pipe2 as u64, 293);
        assert_eq!(LINUX_S_IFIFO, 0o010000);
        // D65 per-process cwd: getcwd/chdir/fchdir.
        assert_eq!(Syscall::Getcwd as u64, 79);
        assert_eq!(Syscall::Chdir as u64, 80);
        assert_eq!(Syscall::Fchdir as u64, 81);
        // D68 fork first slice: fork/getpid/getppid; clone and
        // vfork numbers exist but stay ENOSYS. D69 implements
        // wait4 (zombie retention) on the number asserted here.
        assert_eq!(Syscall::Getpid as u64, 39);
        assert_eq!(Syscall::Fork as u64, 57);
        assert_eq!(Syscall::Vfork as u64, 58);
        assert_eq!(Syscall::Wait4 as u64, 61);
        assert_eq!(Syscall::Getppid as u64, 110);
    }
    #[test]
    fn linux_l3_open_mode_contract_matches_x86_64() {
        assert_eq!(LINUX_AT_FDCWD, -100);
        assert_eq!(LINUX_O_RDONLY, 0);
        assert_eq!(LINUX_O_WRONLY, 1);
        assert_eq!(LINUX_O_RDWR, 2);
    }

    #[test]
    fn d57_open_flag_contract() {
        assert_eq!(LINUX_O_CREAT, 0o100);
        assert_eq!(LINUX_O_TRUNC, 0o1000);
        assert_eq!(LINUX_O_APPEND, 0o2000);
        assert_eq!(LINUX_O_NONBLOCK, 0o4000);
        assert_eq!(LINUX_O_LARGEFILE, 0o100000);
        assert_eq!(LINUX_O_DIRECTORY, 0o200000);
        assert_eq!(LINUX_O_CLOEXEC, 0o2000000);
        let parsed = parse_open_flags(
            LINUX_O_RDONLY | LINUX_O_CLOEXEC | LINUX_O_DIRECTORY | LINUX_O_LARGEFILE,
        )
        .unwrap();
        assert!(parsed.readable() && !parsed.writable());
        assert!(parsed.cloexec && parsed.directory && parsed.largefile);
        assert_eq!(
            parsed.status_flags(),
            LINUX_O_RDONLY | LINUX_O_LARGEFILE
        );
        let parsed = parse_open_flags(LINUX_O_RDWR | LINUX_O_APPEND | LINUX_O_NONBLOCK).unwrap();
        assert!(parsed.readable() && parsed.writable() && parsed.append && parsed.nonblock);
        // D59: creation/truncation flags parse, and are not status flags.
        let parsed = parse_open_flags(
            LINUX_O_WRONLY | LINUX_O_CREAT | LINUX_O_EXCL | LINUX_O_TRUNC | LINUX_O_APPEND,
        )
        .unwrap();
        assert!(parsed.create && parsed.excl && parsed.trunc);
        assert_eq!(
            parsed.status_flags(),
            LINUX_O_WRONLY | LINUX_O_APPEND
        );
        // Unsupported flags and the reserved access mode are rejected,
        // never silently ignored.
        for flags in [
            3,
            LINUX_O_NOFOLLOW,
            LINUX_O_PATH,
            LINUX_O_DIRECT | LINUX_O_RDWR,
            LINUX_O_SYNC | LINUX_O_WRONLY,
            1 << 40,
        ] {
            assert_eq!(parse_open_flags(flags), Err(LINUX_EINVAL), "{flags:#x}");
        }
        assert_eq!(parse_setfl_flags(LINUX_O_APPEND), Ok((true, false)));
        assert_eq!(
            parse_setfl_flags(LINUX_O_RDWR | LINUX_O_NONBLOCK),
            Ok((false, true))
        );
        assert_eq!(parse_setfl_flags(LINUX_O_DIRECT), Err(LINUX_EINVAL));
        assert_eq!(LINUX_F_DUPFD, 0);
        assert_eq!(LINUX_F_GETFD, 1);
        assert_eq!(LINUX_F_SETFD, 2);
        assert_eq!(LINUX_F_GETFL, 3);
        assert_eq!(LINUX_F_SETFL, 4);
        assert_eq!(LINUX_F_DUPFD_CLOEXEC, 1030);
        assert_eq!(LINUX_FD_CLOEXEC, 1);
        assert_eq!(LINUX_AT_EMPTY_PATH, 0x1000);
    }

    #[test]
    fn d57_dirent64_layout_and_partial_fit() {
        assert_eq!(LINUX_DT_DIR, 4);
        assert_eq!(LINUX_DT_REG, 8);
        assert_eq!(LINUX_DIRENT64_HEADER_SIZE, 19);
        // 19 header + name + NUL, rounded up to 8-byte alignment.
        assert_eq!(dirent64_record_len(1), Some(24));
        assert_eq!(dirent64_record_len(4), Some(24));
        assert_eq!(dirent64_record_len(5), Some(32));
        assert_eq!(dirent64_record_len(255), Some(280));
        let mut buffer = [0xaau8; 64];
        let len = encode_dirent64(&mut buffer, 0x1122_3344, 7, LINUX_DT_REG, b"a.txt").unwrap();
        assert_eq!(len, 32);
        assert_eq!(
            u64::from_le_bytes(buffer[0..8].try_into().unwrap()),
            0x1122_3344
        );
        assert_eq!(i64::from_le_bytes(buffer[8..16].try_into().unwrap()), 7);
        assert_eq!(u16::from_le_bytes(buffer[16..18].try_into().unwrap()), 32);
        assert_eq!(buffer[18], LINUX_DT_REG);
        assert_eq!(&buffer[19..24], b"a.txt");
        assert!(buffer[24..32].iter().all(|&byte| byte == 0));
        // A record that cannot fit is not partially encoded.
        let mut small = [0u8; 31];
        assert_eq!(
            encode_dirent64(&mut small, 1, 1, LINUX_DT_DIR, b"a.txt"),
            None
        );
        assert_eq!(encode_dirent64(&mut buffer, 1, 1, LINUX_DT_DIR, b""), None);
        assert_eq!(
            encode_dirent64(&mut buffer, 1, 1, LINUX_DT_DIR, b"a/b"),
            None
        );
    }

    #[test]
    fn d57_dirfd_path_joining() {
        let mut out = [0u8; 64];
        let len = join_dir_path("/EFI/BOOT", "BOOTX64.EFI", &mut out).unwrap();
        assert_eq!(&out[..len], b"/EFI/BOOT/BOOTX64.EFI");
        let len = join_dir_path("/", "README", &mut out).unwrap();
        assert_eq!(&out[..len], b"/README");
        let len = join_dir_path("/EFI/", "BOOT", &mut out).unwrap();
        assert_eq!(&out[..len], b"/EFI/BOOT");
        // Absolute paths ignore the directory descriptor base.
        let len = join_dir_path("/EFI", "/OTHER/FILE", &mut out).unwrap();
        assert_eq!(&out[..len], b"/OTHER/FILE");
        assert_eq!(join_dir_path("/EFI", "", &mut out), Err(LINUX_EINVAL));
        let mut tiny = [0u8; 4];
        assert_eq!(
            join_dir_path("/EFI", "BOOT", &mut tiny),
            Err(LINUX_ENAMETOOLONG)
        );
    }

    #[test]
    fn d65_cwd_path_normalisation() {
        let mut out = [0u8; 64];
        for (path, expected) in [
            ("/", "/"),
            ("//", "/"),
            ("/EFI/BOOT", "/EFI/BOOT"),
            ("/EFI/BOOT/", "/EFI/BOOT"),
            ("//EFI///BOOT//", "/EFI/BOOT"),
            ("/EFI/./BOOT", "/EFI/BOOT"),
            ("/EFI/BOOT/..", "/EFI"),
            ("/EFI/BOOT/../..", "/"),
            ("/..", "/"),
            ("/../../EFI", "/EFI"),
            ("/EFI/../OTHER/.", "/OTHER"),
            ("/long name/sub dir", "/long name/sub dir"),
            ("/.../..x", "/.../..x"),
        ] {
            let len = normalize_absolute_path(path, &mut out).unwrap();
            assert_eq!(&out[..len], expected.as_bytes(), "{path}");
        }
        assert_eq!(normalize_absolute_path("EFI/BOOT", &mut out), Err(LINUX_EINVAL));
        assert_eq!(normalize_absolute_path("", &mut out), Err(LINUX_EINVAL));
        assert_eq!(normalize_absolute_path(".", &mut out), Err(LINUX_EINVAL));
        let mut tiny = [0u8; 4];
        assert_eq!(
            normalize_absolute_path("/EFI/BOOT", &mut tiny),
            Err(LINUX_ENAMETOOLONG)
        );
        // A path that only fits after `..` collapses still fits.
        let len = normalize_absolute_path("/EFI/../AB", &mut tiny).unwrap();
        assert_eq!(&tiny[..len], b"/AB");
    }

    #[test]
    fn d65_getcwd_encoding() {
        let mut out = [0xaau8; 16];
        // Return length includes the NUL terminator, as on Linux.
        assert_eq!(encode_getcwd(b"/", 16, &mut out), Ok(2));
        assert_eq!(&out[..2], b"/\0");
        assert_eq!(encode_getcwd(b"/EFI/BOOT", 16, &mut out), Ok(10));
        assert_eq!(&out[..10], b"/EFI/BOOT\0");
        // Exact fit is accepted; one byte short is ERANGE and writes
        // nothing the caller may rely on.
        assert_eq!(encode_getcwd(b"/EFI", 5, &mut out), Ok(5));
        assert_eq!(encode_getcwd(b"/EFI", 4, &mut out), Err(LINUX_ERANGE));
        assert_eq!(encode_getcwd(b"/EFI", 0, &mut out), Err(LINUX_EINVAL));
        assert_eq!(LINUX_ERANGE, 34);
    }

    #[test]
    fn d67_pipe2_flag_contract() {
        assert_eq!(
            parse_pipe2_flags(0),
            Ok(Pipe2Flags {
                cloexec: false,
                nonblock: false
            })
        );
        assert_eq!(
            parse_pipe2_flags(LINUX_O_CLOEXEC | LINUX_O_NONBLOCK),
            Ok(Pipe2Flags {
                cloexec: true,
                nonblock: true
            })
        );
        // Packet mode (O_DIRECT), access-mode bits, and unknown bits
        // are rejected, never silently ignored.
        for flags in [
            LINUX_O_DIRECT,
            LINUX_O_WRONLY | LINUX_O_CLOEXEC,
            LINUX_O_APPEND,
            1 << 40,
        ] {
            assert_eq!(parse_pipe2_flags(flags), Err(LINUX_EINVAL), "{flags:#x}");
        }
    }

    #[test]
    fn d69_wait4_option_contract() {
        assert_eq!(LINUX_WNOHANG, 1);
        assert_eq!(LINUX_WUNTRACED, 2);
        assert_eq!(LINUX_WCONTINUED, 8);
        assert_eq!(LINUX_ECHILD, 10);
        assert_eq!(LINUX_EAGAIN, 11);
        assert_eq!(LINUX_EFAULT, 14);
        assert_eq!(parse_wait4_options(0), Ok(false));
        assert_eq!(parse_wait4_options(LINUX_WNOHANG), Ok(true));
        // Stopped/continued reporting and unknown bits are rejected,
        // never silently ignored.
        for options in [
            LINUX_WUNTRACED,
            LINUX_WCONTINUED,
            LINUX_WNOHANG | LINUX_WUNTRACED,
            0x4000_0000, // __WALL
            1 << 40,
        ] {
            assert_eq!(parse_wait4_options(options), Err(LINUX_EINVAL), "{options:#x}");
        }
    }

    #[test]
    fn d69_wait_status_encoding_masks_exit_code() {
        // WEXITSTATUS is the low byte of the exit argument.
        assert_eq!(encode_wait_exit_status(0), 0);
        assert_eq!(encode_wait_exit_status(1), 0x100);
        assert_eq!(encode_wait_exit_status(42), 42 << 8);
        assert_eq!(encode_wait_exit_status(255), 255 << 8);
        assert_eq!(encode_wait_exit_status(256), 0);
        assert_eq!(encode_wait_exit_status(0x1ab), 0xab << 8);
        assert_eq!(encode_wait_exit_status(u64::MAX), 255 << 8);
        for code in [0u64, 1, 42, 127, 255, 256, 511] {
            let status = encode_wait_exit_status(code);
            assert!(wait_exited(status), "{code}");
            assert_eq!(wait_exit_code(status), code & 0xff, "{code}");
        }
        // A signal-style status (low bits nonzero) is not WIFEXITED.
        assert!(!wait_exited(9)); // killed by SIGKILL encoding
        assert!(!wait_exited(0x7f)); // stopped encoding
    }

    #[test]
    fn d69_rusage_layout_matches_x86_64_abi() {
        assert_eq!(core::mem::size_of::<LinuxRusage>(), 144);
        assert_eq!(core::mem::offset_of!(LinuxRusage, ru_utime_sec), 0);
        assert_eq!(core::mem::offset_of!(LinuxRusage, ru_stime_sec), 16);
        assert_eq!(core::mem::offset_of!(LinuxRusage, ru_maxrss), 32);
        assert_eq!(core::mem::offset_of!(LinuxRusage, ru_nivcsw), 136);
        assert_eq!(LinuxRusage::default().ru_maxrss, 0);
    }

    #[test]
    fn linux_error_range_is_exact() {
        assert!(is_error_return(-1));
        assert!(is_error_return(-4095));
        assert!(!is_error_return(-4096));
        assert!(!is_error_return(0));
    }
    #[test]
    fn syscall_argument_layout_is_seven_words() {
        assert_eq!(core::mem::size_of::<SyscallArgs>(), 56);
        assert_eq!(core::mem::size_of::<Timespec>(), 16);
    }

    #[test]
    fn linux_stat_layout_matches_x86_64_newfstatat_abi() {
        assert_eq!(core::mem::size_of::<LinuxStat>(), 144);
        assert_eq!(core::mem::offset_of!(LinuxStat, st_mode), 24);
        assert_eq!(core::mem::offset_of!(LinuxStat, st_size), 48);
        assert_eq!(core::mem::offset_of!(LinuxStat, st_blocks), 64);
        assert_eq!(core::mem::offset_of!(LinuxStat, st_atime), 72);
        assert_eq!(core::mem::offset_of!(LinuxStat, __reserved), 120);
        assert_eq!(LINUX_AT_SYMLINK_NOFOLLOW, 0x100);
        assert_eq!(LINUX_S_IFMT, 0o170000);
        assert_eq!(LINUX_S_IFDIR, 0o040000);
        assert_eq!(LINUX_S_IFREG, 0o100000);
    }

    #[test]
    fn linux_l2_memory_and_tls_constants_match_x86_64_abi() {
        assert_eq!(LINUX_PROT_READ, 1);
        assert_eq!(LINUX_PROT_WRITE, 2);
        assert_eq!(LINUX_PROT_EXEC, 4);
        assert_eq!(LINUX_MAP_PRIVATE | LINUX_MAP_ANONYMOUS, 0x22);
        assert_eq!(LINUX_ARCH_SET_FS, 0x1002);
        assert_eq!(LINUX_ARCH_GET_FS, 0x1003);
    }
}
