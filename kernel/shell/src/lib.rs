//! Pure core of `aera-sh`, the AERA OS shell (D75, first slice).
//!
//! Everything in this crate is allocation-free `no_std` byte
//! processing so it can be host-tested exhaustively and linked
//! unchanged into the freestanding binary in `main.rs`, which
//! owns the raw Linux x86-64 syscalls. The semantics here are
//! deliberately a small, documented subset of a POSIX shell:
//! whitespace splitting, single/double quote grouping, backslash
//! escapes, `#` comments at the start of a token, four built-ins
//! (`cd`, `exit`, `pwd`, `help`), a fixed `PATH=/bin` lookup for
//! external commands, and `wait4` status decoding. There are no
//! pipes, redirections, job control, globbing, variables,
//! history, or termios handling in this slice; see
//! `doc/LINUX-L3-D75-SHELL.md`.

#![no_std]

/// Maximum command-line length in bytes, excluding the newline.
/// The caller owns the line buffer and rejects longer lines
/// before parsing; the D66 console itself buffers 512 bytes.
pub const MAX_LINE: usize = 512;

/// Maximum number of argv tokens on one line, command included.
/// Well under the D74 execve cap of 64 argv entries.
pub const MAX_ARGS: usize = 32;

/// Storage a caller should provide to [`parse`] for a
/// [`MAX_LINE`] line: every token byte plus one NUL terminator
/// per token.
pub const STORAGE_SIZE: usize = MAX_LINE + MAX_ARGS;

/// The fixed search path for external commands. There is no
/// `PATH` variable to change yet, so this is the whole of it.
pub const SEARCH_PATH: &[u8] = b"/bin";

/// The fixed environment handed to every external command,
/// NUL-terminated for `execve`. Only values the system
/// genuinely has: there is no home-directory or user model yet,
/// so no `HOME`/`USER` is invented.
pub const ENVIRONMENT: [&[u8]; 2] = [b"PATH=/bin\0", b"TERM=aera\0"];

/// Why a command line could not be parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// A single or double quote was never closed.
    UnterminatedQuote,
    /// More than [`MAX_ARGS`] tokens on the line.
    TooManyArgs,
    /// The line, or the storage offered for its tokens, exceeds
    /// the fixed bounds.
    LineTooLong,
}

/// A parsed command line: token offsets and lengths into the
/// storage buffer [`parse`] filled. Each token in storage is
/// NUL-terminated, ready to hand to `execve`/`chdir`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    argc: usize,
    args: [(usize, usize); MAX_ARGS],
}

impl Command {
    /// Number of tokens, command name included.
    pub fn argc(&self) -> usize {
        self.argc
    }

    /// Token `index` (without its NUL terminator), or `None`
    /// when out of range.
    pub fn arg<'a>(&self, storage: &'a [u8], index: usize) -> Option<&'a [u8]> {
        if index >= self.argc {
            return None;
        }
        let (offset, len) = self.args[index];
        storage.get(offset..offset + len)
    }

    /// Byte offset of token `index` in storage, for building
    /// NUL-terminated pointer vectors.
    pub fn arg_offset(&self, index: usize) -> Option<usize> {
        if index >= self.argc {
            return None;
        }
        Some(self.args[index].0)
    }
}

/// Parse one command line into tokens in `storage`.
///
/// Rules: spaces and tabs separate tokens. Single quotes group
/// literally (no escapes inside, not even for the quote itself).
/// Double quotes group, with backslash escaping the next byte.
/// Outside quotes, backslash escapes the next byte (a trailing
/// backslash is kept literally; there is no line continuation).
/// A `#` at the start of a token, outside quotes, comments out
/// the rest of the line; a `#` inside a token is literal.
/// Adjacent quoted and unquoted parts join into one token, and
/// an empty quoted string is a real empty token. An empty,
/// whitespace-only, or comment-only line is `Ok(None)`.
pub fn parse(line: &[u8], storage: &mut [u8]) -> Result<Option<Command>, ParseError> {
    if line.len() > MAX_LINE {
        return Err(ParseError::LineTooLong);
    }
    let mut command = Command {
        argc: 0,
        args: [(0, 0); MAX_ARGS],
    };
    let mut read = 0usize;
    let mut write = 0usize;

    loop {
        while read < line.len() && (line[read] == b' ' || line[read] == b'\t') {
            read += 1;
        }
        if read >= line.len() || line[read] == b'#' {
            break;
        }
        if command.argc == MAX_ARGS {
            return Err(ParseError::TooManyArgs);
        }

        let token_start = write;
        while read < line.len() {
            match line[read] {
                b' ' | b'\t' => break,
                b'\'' => {
                    read += 1;
                    loop {
                        if read >= line.len() {
                            return Err(ParseError::UnterminatedQuote);
                        }
                        if line[read] == b'\'' {
                            read += 1;
                            break;
                        }
                        push(storage, &mut write, line[read])?;
                        read += 1;
                    }
                }
                b'"' => {
                    read += 1;
                    loop {
                        if read >= line.len() {
                            return Err(ParseError::UnterminatedQuote);
                        }
                        match line[read] {
                            b'"' => {
                                read += 1;
                                break;
                            }
                            b'\\' => {
                                if read + 1 >= line.len() {
                                    return Err(ParseError::UnterminatedQuote);
                                }
                                push(storage, &mut write, line[read + 1])?;
                                read += 2;
                            }
                            byte => {
                                push(storage, &mut write, byte)?;
                                read += 1;
                            }
                        }
                    }
                }
                b'\\' => {
                    if read + 1 < line.len() {
                        push(storage, &mut write, line[read + 1])?;
                        read += 2;
                    } else {
                        push(storage, &mut write, b'\\')?;
                        read += 1;
                    }
                }
                byte => {
                    push(storage, &mut write, byte)?;
                    read += 1;
                }
            }
        }
        push(storage, &mut write, 0)?;
        command.args[command.argc] = (token_start, write - token_start - 1);
        command.argc += 1;
    }

    if command.argc == 0 {
        Ok(None)
    } else {
        Ok(Some(command))
    }
}

fn push(storage: &mut [u8], write: &mut usize, byte: u8) -> Result<(), ParseError> {
    if *write >= storage.len() {
        return Err(ParseError::LineTooLong);
    }
    storage[*write] = byte;
    *write += 1;
    Ok(())
}

/// What a validated built-in invocation asks the shell to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinAction<'a> {
    /// Change directory. Bare `cd` means `/`: there is no
    /// home-directory model yet to mean anything else.
    Cd(&'a [u8]),
    /// Leave the shell. `None` means "with the last command's
    /// status", as in a POSIX shell.
    Exit(Option<u8>),
    /// Print the working directory.
    Pwd,
    /// Print the built-in help text.
    Help,
}

/// Why a built-in invocation is not valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinError {
    /// Wrong number of arguments for this built-in.
    WrongArgCount,
    /// `exit` argument is not a decimal status in 0..=255.
    InvalidExitStatus,
}

/// Classify a token vector. `None` means the command is
/// external (or there is no command); `Some(Err(..))` means it
/// names a built-in but its arguments are invalid, which the
/// shell reports without running anything.
pub fn builtin_action<'a>(argv: &[&'a [u8]]) -> Option<Result<BuiltinAction<'a>, BuiltinError>> {
    let name = *argv.first()?;
    let rest = &argv[1..];
    match name {
        b"cd" => Some(match rest {
            [] => Ok(BuiltinAction::Cd(b"/")),
            [dir] => Ok(BuiltinAction::Cd(dir)),
            _ => Err(BuiltinError::WrongArgCount),
        }),
        b"exit" => Some(match rest {
            [] => Ok(BuiltinAction::Exit(None)),
            [status] => parse_exit_status(status).map(|code| BuiltinAction::Exit(Some(code))),
            _ => Err(BuiltinError::WrongArgCount),
        }),
        b"pwd" => Some(if rest.is_empty() {
            Ok(BuiltinAction::Pwd)
        } else {
            Err(BuiltinError::WrongArgCount)
        }),
        b"help" => Some(if rest.is_empty() {
            Ok(BuiltinAction::Help)
        } else {
            Err(BuiltinError::WrongArgCount)
        }),
        _ => None,
    }
}

/// Parse an `exit` status: decimal digits only, value 0..=255.
/// Signs, spaces, and empty strings are invalid, as is any
/// value above 255 however many digits it is written with.
pub fn parse_exit_status(text: &[u8]) -> Result<u8, BuiltinError> {
    if text.is_empty() {
        return Err(BuiltinError::InvalidExitStatus);
    }
    let mut value: u32 = 0;
    for &byte in text {
        if !byte.is_ascii_digit() {
            return Err(BuiltinError::InvalidExitStatus);
        }
        value = value * 10 + u32::from(byte - b'0');
        if value > 255 {
            return Err(BuiltinError::InvalidExitStatus);
        }
    }
    Ok(value as u8)
}

/// Why an external command path could not be resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolveError {
    /// The command name is empty.
    EmptyCommand,
    /// The resolved path plus its NUL terminator does not fit
    /// the output buffer.
    PathTooLong,
}

/// Resolve an external command name to the path handed to
/// `execve`, writing it NUL-terminated into `out` and returning
/// its length without the terminator. A name containing `/` is
/// used as-is (absolute or relative to the working directory);
/// any other name is looked up in the fixed [`SEARCH_PATH`]
/// only — there is no current-directory fallback.
pub fn resolve_path(command: &[u8], out: &mut [u8]) -> Result<usize, ResolveError> {
    if command.is_empty() {
        return Err(ResolveError::EmptyCommand);
    }
    let prefix: &[u8] = if command.contains(&b'/') {
        b""
    } else {
        b"/bin/"
    };
    let len = prefix.len() + command.len();
    if len + 1 > out.len() {
        return Err(ResolveError::PathTooLong);
    }
    out[..prefix.len()].copy_from_slice(prefix);
    out[prefix.len()..len].copy_from_slice(command);
    out[len] = 0;
    Ok(len)
}

/// How a waited-for child ended, decoded from a `wait4` status
/// word in the Linux layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitOutcome {
    /// The child exited with this status code.
    Exited(u8),
    /// The child was killed by this signal number.
    Signalled(u8),
    /// A status this shell does not act on (for example a
    /// stopped child, which it never asks `wait4` to report).
    Other(i32),
}

/// Decode a `wait4` status word: the low seven bits are zero
/// for a normal exit (code in bits 8..16) and hold the signal
/// number for a signal death; `0x7f` marks a stopped child.
pub fn decode_wait_status(status: i32) -> WaitOutcome {
    let low = status & 0x7f;
    if low == 0 {
        WaitOutcome::Exited(((status >> 8) & 0xff) as u8)
    } else if low == 0x7f {
        WaitOutcome::Other(status)
    } else {
        WaitOutcome::Signalled(low as u8)
    }
}

/// The status the shell records as `$?`-equivalent (there is no
/// variable expansion yet; this is what bare `exit` uses): the
/// exit code, or 128 + signal for a signal death, as in a
/// POSIX shell.
pub fn shell_status(outcome: WaitOutcome) -> u8 {
    match outcome {
        WaitOutcome::Exited(code) => code,
        WaitOutcome::Signalled(signal) => 128u8.wrapping_add(signal),
        WaitOutcome::Other(_) => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(line: &[u8]) -> Option<([u8; STORAGE_SIZE], Command)> {
        let mut storage = [0u8; STORAGE_SIZE];
        match parse(line, &mut storage) {
            Ok(Some(command)) => Some((storage, command)),
            Ok(None) => None,
            Err(error) => panic!("unexpected parse error: {error:?}"),
        }
    }

    fn argv<'a>(storage: &'a [u8], command: &Command, out: &mut [&'a [u8]; MAX_ARGS]) -> usize {
        for index in 0..command.argc() {
            out[index] = command.arg(storage, index).unwrap();
        }
        command.argc()
    }

    #[test]
    fn splits_on_spaces_and_tabs() {
        let (storage, command) = tokens(b"  ls\t -l   /EFI ").unwrap();
        assert_eq!(command.argc(), 3);
        assert_eq!(command.arg(&storage, 0), Some(&b"ls"[..]));
        assert_eq!(command.arg(&storage, 1), Some(&b"-l"[..]));
        assert_eq!(command.arg(&storage, 2), Some(&b"/EFI"[..]));
        assert_eq!(command.arg(&storage, 3), None);
        // Tokens are NUL-terminated in storage for execve/chdir.
        let offset = command.arg_offset(0).unwrap();
        assert_eq!(storage[offset + 2], 0);
    }

    #[test]
    fn empty_and_comment_only_lines_have_no_command() {
        assert_eq!(tokens(b""), None);
        assert_eq!(tokens(b"   \t  "), None);
        assert_eq!(tokens(b"# just a comment"), None);
        assert_eq!(tokens(b"   # indented comment"), None);
    }

    #[test]
    fn comment_starts_only_at_a_token_boundary() {
        let (storage, command) = tokens(b"echo a#b # rest ignored").unwrap();
        assert_eq!(command.argc(), 2);
        assert_eq!(command.arg(&storage, 1), Some(&b"a#b"[..]));
    }

    #[test]
    fn single_quotes_group_literally() {
        let (storage, command) = tokens(br#"echo 'a b\c"d' x"#).unwrap();
        assert_eq!(command.argc(), 3);
        assert_eq!(command.arg(&storage, 1), Some(&br#"a b\c"d"#[..]));
    }

    #[test]
    fn double_quotes_group_and_escape() {
        let (storage, command) = tokens(br#"echo "a b\"c\\d" 'e'"#).unwrap();
        assert_eq!(command.argc(), 3);
        assert_eq!(command.arg(&storage, 1), Some(&br#"a b"c\d"#[..]));
        assert_eq!(command.arg(&storage, 2), Some(&b"e"[..]));
    }

    #[test]
    fn escapes_outside_quotes_and_adjacent_parts_join() {
        let (storage, command) = tokens(br"echo a\ b pre' mid 'post").unwrap();
        assert_eq!(command.argc(), 3);
        assert_eq!(command.arg(&storage, 1), Some(&b"a b"[..]));
        assert_eq!(command.arg(&storage, 2), Some(&b"pre mid post"[..]));
        // A trailing backslash is kept literally.
        let (storage, command) = tokens(br"echo trail\").unwrap();
        assert_eq!(command.arg(&storage, 1), Some(&br"trail\"[..]));
    }

    #[test]
    fn empty_quoted_string_is_a_real_token() {
        let (storage, command) = tokens(b"echo '' \"\"").unwrap();
        assert_eq!(command.argc(), 3);
        assert_eq!(command.arg(&storage, 1), Some(&b""[..]));
        assert_eq!(command.arg(&storage, 2), Some(&b""[..]));
    }

    #[test]
    fn unterminated_quotes_are_errors() {
        let mut storage = [0u8; STORAGE_SIZE];
        assert_eq!(
            parse(b"echo 'open", &mut storage),
            Err(ParseError::UnterminatedQuote)
        );
        assert_eq!(
            parse(b"echo \"open", &mut storage),
            Err(ParseError::UnterminatedQuote)
        );
        assert_eq!(
            parse(br#"echo "trail\"#, &mut storage),
            Err(ParseError::UnterminatedQuote)
        );
    }

    #[test]
    fn too_many_args_and_line_too_long_are_errors() {
        let mut storage = [0u8; STORAGE_SIZE];
        let mut line = [b'a'; MAX_LINE];
        // 32 one-letter tokens fit exactly.
        let mut ok = [0u8; 63];
        for (index, byte) in ok.iter_mut().enumerate() {
            *byte = if index % 2 == 0 { b'a' } else { b' ' };
        }
        assert_eq!(parse(&ok, &mut storage).unwrap().unwrap().argc(), 32);
        // The 33rd token is refused.
        let mut many = [0u8; 65];
        for (index, byte) in many.iter_mut().enumerate() {
            *byte = if index % 2 == 0 { b'a' } else { b' ' };
        }
        assert_eq!(parse(&many, &mut storage), Err(ParseError::TooManyArgs));
        // A line over the cap is refused before parsing.
        line[0] = b'x';
        let long = [b'x'; MAX_LINE + 1];
        assert_eq!(parse(&long, &mut storage), Err(ParseError::LineTooLong));
        // Storage too small for the tokens is refused, not truncated.
        let mut tiny = [0u8; 4];
        assert_eq!(parse(b"echo hello", &mut tiny), Err(ParseError::LineTooLong));
    }

    #[test]
    fn builtin_classification_and_validation() {
        assert_eq!(builtin_action(&[]), None);
        assert_eq!(builtin_action(&[b"ls"]), None);
        assert_eq!(
            builtin_action(&[b"cd"]),
            Some(Ok(BuiltinAction::Cd(b"/")))
        );
        assert_eq!(
            builtin_action(&[b"cd", b"/EFI"]),
            Some(Ok(BuiltinAction::Cd(b"/EFI")))
        );
        assert_eq!(
            builtin_action(&[b"cd", b"/EFI", b"/BOOT"]),
            Some(Err(BuiltinError::WrongArgCount))
        );
        assert_eq!(builtin_action(&[b"pwd"]), Some(Ok(BuiltinAction::Pwd)));
        assert_eq!(
            builtin_action(&[b"pwd", b"x"]),
            Some(Err(BuiltinError::WrongArgCount))
        );
        assert_eq!(builtin_action(&[b"help"]), Some(Ok(BuiltinAction::Help)));
        assert_eq!(
            builtin_action(&[b"help", b"cd"]),
            Some(Err(BuiltinError::WrongArgCount))
        );
    }

    #[test]
    fn exit_status_parsing_bounds() {
        assert_eq!(
            builtin_action(&[b"exit"]),
            Some(Ok(BuiltinAction::Exit(None)))
        );
        assert_eq!(
            builtin_action(&[b"exit", b"0"]),
            Some(Ok(BuiltinAction::Exit(Some(0))))
        );
        assert_eq!(
            builtin_action(&[b"exit", b"255"]),
            Some(Ok(BuiltinAction::Exit(Some(255))))
        );
        assert_eq!(
            builtin_action(&[b"exit", b"007"]),
            Some(Ok(BuiltinAction::Exit(Some(7))))
        );
        for invalid in [&b"256"[..], b"-1", b"+1", b"1x", b"", b"99999999999999999999"] {
            assert_eq!(
                builtin_action(&[b"exit", invalid]),
                Some(Err(BuiltinError::InvalidExitStatus)),
                "input {invalid:?}"
            );
        }
        assert_eq!(
            builtin_action(&[b"exit", b"1", b"2"]),
            Some(Err(BuiltinError::WrongArgCount))
        );
    }

    #[test]
    fn path_resolution_both_forms() {
        let mut out = [0u8; 64];
        let len = resolve_path(b"ls", &mut out).unwrap();
        assert_eq!(&out[..len], b"/bin/ls");
        assert_eq!(out[len], 0);
        let len = resolve_path(b"/AERASH.ELF", &mut out).unwrap();
        assert_eq!(&out[..len], b"/AERASH.ELF");
        let len = resolve_path(b"./tool", &mut out).unwrap();
        assert_eq!(&out[..len], b"./tool");
        let len = resolve_path(b"sub/tool", &mut out).unwrap();
        assert_eq!(&out[..len], b"sub/tool");
    }

    #[test]
    fn path_resolution_rejects_empty_and_too_long() {
        let mut out = [0u8; 8];
        assert_eq!(resolve_path(b"", &mut out), Err(ResolveError::EmptyCommand));
        // "/bin/abc" plus NUL is 9 bytes: one too many for 8.
        assert_eq!(resolve_path(b"abc", &mut out), Err(ResolveError::PathTooLong));
        assert_eq!(resolve_path(b"ab", &mut out), Ok(7));
    }

    #[test]
    fn wait_status_decoding() {
        assert_eq!(decode_wait_status(0), WaitOutcome::Exited(0));
        assert_eq!(decode_wait_status(3 << 8), WaitOutcome::Exited(3));
        assert_eq!(decode_wait_status(255 << 8), WaitOutcome::Exited(255));
        assert_eq!(decode_wait_status(9), WaitOutcome::Signalled(9));
        assert_eq!(decode_wait_status(2), WaitOutcome::Signalled(2));
        // Stopped (0x7f low bits) is not an exit or a signal death.
        assert_eq!(
            decode_wait_status((19 << 8) | 0x7f),
            WaitOutcome::Other((19 << 8) | 0x7f)
        );
        assert_eq!(shell_status(WaitOutcome::Exited(3)), 3);
        assert_eq!(shell_status(WaitOutcome::Signalled(9)), 137);
        assert_eq!(shell_status(WaitOutcome::Signalled(2)), 130);
    }

    #[test]
    fn parsed_tokens_feed_builtin_classification() {
        let (storage, command) = tokens(b"cd '/EFI BOOT'").unwrap();
        let mut out: [&[u8]; MAX_ARGS] = [&[]; MAX_ARGS];
        let argc = argv(&storage, &command, &mut out);
        assert_eq!(
            builtin_action(&out[..argc]),
            Some(Ok(BuiltinAction::Cd(b"/EFI BOOT")))
        );
    }

    #[test]
    fn fixed_environment_is_exactly_path_and_term() {
        assert_eq!(ENVIRONMENT, [&b"PATH=/bin\0"[..], &b"TERM=aera\0"[..]]);
        assert_eq!(SEARCH_PATH, b"/bin");
    }
}
