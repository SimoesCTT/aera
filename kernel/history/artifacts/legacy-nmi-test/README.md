# Archived NMI test artifact (historical)

`aera-nmi-test.iso` and its matching OVMF variable template and serial/debugcon
logs are retained here for provenance. They are not a second source tree and
are not the active build input. The single active baseline ISO for the current
D55 runner is `../../aera-nmi-r7.iso`; the D55 runner rebuilds its output ISO
from that baseline.

The original `nmi-qemu-trace.log` from the source upload was a 1.26 GB raw
trace. It is intentionally not duplicated in this archive; the smaller serial
and debugcon evidence is retained. Host build caches (`target/`) are also not
included because they are machine-specific and reproducible.
