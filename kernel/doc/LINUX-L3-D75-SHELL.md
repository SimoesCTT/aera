# Linux L3 D75 — shell first slice (`aera-sh`)

D75 (2026-12-31, host-tested source milestone; no QEMU run
claimed) is the tenth terminal/shell slice after D66 console
stdin, D67 pipes, D68 fork, D69 wait4/zombie retention, D70
syscall-frame parking, D71 clone/vfork, D72 signals, D73
signal handler delivery, and D74 execve argv/envp stack
packing: `aera-sh`, a first-slice command shell that ties
those pieces together. It is a new workspace crate
(`shell/`, package `aera-sh`) with a pure, allocation-free
`no_std` core (`shell/src/lib.rs`) and a freestanding binary
(`shell/src/main.rs`) speaking raw Linux x86-64 syscalls.
The kernel change is one line: the execve path alias
`/bin/aera-sh` → `/AERASH.ELF`, following the existing
`/bin/aera-*` pattern in `kernel/src/elf.rs`.

This is a shell first slice, not a POSIX shell and not a
finished userspace: see the limits below. It is also not yet
installed anywhere — see the installation gap.

## What it does

- Loop: write the prompt `aera$ ` to fd 1, read one line
  from fd 0, run it, repeat. Input is buffered, so short
  reads are accumulated and several lines arriving in one
  read (a pipe) are carried over, not discarded. End of
  input with nothing pending exits 0; a final partial line
  without a newline is run, then the shell exits with that
  command's status. A `read` failure prints the errno and
  exits 1 rather than spinning.
- Parsing (library, host-tested): spaces/tabs split tokens;
  single quotes group literally (no escapes inside); double
  quotes group with backslash escaping the next byte;
  backslash outside quotes escapes the next byte (a trailing
  backslash is kept literally — no line continuation); `#`
  at the start of a token comments out the rest of the line,
  while a `#` inside a token is literal; adjacent quoted and
  unquoted parts join; an empty quoted string is a real
  empty token. Empty/whitespace/comment-only lines run
  nothing and leave the last status unchanged.
- Built-ins, run in the shell process:
  - `cd [directory]` — `chdir`; bare `cd` goes to `/`
    because there is no home-directory model yet to mean
    anything else. Failure prints to fd 2, status 1, shell
    continues.
  - `pwd` — `getcwd` plus newline.
  - `exit [status]` — decimal 0–255; bare `exit` uses the
    last command's status. An invalid status or extra
    arguments are a usage error (status 2) and the shell
    keeps running.
  - `help` — the built-in list.
  Wrong argument counts for any built-in are usage errors
  (status 2); nothing runs.
- External commands: `fork`; in the child, `execve` with
  argv as typed (tokens NUL-terminated in the parse storage)
  and the fixed environment below; on failure the child
  prints `aera-sh: <cmd>: not found or cannot execute
  (errno N)` to fd 2 and exits 127. The parent blocks in
  `wait4` for exactly that child (retrying on `EINTR`) and
  records the status: the exit code, or 128 + signal for a
  signal death, which is also reported on fd 2. A `fork`
  failure prints the errno, status 1, shell continues.
- Lookup: a command name containing `/` is used as-is
  (absolute, or relative to the working directory); any
  other name is resolved under the fixed search path
  `/bin` only. There is no current-directory fallback and
  no `PATH` variable to change yet.
- Fixed environment for every external command, exactly
  `PATH=/bin` and `TERM=aera`. There is no home-directory
  or user model yet, so no `HOME`/`USER` is invented.

## Bounds

- Line: at most 512 bytes excluding the newline (the D66
  console buffers 512 bytes total, so a typed line fits).
  A longer line is discarded up to its newline, reported,
  status 2.
- At most 32 argv tokens, command included (the D74 execve
  cap is 64); the 33rd token is a parse error, status 2.
- Resolved path buffer 256 bytes; a longer name is refused
  with status 127 before any `fork`.
- All buffers are fixed BSS in the shell image; nothing
  large sits on the one-page initial stack, and there is
  no allocator.

## The binary and the loader

`aera-sh` builds for `x86_64-unknown-none` as a static
`ET_EXEC` image at `0x400000` (`shell/linker.ld`, passed
from `shell/build.rs`): three readable `PT_LOAD` segments
(R+X text, R rodata, R+W data/BSS), page-disjoint, none
writable-and-executable, clear of the initial stack page
at `0x801000` — the shape `load_exec` in
`kernel/src/elf.rs` accepts. The program-header table is
not covered by a `PT_LOAD`, so the loader omits `AT_PHDR`
(as D74 specifies); the shell reads no auxv and does not
care. To make room for a second bare-metal binary, the
kernel linker script moved out of the workspace
`.cargo/config.toml` (where it was forced onto every
`x86_64-unknown-none` build) into `kernel/build.rs`,
mirroring `shell/build.rs`; the kernel image entry is
unchanged. The D56 consolidation verifier now expects five
workspace crates.

## Installation gap (not done in D75)

The shell binary is built, not installed: nothing places
it on a disk image, and no boot path launches it. To run
it in a guest, the built ELF must be placed on the FAT
root as `/AERASH.ELF` (which the new `/bin/aera-sh` alias
then resolves to, and which a typed `/AERASH.ELF` also
reaches directly) and something must `execve` it with the
console on fds 0/1/2. Until that installation step exists
and a QEMU run proves it, no claim is made that AERA boots
to this shell.

## Limits

- No pipes, redirection, background jobs, job control, or
  process groups; one foreground command at a time.
- No globbing, variable/tilde/command substitution,
  aliases, functions, control flow, history, line editing
  beyond the D66 console discipline, or termios.
- No signal handlers are installed: Ctrl-C (`SIGINT`,
  D72) kills the shell itself, as it would any
  default-disposition process, and a foreground child
  cannot be interrupted separately from the shell. There
  is no foreground process group to signal yet.
- Fixed `PATH=/bin` lookup and fixed environment; bare
  `cd` goes to `/`, not a home directory.
- External commands must be ELF images the loader accepts
  (static, or the bounded dynamic path); `#!` scripts are
  not interpreted (unchanged from D74).
- The host build of the binary is a trivial stub so the
  workspace tests stay green; the shell runs only as the
  bare-metal image.

## Verification

Host tests: kernel workspace 242/242, including 16 new
`aera-sh` library tests (splitting, comments, single/double
quotes and escapes, empty tokens, unterminated quotes,
token/line caps, built-in classification and validation,
exit-status bounds, path resolution in both forms and its
limits, wait-status decoding, the fixed environment).
Galvin 3/3, FerriFirm subcrates 51/51, bare-metal release
builds of both `aera-kernel` and `aera-sh` PASS
(nightly-2026-11-21, x86_64-unknown-none), D56 verifier
PASS at five crates. As an extra host check, the built
bare-metal `aera-sh` ELF was also executed directly on the
Linux build host (same syscall numbers) and ran `help`,
`pwd`, `cd`, an external `/bin/echo`, a not-found command
(status 127 path), bare `exit` after a failing command,
and both EOF forms correctly; that proves the binary's
syscall logic, not AERA guest behaviour. QEMU was not run
in this environment; the guest checklist below is owed,
as for D57–D74.

## QEMU guest checklist (owed)

- [ ] Install the built ELF as `/AERASH.ELF` on the FAT
  root and launch it with the console on fds 0/1/2: the
  `aera$ ` prompt appears, typed input echoes (D66), and
  `help`/`pwd` print correctly.
- [ ] `cd` into a subdirectory and back with bare `cd`;
  `pwd` tracks it; `cd` to a missing directory reports on
  fd 2 and the shell continues with status 1 (bare `exit`
  then exits 1).
- [ ] External command by bare name resolves through
  `/bin` (the `/bin/aera-sh` alias itself starts a nested
  shell; `exit` returns to the outer prompt), by absolute
  path, and by relative `./` path; argv with quoted
  multi-word arguments and a `#` comment arrives intact,
  and the child sees exactly `PATH=/bin`, `TERM=aera`.
- [ ] Unknown command prints the not-found message with
  errno, the prompt returns, and bare `exit` exits 127.
- [ ] A child killed by a signal is reported as killed by
  that signal and bare `exit` exits 128 + signal.
- [ ] Ctrl-D on an empty line exits the shell with 0;
  Ctrl-D after a partial line runs it, then exits.
- [ ] Unterminated quote, 33 tokens, and an over-long
  line each report an error and return to the prompt.

## Next increment (D76 candidate)

Install and launch the shell: place `/AERASH.ELF` on the
boot/FAT image and start it as the console session, then
prove the checklist above in QEMU. After that, pipes and
redirection in the shell (the kernel pipe slice, D67, is
already there), then job control once process groups
exist. Synchronous fault signals, `sigaltstack`, and a
growable stack remain the kernel-side follow-ons.
