# D45 — PT_DYNAMIC and R_X86_64_RELATIVE

Date: 2026-11-28

Status: source candidate; Fedora 45 build and QEMU acceptance pending.

D45 extends the accepted D44 interpreter handoff with a real `PT_DYNAMIC`
parser and bounded `DT_RELA` relocation engine. The main ET_EXEC contains a
`PT_DYNAMIC` table. The VFS-backed ET_DYN interpreter contains `PT_DYNAMIC`,
`DT_RELA`, `DT_RELASZ`, `DT_RELAENT`, and a symbol-free
`R_X86_64_RELATIVE` record. At load bias `0x40000000`, the loader writes
`0x40001234` to the interpreter's writable relocation target at
`0x40003000` before starting the interpreter.

The interpreter reads and checks the relocated value, validates the Linux
auxiliary vector, then jumps to the main executable's `AT_ENTRY`. The main
image prints the D45 marker and exits. The host disk verifier checks the exact
main/interpreter ELF bytes, dynamic tags, Rela record and FAT32 cluster chain.

The loader rejects unsupported dynamic tags and relocation types. D45 does
not implement `DT_NEEDED`, symbol resolution, `GLOB_DAT`, `JUMP_SLOT`, PLT,
multiple shared objects, ET_DYN main executables, TLS relocations, ASLR, real
`ld-linux`, or glibc.

The assistant environment checked shell/Python syntax, assembler fixture
reproducibility, disk generation and host-side ELF/FAT32 verification. No Rust
compile, Cargo test or QEMU result is claimed; Fedora 45 acceptance is pending.
