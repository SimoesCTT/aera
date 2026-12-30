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
pub const LINUX_E2BIG: u64 = 7;
pub const LINUX_ESRCH: u64 = 3;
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

/// Linux `clone` flag bits (D71 first slice). Only the
/// fork-equivalent subset is implemented: a deep-copied address
/// space, descriptor table, cwd, brk, mmap cursor and FPU image,
/// exactly as `fork`, plus an optional child stack, an optional
/// FS base (`CLONE_SETTLS`), and the three tid-pointer flags.
/// Every sharing/namespace/thread flag is named here so the
/// parser can reject it explicitly with EINVAL instead of
/// silently ignoring a request it cannot honour.
pub const LINUX_SIGCHLD: u64 = 17;
pub const LINUX_CLONE_VM: u64 = 0x0000_0100;
pub const LINUX_CLONE_FS: u64 = 0x0000_0200;
pub const LINUX_CLONE_FILES: u64 = 0x0000_0400;
pub const LINUX_CLONE_SIGHAND: u64 = 0x0000_0800;
pub const LINUX_CLONE_PTRACE: u64 = 0x0000_2000;
pub const LINUX_CLONE_VFORK: u64 = 0x0000_4000;
pub const LINUX_CLONE_PARENT: u64 = 0x0000_8000;
pub const LINUX_CLONE_THREAD: u64 = 0x0001_0000;
pub const LINUX_CLONE_NEWNS: u64 = 0x0002_0000;
pub const LINUX_CLONE_SYSVSEM: u64 = 0x0004_0000;
pub const LINUX_CLONE_SETTLS: u64 = 0x0008_0000;
pub const LINUX_CLONE_PARENT_SETTID: u64 = 0x0010_0000;
pub const LINUX_CLONE_CHILD_CLEARTID: u64 = 0x0020_0000;
pub const LINUX_CLONE_DETACHED: u64 = 0x0040_0000;
pub const LINUX_CLONE_UNTRACED: u64 = 0x0080_0000;
pub const LINUX_CLONE_CHILD_SETTID: u64 = 0x0100_0000;
pub const LINUX_CLONE_NEWCGROUP: u64 = 0x0200_0000;
pub const LINUX_CLONE_NEWUTS: u64 = 0x0400_0000;
pub const LINUX_CLONE_NEWIPC: u64 = 0x0800_0000;
pub const LINUX_CLONE_NEWUSER: u64 = 0x1000_0000;
pub const LINUX_CLONE_NEWPID: u64 = 0x2000_0000;
pub const LINUX_CLONE_NEWNET: u64 = 0x4000_0000;
pub const LINUX_CLONE_IO: u64 = 0x8000_0000;

/// Validated `clone` flag set for the D71 fork-equivalent slice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CloneFlags {
    /// Exit signal (`flags & 0xff`): 0 or `SIGCHLD` only. It is
    /// recorded in the child PCB; since D72 a `SIGCHLD` child
    /// generates `SIGCHLD` to its parent at exit, while a
    /// 0-signal child generates nothing and is still retained
    /// as a zombie for `wait4` (see the D71/D72 docs).
    pub exit_signal: u64,
    /// `CLONE_SETTLS`: the child's FS base is the `tls` argument
    /// instead of the inherited parent FS base.
    pub settls: bool,
    /// `CLONE_PARENT_SETTID`: write the child PID to
    /// `parent_tidptr` in the parent before returning.
    pub parent_settid: bool,
    /// `CLONE_CHILD_SETTID`: write the child PID to
    /// `child_tidptr` in the child's copied address space before
    /// the child is published.
    pub child_settid: bool,
    /// `CLONE_CHILD_CLEARTID`: store `child_tidptr` in the child
    /// PCB and clear it in the child's address space at teardown,
    /// before that space is destroyed. No futex wake exists yet.
    pub child_cleartid: bool,
}

/// Parse `clone` flags for the D71 slice. Supported:
/// `CLONE_SETTLS`, `CLONE_PARENT_SETTID`, `CLONE_CHILD_SETTID`,
/// `CLONE_CHILD_CLEARTID`, and an exit signal of 0 or `SIGCHLD`.
/// Everything else is EINVAL, never silently ignored: the
/// sharing flags (`CLONE_VM`/`CLONE_FS`/`CLONE_FILES`/
/// `CLONE_SIGHAND`/`CLONE_SYSVSEM`), `CLONE_THREAD`,
/// `CLONE_PARENT`, `CLONE_PTRACE`, `CLONE_UNTRACED`,
/// `CLONE_DETACHED`, `CLONE_VFORK` (use the `vfork` syscall),
/// `CLONE_IO`, every namespace flag (`CLONE_NEWNS`/`NEWUTS`/
/// `NEWIPC`/`NEWPID`/`NEWNET`/`NEWCGROUP`/`NEWUSER`, and
/// `CLONE_NEWTIME`, whose 0x80 bit lands in the exit-signal byte
/// as the invalid signal 128), any other exit signal (there are
/// no signals to deliver yet), and any unknown bit.
pub const fn parse_clone_flags(flags: u64) -> Result<CloneFlags, u64> {
    let exit_signal = flags & 0xff;
    if exit_signal != 0 && exit_signal != LINUX_SIGCHLD {
        return Err(LINUX_EINVAL);
    }
    let supported = LINUX_CLONE_SETTLS
        | LINUX_CLONE_PARENT_SETTID
        | LINUX_CLONE_CHILD_CLEARTID
        | LINUX_CLONE_CHILD_SETTID;
    if flags & !0xff & !supported != 0 {
        return Err(LINUX_EINVAL);
    }
    Ok(CloneFlags {
        exit_signal,
        settls: flags & LINUX_CLONE_SETTLS != 0,
        parent_settid: flags & LINUX_CLONE_PARENT_SETTID != 0,
        child_settid: flags & LINUX_CLONE_CHILD_SETTID != 0,
        child_cleartid: flags & LINUX_CLONE_CHILD_CLEARTID != 0,
    })
}

/// Linux x86-64 standard signal numbers (D72 first slice).
/// Only signals 1..=31 exist in this slice: real-time signals
/// (32..=64) are rejected `EINVAL` by `kill`/`rt_sigaction`
/// rather than queued without the `siginfo` machinery they
/// need. Signal 0 is the `kill` existence check, never a
/// deliverable signal.
pub const LINUX_SIGHUP: u64 = 1;
pub const LINUX_SIGINT: u64 = 2;
pub const LINUX_SIGQUIT: u64 = 3;
pub const LINUX_SIGILL: u64 = 4;
pub const LINUX_SIGTRAP: u64 = 5;
pub const LINUX_SIGABRT: u64 = 6;
pub const LINUX_SIGBUS: u64 = 7;
pub const LINUX_SIGFPE: u64 = 8;
pub const LINUX_SIGKILL: u64 = 9;
pub const LINUX_SIGUSR1: u64 = 10;
pub const LINUX_SIGSEGV: u64 = 11;
pub const LINUX_SIGUSR2: u64 = 12;
pub const LINUX_SIGPIPE: u64 = 13;
pub const LINUX_SIGALRM: u64 = 14;
pub const LINUX_SIGTERM: u64 = 15;
pub const LINUX_SIGSTKFLT: u64 = 16;
pub const LINUX_SIGCONT: u64 = 18;
pub const LINUX_SIGSTOP: u64 = 19;
pub const LINUX_SIGTSTP: u64 = 20;
pub const LINUX_SIGTTIN: u64 = 21;
pub const LINUX_SIGTTOU: u64 = 22;
pub const LINUX_SIGURG: u64 = 23;
pub const LINUX_SIGXCPU: u64 = 24;
pub const LINUX_SIGXFSZ: u64 = 25;
pub const LINUX_SIGVTALRM: u64 = 26;
pub const LINUX_SIGPROF: u64 = 27;
pub const LINUX_SIGWINCH: u64 = 28;
pub const LINUX_SIGIO: u64 = 29;
pub const LINUX_SIGPWR: u64 = 30;
pub const LINUX_SIGSYS: u64 = 31;
/// Highest standard signal in the D72 slice.
pub const LINUX_SIGNAL_MAX: u64 = 31;
/// Kernel signal-set size `rt_sigaction`/`rt_sigprocmask`
/// require on x86-64: one 64-bit mask word. Any other
/// `sigsetsize` is `EINVAL`, as on Linux.
pub const LINUX_KERNEL_SIGSET_SIZE: u64 = 8;
/// `SIG_DFL` / `SIG_IGN`. D72 accepted only these two and
/// rejected handler addresses `EINVAL` because delivery did
/// not exist; since D73 a handler address is accepted when
/// it carries `SA_RESTORER` with a user-range restorer (see
/// `linux_validate_sigaction`).
pub const LINUX_SIG_DFL: u64 = 0;
pub const LINUX_SIG_IGN: u64 = 1;
/// `rt_sigprocmask` operations.
pub const LINUX_SIG_BLOCK: u64 = 0;
pub const LINUX_SIG_UNBLOCK: u64 = 1;
pub const LINUX_SIG_SETMASK: u64 = 2;
/// `sigaction` flags. D72 stored them verbatim while only
/// `SA_NOCLDWAIT` changed behaviour; since D73 handler
/// delivery is real and every flag in
/// `LINUX_SA_SUPPORTED_MASK` has its Linux effect except
/// `SA_NOCLDSTOP`, which is accepted and stored but has no
/// observable effect yet (there is no `WUNTRACED` stop
/// reporting for it to suppress). `SA_ONSTACK` and any
/// unknown bit are `EINVAL` at install time rather than
/// silently ignored: there is no alternate signal stack
/// (`sigaltstack` is not implemented), so honouring
/// `SA_ONSTACK` is impossible and pretending would run the
/// handler on the wrong stack.
pub const LINUX_SA_NOCLDSTOP: u64 = 0x0000_0001;
pub const LINUX_SA_NOCLDWAIT: u64 = 0x0000_0002;
pub const LINUX_SA_SIGINFO: u64 = 0x0000_0004;
pub const LINUX_SA_ONSTACK: u64 = 0x0800_0000;
pub const LINUX_SA_RESTART: u64 = 0x1000_0000;
pub const LINUX_SA_NODEFER: u64 = 0x4000_0000;
pub const LINUX_SA_RESETHAND: u64 = 0x8000_0000;
pub const LINUX_SA_RESTORER: u64 = 0x0400_0000;

/// x86-64 kernel `struct sigaction` as `rt_sigaction` copies it
/// (32 bytes): handler, flags, restorer, and the one-word
/// kernel signal mask. This is the kernel layout, not the
/// larger libc user-space `struct sigaction`; libc translates.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinuxSigaction {
    pub handler: u64,
    pub flags: u64,
    pub restorer: u64,
    pub mask: u64,
}

/// Default action of a standard signal (D72), the Linux table.
/// `Core` signals terminate like `Terminate`; AERA produces no
/// core dump, so their wait status carries no `WCOREDUMP` bit
/// (see `encode_wait_signal_status`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinuxSignalDefault {
    Terminate,
    Core,
    Ignore,
    Stop,
    Continue,
}

/// The Linux default-action table for signals 1..=31; `None`
/// outside that range (0 is the existence check, 32..=64 are
/// real-time signals this slice does not implement).
pub const fn linux_signal_default(signal: u64) -> Option<LinuxSignalDefault> {
    use LinuxSignalDefault::*;
    Some(match signal {
        LINUX_SIGHUP | LINUX_SIGINT | LINUX_SIGKILL | LINUX_SIGUSR1
        | LINUX_SIGUSR2 | LINUX_SIGPIPE | LINUX_SIGALRM | LINUX_SIGTERM
        | LINUX_SIGSTKFLT | LINUX_SIGVTALRM | LINUX_SIGPROF | LINUX_SIGIO
        | LINUX_SIGPWR => Terminate,
        LINUX_SIGQUIT | LINUX_SIGILL | LINUX_SIGTRAP | LINUX_SIGABRT
        | LINUX_SIGBUS | LINUX_SIGFPE | LINUX_SIGSEGV | LINUX_SIGXCPU
        | LINUX_SIGXFSZ | LINUX_SIGSYS => Core,
        LINUX_SIGCHLD | LINUX_SIGURG | LINUX_SIGWINCH => Ignore,
        LINUX_SIGCONT => Continue,
        LINUX_SIGSTOP | LINUX_SIGTSTP | LINUX_SIGTTIN | LINUX_SIGTTOU => Stop,
        _ => return None,
    })
}

/// Mask bit for a signal in a kernel signal set (bit
/// `signal - 1`), or 0 outside 1..=64.
pub const fn linux_signal_mask_bit(signal: u64) -> u64 {
    if signal == 0 || signal > 64 {
        0
    } else {
        1u64 << (signal - 1)
    }
}

/// Sanitise a user signal mask as Linux does for the blocked
/// mask and `sa_mask`: `SIGKILL` and `SIGSTOP` can never be
/// blocked, so their bits are silently cleared. Every other
/// bit — including real-time-signal bits this slice cannot
/// generate — is stored and reported verbatim.
pub const fn linux_sanitise_signal_mask(mask: u64) -> u64 {
    mask & !linux_signal_mask_bit(LINUX_SIGKILL)
        & !linux_signal_mask_bit(LINUX_SIGSTOP)
}

/// Encode a signal-death wait status (D72): `WIFSIGNALED` is
/// true and `WTERMSIG` is the signal. The `WCOREDUMP` bit
/// (0x80) is never set: AERA writes no core dump, and the bit
/// means a core was dumped, so claiming it would be false.
pub const fn encode_wait_signal_status(signal: u64) -> i32 {
    (signal & 0x7f) as i32
}

/// `WIFSIGNALED`: terminated by a signal (low seven bits hold
/// the signal, neither 0 nor the stopped marker 0x7f).
pub const fn wait_signaled(status: i32) -> bool {
    let low = status & 0x7f;
    low != 0 && low != 0x7f
}

/// `WTERMSIG`: the signal that terminated the child.
pub const fn wait_term_signal(status: i32) -> u64 {
    (status & 0x7f) as u64
}

/// `WCOREDUMP`: a core dump was produced. Always false for
/// statuses AERA encodes (no core dumps exist yet).
pub const fn wait_core_dumped(status: i32) -> bool {
    status & 0x80 != 0
}

/// `sigaction` flags D73 accepts at install time. Every bit
/// outside this mask — including `SA_ONSTACK` (no alternate
/// signal stack exists) — is `EINVAL`, never silently
/// ignored, so a program cannot believe a behaviour is in
/// force that the kernel does not implement.
pub const LINUX_SA_SUPPORTED_MASK: u64 = LINUX_SA_NOCLDSTOP
    | LINUX_SA_NOCLDWAIT
    | LINUX_SA_SIGINFO
    | LINUX_SA_RESTART
    | LINUX_SA_NODEFER
    | LINUX_SA_RESETHAND
    | LINUX_SA_RESTORER;
/// `EINTR`: a blocking syscall interrupted by a caught
/// signal without `SA_RESTART` returns this after the
/// handler runs (D73).
pub const LINUX_EINTR: u64 = 4;
/// `siginfo.si_code` for a signal sent by `kill` (or
/// generated as if by a process): `SI_USER`.
pub const LINUX_SI_USER: i32 = 0;
/// Exclusive upper bound of the user canonical range every
/// handler, restorer, and restored RIP/RSP must lie below.
pub const LINUX_USER_ADDRESS_LIMIT: u64 = 0x0000_8000_0000_0000;

/// Validate one `rt_sigaction` disposition record (D73),
/// returning `LINUX_EINVAL` for anything the kernel cannot
/// honour exactly. The signal-number and
/// `SIGKILL`/`SIGSTOP` checks are the caller's; this decides
/// the record itself:
///
/// - any flag bit outside `LINUX_SA_SUPPORTED_MASK`
///   (including `SA_ONSTACK`) is `EINVAL`;
/// - `SIG_DFL`/`SIG_IGN` need nothing further (a restorer
///   value is stored and reported verbatim, as on Linux);
/// - a handler address must be a non-null user-range
///   address and must carry `SA_RESTORER` with a non-null
///   user-range restorer. Linux x86-64 requires the
///   restorer for `rt_sigaction` handler delivery (glibc
///   and musl always supply one); without it the handler's
///   return would have nowhere sound to land, so refusing
///   at install time is the honest failure. Whether the
///   handler/restorer pages are actually mapped executable
///   is decided by the CPU on delivery, as on Linux: an
///   unmapped handler faults in Ring 3, it is not an
///   install-time error.
pub const fn linux_validate_sigaction(act: &LinuxSigaction) -> Result<(), u64> {
    if act.flags & !LINUX_SA_SUPPORTED_MASK != 0 {
        return Err(LINUX_EINVAL);
    }
    if act.handler == LINUX_SIG_DFL || act.handler == LINUX_SIG_IGN {
        return Ok(());
    }
    if act.handler >= LINUX_USER_ADDRESS_LIMIT {
        return Err(LINUX_EINVAL);
    }
    if act.flags & LINUX_SA_RESTORER == 0
        || act.restorer == 0
        || act.restorer >= LINUX_USER_ADDRESS_LIMIT
    {
        return Err(LINUX_EINVAL);
    }
    Ok(())
}

/// Whether a disposition record names a user handler (D73):
/// neither `SIG_DFL` nor `SIG_IGN`. Only validated records
/// are ever stored, so this also implies a sound restorer.
pub const fn linux_handler_is_caught(handler: u64) -> bool {
    handler != LINUX_SIG_DFL && handler != LINUX_SIG_IGN
}

/// Sanitise RFLAGS restored from a signal frame (D73). Only
/// the arithmetic flags a Ring-3 program may legitimately
/// carry survive (CF, PF, AF, ZF, SF, OF); TF, DF, IOPL,
/// NT, RF, VM, AC and every reserved/high bit a forged
/// frame supplies are cleared, and the reserved bit plus
/// IF are forced, exactly as the SYSCALL exit stub leaves
/// them. A forged frame therefore cannot restore privileged
/// flags, single-stepping, or a cleared interrupt flag.
pub const fn linux_sanitise_signal_rflags(rflags: u64) -> u64 {
    const USER_ARITHMETIC_FLAGS: u64 =
        (1 << 0) | (1 << 2) | (1 << 4) | (1 << 6) | (1 << 7) | (1 << 11);
    (rflags & USER_ARITHMETIC_FLAGS) | 0x202
}

/// x86-64 `rt_sigframe` size and field offsets (D73), the
/// real Linux layout so a libc restorer and a
/// `SA_SIGINFO` handler read exactly what they expect:
/// `pretcode` (the restorer address the handler returns
/// to), then `ucontext` (`uc_flags`, `uc_link`, `uc_stack`,
/// `uc_mcontext` with the 23 `gregs`, an `fpregs` pointer,
/// reserved words, and the 128-byte `uc_sigmask`), then the
/// 128-byte `siginfo`. The handler is entered with RSP at
/// the frame base, so `[RSP]` is the restorer; the restorer
/// is entered with RSP at frame base + 8, and
/// `rt_sigreturn` reads the frame at `RSP - 8`, as on
/// Linux. `fpregs` is null: FPU/SIMD state is preserved
/// kernel-side in the PCB across the handler (see the D73
/// doc), never restored from a user-supplied image, so a
/// forged frame cannot feed the CPU a crafted XSAVE area.
pub const LINUX_RT_SIGFRAME_SIZE: usize = 560;
pub const LINUX_SIGFRAME_OFF_PRETCODE: usize = 0;
pub const LINUX_SIGFRAME_OFF_UCONTEXT: usize = 8;
pub const LINUX_SIGFRAME_OFF_MCONTEXT: usize = 48;
pub const LINUX_SIGFRAME_OFF_FPREGS: usize = 232;
pub const LINUX_SIGFRAME_OFF_SIGMASK: usize = 304;
pub const LINUX_SIGFRAME_OFF_SIGINFO: usize = 432;
/// `gregs` indices in `uc_mcontext`, the Linux x86-64 order.
pub const LINUX_GREG_R8: usize = 0;
pub const LINUX_GREG_R9: usize = 1;
pub const LINUX_GREG_R10: usize = 2;
pub const LINUX_GREG_R11: usize = 3;
pub const LINUX_GREG_R12: usize = 4;
pub const LINUX_GREG_R13: usize = 5;
pub const LINUX_GREG_R14: usize = 6;
pub const LINUX_GREG_R15: usize = 7;
pub const LINUX_GREG_RDI: usize = 8;
pub const LINUX_GREG_RSI: usize = 9;
pub const LINUX_GREG_RBP: usize = 10;
pub const LINUX_GREG_RBX: usize = 11;
pub const LINUX_GREG_RDX: usize = 12;
pub const LINUX_GREG_RAX: usize = 13;
pub const LINUX_GREG_RCX: usize = 14;
pub const LINUX_GREG_RSP: usize = 15;
pub const LINUX_GREG_RIP: usize = 16;
pub const LINUX_GREG_EFL: usize = 17;
pub const LINUX_GREG_CSGSFS: usize = 18;
pub const LINUX_GREG_OLDMASK: usize = 21;
/// User code/data selectors reported in `gregs[CSGSFS]`
/// (CS in bits 0..16, SS in bits 48..64, as Linux packs
/// them; GS/FS report zero). Decode ignores the field and
/// always restores these selectors, so a forged frame
/// cannot select a kernel descriptor.
pub const LINUX_USER_CS: u64 = 0x23;
pub const LINUX_USER_SS: u64 = 0x1b;

/// The interrupted user context a signal frame carries
/// (D73): every general-purpose register, RIP/RSP/RFLAGS,
/// and the blocked mask to restore on `rt_sigreturn`.
/// Selectors are not carried; they are always the user
/// code/data selectors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinuxSignalContext {
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rdx: u64,
    pub rax: u64,
    pub rcx: u64,
    pub rsp: u64,
    pub rip: u64,
    pub rflags: u64,
    pub blocked_mask: u64,
}

fn put_u64(out: &mut [u8], offset: usize, value: u64) {
    out[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn get_u64(bytes: &[u8], offset: usize) -> u64 {
    let mut word = [0u8; 8];
    word.copy_from_slice(&bytes[offset..offset + 8]);
    u64::from_le_bytes(word)
}

/// Address of the `rt_sigframe` built below `user_rsp`
/// (D73): below the 128-byte red zone, 16-byte aligned so
/// the handler is entered with the SysV stack alignment a
/// called function expects (`RSP % 16 == 8`, the restorer
/// address at `[RSP]`). `None` when the stack pointer is
/// null, outside the user range, or too low to hold the
/// frame; the caller treats that as a fatal delivery
/// failure (`SIGSEGV`), never a frame in kernel memory.
pub const fn linux_rt_sigframe_address(user_rsp: u64) -> Option<u64> {
    if user_rsp == 0 || user_rsp >= LINUX_USER_ADDRESS_LIMIT {
        return None;
    }
    let below = match user_rsp.checked_sub(128 + LINUX_RT_SIGFRAME_SIZE as u64) {
        Some(value) => value,
        None => return None,
    };
    let frame = match (below & !15u64).checked_sub(8) {
        Some(value) => value,
        None => return None,
    };
    if frame == 0 {
        None
    } else {
        Some(frame)
    }
}

/// Encode one `rt_sigframe` (D73) for `signal` sent by
/// `sender_pid` (0 when the sender is unknown, e.g. a
/// signal queued while blocked whose sender was not
/// recorded), returning through `restorer`, resuming
/// `context` on `rt_sigreturn`. The whole frame is written
/// (zero-filled first), so no stale stack bytes leak into
/// `uc_stack`, the reserved words, or `siginfo` padding.
/// `siginfo` carries `si_signo`, `si_code == SI_USER`, and
/// `si_pid == sender_pid`; `si_uid` is 0 (single-user).
pub fn linux_encode_rt_sigframe(
    signal: u64,
    sender_pid: u64,
    restorer: u64,
    context: &LinuxSignalContext,
    out: &mut [u8; LINUX_RT_SIGFRAME_SIZE],
) {
    *out = [0u8; LINUX_RT_SIGFRAME_SIZE];
    put_u64(out, LINUX_SIGFRAME_OFF_PRETCODE, restorer);
    // uc_flags, uc_link, uc_stack (ss_sp/ss_flags/ss_size)
    // stay zero: no alternate stack, no linked context.
    let gregs = LINUX_SIGFRAME_OFF_MCONTEXT;
    let values = [
        context.r8,
        context.r9,
        context.r10,
        context.r11,
        context.r12,
        context.r13,
        context.r14,
        context.r15,
        context.rdi,
        context.rsi,
        context.rbp,
        context.rbx,
        context.rdx,
        context.rax,
        context.rcx,
        context.rsp,
        context.rip,
        linux_sanitise_signal_rflags(context.rflags),
        LINUX_USER_CS | (LINUX_USER_SS << 48),
        0, // REG_ERR
        0, // REG_TRAPNO
        linux_sanitise_signal_mask(context.blocked_mask),
        0, // REG_CR2
    ];
    for (index, value) in values.iter().enumerate() {
        put_u64(out, gregs + index * 8, *value);
    }
    // fpregs stays null (kernel-side FPU preservation).
    put_u64(
        out,
        LINUX_SIGFRAME_OFF_SIGMASK,
        linux_sanitise_signal_mask(context.blocked_mask),
    );
    let info = LINUX_SIGFRAME_OFF_SIGINFO;
    out[info..info + 4].copy_from_slice(&(signal as i32).to_le_bytes());
    // si_errno stays 0; si_code is SI_USER.
    out[info + 8..info + 12].copy_from_slice(&LINUX_SI_USER.to_le_bytes());
    out[info + 16..info + 20]
        .copy_from_slice(&(sender_pid as i32).to_le_bytes());
}

/// Decode and validate an `rt_sigframe` for `rt_sigreturn`
/// (D73). This is the security boundary of handler
/// delivery: the frame is user-writable, so nothing in it
/// is trusted. RIP and RSP must be non-null user-range
/// addresses, RFLAGS is sanitised to arithmetic flags plus
/// IF, the blocked mask is sanitised so `SIGKILL`/`SIGSTOP`
/// stay unblockable, and selectors are not read at all
/// (the caller always restores the user selectors). Any
/// violation is `LINUX_EINVAL`; the caller terminates the
/// process with `SIGSEGV` semantics rather than resuming
/// a forged context, as Linux force-kills a bad sigreturn.
/// A handler may legitimately edit the frame (the
/// `ucontext` it was handed) and the edited registers,
/// RIP/RSP, and mask are honoured within those bounds.
pub fn linux_decode_rt_sigframe(
    bytes: &[u8; LINUX_RT_SIGFRAME_SIZE],
) -> Result<LinuxSignalContext, u64> {
    let gregs = LINUX_SIGFRAME_OFF_MCONTEXT;
    let greg = |index: usize| get_u64(bytes, gregs + index * 8);
    let rip = greg(LINUX_GREG_RIP);
    let rsp = greg(LINUX_GREG_RSP);
    if rip == 0
        || rip >= LINUX_USER_ADDRESS_LIMIT
        || rsp == 0
        || rsp >= LINUX_USER_ADDRESS_LIMIT
    {
        return Err(LINUX_EINVAL);
    }
    Ok(LinuxSignalContext {
        r8: greg(LINUX_GREG_R8),
        r9: greg(LINUX_GREG_R9),
        r10: greg(LINUX_GREG_R10),
        r11: greg(LINUX_GREG_R11),
        r12: greg(LINUX_GREG_R12),
        r13: greg(LINUX_GREG_R13),
        r14: greg(LINUX_GREG_R14),
        r15: greg(LINUX_GREG_R15),
        rdi: greg(LINUX_GREG_RDI),
        rsi: greg(LINUX_GREG_RSI),
        rbp: greg(LINUX_GREG_RBP),
        rbx: greg(LINUX_GREG_RBX),
        rdx: greg(LINUX_GREG_RDX),
        rax: greg(LINUX_GREG_RAX),
        rcx: greg(LINUX_GREG_RCX),
        rsp,
        rip,
        rflags: linux_sanitise_signal_rflags(greg(LINUX_GREG_EFL)),
        blocked_mask: linux_sanitise_signal_mask(get_u64(
            bytes,
            LINUX_SIGFRAME_OFF_SIGMASK,
        )),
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
/// Signal deaths (D72) encode the signal there instead; see
/// `encode_wait_signal_status`.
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

/// Auxiliary-vector tags the kernel can publish truthfully (D74).
/// Only values the kernel genuinely knows are emitted: there is no
/// uid/gid model yet, so `AT_UID`/`AT_GID` are deliberately absent
/// rather than invented.
pub const LINUX_AT_NULL: u64 = 0;
pub const LINUX_AT_PHDR: u64 = 3;
pub const LINUX_AT_PHENT: u64 = 4;
pub const LINUX_AT_PHNUM: u64 = 5;
pub const LINUX_AT_PAGESZ: u64 = 6;
pub const LINUX_AT_BASE: u64 = 7;
pub const LINUX_AT_ENTRY: u64 = 9;

/// D74 execve argument bounds. The initial user stack is one 4 KiB
/// page with no growth yet, so the packed argc/argv/envp/auxv block
/// plus strings must leave `EXEC_STACK_RESERVE` bytes below the
/// entry stack pointer for the program itself. These caps are far
/// below Linux `ARG_MAX`; exceeding any of them is `E2BIG`, as on
/// Linux, and the old image is left intact.
pub const EXEC_MAX_ARGV: usize = 64;
pub const EXEC_MAX_ENVP: usize = 64;
/// Total argv+envp string bytes, including each NUL terminator.
pub const EXEC_MAX_STRING_BYTES: usize = 1536;
pub const EXEC_STACK_RESERVE: usize = 1024;
/// Auxv pairs (including the terminating `AT_NULL` pair) the packer
/// accepts; the dynamic loader publishes seven plus the terminator.
pub const EXEC_AUXV_MAX_PAIRS: usize = 8;

/// Bounded staging for one execve's argv/envp strings, copied out of
/// the old address space before the new image is loaded so a bad
/// pointer (`EFAULT`, decided by the kernel copy) or an over-cap
/// vector (`E2BIG`, decided here) leaves the old image untouched.
/// Strings are byte strings: no UTF-8 requirement, as on Linux.
#[derive(Clone)]
pub struct ExecArgs {
    bytes: [u8; EXEC_MAX_STRING_BYTES],
    used: usize,
    argv: [(u16, u16); EXEC_MAX_ARGV],
    argc: usize,
    envp: [(u16, u16); EXEC_MAX_ENVP],
    envc: usize,
}

impl ExecArgs {
    pub const fn new() -> Self {
        Self {
            bytes: [0; EXEC_MAX_STRING_BYTES],
            used: 0,
            argv: [(0, 0); EXEC_MAX_ARGV],
            argc: 0,
            envp: [(0, 0); EXEC_MAX_ENVP],
            envc: 0,
        }
    }

    pub fn argc(&self) -> usize {
        self.argc
    }

    pub fn envc(&self) -> usize {
        self.envc
    }

    /// String bytes staged so far, including NUL terminators.
    pub fn string_bytes(&self) -> usize {
        self.used
    }

    /// Bytes still available for further strings (with terminators).
    pub fn string_budget(&self) -> usize {
        EXEC_MAX_STRING_BYTES - self.used
    }

    pub fn push_arg(&mut self, value: &[u8]) -> Result<(), u64> {
        if self.argc >= EXEC_MAX_ARGV {
            return Err(LINUX_E2BIG);
        }
        let span = self.stage(value)?;
        self.argv[self.argc] = span;
        self.argc += 1;
        Ok(())
    }

    pub fn push_env(&mut self, value: &[u8]) -> Result<(), u64> {
        if self.envc >= EXEC_MAX_ENVP {
            return Err(LINUX_E2BIG);
        }
        let span = self.stage(value)?;
        self.envp[self.envc] = span;
        self.envc += 1;
        Ok(())
    }

    fn stage(&mut self, value: &[u8]) -> Result<(u16, u16), u64> {
        let needed = value.len().checked_add(1).ok_or(LINUX_E2BIG)?;
        if needed > self.string_budget() {
            return Err(LINUX_E2BIG);
        }
        let start = self.used;
        self.bytes[start..start + value.len()].copy_from_slice(value);
        self.bytes[start + value.len()] = 0;
        self.used += needed;
        Ok((start as u16, value.len() as u16))
    }

    fn string_at(&self, span: (u16, u16)) -> &[u8] {
        &self.bytes[span.0 as usize..span.0 as usize + span.1 as usize]
    }
}

impl Default for ExecArgs {
    fn default() -> Self {
        Self::new()
    }
}

/// Aligned byte length of the packed initial-stack block for the
/// given vector sizes, or `None` on overflow. `auxv_pairs` includes
/// the terminating `AT_NULL` pair. An empty argv counts as one
/// empty string: current Linux inserts an empty `argv[0]` when
/// execve is given a NULL or empty argv, so argc is never zero in
/// the new image.
pub fn exec_stack_packed_len(
    argc: usize,
    envc: usize,
    string_bytes: usize,
    auxv_pairs: usize,
) -> Option<usize> {
    let effective_argc = core::cmp::max(argc, 1);
    let strings = string_bytes.checked_add(usize::from(argc == 0))?;
    let words = 1usize
        .checked_add(effective_argc.checked_add(1)?)?
        .checked_add(envc.checked_add(1)?)?
        .checked_add(auxv_pairs.checked_mul(2)?)?;
    let total = strings.checked_add(words.checked_mul(8)?)?;
    total.checked_add(15).map(|value| value & !15)
}

/// Whether the packed block fits a stack page of `page_len` bytes
/// while leaving `reserve` bytes below the entry stack pointer.
/// The kernel pre-checks with the maximum auxv size before loading
/// the new image, so an over-cap execve fails with `E2BIG` before
/// anything is replaced.
pub fn exec_stack_fits(
    args: &ExecArgs,
    auxv_pairs: usize,
    page_len: usize,
    reserve: usize,
) -> bool {
    match exec_stack_packed_len(args.argc, args.envc, args.used, auxv_pairs) {
        Some(packed) => packed
            .checked_add(reserve)
            .map_or(false, |needed| needed <= page_len),
        None => false,
    }
}

/// Pack the Linux x86-64 initial stack into `out`, the top
/// `out.len()` bytes of the stack page ending at `stack_top`
/// (which must be 16-byte aligned):
///
/// ```text
/// rsp -> argc, argv[0..argc], NULL, envp[0..envc], NULL,
///        auxv pairs..., AT_NULL, 0, [zero padding], strings
/// ```
///
/// Strings sit at the very top of the page in argv-then-envp order;
/// padding between the pointer block and the strings makes the
/// returned entry `rsp` 16-byte aligned, as the ABI requires at
/// `_start`. `auxv` entries are published in the caller's order
/// and the `AT_NULL` terminator is appended here. Returns the
/// entry stack pointer, or `E2BIG` if the block would not fit
/// above `reserve`, or `EINVAL` for a misaligned `stack_top`.
/// Nothing is written on error.
pub fn pack_exec_stack(
    stack_top: u64,
    args: &ExecArgs,
    auxv: &[(u64, u64)],
    reserve: usize,
    out: &mut [u8],
) -> Result<u64, u64> {
    if stack_top % 16 != 0 {
        return Err(LINUX_EINVAL);
    }
    if auxv.len() + 1 > EXEC_AUXV_MAX_PAIRS {
        return Err(LINUX_E2BIG);
    }
    if !exec_stack_fits(args, auxv.len() + 1, out.len(), reserve) {
        return Err(LINUX_E2BIG);
    }
    let packed =
        exec_stack_packed_len(args.argc, args.envc, args.used, auxv.len() + 1)
            .ok_or(LINUX_E2BIG)?;
    let base = stack_top - out.len() as u64;
    let rsp_offset = out.len() - packed;
    // Zero the whole packed region first so padding is deterministic
    // even if the caller hands over a dirty page.
    out[rsp_offset..].fill(0);

    // Strings at the top of the page, argv first, then envp. An
    // empty argv becomes one empty string (see above).
    let string_bytes = args.used + usize::from(args.argc == 0);
    let strings_offset = out.len() - string_bytes;
    let mut cursor = strings_offset;
    let mut argv_addresses = [0u64; EXEC_MAX_ARGV];
    if args.argc == 0 {
        argv_addresses[0] = base + cursor as u64;
        cursor += 1; // the inserted empty string is just its NUL
    } else {
        for (index, span) in args.argv[..args.argc].iter().enumerate() {
            let value = args.string_at(*span);
            argv_addresses[index] = base + cursor as u64;
            out[cursor..cursor + value.len()].copy_from_slice(value);
            cursor += value.len() + 1;
        }
    }
    let mut envp_addresses = [0u64; EXEC_MAX_ENVP];
    for (index, span) in args.envp[..args.envc].iter().enumerate() {
        let value = args.string_at(*span);
        envp_addresses[index] = base + cursor as u64;
        out[cursor..cursor + value.len()].copy_from_slice(value);
        cursor += value.len() + 1;
    }
    debug_assert_eq!(cursor, out.len());

    let effective_argc = core::cmp::max(args.argc, 1);
    let mut word = rsp_offset;
    let mut write_word = |out: &mut [u8], value: u64| {
        out[word..word + 8].copy_from_slice(&value.to_le_bytes());
        word += 8;
    };
    write_word(out, effective_argc as u64);
    for address in &argv_addresses[..effective_argc] {
        write_word(out, *address);
    }
    write_word(out, 0);
    for address in &envp_addresses[..args.envc] {
        write_word(out, *address);
    }
    write_word(out, 0);
    for (tag, value) in auxv {
        write_word(out, *tag);
        write_word(out, *value);
    }
    write_word(out, LINUX_AT_NULL);
    write_word(out, 0);

    Ok(base + rsp_offset as u64)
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
    RtSigreturn = 15,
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
        // D68 fork first slice: fork/getpid/getppid. D69
        // implements wait4 (zombie retention) and D71 implements
        // clone/vfork on the numbers asserted here.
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
    fn d71_clone_flag_contract_supported_subset() {
        assert_eq!(LINUX_SIGCHLD, 17);
        assert_eq!(LINUX_CLONE_SETTLS, 0x0008_0000);
        assert_eq!(LINUX_CLONE_PARENT_SETTID, 0x0010_0000);
        assert_eq!(LINUX_CLONE_CHILD_CLEARTID, 0x0020_0000);
        assert_eq!(LINUX_CLONE_CHILD_SETTID, 0x0100_0000);
        // Bare fork-equivalent clone, with and without SIGCHLD.
        assert_eq!(
            parse_clone_flags(0),
            Ok(CloneFlags {
                exit_signal: 0,
                ..CloneFlags::default()
            })
        );
        assert_eq!(
            parse_clone_flags(LINUX_SIGCHLD),
            Ok(CloneFlags {
                exit_signal: LINUX_SIGCHLD,
                ..CloneFlags::default()
            })
        );
        // Every supported flag together, as a libc thread-style
        // caller would combine them minus the sharing flags.
        let parsed = parse_clone_flags(
            LINUX_SIGCHLD
                | LINUX_CLONE_SETTLS
                | LINUX_CLONE_PARENT_SETTID
                | LINUX_CLONE_CHILD_SETTID
                | LINUX_CLONE_CHILD_CLEARTID,
        )
        .unwrap();
        assert_eq!(parsed.exit_signal, LINUX_SIGCHLD);
        assert!(parsed.settls && parsed.parent_settid);
        assert!(parsed.child_settid && parsed.child_cleartid);
        // Each supported flag alone parses with only itself set.
        for (flag, check) in [
            (LINUX_CLONE_SETTLS, CloneFlags { settls: true, ..CloneFlags::default() }),
            (
                LINUX_CLONE_PARENT_SETTID,
                CloneFlags { parent_settid: true, ..CloneFlags::default() },
            ),
            (
                LINUX_CLONE_CHILD_SETTID,
                CloneFlags { child_settid: true, ..CloneFlags::default() },
            ),
            (
                LINUX_CLONE_CHILD_CLEARTID,
                CloneFlags { child_cleartid: true, ..CloneFlags::default() },
            ),
        ] {
            assert_eq!(parse_clone_flags(flag), Ok(check), "{flag:#x}");
        }
    }

    #[test]
    fn d71_clone_flag_contract_rejects_sharing_namespaces_and_signals() {
        // Every sharing/thread/namespace/tracing flag is EINVAL,
        // alone and combined with supported flags, never ignored.
        for flag in [
            LINUX_CLONE_VM,
            LINUX_CLONE_FS,
            LINUX_CLONE_FILES,
            LINUX_CLONE_SIGHAND,
            LINUX_CLONE_PTRACE,
            LINUX_CLONE_VFORK,
            LINUX_CLONE_PARENT,
            LINUX_CLONE_THREAD,
            LINUX_CLONE_NEWNS,
            LINUX_CLONE_SYSVSEM,
            LINUX_CLONE_DETACHED,
            LINUX_CLONE_UNTRACED,
            LINUX_CLONE_NEWCGROUP,
            LINUX_CLONE_NEWUTS,
            LINUX_CLONE_NEWIPC,
            LINUX_CLONE_NEWUSER,
            LINUX_CLONE_NEWPID,
            LINUX_CLONE_NEWNET,
            LINUX_CLONE_IO,
            1 << 40,
        ] {
            assert_eq!(parse_clone_flags(flag), Err(LINUX_EINVAL), "{flag:#x}");
            assert_eq!(
                parse_clone_flags(flag | LINUX_SIGCHLD | LINUX_CLONE_SETTLS),
                Err(LINUX_EINVAL),
                "{flag:#x}"
            );
        }
        // The thread combination libc actually passes is rejected
        // whole, not degraded into a fork.
        assert_eq!(
            parse_clone_flags(
                LINUX_CLONE_VM
                    | LINUX_CLONE_FS
                    | LINUX_CLONE_FILES
                    | LINUX_CLONE_SIGHAND
                    | LINUX_CLONE_THREAD
                    | LINUX_CLONE_SYSVSEM
                    | LINUX_CLONE_SETTLS
                    | LINUX_CLONE_PARENT_SETTID
                    | LINUX_CLONE_CHILD_CLEARTID
            ),
            Err(LINUX_EINVAL)
        );
        // Exit signals other than 0/SIGCHLD are EINVAL (no signal
        // delivery yet); 0x80 is CLONE_NEWTIME's bit and lands
        // here as the invalid signal 128.
        for signal in [1u64, 9, 16, 18, 64, 0x80, 0xff] {
            assert_eq!(parse_clone_flags(signal), Err(LINUX_EINVAL), "{signal}");
            assert_eq!(
                parse_clone_flags(signal | LINUX_CLONE_PARENT_SETTID),
                Err(LINUX_EINVAL),
                "{signal}"
            );
        }
    }

    #[test]
    fn d72_signal_numbers_defaults_and_mask_contract() {
        // x86-64 standard signal numbers and syscall numbers.
        assert_eq!(Syscall::RtSigaction as u64, 13);
        assert_eq!(Syscall::RtSigprocmask as u64, 14);
        assert_eq!(Syscall::RtSigreturn as u64, 15);
        assert_eq!(Syscall::Kill as u64, 62);
        assert_eq!(LINUX_SIGINT, 2);
        assert_eq!(LINUX_SIGKILL, 9);
        assert_eq!(LINUX_SIGPIPE, 13);
        assert_eq!(LINUX_SIGTERM, 15);
        assert_eq!(LINUX_SIGCHLD, 17);
        assert_eq!(LINUX_SIGCONT, 18);
        assert_eq!(LINUX_SIGSTOP, 19);
        assert_eq!(LINUX_KERNEL_SIGSET_SIZE, 8);
        assert_eq!(LINUX_SIG_DFL, 0);
        assert_eq!(LINUX_SIG_IGN, 1);
        assert_eq!(LINUX_SIG_BLOCK, 0);
        assert_eq!(LINUX_SIG_UNBLOCK, 1);
        assert_eq!(LINUX_SIG_SETMASK, 2);
        assert_eq!(LINUX_SA_NOCLDWAIT, 2);
        assert_eq!(core::mem::size_of::<LinuxSigaction>(), 32);
        assert_eq!(core::mem::offset_of!(LinuxSigaction, flags), 8);
        assert_eq!(core::mem::offset_of!(LinuxSigaction, restorer), 16);
        assert_eq!(core::mem::offset_of!(LinuxSigaction, mask), 24);
        // The full Linux default-action table for 1..=31.
        use LinuxSignalDefault::*;
        let expected = [
            Terminate, Terminate, Core, Core, Core, Core, Core, Core,
            Terminate, Terminate, Core, Terminate, Terminate, Terminate,
            Terminate, Terminate, Ignore, Continue, Stop, Stop, Stop,
            Stop, Ignore, Core, Core, Terminate, Terminate, Ignore,
            Terminate, Terminate, Core,
        ];
        for (index, action) in expected.iter().enumerate() {
            let signal = index as u64 + 1;
            assert_eq!(linux_signal_default(signal), Some(*action), "{signal}");
        }
        // 0 is the existence check and 32.. are real-time signals
        // this slice rejects; neither has a default action here.
        for signal in [0u64, 32, 64, u64::MAX] {
            assert_eq!(linux_signal_default(signal), None, "{signal}");
        }
        // Mask bits are signal-1; SIGKILL/SIGSTOP bits are
        // silently cleared from any user mask, others verbatim
        // (real-time bits included).
        assert_eq!(linux_signal_mask_bit(1), 1);
        assert_eq!(linux_signal_mask_bit(17), 1 << 16);
        assert_eq!(linux_signal_mask_bit(0), 0);
        assert_eq!(linux_signal_mask_bit(65), 0);
        let mask = linux_signal_mask_bit(LINUX_SIGKILL)
            | linux_signal_mask_bit(LINUX_SIGSTOP)
            | linux_signal_mask_bit(LINUX_SIGTERM)
            | (1u64 << 40);
        assert_eq!(
            linux_sanitise_signal_mask(mask),
            linux_signal_mask_bit(LINUX_SIGTERM) | (1u64 << 40)
        );
    }

    #[test]
    fn d72_wait_signal_status_encoding() {
        // Signal death: WIFSIGNALED, WTERMSIG is the signal, and
        // no WCOREDUMP bit (AERA writes no core dump), even for
        // core-default signals like SIGSEGV.
        for signal in [LINUX_SIGINT, LINUX_SIGKILL, LINUX_SIGPIPE, LINUX_SIGSEGV] {
            let status = encode_wait_signal_status(signal);
            assert_eq!(status, signal as i32);
            assert!(wait_signaled(status), "{signal}");
            assert!(!wait_exited(status), "{signal}");
            assert_eq!(wait_term_signal(status), signal);
            assert!(!wait_core_dumped(status), "{signal}");
        }
        // Normal-exit statuses are not signaled, and the stopped
        // marker is neither exited nor signaled.
        assert!(!wait_signaled(encode_wait_exit_status(42)));
        assert!(!wait_signaled(0x7f));
        assert!(!wait_exited(0x7f));
    }

    #[test]
    fn d73_sigaction_validation_requires_restorer_and_known_flags() {
        let handler = LinuxSigaction {
            handler: 0x401000,
            flags: LINUX_SA_RESTORER | LINUX_SA_RESTART | LINUX_SA_SIGINFO,
            restorer: 0x402000,
            mask: 0,
        };
        assert_eq!(linux_validate_sigaction(&handler), Ok(()));
        assert!(linux_handler_is_caught(handler.handler));
        assert!(!linux_handler_is_caught(LINUX_SIG_DFL));
        assert!(!linux_handler_is_caught(LINUX_SIG_IGN));
        // A handler without SA_RESTORER, with a null or
        // kernel-range restorer, or at a kernel-range address
        // is EINVAL: delivery would have nowhere sound to
        // return to.
        for bad in [
            LinuxSigaction { flags: 0, ..handler },
            LinuxSigaction { restorer: 0, ..handler },
            LinuxSigaction {
                restorer: LINUX_USER_ADDRESS_LIMIT,
                ..handler
            },
            LinuxSigaction {
                handler: LINUX_USER_ADDRESS_LIMIT,
                ..handler
            },
            LinuxSigaction {
                handler: u64::MAX,
                ..handler
            },
        ] {
            assert_eq!(linux_validate_sigaction(&bad), Err(LINUX_EINVAL), "{bad:?}");
        }
        // SA_ONSTACK and unknown bits are EINVAL for every
        // disposition, never silently ignored.
        for flags in [LINUX_SA_ONSTACK, 0x8, 1u64 << 40] {
            for disposition in [LINUX_SIG_DFL, LINUX_SIG_IGN, 0x401000] {
                let act = LinuxSigaction {
                    handler: disposition,
                    flags: flags | LINUX_SA_RESTORER,
                    restorer: 0x402000,
                    mask: 0,
                };
                assert_eq!(
                    linux_validate_sigaction(&act),
                    Err(LINUX_EINVAL),
                    "{act:?}"
                );
            }
        }
        // SIG_DFL/SIG_IGN need no restorer; supported flags
        // alone are accepted and stored verbatim by the caller.
        for disposition in [LINUX_SIG_DFL, LINUX_SIG_IGN] {
            let act = LinuxSigaction {
                handler: disposition,
                flags: LINUX_SA_NOCLDWAIT | LINUX_SA_NOCLDSTOP,
                restorer: 0,
                mask: 0,
            };
            assert_eq!(linux_validate_sigaction(&act), Ok(()));
        }
        assert_eq!(LINUX_EINTR, 4);
    }

    #[test]
    fn d73_rt_sigframe_layout_round_trip() {
        // Real Linux x86-64 rt_sigframe offsets.
        assert_eq!(LINUX_RT_SIGFRAME_SIZE, 560);
        assert_eq!(LINUX_SIGFRAME_OFF_UCONTEXT, 8);
        assert_eq!(LINUX_SIGFRAME_OFF_MCONTEXT, 48);
        assert_eq!(LINUX_SIGFRAME_OFF_FPREGS, 232);
        assert_eq!(LINUX_SIGFRAME_OFF_SIGMASK, 304);
        assert_eq!(LINUX_SIGFRAME_OFF_SIGINFO, 432);
        let context = LinuxSignalContext {
            r8: 8,
            r9: 9,
            r10: 10,
            r11: 11,
            r12: 12,
            r13: 13,
            r14: 14,
            r15: 15,
            rdi: 16,
            rsi: 17,
            rbp: 18,
            rbx: 19,
            rdx: 20,
            rax: 21,
            rcx: 22,
            rsp: 0x7fff_0000,
            rip: 0x401234,
            rflags: 0x202 | (1 << 0) | (1 << 6),
            blocked_mask: linux_signal_mask_bit(LINUX_SIGTERM),
        };
        let mut frame = [0xaau8; LINUX_RT_SIGFRAME_SIZE];
        linux_encode_rt_sigframe(LINUX_SIGUSR1, 4242, 0x402000, &context, &mut frame);
        let word = |offset: usize| {
            u64::from_le_bytes(frame[offset..offset + 8].try_into().unwrap())
        };
        assert_eq!(word(LINUX_SIGFRAME_OFF_PRETCODE), 0x402000);
        assert_eq!(word(LINUX_SIGFRAME_OFF_FPREGS), 0);
        assert_eq!(
            word(LINUX_SIGFRAME_OFF_SIGMASK),
            linux_signal_mask_bit(LINUX_SIGTERM)
        );
        // siginfo: si_signo, si_errno 0, si_code SI_USER, si_pid.
        let info = LINUX_SIGFRAME_OFF_SIGINFO;
        assert_eq!(
            i32::from_le_bytes(frame[info..info + 4].try_into().unwrap()),
            LINUX_SIGUSR1 as i32
        );
        assert_eq!(
            i32::from_le_bytes(frame[info + 8..info + 12].try_into().unwrap()),
            LINUX_SI_USER
        );
        assert_eq!(
            i32::from_le_bytes(frame[info + 16..info + 20].try_into().unwrap()),
            4242
        );
        // No stale bytes survive anywhere the layout is zero.
        assert!(frame[8..48].iter().all(|byte| *byte == 0));
        assert!(frame[240..304].iter().all(|byte| *byte == 0));
        // Round trip restores the context exactly (flags and
        // mask were already sanitised).
        assert_eq!(linux_decode_rt_sigframe(&frame), Ok(context));
        // Frame placement: below the red zone, handler-entry
        // alignment RSP % 16 == 8, whole frame below user_rsp.
        let address = linux_rt_sigframe_address(0x7fff_1000).unwrap();
        assert_eq!(address % 16, 8);
        assert!(address + LINUX_RT_SIGFRAME_SIZE as u64 <= 0x7fff_1000 - 128);
        for rsp in [0u64, 100, LINUX_USER_ADDRESS_LIMIT, u64::MAX] {
            assert_eq!(linux_rt_sigframe_address(rsp), None, "{rsp:#x}");
        }
    }

    #[test]
    fn d73_sigreturn_validation_rejects_forged_frames() {
        let context = LinuxSignalContext {
            rsp: 0x7fff_0000,
            rip: 0x401000,
            rflags: 0x202,
            blocked_mask: 0,
            ..LinuxSignalContext::default()
        };
        let mut frame = [0u8; LINUX_RT_SIGFRAME_SIZE];
        linux_encode_rt_sigframe(LINUX_SIGTERM, 1, 0x402000, &context, &mut frame);
        let greg_offset = |index: usize| LINUX_SIGFRAME_OFF_MCONTEXT + index * 8;
        let set_word = |frame: &mut [u8; LINUX_RT_SIGFRAME_SIZE],
                        offset: usize,
                        value: u64| {
            frame[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
        };
        // Kernel-range or null RIP/RSP are EINVAL: a forged
        // frame cannot resume in kernel memory.
        for (index, value) in [
            (LINUX_GREG_RIP, 0u64),
            (LINUX_GREG_RIP, LINUX_USER_ADDRESS_LIMIT),
            (LINUX_GREG_RIP, 0xffff_8000_0000_0000),
            (LINUX_GREG_RSP, 0),
            (LINUX_GREG_RSP, LINUX_USER_ADDRESS_LIMIT),
            (LINUX_GREG_RSP, u64::MAX),
        ] {
            let mut forged = frame;
            set_word(&mut forged, greg_offset(index), value);
            assert_eq!(
                linux_decode_rt_sigframe(&forged),
                Err(LINUX_EINVAL),
                "{index} {value:#x}"
            );
        }
        // Privileged RFLAGS bits (IOPL, VM, TF, DF, NT, RF,
        // AC, reserved/high bits) and a cleared IF are
        // sanitised away; arithmetic flags survive.
        let mut forged = frame;
        set_word(
            &mut forged,
            greg_offset(LINUX_GREG_EFL),
            u64::MAX & !(1 << 9),
        );
        let decoded = linux_decode_rt_sigframe(&forged).unwrap();
        assert_eq!(
            decoded.rflags,
            0x202 | (1 << 0) | (1 << 2) | (1 << 4) | (1 << 6) | (1 << 7) | (1 << 11)
        );
        assert_eq!(linux_sanitise_signal_rflags(0), 0x202);
        // A forged mask cannot block SIGKILL/SIGSTOP.
        let mut forged = frame;
        set_word(&mut forged, LINUX_SIGFRAME_OFF_SIGMASK, u64::MAX);
        let decoded = linux_decode_rt_sigframe(&forged).unwrap();
        assert_eq!(
            decoded.blocked_mask
                & (linux_signal_mask_bit(LINUX_SIGKILL)
                    | linux_signal_mask_bit(LINUX_SIGSTOP)),
            0
        );
        // A handler-edited frame within bounds is honoured.
        let mut edited = frame;
        set_word(&mut edited, greg_offset(LINUX_GREG_RAX), 1234);
        set_word(&mut edited, greg_offset(LINUX_GREG_RIP), 0x403000);
        let decoded = linux_decode_rt_sigframe(&edited).unwrap();
        assert_eq!(decoded.rax, 1234);
        assert_eq!(decoded.rip, 0x403000);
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

    fn read_word(page: &[u8], stack_top: u64, address: u64) -> u64 {
        let offset = (address - (stack_top - page.len() as u64)) as usize;
        u64::from_le_bytes(page[offset..offset + 8].try_into().unwrap())
    }

    fn read_string(page: &[u8], stack_top: u64, address: u64) -> &[u8] {
        let offset = (address - (stack_top - page.len() as u64)) as usize;
        let end = page[offset..].iter().position(|byte| *byte == 0).unwrap();
        &page[offset..offset + end]
    }

    #[test]
    fn d74_exec_stack_layout_order_alignment_and_termination() {
        let mut args = ExecArgs::new();
        args.push_arg(b"/bin/sh").unwrap();
        args.push_arg(b"-c").unwrap();
        args.push_arg(b"echo hi").unwrap();
        args.push_env(b"PATH=/bin").unwrap();
        args.push_env(b"TERM=xterm").unwrap();
        let auxv = [(LINUX_AT_PAGESZ, 4096), (LINUX_AT_ENTRY, 0x401000)];
        let stack_top = 0x802000u64;
        let mut page = [0xaau8; 4096];
        let rsp = pack_exec_stack(stack_top, &args, &auxv, EXEC_STACK_RESERVE, &mut page)
            .unwrap();
        assert_eq!(rsp % 16, 0);
        assert!(rsp >= stack_top - 4096 + EXEC_STACK_RESERVE as u64);
        assert_eq!(read_word(&page, stack_top, rsp), 3);
        let argv0 = read_word(&page, stack_top, rsp + 8);
        let argv1 = read_word(&page, stack_top, rsp + 16);
        let argv2 = read_word(&page, stack_top, rsp + 24);
        assert_eq!(read_word(&page, stack_top, rsp + 32), 0);
        let env0 = read_word(&page, stack_top, rsp + 40);
        let env1 = read_word(&page, stack_top, rsp + 48);
        assert_eq!(read_word(&page, stack_top, rsp + 56), 0);
        assert_eq!(read_string(&page, stack_top, argv0), b"/bin/sh");
        assert_eq!(read_string(&page, stack_top, argv1), b"-c");
        assert_eq!(read_string(&page, stack_top, argv2), b"echo hi");
        assert_eq!(read_string(&page, stack_top, env0), b"PATH=/bin");
        assert_eq!(read_string(&page, stack_top, env1), b"TERM=xterm");
        // Strings are above the pointer block, argv before envp, and
        // the last string ends exactly at the stack top.
        assert!(argv0 < argv1 && argv1 < argv2 && argv2 < env0 && env0 < env1);
        assert_eq!(env1 + 11, stack_top);
        // Auxv follows envp in caller order, AT_NULL terminated.
        assert_eq!(read_word(&page, stack_top, rsp + 64), LINUX_AT_PAGESZ);
        assert_eq!(read_word(&page, stack_top, rsp + 72), 4096);
        assert_eq!(read_word(&page, stack_top, rsp + 80), LINUX_AT_ENTRY);
        assert_eq!(read_word(&page, stack_top, rsp + 88), 0x401000);
        assert_eq!(read_word(&page, stack_top, rsp + 96), LINUX_AT_NULL);
        assert_eq!(read_word(&page, stack_top, rsp + 104), 0);
    }

    #[test]
    fn d74_empty_argv_inserts_empty_argv0_and_empty_envp_is_null() {
        let args = ExecArgs::new();
        let stack_top = 0x802000u64;
        let mut page = [0xaau8; 4096];
        let rsp = pack_exec_stack(
            stack_top,
            &args,
            &[(LINUX_AT_PAGESZ, 4096)],
            EXEC_STACK_RESERVE,
            &mut page,
        )
        .unwrap();
        assert_eq!(rsp % 16, 0);
        assert_eq!(read_word(&page, stack_top, rsp), 1);
        let argv0 = read_word(&page, stack_top, rsp + 8);
        assert_eq!(read_string(&page, stack_top, argv0), b"");
        assert_eq!(argv0 + 1, stack_top);
        assert_eq!(read_word(&page, stack_top, rsp + 16), 0);
        assert_eq!(read_word(&page, stack_top, rsp + 24), 0);
        assert_eq!(read_word(&page, stack_top, rsp + 32), LINUX_AT_PAGESZ);
        assert_eq!(read_word(&page, stack_top, rsp + 48), LINUX_AT_NULL);
    }

    #[test]
    fn d74_argv_without_envp_and_envp_without_argv() {
        let stack_top = 0x802000u64;
        let mut args = ExecArgs::new();
        args.push_arg(b"prog").unwrap();
        let mut page = [0u8; 4096];
        let rsp = pack_exec_stack(stack_top, &args, &[], EXEC_STACK_RESERVE, &mut page)
            .unwrap();
        assert_eq!(read_word(&page, stack_top, rsp), 1);
        assert_eq!(read_word(&page, stack_top, rsp + 16), 0);
        assert_eq!(read_word(&page, stack_top, rsp + 24), 0);
        assert_eq!(read_word(&page, stack_top, rsp + 32), LINUX_AT_NULL);
        assert_eq!(read_word(&page, stack_top, rsp + 40), 0);

        let mut args = ExecArgs::new();
        args.push_env(b"A=1").unwrap();
        let mut page = [0u8; 4096];
        let rsp = pack_exec_stack(stack_top, &args, &[], EXEC_STACK_RESERVE, &mut page)
            .unwrap();
        assert_eq!(read_word(&page, stack_top, rsp), 1);
        let argv0 = read_word(&page, stack_top, rsp + 8);
        assert_eq!(read_string(&page, stack_top, argv0), b"");
        assert_eq!(read_word(&page, stack_top, rsp + 16), 0);
        let env0 = read_word(&page, stack_top, rsp + 24);
        assert_eq!(read_string(&page, stack_top, env0), b"A=1");
        assert_eq!(read_word(&page, stack_top, rsp + 32), 0);
        assert_eq!(read_word(&page, stack_top, rsp + 40), LINUX_AT_NULL);
    }

    #[test]
    fn d74_count_and_string_caps_are_e2big_at_the_boundary() {
        let mut args = ExecArgs::new();
        for _ in 0..EXEC_MAX_ARGV {
            args.push_arg(b"x").unwrap();
        }
        assert_eq!(args.push_arg(b"x"), Err(LINUX_E2BIG));
        let mut args = ExecArgs::new();
        for _ in 0..EXEC_MAX_ENVP {
            args.push_env(b"y").unwrap();
        }
        assert_eq!(args.push_env(b"y"), Err(LINUX_E2BIG));

        // One string filling the whole budget exactly is accepted;
        // one byte more, or any further string, is E2BIG.
        let mut args = ExecArgs::new();
        let exact = [b'a'; EXEC_MAX_STRING_BYTES - 1];
        args.push_arg(&exact).unwrap();
        assert_eq!(args.string_budget(), 0);
        assert_eq!(args.push_env(b""), Err(LINUX_E2BIG));
        let mut args = ExecArgs::new();
        let over = [b'a'; EXEC_MAX_STRING_BYTES];
        assert_eq!(args.push_arg(&over), Err(LINUX_E2BIG));
        assert_eq!(args.argc(), 0);
    }

    #[test]
    fn d74_pack_rejects_oversize_and_misalignment_without_writing() {
        // Maximum vectors and strings cannot fit a 4 KiB page above
        // the reserve, even though staging accepted them.
        let mut args = ExecArgs::new();
        for _ in 0..EXEC_MAX_ARGV {
            args.push_arg(b"0123456789").unwrap();
        }
        for _ in 0..EXEC_MAX_ENVP {
            args.push_env(b"0123456789").unwrap();
        }
        // The staging caps are sized so a full vector always fits
        // the real 4 KiB page above the reserve; a smaller page or
        // a larger reserve is what makes the packer itself refuse.
        assert!(exec_stack_fits(&args, EXEC_AUXV_MAX_PAIRS, 4096, EXEC_STACK_RESERVE));
        assert!(!exec_stack_fits(&args, EXEC_AUXV_MAX_PAIRS, 2048, EXEC_STACK_RESERVE));
        let mut page = [0xaau8; 2048];
        assert_eq!(
            pack_exec_stack(0x802000, &args, &[], EXEC_STACK_RESERVE, &mut page),
            Err(LINUX_E2BIG)
        );
        assert!(page.iter().all(|byte| *byte == 0xaa));

        let mut page = [0xaau8; 4096];
        assert_eq!(
            pack_exec_stack(0x802008, &ExecArgs::new(), &[], 0, &mut page),
            Err(LINUX_EINVAL)
        );
        assert!(page.iter().all(|byte| *byte == 0xaa));

        // More auxv pairs than the packer accepts is E2BIG.
        let auxv = [(LINUX_AT_PAGESZ, 4096); EXEC_AUXV_MAX_PAIRS];
        assert_eq!(
            pack_exec_stack(0x802000, &ExecArgs::new(), &auxv, 0, &mut page),
            Err(LINUX_E2BIG)
        );
    }

    #[test]
    fn d74_alignment_padding_is_zero_and_non_utf8_strings_survive() {
        let stack_top = 0x802000u64;
        for length in 0..40usize {
            let mut args = ExecArgs::new();
            let value = [0xffu8; 40];
            args.push_arg(&value[..length]).unwrap();
            args.push_env(b"\x80\x81=raw").unwrap();
            let mut page = [0xaau8; 4096];
            let rsp =
                pack_exec_stack(stack_top, &args, &[], EXEC_STACK_RESERVE, &mut page)
                    .unwrap();
            assert_eq!(rsp % 16, 0, "length {length}");
            let argv0 = read_word(&page, stack_top, rsp + 8);
            assert_eq!(read_string(&page, stack_top, argv0), &value[..length]);
            let env0 = read_word(&page, stack_top, rsp + 24);
            assert_eq!(read_string(&page, stack_top, env0), b"\x80\x81=raw");
            // Padding between the AT_NULL pair and the first string
            // is zero, never leftover page contents.
            let padding_start = (rsp + 56 - (stack_top - 4096)) as usize;
            let strings_start = (argv0 - (stack_top - 4096)) as usize;
            assert!(page[padding_start..strings_start]
                .iter()
                .all(|byte| *byte == 0));
        }
    }

    #[test]
    fn d74_fits_precheck_matches_pack_outcome() {
        // The syscall pre-checks with the maximum auxv size; if it
        // fits there it must pack with any smaller real auxv.
        for argc in [0usize, 1, 8, 32, 64] {
            for envc in [0usize, 8, 64] {
                let mut args = ExecArgs::new();
                for _ in 0..argc {
                    let _ = args.push_arg(b"argument");
                }
                for _ in 0..envc {
                    let _ = args.push_env(b"NAME=value");
                }
                let fits = exec_stack_fits(
                    &args,
                    EXEC_AUXV_MAX_PAIRS,
                    4096,
                    EXEC_STACK_RESERVE,
                );
                let mut page = [0u8; 4096];
                let packed = pack_exec_stack(
                    0x802000,
                    &args,
                    &[(LINUX_AT_PAGESZ, 4096)],
                    EXEC_STACK_RESERVE,
                    &mut page,
                );
                if fits {
                    assert!(packed.is_ok(), "argc {argc} envc {envc}");
                }
                assert_eq!(
                    exec_stack_fits(&args, 2, 4096, EXEC_STACK_RESERVE),
                    packed.is_ok(),
                    "argc {argc} envc {envc}"
                );
            }
        }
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
