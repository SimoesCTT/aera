#!/usr/bin/env python3
"""Verify the L3-B test file directly from the SATA image after QEMU exits."""
from __future__ import annotations
import struct
import sys
from pathlib import Path

SECTOR = 512
ESP_GUID = bytes.fromhex("28732ac11ff8d211ba4b00a0c93ec93b")
EXPECTED = b"AERA FAT32 WRITE TEST!!\n"

def u16(b: bytes, o: int) -> int: return struct.unpack_from("<H", b, o)[0]
def u32(b: bytes, o: int) -> int: return struct.unpack_from("<I", b, o)[0]
def u64(b: bytes, o: int) -> int: return struct.unpack_from("<Q", b, o)[0]

def main() -> None:
    if len(sys.argv) != 2:
        raise SystemExit("usage: verify-linux-l3-b-disk.py DISK.img")
    image = Path(sys.argv[1]).read_bytes()
    if len(image) < 34 * SECTOR:
        raise SystemExit("FAIL: disk image is too small")
    gpt = image[SECTOR:2 * SECTOR]
    if gpt[:8] != b"EFI PART":
        raise SystemExit("FAIL: GPT signature missing")
    entries_lba = u64(gpt, 72)
    entry_count = u32(gpt, 80)
    entry_size = u32(gpt, 84)
    if entry_size != 128 or entry_count == 0 or entry_count > 128:
        raise SystemExit("FAIL: unsupported GPT entry geometry")
    part_first = None
    for i in range(entry_count):
        off = entries_lba * SECTOR + i * entry_size
        entry = image[off:off + entry_size]
        if len(entry) != entry_size: raise SystemExit("FAIL: truncated GPT entry")
        if entry[:16] == ESP_GUID:
            part_first = u64(entry, 32)
            break
    if part_first is None: raise SystemExit("FAIL: FAT32 partition not found")
    boot = image[part_first * SECTOR:(part_first + 1) * SECTOR]
    if boot[510:512] != b"\x55\xaa" or u16(boot, 11) != SECTOR:
        raise SystemExit("FAIL: invalid FAT32 boot sector")
    spc, reserved, fats = boot[13], u16(boot, 14), boot[16]
    spf, root_cluster = u32(boot, 36), u32(boot, 44)
    if not spc or spc & (spc - 1) or not fats or not spf:
        raise SystemExit("FAIL: invalid FAT32 geometry")
    first_data = reserved + fats * spf
    root_sector = first_data + (root_cluster - 2) * spc
    root_off = (part_first + root_sector) * SECTOR
    root = image[root_off:root_off + spc * SECTOR]
    cluster = None
    size = None
    for off in range(0, len(root), 32):
        entry = root[off:off + 32]
        if not entry or entry[0] == 0: break
        if entry[0] == 0xE5 or entry[11] == 0x0F: continue
        if entry[:11] == b"WRITE   TXT":
            cluster = (u16(entry, 20) << 16) | u16(entry, 26)
            size = u32(entry, 28)
            break
    if cluster is None or size != len(EXPECTED):
        raise SystemExit("FAIL: WRITE.TXT directory entry missing or changed size")
    data_sector = first_data + (cluster - 2) * spc
    file_off = (part_first + data_sector) * SECTOR
    actual = image[file_off:file_off + size]
    if actual != EXPECTED:
        raise SystemExit(f"FAIL: on-disk WRITE.TXT mismatch: {actual!r}")
    print("[HOST-DISK] PASS: WRITE.TXT contains the fsync'd L3-B payload after QEMU shutdown.")

if __name__ == "__main__": main()
