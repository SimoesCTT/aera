#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
fail() { echo "[D56] FAIL: $*" >&2; exit 1; }
need() { [[ -e "$1" ]] || fail "missing required path: $1"; }

need Cargo.toml
need Cargo.lock
need kernel/src/main.rs
need abi/src/lib.rs
need linux-abi/src/lib.rs
need shell/src/lib.rs
need shell/src/main.rs
need quantum/src/lib.rs
need AERA-README.md
need doc/CONSOLIDATED-ROADMAP.md
need doc/PROJECT-STATUS-AND-INTEGRATION.md
need D56-CONSOLIDATION-REPORT.md
need scripts/update-project-inventory.py
need build-linux-l3-d53.sh
need build-linux-l3-d54.sh
need build-linux-l3-d55.sh
need evidence/D55/serial\(20261129-072408\).log
need evidence/D55/debugcon\(20261129-072408\).log
need evidence/D55/workspace-tests\(20261129-072408\).log

workspace_count="$(grep -rl '^\[workspace\]' --include='Cargo.toml' --exclude-dir=target . | wc -l)"
[[ "$workspace_count" -eq 1 ]] || fail "expected exactly one Cargo workspace, found $workspace_count"
for crate in kernel abi quantum linux-abi shell; do
  need "$crate/Cargo.toml"
done
for crate in kernel abi quantum linux-abi shell; do
  grep -Fq "\"$crate\"" Cargo.toml || fail "workspace member missing: $crate"
done
member_count="$(grep -Ec '^    "(kernel|abi|quantum|linux-abi|shell)"[,]?$' Cargo.toml)"
[[ "$member_count" -eq 5 ]] || fail "expected exactly five declared workspace members, found $member_count"
for runner in build-linux-l3-d53.sh build-linux-l3-d54.sh build-linux-l3-d55.sh; do
  [[ -x "$runner" ]] || fail "runner is not executable: $runner"
done
[[ -x scripts/verify-d56-consolidation.sh ]] || fail "D56 verifier is not executable"
[[ -x scripts/update-project-inventory.py ]] || fail "inventory updater is not executable"
if find . -type d \( -name .git -o -name target \) -print -quit | grep -q .; then
  fail "nested .git or generated target/ directory is not allowed in the source package"
fi
if find . -type d -name __pycache__ -o -type f -name '*.pyc' | grep -q .; then
  fail "Python cache artifacts found"
fi
[[ "$(find kernel shell -path '*/src/main.rs' -type f | wc -l)" -eq 2 ]] || fail "expected kernel and shell main source trees"
echo "[D56] PASS: one AERA root, one Cargo workspace, five workspace crates, required evidence, executable runners, no nested checkout or generated caches."
