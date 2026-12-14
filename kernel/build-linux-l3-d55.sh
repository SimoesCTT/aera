#!/usr/bin/env bash
set -Eeuo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"

if [[ -n "${AERA_D55_BASE_ISO:-}" ]]; then
  BASE_ISO="$AERA_D55_BASE_ISO"
elif [[ -s "$ROOT/aera-linux-l3-d-d46.iso" ]]; then
  # Prefer the immediately preceding accepted milestone ISO when it is present.
  BASE_ISO="$ROOT/aera-linux-l3-d-d46.iso"
else
  # The source archive does not bundle a D46 output ISO; use the known-good
  # Limine/UEFI boot-media seed and replace its kernel with this fresh build.
  BASE_ISO="$ROOT/aera-nmi-r7.iso"
fi
OUTPUT_ISO="$ROOT/aera-linux-l3-d-d55.iso"
KERNEL="$ROOT/target/x86_64-unknown-none/release/aera-kernel"
LOG_DIR="$ROOT/linux-l3-d-d55-logs"
DATA_DISK_WAS_EXPLICIT="${AERA_D55_DATA_DISK+x}"
AERA_D55_DATA_DISK="${AERA_D55_DATA_DISK:-$ROOT/aera-linux-l3-d-d55-data.img}"

for tool in cargo rustup xorriso qemu-system-x86_64 as ld objcopy cmp python3; do
  command -v "$tool" >/dev/null 2>&1 || {
    echo "ERROR: required tool '$tool' is missing." >&2
    exit 2
  }
done

[[ -f "$BASE_ISO" ]] || { echo "ERROR: baseline ISO missing: $BASE_ISO" >&2; exit 2; }
if [[ "$DATA_DISK_WAS_EXPLICIT" == "x" ]]; then
  [[ -s "$AERA_D55_DATA_DISK" ]] || {
    echo "ERROR: explicitly selected AERA_D55_DATA_DISK does not exist or is empty: $AERA_D55_DATA_DISK" >&2
    exit 2
  }
  echo '[0/5] Validating the explicitly selected D55 persistent disk and inherited executable fixtures'
  python3 "$ROOT/doc/verify-linux-l3-d55-disk.py" "$AERA_D55_DATA_DISK"
else
  # The source package may contain a disk from an earlier FIX revision. Always
  # regenerate the default milestone disk so the L2-B child bytes on disk match
  # the checked-in fixture. Generate beside the destination, verify it, then
  # atomically replace the stale image. Never overwrite an explicitly supplied
  # user disk.
  echo '[0/5] Rebuilding the D55 GPT/FAT32 disk with inherited D52 versioned ELF fixtures'
  DISK_PARENT="$(dirname -- "$AERA_D55_DATA_DISK")"
  mkdir -p "$DISK_PARENT"
  DISK_STAGE="$(mktemp -d "$DISK_PARENT/.d51-disk.XXXXXX")"
  trap 'rm -rf "$DISK_STAGE"' EXIT
  python3 "$ROOT/doc/mk-linux-l3-d55-disk.py" "$DISK_STAGE/aera-d53-data.img"
  python3 "$ROOT/doc/verify-linux-l3-d55-disk.py" "$DISK_STAGE/aera-d53-data.img"
  mv -f "$DISK_STAGE/aera-d53-data.img" "$AERA_D55_DATA_DISK"
  rmdir "$DISK_STAGE"
  trap - EXIT
fi

if ! rustup target list --installed | grep -qx 'x86_64-unknown-none'; then
  rustup target add x86_64-unknown-none
fi
if ! rustup component list --installed | grep -q '^rustfmt-'; then
  rustup component add rustfmt
fi

echo '[1/5] Verifying inherited D45-D52 ELF fixtures and D55 Ring-3 finalizer fault containment'
FIXTURE_TMP="$(mktemp -d)"
trap 'rm -rf "$FIXTURE_TMP"' EXIT
as --64 -o "$FIXTURE_TMP/linux-l3-c-smoke.o" "$ROOT/doc/linux-l3-c-smoke.S"
ld -nostdlib -Ttext=0x1000 -e _start -o "$FIXTURE_TMP/linux-l3-c-smoke.elf" "$FIXTURE_TMP/linux-l3-c-smoke.o"
objcopy -O binary -j .text "$FIXTURE_TMP/linux-l3-c-smoke.elf" "$FIXTURE_TMP/linux-l3-c-smoke.bin"
cmp "$FIXTURE_TMP/linux-l3-c-smoke.bin" "$ROOT/doc/linux-l3-c-smoke.bin"
as --64 -o "$FIXTURE_TMP/linux-l2-b-child.o" "$ROOT/doc/linux-l2-b-child.S"
ld -nostdlib -Ttext=0x1000 -e _start -o "$FIXTURE_TMP/linux-l2-b-child.elf" "$FIXTURE_TMP/linux-l2-b-child.o"
objcopy -O binary -j .text "$FIXTURE_TMP/linux-l2-b-child.elf" "$FIXTURE_TMP/linux-l2-b-child.bin"
cmp "$FIXTURE_TMP/linux-l2-b-child.bin" "$ROOT/doc/linux-l2-b-child.bin"
as --64 -o "$FIXTURE_TMP/linux-l3-d45-main.o" "$ROOT/doc/linux-l3-d45-main.S"
ld -nostdlib -Ttext=0x1000 -e _start -o "$FIXTURE_TMP/linux-l3-d45-main.elf" "$FIXTURE_TMP/linux-l3-d45-main.o"
objcopy -O binary -j .text "$FIXTURE_TMP/linux-l3-d45-main.elf" "$FIXTURE_TMP/linux-l3-d45-main.bin"
cmp "$FIXTURE_TMP/linux-l3-d45-main.bin" "$ROOT/doc/linux-l3-d45-main.bin"
as --64 -o "$FIXTURE_TMP/linux-l3-d45-interpreter.o" "$ROOT/doc/linux-l3-d45-interpreter.S"
ld -nostdlib -Ttext=0x1000 -e _start -o "$FIXTURE_TMP/linux-l3-d45-interpreter.elf" "$FIXTURE_TMP/linux-l3-d45-interpreter.o"
objcopy -O binary -j .text "$FIXTURE_TMP/linux-l3-d45-interpreter.elf" "$FIXTURE_TMP/linux-l3-d45-interpreter.bin"
cmp "$FIXTURE_TMP/linux-l3-d45-interpreter.bin" "$ROOT/doc/linux-l3-d45-interpreter.bin"
as --64 -o "$FIXTURE_TMP/linux-l3-d55-interpreter.o" "$ROOT/doc/linux-l3-d55-interpreter.S"
ld -nostdlib -Ttext=0x1000 -e _start -o "$FIXTURE_TMP/linux-l3-d55-interpreter.elf" "$FIXTURE_TMP/linux-l3-d55-interpreter.o"
objcopy -O binary -j .text "$FIXTURE_TMP/linux-l3-d55-interpreter.elf" "$FIXTURE_TMP/linux-l3-d55-interpreter.bin"
cmp "$FIXTURE_TMP/linux-l3-d55-interpreter.bin" "$ROOT/doc/linux-l3-d55-interpreter.bin"
as --64 -o "$FIXTURE_TMP/linux-l3-d53-fini-main.o" "$ROOT/doc/linux-l3-d53-fini-main.S"
ld -nostdlib -Ttext=0x401000 -e _start -o "$FIXTURE_TMP/linux-l3-d53-fini-main.elf" "$FIXTURE_TMP/linux-l3-d53-fini-main.o"
objcopy -O binary -j .text "$FIXTURE_TMP/linux-l3-d53-fini-main.elf" "$FIXTURE_TMP/linux-l3-d53-fini-main.bin"
cmp "$FIXTURE_TMP/linux-l3-d53-fini-main.bin" "$ROOT/doc/linux-l3-d53-fini-main.bin"
as --64 -o "$FIXTURE_TMP/linux-l3-d50-main.o" "$ROOT/doc/linux-l3-d50-main.S"
ld -nostdlib -Ttext=0x401000 -e _start -o "$FIXTURE_TMP/linux-l3-d50-main.elf" "$FIXTURE_TMP/linux-l3-d50-main.o"
objcopy -O binary -j .text "$FIXTURE_TMP/linux-l3-d50-main.elf" "$FIXTURE_TMP/linux-l3-d50-main.bin"
cmp "$FIXTURE_TMP/linux-l3-d50-main.bin" "$ROOT/doc/linux-l3-d50-main.bin"
as --64 -o "$FIXTURE_TMP/linux-l3-d47-dependency1.o" "$ROOT/doc/linux-l3-d47-dependency1.S"
ld -nostdlib -Ttext=0x1000 -e aera_dep_probe -o "$FIXTURE_TMP/linux-l3-d47-dependency1.elf" "$FIXTURE_TMP/linux-l3-d47-dependency1.o"
objcopy -O binary -j .text "$FIXTURE_TMP/linux-l3-d47-dependency1.elf" "$FIXTURE_TMP/linux-l3-d47-dependency1.bin"
cmp "$FIXTURE_TMP/linux-l3-d47-dependency1.bin" "$ROOT/doc/linux-l3-d47-dependency1.bin"
as --64 -o "$FIXTURE_TMP/linux-l3-d50-dependency2.o" "$ROOT/doc/linux-l3-d50-dependency2.S"
ld -nostdlib -Ttext=0x1000 -e aera_dep_probe2 -o "$FIXTURE_TMP/linux-l3-d50-dependency2.elf" "$FIXTURE_TMP/linux-l3-d50-dependency2.o"
objcopy -O binary -j .text "$FIXTURE_TMP/linux-l3-d50-dependency2.elf" "$FIXTURE_TMP/linux-l3-d50-dependency2.bin"
cmp "$FIXTURE_TMP/linux-l3-d50-dependency2.bin" "$ROOT/doc/linux-l3-d50-dependency2.bin"

# D52 versioned ELF fixtures carry dependency direct-init/init-array and
# direct-fini/fini-array callbacks. D53FINI is execve'd by the existing L2-B
# process so the Ring-3 interpreter proves both constructor and finalizer order
# without increasing the eight-PCB workload.
as --64 -o "$FIXTURE_TMP/linux-l3-d52-main.o" "$ROOT/doc/linux-l3-d52-main.S"
ld -nostdlib -Ttext=0x401000 -e _start -o "$FIXTURE_TMP/linux-l3-d52-main.elf" "$FIXTURE_TMP/linux-l3-d52-main.o"
objcopy -O binary -j .text "$FIXTURE_TMP/linux-l3-d52-main.elf" "$FIXTURE_TMP/linux-l3-d52-main.bin"
cmp "$FIXTURE_TMP/linux-l3-d52-main.bin" "$ROOT/doc/linux-l3-d52-main.bin"
as --64 -o "$FIXTURE_TMP/linux-l3-d52-bad-main.o" "$ROOT/doc/linux-l3-d52-bad-main.S"
ld -nostdlib -Ttext=0x401000 -e _start -o "$FIXTURE_TMP/linux-l3-d52-bad-main.elf" "$FIXTURE_TMP/linux-l3-d52-bad-main.o"
objcopy -O binary -j .text "$FIXTURE_TMP/linux-l3-d52-bad-main.elf" "$FIXTURE_TMP/linux-l3-d52-bad-main.bin"
cmp "$FIXTURE_TMP/linux-l3-d52-bad-main.bin" "$ROOT/doc/linux-l3-d52-bad-main.bin"
as --64 -o "$FIXTURE_TMP/linux-l3-d52-dependency.o" "$ROOT/doc/linux-l3-d52-dependency.S"
ld -nostdlib -Ttext=0x1000 -e aera_version_probe_ver1 -o "$FIXTURE_TMP/linux-l3-d52-dependency.elf" "$FIXTURE_TMP/linux-l3-d52-dependency.o"
objcopy -O binary -j .text "$FIXTURE_TMP/linux-l3-d52-dependency.elf" "$FIXTURE_TMP/linux-l3-d52-dependency.bin"
cmp "$FIXTURE_TMP/linux-l3-d52-dependency.bin" "$ROOT/doc/linux-l3-d52-dependency.bin"
as --64 -o "$FIXTURE_TMP/linux-l2-b-child.o" "$ROOT/doc/linux-l2-b-child.S"
ld -nostdlib -Ttext=0x1000 -e _start -o "$FIXTURE_TMP/linux-l2-b-child.elf" "$FIXTURE_TMP/linux-l2-b-child.o"
objcopy -O binary -j .text "$FIXTURE_TMP/linux-l2-b-child.elf" "$FIXTURE_TMP/linux-l2-b-child.bin"
cmp "$FIXTURE_TMP/linux-l2-b-child.bin" "$ROOT/doc/linux-l2-b-child.bin"

echo '[2/5] Formatting and workspace tests'
cargo fmt --all
cargo fmt --all -- --check
TEST_LOG="$LOG_DIR/workspace-tests.log"
mkdir -p "$LOG_DIR"
cargo test --workspace 2>&1 | tee "$TEST_LOG"
TEST_COUNT="$(awk '/^test result: ok\./ { total += $4 } END { print total + 0 }' "$TEST_LOG")"
[[ "$TEST_COUNT" -eq 98 ]] || {
  echo "ERROR: expected 98 workspace tests, observed $TEST_COUNT" >&2
  exit 4
}
for test_name in \
  'elf::d52_symbol_version_tests::versym_index_is_bounded_and_hidden_bit_is_ignored_for_index' \
  'elf::d52_symbol_version_tests::version_names_are_bounded_nul_terminated_utf8_strings' \
  'elf::d52_symbol_version_tests::retains_exact_verneed_index_hash_and_name_mapping' \
  'elf::d52_symbol_version_tests::retains_exact_verdef_index_hash_and_name_mapping' \
  'elf::d52_symbol_version_tests::rejects_verneed_auxiliary_offset_into_its_header' \
  'elf::d52_symbol_version_tests::version_records_have_a_fixed_upper_bound' \
  'elf::d52_symbol_version_tests::rejects_incomplete_verneed_pair' \
  'elf::d52_symbol_version_tests::exact_version_resolution_matches_name_and_hash_not_symbol_name_alone' \
  'elf::d52_symbol_version_tests::unversioned_import_uses_default_but_not_hidden_nondefault_definition' \
  'elf::d52_symbol_version_tests::first_default_definition_in_dependency_scope_wins_interposition' \
  'elf::d52_symbol_version_tests::unversioned_definition_remains_eligible_for_unversioned_import' \
  'elf::d53_elf_lifecycle_tests::runtime_lifecycle_record_applies_load_bias_to_every_address' \
  'elf::d53_elf_lifecycle_tests::runtime_lifecycle_manifest_is_bounded_and_rejects_duplicate_bias' \
  'elf::d53_elf_lifecycle_tests::runtime_lifecycle_record_rejects_load_bias_overflow' \
  'elf::d53_elf_lifecycle_tests::runtime_manifest_preserves_dependency_postorder_and_main_last' \
  'elf::d53_elf_lifecycle_tests::runtime_lifecycle_target_must_remain_inside_biased_executable_segment' \
  'elf::d53_elf_lifecycle_tests::validates_init_fini_and_both_arrays' \
  'elf::d53_elf_lifecycle_tests::rejects_lifecycle_function_outside_executable_segment' \
  'elf::d53_elf_lifecycle_tests::rejects_array_function_outside_executable_segment' \
  'elf::d53_elf_lifecycle_tests::rejects_unpaired_array_tags_and_unaligned_sizes' \
  'elf::d53_elf_lifecycle_tests::rejects_unaligned_lifecycle_array_address' \
  'elf::d53_elf_lifecycle_tests::rejects_duplicate_lifecycle_tags_and_unterminated_table' \
  'process::d53_lifecycle_exit_tests::lifecycle_exit_claim_is_exactly_once' \
  'process::d53_lifecycle_exit_tests::lifecycle_exit_guard_resets_for_replaced_image' \
  'process::d53_lifecycle_exit_tests::lifecycle_exit_rejects_incomplete_handoff_pair' \
  'process::d53_lifecycle_exit_tests::finalizer_code_and_stack_are_protected_from_mapping_changes' \
  'process::d53_lifecycle_exit_tests::finalizer_protection_rejects_unknown_interpreter_layout' \
  'process::d53_lifecycle_exit_tests::finalizer_fault_containment_is_armed_only_after_exit_claim' \
  'usermode::d51_input_lifecycle_tests::initial_broker_exits_after_one_empty_or_successful_input_poll' \
  'usermode::d51_input_lifecycle_tests::replacement_broker_checks_shutdown_before_polling_input' \
  'usermode::d51_input_lifecycle_tests::replacement_broker_empty_poll_backs_off_and_shutdown_reaches_exit' \
  'usermode::d51_input_lifecycle_tests::input_clients_check_supervisor_shutdown_before_waiting_for_ipc'; do
  grep -Fq "test $test_name ... ok" "$TEST_LOG" || {
    echo "ERROR: required regression test did not pass: $test_name" >&2
    exit 4
  }
done

echo '[3/5] Building AERA kernel for bare-metal x86_64'
cargo build --release -p aera-kernel --target x86_64-unknown-none
[[ -s "$KERNEL" ]] || { echo "ERROR: kernel artifact missing: $KERNEL" >&2; exit 3; }

echo '[4/5] Rebuilding a fresh D55 UEFI ISO with the newly compiled kernel'
rm -f "$OUTPUT_ISO"
xorriso -indev "$BASE_ISO" -outdev "$OUTPUT_ISO" \
  -map "$KERNEL" /boot/aera-kernel \
  -boot_image any replay -commit -end
[[ -s "$OUTPUT_ISO" ]] || { echo 'ERROR: xorriso did not create the output ISO' >&2; exit 4; }

OVMF_CODE=""
for candidate in \
  /usr/share/edk2/ovmf/OVMF_CODE.fd \
  /usr/share/edk2/ovmf/OVMF_CODE.secboot.fd \
  /usr/share/OVMF/OVMF_CODE.fd; do
  if [[ -f "$candidate" ]]; then OVMF_CODE="$candidate"; break; fi
done
[[ -n "$OVMF_CODE" ]] || { echo 'ERROR: OVMF_CODE.fd not found; install edk2-ovmf.' >&2; exit 2; }

mkdir -p "$LOG_DIR"
VARS="$ROOT/OVMF_VARS_LINUX_L3_D_D55.fd"
cp "$ROOT/OVMF_VARS_R7.fd" "$VARS"
SERIAL="$LOG_DIR/serial.log"
DEBUG="$LOG_DIR/debugcon.log"
rm -f "$SERIAL" "$DEBUG"

echo '[5/5] Booting D53 in four-vCPU QEMU; checking Ring-3 constructor/finalizer dispatch and inherited runtime regressions'
MONITOR_SOCKET="/tmp/aera-d53-monitor-$$.sock"
rm -f "$MONITOR_SOCKET"
qemu-system-x86_64 \
  -machine q35 -cpu max -smp 4 -m 4G \
  -device virtio-gpu-pci \
  -drive "if=pflash,format=raw,readonly=on,file=$OVMF_CODE" \
  -drive "if=pflash,format=raw,file=$VARS" \
  -drive "if=ide,format=raw,file=$AERA_D55_DATA_DISK" \
  -cdrom "$OUTPUT_ISO" -boot d \
  -serial "file:$SERIAL" \
  -debugcon "file:$DEBUG" \
  -monitor "unix:$MONITOR_SOCKET,server=on,wait=off" \
  -global isa-debugcon.iobase=0xe9 -no-reboot &
QEMU_PID=$!
cleanup_qemu() {
  if [[ -n "${QEMU_PID:-}" ]] && kill -0 "$QEMU_PID" 2>/dev/null; then
    kill -INT "$QEMU_PID" 2>/dev/null || true
    wait "$QEMU_PID" 2>/dev/null || true
  fi
  rm -f "${MONITOR_SOCKET:-}"
}
trap cleanup_qemu EXIT

IDLE_DEADLINE=$((SECONDS + 120))
QEMU_STOPPED=0
while (( SECONDS < IDLE_DEADLINE )); do
  if ! kill -0 "$QEMU_PID" 2>/dev/null; then
    set +e
    wait "$QEMU_PID"
    QEMU_STATUS=$?
    set -e
    QEMU_PID=""
    echo "ERROR: QEMU exited before D53 inherited idle acceptance (status $QEMU_STATUS)." >&2
    tail -80 "$SERIAL" >&2 || true
    exit 5
  fi
  if [[ "${KEY_INJECTED:-0}" -eq 0 ]] && grep -Fq '[PS2-KBD] PASS: 8042 configured' "$SERIAL"; then
    echo '[QEMU] Injecting a deterministic PS/2 keyboard make/break event (key A).'
    python3 - "$MONITOR_SOCKET" <<'PYMON'
import socket, sys, time
path = sys.argv[1]
last = None
for _ in range(50):
    client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    client.settimeout(1.0)
    try:
        client.connect(path)
        client.recv(4096)
        client.sendall(b"sendkey a\n")
        time.sleep(0.35)
        client.close()
        last = None
        break
    except OSError as exc:
        last = exc
        client.close()
        time.sleep(0.1)
if last is not None:
    raise SystemExit(f"could not inject PS/2 keyboard event: {last}")
PYMON
    KEY_INJECTED=1
  fi
  if grep -Fq '[SCHED-D51] PASS: process table empty, no current or Ready process, input services drained; BSP may enter permanent idle.' "$SERIAL" \
    && grep -Fq '[SCHED-D51] PASS: final BSP idle context received a hardware IRQ and resumed safely.' "$SERIAL"; then
    echo '[QEMU] D51 workload drained and BSP completed an idle IRQ wakeup; requesting clean monitor shutdown.'
    python3 - "$MONITOR_SOCKET" <<'PYMON'
import socket, sys, time
path = sys.argv[1]
last = None
for _ in range(50):
    client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    client.settimeout(1.0)
    try:
        client.connect(path)
        client.sendall(b"quit\n")
        client.close()
        last = None
        break
    except OSError as exc:
        last = exc
        client.close()
        time.sleep(0.1)
if last is not None:
    raise SystemExit(f"could not request QEMU monitor shutdown: {last}")
PYMON
    for _ in {1..10}; do
      if ! kill -0 "$QEMU_PID" 2>/dev/null; then break; fi
      sleep 1
    done
    if kill -0 "$QEMU_PID" 2>/dev/null; then
      echo 'ERROR: QEMU did not stop after the monitor quit command.' >&2
      kill -TERM "$QEMU_PID" 2>/dev/null || true
    fi
    set +e
    wait "$QEMU_PID"
    QEMU_STATUS=$?
    set -e
    QEMU_PID=""
    QEMU_STOPPED=1
    break
  fi
  sleep 1
done
if [[ "$QEMU_STOPPED" -ne 1 ]]; then
  echo 'ERROR: D53 did not reach inherited workload drain + permanent-idle IRQ acceptance within 120 seconds.' >&2
  kill -INT "$QEMU_PID" 2>/dev/null || true
  set +e
  wait "$QEMU_PID"
  set -e
  QEMU_PID=""
  tail -100 "$SERIAL" >&2 || true
  exit 5
fi
if [[ "$QEMU_STATUS" -ne 0 ]]; then
  echo "ERROR: QEMU monitor shutdown returned status $QEMU_STATUS." >&2
  exit "$QEMU_STATUS"
fi

fail_on_marker() {
  local marker="$1"
  local description="$2"
  if grep -Fq "$marker" "$SERIAL"; then
    echo "FAIL: $description" >&2
    grep -F "$marker" "$SERIAL" >&2
    exit 6
  fi
}

# Report the earliest kernel invariant failure before checking disk contents.
# An unchanged disk after an early guest abort is a consequence, not a storage
# regression diagnosis.
fail_on_marker '[PCB-TRACE] CORRUPT' 'Process-table integrity audit failed.'
fail_on_marker '[PCB-TRACE] STACK-OVERLAP' 'A process stack overlaps its PCB storage.'
fail_on_marker '[PCB-TRACE] STACK-ALIAS' 'Two live processes share kernel-stack storage.'
fail_on_marker '[SYSCALL-STACK] FATAL' 'Linux syscall entered on a foreign kernel stack.'
fail_on_marker '[SYSCALL] FAIL:' 'Aggregate syscall regression counters did not satisfy the acceptance contract.'
fail_on_marker '[LINUX-ABI] FAIL: execve could not load /D52MAIN.ELF:' 'D52 main image was rejected by the loader; exact reason is printed in serial output.'
fail_on_marker '[PROCESS] FATAL:' 'Process lifecycle failed.'
fail_on_marker '[SCHED] FATAL:' 'Scheduler reported a fatal invariant failure.'
fail_on_marker '[SCHED-D51] FAIL:' 'D51 workload drain or process-table quiescence failed.'
fail_on_marker '[INPUT-LIFECYCLE] D51 FAIL:' 'D51 input broker exited before all clients retired.'
fail_on_marker '[INPUT-LIFECYCLE] FATAL:' 'Input service lifecycle encountered a fatal teardown invariant.'
fail_on_marker 'AERA Linux ABI D52 FAIL:' 'D52 exact-version guest binding, mismatch rejection or image rollback failed.'

require_marker() {
  local marker="$1"
  local description="$2"
  if ! grep -Fq "$marker" "$SERIAL"; then
    echo "FAIL: $description" >&2
    echo "Inspect: $SERIAL and $DEBUG" >&2
    exit 5
  fi
}

require_debug_marker() {
  local marker="$1"
  local description="$2"
  if ! grep -Fq "$marker" "$DEBUG"; then
    echo "FAIL: $description" >&2
    echo "Inspect: $DEBUG" >&2
    exit 5
  fi
}

require_debug_regex() {
  local pattern="$1"
  local description="$2"
  if ! grep -Eq "$pattern" "$DEBUG"; then
    echo "FAIL: $description" >&2
    echo "Inspect: $DEBUG" >&2
    exit 5
  fi
}

require_marker '[GDT] descriptor and selector validation PASS' 'GDT validation failed.'
require_debug_marker 'SC:1E' 'QEMU did not deliver the injected PS/2 key-A scan code through IRQ1.'
require_debug_regex 'EV:01E\+[0-9A-F]{2}Q' 'PS/2 key-A make event was not decoded and queued.'
require_debug_regex 'EV:01E-[0-9A-F]{2}Q' 'PS/2 key-A break event was not decoded and queued.'
require_marker 'AERA Linux ABI L2-A: mmap/munmap/mprotect/brk/TLS PASS' 'L2-A regression failed.'
require_marker 'AERA Linux ABI L2-B: failed-execve-preserved + image-replacement PASS' 'L2-B failed-execve preservation or interpreter-to-main transfer failed.'
require_marker 'AERA Linux ABI L3-D: PT_DYNAMIC + RELATIVE relocation + PT_INTERP PASS' 'D45 interpreter did not verify the applied relocation and transfer control to the main executable.'
require_marker '[LINUX-ABI] PASS: D48 dependency graph resolved 2 unique object(s), 2 exported function(s); duplicate references coalesced and cycles rejected.' 'D48 dependency graph was not traversed/deduplicated.'
require_marker '[LINUX-ABI] PASS: D48 resolved 3 main-image symbol relocation(s) (GLOB_DAT/JUMP_SLOT) across the dependency graph.' 'D48 main-image symbol relocations did not resolve.'
require_marker '[LINUX-ABI] PASS: D48 applied 1 R_X86_64_RELATIVE and 2 GLOB_DAT/JUMP_SLOT relocation(s) inside dependency objects.' 'D48 dependency-side relocations did not all apply.'
require_marker '[LINUX-ABI] PASS: D49 validated bounded DT_GNU_HASH bloom, bucket and chain metadata against DT_HASH symbols.' 'D49 dual-hash regression did not run.'
require_marker '[LINUX-ABI] PASS: D50 derived and validated bounded GNU-hash-only dynamic symbol count, bloom, buckets and chains.' 'D50 GNU-hash-only symbol-count derivation did not run.'
require_marker '[D47] dependency function executed' 'D50 shared-object function was not executed.'
require_marker 'targeted input-client shutdown wakeups' 'The IPC endpoint self-test did not verify the D51 blocked-client wakeup path.'
require_marker '[INPUT-LIFECYCLE] D51 initial broker PID' 'D51 initial broker did not retire after its bounded first poll; replacement would depend on physical keyboard input.'
require_marker '[INPUT-LIFECYCLE] D51 rechecking shutdown gate after replacement broker publication.' 'D51 did not re-evaluate workload drain after publishing the replacement broker.'
# The supplied run includes real IRQ1 input, so clients can retire after
# consuming queued events rather than requiring a synthetic shutdown wake.
# Require the durable lifecycle outcome, not an optional wake-path diagnostic.
require_marker '[INPUT-LIFECYCLE] D51 clients retired: both Ring-3 input client processes have been reaped.' 'D51 did not retire both input clients.'
require_marker '[INPUT-LIFECYCLE-TRACE] D51 shutdown gate:' 'D51 supervisor did not emit the process-table drain-gate snapshot.'
require_marker '[SCHED-D51-TRACE] process exit handoff:' 'D51 scheduler did not emit the selected-process RIP/RSP handoff trace.'
require_marker '[INPUT-LIFECYCLE] D51 clients retired: both Ring-3 input client processes have been reaped.' 'D51 did not reap both Ring-3 input clients.'
require_marker '[INPUT-LIFECYCLE] D51 requested replacement-broker shutdown after the final client was reaped.' 'D51 did not request broker shutdown after the final client retired.'
require_marker '[INPUT-LIFECYCLE] D51 PASS: replacement broker' 'D51 replacement broker did not acknowledge shutdown.'
require_marker '[INPUT-LIFECYCLE] D51 PASS: broker and both clients exited and were reaped; all input subscriptions and broker generations are retired.' 'D51 final input-service lifecycle summary did not pass.'
require_marker '[SCHED-D51] PASS: process table empty, no current or Ready process, input services drained; BSP may enter permanent idle.' 'D51 did not prove a fully drained process table and input service lifecycle.'
require_marker '[SCHED] PASS: Permanent no-runnable-process idle context and IRQ wakeup verified.' 'The existing permanent-idle IRQ regression did not pass.'
require_marker '[SCHED-D51] PASS: final BSP idle context received a hardware IRQ and resumed safely.' 'The final post-drain BSP idle context did not receive and resume from a hardware IRQ.'
require_marker 'AERA Linux ABI L3-D50: GNU-hash-only dependency + D49 dual-hash regression + RELA PASS' 'D50 main image did not complete its dynamic-linking checks.'
require_marker 'AERA Linux ABI D52: exact VER_1 + default VER_2 guest relocations PASS' 'D52 guest did not execute both the exact non-default VER_1 and unversioned default VER_2 bindings.'
require_marker 'AERA Linux ABI D52: VER_MISSING rejected; original Ring-3 image preserved PASS' 'D52 mismatched version did not fail transactionally while preserving the running process image.'
require_marker '[LINUX-ABI] PASS: D52 VER_MISSING exact-version relocation rejected; in-progress address space destroyed before execve returned.' 'D52 negative fixture did not reach exact-version resolution and complete address-space rollback.'
# D52 has Ring-3 guest fixtures for exact non-default VER_1 selection,
# unversioned default VER_2 selection, and a VER_MISSING relocation failure
# whose execve return path proves the original image remains runnable.
require_marker '[LINUX-ABI] PASS: D53 main-object lifecycle metadata validated (init=false, init_array=0, fini=false, fini_array=0); Ring-3 interpreter owns execution.' 'D53 main-object lifecycle metadata parser did not run.'
require_marker '[LINUX-ABI] PASS: D53 main-object lifecycle metadata validated (init=false, init_array=1, fini=false, fini_array=0); Ring-3 interpreter owns execution.' 'D53 main-object init-array fixture was not parsed.'
require_marker '[LINUX-ABI] PASS: D53 dependency lifecycle metadata validated at 0x50000000 (init=true, init_array=1, fini=true, fini_array=1); execution remains in Ring-3 interpreter.' 'D53 dependency direct-init/init-array and direct-fini/fini-array metadata was not parsed.'
require_marker '[LINUX-ABI] PASS: D53 runtime manifest published read-only at' 'D53 bounded lifecycle manifest was not mapped read-only and published through auxv.'
require_marker 'AERA D53 lifecycle manifest handoff PASS' 'Ring-3 interpreter did not validate the manifest header, bounds and main-last record.'
require_marker 'AERA D53 Ring-3 constructor dispatch PASS' 'Ring-3 interpreter did not dispatch the manifest constructors.'
require_marker 'AERA D53 constructor order dependency->main PASS' 'D53 dependency constructor did not run before the main-object constructor.'
require_marker '[LINUX-ABI] PASS: D53 main-object lifecycle metadata validated (init=false, init_array=1, fini=true, fini_array=1); Ring-3 interpreter owns execution.' 'D53 finalizer fixture main-object lifecycle metadata was not parsed.'
require_marker 'AERA D53 finalizer fixture main entry PASS' 'D53 finalizer fixture main executable did not observe completed constructors.'
require_marker 'AERA D54 finalizer mappings immutable PASS' 'D54 did not reject munmap/mprotect attempts against the manifest, interpreter finalizer text and dedicated stack.'
[[ "$(grep -Fc 'AERA D54 finalizer mappings immutable PASS' "$SERIAL")" -eq 1 ]] || {
  echo 'FAIL: D54 finalizer mapping-protection fixture did not complete exactly once.' >&2
  exit 5
}
require_marker '[LINUX-ABI] D53 PID ' 'D53 Linux SYS_EXIT was not redirected to the Ring-3 finalizer trampoline.'
require_marker 'AERA D53 finalizer order main->dependency PASS' 'D53 main/dependency finalizers did not run in reverse dependency order.'
require_marker 'AERA D53 Ring-3 finalizer dispatch PASS' 'D53 interpreter did not complete Ring-3 finalizer dispatch.'
require_marker 'AERA D55 deliberate finalizer fault injected' 'D55 did not execute the deliberate Ring-3 finalizer fault injection.'
require_marker '[LINUX-ABI] D54 finalizer fault contained:' 'The kernel did not contain the deliberate CPL3 finalizer fault.'
[[ "$(grep -Fc 'AERA D55 deliberate finalizer fault injected' "$SERIAL")" -eq 1 ]] || { echo 'FAIL: D55 fault injection did not occur exactly once.' >&2; exit 5; }
[[ "$(grep -Fc '[LINUX-ABI] D54 finalizer fault contained:' "$SERIAL")" -eq 1 ]] || { echo 'FAIL: D55 finalizer fault was not contained exactly once.' >&2; exit 5; }
[[ "$(grep -Fc 'AERA D53 finalizer order main->dependency PASS' "$SERIAL")" -eq 1 ]] || {
  echo 'FAIL: D53 dependency finalizer order callback did not execute exactly once.' >&2
  exit 5
}
[[ "$(grep -Fc 'AERA D53 Ring-3 finalizer dispatch PASS' "$SERIAL")" -eq 1 ]] || {
  echo 'FAIL: D53 interpreter finalizer dispatch did not complete exactly once.' >&2
  exit 5
}
if grep -Fq 'AERA D53 FAIL:' "$SERIAL"; then
  echo 'FAIL: D53 Ring-3 lifecycle fixture reported a callback/dispatch failure.' >&2
  exit 5
fi
require_marker '[LINUX-ABI] PASS: PT_DYNAMIC parsed; 1 R_X86_64_RELATIVE relocation(s) applied at bias 0x40000000.' 'D45 interpreter path did not parse PT_DYNAMIC and apply its RELATIVE relocation.'
require_marker '[LINUX-ABI] PASS: execve loaded 6144 bytes from persistent VFS path /L2BCHLD.ELF.' 'D43 static VFS-backed child executable did not load.'
require_marker '[LINUX-ABI] PASS: PT_INTERP /AERALD.SO loaded at 0x40000000; AT_ENTRY=0x401000 placed on initial stack.' 'D45 interpreter was not loaded or AT_ENTRY was not installed.'
require_marker 'AERA D53 finalizer fixture PT_DYNAMIC + PT_INTERP handoff PASS' 'D53 finalizer fixture did not reach its Ring-3 main entry after interpreter handoff.'
L2B_PID="$(tr -d '\r' < "$SERIAL" | sed -n 's/.*L2-B execve test process PID \([0-9][0-9]*\) scheduled\./\1/p' | tail -n 1)"
[[ -n "$L2B_PID" ]] || { echo 'FAIL: L2-B/D50 execve process PID was not reported.' >&2; exit 5; }
require_marker "[LINUX-ABI] D53 PID $L2B_PID exit redirected to Ring-3 finalizers" 'The D53 finalizer fixture did not execute in the existing L2-B execve process.'

require_marker "[PROCESS] PID $L2B_PID exited and was reaped; scheduling next runnable context." 'D55 faulted finalizer process was not reaped after containment.'
if ! grep -Eq "\[LINUX-ABI\] D54 finalizer fault contained: PID ${L2B_PID} vector=6 RIP=0x[0-9a-f]+ error=0x[0-9a-f]+" "$SERIAL"; then
  echo 'FAIL: D55 did not contain the expected user-mode invalid-opcode vector 6 for the L2-B process.' >&2
  exit 5
fi
if grep -Fq '[LINUX-ABI] FATAL: D54 could not contain finalizer fault:' "$SERIAL"; then
  echo 'FAIL: D55 fault containment fell through to the fatal path.' >&2
  exit 5
fi
require_marker '[LINUX-VFS] PASS: Persistent FAT32 root mounted; filesystem ownership retained beyond boot probe.' 'Persistent FAT32 root was not installed.'
require_marker 'AERA Linux ABI L3-A: openat/read/close PASS' 'L3-A read/close regression failed.'
require_marker 'AERA Linux ABI L3-B: write/fsync/lseek/dup PASS' 'L3-B write/fsync/lseek/dup regression failed.'
require_marker 'AERA Linux ABI L3-C: newfstatat/readlink PASS' 'L3-C metadata/readlink regression failed.'
L3C_PID="$(tr -d '\r' < "$SERIAL" | sed -n 's/.*L3-C persistent-VFS test process PID \([0-9][0-9]*\) scheduled\./\1/p' | tail -n 1)"
[[ -n "$L3C_PID" ]] || { echo 'FAIL: L3-C process PID was not reported.' >&2; exit 5; }
require_marker "[LINUX-ABI] PASS: PID $L3C_PID invoked Linux exit; transferring to managed process cleanup." 'L3-C process did not invoke Linux exit.'
require_marker "[PROCESS] PID $L3C_PID exited and was reaped; scheduling next runnable context." 'L3-C process was not reaped.'

echo '[PASS] D55 inherited D51 workload drained: Ring-3 input broker and clients reaped; process table empty; BSP entered permanent idle and completed an IRQ wakeup.'
echo '[PASS] D52 exact VER_1/default VER_2 guest relocations and VER_MISSING transactional execve rejection completed.'
echo '[PASS] D50 GNU-hash-only + D49 dual-hash + D48 dependency RELA + D45 interpreter regressions completed.'

# Verify the physical disk image only after the guest has demonstrated that
# L3-B actually ran and L3-C completed. This remains an independent persistence
# gate rather than a substitute for guest-side functional markers.
python3 "$ROOT/doc/verify-linux-l3-d55-disk.py" "$AERA_D55_DATA_DISK"

echo
echo 'AERA D55 deliberate CPL3 finalizer fault containment, D54 mapping protection, D53 Ring-3 constructors/finalizers and inherited D45-D52 Ring-3/QEMU regressions passed.'
echo "ISO:    $OUTPUT_ISO"
echo "ISO base: $BASE_ISO"
echo "Serial: $SERIAL"
echo "Debug:  $DEBUG"
echo "Disk:   $AERA_D55_DATA_DISK"
echo 'Scope: D55 validates D54 protection and exception containment. D54 protects the lifecycle manifest page, fixed interpreter finalizer text page and dedicated 16-KiB finalizer stack from munmap/mprotect; synchronous CPL3 exceptions during active finalization are contained through the independent process-exit trampoline (NMI, double fault and machine check remain fatal). D53 parses and validates bounded DT_INIT, DT_FINI, DT_INIT_ARRAY and DT_FINI_ARRAY metadata for the main image, interpreter and dependency objects; constructs a dependency-post-order/main-last manifest; validates post-relocation lifecycle targets against executable PT_LOAD ranges; maps the manifest read-only/NX; dispatches DT_INIT then forward DT_INIT_ARRAY callbacks in Ring 3; and redirects the first Linux SYS_EXIT to a Ring-3 interpreter trampoline that dispatches reverse-manifest DT_FINI_ARRAY callbacks then DT_FINI before the second SYS_EXIT enters ordinary kernel cleanup. A process-owned guard prevents duplicate finalizer dispatch for one image and is reset on successful execve replacement. Preserves D50 GNU-hash-only + D49 dual-hash + D48 dependency RELA + D45 interpreter + L2/L3 VFS regressions; deterministically drains the replacement Ring-3 input broker after both clients are reaped; verifies zero live PCBs/current/Ready process, BSP permanent idle, timer IRQ wakeup, clean QEMU monitor shutdown and post-QEMU persistent disk integrity.'
echo 'Limitations: D55 deliberately injects a CPL3 #UD after all D53 finalizer callbacks return; the runner requires containment and process reaping exactly once. D53 lifecycle objects are bounded to the existing five-record manifest and each array is limited to 256 file-backed entries; relocated callback values must name executable PT_LOAD addresses. The finalizer entry is the fixed D45 interpreter fixture offset, and the guard covers one exit-finalization claim per committed image; thread groups/exit_group, cancellation semantics, failed-load non-execution fixtures, future interpreter re-entry and dynamic-loading refcounts remain outside this increment. D52 remains bounded to 32 version records, 64-byte version names, 128 dynamic symbols/object and the existing four-object dependency graph. D51 verifies the bounded boot-time test workload and BSP idle path; it does not implement a general service manager, arbitrary process shutdown API, or SMP scheduler drain. D50 dynamic-linker limitations remain: at most four unique ET_DYN objects/four levels, 128 symbols/object, 32 aggregate exports, function exports, RELA RELATIVE/GLOB_DAT/JUMP_SLOT only; no weak fallback, lazy PLT, COPY/TLS, ET_DYN main, ASLR, real ld-linux or glibc. FAT32 limitations remain unchanged.'
