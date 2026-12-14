%global debug_package %{nil}
%global _enable_debug_packages 0
%global _debugsource_packages 0

Name:           ferrifirm-rom
Version:        0.1.0
Release:        1%{?dist}
Summary:        Experimental bare-metal x86_64 Rust firmware ROM

License:        LicenseRef-AERA-Source-Available-1.0
URL:            https://github.com/SimoesCTT/ferrifirm
Source0:        https://github.com/SimoesCTT/ferrifirm/archive/refs/tags/v%{version}.tar.gz

BuildRequires:  rustup
BuildRequires:  binutils
BuildRequires:  coreutils
BuildRequires:  gcc

%global rust_toolchain nightly-2026-11-21

%description
FerriFirm is experimental bare-metal x86_64 firmware written in Rust.

It implements SEC, PEI and DXE initialization stages and includes
a tested DXE page allocator.

This package provides a 1 MiB firmware ROM image for development
and QEMU testing. It does not flash or replace motherboard firmware.

%prep
%autosetup -n ferrifirm-%{version}

%build
export RUSTUP_HOME="%{_builddir}/rustup"
export CARGO_HOME="%{_builddir}/cargo-home"
export PATH="$CARGO_HOME/bin:$PATH"
# Prevent Fedora host RPM flags from contaminating the bare-metal build.
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CFLAGS CXXFLAGS FFLAGS FCFLAGS LDFLAGS

rustup-init -y --no-modify-path --default-toolchain none --profile minimal

rustup toolchain install %{rust_toolchain} \
    --profile minimal \
    --target x86_64-unknown-none

cargo build --release --locked --target x86_64-unknown-none

objcopy \
    -O binary \
    --gap-fill=0xFF \
    --pad-to=0x100000000 \
    target/x86_64-unknown-none/release/ferrifirm \
    ferrifirm.bin

test "$(stat -c%s ferrifirm.bin)" -eq 1048576

%check
export RUSTUP_HOME="%{_builddir}/rustup"
export CARGO_HOME="%{_builddir}/cargo-home"
export PATH="$CARGO_HOME/bin:$PATH"
# Prevent Fedora host RPM flags from contaminating the bare-metal build.
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CFLAGS CXXFLAGS FFLAGS FCFLAGS LDFLAGS

cargo test --locked \
    -p ferrifirm-allocator \
    --target x86_64-unknown-linux-gnu

%install
install -Dpm0644 ferrifirm.bin \
    %{buildroot}%{_datadir}/ferrifirm/ferrifirm.bin

%files
%license LICENSE
%doc README.md
%{_datadir}/ferrifirm/ferrifirm.bin
