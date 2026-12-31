//! `aera-sh` binary (D75, first slice).
//!
//! On the bare-metal target this is a freestanding program
//! speaking raw Linux x86-64 syscalls to the AERA kernel's
//! Linux ABI personality: prompt on fd 1, canonical console
//! lines from fd 0 (D66), built-ins in-process, external
//! commands through `fork`/`execve`/`wait4` (D68/D74/D69).
//! All parsing and classification lives in the host-tested
//! `aera_sh` library; this file is only the syscall shell
//! around it. On a host target the binary is a trivial stub so
//! `cargo test --workspace` stays green — the shell itself is
//! not a host program.
//!
//! Limits of this slice, by design: no pipes, redirection,
//! job control, globbing, variables, history, or termios;
//! fixed `PATH=/bin` lookup and fixed environment; no signal
//! handlers are installed, so Ctrl-C (`SIGINT`, D72) kills
//! the shell as it would any default-disposition process.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {
    // Host stub: the real shell only runs on AERA. The pure
    // core is exercised by the library tests.
}

#[cfg(target_os = "none")]
mod freestanding {
    use aera_sh::{
        builtin_action, decode_wait_status, parse, resolve_path, shell_status, BuiltinAction,
        BuiltinError, ParseError, ResolveError, WaitOutcome, ENVIRONMENT, MAX_ARGS, MAX_LINE,
        STORAGE_SIZE,
    };
    use core::arch::asm;

    // Linux x86-64 syscall numbers used by this slice.
    const SYS_READ: i64 = 0;
    const SYS_WRITE: i64 = 1;
    const SYS_FORK: i64 = 57;
    const SYS_EXECVE: i64 = 59;
    const SYS_WAIT4: i64 = 61;
    const SYS_GETCWD: i64 = 79;
    const SYS_CHDIR: i64 = 80;
    const SYS_EXIT_GROUP: i64 = 231;

    const EINTR: i64 = -4;

    const PROMPT: &[u8] = b"aera$ ";
    const HELP: &[u8] = b"aera-sh built-ins:\n  cd [directory]  change directory (bare cd goes to /)\n  pwd             print working directory\n  exit [status]   leave the shell (default: last status)\n  help            this text\nExternal commands are looked up in /bin only, or run by path.\n";

    // Fixed buffers in BSS: the initial stack is one 4 KiB page
    // (D74), so nothing large lives on it. The shell is a
    // single process with no threads; these are only touched
    // from the main loop (and, after fork, from the child's
    // own deep-copied address space).
    static mut LINE: [u8; MAX_LINE] = [0; MAX_LINE];
    static mut STORAGE: [u8; STORAGE_SIZE] = [0; STORAGE_SIZE];
    static mut PENDING: [u8; MAX_LINE] = [0; MAX_LINE];
    static mut PATH: [u8; 256] = [0; 256];
    static mut CWD: [u8; 256] = [0; 256];

    fn line_buf() -> &'static mut [u8; MAX_LINE] {
        unsafe { &mut *core::ptr::addr_of_mut!(LINE) }
    }
    fn storage_buf() -> &'static mut [u8; STORAGE_SIZE] {
        unsafe { &mut *core::ptr::addr_of_mut!(STORAGE) }
    }
    fn pending_buf() -> &'static mut [u8; MAX_LINE] {
        unsafe { &mut *core::ptr::addr_of_mut!(PENDING) }
    }
    fn path_buf() -> &'static mut [u8; 256] {
        unsafe { &mut *core::ptr::addr_of_mut!(PATH) }
    }
    fn cwd_buf() -> &'static mut [u8; 256] {
        unsafe { &mut *core::ptr::addr_of_mut!(CWD) }
    }

    /// Raw syscall with three arguments. The `syscall`
    /// instruction clobbers RCX and R11.
    unsafe fn syscall3(number: i64, a1: i64, a2: i64, a3: i64) -> i64 {
        let result: i64;
        unsafe {
            asm!(
                "syscall",
                inlateout("rax") number => result,
                in("rdi") a1,
                in("rsi") a2,
                in("rdx") a3,
                lateout("rcx") _,
                lateout("r11") _,
                options(nostack),
            );
        }
        result
    }

    /// Raw syscall with four arguments (the fourth in R10).
    unsafe fn syscall4(number: i64, a1: i64, a2: i64, a3: i64, a4: i64) -> i64 {
        let result: i64;
        unsafe {
            asm!(
                "syscall",
                inlateout("rax") number => result,
                in("rdi") a1,
                in("rsi") a2,
                in("rdx") a3,
                in("r10") a4,
                lateout("rcx") _,
                lateout("r11") _,
                options(nostack),
            );
        }
        result
    }

    fn exit_group(status: u8) -> ! {
        unsafe {
            syscall3(SYS_EXIT_GROUP, i64::from(status), 0, 0);
        }
        loop {
            core::hint::spin_loop();
        }
    }

    /// Write all of `bytes` to `fd`, retrying short writes and
    /// `EINTR`. Other errors are dropped: there is nowhere
    /// better to report a failed write to fd 1/2.
    fn write_all(fd: i64, bytes: &[u8]) {
        let mut done = 0usize;
        while done < bytes.len() {
            let written = unsafe {
                syscall3(
                    SYS_WRITE,
                    fd,
                    bytes[done..].as_ptr() as i64,
                    (bytes.len() - done) as i64,
                )
            };
            if written == EINTR {
                continue;
            }
            if written <= 0 {
                return;
            }
            done += written as usize;
        }
    }

    fn write_number(fd: i64, mut value: u32) {
        let mut digits = [0u8; 10];
        let mut pos = digits.len();
        loop {
            pos -= 1;
            digits[pos] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        write_all(fd, &digits[pos..]);
    }

    /// Buffered line input. Reads may return short counts or
    /// several lines at once (a pipe), so unread bytes are
    /// carried over between commands instead of discarded.
    struct Input {
        pos: usize,
        len: usize,
    }

    enum ReadOutcome {
        /// A complete line (without its newline) is in the
        /// line buffer; `eof_after` means input ended with it.
        Line { len: usize, eof_after: bool },
        /// End of input with nothing pending.
        Eof,
        /// The line exceeded the buffer and was discarded up
        /// to its newline (or end of input).
        TooLong { eof_after: bool },
        /// `read` failed with this negative errno.
        Error(i64),
    }

    impl Input {
        /// Next input byte: `Ok(Some(b))`, `Ok(None)` at end
        /// of input, `Err(errno)` on failure.
        fn next_byte(&mut self) -> Result<Option<u8>, i64> {
            loop {
                if self.pos < self.len {
                    let byte = pending_buf()[self.pos];
                    self.pos += 1;
                    return Ok(Some(byte));
                }
                let count = unsafe {
                    syscall3(
                        SYS_READ,
                        0,
                        pending_buf().as_mut_ptr() as i64,
                        MAX_LINE as i64,
                    )
                };
                if count == EINTR {
                    continue;
                }
                if count < 0 {
                    return Err(count);
                }
                if count == 0 {
                    return Ok(None);
                }
                self.pos = 0;
                self.len = count as usize;
            }
        }

        fn read_line(&mut self) -> ReadOutcome {
            let mut len = 0usize;
            let mut too_long = false;
            loop {
                match self.next_byte() {
                    Ok(Some(b'\n')) => {
                        return if too_long {
                            ReadOutcome::TooLong { eof_after: false }
                        } else {
                            ReadOutcome::Line {
                                len,
                                eof_after: false,
                            }
                        };
                    }
                    Ok(Some(byte)) => {
                        if len < MAX_LINE {
                            line_buf()[len] = byte;
                            len += 1;
                        } else {
                            too_long = true;
                        }
                    }
                    Ok(None) => {
                        if too_long {
                            return ReadOutcome::TooLong { eof_after: true };
                        }
                        if len == 0 {
                            return ReadOutcome::Eof;
                        }
                        return ReadOutcome::Line {
                            len,
                            eof_after: true,
                        };
                    }
                    Err(errno) => return ReadOutcome::Error(errno),
                }
            }
        }
    }

    /// Run one parsed line. Returns `Some(status)` when the
    /// shell should exit with that status.
    fn run_line(line_len: usize, last_status: &mut u8) -> Option<u8> {
        let command = match parse(&line_buf()[..line_len], storage_buf()) {
            Ok(Some(command)) => command,
            Ok(None) => return None,
            Err(ParseError::UnterminatedQuote) => {
                write_all(2, b"aera-sh: unterminated quote\n");
                *last_status = 2;
                return None;
            }
            Err(ParseError::TooManyArgs) => {
                write_all(2, b"aera-sh: too many arguments\n");
                *last_status = 2;
                return None;
            }
            Err(ParseError::LineTooLong) => {
                write_all(2, b"aera-sh: line too long\n");
                *last_status = 2;
                return None;
            }
        };

        let storage: &[u8] = storage_buf();
        let mut argv: [&[u8]; MAX_ARGS] = [&[]; MAX_ARGS];
        for (index, slot) in argv.iter_mut().enumerate().take(command.argc()) {
            *slot = command.arg(storage, index).unwrap_or(&[]);
        }
        let argv = &argv[..command.argc()];

        match builtin_action(argv) {
            Some(Ok(BuiltinAction::Cd(dir))) => {
                // The token is NUL-terminated in storage; bare
                // `cd` resolves to the literal "/" from the
                // library, which is not in storage.
                let ptr = if argv.len() == 1 {
                    b"/\0".as_ptr()
                } else {
                    storage.as_ptr().wrapping_add(command.arg_offset(1).unwrap_or(0))
                };
                let result = unsafe { syscall3(SYS_CHDIR, ptr as i64, 0, 0) };
                if result < 0 {
                    write_all(2, b"aera-sh: cd: ");
                    write_all(2, dir);
                    write_all(2, b": cannot change directory\n");
                    *last_status = 1;
                } else {
                    *last_status = 0;
                }
                None
            }
            Some(Ok(BuiltinAction::Pwd)) => {
                let result = unsafe {
                    syscall3(SYS_GETCWD, cwd_buf().as_mut_ptr() as i64, 256, 0)
                };
                if result < 0 {
                    write_all(2, b"aera-sh: pwd: cannot read working directory\n");
                    *last_status = 1;
                } else {
                    let cwd = cwd_buf();
                    let len = cwd.iter().position(|&b| b == 0).unwrap_or(cwd.len());
                    write_all(1, &cwd[..len]);
                    write_all(1, b"\n");
                    *last_status = 0;
                }
                None
            }
            Some(Ok(BuiltinAction::Help)) => {
                write_all(1, HELP);
                *last_status = 0;
                None
            }
            Some(Ok(BuiltinAction::Exit(status))) => Some(status.unwrap_or(*last_status)),
            Some(Err(error)) => {
                match (argv[0], error) {
                    (b"cd", _) => write_all(2, b"aera-sh: usage: cd [directory]\n"),
                    (b"pwd", _) => write_all(2, b"aera-sh: usage: pwd\n"),
                    (b"help", _) => write_all(2, b"aera-sh: usage: help\n"),
                    (b"exit", BuiltinError::InvalidExitStatus) => {
                        write_all(2, b"aera-sh: exit: status must be a number 0-255\n")
                    }
                    (b"exit", _) => write_all(2, b"aera-sh: usage: exit [status]\n"),
                    _ => write_all(2, b"aera-sh: invalid built-in arguments\n"),
                }
                *last_status = 2;
                None
            }
            None => {
                run_external(&command, argv, last_status);
                None
            }
        }
    }

    fn run_external(command: &aera_sh::Command, argv: &[&[u8]], last_status: &mut u8) {
        let name = argv[0];
        match resolve_path(name, path_buf()) {
            Ok(_) => {}
            Err(ResolveError::EmptyCommand) => {
                write_all(2, b"aera-sh: : command not found\n");
                *last_status = 127;
                return;
            }
            Err(ResolveError::PathTooLong) => {
                write_all(2, b"aera-sh: ");
                write_all(2, name);
                write_all(2, b": command name too long\n");
                *last_status = 127;
                return;
            }
        }

        let pid = unsafe { syscall3(SYS_FORK, 0, 0, 0) };
        if pid < 0 {
            write_all(2, b"aera-sh: fork failed (errno ");
            write_number(2, (-pid) as u32);
            write_all(2, b")\n");
            *last_status = 1;
            return;
        }

        if pid == 0 {
            // Child: argv[0] is the name as typed; the path
            // handed to execve is the resolved one. Tokens are
            // NUL-terminated in storage.
            let storage: &[u8] = storage_buf();
            let mut pointers: [*const u8; MAX_ARGS + 1] = [core::ptr::null(); MAX_ARGS + 1];
            for index in 0..command.argc() {
                pointers[index] = storage
                    .as_ptr()
                    .wrapping_add(command.arg_offset(index).unwrap_or(0));
            }
            let envp: [*const u8; ENVIRONMENT.len() + 1] = [
                ENVIRONMENT[0].as_ptr(),
                ENVIRONMENT[1].as_ptr(),
                core::ptr::null(),
            ];
            let result = unsafe {
                syscall3(
                    SYS_EXECVE,
                    path_buf().as_ptr() as i64,
                    pointers.as_ptr() as i64,
                    envp.as_ptr() as i64,
                )
            };
            write_all(2, b"aera-sh: ");
            write_all(2, name);
            write_all(2, b": not found or cannot execute (errno ");
            write_number(2, (-result) as u32);
            write_all(2, b")\n");
            exit_group(127);
        }

        // Parent: block in wait4 for exactly this child,
        // retrying if a caught signal interrupts it.
        let mut status: i32 = 0;
        loop {
            let waited = unsafe {
                syscall4(
                    SYS_WAIT4,
                    pid,
                    &mut status as *mut i32 as i64,
                    0,
                    0,
                )
            };
            if waited == EINTR {
                continue;
            }
            if waited < 0 {
                write_all(2, b"aera-sh: wait4 failed (errno ");
                write_number(2, (-waited) as u32);
                write_all(2, b")\n");
                *last_status = 1;
                return;
            }
            break;
        }
        let outcome = decode_wait_status(status);
        if let WaitOutcome::Signalled(signal) = outcome {
            write_all(2, b"aera-sh: ");
            write_all(2, name);
            write_all(2, b": killed by signal ");
            write_number(2, u32::from(signal));
            write_all(2, b"\n");
        }
        *last_status = shell_status(outcome);
    }

    fn shell_main() -> ! {
        let mut input = Input { pos: 0, len: 0 };
        let mut last_status: u8 = 0;
        loop {
            write_all(1, PROMPT);
            match input.read_line() {
                ReadOutcome::Eof => exit_group(0),
                ReadOutcome::Error(errno) => {
                    write_all(2, b"aera-sh: read failed (errno ");
                    write_number(2, (-errno) as u32);
                    write_all(2, b")\n");
                    exit_group(1);
                }
                ReadOutcome::TooLong { eof_after } => {
                    write_all(2, b"aera-sh: line too long\n");
                    last_status = 2;
                    if eof_after {
                        exit_group(last_status);
                    }
                }
                ReadOutcome::Line { len, eof_after } => {
                    if let Some(status) = run_line(len, &mut last_status) {
                        exit_group(status);
                    }
                    if eof_after {
                        exit_group(last_status);
                    }
                }
            }
        }
    }

    /// Entry point. The D74 initial stack has `rsp` 16-byte
    /// aligned with no return address, so align and call the
    /// Rust main directly; it never returns.
    #[no_mangle]
    #[unsafe(naked)]
    pub extern "C" fn _start() -> ! {
        core::arch::naked_asm!(
            "and rsp, -16",
            "call {main}",
            "ud2",
            main = sym shell_main,
        );
    }

    #[panic_handler]
    fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
        exit_group(101)
    }
}
