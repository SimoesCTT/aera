#!/usr/bin/env python3
"""Create the deterministic GPT/FAT32 disk used by the inherited D45-D50 and D52 ELF QEMU gates.

This is host-side test-fixture tooling. It does not modify the source tree's
boot ISO or any user-provided disk image.
"""
from __future__ import annotations

import argparse
import os
import struct
import uuid
import zlib
from pathlib import Path

SECTOR = 512
DISK_SECTORS = 1_048_576  # 512 MiB
PARTITION_FIRST = 2_048
PARTITION_SECTORS = 1_044_480
PARTITION_LAST = PARTITION_FIRST + PARTITION_SECTORS - 1
ENTRY_COUNT = 128
ENTRY_SIZE = 128
ENTRY_SECTORS = ENTRY_COUNT * ENTRY_SIZE // SECTOR
RESERVED = 32
FAT_COUNT = 2
SECTORS_PER_FAT = 1_018
SECTORS_PER_CLUSTER = 8
FIRST_DATA = RESERVED + FAT_COUNT * SECTORS_PER_FAT
CLUSTER_COUNT = (PARTITION_SECTORS - FIRST_DATA) // SECTORS_PER_CLUSTER

ESP_GUID_ON_DISK = bytes.fromhex("28732ac11ff8d211ba4b00a0c93ec93b")


def put_at(fp, offset: int, data: bytes) -> None:
    fp.seek(offset)
    fp.write(data)


def gpt_header(current: int, backup: int, entries_lba: int, entries_crc: int,
               disk_guid: bytes, first_usable: int, last_usable: int) -> bytes:
    h = bytearray(SECTOR)
    h[0:8] = b"EFI PART"
    struct.pack_into("<IIII", h, 8, 0x00010000, 92, 0, 0)
    struct.pack_into("<QQQQ", h, 24, current, backup, first_usable, last_usable)
    h[56:72] = disk_guid
    struct.pack_into("<QIII", h, 72, entries_lba, ENTRY_COUNT, ENTRY_SIZE, entries_crc)
    struct.pack_into("<I", h, 16, zlib.crc32(h[:92]) & 0xFFFFFFFF)
    return bytes(h)


def short_checksum(name: bytes) -> int:
    value = 0
    for byte in name:
        value = (((value & 1) << 7) | (value >> 1))
        value = (value + byte) & 0xFF
    return value


def short_entry(name: bytes, cluster: int, size: int) -> bytes:
    e = bytearray(32)
    e[0:11] = name
    e[11] = 0x20
    struct.pack_into("<H", e, 20, (cluster >> 16) & 0xFFFF)
    struct.pack_into("<H", e, 26, cluster & 0xFFFF)
    struct.pack_into("<I", e, 28, size)
    return bytes(e)


def lfn_entries(name: str, alias: bytes) -> list[bytes]:
    units = list(name.encode("utf-16le"))
    words = list(struct.unpack("<" + "H" * (len(units) // 2), bytes(units)))
    words.append(0)
    total = (len(words) + 12) // 13
    words.extend([0xFFFF] * (total * 13 - len(words)))
    positions = (1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30)
    result = []
    checksum = short_checksum(alias)
    for sequence in range(total, 0, -1):
        entry = bytearray(32)
        entry[0] = sequence | (0x40 if sequence == total else 0)
        entry[11] = 0x0F
        entry[12] = 0
        entry[13] = checksum
        entry[26:28] = b"\0\0"
        chunk = words[(sequence - 1) * 13:sequence * 13]
        for pos, word in zip(positions, chunk):
            struct.pack_into("<H", entry, pos, word)
        result.append(bytes(entry))
    return result


def build_l2b_child_elf() -> bytes:
    """Wrap the checked-in L2-B child machine code as the kernel ELF loader does."""
    code = (Path(__file__).resolve().parent / "linux-l2-b-child.bin").read_bytes()
    if len(code) > 0x800:
        raise SystemExit("L2-B child fixture exceeds its ELF PT_LOAD window")
    image = bytearray(0x1800)
    image[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", image, 16,
                     2, 62, 1, 0x00400000, 64, 0, 0,
                     64, 56, 1, 0, 0, 0)
    struct.pack_into("<IIQQQQQQ", image, 64,
                     1, 5, 0x1000, 0x00400000, 0,
                     len(code), 0x800, 0x1000)
    image[0x1000:0x1000 + len(code)] = code
    return bytes(image)



def build_d45_main_elf() -> bytes:
    code = (Path(__file__).resolve().parent / "linux-l3-d45-main.bin").read_bytes()
    image = bytearray(0x2000)
    interp = b"/AERALD.SO\0"
    image[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", image, 16, 2, 62, 1, 0x00401000,
                     64, 0, 0, 64, 56, 3, 0, 0, 0)
    # PT_LOAD contains the ELF/program headers, PT_INTERP and PT_DYNAMIC.
    struct.pack_into("<IIQQQQQQ", image, 64, 1, 5, 0, 0x00400000, 0,
                     len(image), len(image), 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 120, 3, 4, 0x200, 0, 0,
                     len(interp), len(interp), 1)
    struct.pack_into("<IIQQQQQQ", image, 176, 2, 4, 0x300, 0x00400300, 0,
                     16, 16, 8)
    image[0x200:0x200 + len(interp)] = interp
    struct.pack_into("<QQ", image, 0x300, 0, 0)  # DT_NULL: no main-image relocations.
    if len(code) > 0x1000:
        raise SystemExit("D45 main fixture exceeds its executable segment")
    image[0x1000:0x1000 + len(code)] = code
    return bytes(image)


def build_d45_interpreter_elf() -> bytes:
    code = (Path(__file__).resolve().parent / "linux-l3-d45-interpreter.bin").read_bytes()
    image = bytearray(0x4000)
    image[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", image, 16, 3, 62, 1, 0x1000,
                     64, 0, 0, 64, 56, 4, 0, 0, 0)
    # RX code/header segment, R dynamic metadata/RELA segment, RW relocation target.
    struct.pack_into("<IIQQQQQQ", image, 64, 1, 5, 0, 0, 0,
                     0x2000, 0x2000, 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 120, 1, 4, 0x2000, 0x2000, 0,
                     0x1000, 0x1000, 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 176, 1, 6, 0x3000, 0x3000, 0,
                     0x1000, 0x5000, 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 232, 2, 4, 0x2000, 0x2000, 0,
                     64, 64, 8)
    # PT_DYNAMIC: DT_RELA=0x2100, DT_RELASZ=24, DT_RELAENT=24, DT_NULL.
    struct.pack_into("<QQQQQQQQ", image, 0x2000,
                     7, 0x2100, 8, 24, 9, 24, 0, 0)
    # One symbol-free R_X86_64_RELATIVE: *(base+0x3000) = base + 0x1234.
    struct.pack_into("<QQq", image, 0x2100, 0x3000, 8, 0x1234)
    if len(code) > 0x1000:
        raise SystemExit("D45 interpreter fixture exceeds its executable segment")
    image[0x1000:0x1000 + len(code)] = code
    return bytes(image)


def build_d53_fini_main_elf() -> bytes:
    code = (Path(__file__).resolve().parent / "linux-l3-d53-fini-main.bin").read_bytes()
    image = bytearray(0x3000)
    interp = b"/AERALD.SO\0"
    image[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", image, 16, 2, 62, 1, 0x00401000,
                     64, 0, 0, 64, 56, 4, 0, 0, 0)
    # Separate RX code and RW dynamic/lifecycle data preserve W^X.
    struct.pack_into("<IIQQQQQQ", image, 64, 1, 5, 0, 0x00400000, 0,
                     0x2000, 0x2000, 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 120, 1, 6, 0x2000, 0x00402000, 0,
                     0x1000, 0x1000, 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 176, 3, 4, 0x200, 0, 0,
                     len(interp), len(interp), 1)
    strings = b"\0AERAVERS.SO\0"
    dynamic = [
        (1, 1),                         # DT_NEEDED AERAVERS.SO
        (4, 0x00402360),                # DT_HASH: one null symbol
        (5, 0x00402300),                # DT_STRTAB
        (6, 0x00402340),                # DT_SYMTAB
        (10, len(strings)),             # DT_STRSZ
        (11, 24),                       # DT_SYMENT
        (13, 0x00401440),                # DT_FINI
        (25, 0x00402020), (27, 8),      # DT_INIT_ARRAY
        (26, 0x00402028), (28, 8),      # DT_FINI_ARRAY
        (0, 0),
    ]
    struct.pack_into("<IIQQQQQQ", image, 232, 2, 6, 0x2100, 0x00402100, 0,
                     len(dynamic) * 16, len(dynamic) * 16, 8)
    image[0x200:0x200 + len(interp)] = interp
    for index, pair in enumerate(dynamic):
        struct.pack_into("<QQ", image, 0x2100 + index * 16, *pair)
    image[0x2300:0x2300 + len(strings)] = strings
    struct.pack_into("<IBBHQQ", image, 0x2340, 0, 0, 0, 0, 0, 0)
    struct.pack_into("<IIII", image, 0x2360, 1, 1, 0, 0)
    struct.pack_into("<QQ", image, 0x2020, 0x00401400, 0x00401420)
    if len(code) > 0x1000:
        raise SystemExit("D53 finalizer main fixture exceeds its executable segment")
    image[0x1000:0x1000 + len(code)] = code
    return bytes(image)



def build_d46_main_elf() -> bytes:
    code = (Path(__file__).resolve().parent / "linux-l3-d46-main.bin").read_bytes()
    image = bytearray(0x3000)
    interp = b"/AERALD.SO\0"
    image[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", image, 16, 2, 62, 1, 0x00401000, 64, 0, 0, 64, 56, 4, 0, 0, 0)
    struct.pack_into("<IIQQQQQQ", image, 64, 1, 5, 0, 0x00400000, 0, 0x2000, 0x2000, 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 120, 1, 6, 0x2000, 0x00402000, 0, 0x1000, 0x1000, 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 176, 3, 4, 0x200, 0, 0, len(interp), len(interp), 1)
    struct.pack_into("<IIQQQQQQ", image, 232, 2, 4, 0x2100, 0x00402100, 0, 176, 176, 8)
    image[0x200:0x200 + len(interp)] = interp
    # Two independent DT_NEEDED roots; the graph loader also deduplicates
    # transitive references and rejects active-ancestry cycles.
    dynamic = [(1, 1), (1, 12), (4, 0x00402300), (5, 0x00402340), (6, 0x00402380),
               (7, 0x00402200), (8, 48), (9, 24), (10, 38), (11, 24), (0, 0)]
    for i, pair in enumerate(dynamic): struct.pack_into("<QQ", image, 0x2100 + i * 16, *pair)
    struct.pack_into("<QQq", image, 0x2200, 0x00402000, (1 << 32) | 6, 0)
    struct.pack_into("<QQq", image, 0x2218, 0x00402008, (1 << 32) | 7, 0)
    struct.pack_into("<IIII", image, 0x2300, 1, 2, 1, 0)
    strings = b"\0AERALIB.SO\0AERASEC.SO\0aera_dep_probe\0"
    image[0x2340:0x2340 + len(strings)] = strings
    # ELF64 symbol: st_name=23, STB_GLOBAL|STT_FUNC, undefined in main.
    struct.pack_into("<IBBHQQ", image, 0x2398, 23, 0x12, 0, 0, 0, 0)
    if len(code) > 0x1000: raise SystemExit("D46 main code exceeds RX segment")
    image[0x1000:0x1000 + len(code)] = code
    return bytes(image)


def build_d46_dependency_elf() -> bytes:
    code = (Path(__file__).resolve().parent / "linux-l3-d47-dependency1.bin").read_bytes()
    image = bytearray(0x2000)
    image[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", image, 16, 3, 62, 1, 0x1000, 64, 0, 0, 64, 56, 2, 0, 0, 0)
    struct.pack_into("<IIQQQQQQ", image, 64, 1, 5, 0, 0, 0, 0x2000, 0x2000, 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 120, 2, 4, 0x1800, 0x1800, 0, 112, 112, 8)
    dynamic = [(4, 0x1900), (5, 0x1940), (6, 0x1980), (10, 16), (11, 24),
               (0x6ffffef5, 0x1A00), (0, 0)]
    for i, pair in enumerate(dynamic): struct.pack_into("<QQ", image, 0x1800 + i * 16, *pair)
    struct.pack_into("<IIII", image, 0x1900, 1, 2, 1, 0)
    strings = b"\0aera_dep_probe\0"
    image[0x1940:0x1940 + len(strings)] = strings
    struct.pack_into("<IBBHQQ", image, 0x1998, 1, 0x12, 0, 1, 0x1000, 0)
    _write_gnu_hash(image, 0x1A00, {1: b"aera_dep_probe"}, 2, 1)
    if len(code) > 0x800: raise SystemExit("D46 dependency code exceeds RX fixture window")
    image[0x1000:0x1000 + len(code)] = code
    return bytes(image)

def _gnu_hash(name: bytes) -> int:
    value = 5381
    for byte in name:
        value = ((value * 33) + byte) & 0xFFFFFFFF
    return value


def _write_gnu_hash(image: bytearray, offset: int, names_by_symbol: dict[int, bytes],
                    symbol_count: int, symbol_offset: int) -> None:
    # Bounded one-bucket GNU hash fixture. Undefined symbols before
    # symbol_offset remain in .dynsym but are intentionally not indexed.
    bucket_count = 1
    bloom_count = 1
    bloom_shift = 5
    hashes = [(index, _gnu_hash(name)) for index, name in sorted(names_by_symbol.items())]
    struct.pack_into("<IIII", image, offset, bucket_count, symbol_offset, bloom_count, bloom_shift)
    bloom = 0
    for _, value in hashes:
        bloom |= 1 << (value % 64)
        bloom |= 1 << ((value >> bloom_shift) % 64)
    struct.pack_into("<Q", image, offset + 16, bloom)
    bucket = hashes[0][0] if hashes else 0
    struct.pack_into("<I", image, offset + 24, bucket)
    for i, (symbol_index, value) in enumerate(hashes):
        terminal = i == len(hashes) - 1
        struct.pack_into("<I", image, offset + 28 + (symbol_index - symbol_offset) * 4,
                         value | (1 if terminal else 0))


def build_d50_main_elf() -> bytes:
    code = (Path(__file__).resolve().parent / "linux-l3-d50-main.bin").read_bytes()
    image = bytearray(0x3000)
    interp = b"/AERALD.SO\0"
    image[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", image, 16, 2, 62, 1, 0x00401000, 64, 0, 0, 64, 56, 4, 0, 0, 0)
    struct.pack_into("<IIQQQQQQ", image, 64, 1, 5, 0, 0x00400000, 0, 0x2000, 0x2000, 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 120, 1, 6, 0x2000, 0x00402000, 0, 0x1000, 0x1000, 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 176, 3, 4, 0x200, 0, 0, len(interp), len(interp), 1)
    struct.pack_into("<IIQQQQQQ", image, 232, 2, 4, 0x2100, 0x00402100, 0, 192, 192, 8)
    image[0x200:0x200 + len(interp)] = interp
    dynamic = [(1, 1), (1, 12), (4, 0x00402300), (5, 0x00402340), (6, 0x00402380),
               (7, 0x00402200), (8, 72), (9, 24), (10, 54), (11, 24),
               (0x6ffffef5, 0x00402400), (0, 0)]
    for i, pair in enumerate(dynamic): struct.pack_into("<QQ", image, 0x2100 + i * 16, *pair)
    struct.pack_into("<QQq", image, 0x2200, 0x00402000, (1 << 32) | 6, 0)
    struct.pack_into("<QQq", image, 0x2218, 0x00402008, (1 << 32) | 7, 0)
    struct.pack_into("<QQq", image, 0x2230, 0x00402010, (2 << 32) | 7, 0)
    struct.pack_into("<IIII", image, 0x2300, 1, 3, 1, 0)
    strings = b"\0AERALIB.SO\0AERASEC.SO\0aera_dep_probe\0aera_dep_probe2\0"
    image[0x2340:0x2340 + len(strings)] = strings
    struct.pack_into("<IBBHQQ", image, 0x2398, 23, 0x12, 0, 0, 0, 0)
    struct.pack_into("<IBBHQQ", image, 0x23B0, 38, 0x12, 0, 0, 0, 0)
    _write_gnu_hash(image, 0x2400, {}, 3, 3)
    if len(code) > 0x1000: raise SystemExit("D48 main code exceeds RX segment")
    image[0x1000:0x1000 + len(code)] = code
    return bytes(image)


def build_d50_second_dependency_elf() -> bytes:
    code = (Path(__file__).resolve().parent / "linux-l3-d50-dependency2.bin").read_bytes()
    image = bytearray(0x3000)
    image[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", image, 16, 3, 62, 1, 0x1000, 64, 0, 0, 64, 56, 3, 0, 0, 0)
    # RX text/dynamic metadata, then a separate RW relocation target segment.
    struct.pack_into("<IIQQQQQQ", image, 64, 1, 5, 0, 0, 0, 0x2000, 0x2000, 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 120, 1, 6, 0x2000, 0x3000, 0, 0x1000, 0x1000, 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 176, 2, 4, 0x1800, 0x1800, 0, 192, 192, 8)
    dynamic = [(1, 1), (5, 0x1940), (6, 0x1980),
               (7, 0x1A00), (8, 72), (9, 24), (10, 43), (11, 24),
               (0x6ffffef5, 0x1B00), (0, 0)]
    for i, pair in enumerate(dynamic): struct.pack_into("<QQ", image, 0x1800 + i * 16, *pair)
    # D50: deliberately no DT_HASH tag/table; symbol count comes from GNU chains.
    strings = b"\0AERALIB.SO\0aera_dep_probe\0aera_dep_probe2\0"
    image[0x1940:0x1940 + len(strings)] = strings
    # Symbol 1: undefined AERALIB.SO function. Symbol 2: this object's export.
    struct.pack_into("<IBBHQQ", image, 0x1998, 12, 0x12, 0, 0, 0, 0)
    struct.pack_into("<IBBHQQ", image, 0x19B0, 27, 0x12, 0, 1, 0x1000, 0)
    struct.pack_into("<QQq", image, 0x1A00, 0x3000, (1 << 32) | 6, 0)
    struct.pack_into("<QQq", image, 0x1A18, 0x3008, (1 << 32) | 7, 0)
    struct.pack_into("<QQq", image, 0x1A30, 0x3010, 8, 0x1000)
    _write_gnu_hash(image, 0x1B00, {2: b"aera_dep_probe2"}, 3, 2)
    if len(code) > 0x800: raise SystemExit("D48 second dependency code exceeds RX fixture window")
    image[0x1000:0x1000 + len(code)] = code
    return bytes(image)



def _elf_version_hash(name: bytes) -> int:
    """SysV ELF hash used by GNU symbol-version Vernaux/Verdef records."""
    value = 0
    for byte in name:
        value = ((value << 4) + byte) & 0xFFFFFFFF
        high = value & 0xF0000000
        if high:
            value ^= high >> 24
        value &= ~high
    return value


def _build_d52_main_image(code_name: str, required_version: bytes, bad: bool) -> bytes:
    code = (Path(__file__).resolve().parent / code_name).read_bytes()
    image = bytearray(0x3000)
    interp = b"/AERALD.SO\0"
    image[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", image, 16, 2, 62, 1, 0x00401000,
                     64, 0, 0, 64, 56, 4, 0, 0, 0)
    struct.pack_into("<IIQQQQQQ", image, 64, 1, 5, 0, 0x00400000, 0,
                     0x2000, 0x2000, 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 120, 1, 6, 0x2000, 0x00402000, 0,
                     0x1000, 0x1000, 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 176, 3, 4, 0x200, 0, 0,
                     len(interp), len(interp), 1)

    strings = bytearray(b"\0AERAVERS.SO\0aera_version_probe\0")
    version_file_offset = 1
    symbol_name_offset = strings.index(b"aera_version_probe")
    version_name_offset = len(strings)
    strings.extend(required_version + b"\0")
    dynamic_tags = [
        (1, version_file_offset),
        (4, 0x00402300),
        (5, 0x00402340),
        (6, 0x004023A0),
        (10, len(strings)),
        (11, 24),
        (7, 0x00402200),
        (8, 24 if bad else 48),
        (9, 24),
        (0x6FFFFFF0, 0x00402400),
        (0x6FFFFFFE, 0x00402410),
        (0x6FFFFFFF, 1),
    ]
    if not bad:
        # Main constructor is dispatched after dependency constructors.
        dynamic_tags.extend([(25, 0x00402020), (27, 8)])
    dynamic_tags.append((0, 0))
    dynamic_size = len(dynamic_tags) * 16
    struct.pack_into("<IIQQQQQQ", image, 232, 2, 4, 0x2100, 0x00402100, 0,
                     dynamic_size, dynamic_size, 8)
    image[0x200:0x200 + len(interp)] = interp
    for index, pair in enumerate(dynamic_tags):
        struct.pack_into("<QQ", image, 0x2100 + index * 16, *pair)

    # Two imported references in the positive fixture: exact VER_1 and
    # unversioned. The negative fixture has only the deliberately absent version.
    if bad:
        struct.pack_into("<QQq", image, 0x2200, 0x00402000, (1 << 32) | 6, 0)
    else:
        struct.pack_into("<QQq", image, 0x2200, 0x00402000, (1 << 32) | 6, 0)
        struct.pack_into("<QQq", image, 0x2218, 0x00402008, (2 << 32) | 6, 0)
        struct.pack_into("<Q", image, 0x2020, 0x00401400)

    # SysV DT_HASH provides the bounded .dynsym count. The main image has no
    # hashable definitions; its imported symbols remain in the symbol table.
    symbol_count = 2 if bad else 3
    struct.pack_into("<" + "I" * (3 + symbol_count), image, 0x2300,
                     1, symbol_count, 0, *([0] * symbol_count))
    image[0x2340:0x2340 + len(strings)] = strings
    struct.pack_into("<IBBHQQ", image, 0x23A0 + 24, symbol_name_offset, 0x12, 0, 0, 0, 0)
    if not bad:
        struct.pack_into("<IBBHQQ", image, 0x23A0 + 48, symbol_name_offset, 0x12, 0, 0, 0, 0)
    versyms = [0, 2] if bad else [0, 2, 1]
    struct.pack_into("<" + "H" * len(versyms), image, 0x2400, *versyms)
    # Elf_Verneed + one Elf_Vernaux. vna_other=2 ties the import to the
    # exact name/hash pair retained from this record.
    struct.pack_into("<HHIII", image, 0x2410, 1, 1, version_file_offset, 16, 0)
    struct.pack_into("<IHHII", image, 0x2420, _elf_version_hash(required_version),
                     0, 2, version_name_offset, 0)
    if len(code) > 0x1000:
        raise SystemExit("D52 main fixture exceeds RX PT_LOAD window")
    image[0x1000:0x1000 + len(code)] = code
    return bytes(image)


def build_d52_main_elf() -> bytes:
    return _build_d52_main_image("linux-l3-d52-main.bin", b"VER_1", False)


def build_d52_bad_main_elf() -> bytes:
    return _build_d52_main_image("linux-l3-d52-bad-main.bin", b"VER_MISSING", True)


def build_d52_versioned_dependency_elf() -> bytes:
    code = (Path(__file__).resolve().parent / "linux-l3-d52-dependency.bin").read_bytes()
    image = bytearray(0x4000)
    image[0:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<HHIQQQIHHHHHH", image, 16, 3, 62, 1, 0x1000,
                     64, 0, 0, 64, 56, 3, 0, 0, 0)
    # Keep code/dynamic metadata RX and put the init-array slot in a separate
    # RW PT_LOAD so the loader's W^X and relocation-target rules remain intact.
    struct.pack_into("<IIQQQQQQ", image, 64, 1, 5, 0, 0, 0,
                     0x2000, 0x2000, 0x1000)
    struct.pack_into("<IIQQQQQQ", image, 120, 1, 6, 0x3000, 0x3000, 0,
                     0x1000, 0x1000, 0x1000)
    strings = b"\0aera_version_probe\0VER_1\0VER_2\0"
    symbol_name_offset = strings.index(b"aera_version_probe")
    ver1_offset = strings.index(b"VER_1")
    ver2_offset = strings.index(b"VER_2")
    dynamic = [
        (4, 0x1900), (5, 0x1940), (6, 0x1980),
        (10, len(strings)), (11, 24),
        (0x6FFFFFF0, 0x19C8), (0x6FFFFFFC, 0x19D0),
        (0x6FFFFFFD, 2),
        # D53: direct DT_INIT/init-array and DT_FINI/fini-array lifecycle.
        (12, 0x1120),
        (13, 0x1160),
        (7, 0x1A40), (8, 48), (9, 24),
        (25, 0x3000), (27, 8),
        (26, 0x3008), (28, 8),
        (0, 0),
    ]
    # The expanded lifecycle table now lives at 0x1700 so it cannot overlap
    # the existing SysV hash table at 0x1900.
    struct.pack_into("<IIQQQQQQ", image, 176, 2, 4, 0x1700, 0x1700, 0,
                     len(dynamic) * 16, len(dynamic) * 16, 8)
    for index, pair in enumerate(dynamic):
        struct.pack_into("<QQ", image, 0x1700 + index * 16, *pair)
    # One bucket; both same-name definitions are chained in dynsym order.
    struct.pack_into("<IIIIII", image, 0x1900, 1, 3, 1, 0, 2, 0)
    image[0x1940:0x1940 + len(strings)] = strings
    struct.pack_into("<IBBHQQ", image, 0x1980 + 24, symbol_name_offset, 0x12, 0, 1, 0x1000, 0)
    struct.pack_into("<IBBHQQ", image, 0x1980 + 48, symbol_name_offset, 0x12, 0, 1, 0x1010, 0)
    struct.pack_into("<HHH", image, 0x19C8, 0, 0x8002, 3)
    # Two Elf_Verdef records with out-of-line Verdaux entries.
    struct.pack_into("<HHHHIII", image, 0x19D0, 1, 0, 2, 1,
                     _elf_version_hash(b"VER_1"), 48, 20)
    struct.pack_into("<HHHHIII", image, 0x19E4, 1, 0, 3, 1,
                     _elf_version_hash(b"VER_2"), 36, 0)
    struct.pack_into("<II", image, 0x1A00, ver1_offset, 0)
    struct.pack_into("<II", image, 0x1A08, ver2_offset, 0)
    struct.pack_into("<QQq", image, 0x1A40, 0x3000, 8, 0x1100)
    struct.pack_into("<QQq", image, 0x1A58, 0x3008, 8, 0x1140)
    struct.pack_into("<Q", image, 0x3000, 0x1100)
    struct.pack_into("<Q", image, 0x3008, 0x1140)
    if len(code) > 0x1000:
        raise SystemExit("D52 versioned dependency code exceeds RX PT_LOAD window")
    image[0x1000:0x1000 + len(code)] = code
    return bytes(image)

def make_image(path: Path) -> None:
    if path.exists():
        raise SystemExit(f"Refusing to overwrite existing disk image: {path}")
    if CLUSTER_COUNT <= 65_525:
        raise SystemExit("Internal fixture geometry does not meet FAT32 cluster threshold")

    path.parent.mkdir(parents=True, exist_ok=True)
    flags = os.O_CREAT | os.O_EXCL | os.O_RDWR
    fd = os.open(path, flags, 0o644)
    try:
        with os.fdopen(fd, "w+b", buffering=0) as fp:
            fp.truncate(DISK_SECTORS * SECTOR)

            # Protective MBR.
            mbr = bytearray(SECTOR)
            mbr[446 + 4] = 0xEE
            struct.pack_into("<II", mbr, 446 + 8, 1, DISK_SECTORS - 1)
            mbr[510:512] = b"\x55\xaa"
            put_at(fp, 0, mbr)

            # Primary and backup GPT partition-entry arrays.
            entries = bytearray(ENTRY_COUNT * ENTRY_SIZE)
            e = memoryview(entries)[:ENTRY_SIZE]
            e[0:16] = ESP_GUID_ON_DISK
            e[16:32] = uuid.UUID("0aea0001-0000-4000-8000-000000000001").bytes_le
            struct.pack_into("<QQQ", e, 32, PARTITION_FIRST, PARTITION_LAST, 0)
            name = "AERA L3-D52 TEST".encode("utf-16le")
            e[56:56 + len(name)] = name
            entries_crc = zlib.crc32(entries) & 0xFFFFFFFF
            backup_entries_lba = DISK_SECTORS - 1 - ENTRY_SECTORS
            put_at(fp, 2 * SECTOR, entries)
            put_at(fp, backup_entries_lba * SECTOR, entries)
            disk_guid = uuid.UUID("0aea0002-0000-4000-8000-000000000002").bytes_le
            put_at(fp, SECTOR, gpt_header(1, DISK_SECTORS - 1, 2, entries_crc,
                                         disk_guid, 34, DISK_SECTORS - 34))
            put_at(fp, (DISK_SECTORS - 1) * SECTOR,
                   gpt_header(DISK_SECTORS - 1, 1, backup_entries_lba,
                              entries_crc, disk_guid, 34, DISK_SECTORS - 34))

            part_offset = PARTITION_FIRST * SECTOR

            # FAT32 BPB / boot sector.
            boot = bytearray(SECTOR)
            boot[0:3] = b"\xeb\x58\x90"
            boot[3:11] = b"AERAOS  "
            struct.pack_into("<HBHBHHBHHHII", boot, 11,
                             SECTOR, SECTORS_PER_CLUSTER, RESERVED, FAT_COUNT,
                             0, 0, 0xF8, 0, 63, 255, PARTITION_FIRST,
                             PARTITION_SECTORS)
            struct.pack_into("<IHHIHH", boot, 36, SECTORS_PER_FAT, 0, 0,
                             2, 1, 6)
            boot[64] = 0x80
            boot[66] = 0x29
            struct.pack_into("<I", boot, 67, 0xA3EA2026)
            boot[71:82] = b"AERA L3A   "
            boot[82:90] = b"FAT32   "
            boot[510:512] = b"\x55\xaa"
            put_at(fp, part_offset, boot)
            put_at(fp, part_offset + 6 * SECTOR, boot)

            # FAT32 FSInfo (primary and backup).
            fsinfo = bytearray(SECTOR)
            struct.pack_into("<I", fsinfo, 0, 0x41615252)
            struct.pack_into("<I", fsinfo, 484, 0x61417272)
            struct.pack_into("<I", fsinfo, 488, CLUSTER_COUNT - 33)
            struct.pack_into("<I", fsinfo, 492, 35)
            struct.pack_into("<I", fsinfo, 508, 0xAA550000)
            put_at(fp, part_offset + SECTOR, fsinfo)
            put_at(fp, part_offset + 7 * SECTOR, fsinfo)

            # Both FAT copies: root cluster 2; AERA.TXT, LFN and WRITE.TXT
            # use clusters 3..5; the static child uses 6->7, D45 main uses
            # 8->9, the interpreter uses 10..13, D48/D50 main and libraries
            # use 14..21, D52 main/bad-main use 22..27, and the 16KiB
            # versioned dependency uses 28->29->30->31. The D53 finalizer
            # executable uses 32->33->34. FSInfo reflects 33 allocated
            # clusters and points to cluster 35 as the next free.
            fat = bytearray(SECTORS_PER_FAT * SECTOR)
            struct.pack_into("<" + "I" * 35, fat, 0,
                             0x0FFFFFF8, 0x0FFFFFFF, 0x0FFFFFFF,
                             0x0FFFFFFF, 0x0FFFFFFF, 0x0FFFFFFF,
                             7, 0x0FFFFFFF, 9, 0x0FFFFFFF, 11, 12,
                             13, 0x0FFFFFFF, 15, 16, 0x0FFFFFFF,
                             18, 0x0FFFFFFF, 20, 21, 0x0FFFFFFF,
                             23, 24, 0x0FFFFFFF, 26, 27, 0x0FFFFFFF,
                             29, 30, 31, 0x0FFFFFFF,
                             33, 34, 0x0FFFFFFF)
            fat_start = part_offset + RESERVED * SECTOR
            for copy in range(FAT_COUNT):
                put_at(fp, fat_start + copy * SECTORS_PER_FAT * SECTOR, fat)

            # Root directory: short-name file, then LFN + short alias.
            alias = b"AERAL~1 TXT"
            directory = bytearray(SECTORS_PER_CLUSTER * SECTOR)
            cursor = 0
            first_name = b"AERA    TXT"
            directory[cursor:cursor + 32] = short_entry(
                first_name, 3, len(b"AERA FAT32 READ TEST OK\n"))
            cursor += 32
            for entry in lfn_entries("Aera Long Filename Read Test.txt", alias):
                directory[cursor:cursor + 32] = entry
                cursor += 32
            directory[cursor:cursor + 32] = short_entry(
                alias, 4, len(b"AERA LONG FILENAME TEST OK\n"))
            cursor += 32
            directory[cursor:cursor + 32] = short_entry(
                b"WRITE   TXT", 5, len(b"AERA FAT32 INIT FILE OK\n"))
            cursor += 32
            child_elf = build_l2b_child_elf()
            directory[cursor:cursor + 32] = short_entry(
                b"L2BCHLD ELF", 6, len(child_elf))
            cursor += 32
            main_elf = build_d45_main_elf()
            directory[cursor:cursor + 32] = short_entry(
                b"D45MAIN ELF", 8, len(main_elf))
            cursor += 32
            interpreter_elf = build_d45_interpreter_elf()
            directory[cursor:cursor + 32] = short_entry(
                b"AERALD  SO ", 10, len(interpreter_elf))
            cursor += 32
            d48_main = build_d50_main_elf()
            directory[cursor:cursor + 32] = short_entry(b"D48MAIN ELF", 14, len(d48_main))
            cursor += 32
            d46_dependency = build_d46_dependency_elf()
            directory[cursor:cursor + 32] = short_entry(b"AERALIB SO ", 17, len(d46_dependency))
            cursor += 32
            d48_second_dependency = build_d50_second_dependency_elf()
            directory[cursor:cursor + 32] = short_entry(b"AERASEC SO ", 19, len(d48_second_dependency))
            cursor += 32
            d52_main = build_d52_main_elf()
            directory[cursor:cursor + 32] = short_entry(b"D52MAIN ELF", 22, len(d52_main))
            cursor += 32
            d52_bad_main = build_d52_bad_main_elf()
            directory[cursor:cursor + 32] = short_entry(b"D52BAD  ELF", 25, len(d52_bad_main))
            cursor += 32
            d52_dependency = build_d52_versioned_dependency_elf()
            # FAT 8.3 stores the eight-byte basename immediately followed by
            # the three-byte extension. The correct alias for AERAVERS.SO is
            # b"AERAVERSSO "; inserting a separator space makes the extension
            # " SO" and prevents VFS lookup of /AERAVERS.SO.
            directory[cursor:cursor + 32] = short_entry(b"AERAVERSSO ", 28, len(d52_dependency))
            cursor += 32
            d53_fini_main = build_d53_fini_main_elf()
            directory[cursor:cursor + 32] = short_entry(b"D53FINI ELF", 32, len(d53_fini_main))
            data_start = part_offset + FIRST_DATA * SECTOR
            put_at(fp, data_start, directory)  # cluster 2: root directory
            put_at(fp, data_start + SECTORS_PER_CLUSTER * SECTOR,
                   b"AERA FAT32 READ TEST OK\n")  # cluster 3
            put_at(fp, data_start + 2 * SECTORS_PER_CLUSTER * SECTOR,
                   b"AERA LONG FILENAME TEST OK\n")  # cluster 4
            put_at(fp, data_start + 3 * SECTORS_PER_CLUSTER * SECTOR,
                   b"AERA FAT32 INIT FILE OK\n")  # cluster 5, fixed-size write target
            put_at(fp, data_start + 4 * SECTORS_PER_CLUSTER * SECTOR,
                   child_elf[:SECTORS_PER_CLUSTER * SECTOR])  # cluster 6
            put_at(fp, data_start + 5 * SECTORS_PER_CLUSTER * SECTOR,
                   child_elf[SECTORS_PER_CLUSTER * SECTOR:])  # cluster 7
            put_at(fp, data_start + 6 * SECTORS_PER_CLUSTER * SECTOR, main_elf[:SECTORS_PER_CLUSTER * SECTOR])  # cluster 8
            put_at(fp, data_start + 7 * SECTORS_PER_CLUSTER * SECTOR, main_elf[SECTORS_PER_CLUSTER * SECTOR:])  # cluster 9
            put_at(fp, data_start + 8 * SECTORS_PER_CLUSTER * SECTOR, interpreter_elf[:SECTORS_PER_CLUSTER * SECTOR])  # cluster 10
            put_at(fp, data_start + 9 * SECTORS_PER_CLUSTER * SECTOR, interpreter_elf[SECTORS_PER_CLUSTER * SECTOR:2 * SECTORS_PER_CLUSTER * SECTOR])  # cluster 11
            put_at(fp, data_start + 10 * SECTORS_PER_CLUSTER * SECTOR, interpreter_elf[2 * SECTORS_PER_CLUSTER * SECTOR:3 * SECTORS_PER_CLUSTER * SECTOR])  # cluster 12
            put_at(fp, data_start + 11 * SECTORS_PER_CLUSTER * SECTOR, interpreter_elf[3 * SECTORS_PER_CLUSTER * SECTOR:])  # cluster 13
            for i in range(3):
                put_at(fp, data_start + (12 + i) * SECTORS_PER_CLUSTER * SECTOR,
                       d48_main[i * SECTORS_PER_CLUSTER * SECTOR:(i + 1) * SECTORS_PER_CLUSTER * SECTOR])
            for i in range(2):
                put_at(fp, data_start + (15 + i) * SECTORS_PER_CLUSTER * SECTOR,
                       d46_dependency[i * SECTORS_PER_CLUSTER * SECTOR:(i + 1) * SECTORS_PER_CLUSTER * SECTOR])
            for i in range(3):
                put_at(fp, data_start + (17 + i) * SECTORS_PER_CLUSTER * SECTOR,
                       d48_second_dependency[i * SECTORS_PER_CLUSTER * SECTOR:(i + 1) * SECTORS_PER_CLUSTER * SECTOR])
            for i in range(3):
                put_at(fp, data_start + (20 + i) * SECTORS_PER_CLUSTER * SECTOR,
                       d52_main[i * SECTORS_PER_CLUSTER * SECTOR:(i + 1) * SECTORS_PER_CLUSTER * SECTOR])
            for i in range(3):
                put_at(fp, data_start + (23 + i) * SECTORS_PER_CLUSTER * SECTOR,
                       d52_bad_main[i * SECTORS_PER_CLUSTER * SECTOR:(i + 1) * SECTORS_PER_CLUSTER * SECTOR])
            for i in range(4):
                put_at(fp, data_start + (26 + i) * SECTORS_PER_CLUSTER * SECTOR,
                       d52_dependency[i * SECTORS_PER_CLUSTER * SECTOR:(i + 1) * SECTORS_PER_CLUSTER * SECTOR])
            for i in range(3):
                put_at(fp, data_start + (30 + i) * SECTORS_PER_CLUSTER * SECTOR,
                       d53_fini_main[i * SECTORS_PER_CLUSTER * SECTOR:(i + 1) * SECTORS_PER_CLUSTER * SECTOR])
            fp.flush()
            os.fsync(fp.fileno())
    except Exception:
        try:
            path.unlink()
        except OSError:
            pass
        raise

    print(f"Created {path} ({DISK_SECTORS * SECTOR // (1024 * 1024)} MiB sparse GPT/FAT32 test disk).")
    print(f"FAT32 geometry: {CLUSTER_COUNT} clusters, {SECTORS_PER_CLUSTER * SECTOR}-byte clusters.")
    print("VFS executable fixtures: inherited L2/L3/D45-D52 set plus /D53FINI.ELF (Ring-3 reverse-order finalizer fixture) and /AERAVERS.SO (D53 DT_INIT/DT_FINI plus init/fini arrays).")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    make_image(args.output)


if __name__ == "__main__":
    main()
