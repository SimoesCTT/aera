#!/usr/bin/env python3
"""Verify the D49 GPT/FAT32 test disk and exact VFS ELF fixture bytes."""
from __future__ import annotations
import importlib.util
import struct
import sys
from pathlib import Path

SECTOR = 512
ESP_GUID = bytes.fromhex("28732ac11ff8d211ba4b00a0c93ec93b")
WRITE_EXPECTED = b"AERA FAT32 WRITE TEST!!\n"

def u16(b, o): return struct.unpack_from("<H", b, o)[0]
def u32(b, o): return struct.unpack_from("<I", b, o)[0]
def u64(b, o): return struct.unpack_from("<Q", b, o)[0]

def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: verify-linux-l3-d49-disk.py DISK.img")
    disk_path = Path(sys.argv[1])
    disk = disk_path.read_bytes()
    if len(disk) != 512 * 1_048_576:
        raise SystemExit("FAIL: unexpected D49 disk size")
    gpt = disk[SECTOR:2*SECTOR]
    if gpt[:8] != b"EFI PART":
        raise SystemExit("FAIL: GPT signature missing")
    entries_lba, entry_count, entry_size = u64(gpt, 72), u32(gpt, 80), u32(gpt, 84)
    if entry_size != 128 or entry_count != 128:
        raise SystemExit("FAIL: GPT entry geometry mismatch")
    part_first = None
    for i in range(entry_count):
        off = entries_lba * SECTOR + i * entry_size
        ent = disk[off:off+entry_size]
        if ent[:16] == ESP_GUID:
            part_first = u64(ent, 32)
            break
    if part_first is None:
        raise SystemExit("FAIL: FAT32 partition missing")
    boot = disk[part_first*SECTOR:(part_first+1)*SECTOR]
    if boot[510:512] != b"\x55\xaa" or u16(boot, 11) != SECTOR:
        raise SystemExit("FAIL: FAT32 boot sector invalid")
    spc, reserved, fats = boot[13], u16(boot, 14), boot[16]
    spf, root_cluster = u32(boot, 36), u32(boot, 44)
    first_data = reserved + fats * spf
    fat_start = (part_first + reserved) * SECTOR
    fat = disk[fat_start:fat_start + spf*SECTOR]
    def cluster_data(cluster):
        sector = first_data + (cluster - 2) * spc
        off = (part_first + sector) * SECTOR
        return disk[off:off + spc*SECTOR]
    root = cluster_data(root_cluster)
    entries = {}
    for off in range(0, len(root), 32):
        ent = root[off:off+32]
        if not ent or ent[0] == 0:
            break
        if ent[0] == 0xE5 or ent[11] == 0x0F:
            continue
        entries[ent[:11]] = ent
    def read_file(short_name):
        ent = entries.get(short_name)
        if ent is None:
            raise SystemExit(f"FAIL: missing FAT32 file {short_name!r}")
        first = (u16(ent,20) << 16) | u16(ent,26)
        remaining = u32(ent,28)
        chain, data, current = [], bytearray(), first
        while remaining:
            if current < 2 or current >= 0x0FFFFFF8 or current in chain:
                raise SystemExit("FAIL: invalid/cyclic FAT32 chain")
            chain.append(current)
            block = cluster_data(current)
            take = min(remaining, len(block))
            data.extend(block[:take])
            remaining -= take
            current = u32(fat, current*4) & 0x0FFFFFFF
        return bytes(data), chain
    persisted = read_file(b"WRITE   TXT")[0]
    initial = b"AERA FAT32 INIT FILE OK\n"
    if persisted not in (WRITE_EXPECTED, initial):
        raise SystemExit("FAIL: WRITE.TXT payload is neither the initial fixture nor the expected persisted write")

    generator_path = Path(__file__).resolve().with_name("mk-linux-l3-d49-disk.py")
    spec = importlib.util.spec_from_file_location("d49_fixture_generator", generator_path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    expected = [
        (b"L2BCHLD ELF", module.build_l2b_child_elf(), [6,7]),
        (b"D45MAIN ELF", module.build_d45_main_elf(), [8,9]),
        (b"AERALD  SO ", module.build_d45_interpreter_elf(), [10,11,12,13]),
        (b"D48MAIN ELF", module.build_d49_main_elf(), [14,15,16]),
        (b"AERALIB SO ", module.build_d46_dependency_elf(), [17,18]),
        (b"AERASEC SO ", module.build_d49_second_dependency_elf(), [19,20,21]),
    ]
    loaded = {}
    for name, expected_bytes, expected_chain in expected:
        actual, chain = read_file(name)
        if actual != expected_bytes or chain != expected_chain:
            raise SystemExit(f"FAIL: {name!r} bytes or FAT32 chain mismatch: {chain}")
        loaded[name] = actual

    def check_d48_rela(elf, expected_records, label):
        phoff, phnum = u64(elf, 32), u16(elf, 56)
        dynamic = None
        for index in range(phnum):
            off = phoff + index * 56
            if u32(elf, off) == 2:
                dynamic = (u64(elf, off + 8), u64(elf, off + 16), u64(elf, off + 32))
        if dynamic is None:
            raise SystemExit(f"FAIL: {label} lacks PT_DYNAMIC")
        dyn_off, _, dyn_size = dynamic
        tags = {}
        for pos in range(dyn_off, dyn_off + dyn_size, 16):
            tag, value = u64(elf, pos), u64(elf, pos + 8)
            if tag == 0:
                break
            tags.setdefault(tag, []).append(value)
        if tags.get(7) is None or tags.get(8) != [72] or tags.get(9) != [24]:
            raise SystemExit(f"FAIL: {label} DT_RELA geometry mismatch")
        rela_vaddr = tags[7][0]
        rela_off = None
        for index in range(phnum):
            off = phoff + index * 56
            if u32(elf, off) != 1:
                continue
            p_offset, p_vaddr, p_filesz = u64(elf, off + 8), u64(elf, off + 16), u64(elf, off + 32)
            if rela_vaddr >= p_vaddr and rela_vaddr + 72 <= p_vaddr + p_filesz:
                rela_off = p_offset + rela_vaddr - p_vaddr
                break
        if rela_off is None:
            raise SystemExit(f"FAIL: {label} RELA table is not file-backed")
        records = []
        for index in range(3):
            off = rela_off + index * 24
            target, info = u64(elf, off), u64(elf, off + 8)
            records.append((target, info & 0xffffffff, info >> 32))
        if records != expected_records:
            raise SystemExit(f"FAIL: {label} relocation records mismatch: {records!r}")

    check_d48_rela(loaded[b"AERASEC SO "],
                   [(0x3000, 6, 1), (0x3008, 7, 1), (0x3010, 8, 0)],
                   "AERASEC.SO")
    check_d48_rela(loaded[b"D48MAIN ELF"],
                   [(0x402000, 6, 1), (0x402008, 7, 1), (0x402010, 7, 2)],
                   "D48MAIN.ELF")

    def check_gnu_hash(elf, address, expected_symbol_offset, expected_bucket, label, names):
        phoff, phnum = u64(elf, 32), u16(elf, 56)
        def file_offset(vaddr, size):
            for index in range(phnum):
                off = phoff + index * 56
                if u32(elf, off) != 1:
                    continue
                p_offset, p_vaddr, p_filesz = u64(elf, off + 8), u64(elf, off + 16), u64(elf, off + 32)
                if p_vaddr <= vaddr and vaddr + size <= p_vaddr + p_filesz:
                    return p_offset + vaddr - p_vaddr
            raise SystemExit(f"FAIL: {label} GNU hash range is not file-backed")
        off = file_offset(address, 28)
        buckets, symoff, bloom_count, shift = struct.unpack_from("<IIII", elf, off)
        if buckets != 1 or bloom_count != 1 or shift != 5 or symoff != expected_symbol_offset:
            raise SystemExit(f"FAIL: {label} GNU hash header mismatch")
        bloom = u64(elf, off + 16)
        bucket = u32(elf, off + 24)
        if bucket != expected_bucket:
            raise SystemExit(f"FAIL: {label} GNU hash bucket mismatch")
        for index, name in names.items():
            value = 5381
            for byte in name:
                value = ((value * 33) + byte) & 0xFFFFFFFF
            if value % buckets != 0:
                raise SystemExit(f"FAIL: {label} GNU hash bucket assignment mismatch")
            mask = (1 << (value % 64)) | (1 << ((value >> shift) % 64))
            if bloom & mask != mask:
                raise SystemExit(f"FAIL: {label} GNU bloom filter omits {name!r}")
            chain_off = file_offset(address + 28 + (index - symoff) * 4, 4)
            chain = u32(elf, chain_off)
            if (chain & ~1) != (value & ~1) or (chain & 1) == 0:
                raise SystemExit(f"FAIL: {label} GNU hash chain mismatch/unterminated")

    check_gnu_hash(loaded[b"D48MAIN ELF"], 0x402400, 3, 0, "D48MAIN.ELF", {})
    check_gnu_hash(loaded[b"AERALIB SO "], 0x1A00, 1, 1, "AERALIB.SO", {1: b"aera_dep_probe"})
    check_gnu_hash(loaded[b"AERASEC SO "], 0x1B00, 2, 2, "AERASEC.SO", {2: b"aera_dep_probe2"})
    sec = loaded[b"AERASEC SO "]
    sec_phoff, sec_phnum = u64(sec, 32), u16(sec, 56)
    writable_slot = False
    for index in range(sec_phnum):
        off = sec_phoff + index * 56
        if u32(sec, off) == 1 and u32(sec, off + 4) & 2:
            vaddr, memsz = u64(sec, off + 16), u64(sec, off + 40)
            if vaddr <= 0x3000 and 0x3018 <= vaddr + memsz:
                writable_slot = True
    if not writable_slot:
        raise SystemExit("FAIL: AERASEC.SO relocation targets are not covered by a writable PT_LOAD")
    if persisted == WRITE_EXPECTED:
        print("[HOST-DISK] PASS: L3-B WRITE.TXT payload remains persisted after QEMU shutdown.")
    else:
        print("[HOST-DISK] PASS: initial WRITE.TXT fixture is intact (post-QEMU run must verify the persisted payload).")
    print("[HOST-DISK] PASS: VFS-backed L2-B ELF bytes and FAT32 cluster chain match the source fixture.")
    print("[HOST-DISK] PASS: D45 PT_DYNAMIC main/interpreter and D49 main/dependency ELF bytes and FAT32 chains match source fixtures.")
    print("[HOST-DISK] PASS: D49 second dependency RELATIVE/GLOB_DAT/JUMP_SLOT records and writable target segment verified.")
    print("[HOST-DISK] PASS: D49 GNU hash headers, symbol offsets, buckets and chain terminators verified in main and dependency ELF fixtures.")

if __name__ == "__main__":
    main()
