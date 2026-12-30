//! Canonical console line discipline for Linux fd 0 (D66).
//!
//! Keyboard events from the IRQ1 queue (`keyboard::next_event`) are
//! translated to bytes and edited here, in the style of a Linux tty in
//! canonical mode: input is not readable until a line is completed with
//! Enter (or flushed with Ctrl-D), Backspace/Ctrl-U/Ctrl-W edit the
//! pending line, and Ctrl-C discards it. There is no termios yet, so the
//! discipline is fixed. Since D72 the reader's drain also
//! generates `SIGINT` to the reading process on Ctrl-C (there
//! is no foreground process group; see the D72 doc): the
//! discipline here still only flushes the edit buffer and
//! echoes `^C`, and `process::linux_read_current` decides the
//! signal action. Ctrl-backslash (`SIGQUIT`) and Ctrl-Z (`SIGTSTP`)
//! are not generated yet.
//!
//! The state is a single global console, matching the single PS/2
//! keyboard. It is only touched from `process::linux_read_current`,
//! which runs under the process-manager lock on the BSP, so no extra
//! synchronisation is taken here. The Ring-3 input broker
//! (`ReadInputEvents`) drains the same keyboard event queue: whichever
//! consumer drains first wins an event, and arbitrating between a GUI
//! broker and a shell on stdin is a later gate.

use crate::keyboard::{KeyEvent, MOD_CTRL};

/// Total console input buffering (completed lines plus the line being
/// edited). One byte is always reserved so Enter can complete a line
/// even when the edit buffer is full.
pub const CONSOLE_INPUT_CAPACITY: usize = 512;

/// What the caller should echo to the serial console for one fed byte.
/// Rendering lives in the caller so this module stays host-testable
/// (serial output is port I/O).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleEcho {
    None,
    Byte(u8),
    /// Erase this many echoed characters (`BS SP BS` each).
    Erase(usize),
    Newline,
    Interrupt,
    Bell,
}

/// Outcome of a non-blocking console read attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleRead {
    Bytes(usize),
    /// Ctrl-D on an empty line: the reader sees end-of-file once.
    Eof,
    /// No completed line is available yet.
    WouldBlock,
}

pub struct ConsoleInput {
    buffer: [u8; CONSOLE_INPUT_CAPACITY],
    /// Bytes in use: `buffer[..ready]` is readable, the rest is the
    /// line currently being edited.
    len: usize,
    ready: usize,
    eof_pending: bool,
}

impl ConsoleInput {
    pub const fn new() -> Self {
        Self {
            buffer: [0; CONSOLE_INPUT_CAPACITY],
            len: 0,
            ready: 0,
            eof_pending: false,
        }
    }

    /// Translate one keyboard event to a console byte and feed it.
    /// Key releases, extended keys (arrows, function keys — no escape
    /// sequences yet) and untranslated keys produce no input.
    pub fn feed_event(&mut self, event: KeyEvent) -> ConsoleEcho {
        if !event.pressed || event.ascii == 0 {
            return ConsoleEcho::None;
        }
        let byte = if event.modifiers & MOD_CTRL != 0 && event.ascii.is_ascii_alphabetic() {
            // Ctrl-A..Ctrl-Z map to 0x01..0x1a, as on a Linux tty. This
            // covers Ctrl-C/D/U/W/H/I/J/M through the same path as the
            // dedicated keys.
            event.ascii.to_ascii_lowercase() - b'a' + 1
        } else {
            event.ascii
        };
        self.feed_byte(byte)
    }

    pub fn feed_byte(&mut self, byte: u8) -> ConsoleEcho {
        match byte {
            b'\n' | b'\r' => {
                // The reserved byte guarantees this always fits.
                self.buffer[self.len] = b'\n';
                self.len += 1;
                self.ready = self.len;
                ConsoleEcho::Newline
            }
            0x04 => {
                // Ctrl-D: flush a partial line without a newline, or
                // queue a one-shot EOF when the edit buffer is empty.
                if self.len > self.ready {
                    self.ready = self.len;
                } else {
                    self.eof_pending = true;
                }
                ConsoleEcho::None
            }
            0x03 => {
                // Ctrl-C: discard the line being edited;
                // completed lines stay readable. The caller
                // generates SIGINT to the reader (D72).
                self.len = self.ready;
                ConsoleEcho::Interrupt
            }
            0x15 => {
                // Ctrl-U: kill the line being edited.
                let erased = self.len - self.ready;
                self.len = self.ready;
                ConsoleEcho::Erase(erased)
            }
            0x17 => {
                // Ctrl-W: erase trailing blanks, then the last word.
                let mut end = self.len;
                while end > self.ready && self.buffer[end - 1] == b' ' {
                    end -= 1;
                }
                while end > self.ready && self.buffer[end - 1] != b' ' {
                    end -= 1;
                }
                let erased = self.len - end;
                self.len = end;
                ConsoleEcho::Erase(erased)
            }
            0x08 | 0x7f => {
                if self.len > self.ready {
                    self.len -= 1;
                    ConsoleEcho::Erase(1)
                } else {
                    ConsoleEcho::None
                }
            }
            b'\t' | 0x20..=0x7e => {
                if self.len + 1 >= CONSOLE_INPUT_CAPACITY {
                    // Full: drop the character rather than overwrite
                    // unread input, and say so.
                    ConsoleEcho::Bell
                } else {
                    self.buffer[self.len] = byte;
                    self.len += 1;
                    ConsoleEcho::Byte(byte)
                }
            }
            _ => ConsoleEcho::None,
        }
    }

    /// Copy readable input into `output`. A canonical read returns at
    /// most one line: it stops after the first newline even if more
    /// completed input is buffered. A short output buffer leaves the
    /// remainder of the line for the next read.
    pub fn read_into(&mut self, output: &mut [u8]) -> ConsoleRead {
        if output.is_empty() {
            return ConsoleRead::Bytes(0);
        }
        if self.ready == 0 {
            if self.eof_pending {
                self.eof_pending = false;
                return ConsoleRead::Eof;
            }
            return ConsoleRead::WouldBlock;
        }
        let mut limit = self.ready;
        for index in 0..self.ready {
            if self.buffer[index] == b'\n' {
                limit = index + 1;
                break;
            }
        }
        let count = limit.min(output.len());
        output[..count].copy_from_slice(&self.buffer[..count]);
        self.buffer.copy_within(count..self.len, 0);
        self.len -= count;
        self.ready -= count;
        ConsoleRead::Bytes(count)
    }
}

static mut CONSOLE_INPUT: ConsoleInput = ConsoleInput::new();

/// Access the global console. Callers must hold the process-manager
/// lock (the BSP-serialised Linux syscall path); see the module docs.
pub(crate) fn with_console_input<R>(action: impl FnOnce(&mut ConsoleInput) -> R) -> R {
    // SAFETY: single global console, only reached under the
    // process-manager lock from linux_read_current.
    action(unsafe { &mut *core::ptr::addr_of_mut!(CONSOLE_INPUT) })
}

#[cfg(test)]
mod d66_console_tests {
    use super::{ConsoleEcho, ConsoleInput, ConsoleRead, CONSOLE_INPUT_CAPACITY};
    use crate::keyboard::{KeyEvent, MOD_CTRL};

    fn feed(console: &mut ConsoleInput, bytes: &[u8]) {
        for &byte in bytes {
            console.feed_byte(byte);
        }
    }

    fn read(console: &mut ConsoleInput, capacity: usize) -> (ConsoleRead, [u8; 64]) {
        let mut output = [0u8; 64];
        let result = console.read_into(&mut output[..capacity]);
        (result, output)
    }

    #[test]
    fn input_is_not_readable_until_the_line_completes() {
        let mut console = ConsoleInput::new();
        assert_eq!(read(&mut console, 64).0, ConsoleRead::WouldBlock);
        feed(&mut console, b"ls -l");
        assert_eq!(read(&mut console, 64).0, ConsoleRead::WouldBlock);
        assert_eq!(console.feed_byte(b'\n'), ConsoleEcho::Newline);
        let (result, output) = read(&mut console, 64);
        assert_eq!(result, ConsoleRead::Bytes(6));
        assert_eq!(&output[..6], b"ls -l\n");
        assert_eq!(read(&mut console, 64).0, ConsoleRead::WouldBlock);
    }

    #[test]
    fn a_read_returns_at_most_one_line_and_keeps_the_remainder() {
        let mut console = ConsoleInput::new();
        feed(&mut console, b"one\ntwo\n");
        let (result, output) = read(&mut console, 64);
        assert_eq!(result, ConsoleRead::Bytes(4));
        assert_eq!(&output[..4], b"one\n");
        // A short buffer splits the line across reads.
        let (result, output) = read(&mut console, 2);
        assert_eq!(result, ConsoleRead::Bytes(2));
        assert_eq!(&output[..2], b"tw");
        let (result, output) = read(&mut console, 64);
        assert_eq!(result, ConsoleRead::Bytes(2));
        assert_eq!(&output[..2], b"o\n");
    }

    #[test]
    fn editing_keys_rewrite_the_pending_line() {
        let mut console = ConsoleInput::new();
        feed(&mut console, b"lss");
        assert_eq!(console.feed_byte(0x08), ConsoleEcho::Erase(1)); // Backspace
        feed(&mut console, b" /tmp");
        assert_eq!(console.feed_byte(0x17), ConsoleEcho::Erase(4)); // Ctrl-W
        feed(&mut console, b"junk");
        assert_eq!(console.feed_byte(0x15), ConsoleEcho::Erase(7)); // Ctrl-U
        feed(&mut console, b"pwd\n");
        let (result, output) = read(&mut console, 64);
        assert_eq!(result, ConsoleRead::Bytes(4));
        assert_eq!(&output[..4], b"pwd\n");
        // Editing never reaches into a completed, unread line.
        feed(&mut console, b"done\nx");
        assert_eq!(console.feed_byte(0x7f), ConsoleEcho::Erase(1)); // DEL
        assert_eq!(console.feed_byte(0x08), ConsoleEcho::None);
        let (result, output) = read(&mut console, 64);
        assert_eq!(result, ConsoleRead::Bytes(5));
        assert_eq!(&output[..5], b"done\n");
    }

    #[test]
    fn ctrl_d_flushes_a_partial_line_and_eof_is_one_shot() {
        let mut console = ConsoleInput::new();
        feed(&mut console, b"partial");
        assert_eq!(console.feed_byte(0x04), ConsoleEcho::None);
        let (result, output) = read(&mut console, 64);
        assert_eq!(result, ConsoleRead::Bytes(7));
        assert_eq!(&output[..7], b"partial");
        // Ctrl-D on an empty line is EOF, delivered exactly once.
        console.feed_byte(0x04);
        assert_eq!(read(&mut console, 64).0, ConsoleRead::Eof);
        assert_eq!(read(&mut console, 64).0, ConsoleRead::WouldBlock);
        // Typing after EOF works normally.
        feed(&mut console, b"again\n");
        let (result, output) = read(&mut console, 64);
        assert_eq!(result, ConsoleRead::Bytes(6));
        assert_eq!(&output[..6], b"again\n");
    }

    #[test]
    fn ctrl_c_discards_only_the_line_being_edited() {
        let mut console = ConsoleInput::new();
        feed(&mut console, b"kept\nthrowaway");
        assert_eq!(console.feed_byte(0x03), ConsoleEcho::Interrupt);
        console.feed_byte(b'\n');
        let (result, output) = read(&mut console, 64);
        assert_eq!(result, ConsoleRead::Bytes(5));
        assert_eq!(&output[..5], b"kept\n");
        let (result, output) = read(&mut console, 64);
        assert_eq!(result, ConsoleRead::Bytes(1));
        assert_eq!(&output[..1], b"\n");
    }

    #[test]
    fn keyboard_events_translate_ctrl_and_ignore_releases() {
        let mut console = ConsoleInput::new();
        let key = |ascii: u8, pressed: bool, modifiers: u8| KeyEvent {
            keycode: 0,
            ascii,
            pressed,
            modifiers,
        };
        assert_eq!(console.feed_event(key(b'a', false, 0)), ConsoleEcho::None);
        assert_eq!(console.feed_event(key(0, true, 0)), ConsoleEcho::None);
        assert_eq!(console.feed_event(key(b'x', true, 0)), ConsoleEcho::Byte(b'x'));
        // Ctrl-U kills the pending 'x'; Ctrl-J completes an empty line.
        assert_eq!(console.feed_event(key(b'u', true, MOD_CTRL)), ConsoleEcho::Erase(1));
        assert_eq!(console.feed_event(key(b'j', true, MOD_CTRL)), ConsoleEcho::Newline);
        let (result, output) = read(&mut console, 64);
        assert_eq!(result, ConsoleRead::Bytes(1));
        assert_eq!(&output[..1], b"\n");
    }

    #[test]
    fn a_full_buffer_drops_input_but_enter_still_completes() {
        let mut console = ConsoleInput::new();
        for _ in 0..CONSOLE_INPUT_CAPACITY - 1 {
            assert_eq!(console.feed_byte(b'a'), ConsoleEcho::Byte(b'a'));
        }
        assert_eq!(console.feed_byte(b'b'), ConsoleEcho::Bell);
        assert_eq!(console.feed_byte(b'\n'), ConsoleEcho::Newline);
        let mut output = [0u8; CONSOLE_INPUT_CAPACITY];
        assert_eq!(
            console.read_into(&mut output),
            ConsoleRead::Bytes(CONSOLE_INPUT_CAPACITY)
        );
        assert_eq!(output[CONSOLE_INPUT_CAPACITY - 1], b'\n');
        assert_eq!(read(&mut console, 64).0, ConsoleRead::WouldBlock);
    }
}
