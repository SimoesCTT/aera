# Linux L3 D66 — console stdin

D66 (2026-12-22, host-tested source milestone; no QEMU run
claimed) is the first terminal/shell slice: `read` on a readable
console descriptor (fd 0 and its duplicates) now returns canonical
lines from the PS/2 keyboard queue instead of `EBADF`. A fixed
canonical line discipline (`kernel/src/console.rs`) sits between
the IRQ1 event queue and the Linux descriptor layer, with echo to
the serial console. This is the input half a shell needs; pipes
and fork/clone are the next slices.

## Semantics

- Readable stdio descriptors read console input; writable ones
  (stdout/stderr and duplicates) still return `EBADF` on read, and
  a zero-length read returns 0 without consuming input.
- Canonical mode, fixed (no termios yet): typed characters are
  edited into a pending line and are not readable until Enter
  completes the line (the newline is included) or Ctrl-D flushes
  a partial line without one. A read returns at most one line,
  and a short buffer splits a line across reads, as on Linux.
- Editing: Backspace/DEL erases one character, Ctrl-W erases the
  last word (trailing blanks first), Ctrl-U kills the pending
  line, Ctrl-C discards the pending line and echoes `^C`.
  Completed, unread lines are never edited. Ctrl-A..Ctrl-Z map to
  `0x01..0x1a` through the keyboard modifier state, so Ctrl-H/J/M
  act as Backspace/Enter. Key releases, extended keys (arrows,
  function keys — no escape sequences yet), and untranslated keys
  produce no input.
- Ctrl-D on an empty line is end-of-file: one read returns 0,
  the next blocks or returns `EAGAIN` again; typing afterwards
  works normally. EOF is a queued one-shot marker, not a sticky
  state.
- Echo goes to the serial console as input is drained by a read:
  printable characters and Tab as themselves, Enter as CR-LF,
  erasures as `BS SP BS`, Ctrl-C as `^C` plus CR-LF, and a bell
  when the 512-byte input buffer (completed lines plus the
  pending line) is full and a character is dropped. One buffer
  byte is reserved so Enter can always complete a line.
- Blocking policy, decided against the scheduler: the Linux
  syscall frame cannot be parked yet (no wait queue for Linux
  frames; syscall entry clears IF via FMASK), so a blocking
  console read waits in the dispatcher — outside the
  process-manager lock — with `sti; hlt; cli`, retrying after
  each interrupt (keyboard IRQ1 queues the event; the timer also
  wakes the wait). The reading process stays Running on the BSP
  for the duration, so other processes are not scheduled until
  the read completes or EOF. With `O_NONBLOCK` (settable via
  `fcntl` `F_SETFL`, shared across duplicates as before) a read
  with no completed line returns `EAGAIN` immediately.
  **Superseded by D70 (2026-12-26):** a blocking console read
  now parks in the scheduler (`ConsoleRead` wait reason) and
  retries when keyboard input is queued, so other processes run
  while input is awaited. See
  `LINUX-L3-D70-SYSCALL-PARKING.md`.

## Limits (unchanged boundaries)

- No termios: canonical mode, echo, and the control characters
  are fixed; raw mode, `VMIN`/`VTIME`, and window size
  (`TIOCGWINSZ`) do not exist yet, so full-screen programs cannot
  use the console yet. No signals: Ctrl-C/Ctrl-Z cannot interrupt
  or stop a process — Ctrl-C only flushes the pending line, and
  a blocking read cannot be interrupted.
- The console and the Ring-3 input broker (`ReadInputEvents`)
  drain the same keyboard event queue: whichever consumer drains
  first wins an event. Arbitrating between a GUI broker and a
  shell on stdin is a later gate.
- Superseded by D70: a blocking read parks in the scheduler
  instead of monopolising the BSP (see above). Input is PS/2 keyboard
  only — no serial-console input, no USB HID — and echo is
  serial only, not the framebuffer.
- Descriptors and the cwd remain path-based, directory-entry
  timestamps are still not updated, and there is no journaling,
  as before. AERA is not a completed desktop OS or physical-PC
  certified, and FerriFirm does not yet hand off to the kernel
  (Limine remains the boot path).

## Host verification (2026-12-22)

- Kernel workspace: 155/155 host tests passed (ABI 6, kernel
  105, linux-abi 11, QRE 33; baseline 148/148 at D65), including
  seven new console line-discipline tests: input unreadable
  until the line completes, one line per read with short-buffer
  splitting, Backspace/DEL/Ctrl-W/Ctrl-U editing that never
  reaches a completed line, Ctrl-D partial-line flush and
  one-shot EOF, Ctrl-C discarding only the pending line,
  keyboard-event translation (Ctrl combos, releases and
  untranslated keys ignored), and a full buffer dropping input
  with a bell while Enter still completes the line.
- Galvin (3/3), FerriFirm subcrates (51/51), and the D56
  consolidation verifier were re-run for D66 and pass.
- Bare-metal release build passed with the already-installed
  `nightly-2026-11-21` toolchain (`cargo +nightly-2026-11-21
  build --release -p aera-kernel --target x86_64-unknown-none
  --locked`, target directory outside the tree; 37 pre-existing
  warnings, the same count as D65). ISO and QEMU were not run:
  QEMU is not installed in this environment and no large
  toolchain install was done. The blocking wait (`sti; hlt; cli`
  in the dispatcher) is therefore compiled but not yet exercised
  in a guest.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk should
verify, in one boot, with serial markers and injected keystrokes:

- [ ] A blocking `read(0, ...)` waits, echoes the typed line on
      serial, and returns it including the newline on Enter;
      a second read returns the next line, not a merged buffer.
- [ ] Backspace, Ctrl-W, and Ctrl-U visibly edit the echoed
      line and the returned bytes match the edited line.
- [ ] Ctrl-D after a partial line returns it without a newline;
      Ctrl-D on an empty line returns 0 once, and the next read
      blocks again.
- [ ] Ctrl-C discards the pending line (echoed `^C`) without
      killing the reader, and the following line reads cleanly.
- [ ] `F_SETFL` `O_NONBLOCK` makes an empty read return
      `EAGAIN` immediately; clearing it restores blocking.
- [ ] `read` on fd 1/2 is `EBADF`, a duplicate of fd 0 reads the
      same console, and a zero-length read returns 0 without
      consuming a queued line.
