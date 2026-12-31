![AERA OS](assets/banner.svg)

# AERA OS

**For systems builders who want to read, hack on, and help prove a
bare-metal x86-64 operating system written in Rust (`no_std`) — kernel,
firmware, and package format in one tree.**

> **Buy AERA OS D75 — US$19.99:** [Payhip instant download](https://payhip.com/b/293WE?utm_source=github&utm_medium=readme&utm_campaign=aera) · support amexsimoes@gmail.com · no refunds.

If you build operating systems, kernels, firmware, or low-level Rust, AERA
is for you: process/address-space isolation, scheduling, IPC, capabilities,
storage, graphics, input, SMP work, and an incremental Linux x86-64 ABI
personality alongside AERA's native capability-based ABI, with the test and
QEMU evidence kept in-tree so you can check every claim at its recorded
scope. The long-term direction is debranded Fedora userspace running
directly on the AERA kernel instead of Linux.

If you need a finished desktop to install and use today, AERA is **not for
you yet** — see the honest maturity note below. Come back when the
terminal/shell/userspace work lands, or stay and help build it.

> **Honest maturity (D75, 2026-12-31):** bootable research software, **not
> a finished desktop OS and not physical-PC certified**. The kernel boots
> via **Limine** (UEFI) in QEMU; **FerriFirm**, the companion Rust firmware,
> does not yet hand off to the kernel. D57–D75 (process file handles, FAT32
> growth, create/truncate, unlink, rename, mkdir/rmdir, directory
> rename, long-name creation, per-process cwd, console stdin, pipes, fork,
> wait4/zombie retention, syscall-frame parking, clone/vfork, signals,
> signal handler delivery, execve argv/envp stack packing, shell first
> slice) are host-tested with no QEMU run claimed for those increments.
> The `aera-sh` shell binary is built but not yet installed on a disk
> image or launched by any boot path. See
> `kernel/doc/PROJECT-STATUS-AND-INTEGRATION.md` for the verified state and
> known omissions.

## Proof, not promises

Tests are the receipt. Current recorded state:

| Check | Result | Scope |
|---|---|---|
| Kernel workspace host tests | **242/242** | D75 shell first-slice increment, 2026-12-31 |
| Galvin host tests | **3/3** | Package format / installer |
| FerriFirm host subcrates | **51/51** | Firmware SEC/PEI/DXE components |
| D56 consolidation verifier | **PASS** | Single-tree integrity |
| QEMU guest runtime | D55 accepted (98/98 at that scope) | **No QEMU run claimed for D57–D75** |

Reproduce the host side yourself — see [Build & verify](#build--verify)
below. A passing host test is not QEMU acceptance, and QEMU acceptance is
not physical-PC certification; this project records those separately.

## What is here

- **AERA kernel** — process/address-space isolation, scheduling, IPC,
  capabilities, storage, graphics, input, SMP work, and incremental Linux
  x86-64 ABI compatibility.
- **FerriFirm** — experimental Rust firmware with SEC/PEI/DXE phases, E820/HOB
  handoff data, a DXE page allocator, ROM generation, and QEMU verification.
- **Galvin (`.gvn`)** — deterministic signed package format, packager, and
  capability-aware installer/kernel-loader foundation.
- **QRE** — bounded, allocation-free quantum/retrocausal-engine research core.
- **Evidence** — milestone records and QEMU/host verification artifacts kept
  with the source so claims can be checked against their recorded scope.

## Layout

| Directory | What it is |
|---|---|
| `kernel/` | The authoritative D56 unified tree: one Cargo workspace (`kernel`, `abi`, `quantum`, `linux-abi`, `shell`), D53–D55 acceptance runners, docs, evidence, and the R7 Limine boot-media seed the D55 runner uses. Start with `kernel/README.md`. |
| `firmware/ferrifirm/` | FerriFirm: experimental bare-metal x86-64 firmware in Rust (SEC/PEI/DXE phases, E820/HOB handoff data, DXE page allocator, ROM generation, QEMU verification). Also published separately as `SimoesCTT/ferrifirm`. |
| `galvin/` | Galvin (`.gvn`): package manager / kernel-loader foundation (`galvin-format`, `galvin-packager`, `galvin-installer`). |
| `assets/` | Logos, splash and architecture artwork. |
| `docs/` | Project history, QRE documentation, papers, and project documentation. |

The quantum/retrocausal engine (QRE) lives inside the kernel workspace at
`kernel/quantum/` — that is the newest copy.

## Build & verify

Kernel (canonical path, from `kernel/`):

```bash
bash scripts/verify-d56-consolidation.sh
bash build-linux-l3-d55.sh   # formatting, workspace tests, bare-metal build, ISO, QEMU regressions
```

Host-side checks with a normal stable Rust toolchain:

```bash
cargo test --manifest-path kernel/Cargo.toml --workspace --locked
cargo test --manifest-path galvin/Cargo.toml --locked
RUSTUP_TOOLCHAIN=stable cargo test \
  --manifest-path firmware/ferrifirm/Cargo.toml \
  --workspace --exclude ferrifirm --locked
```

FerriFirm pins a nightly toolchain and the `x86_64-unknown-none` target
(`firmware/ferrifirm/rust-toolchain.toml`); see its README and `build_rom.sh`.

## Licence

AERA OS is **source-available, not open source**, under the
[AERA OS Source-Available Licence 1.0](LICENSE). Individuals may use, modify,
and redistribute it, including building and using it on Linux for their own
purposes. Linux distributions—including Fedora and Copr—may not package or
redistribute AERA OS or derivatives without Americo Simoes's prior written
permission. See [LICENSING.md](LICENSING.md) for the plain-language summary.

## Project status

The D56 tree is the first consolidated public source release. It is bootable
research software with substantial kernel services and recorded QEMU
milestones, not a finished Fedora replacement. D57 adds process-owned file
and directory handles on the persistent FAT32 root (`getdents64`,
directory-relative lookup, `dup2`/`dup3`, `fcntl`, `O_CLOEXEC`/`O_APPEND`),
host-tested with no QEMU run claimed yet; see
`kernel/doc/LINUX-L3-D57-PROCESS-FILE-HANDLES.md`. D58 adds FAT32 cluster
allocation/file growth, D59 the first directory-mutation slice
(`O_CREAT`/`O_EXCL`/`O_TRUNC`), D60 `unlinkat`, D61 `renameat2`
for regular files, D62 `mkdirat`/`rmdir`, D63 directory rename
(completing the rename family), D64 long-name creation (VFAT
LFN sequences with generated 8.3 aliases for create/mkdir/rename),
D65 per-process working directory (`chdir`/`fchdir`/`getcwd`,
relative paths resolving against the process cwd), D66
console stdin (canonical line discipline on fd 0 from the
keyboard queue, with echo, Ctrl-C/D/U/W editing, and
blocking/`O_NONBLOCK` reads), D67 pipes (`pipe2` with a
bounded in-kernel buffer, descriptor-integrated ends,
EOF/`EPIPE`, and `PIPE_BUF` atomicity), D68 fork
(deep-copied address space, shared descriptors/offsets/pipe
ends, `getppid`), D69 wait4/zombie retention (exit status
retained until the parent reaps, `WNOHANG`/`ECHILD`), D70
syscall-frame parking (blocking wait4/pipe/console park in the
scheduler and retry on the counterpart event), D71
clone/vfork (fork-equivalent clone with child stack/FS base/
tid pointers; vfork parent parked until the child execve's
or exits), D72 signals (dispositions, blocked/pending
masks, `kill`, stop/`SIGCONT`, `SIGCHLD`/`SIGPIPE`/Ctrl-C
`SIGINT` generation), D73 signal handler delivery
(handler dispositions with `SA_RESTORER`, Linux-layout
`rt_sigframe` on the syscall-return and dispatch paths,
validated `rt_sigreturn`, `EINTR`/`SA_RESTART`), and D74
execve argv/envp stack packing (bounded copy-out with
`EFAULT`/`E2BIG` leaving the old image intact, Linux
initial-stack layout with known-values-only auxv), and D75
the shell first slice (`aera-sh`: console prompt, built-in
`cd`/`pwd`/`exit`/`help`, external commands through
fork/execve/wait4 with fixed `PATH=/bin` lookup; built, not
yet installed on a disk image),
all host-tested (242/242 kernel workspace tests) with no QEMU run
claimed. The next implementation focus is installing and
launching the shell in QEMU. See
[`kernel/doc/CONSOLIDATED-ROADMAP.md`](kernel/doc/CONSOLIDATED-ROADMAP.md).

## More from SimoesCTT

- [UniC](https://github.com/SimoesCTT/UniC) — pure-Rust, std-only compiler
  with VM, C, JavaScript, Python, Rust, WebAssembly, and x86-64 back ends.
- [ferrilint](https://github.com/SimoesCTT/ferrilint) — pure-Rust RPM spec,
  CPIO, and ELF security auditor.
- [ferrifirm](https://github.com/SimoesCTT/ferrifirm) — standalone FerriFirm
  firmware repository.
