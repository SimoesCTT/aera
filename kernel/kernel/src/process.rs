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
static LINUX_PARK_CALLS: AtomicUsize = AtomicUsize::new(0);
static LINUX_PARK_WAKEUPS: AtomicUsize = AtomicUsize::new(0);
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

/// Outcome of a `wait4` that matched at least one child (D69;
/// D70 adds `Park`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinuxWaitDecision {
    /// Reap this zombie slot; return its PID and encoded status.
    Reap { slot: usize, pid: u64, status: i32 },
    /// A matching child is still running and `WNOHANG` was given:
    /// return 0, reaping nothing.
    StillRunning,
    /// A matching child is still running and the wait is blocking
    /// (D70): park the caller on `ChildWait` and retry the whole
    /// syscall when a matching child becomes a zombie.
    Park,
}

/// Why a Linux process is parked in `ProcessState::Blocked`
/// (D70 syscall-frame parking). Exactly one wait reason may be
/// armed at a time across this, `sleep_armed`, and
/// `ipc_wait_armed`; the table audit enforces that. A parked
/// process is never schedulable (selection requires Ready) and
/// retries its `syscall` instruction from the saved context when
/// woken, so every condition is re-decided on retry and a
/// spurious or overtaken wakeup simply re-parks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinuxWaitReason {
    None,
    /// Blocking `wait4`: `requested` is the pid argument
    /// (`-1` any child, `> 0` that child).
    ChildWait { requested: i64 },
    /// Blocking pipe read on an empty pipe with writers open.
    PipeRead { pipe_id: u64 },
    /// Blocking pipe write that cannot land yet.
    PipeWrite { pipe_id: u64 },
    /// Blocking console stdin read with no complete line.
    ConsoleRead,
    /// `vfork` parent parked until its child execve's
    /// successfully or exits/tears down (D71). Unlike the D70
    /// reasons the saved context does not retry the syscall:
    /// it resumes after it with RAX = the child PID (see
    /// `linux_park_resume_context`), because retrying `vfork`
    /// would create another child.
    VforkWait { child_pid: u64 },
    /// Stopped by a default-stop signal sent to itself (D72:
    /// `kill(getpid(), SIGSTOP/SIGTSTP/...)`, or unblocking a
    /// pending stop signal). Like `VforkWait` the saved context
    /// resumes after the syscall (RAX 0), never retrying it —
    /// retrying `kill` would stop the process again. Only
    /// `SIGCONT` wakes it. A process stopped by another process
    /// keeps whatever state/reason it already had and is held
    /// by the stopped flag in its signal state instead.
    SignalStop,
}

/// Counterpart events that can wake a parked Linux process (D70).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinuxWakeEvent {
    /// A child became a zombie retained for `parent_pid`.
    ChildZombie { parent_pid: u64, child_pid: u64 },
    /// Bytes were written to a pipe.
    PipeData { pipe_id: u64 },
    /// Bytes were read from a pipe, freeing space.
    PipeSpace { pipe_id: u64 },
    /// The last write end of a pipe closed (readers see EOF).
    PipeWritersClosed { pipe_id: u64 },
    /// The last read end of a pipe closed (writers see EPIPE).
    PipeReadersClosed { pipe_id: u64 },
    /// Keyboard input is queued for the console line discipline.
    ConsoleInput,
    /// A child replaced its image with a successful `execve`
    /// (D71): wakes only its `vfork` parent. A failed execve
    /// issues no event, so the parent stays parked, as on Linux.
    ChildExec { parent_pid: u64, child_pid: u64 },
    /// A child's address space was torn down (D71): its exit
    /// cleanup or a kernel-internal terminate destroyed the
    /// space. Wakes only its `vfork` parent; the `ChildWait`
    /// wake still follows zombie retention separately.
    ChildTeardown { parent_pid: u64, child_pid: u64 },
    /// `SIGCONT` was generated for `pid` (D72): wakes only that
    /// process's self-stop park. `SIGCONT` resumes a stopped
    /// process even when blocked or ignored, as on Linux.
    SignalContinue { pid: u64 },
}

/// Whether `event` wakes a process parked for `reason` (D70).
/// Matching is exact: a specific-PID `wait4` is not woken by a
/// sibling's exit, and pipe waiters only wake for their own pipe
/// and direction. `None` never wakes.
fn linux_wait_wakes(waiter_pid: u64, reason: LinuxWaitReason, event: LinuxWakeEvent) -> bool {
    match (reason, event) {
        (
            LinuxWaitReason::ChildWait { requested },
            LinuxWakeEvent::ChildZombie {
                parent_pid,
                child_pid,
            },
        ) => {
            parent_pid == waiter_pid
                && (requested == -1
                    || (requested > 0 && requested as u64 == child_pid))
        }
        (LinuxWaitReason::PipeRead { pipe_id }, LinuxWakeEvent::PipeData { pipe_id: event_pipe })
        | (
            LinuxWaitReason::PipeRead { pipe_id },
            LinuxWakeEvent::PipeWritersClosed {
                pipe_id: event_pipe,
            },
        )
        | (
            LinuxWaitReason::PipeWrite { pipe_id },
            LinuxWakeEvent::PipeSpace { pipe_id: event_pipe },
        )
        | (
            LinuxWaitReason::PipeWrite { pipe_id },
            LinuxWakeEvent::PipeReadersClosed {
                pipe_id: event_pipe,
            },
        ) => pipe_id == event_pipe,
        (LinuxWaitReason::ConsoleRead, LinuxWakeEvent::ConsoleInput) => true,
        // D71 vfork: only the named child's execve, teardown, or
        // zombification wakes the parent. A sibling's events, and
        // this child's pipe/console activity, never do, so a
        // spurious wake cannot release the parent early; the
        // zombie arm is belt-and-braces behind the teardown wake
        // (whichever lands first clears the reason).
        (
            LinuxWaitReason::VforkWait { child_pid },
            LinuxWakeEvent::ChildExec {
                parent_pid,
                child_pid: event_child,
            },
        )
        | (
            LinuxWaitReason::VforkWait { child_pid },
            LinuxWakeEvent::ChildTeardown {
                parent_pid,
                child_pid: event_child,
            },
        )
        | (
            LinuxWaitReason::VforkWait { child_pid },
            LinuxWakeEvent::ChildZombie {
                parent_pid,
                child_pid: event_child,
            },
        ) => parent_pid == waiter_pid && child_pid == event_child,
        // D72: only SIGCONT for this exact process releases a
        // self-stop park; SIGCONT to anyone else, and every
        // other event, leaves it stopped.
        (
            LinuxWaitReason::SignalStop,
            LinuxWakeEvent::SignalContinue { pid },
        ) => pid == waiter_pid,
        _ => false,
    }
}

/// Blocked-state consistency (D70): an armed Linux wait reason
/// requires the Blocked state, and at most one of the three wait
/// mechanisms (sleep, IPC, Linux parking) may be armed at once.
/// A Blocked process with nothing armed stays valid: the
/// scheduler self-test parks one that way, and selection only
/// requires Ready either way.
fn linux_blocked_wait_valid(
    state: ProcessState,
    sleep_armed: bool,
    ipc_wait_armed: bool,
    linux_wait: LinuxWaitReason,
) -> bool {
    let armed = sleep_armed as usize
        + ipc_wait_armed as usize
        + (linux_wait != LinuxWaitReason::None) as usize;
    armed <= 1
        && (linux_wait == LinuxWaitReason::None || state == ProcessState::Blocked)
}

/// Outcome of a Linux read/write that reached the descriptor
/// layer (D70): bytes transferred, or park and retry the whole
/// syscall when the counterpart event wakes the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinuxIoResult {
    Bytes(usize),
    Park(LinuxWaitReason),
    /// A synchronously generated signal (SIGPIPE on a pipe
    /// write with no readers, SIGINT from console Ctrl-C)
    /// terminates the caller with its default action (D72).
    /// The dispatcher records the signal wait status and enters
    /// the exit cleanup; the syscall never returns to Ring 3,
    /// exactly as a default-action signal death on Linux.
    SignalTerminate(u64),
    /// A caught signal is deliverable and this blocking call
    /// has transferred nothing (D73): the dispatcher does not
    /// park. It returns `EINTR` after the handler runs, or
    /// retries the syscall after the handler when the
    /// disposition carries `SA_RESTART` — decided at delivery
    /// on the syscall-return path, never by re-parking with a
    /// deliverable signal pending.
    Interrupted,
}

/// Outcome of `wait4` at the manager layer (D69/D70).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinuxWait4Outcome {
    Reaped { pid: u64, status: i32 },
    StillRunning,
    Park,
    /// A caught signal is deliverable and no zombie was
    /// reaped (D73): `EINTR` after the handler, or retry
    /// under `SA_RESTART`, exactly as `LinuxIoResult`.
    Interrupted,
}

/// Pure pipe-read decision (D67 semantics, D70 blocking): buffered
/// bytes return at once, an empty pipe with no writers is EOF,
/// and an empty pipe with writers parks a blocking reader and is
/// `EAGAIN` only under `O_NONBLOCK`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinuxPipeIoDecision {
    Bytes(usize),
    Eof,
    Epipe,
    Again,
    Park,
}

fn linux_pipe_read_decision(count: usize, writers: usize, nonblock: bool) -> LinuxPipeIoDecision {
    if count != 0 {
        LinuxPipeIoDecision::Bytes(count)
    } else if writers == 0 {
        LinuxPipeIoDecision::Eof
    } else if nonblock {
        LinuxPipeIoDecision::Again
    } else {
        LinuxPipeIoDecision::Park
    }
}

/// Pure pipe-write decision (D67 semantics, D70 blocking): no
/// readers is `EPIPE` (the caller handles the zero-length write
/// first, which succeeds even then), a landed write reports its
/// count, and a write that cannot land parks a blocking writer
/// and is `EAGAIN` only under `O_NONBLOCK`.
fn linux_pipe_write_decision(
    landed: Option<usize>,
    readers: usize,
    nonblock: bool,
) -> LinuxPipeIoDecision {
    if readers == 0 {
        LinuxPipeIoDecision::Epipe
    } else {
        match landed {
            Some(count) => LinuxPipeIoDecision::Bytes(count),
            None if nonblock => LinuxPipeIoDecision::Again,
            None => LinuxPipeIoDecision::Park,
        }
    }
}

/// Pure console-read decision (D66 semantics, D70 blocking): a
/// WouldBlock console read parks a blocking reader and is
/// `EAGAIN` only under `O_NONBLOCK`.
fn linux_console_read_decision(nonblock: bool) -> LinuxPipeIoDecision {
    if nonblock {
        LinuxPipeIoDecision::Again
    } else {
        LinuxPipeIoDecision::Park
    }
}

/// Registers of a Linux `syscall` frame, handed to
/// `park_linux_syscall` so the parked context retries the
/// `syscall` instruction (`rcx` is the return address, `r11` the
/// saved RFLAGS, exactly as SYSCALL left them).
#[derive(Clone, Copy, Debug)]
pub(crate) struct LinuxSyscallRegs {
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
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
}

/// Saved context for a parked Linux syscall (D70): resume two
/// bytes before the SYSCALL return address so the `syscall`
/// instruction re-executes with its original arguments, user
/// stack, and sanitised RFLAGS (the same flag clearing the
/// SYSRET epilogue applies, plus IF so the retried process can
/// be preempted and woken by IRQs). Pure, so host tests cover
/// the retry frame; the switch itself is bare-metal-only.
fn linux_park_context(regs: &LinuxSyscallRegs, user_rsp: u64) -> CpuContext {
    let rflags = linux_sanitise_sysret_rflags(regs.r11);
    CpuContext {
        r15: regs.r15,
        r14: regs.r14,
        r13: regs.r13,
        r12: regs.r12,
        r11: regs.r11,
        r10: regs.r10,
        r9: regs.r9,
        r8: regs.r8,
        rdi: regs.rdi,
        rsi: regs.rsi,
        rbp: regs.rbp,
        rdx: regs.rdx,
        rcx: regs.rcx,
        rbx: regs.rbx,
        rax: regs.rax,
        rip: regs.rcx - 2,
        cs: USER_CODE_SELECTOR,
        rflags,
        rsp: user_rsp,
        ss: USER_DATA_SELECTOR,
    }
}

/// Saved context for a `vfork` parent parked until its child
/// execve's or exits (D71): resume at the SYSCALL return address
/// itself — not two bytes before it — with RAX holding the child
/// PID, so the parent observes a completed `vfork` return and
/// can never re-execute the instruction and fork a second child.
/// Every other register, the user stack, and the sanitised
/// RFLAGS are exactly as the SYSRET epilogue would leave them;
/// RCX/R11 carry the return address and the raw saved flags the
/// SYSCALL instruction clobbered them with. Pure, so host tests
/// cover the resume frame; the switch itself is bare-metal-only.
fn linux_park_resume_context(
    regs: &LinuxSyscallRegs,
    user_rsp: u64,
    result_rax: u64,
) -> CpuContext {
    CpuContext {
        r15: regs.r15,
        r14: regs.r14,
        r13: regs.r13,
        r12: regs.r12,
        r11: regs.r11,
        r10: regs.r10,
        r9: regs.r9,
        r8: regs.r8,
        rdi: regs.rdi,
        rsi: regs.rsi,
        rbp: regs.rbp,
        rdx: regs.rdx,
        rcx: regs.rcx,
        rbx: regs.rbx,
        rax: result_rax,
        rip: regs.rcx,
        cs: USER_CODE_SELECTOR,
        rflags: linux_sanitise_sysret_rflags(regs.r11),
        rsp: user_rsp,
        ss: USER_DATA_SELECTOR,
    }
}

/// Child stack pointer for a D71 `clone`: a zero `stack`
/// argument inherits the parent's user RSP exactly as `fork`
/// does; a non-zero stack becomes the child's RSP verbatim
/// (Linux takes it as the top of the child's stack). It is
/// validated with the same range rule `fork` applies to the
/// inherited RSP — non-zero and below the user limit, with no
/// alignment requirement and no requirement that it name a
/// mapped page (a stack top is normally one past the last
/// mapped byte) — and anything else is EINVAL before any child
/// is created.
fn linux_clone_child_rsp(parent_rsp: u64, stack: u64) -> Result<u64, i64> {
    const USER_LIMIT: u64 = 0x0000_8000_0000_0000;
    if stack == 0 {
        Ok(parent_rsp)
    } else if stack < USER_LIMIT {
        Ok(stack)
    } else {
        Err(-22) // EINVAL
    }
}

/// Child FS base for a D71 `clone`: without `CLONE_SETTLS` the
/// parent's FS base is inherited exactly as `fork` does; with
/// it, the `tls` argument replaces it, validated with the same
/// user-range rule `arch_prctl(ARCH_SET_FS)` applies (below the
/// user limit, zero allowed), else EINVAL before any child is
/// created.
fn linux_clone_child_fs_base(
    parent_fs_base: u64,
    settls: bool,
    tls: u64,
) -> Result<u64, i64> {
    const USER_LIMIT: u64 = 0x0000_8000_0000_0000;
    if !settls {
        Ok(parent_fs_base)
    } else if tls < USER_LIMIT {
        Ok(tls)
    } else {
        Err(-22) // EINVAL
    }
}

/// Whether teardown must clear a stored `CLONE_CHILD_CLEARTID`
/// pointer (D71): only a non-zero pointer recorded at clone
/// time. A fork/vfork child and a clone without the flag store
/// zero and clear nothing, and `execve` zeroes the stored
/// pointer so a fresh image never has a stale address cleared
/// into it. The clear itself is best-effort at teardown (the
/// page may have been unmapped or made read-only since clone,
/// exactly the case Linux ignores a failed put_user for); there
/// is no futex wake yet.
fn linux_clear_child_tid_target(stored: u64) -> Option<u64> {
    if stored == 0 {
        None
    } else {
        Some(stored)
    }
}

/// D71 `clone` options beyond the fork-equivalent defaults,
/// already flag-parsed by `aera_linux_abi::parse_clone_flags`
/// and pointer-validated by the dispatcher where the parent's
/// address space is concerned (`CLONE_PARENT_SETTID` is written
/// by the dispatcher after a successful create, so it is not
/// carried here). `fork` and `vfork` use the default: inherited
/// stack and FS base, no tid pointers, `SIGCHLD` exit signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LinuxCloneOptions {
    /// Child stack top; 0 inherits the parent RSP.
    pub child_stack: u64,
    /// `CLONE_SETTLS` and its `tls` argument.
    pub settls: bool,
    pub tls: u64,
    /// `CLONE_CHILD_SETTID` target in the child's space.
    pub child_settid: Option<u64>,
    /// `CLONE_CHILD_CLEARTID` target stored in the child PCB;
    /// 0 stores nothing.
    pub child_cleartid: u64,
    /// Recorded exit signal: 0 or `SIGCHLD` (generated to the
    /// parent at child exit since D72).
    pub exit_signal: u64,
}

impl Default for LinuxCloneOptions {
    fn default() -> Self {
        Self {
            child_stack: 0,
            settls: false,
            tls: 0,
            child_settid: None,
            child_cleartid: 0,
            exit_signal: aera_linux_abi::LINUX_SIGCHLD,
        }
    }
}

/// Per-process Linux signal state (D72 first slice, D73
/// handler delivery): pending and blocked masks, one
/// disposition record per standard signal, the sender PID
/// recorded for each pending signal, and the stopped flag.
/// A disposition is `SIG_DFL`, `SIG_IGN`, or a validated
/// user handler with `SA_RESTORER` (D73;
/// `linux_validate_sigaction` decides at install time).
///
/// Invariant: a pending bit is set only while the signal
/// cannot currently be acted on (blocked, stopped, or a
/// caught signal awaiting its delivery point — the
/// syscall-return path for the running process, dispatch
/// for a Ready/parked one). Generation acts at once
/// otherwise, and unblocking/`SIGCONT`/`rt_sigaction`
/// re-scan the pending mask. Standard signals coalesce:
/// repeated generation while pending is one pending bit,
/// as on Linux, and the first recorded sender is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LinuxSignalState {
    pending: u64,
    blocked: u64,
    /// Indexed by signal number (1..=31 used); `SIG_DFL`,
    /// `SIG_IGN`, or a validated handler address (D73).
    handler: [u64; 32],
    flags: [u64; 32],
    restorer: [u64; 32],
    mask: [u64; 32],
    /// Sender PID recorded when the signal was queued
    /// (D73, for `siginfo.si_pid`); 0 when unknown. Kept
    /// with the pending bit and cleared on delivery.
    sender: [u64; 32],
    /// Stopped by a default-stop signal (D72 minimal job
    /// control): a Ready process with this set is never
    /// selected, a Blocked process keeps its wait reason and
    /// retries its syscall only after `SIGCONT`, and a
    /// self-stopped process additionally parks in
    /// `LinuxWaitReason::SignalStop`. There is no
    /// `WUNTRACED` reporting yet.
    stopped: bool,
}

impl LinuxSignalState {
    const fn new() -> Self {
        Self {
            pending: 0,
            blocked: 0,
            handler: [0; 32],
            flags: [0; 32],
            restorer: [0; 32],
            mask: [0; 32],
            sender: [0; 32],
            stopped: false,
        }
    }

    fn disposition(&self, signal: u64) -> aera_linux_abi::LinuxSigaction {
        let index = signal as usize;
        aera_linux_abi::LinuxSigaction {
            handler: self.handler[index],
            flags: self.flags[index],
            restorer: self.restorer[index],
            mask: self.mask[index],
        }
    }

    /// Whether terminated children are auto-reaped instead of
    /// retained as zombies: `SIGCHLD` disposition `SIG_IGN` or
    /// `SA_NOCLDWAIT`, as on Linux.
    fn sigchld_auto_reap(&self) -> bool {
        let index = aera_linux_abi::LINUX_SIGCHLD as usize;
        self.handler[index] == aera_linux_abi::LINUX_SIG_IGN
            || self.flags[index] & aera_linux_abi::LINUX_SA_NOCLDWAIT != 0
    }

    /// Child state at fork/clone/vfork (D72), per Linux: the
    /// blocked mask and every disposition are inherited, the
    /// pending set is empty (pending signals are not inherited
    /// — a `SIGINT` pending on the parent must not kill the
    /// child), and the child is not stopped.
    fn fork_child(&self) -> Self {
        let mut child = *self;
        child.pending = 0;
        child.sender = [0; 32];
        child.stopped = false;
        child
    }

    /// Image replacement at `execve` (D72), per Linux: the
    /// blocked mask and pending set are preserved, `SIG_IGN`
    /// dispositions (with their flags) stay ignored, and every
    /// other disposition resets to `SIG_DFL` with flags,
    /// restorer, and mask cleared — the caught-handler reset
    /// rule (D73 handlers included). The
    /// stopped flag is untouched: a stopped process cannot
    /// execve, so it is always clear here in practice.
    fn exec_reset(&mut self) {
        for signal in 1..=aera_linux_abi::LINUX_SIGNAL_MAX as usize {
            if self.handler[signal] != aera_linux_abi::LINUX_SIG_IGN {
                self.handler[signal] = aera_linux_abi::LINUX_SIG_DFL;
                self.flags[signal] = 0;
                self.restorer[signal] = 0;
                self.mask[signal] = 0;
            }
        }
    }
}

/// What generating (or newly unblocking) a signal does to its
/// target (D72, `Caught` added D73). `Terminate`/`Stop`
/// require caller action: teardown for another process, the
/// exit trampoline or a `SignalStop` park for the caller
/// itself. `Continue` means a stopped target resumed and its
/// pending mask must be re-scanned (a signal queued while
/// stopped now acts). `Caught` means the signal has a user
/// handler and is pending delivery at the target's next
/// delivery point (syscall return for the running process,
/// dispatch for a Ready/parked one, which the caller wakes);
/// the pending bit stays set until delivery commits, so
/// re-scanning is idempotent. `Pending`/`Discard` need
/// nothing further and never wake a parked target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinuxSignalAction {
    Discard,
    Pending,
    Terminate(u64),
    Stop,
    Continue,
    Caught(u64),
}

/// Outcome of syscall-return signal delivery (D73).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinuxSignalReturnOutcome {
    /// No caught signal deliverable (or handler nesting at
    /// the documented depth bound): return normally.
    None,
    /// Frame built; the syscall frame now enters the handler.
    Delivered,
    /// A deliverable handler's frame could not be written
    /// (bad user stack): terminate with `SIGSEGV`.
    FatalSegv,
}

/// Queue `signal` pending on `state`, recording `sender`
/// when the bit was not already set (coalescing keeps the
/// first sender, as the first instance is the one delivered).
fn linux_signal_queue(state: &mut LinuxSignalState, signal: u64, sender: u64) {
    let bit = aera_linux_abi::linux_signal_mask_bit(signal);
    if state.pending & bit == 0 {
        state.sender[signal as usize] = sender;
    }
    state.pending |= bit;
}

/// Generate `signal` (1..=31) on `state` with no recorded
/// sender; see `linux_signal_generate_from`. Production
/// callers always record a sender, so this is test-only.
#[cfg(test)]
fn linux_signal_generate(
    state: &mut LinuxSignalState,
    signal: u64,
) -> LinuxSignalAction {
    linux_signal_generate_from(state, signal, 0)
}

/// Generate `signal` (1..=31) on `state` from `sender`
/// (0 when unknown), mutating pending/stopped and returning
/// the action (D72, caught handlers D73). `SIGKILL` always
/// terminates, blocked or stopped. `SIGCONT` always resumes
/// a stopped process — even when blocked or ignored, as on
/// Linux — clears pending stop signals, and is then itself
/// delivered to a caught handler. A caught signal (any
/// default action, stop and default-ignore included) queues
/// pending and reports `Caught` when unblocked and not
/// stopped, `Pending` otherwise; delivery itself happens at
/// the target's delivery point. An explicit `SIG_IGN`
/// discards at once, even when blocked (so a later
/// `sigpending`, not yet implemented, would not report it; a
/// documented deviation). A default-ignore signal queues
/// while blocked and is discarded on unblock, as on Linux.
/// A default-stop signal queues while blocked, is discarded
/// when already stopped, and otherwise stops. A terminating
/// signal queues while blocked or stopped and otherwise
/// terminates with its signal wait status.
fn linux_signal_generate_from(
    state: &mut LinuxSignalState,
    signal: u64,
    sender: u64,
) -> LinuxSignalAction {
    use aera_linux_abi::LinuxSignalDefault;
    let bit = aera_linux_abi::linux_signal_mask_bit(signal);
    if signal == aera_linux_abi::LINUX_SIGKILL {
        state.pending &= !bit;
        return LinuxSignalAction::Terminate(signal);
    }
    let handler = state.handler[signal as usize];
    let caught = aera_linux_abi::linux_handler_is_caught(handler);
    if signal == aera_linux_abi::LINUX_SIGCONT {
        // Pending stop signals are cancelled by SIGCONT.
        for stop in [
            aera_linux_abi::LINUX_SIGSTOP,
            aera_linux_abi::LINUX_SIGTSTP,
            aera_linux_abi::LINUX_SIGTTIN,
            aera_linux_abi::LINUX_SIGTTOU,
        ] {
            state.pending &= !aera_linux_abi::linux_signal_mask_bit(stop);
        }
        let was_stopped = state.stopped;
        state.stopped = false;
        if caught {
            linux_signal_queue(state, signal, sender);
            if was_stopped {
                // Resume first; the caller re-scans and the
                // handler is delivered at dispatch.
                return LinuxSignalAction::Continue;
            }
            return if state.blocked & bit != 0 {
                LinuxSignalAction::Pending
            } else {
                LinuxSignalAction::Caught(signal)
            };
        }
        state.pending &= !bit;
        return if was_stopped {
            LinuxSignalAction::Continue
        } else {
            LinuxSignalAction::Discard
        };
    }
    if handler == aera_linux_abi::LINUX_SIG_IGN {
        state.pending &= !bit;
        return LinuxSignalAction::Discard;
    }
    let blocked = state.blocked & bit != 0;
    if caught {
        linux_signal_queue(state, signal, sender);
        return if blocked || state.stopped {
            LinuxSignalAction::Pending
        } else {
            LinuxSignalAction::Caught(signal)
        };
    }
    match aera_linux_abi::linux_signal_default(signal) {
        Some(LinuxSignalDefault::Ignore) => {
            if blocked {
                linux_signal_queue(state, signal, sender);
                LinuxSignalAction::Pending
            } else {
                state.pending &= !bit;
                LinuxSignalAction::Discard
            }
        }
        Some(LinuxSignalDefault::Stop) => {
            if state.stopped {
                state.pending &= !bit;
                LinuxSignalAction::Discard
            } else if blocked {
                linux_signal_queue(state, signal, sender);
                LinuxSignalAction::Pending
            } else {
                state.pending &= !bit;
                state.stopped = true;
                LinuxSignalAction::Stop
            }
        }
        // Continue is SIGCONT, handled above; it cannot reach
        // here, and treating it as Discard keeps this total.
        Some(LinuxSignalDefault::Continue) | None => {
            LinuxSignalAction::Discard
        }
        Some(
            LinuxSignalDefault::Terminate | LinuxSignalDefault::Core,
        ) => {
            if blocked || state.stopped {
                linux_signal_queue(state, signal, sender);
                LinuxSignalAction::Pending
            } else {
                state.pending &= !bit;
                LinuxSignalAction::Terminate(signal)
            }
        }
    }
}

/// Re-scan the pending mask after unblocking, `SIGCONT`, or a
/// disposition change (D72, caught handlers D73): discard
/// newly-ignorable signals and act on the lowest-numbered
/// newly-deliverable one. `Discard` means nothing actionable
/// remains. A caught signal reports `Caught` with its
/// pending bit left set — delivery at the syscall-return or
/// dispatch point commits it — while default actions commit
/// here. A signal pending on a stopped process stays queued
/// until `SIGCONT` (a stop signal pending on a stopped
/// process is discarded).
fn linux_signal_deliver_pending(
    state: &mut LinuxSignalState,
) -> LinuxSignalAction {
    use aera_linux_abi::LinuxSignalDefault;
    for signal in 1..=aera_linux_abi::LINUX_SIGNAL_MAX {
        let bit = aera_linux_abi::linux_signal_mask_bit(signal);
        if state.pending & bit == 0 || state.blocked & bit != 0 {
            continue;
        }
        let handler = state.handler[signal as usize];
        if handler == aera_linux_abi::LINUX_SIG_IGN {
            state.pending &= !bit;
            continue;
        }
        if aera_linux_abi::linux_handler_is_caught(handler) {
            if !state.stopped {
                return LinuxSignalAction::Caught(signal);
            }
            continue;
        }
        match aera_linux_abi::linux_signal_default(signal) {
            Some(LinuxSignalDefault::Ignore)
            | Some(LinuxSignalDefault::Continue)
            | None => {
                state.pending &= !bit;
            }
            Some(LinuxSignalDefault::Stop) => {
                state.pending &= !bit;
                if !state.stopped {
                    state.stopped = true;
                    return LinuxSignalAction::Stop;
                }
            }
            Some(
                LinuxSignalDefault::Terminate | LinuxSignalDefault::Core,
            ) => {
                if !state.stopped {
                    state.pending &= !bit;
                    return LinuxSignalAction::Terminate(signal);
                }
            }
        }
    }
    LinuxSignalAction::Discard
}

/// Lowest-numbered pending caught signal deliverable now
/// (D73): pending, unblocked, caught disposition, process
/// not stopped. This is the delivery-point selection; the
/// lowest number wins, as Linux delivers standard signals
/// in number order.
fn linux_signal_next_caught(state: &LinuxSignalState) -> Option<u64> {
    if state.stopped {
        return None;
    }
    (1..=aera_linux_abi::LINUX_SIGNAL_MAX).find(|&signal| {
        let bit = aera_linux_abi::linux_signal_mask_bit(signal);
        state.pending & bit != 0
            && state.blocked & bit == 0
            && aera_linux_abi::linux_handler_is_caught(
                state.handler[signal as usize],
            )
    })
}

/// One handler delivery, decided but not yet committed
/// (D73): everything frame construction needs. Peek/commit
/// are split so a frame that cannot be written (bad user
/// stack) leaves the pending bit and blocked mask untouched
/// instead of losing the signal or half-entering a handler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LinuxSignalDelivery {
    signal: u64,
    handler: u64,
    restorer: u64,
    flags: u64,
    sender: u64,
    /// Blocked mask before delivery; saved in the frame and
    /// restored by `rt_sigreturn`.
    saved_blocked: u64,
    /// Blocked mask while the handler runs: the saved mask
    /// plus `sa_mask`, plus the signal itself unless
    /// `SA_NODEFER`.
    handler_blocked: u64,
}

/// Decide the next handler delivery without mutating state
/// (D73), or `None` when no caught signal is deliverable.
fn linux_signal_peek_delivery(
    state: &LinuxSignalState,
) -> Option<LinuxSignalDelivery> {
    let signal = linux_signal_next_caught(state)?;
    let index = signal as usize;
    let flags = state.flags[index];
    let mut handler_blocked = state.blocked | state.mask[index];
    if flags & aera_linux_abi::LINUX_SA_NODEFER == 0 {
        handler_blocked |= aera_linux_abi::linux_signal_mask_bit(signal);
    }
    Some(LinuxSignalDelivery {
        signal,
        handler: state.handler[index],
        restorer: state.restorer[index],
        flags,
        sender: state.sender[index],
        saved_blocked: state.blocked,
        handler_blocked: aera_linux_abi::linux_sanitise_signal_mask(
            handler_blocked,
        ),
    })
}

/// Commit a delivery whose frame has been written (D73):
/// clear the pending bit and recorded sender, install the
/// handler blocked mask, and apply `SA_RESETHAND` (the
/// disposition resets to plain `SIG_DFL` before the handler
/// runs, as on Linux, so a second instance defaults).
fn linux_signal_commit_delivery(
    state: &mut LinuxSignalState,
    delivery: &LinuxSignalDelivery,
) {
    let index = delivery.signal as usize;
    state.pending &= !aera_linux_abi::linux_signal_mask_bit(delivery.signal);
    state.sender[index] = 0;
    state.blocked = delivery.handler_blocked;
    if delivery.flags & aera_linux_abi::LINUX_SA_RESETHAND != 0 {
        state.handler[index] = aera_linux_abi::LINUX_SIG_DFL;
        state.flags[index] = 0;
        state.restorer[index] = 0;
        state.mask[index] = 0;
    }
}

/// What a caught signal does to a syscall it interrupted
/// before completion (D73): the saved context the handler
/// returns to. `interrupted_rip` is the `syscall`
/// instruction itself and `syscall_number` its number (the
/// parked-retry context). With `SA_RESTART` the saved
/// context retries the instruction with its original number
/// and arguments, so the call re-decides after the handler
/// and cannot double-execute (nothing was transferred).
/// Without it the saved context resumes after the
/// instruction with `RAX == -EINTR`. A completed syscall is
/// not decided here: its result and return address are saved
/// verbatim whatever the flags say.
fn linux_signal_interrupted_outcome(
    flags: u64,
    interrupted_rip: u64,
    syscall_number: u64,
) -> (u64, u64) {
    if flags & aera_linux_abi::LINUX_SA_RESTART != 0 {
        (interrupted_rip, syscall_number)
    } else {
        (
            interrupted_rip + 2,
            (-(aera_linux_abi::LINUX_EINTR as i64)) as u64,
        )
    }
}

/// Apply one `rt_sigaction` to `state` (D72, handler
/// dispositions D73), returning the previous disposition and
/// any action the change makes deliverable. `signal`
/// outside 1..=31 is `EINVAL` (real-time signals are not
/// implemented), `SIGKILL`/`SIGSTOP` are `EINVAL` for any
/// new disposition, and the record itself must pass
/// `linux_validate_sigaction`: unknown flag bits and
/// `SA_ONSTACK` are `EINVAL` (never silently ignored), and
/// a handler requires `SA_RESTORER` with a user-range
/// restorer. A rejected record stores nothing. Installing
/// `SIG_IGN` discards a pending instance, as on Linux;
/// installing a handler for a pending unblocked signal
/// reports `Caught` for delivery on the syscall return.
/// `act == None` is a pure query.
fn linux_sigaction_apply(
    state: &mut LinuxSignalState,
    signal: i64,
    act: Option<aera_linux_abi::LinuxSigaction>,
) -> Result<(aera_linux_abi::LinuxSigaction, LinuxSignalAction), i64> {
    if signal < 1 || signal > aera_linux_abi::LINUX_SIGNAL_MAX as i64 {
        return Err(-22); // EINVAL
    }
    let signal = signal as u64;
    let old = state.disposition(signal);
    let Some(act) = act else {
        return Ok((old, LinuxSignalAction::Discard));
    };
    if signal == aera_linux_abi::LINUX_SIGKILL
        || signal == aera_linux_abi::LINUX_SIGSTOP
    {
        return Err(-22); // EINVAL: cannot be caught, blocked, or ignored
    }
    aera_linux_abi::linux_validate_sigaction(&act).map_err(|errno| -(errno as i64))?;
    let index = signal as usize;
    state.handler[index] = act.handler;
    state.flags[index] = act.flags;
    state.restorer[index] = act.restorer;
    state.mask[index] = aera_linux_abi::linux_sanitise_signal_mask(act.mask);
    if act.handler == aera_linux_abi::LINUX_SIG_IGN {
        state.pending &= !aera_linux_abi::linux_signal_mask_bit(signal);
    }
    let action = linux_signal_deliver_pending(state);
    Ok((old, action))
}

/// Apply one `rt_sigprocmask` to `state` (D72), returning the
/// previous blocked mask and any action unblocking makes
/// deliverable (a pending terminating signal kills the caller
/// before the syscall returns, a pending stop signal stops
/// it, as on Linux). `how` is validated only when a set is
/// given, as on Linux; `SIGKILL`/`SIGSTOP` bits in the set
/// are silently cleared.
fn linux_sigprocmask_apply(
    state: &mut LinuxSignalState,
    how: i64,
    set: Option<u64>,
) -> Result<(u64, LinuxSignalAction), i64> {
    let old = state.blocked;
    let Some(set) = set else {
        return Ok((old, LinuxSignalAction::Discard));
    };
    let set = aera_linux_abi::linux_sanitise_signal_mask(set);
    state.blocked = match how as u64 {
        aera_linux_abi::LINUX_SIG_BLOCK => old | set,
        aera_linux_abi::LINUX_SIG_UNBLOCK => old & !set,
        aera_linux_abi::LINUX_SIG_SETMASK => set,
        _ => return Err(-22), // EINVAL
    };
    let action = linux_signal_deliver_pending(state);
    Ok((old, action))
}

/// Which process a `kill(pid, signal)` names (D72).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinuxKillDecision {
    /// A live process (the caller itself included).
    Target(u64),
    /// A zombie: it exists, so `kill` succeeds and the signal
    /// is discarded, as on Linux.
    Zombie(u64),
}

/// Decide a `kill(pid, signal)` against a table snapshot
/// (D72). The signal is validated first (`EINVAL` outside
/// 0..=31; real-time signals are not implemented), then the
/// target form: only `pid > 0` is supported. `pid == 0` and
/// `pid < -1` name process groups and `pid == -1` broadcasts;
/// AERA has no process groups, so all three are `EINVAL`
/// rather than signalling a wrong set of processes. An
/// unknown PID (or one mid-teardown) is `ESRCH`. There is no
/// permission check: AERA is a single-user system and every
/// process may signal every other, so `EPERM` never occurs.
fn linux_kill_decision(
    records: &[Option<LinuxChildRecord>; MAX_PROCESSES],
    pid: i64,
    signal: i64,
) -> Result<LinuxKillDecision, i64> {
    if signal < 0 || signal > aera_linux_abi::LINUX_SIGNAL_MAX as i64 {
        return Err(-22); // EINVAL
    }
    if pid <= 0 {
        return Err(-22); // EINVAL: no process groups / broadcast
    }
    for record in records.iter().flatten() {
        if record.pid == pid as u64 {
            return match record.state {
                ProcessState::Ready
                | ProcessState::Running
                | ProcessState::Blocked => Ok(LinuxKillDecision::Target(record.pid)),
                ProcessState::Zombie => Ok(LinuxKillDecision::Zombie(record.pid)),
                ProcessState::Terminated => Err(-3), // ESRCH
            };
        }
    }
    Err(-3) // ESRCH
}

/// Decide a `wait4(requested, ..., options)` for `parent_pid`
/// against a table snapshot (D69). `requested > 0` waits for that
/// specific child, `requested == -1` for any child; process-group
/// forms (`0`, `< -1`) are EINVAL because AERA has no process
/// groups yet. `status_writable`/`rusage_writable` carry the
/// dispatcher's user-pointer validation (true for a null or
/// validated pointer): when a zombie would be reaped and either
/// is false the result is EFAULT and nothing is reaped, while
/// ECHILD/WNOHANG/Park outcomes ignore the pointers, as on
/// Linux. No matching child — none at all, a PID that is not
/// this parent's child, or one already reaped — is ECHILD. A
/// matching live child with no zombie is `StillRunning` under
/// `WNOHANG` and `Park` without it (D70): the caller blocks in
/// `ChildWait` and retries when a matching child zombifies,
/// retiring the D67/D69 EAGAIN deviation. A
/// terminated-but-not-zombie entry is mid-teardown and matches
/// nothing. When several zombies match, the lowest slot is
/// reaped first, deterministically.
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
            Ok(LinuxWaitDecision::Park)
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
    /// D70 parked Linux syscall wait reason; `None` unless this
    /// process is Blocked in a blocking wait4/pipe/console call.
    /// A fork child and a fresh execve image start with `None`
    /// (construction / explicit clear), and teardown clears it.
    linux_wait: LinuxWaitReason,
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
    /// D71 recorded clone exit signal (0 or SIGCHLD; fork/vfork
    /// children and loader-created processes record SIGCHLD).
    /// Since D72 it is honoured at exit: SIGCHLD is generated
    /// to the parent, 0 generates nothing; zombie retention
    /// for wait4 applies either way (unless the parent
    /// auto-reaps via SIG_IGN/SA_NOCLDWAIT).
    linux_exit_signal: u64,
    /// D71 `CLONE_CHILD_CLEARTID` target in this process's own
    /// address space, cleared at teardown before that space is
    /// destroyed. Zero when clone did not record one (fork and
    /// vfork children never inherit the parent's pointer, as on
    /// Linux); `execve` zeroes it for the fresh image.
    linux_clear_child_tid: u64,
    /// D72 per-process signal state: pending/blocked masks,
    /// dispositions, stopped flag. Inherited at
    /// fork/clone/vfork with pending cleared, reset by the
    /// execve rules, and cleared at teardown so a retained
    /// zombie holds no signal state.
    linux_signals: LinuxSignalState,
    /// D73 kernel-side FPU/SIMD preservation across handler
    /// delivery: each delivery pushes the interrupted image
    /// here and `rt_sigreturn` pops it back, so the handler
    /// sees the interrupted state, its own SIMD use cannot
    /// leak into the resumed context, and no user-supplied
    /// XSAVE image is ever restored. Bounded nesting: at
    /// depth 4 a further caught signal stays pending until
    /// a handler returns (documented limit). A fork child
    /// starts empty (it is not inside a handler delivery of
    /// its own), `execve` clears it, teardown clears it.
    linux_signal_fpu_stack: [crate::fpu::FpuState; 4],
    linux_signal_fpu_depth: usize,
    /// D73: this process was woken from a parked retry
    /// syscall (wait4/pipe/console) by a caught signal, so
    /// its saved context is the interrupted `syscall`
    /// instruction and delivery must decide `EINTR` versus
    /// `SA_RESTART` retry. Cleared on delivery, `execve`,
    /// and teardown; never set for a resume park
    /// (vfork/SignalStop), whose syscall already completed.
    linux_signal_interrupted_syscall: bool,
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
            linux_wait: LinuxWaitReason::None,
            linux_mmap_cursor: 0x1000_0000,
            linux_brk: 0x3000_0000,
            linux_fs_base: 0,
            linux_fds,
            linux_cwd: LinuxCwd::root(),
            linux_exit_status: None,
            linux_exit_signal: aera_linux_abi::LINUX_SIGCHLD,
            linux_clear_child_tid: 0,
            linux_signals: LinuxSignalState::new(),
            linux_signal_fpu_stack: [crate::fpu::FpuState::zeroed(); 4],
            linux_signal_fpu_depth: 0,
            linux_signal_interrupted_syscall: false,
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
        self.linux_wait = LinuxWaitReason::None;
        // D72: teardown ends all signal state. Clearing the
        // stopped flag and pending mask here means a retained
        // zombie is never mistaken for a stopped live process
        // and a reused slot starts from the constructor state.
        self.linux_signals = LinuxSignalState::new();
        self.linux_signal_fpu_depth = 0;
        self.linux_signal_interrupted_syscall = false;
        crate::virtio_gpu::release_owner_surfaces(self.pid)?;
        // Shared TheLevel resources are independent of private address-space
        // frames and must be reclaimed through their own ownership manager.
        crate::thelevel_resources::release_owner(self.pid)?;
        // D71 CLONE_CHILD_CLEARTID: clear the recorded tid word
        // in this process's own space before it is destroyed.
        // Best-effort, as on Linux: the page may have been
        // unmapped or protected since clone, and a failed clear
        // must not block teardown. No futex wake exists yet, so
        // a waiter on the word is not woken (documented limit).
        if let Some(target) = linux_clear_child_tid_target(self.linux_clear_child_tid) {
            if self.address_space.write_user_i32(target, 0).is_err() {
                crate::kprintln!(
                    "[LINUX-ABI] WARN: PID {} clear_child_tid {:#x} could not be cleared at teardown.",
                    self.pid, target
                );
            }
            self.linux_clear_child_tid = 0;
        }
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
            // D70: at most one wait mechanism armed, and an armed
            // Linux wait reason only on a Blocked process. The
            // discriminant was just validated, so reading `state`
            // as the enum is sound here.
            if !linux_blocked_wait_valid(
                process.state,
                process.sleep_armed,
                process.ipc_wait_armed,
                process.linux_wait,
            ) {
                crate::kprintln!(
                    "[PCB-TRACE] WAIT-CORRUPT phase={} slot={} pid={} raw_state={} sleep={} ipc={} linux_wait={:?}",
                    phase,
                    slot,
                    process.pid,
                    raw_state,
                    process.sleep_armed,
                    process.ipc_wait_armed,
                    process.linux_wait
                );
                return Err("Process table contains inconsistent blocked wait state");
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
        // A fresh image is not parked in any syscall (D70): the
        // running process cannot hold an armed wait, and clearing
        // it here keeps that invariant explicit across execve.
        process.linux_wait = LinuxWaitReason::None;
        // A fresh image records no clear_child_tid (D71): the
        // pointer named the old image's memory, and clearing a
        // stale address into the new image at teardown would
        // corrupt it. set_tid_address would record a new one.
        process.linux_clear_child_tid = 0;
        // D72 signal rules across execve: blocked mask and
        // pending set preserved, SIG_IGN dispositions stay
        // ignored, every other disposition resets to SIG_DFL
        // (the caught-handler reset rule). See
        // LinuxSignalState::exec_reset.
        process.linux_signals.exec_reset();
        // A fresh image is inside no handler: the FPU stash
        // and interrupted-syscall marker name the old image's
        // delivery and must not leak into the new one (D73).
        process.linux_signal_fpu_depth = 0;
        process.linux_signal_interrupted_syscall = false;
        let parent_pid = process.parent_pid;
        // Pipe ends closed by execve may be the last of their kind:
        // collect their ids so parked counterparts can be woken
        // (EOF/EPIPE) once the descriptors are gone (D70).
        let mut cloexec_pipe_ids = [0u64; LINUX_FD_CAPACITY];
        for (index, entry) in process.linux_fds.iter().enumerate() {
            if let Some(descriptor) = entry {
                if descriptor.cloexec
                    && matches!(
                        descriptor.kind,
                        LinuxFdKind::PipeRead | LinuxFdKind::PipeWrite
                    )
                {
                    cloexec_pipe_ids[index] = descriptor.pipe_id;
                }
            }
        }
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
        for pipe_id in cloexec_pipe_ids {
            if pipe_id != 0 {
                self.wake_pipe_counterparts_after_close(pipe_id);
            }
        }
        // D71: a successful execve releases a vfork parent
        // parked on this child. This runs only after the image
        // replacement has committed; every failure path above
        // returns before it, so a failed execve leaves the
        // parent parked, as on Linux.
        self.wake_linux_waiters(LinuxWakeEvent::ChildExec {
            parent_pid,
            child_pid: pid,
        });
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

    pub(crate) fn linux_read_current(
        &mut self,
        fd: u64,
        buffer: &mut [u8],
    ) -> Result<LinuxIoResult, i64> {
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
            // Pipe read (D67, blocking since D70): buffered bytes
            // return at once; an empty pipe is EOF (0) when no
            // write end remains in any process; otherwise a
            // blocking reader parks until data is written or the
            // last write end closes, and only O_NONBLOCK is
            // EAGAIN, as on Linux.
            if !descriptor.readable
                || !Self::validate_linux_descriptor(pid, &descriptor, abi::CapRights::READ)
            {
                return Err(-9);
            }
            if buffer.is_empty() {
                return Ok(LinuxIoResult::Bytes(0));
            }
            let (_, writers) = self.linux_pipe_end_counts(descriptor.pipe_id);
            let count = crate::pipe::with_pipe(descriptor.pipe_id, |pipe| {
                pipe.read_into(buffer)
            })
            .ok_or(-5)?; // EIO: descriptor references a freed pipe
            return match linux_pipe_read_decision(count, writers, descriptor.nonblock) {
                LinuxPipeIoDecision::Bytes(count) => {
                    // Freed space may unblock a parked writer.
                    self.wake_linux_waiters(LinuxWakeEvent::PipeSpace {
                        pipe_id: descriptor.pipe_id,
                    });
                    Ok(LinuxIoResult::Bytes(count))
                }
                LinuxPipeIoDecision::Eof => Ok(LinuxIoResult::Bytes(0)),
                LinuxPipeIoDecision::Again => Err(-11), // EAGAIN
                // D73: never park with a caught signal
                // deliverable; the call transferred nothing,
                // so it interrupts (EINTR/SA_RESTART).
                LinuxPipeIoDecision::Park if self.linux_current_caught_pending() => {
                    Ok(LinuxIoResult::Interrupted)
                }
                LinuxPipeIoDecision::Park => Ok(LinuxIoResult::Park(
                    LinuxWaitReason::PipeRead {
                        pipe_id: descriptor.pipe_id,
                    },
                )),
                LinuxPipeIoDecision::Epipe => Err(-5), // unreachable for reads
            };
        }
        if descriptor.kind == LinuxFdKind::Stdio {
            // Console stdin (D66): readable stdio descriptors (fd 0 and
            // its duplicates) read canonical lines from the keyboard
            // queue; writable ones (stdout/stderr) stay EBADF. An empty
            // buffer succeeds without consuming input, as on Linux.
            // WouldBlock parks a blocking reader (D70, replacing
            // the D66 dispatcher sti;hlt wait so other processes
            // run while input is awaited) and is EAGAIN only
            // under O_NONBLOCK.
            if !descriptor.readable {
                return Err(-9);
            }
            if buffer.is_empty() {
                return Ok(LinuxIoResult::Bytes(0));
            }
            let mut interrupts = 0usize;
            let read = crate::console::with_console_input(|console| {
                while let Some(event) = crate::keyboard::next_event() {
                    let echo = console.feed_event(event);
                    if echo == crate::console::ConsoleEcho::Interrupt {
                        interrupts += 1;
                    }
                    echo_console(echo);
                }
                console.read_into(buffer)
            });
            // D72: Ctrl-C generates SIGINT to the reading
            // process. There is no foreground process group,
            // so the reader is the only sound target: a
            // process that never reads stdin is never
            // interrupted by Ctrl-C, and Ctrl-C typed while
            // nobody reads is delivered to the next reader
            // when it drains the queue (documented
            // deviations). The line discipline already
            // discarded the edited line and echoed ^C, as
            // D66. Default disposition terminates the reader
            // instead of returning input; SIG_IGN discards
            // the signal and the read proceeds; blocked
            // queues it pending and the read proceeds; a
            // caught handler interrupts a blocking read
            // (EINTR/SA_RESTART, D73) or runs after bytes
            // already read are returned. Repeated Ctrl-C in
            // one drain coalesces into one generation.
            if interrupts != 0 {
                let action = {
                    let process = self.get_mut(pid).ok_or(-3i64)?;
                    linux_signal_generate_from(
                        &mut process.linux_signals,
                        aera_linux_abi::LINUX_SIGINT,
                        pid,
                    )
                };
                if let LinuxSignalAction::Terminate(signal) = action {
                    return Ok(LinuxIoResult::SignalTerminate(signal));
                }
            }
            return match read {
                crate::console::ConsoleRead::Bytes(count) => {
                    Ok(LinuxIoResult::Bytes(count))
                }
                crate::console::ConsoleRead::Eof => Ok(LinuxIoResult::Bytes(0)),
                crate::console::ConsoleRead::WouldBlock => {
                    match linux_console_read_decision(descriptor.nonblock) {
                        // D73: a caught SIGINT (or any caught
                        // signal deliverable now) interrupts a
                        // blocking console read instead of
                        // parking through the handler. Under
                        // O_NONBLOCK the read is EAGAIN and the
                        // handler still runs on the return path.
                        LinuxPipeIoDecision::Park
                            if self.linux_current_caught_pending() =>
                        {
                            Ok(LinuxIoResult::Interrupted)
                        }
                        LinuxPipeIoDecision::Park => Ok(LinuxIoResult::Park(
                            LinuxWaitReason::ConsoleRead,
                        )),
                        _ => Err(-11), // EAGAIN
                    }
                }
            };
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
        Ok(LinuxIoResult::Bytes(count))
    }

    pub(crate) fn linux_write_current(
        &mut self,
        fd: u64,
        buffer: &[u8],
    ) -> Result<LinuxIoResult, i64> {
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
            // Pipe write (D67, blocking since D70): SIGPIPE and
            // EPIPE when no read end remains in any process
            // (D72: default disposition terminates the writer
            // with the SIGPIPE wait status; SIG_IGN or blocked
            // returns EPIPE, queued pending when blocked).
            // Writes of at most PIPE_BUF
            // are atomic; larger writes are partial when space
            // runs out. A write that cannot land parks a blocking
            // writer until space frees or the last read end
            // closes, and is EAGAIN only under O_NONBLOCK, as on
            // Linux. A zero-length write succeeds even with no
            // readers, as on Linux. The dispatcher stages at most
            // PIPE_BUF bytes per call, so a parked write retries
            // whole and never reports a partial count for data it
            // has not yet buffered.
            if !descriptor.writable
                || !Self::validate_linux_descriptor(pid, &descriptor, abi::CapRights::WRITE)
            {
                return Err(-9);
            }
            if buffer.is_empty() {
                return Ok(LinuxIoResult::Bytes(0));
            }
            let (readers, _) = self.linux_pipe_end_counts(descriptor.pipe_id);
            if readers == 0 {
                // D72 SIGPIPE generation: no bytes were
                // buffered, so terminating here cannot
                // double-execute a parked write that woke to
                // find its readers gone; it dies (or sees
                // EPIPE) exactly once.
                let action = {
                    let process = self.get_mut(pid).ok_or(-3i64)?;
                    linux_signal_generate_from(
                        &mut process.linux_signals,
                        aera_linux_abi::LINUX_SIGPIPE,
                        pid,
                    )
                };
                if let LinuxSignalAction::Terminate(signal) = action {
                    return Ok(LinuxIoResult::SignalTerminate(signal));
                }
                return Err(-32); // EPIPE
            }
            let landed = crate::pipe::with_pipe(descriptor.pipe_id, |pipe| {
                pipe.write_from(buffer)
            })
            .ok_or(-5)?; // EIO: descriptor references a freed pipe
            return match linux_pipe_write_decision(landed, readers, descriptor.nonblock) {
                LinuxPipeIoDecision::Bytes(count) => {
                    // New data may unblock a parked reader.
                    self.wake_linux_waiters(LinuxWakeEvent::PipeData {
                        pipe_id: descriptor.pipe_id,
                    });
                    Ok(LinuxIoResult::Bytes(count))
                }
                LinuxPipeIoDecision::Epipe => Err(-32), // EPIPE
                LinuxPipeIoDecision::Again => Err(-11), // EAGAIN
                LinuxPipeIoDecision::Park if self.linux_current_caught_pending() => {
                    Ok(LinuxIoResult::Interrupted)
                }
                LinuxPipeIoDecision::Park => Ok(LinuxIoResult::Park(
                    LinuxWaitReason::PipeWrite {
                        pipe_id: descriptor.pipe_id,
                    },
                )),
                LinuxPipeIoDecision::Eof => Err(-5), // unreachable for writes
            };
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
        Ok(LinuxIoResult::Bytes(count))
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
        let mut replaced_pipe_id = 0u64;
        {
            let process = self.get_mut(pid).ok_or(-3i64)?;
            if let Some(previous) = process.linux_fds[slot].take() {
                if matches!(
                    previous.kind,
                    LinuxFdKind::PipeRead | LinuxFdKind::PipeWrite
                ) {
                    replaced_pipe_id = previous.pipe_id;
                }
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
        }
        // Replacing the last end of a pipe wakes its parked
        // counterpart for EOF/EPIPE (D70). When the duplicate
        // itself is an end of the same pipe the counts still
        // include it, so no spurious close wake fires.
        if replaced_pipe_id != 0 {
            self.wake_pipe_counterparts_after_close(replaced_pipe_id);
        }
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
        let descriptor = {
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
            descriptor
        };
        // Closing the last end of a pipe wakes its parked
        // counterpart for EOF/EPIPE (D70).
        if matches!(
            descriptor.kind,
            LinuxFdKind::PipeRead | LinuxFdKind::PipeWrite
        ) {
            self.wake_pipe_counterparts_after_close(descriptor.pipe_id);
        }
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

    /// Linux `rt_sigaction` (D72, handlers D73): query
    /// and/or replace the caller's disposition for one
    /// standard signal. The dispatcher validated
    /// `sigsetsize == 8` and both user pointers before this
    /// call, so a bad pointer is `EFAULT` with nothing
    /// changed. `SIG_DFL`/`SIG_IGN` and validated handler
    /// dispositions (`SA_RESTORER` required) are accepted;
    /// anything else is `EINVAL` and never stored. Returns
    /// the previous disposition and the action any
    /// newly-deliverable pending signal requires of the
    /// caller itself (`Terminate`/`Stop`/`Caught`), which
    /// the dispatcher performs before returning to Ring 3.
    pub(crate) fn linux_sigaction_current(
        &mut self,
        signal: i64,
        act: Option<aera_linux_abi::LinuxSigaction>,
    ) -> Result<
        (aera_linux_abi::LinuxSigaction, LinuxSignalAction),
        i64,
    > {
        let pid = self.current_pid.ok_or(-3i64)?; // ESRCH
        let process = self.get_mut(pid).ok_or(-3i64)?;
        linux_sigaction_apply(&mut process.linux_signals, signal, act)
    }

    /// Linux `rt_sigprocmask` (D72): query and/or change the
    /// caller's blocked mask. Pointer/`sigsetsize` validation
    /// is the dispatcher's, before any change. Unblocking a
    /// pending terminating/stop signal returns that action for
    /// the dispatcher to perform on the caller before the
    /// syscall returns, as Linux delivers on the return path.
    pub(crate) fn linux_sigprocmask_current(
        &mut self,
        how: i64,
        set: Option<u64>,
    ) -> Result<(u64, LinuxSignalAction), i64> {
        let pid = self.current_pid.ok_or(-3i64)?; // ESRCH
        let process = self.get_mut(pid).ok_or(-3i64)?;
        linux_sigprocmask_apply(&mut process.linux_signals, how, set)
    }

    /// Wake a parked process for a caught signal (D73): a
    /// blocking wait4/pipe/console park is interrupted (the
    /// saved context is the `syscall` instruction, marked so
    /// delivery decides `EINTR` versus `SA_RESTART` retry), a
    /// SignalStop resume park is stopped-gated above and a
    /// vfork parent is deliberately not woken (its suspension
    /// until child execve/exit is the vfork contract; the
    /// handler is delivered at dispatch once it resumes),
    /// and a native sleep/IPC wait
    /// wakes early (IPC retries its instruction after the
    /// handler; sleep returns early). A Ready or Running
    /// process needs no wake — dispatch or the syscall-return
    /// path delivers — and a stopped process is never woken:
    /// the signal stays pending until `SIGCONT`, as on Linux.
    /// Clearing the wait here, under the manager lock at
    /// generation time, is what makes the wakeup unlosable:
    /// a later counterpart event finds no wait to wake and
    /// the handler runs first, exactly once.
    fn linux_wake_for_caught_signal(&mut self, pid: u64) {
        let Some(process) = self.get_mut(pid) else {
            return;
        };
        if process.linux_signals.stopped
            || process.state != ProcessState::Blocked
        {
            return;
        }
        match process.linux_wait {
            LinuxWaitReason::ChildWait { .. }
            | LinuxWaitReason::PipeRead { .. }
            | LinuxWaitReason::PipeWrite { .. }
            | LinuxWaitReason::ConsoleRead => {
                process.linux_wait = LinuxWaitReason::None;
                process.linux_signal_interrupted_syscall = true;
                process.state = ProcessState::Ready;
                LINUX_PARK_WAKEUPS.fetch_add(1, Ordering::AcqRel);
            }
            // VforkWait: leave pending until the child
            // execve's or exits. SignalStop is unreachable
            // here (stopped-gated above) and likewise waits
            // for SIGCONT.
            LinuxWaitReason::VforkWait { .. }
            | LinuxWaitReason::SignalStop => {}
            LinuxWaitReason::None => {
                if process.sleep_armed {
                    process.sleep_armed = false;
                    process.state = ProcessState::Ready;
                } else if process.ipc_wait_armed {
                    process.ipc_wait_armed = false;
                    process.ipc_wait_object = 0;
                    process.state = ProcessState::Ready;
                }
            }
        }
    }

    /// Whether the current process has a caught signal
    /// deliverable now (D73), consulted where a blocking
    /// call would otherwise park: parking with a deliverable
    /// handler pending would sleep through it.
    fn linux_current_caught_pending(&self) -> bool {
        self.current_pid
            .and_then(|pid| self.get(pid))
            .is_some_and(|process| {
                linux_signal_next_caught(&process.linux_signals).is_some()
            })
    }

    /// Build the `rt_sigframe` for `delivery` below the
    /// interrupted stack pointer in the target's own address
    /// space (D73), returning the frame address. Nothing is
    /// committed on failure: the caller leaves the signal
    /// pending (dispatch) or force-kills with `SIGSEGV`
    /// (syscall return), never entering a handler on a torn
    /// or kernel-resident frame.
    fn linux_write_signal_frame(
        process: &ProcessControlBlock,
        delivery: &LinuxSignalDelivery,
        context: &aera_linux_abi::LinuxSignalContext,
    ) -> Result<u64, ()> {
        // The handler and restorer must name mapped user
        // executable pages at delivery time (mappings may
        // have changed since install). Entering an unmapped
        // handler would fault in Ring 3, and AERA does not
        // yet generate synchronous fault signals, so delivery
        // fails cleanly here instead: SIGSEGV on the syscall
        // return path, pending at dispatch.
        let root = process.address_space_root();
        for entry in [delivery.handler, delivery.restorer] {
            match crate::paging::inspect_root(root, entry) {
                Some(mapping) if mapping.user && mapping.executable => {}
                _ => return Err(()),
            }
        }
        let frame_address =
            aera_linux_abi::linux_rt_sigframe_address(context.rsp).ok_or(())?;
        let mut frame = [0u8; aera_linux_abi::LINUX_RT_SIGFRAME_SIZE];
        aera_linux_abi::linux_encode_rt_sigframe(
            delivery.signal,
            delivery.sender,
            delivery.restorer,
            context,
            &mut frame,
        );
        process
            .address_space
            .write_user_bytes(frame_address, &frame)
            .map_err(|_| ())?;
        Ok(frame_address)
    }

    /// Deliver a pending caught signal at dispatch (D73):
    /// every path that returns a process to Ring 3 goes
    /// through `mark_running`, so a signal generated to a
    /// Ready, parked-woken, or preempted process is delivered
    /// here on its saved context — the preemption/interrupt
    /// return delivery point — before it executes another
    /// user instruction. The interrupted FPU image is the
    /// PCB's, stashed for `rt_sigreturn`. A frame that cannot
    /// be written, or a full FPU stash (handler nesting
    /// depth 4), leaves the signal pending for the next
    /// delivery point rather than crashing the dispatch.
    fn linux_deliver_signal_at_dispatch(&mut self, pid: u64) {
        let Some(process) = self.get_mut(pid) else {
            return;
        };
        let Some(delivery) = linux_signal_peek_delivery(&process.linux_signals)
        else {
            return;
        };
        if process.linux_signal_fpu_depth >= process.linux_signal_fpu_stack.len()
        {
            return;
        }
        let saved = process.context;
        let mut context = aera_linux_abi::LinuxSignalContext {
            r8: saved.r8,
            r9: saved.r9,
            r10: saved.r10,
            r11: saved.r11,
            r12: saved.r12,
            r13: saved.r13,
            r14: saved.r14,
            r15: saved.r15,
            rdi: saved.rdi,
            rsi: saved.rsi,
            rbp: saved.rbp,
            rbx: saved.rbx,
            rdx: saved.rdx,
            rax: saved.rax,
            rcx: saved.rcx,
            rsp: saved.rsp,
            rip: saved.rip,
            rflags: saved.rflags,
            blocked_mask: delivery.saved_blocked,
        };
        if process.linux_signal_interrupted_syscall {
            let (rip, rax) = linux_signal_interrupted_outcome(
                delivery.flags,
                saved.rip,
                saved.rax,
            );
            context.rip = rip;
            context.rax = rax;
        }
        let frame_address =
            match Self::linux_write_signal_frame(process, &delivery, &context) {
                Ok(address) => address,
                Err(()) => return,
            };
        linux_signal_commit_delivery(&mut process.linux_signals, &delivery);
        let depth = process.linux_signal_fpu_depth;
        process.linux_signal_fpu_stack[depth] = process.fpu_state;
        process.linux_signal_fpu_depth = depth + 1;
        process.linux_signal_interrupted_syscall = false;
        process.context = CpuContext {
            rdi: delivery.signal,
            rsi: frame_address + aera_linux_abi::LINUX_SIGFRAME_OFF_SIGINFO as u64,
            rdx: frame_address + aera_linux_abi::LINUX_SIGFRAME_OFF_UCONTEXT as u64,
            rax: 0,
            rcx: delivery.handler,
            r11: aera_linux_abi::linux_sanitise_signal_rflags(saved.rflags),
            rip: delivery.handler,
            cs: USER_CODE_SELECTOR,
            rflags: aera_linux_abi::linux_sanitise_signal_rflags(saved.rflags),
            rsp: frame_address,
            ss: USER_DATA_SELECTOR,
            ..saved
        };
    }

    /// Deliver a pending caught signal on the Linux
    /// syscall-return path (D73): the running process's own
    /// delivery point, covering self-`kill`, unblocking,
    /// installing a handler for a pending signal, `SIGPIPE`/
    /// `SIGINT` generation, a `SIGCHLD` generated to the
    /// caller by its own `kill`/`wait4`, and the next pending
    /// signal after `rt_sigreturn`. `result_rax` is the
    /// completed syscall's result, saved verbatim;
    /// `interrupted_syscall` carries the syscall number when
    /// the call transferred nothing and would have parked, so
    /// delivery decides `EINTR` versus `SA_RESTART` retry
    /// (`regs.rcx` is the return address, two bytes past the
    /// instruction). On delivery `regs`/`user_rsp` are
    /// redirected to the handler and the interrupted FPU
    /// image (the entry scratch save) is stashed for
    /// `rt_sigreturn`; the exit stub restores that same image
    /// into the handler. A frame that cannot be written is
    /// `FatalSegv`: the dispatcher terminates the process
    /// with `SIGSEGV`, as Linux force-kills a process whose
    /// signal frame cannot be built, instead of returning to
    /// user code as if the handler had run.
    pub(crate) fn linux_deliver_signal_on_syscall_return(
        &mut self,
        regs: &mut LinuxSyscallRegs,
        user_rsp: &mut u64,
        result_rax: u64,
        interrupted_syscall: Option<u64>,
    ) -> LinuxSignalReturnOutcome {
        let Some(pid) = self.current_pid else {
            return LinuxSignalReturnOutcome::None;
        };
        let Some(process) = self.get_mut(pid) else {
            return LinuxSignalReturnOutcome::None;
        };
        let Some(delivery) = linux_signal_peek_delivery(&process.linux_signals)
        else {
            return LinuxSignalReturnOutcome::None;
        };
        if process.linux_signal_fpu_depth >= process.linux_signal_fpu_stack.len()
        {
            return LinuxSignalReturnOutcome::None;
        }
        let fpu_scratch = match crate::cpu::interrupt_fpu_scratch_ptr() {
            Ok(scratch) => scratch,
            Err(_) => return LinuxSignalReturnOutcome::None,
        };
        let (rip, rax) = match interrupted_syscall {
            Some(number) if regs.rcx >= 2 => {
                linux_signal_interrupted_outcome(delivery.flags, regs.rcx - 2, number)
            }
            _ => (regs.rcx, result_rax),
        };
        let context = aera_linux_abi::LinuxSignalContext {
            r8: regs.r8,
            r9: regs.r9,
            r10: regs.r10,
            r11: regs.r11,
            r12: regs.r12,
            r13: regs.r13,
            r14: regs.r14,
            r15: regs.r15,
            rdi: regs.rdi,
            rsi: regs.rsi,
            rbp: regs.rbp,
            rbx: regs.rbx,
            rdx: regs.rdx,
            rax,
            rcx: regs.rcx,
            rsp: *user_rsp,
            rip,
            rflags: regs.r11,
            blocked_mask: delivery.saved_blocked,
        };
        let frame_address =
            match Self::linux_write_signal_frame(process, &delivery, &context) {
                Ok(address) => address,
                Err(()) => return LinuxSignalReturnOutcome::FatalSegv,
            };
        linux_signal_commit_delivery(&mut process.linux_signals, &delivery);
        let depth = process.linux_signal_fpu_depth;
        process.linux_signal_fpu_stack[depth] = unsafe { core::ptr::read(fpu_scratch) };
        process.linux_signal_fpu_depth = depth + 1;
        process.linux_signal_interrupted_syscall = false;
        regs.rdi = delivery.signal;
        regs.rsi = frame_address + aera_linux_abi::LINUX_SIGFRAME_OFF_SIGINFO as u64;
        regs.rdx = frame_address + aera_linux_abi::LINUX_SIGFRAME_OFF_UCONTEXT as u64;
        regs.rax = 0;
        regs.rcx = delivery.handler;
        regs.r11 = aera_linux_abi::linux_sanitise_signal_rflags(regs.r11);
        *user_rsp = frame_address;
        LinuxSignalReturnOutcome::Delivered
    }

    /// `rt_sigreturn` (D73): read the frame at `user_rsp - 8`
    /// (the restorer is entered with RSP just past the
    /// pretcode slot, as on Linux), validate it through
    /// `linux_decode_rt_sigframe`, restore the blocked mask
    /// it carries, and pop the kernel-side FPU stash into
    /// the entry scratch image the exit stub restores. The
    /// dispatcher installs the returned registers/RIP/RSP.
    /// Any failure — unreadable frame, kernel-range RIP/RSP —
    /// is `Err`, and the dispatcher terminates the process
    /// with `SIGSEGV` semantics rather than resuming a
    /// forged context. A sigreturn with no matching delivery
    /// (forged, or after `siglongjmp` abandoned the handler)
    /// still restores the validated frame; only the FPU pop
    /// is skipped when the stash is empty.
    pub(crate) fn linux_sigreturn_current(
        &mut self,
        user_rsp: u64,
    ) -> Result<aera_linux_abi::LinuxSignalContext, ()> {
        let pid = self.current_pid.ok_or(())?;
        let process = self.get_mut(pid).ok_or(())?;
        let frame_address = user_rsp.checked_sub(8).filter(|&a| a != 0).ok_or(())?;
        let mut frame = [0u8; aera_linux_abi::LINUX_RT_SIGFRAME_SIZE];
        process
            .address_space
            .read_user_bytes(frame_address, &mut frame)
            .map_err(|_| ())?;
        let context = aera_linux_abi::linux_decode_rt_sigframe(&frame)
            .map_err(|_| ())?;
        // Beyond the range validation in decode, the resumed
        // RIP must name a mapped user executable page and
        // the resumed stack must be writable at RSP - 8, or
        // the first instruction/push faults in Ring 3 where
        // no synchronous fault signal exists yet.
        let root = process.address_space_root();
        match crate::paging::inspect_root(root, context.rip) {
            Some(mapping) if mapping.user && mapping.executable => {}
            _ => return Err(()),
        }
        if context.rsp < 8 {
            return Err(());
        }
        match crate::paging::inspect_root(root, context.rsp - 8) {
            Some(mapping) if mapping.user && mapping.writable => {}
            _ => return Err(()),
        }
        process.linux_signals.blocked = context.blocked_mask;
        process.linux_signal_interrupted_syscall = false;
        if process.linux_signal_fpu_depth != 0 {
            process.linux_signal_fpu_depth -= 1;
            let depth = process.linux_signal_fpu_depth;
            let image = process.linux_signal_fpu_stack[depth];
            if let Ok(scratch) = crate::cpu::interrupt_fpu_scratch_ptr() {
                unsafe {
                    core::ptr::write(scratch, image);
                }
            }
        }
        Ok(context)
    }

    /// Record a signal-death wait status for the caller (D72),
    /// called by the dispatcher before the exit trampoline so
    /// the retained zombie reports `WIFSIGNALED`/`WTERMSIG`.
    /// Signal death runs no D53 lifecycle finalizers, exactly
    /// as Linux runs no `atexit` handlers on a signal death.
    pub(crate) fn linux_record_signal_exit_current(
        &mut self,
        signal: u64,
    ) -> Result<(), i64> {
        let pid = self.current_pid.ok_or(-3i64)?; // ESRCH
        let process = self.get_mut(pid).ok_or(-3i64)?;
        process.linux_exit_status =
            Some(aera_linux_abi::encode_wait_signal_status(signal));
        Ok(())
    }

    /// Terminate another process by signal (D72): record the
    /// signal wait status, tear the process down (address
    /// space, descriptors, capabilities — waking pipe
    /// counterparts and any `vfork` parent), then retain it
    /// as a zombie for its parent's `wait4` or free it, which
    /// also generates the recorded exit signal (`SIGCHLD`)
    /// to the parent. The target may be Ready, parked in any
    /// wait, sleeping, IPC-blocked, or stopped; teardown
    /// clears every wait mechanism and the stopped flag, and
    /// a zombie/terminated process is never schedulable, so
    /// no wakeup can resurrect it. A teardown failure is
    /// `EAGAIN`, logged by the teardown path itself.
    fn linux_terminate_by_signal(
        &mut self,
        pid: u64,
        signal: u64,
    ) -> Result<(), i64> {
        {
            let process = self.get_mut(pid).ok_or(-3i64)?; // ESRCH
            process.linux_exit_status =
                Some(aera_linux_abi::encode_wait_signal_status(signal));
        }
        crate::kprintln!(
            "[LINUX-ABI] PID {} terminated by signal {}.",
            pid, signal
        );
        self.terminate(pid).map_err(|_| -11i64)?; // EAGAIN
        self.linux_retain_zombie_or_reap(pid)
            .map_err(|_| -11i64)?;
        Ok(())
    }

    /// Linux `kill` (D72 first slice): `pid > 0` only, signal
    /// 0..=31 (0 is the existence check). Process-group and
    /// broadcast forms are `EINVAL` (no process groups), an
    /// unknown PID is `ESRCH`, a zombie exists and discards
    /// the signal, and there is no `EPERM`: AERA is
    /// single-user, so any process may signal any other,
    /// including itself and PID 1 (there is no init
    /// protection). A terminating signal to another process
    /// tears it down here and retains its zombie; a stop
    /// signal sets its stopped flag (a parked target keeps
    /// its wait reason and retries only after `SIGCONT`);
    /// `SIGCONT` resumes it and then acts on any signal
    /// queued while it was stopped. Blocked, ignored, and
    /// default-ignore signals never wake a parked target; a
    /// caught signal wakes it for handler delivery at
    /// dispatch, interrupting its blocking syscall with
    /// `EINTR` or retrying it under `SA_RESTART` (D73).
    /// Self-termination, self-stop, and self-caught are
    /// returned for the dispatcher to perform (exit
    /// trampoline / `SignalStop` park / syscall-return
    /// handler delivery).
    pub(crate) fn linux_kill_current(
        &mut self,
        pid: i64,
        signal: i64,
    ) -> Result<LinuxSignalAction, i64> {
        let caller_pid = self.current_pid.ok_or(-3i64)?; // ESRCH
        let records = self.linux_child_records();
        let target = match linux_kill_decision(&records, pid, signal)? {
            LinuxKillDecision::Zombie(_) => {
                return Ok(LinuxSignalAction::Discard);
            }
            LinuxKillDecision::Target(target) => target,
        };
        if signal == 0 {
            return Ok(LinuxSignalAction::Discard);
        }
        let signal = signal as u64;
        let action = {
            let process = self.get_mut(target).ok_or(-3i64)?;
            linux_signal_generate_from(
                &mut process.linux_signals,
                signal,
                caller_pid,
            )
        };
        if target == caller_pid {
            // Terminate/Stop are the dispatcher's to perform;
            // Continue cannot occur (a running caller is not
            // stopped), Pending/Discard need nothing.
            return Ok(action);
        }
        match action {
            LinuxSignalAction::Terminate(signal) => {
                self.linux_terminate_by_signal(target, signal)?;
            }
            LinuxSignalAction::Continue => {
                // Release a self-stop park first, then act on
                // whatever was queued while stopped (a pending
                // terminating signal now kills the target, a
                // pending caught signal wakes it for handler
                // delivery at dispatch; a pending stop signal
                // was already cancelled by SIGCONT generation).
                self.wake_linux_waiters(LinuxWakeEvent::SignalContinue {
                    pid: target,
                });
                let pending_action = {
                    let process = self.get_mut(target).ok_or(-3i64)?;
                    linux_signal_deliver_pending(&mut process.linux_signals)
                };
                match pending_action {
                    LinuxSignalAction::Terminate(signal) => {
                        self.linux_terminate_by_signal(target, signal)?;
                    }
                    LinuxSignalAction::Caught(_) => {
                        self.linux_wake_for_caught_signal(target);
                    }
                    _ => {}
                }
            }
            LinuxSignalAction::Caught(_) => {
                // D73: wake a parked target so the handler is
                // delivered at dispatch and its blocking
                // syscall decides EINTR versus SA_RESTART.
                self.linux_wake_for_caught_signal(target);
            }
            LinuxSignalAction::Stop
            | LinuxSignalAction::Pending
            | LinuxSignalAction::Discard => {}
        }
        Ok(LinuxSignalAction::Discard)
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
    /// actually be reaped, so ECHILD/WNOHANG-0/Park outcomes are
    /// unaffected by a bad pointer, as on Linux. Returns
    /// `Reaped` on reap (slot freed), `StillRunning` for WNOHANG
    /// with a live child (return 0), `Park` for a blocking wait
    /// with only live children (D70: the dispatcher parks the
    /// caller in `ChildWait` and the syscall retries when a
    /// matching child zombifies), and ECHILD when no matching
    /// child exists. Since D72 the child's exit also
    /// generates SIGCHLD to this parent (unless the recorded
    /// exit signal is 0), and a SIG_IGN/SA_NOCLDWAIT parent
    /// auto-reaps, so its wait4 is ECHILD.
    pub(crate) fn linux_wait4_current(
        &mut self,
        requested: i64,
        options: u64,
        status_writable: bool,
        rusage_writable: bool,
    ) -> Result<LinuxWait4Outcome, i64> {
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
            LinuxWaitDecision::StillRunning => Ok(LinuxWait4Outcome::StillRunning),
            // D73: a deliverable caught signal interrupts a
            // blocking wait instead of parking through it;
            // no zombie is reaped either way.
            LinuxWaitDecision::Park if self.linux_current_caught_pending() => {
                Ok(LinuxWait4Outcome::Interrupted)
            }
            LinuxWaitDecision::Park => Ok(LinuxWait4Outcome::Park),
            LinuxWaitDecision::Reap { slot, pid, status } => {
                self.clear_slot(slot);
                crate::kprintln!(
                    "[LINUX-ABI] wait4: PID {} reaped zombie child PID {} (status {:#x}).",
                    parent_pid, pid, status
                );
                Ok(LinuxWait4Outcome::Reaped { pid, status })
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
        let (parent_pid, exit_signal) = {
            let process = self
                .get(pid)
                .ok_or("Exiting process disappeared before zombie decision")?;
            (process.parent_pid, process.linux_exit_signal)
        };
        // D72: a parent whose SIGCHLD disposition is SIG_IGN
        // or SA_NOCLDWAIT auto-reaps, as on Linux: no zombie
        // is retained and a later wait4 is ECHILD. A
        // 0-exit-signal clone child is still retained
        // otherwise (the D71 deviation stands: no exit status
        // is silently lost, and wait4 here reaps it).
        let parent_auto_reaps = self
            .get(parent_pid)
            .is_some_and(|parent| parent.linux_signals.sigchld_auto_reap());
        let retained = linux_retain_as_zombie(&records, pid, parent_pid)
            && !parent_auto_reaps;
        // D72: honour the recorded exit signal. SIGCHLD is
        // generated to a live parent (discarded under
        // SIG_DFL/SIG_IGN, queued while blocked, delivered
        // to a caught handler since D73); 0 generates
        // nothing.
        if exit_signal == aera_linux_abi::LINUX_SIGCHLD
            && linux_retain_as_zombie(&records, pid, parent_pid)
        {
            let action = self.get_mut(parent_pid).map(|parent| {
                linux_signal_generate_from(
                    &mut parent.linux_signals,
                    aera_linux_abi::LINUX_SIGCHLD,
                    pid,
                )
            });
            // D73: a caught SIGCHLD wakes a parked parent for
            // handler delivery (EINTR/SA_RESTART on its
            // blocking call). The ChildZombie wake below then
            // finds no wait to release; under SA_RESTART the
            // retried wait4 reaps, without it the zombie stays
            // for a later wait, as on Linux.
            if let Some(LinuxSignalAction::Caught(_)) = action {
                self.linux_wake_for_caught_signal(parent_pid);
            }
        }
        if retained {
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
            // D70: wake a parent parked in blocking wait4 for this
            // child (any-child or this PID). The wake is issued
            // only after the zombie state is published, so the
            // retried wait4 reaps instead of seeing mid-teardown.
            self.wake_linux_waiters(LinuxWakeEvent::ChildZombie {
                parent_pid,
                child_pid: pid,
            });
            Ok(true)
        } else {
            // No live parent to retain for, or the parent
            // auto-reaps (D72 SIG_IGN/SA_NOCLDWAIT): still
            // issue the teardown wake so a vfork parent can
            // never be left parked on a child whose slot is
            // about to be freed (terminate normally woke it
            // already; a wake with no matching waiter is a
            // no-op), and the ChildZombie wake so a parent
            // parked in wait4 retries and sees ECHILD instead
            // of sleeping through an auto-reaped child.
            self.wake_linux_waiters(LinuxWakeEvent::ChildTeardown {
                parent_pid,
                child_pid: pid,
            });
            self.wake_linux_waiters(LinuxWakeEvent::ChildZombie {
                parent_pid,
                child_pid: pid,
            });
            self.reap(pid)?;
            Ok(false)
        }
    }

    /// Linux `fork` (D68): duplicate the current process with
    /// the fork-equivalent defaults. See `linux_clone_current`.
    pub(crate) fn linux_fork_current(
        &mut self,
        registers: &LinuxForkRegisters,
        return_rip: u64,
        rflags: u64,
        user_rsp: u64,
    ) -> Result<u64, i64> {
        self.linux_clone_inner(
            "fork",
            registers,
            return_rip,
            rflags,
            user_rsp,
            &LinuxCloneOptions::default(),
        )
    }

    /// Linux `vfork` child creation (D71): identical deep-copy
    /// child to `fork` — deliberately not a shared address space
    /// (see the D71 doc) — after which the dispatcher parks the
    /// parent in `VforkWait` until this child execve's or exits.
    pub(crate) fn linux_vfork_current(
        &mut self,
        registers: &LinuxForkRegisters,
        return_rip: u64,
        rflags: u64,
        user_rsp: u64,
    ) -> Result<u64, i64> {
        self.linux_clone_inner(
            "vfork",
            registers,
            return_rip,
            rflags,
            user_rsp,
            &LinuxCloneOptions::default(),
        )
    }

    /// Linux `clone` (D71 fork-equivalent first slice): the
    /// flag-parsed `options` select the child stack, FS base,
    /// child tid pointers, and recorded exit signal; everything
    /// else is exactly `fork`. Sharing/thread/namespace flags
    /// were already rejected EINVAL by the flag parser.
    pub(crate) fn linux_clone_current(
        &mut self,
        registers: &LinuxForkRegisters,
        return_rip: u64,
        rflags: u64,
        user_rsp: u64,
        options: &LinuxCloneOptions,
    ) -> Result<u64, i64> {
        self.linux_clone_inner("clone", registers, return_rip, rflags, user_rsp, options)
    }

    /// Shared child creation for `fork` (D68), `clone`, and
    /// `vfork` (D71). The child gets a deep-copied address space
    /// (no copy-on-write, no shared VM), an exact descriptor-
    /// table copy with fresh capabilities (shared
    /// object_id/pipe_id, so file offsets and pipe ends are
    /// shared with the parent), the parent's cwd, brk, mmap
    /// cursor, FPU image, and lifecycle-exit state, and resumes
    /// at the parent's SYSCALL return address with RAX 0; the
    /// parent returns the child PID. `options` may override the
    /// child stack pointer (clone `stack`) and FS base
    /// (`CLONE_SETTLS`), record a `CLONE_CHILD_CLEARTID` target
    /// and exit signal in the child PCB, and request a
    /// `CLONE_CHILD_SETTID` write into the child's copied space
    /// before publication. The child is published Ready in a
    /// free process-table slot with its own kernel stack, so
    /// the existing scheduler dispatches it like any process
    /// (mark_running restores its FS base; activation installs
    /// its CR3; the ISR FPU restore reads its PCB image). A
    /// child never inherits an armed wait, a clear_child_tid
    /// pointer, or an exit status.
    ///
    /// FPU: the syscall entry stub XSAVE/FXSAVEs the live user
    /// extended state into the per-CPU scratch image before
    /// dispatch, so the child copies that live image, not the
    /// parent's stale PCB image from its last context switch.
    ///
    /// requires_scheduler_service is false for the child: that
    /// flag gates the two-process scheduler benchmark acceptance
    /// check at exit (ticks/dispatches/preemptions), and a
    /// short-lived child must neither fail that gate nor be
    /// counted by it, exactly like the exempt service processes.
    ///
    /// Errors, with no partial child ever published and nothing
    /// leaked: no current process ESRCH, a full process table or
    /// exhausted PID space EAGAIN (decided before allocating), a
    /// non-user return address, inherited stack pointer, clone
    /// stack, or `CLONE_SETTLS` base EINVAL, a
    /// `CLONE_CHILD_SETTID` pointer that is not writable user
    /// memory EFAULT (validated against the parent before the
    /// copy, so no child is created; the write into the copy is
    /// revalidated and a failure there destroys the unpublished
    /// copy), capability exhaustion EMFILE (as in dup/pipe2;
    /// already-granted child capabilities are revoked), and
    /// address-space copy failure ENOMEM (granted capabilities
    /// revoked, partial space destroyed inside
    /// duplicate_user_half). Since D69 a child exit is retained
    /// as a zombie (status recorded, slot held) until this
    /// parent reaps it with wait4, so a table full of unreaped
    /// zombies is the same EAGAIN as a table full of live
    /// processes; that holds for clone/vfork children exactly
    /// as for fork children, whatever exit signal was recorded.
    fn linux_clone_inner(
        &mut self,
        kind: &'static str,
        registers: &LinuxForkRegisters,
        return_rip: u64,
        rflags: u64,
        user_rsp: u64,
        options: &LinuxCloneOptions,
    ) -> Result<u64, i64> {
        const USER_LIMIT: u64 = 0x0000_8000_0000_0000;
        if self.audit_table("clone-before").is_err() {
            return Err(-11); // EAGAIN: table invariant failure, allocate nothing
        }
        let parent_pid = self.current_pid.ok_or(-3i64)?; // ESRCH
        if user_rsp == 0 || user_rsp >= USER_LIMIT || return_rip >= USER_LIMIT {
            // The child resumes through IRETQ; a non-canonical or
            // kernel-range RIP/RSP would fault in the kernel return
            // path instead of in the child. Linux would fault the
            // child on first use; rejecting here keeps the failure
            // in the parent's return.
            return Err(-22); // EINVAL
        }
        // Clone overrides are validated before anything is
        // allocated, so a bad stack/FS base/tid pointer creates
        // no child and leaks nothing.
        let child_rsp = linux_clone_child_rsp(user_rsp, options.child_stack)?;
        let mut occupied = [false; MAX_PROCESSES];
        for (index, entry) in self.processes.iter().enumerate() {
            occupied[index] = entry.is_some();
        }
        let slot = linux_free_process_slot(&occupied).ok_or(-11i64)?; // EAGAIN: table full
        let child_pid = self.next_pid;
        let next_pid = child_pid.checked_add(1).ok_or(-11i64)?; // EAGAIN: PID space
        // Snapshot every inherited field before allocating
        // anything, and validate the child-settid pointer
        // against the parent's space: the deep copy replicates
        // leaf flags exactly, so a range writable here is
        // writable at the same address in the child.
        let (mut child_fds, cwd, brk, mmap_cursor, parent_fs_base, lifecycle_exit, child_signals) = {
            let parent = self.get(parent_pid).ok_or(-3i64)?;
            if let Some(target) = options.child_settid {
                if !parent
                    .address_space
                    .user_range_writable(target, core::mem::size_of::<i32>())
                {
                    return Err(-14); // EFAULT: no child created
                }
            }
            (
                linux_inherit_descriptors(&parent.linux_fds),
                parent.linux_cwd,
                parent.linux_brk,
                parent.linux_mmap_cursor,
                parent.linux_fs_base,
                parent.linux_lifecycle_exit,
                // D72: blocked mask and dispositions inherited,
                // pending cleared, child not stopped.
                parent.linux_signals.fork_child(),
            )
        };
        let fs_base =
            linux_clone_child_fs_base(parent_fs_base, options.settls, options.tls)?;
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
        let mut child_space = {
            let Some(parent) = self.get(parent_pid) else {
                crate::capability::revoke_owner(child_pid);
                return Err(-3); // ESRCH
            };
            match parent.address_space.duplicate_user_half() {
                Ok(space) => space,
                Err(error) => {
                    crate::kprintln!(
                        "[LINUX-ABI] {} address-space copy failed for PID {}: {}",
                        kind, parent_pid, error
                    );
                    crate::capability::revoke_owner(child_pid);
                    return Err(-12); // ENOMEM
                }
            }
        };
        // CLONE_CHILD_SETTID: write the child PID into the
        // child's own copied space before publication, through
        // the HHDM with full page validation. The parent-range
        // check above makes failure here unreachable in
        // practice; if it happens anyway the unpublished copy is
        // destroyed and no child exists, never a half-set tid.
        if let Some(target) = options.child_settid {
            if child_space.write_user_i32(target, child_pid as i32).is_err() {
                if let Err(error) = child_space.destroy_inactive() {
                    crate::kprintln!(
                        "[LINUX-ABI] WARN: clone child-settid rollback failed: {}",
                        error
                    );
                }
                crate::capability::revoke_owner(child_pid);
                return Err(-14); // EFAULT
            }
        }
        // Publish the child Ready in its own slot/kernel stack.
        // Scheduler counters start at zero and sleep/IPC/Linux
        // wait state is cleared by construction (the child never
        // inherits an armed wait); the parent keeps running.
        reset_process_kernel_stack(slot);
        let mut child = ProcessControlBlock::new(
            child_pid,
            slot,
            child_space,
            return_rip,
            child_rsp,
        );
        child.parent_pid = parent_pid;
        child.context = linux_fork_child_context(registers, return_rip, rflags, child_rsp);
        child.requires_scheduler_service = false;
        child.fpu_state = fpu_state;
        child.linux_mmap_cursor = mmap_cursor;
        child.linux_brk = brk;
        child.linux_fs_base = fs_base;
        child.linux_fds = child_fds;
        child.linux_cwd = cwd;
        child.linux_lifecycle_exit = lifecycle_exit;
        child.linux_exit_signal = options.exit_signal;
        child.linux_clear_child_tid = options.child_cleartid;
        child.linux_signals = child_signals;
        self.processes[slot] = Some(child);
        self.next_pid = next_pid;
        if let Err(error) = self.audit_table("clone-after") {
            crate::kprintln!("[PCB-TRACE] CLONE audit failed: {}", error);
        }
        crate::kprintln!(
            "[LINUX-ABI] {}: parent PID {} -> child PID {} (slot {}).",
            kind, parent_pid, child_pid, slot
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
        // D72 defence in depth: selection already skips stopped
        // processes; never dispatch one even if a caller named
        // it directly.
        if process.linux_signals.stopped {
            return Err("Stopped process cannot be scheduled until SIGCONT");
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
        // D73: dispatch is the delivery point for a caught
        // signal generated while this process was Ready,
        // parked, or preempted. Every Ring-3 return path
        // selects through here, so the handler frame is built
        // on the saved context before another user instruction
        // executes; a signal generated to the running process
        // is delivered on its syscall return instead.
        self.linux_deliver_signal_at_dispatch(pid);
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

    /// Wake every process parked for a matching Linux wait reason
    /// (D70): clear its reason and move it Blocked -> Ready so
    /// the scheduler dispatches it to retry its syscall. Returns
    /// how many woke. Callers hold the manager lock (syscall
    /// dispatch, exit cleanup, or IRQ0 sleep scan), the same
    /// discipline as `wake_ipc_waiter`/`wake_expired`.
    fn wake_linux_waiters(&mut self, event: LinuxWakeEvent) -> usize {
        let mut awakened = 0usize;
        for entry in self.processes.iter_mut() {
            let Some(process) = entry.as_mut() else {
                continue;
            };
            if process.state == ProcessState::Blocked
                && linux_wait_wakes(process.pid, process.linux_wait, event)
            {
                process.linux_wait = LinuxWaitReason::None;
                process.state = ProcessState::Ready;
                awakened += 1;
            }
        }
        if awakened != 0 {
            LINUX_PARK_WAKEUPS.fetch_add(awakened, Ordering::AcqRel);
        }
        awakened
    }

    /// After a pipe end closes (close, dup replacement, execve
    /// CLOEXEC, teardown), wake parked counterparts only when
    /// that was the last end of its kind (D70): readers for EOF
    /// when no writers remain, writers for EPIPE when no readers
    /// remain. Counts are derived from the descriptor tables, so
    /// this is exact after any removal path.
    fn wake_pipe_counterparts_after_close(&mut self, pipe_id: u64) {
        let (readers, writers) = self.linux_pipe_end_counts(pipe_id);
        if writers == 0 {
            self.wake_linux_waiters(LinuxWakeEvent::PipeWritersClosed { pipe_id });
        }
        if readers == 0 {
            self.wake_linux_waiters(LinuxWakeEvent::PipeReadersClosed { pipe_id });
        }
    }

    /// True when any process is Blocked on an armed wait (sleep,
    /// IPC, or D70 Linux parking): the exit path idles for such
    /// waiters instead of declaring the workload drained.
    pub fn has_blocked_waiters(&self) -> bool {
        self.processes.iter().flatten().any(|process| {
            process.state == ProcessState::Blocked
                && (process.sleep_armed
                    || process.ipc_wait_armed
                    || process.linux_wait != LinuxWaitReason::None)
        })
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

        let parent_pid = process.parent_pid;
        process.destroy_address_space()?;
        // Teardown closed every descriptor, pipe ends included:
        // wake parked pipe counterparts whose last counterpart
        // end just closed (D70 EOF/EPIPE). ChildWait wake is
        // deliberately not issued here; it follows zombie
        // retention in `linux_retain_zombie_or_reap`, so a woken
        // parent never retries against a mid-teardown child.
        for pipe_id in crate::pipe::live_pipe_ids().into_iter().flatten() {
            self.wake_pipe_counterparts_after_close(pipe_id);
        }
        // D71: teardown releases a vfork parent parked on this
        // child, whether the child exited normally (exit cleanup
        // reaches terminate first) or was terminated
        // kernel-internally. The parent resumes after its vfork
        // with the child PID; it does not retry, so waking
        // before zombie retention publishes the zombie is safe
        // (a following wait4 parks in ChildWait if needed).
        self.wake_linux_waiters(LinuxWakeEvent::ChildTeardown {
            parent_pid,
            child_pid: pid,
        });
        Ok(())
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
            // D72: a stopped Ready process is never selected
            // until SIGCONT clears the flag.
            if raw_state == ProcessState::Ready as u8 && !process.linux_signals.stopped {
                return Some(process.pid);
            }
        }
        None
    }

    pub fn next_ready_after(&self, current_pid: u64) -> Option<u64> {
        let current_slot = self.slot_index(current_pid)?;
        self.next_ready_after_slot(current_slot)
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
                // D72: stopped processes are skipped, as in
                // first_ready, until SIGCONT resumes them.
                if raw_state == ProcessState::Ready as u8 && !process.linux_signals.stopped {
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
    let awakened = with_process_manager(|manager| {
        let mut awakened = manager.wake_expired(now);
        // D70 console parking: keyboard IRQ1 only queues events
        // (its top half takes no locks), so the timer scan wakes
        // parked console readers once input is queued. The
        // retried read drains the queue into the line discipline
        // and re-parks if the line is still incomplete.
        if crate::keyboard::pending_events() != 0 {
            awakened += manager.wake_linux_waiters(LinuxWakeEvent::ConsoleInput);
        }
        awakened
    })?;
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

pub(crate) fn linux_park_summary() -> (usize, usize) {
    (
        LINUX_PARK_CALLS.load(Ordering::Acquire),
        LINUX_PARK_WAKEUPS.load(Ordering::Acquire),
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


/// Park the current Linux process in a blocking syscall (D70)
/// and switch to the next Ready process, or to the idle context
/// when none is runnable. This never returns on success: the
/// parked context retries the `syscall` instruction when woken
/// (see `linux_park_context`), re-deciding the whole call, so
/// data/space/EOF/EPIPE/zombie conditions are all re-checked on
/// retry. It returns an error string only when validation fails
/// before anything is mutated, letting the dispatcher fall back
/// to EAGAIN instead of parking on a corrupt frame.
///
/// Lost-wakeup discipline: the caller decided to park and calls
/// this inside one Linux syscall dispatch with IF clear (SYSCALL
/// FMASK) on the single BSP, so no counterpart process or IRQ
/// can produce the awaited event between the decision and
/// arming the wait under the manager lock here. Wake events are
/// issued under the same manager lock by the counterpart
/// syscall, exit cleanup, or the IRQ0 scan (console input).
///
/// The SYSCALL entry stub is abandoned, exactly as the exit path
/// abandons it: the live FPU image is first copied from the
/// entry scratch slot into the PCB and the scratch depth popped,
/// so the next entry/IRQ reuses the slot cleanly and the parked
/// process resumes with its own extended state via the normal
/// interrupt-frame restore selection.
pub(crate) fn park_linux_syscall(
    regs: &LinuxSyscallRegs,
    reason: LinuxWaitReason,
) -> &'static str {
    park_linux_syscall_inner(regs, reason, None)
}

/// Park the current Linux process until a counterpart event
/// wakes it, resuming *after* the syscall with `result_rax` in
/// RAX instead of retrying the instruction (D71 `vfork`: the
/// child already exists, so a retry would fork again; the
/// parent must observe the completed return value, the child
/// PID). Never returns on success; returns an error string only
/// when validation fails before anything is mutated, letting
/// the dispatcher degrade to returning the child PID unparked —
/// the child exists either way, so that is the safe fallback.
/// Lost-wakeup discipline is the same as `park_linux_syscall`:
/// the child was published and this park arms inside one
/// syscall dispatch with IF clear, so the child cannot execve
/// or exit before the wait is armed.
pub(crate) fn park_linux_syscall_resume(
    regs: &LinuxSyscallRegs,
    reason: LinuxWaitReason,
    result_rax: u64,
) -> &'static str {
    park_linux_syscall_inner(regs, reason, Some(result_rax))
}

fn park_linux_syscall_inner(
    regs: &LinuxSyscallRegs,
    reason: LinuxWaitReason,
    resume_rax: Option<u64>,
) -> &'static str {
    const USER_LIMIT: u64 = 0x0000_8000_0000_0000;
    let user_rsp = crate::cpu::linux_user_rsp();
    // A retry park resumes at rcx - 2, a resume park at rcx
    // itself; both need a user-range return address.
    let return_rip_valid = match resume_rax {
        None => regs.rcx >= 2 && regs.rcx < USER_LIMIT,
        Some(_) => regs.rcx != 0 && regs.rcx < USER_LIMIT,
    };
    if reason == LinuxWaitReason::None
        || !return_rip_valid
        || user_rsp == 0
        || user_rsp >= USER_LIMIT
    {
        return "Blocking Linux syscall has an invalid user frame or wait reason";
    }
    // The entry stub saved the live FPU image in the scratch
    // slot; without it the parked process would lose SIMD state.
    let fpu_scratch = match crate::cpu::interrupt_fpu_scratch_ptr() {
        Ok(scratch) => scratch,
        Err(_) => return "Blocking Linux syscall has no live FPU scratch image",
    };
    crate::timer::reset_quantum();

    // Once the caller is detached there is no frame to return
    // EAGAIN to: errors past that commit point are fatal, like
    // execve's replacement-CR3 failure, never a half-parked
    // process left marked Blocked while still current.
    let committed = core::cell::Cell::new(false);
    let result = with_process_manager(
        |manager| -> Result<(*mut ExceptionFrame, bool), &'static str> {
            manager.audit_table("linux-park-before")?;
            let current_pid = manager
                .current_pid()
                .ok_or("Blocking Linux syscall has no current process")?;
            let next_pid = manager.next_ready_after(current_pid);
            {
                let current = manager
                    .get_mut(current_pid)
                    .ok_or("Blocking Linux process disappeared")?;
                if current.state != ProcessState::Running
                    || current.linux_wait != LinuxWaitReason::None
                    || current.sleep_armed
                    || current.ipc_wait_armed
                {
                    return Err("Blocking Linux process state is invalid");
                }
                // Preserve the live extended state before the
                // entry stub (and its scratch slot) is abandoned.
                // Deactivate before mutating wait state so a
                // failure here still returns cleanly to the
                // running caller.
                current.fpu_state = unsafe { core::ptr::read(fpu_scratch) };
                current.address_space.deactivate()?;
                current.context = match resume_rax {
                    None => linux_park_context(regs, user_rsp),
                    Some(result_rax) => {
                        linux_park_resume_context(regs, user_rsp, result_rax)
                    }
                };
                current.linux_wait = reason;
                current.state = ProcessState::Blocked;
            }
            committed.set(true);
            manager.detach_current(current_pid)?;
            if let Some(next_pid) = next_pid {
                manager.mark_running(next_pid)?;
                let next_stack_top = manager
                    .get(next_pid)
                    .ok_or("Linux park peer disappeared")?
                    .kernel_stack_top();
                unsafe {
                    crate::gdt::set_ring0_stack_top(next_stack_top)?;
                }
                crate::cpu::validate_execution_context(next_pid, 0, next_stack_top)?;
                let next_frame = {
                    let next = manager
                        .get_mut(next_pid)
                        .ok_or("Linux park peer disappeared before activation")?;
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
    );

    let (next_frame, entered_idle) = match result {
        Ok(Ok(value)) => value,
        Ok(Err(error)) | Err(error) => {
            if committed.get() {
                crate::kprintln!(
                    "[LINUX-ABI] FATAL: Linux park switch failed after commit: {}",
                    error
                );
                loop {
                    unsafe {
                        asm!("cli; hlt", options(nomem, nostack));
                    }
                }
            }
            return error;
        }
    };
    // The entry stub will never run its epilogue: pop its FPU
    // scratch reservation so depth returns to the pre-syscall
    // baseline before any other entry or IRQ nests.
    crate::cpu::pop_interrupt_fpu_scratch();
    LINUX_PARK_CALLS.fetch_add(1, Ordering::AcqRel);
    if entered_idle {
        crate::cpu::record_idle_entry();
    }
    if let Err(error) = crate::fpu::select_restore_for_frame(next_frame) {
        crate::kprintln!(
            "[LINUX-ABI] FATAL: Linux park FPU restore selection failed: {}",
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

/// Record a signal-death wait status for the caller (D72);
/// see `linux_record_signal_exit_current`.
pub(crate) fn record_linux_signal_exit(signal: u64) -> Result<(), i64> {
    with_process_manager(|manager| {
        manager.linux_record_signal_exit_current(signal)
    })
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
                if manager.has_blocked_waiters() {
                    // The exiting process was the last runnable task, but
                    // blocked waiters remain (timed sleepers, IPC
                    // receivers, or D70 parked Linux syscalls). Idle
                    // until an IRQ or counterpart event wakes one; a
                    // waiter whose event can never come (e.g. a pipe
                    // read whose only writer is itself) deadlocks in
                    // idle exactly as it would on Linux, rather than
                    // being reported as a drained workload.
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
            let (linux_park_calls, linux_park_wakeups) = linux_park_summary();
            crate::kprintln!(
                "[LINUX-PARK] Blocking syscall parks: {}, counterpart wakeups: {}",
                linux_park_calls,
                linux_park_wakeups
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
        // Blocking specific wait parks (D70) instead of reaping
        // the sibling or returning the old EAGAIN deviation.
        assert_eq!(
            linux_wait4_decision(&records, 10, 13, false, true, true),
            Ok(LinuxWaitDecision::Park)
        );
    }

    #[test]
    fn wait4_live_child_wnohang_zero_blocking_parks() {
        let records = table(&[
            (0, parent()),
            (1, record(11, 10, ProcessState::Blocked, None)),
        ]);
        // WNOHANG: return 0, reap nothing.
        assert_eq!(
            linux_wait4_decision(&records, 10, -1, true, true, true),
            Ok(LinuxWaitDecision::StillRunning)
        );
        // Blocking: park (D70) and retry when the child
        // zombifies, retiring the EAGAIN deviation.
        assert_eq!(
            linux_wait4_decision(&records, 10, -1, false, true, true),
            Ok(LinuxWaitDecision::Park)
        );
        assert_eq!(
            linux_wait4_decision(&records, 10, 11, false, true, true),
            Ok(LinuxWaitDecision::Park)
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

#[cfg(test)]
mod d70_syscall_parking_tests {
    use super::{
        linux_blocked_wait_valid, linux_console_read_decision, linux_park_context,
        linux_pipe_read_decision, linux_pipe_write_decision, linux_wait_wakes,
        LinuxPipeIoDecision, LinuxSyscallRegs, LinuxWaitReason, LinuxWakeEvent,
        ProcessState,
    };

    #[test]
    fn child_wait_wakes_only_matching_parent_and_child() {
        let any = LinuxWaitReason::ChildWait { requested: -1 };
        let specific = LinuxWaitReason::ChildWait { requested: 11 };
        let zombie11 = LinuxWakeEvent::ChildZombie {
            parent_pid: 10,
            child_pid: 11,
        };
        let zombie12 = LinuxWakeEvent::ChildZombie {
            parent_pid: 10,
            child_pid: 12,
        };
        // Any-child and specific waits wake for their zombie.
        assert!(linux_wait_wakes(10, any, zombie11));
        assert!(linux_wait_wakes(10, any, zombie12));
        assert!(linux_wait_wakes(10, specific, zombie11));
        // A sibling's exit does not wake a specific-PID wait, and
        // another parent's child wakes nobody here.
        assert!(!linux_wait_wakes(10, specific, zombie12));
        assert!(!linux_wait_wakes(99, any, zombie11));
        assert!(!linux_wait_wakes(
            10,
            any,
            LinuxWakeEvent::ChildZombie {
                parent_pid: 99,
                child_pid: 11,
            }
        ));
    }

    #[test]
    fn pipe_waiters_wake_only_for_own_pipe_and_direction() {
        let reader = LinuxWaitReason::PipeRead { pipe_id: 9 };
        let writer = LinuxWaitReason::PipeWrite { pipe_id: 9 };
        // Data and last-writer-close wake readers (retry reads
        // bytes or EOF); space and last-reader-close wake
        // writers (retry writes or EPIPE).
        assert!(linux_wait_wakes(
            10,
            reader,
            LinuxWakeEvent::PipeData { pipe_id: 9 }
        ));
        assert!(linux_wait_wakes(
            10,
            reader,
            LinuxWakeEvent::PipeWritersClosed { pipe_id: 9 }
        ));
        assert!(linux_wait_wakes(
            10,
            writer,
            LinuxWakeEvent::PipeSpace { pipe_id: 9 }
        ));
        assert!(linux_wait_wakes(
            10,
            writer,
            LinuxWakeEvent::PipeReadersClosed { pipe_id: 9 }
        ));
        // Wrong pipe, wrong direction, and unrelated events do
        // not wake.
        assert!(!linux_wait_wakes(
            10,
            reader,
            LinuxWakeEvent::PipeData { pipe_id: 10 }
        ));
        assert!(!linux_wait_wakes(
            10,
            reader,
            LinuxWakeEvent::PipeSpace { pipe_id: 9 }
        ));
        assert!(!linux_wait_wakes(
            10,
            writer,
            LinuxWakeEvent::PipeData { pipe_id: 9 }
        ));
        assert!(!linux_wait_wakes(
            10,
            writer,
            LinuxWakeEvent::PipeWritersClosed { pipe_id: 9 }
        ));
        assert!(!linux_wait_wakes(10, reader, LinuxWakeEvent::ConsoleInput));
        // Console readers wake only on console input; an unarmed
        // reason never wakes.
        assert!(linux_wait_wakes(
            10,
            LinuxWaitReason::ConsoleRead,
            LinuxWakeEvent::ConsoleInput
        ));
        assert!(!linux_wait_wakes(
            10,
            LinuxWaitReason::ConsoleRead,
            LinuxWakeEvent::PipeData { pipe_id: 9 }
        ));
        assert!(!linux_wait_wakes(
            10,
            LinuxWaitReason::None,
            LinuxWakeEvent::ConsoleInput
        ));
    }

    #[test]
    fn pipe_read_parks_blocking_eagain_nonblock_eof_without_writers() {
        // Buffered bytes return at once either way.
        assert_eq!(
            linux_pipe_read_decision(5, 1, false),
            LinuxPipeIoDecision::Bytes(5)
        );
        assert_eq!(
            linux_pipe_read_decision(5, 0, true),
            LinuxPipeIoDecision::Bytes(5)
        );
        // Empty with writers: park blocking, EAGAIN nonblock.
        assert_eq!(
            linux_pipe_read_decision(0, 1, false),
            LinuxPipeIoDecision::Park
        );
        assert_eq!(
            linux_pipe_read_decision(0, 2, true),
            LinuxPipeIoDecision::Again
        );
        // Empty without writers: EOF, never a park.
        assert_eq!(
            linux_pipe_read_decision(0, 0, false),
            LinuxPipeIoDecision::Eof
        );
        assert_eq!(
            linux_pipe_read_decision(0, 0, true),
            LinuxPipeIoDecision::Eof
        );
    }

    #[test]
    fn pipe_write_parks_blocking_eagain_nonblock_epipe_without_readers() {
        assert_eq!(
            linux_pipe_write_decision(Some(7), 1, false),
            LinuxPipeIoDecision::Bytes(7)
        );
        // Cannot land: park blocking, EAGAIN nonblock.
        assert_eq!(
            linux_pipe_write_decision(None, 1, false),
            LinuxPipeIoDecision::Park
        );
        assert_eq!(
            linux_pipe_write_decision(None, 1, true),
            LinuxPipeIoDecision::Again
        );
        // No readers: EPIPE even if space exists (zero-length
        // writes are handled by the caller before this decision).
        assert_eq!(
            linux_pipe_write_decision(Some(7), 0, false),
            LinuxPipeIoDecision::Epipe
        );
        assert_eq!(
            linux_pipe_write_decision(None, 0, true),
            LinuxPipeIoDecision::Epipe
        );
    }

    #[test]
    fn console_read_parks_blocking_eagain_nonblock() {
        assert_eq!(
            linux_console_read_decision(false),
            LinuxPipeIoDecision::Park
        );
        assert_eq!(
            linux_console_read_decision(true),
            LinuxPipeIoDecision::Again
        );
    }

    #[test]
    fn blocked_wait_validation_accepts_each_reason_alone() {
        // Every D70 reason is valid on a Blocked process with no
        // sleep/IPC wait armed (the raw-state audit path).
        for reason in [
            LinuxWaitReason::ChildWait { requested: -1 },
            LinuxWaitReason::ChildWait { requested: 11 },
            LinuxWaitReason::PipeRead { pipe_id: 9 },
            LinuxWaitReason::PipeWrite { pipe_id: 9 },
            LinuxWaitReason::ConsoleRead,
        ] {
            assert!(
                linux_blocked_wait_valid(ProcessState::Blocked, false, false, reason),
                "{reason:?}"
            );
            // The same reason on a schedulable/terminal state is
            // corruption: a woken process must have it cleared.
            for state in [
                ProcessState::Ready,
                ProcessState::Running,
                ProcessState::Terminated,
                ProcessState::Zombie,
            ] {
                assert!(
                    !linux_blocked_wait_valid(state, false, false, reason),
                    "{state:?} {reason:?}"
                );
            }
        }
        // Sleep and IPC waits remain valid alone, and an unarmed
        // Blocked process (scheduler self-test) stays valid.
        assert!(linux_blocked_wait_valid(
            ProcessState::Blocked,
            true,
            false,
            LinuxWaitReason::None
        ));
        assert!(linux_blocked_wait_valid(
            ProcessState::Blocked,
            false,
            true,
            LinuxWaitReason::None
        ));
        assert!(linux_blocked_wait_valid(
            ProcessState::Blocked,
            false,
            false,
            LinuxWaitReason::None
        ));
        assert!(linux_blocked_wait_valid(
            ProcessState::Running,
            false,
            false,
            LinuxWaitReason::None
        ));
        // Two mechanisms armed at once is always corruption.
        assert!(!linux_blocked_wait_valid(
            ProcessState::Blocked,
            true,
            false,
            LinuxWaitReason::ConsoleRead
        ));
        assert!(!linux_blocked_wait_valid(
            ProcessState::Blocked,
            false,
            true,
            LinuxWaitReason::PipeRead { pipe_id: 9 }
        ));
        assert!(!linux_blocked_wait_valid(
            ProcessState::Blocked,
            true,
            true,
            LinuxWaitReason::None
        ));
    }

    #[test]
    fn park_context_retries_syscall_instruction_with_sanitised_flags() {
        let regs = LinuxSyscallRegs {
            r15: 1,
            r14: 2,
            r13: 3,
            r12: 4,
            // TF|IF|DF|IOPL|NT|AC|ID plus reserved bit 1.
            r11: (1 << 8) | (1 << 9) | (1 << 10) | (3 << 12) | (1 << 14)
                | (1 << 18) | (1 << 21) | 0x2,
            r10: 5,
            r9: 6,
            r8: 7,
            rdi: 3,
            rsi: 0x5000,
            rbp: 8,
            rdx: 4096,
            rcx: 0x401002,
            rbx: 9,
            rax: 0, // read
        };
        let context = linux_park_context(&regs, 0x7fff_0000);
        // Resume re-executes the 2-byte syscall instruction with
        // the original number and arguments.
        assert_eq!(context.rip, 0x401000);
        assert_eq!(context.rax, 0);
        assert_eq!(context.rdi, 3);
        assert_eq!(context.rsi, 0x5000);
        assert_eq!(context.rdx, 4096);
        assert_eq!(context.rsp, 0x7fff_0000);
        assert_eq!(context.cs, 0x23);
        assert_eq!(context.ss, 0x1b);
        // Privileged/direction/single-step flags cleared, IF and
        // the reserved bit set, exactly as the SYSRET epilogue.
        assert_eq!(context.rflags & (1 << 8), 0);
        assert_eq!(context.rflags & (1 << 10), 0);
        assert_eq!(context.rflags & (3 << 12), 0);
        assert_eq!(context.rflags & (1 << 14), 0);
        assert_eq!(context.rflags & (1 << 18), 0);
        assert_eq!(context.rflags & 0x202, 0x202);
        // Callee-saved and argument registers survive the park.
        assert_eq!(context.rbx, 9);
        assert_eq!(context.rbp, 8);
        assert_eq!(context.r12, 4);
    }
}

#[cfg(test)]
mod d71_clone_vfork_tests {
    use super::{
        linux_blocked_wait_valid, linux_clear_child_tid_target, linux_clone_child_fs_base,
        linux_clone_child_rsp, linux_fork_child_context, linux_park_resume_context,
        linux_wait_wakes, LinuxCloneOptions, LinuxForkRegisters, LinuxSyscallRegs,
        LinuxWaitReason, LinuxWakeEvent, ProcessState,
    };

    #[test]
    fn vfork_wait_wakes_only_for_its_own_child_exec_or_exit() {
        let wait = LinuxWaitReason::VforkWait { child_pid: 11 };
        // The named child's execve, teardown, and zombification
        // each release the parent.
        for event in [
            LinuxWakeEvent::ChildExec {
                parent_pid: 10,
                child_pid: 11,
            },
            LinuxWakeEvent::ChildTeardown {
                parent_pid: 10,
                child_pid: 11,
            },
            LinuxWakeEvent::ChildZombie {
                parent_pid: 10,
                child_pid: 11,
            },
        ] {
            assert!(linux_wait_wakes(10, wait, event), "{event:?}");
        }
        // A sibling's exec/exit, another parent's child, and
        // unrelated pipe/console events never release it: the
        // parent cannot be woken spuriously while its vfork
        // child is still running in the copied space.
        for event in [
            LinuxWakeEvent::ChildExec {
                parent_pid: 10,
                child_pid: 12,
            },
            LinuxWakeEvent::ChildTeardown {
                parent_pid: 10,
                child_pid: 12,
            },
            LinuxWakeEvent::ChildZombie {
                parent_pid: 10,
                child_pid: 12,
            },
            LinuxWakeEvent::ChildExec {
                parent_pid: 99,
                child_pid: 11,
            },
            LinuxWakeEvent::PipeData { pipe_id: 9 },
            LinuxWakeEvent::ConsoleInput,
        ] {
            assert!(!linux_wait_wakes(10, wait, event), "{event:?}");
        }
        // A wait4 parent is not woken by execve/teardown (only by
        // the zombie), and a pipe waiter is not woken by child
        // events: the D70 reasons keep their exact matching.
        assert!(!linux_wait_wakes(
            10,
            LinuxWaitReason::ChildWait { requested: -1 },
            LinuxWakeEvent::ChildExec {
                parent_pid: 10,
                child_pid: 11,
            }
        ));
        assert!(!linux_wait_wakes(
            10,
            LinuxWaitReason::ChildWait { requested: 11 },
            LinuxWakeEvent::ChildTeardown {
                parent_pid: 10,
                child_pid: 11,
            }
        ));
        assert!(!linux_wait_wakes(
            10,
            LinuxWaitReason::PipeRead { pipe_id: 9 },
            LinuxWakeEvent::ChildTeardown {
                parent_pid: 10,
                child_pid: 11,
            }
        ));
    }

    #[test]
    fn vfork_park_resume_context_returns_child_pid_without_retry() {
        let regs = LinuxSyscallRegs {
            r15: 1,
            r14: 2,
            r13: 3,
            r12: 4,
            r11: (1 << 8) | (1 << 10) | (3 << 12) | (1 << 14) | (1 << 18) | 0x2,
            r10: 5,
            r9: 6,
            r8: 7,
            rdi: 8,
            rsi: 9,
            rbp: 10,
            rdx: 11,
            rcx: 0x401002,
            rbx: 12,
            rax: 58, // vfork
        };
        let context = linux_park_resume_context(&regs, 0x7fff_0000, 42);
        // Resume is after the syscall, never on it: retrying
        // would fork a second child. RAX is the child PID.
        assert_eq!(context.rip, 0x401002);
        assert_eq!(context.rax, 42);
        assert_eq!(context.rsp, 0x7fff_0000);
        assert_eq!(context.cs, 0x23);
        assert_eq!(context.ss, 0x1b);
        // RCX/R11 keep the SYSCALL-clobbered values, callee-saved
        // registers survive, and RFLAGS is sanitised as SYSRET.
        assert_eq!(context.rcx, 0x401002);
        assert_eq!(context.r11, regs.r11);
        assert_eq!(context.rbx, 12);
        assert_eq!(context.rbp, 10);
        assert_eq!(context.r12, 4);
        assert_eq!(context.rflags & (1 << 8), 0);
        assert_eq!(context.rflags & (1 << 10), 0);
        assert_eq!(context.rflags & (3 << 12), 0);
        assert_eq!(context.rflags & 0x202, 0x202);
    }

    #[test]
    fn clone_child_stack_and_fs_base_overrides() {
        // Zero stack inherits the parent RSP; a supplied stack
        // replaces it verbatim, unaligned tops included.
        assert_eq!(linux_clone_child_rsp(0x7fff_0000, 0), Ok(0x7fff_0000));
        assert_eq!(
            linux_clone_child_rsp(0x7fff_0000, 0x6000_0000),
            Ok(0x6000_0000)
        );
        assert_eq!(
            linux_clone_child_rsp(0x7fff_0000, 0x6000_0001),
            Ok(0x6000_0001)
        );
        // Kernel-range stacks are EINVAL before any child exists.
        for stack in [0x0000_8000_0000_0000u64, u64::MAX] {
            assert_eq!(linux_clone_child_rsp(0x7fff_0000, stack), Err(-22));
        }
        // Without CLONE_SETTLS the FS base is inherited and the
        // tls argument is ignored, even a kernel-range one.
        assert_eq!(linux_clone_child_fs_base(0x7000_0000, false, 0), Ok(0x7000_0000));
        assert_eq!(
            linux_clone_child_fs_base(0x7000_0000, false, u64::MAX),
            Ok(0x7000_0000)
        );
        // With it, tls replaces the base (zero allowed, as with
        // ARCH_SET_FS); a kernel-range base is EINVAL.
        assert_eq!(linux_clone_child_fs_base(0x7000_0000, true, 0x7100_0000), Ok(0x7100_0000));
        assert_eq!(linux_clone_child_fs_base(0x7000_0000, true, 0), Ok(0));
        assert_eq!(
            linux_clone_child_fs_base(0x7000_0000, true, 0x0000_8000_0000_0000),
            Err(-22)
        );
    }

    #[test]
    fn clone_child_context_uses_stack_override_and_returns_zero() {
        let registers = LinuxForkRegisters {
            rbx: 7,
            rbp: 8,
            rdi: 9,
            ..LinuxForkRegisters::default()
        };
        let child_rsp = linux_clone_child_rsp(0x7fff_0000, 0x6000_0000).unwrap();
        let context = linux_fork_child_context(&registers, 0x401002, 0x202, child_rsp);
        // Clone child: RAX 0 at the return address, on the
        // supplied stack, registers inherited as in fork.
        assert_eq!(context.rax, 0);
        assert_eq!(context.rip, 0x401002);
        assert_eq!(context.rsp, 0x6000_0000);
        assert_eq!(context.rbx, 7);
        assert_eq!(context.rbp, 8);
    }

    #[test]
    fn clone_options_defaults_and_clear_child_tid_decision() {
        // Fork/vfork defaults: inherited stack/FS base, no tid
        // pointers, SIGCHLD recorded.
        let defaults = LinuxCloneOptions::default();
        assert_eq!(defaults.child_stack, 0);
        assert!(!defaults.settls);
        assert_eq!(defaults.child_settid, None);
        assert_eq!(defaults.child_cleartid, 0);
        assert_eq!(defaults.exit_signal, aera_linux_abi::LINUX_SIGCHLD);
        // Teardown clears only a recorded non-zero target; fork
        // children and execve-fresh images store zero.
        assert_eq!(linux_clear_child_tid_target(0), None);
        assert_eq!(linux_clear_child_tid_target(0x7000_1234), Some(0x7000_1234));
    }

    #[test]
    fn vfork_wait_is_a_valid_single_blocked_reason() {
        // The audit invariant covers the new reason: valid alone
        // on Blocked, corruption on any other state or combined
        // with a sleep/IPC wait.
        let wait = LinuxWaitReason::VforkWait { child_pid: 11 };
        assert!(linux_blocked_wait_valid(
            ProcessState::Blocked,
            false,
            false,
            wait
        ));
        for state in [
            ProcessState::Ready,
            ProcessState::Running,
            ProcessState::Terminated,
            ProcessState::Zombie,
        ] {
            assert!(!linux_blocked_wait_valid(state, false, false, wait));
        }
        assert!(!linux_blocked_wait_valid(
            ProcessState::Blocked,
            true,
            false,
            wait
        ));
        assert!(!linux_blocked_wait_valid(
            ProcessState::Blocked,
            false,
            true,
            wait
        ));
    }
}

#[cfg(test)]
mod d72_signal_tests {
    use super::{
        linux_blocked_wait_valid, linux_kill_decision, linux_sigaction_apply,
        linux_signal_deliver_pending, linux_signal_generate,
        linux_sigprocmask_apply, linux_wait_wakes, linux_wait4_decision,
        LinuxChildRecord, LinuxKillDecision, LinuxSignalAction,
        LinuxSignalState, LinuxWaitDecision, LinuxWaitReason, LinuxWakeEvent,
        ProcessState, MAX_PROCESSES,
    };
    use aera_linux_abi::{
        linux_signal_mask_bit, LinuxSigaction, LINUX_SA_NOCLDWAIT,
        LINUX_SIG_BLOCK, LINUX_SIG_DFL, LINUX_SIG_IGN, LINUX_SIG_SETMASK,
        LINUX_SIG_UNBLOCK, LINUX_SIGCHLD, LINUX_SIGCONT, LINUX_SIGINT,
        LINUX_SIGKILL, LINUX_SIGPIPE, LINUX_SIGSEGV, LINUX_SIGSTOP,
        LINUX_SIGTERM, LINUX_SIGTSTP, LINUX_SIGURG,
    };

    fn act(handler: u64) -> Option<LinuxSigaction> {
        Some(LinuxSigaction {
            handler,
            flags: 0,
            restorer: 0,
            mask: 0,
        })
    }

    #[test]
    fn sigaction_accepts_dfl_ign_rejects_handlers_and_unkillable() {
        let mut state = LinuxSignalState::new();
        // Query returns the default disposition, changing nothing.
        let (old, action) =
            linux_sigaction_apply(&mut state, LINUX_SIGTERM as i64, None).unwrap();
        assert_eq!(old, LinuxSigaction::default());
        assert_eq!(action, LinuxSignalAction::Discard);
        // Installing SIG_IGN reports the old disposition and is
        // reported back by a later query, flags/mask verbatim
        // except SIGKILL/SIGSTOP mask bits are cleared.
        let mut install = act(LINUX_SIG_IGN).unwrap();
        install.flags = LINUX_SA_NOCLDWAIT;
        install.mask = linux_signal_mask_bit(LINUX_SIGKILL)
            | linux_signal_mask_bit(LINUX_SIGTERM);
        let (old, _) =
            linux_sigaction_apply(&mut state, LINUX_SIGTERM as i64, Some(install))
                .unwrap();
        assert_eq!(old.handler, LINUX_SIG_DFL);
        let (old, _) =
            linux_sigaction_apply(&mut state, LINUX_SIGTERM as i64, None).unwrap();
        assert_eq!(old.handler, LINUX_SIG_IGN);
        assert_eq!(old.flags, LINUX_SA_NOCLDWAIT);
        assert_eq!(old.mask, linux_signal_mask_bit(LINUX_SIGTERM));
        // A handler address without SA_RESTORER/restorer is
        // EINVAL and never stored (D73 requires the restorer
        // Linux x86-64 delivery needs): the disposition is
        // still SIG_IGN afterwards.
        assert_eq!(
            linux_sigaction_apply(&mut state, LINUX_SIGTERM as i64, act(0x401000)),
            Err(-22)
        );
        assert_eq!(
            linux_sigaction_apply(&mut state, LINUX_SIGTERM as i64, act(u64::MAX)),
            Err(-22)
        );
        let (old, _) =
            linux_sigaction_apply(&mut state, LINUX_SIGTERM as i64, None).unwrap();
        assert_eq!(old.handler, LINUX_SIG_IGN);
        // SIGKILL/SIGSTOP cannot be caught, blocked, or ignored:
        // any new disposition is EINVAL, a query still works.
        for signal in [LINUX_SIGKILL, LINUX_SIGSTOP] {
            for handler in [LINUX_SIG_DFL, LINUX_SIG_IGN] {
                assert_eq!(
                    linux_sigaction_apply(&mut state, signal as i64, act(handler)),
                    Err(-22),
                    "{signal} {handler}"
                );
            }
            assert!(linux_sigaction_apply(&mut state, signal as i64, None).is_ok());
        }
        // Signal 0, real-time signals, and negatives are EINVAL.
        for signal in [0i64, 32, 64, -1] {
            assert_eq!(linux_sigaction_apply(&mut state, signal, act(0)), Err(-22));
            assert_eq!(linux_sigaction_apply(&mut state, signal, None), Err(-22));
        }
        // Installing SIG_IGN discards a pending instance.
        let mut state = LinuxSignalState::new();
        state.blocked = linux_signal_mask_bit(LINUX_SIGTERM);
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGTERM),
            LinuxSignalAction::Pending
        );
        linux_sigaction_apply(&mut state, LINUX_SIGTERM as i64, act(LINUX_SIG_IGN))
            .unwrap();
        assert_eq!(state.pending, 0);
        // SA_NOCLDWAIT / SIG_IGN on SIGCHLD select auto-reap.
        let mut state = LinuxSignalState::new();
        assert!(!state.sigchld_auto_reap());
        let mut install = act(LINUX_SIG_DFL).unwrap();
        install.flags = LINUX_SA_NOCLDWAIT;
        linux_sigaction_apply(&mut state, LINUX_SIGCHLD as i64, Some(install))
            .unwrap();
        assert!(state.sigchld_auto_reap());
        linux_sigaction_apply(&mut state, LINUX_SIGCHLD as i64, act(LINUX_SIG_IGN))
            .unwrap();
        assert!(state.sigchld_auto_reap());
    }

    #[test]
    fn sigprocmask_block_unblock_setmask_and_delivery() {
        let mut state = LinuxSignalState::new();
        let term = linux_signal_mask_bit(LINUX_SIGTERM);
        let int = linux_signal_mask_bit(LINUX_SIGINT);
        // Query with no set: how is ignored, mask unchanged.
        let (old, action) = linux_sigprocmask_apply(&mut state, 99, None).unwrap();
        assert_eq!((old, action), (0, LinuxSignalAction::Discard));
        // Block, then block more; SIGKILL/SIGSTOP bits in the
        // set are silently cleared, never blocked.
        let (old, _) = linux_sigprocmask_apply(
            &mut state,
            LINUX_SIG_BLOCK as i64,
            Some(term | linux_signal_mask_bit(LINUX_SIGKILL)),
        )
        .unwrap();
        assert_eq!(old, 0);
        assert_eq!(state.blocked, term);
        linux_sigprocmask_apply(&mut state, LINUX_SIG_BLOCK as i64, Some(int))
            .unwrap();
        assert_eq!(state.blocked, term | int);
        // Invalid how with a set is EINVAL and changes nothing.
        assert_eq!(
            linux_sigprocmask_apply(&mut state, 3, Some(0)),
            Err(-22)
        );
        assert_eq!(state.blocked, term | int);
        // A blocked SIGTERM queues pending; unblocking it
        // delivers termination before the syscall returns.
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGTERM),
            LinuxSignalAction::Pending
        );
        let (old, action) = linux_sigprocmask_apply(
            &mut state,
            LINUX_SIG_UNBLOCK as i64,
            Some(term),
        )
        .unwrap();
        assert_eq!(old, term | int);
        assert_eq!(action, LinuxSignalAction::Terminate(LINUX_SIGTERM));
        assert_eq!(state.pending & term, 0);
        // SETMASK replaces the whole mask (sanitised).
        let mut state = LinuxSignalState::new();
        state.blocked = term;
        linux_sigprocmask_apply(
            &mut state,
            LINUX_SIG_SETMASK as i64,
            Some(int | linux_signal_mask_bit(LINUX_SIGSTOP)),
        )
        .unwrap();
        assert_eq!(state.blocked, int);
        // Unblocking a pending stop signal stops the caller;
        // unblocking a pending default-ignore signal discards it.
        let mut state = LinuxSignalState::new();
        state.blocked = linux_signal_mask_bit(LINUX_SIGTSTP)
            | linux_signal_mask_bit(LINUX_SIGCHLD);
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGTSTP),
            LinuxSignalAction::Pending
        );
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGCHLD),
            LinuxSignalAction::Pending
        );
        let (_, action) = linux_sigprocmask_apply(
            &mut state,
            LINUX_SIG_UNBLOCK as i64,
            Some(linux_signal_mask_bit(LINUX_SIGCHLD)),
        )
        .unwrap();
        assert_eq!(action, LinuxSignalAction::Discard);
        assert_eq!(state.pending, linux_signal_mask_bit(LINUX_SIGTSTP));
        let (_, action) = linux_sigprocmask_apply(
            &mut state,
            LINUX_SIG_SETMASK as i64,
            Some(0),
        )
        .unwrap();
        assert_eq!(action, LinuxSignalAction::Stop);
        assert!(state.stopped);
    }

    #[test]
    fn generate_default_actions_blocked_ignored_and_unkillable() {
        // Terminating and core defaults terminate at once.
        for signal in [LINUX_SIGTERM, LINUX_SIGINT, LINUX_SIGSEGV] {
            let mut state = LinuxSignalState::new();
            assert_eq!(
                linux_signal_generate(&mut state, signal),
                LinuxSignalAction::Terminate(signal),
                "{signal}"
            );
        }
        // Default-ignore discards; blocked default-ignore queues.
        let mut state = LinuxSignalState::new();
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGCHLD),
            LinuxSignalAction::Discard
        );
        state.blocked = linux_signal_mask_bit(LINUX_SIGCHLD);
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGCHLD),
            LinuxSignalAction::Pending
        );
        assert_eq!(state.pending, linux_signal_mask_bit(LINUX_SIGCHLD));
        // Explicit SIG_IGN discards even when blocked.
        linux_sigaction_apply(&mut state, LINUX_SIGTERM as i64, act(LINUX_SIG_IGN))
            .unwrap();
        state.blocked |= linux_signal_mask_bit(LINUX_SIGTERM);
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGTERM),
            LinuxSignalAction::Discard
        );
        assert_eq!(state.pending & linux_signal_mask_bit(LINUX_SIGTERM), 0);
        // SIGKILL terminates even blocked and stopped; SIGSTOP
        // stops even though it can never be blocked or ignored.
        let mut state = LinuxSignalState::new();
        state.blocked = u64::MAX;
        state.stopped = true;
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGKILL),
            LinuxSignalAction::Terminate(LINUX_SIGKILL)
        );
        let mut state = LinuxSignalState::new();
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGSTOP),
            LinuxSignalAction::Stop
        );
        assert!(state.stopped);
        // A second stop signal while stopped is discarded, and
        // a terminating signal while stopped queues until
        // SIGCONT, which resumes even when blocked/ignored and
        // then delivery terminates.
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGTSTP),
            LinuxSignalAction::Discard
        );
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGTERM),
            LinuxSignalAction::Pending
        );
        assert_eq!(
            linux_signal_deliver_pending(&mut state),
            LinuxSignalAction::Discard
        );
        linux_sigaction_apply(&mut state, LINUX_SIGCONT as i64, act(LINUX_SIG_IGN))
            .unwrap();
        state.blocked |= linux_signal_mask_bit(LINUX_SIGCONT);
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGCONT),
            LinuxSignalAction::Continue
        );
        assert!(!state.stopped);
        assert_eq!(
            linux_signal_deliver_pending(&mut state),
            LinuxSignalAction::Terminate(LINUX_SIGTERM)
        );
        // SIGCONT to a running process is discarded, and it
        // cancels a pending stop signal.
        let mut state = LinuxSignalState::new();
        state.blocked = linux_signal_mask_bit(LINUX_SIGTSTP);
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGTSTP),
            LinuxSignalAction::Pending
        );
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGCONT),
            LinuxSignalAction::Discard
        );
        assert_eq!(state.pending, 0);
    }

    #[test]
    fn kill_decision_targeting_and_errors() {
        let mut records: [Option<LinuxChildRecord>; MAX_PROCESSES] =
            [None; MAX_PROCESSES];
        let record = |pid, state| {
            Some(LinuxChildRecord {
                pid,
                parent_pid: 0,
                state,
                exit_status: None,
            })
        };
        records[0] = record(10, ProcessState::Running);
        records[1] = record(11, ProcessState::Blocked);
        records[2] = record(12, ProcessState::Zombie);
        records[3] = record(13, ProcessState::Terminated);
        // Live targets, including the caller itself; signal 0
        // is the existence check on the same decision.
        assert_eq!(
            linux_kill_decision(&records, 10, LINUX_SIGTERM as i64),
            Ok(LinuxKillDecision::Target(10))
        );
        assert_eq!(
            linux_kill_decision(&records, 11, 0),
            Ok(LinuxKillDecision::Target(11))
        );
        // A zombie exists: kill succeeds, signal discarded.
        assert_eq!(
            linux_kill_decision(&records, 12, LINUX_SIGKILL as i64),
            Ok(LinuxKillDecision::Zombie(12))
        );
        // Unknown and mid-teardown PIDs are ESRCH.
        assert_eq!(linux_kill_decision(&records, 99, 0), Err(-3));
        assert_eq!(
            linux_kill_decision(&records, 13, LINUX_SIGTERM as i64),
            Err(-3)
        );
        // Process-group and broadcast forms are EINVAL (no
        // process groups), never a wrong-set signal.
        for pid in [0i64, -1, -10] {
            assert_eq!(
                linux_kill_decision(&records, pid, LINUX_SIGTERM as i64),
                Err(-22),
                "{pid}"
            );
        }
        // Invalid signals are EINVAL and are decided before
        // the target, so even an unknown PID reports EINVAL.
        for signal in [-1i64, 32, 64] {
            assert_eq!(linux_kill_decision(&records, 10, signal), Err(-22));
            assert_eq!(linux_kill_decision(&records, 99, signal), Err(-22));
        }
    }

    #[test]
    fn fork_and_exec_signal_inheritance_rules() {
        let mut parent = LinuxSignalState::new();
        parent.blocked = linux_signal_mask_bit(LINUX_SIGTERM);
        parent.pending = linux_signal_mask_bit(LINUX_SIGTERM);
        parent.stopped = true;
        linux_sigaction_apply(&mut parent, LINUX_SIGPIPE as i64, act(LINUX_SIG_IGN))
            .unwrap();
        let mut no_cldwait = act(LINUX_SIG_DFL).unwrap();
        no_cldwait.flags = LINUX_SA_NOCLDWAIT;
        linux_sigaction_apply(&mut parent, LINUX_SIGCHLD as i64, Some(no_cldwait))
            .unwrap();
        // Fork: blocked mask and dispositions inherited,
        // pending empty, child not stopped.
        let child = parent.fork_child();
        assert_eq!(child.blocked, parent.blocked);
        assert_eq!(child.pending, 0);
        assert!(!child.stopped);
        assert_eq!(child.handler[LINUX_SIGPIPE as usize], LINUX_SIG_IGN);
        assert!(child.sigchld_auto_reap());
        // Execve: blocked and pending preserved, SIG_IGN stays
        // ignored, SIG_DFL+SA_NOCLDWAIT resets to plain
        // SIG_DFL (the caught-handler reset rule).
        let mut image = parent;
        image.exec_reset();
        assert_eq!(image.blocked, parent.blocked);
        assert_eq!(image.pending, parent.pending);
        assert_eq!(image.handler[LINUX_SIGPIPE as usize], LINUX_SIG_IGN);
        assert_eq!(image.handler[LINUX_SIGCHLD as usize], LINUX_SIG_DFL);
        assert_eq!(image.flags[LINUX_SIGCHLD as usize], 0);
        assert!(!image.sigchld_auto_reap());
    }

    #[test]
    fn sigchld_sigpipe_sigint_generation_decisions() {
        // SIGCHLD to a parent: discarded under SIG_DFL and
        // SIG_IGN, queued while blocked (the exit path then
        // wakes wait4 separately; generation alone never
        // interrupts a parked parent).
        let mut parent = LinuxSignalState::new();
        assert_eq!(
            linux_signal_generate(&mut parent, LINUX_SIGCHLD),
            LinuxSignalAction::Discard
        );
        parent.blocked = linux_signal_mask_bit(LINUX_SIGCHLD);
        assert_eq!(
            linux_signal_generate(&mut parent, LINUX_SIGCHLD),
            LinuxSignalAction::Pending
        );
        // SIGPIPE to a writer with no readers: default kills
        // the writer, SIG_IGN leaves EPIPE only, blocked
        // queues pending and leaves EPIPE.
        let mut writer = LinuxSignalState::new();
        assert_eq!(
            linux_signal_generate(&mut writer, LINUX_SIGPIPE),
            LinuxSignalAction::Terminate(LINUX_SIGPIPE)
        );
        linux_sigaction_apply(&mut writer, LINUX_SIGPIPE as i64, act(LINUX_SIG_IGN))
            .unwrap();
        assert_eq!(
            linux_signal_generate(&mut writer, LINUX_SIGPIPE),
            LinuxSignalAction::Discard
        );
        let mut writer = LinuxSignalState::new();
        writer.blocked = linux_signal_mask_bit(LINUX_SIGPIPE);
        assert_eq!(
            linux_signal_generate(&mut writer, LINUX_SIGPIPE),
            LinuxSignalAction::Pending
        );
        // SIGINT to the console reader follows the same table.
        let mut reader = LinuxSignalState::new();
        assert_eq!(
            linux_signal_generate(&mut reader, LINUX_SIGINT),
            LinuxSignalAction::Terminate(LINUX_SIGINT)
        );
        reader.blocked = linux_signal_mask_bit(LINUX_SIGINT);
        assert_eq!(
            linux_signal_generate(&mut reader, LINUX_SIGINT),
            LinuxSignalAction::Pending
        );
    }

    #[test]
    fn signal_stop_park_wakes_only_on_own_sigcont() {
        // The self-stop park is a valid single blocked reason
        // and only SIGCONT for that exact process wakes it:
        // SIGCONT elsewhere and counterpart events never do,
        // so a stopped process cannot be released early, and
        // no other wait reason is woken by SIGCONT (a parked
        // pipe/wait4 process stays parked across SIGCONT).
        assert!(linux_blocked_wait_valid(
            ProcessState::Blocked,
            false,
            false,
            LinuxWaitReason::SignalStop
        ));
        assert!(!linux_blocked_wait_valid(
            ProcessState::Ready,
            false,
            false,
            LinuxWaitReason::SignalStop
        ));
        assert!(linux_wait_wakes(
            10,
            LinuxWaitReason::SignalStop,
            LinuxWakeEvent::SignalContinue { pid: 10 }
        ));
        for event in [
            LinuxWakeEvent::SignalContinue { pid: 11 },
            LinuxWakeEvent::ConsoleInput,
            LinuxWakeEvent::PipeData { pipe_id: 1 },
            LinuxWakeEvent::ChildZombie {
                parent_pid: 10,
                child_pid: 11,
            },
        ] {
            assert!(
                !linux_wait_wakes(10, LinuxWaitReason::SignalStop, event),
                "{event:?}"
            );
        }
        for reason in [
            LinuxWaitReason::ChildWait { requested: -1 },
            LinuxWaitReason::PipeRead { pipe_id: 1 },
            LinuxWaitReason::ConsoleRead,
            LinuxWaitReason::VforkWait { child_pid: 11 },
        ] {
            assert!(
                !linux_wait_wakes(
                    10,
                    reason,
                    LinuxWakeEvent::SignalContinue { pid: 10 }
                ),
                "{reason:?}"
            );
        }
    }

    #[test]
    fn deliver_pending_discards_ignorable_and_acts_lowest_first() {
        // Pending SIGURG (default-ignore) and SIGTSTP both
        // unblocked: the stop acts, SIGURG stays for the next
        // scan, which discards it after SIGCONT.
        let mut state = LinuxSignalState::new();
        state.pending = linux_signal_mask_bit(LINUX_SIGURG)
            | linux_signal_mask_bit(LINUX_SIGTSTP);
        assert_eq!(
            linux_signal_deliver_pending(&mut state),
            LinuxSignalAction::Stop
        );
        assert_eq!(state.pending, linux_signal_mask_bit(LINUX_SIGURG));
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGCONT),
            LinuxSignalAction::Continue
        );
        assert_eq!(
            linux_signal_deliver_pending(&mut state),
            LinuxSignalAction::Discard
        );
        assert_eq!(state.pending, 0);
        // Still-blocked pending signals are skipped, not acted
        // on, and a pending SIG_IGN signal is discarded.
        let mut state = LinuxSignalState::new();
        state.blocked = linux_signal_mask_bit(LINUX_SIGTERM);
        state.pending = linux_signal_mask_bit(LINUX_SIGTERM)
            | linux_signal_mask_bit(LINUX_SIGINT);
        linux_sigaction_apply(&mut state, LINUX_SIGINT as i64, act(LINUX_SIG_IGN))
            .unwrap();
        // The SIG_IGN install already discarded pending SIGINT
        // and left blocked SIGTERM queued.
        assert_eq!(state.pending, linux_signal_mask_bit(LINUX_SIGTERM));
        assert_eq!(
            linux_signal_deliver_pending(&mut state),
            LinuxSignalAction::Discard
        );
        assert_eq!(state.pending, linux_signal_mask_bit(LINUX_SIGTERM));
    }

    #[test]
    fn wait4_reaps_signal_death_status() {
        // A child killed by SIGTERM is retained with the
        // signal wait status and wait4 reaps exactly that:
        // WIFSIGNALED with WTERMSIG 15, not an exit code.
        let mut records: [Option<LinuxChildRecord>; MAX_PROCESSES] =
            [None; MAX_PROCESSES];
        records[0] = Some(LinuxChildRecord {
            pid: 10,
            parent_pid: 0,
            state: ProcessState::Running,
            exit_status: None,
        });
        records[1] = Some(LinuxChildRecord {
            pid: 11,
            parent_pid: 10,
            state: ProcessState::Zombie,
            exit_status: Some(aera_linux_abi::encode_wait_signal_status(
                LINUX_SIGTERM,
            )),
        });
        assert_eq!(
            linux_wait4_decision(&records, 10, -1, false, true, true),
            Ok(LinuxWaitDecision::Reap {
                slot: 1,
                pid: 11,
                status: LINUX_SIGTERM as i32,
            })
        );
        assert!(aera_linux_abi::wait_signaled(LINUX_SIGTERM as i32));
        assert_eq!(
            aera_linux_abi::wait_term_signal(LINUX_SIGTERM as i32),
            LINUX_SIGTERM
        );
    }
}

#[cfg(test)]
mod d73_signal_handler_tests {
    use super::{
        linux_signal_commit_delivery, linux_signal_deliver_pending,
        linux_signal_generate, linux_signal_generate_from,
        linux_signal_interrupted_outcome, linux_signal_next_caught,
        linux_signal_peek_delivery, linux_sigaction_apply,
        linux_sigprocmask_apply, LinuxSignalAction, LinuxSignalState,
    };
    use aera_linux_abi::{
        linux_signal_mask_bit, LinuxSigaction, LINUX_SA_NODEFER,
        LINUX_SA_ONSTACK, LINUX_SA_RESETHAND, LINUX_SA_RESTART,
        LINUX_SA_RESTORER, LINUX_SA_SIGINFO, LINUX_SIG_DFL,
        LINUX_SIG_IGN, LINUX_SIG_UNBLOCK, LINUX_SIGCHLD,
        LINUX_SIGCONT, LINUX_SIGINT, LINUX_SIGKILL, LINUX_SIGPIPE,
        LINUX_SIGSTOP, LINUX_SIGTERM, LINUX_SIGTSTP, LINUX_SIGUSR1,
        LINUX_SIGUSR2,
    };

    fn handler_act(flags: u64, mask: u64) -> Option<LinuxSigaction> {
        Some(LinuxSigaction {
            handler: 0x401000,
            flags: flags | LINUX_SA_RESTORER,
            restorer: 0x402000,
            mask,
        })
    }

    #[test]
    fn sigaction_accepts_handler_with_restorer_rejects_without() {
        let mut state = LinuxSignalState::new();
        let (old, action) = linux_sigaction_apply(
            &mut state,
            LINUX_SIGTERM as i64,
            handler_act(LINUX_SA_RESTART | LINUX_SA_SIGINFO, 0),
        )
        .unwrap();
        assert_eq!(old, LinuxSigaction::default());
        assert_eq!(action, LinuxSignalAction::Discard);
        let (old, _) =
            linux_sigaction_apply(&mut state, LINUX_SIGTERM as i64, None).unwrap();
        assert_eq!(old.handler, 0x401000);
        assert_eq!(old.restorer, 0x402000);
        assert_eq!(
            old.flags,
            LINUX_SA_RESTART | LINUX_SA_SIGINFO | LINUX_SA_RESTORER
        );
        // No restorer flag, null/kernel restorer, kernel
        // handler, SA_ONSTACK, and unknown bits are all
        // EINVAL and store nothing.
        for bad in [
            LinuxSigaction {
                handler: 0x401000,
                flags: 0,
                restorer: 0x402000,
                mask: 0,
            },
            LinuxSigaction {
                handler: 0x401000,
                flags: LINUX_SA_RESTORER,
                restorer: 0,
                mask: 0,
            },
            LinuxSigaction {
                handler: 0x401000,
                flags: LINUX_SA_RESTORER | LINUX_SA_ONSTACK,
                restorer: 0x402000,
                mask: 0,
            },
            LinuxSigaction {
                handler: LINUX_SIG_IGN,
                flags: 0x8,
                restorer: 0,
                mask: 0,
            },
        ] {
            assert_eq!(
                linux_sigaction_apply(&mut state, LINUX_SIGTERM as i64, Some(bad)),
                Err(-22),
                "{bad:?}"
            );
        }
        let (old, _) =
            linux_sigaction_apply(&mut state, LINUX_SIGTERM as i64, None).unwrap();
        assert_eq!(old.handler, 0x401000);
        // SIGKILL/SIGSTOP still cannot be caught.
        for signal in [LINUX_SIGKILL, LINUX_SIGSTOP] {
            assert_eq!(
                linux_sigaction_apply(&mut state, signal as i64, handler_act(0, 0)),
                Err(-22)
            );
        }
    }

    #[test]
    fn generate_caught_for_every_default_class() {
        // Terminate, stop, and default-ignore defaults are all
        // caught when a handler is installed; nothing stops
        // or terminates.
        for signal in [LINUX_SIGTERM, LINUX_SIGTSTP, LINUX_SIGCHLD, LINUX_SIGPIPE] {
            let mut state = LinuxSignalState::new();
            linux_sigaction_apply(&mut state, signal as i64, handler_act(0, 0))
                .unwrap();
            assert_eq!(
                linux_signal_generate_from(&mut state, signal, 77),
                LinuxSignalAction::Caught(signal),
                "{signal}"
            );
            assert!(!state.stopped);
            assert_eq!(state.pending, linux_signal_mask_bit(signal));
            assert_eq!(state.sender[signal as usize], 77);
            // Coalescing keeps the first sender.
            assert_eq!(
                linux_signal_generate_from(&mut state, signal, 78),
                LinuxSignalAction::Caught(signal)
            );
            assert_eq!(state.sender[signal as usize], 77);
        }
        // Blocked or stopped caught signals queue as Pending.
        let mut state = LinuxSignalState::new();
        linux_sigaction_apply(&mut state, LINUX_SIGTERM as i64, handler_act(0, 0))
            .unwrap();
        state.blocked = linux_signal_mask_bit(LINUX_SIGTERM);
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGTERM),
            LinuxSignalAction::Pending
        );
        state.blocked = 0;
        state.stopped = true;
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGTERM),
            LinuxSignalAction::Pending
        );
        assert_eq!(linux_signal_next_caught(&state), None);
        // SIGKILL terminates even with a handler-shaped state
        // (it can never be installed, and generation ignores
        // dispositions for it).
        let mut state = LinuxSignalState::new();
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGKILL),
            LinuxSignalAction::Terminate(LINUX_SIGKILL)
        );
        // Caught SIGCONT: delivered when running, resumes and
        // then delivers when stopped, queues when blocked
        // (but still resumes a stopped process).
        let mut state = LinuxSignalState::new();
        linux_sigaction_apply(&mut state, LINUX_SIGCONT as i64, handler_act(0, 0))
            .unwrap();
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGCONT),
            LinuxSignalAction::Caught(LINUX_SIGCONT)
        );
        let mut state = LinuxSignalState::new();
        linux_sigaction_apply(&mut state, LINUX_SIGCONT as i64, handler_act(0, 0))
            .unwrap();
        state.stopped = true;
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGCONT),
            LinuxSignalAction::Continue
        );
        assert!(!state.stopped);
        assert_eq!(
            linux_signal_deliver_pending(&mut state),
            LinuxSignalAction::Caught(LINUX_SIGCONT)
        );
        let mut state = LinuxSignalState::new();
        linux_sigaction_apply(&mut state, LINUX_SIGCONT as i64, handler_act(0, 0))
            .unwrap();
        state.blocked = linux_signal_mask_bit(LINUX_SIGCONT);
        state.stopped = true;
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGCONT),
            LinuxSignalAction::Continue
        );
        assert!(!state.stopped);
        assert_eq!(
            linux_signal_deliver_pending(&mut state),
            LinuxSignalAction::Discard
        );
    }

    #[test]
    fn delivery_selection_lowest_first_mask_and_resethand() {
        let mut state = LinuxSignalState::new();
        // SIGUSR2 installed first, SIGUSR1 second; both
        // pending: the lowest number is delivered first.
        linux_sigaction_apply(
            &mut state,
            LINUX_SIGUSR2 as i64,
            handler_act(0, linux_signal_mask_bit(LINUX_SIGINT)),
        )
        .unwrap();
        linux_sigaction_apply(&mut state, LINUX_SIGUSR1 as i64, handler_act(0, 0))
            .unwrap();
        linux_signal_generate_from(&mut state, LINUX_SIGUSR2, 5);
        linux_signal_generate_from(&mut state, LINUX_SIGUSR1, 6);
        assert_eq!(linux_signal_next_caught(&state), Some(LINUX_SIGUSR1));
        let delivery = linux_signal_peek_delivery(&state).unwrap();
        assert_eq!(delivery.signal, LINUX_SIGUSR1);
        assert_eq!(delivery.sender, 6);
        assert_eq!(delivery.saved_blocked, 0);
        // The signal itself is blocked during its handler.
        assert_eq!(
            delivery.handler_blocked,
            linux_signal_mask_bit(LINUX_SIGUSR1)
        );
        // Peek does not mutate; commit clears pending/sender
        // and installs the handler mask.
        assert_eq!(state.pending & linux_signal_mask_bit(LINUX_SIGUSR1), linux_signal_mask_bit(LINUX_SIGUSR1));
        linux_signal_commit_delivery(&mut state, &delivery);
        assert_eq!(state.pending, linux_signal_mask_bit(LINUX_SIGUSR2));
        assert_eq!(state.sender[LINUX_SIGUSR1 as usize], 0);
        assert_eq!(state.blocked, linux_signal_mask_bit(LINUX_SIGUSR1));
        // Next delivery: sa_mask joins the blocked mask.
        let delivery = linux_signal_peek_delivery(&state).unwrap();
        assert_eq!(delivery.signal, LINUX_SIGUSR2);
        assert_eq!(
            delivery.handler_blocked,
            linux_signal_mask_bit(LINUX_SIGUSR1)
                | linux_signal_mask_bit(LINUX_SIGUSR2)
                | linux_signal_mask_bit(LINUX_SIGINT)
        );
        // SA_NODEFER leaves the signal itself unblocked.
        let mut state = LinuxSignalState::new();
        linux_sigaction_apply(
            &mut state,
            LINUX_SIGTERM as i64,
            handler_act(LINUX_SA_NODEFER, 0),
        )
        .unwrap();
        linux_signal_generate(&mut state, LINUX_SIGTERM);
        let delivery = linux_signal_peek_delivery(&state).unwrap();
        assert_eq!(delivery.handler_blocked, 0);
        // SA_RESETHAND resets the disposition at commit, so a
        // second instance takes the default action.
        let mut state = LinuxSignalState::new();
        linux_sigaction_apply(
            &mut state,
            LINUX_SIGTERM as i64,
            handler_act(LINUX_SA_RESETHAND, 0),
        )
        .unwrap();
        linux_signal_generate(&mut state, LINUX_SIGTERM);
        let delivery = linux_signal_peek_delivery(&state).unwrap();
        linux_signal_commit_delivery(&mut state, &delivery);
        assert_eq!(state.handler[LINUX_SIGTERM as usize], LINUX_SIG_DFL);
        assert_eq!(state.flags[LINUX_SIGTERM as usize], 0);
        state.blocked = 0;
        assert_eq!(
            linux_signal_generate(&mut state, LINUX_SIGTERM),
            LinuxSignalAction::Terminate(LINUX_SIGTERM)
        );
        // Blocked pending caught signals are not selected.
        let mut state = LinuxSignalState::new();
        linux_sigaction_apply(&mut state, LINUX_SIGTERM as i64, handler_act(0, 0))
            .unwrap();
        state.blocked = linux_signal_mask_bit(LINUX_SIGTERM);
        linux_signal_generate(&mut state, LINUX_SIGTERM);
        assert_eq!(linux_signal_next_caught(&state), None);
        assert_eq!(linux_signal_peek_delivery(&state), None);
        // Unblocking reports Caught with the bit left set for
        // the delivery point to commit.
        let (_, action) = linux_sigprocmask_apply(
            &mut state,
            LINUX_SIG_UNBLOCK as i64,
            Some(linux_signal_mask_bit(LINUX_SIGTERM)),
        )
        .unwrap();
        assert_eq!(action, LinuxSignalAction::Caught(LINUX_SIGTERM));
        assert_eq!(state.pending, linux_signal_mask_bit(LINUX_SIGTERM));
        // Installing a handler for a pending unblocked signal
        // likewise reports Caught.
        let mut state = LinuxSignalState::new();
        state.pending = linux_signal_mask_bit(LINUX_SIGTERM);
        let (_, action) = linux_sigaction_apply(
            &mut state,
            LINUX_SIGTERM as i64,
            handler_act(0, 0),
        )
        .unwrap();
        assert_eq!(action, LinuxSignalAction::Caught(LINUX_SIGTERM));
    }

    #[test]
    fn interrupted_syscall_eintr_vs_sa_restart() {
        // Without SA_RESTART: resume after the instruction
        // with -EINTR. With it: retry the instruction with
        // its original number.
        assert_eq!(
            linux_signal_interrupted_outcome(0, 0x401000, 61),
            (0x401002, (-4i64) as u64)
        );
        assert_eq!(
            linux_signal_interrupted_outcome(LINUX_SA_RESTART, 0x401000, 61),
            (0x401000, 61)
        );
        assert_eq!(
            linux_signal_interrupted_outcome(
                LINUX_SA_RESTART | LINUX_SA_SIGINFO,
                0x401000,
                0
            ),
            (0x401000, 0)
        );
    }

    #[test]
    fn fork_inherits_handlers_exec_resets_them() {
        let mut parent = LinuxSignalState::new();
        linux_sigaction_apply(
            &mut parent,
            LINUX_SIGTERM as i64,
            handler_act(LINUX_SA_RESTART, linux_signal_mask_bit(LINUX_SIGINT)),
        )
        .unwrap();
        linux_sigaction_apply(
            &mut parent,
            LINUX_SIGPIPE as i64,
            Some(LinuxSigaction {
                handler: LINUX_SIG_IGN,
                flags: 0,
                restorer: 0,
                mask: 0,
            }),
        )
        .unwrap();
        parent.blocked = linux_signal_mask_bit(LINUX_SIGUSR1);
        parent.pending = linux_signal_mask_bit(LINUX_SIGUSR1);
        parent.sender[LINUX_SIGUSR1 as usize] = 9;
        // Fork/clone: handler disposition, flags, restorer,
        // sa_mask, and blocked mask inherited; pending and
        // sender cleared.
        let child = parent.fork_child();
        assert_eq!(child.handler[LINUX_SIGTERM as usize], 0x401000);
        assert_eq!(child.restorer[LINUX_SIGTERM as usize], 0x402000);
        assert_eq!(
            child.mask[LINUX_SIGTERM as usize],
            linux_signal_mask_bit(LINUX_SIGINT)
        );
        assert_eq!(child.blocked, parent.blocked);
        assert_eq!(child.pending, 0);
        assert_eq!(child.sender[LINUX_SIGUSR1 as usize], 0);
        // Execve: caught handler resets to SIG_DFL with
        // flags/restorer/mask cleared, SIG_IGN stays, blocked
        // and pending preserved.
        let mut image = parent;
        image.exec_reset();
        assert_eq!(image.handler[LINUX_SIGTERM as usize], LINUX_SIG_DFL);
        assert_eq!(image.flags[LINUX_SIGTERM as usize], 0);
        assert_eq!(image.restorer[LINUX_SIGTERM as usize], 0);
        assert_eq!(image.mask[LINUX_SIGTERM as usize], 0);
        assert_eq!(image.handler[LINUX_SIGPIPE as usize], LINUX_SIG_IGN);
        assert_eq!(image.blocked, parent.blocked);
        assert_eq!(image.pending, parent.pending);
    }
}
