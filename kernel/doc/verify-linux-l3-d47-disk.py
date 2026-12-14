#!/usr/bin/env python3
"""Verify the L3-C persistence target and D45 ELF fixtures after QEMU exits."""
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
        raise SystemExit("usage: verify-linux-l3-c-disk.py DISK.img")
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

    # Independently validate the two-cluster VFS-backed L2-B ELF fixture.
    child_entry = None
    for off in range(0, len(root), 32):
        entry = root[off:off + 32]
        if not entry or entry[0] == 0: break
        if entry[0] == 0xE5 or entry[11] == 0x0F: continue
        if entry[:11] == b"L2BCHLD ELF":
            child_entry = entry
            break
    if child_entry is None:
        raise SystemExit("FAIL: VFS-backed L2-B executable directory entry missing")
    first_cluster = (u16(child_entry, 20) << 16) | u16(child_entry, 26)
    child_size = u32(child_entry, 28)
    if first_cluster != 6 or child_size != 0x1800:
        raise SystemExit("FAIL: VFS-backed L2-B executable geometry mismatch")
    fat_start = (part_first + reserved) * SECTOR
    fat = image[fat_start:fat_start + spf * SECTOR]
    if u32(fat, 6 * 4) & 0x0FFFFFFF != 7 or u32(fat, 7 * 4) & 0x0FFFFFFF < 0x0FFFFFF8:
        raise SystemExit("FAIL: VFS-backed L2-B executable FAT chain is invalid")
    child_data = bytearray()
    for cluster_id in (6, 7):
        sector = first_data + (cluster_id - 2) * spc
        off = (part_first + sector) * SECTOR
        child_data.extend(image[off:off + spc * SECTOR])
    child_data = bytes(child_data[:child_size])
    code_path = Path(__file__).resolve().with_name("linux-l2-b-child.bin")
    code = code_path.read_bytes()
    if len(code) > 0x800:
        raise SystemExit("FAIL: checked-in L2-B child code exceeds its ELF segment")
    expected_elf = bytearray(0x1800)
    expected_elf[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", expected_elf, 16,
                     2, 62, 1, 0x00400000, 64, 0, 0,
                     64, 56, 1, 0, 0, 0)
    struct.pack_into("<IIQQQQQQ", expected_elf, 64,
                     1, 5, 0x1000, 0x00400000, 0,
                     len(code), 0x800, 0x1000)
    expected_elf[0x1000:0x1000 + len(code)] = code
    if child_data != bytes(expected_elf):
        raise SystemExit("FAIL: VFS-backed L2-B ELF bytes differ from the checked-in fixture")
    def read_fat_file(short_name: bytes) -> tuple[bytes, list[int]]:
        found = None
        for off in range(0, len(root), 32):
            ent = root[off:off + 32]
            if not ent or ent[0] == 0: break
            if ent[0] != 0xE5 and ent[11] != 0x0F and ent[:11] == short_name:
                found = ent
                break
        if found is None: raise SystemExit(f"FAIL: missing FAT32 fixture {short_name!r}")
        first = (u16(found, 20) << 16) | u16(found, 26)
        remaining = u32(found, 28)
        chain = []
        data = bytearray()
        current = first
        while remaining:
            if current < 2 or current >= 0x0FFFFFF8 or current in chain:
                raise SystemExit("FAIL: invalid/cyclic FAT32 fixture chain")
            chain.append(current)
            sector = first_data + (current - 2) * spc
            pos = (part_first + sector) * SECTOR
            block = image[pos:pos + spc * SECTOR]
            if len(block) != spc * SECTOR: raise SystemExit("FAIL: truncated FAT32 fixture data")
            take = min(remaining, len(block))
            data.extend(block[:take])
            remaining -= take
            current = u32(fat, current * 4) & 0x0FFFFFFF
        return bytes(data), chain

    main_code = (Path(__file__).resolve().parent / "linux-l3-d45-main.bin").read_bytes()
    interp_code = (Path(__file__).resolve().parent / "linux-l3-d45-interpreter.bin").read_bytes()
    main_expected = bytearray(0x2000)
    interp_path = b"/AERALD.SO\0"
    main_expected[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", main_expected, 16, 2, 62, 1, 0x00401000, 64, 0, 0, 64, 56, 3, 0, 0, 0)
    struct.pack_into("<IIQQQQQQ", main_expected, 64, 1, 5, 0, 0x00400000, 0, 0x2000, 0x2000, 0x1000)
    struct.pack_into("<IIQQQQQQ", main_expected, 120, 3, 4, 0x200, 0, 0, len(interp_path), len(interp_path), 1)
    struct.pack_into("<IIQQQQQQ", main_expected, 176, 2, 4, 0x300, 0x00400300, 0, 16, 16, 8)
    main_expected[0x200:0x200 + len(interp_path)] = interp_path
    struct.pack_into("<QQ", main_expected, 0x300, 0, 0)
    main_expected[0x1000:0x1000 + len(main_code)] = main_code

    interp_expected = bytearray(0x4000)
    interp_expected[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", interp_expected, 16, 3, 62, 1, 0x1000, 64, 0, 0, 64, 56, 4, 0, 0, 0)
    struct.pack_into("<IIQQQQQQ", interp_expected, 64, 1, 5, 0, 0, 0, 0x2000, 0x2000, 0x1000)
    struct.pack_into("<IIQQQQQQ", interp_expected, 120, 1, 4, 0x2000, 0x2000, 0, 0x1000, 0x1000, 0x1000)
    struct.pack_into("<IIQQQQQQ", interp_expected, 176, 1, 6, 0x3000, 0x3000, 0, 0x1000, 0x1000, 0x1000)
    struct.pack_into("<IIQQQQQQ", interp_expected, 232, 2, 4, 0x2000, 0x2000, 0, 64, 64, 8)
    struct.pack_into("<QQQQQQQQ", interp_expected, 0x2000, 7, 0x2100, 8, 24, 9, 24, 0, 0)
    struct.pack_into("<QQq", interp_expected, 0x2100, 0x3000, 8, 0x1234)
    interp_expected[0x1000:0x1000 + len(interp_code)] = interp_code
    main_data, main_chain = read_fat_file(b"D45MAIN ELF")
    interp_data, interp_chain = read_fat_file(b"AERALD  SO ")
    if main_data != bytes(main_expected) or main_chain != [8, 9]:
        raise SystemExit("FAIL: D45 PT_INTERP/PT_DYNAMIC main ELF or FAT32 chain mismatch")
    if interp_data != bytes(interp_expected) or interp_chain != [10, 11, 12, 13]:
        raise SystemExit("FAIL: D45 ET_DYN/PT_DYNAMIC/DT_RELA interpreter ELF or FAT32 chain mismatch")

    # D46 main executable and its single ET_DYN DT_NEEDED dependency.
    d46_main = bytearray(0x3000)
    d46_code = (Path(__file__).resolve().parent / "linux-l3-d47-main.bin").read_bytes()
    interp_path = b"/AERALD.SO\0"
    d46_main[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", d46_main, 16, 2, 62, 1, 0x00401000, 64, 0, 0, 64, 56, 4, 0, 0, 0)
    struct.pack_into("<IIQQQQQQ", d46_main, 64, 1, 5, 0, 0x00400000, 0, 0x2000, 0x2000, 0x1000)
    struct.pack_into("<IIQQQQQQ", d46_main, 120, 1, 6, 0x2000, 0x00402000, 0, 0x1000, 0x1000, 0x1000)
    struct.pack_into("<IIQQQQQQ", d46_main, 176, 3, 4, 0x200, 0, 0, len(interp_path), len(interp_path), 1)
    struct.pack_into("<IIQQQQQQ", d46_main, 232, 2, 4, 0x2100, 0x00402100, 0, 176, 176, 8)
    d46_main[0x200:0x200 + len(interp_path)] = interp_path
    dynamic = [(1, 1), (1, 12), (4, 0x00402300), (5, 0x00402340), (6, 0x00402380), (7, 0x00402200), (8, 48), (9, 24), (10, 38), (11, 24), (0, 0)]
    for i, pair in enumerate(dynamic): struct.pack_into("<QQ", d46_main, 0x2100 + i * 16, *pair)
    struct.pack_into("<QQq", d46_main, 0x2200, 0x00402000, (1 << 32) | 6, 0)
    struct.pack_into("<QQq", d46_main, 0x2218, 0x00402008, (1 << 32) | 7, 0)
    struct.pack_into("<IIII", d46_main, 0x2300, 1, 2, 1, 0)
    d46_strings = b"\0AERALIB.SO\0AERASEC.SO\0aera_dep_probe\0"
    d46_main[0x2340:0x2340 + len(d46_strings)] = d46_strings
    struct.pack_into("<IBBHQQ", d46_main, 0x2398, 23, 0x12, 0, 0, 0, 0)
    d46_main[0x1000:0x1000 + len(d46_code)] = d46_code

    dep_code = (Path(__file__).resolve().parent / "linux-l3-d47-dependency1.bin").read_bytes()
    d46_dep = bytearray(0x2000)
    d46_dep[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", d46_dep, 16, 3, 62, 1, 0x1000, 64, 0, 0, 64, 56, 2, 0, 0, 0)
    struct.pack_into("<IIQQQQQQ", d46_dep, 64, 1, 5, 0, 0, 0, 0x2000, 0x2000, 0x1000)
    struct.pack_into("<IIQQQQQQ", d46_dep, 120, 2, 4, 0x1800, 0x1800, 0, 96, 96, 8)
    dep_dynamic = [(4, 0x1900), (5, 0x1940), (6, 0x1980), (10, 16), (11, 24), (0, 0)]
    for i, pair in enumerate(dep_dynamic): struct.pack_into("<QQ", d46_dep, 0x1800 + i * 16, *pair)
    struct.pack_into("<IIII", d46_dep, 0x1900, 1, 2, 1, 0)
    dep_strings = b"\0aera_dep_probe\0"
    d46_dep[0x1940:0x1940 + len(dep_strings)] = dep_strings
    struct.pack_into("<IBBHQQ", d46_dep, 0x1998, 1, 0x12, 0, 1, 0x1000, 0)
    d46_dep[0x1000:0x1000 + len(dep_code)] = dep_code

    d46_main_data, d46_main_chain = read_fat_file(b"D46MAIN ELF")
    d46_dep_data, d46_dep_chain = read_fat_file(b"AERALIB SO ")
    if d46_main_data != bytes(d46_main) or d46_main_chain != [14, 15, 16]:
        raise SystemExit("FAIL: D46 main ELF bytes or FAT32 chain mismatch")
    if d46_dep_data != bytes(d46_dep) or d46_dep_chain != [17, 18]:
        raise SystemExit("FAIL: D47 first shared-object bytes or FAT32 chain mismatch")

    d47_second_code = (Path(__file__).resolve().parent / "linux-l3-d47-dependency.bin").read_bytes()
    d47_second = bytearray(0x2000)
    d47_second[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", d47_second, 16, 3, 62, 1, 0x1000, 64, 0, 0, 64, 56, 2, 0, 0, 0)
    struct.pack_into("<IIQQQQQQ", d47_second, 64, 1, 5, 0, 0, 0, 0x2000, 0x2000, 0x1000)
    struct.pack_into("<IIQQQQQQ", d47_second, 120, 2, 4, 0x1800, 0x1800, 0, 112, 112, 8)
    second_dynamic = [(1, 1), (4, 0x1900), (5, 0x1940), (6, 0x1980), (10, 28), (11, 24), (0, 0)]
    for i, pair in enumerate(second_dynamic): struct.pack_into("<QQ", d47_second, 0x1800 + i * 16, *pair)
    struct.pack_into("<IIII", d47_second, 0x1900, 1, 2, 1, 0)
    second_strings = b"\0AERALIB.SO\0aera_dep_probe2\0"
    d47_second[0x1940:0x1940 + len(second_strings)] = second_strings
    struct.pack_into("<IBBHQQ", d47_second, 0x1998, 12, 0x12, 0, 1, 0x1000, 0)
    d47_second[0x1000:0x1000 + len(d47_second_code)] = d47_second_code
    second_data, second_chain = read_fat_file(b"AERASEC SO ")
    if second_data != bytes(d47_second) or second_chain != [19, 20]:
        raise SystemExit("FAIL: D47 second shared-object bytes or FAT32 chain mismatch")

    print("[HOST-DISK] PASS: L3-B WRITE.TXT payload remains persisted after QEMU shutdown.")
    print("[HOST-DISK] PASS: VFS-backed L2-B ELF bytes and FAT32 cluster chain match the source fixture.")
    print("[HOST-DISK] PASS: D45 PT_DYNAMIC main/interpreter, DT_RELA relocation, ELF bytes and FAT32 chains match the source fixtures.")
    print("[HOST-DISK] PASS: D47 main ELF, two ET_DYN dependencies, transitive duplicate edge, symbol tables and FAT32 chains match source fixtures.")

if __name__ == "__main__": main()
