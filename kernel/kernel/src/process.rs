use crate::address_space::{AddressSpace, UserPageFlags};
use crate::idt::ExceptionFrame;
use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

pub const MAX_PROCESSES: usize = 8;
// D52 expands transient ELF dynamic-symbol metadata with bounded version
// records. The loader runs on the calling process's kernel stack, so retain
// enough headroom for nested parser/relocation frames and large fixed records.
// Eight 64-KiB process stacks plus the exit stack remain modest on AERA's
// supported development memory configurations.
pub const KERNEL_STACK_SIZE: usize = 64 * 1024;

// The GPU owns a persistent, kernel-owned TheLevel backing resource while
// its scanout is active. Ring-3 cleanup must return to this baseline rather
// than incorrectly requiring the global resource table to become empty.
static RING3_RESOURCE_BASELINE: AtomicUsize = AtomicUsize::new(0);
static SCHEDULER_SERVICE_PROCESSES: AtomicUsize = AtomicUsize::new(0);
static SLEEP_CALLS: AtomicUsize = AtomicUsize::new(0);
static SLEEP_WAKEUPS: AtomicUsize = AtomicUsize::new(0);
static IPC_WAIT_CALLS: AtomicUsize = AtomicUsize::new(0);
static IPC_WAIT_WAKEUPS: AtomicUsize = AtomicUsize::new(0);
static IDLE_ACCEPTANCE_REPORTED: AtomicBool = AtomicBool::new(false);
static D51_FINAL_IDLE_ARMED: AtomicBool = AtomicBool::new(false);
static D51_FINAL_IDLE_IRQ_REPORTED: AtomicBool = AtomicBool::new(false);
static D51_IDLE_ENTRY_BASELINE: AtomicU64 = AtomicU64::new(0);
static D51_IDLE_WAKEUP_BASELINE: AtomicU64 = AtomicU64::new(0);
static NEXT_LINUX_FILE_OBJECT_ID: AtomicU64 = AtomicU64::new(1);
pub(crate) const MAX_SLEEP_TICKS: u64 = 60_000;

const USER_CODE_SELECTOR: u64 = 0x23;
const USER_DATA_SELECTOR: u64 = 0x1B;
const INITIAL_RFLAGS: u64 = 0x202; // Reserved bit 1 + IF: enable maskable IRQs in Ring-3.

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessState {
    Ready,
    Running,
    Blocked,
    Terminated,
    /// D69: exited child retained for its parent's `wait4`. The
    /// address space, descriptors, capabilities, and kernel stack
    /// are already released; only the PID, parent PID, and encoded
    /// exit status remain, and the slot is not reusable until the
    /// parent reaps it (or the parent itself exits). A zombie is
    /// never schedulable: selection requires Ready, exactly as for
    /// Terminated.
    Zombie,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CpuContext {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rax: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

impl CpuContext {
    pub const fn new_user(entry: u64, user_stack: u64) -> Self {
        Self {
            r15: 0,
            r14: 0,
            r13: 0,
            r12: 0,
            r11: 0,
            r10: 0,
            r9: 0,
            r8: 0,
            rdi: 0,
            rsi: 0,
            rbp: 0,
            rbx: 0,
            rdx: 0,
            rcx: 0,
            rax: 0,
            rip: entry,
            cs: USER_CODE_SELECTOR,
            rflags: INITIAL_RFLAGS,
            rsp: user_stack,
            ss: USER_DATA_SELECTOR,
        }
    }
}

#[repr(C, align(16))]
pub struct KernelStack {
    bytes: [u8; KERNEL_STACK_SIZE],
}

impl KernelStack {
    pub const fn new() -> Self {
        Self {
            bytes: [0; KERNEL_STACK_SIZE],
        }
    }

    pub fn top(&self) -> u64 {
        self.bytes.as_ptr() as u64 + KERNEL_STACK_SIZE as u64
    }

    pub fn base(&self) -> u64 {
        self.bytes.as_ptr() as u64
    }

    pub fn contains(&self, address: u64) -> bool {
        let start = self.base();
        address >= start && address < start + KERNEL_STACK_SIZE as u64
    }
}

// Keep process stacks outside Option<ProcessControlBlock> storage. A stack is
// writable memory; embedding it in a tagged Option slot makes stack writes
// capable of aliasing compiler-chosen enum/tag storage. Each slot owns one
// stationary stack for the lifetime of its process.
static mut PROCESS_KERNEL_STACKS: [KernelStack; MAX_PROCESSES] =
    [const { KernelStack::new() }; MAX_PROCESSES];

#[inline]
fn process_kernel_stack_ptr(slot: usize) -> *mut KernelStack {
    assert!(slot < MAX_PROCESSES);
    unsafe {
        core::ptr::addr_of_mut!(PROCESS_KERNEL_STACKS)
            .cast::<KernelStack>()
            .add(slot)
    }
}

#[inline]
fn reset_process_kernel_stack(slot: usize) {
    let stack = process_kernel_stack_ptr(slot);
    unsafe {
        core::ptr::write_bytes((*stack).bytes.as_mut_ptr(), 0, KERNEL_STACK_SIZE);
    }
}

const LINUX_FD_CAPACITY: usize = 16;
const LINUX_FD_PATH_MAX: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinuxFdKind {
    /// Implicit console descriptor (fds 0/1/2 at process creation, and
    /// duplicates of them). No capability: console authority is not a
    /// delegable file object in this slice.
    Stdio,
    File,
    Directory,
    /// Read end of a D67 pipe (`pipe_id` names the pipe; readable,
    /// never writable). Duplicates share the open file description
    /// as usual, and the number of open ends is counted from the
    /// descriptor tables, so dup/close/exec/teardown need no
    /// separate reference count.
    PipeRead,
    /// Write end of a D67 pipe (writable, never readable).
    PipeWrite,
}

/// One process descriptor-table entry. Entries created by dup/dup2/dup3/
/// F_DUPFD share `object_id` with their source: that identity is the open
/// file description, so offset, O_APPEND and O_NONBLOCK updates are applied
/// to every entry with the same object_id. `cloexec` is per-descriptor and
/// is never shared. Independent opens receive distinct object_ids and do
/// not share offsets.
#[derive(Clone, Copy)]
struct LinuxFileDescriptor {
    path: [u8; LINUX_FD_PATH_MAX],
    path_len: u16,
    offset: u64,
    object_id: u64,
    /// D67 pipe id for PipeRead/PipeWrite descriptors; 0 otherwise.
    pipe_id: u64,
    capability: u64,
    kind: LinuxFdKind,
    access_mode: u64,
    readable: bool,
    writable: bool,
    append: bool,
    cloexec: bool,
    nonblock: bool,
    largefile: bool,
}

impl LinuxFileDescriptor {
    const fn empty() -> Self {
        Self {
            path: [0; LINUX_FD_PATH_MAX],
            path_len: 0,
            offset: 0,
            object_id: 0,
            pipe_id: 0,
            capability: 0,
            kind: LinuxFdKind::Stdio,
            access_mode: 0,
            readable: false,
            writable: false,
            append: false,
            cloexec: false,
            nonblock: false,
            largefile: false,
        }
    }

    fn path(&self) -> Result<&str, i64> {
        core::str::from_utf8(&self.path[..self.path_len as usize]).map_err(|_| -5)
    }

    fn rights(&self) -> abi::CapRights {
        let mut rights = abi::CapRights::empty();
        if self.readable {
            rights |= abi::CapRights::READ;
        }
        if self.writable {
            rights |= abi::CapRights::WRITE;
        }
        rights
    }

    /// F_GETFL status flags for this open file description.
    fn status_flags(&self) -> u64 {
        let mut flags = self.access_mode;
        if self.append {
            flags |= aera_linux_abi::LINUX_O_APPEND;
        }
        if self.nonblock {
            flags |= aera_linux_abi::LINUX_O_NONBLOCK;
        }
        if self.largefile {
            flags |= aera_linux_abi::LINUX_O_LARGEFILE;
        }
        flags
    }
}

/// Render one line-discipline echo action on the serial console (D66).
/// Serial output is port I/O, so host tests compile this to a no-op and
/// assert on the `ConsoleEcho` values instead.
#[cfg(not(test))]
fn echo_console(echo: crate::console::ConsoleEcho) {
    use crate::console::ConsoleEcho;
    let serial = crate::serial::SerialPort;
    match echo {
        ConsoleEcho::None => {}
        ConsoleEcho::Byte(byte) => serial.write_byte(byte),
        ConsoleEcho::Erase(count) => {
            for _ in 0..count {
                serial.write_byte(0x08);
                serial.write_byte(b' ');
                serial.write_byte(0x08);
            }
        }
        ConsoleEcho::Newline => {
            serial.write_byte(b'\r');
            serial.write_byte(b'\n');
        }
        ConsoleEcho::Interrupt => {
            serial.write_byte(b'^');
            serial.write_byte(b'C');
            serial.write_byte(b'\r');
            serial.write_byte(b'\n');
        }
        ConsoleEcho::Bell => serial.write_byte(0x07),
    }
}

#[cfg(test)]
fn echo_console(_echo: crate::console::ConsoleEcho) {}

fn next_linux_object_id() -> Option<u64> {
    NEXT_LINUX_FILE_OBJECT_ID
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
            value.checked_add(1)
        })
        .ok()
}

/// Lowest free descriptor slot at or above `minimum`.
fn linux_lowest_free_fd(
    fds: &[Option<LinuxFileDescriptor>; LINUX_FD_CAPACITY],
    minimum: usize,
) -> Option<usize> {
    (minimum..LINUX_FD_CAPACITY).find(|&index| fds[index].is_none())
}

/// The two lowest free descriptor slots, for `pipe2`: both ends are
/// reserved before a pipe is allocated, so EMFILE never leaks one.
fn linux_two_lowest_free_fds(
    fds: &[Option<LinuxFileDescriptor>; LINUX_FD_CAPACITY],
) -> Option<(usize, usize)> {
    let first = linux_lowest_free_fd(fds, 0)?;
    let second = linux_lowest_free_fd(fds, first + 1)?;
    Some((first, second))
}

/// Open (read, write) ends of one pipe in a single descriptor table.
/// Every descriptor entry counts, including duplicates: EOF/EPIPE
/// only happen when the last entry of an end is gone, however it
/// goes (close, dup2 replacement, execve CLOEXEC, teardown).
fn linux_pipe_counts_in_table(
    fds: &[Option<LinuxFileDescriptor>; LINUX_FD_CAPACITY],
    pipe_id: u64,
) -> (usize, usize) {
    let mut counts = (0usize, 0usize);
    for descriptor in fds.iter().flatten() {
        if descriptor.pipe_id == pipe_id {
            match descriptor.kind {
                LinuxFdKind::PipeRead => counts.0 += 1,
                LinuxFdKind::PipeWrite => counts.1 += 1,
                _ => {}
            }
        }
    }
    counts
}

/// Build one pipe-end descriptor (capability granted by the caller).
/// The read end is O_RDONLY, the write end O_WRONLY, as on Linux;
/// O_CLOEXEC/O_NONBLOCK from `pipe2` apply to both ends.
fn linux_pipe_descriptor(
    kind: LinuxFdKind,
    pipe_id: u64,
    object_id: u64,
    flags: aera_linux_abi::Pipe2Flags,
) -> LinuxFileDescriptor {
    let mut descriptor = LinuxFileDescriptor::empty();
    descriptor.object_id = object_id;
    descriptor.pipe_id = pipe_id;
    descriptor.kind = kind;
    descriptor.access_mode = if kind == LinuxFdKind::PipeRead {
        aera_linux_abi::LINUX_O_RDONLY
    } else {
        aera_linux_abi::LINUX_O_WRONLY
    };
    descriptor.readable = kind == LinuxFdKind::PipeRead;
    descriptor.writable = kind == LinuxFdKind::PipeWrite;
    descriptor.cloexec = flags.cloexec;
    descriptor.nonblock = flags.nonblock;
    descriptor
}

/// Apply F_SETFL mutable status flags to every descriptor sharing the open
/// file description (`object_id`); independent opens are untouched.
fn linux_apply_status_flags(
    fds: &mut [Option<LinuxFileDescriptor>; LINUX_FD_CAPACITY],
    object_id: u64,
    append: bool,
    nonblock: bool,
) {
    for entry in fds.iter_mut().flatten() {
        if entry.object_id == object_id {
            entry.append = append;
            entry.nonblock = nonblock;
        }
    }
}

/// Advance the shared offset of an open file description.
fn linux_set_shared_offset(
    fds: &mut [Option<LinuxFileDescriptor>; LINUX_FD_CAPACITY],
    object_id: u64,
    offset: u64,
) {
    for entry in fds.iter_mut().flatten() {
        if entry.object_id == object_id {
            entry.offset = offset;
        }
    }
}

/// Close every O_CLOEXEC descriptor for execve, returning the capability
/// handles the caller must release. Non-CLOEXEC entries are preserved
/// exactly, including offsets.
/// Close every descriptor in a table at process teardown (D69
/// naming of the existing teardown step): file, directory, stdio,
/// and pipe ends all close, so derived pipe open-end counts drop
/// immediately when a process exits, zombie or not.
fn linux_teardown_descriptors(
    table: &mut [Option<LinuxFileDescriptor>; LINUX_FD_CAPACITY],
) {
    *table = [None; LINUX_FD_CAPACITY];
}

fn linux_take_cloexec_capabilities(
    fds: &mut [Option<LinuxFileDescriptor>; LINUX_FD_CAPACITY],
) -> [Option<u64>; LINUX_FD_CAPACITY] {
    let mut capabilities = [None; LINUX_FD_CAPACITY];
    for (index, entry) in fds.iter_mut().enumerate() {
        if entry.is_some_and(|descriptor| descriptor.cloexec) {
            let descriptor = entry.take().expect("checked above");
            if descriptor.kind != LinuxFdKind::Stdio {
                capabilities[index] = Some(descriptor.capability);
            }
        }
    }
    capabilities
}

/// Apply a shared-offset update to every process descriptor table
/// (D68 fork): after fork, parent and child entries with the same
/// object_id are one open file description, so a read/write/lseek
/// in either process must move the offset seen by both, exactly as
/// Linux. Before D68 only duplicates within one table could share
/// an object_id; the update now spans tables by construction.
fn linux_set_shared_offset_all<'a>(
    tables: impl Iterator<Item = &'a mut [Option<LinuxFileDescriptor>; LINUX_FD_CAPACITY]>,
    object_id: u64,
    offset: u64,
) {
    for table in tables {
        linux_set_shared_offset(table, object_id, offset);
    }
}

/// Apply F_SETFL status flags to every process descriptor table
/// (D68 fork): O_APPEND/O_NONBLOCK belong to the shared open file
/// description, which fork duplicates across processes.
fn linux_apply_status_flags_all<'a>(
    tables: impl Iterator<Item = &'a mut [Option<LinuxFileDescriptor>; LINUX_FD_CAPACITY]>,
    object_id: u64,
    append: bool,
    nonblock: bool,
) {
    for table in tables {
        linux_apply_status_flags(table, object_id, append, nonblock);
    }
}

/// D68 fork descriptor inheritance: the child table is an exact
/// copy of the parent's — same slots, object_id/pipe_id (so file
/// offsets and pipe ends are shared, and pipe end counts rise by
/// construction), path, offset, access mode, append/cloexec/
/// nonblock/largefile. Capability handles are zeroed: authority is
/// never copied, the caller grants a fresh capability per non-stdio
/// descriptor bound to the child PID (stdio stays capability 0, as
/// in dup), and rolls every grant back if one fails.
fn linux_inherit_descriptors(
    parent: &[Option<LinuxFileDescriptor>; LINUX_FD_CAPACITY],
) -> [Option<LinuxFileDescriptor>; LINUX_FD_CAPACITY] {
    let mut child = *parent;
    for descriptor in child.iter_mut().flatten() {
        descriptor.capability = 0;
    }
    child
}

/// General-purpose registers a Linux syscall frame carries into
/// fork (D68). RAX is the syscall number/result, RCX the SYSRET
/// return address, and R11 the saved RFLAGS; those three are
/// handled separately in linux_fork_child_context.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LinuxForkRegisters {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rdx: u64,
    pub rbx: u64,
}

/// Sanitise saved RFLAGS exactly as the SYSCALL exit stub does
/// before SYSRET: clear TF, DF, IOPL (both bits), NT, RF, VM, AC
/// and set the reserved bit plus IF (0x202), so a forked child
/// resumes with the same flags the parent returns to Ring 3 with.
fn linux_sanitise_sysret_rflags(rflags: u64) -> u64 {
    let mut flags = rflags;
    for bit in [8u32, 10, 12, 13, 14, 16, 17, 18] {
        flags &= !(1u64 << bit);
    }
    flags | INITIAL_RFLAGS
}

/// Build the forked child's initial CPU context (D68): every
/// general-purpose register is inherited, RAX is 0 (the child fork
/// return value), RIP is the parent's SYSCALL return address, RSP
/// is the parent's saved user stack pointer, RFLAGS is sanitised
/// as on the SYSRET path, and RCX/R11 carry the return address and
/// sanitised flags the SYSCALL instruction itself clobbers, exactly
/// as the parent observes them after SYSRET. Selectors are the
/// user code/data selectors every Ring-3 context uses.
fn linux_fork_child_context(
    registers: &LinuxForkRegisters,
    return_rip: u64,
    rflags: u64,
    user_rsp: u64,
) -> CpuContext {
    let rflags = linux_sanitise_sysret_rflags(rflags);
    CpuContext {
        r15: registers.r15,
        r14: registers.r14,
        r13: registers.r13,
        r12: registers.r12,
        r11: rflags,
        r10: registers.r10,
        r9: registers.r9,
        r8: registers.r8,
        rdi: registers.rdi,
        rsi: registers.rsi,
        rbp: registers.rbp,
        rdx: registers.rdx,
        rcx: return_rip,
        rbx: registers.rbx,
        rax: 0,
        rip: return_rip,
        cs: USER_CODE_SELECTOR,
        rflags,
        rsp: user_rsp,
        ss: USER_DATA_SELECTOR,
    }
}

/// The parent PID getppid reports (D68): the recorded fork parent,
/// or 1 for a process with no recorded parent (created directly by
/// the kernel loader), matching Linux's init-parent convention.
fn linux_reported_ppid(parent_pid: u64) -> u64 {
    if parent_pid == 0 {
        1
    } else {
        parent_pid
    }
}

/// First free process-table slot for a forked child (D68), given
/// each slot's occupancy. None is the table-full EAGAIN condition,
/// decided before anything is allocated.
fn linux_free_process_slot(occupied: &[bool; MAX_PROCESSES]) -> Option<usize> {
    occupied.iter().position(|slot| !slot)
}

/// One process-table entry as the D69 wait/zombie decisions see it:
/// identity, recorded parent, state, and the encoded exit status a
/// zombie retains. The manager snapshots the table into these
/// records so every decision below is a pure function the host
/// tests can drive without a live PCB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LinuxChildRecord {
    pid: u64,
    parent_pid: u64,
    state: ProcessState,
    exit_status: Option<i32>,
}

/// A parent can still `wait4` only while it is a live process: a
/// zombie or terminated parent will never wait, so its children
/// must not be retained for it (D69; no reparenting to init yet).
fn linux_parent_can_wait(state: ProcessState) -> bool {
    matches!(
        state,
        ProcessState::Ready | ProcessState::Running | ProcessState::Blocked
    )
}

/// Whether an exiting process is retained as a zombie (D69): only
/// when it has a recorded parent that is still live in the table.
/// A loader-created process (parent 0), an orphan whose parent is
/// gone, and a child of a zombie/terminated parent are freed
/// immediately, exactly as before D69, so no slot can leak waiting
/// for a `wait4` that can never come.
fn linux_retain_as_zombie(
    records: &[Option<LinuxChildRecord>; MAX_PROCESSES],
    pid: u64,
    parent_pid: u64,
) -> bool {
    if parent_pid == 0 || parent_pid == pid {
        return false;
    }
    records.iter().flatten().any(|record| {
        record.pid == parent_pid && linux_parent_can_wait(record.state)
    })
}

/// Slots holding zombie children of a process that is itself
/// exiting (D69): the dying parent can never reap them and there
/// is no reparenting to init yet, so they are freed with it rather
/// than leaking their slots. Live children are untouched; their
/// `getppid` keeps reporting the dead parent (existing limit) and
/// their own exit later frees immediately, because by then the
/// parent is gone or a zombie.
fn linux_zombie_child_slots(
    records: &[Option<LinuxChildRecord>; MAX_PROCESSES],
    dying_pid: u64,
) -> [bool; MAX_PROCESSES] {
    let mut slots = [false; MAX_PROCESSES];
    for (slot, record) in records.iter().enumerate() {
        if let Some(record) = record {
            if record.parent_pid == dying_pid
                && record.state == ProcessState::Zombie
            {
                slots[slot] = true;
            }
        }
    }
    slots
}

/// Outcome of a `wait4` that matched at least one child (D69).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinuxWaitDecision {
    /// Reap this zombie slot; return its PID and encoded status.
    Reap { slot: usize, pid: u64, status: i32 },
    /// A matching child is still running and `WNOHANG` was given:
    /// return 0, reaping nothing.
    StillRunning,
}

/// Decide a `wait4(requested, ..., options)` for `parent_pid`
/// against a table snapshot (D69). `requested > 0` waits for that
/// specific child, `requested == -1` for any child; process-group
/// forms (`0`, `< -1`) are EINVAL because AERA has no process
/// groups yet. `status_writable`/`rusage_writable` carry the
/// dispatcher's user-pointer validation (true for a null or
/// validated pointer): when a zombie would be reaped and either
/// is false the result is EFAULT and nothing is reaped, while
/// ECHILD/WNOHANG/EAGAIN outcomes ignore the pointers, as on
/// Linux. No matching child — none at all, a PID that is not
/// this parent's child, or one already reaped — is ECHILD. A
/// matching live child with no zombie is `StillRunning` under
/// `WNOHANG` and EAGAIN without it: the syscall frame cannot be
/// parked yet (the D67 deviation, deferred to D70), and a
/// dispatcher wait would monopolise the BSP so the child could
/// never run to exit — returning EAGAIN lets the parent retry
/// after preemption has run the child. A terminated-but-not-zombie
/// entry is mid-teardown and matches nothing. When several zombies
/// match, the lowest slot is reaped first, deterministically.
fn linux_wait4_decision(
    records: &[Option<LinuxChildRecord>; MAX_PROCESSES],
    parent_pid: u64,
    requested: i64,
    wnohang: bool,
    status_writable: bool,
    rusage_writable: bool,
) -> Result<LinuxWaitDecision, i64> {
    if requested == 0 || requested < -1 {
        return Err(-22); // EINVAL: no process groups yet
    }
    let mut live_child = false;
    for (slot, record) in records.iter().enumerate() {
        let Some(record) = record else {
            continue;
        };
        if record.parent_pid != parent_pid {
            continue;
        }
        if requested > 0 && record.pid != requested as u64 {
            continue;
        }
        match record.state {
            ProcessState::Zombie => {
                if !status_writable || !rusage_writable {
                    return Err(-14); // EFAULT: zombie retained
                }
                return Ok(LinuxWaitDecision::Reap {
                    slot,
                    pid: record.pid,
                    // A zombie always carries the status its exit
                    // recorded; 0 is the defensive default for a
                    // termination path that recorded none.
                    status: record.exit_status.unwrap_or(0),
                });
            }
            ProcessState::Ready | ProcessState::Running | ProcessState::Blocked => {
                live_child = true;
            }
            ProcessState::Terminated => {}
        }
    }
    if live_child {
        if wnohang {
            Ok(LinuxWaitDecision::StillRunning)
        } else {
            Err(-11) // EAGAIN: blocking wait cannot park yet (D70)
        }
    } else {
        Err(-10) // ECHILD
    }
}

/// Per-process Linux working directory (D65): an absolute,
/// normalised path on the persistent root (`/` at process creation,
/// preserved across execve, as on Linux). Path-based like the
/// descriptor table: renaming or removing the cwd or an ancestor
/// leaves the stored path stale, so later relative lookups resolve
/// the stored path again (ENOENT, or a new directory created there);
/// inode-based cwd identity is a later gate.
#[derive(Clone, Copy)]
struct LinuxCwd {
    path: [u8; LINUX_FD_PATH_MAX],
    path_len: u16,
}

impl LinuxCwd {
    const fn root() -> Self {
        let mut path = [0u8; LINUX_FD_PATH_MAX];
        path[0] = b'/';
        Self { path, path_len: 1 }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.path[..self.path_len as usize]).unwrap_or("/")
    }

    /// Store `resolved` (an absolute path the caller has already
    /// verified names a directory, or a directory descriptor's path)
    /// in normalised form. On error the cwd is unchanged.
    fn set(&mut self, resolved: &str) -> Result<(), i64> {
        let mut normalised = [0u8; LINUX_FD_PATH_MAX];
        let len = aera_linux_abi::normalize_absolute_path(resolved, &mut normalised)
            .map_err(|errno| -(errno as i64))?;
        self.path = [0u8; LINUX_FD_PATH_MAX];
        self.path[..len].copy_from_slice(&normalised[..len]);
        self.path_len = len as u16;
        Ok(())
    }
}

pub struct ProcessControlBlock {
    pub pid: u64,
    /// D68 fork parent PID; 0 for a process created directly by the
    /// kernel loader (getppid reports 1 for those).
    pub parent_pid: u64,
    pub state: ProcessState,
    pub context: CpuContext,
    /// Number of delivered Ring-3 timer ticks charged to this process.
    pub scheduler_ticks: u64,
    /// Number of times this process has been selected to run.
    pub scheduler_dispatches: u64,
    /// Number of times a timer IRQ preempted this process for another task.
    pub timer_preemptions: u64,
    /// Whether exit contributes to the two-process scheduler-service acceptance gate.
    /// Long-running scheduler workloads keep this enabled; short-lived service
    /// processes (input broker/clients) explicitly opt out.
    pub requires_scheduler_service: bool,
    /// Per-process 4096-byte, 64-byte-aligned XSAVE/FXSAVE state image.
    fpu_state: crate::fpu::FpuState,
    sleep_deadline: u64,
    sleep_armed: bool,
    ipc_wait_object: u64,
    ipc_wait_armed: bool,
    /// Linux x86-64 anonymous mmap search cursor (private to this process).
    linux_mmap_cursor: u64,
    /// Linux program break; heap mappings are tracked in this address space.
    linux_brk: u64,
    linux_fs_base: u64,
    linux_fds: [Option<LinuxFileDescriptor>; LINUX_FD_CAPACITY],
    /// D65 per-process working directory; AT_FDCWD resolves here.
    linux_cwd: LinuxCwd,
    /// D69 encoded wait status recorded by `exit`/`exit_group`
    /// (code masked to its low byte, `WEXITSTATUS` form), retained
    /// in the zombie PCB until the parent reaps it. None until an
    /// exit syscall records one; a fresh fork child and a fresh
    /// execve image both start with None.
    linux_exit_status: Option<i32>,
    /// D53 Ring-3 lifecycle finalization is claimed exactly once per image.
    linux_lifecycle_exit: LinuxLifecycleExit,
    address_space: AddressSpace,
    kernel_stack_slot: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LinuxLifecycleExit {
    manifest: u64,
    finalizer_entry: u64,
    // The D53 interpreter is mapped at a 64-KiB-aligned base. Keep its
    // finalizer text page and dedicated stack immutable for the image's life.
    protected_manifest: (u64, u64),
    protected_code: (u64, u64),
    protected_stack: (u64, u64),
    started: bool,
}

impl LinuxLifecycleExit {
    const EMPTY: Self = Self {
        manifest: 0,
        finalizer_entry: 0,
        protected_manifest: (0, 0),
        protected_code: (0, 0),
        protected_stack: (0, 0),
        started: false,
    };

    fn configure(manifest: u64, finalizer_entry: u64) -> Result<Self, &'static str> {
        if (manifest == 0) != (finalizer_entry == 0) {
            return Err("D54 lifecycle manifest/finalizer pair is incomplete");
        }
        if manifest == 0 {
            return Ok(Self::EMPTY);
        }
        // D53's fixed interpreter ABI places the finalizer entry at +0x1400,
        // with its 16-KiB stack at +0x4000..+0x8000. Reject any handoff that
        // does not match this exact layout instead of protecting guessed pages.
        let interpreter_base = finalizer_entry & !0xffff;
        if finalizer_entry != interpreter_base + 0x1400
            || interpreter_base != 0x4000_0000
            || manifest & 0xfff != 0
            || manifest >= 0x0000_7fff_ffff_f000
        {
            return Err("D54 lifecycle interpreter layout is invalid");
        }
        Ok(Self {
            manifest,
            finalizer_entry,
            protected_manifest: (manifest & !0xfff, (manifest & !0xfff) + 0x1000),
            protected_code: (finalizer_entry & !0xfff, (finalizer_entry & !0xfff) + 0x1000),
            protected_stack: (interpreter_base + 0x4000, interpreter_base + 0x8000),
            started: false,
        })
    }

    #[inline]
    fn overlaps_protected(&self, start: u64, end: u64) -> bool {
        if start >= end || self.manifest == 0 {
            return false;
        }
        let overlaps = |range: (u64, u64)| {
            range.0 < range.1 && start < range.1 && range.0 < end
        };
        overlaps(self.protected_manifest)
            || overlaps(self.protected_code)
            || overlaps(self.protected_stack)
    }

    fn claim(&mut self) -> Option<(u64, u64)> {
        if self.manifest == 0 || self.finalizer_entry == 0 || self.started {
            return None;
        }
        // Set the guard before returning to Ring 3. A callback that issues
        // another exit syscall cannot recursively dispatch the finalizers.
        self.started = true;
        Some((self.manifest, self.finalizer_entry))
    }
}

impl ProcessControlBlock {
    fn new(
        pid: u64,
        kernel_stack_slot: usize,
        address_space: AddressSpace,
        entry: u64,
        user_stack: u64,
    ) -> Self {
        // Fds 0/1/2 start as implicit console descriptors so dup2/fcntl/
        // close/exec-CLOEXEC semantics apply to them uniformly. Each is its
        // own open file description.
        let mut linux_fds = [None; LINUX_FD_CAPACITY];
        for (index, access_mode, readable, writable) in [
            (0usize, aera_linux_abi::LINUX_O_RDONLY, true, false),
            (1, aera_linux_abi::LINUX_O_WRONLY, false, true),
            (2, aera_linux_abi::LINUX_O_WRONLY, false, true),
        ] {
            let mut descriptor = LinuxFileDescriptor::empty();
            descriptor.kind = LinuxFdKind::Stdio;
            descriptor.object_id = next_linux_object_id().unwrap_or(0);
            descriptor.access_mode = access_mode;
            descriptor.readable = readable;
            descriptor.writable = writable;
            linux_fds[index] = Some(descriptor);
        }
        Self {
            pid,
            parent_pid: 0,
            state: ProcessState::Ready,
            context: CpuContext::new_user(entry, user_stack),
            scheduler_ticks: 0,
            scheduler_dispatches: 0,
            timer_preemptions: 0,
            requires_scheduler_service: true,
            fpu_state: crate::fpu::initial_state(),
            sleep_deadline: 0,
            sleep_armed: false,
            ipc_wait_object: 0,
            ipc_wait_armed: false,
            linux_mmap_cursor: 0x1000_0000,
            linux_brk: 0x3000_0000,
            linux_fs_base: 0,
            linux_fds,
            linux_cwd: LinuxCwd::root(),
            linux_exit_status: None,
            linux_lifecycle_exit: LinuxLifecycleExit::EMPTY,
            address_space,
            kernel_stack_slot,
        }
    }

    pub fn kernel_stack_top(&self) -> u64 {
        unsafe { (*process_kernel_stack_ptr(self.kernel_stack_slot)).top() }
    }

    pub fn kernel_stack_base(&self) -> u64 {
        unsafe { (*process_kernel_stack_ptr(self.kernel_stack_slot)).base() }
    }

    pub fn owns_kernel_stack_address(&self, address: u64) -> bool {
        unsafe { (*process_kernel_stack_ptr(self.kernel_stack_slot)).contains(address) }
    }

    pub fn address_space_root(&self) -> u64 {
        self.address_space.root_physical()
    }

    fn destroy_address_space(&mut self) -> Result<(), &'static str> {
        // GPU surfaces must be detached and unreferenced before TheLevel can
        // reclaim their backing pages. An uncertain device completion aborts
        // teardown and leaves the process/resources pinned for safety.
        self.sleep_armed = false;
        self.sleep_deadline = 0;
        self.ipc_wait_armed = false;
        self.ipc_wait_object = 0;
        crate::virtio_gpu::release_owner_surfaces(self.pid)?;
        // Shared TheLevel resources are independent of private address-space
        // frames and must be reclaimed through their own ownership manager.
        crate::thelevel_resources::release_owner(self.pid)?;
        self.address_space.destroy()?;
        // A terminating receiver must not leave a stale PID in another
        // endpoint's bounded wait list. Owned endpoints are closed next.
        crate::ipc::remove_waiter_pid(self.pid)
            .map_err(|_| "Process teardown could not remove IPC receiver waiters")?;
        let removed_client_subscriptions = crate::ipc::remove_input_subscriber(self.pid)
            .map_err(|_| "Process teardown could not remove input subscription")?;
        let removed_broker_subscriptions = crate::ipc::remove_input_broker(self.pid)
            .map_err(|_| "Process teardown could not remove broker subscriptions")?;
        if removed_client_subscriptions != 0 || removed_broker_subscriptions != 0 {
            crate::kprintln!(
                "[INPUT-LIFECYCLE] PID {} teardown: client_subscriptions_removed={}, broker_subscriptions_removed={}",
                self.pid, removed_client_subscriptions, removed_broker_subscriptions
            );
        }
        // Close kernel-owned IPC objects before revoking the process's root
        // capabilities; delegated descendants are invalidated by revoke_owner.
        crate::ipc::close_owner(self.pid)
            .map_err(|_| "Process teardown could not close owned IPC endpoints")?;
        // Descriptor capabilities are revoked by revoke_owner below; clear
        // the table first so a reused PCB slot can never observe stale
        // descriptors from the terminated image. Clearing the table is
        // also what closes this process's pipe ends (D67 counts are
        // derived from the tables), so a zombie retained by D69 holds
        // no descriptors and pipe EOF/EPIPE are not delayed until the
        // parent waits.
        linux_teardown_descriptors(&mut self.linux_fds);
        self.linux_cwd = LinuxCwd::root();
        let revoked = crate::capability::revoke_owner(self.pid);
        if revoked == 0 {
            return Err("Process teardown found no capability records to revoke");
        }
        self.state = ProcessState::Terminated;
        Ok(())
    }
}

fn linux_fs_errno(error: crate::vfs::FsError) -> i64 {
    use crate::vfs::FsError;
    match error {
        FsError::InvalidPath => -22,                         // EINVAL
        FsError::NotFound => -2,                             // ENOENT
        FsError::NotDirectory => -20,                        // ENOTDIR
        FsError::IsDirectory => -21,                         // EISDIR
        FsError::ReadOnly => -30,                            // EROFS
        FsError::AlreadyExists => -17,                       // EEXIST
        FsError::DirectoryNotEmpty => -39,                   // ENOTEMPTY
        FsError::NameTooLong => -36,                         // ENAMETOOLONG
        FsError::OutOfSpace => -28,                          // ENOSPC
        FsError::FileTooLarge => -27,                        // EFBIG
        FsError::CorruptFilesystem | FsError::IoError => -5, // EIO
        FsError::Unsupported => -38,                         // ENOSYS
    }
}

pub struct ProcessManager {
    processes: [Option<ProcessControlBlock>; MAX_PROCESSES],
    next_pid: u64,
    current_pid: Option<u64>,
}

impl ProcessManager {
    const fn new() -> Self {
        Self {
            processes: [const { None }; MAX_PROCESSES],
            next_pid: 1,
            current_pid: None,
        }
    }

    /// Read the repr(u8) state discriminant without constructing a Rust enum
    /// value. This is deliberately used by corruption diagnostics: formatting
    /// an invalid ProcessState would itself be undefined behaviour.
    #[inline]
    fn raw_state(process: &ProcessControlBlock) -> u8 {
        unsafe {
            core::ptr::addr_of!(process.state)
                .cast::<u8>()
                .read_volatile()
        }
    }

    /// Print every occupied slot using raw state bytes; never format a possibly
    /// corrupted ProcessState enum as that would itself be undefined behaviour.
    fn dump_table_raw(&self, phase: &'static str) {
        crate::kprintln!(
            "[PCB-TRACE] TABLE phase={} manager={:#018x} next_pid={} current_pid={:?} occupied={}",
            phase,
            self as *const ProcessManager as u64,
            self.next_pid,
            self.current_pid,
            self.count()
        );
        for (slot, entry) in self.processes.iter().enumerate() {
            let Some(process) = entry.as_ref() else {
                continue;
            };
            crate::kprintln!(
                "[PCB-TRACE] SLOT phase={} slot={} pid={} raw_state={} pcb={:#018x} entry={:#018x} rsp={:#018x} stack={:#018x}..{:#018x}",
                phase,
                slot,
                process.pid,
                Self::raw_state(process),
                process as *const ProcessControlBlock as u64,
                process.context.rip,
                process.context.rsp,
                process.kernel_stack_base(),
                process.kernel_stack_top()
            );
        }
    }

    /// Bounded integrity audit for the fixed PCB table. This is diagnostic
    /// instrumentation for the D41 scheduler corruption investigation.
    fn audit_table(&self, phase: &'static str) -> Result<(), &'static str> {
        for (slot, entry) in self.processes.iter().enumerate() {
            let Some(process) = entry.as_ref() else {
                continue;
            };
            let raw_state = Self::raw_state(process);
            let pcb_start = process as *const ProcessControlBlock as u64;
            let pcb_end =
                pcb_start.saturating_add(core::mem::size_of::<ProcessControlBlock>() as u64);
            let stack_start = process.kernel_stack_base();
            let stack_end = process.kernel_stack_top();
            if process.pid == 0 || raw_state > ProcessState::Zombie as u8 {
                crate::kprintln!(
                    "[PCB-TRACE] CORRUPT phase={} slot={} pid={} raw_state={} pcb={:#018x} stack={:#018x}..{:#018x}",
                    phase, slot, process.pid, raw_state, pcb_start, stack_start, stack_end
                );
                return Err("Process table contains an invalid PID or state discriminant");
            }
            if stack_start >= stack_end
                || stack_end - stack_start != KERNEL_STACK_SIZE as u64
                || (stack_start < pcb_end && pcb_start < stack_end)
            {
                crate::kprintln!(
                    "[PCB-TRACE] STACK-OVERLAP phase={} slot={} pid={} pcb={:#018x}..{:#018x} stack={:#018x}..{:#018x}",
                    phase, slot, process.pid, pcb_start, pcb_end, stack_start, stack_end
                );
                return Err("Process kernel stack overlaps its PCB storage or has invalid bounds");
            }
            for (other_slot, other_entry) in self.processes.iter().enumerate().skip(slot + 1) {
                if let Some(other) = other_entry.as_ref() {
                    if other.pid == process.pid {
                        crate::kprintln!(
                            "[PCB-TRACE] DUPLICATE phase={} pid={} slots={} and {}",
                            phase,
                            process.pid,
                            slot,
                            other_slot
                        );
                        return Err("Process table contains duplicate PIDs");
                    }
                    let other_start = other.kernel_stack_base();
                    let other_end = other.kernel_stack_top();
                    if stack_start < other_end && other_start < stack_end {
                        crate::kprintln!(
                            "[PCB-TRACE] STACK-ALIAS phase={} slots={} and {} pid={} other_pid={} range={:#018x}..{:#018x} other={:#018x}..{:#018x}",
                            phase, slot, other_slot, process.pid, other.pid,
                            stack_start, stack_end, other_start, other_end
                        );
                        return Err("Two processes share overlapping kernel stack storage");
                    }
                }
            }
        }
        Ok(())
    }

    pub fn create(
        &mut self,
        address_space: AddressSpace,
        entry: u64,
        user_stack: u64,
    ) -> Result<u64, (AddressSpace, &'static str)> {
        if let Err(error) = self.audit_table("create-before") {
            return Err((address_space, error));
        }
        let Some(slot) = self.processes.iter().position(Option::is_none) else {
            return Err((address_space, "Process table is full"));
        };

        let Some(next_pid) = self.next_pid.checked_add(1) else {
            return Err((address_space, "PID space exhausted"));
        };

        let pid = self.next_pid;

        // Every new process receives the initial graphics-submit authority.
        // The grant is PID-bound and is revoked during address-space teardown.
        if crate::capability::grant(pid, abi::CapRights::GRAPHICS_SUBMIT).is_err() {
            return Err((address_space, "Unable to issue process graphics capability"));
        }

        // The fixed stack belongs to the slot but is physically separate
        // from the Option<PCB> object. Clear stale bytes before slot reuse.
        reset_process_kernel_stack(slot);
        self.processes[slot] = Some(ProcessControlBlock::new(
            pid,
            slot,
            address_space,
            entry,
            user_stack,
        ));

        self.next_pid = next_pid;
        crate::kprintln!(
            "[PCB-TRACE] CREATE slot={} pid={} pcb={:#018x} stack={:#018x}..{:#018x} manager={:#018x}",
            slot,
            pid,
            self.processes[slot].as_ref().unwrap() as *const ProcessControlBlock as u64,
            self.processes[slot].as_ref().unwrap().kernel_stack_base(),
            self.processes[slot].as_ref().unwrap().kernel_stack_top(),
            self as *const ProcessManager as u64
        );
        if let Err(error) = self.audit_table("create-after") {
            crate::kprintln!("[PCB-TRACE] CREATE audit failed: {}", error);
        }
        Ok(pid)
    }

    pub fn get(&self, pid: u64) -> Option<&ProcessControlBlock> {
        self.processes
            .iter()
            .filter_map(Option::as_ref)
            .find(|process| process.pid == pid)
    }

    pub fn get_mut(&mut self, pid: u64) -> Option<&mut ProcessControlBlock> {
        self.processes
            .iter_mut()
            .filter_map(Option::as_mut)
            .find(|process| process.pid == pid)
    }

    /// Atomically replace the current Linux process image while preserving its PID.
    /// The caller has interrupts disabled (Linux SYSCALL FMASK / manager guard).
    pub(crate) fn linux_exec_replace_current(
        &mut self,
        mut replacement: AddressSpace,
        entry: u64,
        user_stack: u64,
        lifecycle_manifest: u64,
        lifecycle_finalizer: u64,
    ) -> Result<(), &'static str> {
        let lifecycle_exit = LinuxLifecycleExit::configure(
            lifecycle_manifest, lifecycle_finalizer,
        )?;
        let pid = self.current_pid.ok_or("execve without a current process")?;
        let process = self
            .get_mut(pid)
            .ok_or("execve current process disappeared")?;

        process.address_space.deactivate()?;
        if let Err(error) = replacement.activate() {
            // Activation failed from the permanent kernel root; discard the
            // still-inactive candidate before restoring the old image.
            replacement.destroy()?;
            process.address_space.activate()?;
            return Err(error);
        }
        replacement.deactivate()?;

        if let Err(error) = process.address_space.destroy() {
            // The old image is still intact; restore it and discard the candidate.
            replacement.activate()?;
            replacement.deactivate()?;
            replacement.destroy()?;
            process.address_space.activate()?;
            return Err(error);
        }

        // At this point the old root is gone. A failure to activate the already
        // validated replacement is unrecoverable; never return to the old image.
        if let Err(error) = replacement.activate() {
            crate::kprintln!(
                "[LINUX-ABI] FATAL: execve replacement CR3 activation failed: {}",
                error
            );
            loop {
                unsafe {
                    asm!("cli; hlt", options(nomem, nostack));
                }
            }
        }

        process.address_space = replacement;
        process.context = CpuContext::new_user(entry, user_stack);
        process.fpu_state = crate::fpu::initial_state();
        process.linux_mmap_cursor = 0x1000_0000;
        process.linux_brk = 0x3000_0000;
        process.linux_fs_base = 0;
        // The working directory survives execve, as on Linux (D65).
        process.linux_lifecycle_exit = lifecycle_exit;
        // A fresh image has not exited: drop any status an earlier
        // exit claim recorded before finalizers ran (D69).
        process.linux_exit_status = None;
        // execve closes O_CLOEXEC descriptors and releases their file
        // capabilities; every other descriptor (including stdio and shared
        // offsets) survives the image replacement.
        let cloexec_capabilities = linux_take_cloexec_capabilities(&mut process.linux_fds);
        for capability in cloexec_capabilities.into_iter().flatten() {
            if crate::capability::release(
                pid,
                capability,
                crate::capability::ObjectType::File,
            )
            .is_err()
            {
                crate::kprintln!(
                    "[LINUX-ABI] WARN: execve could not release a CLOEXEC file capability for PID {}.",
                    pid
                );
            }
        }
        write_fs_base_msr(0);
        Ok(())
    }

    fn claim_linux_lifecycle_exit_current(
        &mut self,
    ) -> Result<Option<(u64, u64)>, &'static str> {
        let pid = self.current_pid.ok_or("D53 lifecycle exit without current process")?;
        let process = self.get_mut(pid).ok_or("D53 lifecycle exit process disappeared")?;
        Ok(process.linux_lifecycle_exit.claim())
    }

    fn linux_descriptor(&self, pid: u64, index: usize) -> Option<LinuxFileDescriptor> {
        if index >= LINUX_FD_CAPACITY {
            return None;
        }
        self.get(pid).and_then(|process| process.linux_fds[index])
    }

    fn validate_linux_descriptor(
        pid: u64,
        descriptor: &LinuxFileDescriptor,
        rights: abi::CapRights,
    ) -> bool {
        descriptor.kind == LinuxFdKind::Stdio
            || crate::capability::validate(
                pid,
                descriptor.capability,
                crate::capability::ObjectType::File,
                descriptor.object_id,
                rights,
            )
    }

    /// Resolve `path` against `dirfd` into `out`. Absolute paths ignore the
    /// dirfd entirely (even an invalid one), AT_FDCWD is the process's
    /// working directory (D65; the VFS root until chdir/fchdir moves it),
    /// a directory descriptor supplies the base,
    /// a file/stdio descriptor is ENOTDIR, and anything else is EBADF.
    fn resolve_linux_path(
        &self,
        pid: u64,
        dirfd: i64,
        path: &str,
        out: &mut [u8; LINUX_FD_PATH_MAX],
    ) -> Result<usize, i64> {
        if path.starts_with('/') {
            if path.len() > out.len() {
                return Err(-36); // ENAMETOOLONG
            }
            out[..path.len()].copy_from_slice(path.as_bytes());
            return Ok(path.len());
        }
        if dirfd == aera_linux_abi::LINUX_AT_FDCWD as i64 {
            let process = self.get(pid).ok_or(-3i64)?;
            let cwd = process.linux_cwd;
            return aera_linux_abi::join_dir_path(cwd.as_str(), path, out)
                .map_err(|errno| -(errno as i64));
        }
        let index = usize::try_from(dirfd).map_err(|_| -9i64)?;
        let descriptor = self.linux_descriptor(pid, index).ok_or(-9i64)?; // EBADF
        if descriptor.kind != LinuxFdKind::Directory {
            return Err(-20); // ENOTDIR
        }
        if !Self::validate_linux_descriptor(pid, &descriptor, abi::CapRights::READ) {
            return Err(-9);
        }
        let base = descriptor.path()?;
        aera_linux_abi::join_dir_path(base, path, out).map_err(|errno| -(errno as i64))
    }

    fn linux_stat_metadata(
        metadata: &crate::vfs::Metadata,
    ) -> Result<aera_linux_abi::LinuxStat, i64> {
        let (kind_bits, permissions, links) = match metadata.kind {
            crate::vfs::NodeKind::File => (
                aera_linux_abi::LINUX_S_IFREG,
                if metadata.read_only { 0o444 } else { 0o666 },
                1,
            ),
            crate::vfs::NodeKind::Directory => (aera_linux_abi::LINUX_S_IFDIR, 0o555, 2),
        };
        Ok(aera_linux_abi::LinuxStat {
            st_dev: 1,
            st_ino: metadata.inode,
            st_nlink: links,
            st_mode: kind_bits | permissions,
            st_uid: 0,
            st_gid: 0,
            __pad0: 0,
            st_rdev: 0,
            st_size: i64::try_from(metadata.size).map_err(|_| -75i64)?,
            st_blksize: 512,
            st_blocks: i64::try_from(metadata.blocks_512).map_err(|_| -75i64)?,
            st_atime: 0,
            st_atime_nsec: 0,
            st_mtime: 0,
            st_mtime_nsec: 0,
            st_ctime: 0,
            st_ctime_nsec: 0,
            __reserved: [0; 3],
        })
    }

    fn linux_stat_path(path: &str) -> Result<aera_linux_abi::LinuxStat, i64> {
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        crate::vfs::root_stat(path, &mut metadata).map_err(linux_fs_errno)?;
        Self::linux_stat_metadata(&metadata)
    }

    /// Character-device stat for the implicit console descriptors.
    fn linux_stdio_stat(descriptor: &LinuxFileDescriptor) -> aera_linux_abi::LinuxStat {
        aera_linux_abi::LinuxStat {
            st_dev: 1,
            st_ino: descriptor.object_id,
            st_nlink: 1,
            st_mode: aera_linux_abi::LINUX_S_IFCHR | 0o666,
            st_uid: 0,
            st_gid: 0,
            __pad0: 0,
            // makedev(5, 1): /dev/console.
            st_rdev: (5 << 8) | 1,
            st_size: 0,
            st_blksize: 4096,
            st_blocks: 0,
            st_atime: 0,
            st_atime_nsec: 0,
            st_mtime: 0,
            st_mtime_nsec: 0,
            st_ctime: 0,
            st_ctime_nsec: 0,
            __reserved: [0; 3],
        }
    }

    /// FIFO stat for pipe descriptors (D67). Both ends report the
    /// same inode (the pipe id); size is 0 as on Linux, where the
    /// buffered byte count is not exposed through stat.
    fn linux_pipe_stat(descriptor: &LinuxFileDescriptor) -> aera_linux_abi::LinuxStat {
        aera_linux_abi::LinuxStat {
            st_dev: 2,
            st_ino: descriptor.pipe_id,
            st_nlink: 1,
            st_mode: aera_linux_abi::LINUX_S_IFIFO | 0o600,
            st_uid: 0,
            st_gid: 0,
            __pad0: 0,
            st_rdev: 0,
            st_size: 0,
            st_blksize: crate::pipe::PIPE_BUF as i64,
            st_blocks: 0,
            st_atime: 0,
            st_atime_nsec: 0,
            st_mtime: 0,
            st_mtime_nsec: 0,
            st_ctime: 0,
            st_ctime_nsec: 0,
            __reserved: [0; 3],
        }
    }

    /// Open (read, write) ends of `pipe_id` across every process.
    fn linux_pipe_end_counts(&self, pipe_id: u64) -> (usize, usize) {
        let mut counts = (0usize, 0usize);
        for process in self.processes.iter().flatten() {
            let table = linux_pipe_counts_in_table(&process.linux_fds, pipe_id);
            counts.0 += table.0;
            counts.1 += table.1;
        }
        counts
    }

    /// Move the shared offset of an open file description in every
    /// process table (D68 fork sharing; see
    /// linux_set_shared_offset_all).
    fn linux_set_shared_offset_everywhere(&mut self, object_id: u64, offset: u64) {
        linux_set_shared_offset_all(
            self.processes
                .iter_mut()
                .filter_map(Option::as_mut)
                .map(|process| &mut process.linux_fds),
            object_id,
            offset,
        );
    }

    /// Apply F_SETFL status flags to an open file description in
    /// every process table (D68 fork sharing).
    fn linux_apply_status_flags_everywhere(
        &mut self,
        object_id: u64,
        append: bool,
        nonblock: bool,
    ) {
        linux_apply_status_flags_all(
            self.processes
                .iter_mut()
                .filter_map(Option::as_mut)
                .map(|process| &mut process.linux_fds),
            object_id,
            append,
            nonblock,
        );
    }

    /// Open a file or directory on the persistent AERA root VFS.
    /// D57 supports access mode plus O_APPEND/O_CLOEXEC/O_NONBLOCK/
    /// O_DIRECTORY/O_LARGEFILE and directory-relative lookup; D59 adds
    /// O_CREAT (with O_EXCL) and O_TRUNC for regular files in existing
    /// directories; D64 creates long names with an LFN sequence plus
    /// a generated 8.3 alias. Other mutation flags are rejected with
    /// EINVAL (see `aera_linux_abi::parse_open_flags`). Directories
    /// are read-only:
    /// a writable access mode on a directory is EISDIR, O_DIRECTORY on a
    /// regular file is ENOTDIR. The openat mode argument is not plumbed
    /// through: FAT32 has no Unix permission bits to apply it to.
    ///
    /// Ordering: the descriptor slot is reserved before any filesystem
    /// mutation, so EMFILE never creates or truncates a file. For an
    /// existing node, O_CREAT|O_EXCL is EEXIST and all type/read-only
    /// checks run before O_TRUNC mutates anything. O_TRUNC on a regular
    /// file truncates regardless of access mode (Linux behaviour), but
    /// a read-only-attribute file is EROFS; O_TRUNC on a directory
    /// opened read-only is ignored. O_CREAT|O_DIRECTORY on a missing
    /// path is ENOTDIR and creates nothing.
    pub(crate) fn linux_openat_current(
        &mut self,
        dirfd: i64,
        path: &str,
        flags: u64,
    ) -> Result<u64, i64> {
        let flags =
            aera_linux_abi::parse_open_flags(flags).map_err(|errno| -(errno as i64))?;
        if path.is_empty() {
            return Err(-2); // ENOENT
        }
        if path.len() > LINUX_FD_PATH_MAX {
            return Err(-36); // ENAMETOOLONG
        }
        if path.as_bytes().contains(&0) {
            return Err(-22);
        }
        let pid = self.current_pid.ok_or(-3i64)?;
        let mut resolved = [0u8; LINUX_FD_PATH_MAX];
        let resolved_len = self.resolve_linux_path(pid, dirfd, path, &mut resolved)?;
        let resolved_path =
            core::str::from_utf8(&resolved[..resolved_len]).map_err(|_| -22i64)?;
        if !crate::vfs::root_is_installed() {
            return Err(-2);
        }
        // Reserve the descriptor slot before any create/truncate, so a
        // full descriptor table cannot mutate the filesystem.
        let slot = self
            .get(pid)
            .and_then(|process| linux_lowest_free_fd(&process.linux_fds, 0))
            .ok_or(-24i64)?; // EMFILE
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: true,
            inode: 0,
            blocks_512: 0,
        };
        match crate::vfs::root_stat(resolved_path, &mut metadata) {
            Ok(()) => {
                if flags.create && flags.excl {
                    return Err(-17); // EEXIST
                }
            }
            Err(crate::vfs::FsError::NotFound) if flags.create => {
                if flags.directory {
                    return Err(-20); // ENOTDIR: O_CREAT makes files, not dirs
                }
                crate::vfs::root_create_file(resolved_path).map_err(linux_fs_errno)?;
                crate::vfs::root_stat(resolved_path, &mut metadata)
                    .map_err(linux_fs_errno)?;
            }
            Err(error) => return Err(linux_fs_errno(error)),
        }
        let kind = match metadata.kind {
            crate::vfs::NodeKind::Directory => {
                if flags.writable() {
                    return Err(-21); // EISDIR
                }
                LinuxFdKind::Directory
            }
            crate::vfs::NodeKind::File => {
                if flags.directory {
                    return Err(-20); // ENOTDIR
                }
                LinuxFdKind::File
            }
        };
        if (flags.writable() || flags.trunc) && metadata.read_only {
            return Err(-30); // EROFS
        }
        if flags.trunc && kind == LinuxFdKind::File {
            crate::vfs::root_truncate(resolved_path).map_err(linux_fs_errno)?;
        }
        let object_id = next_linux_object_id().ok_or(-24i64)?;
        let mut descriptor = LinuxFileDescriptor::empty();
        descriptor.path[..resolved_len].copy_from_slice(&resolved[..resolved_len]);
        descriptor.path_len = resolved_len as u16;
        descriptor.object_id = object_id;
        descriptor.kind = kind;
        descriptor.access_mode = flags.access_mode;
        descriptor.readable = flags.readable();
        descriptor.writable = flags.writable();
        descriptor.append = flags.append;
        descriptor.cloexec = flags.cloexec;
        descriptor.nonblock = flags.nonblock;
        descriptor.largefile = flags.largefile;
        descriptor.offset = 0;
        descriptor.capability = crate::capability::grant_object(
            pid,
            crate::capability::ObjectType::File,
            object_id,
            descriptor.rights(),
        )
        .map_err(|_| -24i64)?;
        self.get_mut(pid).ok_or(-3i64)?.linux_fds[slot] = Some(descriptor);
        Ok(slot as u64)
    }

    /// Linux unlinkat for the persistent root (D60), also serving the
    /// legacy unlink syscall with AT_FDCWD. Without flags it deletes
    /// regular files only: a directory is EISDIR, a
    /// read-only-attribute file is EROFS, a missing path is ENOENT.
    /// With AT_REMOVEDIR (D62, also serving legacy rmdir) it removes
    /// an empty directory instead: a regular file is ENOTDIR, a
    /// non-empty directory ENOTEMPTY, the root and a final `.`/`..`
    /// EINVAL. Unknown flags are EINVAL, never silently ignored.
    /// Relative paths resolve against
    /// AT_FDCWD (the per-process cwd, D65) or a directory descriptor, exactly
    /// as openat. Descriptors are path-based in this slice, so a file
    /// unlinked while open does not keep its data alive for that
    /// descriptor (later reads resolve the path again); inode-based
    /// open-file descriptions are a later gate.
    pub(crate) fn linux_unlinkat_current(
        &mut self,
        dirfd: i64,
        path: &str,
        flags: u64,
    ) -> Result<(), i64> {
        if flags & !aera_linux_abi::LINUX_AT_REMOVEDIR != 0 {
            return Err(-22); // EINVAL: unknown flags unsupported
        }
        if path.is_empty() {
            return Err(-2); // ENOENT
        }
        if path.len() > LINUX_FD_PATH_MAX {
            return Err(-36); // ENAMETOOLONG
        }
        if path.as_bytes().contains(&0) {
            return Err(-22);
        }
        let pid = self.current_pid.ok_or(-3i64)?;
        let mut resolved = [0u8; LINUX_FD_PATH_MAX];
        let resolved_len = self.resolve_linux_path(pid, dirfd, path, &mut resolved)?;
        let resolved_path =
            core::str::from_utf8(&resolved[..resolved_len]).map_err(|_| -22i64)?;
        if flags & aera_linux_abi::LINUX_AT_REMOVEDIR != 0 {
            crate::vfs::root_rmdir(resolved_path).map_err(linux_fs_errno)
        } else {
            crate::vfs::root_unlink(resolved_path).map_err(linux_fs_errno)
        }
    }

    /// Linux mkdirat for the persistent root (D62), also serving the
    /// legacy mkdir syscall with AT_FDCWD. Creates a subdirectory in
    /// an existing parent directory: an existing node (including
    /// `.`/`..` and the root) is EEXIST, a missing parent ENOENT, a
    /// parent file ENOTDIR, a long name past 255 UTF-16 units
    /// ENAMETOOLONG and an invalid or reserved name EINVAL (D64
    /// long-name creation; 8.3 names still create short entries), a
    /// read-only-attribute parent EROFS. The mode argument is not
    /// plumbed through: FAT32 has no Unix permission bits to apply
    /// it to (as with openat).
    /// Relative paths resolve against AT_FDCWD (the per-process cwd, D65) or
    /// a directory descriptor, exactly as openat.
    pub(crate) fn linux_mkdirat_current(
        &mut self,
        dirfd: i64,
        path: &str,
    ) -> Result<(), i64> {
        if path.is_empty() {
            return Err(-2); // ENOENT
        }
        if path.len() > LINUX_FD_PATH_MAX {
            return Err(-36); // ENAMETOOLONG
        }
        if path.as_bytes().contains(&0) {
            return Err(-22);
        }
        let pid = self.current_pid.ok_or(-3i64)?;
        let mut resolved = [0u8; LINUX_FD_PATH_MAX];
        let resolved_len = self.resolve_linux_path(pid, dirfd, path, &mut resolved)?;
        let resolved_path =
            core::str::from_utf8(&resolved[..resolved_len]).map_err(|_| -22i64)?;
        crate::vfs::root_mkdir(resolved_path).map_err(linux_fs_errno)
    }


    /// Linux renameat2 for the persistent root (D61 regular files,
    /// D63 directories), also serving renameat and the legacy
    /// rename syscall (both AT_FDCWD, no flags). An existing
    /// destination of the same kind is replaced (its storage
    /// freed; a replaced directory must be empty, else ENOTEMPTY)
    /// unless RENAME_NOREPLACE is set, in which case it is EEXIST;
    /// renaming a directory into its own subtree is EINVAL, a
    /// directory onto a regular file ENOTDIR, and a regular file
    /// onto a directory EISDIR. RENAME_EXCHANGE, RENAME_WHITEOUT,
    /// and unknown flags are EINVAL, never silently ignored. The
    /// new name must be a valid 8.3 or long name (D64;
    /// ENAMETOOLONG past 255 UTF-16 units, EINVAL for invalid or
    /// reserved names). Each path resolves against its own dirfd
    /// exactly as openat.
    /// Descriptors are path-based in this slice, so a descriptor
    /// opened before the rename still resolves the old path (ENOENT,
    /// or a new file created there); inode-based open-file
    /// descriptions are a later gate.
    pub(crate) fn linux_renameat_current(
        &mut self,
        old_dirfd: i64,
        old_path: &str,
        new_dirfd: i64,
        new_path: &str,
        flags: u64,
    ) -> Result<(), i64> {
        if flags & !aera_linux_abi::LINUX_RENAME_NOREPLACE != 0 {
            return Err(-22); // EINVAL: EXCHANGE/WHITEOUT/unknown flags
        }
        for path in [old_path, new_path] {
            if path.is_empty() {
                return Err(-2); // ENOENT
            }
            if path.len() > LINUX_FD_PATH_MAX {
                return Err(-36); // ENAMETOOLONG
            }
            if path.as_bytes().contains(&0) {
                return Err(-22);
            }
        }
        let pid = self.current_pid.ok_or(-3i64)?;
        let mut old_resolved = [0u8; LINUX_FD_PATH_MAX];
        let old_len = self.resolve_linux_path(pid, old_dirfd, old_path, &mut old_resolved)?;
        let mut new_resolved = [0u8; LINUX_FD_PATH_MAX];
        let new_len = self.resolve_linux_path(pid, new_dirfd, new_path, &mut new_resolved)?;
        let old_resolved_path =
            core::str::from_utf8(&old_resolved[..old_len]).map_err(|_| -22i64)?;
        let new_resolved_path =
            core::str::from_utf8(&new_resolved[..new_len]).map_err(|_| -22i64)?;
        crate::vfs::root_rename(
            old_resolved_path,
            new_resolved_path,
            flags & aera_linux_abi::LINUX_RENAME_NOREPLACE == 0,
        )
        .map_err(linux_fs_errno)
    }

    /// Linux chdir for the persistent root (D65). The path resolves
    /// against the current cwd (absolute paths ignore it) and must
    /// name an existing directory: a regular file is ENOTDIR, a
    /// missing path ENOENT, an empty path ENOENT. The stored cwd is
    /// the normalised absolute path (`.`/`..`/duplicate slashes and
    /// a trailing slash collapse; there are no symlinks to resolve),
    /// so getcwd reports the logical directory. A failed chdir
    /// leaves the cwd unchanged.
    pub(crate) fn linux_chdir_current(&mut self, path: &str) -> Result<(), i64> {
        if path.is_empty() {
            return Err(-2); // ENOENT
        }
        if path.len() > LINUX_FD_PATH_MAX {
            return Err(-36); // ENAMETOOLONG
        }
        if path.as_bytes().contains(&0) {
            return Err(-22);
        }
        let pid = self.current_pid.ok_or(-3i64)?;
        let mut resolved = [0u8; LINUX_FD_PATH_MAX];
        let resolved_len =
            self.resolve_linux_path(pid, aera_linux_abi::LINUX_AT_FDCWD as i64, path, &mut resolved)?;
        let resolved_path =
            core::str::from_utf8(&resolved[..resolved_len]).map_err(|_| -22i64)?;
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: true,
            inode: 0,
            blocks_512: 0,
        };
        crate::vfs::root_stat(resolved_path, &mut metadata).map_err(linux_fs_errno)?;
        if metadata.kind != crate::vfs::NodeKind::Directory {
            return Err(-20); // ENOTDIR
        }
        self.get_mut(pid).ok_or(-3i64)?.linux_cwd.set(resolved_path)
    }

    /// Linux fchdir (D65): the descriptor must be an open directory
    /// (a file or console descriptor is ENOTDIR, anything else
    /// EBADF). The cwd becomes the descriptor's path, normalised.
    /// Like Linux, the directory is not re-stat'ed: fchdir to a
    /// since-removed directory succeeds and the stored path is then
    /// stale (see `LinuxCwd`).
    pub(crate) fn linux_fchdir_current(&mut self, fd: u64) -> Result<(), i64> {
        let index = usize::try_from(fd).map_err(|_| -9i64)?;
        let pid = self.current_pid.ok_or(-3i64)?;
        let descriptor = self.linux_descriptor(pid, index).ok_or(-9i64)?; // EBADF
        if descriptor.kind != LinuxFdKind::Directory {
            return Err(-20); // ENOTDIR
        }
        if !Self::validate_linux_descriptor(pid, &descriptor, abi::CapRights::READ) {
            return Err(-9);
        }
        let mut path = [0u8; LINUX_FD_PATH_MAX];
        let path_len = descriptor.path_len as usize;
        path[..path_len].copy_from_slice(&descriptor.path[..path_len]);
        let path = core::str::from_utf8(&path[..path_len]).map_err(|_| -5i64)?;
        self.get_mut(pid).ok_or(-3i64)?.linux_cwd.set(path)
    }

    /// Copy the current cwd into `out`, returning its length (D65
    /// getcwd; the syscall layer adds the NUL and ERANGE policy).
    pub(crate) fn linux_getcwd_current(
        &mut self,
        out: &mut [u8; LINUX_FD_PATH_MAX],
    ) -> Result<usize, i64> {
        let pid = self.current_pid.ok_or(-3i64)?;
        let cwd = self.get(pid).ok_or(-3i64)?.linux_cwd;
        let len = cwd.path_len as usize;
        out[..len].copy_from_slice(&cwd.path[..len]);
        Ok(len)
    }

    /// Resolve `path` against the current cwd into `out` (D65), for
    /// path-taking syscalls without a dirfd such as execve.
    pub(crate) fn linux_resolve_cwd_current(
        &mut self,
        path: &str,
        out: &mut [u8; LINUX_FD_PATH_MAX],
    ) -> Result<usize, i64> {
        let pid = self.current_pid.ok_or(-3i64)?;
        self.resolve_linux_path(pid, aera_linux_abi::LINUX_AT_FDCWD as i64, path, out)
    }

    /// Linux newfstatat for the persistent root. Relative paths resolve
    /// against AT_FDCWD (the per-process cwd, D65) or a directory descriptor;
    /// absolute paths ignore dirfd. AT_EMPTY_PATH stats the dirfd itself
    /// (AT_FDCWD stats the cwd); an empty path without it is ENOENT.
    /// FAT32 has no symlinks, so AT_SYMLINK_NOFOLLOW is accepted and has
    /// no effect on the returned metadata.
    pub(crate) fn linux_newfstatat_current(
        &mut self,
        dirfd: i64,
        path: &str,
        flags: u64,
    ) -> Result<aera_linux_abi::LinuxStat, i64> {
        let allowed =
            aera_linux_abi::LINUX_AT_SYMLINK_NOFOLLOW | aera_linux_abi::LINUX_AT_EMPTY_PATH;
        if flags & !allowed != 0 {
            return Err(-22);
        }
        let pid = self.current_pid.ok_or(-3i64)?;
        if path.is_empty() {
            if flags & aera_linux_abi::LINUX_AT_EMPTY_PATH == 0 {
                return Err(-2); // ENOENT
            }
            if dirfd == aera_linux_abi::LINUX_AT_FDCWD as i64 {
                let cwd = self.get(pid).ok_or(-3i64)?.linux_cwd;
                return Self::linux_stat_path(cwd.as_str());
            }
            let index = usize::try_from(dirfd).map_err(|_| -9i64)?;
            let descriptor = self.linux_descriptor(pid, index).ok_or(-9i64)?;
            if descriptor.kind == LinuxFdKind::Stdio {
                return Ok(Self::linux_stdio_stat(&descriptor));
            }
            if !Self::validate_linux_descriptor(pid, &descriptor, descriptor.rights()) {
                return Err(-9);
            }
            if matches!(
                descriptor.kind,
                LinuxFdKind::PipeRead | LinuxFdKind::PipeWrite
            ) {
                return Ok(Self::linux_pipe_stat(&descriptor));
            }
            return Self::linux_stat_path(descriptor.path()?);
        }
        if path.len() > LINUX_FD_PATH_MAX {
            return Err(-36);
        }
        if path.as_bytes().contains(&0) {
            return Err(-22);
        }
        let mut resolved = [0u8; LINUX_FD_PATH_MAX];
        let resolved_len = self.resolve_linux_path(pid, dirfd, path, &mut resolved)?;
        let resolved_path =
            core::str::from_utf8(&resolved[..resolved_len]).map_err(|_| -22i64)?;
        Self::linux_stat_path(resolved_path)
    }

    /// Linux fstat for file, directory and console descriptors.
    pub(crate) fn linux_fstat_current(
        &mut self,
        fd: u64,
    ) -> Result<aera_linux_abi::LinuxStat, i64> {
        let index = usize::try_from(fd).map_err(|_| -9i64)?;
        let pid = self.current_pid.ok_or(-3i64)?;
        let descriptor = self.linux_descriptor(pid, index).ok_or(-9i64)?;
        if descriptor.kind == LinuxFdKind::Stdio {
            return Ok(Self::linux_stdio_stat(&descriptor));
        }
        if !Self::validate_linux_descriptor(pid, &descriptor, descriptor.rights()) {
            return Err(-9);
        }
        if matches!(
            descriptor.kind,
            LinuxFdKind::PipeRead | LinuxFdKind::PipeWrite
        ) {
            return Ok(Self::linux_pipe_stat(&descriptor));
        }
        Self::linux_stat_path(descriptor.path()?)
    }

    /// FAT32 has no native symlink object in this VFS slice. Resolve the path
    /// (against the per-process cwd, D65) first so missing paths retain
    /// ENOENT; existing ordinary nodes return EINVAL.
    pub(crate) fn linux_readlink_current(&mut self, path: &str) -> Result<(), i64> {
        let pid = self.current_pid.ok_or(-3i64)?;
        if path.is_empty() {
            return Err(-2); // ENOENT
        }
        if path.len() > LINUX_FD_PATH_MAX {
            return Err(-36);
        }
        if path.as_bytes().contains(&0) {
            return Err(-22);
        }
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        let mut resolved = [0u8; LINUX_FD_PATH_MAX];
        let resolved_len =
            self.resolve_linux_path(pid, aera_linux_abi::LINUX_AT_FDCWD as i64, path, &mut resolved)?;
        let resolved_path =
            core::str::from_utf8(&resolved[..resolved_len]).map_err(|_| -22i64)?;
        crate::vfs::root_stat(resolved_path, &mut metadata).map_err(linux_fs_errno)?;
        Err(-22) // EINVAL: existing FAT32 node is not a symbolic link
    }

    /// getdents64: fill `buffer` with linux_dirent64 records starting at
    /// the descriptor's directory cookie (visible entry index). The shared
    /// offset advances only past records actually returned (plus any
    /// unrepresentable entries skipped). EINVAL when the first record
    /// cannot fit; 0 at end of directory.
    pub(crate) fn linux_getdents64_current(
        &mut self,
        fd: u64,
        buffer: &mut [u8],
    ) -> Result<usize, i64> {
        let index = usize::try_from(fd).map_err(|_| -9i64)?;
        let pid = self.current_pid.ok_or(-3i64)?;
        let descriptor = self.linux_descriptor(pid, index).ok_or(-9i64)?;
        if descriptor.kind != LinuxFdKind::Directory {
            return Err(-20); // ENOTDIR
        }
        if !descriptor.readable
            || !Self::validate_linux_descriptor(pid, &descriptor, abi::CapRights::READ)
        {
            return Err(-9);
        }
        let mut entry_index = u32::try_from(descriptor.offset).map_err(|_| -22i64)?;
        let path = descriptor.path()?;
        let mut written = 0usize;
        loop {
            let mut entry = crate::vfs::DirectoryEntry::empty();
            match crate::vfs::root_read_dir(path, entry_index, &mut entry) {
                Ok(true) => {}
                Ok(false) => break, // end of directory
                Err(error) => {
                    if written != 0 {
                        break;
                    }
                    return Err(linux_fs_errno(error));
                }
            }
            let name = entry.name();
            if name.is_empty() || name.contains(&0) || name.contains(&b'/') {
                // Unrepresentable name (e.g. non-ASCII short name): consume
                // the cookie so iteration still makes progress.
                entry_index = entry_index.checked_add(1).ok_or(-22i64)?;
                continue;
            }
            let d_type = match entry.kind {
                crate::vfs::NodeKind::Directory => aera_linux_abi::LINUX_DT_DIR,
                crate::vfs::NodeKind::File => aera_linux_abi::LINUX_DT_REG,
            };
            let cookie = entry_index as i64 + 1;
            match aera_linux_abi::encode_dirent64(
                &mut buffer[written..],
                entry.inode,
                cookie,
                d_type,
                name,
            ) {
                Some(record_len) => {
                    written += record_len;
                    entry_index = entry_index.checked_add(1).ok_or(-22i64)?;
                    if written >= buffer.len() {
                        break;
                    }
                }
                None => {
                    if written == 0 {
                        return Err(-22); // EINVAL: first record cannot fit
                    }
                    break;
                }
            }
        }
        self.linux_set_shared_offset_everywhere(descriptor.object_id, entry_index as u64);
        Ok(written)
    }

    pub(crate) fn linux_read_current(&mut self, fd: u64, buffer: &mut [u8]) -> Result<usize, i64> {
        let index = usize::try_from(fd).map_err(|_| -9i64)?;
        let pid = self.current_pid.ok_or(-3i64)?;
        let descriptor = self.linux_descriptor(pid, index).ok_or(-9i64)?;
        if descriptor.kind == LinuxFdKind::Directory {
            return Err(-21); // EISDIR: use getdents64
        }
        if descriptor.kind == LinuxFdKind::PipeWrite {
            return Err(-9); // EBADF: the write end is not readable
        }
        if descriptor.kind == LinuxFdKind::PipeRead {
            // Pipe read (D67): buffered bytes return at once; an
            // empty pipe is EOF (0) when no write end remains in any
            // process, and EAGAIN otherwise — with O_NONBLOCK as on
            // Linux, and without it as the documented D67 deviation
            // (a dispatcher wait would deadlock; see pipe.rs).
            if !descriptor.readable
                || !Self::validate_linux_descriptor(pid, &descriptor, abi::CapRights::READ)
            {
                return Err(-9);
            }
            if buffer.is_empty() {
                return Ok(0);
            }
            let (_, writers) = self.linux_pipe_end_counts(descriptor.pipe_id);
            return crate::pipe::with_pipe(descriptor.pipe_id, |pipe| {
                let count = pipe.read_into(buffer);
                if count != 0 {
                    Ok(count)
                } else if writers == 0 {
                    Ok(0) // EOF: every write end is closed
                } else {
                    Err(-11) // EAGAIN
                }
            })
            .ok_or(-5)?; // EIO: descriptor references a freed pipe
        }
        if descriptor.kind == LinuxFdKind::Stdio {
            // Console stdin (D66): readable stdio descriptors (fd 0 and
            // its duplicates) read canonical lines from the keyboard
            // queue; writable ones (stdout/stderr) stay EBADF. An empty
            // buffer succeeds without consuming input, as on Linux.
            // WouldBlock is EAGAIN here; the syscall dispatcher turns it
            // into a blocking wait unless O_NONBLOCK is set.
            if !descriptor.readable {
                return Err(-9);
            }
            if buffer.is_empty() {
                return Ok(0);
            }
            return crate::console::with_console_input(|console| {
                while let Some(event) = crate::keyboard::next_event() {
                    echo_console(console.feed_event(event));
                }
                match console.read_into(buffer) {
                    crate::console::ConsoleRead::Bytes(count) => Ok(count),
                    crate::console::ConsoleRead::Eof => Ok(0),
                    crate::console::ConsoleRead::WouldBlock => Err(-11), // EAGAIN
                }
            });
        }
        if !descriptor.readable
            || !Self::validate_linux_descriptor(pid, &descriptor, abi::CapRights::READ)
        {
            return Err(-9);
        }
        let count = crate::vfs::root_read(descriptor.path()?, descriptor.offset, buffer)
            .map_err(linux_fs_errno)?;
        let next = descriptor.offset.checked_add(count as u64).ok_or(-5i64)?;
        self.linux_set_shared_offset_everywhere(descriptor.object_id, next);
        Ok(count)
    }

    pub(crate) fn linux_write_current(&mut self, fd: u64, buffer: &[u8]) -> Result<usize, i64> {
        let index = usize::try_from(fd).map_err(|_| -9i64)?;
        let pid = self.current_pid.ok_or(-3i64)?;
        let descriptor = self.linux_descriptor(pid, index).ok_or(-9i64)?;
        if descriptor.kind == LinuxFdKind::Directory {
            return Err(-21); // EISDIR
        }
        if descriptor.kind == LinuxFdKind::PipeRead {
            return Err(-9); // EBADF: the read end is not writable
        }
        if descriptor.kind == LinuxFdKind::PipeWrite {
            // Pipe write (D67): EPIPE when no read end remains in
            // any process (no SIGPIPE yet — there are no signals).
            // Writes of at most PIPE_BUF are atomic; larger writes
            // are partial when space runs out. A write that cannot
            // land is EAGAIN, with O_NONBLOCK as on Linux and
            // without it as the documented D67 deviation (see
            // pipe.rs). A zero-length write succeeds even with no
            // readers, as on Linux.
            if !descriptor.writable
                || !Self::validate_linux_descriptor(pid, &descriptor, abi::CapRights::WRITE)
            {
                return Err(-9);
            }
            if buffer.is_empty() {
                return Ok(0);
            }
            let (readers, _) = self.linux_pipe_end_counts(descriptor.pipe_id);
            if readers == 0 {
                return Err(-32); // EPIPE
            }
            return crate::pipe::with_pipe(descriptor.pipe_id, |pipe| {
                pipe.write_from(buffer).ok_or(-11) // EAGAIN
            })
            .ok_or(-5)?; // EIO: descriptor references a freed pipe
        }
        if descriptor.kind == LinuxFdKind::Stdio {
            // Writable console descriptors are intercepted by the syscall
            // dispatcher (serial write); reaching here means stdin or a
            // closed/replaced console slot.
            return Err(-9);
        }
        if !descriptor.writable
            || !Self::validate_linux_descriptor(pid, &descriptor, abi::CapRights::WRITE)
        {
            return Err(-9);
        }
        let path = descriptor.path()?;
        // O_APPEND positions at the current EOF before every write; the
        // D58 FAT32 writer allocates clusters and extends the file.
        let offset = if descriptor.append {
            let mut metadata = crate::vfs::Metadata {
                kind: crate::vfs::NodeKind::File,
                size: 0,
                read_only: false,
                inode: 0,
                blocks_512: 0,
            };
            crate::vfs::root_stat(path, &mut metadata).map_err(linux_fs_errno)?;
            metadata.size
        } else {
            descriptor.offset
        };
        let count = crate::vfs::root_write(path, offset, buffer).map_err(linux_fs_errno)?;
        let next = offset.checked_add(count as u64).ok_or(-5i64)?;
        self.linux_set_shared_offset_everywhere(descriptor.object_id, next);
        Ok(count)
    }

    /// True when `fd` is a readable console descriptor without
    /// O_NONBLOCK, so a WouldBlock console read should wait for input
    /// instead of returning EAGAIN (D66).
    pub(crate) fn linux_fd_is_console_read_blocking_current(&mut self, fd: u64) -> bool {
        let Ok(index) = usize::try_from(fd) else {
            return false;
        };
        let Some(pid) = self.current_pid else {
            return false;
        };
        self.linux_descriptor(pid, index)
            .is_some_and(|descriptor| {
                descriptor.kind == LinuxFdKind::Stdio
                    && descriptor.readable
                    && !descriptor.nonblock
            })
    }

    /// True when `fd` is a writable console descriptor whose writes belong
    /// on the serial console (including duplicates of stdout/stderr).
    pub(crate) fn linux_fd_is_console_write_current(&mut self, fd: u64) -> bool {
        let Ok(index) = usize::try_from(fd) else {
            return false;
        };
        let Some(pid) = self.current_pid else {
            return false;
        };
        self.linux_descriptor(pid, index)
            .is_some_and(|descriptor| {
                descriptor.kind == LinuxFdKind::Stdio && descriptor.writable
            })
    }

    pub(crate) fn linux_lseek_current(
        &mut self,
        fd: u64,
        offset: i64,
        whence: u64,
    ) -> Result<u64, i64> {
        let index = usize::try_from(fd).map_err(|_| -9i64)?;
        let pid = self.current_pid.ok_or(-3i64)?;
        let descriptor = self.linux_descriptor(pid, index).ok_or(-9i64)?;
        if matches!(
            descriptor.kind,
            LinuxFdKind::Stdio | LinuxFdKind::PipeRead | LinuxFdKind::PipeWrite
        ) {
            return Err(-29); // ESPIPE: console and pipe descriptors are not seekable
        }
        if !Self::validate_linux_descriptor(pid, &descriptor, descriptor.rights()) {
            return Err(-9);
        }
        let base = match whence {
            aera_linux_abi::LINUX_SEEK_SET => 0i128,
            aera_linux_abi::LINUX_SEEK_CUR => descriptor.offset as i128,
            aera_linux_abi::LINUX_SEEK_END => {
                if descriptor.kind == LinuxFdKind::Directory {
                    // Directory cookies are entry indexes; SEEK_END has no
                    // defined cookie. Rewind with SEEK_SET 0 or position
                    // with a d_off cookie via SEEK_SET.
                    return Err(-22);
                }
                let mut metadata = crate::vfs::Metadata {
                    kind: crate::vfs::NodeKind::File,
                    size: 0,
                    read_only: false,
                    inode: 0,
                    blocks_512: 0,
                };
                crate::vfs::root_stat(descriptor.path()?, &mut metadata)
                    .map_err(linux_fs_errno)?;
                metadata.size as i128
            }
            _ => return Err(-22),
        };
        let target = base + offset as i128;
        if target < 0 || target > i64::MAX as i128 {
            return Err(-22);
        }
        let target = target as u64;
        self.linux_set_shared_offset_everywhere(descriptor.object_id, target);
        Ok(target)
    }

    /// Install a duplicate of `descriptor` at `slot`, granting a fresh
    /// capability for the same open file description. Any descriptor
    /// previously at `slot` is closed (its capability released) only after
    /// the new capability exists, so a grant failure leaves it intact.
    fn linux_dup_into_slot(
        &mut self,
        pid: u64,
        descriptor: LinuxFileDescriptor,
        slot: usize,
        cloexec: bool,
    ) -> Result<u64, i64> {
        let capability = if descriptor.kind == LinuxFdKind::Stdio {
            0
        } else {
            crate::capability::grant_object(
                pid,
                crate::capability::ObjectType::File,
                descriptor.object_id,
                descriptor.rights(),
            )
            .map_err(|_| -24i64)?
        };
        let process = self.get_mut(pid).ok_or(-3i64)?;
        if let Some(previous) = process.linux_fds[slot].take() {
            if previous.kind != LinuxFdKind::Stdio {
                let _ = crate::capability::release(
                    pid,
                    previous.capability,
                    crate::capability::ObjectType::File,
                );
            }
        }
        let mut duplicate = descriptor;
        duplicate.capability = capability;
        duplicate.cloexec = cloexec;
        process.linux_fds[slot] = Some(duplicate);
        Ok(slot as u64)
    }

    fn linux_validated_descriptor(
        &self,
        pid: u64,
        fd: u64,
    ) -> Result<(usize, LinuxFileDescriptor), i64> {
        let index = usize::try_from(fd).map_err(|_| -9i64)?;
        let descriptor = self.linux_descriptor(pid, index).ok_or(-9i64)?;
        if !Self::validate_linux_descriptor(pid, &descriptor, descriptor.rights()) {
            return Err(-9);
        }
        Ok((index, descriptor))
    }

    pub(crate) fn linux_dup_current(&mut self, fd: u64) -> Result<u64, i64> {
        let pid = self.current_pid.ok_or(-3i64)?;
        let (_, descriptor) = self.linux_validated_descriptor(pid, fd)?;
        let slot = self
            .get(pid)
            .and_then(|process| linux_lowest_free_fd(&process.linux_fds, 0))
            .ok_or(-24i64)?;
        self.linux_dup_into_slot(pid, descriptor, slot, false)
    }

    pub(crate) fn linux_dup2_current(&mut self, old_fd: u64, new_fd: u64) -> Result<u64, i64> {
        let pid = self.current_pid.ok_or(-3i64)?;
        let (old_index, descriptor) = self.linux_validated_descriptor(pid, old_fd)?;
        let new_index = usize::try_from(new_fd).map_err(|_| -9i64)?;
        if new_index >= LINUX_FD_CAPACITY {
            return Err(-9); // EBADF: newfd outside the descriptor table
        }
        if new_index == old_index {
            return Ok(new_fd);
        }
        self.linux_dup_into_slot(pid, descriptor, new_index, false)
    }

    pub(crate) fn linux_dup3_current(
        &mut self,
        old_fd: u64,
        new_fd: u64,
        flags: u64,
    ) -> Result<u64, i64> {
        if flags & !aera_linux_abi::LINUX_O_CLOEXEC != 0 {
            return Err(-22);
        }
        let pid = self.current_pid.ok_or(-3i64)?;
        let (old_index, descriptor) = self.linux_validated_descriptor(pid, old_fd)?;
        let new_index = usize::try_from(new_fd).map_err(|_| -9i64)?;
        if new_index >= LINUX_FD_CAPACITY {
            return Err(-9);
        }
        if new_index == old_index {
            return Err(-22); // EINVAL: dup3 requires distinct descriptors
        }
        self.linux_dup_into_slot(
            pid,
            descriptor,
            new_index,
            flags & aera_linux_abi::LINUX_O_CLOEXEC != 0,
        )
    }

    pub(crate) fn linux_fcntl_current(
        &mut self,
        fd: u64,
        command: u64,
        argument: u64,
    ) -> Result<u64, i64> {
        let pid = self.current_pid.ok_or(-3i64)?;
        let (index, descriptor) = self.linux_validated_descriptor(pid, fd)?;
        match command {
            aera_linux_abi::LINUX_F_GETFD => Ok(descriptor.cloexec as u64),
            aera_linux_abi::LINUX_F_SETFD => {
                if argument & !aera_linux_abi::LINUX_FD_CLOEXEC != 0 {
                    return Err(-22);
                }
                let process = self.get_mut(pid).ok_or(-3i64)?;
                if let Some(entry) = process.linux_fds[index].as_mut() {
                    entry.cloexec = argument & aera_linux_abi::LINUX_FD_CLOEXEC != 0;
                }
                Ok(0)
            }
            aera_linux_abi::LINUX_F_GETFL => Ok(descriptor.status_flags()),
            aera_linux_abi::LINUX_F_SETFL => {
                let (append, nonblock) = aera_linux_abi::parse_setfl_flags(argument)
                    .map_err(|errno| -(errno as i64))?;
                // O_APPEND has no meaning on a pipe; accept and drop
                // it rather than reporting it back through F_GETFL.
                let append = append
                    && !matches!(
                        descriptor.kind,
                        LinuxFdKind::PipeRead | LinuxFdKind::PipeWrite
                    );
                self.linux_apply_status_flags_everywhere(
                    descriptor.object_id,
                    append,
                    nonblock,
                );
                Ok(0)
            }
            aera_linux_abi::LINUX_F_DUPFD | aera_linux_abi::LINUX_F_DUPFD_CLOEXEC => {
                let minimum = usize::try_from(argument).map_err(|_| -22i64)?;
                if minimum >= LINUX_FD_CAPACITY {
                    return Err(-22);
                }
                let slot = self
                    .get(pid)
                    .and_then(|process| linux_lowest_free_fd(&process.linux_fds, minimum))
                    .ok_or(-24i64)?;
                self.linux_dup_into_slot(
                    pid,
                    descriptor,
                    slot,
                    command == aera_linux_abi::LINUX_F_DUPFD_CLOEXEC,
                )
            }
            _ => Err(-22), // EINVAL: unsupported fcntl command
        }
    }

    pub(crate) fn linux_fsync_current(&mut self, fd: u64) -> Result<(), i64> {
        let pid = self.current_pid.ok_or(-3i64)?;
        let (_, descriptor) = self.linux_validated_descriptor(pid, fd)?;
        if matches!(
            descriptor.kind,
            LinuxFdKind::Stdio | LinuxFdKind::PipeRead | LinuxFdKind::PipeWrite
        ) {
            return Err(-22); // EINVAL: console and pipe descriptors have no fsync
        }
        crate::vfs::root_flush().map_err(linux_fs_errno)
    }

    pub(crate) fn linux_close_current(&mut self, fd: u64) -> Result<(), i64> {
        let index = usize::try_from(fd).map_err(|_| -9i64)?;
        if index >= LINUX_FD_CAPACITY {
            return Err(-9);
        }
        let pid = self.current_pid.ok_or(-3i64)?;
        let process = self.get_mut(pid).ok_or(-3i64)?;
        let descriptor = process.linux_fds[index].ok_or(-9i64)?;
        if descriptor.kind != LinuxFdKind::Stdio {
            crate::capability::release(
                pid,
                descriptor.capability,
                crate::capability::ObjectType::File,
            )
            .map_err(|_| -9i64)?;
        }
        process.linux_fds[index] = None;
        Ok(())
    }

    /// Linux `pipe2` (D67; legacy `pipe` passes flags 0): create a
    /// bounded in-kernel pipe and install its read/write ends as the
    /// two lowest free descriptors. Both slots are reserved before
    /// anything is allocated, so EMFILE never leaks a pipe; a full
    /// pipe table is ENFILE. Slots whose ends have all closed (by
    /// close, dup2 replacement, execve CLOEXEC, or teardown) are
    /// reclaimed here, since end counts are derived from the
    /// descriptor tables and need no other bookkeeping. On any
    /// failure after allocation the pipe and any granted capability
    /// are released, leaving the descriptor table untouched.
    pub(crate) fn linux_pipe2_current(&mut self, flags: u64) -> Result<(u64, u64), i64> {
        let flags =
            aera_linux_abi::parse_pipe2_flags(flags).map_err(|errno| -(errno as i64))?;
        let pid = self.current_pid.ok_or(-3i64)?;
        let (read_slot, write_slot) = self
            .get(pid)
            .and_then(|process| linux_two_lowest_free_fds(&process.linux_fds))
            .ok_or(-24i64)?; // EMFILE: fewer than two free descriptors
        for id in crate::pipe::live_pipe_ids().into_iter().flatten() {
            if self.linux_pipe_end_counts(id) == (0, 0) {
                crate::pipe::free_pipe(id);
            }
        }
        let pipe_id = crate::pipe::allocate_pipe().ok_or(-23i64)?; // ENFILE
        let (Some(read_object), Some(write_object)) =
            (next_linux_object_id(), next_linux_object_id())
        else {
            crate::pipe::free_pipe(pipe_id);
            return Err(-24); // EMFILE: object-id space exhausted
        };
        let mut read_descriptor =
            linux_pipe_descriptor(LinuxFdKind::PipeRead, pipe_id, read_object, flags);
        let mut write_descriptor =
            linux_pipe_descriptor(LinuxFdKind::PipeWrite, pipe_id, write_object, flags);
        read_descriptor.capability = match crate::capability::grant_object(
            pid,
            crate::capability::ObjectType::File,
            read_object,
            read_descriptor.rights(),
        ) {
            Ok(capability) => capability,
            Err(_) => {
                crate::pipe::free_pipe(pipe_id);
                return Err(-24); // EMFILE: capability table exhausted
            }
        };
        write_descriptor.capability = match crate::capability::grant_object(
            pid,
            crate::capability::ObjectType::File,
            write_object,
            write_descriptor.rights(),
        ) {
            Ok(capability) => capability,
            Err(_) => {
                let _ = crate::capability::release(
                    pid,
                    read_descriptor.capability,
                    crate::capability::ObjectType::File,
                );
                crate::pipe::free_pipe(pipe_id);
                return Err(-24);
            }
        };
        let process = self.get_mut(pid).ok_or(-3i64)?;
        process.linux_fds[read_slot] = Some(read_descriptor);
        process.linux_fds[write_slot] = Some(write_descriptor);
        Ok((read_slot as u64, write_slot as u64))
    }

    /// Linux `getppid` (D68): the recorded fork parent, or 1 for a
    /// process the kernel loader created directly.
    pub(crate) fn linux_getppid_current(&self) -> Result<u64, i64> {
        let pid = self.current_pid.ok_or(-3i64)?; // ESRCH
        let process = self.get(pid).ok_or(-3i64)?;
        Ok(linux_reported_ppid(process.parent_pid))
    }

    /// Snapshot the table for the pure D69 wait/zombie decisions.
    fn linux_child_records(
        &self,
    ) -> [Option<LinuxChildRecord>; MAX_PROCESSES] {
        let mut records = [None; MAX_PROCESSES];
        for (slot, entry) in self.processes.iter().enumerate() {
            if let Some(process) = entry {
                records[slot] = Some(LinuxChildRecord {
                    pid: process.pid,
                    parent_pid: process.parent_pid,
                    state: process.state,
                    exit_status: process.linux_exit_status,
                });
            }
        }
        records
    }

    /// Record the current process's exit status (D69), called by
    /// the `exit`/`exit_group` dispatch (and the native exit path)
    /// before any finalizer redirect or cleanup trampoline, so the
    /// zombie retained at teardown carries it. A finalizer that
    /// exits again with a final code overwrites it, as the last
    /// exit argument is the one Linux reports; a finalizer fault
    /// keeps the originally recorded status (no signal statuses
    /// exist yet).
    pub(crate) fn linux_record_exit_current(
        &mut self,
        exit_code: u64,
    ) -> Result<(), i64> {
        let pid = self.current_pid.ok_or(-3i64)?; // ESRCH
        let process = self.get_mut(pid).ok_or(-3i64)?;
        process.linux_exit_status =
            Some(aera_linux_abi::encode_wait_exit_status(exit_code));
        Ok(())
    }

    /// Linux `wait4` (D69 first slice): reap a zombie child of the
    /// current process. `requested > 0` waits for that child,
    /// `-1` for any child; process-group forms are EINVAL (no
    /// process groups yet). Only `WNOHANG` is a supported option;
    /// anything else is EINVAL. `status_writable`/`rusage_writable`
    /// are the dispatcher's user-pointer validation (true when the
    /// pointer is null or validated): a bad pointer is EFAULT and
    /// the zombie is retained, because validation is consulted
    /// before the slot is freed — but only when a zombie would
    /// actually be reaped, so ECHILD/WNOHANG-0/EAGAIN outcomes are
    /// unaffected by a bad pointer, as on Linux. Returns
    /// `Ok(Some((pid, status)))` on reap (slot freed),
    /// `Ok(None)` for WNOHANG with a live child (return 0), and
    /// ECHILD when no matching child exists. A blocking wait with
    /// only live children is EAGAIN, the D67 documented deviation:
    /// the syscall frame cannot park yet (D70), and waiting in the
    /// dispatcher would starve the child of the BSP. No SIGCHLD
    /// exists yet; parents poll with WNOHANG or retry.
    pub(crate) fn linux_wait4_current(
        &mut self,
        requested: i64,
        options: u64,
        status_writable: bool,
        rusage_writable: bool,
    ) -> Result<Option<(u64, i32)>, i64> {
        let wnohang = aera_linux_abi::parse_wait4_options(options)
            .map_err(|errno| -(errno as i64))?;
        let parent_pid = self.current_pid.ok_or(-3i64)?; // ESRCH
        let records = self.linux_child_records();
        match linux_wait4_decision(
            &records,
            parent_pid,
            requested,
            wnohang,
            status_writable,
            rusage_writable,
        )? {
            LinuxWaitDecision::StillRunning => Ok(None),
            LinuxWaitDecision::Reap { slot, pid, status } => {
                self.clear_slot(slot);
                crate::kprintln!(
                    "[LINUX-ABI] wait4: PID {} reaped zombie child PID {} (status {:#x}).",
                    parent_pid, pid, status
                );
                Ok(Some((pid, status)))
            }
        }
    }

    /// Free one process-table slot and zero its kernel stack
    /// before reuse. The caller has already established the slot
    /// is not executing (reap checks the active stack; a zombie's
    /// stack was released at zombification and its parent runs on
    /// its own).
    fn clear_slot(&mut self, slot: usize) {
        self.processes[slot] = None;
        reset_process_kernel_stack(slot);
    }

    /// Finish an exit teardown (D69), called from the exit cleanup
    /// after `terminate` has destroyed the address space, closed
    /// every descriptor (pipe ends included), and revoked every
    /// capability: free this process's zombie children (it can
    /// never reap them and there is no reparenting yet), then
    /// retain this process as a zombie when a live parent remains
    /// to `wait4` it, or free its slot immediately when it has no
    /// live parent. Returns whether the zombie was retained. The
    /// retained PCB holds only PID, parent PID, and exit status;
    /// its kernel stack is zeroed here, at zombification, not at
    /// reap.
    fn linux_retain_zombie_or_reap(
        &mut self,
        pid: u64,
    ) -> Result<bool, &'static str> {
        let records = self.linux_child_records();
        let zombie_children = linux_zombie_child_slots(&records, pid);
        for (slot, free) in zombie_children.iter().enumerate() {
            if *free {
                if let Some(child) = &self.processes[slot] {
                    crate::kprintln!(
                        "[LINUX-ABI] PID {} exiting: freeing unreaped zombie child PID {} (no reparenting yet).",
                        pid, child.pid
                    );
                }
                self.clear_slot(slot);
            }
        }
        let parent_pid = self
            .get(pid)
            .ok_or("Exiting process disappeared before zombie decision")?
            .parent_pid;
        if linux_retain_as_zombie(&records, pid, parent_pid) {
            let slot = self
                .slot_index(pid)
                .ok_or("Exiting process has no process-table slot")?;
            let process = self
                .get_mut(pid)
                .ok_or("Exiting process disappeared before zombification")?;
            process.state = ProcessState::Zombie;
            reset_process_kernel_stack(slot);
            crate::kprintln!(
                "[LINUX-ABI] PID {} exited; retained as zombie for parent PID {} (status {:?}).",
                pid, parent_pid, process.linux_exit_status
            );
            self.audit_table("zombie-retained")?;
            Ok(true)
        } else {
            self.reap(pid)?;
            Ok(false)
        }
    }

    /// Linux `fork` (D68 first slice): duplicate the current
    /// process. The child gets a deep-copied address space (no
    /// copy-on-write), an exact descriptor-table copy with fresh
    /// capabilities (shared object_id/pipe_id, so file offsets and
    /// pipe ends are shared with the parent), the parent's cwd,
    /// brk, mmap cursor, FS base, FPU image, and lifecycle-exit
    /// state, and resumes at the parent's SYSCALL return address
    /// with RAX 0; the parent returns the child PID. The child is
    /// published Ready in a free process-table slot with its own
    /// kernel stack, so the existing scheduler dispatches it like
    /// any process (mark_running restores its FS base; activation
    /// installs its CR3; the ISR FPU restore reads its PCB image).
    ///
    /// FPU: the syscall entry stub XSAVE/FXSAVEs the live user
    /// extended state into the per-CPU scratch image before
    /// dispatch, so the child copies that live image, not the
    /// parent's stale PCB image from its last context switch.
    ///
    /// requires_scheduler_service is false for the child: that flag
    /// gates the two-process scheduler benchmark acceptance check
    /// at exit (ticks/dispatches/preemptions), and a short-lived
    /// forked child must neither fail that gate nor be counted by
    /// it, exactly like the exempt service processes.
    ///
    /// Errors, with no partial child ever published and nothing
    /// leaked: no current process ESRCH, a full process table or
    /// exhausted PID space EAGAIN (decided before allocating), a
    /// non-user stack pointer EINVAL, capability exhaustion EMFILE
    /// (as in dup/pipe2; already-granted child capabilities are
    /// revoked), and address-space copy failure ENOMEM (granted
    /// capabilities revoked, partial space destroyed inside
    /// duplicate_user_half). clone/vfork stay ENOSYS. Since D69 a
    /// child exit is retained as a zombie (status recorded, slot
    /// held) until this parent reaps it with wait4, so a table
    /// full of unreaped zombies is the same EAGAIN as a table full
    /// of live processes.
    pub(crate) fn linux_fork_current(
        &mut self,
        registers: &LinuxForkRegisters,
        return_rip: u64,
        rflags: u64,
        user_rsp: u64,
    ) -> Result<u64, i64> {
        const USER_LIMIT: u64 = 0x0000_8000_0000_0000;
        if self.audit_table("fork-before").is_err() {
            return Err(-11); // EAGAIN: table invariant failure, allocate nothing
        }
        let parent_pid = self.current_pid.ok_or(-3i64)?; // ESRCH
        if user_rsp == 0 || user_rsp >= USER_LIMIT || return_rip >= USER_LIMIT {
            // The child resumes through IRETQ; a non-canonical or
            // kernel-range RIP/RSP would fault in the kernel return
            // path instead of in the child. Linux would fault the
            // child on first use; rejecting here keeps the failure
            // in the parent's fork return.
            return Err(-22); // EINVAL
        }
        let mut occupied = [false; MAX_PROCESSES];
        for (index, entry) in self.processes.iter().enumerate() {
            occupied[index] = entry.is_some();
        }
        let slot = linux_free_process_slot(&occupied).ok_or(-11i64)?; // EAGAIN: table full
        let child_pid = self.next_pid;
        let next_pid = child_pid.checked_add(1).ok_or(-11i64)?; // EAGAIN: PID space
        // Snapshot every inherited field before allocating anything.
        let (mut child_fds, cwd, brk, mmap_cursor, fs_base, lifecycle_exit) = {
            let parent = self.get(parent_pid).ok_or(-3i64)?;
            (
                linux_inherit_descriptors(&parent.linux_fds),
                parent.linux_cwd,
                parent.linux_brk,
                parent.linux_mmap_cursor,
                parent.linux_fs_base,
                parent.linux_lifecycle_exit,
            )
        };
        // Live FPU image from the syscall-entry scratch save.
        let fpu_state = match crate::cpu::interrupt_fpu_scratch_ptr() {
            Ok(scratch) => unsafe { core::ptr::read(scratch) },
            Err(_) => return Err(-11), // EAGAIN: no live image to copy
        };
        // Fresh authority for the child: the graphics-service grant
        // every created process receives, plus one capability per
        // non-stdio descriptor for the same open file description,
        // exactly as linux_dup_into_slot grants. Any failure revokes
        // everything granted for the unpublished child PID.
        let grant_result = (|| -> Result<(), i64> {
            crate::capability::grant(child_pid, abi::CapRights::GRAPHICS_SUBMIT)
                .map_err(|_| -24i64)?; // EMFILE
            for descriptor in child_fds.iter_mut().flatten() {
                if descriptor.kind != LinuxFdKind::Stdio {
                    descriptor.capability = crate::capability::grant_object(
                        child_pid,
                        crate::capability::ObjectType::File,
                        descriptor.object_id,
                        descriptor.rights(),
                    )
                    .map_err(|_| -24i64)?; // EMFILE
                }
            }
            Ok(())
        })();
        if let Err(errno) = grant_result {
            crate::capability::revoke_owner(child_pid);
            return Err(errno);
        }
        // Deep-copy the address space. The parent CR3 is active and
        // interrupts are disabled (SYSCALL FMASK plus the manager
        // guard); the copy walks the HHDM in the shared kernel half.
        let child_space = {
            let parent = self.get(parent_pid).ok_or(-3i64)?;
            match parent.address_space.duplicate_user_half() {
                Ok(space) => space,
                Err(error) => {
                    crate::kprintln!(
                        "[LINUX-ABI] fork address-space copy failed for PID {}: {}",
                        parent_pid, error
                    );
                    crate::capability::revoke_owner(child_pid);
                    return Err(-12); // ENOMEM
                }
            }
        };
        // Publish the child Ready in its own slot/kernel stack.
        // Scheduler counters start at zero and sleep/IPC wait state
        // is cleared by construction; the parent keeps running.
        reset_process_kernel_stack(slot);
        let mut child = ProcessControlBlock::new(
            child_pid,
            slot,
            child_space,
            return_rip,
            user_rsp,
        );
        child.parent_pid = parent_pid;
        child.context = linux_fork_child_context(registers, return_rip, rflags, user_rsp);
        child.requires_scheduler_service = false;
        child.fpu_state = fpu_state;
        child.linux_mmap_cursor = mmap_cursor;
        child.linux_brk = brk;
        child.linux_fs_base = fs_base;
        child.linux_fds = child_fds;
        child.linux_cwd = cwd;
        child.linux_lifecycle_exit = lifecycle_exit;
        self.processes[slot] = Some(child);
        self.next_pid = next_pid;
        if let Err(error) = self.audit_table("fork-after") {
            crate::kprintln!("[PCB-TRACE] FORK audit failed: {}", error);
        }
        crate::kprintln!(
            "[LINUX-ABI] fork: parent PID {} -> child PID {} (slot {}).",
            parent_pid, child_pid, slot
        );
        Ok(child_pid)
    }

    /// Linux x86-64 anonymous private mmap. File-backed mappings, MAP_FIXED,
    /// shared mappings and PROT_NONE are intentionally not accepted yet.
    pub(crate) fn linux_mmap_current(
        &mut self,
        hint: u64,
        length: u64,
        prot: u64,
        flags: u64,
        fd: u64,
        offset: u64,
    ) -> Result<u64, i64> {
        const PAGE: u64 = 4096;
        const USER_END: u64 = 0x0000_8000_0000_0000;
        const MMAP_END: u64 = 0x2000_0000;
        if length == 0 || prot & !7 != 0 || prot == 0 || (prot & 2 != 0 && prot & 4 != 0) {
            return Err(-22); // EINVAL
        }
        if flags != 0x22 || fd != u64::MAX || offset != 0 {
            return Err(-38); // ENOSYS for unsupported mapping modes
        }
        let rounded = length.checked_add(PAGE - 1).ok_or(-22)? & !(PAGE - 1);
        let pid = self.current_pid.ok_or(-3)?;
        let process = self.get_mut(pid).ok_or(-3)?;
        let mut candidate = if hint >= 0x1000_0000 && hint < MMAP_END && hint & (PAGE - 1) == 0 {
            hint
        } else {
            process.linux_mmap_cursor
        };
        let mut found = None;
        while candidate
            .checked_add(rounded)
            .is_some_and(|end| end <= MMAP_END && end < USER_END)
        {
            let mut free = true;
            let mut page = candidate;
            while page < candidate + rounded {
                if crate::paging::inspect_root(process.address_space.root_physical(), page)
                    .is_some()
                {
                    free = false;
                    break;
                }
                page += PAGE;
            }
            if free {
                found = Some(candidate);
                break;
            }
            candidate = candidate.checked_add(PAGE).ok_or(-12)?;
        }
        let start = found.ok_or(-12)?;
        let page_flags = crate::address_space::UserPageFlags {
            writable: prot & 2 != 0,
            executable: prot & 4 != 0,
        };
        let mut mapped = 0u64;
        while mapped < rounded {
            if process
                .address_space
                .map_zeroed_user_page(start + mapped, page_flags)
                .is_err()
            {
                let mut rollback = 0;
                while rollback < mapped {
                    let _ = process.address_space.release_user_page(start + rollback);
                    rollback += PAGE;
                }
                return Err(-12); // ENOMEM
            }
            mapped += PAGE;
        }
        process.linux_mmap_cursor = start.saturating_add(rounded).saturating_add(PAGE);
        if process.linux_mmap_cursor >= MMAP_END {
            process.linux_mmap_cursor = 0x1000_0000;
        }
        Ok(start)
    }

    /// Linux munmap for ranges previously mapped into the current process.
    pub(crate) fn linux_munmap_current(&mut self, address: u64, length: u64) -> Result<(), i64> {
        const PAGE: u64 = 4096;
        const USER_END: u64 = 0x0000_8000_0000_0000;
        if address < PAGE || address & (PAGE - 1) != 0 || length == 0 {
            return Err(-22);
        }
        let rounded = length.checked_add(PAGE - 1).ok_or(-22)? & !(PAGE - 1);
        let end = address.checked_add(rounded).ok_or(-22)?;
        if end > USER_END {
            return Err(-22);
        }
        let pid = self.current_pid.ok_or(-3)?;
        let process = self.get_mut(pid).ok_or(-3)?;
        if process.linux_lifecycle_exit.overlaps_protected(address, end) {
            crate::kprintln!("[LINUX-ABI] D54 rejected munmap of lifecycle manifest/finalizer text/stack");
            return Err(-22);
        }
        let mut page = address;
        while page < end {
            if crate::paging::inspect_root(process.address_space.root_physical(), page).is_none() {
                return Err(-22);
            }
            page += PAGE;
        }
        page = address;
        while page < end {
            process
                .address_space
                .release_user_page(page)
                .map_err(|_| -12i64)?;
            page += PAGE;
        }
        Ok(())
    }

    /// Apply Linux mprotect to an already mapped range in the current process.
    pub(crate) fn linux_mprotect_current(
        &mut self,
        address: u64,
        length: u64,
        prot: u64,
    ) -> Result<(), i64> {
        const PAGE: u64 = 4096;
        const USER_END: u64 = 0x0000_8000_0000_0000;
        if address < PAGE
            || address & (PAGE - 1) != 0
            || length == 0
            || prot & !7 != 0
            || (prot & 2 != 0 && prot & 4 != 0)
        {
            return Err(-22);
        }
        let rounded = length.checked_add(PAGE - 1).ok_or(-22)? & !(PAGE - 1);
        let end = address.checked_add(rounded).ok_or(-22)?;
        if end > USER_END {
            return Err(-22);
        }
        let pid = self.current_pid.ok_or(-3)?;
        let process = self.get_mut(pid).ok_or(-3)?;
        if process.linux_lifecycle_exit.overlaps_protected(address, end) {
            crate::kprintln!("[LINUX-ABI] D54 rejected mprotect of lifecycle manifest/finalizer text/stack");
            return Err(-22);
        }
        let mut page = address;
        while page < end {
            if crate::paging::inspect_root(process.address_space.root_physical(), page).is_none() {
                return Err(-12);
            }
            page += PAGE;
        }
        page = address;
        while page < end {
            process
                .address_space
                .protect_user_page(page, prot)
                .map_err(|_| -22i64)?;
            page += PAGE;
        }
        Ok(())
    }

    pub(crate) fn linux_set_fs_base_current(&mut self, base: u64) -> Result<(), i64> {
        const USER_END: u64 = 0x0000_8000_0000_0000;
        if base >= USER_END {
            return Err(-22);
        }
        let pid = self.current_pid.ok_or(-3)?;
        let process = self.get_mut(pid).ok_or(-3)?;
        process.linux_fs_base = base;
        write_fs_base_msr(base);
        Ok(())
    }

    pub(crate) fn linux_get_fs_base_current(&self) -> Result<u64, i64> {
        let pid = self.current_pid.ok_or(-3)?;
        self.get(pid).map(|process| process.linux_fs_base).ok_or(-3)
    }

    /// Linux brk query/update. The heap occupies a dedicated non-overlapping
    /// range; failed growth leaves the previous break unchanged.
    pub(crate) fn linux_brk_current(&mut self, requested: u64) -> u64 {
        const PAGE: u64 = 4096;
        const HEAP_BASE: u64 = 0x3000_0000;
        const HEAP_LIMIT: u64 = 0x4000_0000;
        let Some(pid) = self.current_pid else {
            return 0;
        };
        let Some(process) = self.get_mut(pid) else {
            return 0;
        };
        let old = process.linux_brk;
        if requested == 0 {
            return old;
        }
        if requested < HEAP_BASE || requested >= HEAP_LIMIT {
            return old;
        }
        let old_end = old.saturating_add(PAGE - 1) & !(PAGE - 1);
        let new_end = requested.saturating_add(PAGE - 1) & !(PAGE - 1);
        if new_end > old_end {
            let mut page = old_end;
            while page < new_end {
                if process
                    .address_space
                    .map_zeroed_user_page(
                        page,
                        crate::address_space::UserPageFlags {
                            writable: true,
                            executable: false,
                        },
                    )
                    .is_err()
                {
                    let mut rollback = old_end;
                    while rollback < page {
                        let _ = process.address_space.release_user_page(rollback);
                        rollback += PAGE;
                    }
                    return old;
                }
                page += PAGE;
            }
        } else if new_end < old_end {
            let mut page = new_end;
            while page < old_end {
                if process.address_space.release_user_page(page).is_err() {
                    return old;
                }
                page += PAGE;
            }
        }
        process.linux_brk = requested;
        requested
    }

    // Publish the selected process identity while the scheduler's caller has
    // local interrupts disabled. The caller then installs this process's RSP0
    // and CR3 before returning to the selected frame.
    pub fn mark_running(&mut self, pid: u64) -> Result<(), &'static str> {
        if let Err(error) = self.audit_table("mark-running-before") {
            self.dump_table_raw("mark-running-rejected");
            return Err(error);
        }
        // PID zero is the kernel/idle execution owner and must never appear in
        // the user-process table. Preserve a bounded table snapshot before
        // returning so an invariant violation can be traced from serial logs.
        if pid == 0 {
            crate::kprintln!(
                "[SCHED-DIAG] Rejected PID zero: current_pid={:?}, next_pid={}, occupied={}",
                self.current_pid,
                self.next_pid,
                self.count()
            );
            for (slot, entry) in self.processes.iter().enumerate() {
                if let Some(process) = entry.as_ref() {
                    crate::kprintln!(
                        "[SCHED-DIAG] PCB slot={} pid={} raw_state={} entry={:#018x} rsp={:#018x} pcb={:#018x}",
                        slot,
                        process.pid,
                        Self::raw_state(process),
                        process.context.rip,
                        process.context.rsp,
                        process as *const ProcessControlBlock as u64
                    );
                }
            }
            return Err("Process ID zero is reserved for the kernel context");
        }

        let process = self.get(pid).ok_or("Process does not exist")?;

        if process.state != ProcessState::Ready {
            return Err("Only a Ready process can be scheduled");
        }

        if let Some(previous_pid) = self.current_pid {
            if previous_pid != pid {
                if let Some(previous) = self.get_mut(previous_pid) {
                    if previous.state == ProcessState::Running {
                        previous.state = ProcessState::Ready;
                    }
                }
            }
        }

        let selected = self.get_mut(pid).unwrap();
        selected.state = ProcessState::Running;
        selected.scheduler_dispatches = selected.scheduler_dispatches.saturating_add(1);
        let fs_base = selected.linux_fs_base;
        self.current_pid = Some(pid);
        write_fs_base_msr(fs_base);
        crate::cpu::set_current_process_id(pid)?;
        self.audit_table("mark-running-after")?;
        Ok(())
    }

    // Call only after execution has left this process's kernel stack.
    pub fn detach_current(&mut self, pid: u64) -> Result<(), &'static str> {
        if self.current_pid != Some(pid) {
            return Err("Process is not the current process");
        }

        self.current_pid = None;
        write_fs_base_msr(0);
        crate::cpu::set_current_kernel_thread_id(0)?;
        Ok(())
    }

    fn wake_ipc_waiter(&mut self, pid: u64, object_id: u64) -> Result<bool, &'static str> {
        let Some(process) = self.get_mut(pid) else {
            return Ok(false);
        };
        if process.state != ProcessState::Blocked
            || !process.ipc_wait_armed
            || process.ipc_wait_object != object_id
        {
            return Ok(false);
        }
        process.ipc_wait_armed = false;
        process.ipc_wait_object = 0;
        process.state = ProcessState::Ready;
        Ok(true)
    }

    pub fn terminate(&mut self, pid: u64) -> Result<(), &'static str> {
        self.audit_table("terminate-before")?;
        if self.current_pid == Some(pid) {
            return Err("Switch away from the process before termination");
        }

        let process = self.get_mut(pid).ok_or("Process does not exist")?;

        if matches!(
            process.state,
            ProcessState::Terminated | ProcessState::Zombie
        ) {
            return Err("Process is already terminated");
        }

        process.destroy_address_space()
    }

    pub fn reap(&mut self, pid: u64) -> Result<(), &'static str> {
        self.audit_table("reap-before")?;
        if self.current_pid == Some(pid) {
            return Err("Cannot reap the current process");
        }

        let Some(slot) = self.processes.iter().position(|entry| {
            entry.as_ref().is_some_and(|process| {
                process.pid == pid && process.state == ProcessState::Terminated
            })
        }) else {
            return Err("No terminated process with this PID");
        };

        let target_stack_top = self.processes[slot].as_ref().unwrap().kernel_stack_top();
        if crate::gdt::ring0_stack_top() == target_stack_top {
            return Err("Cannot reap a process while its kernel stack is active");
        }
        crate::kprintln!(
            "[PCB-TRACE] REAP begin slot={} pid={} pcb={:#018x} count={}",
            slot,
            pid,
            self.processes[slot].as_ref().unwrap() as *const ProcessControlBlock as u64,
            self.count()
        );
        // Reaping runs on PROCESS_EXIT_STACK, after the exiting stack is no
        // longer active. clear_slot zeroes its independent storage before
        // this slot can be reused by a new process.
        self.clear_slot(slot);
        crate::kprintln!(
            "[PCB-TRACE] REAP cleared slot={} pid={} count={}",
            slot,
            pid,
            self.count()
        );
        self.audit_table("reap-after")?;
        Ok(())
    }

    pub fn count(&self) -> usize {
        self.processes
            .iter()
            .filter(|entry| entry.is_some())
            .count()
    }

    pub fn current_pid(&self) -> Option<u64> {
        self.current_pid
    }

    fn slot_index(&self, pid: u64) -> Option<usize> {
        self.processes
            .iter()
            .position(|entry| entry.as_ref().is_some_and(|process| process.pid == pid))
    }

    pub fn first_ready(&self) -> Option<u64> {
        for (slot, entry) in self.processes.iter().enumerate() {
            let Some(process) = entry.as_ref() else {
                continue;
            };
            let raw_state = Self::raw_state(process);
            if process.pid == 0 || raw_state > ProcessState::Zombie as u8 {
                crate::kprintln!(
                    "[PCB-TRACE] SELECT-FAULT path=first-ready slot={} pid={} raw_state={} pcb={:#018x}",
                    slot, process.pid, raw_state, process as *const ProcessControlBlock as u64
                );
                return Some(0);
            }
            if raw_state == ProcessState::Ready as u8 {
                return Some(process.pid);
            }
        }
        None
    }

    pub fn next_ready_after(&self, current_pid: u64) -> Option<u64> {
        let current_slot = self.slot_index(current_pid)?;
        self.next_ready_after_slot(current_slot)
    }

    pub fn has_armed_sleepers(&self) -> bool {
        self.processes
            .iter()
            .enumerate()
            .filter_map(|(slot, entry)| {
                let process = entry.as_ref()?;
                let raw_state = Self::raw_state(process);
                if process.pid == 0 || raw_state > ProcessState::Zombie as u8 {
                    crate::kprintln!(
                        "[PCB-TRACE] SELECT-FAULT path=has-sleepers slot={} pid={} raw_state={}",
                        slot,
                        process.pid,
                        raw_state
                    );
                    return None;
                }
                Some(raw_state == ProcessState::Blocked as u8 && process.sleep_armed)
            })
            .any(|armed| armed)
    }

    pub fn next_ready_after_slot(&self, current_slot: usize) -> Option<u64> {
        if current_slot >= MAX_PROCESSES {
            return None;
        }

        for offset in 1..MAX_PROCESSES {
            let slot = (current_slot + offset) % MAX_PROCESSES;

            if let Some(process) = self.processes[slot].as_ref() {
                let raw_state = Self::raw_state(process);
                if process.pid == 0 || raw_state > ProcessState::Zombie as u8 {
                    crate::kprintln!(
                        "[PCB-TRACE] SELECT-FAULT path=next-ready slot={} pid={} raw_state={} pcb={:#018x}",
                        slot, process.pid, raw_state, process as *const ProcessControlBlock as u64
                    );
                    return Some(0);
                }
                if raw_state == ProcessState::Ready as u8 {
                    return Some(process.pid);
                }
            }
        }

        None
    }

    /// Move expired timer-blocked processes back to Ready. This is bounded by
    /// MAX_PROCESSES and performs no allocation or device I/O.
    fn wake_expired(&mut self, now: u64) -> usize {
        let mut awakened = 0usize;
        for slot in self.processes.iter_mut() {
            let Some(process) = slot.as_mut() else {
                continue;
            };
            if process.state == ProcessState::Blocked
                && process.sleep_armed
                && now.wrapping_sub(process.sleep_deadline) < (1u64 << 63)
            {
                process.sleep_armed = false;
                process.sleep_deadline = 0;
                process.state = ProcessState::Ready;
                awakened += 1;
            }
        }
        awakened
    }
}

/// Charge one delivered timer tick to the currently running Ring-3 process.
/// This executes from IRQ0 with IF clear and uses only the fixed process table.
pub(crate) fn account_timer_tick() -> Result<(), &'static str> {
    with_process_manager(|manager| -> Result<(), &'static str> {
        let pid = manager
            .current_pid()
            .ok_or("Timer tick has no current process")?;
        if crate::cpu::current_process_id() != pid || crate::cpu::current_kernel_thread_id() != 0 {
            return Err("CPU-local execution owner disagrees with Ring-3 timer target");
        }
        let process = manager
            .get_mut(pid)
            .ok_or("Timer tick process disappeared")?;
        if process.state != ProcessState::Running {
            return Err("Timer tick process is not Running");
        }
        process.scheduler_ticks = process.scheduler_ticks.saturating_add(1);
        Ok(())
    })?
}

/// Wake any process whose absolute PIT-tick deadline has elapsed. Called from
/// IRQ0 with IF clear; the fixed process table makes this bounded and safe for
/// the current single-core scheduler model.
pub(crate) fn wake_sleepers(now: u64) -> Result<usize, &'static str> {
    let awakened = with_process_manager(|manager| manager.wake_expired(now))?;
    if awakened != 0 {
        SLEEP_WAKEUPS.fetch_add(awakened, Ordering::AcqRel);
    }
    crate::ipc::drain_pending_wakeups().map_err(|_| "Pending IPC close wakeup drain failed")?;
    Ok(awakened)
}

/// Wake a Ring-3 process parked in blocking IPC receive. Endpoint identity
/// prevents a stale send/close notification from waking a process that has
/// since waited on a different endpoint.
pub(crate) fn wake_ipc_waiter(pid: u64, object_id: u64) -> Result<bool, &'static str> {
    let awakened = with_process_manager(|manager| manager.wake_ipc_waiter(pid, object_id))??;
    if awakened {
        IPC_WAIT_WAKEUPS.fetch_add(1, Ordering::AcqRel);
    }
    Ok(awakened)
}

pub(crate) fn ipc_wait_summary() -> (usize, usize) {
    (
        IPC_WAIT_CALLS.load(Ordering::Acquire),
        IPC_WAIT_WAKEUPS.load(Ordering::Acquire),
    )
}

pub(crate) fn sleep_summary() -> (usize, usize) {
    (
        SLEEP_CALLS.load(Ordering::Acquire),
        SLEEP_WAKEUPS.load(Ordering::Acquire),
    )
}

/// Save the assembly-captured extended-state image into the currently running PCB.
pub(crate) fn save_current_fpu_state(
    source: *const crate::fpu::FpuState,
) -> Result<(), &'static str> {
    if source.is_null() {
        return Err("FPU save source is null");
    }
    with_process_manager(|manager| {
        let pid = manager
            .current_pid()
            .ok_or("FPU save has no current process")?;
        if crate::cpu::current_process_id() != pid || crate::cpu::current_kernel_thread_id() != 0 {
            return Err("CPU-local execution owner disagrees with Ring-3 FPU save target");
        }
        let process = manager.get_mut(pid).ok_or("FPU save process disappeared")?;
        unsafe {
            core::ptr::copy_nonoverlapping(source, core::ptr::addr_of_mut!(process.fpu_state), 1);
        }
        Ok(())
    })?
}

/// Resolve a returned Ring-3 interrupt frame to its owning permanent PCB.
/// PCB slots and their inline stacks are stationary for the process lifetime.
pub(crate) fn fpu_state_ptr_for_frame(
    frame: *mut ExceptionFrame,
) -> Result<*const crate::fpu::FpuState, &'static str> {
    let address = frame as u64;
    with_process_manager(|manager| {
        for slot in manager.processes.iter() {
            let Some(process) = slot.as_ref() else {
                continue;
            };
            if process.owns_kernel_stack_address(address) {
                return Ok(core::ptr::addr_of!(process.fpu_state));
            }
        }
        Err("Ring-3 return frame is not owned by a process kernel stack")
    })?
}

/// IA32_FS_BASE is process state for the Linux x86-64 personality. GS remains
/// reserved for AERA's per-CPU entry machinery and is never user-controlled.
#[inline]
fn write_fs_base_msr(value: u64) {
    unsafe {
        core::arch::asm!(
            "wrmsr",
            in("ecx") 0xC000_0100u32,
            in("eax") value as u32,
            in("edx") (value >> 32) as u32,
            options(nostack, preserves_flags)
        );
    }
}

/// Return the PID of the process currently executing at CPL3.
pub(crate) fn current_pid() -> Result<u64, &'static str> {
    let cpu_pid = crate::cpu::current_process_id();
    with_process_manager(|manager| {
        let manager_pid = manager
            .current_pid()
            .ok_or("No process is currently running")?;
        if cpu_pid != manager_pid {
            return Err("CPU-local process identity disagrees with the process manager");
        }
        Ok(manager_pid)
    })?
}

// Convert the hardware/ISR frame into the process's persistent context.
fn save_context(process: &mut ProcessControlBlock, frame: &ExceptionFrame) {
    process.context = CpuContext {
        r15: frame.r15,
        r14: frame.r14,
        r13: frame.r13,
        r12: frame.r12,
        r11: frame.r11,
        r10: frame.r10,
        r9: frame.r9,
        r8: frame.r8,
        rdi: frame.rdi,
        rsi: frame.rsi,
        rbp: frame.rbp,
        rbx: frame.rbx,
        rdx: frame.rdx,
        rcx: frame.rcx,
        rax: frame.rax,
        rip: frame.rip,
        cs: frame.cs,
        rflags: frame.rflags,
        rsp: frame.rsp,
        ss: frame.ss,
    };
}

// Construct the exact frame consumed by isr_common's register pops and IRETQ.
fn build_interrupt_frame(process: &mut ProcessControlBlock) -> *mut ExceptionFrame {
    let context = process.context;
    let frame_address = process.kernel_stack_top() - core::mem::size_of::<ExceptionFrame>() as u64;
    let frame = frame_address as *mut ExceptionFrame;

    unsafe {
        frame.write(ExceptionFrame {
            r15: context.r15,
            r14: context.r14,
            r13: context.r13,
            r12: context.r12,
            r11: context.r11,
            r10: context.r10,
            r9: context.r9,
            r8: context.r8,
            rdi: context.rdi,
            rsi: context.rsi,
            rbp: context.rbp,
            rdx: context.rdx,
            rcx: context.rcx,
            rbx: context.rbx,
            rax: context.rax,
            vector: 0x80,
            error_code: 0,
            rip: context.rip,
            cs: context.cs,
            rflags: context.rflags,
            rsp: context.rsp,
            ss: context.ss,
        });
    }

    frame
}

// Permanent storage: PCBs and their inline kernel stacks never move.
static mut PROCESS_MANAGER: ProcessManager = ProcessManager::new();

/// Access the permanent process manager with interrupts disabled.
///
/// Recursive access is rejected. This is a single-core guard, not an SMP lock.
static PROCESS_MANAGER_BORROWED: AtomicBool = AtomicBool::new(false);

pub fn with_process_manager<R>(
    callback: impl FnOnce(&mut ProcessManager) -> R,
) -> Result<R, &'static str> {
    let interrupt_flags: u64;

    unsafe {
        asm!(
            "pushfq",
            "pop {}",
            "cli",
            out(reg) interrupt_flags,
        );
    }

    if PROCESS_MANAGER_BORROWED
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        if interrupt_flags & (1 << 9) != 0 {
            unsafe {
                asm!("sti", options(nomem, nostack));
            }
        }
        return Err("Process manager is already borrowed");
    }

    let result = unsafe { callback(&mut *core::ptr::addr_of_mut!(PROCESS_MANAGER)) };

    PROCESS_MANAGER_BORROWED.store(false, Ordering::Release);

    if interrupt_flags & (1 << 9) != 0 {
        unsafe {
            asm!("sti", options(nomem, nostack));
        }
    }

    Ok(result)
}

/// Mark a process as a service workload that is not part of the two-process
/// scheduler benchmark acceptance gate. The flag is set while the manager is
/// exclusively borrowed, before the process is dispatched.
pub fn exempt_scheduler_service(pid: u64) -> Result<(), &'static str> {
    with_process_manager(|manager| {
        let process = manager
            .get_mut(pid)
            .ok_or("Cannot set scheduler role for an unknown process")?;
        process.requires_scheduler_service = false;
        Ok(())
    })?
}

/// Validate the permanent process manager and all reserved PCB stack slots.
///
/// Call after NXE is enabled and kernel memory protections are installed.
/// The supplied root must be the permanent kernel PML4 physical address.
pub fn validate_kernel_storage(kernel_root: u64) -> Result<usize, &'static str> {
    const PAGE_SIZE: u64 = 4096;

    if KERNEL_STACK_SIZE % 16 != 0 {
        return Err("Kernel stack size is not 16-byte aligned");
    }

    let start = core::ptr::addr_of!(PROCESS_MANAGER) as u64;
    let size = core::mem::size_of::<ProcessManager>() as u64;

    if start == 0 || size == 0 {
        return Err("Invalid process manager storage range");
    }

    let end = start
        .checked_add(size)
        .ok_or("Process manager storage range overflow")?;

    let mut page = start & !(PAGE_SIZE - 1);
    let page_end = end
        .checked_add(PAGE_SIZE - 1)
        .ok_or("Process manager page range overflow")?
        & !(PAGE_SIZE - 1);

    let mut checked = 0usize;

    while page < page_end {
        let mapping = crate::paging::inspect_root(kernel_root, page)
            .ok_or("Process manager contains an unmapped page")?;

        if !mapping.writable {
            return Err("Process manager storage is not writable");
        }

        if mapping.user {
            return Err("Process manager storage is user-accessible");
        }

        if mapping.executable {
            return Err("Process manager storage is executable");
        }

        checked += 1;
        page = page
            .checked_add(PAGE_SIZE)
            .ok_or("Process manager page iteration overflow")?;
    }

    Ok(checked)
}

// First-process lifecycle test. This prepares a process but does not execute it.
const PROCESS_TEST_ENTRY: u64 = 0x0040_0000;
const PROCESS_TEST_STACK_PAGE: u64 = 0x0080_1000;
const PROCESS_TEST_STACK_TOP: u64 = 0x0080_2000;

fn discard_test_space(mut space: AddressSpace, original_error: &'static str) -> &'static str {
    match space.destroy() {
        Ok(()) => original_error,
        Err(cleanup_error) => cleanup_error,
    }
}

fn create_lifecycle_test_space() -> Result<AddressSpace, &'static str> {
    let mut space = AddressSpace::create_kernel()?;

    if let Err(error) = space.map_zeroed_user_page(
        PROCESS_TEST_ENTRY,
        UserPageFlags {
            writable: false,
            executable: true,
        },
    ) {
        return Err(discard_test_space(space, error));
    }

    if let Err(error) = space.map_zeroed_user_page(
        PROCESS_TEST_STACK_PAGE,
        UserPageFlags {
            writable: true,
            executable: false,
        },
    ) {
        return Err(discard_test_space(space, error));
    }

    Ok(space)
}

fn insert_lifecycle_test_process(space: AddressSpace) -> Result<u64, (AddressSpace, &'static str)> {
    let mut pending_space = Some(space);

    let operation = with_process_manager(|manager| {
        let candidate = pending_space
            .take()
            .expect("Lifecycle test address-space ownership violated");

        match manager.create(candidate, PROCESS_TEST_ENTRY, PROCESS_TEST_STACK_TOP) {
            Ok(pid) => Ok(pid),
            Err((returned_space, error)) => {
                pending_space = Some(returned_space);
                Err(error)
            }
        }
    });

    match operation {
        Ok(Ok(pid)) => Ok(pid),
        Ok(Err(error)) | Err(error) => Err((
            pending_space
                .take()
                .expect("Lifecycle test lost address-space ownership"),
            error,
        )),
    }
}

fn create_lifecycle_test_process() -> Result<u64, &'static str> {
    let space = create_lifecycle_test_space()?;

    match insert_lifecycle_test_process(space) {
        Ok(pid) => Ok(pid),
        Err((space, error)) => Err(discard_test_space(space, error)),
    }
}

fn test_process_table_capacity_and_reuse() -> Result<(), &'static str> {
    let baseline = with_process_manager(|manager| manager.count())?;

    if baseline != 0 {
        return Err("Process table was not empty before capacity test");
    }

    // Track every successfully created PID, including unexpected successes.
    let mut tracked_pids = [0u64; MAX_PROCESSES + 2];
    let mut tracked_count = 0usize;

    let test_result = (|| -> Result<(), &'static str> {
        let mut pids = [0u64; MAX_PROCESSES];
        let mut slots = [0usize; MAX_PROCESSES];

        for index in 0..MAX_PROCESSES {
            let pid = create_lifecycle_test_process()?;

            tracked_pids[tracked_count] = pid;
            tracked_count += 1;
            pids[index] = pid;

            if index > 0 && pid != pids[index - 1] + 1 {
                return Err("Process PIDs were not monotonically increasing");
            }

            slots[index] = with_process_manager(|manager| {
                if manager.count() != index + 1 {
                    return Err("Process table count incorrect while filling");
                }

                manager
                    .slot_index(pid)
                    .ok_or("Created process has no table slot")
            })??;
        }

        // A ninth simultaneous process must be rejected.
        let ninth_space = create_lifecycle_test_space()?;

        match insert_lifecycle_test_process(ninth_space) {
            Err((mut space, "Process table is full")) => {
                space.destroy()?;
            }
            Err((space, error)) => {
                return Err(discard_test_space(space, error));
            }
            Ok(pid) => {
                tracked_pids[tracked_count] = pid;
                tracked_count += 1;
                return Err("Process table accepted a ninth simultaneous process");
            }
        }

        let state_test = with_process_manager(|manager| {
            manager
                .get_mut(pids[1])
                .ok_or("Process disappeared during Blocked-state test")?
                .state = ProcessState::Blocked;

            let blocked_result = manager.mark_running(pids[1]);

            manager
                .get_mut(pids[1])
                .ok_or("Process disappeared while restoring Ready state")?
                .state = ProcessState::Ready;

            if blocked_result.is_ok() {
                return Err("Blocked process was incorrectly scheduled");
            }

            manager.terminate(pids[0])?;

            if manager.mark_running(pids[0]).is_ok() {
                return Err("Terminated process was incorrectly scheduled");
            }

            if manager.terminate(pids[0]).is_ok() {
                return Err("Repeated process termination was accepted");
            }

            manager.reap(pids[0])?;

            if manager.reap(pids[0]).is_ok() {
                return Err("Repeated process reaping was accepted");
            }

            if manager.count() != MAX_PROCESSES - 1 {
                return Err("Process count incorrect after first reaping");
            }

            Ok(())
        });

        state_test??;

        let replacement_pid = create_lifecycle_test_process()?;
        tracked_pids[tracked_count] = replacement_pid;
        tracked_count += 1;

        let replacement_check = with_process_manager(|manager| {
            if replacement_pid != pids[MAX_PROCESSES - 1] + 1 {
                return Err("Failed creation consumed a PID or PID was reused");
            }

            if manager.slot_index(replacement_pid) != Some(slots[0]) {
                return Err("Reaped PCB slot was not reused");
            }

            if manager.count() != MAX_PROCESSES {
                return Err("Process table count incorrect after slot reuse");
            }

            Ok(())
        });

        replacement_check??;
        Ok(())
    })();

    // Always attempt cleanup, even when an earlier assertion fails.
    let cleanup = with_process_manager(|manager| {
        let mut first_error = None;

        for pid in tracked_pids.iter().take(tracked_count).copied() {
            let Some(state) = manager.get(pid).map(|process| process.state) else {
                continue;
            };

            if state != ProcessState::Terminated {
                if let Err(error) = manager.terminate(pid) {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                    continue;
                }
            }

            if let Err(error) = manager.reap(pid) {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }

        if let Some(error) = first_error {
            return Err(error);
        }

        if manager.count() != baseline {
            return Err("Process table count not restored after stress test");
        }

        Ok(())
    });

    let cleanup_result = match cleanup {
        Ok(result) => result,
        Err(error) => Err(error),
    };

    match (test_result, cleanup_result) {
        (Err(test_error), Err(cleanup_error)) => {
            crate::kprintln!(
                "[PROCESS] FATAL: Stress-test cleanup also failed: {}",
                cleanup_error
            );
            Err(test_error)
        }
        (Err(test_error), Ok(())) => Err(test_error),
        (Ok(()), Err(cleanup_error)) => Err(cleanup_error),
        (Ok(()), Ok(())) => {
            crate::kprintln!(
                "[PROCESS] PASS: All {} PCB slots filled and ninth process rejected.",
                MAX_PROCESSES
            );
            crate::kprintln!(
                "[PROCESS] PASS: Blocked/terminated scheduling and repeated cleanup rejected."
            );
            crate::kprintln!("[PROCESS] PASS: PCB slot 0 reused with a new PID.");
            crate::kprintln!(
                "[PROCESS] PASS: All stress-test address spaces destroyed and PCBs reaped."
            );
            Ok(())
        }
    }
}

pub fn test_lifecycle() -> Result<(), &'static str> {
    // Address-space destruction and process-manager access require IF=0.
    unsafe {
        asm!("cli", options(nomem, nostack));
    }

    let baseline = with_process_manager(|manager| manager.count())?;

    let mut space = AddressSpace::create_kernel()?;

    if let Err(error) = space.map_zeroed_user_page(
        PROCESS_TEST_ENTRY,
        UserPageFlags {
            writable: false,
            executable: true,
        },
    ) {
        return Err(discard_test_space(space, error));
    }

    if let Err(error) = space.map_zeroed_user_page(
        PROCESS_TEST_STACK_PAGE,
        UserPageFlags {
            writable: true,
            executable: false,
        },
    ) {
        return Err(discard_test_space(space, error));
    }

    let root = space.root_physical();

    let code_mapping = match crate::paging::inspect_root(root, PROCESS_TEST_ENTRY) {
        Some(mapping) => mapping,
        None => {
            return Err(discard_test_space(
                space,
                "Process entry page is not mapped",
            ));
        }
    };

    if !code_mapping.user || code_mapping.writable || !code_mapping.executable {
        return Err(discard_test_space(
            space,
            "Process entry permissions are incorrect",
        ));
    }

    let stack_mapping = match crate::paging::inspect_root(root, PROCESS_TEST_STACK_PAGE) {
        Some(mapping) => mapping,
        None => {
            return Err(discard_test_space(
                space,
                "Process user stack is not mapped",
            ));
        }
    };

    if !stack_mapping.user || !stack_mapping.writable || stack_mapping.executable {
        return Err(discard_test_space(
            space,
            "Process user stack permissions are incorrect",
        ));
    }

    // Keep ownership recoverable if manager access is rejected.
    let mut pending_space = Some(space);

    let creation = with_process_manager(|manager| {
        let candidate = pending_space
            .take()
            .ok_or("Process address space was already consumed")?;

        match manager.create(candidate, PROCESS_TEST_ENTRY, PROCESS_TEST_STACK_TOP) {
            Ok(pid) => Ok(pid),
            Err((returned_space, error)) => {
                pending_space = Some(returned_space);
                Err(error)
            }
        }
    });

    let pid = match creation {
        Ok(Ok(pid)) => pid,
        Ok(Err(error)) | Err(error) => {
            if let Some(space) = pending_space.take() {
                return Err(discard_test_space(space, error));
            }
            return Err(error);
        }
    };

    // Verify the PCB, initial user context, private root and kernel stack.
    let verification = with_process_manager(|manager| {
        let process = manager
            .get(pid)
            .ok_or("New process is missing from the process table")?;

        let stack_top = process.kernel_stack_top();

        if process.pid != pid
            || process.state != ProcessState::Ready
            || process.context.rip != PROCESS_TEST_ENTRY
            || process.context.rsp != PROCESS_TEST_STACK_TOP
            || process.context.cs != USER_CODE_SELECTOR
            || process.context.ss != USER_DATA_SELECTOR
            || process.context.rflags != INITIAL_RFLAGS
            || process.address_space_root() != root
            || root == crate::address_space::kernel_root()?
            || stack_top == 0
            || stack_top & 0xF != 0
            || !process.owns_kernel_stack_address(stack_top - 1)
            || process.owns_kernel_stack_address(stack_top)
            || manager.count() != baseline + 1
        {
            return Err("New process PCB or resource validation failed");
        }

        Ok(())
    });

    let verification_error = match verification {
        Ok(Ok(())) => None,
        Ok(Err(error)) | Err(error) => Some(error),
    };

    if let Some(error) = verification_error {
        let cleanup = with_process_manager(|manager| {
            if manager.get(pid).is_some() {
                manager.terminate(pid)?;
                manager.reap(pid)?;
            }
            Ok(())
        });

        match cleanup {
            Ok(Ok(())) => {}
            Ok(Err(cleanup_error)) | Err(cleanup_error) => {
                return Err(cleanup_error);
            }
        }

        return Err(error);
    }

    // Termination destroys the inactive address space; reaping releases the PCB.
    let lifecycle = with_process_manager(|manager| {
        manager.terminate(pid)?;

        let process = manager
            .get(pid)
            .ok_or("Terminated process disappeared before reaping")?;

        if process.state != ProcessState::Terminated {
            return Err("Process did not enter the terminated state");
        }

        manager.reap(pid)?;

        if manager.get(pid).is_some() {
            return Err("Reaped process remains in the process table");
        }

        if manager.count() != baseline {
            return Err("Process table count was not restored");
        }

        Ok(())
    });

    lifecycle??;

    test_process_table_capacity_and_reuse()?;

    Ok(())
}

/// Save the yielding process and select the next Ready process.
/// Called from int 0x80 with interrupts disabled and the current address
/// space active. Returns the frame that the ISR must restore.
pub(crate) fn schedule_yield(
    frame: &mut ExceptionFrame,
) -> Result<*mut ExceptionFrame, &'static str> {
    let current_frame = frame as *mut ExceptionFrame;
    frame.rax = 0;
    crate::timer::reset_quantum();

    with_process_manager(|manager| -> Result<*mut ExceptionFrame, &'static str> {
        let current_pid = manager
            .current_pid()
            .ok_or("Yield requested without a current process")?;

        let next_pid = manager.next_ready_after(current_pid);

        {
            let current = manager
                .get_mut(current_pid)
                .ok_or("Current process is missing")?;

            if current.state != ProcessState::Running {
                return Err("Current process is not Running");
            }

            if !current.owns_kernel_stack_address(current_frame as u64) {
                return Err("Yield frame is outside the current kernel stack");
            }

            // With no other runnable process, Yield is a successful no-op.
            let Some(_) = next_pid else {
                crate::kprintln!(
                    "[SCHED] PID {} yielded with no other Ready process; continuing.",
                    current_pid
                );
                return Ok(current_frame);
            };

            save_context(current, frame);
            current.address_space.deactivate()?;
            current.state = ProcessState::Ready;
        }

        manager.detach_current(current_pid)?;

        let next_pid = next_pid.ok_or("Scheduler lost its selected process")?;
        manager.mark_running(next_pid)?;

        let next_stack_top = manager
            .get(next_pid)
            .ok_or("Selected process disappeared")?
            .kernel_stack_top();

        unsafe {
            crate::gdt::set_ring0_stack_top(next_stack_top)?;
        }
        crate::cpu::validate_execution_context(next_pid, 0, next_stack_top)?;

        let next_frame = {
            let next = manager
                .get_mut(next_pid)
                .ok_or("Selected process disappeared before activation")?;

            next.address_space.activate()?;
            build_interrupt_frame(next)
        };

        Ok(next_frame)
    })?
}

/// Park the current Ring-3 receiver and retry its `RecvIpcWait` instruction
/// after a matching endpoint notification. The ABI wrapper emits `int 0x80`
/// (two bytes); rewinding RIP causes the syscall to revalidate the destination
/// and dequeue only after the message is actually present.
pub(crate) fn schedule_ipc_wait(
    frame: &mut ExceptionFrame,
    object_id: u64,
) -> Result<*mut ExceptionFrame, &'static str> {
    if frame.cs & 0x03 != 3 || object_id == 0 || frame.rip < 2 {
        return Err("Blocking IPC receive has an invalid user frame or endpoint");
    }
    let current_frame = frame as *mut ExceptionFrame;
    frame.rip -= 2;
    frame.rax = abi::Syscall::RecvIpcWait as u64;
    crate::timer::reset_quantum();

    let (next_frame, entered_idle) = with_process_manager(
        |manager| -> Result<(*mut ExceptionFrame, bool), &'static str> {
            let current_pid = manager
                .current_pid()
                .ok_or("Blocking IPC receive has no current process")?;
            let next_pid = manager.next_ready_after(current_pid);
            {
                let current = manager
                    .get_mut(current_pid)
                    .ok_or("Blocking IPC receiver disappeared")?;
                if current.state != ProcessState::Running
                    || !current.owns_kernel_stack_address(current_frame as u64)
                {
                    return Err("Blocking IPC receive frame/process state is invalid");
                }
                save_context(current, frame);
                current.ipc_wait_object = object_id;
                current.ipc_wait_armed = true;
                current.state = ProcessState::Blocked;
                current.address_space.deactivate()?;
            }
            manager.detach_current(current_pid)?;
            if let Some(next_pid) = next_pid {
                manager.mark_running(next_pid)?;
                let next_stack_top = manager
                    .get(next_pid)
                    .ok_or("IPC wait peer disappeared")?
                    .kernel_stack_top();
                unsafe {
                    crate::gdt::set_ring0_stack_top(next_stack_top)?;
                }
                crate::cpu::validate_execution_context(next_pid, 0, next_stack_top)?;
                let next_frame = {
                    let next = manager
                        .get_mut(next_pid)
                        .ok_or("IPC wait peer disappeared before activation")?;
                    next.address_space.activate()?;
                    build_interrupt_frame(next)
                };
                Ok((next_frame, false))
            } else {
                unsafe {
                    crate::gdt::set_ring0_stack_top(idle_stack_top())?;
                }
                crate::cpu::validate_execution_context(0, 0, idle_stack_top())?;
                Ok((build_idle_frame(), true))
            }
        },
    )??;

    IPC_WAIT_CALLS.fetch_add(1, Ordering::AcqRel);
    if entered_idle {
        crate::cpu::record_idle_entry();
    }
    Ok(next_frame)
}

pub(crate) enum SleepScheduleError {
    Fatal(&'static str),
}

/// Block the current Ring-3 process until an absolute PIT-tick deadline.
/// If no peer is Ready, switch to the dedicated kernel idle context. IRQ0
/// wakes the process and switches directly from idle to its saved Ring-3 frame.
pub(crate) fn schedule_sleep(
    frame: &mut ExceptionFrame,
    sleep_ticks: u64,
) -> Result<*mut ExceptionFrame, SleepScheduleError> {
    if frame.cs & 0x03 != 3 {
        return Err(SleepScheduleError::Fatal(
            "Sleep syscall did not originate at CPL3",
        ));
    }
    if sleep_ticks == 0 || sleep_ticks > MAX_SLEEP_TICKS {
        return Err(SleepScheduleError::Fatal(
            "Sleep duration is outside supported bounds",
        ));
    }

    let current_frame = frame as *mut ExceptionFrame;
    let deadline = crate::timer::ticks().wrapping_add(sleep_ticks);
    frame.rax = 0;

    let result = with_process_manager(
        |manager| -> Result<(*mut ExceptionFrame, bool), SleepScheduleError> {
            let current_pid = manager.current_pid().ok_or(SleepScheduleError::Fatal(
                "Sleep requested without a current process",
            ))?;
            let next_pid = manager.next_ready_after(current_pid);

            {
                let current = manager
                    .get_mut(current_pid)
                    .ok_or(SleepScheduleError::Fatal("Sleeping process disappeared"))?;
                if current.state != ProcessState::Running {
                    return Err(SleepScheduleError::Fatal(
                        "Only a Running process may sleep",
                    ));
                }
                if !current.owns_kernel_stack_address(current_frame as u64) {
                    return Err(SleepScheduleError::Fatal(
                        "Sleep frame is outside the current kernel stack",
                    ));
                }
                save_context(current, frame);
                current.sleep_deadline = deadline;
                current.sleep_armed = true;
                current.state = ProcessState::Blocked;
                current
                    .address_space
                    .deactivate()
                    .map_err(SleepScheduleError::Fatal)?;
            }

            manager
                .detach_current(current_pid)
                .map_err(SleepScheduleError::Fatal)?;

            if let Some(next_pid) = next_pid {
                manager
                    .mark_running(next_pid)
                    .map_err(SleepScheduleError::Fatal)?;
                let next_stack_top = manager
                    .get(next_pid)
                    .ok_or(SleepScheduleError::Fatal("Selected wake-peer disappeared"))?
                    .kernel_stack_top();
                unsafe {
                    crate::gdt::set_ring0_stack_top(next_stack_top)
                        .map_err(SleepScheduleError::Fatal)?;
                }
                crate::cpu::validate_execution_context(next_pid, 0, next_stack_top)
                    .map_err(SleepScheduleError::Fatal)?;
                let next_frame = {
                    let next = manager.get_mut(next_pid).ok_or(SleepScheduleError::Fatal(
                        "Selected wake-peer disappeared before activation",
                    ))?;
                    next.address_space
                        .activate()
                        .map_err(SleepScheduleError::Fatal)?;
                    build_interrupt_frame(next)
                };
                Ok((next_frame, false))
            } else {
                // No runnable peer: install the permanent idle stack before
                // returning a same-CPL kernel frame from the syscall interrupt.
                unsafe {
                    crate::gdt::set_ring0_stack_top(idle_stack_top())
                        .map_err(SleepScheduleError::Fatal)?;
                }
                crate::cpu::validate_execution_context(0, 0, idle_stack_top())
                    .map_err(SleepScheduleError::Fatal)?;
                Ok((build_idle_frame(), true))
            }
        },
    );

    match result {
        Ok(Ok((next_frame, entered_idle))) => {
            crate::timer::reset_quantum();
            SLEEP_CALLS.fetch_add(1, Ordering::AcqRel);
            if entered_idle {
                crate::cpu::record_idle_entry();
            }
            Ok(next_frame)
        }
        Ok(Err(error)) => Err(error),
        Err(error) => Err(SleepScheduleError::Fatal(error)),
    }
}

/// Called for a hardware IRQ received while executing the kernel idle loop.
/// If a timer has made a process Ready, activate its address space and return
/// its saved Ring-3 frame; otherwise resume the interrupted idle instruction.
pub(crate) fn schedule_from_idle(
    frame: &mut ExceptionFrame,
) -> Result<*mut ExceptionFrame, &'static str> {
    if frame.cs & 0x03 != 0 {
        return Err("Idle dispatch received a non-kernel interrupt frame");
    }
    let idle_frame = frame as *mut ExceptionFrame;
    // with_process_manager returns Result<R, _>, and this callback itself
    // returns Result<*mut ExceptionFrame, _>; propagate both error layers.
    let selected = with_process_manager(|manager| -> Result<*mut ExceptionFrame, &'static str> {
        if manager.current_pid().is_some() {
            return Ok(idle_frame);
        }
        let Some(next_pid) = manager.first_ready() else {
            return Ok(idle_frame);
        };
        manager.mark_running(next_pid)?;
        let next_stack_top = manager
            .get(next_pid)
            .ok_or("Idle-selected process disappeared")?
            .kernel_stack_top();
        unsafe {
            crate::gdt::set_ring0_stack_top(next_stack_top)?;
        }
        crate::cpu::validate_execution_context(next_pid, 0, next_stack_top)?;
        let next_frame = {
            let next = manager
                .get_mut(next_pid)
                .ok_or("Idle-selected process disappeared before activation")?;
            next.address_space.activate()?;
            build_interrupt_frame(next)
        };
        Ok(next_frame)
    })??;

    if selected != idle_frame {
        crate::timer::reset_quantum();
    } else {
        // The interrupt did not make a process runnable. Re-publish the idle
        // state before returning to the STI;HLT loop; the next interrupt entry
        // will atomically consume it and account the wakeup.
        crate::cpu::mark_idle_sleeping();
    }
    let (entries, wakeups) = crate::cpu::idle_accounting();
    if D51_FINAL_IDLE_ARMED.load(Ordering::Acquire)
        && entries > D51_IDLE_ENTRY_BASELINE.load(Ordering::Acquire)
        && wakeups > D51_IDLE_WAKEUP_BASELINE.load(Ordering::Acquire)
        && !D51_FINAL_IDLE_IRQ_REPORTED.swap(true, Ordering::AcqRel)
    {
        crate::kprintln!("[SCHED-D51] PASS: final BSP idle context received a hardware IRQ and resumed safely.");
    }
    // Idle may already have been entered and awakened by earlier blocking
    // paths (for example SleepTicks/IPC wait). Do not require this to be the
    // first global wakeup: accept once the permanent idle entry has occurred
    // and at least one real IRQ has returned from HLT.
    if entries > 0 && wakeups > 0 && !IDLE_ACCEPTANCE_REPORTED.swap(true, Ordering::AcqRel) {
        crate::kprintln!(
            "[SCHED] Idle sleep entries: {}, IRQ wakeups: {}",
            entries,
            wakeups
        );
        crate::kprintln!(
            "[SCHED] PASS: Permanent no-runnable-process idle context and IRQ wakeup verified."
        );
    }
    Ok(selected)
}

pub(crate) fn idle_sleep_summary() -> (usize, usize) {
    let (entries, wakeups) = crate::cpu::idle_accounting();
    (entries as usize, wakeups as usize)
}

/// Timer-driven Ring-3 preemption. Unlike schedule_yield, this path must
/// preserve the interrupted RAX value exactly: the frame is a hardware
/// interrupt frame, not a syscall return frame. The ISR restores whichever
/// complete frame this function returns.
pub(crate) fn schedule_preempt(
    frame: &mut ExceptionFrame,
) -> Result<*mut ExceptionFrame, &'static str> {
    let current_frame = frame as *mut ExceptionFrame;

    if frame.cs & 0x03 != 3 {
        return Err("Timer preemption requested for a non-Ring-3 frame");
    }

    with_process_manager(|manager| -> Result<*mut ExceptionFrame, &'static str> {
        let current_pid = manager
            .current_pid()
            .ok_or("Timer interrupt arrived without a current process")?;
        let Some(next_pid) = manager.next_ready_after(current_pid) else {
            return Ok(current_frame);
        };

        {
            let current = manager
                .get_mut(current_pid)
                .ok_or("Current process is missing during timer preemption")?;
            if current.state != ProcessState::Running {
                return Err("Timer-preempted process is not Running");
            }
            if !current.owns_kernel_stack_address(current_frame as u64) {
                return Err("Timer interrupt frame is outside the current kernel stack");
            }
            current.timer_preemptions = current.timer_preemptions.saturating_add(1);

            // Save all GPRs and the complete user IRET state, including RAX
            // and IF. The address-space switch happens only after validation.
            save_context(current, frame);
            current.address_space.deactivate()?;
            current.state = ProcessState::Ready;
        }

        manager.detach_current(current_pid)?;
        manager.mark_running(next_pid)?;

        let next_stack_top = manager
            .get(next_pid)
            .ok_or("Selected process disappeared during timer preemption")?
            .kernel_stack_top();

        unsafe {
            crate::gdt::set_ring0_stack_top(next_stack_top)?;
        }
        crate::cpu::validate_execution_context(next_pid, 0, next_stack_top)?;

        let next_frame = {
            let next = manager
                .get_mut(next_pid)
                .ok_or("Selected process disappeared before CR3 activation")?;
            next.address_space.activate()?;
            build_interrupt_frame(next)
        };

        Ok(next_frame)
    })?
}

/// Check whether an interrupt frame belongs to the current process's
/// permanent kernel stack.
pub(crate) fn current_kernel_stack_bounds() -> Option<(u64, u64, u64)> {
    with_process_manager(|manager| {
        let pid = manager.current_pid()?;
        let process = manager.get(pid)?;
        Some((pid, process.kernel_stack_base(), process.kernel_stack_top()))
    })
    .ok()
    .flatten()
}

pub(crate) fn is_current_kernel_stack_address(address: u64) -> bool {
    with_process_manager(|manager| {
        manager
            .current_pid()
            .and_then(|pid| manager.get(pid))
            .is_some_and(|process| process.owns_kernel_stack_address(address))
    })
    .unwrap_or(false)
}

// Dedicated kernel-owned stack for process-exit cleanup.
// It is separate from every PCB and therefore survives reaping.
static mut PROCESS_EXIT_STACK: KernelStack = KernelStack::new();
// D23-G: the idle stack is owned by the GS-selected CpuLocal record. It is
// permanent and private to that logical CPU, so an IRQ can leave idle without
// borrowing an exiting or sleeping process stack.
fn idle_stack_top() -> u64 {
    crate::cpu::current().idle_stack_top()
}

fn build_idle_frame() -> *mut ExceptionFrame {
    let top = idle_stack_top();
    let frame = (top - core::mem::size_of::<ExceptionFrame>() as u64) as *mut ExceptionFrame;
    let idle_entry = aera_idle_loop as *const () as u64;
    unsafe {
        frame.write(ExceptionFrame {
            r15: 0,
            r14: 0,
            r13: 0,
            r12: 0,
            r11: 0,
            r10: 0,
            r9: 0,
            r8: 0,
            rdi: 0,
            rsi: 0,
            rbp: 0,
            rdx: 0,
            rcx: 0,
            rbx: 0,
            rax: 0,
            vector: 0x20,
            error_code: 0,
            rip: idle_entry,
            cs: 0x08,
            rflags: 0x02,
            // Same-CPL IRETQ does not pop RSP/SS.
            rsp: top - 16,
            ss: 0x10,
        });
    }
    frame
}

global_asm!(
    ".section .text",
    ".global aera_process_exit_trampoline",
    "aera_process_exit_trampoline:",
    "cli",
    "mov rsp, rdi",
    "and rsp, -16",
    "call aera_process_exit_cleanup",
    "ud2",
    // Dedicated kernel idle context. IF is enabled only around HLT; the
    // interrupt gate clears IF on entry and the loop disables it again before
    // repeating. The IRQ dispatcher may return a Ring-3 process frame instead.
    ".global aera_idle_loop",
    "aera_idle_loop:",
    "sti",
    "hlt",
    "cli",
    "jmp aera_idle_loop",
    // Restore a complete ISR frame using the current CPU-local FPU selector.
    // The restore offset is shared with idt.rs through the CpuLocal assembly ABI.
    ".global aera_resume_frame",
    "aera_resume_frame:",
    "mov r8, qword ptr gs:[{restore_offset}]",
    "mov rax, qword ptr [rip + AERA_XSAVE_ENABLED]",
    "test rax, rax",
    "jz 1f",
    "mov eax, dword ptr [rip + AERA_XSAVE_MASK]",
    "mov edx, dword ptr [rip + AERA_XSAVE_MASK + 4]",
    "xrstor64 [r8]",
    "jmp 2f",
    "1:",
    "fxrstor64 [r8]",
    "2:",
    "mov rsp, rdi",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop r11",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rdi",
    "pop rsi",
    "pop rbp",
    "pop rdx",
    "pop rcx",
    "pop rbx",
    "pop rax",
    "add rsp, 16",
    "iretq",
    restore_offset = const crate::cpu::CPU_LOCAL_FPU_RESTORE_OFFSET,
);

extern "C" {
    fn aera_process_exit_trampoline() -> !;
    fn aera_idle_loop() -> !;
    fn aera_resume_frame(frame: *mut ExceptionFrame) -> !;
}

/// Return the cleanup stack and trampoline addresses for a managed process.
pub(crate) fn exit_target() -> Result<(u64, u64), &'static str> {
    let has_current = with_process_manager(|manager| manager.current_pid().is_some())?;

    if !has_current {
        return Err("Exit requested without a current process");
    }

    let stack_top = core::ptr::addr_of!(PROCESS_EXIT_STACK) as u64 + KERNEL_STACK_SIZE as u64;

    let trampoline = aera_process_exit_trampoline as *const () as u64;

    Ok((stack_top, trampoline))
}

/// Claim the process-exit finalizer trampoline once. The state is set before
/// returning to Ring 3, so nested/duplicate exit syscalls cannot replay it.
pub(crate) fn claim_linux_lifecycle_exit(
) -> Result<Option<(u64, u64)>, &'static str> {
    with_process_manager(|manager| manager.claim_linux_lifecycle_exit_current())?
}

/// Record the current process's exit status for D69 zombie
/// retention; see `linux_record_exit_current`.
pub(crate) fn record_linux_exit(exit_code: u64) -> Result<(), i64> {
    with_process_manager(|manager| manager.linux_record_exit_current(exit_code))
        .map_err(|_| -3i64)?
}

/// True only while a dynamic image is executing its one-shot Ring-3 finalizer.
pub(crate) fn linux_lifecycle_finalizer_active() -> bool {
    with_process_manager(|manager| {
        manager.current_pid.and_then(|pid| manager.get(pid))
            .is_some_and(|process| process.linux_lifecycle_exit.started)
    }).unwrap_or(false)
}

/// Activate a managed process and enter it at CPL3.
pub(crate) fn run(pid: u64) -> ! {
    unsafe {
        asm!("cli", options(nomem, nostack));
    }

    let resource_baseline = match crate::thelevel_resources::active_count() {
        Ok(count) => count,
        Err(error) => {
            crate::kprintln!(
                "[THELEVEL] FATAL: Cannot capture Ring-3 resource baseline: {}",
                error
            );
            loop {
                unsafe {
                    asm!("cli; hlt", options(nomem, nostack));
                }
            }
        }
    };
    RING3_RESOURCE_BASELINE.store(resource_baseline, Ordering::SeqCst);
    crate::kprintln!(
        "[THELEVEL] Ring-3 resource baseline: {} active kernel/system resource(s).",
        resource_baseline
    );

    let boot_stack_top = crate::gdt::ring0_stack_top();

    let setup = with_process_manager(
        |manager| -> Result<(*mut ExceptionFrame, u64), &'static str> {
            manager.mark_running(pid)?;

            let (stack_top, entry) = {
                let process = manager
                    .get(pid)
                    .ok_or("Process disappeared before launch")?;

                (process.kernel_stack_top(), process.context.rip)
            };

            if let Err(error) = unsafe { crate::gdt::set_ring0_stack_top(stack_top) } {
                if let Some(process) = manager.get_mut(pid) {
                    process.state = ProcessState::Ready;
                }
                manager.detach_current(pid)?;
                return Err(error);
            }
            crate::cpu::validate_execution_context(pid, 0, stack_top)?;

            let activation = manager
                .get_mut(pid)
                .ok_or("Process disappeared during launch")?
                .address_space
                .activate();

            if let Err(error) = activation {
                unsafe {
                    crate::gdt::set_ring0_stack_top(boot_stack_top)?;
                }

                if let Some(process) = manager.get_mut(pid) {
                    process.state = ProcessState::Ready;
                }

                manager.detach_current(pid)?;
                return Err(error);
            }

            let frame = {
                let process = manager
                    .get_mut(pid)
                    .ok_or("Process disappeared while building its frame")?;
                build_interrupt_frame(process)
            };

            Ok((frame, entry))
        },
    );

    let (frame, entry) = match setup {
        Ok(Ok(value)) => value,
        Ok(Err(error)) | Err(error) => {
            crate::kprintln!("[PROCESS] Launch failed: {}", error);
            loop {
                unsafe {
                    asm!("cli; hlt", options(nomem, nostack));
                }
            }
        }
    };

    crate::kprintln!("[PROCESS] Entering PID {} at {:#018x}", pid, entry);
    if let Err(error) = crate::fpu::select_restore_for_frame(frame) {
        crate::kprintln!(
            "[FPU] FATAL: initial process state selection failed: {}",
            error
        );
        loop {
            unsafe {
                asm!("cli; hlt", options(nomem, nostack));
            }
        }
    }

    unsafe {
        aera_resume_frame(frame);
    }
}

/// Runs on PROCESS_EXIT_STACK, never on the exiting process's stack.
#[no_mangle]
pub extern "C" fn aera_process_exit_cleanup() -> ! {
    unsafe {
        asm!("cli", options(nomem, nostack));
    }
    let exit_rsp: u64;
    let exit_rbp: u64;
    unsafe {
        asm!("mov {}, rsp", out(reg) exit_rsp, options(nomem, nostack, preserves_flags));
        asm!("mov {}, rbp", out(reg) exit_rbp, options(nomem, nostack, preserves_flags));
    }
    let exiting_pid = with_process_manager(|manager| manager.current_pid()).unwrap_or(None);
    crate::kprintln!(
        "[SCHED-D51-TRACE] exit trampoline: pid={:?} rsp={:#018x} rbp={:#018x} stack_top={:#018x}",
        exiting_pid,
        exit_rsp,
        exit_rbp,
        core::ptr::addr_of!(PROCESS_EXIT_STACK) as u64 + KERNEL_STACK_SIZE as u64
    );

    let result = with_process_manager(
        |manager| -> Result<(u64, Option<*mut ExceptionFrame>, bool), &'static str> {
            let pid = manager
                .current_pid()
                .ok_or("No current process during exit")?;

            // Capture the slot before reaping so round-robin order survives
            // removal of the exiting PCB.
            let current_slot = manager
                .slot_index(pid)
                .ok_or("Exiting process has no process-table slot")?;

            // Preserve per-process scheduler evidence before the PCB is reaped.
            if let Some(process) = manager.get(pid) {
                crate::kprintln!(
                    "[SCHED] PID {} accounting: ticks={}, dispatches={}, timer_preemptions={}",
                    pid,
                    process.scheduler_ticks,
                    process.scheduler_dispatches,
                    process.timer_preemptions
                );
                if process.requires_scheduler_service {
                    if process.scheduler_ticks == 0
                        || process.scheduler_dispatches < 2
                        || process.timer_preemptions == 0
                    {
                        return Err("Process did not receive timer-driven scheduler service");
                    }
                    SCHEDULER_SERVICE_PROCESSES.fetch_add(1, Ordering::AcqRel);
                } else {
                    crate::kprintln!(
                        "[SCHED] PID {} is a short-lived service process; scheduler benchmark acceptance is not required.",
                        pid
                    );
                }
            }

            // The trampoline is already executing on this permanent stack.
            // Keep TSS.RSP0 valid before the exiting PCB can be reaped.
            let exit_stack_top =
                core::ptr::addr_of!(PROCESS_EXIT_STACK) as u64 + KERNEL_STACK_SIZE as u64;

            manager
                .get_mut(pid)
                .ok_or("Exiting process disappeared")?
                .address_space
                .deactivate()?;

            unsafe {
                crate::gdt::set_ring0_stack_top(exit_stack_top)?;
            }

            manager.detach_current(pid)?;
            manager.terminate(pid)?;
            // D69: teardown above already released the address
            // space, descriptors (pipe ends included), and
            // capabilities. Retain the PCB as a zombie when a live
            // parent remains to wait4 it; free the slot (and any
            // zombie children of the exiting process) otherwise.
            let retained_zombie = manager.linux_retain_zombie_or_reap(pid)?;

            let Some(next_pid) = manager.next_ready_after_slot(current_slot) else {
                if manager.has_armed_sleepers() {
                    // The exiting process was the last runnable task, but one
                    // or more timed sleepers remain. Idle until IRQ0 wakes one.
                    unsafe {
                        crate::gdt::set_ring0_stack_top(idle_stack_top())?;
                    }
                    crate::cpu::validate_execution_context(0, 0, idle_stack_top())?;
                    crate::cpu::record_idle_entry();
                    return Ok((pid, Some(build_idle_frame()), retained_zombie));
                }
                return Ok((pid, None, retained_zombie));
            };

            manager.mark_running(next_pid)?;
            crate::timer::reset_quantum();

            let next_stack_top = manager
                .get(next_pid)
                .ok_or("Next process disappeared")?
                .kernel_stack_top();

            unsafe {
                crate::gdt::set_ring0_stack_top(next_stack_top)?;
            }
            crate::cpu::validate_execution_context(next_pid, 0, next_stack_top)?;

            let next_frame = {
                let next = manager
                    .get_mut(next_pid)
                    .ok_or("Next process disappeared before activation")?;

                next.address_space.activate()?;
                build_interrupt_frame(next)
            };

            Ok((pid, Some(next_frame), retained_zombie))
        },
    );

    match result {
        Ok(Ok((pid, Some(next_frame), retained_zombie))) => {
            crate::usermode::on_process_reaped(pid);
            let (next_pid, next_kernel_stack) = with_process_manager(|manager| {
                let next_pid = manager.current_pid();
                let stack_top = next_pid
                    .and_then(|next_pid| manager.get(next_pid))
                    .map(|process| process.kernel_stack_top())
                    .unwrap_or(0);
                (next_pid, stack_top)
            })
            .unwrap_or((None, 0));
            let next = unsafe { &*next_frame };
            crate::kprintln!(
                "[SCHED-D51-TRACE] process exit handoff: reaped_pid={} next_pid={:?} frame={:#018x} user_rip={:#018x} cs={:#x} user_rsp={:#018x} rflags={:#x} kernel_stack_top={:#018x}",
                pid,
                next_pid,
                next_frame as u64,
                next.rip,
                next.cs,
                next.rsp,
                next.rflags,
                next_kernel_stack
            );
            if retained_zombie {
                crate::kprintln!(
                    "[PROCESS] PID {} exited and is retained as a zombie for wait4; scheduling next runnable context.",
                    pid
                );
            } else {
                crate::kprintln!(
                    "[PROCESS] PID {} exited and was reaped; scheduling next runnable context.",
                    pid
                );
            }

            if let Err(error) = crate::fpu::select_restore_for_frame(next_frame) {
                crate::kprintln!(
                    "[FPU] FATAL: next process state selection failed: {}",
                    error
                );
                loop {
                    unsafe {
                        asm!("cli; hlt", options(nomem, nostack));
                    }
                }
            }
            unsafe {
                aera_resume_frame(next_frame);
            }
        }
        Ok(Ok((pid, None, retained_zombie))) => {
            crate::usermode::on_process_reaped(pid);
            let summary = crate::syscall::test_summary();
            let graphics_summary = crate::syscall::graphics_summary();
            let ipc_summary = crate::syscall::ipc_summary();
            let input_ipc_summary = crate::syscall::input_ipc_summary();
            let remaining_resources =
                crate::thelevel_resources::active_count().unwrap_or(usize::MAX);
            let resource_baseline = RING3_RESOURCE_BASELINE.load(Ordering::SeqCst);
            let process_resources_remaining = remaining_resources.checked_sub(resource_baseline);
            let (remaining_processes, current_process, has_ready_process) =
                with_process_manager(|manager| {
                    (manager.count(), manager.current_pid(), manager.first_ready().is_some())
                })
                .unwrap_or((usize::MAX, Some(u64::MAX), true));
            let input_lifecycle = crate::usermode::input_lifecycle_summary();
            let input_lifecycle_drained = input_lifecycle == (0, 0, 1, true);
            let process_table_drained =
                remaining_processes == 0 && current_process.is_none() && !has_ready_process;

            if retained_zombie {
                crate::kprintln!(
                    "[PROCESS] PID {} address space destroyed; PCB retained as a zombie for wait4.",
                    pid
                );
            } else {
                crate::kprintln!(
                    "[PROCESS] PASS: PID {} address space destroyed and PCB reaped.",
                    pid
                );
            }
            crate::kprintln!(
                "[SCHED-D51] Drain snapshot: process_slots={}, current_pid={:?}, ready_process={}, broker_pid={}, registered_clients={}, broker_restarts={}, shutdown_requested={}",
                remaining_processes,
                current_process,
                has_ready_process,
                input_lifecycle.0,
                input_lifecycle.1,
                input_lifecycle.2,
                input_lifecycle.3
            );
            if process_table_drained && input_lifecycle_drained {
                crate::kprintln!("[INPUT-LIFECYCLE] D51 PASS: broker and both clients exited and were reaped; all input subscriptions and broker generations are retired.");
                crate::kprintln!("[SCHED-D51] PASS: process table empty, no current or Ready process, input services drained; BSP may enter permanent idle.");
            } else {
                crate::kprintln!("[SCHED-D51] FAIL: final workload did not drain (process_table_drained={}, input_lifecycle_drained={}).", process_table_drained, input_lifecycle_drained);
            }

            crate::kprintln!(
                "[THELEVEL] Ring-3 results: alloc={}, release={}, stale-reject={}, process_remaining={}, global_active={}, baseline={}",
                summary.5,
                summary.6,
                summary.7,
                process_resources_remaining.unwrap_or(usize::MAX),
                remaining_resources,
                resource_baseline
            );

            crate::kprintln!(
                "[COPPERLIST] Ring-3 results: sync={}, submit={}, rejected={}",
                graphics_summary.0,
                graphics_summary.1,
                graphics_summary.2
            );
            crate::kprintln!(
                "[INPUT-IPC] Ring-3 delivery totals: delivered={}, dropped={}",
                input_ipc_summary.0,
                input_ipc_summary.1
            );
            let timer_ticks = crate::timer::ticks();
            let timer_preemptions = crate::timer::preemptions();
            let timer_preemption_failures = crate::timer::preemption_failures();
            let (sleep_calls, sleep_wakeups) = sleep_summary();
            let (ipc_wait_calls, ipc_wait_wakeups) = ipc_wait_summary();
            let (idle_entries, idle_wakeups) = idle_sleep_summary();
            crate::kprintln!(
                "[SCHED] Timed sleep calls: {}, deadline wakeups: {}",
                sleep_calls,
                sleep_wakeups
            );
            crate::kprintln!(
                "[SCHED] Idle sleep entries: {}, IRQ wakeups: {}",
                idle_entries,
                idle_wakeups
            );
            crate::kprintln!(
                "[IPC-WAIT] Blocking receive parks: {}, endpoint wakeups: {}",
                ipc_wait_calls,
                ipc_wait_wakeups
            );
            let ipc_wait_ok = ipc_wait_calls >= 1 && ipc_wait_wakeups >= 1;
            if ipc_wait_ok {
                crate::kprintln!("[IPC-WAIT] PASS: Ring-3 receiver parked on an empty endpoint, timer sender woke it, and syscall retry delivered the validated message.");
            } else {
                crate::kprintln!(
                    "[IPC-WAIT] FAIL: Blocking receive park/wakeup counts are insufficient."
                );
            }
            crate::kprintln!("[TIMER] Delivered PIT ticks: {}", timer_ticks);
            crate::kprintln!(
                "[SCHED] Timer-driven process switches: {}",
                timer_preemptions
            );
            crate::kprintln!(
                "[SCHED] Timer preemption failures: {}",
                timer_preemption_failures
            );
            let (cpu_ticks, quantum_elapsed, cpu_preemptions, cpu_preemption_failures) =
                crate::cpu::scheduler_accounting();
            crate::kprintln!(
                "[CPU] Scheduler accounting: logical_id={}, ticks={}, quantum_progress={}/{}, preemptions={}, failures={}",
                crate::cpu::current().logical_id().unwrap_or(u32::MAX),
                cpu_ticks,
                quantum_elapsed,
                crate::timer::quantum_ticks(),
                cpu_preemptions,
                cpu_preemption_failures
            );
            let serviced_processes = SCHEDULER_SERVICE_PROCESSES.load(Ordering::Acquire);
            crate::kprintln!(
                "[SCHED] Processes with timer service: {} / 2",
                serviced_processes
            );

            // Report each acceptance domain independently. A syscall-counter
            // mismatch must not falsely label healthy TheLevel/GPU state as a
            // resource leak, and vice versa.
            let thelevel_ok = process_resources_remaining == Some(0)
                && summary.5 == 3
                && summary.6 == 2
                && summary.7 == 1;
            // D51 now gives the initial broker a bounded first poll and then
            // drains the replacement broker and both clients. The aggregate
            // invocation count is therefore intentionally much lower than the
            // older unbounded-service workload; use it as a nonzero/runaway
            // guard, while the exact per-operation counters below prove that
            // the syscall regression cases actually executed.
            let syscall_ok = (1..=10_000_000).contains(&summary.0)
                && (2..=64).contains(&summary.1)
                && summary.2 == 2
                && summary.3 == 2
                && summary.4 == 2
                && summary.5 == 3
                && summary.6 == 2
                && summary.7 == 1;
            let ipc_ok = ipc_summary == (1, 1, 1, 1);
            let copperlist_ok = graphics_summary == (1, 4, 2);
            let cpu_accounting_ok = cpu_ticks == timer_ticks
                && cpu_preemptions == timer_preemptions
                && cpu_preemption_failures == timer_preemption_failures
                && quantum_elapsed < crate::timer::quantum_ticks();
            let timer_ok = timer_ticks > 0
                && timer_preemptions > 0
                && timer_preemption_failures == 0
                && serviced_processes == 2
                && cpu_accounting_ok;
            if cpu_accounting_ok {
                crate::kprintln!("[CPU] PASS: Per-CPU scheduler ticks, quantum state and preemption counters match the BSP scheduler totals.");
            } else {
                crate::kprintln!("[CPU] FAIL: Per-CPU scheduler accounting diverged from the active scheduler totals.");
            }
            let sleep_ok = sleep_calls >= 2 && sleep_wakeups >= 2;
            // The permanent idle context is entered after this report.  Its
            // entry/wakeup acceptance is emitted from the idle IRQ path below,
            // once both transitions have actually occurred.

            if thelevel_ok {
                crate::kprintln!(
                    "[THELEVEL] PASS: Ring-3 allocation, release, stale-handle rejection and process-exit cleanup verified."
                );
            } else {
                crate::kprintln!(
                    "[THELEVEL] FAIL: Resource accounting mismatch (process_remaining={}, global_active={}, baseline={}, alloc={}, release={}, stale-reject={}).",
                    process_resources_remaining.unwrap_or(usize::MAX),
                    remaining_resources,
                    resource_baseline,
                    summary.5,
                    summary.6,
                    summary.7
                );
            }

            if syscall_ok {
                crate::kprintln!(
                    "[SYSCALL] PASS: Two processes completed all syscall tests: {:?}",
                    summary
                );
            } else {
                crate::kprintln!(
                    "[SYSCALL] FAIL: Unexpected aggregate syscall totals: {:?}",
                    summary
                );
            }

            if ipc_ok {
                crate::kprintln!(
                    "[IPC-SYSCALL] PASS: Ring-3 SendIpc/RecvIpc, kernel-stamped sender/receiver identity, empty-queue WouldBlock, and fault-safe copy-out verified."
                );
            } else {
                crate::kprintln!(
                    "[IPC-SYSCALL] FAIL: Unexpected Ring-3 IPC syscall totals: {:?}",
                    ipc_summary
                );
            }

            if copperlist_ok {
                crate::kprintln!(
                    "[COPPERLIST] PASS: Ring-3 staging-buffer ownership, malformed/foreign-owner rejection, Fill, overlapping Copy, Present, managed-surface create/PresentSurface/destroy, and synchronous fences verified."
                );
            } else {
                crate::kprintln!(
                    "[COPPERLIST] FAIL: Unexpected Ring-3 graphics totals: {:?}",
                    graphics_summary
                );
            }

            if timer_ok {
                crate::kprintln!("[SCHED] PASS: Timer-driven Ring-3 preemption and round-robin scheduling verified.");
            } else {
                crate::kprintln!("[SCHED] FAIL: Timer/preemption acceptance failed (ticks={}, switches={}, failures={}, serviced={}/2).", timer_ticks, timer_preemptions, timer_preemption_failures, serviced_processes);
            }
            if sleep_ok {
                crate::kprintln!(
                    "[SCHED] PASS: Deadline-based Ring-3 sleep and timer wakeup verified."
                );
            } else {
                crate::kprintln!(
                    "[SCHED] FAIL: Deadline sleep/wakeup acceptance failed (calls={}, wakeups={}).",
                    sleep_calls,
                    sleep_wakeups
                );
            }
            crate::kprintln!(
                "[SCHED] Idle accounting before permanent idle: entries={}, IRQ wakeups={}",
                idle_entries,
                idle_wakeups
            );

            crate::kprintln!("[SCHED] Entering permanent kernel idle context.");
            unsafe {
                if let Err(error) = crate::gdt::set_ring0_stack_top(idle_stack_top()) {
                    crate::kprintln!("[SCHED] FATAL: cannot install idle stack: {}", error);
                    loop {
                        asm!("cli; hlt", options(nomem, nostack));
                    }
                }
                if let Err(error) = crate::cpu::validate_execution_context(0, 0, idle_stack_top()) {
                    crate::kprintln!("[SCHED] FATAL: idle execution-context mismatch: {}", error);
                    loop {
                        asm!("cli; hlt", options(nomem, nostack));
                    }
                }
                let idle_frame = build_idle_frame();
                if let Err(error) = crate::fpu::select_restore_for_frame(idle_frame) {
                    crate::kprintln!("[FPU] FATAL: idle state selection failed: {}", error);
                    loop {
                        asm!("cli; hlt", options(nomem, nostack));
                    }
                }
                // Capture the idle counters immediately before the final
                // no-runnable-process transition. D51 requires a *new* idle
                // entry and a *new* IRQ wakeup after this point; an earlier
                // idle self-test must not satisfy the final workload gate.
                let (idle_entries_before, idle_wakeups_before) =
                    crate::cpu::idle_accounting();
                D51_IDLE_ENTRY_BASELINE.store(idle_entries_before, Ordering::Release);
                D51_IDLE_WAKEUP_BASELINE.store(idle_wakeups_before, Ordering::Release);
                D51_FINAL_IDLE_ARMED.store(true, Ordering::Release);
                crate::cpu::mark_idle_sleeping();
                aera_resume_frame(idle_frame);
            }
        }
        Ok(Err(error)) | Err(error) => {
            crate::kprintln!("[PROCESS] FATAL: Exit cleanup failed: {}", error);
        }
    }

    loop {
        unsafe {
            asm!("cli; hlt", options(nomem, nostack));
        }
    }
}

#[cfg(test)]
mod d53_lifecycle_exit_tests {
    use super::LinuxLifecycleExit;

    #[test]
    fn lifecycle_exit_claim_is_exactly_once() {
        let mut state = LinuxLifecycleExit::configure(0x7fff_ffff_d000, 0x4000_1400).unwrap();
        assert_eq!(state.claim(), Some((0x7fff_ffff_d000, 0x4000_1400)));
        assert_eq!(state.claim(), None);
        assert!(state.started);
    }

    #[test]
    fn lifecycle_exit_guard_resets_for_replaced_image() {
        let mut old = LinuxLifecycleExit::configure(0x7fff_ffff_d000, 0x4000_1400).unwrap();
        assert!(old.claim().is_some());
        let mut replacement = LinuxLifecycleExit::configure(0x7fff_ffff_c000, 0x4000_1400).unwrap();
        assert_eq!(replacement.claim(), Some((0x7fff_ffff_c000, 0x4000_1400)));
    }

    #[test]
    fn lifecycle_exit_rejects_incomplete_handoff_pair() {
        assert!(LinuxLifecycleExit::configure(0x7fff_ffff_d000, 0).is_err());
        assert!(LinuxLifecycleExit::configure(0, 0x4000_1400).is_err());
        assert_eq!(LinuxLifecycleExit::configure(0, 0).unwrap().claim(), None);
    }

    #[test]
    fn finalizer_code_and_stack_are_protected_from_mapping_changes() {
        let state = LinuxLifecycleExit::configure(0x7fff_ffff_d000, 0x4000_1400).unwrap();
        assert!(state.overlaps_protected(0x7fff_ffff_d000, 0x7fff_ffff_e000));
        assert!(state.overlaps_protected(0x4000_1000, 0x4000_2000));
        assert!(state.overlaps_protected(0x4000_4000, 0x4000_5000));
        assert!(state.overlaps_protected(0x4000_7000, 0x4000_8000));
        assert!(state.overlaps_protected(0x4000_1fff, 0x4000_2001));
        assert!(!state.overlaps_protected(0x4000_2000, 0x4000_4000));
        assert!(!state.overlaps_protected(0x7fff_ffff_e000, 0x7fff_ffff_f000));
        assert!(!state.overlaps_protected(0x4000_8000, 0x4000_9000));
        assert!(!state.overlaps_protected(0x1000_0000, 0x1000_1000));
    }

    #[test]
    fn finalizer_protection_rejects_unknown_interpreter_layout() {
        assert!(LinuxLifecycleExit::configure(0x7fff_ffff_d000, 0x4000_2400).is_err());
        assert!(LinuxLifecycleExit::configure(0x7fff_ffff_d000, 0x5000_1400).is_err());
    }

    #[test]
    fn finalizer_fault_containment_is_armed_only_after_exit_claim() {
        let mut state = LinuxLifecycleExit::configure(0x7fff_ffff_d000, 0x4000_1400).unwrap();
        assert!(!state.started);
        assert!(state.claim().is_some());
        assert!(state.started);
        assert_eq!(state.claim(), None);
        assert!(state.started);
    }
}

#[cfg(test)]
mod d57_file_handle_tests {
    use super::{
        linux_apply_status_flags, linux_lowest_free_fd, linux_set_shared_offset,
        linux_take_cloexec_capabilities, LinuxFdKind, LinuxFileDescriptor, LINUX_FD_CAPACITY,
    };

    fn descriptor(object_id: u64, kind: LinuxFdKind) -> LinuxFileDescriptor {
        let mut descriptor = LinuxFileDescriptor::empty();
        descriptor.object_id = object_id;
        descriptor.capability = object_id + 1000;
        descriptor.kind = kind;
        descriptor.access_mode = aera_linux_abi::LINUX_O_RDWR;
        descriptor.readable = true;
        descriptor.writable = true;
        descriptor
    }

    #[test]
    fn dup_shares_offset_and_status_but_not_cloexec() {
        let mut fds = [None; LINUX_FD_CAPACITY];
        fds[3] = Some(descriptor(7, LinuxFdKind::File));
        let mut duplicate = descriptor(7, LinuxFdKind::File);
        duplicate.cloexec = true;
        fds[4] = Some(duplicate);
        // Independent open of (conceptually) the same file.
        fds[5] = Some(descriptor(8, LinuxFdKind::File));

        linux_set_shared_offset(&mut fds, 7, 42);
        assert_eq!(fds[3].unwrap().offset, 42);
        assert_eq!(fds[4].unwrap().offset, 42);
        assert_eq!(fds[5].unwrap().offset, 0);

        linux_apply_status_flags(&mut fds, 7, true, true);
        assert!(fds[3].unwrap().append && fds[3].unwrap().nonblock);
        assert!(fds[4].unwrap().append && fds[4].unwrap().nonblock);
        assert!(!fds[5].unwrap().append && !fds[5].unwrap().nonblock);
        // FD_CLOEXEC stayed per-descriptor through status updates.
        assert!(!fds[3].unwrap().cloexec);
        assert!(fds[4].unwrap().cloexec);
        assert_eq!(
            fds[3].unwrap().status_flags(),
            aera_linux_abi::LINUX_O_RDWR
                | aera_linux_abi::LINUX_O_APPEND
                | aera_linux_abi::LINUX_O_NONBLOCK
        );
    }

    #[test]
    fn exec_closes_only_cloexec_descriptors() {
        let mut fds = [None; LINUX_FD_CAPACITY];
        fds[0] = Some(descriptor(1, LinuxFdKind::Stdio));
        let mut cloexec_stdio = descriptor(2, LinuxFdKind::Stdio);
        cloexec_stdio.cloexec = true;
        fds[1] = Some(cloexec_stdio);
        let mut kept = descriptor(3, LinuxFdKind::Directory);
        kept.offset = 5;
        fds[3] = Some(kept);
        let mut closed = descriptor(4, LinuxFdKind::File);
        closed.cloexec = true;
        fds[4] = Some(closed);

        let capabilities = linux_take_cloexec_capabilities(&mut fds);
        assert!(fds[0].is_some());
        assert!(fds[1].is_none());
        assert_eq!(fds[3].unwrap().offset, 5);
        assert!(fds[4].is_none());
        // Only the file capability needs release; stdio has none.
        assert_eq!(capabilities[1], None);
        assert_eq!(capabilities[4], Some(1004));
        assert!(capabilities
            .iter()
            .enumerate()
            .all(|(index, capability)| index == 4 || capability.is_none()));
    }

    #[test]
    fn lowest_free_fd_honours_f_dupfd_minimum() {
        let mut fds = [None; LINUX_FD_CAPACITY];
        for index in 0..5 {
            fds[index] = Some(descriptor(index as u64 + 1, LinuxFdKind::Stdio));
        }
        assert_eq!(linux_lowest_free_fd(&fds, 0), Some(5));
        assert_eq!(linux_lowest_free_fd(&fds, 3), Some(5));
        assert_eq!(linux_lowest_free_fd(&fds, 6), Some(6));
        for index in 5..LINUX_FD_CAPACITY {
            fds[index] = Some(descriptor(index as u64 + 1, LinuxFdKind::Stdio));
        }
        assert_eq!(linux_lowest_free_fd(&fds, 0), None);
    }
}

#[cfg(test)]
mod d65_cwd_tests {
    use super::LinuxCwd;

    #[test]
    fn cwd_starts_at_root_and_normalises_on_set() {
        let mut cwd = LinuxCwd::root();
        assert_eq!(cwd.as_str(), "/");
        cwd.set("/EFI/BOOT").unwrap();
        assert_eq!(cwd.as_str(), "/EFI/BOOT");
        cwd.set("/EFI/./BOOT/../OTHER/").unwrap();
        assert_eq!(cwd.as_str(), "/EFI/OTHER");
        cwd.set("/..").unwrap();
        assert_eq!(cwd.as_str(), "/");
    }

    #[test]
    fn failed_cwd_set_leaves_cwd_unchanged() {
        let mut cwd = LinuxCwd::root();
        cwd.set("/EFI").unwrap();
        // Relative paths are never stored as a cwd.
        assert_eq!(cwd.set("BOOT"), Err(-22)); // EINVAL
        assert_eq!(cwd.as_str(), "/EFI");
    }
}

#[cfg(test)]
mod d67_pipe_descriptor_tests {
    use super::{
        linux_pipe_counts_in_table, linux_pipe_descriptor, linux_take_cloexec_capabilities,
        linux_two_lowest_free_fds, LinuxFdKind, LinuxFileDescriptor, LINUX_FD_CAPACITY,
    };

    fn occupied() -> LinuxFileDescriptor {
        let mut descriptor = LinuxFileDescriptor::empty();
        descriptor.kind = LinuxFdKind::Stdio;
        descriptor
    }

    #[test]
    fn pipe2_reserves_two_slots_or_fails_without_allocating() {
        let mut fds = [None; LINUX_FD_CAPACITY];
        assert_eq!(linux_two_lowest_free_fds(&fds), Some((0, 1)));
        // Standard descriptors occupy 0/1/2 in a fresh process.
        fds[0] = Some(occupied());
        fds[1] = Some(occupied());
        fds[2] = Some(occupied());
        assert_eq!(linux_two_lowest_free_fds(&fds), Some((3, 4)));
        // One free slot is EMFILE for pipe2, however it is placed.
        for index in 3..LINUX_FD_CAPACITY - 1 {
            fds[index] = Some(occupied());
        }
        assert_eq!(linux_two_lowest_free_fds(&fds), None);
        fds[LINUX_FD_CAPACITY - 1] = Some(occupied());
        assert_eq!(linux_two_lowest_free_fds(&fds), None);
    }

    #[test]
    fn end_counts_follow_descriptor_entries_including_duplicates() {
        let flags = aera_linux_abi::Pipe2Flags::default();
        let mut fds = [None; LINUX_FD_CAPACITY];
        fds[3] = Some(linux_pipe_descriptor(LinuxFdKind::PipeRead, 9, 30, flags));
        fds[4] = Some(linux_pipe_descriptor(LinuxFdKind::PipeWrite, 9, 31, flags));
        // A duplicate of the read end (same object_id) is another
        // open end; another pipe's ends do not count here.
        fds[5] = Some(linux_pipe_descriptor(LinuxFdKind::PipeRead, 9, 30, flags));
        fds[6] = Some(linux_pipe_descriptor(LinuxFdKind::PipeWrite, 10, 32, flags));
        assert_eq!(linux_pipe_counts_in_table(&fds, 9), (2, 1));
        assert_eq!(linux_pipe_counts_in_table(&fds, 10), (0, 1));
        // Closing the only write end is the EOF condition; closing
        // one of two read ends is not the EPIPE condition.
        fds[4] = None;
        assert_eq!(linux_pipe_counts_in_table(&fds, 9), (2, 0));
        fds[3] = None;
        assert_eq!(linux_pipe_counts_in_table(&fds, 9), (1, 0));
        fds[5] = None;
        assert_eq!(linux_pipe_counts_in_table(&fds, 9), (0, 0));
    }

    #[test]
    fn pipe_ends_carry_access_mode_flags_and_cloexec() {
        let flags = aera_linux_abi::Pipe2Flags {
            cloexec: true,
            nonblock: true,
        };
        let mut read = linux_pipe_descriptor(LinuxFdKind::PipeRead, 9, 30, flags);
        read.capability = 111;
        let mut write = linux_pipe_descriptor(LinuxFdKind::PipeWrite, 9, 31, flags);
        write.capability = 222;
        assert!(read.readable && !read.writable);
        assert!(write.writable && !write.readable);
        assert_eq!(
            read.status_flags(),
            aera_linux_abi::LINUX_O_RDONLY | aera_linux_abi::LINUX_O_NONBLOCK
        );
        assert_eq!(
            write.status_flags(),
            aera_linux_abi::LINUX_O_WRONLY | aera_linux_abi::LINUX_O_NONBLOCK
        );
        // O_CLOEXEC pipe ends close on execve and their capabilities
        // are returned for release, exactly like file descriptors.
        let mut fds = [None; LINUX_FD_CAPACITY];
        fds[3] = Some(read);
        fds[4] = Some(write);
        let capabilities = linux_take_cloexec_capabilities(&mut fds);
        assert!(fds[3].is_none() && fds[4].is_none());
        assert_eq!(capabilities[3], Some(111));
        assert_eq!(capabilities[4], Some(222));
    }
}

#[cfg(test)]
mod d68_fork_tests {
    use super::{
        linux_apply_status_flags_all, linux_fork_child_context, linux_free_process_slot,
        linux_inherit_descriptors, linux_pipe_counts_in_table, linux_pipe_descriptor,
        linux_reported_ppid, linux_sanitise_sysret_rflags, linux_set_shared_offset_all,
        LinuxFdKind, LinuxFileDescriptor, LinuxForkRegisters, LINUX_FD_CAPACITY, MAX_PROCESSES,
        USER_CODE_SELECTOR, USER_DATA_SELECTOR,
    };

    fn descriptor(object_id: u64, kind: LinuxFdKind) -> LinuxFileDescriptor {
        let mut descriptor = LinuxFileDescriptor::empty();
        descriptor.object_id = object_id;
        descriptor.capability = object_id + 1000;
        descriptor.kind = kind;
        descriptor.access_mode = aera_linux_abi::LINUX_O_RDWR;
        descriptor.readable = true;
        descriptor.writable = true;
        descriptor
    }

    #[test]
    fn fork_child_context_returns_zero_at_parent_return_address() {
        let registers = LinuxForkRegisters {
            r15: 15,
            r14: 14,
            r13: 13,
            r12: 12,
            r10: 10,
            r9: 9,
            r8: 8,
            rdi: 7,
            rsi: 6,
            rbp: 5,
            rdx: 4,
            rbx: 3,
        };
        // TF/DF/IOPL/NT/RF/VM/AC set plus CF/ZF: only the sanitised
        // form may reach the child, exactly as SYSRET gives the parent.
        let dirty_rflags = 0x202
            | (1 << 0)
            | (1 << 6)
            | (1 << 8)
            | (1 << 10)
            | (3 << 12)
            | (1 << 14)
            | (1 << 16)
            | (1 << 17)
            | (1 << 18);
        let context = linux_fork_child_context(&registers, 0x40_1234, dirty_rflags, 0x7fff_0000);
        assert_eq!(context.rax, 0); // child fork return value
        assert_eq!(context.rip, 0x40_1234);
        assert_eq!(context.rcx, 0x40_1234); // SYSCALL clobber, as parent sees
        assert_eq!(context.rsp, 0x7fff_0000);
        assert_eq!(context.cs, USER_CODE_SELECTOR);
        assert_eq!(context.ss, USER_DATA_SELECTOR);
        assert_eq!(context.rflags, 0x202 | (1 << 0) | (1 << 6));
        assert_eq!(context.r11, context.rflags);
        // Every other general-purpose register is inherited.
        assert_eq!(
            (
                context.r15, context.r14, context.r13, context.r12, context.r10, context.r9,
                context.r8, context.rdi, context.rsi, context.rbp, context.rdx, context.rbx,
            ),
            (15, 14, 13, 12, 10, 9, 8, 7, 6, 5, 4, 3)
        );
    }

    #[test]
    fn sysret_rflags_sanitisation_matches_entry_stub() {
        assert_eq!(linux_sanitise_sysret_rflags(0), 0x202);
        assert_eq!(linux_sanitise_sysret_rflags(u64::MAX) & 0x202, 0x202);
        for bit in [8u32, 10, 12, 13, 14, 16, 17, 18] {
            assert_eq!(linux_sanitise_sysret_rflags(1u64 << bit) & (1u64 << bit), 0);
        }
        // Ordinary status flags survive.
        assert_eq!(linux_sanitise_sysret_rflags(0x8d5), 0x8d5 | 0x202);
    }

    #[test]
    fn fork_inherits_descriptors_with_shared_identity() {
        let mut parent = [None; LINUX_FD_CAPACITY];
        parent[0] = Some(descriptor(1, LinuxFdKind::Stdio));
        let mut file = descriptor(7, LinuxFdKind::File);
        file.offset = 42;
        file.cloexec = true;
        file.nonblock = true;
        file.path[..5].copy_from_slice(b"/DATA");
        file.path_len = 5;
        parent[3] = Some(file);
        let flags = aera_linux_abi::Pipe2Flags {
            cloexec: false,
            nonblock: true,
        };
        let mut write_end = linux_pipe_descriptor(LinuxFdKind::PipeWrite, 9, 31, flags);
        write_end.capability = 222;
        parent[4] = Some(write_end);

        let child = linux_inherit_descriptors(&parent);
        // Holes and slots are preserved; identity is shared so
        // offsets and pipe ends are the same open descriptions.
        assert!(child[1].is_none() && child[2].is_none());
        let inherited_file = child[3].unwrap();
        assert_eq!(inherited_file.object_id, 7);
        assert_eq!(inherited_file.offset, 42);
        assert!(inherited_file.cloexec && inherited_file.nonblock);
        assert_eq!(inherited_file.path().unwrap(), "/DATA");
        let inherited_pipe = child[4].unwrap();
        assert_eq!(inherited_pipe.pipe_id, 9);
        assert_eq!(inherited_pipe.object_id, 31);
        assert!(inherited_pipe.nonblock && !inherited_pipe.cloexec);
        // Authority is never copied: every capability is zeroed for
        // fresh child-PID grants (stdio stays 0).
        assert!(child.iter().flatten().all(|entry| entry.capability == 0));
        // Pipe end counts now span both tables: closing the parent
        // write end still leaves the child's, so no EOF yet.
        assert_eq!(linux_pipe_counts_in_table(&parent, 9), (0, 1));
        assert_eq!(linux_pipe_counts_in_table(&child, 9), (0, 1));
    }

    #[test]
    fn shared_offset_and_status_span_forked_tables() {
        let mut parent = [None; LINUX_FD_CAPACITY];
        parent[3] = Some(descriptor(7, LinuxFdKind::File));
        parent[5] = Some(descriptor(8, LinuxFdKind::File));
        let child = linux_inherit_descriptors(&parent);
        let mut tables = [parent, child];
        // A read/write/lseek in one process moves the offset both
        // observe; an independent open (object 8) is untouched.
        linux_set_shared_offset_all(tables.iter_mut(), 7, 99);
        assert_eq!(tables[0][3].unwrap().offset, 99);
        assert_eq!(tables[1][3].unwrap().offset, 99);
        assert_eq!(tables[0][5].unwrap().offset, 0);
        assert_eq!(tables[1][5].unwrap().offset, 0);
        // F_SETFL in the child is visible in the parent.
        linux_apply_status_flags_all(tables.iter_mut(), 7, true, true);
        assert!(tables[0][3].unwrap().append && tables[0][3].unwrap().nonblock);
        assert!(tables[1][3].unwrap().append && tables[1][3].unwrap().nonblock);
        assert!(!tables[0][5].unwrap().append);
    }

    #[test]
    fn getppid_reports_recorded_parent_or_init() {
        assert_eq!(linux_reported_ppid(0), 1); // loader-created process
        assert_eq!(linux_reported_ppid(1), 1);
        assert_eq!(linux_reported_ppid(42), 42); // forked child
    }

    #[test]
    fn fork_slot_decision_is_first_free_or_table_full() {
        let mut occupied = [false; MAX_PROCESSES];
        assert_eq!(linux_free_process_slot(&occupied), Some(0));
        occupied[0] = true;
        occupied[1] = true;
        assert_eq!(linux_free_process_slot(&occupied), Some(2));
        // A hole left by a reaped process is reused first.
        occupied[1] = false;
        assert_eq!(linux_free_process_slot(&occupied), Some(1));
        // Full table is the EAGAIN condition, decided up front.
        occupied = [true; MAX_PROCESSES];
        assert_eq!(linux_free_process_slot(&occupied), None);
    }
}

#[cfg(test)]
mod d69_wait4_zombie_tests {
    use super::{
        linux_free_process_slot, linux_parent_can_wait, linux_pipe_counts_in_table,
        linux_pipe_descriptor, linux_retain_as_zombie, linux_teardown_descriptors,
        linux_wait4_decision, linux_zombie_child_slots, LinuxChildRecord, LinuxFdKind,
        LinuxWaitDecision, ProcessState, LINUX_FD_CAPACITY, MAX_PROCESSES,
    };

    fn record(
        pid: u64,
        parent_pid: u64,
        state: ProcessState,
        exit_code: Option<u64>,
    ) -> Option<LinuxChildRecord> {
        Some(LinuxChildRecord {
            pid,
            parent_pid,
            state,
            exit_status: exit_code.map(aera_linux_abi::encode_wait_exit_status),
        })
    }

    fn table(
        entries: &[(usize, Option<LinuxChildRecord>)],
    ) -> [Option<LinuxChildRecord>; MAX_PROCESSES] {
        let mut records = [None; MAX_PROCESSES];
        for (slot, entry) in entries {
            records[*slot] = *entry;
        }
        records
    }

    // Parent PID 10 in slot 0 throughout, unless stated otherwise.
    fn parent() -> Option<LinuxChildRecord> {
        record(10, 0, ProcessState::Running, None)
    }

    #[test]
    fn zombie_retained_only_for_live_recorded_parent() {
        // Live parent in any schedulable/blocked state: retain.
        for state in [
            ProcessState::Ready,
            ProcessState::Running,
            ProcessState::Blocked,
        ] {
            let records = table(&[(0, record(10, 0, state, None))]);
            assert!(linux_parent_can_wait(state));
            assert!(linux_retain_as_zombie(&records, 11, 10), "{state:?}");
        }
        // Loader-created process (no recorded parent): free at once.
        let records = table(&[(0, parent())]);
        assert!(!linux_retain_as_zombie(&records, 10, 0));
        // Orphan: parent already gone from the table.
        assert!(!linux_retain_as_zombie(&records, 11, 99));
        // Parent itself a zombie or mid-teardown: it will never
        // wait, so the child frees immediately instead of leaking.
        for state in [ProcessState::Zombie, ProcessState::Terminated] {
            let records = table(&[(0, record(10, 0, state, Some(0)))]);
            assert!(!linux_parent_can_wait(state));
            assert!(!linux_retain_as_zombie(&records, 11, 10), "{state:?}");
        }
        // A process is never its own parent for retention.
        assert!(!linux_retain_as_zombie(&records, 10, 10));
    }

    #[test]
    fn wait4_reaps_zombie_with_masked_status_and_frees_slot() {
        // Child exited with 0x1ab: WEXITSTATUS is the low byte.
        let mut records = table(&[
            (0, parent()),
            (1, record(11, 10, ProcessState::Zombie, Some(0x1ab))),
        ]);
        let decision =
            linux_wait4_decision(&records, 10, -1, false, true, true).unwrap();
        assert_eq!(
            decision,
            LinuxWaitDecision::Reap {
                slot: 1,
                pid: 11,
                status: 0xab << 8,
            }
        );
        // The manager clears the reaped slot: it becomes reusable
        // and a second wait is ECHILD (already reaped).
        records[1] = None;
        assert_eq!(
            linux_wait4_decision(&records, 10, -1, false, true, true),
            Err(-10) // ECHILD
        );
        assert_eq!(
            linux_wait4_decision(&records, 10, 11, true, true, true),
            Err(-10)
        );
    }

    #[test]
    fn wait4_specific_pid_vs_any_child() {
        let records = table(&[
            (0, parent()),
            (1, record(11, 10, ProcessState::Zombie, Some(1))),
            (2, record(12, 10, ProcessState::Zombie, Some(2))),
            (3, record(13, 10, ProcessState::Ready, None)),
        ]);
        // Any-child reaps the lowest zombie slot deterministically.
        assert_eq!(
            linux_wait4_decision(&records, 10, -1, false, true, true),
            Ok(LinuxWaitDecision::Reap {
                slot: 1,
                pid: 11,
                status: 1 << 8,
            })
        );
        // Specific PID reaps that zombie, not the earlier one.
        assert_eq!(
            linux_wait4_decision(&records, 10, 12, false, true, true),
            Ok(LinuxWaitDecision::Reap {
                slot: 2,
                pid: 12,
                status: 2 << 8,
            })
        );
        // Specific live child does not reap a sibling zombie.
        assert_eq!(
            linux_wait4_decision(&records, 10, 13, true, true, true),
            Ok(LinuxWaitDecision::StillRunning)
        );
        assert_eq!(
            linux_wait4_decision(&records, 10, 13, false, true, true),
            Err(-11) // EAGAIN
        );
    }

    #[test]
    fn wait4_live_child_wnohang_zero_blocking_eagain() {
        let records = table(&[
            (0, parent()),
            (1, record(11, 10, ProcessState::Blocked, None)),
        ]);
        // WNOHANG: return 0, reap nothing.
        assert_eq!(
            linux_wait4_decision(&records, 10, -1, true, true, true),
            Ok(LinuxWaitDecision::StillRunning)
        );
        // Blocking: EAGAIN deviation until frames can park (D70),
        // so the parent retries after the child has run.
        assert_eq!(
            linux_wait4_decision(&records, 10, -1, false, true, true),
            Err(-11)
        );
        assert_eq!(
            linux_wait4_decision(&records, 10, 11, false, true, true),
            Err(-11)
        );
    }

    #[test]
    fn wait4_echild_and_process_group_einval() {
        // No children at all.
        let records = table(&[(0, parent())]);
        assert_eq!(
            linux_wait4_decision(&records, 10, -1, false, true, true),
            Err(-10) // ECHILD
        );
        assert_eq!(
            linux_wait4_decision(&records, 10, -1, true, true, true),
            Err(-10)
        );
        // A PID that exists but is not this parent's child, and a
        // zombie belonging to another parent, are both ECHILD.
        let records = table(&[
            (0, parent()),
            (1, record(11, 99, ProcessState::Zombie, Some(3))),
            (2, record(12, 0, ProcessState::Ready, None)),
        ]);
        assert_eq!(
            linux_wait4_decision(&records, 10, 11, false, true, true),
            Err(-10)
        );
        assert_eq!(
            linux_wait4_decision(&records, 10, -1, false, true, true),
            Err(-10)
        );
        // Mid-teardown (Terminated, not yet zombie) matches nothing.
        let records = table(&[
            (0, parent()),
            (1, record(11, 10, ProcessState::Terminated, Some(0))),
        ]);
        assert_eq!(
            linux_wait4_decision(&records, 10, -1, true, true, true),
            Err(-10)
        );
        // Process-group forms are EINVAL: no process groups yet.
        for requested in [0i64, -2, -100] {
            assert_eq!(
                linux_wait4_decision(&records, 10, requested, false, true, true),
                Err(-22),
                "{requested}"
            );
        }
    }

    #[test]
    fn wait4_bad_pointer_efault_retains_zombie() {
        let records = table(&[
            (0, parent()),
            (1, record(11, 10, ProcessState::Zombie, Some(7))),
        ]);
        // Bad status or rusage pointer: EFAULT, and the decision
        // reaps nothing, so the zombie stays for a corrected call.
        assert_eq!(
            linux_wait4_decision(&records, 10, -1, false, false, true),
            Err(-14) // EFAULT
        );
        assert_eq!(
            linux_wait4_decision(&records, 10, -1, false, true, false),
            Err(-14)
        );
        assert_eq!(
            linux_wait4_decision(&records, 10, -1, false, true, true),
            Ok(LinuxWaitDecision::Reap {
                slot: 1,
                pid: 11,
                status: 7 << 8,
            })
        );
        // A bad pointer does not mask ECHILD or WNOHANG-0 when no
        // zombie would be reaped, as on Linux.
        let live = table(&[
            (0, parent()),
            (1, record(11, 10, ProcessState::Ready, None)),
        ]);
        assert_eq!(
            linux_wait4_decision(&live, 10, -1, true, false, false),
            Ok(LinuxWaitDecision::StillRunning)
        );
        let none = table(&[(0, parent())]);
        assert_eq!(
            linux_wait4_decision(&none, 10, -1, false, false, false),
            Err(-10)
        );
    }

    #[test]
    fn parent_exit_frees_zombie_children_not_live_ones() {
        let records = table(&[
            (0, parent()),
            (1, record(11, 10, ProcessState::Zombie, Some(1))),
            (2, record(12, 10, ProcessState::Ready, None)),
            (3, record(13, 10, ProcessState::Zombie, Some(2))),
            // Grandchild zombie and another parent's zombie stay.
            (4, record(14, 11, ProcessState::Zombie, Some(3))),
            (5, record(15, 99, ProcessState::Zombie, Some(4))),
        ]);
        let free = linux_zombie_child_slots(&records, 10);
        assert_eq!(&free[..6], &[false, true, false, true, false, false]);
        assert!(free[6..].iter().all(|slot| !slot));
        // No zombie children: nothing freed.
        let records = table(&[(0, parent())]);
        assert_eq!(linux_zombie_child_slots(&records, 10), [false; MAX_PROCESSES]);
    }

    #[test]
    fn zombie_holds_slot_and_is_never_schedulable() {
        // A zombie is not Ready, so mark_running/first_ready (which
        // require Ready) can never select it.
        assert_ne!(ProcessState::Zombie, ProcessState::Ready);
        assert_ne!(ProcessState::Zombie, ProcessState::Running);
        // Its slot stays occupied: a full table of zombies is the
        // fork EAGAIN condition until the parent reaps.
        let mut occupied = [true; MAX_PROCESSES];
        assert_eq!(linux_free_process_slot(&occupied), None);
        occupied[3] = false; // one zombie reaped
        assert_eq!(linux_free_process_slot(&occupied), Some(3));
    }

    #[test]
    fn zombification_closes_pipe_ends_for_eof() {
        // Child holds the only pipe write end; parent the read end.
        let flags = aera_linux_abi::Pipe2Flags::default();
        let mut child_fds = [None; LINUX_FD_CAPACITY];
        child_fds[4] = Some(linux_pipe_descriptor(LinuxFdKind::PipeWrite, 9, 31, flags));
        let mut parent_fds = [None; LINUX_FD_CAPACITY];
        parent_fds[3] = Some(linux_pipe_descriptor(LinuxFdKind::PipeRead, 9, 30, flags));
        assert_eq!(linux_pipe_counts_in_table(&child_fds, 9), (0, 1));
        // Teardown (which precedes zombification) closes every
        // descriptor, so EOF is not delayed until the parent waits.
        linux_teardown_descriptors(&mut child_fds);
        assert!(child_fds.iter().all(Option::is_none));
        assert_eq!(linux_pipe_counts_in_table(&child_fds, 9), (0, 0));
        assert_eq!(linux_pipe_counts_in_table(&parent_fds, 9), (1, 0));
    }
}
