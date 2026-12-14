#!/usr/bin/env python3
"""Verify the inherited D45-D50 and D52 GPT/FAT32 test disk and exact VFS ELF fixture bytes."""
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
        raise SystemExit("usage: verify-linux-l3-d50-disk.py DISK.img")
    disk_path = Path(sys.argv[1])
    disk = disk_path.read_bytes()
    if len(disk) != 512 * 1_048_576:
        raise SystemExit("FAIL: unexpected D50 disk size")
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
    fsinfo = disk[(part_first + 1) * SECTOR:(part_first + 2) * SECTOR]
    if u32(fsinfo, 0) != 0x41615252 or u32(fsinfo, 484) != 0x61417272 or u32(fsinfo, 508) != 0xAA550000:
        raise SystemExit("FAIL: FAT32 FSInfo signatures are invalid")
    if u32(fsinfo, 488) != ((u32(boot, 32) - (reserved + fats * spf)) // spc) - 33 or u32(fsinfo, 492) != 35:
        raise SystemExit("FAIL: FAT32 FSInfo free-cluster count/next-free hint mismatch")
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
    def display_short_name(raw_name):
        base = raw_name[:8].rstrip(b" ")
        extension = raw_name[8:11].rstrip(b" ")
        return base + (b"." + extension if extension else b"")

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

    generator_path = Path(__file__).resolve().with_name("mk-linux-l3-d50-disk.py")
    spec = importlib.util.spec_from_file_location("d50_fixture_generator", generator_path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    expected = [
        (b"L2BCHLD ELF", module.build_l2b_child_elf(), [6,7]),
        (b"D45MAIN ELF", module.build_d45_main_elf(), [8,9]),
        (b"AERALD  SO ", module.build_d45_interpreter_elf(), [10,11,12,13]),
        (b"D48MAIN ELF", module.build_d50_main_elf(), [14,15,16]),
        (b"AERALIB SO ", module.build_d46_dependency_elf(), [17,18]),
        (b"AERASEC SO ", module.build_d50_second_dependency_elf(), [19,20,21]),
        (b"D52MAIN ELF", module.build_d52_main_elf(), [22,23,24]),
        (b"D52BAD  ELF", module.build_d52_bad_main_elf(), [25,26,27]),
        (b"AERAVERSSO ", module.build_d52_versioned_dependency_elf(), [28,29,30,31]),
        (b"D53FINI ELF", module.build_d53_fini_main_elf(), [32,33,34]),
    ]
    loaded = {}
    for name, expected_bytes, expected_chain in expected:
        actual, chain = read_file(name)
        if actual != expected_bytes or chain != expected_chain:
            raise SystemExit(f"FAIL: {name!r} bytes or FAT32 chain mismatch: {chain}")
        loaded[name] = actual

    interpreter = loaded[b"AERALD  SO "]
    interpreter_rw_stack = False
    for index in range(u16(interpreter, 56)):
        ph_at = u64(interpreter, 32) + index * 56
        if u32(interpreter, ph_at) == 1:
            flags = u32(interpreter, ph_at + 4)
            vaddr = u64(interpreter, ph_at + 16)
            filesz = u64(interpreter, ph_at + 32)
            memsz = u64(interpreter, ph_at + 40)
            if flags & 3 == 3:
                raise SystemExit("FAIL: D45 interpreter PT_LOAD violates W^X")
            if flags & 2 and vaddr <= 0x4000 and 0x8000 <= vaddr + memsz and filesz == 0x1000:
                interpreter_rw_stack = True
    if not interpreter_rw_stack:
        raise SystemExit("FAIL: D53 interpreter-owned finalizer stack is not covered by its RW PT_LOAD")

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
        expected_size = len(expected_records) * 24
        if tags.get(7) is None or tags.get(8) != [expected_size] or tags.get(9) != [24]:
            raise SystemExit(f"FAIL: {label} DT_RELA geometry mismatch")
        rela_vaddr = tags[7][0]
        rela_off = None
        for index in range(phnum):
            off = phoff + index * 56
            if u32(elf, off) != 1:
                continue
            p_offset, p_vaddr, p_filesz = u64(elf, off + 8), u64(elf, off + 16), u64(elf, off + 32)
            if rela_vaddr >= p_vaddr and rela_vaddr + expected_size <= p_vaddr + p_filesz:
                rela_off = p_offset + rela_vaddr - p_vaddr
                break
        if rela_off is None:
            raise SystemExit(f"FAIL: {label} RELA table is not file-backed")
        records = []
        for index in range(len(expected_records)):
            off = rela_off + index * 24
            target, info = u64(elf, off), u64(elf, off + 8)
            records.append((target, info & 0xffffffff, info >> 32))
        if records != expected_records:
            raise SystemExit(f"FAIL: {label} relocation records mismatch: {records!r}")

    check_d48_rela(loaded[b"AERASEC SO "],
                   [(0x3000, 6, 1), (0x3008, 7, 1), (0x3010, 8, 0)],
                   "AERASEC.SO")
    check_d48_rela(loaded[b"AERAVERSSO "],
                   [(0x3000, 8, 0), (0x3008, 8, 0)],
                   "AERAVERS.SO D53 lifecycle arrays")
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
    # D50's second dependency must carry GNU hash without a SysV DT_HASH tag.
    sec = loaded[b"AERASEC SO "]
    sec_dyn = None
    for index in range(u16(sec, 56)):
        off = u64(sec, 32) + index * 56
        if u32(sec, off) == 2:
            sec_dyn = (u64(sec, off + 8), u64(sec, off + 32))
    if sec_dyn is None:
        raise SystemExit("FAIL: D50 AERASEC.SO lacks PT_DYNAMIC")
    tags = []
    for pos in range(sec_dyn[0], sec_dyn[0] + sec_dyn[1], 16):
        tag, value = u64(sec, pos), u64(sec, pos + 8)
        if tag == 0: break
        tags.append(tag)
    if 4 in tags or 0x6ffffef5 not in tags:
        raise SystemExit("FAIL: D50 AERASEC.SO is not GNU-hash-only")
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
    def d52_file_offset(elf, address, size, label):
        phoff, phnum = u64(elf, 32), u16(elf, 56)
        for index in range(phnum):
            off = phoff + index * 56
            if u32(elf, off) != 1:
                continue
            p_offset, p_vaddr, p_filesz = u64(elf, off + 8), u64(elf, off + 16), u64(elf, off + 32)
            if p_vaddr <= address and address + size <= p_vaddr + p_filesz:
                return p_offset + address - p_vaddr
        raise SystemExit(f"FAIL: {label} D52 metadata is not backed by PT_LOAD")

    def dynamic_tags(elf, label):
        phoff, phnum = u64(elf, 32), u16(elf, 56)
        for index in range(phnum):
            off = phoff + index * 56
            if u32(elf, off) == 2:
                start, size = u64(elf, off + 8), u64(elf, off + 32)
                tags = {}
                for pos in range(start, start + size, 16):
                    tag, value = u64(elf, pos), u64(elf, pos + 8)
                    if tag == 0:
                        return tags
                    tags.setdefault(tag, []).append(value)
        raise SystemExit(f"FAIL: {label} lacks PT_DYNAMIC")

    def elf_hash(name):
        value = 0
        for byte in name:
            value = ((value << 4) + byte) & 0xFFFFFFFF
            high = value & 0xF0000000
            if high:
                value ^= high >> 24
            value &= ~high
        return value

    def check_d52_relocations(elf, label, expected):
        tags = dynamic_tags(elf, label)
        if tags.get(7) != [0x00402200] or tags.get(8) != [24 * len(expected)] or tags.get(9) != [24]:
            raise SystemExit(f"FAIL: {label} D52 RELA dynamic tags mismatch")
        rela_off = d52_file_offset(elf, tags[7][0], tags[8][0], label)
        actual = []
        for index in range(len(expected)):
            target, info, addend = struct.unpack_from("<QQq", elf, rela_off + index * 24)
            actual.append((target, info & 0xFFFFFFFF, info >> 32, addend))
        if actual != expected:
            raise SystemExit(f"FAIL: {label} D52 relocation records mismatch: {actual!r}")

    check_d52_relocations(loaded[b"D52MAIN ELF"], "D52MAIN.ELF",
                          [(0x00402000, 6, 1, 0), (0x00402008, 6, 2, 0)])
    check_d52_relocations(loaded[b"D52BAD  ELF"], "D52BAD.ELF",
                          [(0x00402000, 6, 1, 0)])

    # D53 constructor fixture: the dependency array entry is relocated by a
    # dependency-side RELATIVE relocation; the main array points at its
    # ET_EXEC constructor directly. The negative image has no constructor.
    d52main_tags = dynamic_tags(loaded[b"D52MAIN ELF"], "D52MAIN.ELF")
    if d52main_tags.get(25) != [0x00402020] or d52main_tags.get(27) != [8]:
        raise SystemExit("FAIL: D52MAIN.ELF D53 init-array tags mismatch")
    main_array_off = d52_file_offset(loaded[b"D52MAIN ELF"], 0x00402020, 8, "D52MAIN.ELF")
    if u64(loaded[b"D52MAIN ELF"], main_array_off) != 0x00401400:
        raise SystemExit("FAIL: D52MAIN.ELF constructor pointer mismatch")
    bad_tags = dynamic_tags(loaded[b"D52BAD  ELF"], "D52BAD.ELF")
    if 25 in bad_tags or 27 in bad_tags:
        raise SystemExit("FAIL: D52BAD.ELF must not carry a lifecycle constructor")

    for label, short_name, required_name in (
        ("D52MAIN.ELF", b"D52MAIN ELF", b"VER_1"),
        ("D52BAD.ELF", b"D52BAD  ELF", b"VER_MISSING"),
    ):
        elf = loaded[short_name]
        tags = dynamic_tags(elf, label)
        if tags.get(0x6FFFFFF0) != [0x00402400] or tags.get(0x6FFFFFFE) != [0x00402410] or tags.get(0x6FFFFFFF) != [1]:
            raise SystemExit(f"FAIL: {label} GNU VERNEED/VERSYM dynamic tags mismatch")
        if tags.get(1) != [1]:
            raise SystemExit(f"FAIL: {label} DT_NEEDED does not reference AERAVERS.SO")
        hash_off = d52_file_offset(elf, tags[4][0], 24, label)
        bucket_count, symbol_count = struct.unpack_from("<II", elf, hash_off)
        expected_count = 2 if label == "D52BAD.ELF" else 3
        if (bucket_count, symbol_count) != (1, expected_count):
            raise SystemExit(f"FAIL: {label} DT_HASH symbol-count mismatch")
        symtab_off = d52_file_offset(elf, tags[6][0], symbol_count * 24, label)
        strtab_off = d52_file_offset(elf, tags[5][0], tags[10][0], label)
        symbol_names = []
        for symbol_index in range(1, symbol_count):
            name_offset = u32(elf, symtab_off + symbol_index * 24)
            name_end = elf.index(b"\0", strtab_off + name_offset)
            symbol_names.append(elf[strtab_off + name_offset:name_end])
            if elf[symtab_off + symbol_index * 24 + 4] != 0x12 or u16(elf, symtab_off + symbol_index * 24 + 6) != 0:
                raise SystemExit(f"FAIL: {label} import symbol binding/type/section mismatch")
        if any(name != b"aera_version_probe" for name in symbol_names):
            raise SystemExit(f"FAIL: {label} imported symbol name mismatch")
        vs_off = d52_file_offset(elf, tags[0x6FFFFFF0][0], 4 if label == "D52BAD.ELF" else 6, label)
        symbol_count = 2 if label == "D52BAD.ELF" else 3
        versyms = struct.unpack_from("<" + "H" * symbol_count, elf, vs_off)
        if versyms != ((0, 2) if label == "D52BAD.ELF" else (0, 2, 1)):
            raise SystemExit(f"FAIL: {label} VERSYM values mismatch: {versyms!r}")
        need_off = d52_file_offset(elf, tags[0x6FFFFFFE][0], 32, label)
        vn_version, vn_count, file_name, aux_delta, vn_next = struct.unpack_from("<HHIII", elf, need_off)
        aux = need_off + aux_delta
        vna_hash, vna_flags, vna_other, name_offset, vna_next = struct.unpack_from("<IHHII", elf, aux)
        strtab_off = d52_file_offset(elf, tags[5][0], tags[10][0], label)
        def cstr(offset):
            end = elf.index(b"\0", strtab_off + offset)
            return elf[strtab_off + offset:end]
        if (vn_version, vn_count, cstr(file_name), aux_delta, vn_next) != (1, 1, b"AERAVERS.SO", 16, 0):
            raise SystemExit(f"FAIL: {label} Verneed header mismatch")
        if (vna_hash, vna_flags, vna_other, cstr(name_offset), vna_next) != (elf_hash(required_name), 0, 2, required_name, 0):
            raise SystemExit(f"FAIL: {label} Vernaux exact name/hash/index mismatch")

    dep_alias = b"AERAVERSSO "
    if display_short_name(dep_alias) != b"AERAVERS.SO":
        raise SystemExit("FAIL: AERAVERS.SO FAT 8.3 alias does not resolve to the required VFS path")
    if dep_alias not in entries or display_short_name(dep_alias) != b"AERAVERS.SO":
        raise SystemExit("FAIL: FAT32 root directory does not expose /AERAVERS.SO")
    dep = loaded[dep_alias]
    dep_tags = dynamic_tags(dep, "AERAVERS.SO")
    if (dep_tags.get(12) != [0x1120] or dep_tags.get(25) != [0x3000]
            or dep_tags.get(27) != [8] or dep_tags.get(13) != [0x1160]
            or dep_tags.get(26) != [0x3008] or dep_tags.get(28) != [8]):
        raise SystemExit("FAIL: AERAVERS.SO D53 DT_INIT/DT_FINI and lifecycle-array tags mismatch")
    if dep_tags.get(7) != [0x1A40] or dep_tags.get(8) != [48] or dep_tags.get(9) != [24]:
        raise SystemExit("FAIL: AERAVERS.SO D53 RELATIVE relocation tags mismatch")
    dep_rela_off = d52_file_offset(dep, 0x1A40, 48, "AERAVERS.SO")
    if (struct.unpack_from("<QQq", dep, dep_rela_off) != (0x3000, 8, 0x1100)
            or struct.unpack_from("<QQq", dep, dep_rela_off + 24) != (0x3008, 8, 0x1140)):
        raise SystemExit("FAIL: AERAVERS.SO init/fini-array RELATIVE relocations mismatch")
    dep_array_off = d52_file_offset(dep, 0x3000, 8, "AERAVERS.SO")
    if u64(dep, dep_array_off) != 0x1100:
        raise SystemExit("FAIL: AERAVERS.SO pre-relocation constructor pointer mismatch")
    dep_fini_array_off = d52_file_offset(dep, 0x3008, 8, "AERAVERS.SO")
    if u64(dep, dep_fini_array_off) != 0x1140:
        raise SystemExit("FAIL: AERAVERS.SO pre-relocation finalizer pointer mismatch")
    fini_main = loaded[b"D53FINI ELF"]
    fini_main_tags = dynamic_tags(fini_main, "D53FINI.ELF")
    if (fini_main_tags.get(1) != [1] or fini_main_tags.get(13) != [0x00401440]
            or fini_main_tags.get(25) != [0x00402020] or fini_main_tags.get(27) != [8]
            or fini_main_tags.get(26) != [0x00402028] or fini_main_tags.get(28) != [8]):
        raise SystemExit("FAIL: D53FINI.ELF DT_NEEDED/direct-fini/init-array/fini-array tags mismatch")
    fini_strtab_off = d52_file_offset(fini_main, fini_main_tags[5][0], fini_main_tags[10][0], "D53FINI.ELF")
    if fini_main[fini_strtab_off + 1:fini_strtab_off + 12] != b"AERAVERS.SO":
        raise SystemExit("FAIL: D53FINI.ELF DT_NEEDED does not resolve the AERAVERS.SO fixture")
    main_init_array_off = d52_file_offset(fini_main, 0x00402020, 8, "D53FINI.ELF")
    main_fini_array_off = d52_file_offset(fini_main, 0x00402028, 8, "D53FINI.ELF")
    if (u64(fini_main, main_init_array_off) != 0x00401400
            or u64(fini_main, main_fini_array_off) != 0x00401420):
        raise SystemExit("FAIL: D53FINI.ELF lifecycle array callback pointers mismatch")
    main_load_flags = []
    for index in range(u16(fini_main, 56)):
        ph_at = u64(fini_main, 32) + index * 56
        if u32(fini_main, ph_at) == 1:
            flags = u32(fini_main, ph_at + 4)
            if flags & 3 == 3:
                raise SystemExit("FAIL: D53FINI.ELF violates W^X in a PT_LOAD segment")
            main_load_flags.append(flags)
    if 5 not in main_load_flags or 6 not in main_load_flags:
        raise SystemExit("FAIL: D53FINI.ELF must retain distinct RX and RW PT_LOAD segments")
    if b"D53FINI ELF" not in entries or display_short_name(b"D53FINI ELF") != b"D53FINI.ELF":
        raise SystemExit("FAIL: FAT32 root does not expose /D53FINI.ELF")
    if b"AERA D54 finalizer mappings immutable PASS\n" not in fini_main:
        raise SystemExit("FAIL: D53FINI.ELF does not contain the D54 protected-mapping guest probes")
    if b"AERA D55 deliberate finalizer fault injected\n" not in interpreter:
        raise SystemExit("FAIL: AERALD.SO does not contain the D55 deliberate finalizer-fault injection")
    if dep_tags.get(0x6FFFFFF0) != [0x19C8] or dep_tags.get(0x6FFFFFFC) != [0x19D0] or dep_tags.get(0x6FFFFFFD) != [2]:
        raise SystemExit("FAIL: AERAVERS.SO GNU VERDEF/VERSYM dynamic tags mismatch")
    dep_hash_off = d52_file_offset(dep, dep_tags[4][0], 24, "AERAVERS.SO")
    if struct.unpack_from("<II", dep, dep_hash_off) != (1, 3):
        raise SystemExit("FAIL: AERAVERS.SO DT_HASH symbol count mismatch")
    dep_symtab_off = d52_file_offset(dep, dep_tags[6][0], 72, "AERAVERS.SO")
    dep_versym_off = d52_file_offset(dep, dep_tags[0x6FFFFFF0][0], 6, "AERAVERS.SO")
    if dep_symtab_off < dep_versym_off + 6 and dep_versym_off < dep_symtab_off + 72:
        raise SystemExit("FAIL: AERAVERS.SO DT_VERSYM overlaps the complete DT_SYMTAB range")
    dep_strtab_off = d52_file_offset(dep, dep_tags[5][0], dep_tags[10][0], "AERAVERS.SO")
    for index, expected_value in ((1, 0x1000), (2, 0x1010)):
        sym_off = dep_symtab_off + index * 24
        name_offset = u32(dep, sym_off)
        name_end = dep.index(b"\0", dep_strtab_off + name_offset)
        if dep[dep_strtab_off + name_offset:name_end] != b"aera_version_probe" or dep[sym_off + 4] != 0x12 or u16(dep, sym_off + 6) != 1 or u64(dep, sym_off + 8) != expected_value:
            raise SystemExit("FAIL: AERAVERS.SO versioned function symbol entry mismatch")
    dep_vs_off = dep_versym_off
    if struct.unpack_from("<HHH", dep, dep_vs_off) != (0, 0x8002, 3):
        raise SystemExit("FAIL: AERAVERS.SO must expose hidden VER_1 and default VER_2 symbol versions")
    dep_str_off = d52_file_offset(dep, dep_tags[5][0], dep_tags[10][0], "AERAVERS.SO")
    for index, (record_off, expected_index, expected_name, expected_next) in enumerate((
        (0x19D0, 2, b"VER_1", 20), (0x19E4, 3, b"VER_2", 0),
    )):
        verdef_off = d52_file_offset(dep, record_off, 20, "AERAVERS.SO")
        version, flags, ndx, count, hash_value, aux_delta, next_delta = struct.unpack_from("<HHHHIII", dep, verdef_off)
        aux_off = verdef_off + aux_delta
        name_offset, aux_next = struct.unpack_from("<II", dep, aux_off)
        name_end = dep.index(b"\0", dep_str_off + name_offset)
        version_name = dep[dep_str_off + name_offset:name_end]
        if (version, flags, ndx, count, hash_value, next_delta, aux_next, version_name) != (
            1, 0, expected_index, 1, elf_hash(expected_name), expected_next, 0, expected_name
        ):
            raise SystemExit(f"FAIL: AERAVERS.SO Verdef record {index} mismatch")

    if persisted == WRITE_EXPECTED:
        print("[HOST-DISK] PASS: L3-B WRITE.TXT payload remains persisted after QEMU shutdown.")
    else:
        print("[HOST-DISK] PASS: initial WRITE.TXT fixture is intact (post-QEMU run must verify the persisted payload).")
    print("[HOST-DISK] PASS: VFS-backed L2-B ELF bytes and FAT32 cluster chain match the source fixture.")
    print("[HOST-DISK] PASS: D45 PT_DYNAMIC main/interpreter and D50 main/dependency ELF bytes and FAT32 chains match source fixtures.")
    print("[HOST-DISK] PASS: D53 interpreter-owned finalizer stack is covered by a separate RW PT_LOAD; interpreter W^X preserved.")
    print("[HOST-DISK] PASS: D50 second dependency RELATIVE/GLOB_DAT/JUMP_SLOT records and writable target segment verified.")
    print("[HOST-DISK] PASS: D50 GNU-hash-only AERASEC.SO and D49 dual-hash regression metadata verified.")
    print("[HOST-DISK] PASS: D52 main/bad-main VERNEED records, exact version hashes, dependency VERDEF records, hidden/default VERSYM flags and FAT32 chains verified.")
    print("[HOST-DISK] PASS: /AERAVERS.SO root-directory 8.3 alias resolves to the exact VFS pathname.")
    print("[HOST-DISK] PASS: D53 dependency direct/array init and fini tags, both RELATIVE array relocations, main init/fini arrays, reverse-order fixture pointers and W^X PT_LOAD metadata verified.")
    print("[HOST-DISK] PASS: D54 protected-mapping probes are present in D53FINI.ELF; D55 finalizer-fault injection is present in AERALD.SO.")

if __name__ == "__main__":
    main()
