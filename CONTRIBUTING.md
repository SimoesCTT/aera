# Contributing to AERA OS

Thanks for looking at AERA OS. This is an experimental bare-metal operating
system, so precise evidence matters more than broad claims.

## Before opening an issue

- Identify the component: kernel, native ABI, Linux ABI, FerriFirm, Galvin,
  QRE, documentation, or assets.
- Include the commit, host operating system, Rust toolchain, QEMU version,
  command run, and relevant serial/debugcon output.
- Separate host-test results, bare-metal build results, QEMU acceptance, and
  physical-PC results. Passing one does not prove the others.
- Do not include private keys, credentials, personal disk images, or other
  secrets in issues, logs, or pull requests.

## Development checks

From the repository root:

```bash
cargo test --manifest-path kernel/Cargo.toml --workspace --locked
cargo test --manifest-path galvin/Cargo.toml --locked
bash kernel/scripts/verify-d56-consolidation.sh
```

FerriFirm host subcrates can be checked with:

```bash
RUSTUP_TOOLCHAIN=stable cargo test \
  --manifest-path firmware/ferrifirm/Cargo.toml \
  --workspace --exclude ferrifirm --locked
```

The comprehensive kernel acceptance path is documented in
`kernel/doc/PROJECT-STATUS-AND-INTEGRATION.md` and currently uses the D55
runner from inside `kernel/`.

## Pull requests

- Keep changes scoped to one component or milestone where practical.
- Preserve native ABI syscall numbers and capability semantics unless the
  change explicitly versions them.
- Add or update tests and milestone documentation for behaviour changes.
- State exactly what was verified and what remains unverified.
- Do not add generated `target/` output, personal disk images, or nested
  historical snapshot archives.

## Licence

Contributions are accepted for distribution under the
[AERA OS Source-Available Licence 1.0](LICENSE), unless a file clearly states
a different licence for third-party material.
