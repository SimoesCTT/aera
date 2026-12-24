//! Bounded in-kernel pipes for Linux `pipe`/`pipe2` (D67).
//!
//! A pipe is a fixed-capacity byte ring in a small global table. The
//! read and write ends are ordinary process descriptors
//! (`LinuxFdKind::PipeRead`/`PipeWrite` in `process.rs`) carrying the
//! pipe's id; how many ends are open is derived by scanning the
//! descriptor tables, never stored here, so `dup`/`dup2`/`dup3`/
//! `fcntl`, `close`, execve `O_CLOEXEC` closing, and process teardown
//! all adjust the counts by construction and cannot desynchronise a
//! reference count. This module owns only the buffered bytes and the
//! slot table; EOF (`read` returns 0 when no write end remains) and
//! `EPIPE` (write when no read end remains, no `SIGPIPE` yet — there
//! are no signals) are decided by the caller from those counts.
//!
//! Blocking policy, decided against the scheduler: a Linux syscall
//! frame cannot be parked yet, and the D66 dispatcher wait
//! (`sti; hlt; cli` outside the process-manager lock) only helps when
//! an interrupt produces the awaited data, as the keyboard IRQ does
//! for console stdin. No interrupt produces pipe data, and the
//! process holding the other end cannot be scheduled while the
//! waiting frame monopolises the BSP (timer preemption only switches
//! Ring-3 frames), so waiting in the dispatcher would deadlock, not
//! block. D67 therefore returns `EAGAIN` for a pipe read/write that
//! cannot make progress immediately, whether or not `O_NONBLOCK` is
//! set — a documented deviation from Linux. Returning to Ring 3 lets
//! timer preemption run the counterpart process, so a retrying caller
//! can still make progress. Parking Linux syscall frames on a wait
//! queue (the fork/clone gate) is the proper fix and will restore
//! true blocking semantics.
//!
//! The table is only touched from the Linux descriptor layer, which
//! runs under the process-manager lock on the BSP, so no extra
//! synchronisation is taken here (the same arrangement as
//! `console.rs`).

use core::sync::atomic::{AtomicU64, Ordering};

/// Bytes one pipe buffers. Linux defaults to 64 KiB (16 pages);
/// D67 uses 16 KiB so the whole static table stays small. There is
/// no `F_SETPIPE_SZ` yet, so the capacity is fixed.
pub const PIPE_CAPACITY: usize = 16 * 1024;

/// Linux `PIPE_BUF`: writes of at most this many bytes are atomic —
/// they land whole or not at all, never interleaved or partial.
pub const PIPE_BUF: usize = 4096;

/// Pipes that can exist at once. `pipe2` past this is `ENFILE`
/// (the system-wide limit), distinct from `EMFILE` (the caller's
/// descriptor table has no two free slots).
pub const MAX_PIPES: usize = 16;

/// One pipe's buffered bytes as a ring: `buffer[head..]` wrapped at
/// the end of the array holds `len` readable bytes in FIFO order.
pub struct PipeBuffer {
    buffer: [u8; PIPE_CAPACITY],
    head: usize,
    len: usize,
}

impl PipeBuffer {
    pub const fn new() -> Self {
        Self {
            buffer: [0; PIPE_CAPACITY],
            head: 0,
            len: 0,
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.len
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn free(&self) -> usize {
        PIPE_CAPACITY - self.len
    }

    /// Copy up to `output.len()` buffered bytes out in FIFO order,
    /// returning how many. Zero means the pipe is empty; whether
    /// that is EOF or would-block depends on the open write ends,
    /// which the caller counts.
    pub fn read_into(&mut self, output: &mut [u8]) -> usize {
        let count = self.len.min(output.len());
        let first = count.min(PIPE_CAPACITY - self.head);
        output[..first].copy_from_slice(&self.buffer[self.head..self.head + first]);
        if count > first {
            output[first..count].copy_from_slice(&self.buffer[..count - first]);
        }
        self.head = (self.head + count) % PIPE_CAPACITY;
        self.len -= count;
        if self.len == 0 {
            self.head = 0;
        }
        count
    }

    /// Buffer `data`, returning how many bytes landed, or `None`
    /// when the write would block. A write of at most `PIPE_BUF`
    /// bytes is atomic: if it does not fit whole, nothing is
    /// buffered. A larger write buffers what fits (a partial write)
    /// and only would-blocks when the pipe is completely full. The
    /// caller handles `EPIPE` (no read ends) before calling this.
    pub fn write_from(&mut self, data: &[u8]) -> Option<usize> {
        if data.len() <= PIPE_BUF && data.len() > self.free() {
            return None;
        }
        let count = data.len().min(self.free());
        if count == 0 {
            return None;
        }
        let tail = (self.head + self.len) % PIPE_CAPACITY;
        let first = count.min(PIPE_CAPACITY - tail);
        self.buffer[tail..tail + first].copy_from_slice(&data[..first]);
        if count > first {
            self.buffer[..count - first].copy_from_slice(&data[first..count]);
        }
        self.len += count;
        Some(count)
    }
}

struct PipeSlot {
    /// Unique for the life of the boot (never reused), so a stale
    /// descriptor can never alias a later pipe in the same slot.
    id: u64,
    buffer: PipeBuffer,
}

static mut PIPES: [Option<PipeSlot>; MAX_PIPES] = [const { None }; MAX_PIPES];
static NEXT_PIPE_ID: AtomicU64 = AtomicU64::new(1);

/// Access the global pipe table. Callers must hold the
/// process-manager lock (the BSP-serialised Linux syscall path); see
/// the module docs.
fn with_pipe_table<R>(action: impl FnOnce(&mut [Option<PipeSlot>; MAX_PIPES]) -> R) -> R {
    // SAFETY: single global table, only reached under the
    // process-manager lock from the Linux descriptor layer.
    action(unsafe { &mut *core::ptr::addr_of_mut!(PIPES) })
}

/// Allocate a pipe slot and return its id, or `None` when the table
/// is full. Reclaiming slots whose ends have all closed is the
/// caller's job (it owns the descriptor tables the counts come
/// from); see `free_pipe`.
pub(crate) fn allocate_pipe() -> Option<u64> {
    // Ids start at 1 and are never reused; 0 is the exhausted
    // sentinel after a wrap that cannot happen in practice.
    let id = NEXT_PIPE_ID.fetch_add(1, Ordering::AcqRel);
    if id == 0 {
        return None;
    }
    with_pipe_table(|table| {
        let slot = table.iter_mut().find(|slot| slot.is_none())?;
        *slot = Some(PipeSlot {
            id,
            buffer: PipeBuffer::new(),
        });
        Some(id)
    })
}

/// Release the slot for `id` if it exists. Only call this once no
/// descriptor in any process references the pipe; buffered bytes are
/// discarded with it.
pub(crate) fn free_pipe(id: u64) {
    with_pipe_table(|table| {
        for slot in table.iter_mut() {
            if slot.as_ref().is_some_and(|pipe| pipe.id == id) {
                *slot = None;
            }
        }
    });
}

/// Run `action` on the buffer for `id`, or return `None` when no
/// such pipe exists (a descriptor referencing a freed pipe is a
/// kernel invariant failure, reported by the caller as `EIO`).
pub(crate) fn with_pipe<R>(id: u64, action: impl FnOnce(&mut PipeBuffer) -> R) -> Option<R> {
    with_pipe_table(|table| {
        table
            .iter_mut()
            .flatten()
            .find(|pipe| pipe.id == id)
            .map(|pipe| action(&mut pipe.buffer))
    })
}

/// Ids of every live pipe, for the caller's dead-slot reclaim scan.
pub(crate) fn live_pipe_ids() -> [Option<u64>; MAX_PIPES] {
    with_pipe_table(|table| {
        let mut ids = [None; MAX_PIPES];
        for (index, slot) in table.iter().enumerate() {
            ids[index] = slot.as_ref().map(|pipe| pipe.id);
        }
        ids
    })
}

#[cfg(test)]
mod d67_pipe_tests {
    use super::{
        allocate_pipe, free_pipe, live_pipe_ids, with_pipe, PipeBuffer, MAX_PIPES,
        PIPE_BUF, PIPE_CAPACITY,
    };

    #[test]
    fn bytes_read_back_in_fifo_order_across_the_wrap() {
        let mut pipe = PipeBuffer::new();
        assert!(pipe.is_empty());
        assert_eq!(pipe.write_from(b"hello "), Some(6));
        assert_eq!(pipe.write_from(b"world"), Some(5));
        let mut output = [0u8; 8];
        assert_eq!(pipe.read_into(&mut output), 8);
        assert_eq!(&output, b"hello wo");
        // Refill past the physical end of the ring so the tail wraps.
        let filler = [b'x'; PIPE_CAPACITY - 8];
        assert_eq!(pipe.write_from(&filler), Some(PIPE_CAPACITY - 8));
        assert_eq!(pipe.free(), 5);
        let mut output = [0u8; 3];
        assert_eq!(pipe.read_into(&mut output), 3);
        assert_eq!(&output, b"rld");
        // The remaining bytes are the filler, in order, across the wrap.
        let mut drained = 0usize;
        let mut chunk = [0u8; 4096];
        loop {
            let count = pipe.read_into(&mut chunk);
            if count == 0 {
                break;
            }
            assert!(chunk[..count].iter().all(|&byte| byte == b'x'));
            drained += count;
        }
        assert_eq!(drained, PIPE_CAPACITY - 8);
        assert!(pipe.is_empty());
        assert_eq!(pipe.read_into(&mut chunk), 0);
    }

    #[test]
    fn a_short_read_leaves_the_remainder_buffered() {
        let mut pipe = PipeBuffer::new();
        assert_eq!(pipe.write_from(b"0123456789"), Some(10));
        let mut output = [0u8; 4];
        assert_eq!(pipe.read_into(&mut output), 4);
        assert_eq!(&output, b"0123");
        assert_eq!(pipe.len(), 6);
        let mut output = [0u8; 64];
        assert_eq!(pipe.read_into(&mut output), 6);
        assert_eq!(&output[..6], b"456789");
    }

    #[test]
    fn writes_up_to_pipe_buf_are_atomic() {
        let mut pipe = PipeBuffer::new();
        // Fill all but PIPE_BUF - 1 bytes.
        let filler = [b'a'; PIPE_CAPACITY - PIPE_BUF + 1];
        let mut written = 0usize;
        while written < filler.len() {
            let step = (filler.len() - written).min(PIPE_BUF);
            assert_eq!(
                pipe.write_from(&filler[written..written + step]),
                Some(step)
            );
            written += step;
        }
        assert_eq!(pipe.free(), PIPE_BUF - 1);
        // A PIPE_BUF write does not fit whole: nothing lands.
        let atomic = [b'b'; PIPE_BUF];
        assert_eq!(pipe.write_from(&atomic), None);
        assert_eq!(pipe.len(), PIPE_CAPACITY - PIPE_BUF + 1);
        // One byte less fits exactly and fills the pipe.
        assert_eq!(pipe.write_from(&atomic[..PIPE_BUF - 1]), Some(PIPE_BUF - 1));
        assert_eq!(pipe.free(), 0);
        assert_eq!(pipe.write_from(b"c"), None);
    }

    #[test]
    fn writes_past_pipe_buf_are_partial_when_space_runs_out() {
        let mut pipe = PipeBuffer::new();
        let big = [b'd'; PIPE_CAPACITY + PIPE_BUF];
        // Larger than the whole pipe: what fits lands, the rest is
        // the caller's to retry after a read.
        assert_eq!(pipe.write_from(&big), Some(PIPE_CAPACITY));
        assert_eq!(pipe.write_from(&big), None);
        let mut output = [0u8; PIPE_BUF];
        assert_eq!(pipe.read_into(&mut output), PIPE_BUF);
        // Exactly PIPE_BUF free again: a larger write is partial.
        assert_eq!(pipe.write_from(&big[..PIPE_BUF + 1]), Some(PIPE_BUF));
        assert_eq!(pipe.free(), 0);
    }

    #[test]
    fn capacity_and_pipe_buf_match_the_documented_contract() {
        assert_eq!(PIPE_BUF, 4096);
        assert_eq!(PIPE_CAPACITY, 16 * 1024);
        assert_eq!(MAX_PIPES, 16);
        let mut pipe = PipeBuffer::new();
        assert_eq!(pipe.free(), PIPE_CAPACITY);
        // An empty write buffers nothing and reports would-block at
        // this layer; the descriptor layer returns 0 for it first.
        assert_eq!(pipe.write_from(&[]), None);
    }

    #[test]
    fn the_table_allocates_looks_up_and_reuses_slots() {
        // The global table is shared with any other test that touches
        // it, so this test only asserts on its own pipe id and frees
        // it again; ids are never reused even when slots are.
        let id = allocate_pipe().expect("table has a free slot");
        assert!(live_pipe_ids().contains(&Some(id)));
        assert_eq!(
            with_pipe(id, |buffer| buffer.write_from(b"ping")),
            Some(Some(4))
        );
        let mut output = [0u8; 4];
        assert_eq!(
            with_pipe(id, |buffer| buffer.read_into(&mut output)),
            Some(4)
        );
        assert_eq!(&output, b"ping");
        free_pipe(id);
        assert!(!live_pipe_ids().contains(&Some(id)));
        assert_eq!(with_pipe(id, |buffer| buffer.len()), None);
        let next = allocate_pipe().expect("freed slot is reusable");
        assert_ne!(next, id);
        free_pipe(next);
    }
}
