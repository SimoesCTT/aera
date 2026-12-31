//! Aera ELF64 executable loader.
//! Loads static ET_EXEC images and bounded PT_INTERP/ET_DYN images with RELATIVE relocations.

use crate::{
    address_space::{AddressSpace, UserPageFlags},
    hhdm, kprintln,
};
use core::sync::atomic::{AtomicBool, Ordering};

const PAGE: u64 = 4096;
const USER_LIMIT: u64 = 0x0000_8000_0000_0000;

const STACK_PAGE: u64 = 0x0080_1000;
const STACK_TOP: u64 = 0x0080_2000;
const STACK_WORDS: [u64; 6] = [0, 0, 0, 0, 0, 0];

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const PT_INTERP: u32 = 3;

const PF_X: u32 = 1;
const PF_W: u32 = 2;
const PF_R: u32 = 4;

const EHDR_SIZE: usize = 64;
const PHDR_SIZE: usize = 56;
const MAX_PHDRS: usize = 16;

struct ParsedElf {
    entry: u64,
    phoff: usize,
    phnum: usize,
    /// In-memory address of the program-header table when a PT_LOAD
    /// segment covers it in the file (the usual layout), for
    /// AT_PHDR; zero when it is not covered and AT_PHDR is omitted.
    phdr_address: u64,
}

#[derive(Clone, Copy)]
struct ProgramHeader {
    kind: u32,
    flags: u32,
    offset: u64,
    vaddr: u64,
    filesz: u64,
    memsz: u64,
    align: u64,
}

pub(crate) struct LoadedProgram {
    pub space: AddressSpace,
    pub entry: u64,
    pub stack_pointer: u64,
    pub segments: usize,
    pub code_frame: u64,
    /// Ring-3 lifecycle descriptor and interpreter finalizer entry for a
    /// dynamically linked Linux image. Both are absent for static images.
    pub lifecycle_manifest: Option<u64>,
    pub lifecycle_finalizer: Option<u64>,
}

fn u16_at(data: &[u8], at: usize) -> Result<u16, &'static str> {
    let b = data
        .get(at..at.checked_add(2).ok_or("ELF offset overflow")?)
        .ok_or("Truncated ELF field")?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(data: &[u8], at: usize) -> Result<u32, &'static str> {
    let b = data
        .get(at..at.checked_add(4).ok_or("ELF offset overflow")?)
        .ok_or("Truncated ELF field")?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn u64_at(data: &[u8], at: usize) -> Result<u64, &'static str> {
    let b = data
        .get(at..at.checked_add(8).ok_or("ELF offset overflow")?)
        .ok_or("Truncated ELF field")?;
    Ok(u64::from_le_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

fn read_phdr(image: &[u8], phoff: usize, index: usize) -> Result<ProgramHeader, &'static str> {
    let at = phoff
        .checked_add(index.checked_mul(PHDR_SIZE).ok_or("ELF table overflow")?)
        .ok_or("ELF table overflow")?;

    Ok(ProgramHeader {
        kind: u32_at(image, at)?,
        flags: u32_at(image, at + 4)?,
        offset: u64_at(image, at + 8)?,
        vaddr: u64_at(image, at + 16)?,
        filesz: u64_at(image, at + 32)?,
        memsz: u64_at(image, at + 40)?,
        align: u64_at(image, at + 48)?,
    })
}

fn page_ceil(value: u64) -> Result<u64, &'static str> {
    value
        .checked_add(PAGE - 1)
        .map(|v| v & !(PAGE - 1))
        .ok_or("ELF page range overflow")
}

fn page_range(ph: ProgramHeader) -> Result<(u64, u64), &'static str> {
    let end = ph
        .vaddr
        .checked_add(ph.memsz)
        .ok_or("ELF virtual range overflow")?;

    Ok((ph.vaddr & !(PAGE - 1), page_ceil(end)?))
}

fn validate_segment(image: &[u8], ph: ProgramHeader) -> Result<(), &'static str> {
    if ph.memsz == 0 || ph.filesz > ph.memsz {
        return Err("Invalid ELF segment sizes");
    }

    if ph.flags & !(PF_R | PF_W | PF_X) != 0 {
        return Err("Unsupported ELF segment flags");
    }

    if ph.flags & PF_R == 0 {
        return Err("Unreadable ELF segments are unsupported");
    }

    if ph.flags & PF_W != 0 && ph.flags & PF_X != 0 {
        return Err("ELF writable-executable segment rejected");
    }

    let file_end = ph
        .offset
        .checked_add(ph.filesz)
        .ok_or("ELF file range overflow")?;

    if file_end > image.len() as u64 {
        return Err("ELF segment extends beyond file");
    }

    let memory_end = ph
        .vaddr
        .checked_add(ph.memsz)
        .ok_or("ELF memory range overflow")?;

    if ph.vaddr < PAGE || memory_end > USER_LIMIT {
        return Err("ELF segment outside permitted user address range");
    }

    if ph.align > 1 {
        if !ph.align.is_power_of_two() || ph.vaddr % ph.align != ph.offset % ph.align {
            return Err("Invalid ELF segment alignment");
        }
    }

    let (start, end) = page_range(ph)?;

    if start < STACK_TOP && end > STACK_PAGE {
        return Err("ELF segment overlaps initial user stack");
    }

    Ok(())
}

fn parse(image: &[u8]) -> Result<ParsedElf, &'static str> {
    if image.len() < EHDR_SIZE {
        return Err("Truncated ELF header");
    }

    if image[0..4] != [0x7f, b'E', b'L', b'F'] {
        return Err("Invalid ELF magic");
    }

    if image[4] != 2 || image[5] != 1 || image[6] != 1 {
        return Err("ELF must be 64-bit little-endian version 1");
    }

    if u16_at(image, 16)? != 2 {
        return Err("Only static ELF ET_EXEC is supported");
    }

    if u16_at(image, 18)? != 62 {
        return Err("ELF architecture is not x86-64");
    }

    if u32_at(image, 20)? != 1
        || u16_at(image, 52)? as usize != EHDR_SIZE
        || u16_at(image, 54)? as usize != PHDR_SIZE
    {
        return Err("Invalid ELF header structure");
    }

    let entry = u64_at(image, 24)?;
    let phoff =
        usize::try_from(u64_at(image, 32)?).map_err(|_| "ELF program-header offset overflow")?;

    let phnum = u16_at(image, 56)? as usize;

    if phnum == 0 || phnum > MAX_PHDRS {
        return Err("Invalid ELF program-header count");
    }

    let table_size = phnum
        .checked_mul(PHDR_SIZE)
        .ok_or("ELF program-header table overflow")?;

    let table_end = phoff
        .checked_add(table_size)
        .ok_or("ELF program-header table overflow")?;

    if phoff < EHDR_SIZE || table_end > image.len() {
        return Err("ELF program-header table outside file");
    }

    let mut load_count = 0usize;
    let mut entry_is_executable = false;
    let mut phdr_address = 0u64;

    for i in 0..phnum {
        let ph = read_phdr(image, phoff, i)?;

        if ph.kind == PT_DYNAMIC || ph.kind == PT_INTERP {
            return Err("Dynamic ELF linking is not supported");
        }

        if ph.kind != PT_LOAD {
            continue;
        }

        validate_segment(image, ph)?;

        let (start, end) = page_range(ph)?;

        for j in 0..i {
            let previous = read_phdr(image, phoff, j)?;

            if previous.kind == PT_LOAD {
                let (old_start, old_end) = page_range(previous)?;

                if start < old_end && old_start < end {
                    return Err("Overlapping ELF load-segment pages");
                }
            }
        }

        let memory_end = ph.vaddr + ph.memsz;

        if ph.flags & PF_X != 0 && entry >= ph.vaddr && entry < memory_end {
            entry_is_executable = true;
        }

        if ph.offset <= phoff as u64
            && phoff as u64 + phnum as u64 * PHDR_SIZE as u64 <= ph.offset + ph.filesz
        {
            phdr_address = ph.vaddr + (phoff as u64 - ph.offset);
        }

        load_count += 1;
    }

    if load_count == 0 || !entry_is_executable {
        return Err("ELF entry is not inside an executable load segment");
    }

    Ok(ParsedElf {
        entry,
        phoff,
        phnum,
        phdr_address,
    })
}

fn load_segments(
    image: &[u8],
    parsed: &ParsedElf,
    space: &mut AddressSpace,
) -> Result<(usize, u64), &'static str> {
    let mut count = 0;
    let mut entry_code_frame = 0u64;

    for i in 0..parsed.phnum {
        let ph = read_phdr(image, parsed.phoff, i)?;

        if ph.kind != PT_LOAD {
            continue;
        }

        let (start, end) = page_range(ph)?;
        let file_end = ph.vaddr + ph.filesz;

        let mut page = start;

        while page < end {
            let frame = space.map_zeroed_user_page(
                page,
                UserPageFlags {
                    writable: ph.flags & PF_W != 0,
                    executable: ph.flags & PF_X != 0,
                },
            )?;

            let destination =
                hhdm::phys_to_virt(frame).ok_or("ELF destination frame has no HHDM mapping")?;
            if ph.flags & PF_X != 0
                && parsed.entry >= start
                && parsed.entry < end
                && page == (parsed.entry & !(PAGE - 1))
            {
                entry_code_frame = frame;
            }

            let copy_start = core::cmp::max(page, ph.vaddr);
            let copy_end = core::cmp::min(page + PAGE, file_end);

            if copy_start < copy_end {
                let source_offset = (ph.offset + copy_start - ph.vaddr) as usize;
                let destination_offset = (copy_start - page) as usize;
                let length = (copy_end - copy_start) as usize;

                unsafe {
                    core::ptr::copy_nonoverlapping(
                        image.as_ptr().add(source_offset),
                        destination.add(destination_offset),
                        length,
                    );
                }
            }

            // Uncopied memory remains zero from map_zeroed_user_page().
            page += PAGE;
        }

        count += 1;
    }

    if entry_code_frame == 0 {
        return Err("ELF entry point has no executable backing frame");
    }
    Ok((count, entry_code_frame))
}

pub(crate) fn load(image: &[u8]) -> Result<LoadedProgram, &'static str> {
    load_inner(image, None)
}

/// Load a static image for execve, packing argv/envp and the auxv
/// values this loader genuinely knows (AT_PHDR/AT_PHENT/AT_PHNUM
/// when the phdr table is mapped, AT_PAGESZ, AT_ENTRY) onto the
/// initial stack per the Linux x86-64 ABI (D74).
pub(crate) fn load_exec(
    image: &[u8],
    args: &aera_linux_abi::ExecArgs,
) -> Result<LoadedProgram, &'static str> {
    load_inner(image, Some(args))
}

fn load_inner(
    image: &[u8],
    exec_args: Option<&aera_linux_abi::ExecArgs>,
) -> Result<LoadedProgram, &'static str> {
    let parsed = parse(image)?;
    let mut space = AddressSpace::create_kernel()?;

    let result = (|| -> Result<(usize, u64, u64), &'static str> {
        let (segments, code_frame) = load_segments(image, &parsed, &mut space)?;

        let stack_frame = space.map_zeroed_user_page(
            STACK_PAGE,
            UserPageFlags {
                writable: true,
                executable: false,
            },
        )?;

        let stack =
            hhdm::phys_to_virt(stack_frame).ok_or("User stack frame has no HHDM mapping")?;

        let stack_pointer = match exec_args {
            Some(args) => {
                let page =
                    unsafe { core::slice::from_raw_parts_mut(stack, PAGE as usize) };
                let mut auxv = [(0u64, 0u64); 5];
                let mut auxv_len = 0usize;
                if parsed.phdr_address != 0 {
                    auxv[auxv_len] = (aera_linux_abi::LINUX_AT_PHDR, parsed.phdr_address);
                    auxv[auxv_len + 1] =
                        (aera_linux_abi::LINUX_AT_PHENT, PHDR_SIZE as u64);
                    auxv[auxv_len + 2] =
                        (aera_linux_abi::LINUX_AT_PHNUM, parsed.phnum as u64);
                    auxv_len += 3;
                }
                auxv[auxv_len] = (aera_linux_abi::LINUX_AT_PAGESZ, PAGE);
                auxv[auxv_len + 1] = (aera_linux_abi::LINUX_AT_ENTRY, parsed.entry);
                auxv_len += 2;
                aera_linux_abi::pack_exec_stack(
                    STACK_TOP,
                    args,
                    &auxv[..auxv_len],
                    aera_linux_abi::EXEC_STACK_RESERVE,
                    page,
                )
                .map_err(|_| "execve argument block exceeds the initial stack page")?
            }
            None => {
                let stack_bytes = core::mem::size_of_val(&STACK_WORDS);
                let stack_pointer = STACK_TOP - stack_bytes as u64;
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        STACK_WORDS.as_ptr(),
                        stack
                            .add((stack_pointer - STACK_PAGE) as usize)
                            .cast::<u64>(),
                        STACK_WORDS.len(),
                    );
                }
                stack_pointer
            }
        };

        Ok((segments, stack_pointer, code_frame))
    })();

    match result {
        Ok((segments, stack_pointer, code_frame)) => Ok(LoadedProgram {
            space,
            entry: parsed.entry,
            stack_pointer,
            segments,
            code_frame,
            lifecycle_manifest: None,
            lifecycle_finalizer: None,
        }),

        Err(error) => {
            if space.destroy().is_err() {
                return Err("ELF loading failed and address-space rollback failed");
            }
            Err(error)
        }
    }
}

pub(crate) fn create_test_process() -> Result<u64, &'static str> {
    let loaded = load(&TEST_ELF)?;
    let code_alias = match hhdm::phys_to_virt(loaded.code_frame) {
        Some(pointer) => pointer,
        None => {
            let mut failed_space = loaded.space;
            if failed_space.destroy().is_err() {
                return Err("ELF test code translation failed and cleanup failed");
            }
            return Err("ELF test code frame has no HHDM mapping");
        }
    };
    if let Err(error) = unsafe { crate::fpu::install_user_test_code(code_alias, 0x200) } {
        let mut failed_space = loaded.space;
        if failed_space.destroy().is_err() {
            return Err("ELF FPU test patch failed and address-space cleanup failed");
        }
        return Err(error);
    }

    let entry = loaded.entry;
    let stack_pointer = loaded.stack_pointer;
    let mut space_slot = Some(loaded.space);

    let creation = crate::process::with_process_manager(|manager| {
        manager.create(
            space_slot
                .take()
                .expect("ELF address-space ownership invariant"),
            entry,
            stack_pointer,
        )
    });

    match creation {
        Ok(Ok(pid)) => {
            kprintln!(
                "[ELF] PASS: ELF64 loaded: {} PT_LOAD segments, entry={:#x}, stack={:#x}.",
                loaded.segments,
                entry,
                stack_pointer
            );
            kprintln!("[ELF] PASS: Process PID {} created from ELF image.", pid);
            Ok(pid)
        }

        Ok(Err((mut failed_space, error))) => {
            if failed_space.destroy().is_err() {
                return Err("ELF process creation failed; cleanup also failed");
            }
            Err(error)
        }

        Err(error) => {
            if let Some(mut failed_space) = space_slot {
                if failed_space.destroy().is_err() {
                    return Err("ELF manager access failed; cleanup also failed");
                }
            }
            Err(error)
        }
    }
}

pub(crate) fn test_validation() -> Result<(), &'static str> {
    parse(&TEST_ELF)?;

    let mut bad_magic = TEST_ELF;
    bad_magic[0] = 0;

    if parse(&bad_magic).is_ok() {
        return Err("ELF parser accepted invalid magic");
    }

    let mut bad_permissions = TEST_ELF;
    bad_permissions[68] = 7;

    if parse(&bad_permissions).is_ok() {
        return Err("ELF parser accepted a W+X segment");
    }

    if parse(&TEST_ELF[..63]).is_ok() {
        return Err("ELF parser accepted a truncated header");
    }

    Ok(())
}

// Minimal static ELF64 executable used for actual QEMU process execution.
// It exercises Write, Yield, unknown syscall, EBADF, EFAULT and Exit.

const TEST_CODE: &[u8] = &[
    // FPU/SSE state is held across timer preemption, then checked again after Yield.
    0xBF, 0x11, 0x11, 0x11, 0x11, 0xBE, 0x01, 0x00, 0x00, 0x00, 0xE8, 0xF1, 0x01, 0x00, 0x00, 0xB9,
    0xFF, 0xFF, 0xFF, 0x03, 0xF3, 0x90, 0xFF, 0xC9, 0x75, 0xFA, 0xBF, 0x11, 0x11, 0x11, 0x11, 0xBE,
    0x01, 0x00, 0x00, 0x00, 0xE8, 0xF7, 0x01, 0x00, 0x00, 0xB8, 0x07, 0x00, 0x00, 0x00, 0xBF, 0x01,
    0x00, 0x00, 0x00, 0xBE, 0x00, 0x01, 0x40, 0x00, 0xBA, 0x2A, 0x00, 0x00, 0x00, 0xCD, 0x80, 0xB8,
    0x00, 0x00, 0x00, 0x00, 0xCD, 0x80, 0xBF, 0x11, 0x11, 0x11, 0x11, 0xBE, 0x01, 0x00, 0x00, 0x00,
    0x48, 0xB8, 0x20, 0x02, 0x40, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xD0, 0xB8, 0xEF, 0xBE, 0xAD,
    0xDE, 0xCD, 0x80, 0xB8, 0x07, 0x00, 0x00, 0x00, 0xBF, 0x09, 0x00, 0x00, 0x00, 0xBE, 0x00, 0x01,
    0x40, 0x00, 0xBA, 0x12, 0x00, 0x00, 0x00, 0xCD, 0x80, 0xB8, 0x07, 0x00, 0x00, 0x00, 0xBF, 0x01,
    0x00, 0x00, 0x00, 0xBE, 0x00, 0x00, 0x00, 0x90, 0xBA, 0x12, 0x00, 0x00, 0x00, 0xCD, 0x80, 0xB8,
    0x08, 0x00, 0x00, 0x00, 0xBF, 0x00, 0x00, 0x00, 0x00, 0xCD, 0x80,
];

const FPU_TEST_ROUTINES: &[u8] = &[
    0x66, 0x0F, 0x6E, 0xC7, 0x66, 0x0F, 0x70, 0xC0, 0x00, 0x85, 0xF6, 0x74, 0x03, 0xD9, 0xE8, 0xC3,
    0xD9, 0xEE, 0xC3, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90,
    0x66, 0x0F, 0x6E, 0xD7, 0x66, 0x0F, 0x70, 0xD2, 0x00, 0x66, 0x0F, 0x76, 0xD0, 0x66, 0x0F, 0xD7,
    0xC2, 0x3D, 0xFF, 0xFF, 0x00, 0x00, 0x75, 0x23, 0xDD, 0x54, 0x24, 0xF8, 0x85, 0xF6, 0x74, 0x12,
    0x48, 0xB8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF0, 0x3F, 0x48, 0x39, 0x44, 0x24, 0xF8, 0x75,
    0x0A, 0xC3, 0x48, 0x83, 0x7C, 0x24, 0xF8, 0x00, 0x75, 0x01, 0xC3, 0x0F, 0x0B,
];

const fn put16(out: &mut [u8], at: usize, value: u16) {
    out[at] = value as u8;
    out[at + 1] = (value >> 8) as u8;
}

const fn put32(out: &mut [u8], at: usize, value: u32) {
    let mut i = 0;
    while i < 4 {
        out[at + i] = (value >> (i * 8)) as u8;
        i += 1;
    }
}

const fn put64(out: &mut [u8], at: usize, value: u64) {
    let mut i = 0;
    while i < 8 {
        out[at + i] = (value >> (i * 8)) as u8;
        i += 1;
    }
}

const fn build_test_elf() -> [u8; 0x1268] {
    let mut out = [0u8; 0x1268];

    out[0] = 0x7f;
    out[1] = b'E';
    out[2] = b'L';
    out[3] = b'F';
    out[4] = 2;
    out[5] = 1;
    out[6] = 1;

    put16(&mut out, 16, 2);
    put16(&mut out, 18, 62);
    put32(&mut out, 20, 1);
    put64(&mut out, 24, 0x0040_0000);
    put64(&mut out, 32, 64);
    put16(&mut out, 52, 64);
    put16(&mut out, 54, 56);
    put16(&mut out, 56, 2);

    // Executable segment: RO/X.
    put32(&mut out, 64, PT_LOAD);
    put32(&mut out, 68, PF_R | PF_X);
    put64(&mut out, 72, 0x1000);
    put64(&mut out, 80, 0x0040_0000);
    put64(&mut out, 96, 0x260);
    put64(&mut out, 104, 0x300);
    put64(&mut out, 112, 0x1000);

    // Data segment: RW/NX.
    put32(&mut out, 120, PT_LOAD);
    put32(&mut out, 124, PF_R | PF_W);
    put64(&mut out, 128, 0x1260);
    put64(&mut out, 136, 0x0040_1000);
    put64(&mut out, 152, 8);
    put64(&mut out, 160, 0x100);
    put64(&mut out, 168, 1);

    let mut i = 0;
    while i < TEST_CODE.len() {
        out[0x1000 + i] = TEST_CODE[i];
        i += 1;
    }

    let message = b"AERA ABI write OK\nCPU extended-state PASS\n";
    i = 0;
    while i < message.len() {
        out[0x1100 + i] = message[i];
        i += 1;
    }

    i = 0;
    while i < FPU_TEST_ROUTINES.len() {
        out[0x1200 + i] = FPU_TEST_ROUTINES[i];
        i += 1;
    }

    out[0x1260] = 0xA3;
    out[0x1261] = 0xEA;
    out[0x1262] = 0x20;
    out[0x1263] = 0x26;
    out[0x1264] = 0xCA;
    out[0x1265] = 0xFE;
    out[0x1266] = 0xBE;
    out[0x1267] = 0xEF;

    out
}

static TEST_ELF: [u8; 0x1268] = build_test_elf();


// Static Linux x86-64 L2-A smoke image. It checks getpid, anonymous private
// mmap/munmap, mprotect, per-process FS-base TLS, brk growth/shrink, write and exit.
const fn build_linux_test_elf() -> [u8; 0x1200] {
    let mut out = [0u8; 0x1200];
    out[0] = 0x7f;
    out[1] = b'E';
    out[2] = b'L';
    out[3] = b'F';
    out[4] = 2;
    out[5] = 1;
    out[6] = 1;
    put16(&mut out, 16, 2);
    put16(&mut out, 18, 62);
    put32(&mut out, 20, 1);
    put64(&mut out, 24, 0x0040_0000);
    put64(&mut out, 32, 64);
    put16(&mut out, 52, 64);
    put16(&mut out, 54, 56);
    put16(&mut out, 56, 1);
    put32(&mut out, 64, PT_LOAD);
    put32(&mut out, 68, PF_R | PF_X);
    put64(&mut out, 72, 0x1000);
    put64(&mut out, 80, 0x0040_0000);
    put64(&mut out, 96, 0x200);
    put64(&mut out, 104, 0x200);
    put64(&mut out, 112, 0x1000);

    // Machine code assembled from doc/linux-l2-a-smoke.S.
    let code: [u8; 439] = [
        0xb8, 0x27, 0x00, 0x00, 0x00, 0x0f, 0x05, 0x48, 0x85, 0xc0, 0x0f, 0x84,
        0x3b, 0x01, 0x00, 0x00, 0xb8, 0x09, 0x00, 0x00, 0x00, 0x31, 0xff, 0xbe,
        0x00, 0x10, 0x00, 0x00, 0xba, 0x03, 0x00, 0x00, 0x00, 0x41, 0xba, 0x22,
        0x00, 0x00, 0x00, 0x49, 0xc7, 0xc0, 0xff, 0xff, 0xff, 0xff, 0x45, 0x31,
        0xc9, 0x0f, 0x05, 0x48, 0x85, 0xc0, 0x0f, 0x88, 0x0f, 0x01, 0x00, 0x00,
        0x49, 0x89, 0xc4, 0xb8, 0x9e, 0x00, 0x00, 0x00, 0xbf, 0x02, 0x10, 0x00,
        0x00, 0x4c, 0x89, 0xe6, 0x0f, 0x05, 0x48, 0x85, 0xc0, 0x0f, 0x85, 0xf4,
        0x00, 0x00, 0x00, 0xb8, 0x9e, 0x00, 0x00, 0x00, 0xbf, 0x03, 0x10, 0x00,
        0x00, 0x4c, 0x89, 0xe6, 0x0f, 0x05, 0x48, 0x85, 0xc0, 0x0f, 0x85, 0xdc,
        0x00, 0x00, 0x00, 0x4d, 0x39, 0x24, 0x24, 0x0f, 0x85, 0xd2, 0x00, 0x00,
        0x00, 0xb8, 0x9e, 0x00, 0x00, 0x00, 0xbf, 0x02, 0x10, 0x00, 0x00, 0x31,
        0xf6, 0x0f, 0x05, 0x48, 0x85, 0xc0, 0x0f, 0x85, 0xbb, 0x00, 0x00, 0x00,
        0xb8, 0x0a, 0x00, 0x00, 0x00, 0x4c, 0x89, 0xe7, 0xbe, 0x00, 0x10, 0x00,
        0x00, 0x31, 0xd2, 0x0f, 0x05, 0x48, 0x85, 0xc0, 0x0f, 0x85, 0xa1, 0x00,
        0x00, 0x00, 0xb8, 0x0a, 0x00, 0x00, 0x00, 0x4c, 0x89, 0xe7, 0xbe, 0x00,
        0x10, 0x00, 0x00, 0xba, 0x01, 0x00, 0x00, 0x00, 0x0f, 0x05, 0x48, 0x85,
        0xc0, 0x0f, 0x85, 0x84, 0x00, 0x00, 0x00, 0xb8, 0x0a, 0x00, 0x00, 0x00,
        0x4c, 0x89, 0xe7, 0xbe, 0x00, 0x10, 0x00, 0x00, 0xba, 0x03, 0x00, 0x00,
        0x00, 0x0f, 0x05, 0x48, 0x85, 0xc0, 0x75, 0x6b, 0x41, 0xc6, 0x04, 0x24,
        0x5a, 0x4c, 0x89, 0xe7, 0xbe, 0x00, 0x10, 0x00, 0x00, 0xb8, 0x0b, 0x00,
        0x00, 0x00, 0x0f, 0x05, 0x48, 0x85, 0xc0, 0x75, 0x52, 0xb8, 0x0c, 0x00,
        0x00, 0x00, 0x31, 0xff, 0x0f, 0x05, 0x48, 0x89, 0xc3, 0x48, 0x8d, 0xbb,
        0x00, 0x10, 0x00, 0x00, 0xb8, 0x0c, 0x00, 0x00, 0x00, 0x0f, 0x05, 0x48,
        0x39, 0xf8, 0x75, 0x33, 0xc6, 0x03, 0x33, 0x48, 0x89, 0xdf, 0xb8, 0x0c,
        0x00, 0x00, 0x00, 0x0f, 0x05, 0x48, 0x39, 0xd8, 0x75, 0x21, 0xb8, 0x01,
        0x00, 0x00, 0x00, 0xbf, 0x01, 0x00, 0x00, 0x00, 0x48, 0x8d, 0x35, 0x45,
        0x00, 0x00, 0x00, 0xba, 0x37, 0x00, 0x00, 0x00, 0x0f, 0x05, 0xb8, 0x3c,
        0x00, 0x00, 0x00, 0x31, 0xff, 0x0f, 0x05, 0xb8, 0x3c, 0x00, 0x00, 0x00,
        0xbf, 0x01, 0x00, 0x00, 0x00, 0x0f, 0x05, 0xeb, 0xfe, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x41, 0x45, 0x52, 0x41, 0x20, 0x4c, 0x69, 0x6e, 0x75, 0x78, 0x20, 0x41,
        0x42, 0x49, 0x20, 0x4c, 0x32, 0x2d, 0x41, 0x3a, 0x20, 0x6d, 0x6d, 0x61,
        0x70, 0x2f, 0x6d, 0x75, 0x6e, 0x6d, 0x61, 0x70, 0x2f, 0x6d, 0x70, 0x72,
        0x6f, 0x74, 0x65, 0x63, 0x74, 0x2f, 0x62, 0x72, 0x6b, 0x2f, 0x54, 0x4c,
        0x53, 0x20, 0x50, 0x41, 0x53, 0x53, 0x0a
    ];    let mut i = 0;
    while i < code.len() {
        out[0x1000 + i] = code[i];
        i += 1;
    }
    out
}

static LINUX_TEST_ELF: [u8; 0x1200] = build_linux_test_elf();


// L2-B embedded executable registry: this is a real ELF image replacement
// test, but not yet arbitrary VFS path lookup or file-backed ELF loading.
const fn build_linux_l2b_elf(code: &[u8]) -> [u8; 0x1800] {
    let mut out = [0u8; 0x1800];
    out[0] = 0x7f; out[1] = b'E'; out[2] = b'L'; out[3] = b'F';
    out[4] = 2; out[5] = 1; out[6] = 1;
    put16(&mut out, 16, 2);
    put16(&mut out, 18, 62);
    put32(&mut out, 20, 1);
    put64(&mut out, 24, 0x0040_0000);
    put64(&mut out, 32, 64);
    put16(&mut out, 52, 64);
    put16(&mut out, 54, 56);
    put16(&mut out, 56, 1);
    put32(&mut out, 64, PT_LOAD);
    put32(&mut out, 68, PF_R | PF_X);
    put64(&mut out, 72, 0x1000);
    put64(&mut out, 80, 0x0040_0000);
    put64(&mut out, 96, 0x800);
    put64(&mut out, 104, 0x800);
    put64(&mut out, 112, 0x1000);
    let mut i = 0;
    while i < code.len() && i < 0x800 {
        out[0x1000 + i] = code[i];
        i += 1;
    }
    out
}

static LINUX_L2B_PARENT_ELF: [u8; 0x1800] =
    build_linux_l2b_elf(include_bytes!("../../doc/linux-l2-b-parent.bin"));
static LINUX_L3C_SMOKE_ELF: [u8; 0x1800] =
    build_linux_l2b_elf(include_bytes!("../../doc/linux-l3-c-smoke.bin"));

// D43-D48: bounded VFS image reads use one BSP-serialized scratch buffer.
// Main, one dependency, and the PT_INTERP interpreter are consumed sequentially.
const MAX_VFS_EXEC_IMAGE: usize = 0x4000;
static VFS_EXEC_IMAGE_BUSY: AtomicBool = AtomicBool::new(false);
static mut VFS_EXEC_IMAGE: [u8; MAX_VFS_EXEC_IMAGE] = [0; MAX_VFS_EXEC_IMAGE];


const ET_EXEC: u16 = 2;
const ET_DYN: u16 = 3;
const INTERPRETER_BASE: u64 = 0x4000_0000;
const DEPENDENCY_BASE: u64 = 0x5000_0000;
const MAX_D47_DEPENDENCIES: usize = 4;
const D47_DEPENDENCY_SLOT_SIZE: u64 = 0x0100_0000;
const AT_PHDR: u64 = aera_linux_abi::LINUX_AT_PHDR;
const AT_PHENT: u64 = aera_linux_abi::LINUX_AT_PHENT;
const AT_PHNUM: u64 = aera_linux_abi::LINUX_AT_PHNUM;
const AT_PAGESZ: u64 = aera_linux_abi::LINUX_AT_PAGESZ;
const AT_BASE: u64 = aera_linux_abi::LINUX_AT_BASE;
const AT_ENTRY: u64 = aera_linux_abi::LINUX_AT_ENTRY;
const AT_AERA_LIFECYCLE: u64 = 0x6fff_0001;
const D53_LIFECYCLE_MANIFEST_ADDRESS: u64 = 0x0000_7fff_ffff_d000;
const MAX_INTERP_PATH: usize = 96;

#[derive(Clone, Copy)]
struct RelaTable {
    file_offset: usize,
    count: usize,
}

// D53: bounded ELF object lifecycle metadata. The kernel validates metadata
// and mapped targets only; constructors/finalizers execute in the Ring-3 ELF
// interpreter, never in kernel mode.
const D53_MAX_ARRAY_ENTRIES: usize = 256;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LifecycleMetadata {
    init: Option<u64>,
    fini: Option<u64>,
    // ELF virtual addresses, not file offsets. The load bias is applied only
    // when constructing the Ring-3 runtime manifest.
    init_array: Option<u64>,
    init_array_count: usize,
    fini_array: Option<u64>,
    fini_array_count: usize,
}
const EMPTY_LIFECYCLE: LifecycleMetadata = LifecycleMetadata {
    init: None, fini: None, init_array: None, init_array_count: 0,
    fini_array: None, fini_array_count: 0,
};

// D53-R2: stable, bounded descriptor contract for the Ring-3 interpreter.
// The kernel publishes a read-only instance through a private auxv tag; only
// the Ring-3 interpreter may dispatch application lifecycle functions.
const D53_LIFECYCLE_MANIFEST_MAGIC: u64 = 0x4145_5241_4c49_4645; // "AERALIFE"
const D53_LIFECYCLE_MANIFEST_VERSION: u64 = 1;
const MAX_D53_LIFECYCLE_OBJECTS: usize = MAX_D47_DEPENDENCIES + 1; // dependencies + main
// The D45 interpreter fixture reserves virtual offset 0x1400 for its
// process-exit finalizer trampoline. The linker script uses -Ttext=0x1000.
const D53_INTERPRETER_FINALIZER_ENTRY: u64 = INTERPRETER_BASE + 0x1400;
const D53_INTERPRETER_FINALIZER_STACK_TOP: u64 = INTERPRETER_BASE + 0x8000;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LifecycleRuntimeRecord {
    load_bias: u64,
    init: u64,
    init_array: u64,
    init_array_count: u64,
    fini: u64,
    fini_array: u64,
    fini_array_count: u64,
}

const EMPTY_LIFECYCLE_RECORD: LifecycleRuntimeRecord = LifecycleRuntimeRecord {
    load_bias: 0, init: 0, init_array: 0, init_array_count: 0,
    fini: 0, fini_array: 0, fini_array_count: 0,
};

#[repr(C)]
#[derive(Clone, Copy)]
struct LifecycleRuntimeManifest {
    magic: u64,
    version: u64,
    object_count: u64,
    objects: [LifecycleRuntimeRecord; MAX_D53_LIFECYCLE_OBJECTS],
}

impl LifecycleRuntimeManifest {
    const fn new() -> Self {
        Self {
            magic: D53_LIFECYCLE_MANIFEST_MAGIC,
            version: D53_LIFECYCLE_MANIFEST_VERSION,
            object_count: 0,
            objects: [EMPTY_LIFECYCLE_RECORD; MAX_D53_LIFECYCLE_OBJECTS],
        }
    }

    fn push(&mut self, record: LifecycleRuntimeRecord) -> Result<(), &'static str> {
        let count = usize::try_from(self.object_count)
            .map_err(|_| "D53 lifecycle manifest object count overflow")?;
        if count >= MAX_D53_LIFECYCLE_OBJECTS {
            return Err("D53 lifecycle manifest exceeds configured object bound");
        }
        if self.objects[..count].iter().any(|old| old.load_bias == record.load_bias) {
            return Err("D53 lifecycle manifest contains duplicate load bias");
        }
        self.objects[count] = record;
        self.object_count += 1;
        Ok(())
    }
}

fn d53_runtime_lifecycle_record(metadata: LifecycleMetadata, load_bias: u64)
    -> Result<LifecycleRuntimeRecord, &'static str>
{
    let relocate = |address: Option<u64>| -> Result<u64, &'static str> {
        match address {
            Some(value) => load_bias.checked_add(value)
                .ok_or("D53 lifecycle runtime address overflow"),
            None => Ok(0),
        }
    };
    Ok(LifecycleRuntimeRecord {
        load_bias,
        init: relocate(metadata.init)?,
        init_array: relocate(metadata.init_array)?,
        init_array_count: metadata.init_array_count as u64,
        fini: relocate(metadata.fini)?,
        fini_array: relocate(metadata.fini_array)?,
        fini_array_count: metadata.fini_array_count as u64,
    })
}

fn d53_runtime_target_is_executable(
    image: &[u8], phoff: usize, phnum: usize, bias: u64, address: u64,
) -> Result<(), &'static str> {
    for index in 0..phnum {
        let ph = read_phdr(image, phoff, index)?;
        if ph.kind == PT_LOAD && ph.flags & PF_X != 0 {
            let start = bias.checked_add(ph.vaddr).ok_or("D53 executable runtime start overflow")?;
            let end = start.checked_add(ph.memsz).ok_or("D53 executable runtime end overflow")?;
            if address >= start && address < end { return Ok(()); }
        }
    }
    Err("D53 relocated lifecycle target is outside executable mapped segments")
}

fn d53_runtime_target_is_writable(
    image: &[u8], phoff: usize, phnum: usize, bias: u64, address: u64,
) -> Result<(), &'static str> {
    for index in 0..phnum {
        let ph = read_phdr(image, phoff, index)?;
        if ph.kind == PT_LOAD && ph.flags & PF_W != 0 {
            let start = bias.checked_add(ph.vaddr).ok_or("D53 writable runtime start overflow")?;
            let end = start.checked_add(ph.memsz).ok_or("D53 writable runtime end overflow")?;
            if address >= start && address < end { return Ok(()); }
        }
    }
    Err("D53 interpreter finalizer stack is outside writable mapped memory")
}

fn d53_validate_runtime_lifecycle(
    image: &[u8], phoff: usize, phnum: usize, bias: u64,
    record: LifecycleRuntimeRecord, space: &AddressSpace,
) -> Result<(), &'static str> {
    for address in [record.init, record.fini] {
        if address != 0 {
            d53_runtime_target_is_executable(image, phoff, phnum, bias, address)?;
        }
    }
    for (array, count) in [
        (record.init_array, record.init_array_count),
        (record.fini_array, record.fini_array_count),
    ] {
        if count > D53_MAX_ARRAY_ENTRIES as u64 {
            return Err("D53 runtime lifecycle array exceeds configured bound");
        }
        if count != 0 && array == 0 {
            return Err("D53 runtime lifecycle array has entries but no address");
        }
        for index in 0..count {
            let slot = array.checked_add(index.checked_mul(8).ok_or("D53 runtime array index overflow")?)
                .ok_or("D53 runtime array slot overflow")?;
            let target = space.read_user_u64(slot)?;
            if target != 0 {
                d53_runtime_target_is_executable(image, phoff, phnum, bias, target)?;
            }
        }
    }
    Ok(())
}

fn d53_map_lifecycle_manifest(
    space: &mut AddressSpace, manifest: &LifecycleRuntimeManifest,
) -> Result<u64, &'static str> {
    let frame = space.map_zeroed_user_page(
        D53_LIFECYCLE_MANIFEST_ADDRESS,
        UserPageFlags { writable: true, executable: false },
    )?;
    let alias = hhdm::phys_to_virt(frame).ok_or("D53 lifecycle manifest frame lacks HHDM mapping")?;
    let size = core::mem::size_of::<LifecycleRuntimeManifest>();
    if size > PAGE as usize { return Err("D53 lifecycle manifest exceeds one page"); }
    unsafe {
        core::ptr::copy_nonoverlapping(
            (manifest as *const LifecycleRuntimeManifest).cast::<u8>(), alias, size,
        );
    }
    // The Ring-3 interpreter receives a read-only, non-executable descriptor.
    space.protect_user_page(D53_LIFECYCLE_MANIFEST_ADDRESS, 1)?;
    Ok(D53_LIFECYCLE_MANIFEST_ADDRESS)
}

fn d53_executable_target(image: &[u8], phoff: usize, phnum: usize, address: u64)
    -> Result<(), &'static str>
{
    for i in 0..phnum {
        let ph = read_phdr(image, phoff, i)?;
        if ph.kind == PT_LOAD && ph.flags & PF_X != 0 {
            let end = ph.vaddr.checked_add(ph.memsz).ok_or("D53 executable segment range overflow")?;
            if address >= ph.vaddr && address < end { return Ok(()); }
        }
    }
    Err("D53 lifecycle function pointer is outside executable PT_LOAD")
}

fn d53_parse_lifecycle_metadata(image: &[u8], phoff: usize, phnum: usize)
    -> Result<LifecycleMetadata, &'static str>
{
    const DT_NULL: u64 = 0;
    const DT_INIT: u64 = 12;
    const DT_FINI: u64 = 13;
    const DT_INIT_ARRAY: u64 = 25;
    const DT_FINI_ARRAY: u64 = 26;
    const DT_INIT_ARRAYSZ: u64 = 27;
    const DT_FINI_ARRAYSZ: u64 = 28;
    let mut dynamic = None;
    for i in 0..phnum {
        let ph = read_phdr(image, phoff, i)?;
        if ph.kind == PT_DYNAMIC {
            if dynamic.is_some() || ph.filesz < 16 || ph.filesz > 4096 || ph.filesz % 16 != 0
                || ph.memsz < ph.filesz
                || ph.offset.checked_add(ph.filesz).ok_or("D53 PT_DYNAMIC overflow")? > image.len() as u64 {
                return Err("D53 invalid or duplicate PT_DYNAMIC");
            }
            if vaddr_to_file_offset(image, phoff, phnum, ph.vaddr, ph.filesz)? as u64 != ph.offset {
                return Err("D53 PT_DYNAMIC file/virtual mapping mismatch");
            }
            dynamic = Some(ph);
        }
    }
    let Some(ph) = dynamic else { return Ok(EMPTY_LIFECYCLE); };
    let mut init = None;
    let mut fini = None;
    let mut init_array = None;
    let mut init_array_size = None;
    let mut fini_array = None;
    let mut fini_array_size = None;
    let mut terminated = false;
    let mut at = ph.offset as usize;
    let end = at.checked_add(ph.filesz as usize).ok_or("D53 dynamic range overflow")?;
    while at < end {
        let tag = u64_at(image, at)?;
        let value = u64_at(image, at + 8)?;
        at += 16;
        match tag {
            DT_NULL => { terminated = true; break; }
            DT_INIT => { if init.replace(value).is_some() { return Err("D53 duplicate DT_INIT"); } }
            DT_FINI => { if fini.replace(value).is_some() { return Err("D53 duplicate DT_FINI"); } }
            DT_INIT_ARRAY => { if init_array.replace(value).is_some() { return Err("D53 duplicate DT_INIT_ARRAY"); } }
            DT_INIT_ARRAYSZ => { if init_array_size.replace(value).is_some() { return Err("D53 duplicate DT_INIT_ARRAYSZ"); } }
            DT_FINI_ARRAY => { if fini_array.replace(value).is_some() { return Err("D53 duplicate DT_FINI_ARRAY"); } }
            DT_FINI_ARRAYSZ => { if fini_array_size.replace(value).is_some() { return Err("D53 duplicate DT_FINI_ARRAYSZ"); } }
            _ => {}, // Other tags are validated by the D45-D52 parsers.
        }
    }
    if !terminated { return Err("D53 PT_DYNAMIC lacks DT_NULL"); }
    if let Some(address) = init { if address != 0 { d53_executable_target(image, phoff, phnum, address)?; } }
    if let Some(address) = fini { if address != 0 { d53_executable_target(image, phoff, phnum, address)?; } }
    fn validate_array(image: &[u8], phoff: usize, phnum: usize,
        address: Option<u64>, size: Option<u64>, label: &'static str)
        -> Result<(Option<u64>, usize), &'static str>
    {
        match (address, size) {
            (None, None) => Ok((None, 0)),
            (Some(_), Some(0)) | (None, Some(0)) => Ok((None, 0)),
            (Some(addr), Some(bytes)) => {
                if addr & 7 != 0 {
                    return Err("D53 lifecycle array address is not 8-byte aligned");
                }
                if bytes % 8 != 0 || bytes / 8 > D53_MAX_ARRAY_ENTRIES as u64 {
                    return Err("D53 lifecycle array size is unaligned or exceeds bound");
                }
                let offset = vaddr_to_file_offset(image, phoff, phnum, addr, bytes)?;
                let count = (bytes / 8) as usize;
                for index in 0..count {
                    let target = u64_at(image, offset.checked_add(index * 8).ok_or("D53 array index overflow")?)?;
                    if target != 0 { d53_executable_target(image, phoff, phnum, target)?; }
                }
                Ok((Some(addr), count))
            }
            _ => { let _ = label; Err("D53 lifecycle array address/size tags are incomplete") }
        }
    }
    let (init_array_address, init_array_count) = validate_array(image, phoff, phnum,
        init_array, init_array_size, "DT_INIT_ARRAY")?;
    let (fini_array_address, fini_array_count) = validate_array(image, phoff, phnum,
        fini_array, fini_array_size, "DT_FINI_ARRAY")?;
    Ok(LifecycleMetadata { init: init.filter(|v| *v != 0), fini: fini.filter(|v| *v != 0),
        init_array: init_array_address, init_array_count,
        fini_array: fini_array_address, fini_array_count })
}

#[derive(Clone, Copy)]
struct SymbolMetadata {
    strtab_offset: usize,
    strtab_size: usize,
    symtab_offset: usize,
    symbol_count: usize,
    needed: [[u8; 64]; MAX_D47_DEPENDENCIES],
    needed_lens: [usize; MAX_D47_DEPENDENCIES],
    needed_count: usize,
    versions: D52VersionMetadata,
}

struct DynamicMain {
    entry: u64,
    phoff: usize,
    phnum: usize,
    phdr_address: u64,
    interp: [u8; MAX_INTERP_PATH],
    interp_len: usize,
    relocations: Option<RelaTable>,
    symbols: Option<SymbolMetadata>,
    lifecycle: LifecycleMetadata,
}

struct DynamicImage {
    entry: u64,
    phoff: usize,
    phnum: usize,
    relocations: Option<RelaTable>,
    lifecycle: LifecycleMetadata,
}

fn validate_elf_header(image: &[u8], expected_type: u16) -> Result<(u64, usize, usize), &'static str> {
    if image.len() < EHDR_SIZE || image[0..4] != [0x7f, b'E', b'L', b'F']
        || image[4] != 2 || image[5] != 1 || image[6] != 1
    {
        return Err("Invalid ELF64 little-endian image");
    }
    if u16_at(image, 16)? != expected_type || u16_at(image, 18)? != 62
        || u32_at(image, 20)? != 1 || u16_at(image, 52)? as usize != EHDR_SIZE
        || u16_at(image, 54)? as usize != PHDR_SIZE
    {
        return Err("ELF type, machine or header layout is unsupported");
    }
    let entry = u64_at(image, 24)?;
    let phoff = usize::try_from(u64_at(image, 32)?).map_err(|_| "ELF phdr offset overflow")?;
    let phnum = u16_at(image, 56)? as usize;
    let table_end = phoff.checked_add(phnum.checked_mul(PHDR_SIZE).ok_or("ELF phdr size overflow")?)
        .ok_or("ELF phdr end overflow")?;
    if phnum == 0 || phnum > MAX_PHDRS || phoff < EHDR_SIZE || table_end > image.len() {
        return Err("Invalid ELF program-header table");
    }
    Ok((entry, phoff, phnum))
}

fn vaddr_to_file_offset(image: &[u8], phoff: usize, phnum: usize,
                        address: u64, length: u64) -> Result<usize, &'static str> {
    let end = address.checked_add(length).ok_or("ELF dynamic virtual range overflow")?;
    for i in 0..phnum {
        let ph = read_phdr(image, phoff, i)?;
        if ph.kind != PT_LOAD { continue; }
        let file_end = ph.vaddr.checked_add(ph.filesz).ok_or("ELF PT_LOAD file range overflow")?;
        if address >= ph.vaddr && end <= file_end {
            let offset = ph.offset.checked_add(address - ph.vaddr).ok_or("ELF dynamic file offset overflow")?;
            let offset_end = offset.checked_add(length).ok_or("ELF dynamic file range overflow")?;
            if offset_end > image.len() as u64 { return Err("ELF dynamic table extends beyond file"); }
            return usize::try_from(offset).map_err(|_| "ELF dynamic file offset does not fit host");
        }
    }
    Err("ELF dynamic table is not backed by a file-backed PT_LOAD")
}

// D45 established bounded PT_DYNAMIC/DT_RELA parsing; D46 added bounded
// symbol relocation, and D47 adds a bounded multi-object DT_NEEDED graph.
fn parse_dynamic_table(image: &[u8], phoff: usize, phnum: usize)
    -> Result<Option<RelaTable>, &'static str>
{
    const DT_NULL: u64 = 0;
    const DT_RELA: u64 = 7;
    const DT_RELASZ: u64 = 8;
    const DT_RELAENT: u64 = 9;
    const DT_RELA_SIZE: u64 = 24;
    let mut dynamic: Option<ProgramHeader> = None;
    for i in 0..phnum {
        let ph = read_phdr(image, phoff, i)?;
        if ph.kind == PT_DYNAMIC {
            if dynamic.is_some() { return Err("Duplicate PT_DYNAMIC segments are unsupported"); }
            if ph.filesz < 16 || ph.filesz > 4096 || ph.filesz % 16 != 0 || ph.memsz < ph.filesz
                || ph.offset.checked_add(ph.filesz).ok_or("PT_DYNAMIC file range overflow")? > image.len() as u64
            { return Err("Invalid PT_DYNAMIC bounds"); }
            let mapped = vaddr_to_file_offset(image, phoff, phnum, ph.vaddr, ph.filesz)?;
            if mapped as u64 != ph.offset { return Err("PT_DYNAMIC file/virtual mapping mismatch"); }
            dynamic = Some(ph);
        }
    }
    let ph = dynamic.ok_or("Dynamically linked ELF is missing PT_DYNAMIC")?;
    let mut rela_address = None;
    let mut rela_size = None;
    let mut rela_entry = None;
    let mut terminated = false;
    let mut offset = ph.offset as usize;
    let end = offset.checked_add(ph.filesz as usize).ok_or("PT_DYNAMIC range overflow")?;
    while offset < end {
        let tag = u64_at(image, offset)?;
        let value = u64_at(image, offset + 8)?;
        offset += 16;
        match tag {
            DT_NULL => { terminated = true; break; }
            DT_RELA => { if rela_address.replace(value).is_some() { return Err("Duplicate DT_RELA"); } }
            DT_RELASZ => { if rela_size.replace(value).is_some() { return Err("Duplicate DT_RELASZ"); } }
            DT_RELAENT => { if rela_entry.replace(value).is_some() { return Err("Duplicate DT_RELAENT"); } }
            // D46 symbol metadata is parsed and validated separately. The
            // D52 GNU version tags are likewise validated by
            // parse_symbol_metadata; this table parser only extracts RELA.
            // The interpreter still rejects symbol-based relocation records.
            1 | 4 | 5 | 6 | 10 | 11 | 0x6ffffef5
                | 0x6ffffff0 | 0x6ffffffc | 0x6ffffffd
                | 0x6ffffffe | 0x6fffffff | 12 | 13 | 25 | 26 | 27 | 28 => {},
            _ => return Err("Unsupported PT_DYNAMIC tag")
        }
    }
    if !terminated { return Err("PT_DYNAMIC has no DT_NULL terminator"); }
    match (rela_address, rela_size, rela_entry) {
        (None, None, None) => Ok(None),
        (Some(address), Some(size), Some(entry)) => {
            if entry != DT_RELA_SIZE || size == 0 || size % entry != 0 || size > 4096 {
                return Err("Invalid DT_RELA/DT_RELASZ/DT_RELAENT geometry");
            }
            let file_offset = vaddr_to_file_offset(image, phoff, phnum, address, size)?;
            Ok(Some(RelaTable { file_offset, count: (size / entry) as usize }))
        }
        _ => Err("Incomplete DT_RELA metadata")
    }
}

fn apply_relative_relocations(image: &[u8], phoff: usize, phnum: usize,
                              table: Option<RelaTable>, bias: u64,
                              space: &mut AddressSpace) -> Result<usize, &'static str> {
    let Some(table) = table else { return Ok(0); };
    for index in 0..table.count {
        let at = table.file_offset.checked_add(index.checked_mul(24).ok_or("RELA index overflow")?)
            .ok_or("RELA offset overflow")?;
        let target_offset = u64_at(image, at)?;
        let info = u64_at(image, at + 8)?;
        let addend = u64_at(image, at + 16)? as i64;
        let relocation_type = info as u32;
        let symbol_index = info >> 32;
        if relocation_type != 8 || symbol_index != 0 {
            return Err("D45 supports only symbol-free R_X86_64_RELATIVE relocations");
        }
        if target_offset & 7 != 0 { return Err("R_X86_64_RELATIVE target is not 8-byte aligned"); }
        let target_end = target_offset.checked_add(8).ok_or("RELA target range overflow")?;
        let mut writable_target = false;
        for ph_index in 0..phnum {
            let load = read_phdr(image, phoff, ph_index)?;
            if load.kind == PT_LOAD && load.flags & PF_W != 0
                && target_offset >= load.vaddr
                && target_end <= load.vaddr.checked_add(load.memsz).ok_or("PT_LOAD target range overflow")?
            { writable_target = true; break; }
        }
        if !writable_target { return Err("R_X86_64_RELATIVE target is outside writable PT_LOAD memory"); }
        let target = bias.checked_add(target_offset).ok_or("RELA target load-bias overflow")?;
        let value = if addend >= 0 {
            bias.checked_add(addend as u64).ok_or("RELA addend overflow")?
        } else {
            bias.checked_sub(addend.wrapping_neg() as u64).ok_or("RELA negative addend underflow")?
        };
        space.write_user_u64(target, value)?;
    }
    Ok(table.count)
}


const MAX_D46_SYMBOLS: usize = 32;
const MAX_D46_SYMBOL_NAME: usize = 64;

#[derive(Clone, Copy)]
struct ExportSymbol {
    name: [u8; MAX_D46_SYMBOL_NAME],
    name_len: usize,
    value: u64,
    version_hash: u32,
    version_name: [u8; D52_MAX_VERSION_NAME],
    version_name_len: usize,
    versioned: bool,
    default_version: bool,
}

struct ExportTable {
    entries: [ExportSymbol; MAX_D46_SYMBOLS],
    len: usize,
}

const EMPTY_EXPORT: ExportSymbol = ExportSymbol {
    name: [0; MAX_D46_SYMBOL_NAME], name_len: 0, value: 0,
    version_hash: 0, version_name: [0; D52_MAX_VERSION_NAME],
    version_name_len: 0, versioned: false, default_version: false,
};

fn gnu_hash_name(name: &[u8]) -> u32 {
    let mut hash = 5381u32;
    for byte in name { hash = hash.wrapping_mul(33).wrapping_add(*byte as u32); }
    hash
}

fn derive_gnu_hash_symbol_count(image: &[u8], phoff: usize, phnum: usize,
                                address: u64) -> Result<usize, &'static str> {
    let header = vaddr_to_file_offset(image, phoff, phnum, address, 16)?;
    let bucket_count = u32_at(image, header)? as usize;
    let symbol_offset = u32_at(image, header + 4)? as usize;
    let bloom_count = u32_at(image, header + 8)? as usize;
    let bloom_shift = u32_at(image, header + 12)?;
    if bucket_count == 0 || bucket_count > 128 || symbol_offset == 0 || symbol_offset > 128
        || bloom_count == 0 || bloom_count > 8 || !bloom_count.is_power_of_two()
        || bloom_shift >= 32 {
        return Err("D50 DT_GNU_HASH header exceeds supported bounds");
    }
    let bloom_bytes = (bloom_count as u64).checked_mul(8).ok_or("D50 GNU bloom size overflow")?;
    let buckets_address = address.checked_add(16).and_then(|v| v.checked_add(bloom_bytes))
        .ok_or("D50 GNU bucket address overflow")?;
    let bucket_bytes = (bucket_count as u64).checked_mul(4).ok_or("D50 GNU bucket size overflow")?;
    let buckets_offset = vaddr_to_file_offset(image, phoff, phnum, buckets_address, bucket_bytes)?;
    let chains_address = buckets_address.checked_add(bucket_bytes).ok_or("D50 GNU chain address overflow")?;
    let mut symbol_count = symbol_offset;
    for bucket_index in 0..bucket_count {
        let first = u32_at(image, buckets_offset + bucket_index * 4)? as usize;
        if first == 0 { continue; }
        if first < symbol_offset || first >= 128 {
            return Err("D50 GNU hash bucket starts outside bounded symbol indices");
        }
        let mut symbol_index = first;
        loop {
            if symbol_index >= 128 { return Err("D50 GNU hash chain exceeds 128-symbol bound"); }
            let chain_index = symbol_index - symbol_offset;
            let chain_address = chains_address.checked_add((chain_index as u64).checked_mul(4)
                .ok_or("D50 GNU chain index overflow")?).ok_or("D50 GNU chain address overflow")?;
            let chain_offset = vaddr_to_file_offset(image, phoff, phnum, chain_address, 4)?;
            let chain_hash = u32_at(image, chain_offset)?;
            symbol_count = symbol_count.max(symbol_index + 1);
            if chain_hash & 1 != 0 { break; }
            symbol_index += 1;
        }
    }
    if symbol_count == 0 || symbol_count > 128 {
        return Err("D50 GNU hash derived symbol count exceeds bound");
    }
    Ok(symbol_count)
}

fn validate_gnu_hash_table(image: &[u8], phoff: usize, phnum: usize, address: u64,
                           meta: SymbolMetadata, hash_only_baseline: bool) -> Result<(), &'static str> {
    let header = vaddr_to_file_offset(image, phoff, phnum, address, 16)?;
    let bucket_count = u32_at(image, header)? as usize;
    let symbol_offset = u32_at(image, header + 4)? as usize;
    let bloom_count = u32_at(image, header + 8)? as usize;
    let bloom_shift = u32_at(image, header + 12)?;
    if bucket_count == 0 || bucket_count > 128 || symbol_offset == 0
        || symbol_offset > meta.symbol_count || bloom_count == 0
        || bloom_count > 8 || !bloom_count.is_power_of_two() || bloom_shift >= 32 {
        return Err("D50 DT_GNU_HASH header exceeds supported bounds");
    }
    let bloom_address = address.checked_add(16).ok_or("D50 GNU bloom address overflow")?;
    let bloom_bytes = (bloom_count as u64).checked_mul(8).ok_or("D50 GNU bloom size overflow")?;
    let bloom_offset = vaddr_to_file_offset(image, phoff, phnum, bloom_address, bloom_bytes)?;
    let buckets_address = bloom_address.checked_add(bloom_bytes).ok_or("D50 GNU bucket address overflow")?;
    let bucket_bytes = (bucket_count as u64).checked_mul(4).ok_or("D50 GNU bucket size overflow")?;
    let buckets_offset = vaddr_to_file_offset(image, phoff, phnum, buckets_address, bucket_bytes)?;
    let chains_address = buckets_address.checked_add(bucket_bytes).ok_or("D50 GNU chain address overflow")?;
    let mut visited = [false; 128];
    for bucket_index in 0..bucket_count {
        let first = u32_at(image, buckets_offset + bucket_index * 4)? as usize;
        if first == 0 { continue; }
        if first < symbol_offset || first >= meta.symbol_count {
            return Err("D50 GNU hash bucket starts outside bounded dynamic symbols");
        }
        let mut symbol_index = first;
        loop {
            if symbol_index >= meta.symbol_count || symbol_index >= 128 {
                return Err("D50 GNU hash chain exceeds symbol bound");
            }
            let chain_index = symbol_index - symbol_offset;
            let chain_address = chains_address.checked_add((chain_index as u64).checked_mul(4)
                .ok_or("D50 GNU chain index overflow")?).ok_or("D50 GNU chain address overflow")?;
            let chain_offset = vaddr_to_file_offset(image, phoff, phnum, chain_address, 4)?;
            let chain_hash = u32_at(image, chain_offset)?;
            let sym_at = meta.symtab_offset.checked_add(symbol_index.checked_mul(24)
                .ok_or("D50 symbol index overflow")?).ok_or("D50 symbol offset overflow")?;
            if sym_at.checked_add(24).ok_or("D50 symbol range overflow")? > image.len() {
                return Err("D50 GNU hash symbol extends beyond image");
            }
            let name_offset = u32_at(image, sym_at)? as usize;
            if name_offset >= meta.strtab_size { return Err("D50 GNU hash name offset outside DT_STRTAB"); }
            let name_start = meta.strtab_offset.checked_add(name_offset).ok_or("D50 GNU name offset overflow")?;
            let name_end = meta.strtab_offset.checked_add(meta.strtab_size).ok_or("D50 GNU string range overflow")?;
            let mut end = name_start;
            while end < name_end && image[end] != 0 { end += 1; }
            if end == name_end { return Err("D50 GNU hash symbol name is unterminated"); }
            let hash = gnu_hash_name(&image[name_start..end]);
            if (chain_hash & !1) != (hash & !1) || (hash as usize % bucket_count) != bucket_index {
                return Err("D50 GNU hash chain does not match its symbol name/bucket");
            }
            let bloom_word_index = (hash as usize / 64) & (bloom_count - 1);
            let bloom_word = u64_at(image, bloom_offset + bloom_word_index * 8)?;
            let bloom_mask = (1u64 << (hash % 64)) | (1u64 << ((hash >> bloom_shift) % 64));
            if bloom_word & bloom_mask != bloom_mask { return Err("D50 GNU bloom filter omits a hashed symbol"); }
            if visited[symbol_index] { return Err("D50 GNU hash symbol appears in multiple chains"); }
            visited[symbol_index] = true;
            if chain_hash & 1 != 0 { break; }
            symbol_index += 1;
        }
    }
    for symbol_index in symbol_offset..meta.symbol_count {
        if !visited[symbol_index] {
            return Err("D50 GNU hash chains do not cover every indexed dynamic symbol");
        }
    }
    if hash_only_baseline {
        kprintln!("[LINUX-ABI] PASS: D49 validated bounded DT_GNU_HASH bloom, bucket and chain metadata against DT_HASH symbols.");
    } else {
        kprintln!("[LINUX-ABI] PASS: D50 derived and validated bounded GNU-hash-only dynamic symbol count, bloom, buckets and chains.");
    }
    Ok(())
}

fn parse_symbol_metadata(image: &[u8], phoff: usize, phnum: usize) -> Result<Option<SymbolMetadata>, &'static str> {
    const DT_NULL: u64 = 0;
    const DT_NEEDED: u64 = 1;
    const DT_HASH: u64 = 4;
    const DT_GNU_HASH: u64 = 0x6ffffef5;
    const DT_STRTAB: u64 = 5;
    const DT_SYMTAB: u64 = 6;
    const DT_STRSZ: u64 = 10;
    const DT_SYMENT: u64 = 11;
    const DT_VERSYM: u64 = 0x6ffffff0;
    const DT_VERDEF: u64 = 0x6ffffffc;
    const DT_VERDEFNUM: u64 = 0x6ffffffd;
    const DT_VERNEED: u64 = 0x6ffffffe;
    const DT_VERNEEDNUM: u64 = 0x6fffffff;
    let mut dynamic = None;
    for i in 0..phnum {
        let ph = read_phdr(image, phoff, i)?;
        if ph.kind == PT_DYNAMIC {
            if dynamic.is_some() || ph.filesz < 16 || ph.filesz > 4096 || ph.filesz % 16 != 0
                || ph.memsz < ph.filesz || ph.offset.checked_add(ph.filesz).ok_or("D47 PT_DYNAMIC overflow")? > image.len() as u64 {
                return Err("D47 invalid or duplicate PT_DYNAMIC");
            }
            if vaddr_to_file_offset(image, phoff, phnum, ph.vaddr, ph.filesz)? as u64 != ph.offset {
                return Err("D47 PT_DYNAMIC mapping mismatch");
            }
            dynamic = Some(ph);
        }
    }
    let Some(ph) = dynamic else { return Ok(None); };
    let mut needed = [[0u8; 64]; MAX_D47_DEPENDENCIES];
    let mut needed_lens = [0usize; MAX_D47_DEPENDENCIES];
    let mut needed_count = 0usize;
    let mut hash = None;
    let mut gnu_hash = None;
    let mut strtab = None;
    let mut symtab = None;
    let mut strsz = None;
    let mut syment = None;
    let mut versym = None;
    let mut verdef = None;
    let mut verdefnum = None;
    let mut verneed = None;
    let mut verneednum = None;
    let mut terminated = false;
    let mut at = ph.offset as usize;
    let end = at.checked_add(ph.filesz as usize).ok_or("D47 dynamic range overflow")?;
    while at < end {
        let tag = u64_at(image, at)?;
        let value = u64_at(image, at + 8)?;
        at += 16;
        match tag {
            DT_NULL => { terminated = true; break; }
            DT_NEEDED => {
                if needed_count == MAX_D47_DEPENDENCIES { return Err("D47 dependency count exceeds configured bound"); }
                needed_lens[needed_count] = usize::try_from(value).map_err(|_| "D47 DT_NEEDED offset overflow")?;
                needed_count += 1;
            }
            DT_HASH => { if hash.replace(value).is_some() { return Err("Duplicate DT_HASH"); } }
            DT_GNU_HASH => { if gnu_hash.replace(value).is_some() { return Err("Duplicate DT_GNU_HASH"); } }
            DT_STRTAB => { if strtab.replace(value).is_some() { return Err("Duplicate DT_STRTAB"); } }
            DT_SYMTAB => { if symtab.replace(value).is_some() { return Err("Duplicate DT_SYMTAB"); } }
            DT_STRSZ => { if strsz.replace(value).is_some() { return Err("Duplicate DT_STRSZ"); } }
            DT_SYMENT => { if syment.replace(value).is_some() { return Err("Duplicate DT_SYMENT"); } }
            DT_VERSYM => { if versym.replace(value).is_some() { return Err("D52 duplicate DT_VERSYM"); } }
            DT_VERDEF => { if verdef.replace(value).is_some() { return Err("D52 duplicate DT_VERDEF"); } }
            DT_VERDEFNUM => { if verdefnum.replace(value).is_some() { return Err("D52 duplicate DT_VERDEFNUM"); } }
            DT_VERNEED => { if verneed.replace(value).is_some() { return Err("D52 duplicate DT_VERNEED"); } }
            DT_VERNEEDNUM => { if verneednum.replace(value).is_some() { return Err("D52 duplicate DT_VERNEEDNUM"); } }
            7 | 8 | 9 | 12 | 13 | 25 | 26 | 27 | 28 => {},
            _ => return Err("D47 unsupported PT_DYNAMIC tag"),
        }
    }
    if !terminated { return Err("D47 PT_DYNAMIC lacks DT_NULL"); }
    if strtab.is_none() && symtab.is_none() && strsz.is_none() && syment.is_none() {
        if hash.is_some() || gnu_hash.is_some() { return Err("Dynamic hash table lacks STRTAB/SYMTAB metadata"); }
        if needed_count != 0 { return Err("DT_NEEDED requires bounded dynamic symbol metadata"); }
        return Ok(None);
    }
    let (Some(str_addr), Some(sym_addr), Some(string_size), Some(symbol_size)) =
        (strtab, symtab, strsz, syment) else {
        return Err("D47 incomplete dynamic symbol metadata");
    };
    if symbol_size != 24 || string_size == 0 || string_size > 4096 {
        return Err("D47 invalid DT_STRSZ/DT_SYMENT");
    }
    let strtab_offset = vaddr_to_file_offset(image, phoff, phnum, str_addr, string_size)?;
    let symbol_count = if let Some(hash_addr) = hash {
        let hash_off = vaddr_to_file_offset(image, phoff, phnum, hash_addr, 8)?;
        let buckets = u32_at(image, hash_off)? as u64;
        let chains = u32_at(image, hash_off + 4)? as u64;
        if buckets == 0 || chains == 0 || chains > 128 { return Err("D47 DT_HASH symbol count outside bound"); }
        let hash_bytes = 8u64.checked_add(4u64.checked_mul(buckets.checked_add(chains)
            .ok_or("D47 hash geometry overflow")?).ok_or("D47 hash size overflow")?)
            .ok_or("D47 hash size overflow")?;
        let _ = vaddr_to_file_offset(image, phoff, phnum, hash_addr, hash_bytes)?;
        let count = chains as usize;
        if let Some(gnu_address) = gnu_hash {
            let gnu_count = derive_gnu_hash_symbol_count(image, phoff, phnum, gnu_address)?;
            if gnu_count != count { return Err("D50 DT_GNU_HASH-derived count disagrees with DT_HASH"); }
        }
        count
    } else if let Some(gnu_address) = gnu_hash {
        derive_gnu_hash_symbol_count(image, phoff, phnum, gnu_address)?
    } else {
        return Err("Dynamic symbol metadata requires DT_HASH or DT_GNU_HASH");
    };
    let symtab_bytes = (symbol_count as u64).checked_mul(24).ok_or("D50 symtab size overflow")?;
    let symtab_offset = vaddr_to_file_offset(image, phoff, phnum, sym_addr, symtab_bytes)?;
    for dep_index in 0..needed_count {
        let offset = needed_lens[dep_index];
        if offset >= string_size as usize { return Err("D47 DT_NEEDED string offset outside DT_STRTAB"); }
        let mut cursor = strtab_offset.checked_add(offset).ok_or("D47 needed string offset overflow")?;
        let string_end = strtab_offset.checked_add(string_size as usize).ok_or("D47 string table end overflow")?;
        let mut name_len = 0usize;
        while cursor < string_end && image[cursor] != 0 {
            if name_len >= 63 { return Err("D47 dependency name exceeds bound"); }
            needed[dep_index][name_len] = image[cursor]; name_len += 1; cursor += 1;
        }
        if cursor >= string_end || name_len == 0 { return Err("D47 DT_NEEDED is not NUL terminated"); }
        let name = &needed[dep_index][..name_len];
        if name.contains(&b'/') || name.contains(&b'\\')
            || name.len() == 1 && name[0] == b'.'
            || name.len() == 2 && name[0] == b'.' && name[1] == b'.' {
            return Err("D47 dependency must be a root-level filename");
        }
        core::str::from_utf8(name).map_err(|_| "D47 dependency name is not UTF-8")?;
        needed_lens[dep_index] = name_len;
    }
    let versions = d52_parse_version_metadata(image, phoff, phnum, symbol_count,
        strtab_offset, string_size as usize, versym, verneed, verneednum, verdef, verdefnum)?;
    let metadata = SymbolMetadata { strtab_offset, strtab_size: string_size as usize, symtab_offset,
        symbol_count, needed, needed_lens, needed_count, versions };
    if let Some(gnu_address) = gnu_hash {
        validate_gnu_hash_table(image, phoff, phnum, gnu_address, metadata, hash.is_some())?;
    }
    Ok(Some(metadata))
}

fn symbol_name(image: &[u8], meta: SymbolMetadata, index: usize) -> Result<([u8; MAX_D46_SYMBOL_NAME], usize), &'static str> {
    if index >= meta.symbol_count { return Err("D50 relocation symbol index outside bounded dynamic symbol count"); }
    let at = meta.symtab_offset.checked_add(index.checked_mul(24).ok_or("D46 symbol index overflow")?).ok_or("D46 symbol offset overflow")?;
    let name_offset = u32_at(image, at)? as usize;
    if name_offset >= meta.strtab_size { return Err("D46 symbol name offset outside DT_STRTAB"); }
    let start = meta.strtab_offset.checked_add(name_offset).ok_or("D46 symbol string offset overflow")?;
    let mut name = [0u8; MAX_D46_SYMBOL_NAME];
    let mut len = 0usize;
    let mut cursor = start;
    while cursor < meta.strtab_offset + meta.strtab_size && image[cursor] != 0 {
        if len >= MAX_D46_SYMBOL_NAME { return Err("D46 symbol name exceeds bound"); }
        name[len] = image[cursor]; len += 1; cursor += 1;
    }
    if cursor >= meta.strtab_offset + meta.strtab_size || len == 0 { return Err("D46 symbol name is empty or unterminated"); }
    Ok((name, len))
}

fn collect_dependency_exports(image: &[u8], meta: SymbolMetadata, phoff: usize, phnum: usize, bias: u64)
    -> Result<ExportTable, &'static str> {
    let mut table = ExportTable { entries: [EMPTY_EXPORT; MAX_D46_SYMBOLS], len: 0 };
    for index in 1..meta.symbol_count {
        let at = meta.symtab_offset + index * 24;
        let name_offset = u32_at(image, at)? as usize;
        let info = image[at + 4];
        let other = image[at + 5];
        let section = u16_at(image, at + 6)?;
        let value = u64_at(image, at + 8)?;
        let binding = info >> 4;
        let kind = info & 0x0f;
        let visibility = other & 3;
        if section == 0 || name_offset == 0 || (binding != 1 && binding != 2) || (visibility != 0 && visibility != 3) || kind != 2 { continue; }
        let (name, name_len) = symbol_name(image, meta, index)?;
        if name_len == 0 { continue; }
        let (version_index, version_hidden) = d52_symbol_version(image, meta, index)?;
        let version = if version_index >= 2 {
            Some(d52_find_version(&meta.versions.definitions, meta.versions.definitions_len, version_index)
                .ok_or("D52 exported symbol version lacks DT_VERDEF mapping")?)
        } else { None };
        let mut executable_definition = false;
        for ph_index in 0..phnum {
            let ph = read_phdr(image, phoff, ph_index)?;
            if ph.kind == PT_LOAD && ph.flags & PF_X != 0 && value >= ph.vaddr
                && value < ph.vaddr.checked_add(ph.memsz).ok_or("D46 export range overflow")? {
                executable_definition = true; break;
            }
        }
        if !executable_definition { return Err("D46 exported function is outside executable PT_LOAD"); }
        if table.len == MAX_D46_SYMBOLS { return Err("D46 dependency export count exceeds bound"); }
        let (version_hash, version_name, version_name_len, versioned) = match version {
            Some(entry) => (entry.hash, entry.name, entry.name_len, true),
            None => (0, [0; D52_MAX_VERSION_NAME], 0, false),
        };
        let default_version = !versioned || !version_hidden;
        if table.entries[..table.len].iter().any(|old|
            old.name_len == name_len && old.name[..name_len] == name[..name_len]
                && old.versioned == versioned && old.version_hash == version_hash
                && old.version_name_len == version_name_len
                && old.version_name[..old.version_name_len] == version_name[..version_name_len]) {
            return Err("D52 duplicate exported symbol name/version pair");
        }
        table.entries[table.len] = ExportSymbol { name, name_len,
            value: bias.checked_add(value).ok_or("D46 exported symbol address overflow")?,
            version_hash, version_name, version_name_len, versioned, default_version };
        table.len += 1;
    }
    if table.len == 0 { return Err("D46 dependency exports no supported global functions"); }
    Ok(table)
}

fn d52_select_export(name: &[u8], required: Option<D52VersionEntry>,
    exports: &ExportTable) -> Result<u64, &'static str>
{
    for export in &exports.entries[..exports.len] {
        if export.name_len != name.len() || &export.name[..export.name_len] != name { continue; }
        let matches = match required {
            Some(need) => export.versioned && export.version_hash == need.hash
                && export.version_name_len == need.name_len
                && export.version_name[..export.version_name_len] == need.name[..need.name_len],
            None => !export.versioned || export.default_version,
        };
        if matches {
            // ExportTable order is dependency search order. The first eligible
            // definition wins, preserving ELF interposition semantics.
            return Ok(export.value);
        }
    }
    Err(if required.is_some() {
        "D52 no dependency export satisfies the exact GNU symbol version"
    } else { "D48 unresolved dependency-side function symbol" })
}

fn d52_resolve_export(image: &[u8], meta: SymbolMetadata, symbol_index: usize,
    exports: &ExportTable) -> Result<u64, &'static str>
{
    let (name, name_len) = symbol_name(image, meta, symbol_index)?;
    let (version_index, _) = d52_symbol_version(image, meta, symbol_index)?;
    let required = if version_index >= 2 {
        Some(d52_find_version(&meta.versions.needs, meta.versions.needs_len, version_index)
            .ok_or("D52 imported symbol version lacks DT_VERNEED mapping")?)
    } else { None };
    d52_select_export(&name[..name_len], required, exports)
}

fn apply_d46_main_relocations(image: &[u8], main: &DynamicMain, exports: &ExportTable,
                              space: &mut AddressSpace) -> Result<(usize, usize), &'static str> {
    let Some(table) = main.relocations else { return Ok((0, 0)); };
    let meta = main.symbols;
    let mut relative_count = 0usize;
    let mut symbol_count = 0usize;
    for index in 0..table.count {
        let at = table.file_offset.checked_add(index.checked_mul(24).ok_or("D46 RELA index overflow")?).ok_or("D46 RELA offset overflow")?;
        let target = u64_at(image, at)?;
        let info = u64_at(image, at + 8)?;
        let addend = u64_at(image, at + 16)? as i64;
        let kind = info as u32;
        let symbol_index = (info >> 32) as usize;
        if target & 7 != 0 { return Err("D46 relocation target is not 8-byte aligned"); }
        let mut writable = false;
        for ph_index in 0..main.phnum {
            let ph = read_phdr(image, main.phoff, ph_index)?;
            if ph.kind == PT_LOAD && ph.flags & PF_W != 0 && target >= ph.vaddr
                && target.checked_add(8).ok_or("D46 target overflow")? <= ph.vaddr.checked_add(ph.memsz).ok_or("D46 PT_LOAD overflow")? {
                writable = true; break;
            }
        }
        if !writable { return Err("D46 relocation target is outside writable main PT_LOAD"); }
        let value = match kind {
            8 if symbol_index == 0 => {
                relative_count += 1;
                if addend >= 0 { addend as u64 } else { 0u64.checked_sub(addend.wrapping_neg() as u64).ok_or("D46 RELATIVE addend underflow")? }
            }
            6 | 7 => {
                let meta = meta.ok_or("D46 symbol relocation lacks main DT_SYMTAB metadata")?;
                if symbol_index == 0 { return Err("D46 symbol relocation has symbol index zero"); }
                let sym_at = meta.symtab_offset.checked_add(symbol_index.checked_mul(24).ok_or("D46 main symbol index overflow")?).ok_or("D46 main symbol offset overflow")?;
                if symbol_index >= meta.symbol_count || u16_at(image, sym_at + 6)? != 0 {
                    return Err("D46 main relocation symbol must be undefined and bounded");
                }
                let info_byte = image[sym_at + 4];
                if ((info_byte >> 4) != 1 && (info_byte >> 4) != 2) || (info_byte & 0x0f) != 2
                    || ((image[sym_at + 5] & 3) != 0 && (image[sym_at + 5] & 3) != 3) {
                    return Err("D46 only default/protected global/weak undefined function symbols are supported");
                }
                let symbol_address = d52_resolve_export(image, meta, symbol_index, exports)?;
                symbol_count += 1;
                if addend >= 0 { symbol_address.checked_add(addend as u64).ok_or("D46 symbol relocation addend overflow")? }
                else { symbol_address.checked_sub(addend.wrapping_neg() as u64).ok_or("D46 negative symbol relocation addend underflow")? }
            }
            _ => return Err("D46 unsupported main-image relocation type or symbol index"),
        };
        space.write_user_u64(target, value)?;
    }
    Ok((relative_count, symbol_count))
}

fn parse_dynamic_main(image: &[u8]) -> Result<DynamicMain, &'static str> {
    let (entry, phoff, phnum) = validate_elf_header(image, ET_EXEC)?;
    let mut interp = [0u8; MAX_INTERP_PATH];
    let mut interp_len = 0usize;
    let mut load_count = 0usize;
    let mut entry_ok = false;
    let mut phdr_address = 0u64;
    for i in 0..phnum {
        let ph = read_phdr(image, phoff, i)?;
        if ph.kind == PT_INTERP {
            if interp_len != 0 || ph.filesz < 2 || ph.filesz as usize > MAX_INTERP_PATH
                || ph.offset.checked_add(ph.filesz).ok_or("PT_INTERP range overflow")? > image.len() as u64
            { return Err("Invalid or duplicate PT_INTERP"); }
            let bytes = &image[ph.offset as usize..(ph.offset + ph.filesz) as usize];
            if bytes[bytes.len()-1] != 0 || bytes[..bytes.len()-1].contains(&0) || bytes[0] != b'/'
            { return Err("PT_INTERP must be a single absolute NUL-terminated path"); }
            interp[..bytes.len()-1].copy_from_slice(&bytes[..bytes.len()-1]);
            interp_len = bytes.len()-1;
        } else if ph.kind == PT_LOAD {
            validate_segment(image, ph)?;
            let (_, end) = page_range(ph)?;
            let start = ph.vaddr & !(PAGE-1);
            if start < STACK_TOP && end > STACK_PAGE { return Err("Main ELF overlaps initial stack"); }
            if entry >= ph.vaddr && entry < ph.vaddr + ph.memsz && ph.flags & PF_X != 0 { entry_ok = true; }
            if ph.offset <= phoff as u64 && phoff as u64 + phnum as u64 * PHDR_SIZE as u64 <= ph.offset + ph.filesz {
                phdr_address = ph.vaddr.checked_add(phoff as u64 - ph.offset).ok_or("AT_PHDR overflow")?;
            }
            load_count += 1;
        }
    }
    if interp_len == 0 || load_count == 0 || !entry_ok || phdr_address == 0 {
        return Err("PT_INTERP main image lacks a valid executable segment, entry or in-memory phdr table");
    }
    core::str::from_utf8(&interp[..interp_len]).map_err(|_| "PT_INTERP path is not UTF-8")?;
    let relocations = parse_dynamic_table(image, phoff, phnum)?;
    let symbols = parse_symbol_metadata(image, phoff, phnum)?;
    let lifecycle = d53_parse_lifecycle_metadata(image, phoff, phnum)?;
    Ok(DynamicMain { entry, phoff, phnum, phdr_address, interp, interp_len, relocations, symbols, lifecycle })
}

fn parse_interpreter(image: &[u8]) -> Result<DynamicImage, &'static str> {
    let (entry, phoff, phnum) = validate_elf_header(image, ET_DYN)?;
    let mut load_count = 0usize;
    let mut entry_ok = false;
    for i in 0..phnum {
        let ph = read_phdr(image, phoff, i)?;
        if ph.kind == PT_INTERP { return Err("Nested PT_INTERP is unsupported"); }
        if ph.kind != PT_LOAD { continue; }
        if ph.memsz == 0 || ph.filesz > ph.memsz || ph.flags & !(PF_R|PF_W|PF_X) != 0
            || ph.flags & PF_R == 0 || ph.flags & PF_W != 0 && ph.flags & PF_X != 0
            || ph.offset.checked_add(ph.filesz).ok_or("Interpreter file range overflow")? > image.len() as u64
            || ph.align > 1 && (!ph.align.is_power_of_two() || ph.vaddr % ph.align != ph.offset % ph.align)
        { return Err("Invalid interpreter PT_LOAD segment"); }
        let mapped = ph.vaddr.checked_add(INTERPRETER_BASE).ok_or("Interpreter load bias overflow")?;
        let end = mapped.checked_add(ph.memsz).ok_or("Interpreter memory range overflow")?;
        if mapped < PAGE || end > USER_LIMIT { return Err("Interpreter segment outside user range"); }
        let page_start = mapped & !(PAGE-1);
        let page_end = page_ceil(end)?;
        if page_start < STACK_TOP && page_end > STACK_PAGE { return Err("Interpreter overlaps initial stack"); }
        if entry >= ph.vaddr && entry < ph.vaddr + ph.memsz && ph.flags & PF_X != 0 { entry_ok = true; }
        load_count += 1;
    }
    if load_count == 0 || !entry_ok { return Err("Interpreter entry is not executable"); }
    let relocations = parse_dynamic_table(image, phoff, phnum)?;
    if relocations.is_none() { return Err("D45 interpreter requires a non-empty DT_RELA relocation table"); }
    let lifecycle = d53_parse_lifecycle_metadata(image, phoff, phnum)?;
    Ok(DynamicImage { entry, phoff, phnum, relocations, lifecycle })
}

fn load_segments_biased(image: &[u8], phoff: usize, phnum: usize, entry: u64, bias: u64,
                        space: &mut AddressSpace) -> Result<(usize, u64), &'static str> {
    let mut count = 0usize;
    let mut entry_frame = 0u64;
    for i in 0..phnum {
        let ph = read_phdr(image, phoff, i)?;
        if ph.kind != PT_LOAD { continue; }
        let mapped_start = ph.vaddr.checked_add(bias).ok_or("ELF load bias overflow")?;
        let mapped_end = mapped_start.checked_add(ph.memsz).ok_or("ELF mapped range overflow")?;
        let start = mapped_start & !(PAGE-1);
        let end = page_ceil(mapped_end)?;
        for j in 0..i {
            let old = read_phdr(image, phoff, j)?;
            if old.kind == PT_LOAD {
                let old_start = old.vaddr.checked_add(bias).ok_or("ELF overlap bias overflow")? & !(PAGE-1);
                let old_end = page_ceil(old.vaddr.checked_add(bias).and_then(|v| v.checked_add(old.memsz)).ok_or("ELF overlap range overflow")?)?;
                if start < old_end && old_start < end { return Err("Overlapping ELF load-segment pages"); }
            }
        }
        let mut page = start;
        while page < end {
            let frame = space.map_zeroed_user_page(page, UserPageFlags {
                writable: ph.flags & PF_W != 0,
                executable: ph.flags & PF_X != 0,
            })?;
            let destination = hhdm::phys_to_virt(frame).ok_or("ELF destination frame lacks HHDM mapping")?;
            if ph.flags & PF_X != 0 && entry.checked_add(bias).map_or(false, |e| e >= mapped_start && e < mapped_end)
                && page == ((entry + bias) & !(PAGE-1)) { entry_frame = frame; }
            let file_end = mapped_start.checked_add(ph.filesz).ok_or("ELF file mapping overflow")?;
            let copy_start = core::cmp::max(page, mapped_start);
            let copy_end = core::cmp::min(page + PAGE, file_end);
            if copy_start < copy_end {
                let source = (ph.offset + copy_start - mapped_start) as usize;
                let target = (copy_start - page) as usize;
                let length = (copy_end - copy_start) as usize;
                unsafe { core::ptr::copy_nonoverlapping(image.as_ptr().add(source), destination.add(target), length); }
            }
            page += PAGE;
        }
        count += 1;
    }
    if entry_frame == 0 { return Err("ELF entry has no executable backing frame"); }
    Ok((count, entry_frame))
}

fn install_interpreter_stack(space: &mut AddressSpace, main: &DynamicMain,
                             interpreter_base: u64, lifecycle_manifest: u64,
                             args: &aera_linux_abi::ExecArgs) -> Result<u64, &'static str> {
    let frame = space.map_zeroed_user_page(STACK_PAGE, UserPageFlags { writable: true, executable: false })?;
    let stack = hhdm::phys_to_virt(frame).ok_or("User stack frame has no HHDM mapping")?;
    // D74: argc/argv/envp from execve, then the Linux x86-64 auxv
    // values this loader knows, AT_NULL terminated by the packer.
    // The interpreter fixture walks the vectors generically; it no
    // longer assumes argc=0 at a fixed auxv offset.
    let auxv: [(u64, u64); 7] = [
        (AT_PHDR, main.phdr_address),
        (AT_PHENT, PHDR_SIZE as u64),
        (AT_PHNUM, main.phnum as u64),
        (AT_PAGESZ, PAGE),
        (AT_BASE, interpreter_base),
        (AT_ENTRY, main.entry),
        (AT_AERA_LIFECYCLE, lifecycle_manifest),
    ];
    let page = unsafe { core::slice::from_raw_parts_mut(stack, PAGE as usize) };
    aera_linux_abi::pack_exec_stack(
        STACK_TOP,
        args,
        &auxv,
        aera_linux_abi::EXEC_STACK_RESERVE,
        page,
    )
    .map_err(|_| "execve argument block exceeds the initial stack page")
}

fn with_vfs_exec_image<T>(path: &str, f: impl FnOnce(&[u8]) -> Result<T, &'static str>) -> Result<T, &'static str> {
    if VFS_EXEC_IMAGE_BUSY.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        return Err("VFS executable scratch buffer is busy");
    }
    let result = (|| {
        let mut metadata = crate::vfs::Metadata { kind: crate::vfs::NodeKind::File, size: 0, read_only: true, inode: 0, blocks_512: 0 };
        crate::vfs::root_stat(path, &mut metadata).map_err(|_| "VFS executable path was not found")?;
        if metadata.kind != crate::vfs::NodeKind::File { return Err("VFS executable path is not a regular file"); }
        let len = usize::try_from(metadata.size).map_err(|_| "VFS executable size overflow")?;
        if len == 0 || len > MAX_VFS_EXEC_IMAGE { return Err("VFS executable exceeds bounded image limit"); }
        let ptr = core::ptr::addr_of_mut!(VFS_EXEC_IMAGE).cast::<u8>();
        let image = unsafe { core::slice::from_raw_parts_mut(ptr, len) };
        let mut offset = 0usize;
        while offset < len {
            let count = crate::vfs::root_read(path, offset as u64, &mut image[offset..]).map_err(|_| "VFS executable read failed")?;
            if count == 0 || count > len-offset { return Err("VFS executable ended before stat size"); }
            offset += count;
        }
        f(image)
    })();
    VFS_EXEC_IMAGE_BUSY.store(false, Ordering::Release);
    result
}

#[derive(Clone, Copy)]
struct DependencyNode {
    name: [u8; 64],
    name_len: usize,
}

const EMPTY_DEPENDENCY_NODE: DependencyNode = DependencyNode { name: [0; 64], name_len: 0 };

// D53-R2 groundwork: keep load-slot identity separate from constructor order.
// Dependency discovery is pre-order (needed for stable mapping slots); this
// bounded post-order list records each completed object after its children.
// The Ring-3 interpreter will consume this order once the runtime manifest is
// wired through the initial stack.
#[derive(Clone, Copy)]
struct DependencyLifecycleOrder {
    indices: [usize; MAX_D47_DEPENDENCIES],
    len: usize,
}

impl DependencyLifecycleOrder {
    const fn new() -> Self {
        Self { indices: [usize::MAX; MAX_D47_DEPENDENCIES], len: 0 }
    }

    fn push_completed(&mut self, index: usize) -> Result<(), &'static str> {
        if index >= MAX_D47_DEPENDENCIES || self.len >= MAX_D47_DEPENDENCIES {
            return Err("D53 dependency lifecycle order exceeds configured bound");
        }
        if self.indices[..self.len].contains(&index) {
            return Err("D53 dependency lifecycle order contains duplicate object");
        }
        self.indices[self.len] = index;
        self.len += 1;
        Ok(())
    }
}

// Depth-first discovery records each object before visiting its children. A
// back-edge into the active ancestry is a cycle; an edge to an already
// completed node is a harmless duplicate reference and is not loaded twice.
fn d47_existing_dependency(name: &[u8], nodes: &[DependencyNode; MAX_D47_DEPENDENCIES],
                            count: usize, ancestry: &[usize; MAX_D47_DEPENDENCIES],
                            depth: usize) -> Result<Option<usize>, &'static str> {
    for existing in 0..count {
        if nodes[existing].name_len == name.len() && &nodes[existing].name[..name.len()] == name {
            if ancestry[..depth].contains(&existing) { return Err("D47 dependency cycle detected"); }
            return Ok(Some(existing));
        }
    }
    Ok(None)
}

fn discover_d47_dependency(name: &[u8], nodes: &mut [DependencyNode; MAX_D47_DEPENDENCIES],
                           count: &mut usize, ancestry: &mut [usize; MAX_D47_DEPENDENCIES],
                           lifecycle_order: &mut DependencyLifecycleOrder,
                           depth: usize) -> Result<(), &'static str> {
    if name.is_empty() || name.len() >= 64 || name.contains(&b'/') || name.contains(&b'\\') {
        return Err("D47 dependency path is invalid");
    }
    // FAT32 lookup is case-insensitive. Canonicalize ASCII root names before
    // graph identity checks so case variants cannot map the same file twice.
    let mut canonical_name = [0u8; 64];
    for (index, byte) in name.iter().enumerate() {
        if !byte.is_ascii() { return Err("D47 dependency filename must be ASCII"); }
        canonical_name[index] = byte.to_ascii_uppercase();
    }
    let name = &canonical_name[..name.len()];
    if d47_existing_dependency(name, nodes, *count, ancestry, depth)?.is_some() {
        return Ok(());
    }
    if *count >= MAX_D47_DEPENDENCIES || depth >= MAX_D47_DEPENDENCIES {
        return Err("D47 dependency graph exceeds configured object/depth bound");
    }
    let index = *count;
    nodes[index].name[..name.len()].copy_from_slice(name);
    nodes[index].name_len = name.len();
    *count += 1;
    ancestry[depth] = index;

    let mut path_bytes = [0u8; 65];
    path_bytes[0] = b'/';
    path_bytes[1..1 + name.len()].copy_from_slice(name);
    let path = core::str::from_utf8(&path_bytes[..1 + name.len()]).map_err(|_| "D47 dependency name is not UTF-8")?;
    let parsed = with_vfs_exec_image(path, |image| {
        let (_, phoff, phnum) = validate_elf_header(image, ET_DYN)?;
        for i in 0..phnum {
            if read_phdr(image, phoff, i)?.kind == PT_INTERP { return Err("D47 dependency PT_INTERP is unsupported"); }
        }
        let metadata = parse_symbol_metadata(image, phoff, phnum)?.ok_or("D50 dependency lacks DT_HASH/DT_GNU_HASH/STRTAB/SYMTAB")?;
        // D48 validates and applies each object's own RELA table after the
        // complete dependency graph has been mapped and its exports collected.
        let _relocations = parse_dynamic_table(image, phoff, phnum)?;
        Ok((metadata.needed, metadata.needed_lens, metadata.needed_count))
    });
    let (children, child_lens, child_count) = match parsed {
        Ok(value) => value,
        Err(error) => {
            kprintln!("[LINUX-ABI] FAIL: D47 dependency {} discovery: {}.", path, error);
            return Err(error);
        }
    };
    for child in 0..child_count {
        discover_d47_dependency(&children[child][..child_lens[child]], nodes, count, ancestry,
            lifecycle_order, depth + 1)?;
    }
    // A node enters constructor order only after all of its dependencies.
    // Duplicate edges return before this point, so each unique object appears
    // exactly once in the order list.
    lifecycle_order.push_completed(index)?;
    Ok(())
}

fn load_d47_dependency(image: &[u8], bias: u64, space: &mut AddressSpace,
                       exports: &mut ExportTable) -> Result<usize, &'static str> {
    let (entry, phoff, phnum) = validate_elf_header(image, ET_DYN)?;
    for i in 0..phnum {
        let ph = read_phdr(image, phoff, i)?;
        if ph.kind == PT_INTERP { return Err("D47 dependency PT_INTERP is unsupported"); }
        if ph.kind == PT_LOAD {
            if ph.memsz == 0 || ph.filesz > ph.memsz || ph.flags & !(PF_R|PF_W|PF_X) != 0
                || ph.flags & PF_R == 0 || ph.flags & PF_W != 0 && ph.flags & PF_X != 0
                || ph.offset.checked_add(ph.filesz).ok_or("D47 dependency file range overflow")? > image.len() as u64
                || ph.align > 1 && (!ph.align.is_power_of_two() || ph.vaddr % ph.align != ph.offset % ph.align) {
                return Err("D47 invalid dependency PT_LOAD");
            }
            let mapped = ph.vaddr.checked_add(bias).ok_or("D47 dependency load-bias overflow")?;
            let mapped_end = mapped.checked_add(ph.memsz).ok_or("D47 dependency memory range overflow")?;
            let slot_end = bias.checked_add(D47_DEPENDENCY_SLOT_SIZE).ok_or("D47 dependency slot overflow")?;
            if mapped < bias || mapped_end > slot_end || mapped < PAGE || mapped_end > USER_LIMIT {
                return Err("D47 dependency segment escapes its deterministic load slot");
            }
            let page_start = mapped & !(PAGE - 1);
            let page_end = page_ceil(mapped_end)?;
            if page_start < STACK_TOP && page_end > STACK_PAGE { return Err("D47 dependency overlaps user stack"); }
            if page_start < INTERPRETER_BASE + 0x0200_0000 && page_end > INTERPRETER_BASE {
                return Err("D47 dependency overlaps interpreter reservation");
            }
        }
    }
    let lifecycle = d53_parse_lifecycle_metadata(image, phoff, phnum)?;
    kprintln!("[LINUX-ABI] PASS: D53 dependency lifecycle metadata validated at {:#x} (init={}, init_array={}, fini={}, fini_array={}); execution remains in Ring-3 interpreter.",
        bias, lifecycle.init.is_some(), lifecycle.init_array_count,
        lifecycle.fini.is_some(), lifecycle.fini_array_count);
    let (segments, _) = load_segments_biased(image, phoff, phnum, entry, bias, space)?;
    let metadata = parse_symbol_metadata(image, phoff, phnum)?.ok_or("D47 dependency lacks dynamic symbol metadata")?;
    let table = collect_dependency_exports(image, metadata, phoff, phnum, bias)?;
    for item in &table.entries[..table.len] {
        if exports.len == MAX_D46_SYMBOLS { return Err("D47 aggregate export count exceeds bound"); }
        if exports.entries[..exports.len].iter().any(|old|
            old.name_len == item.name_len && old.name[..old.name_len] == item.name[..item.name_len]
                && old.versioned == item.versioned && old.version_hash == item.version_hash
                && old.version_name_len == item.version_name_len
                && old.version_name[..old.version_name_len] == item.version_name[..item.version_name_len]) {
            return Err("D52 duplicate global function export version across dependencies");
        }
        exports.entries[exports.len] = *item;
        exports.len += 1;
    }
    Ok(segments)
}

fn d48_add_signed(base: u64, addend: i64) -> Result<u64, &'static str> {
    if addend >= 0 {
        base.checked_add(addend as u64).ok_or("D48 relocation addend overflow")
    } else {
        base.checked_sub(addend.wrapping_neg() as u64).ok_or("D48 negative relocation addend underflow")
    }
}

fn d48_resolve_symbol(image: &[u8], meta: SymbolMetadata, symbol_index: usize,
                      phoff: usize, phnum: usize, bias: u64,
                      exports: &ExportTable) -> Result<u64, &'static str> {
    if symbol_index == 0 || symbol_index >= meta.symbol_count {
        return Err("D48 relocation symbol index is zero or outside DT_HASH bounds");
    }
    let at = meta.symtab_offset.checked_add(
        symbol_index.checked_mul(24).ok_or("D48 symbol index overflow")?
    ).ok_or("D48 symbol table offset overflow")?;
    let info = image[at + 4];
    let other = image[at + 5];
    let section = u16_at(image, at + 6)?;
    let value = u64_at(image, at + 8)?;
    let binding = info >> 4;
    let kind = info & 0x0f;
    let visibility = other & 3;
    if kind != 2 || (binding != 0 && binding != 1 && binding != 2)
        || (visibility != 0 && visibility != 3) {
        return Err("D48 supports only local/global/weak default/protected function symbols");
    }

    // A definition in the current object is bound to that object. Undefined
    // references are resolved against the fully collected dependency graph.
    if section != 0 {
        let mut executable_definition = false;
        for ph_index in 0..phnum {
            let ph = read_phdr(image, phoff, ph_index)?;
            if ph.kind == PT_LOAD && ph.flags & PF_X != 0 && value >= ph.vaddr
                && value < ph.vaddr.checked_add(ph.memsz).ok_or("D48 symbol segment overflow")? {
                executable_definition = true;
                break;
            }
        }
        if !executable_definition {
            return Err("D48 defined function symbol is outside executable PT_LOAD");
        }
        return bias.checked_add(value).ok_or("D48 local symbol address overflow");
    }

    if binding == 0 {
        return Err("D48 undefined local function symbol cannot be resolved");
    }
    d52_resolve_export(image, meta, symbol_index, exports)
}

fn apply_d48_dependency_relocations(image: &[u8], phoff: usize, phnum: usize,
                                    table: Option<RelaTable>, meta: Option<SymbolMetadata>,
                                    bias: u64, exports: &ExportTable,
                                    space: &mut AddressSpace)
    -> Result<(usize, usize), &'static str>
{
    let Some(table) = table else { return Ok((0, 0)); };
    let mut relative_count = 0usize;
    let mut symbol_count = 0usize;
    for index in 0..table.count {
        let at = table.file_offset.checked_add(
            index.checked_mul(24).ok_or("D48 RELA index overflow")?
        ).ok_or("D48 RELA offset overflow")?;
        let target_offset = u64_at(image, at)?;
        let info = u64_at(image, at + 8)?;
        let addend = u64_at(image, at + 16)? as i64;
        let relocation_type = info as u32;
        let symbol_index = (info >> 32) as usize;

        if target_offset & 7 != 0 {
            return Err("D48 dependency relocation target is not 8-byte aligned");
        }
        let target_end = target_offset.checked_add(8).ok_or("D48 relocation target range overflow")?;
        let mut writable_target = false;
        for ph_index in 0..phnum {
            let load = read_phdr(image, phoff, ph_index)?;
            if load.kind == PT_LOAD && load.flags & PF_W != 0
                && target_offset >= load.vaddr
                && target_end <= load.vaddr.checked_add(load.memsz).ok_or("D48 PT_LOAD target range overflow")? {
                writable_target = true;
                break;
            }
        }
        if !writable_target {
            return Err("D48 dependency relocation target is outside writable PT_LOAD memory");
        }

        let value = match relocation_type {
            8 if symbol_index == 0 => {
                relative_count += 1;
                d48_add_signed(bias, addend)?
            }
            6 | 7 => {
                let metadata = meta.ok_or("D48 symbol relocation lacks DT_SYMTAB metadata")?;
                let symbol = d48_resolve_symbol(image, metadata, symbol_index,
                                                phoff, phnum, bias, exports)?;
                symbol_count += 1;
                d48_add_signed(symbol, addend)?
            }
            _ => return Err("D48 unsupported dependency-side RELA relocation type"),
        };
        let target = bias.checked_add(target_offset).ok_or("D48 relocation target load-bias overflow")?;
        space.write_user_u64(target, value)?;
    }
    Ok((relative_count, symbol_count))
}

pub(crate) fn load_linux_exec_image(
    path: &str,
    args: &aera_linux_abi::ExecArgs,
) -> Result<LoadedProgram, &'static str> {
    let filesystem_path = match path {
        "/bin/aera-sh" => "/AERASH.ELF",
        "/bin/aera-l2b-child" => "/L2BCHLD.ELF",
        "/bin/aera-d45-dynamic-test" => "/D45MAIN.ELF",
        "/bin/aera-d46-dynamic-test" => "/D46MAIN.ELF",
        "/bin/aera-d47-dynamic-test" | "/bin/aera-d48-dynamic-test" => "/D48MAIN.ELF",
        value if value.starts_with('/') => value,
        _ => return Err("Linux executable path must be absolute"),
    };

    let mut main_info: Option<DynamicMain> = None;
    let mut dynamic_space: Option<AddressSpace> = None;
    let first_image = with_vfs_exec_image(filesystem_path, |image| {
        match parse_dynamic_main(image) {
            Ok(info) => {
                let mut space = AddressSpace::create_kernel()?;
                if let Err(error) = load_segments_biased(image, info.phoff, info.phnum, info.entry, 0, &mut space) {
                    if let Err(rollback_error) = space.destroy_inactive() {
                        kprintln!("[LINUX-ABI] FAIL: main ELF rollback: {}.", rollback_error);
                    }
                    return Err(error);
                }
                main_info = Some(info);
                dynamic_space = Some(space);
                Ok(None)
            }
            Err(_) => {
                let image_len = image.len();
                let loaded = load_exec(image, args)?;
                kprintln!("[LINUX-ABI] PASS: execve loaded {} bytes from persistent VFS path {}.", image_len, filesystem_path);
                Ok(Some(loaded))
            }
        }
    })?;
    if let Some(loaded) = first_image { return Ok(loaded); }

    let main = main_info.ok_or("Main executable metadata was not retained")?;
    kprintln!("[LINUX-ABI] PASS: D53 main-object lifecycle metadata validated (init={}, init_array={}, fini={}, fini_array={}); Ring-3 interpreter owns execution.",
        main.lifecycle.init.is_some(), main.lifecycle.init_array_count,
        main.lifecycle.fini.is_some(), main.lifecycle.fini_array_count);
    let interp_path = core::str::from_utf8(&main.interp[..main.interp_len])
        .expect("PT_INTERP path was validated before address-space allocation");
    let mut space = dynamic_space.ok_or("PT_INTERP address space was not retained")?;
    let mut exports = ExportTable { entries: [EMPTY_EXPORT; MAX_D46_SYMBOLS], len: 0 };
    let mut dependency_nodes = [EMPTY_DEPENDENCY_NODE; MAX_D47_DEPENDENCIES];
    let mut dependency_count = 0usize;
    let mut ancestry = [usize::MAX; MAX_D47_DEPENDENCIES];
    let mut dependency_lifecycle_order = DependencyLifecycleOrder::new();
    if let Some(meta) = main.symbols {
        let discovery: Result<(), &'static str> = (|| {
            for dep_index in 0..meta.needed_count {
                discover_d47_dependency(&meta.needed[dep_index][..meta.needed_lens[dep_index]],
                    &mut dependency_nodes, &mut dependency_count, &mut ancestry,
                    &mut dependency_lifecycle_order, 0)?;
            }
            Ok(())
        })();
        if let Err(error) = discovery {
            if let Err(rollback_error) = space.destroy_inactive() {
                kprintln!("[LINUX-ABI] FAIL: D47 discovery rollback: {}.", rollback_error);
            }
            return Err(error);
        }
    }
    if dependency_lifecycle_order.len != dependency_count {
        if let Err(rollback_error) = space.destroy_inactive() {
            kprintln!("[LINUX-ABI] FAIL: D53 lifecycle-order rollback: {}.", rollback_error);
        }
        return Err("D53 dependency lifecycle order does not cover every unique object");
    }
    kprintln!("[LINUX-ABI] PASS: D53 dependency lifecycle order contains {} unique object(s); Ring-3 constructor and finalizer dispatch are interpreter-owned.", dependency_lifecycle_order.len);

    // Discovery is completed before mapping any dependency, so missing files,
    // duplicate/cyclic graphs and unsupported metadata fail before partial
    // dependency state is committed to the address space.
    for index in 0..dependency_count {
        let node = dependency_nodes[index];
        let mut dependency_path = [0u8; 65];
        dependency_path[0] = b'/';
        dependency_path[1..1 + node.name_len].copy_from_slice(&node.name[..node.name_len]);
        let path = core::str::from_utf8(&dependency_path[..1 + node.name_len]).map_err(|_| "D47 dependency name is not UTF-8")?;
        let bias = DEPENDENCY_BASE.checked_add((index as u64).checked_mul(D47_DEPENDENCY_SLOT_SIZE).ok_or("D47 dependency slot index overflow")?)
            .ok_or("D47 dependency bias overflow")?;
        let loaded_segments = with_vfs_exec_image(path, |image| load_d47_dependency(image, bias, &mut space, &mut exports));
        match loaded_segments {
            Ok(segments) => kprintln!("[LINUX-ABI] PASS: D47 loaded dependency {} at {:#x} ({} PT_LOAD segment(s)); graph node {}/{}.", path, bias, segments, index + 1, dependency_count),
            Err(error) => {
                if let Err(rollback_error) = space.destroy_inactive() {
                    kprintln!("[LINUX-ABI] FAIL: D47 dependency-load rollback: {}.", rollback_error);
                }
                return Err(error);
            }
        }
    }
    if dependency_count != 0 {
        kprintln!("[LINUX-ABI] PASS: D48 dependency graph resolved {} unique object(s), {} exported function(s); duplicate references coalesced and cycles rejected.", dependency_count, exports.len);
    }

    // All dependency mappings and exports now exist. Apply each object's own
    // RELA records in deterministic graph order so cross-object references
    // can resolve regardless of whether the provider was visited first.
    let mut dependency_relative_relocations = 0usize;
    let mut dependency_symbol_relocations = 0usize;
    let dependency_relocation_result: Result<(), &'static str> = (|| {
        for index in 0..dependency_count {
            let node = dependency_nodes[index];
            let mut dependency_path = [0u8; 65];
            dependency_path[0] = b'/';
            dependency_path[1..1 + node.name_len].copy_from_slice(&node.name[..node.name_len]);
            let dependency_path = core::str::from_utf8(&dependency_path[..1 + node.name_len])
                .map_err(|_| "D48 dependency path is not UTF-8")?;
            let bias = DEPENDENCY_BASE.checked_add(
                (index as u64).checked_mul(D47_DEPENDENCY_SLOT_SIZE)
                    .ok_or("D48 dependency slot index overflow")?
            ).ok_or("D48 dependency bias overflow")?;
            let counts = with_vfs_exec_image(dependency_path, |image| {
                let (_, phoff, phnum) = validate_elf_header(image, ET_DYN)?;
                let rela = parse_dynamic_table(image, phoff, phnum)?;
                let symbols = parse_symbol_metadata(image, phoff, phnum)?;
                apply_d48_dependency_relocations(image, phoff, phnum, rela, symbols,
                                                 bias, &exports, &mut space)
            })?;
            dependency_relative_relocations += counts.0;
            dependency_symbol_relocations += counts.1;
        }
        Ok(())
    })();
    if let Err(error) = dependency_relocation_result {
        if let Err(rollback_error) = space.destroy_inactive() {
            kprintln!("[LINUX-ABI] FAIL: D48 dependency-relocation rollback: {}.", rollback_error);
        }
        return Err(error);
    }
    if dependency_relative_relocations != 0 || dependency_symbol_relocations != 0 {
        kprintln!("[LINUX-ABI] PASS: D48 applied {} R_X86_64_RELATIVE and {} GLOB_DAT/JUMP_SLOT relocation(s) inside dependency objects.",
            dependency_relative_relocations, dependency_symbol_relocations);
    }

    let mut relocation_counts = (0usize, 0usize);
    let relocation_result = with_vfs_exec_image(filesystem_path, |image| {
        let parsed = parse_dynamic_main(image)?;
        relocation_counts = apply_d46_main_relocations(image, &parsed, &exports, &mut space)?;
        Ok(())
    });
    if let Err(error) = relocation_result {
        if let Err(rollback_error) = space.destroy_inactive() {
            kprintln!("[LINUX-ABI] FAIL: D46 main-relocation rollback: {}.", rollback_error);
        }
        if error == "D52 no dependency export satisfies the exact GNU symbol version" {
            kprintln!("[LINUX-ABI] PASS: D52 VER_MISSING exact-version relocation rejected; in-progress address space destroyed before execve returned.");
        }
        return Err(error);
    }
    if relocation_counts.1 != 0 {
        kprintln!("[LINUX-ABI] PASS: D48 resolved {} main-image symbol relocation(s) (GLOB_DAT/JUMP_SLOT) across the dependency graph.", relocation_counts.1);
    }
    // D53-R2-R2: materialize a bounded runtime manifest in dependency
    // post-order, followed by the main executable. Mapping slots remain the
    // original pre-order indices; constructor order is a separate sequence.
    let mut lifecycle_manifest = LifecycleRuntimeManifest::new();
    let manifest_result: Result<(), &'static str> = (|| {
        for order_index in 0..dependency_lifecycle_order.len {
            let node_index = dependency_lifecycle_order.indices[order_index];
            let node = dependency_nodes[node_index];
            let mut dependency_path = [0u8; 65];
            dependency_path[0] = b'/';
            dependency_path[1..1 + node.name_len].copy_from_slice(&node.name[..node.name_len]);
            let dependency_path = core::str::from_utf8(&dependency_path[..1 + node.name_len])
                .map_err(|_| "D53 dependency lifecycle path is not UTF-8")?;
            let bias = DEPENDENCY_BASE.checked_add(
                (node_index as u64).checked_mul(D47_DEPENDENCY_SLOT_SIZE)
                    .ok_or("D53 dependency lifecycle slot overflow")?
            ).ok_or("D53 dependency lifecycle bias overflow")?;
            with_vfs_exec_image(dependency_path, |image| {
                let (_, phoff, phnum) = validate_elf_header(image, ET_DYN)?;
                let metadata = d53_parse_lifecycle_metadata(image, phoff, phnum)?;
                let record = d53_runtime_lifecycle_record(metadata, bias)?;
                d53_validate_runtime_lifecycle(image, phoff, phnum, bias, record, &space)?;
                lifecycle_manifest.push(record)
            })?;
        }
        let main_record = d53_runtime_lifecycle_record(main.lifecycle, 0)?;
        with_vfs_exec_image(filesystem_path, |image| {
            d53_validate_runtime_lifecycle(image, main.phoff, main.phnum, 0, main_record, &space)
        })?;
        lifecycle_manifest.push(main_record)?;
        Ok(())
    })();
    if let Err(error) = manifest_result {
        if let Err(rollback_error) = space.destroy_inactive() {
            kprintln!("[LINUX-ABI] FAIL: D53 runtime-manifest validation rollback: {}.", rollback_error);
        }
        return Err(error);
    }
    let lifecycle_manifest_address = match d53_map_lifecycle_manifest(&mut space, &lifecycle_manifest) {
        Ok(address) => address,
        Err(error) => {
            if let Err(rollback_error) = space.destroy_inactive() {
                kprintln!("[LINUX-ABI] FAIL: D53 runtime-manifest mapping rollback: {}.", rollback_error);
            }
            return Err(error);
        }
    };
    kprintln!("[LINUX-ABI] PASS: D53 runtime manifest published read-only at {:#x}; dependency post-order objects={}, main appended=true; interpreter auxv tag={:#x}.",
        lifecycle_manifest_address, lifecycle_manifest.object_count, AT_AERA_LIFECYCLE);

    let mut interpreter_entry = 0u64;
    let mut interpreter_segments = 0usize;
    let interp_result = with_vfs_exec_image(interp_path, |image| {
        let parsed = parse_interpreter(image)?;
        kprintln!("[LINUX-ABI] PASS: D53 interpreter lifecycle metadata validated (init={}, init_array={}, fini={}, fini_array={}).",
            parsed.lifecycle.init.is_some(), parsed.lifecycle.init_array_count,
            parsed.lifecycle.fini.is_some(), parsed.lifecycle.fini_array_count);
        d53_runtime_target_is_executable(
            image, parsed.phoff, parsed.phnum, INTERPRETER_BASE,
            D53_INTERPRETER_FINALIZER_ENTRY,
        )?;
        d53_runtime_target_is_writable(
            image, parsed.phoff, parsed.phnum, INTERPRETER_BASE,
            D53_INTERPRETER_FINALIZER_STACK_TOP - 1,
        )?;
        d53_runtime_target_is_writable(
            image, parsed.phoff, parsed.phnum, INTERPRETER_BASE,
            D53_INTERPRETER_FINALIZER_STACK_TOP - 0x4000,
        )?;
        let (segments, _) = load_segments_biased(image, parsed.phoff, parsed.phnum, parsed.entry, INTERPRETER_BASE, &mut space)?;
        let relocation_count = apply_relative_relocations(image, parsed.phoff, parsed.phnum, parsed.relocations, INTERPRETER_BASE, &mut space)?;
        if relocation_count == 0 { return Err("D45 interpreter completed without applying a relocation"); }
        kprintln!("[LINUX-ABI] PASS: PT_DYNAMIC parsed; {} R_X86_64_RELATIVE relocation(s) applied at bias {:#x}.", relocation_count, INTERPRETER_BASE);
        interpreter_entry = parsed.entry.checked_add(INTERPRETER_BASE).ok_or("Interpreter entry overflow")?;
        interpreter_segments = segments;
        Ok(())
    });
    if let Err(error) = interp_result {
        if let Err(rollback_error) = space.destroy_inactive() {
            kprintln!("[LINUX-ABI] FAIL: interpreter rollback: {}.", rollback_error);
        }
        return Err(error);
    }
    let stack_pointer = match install_interpreter_stack(
        &mut space, &main, INTERPRETER_BASE, lifecycle_manifest_address, args,
    ) {
        Ok(value) => value,
        Err(error) => {
            if let Err(rollback_error) = space.destroy_inactive() {
                kprintln!("[LINUX-ABI] FAIL: initial-stack rollback: {}.", rollback_error);
            }
            return Err(error);
        }
    };
    kprintln!("[LINUX-ABI] PASS: PT_INTERP {} loaded at {:#x}; AT_ENTRY={:#x} placed on initial stack.",
        interp_path, INTERPRETER_BASE, main.entry);
    Ok(LoadedProgram {
        space,
        entry: interpreter_entry,
        stack_pointer,
        segments: interpreter_segments,
        code_frame: 0,
        lifecycle_manifest: Some(lifecycle_manifest_address),
        lifecycle_finalizer: Some(D53_INTERPRETER_FINALIZER_ENTRY),
    })
}

pub(crate) fn create_linux_l2b_test_process() -> Result<u64, &'static str> {
    let loaded = load(&LINUX_L2B_PARENT_ELF)?;
    let entry = loaded.entry;
    let stack_pointer = loaded.stack_pointer;
    let mut space_slot = Some(loaded.space);
    let creation = crate::process::with_process_manager(|manager| {
        manager.create(
            space_slot.take().expect("Linux L2-B address-space ownership invariant"),
            entry,
            stack_pointer,
        ).map(|pid| {
            // This short-lived ABI test is not one of the two workloads used
            // to prove timer-driven round-robin service. Exempt it before it
            // can be dispatched, while retaining normal exit/reap validation.
            manager
                .get_mut(pid)
                .expect("newly created Linux L2-B process must remain present")
                .requires_scheduler_service = false;
            pid
        })
    });
    match creation {
        Ok(Ok(pid)) => {
            kprintln!("[LINUX-ABI] PASS: L2-B execve parent PID {} loaded.", pid);
            Ok(pid)
        }
        Ok(Err((mut failed_space, error))) => {
            if failed_space.destroy().is_err() {
                return Err("Linux L2-B process creation failed and cleanup failed");
            }
            Err(error)
        }
        Err(error) => {
            if let Some(mut failed_space) = space_slot {
                if failed_space.destroy().is_err() {
                    return Err("Linux L2-B manager access failed and cleanup failed");
                }
            }
            Err(error)
        }
    }
}

pub(crate) fn create_linux_l3c_test_process() -> Result<u64, &'static str> {
    let loaded = load(&LINUX_L3C_SMOKE_ELF)?;
    let entry = loaded.entry;
    let stack_pointer = loaded.stack_pointer;
    let mut space_slot = Some(loaded.space);
    let creation = crate::process::with_process_manager(|manager| {
        manager.create(
            space_slot.take().expect("Linux L3-C address-space ownership invariant"),
            entry,
            stack_pointer,
        ).map(|pid| {
            manager
                .get_mut(pid)
                .expect("newly created Linux L3-C process must remain present")
                .requires_scheduler_service = false;
            pid
        })
    });
    match creation {
        Ok(Ok(pid)) => {
            kprintln!("[LINUX-ABI] PASS: L3-C persistent-VFS metadata process PID {} loaded.", pid);
            Ok(pid)
        }
        Ok(Err((mut failed_space, error))) => {
            if failed_space.destroy().is_err() {
                return Err("Linux L3-C process creation failed and cleanup failed");
            }
            Err(error)
        }
        Err(error) => {
            if let Some(mut failed_space) = space_slot {
                if failed_space.destroy().is_err() {
                    return Err("Linux L3-C manager access failed and cleanup failed");
                }
            }
            Err(error)
        }
    }
}

pub(crate) fn create_linux_test_process() -> Result<u64, &'static str> {
    let loaded = load(&LINUX_TEST_ELF)?;
    let entry = loaded.entry;
    let stack_pointer = loaded.stack_pointer;
    let mut space_slot = Some(loaded.space);
    let creation = crate::process::with_process_manager(|manager| {
        manager.create(
            space_slot.take().expect("Linux ELF address-space ownership invariant"),
            entry,
            stack_pointer,
        ).map(|pid| {
            // Linux ABI smoke tests have their own syscall acceptance checks;
            // they are not part of the two-process timer-service benchmark.
            // Set the role before publishing the PID to the scheduler.
            manager
                .get_mut(pid)
                .expect("newly created Linux ABI process must remain present")
                .requires_scheduler_service = false;
            pid
        })
    });
    match creation {
        Ok(Ok(pid)) => {
            kprintln!("[LINUX-ABI] PASS: static ELF64 process PID {} loaded for SYSCALL smoke test.", pid);
            Ok(pid)
        }
        Ok(Err((mut failed_space, error))) => {
            if failed_space.destroy().is_err() { return Err("Linux ELF process creation failed and cleanup failed"); }
            Err(error)
        }
        Err(error) => {
            if let Some(mut failed_space) = space_slot {
                if failed_space.destroy().is_err() { return Err("Linux ELF manager access failed and cleanup failed"); }
            }
            Err(error)
        }
    }
}


#[cfg(test)]
mod d47_dependency_graph_tests {
    use super::*;

    fn node(name: &[u8]) -> DependencyNode {
        let mut value = EMPTY_DEPENDENCY_NODE;
        value.name[..name.len()].copy_from_slice(name);
        value.name_len = name.len();
        value
    }

    #[test]
    fn duplicate_reference_is_coalesced_when_not_active() {
        let mut nodes = [EMPTY_DEPENDENCY_NODE; MAX_D47_DEPENDENCIES];
        nodes[0] = node(b"AERALIB.SO");
        nodes[1] = node(b"AERASEC.SO");
        let ancestry = [1, usize::MAX, usize::MAX, usize::MAX];
        assert_eq!(d47_existing_dependency(b"AERALIB.SO", &nodes, 2, &ancestry, 1), Ok(Some(0)));
    }

    #[test]
    fn active_ancestry_reference_is_rejected_as_cycle() {
        let mut nodes = [EMPTY_DEPENDENCY_NODE; MAX_D47_DEPENDENCIES];
        nodes[0] = node(b"AERALIB.SO");
        nodes[1] = node(b"AERASEC.SO");
        let ancestry = [0, 1, usize::MAX, usize::MAX];
        assert_eq!(d47_existing_dependency(b"AERALIB.SO", &nodes, 2, &ancestry, 2), Err("D47 dependency cycle detected"));
    }

    #[test]
    fn unseen_dependency_is_added_once() {
        let nodes = [EMPTY_DEPENDENCY_NODE; MAX_D47_DEPENDENCIES];
        let ancestry = [usize::MAX; MAX_D47_DEPENDENCIES];
        assert_eq!(d47_existing_dependency(b"NEWLIB.SO", &nodes, 0, &ancestry, 0), Ok(None));
    }

    #[test]
    fn d48_signed_relocation_addends_are_checked() {
        assert_eq!(d48_add_signed(0x5100_1000, 0x20), Ok(0x5100_1020));
        assert_eq!(d48_add_signed(0x5100_1000, -0x20), Ok(0x5100_0fe0));
        assert!(d48_add_signed(0x10, -0x20).is_err());
        assert!(d48_add_signed(u64::MAX, 1).is_err());
    }
}

#[cfg(test)]
mod d50_gnu_hash_tests {
    use super::*;

    fn put32(image: &mut [u8], offset: usize, value: u32) {
        image[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put64(image: &mut [u8], offset: usize, value: u64) {
        image[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn gnu_hash_fixture(first_bucket: u32, chain_hashes: &[u32]) -> [u8; 0x400] {
        let mut image = [0u8; 0x400];
        // One file-backed PT_LOAD maps file offset 0 at virtual address 0x1000.
        put32(&mut image, 64, PT_LOAD);
        put32(&mut image, 68, PF_R | PF_X);
        put64(&mut image, 72, 0);
        put64(&mut image, 80, 0x1000);
        let image_len = image.len() as u64;
        put64(&mut image, 96, image_len);
        put64(&mut image, 104, image_len);
        put64(&mut image, 112, 0x1000);
        // GNU hash table at virtual address 0x1100: one bucket, one bloom
        // words are not needed; symbol indices begin at 2.
        put32(&mut image, 0x100, 1);
        put32(&mut image, 0x104, 2);
        put32(&mut image, 0x108, 1);
        put32(&mut image, 0x10c, 5);
        put64(&mut image, 0x110, 0);
        put32(&mut image, 0x118, first_bucket);
        for (index, hash) in chain_hashes.iter().enumerate() {
            put32(&mut image, 0x11c + index * 4, *hash);
        }
        image
    }

    #[test]
    fn derives_symbol_count_from_gnu_chain_terminator_without_sysv_hash() {
        let image = gnu_hash_fixture(2, &[0x1234, 0x5679]);
        assert_eq!(derive_gnu_hash_symbol_count(&image, 64, 1, 0x1100), Ok(4));
    }

    #[test]
    fn empty_gnu_buckets_preserve_unindexed_symbol_prefix() {
        let image = gnu_hash_fixture(0, &[]);
        assert_eq!(derive_gnu_hash_symbol_count(&image, 64, 1, 0x1100), Ok(2));
    }

    #[test]
    fn rejects_gnu_bucket_outside_bounded_symbol_indices() {
        let image = gnu_hash_fixture(128, &[]);
        assert_eq!(
            derive_gnu_hash_symbol_count(&image, 64, 1, 0x1100),
            Err("D50 GNU hash bucket starts outside bounded symbol indices")
        );
    }
}


// D52: bounded, retained ELF GNU symbol-version metadata. All tables are
// copied into fixed-size kernel-owned records; no image-backed pointers escape.
const D52_MAX_VERSION_RECORDS: usize = 32;
const D52_MAX_VERSION_NAME: usize = 64;

#[derive(Clone, Copy)]
struct D52VersionEntry {
    index: u16,
    hash: u32,
    name: [u8; D52_MAX_VERSION_NAME],
    name_len: usize,
}

const D52_EMPTY_VERSION: D52VersionEntry = D52VersionEntry {
    index: 0, hash: 0, name: [0; D52_MAX_VERSION_NAME], name_len: 0,
};

#[derive(Clone, Copy)]
struct D52VersionMetadata {
    versym_offset: usize,
    has_versym: bool,
    needs: [D52VersionEntry; D52_MAX_VERSION_RECORDS],
    needs_len: usize,
    definitions: [D52VersionEntry; D52_MAX_VERSION_RECORDS],
    definitions_len: usize,
}

const D52_EMPTY_VERSION_METADATA: D52VersionMetadata = D52VersionMetadata {
    versym_offset: 0, has_versym: false,
    needs: [D52_EMPTY_VERSION; D52_MAX_VERSION_RECORDS], needs_len: 0,
    definitions: [D52_EMPTY_VERSION; D52_MAX_VERSION_RECORDS], definitions_len: 0,
};

fn d52_read_version_name(image: &[u8], strtab: usize, strsz: usize, offset: u32)
    -> Result<([u8; D52_MAX_VERSION_NAME], usize), &'static str>
{
    let off = offset as usize;
    let end = strtab.checked_add(strsz).ok_or("D52 DT_STRTAB range overflow")?;
    if off >= strsz || end > image.len() { return Err("D52 version name offset outside DT_STRTAB"); }
    let mut name = [0u8; D52_MAX_VERSION_NAME];
    let mut len = 0usize;
    while off + len < strsz && image[strtab + off + len] != 0 {
        if len == D52_MAX_VERSION_NAME { return Err("D52 version name exceeds bound"); }
        name[len] = image[strtab + off + len];
        len += 1;
    }
    if len == 0 || off + len >= strsz { return Err("D52 version name is empty or unterminated"); }
    core::str::from_utf8(&name[..len]).map_err(|_| "D52 version name is not UTF-8")?;
    Ok((name, len))
}

fn d52_add_version_entry(entries: &mut [D52VersionEntry; D52_MAX_VERSION_RECORDS],
    count: &mut usize, index: u16, hash: u32, name: [u8; D52_MAX_VERSION_NAME],
    name_len: usize) -> Result<(), &'static str>
{
    if index < 2 || index > D52_MAX_VERSION_RECORDS as u16 + 1 || *count >= D52_MAX_VERSION_RECORDS {
        return Err("D52 version index or record count outside bound");
    }
    if entries[..*count].iter().any(|entry| entry.index == index) {
        return Err("D52 duplicate GNU version index");
    }
    entries[*count] = D52VersionEntry { index, hash, name, name_len };
    *count += 1;
    Ok(())
}

fn d52_find_version(entries: &[D52VersionEntry; D52_MAX_VERSION_RECORDS], count: usize,
    index: u16) -> Option<D52VersionEntry>
{
    entries[..count].iter().find(|entry| entry.index == index).copied()
}

fn d52_symbol_version(image: &[u8], meta: SymbolMetadata, symbol_index: usize)
    -> Result<(u16, bool), &'static str>
{
    if symbol_index >= meta.symbol_count { return Err("D52 symbol version index outside DT_SYMTAB"); }
    if !meta.versions.has_versym { return Ok((1, false)); }
    let at = meta.versions.versym_offset.checked_add(
        symbol_index.checked_mul(2).ok_or("D52 VERSYM index overflow")?
    ).ok_or("D52 VERSYM offset overflow")?;
    let raw = u16_at(image, at)?;
    Ok((raw & 0x7fff, raw & 0x8000 != 0))
}

fn d52_parse_version_metadata(image: &[u8], phoff: usize, phnum: usize,
    symbol_count: usize, strtab_offset: usize, strtab_size: usize,
    versym: Option<u64>, verneed: Option<u64>, verneednum: Option<u64>,
    verdef: Option<u64>, verdefnum: Option<u64>) -> Result<D52VersionMetadata, &'static str>
{
    if symbol_count == 0 || symbol_count > 128 { return Err("D52 symbol count exceeds version-table bound"); }
    if versym.is_none() && verneed.is_none() && verneednum.is_none() && verdef.is_none() && verdefnum.is_none() {
        return Ok(D52_EMPTY_VERSION_METADATA);
    }
    let Some(vs_addr) = versym else { return Err("D52 version records require DT_VERSYM"); };
    let vs_bytes = (symbol_count as u64).checked_mul(2).ok_or("D52 DT_VERSYM size overflow")?;
    let vs_off = vaddr_to_file_offset(image, phoff, phnum, vs_addr, vs_bytes)?;
    let mut result = D52VersionMetadata { versym_offset: vs_off, has_versym: true,
        ..D52_EMPTY_VERSION_METADATA };
    for i in 0..symbol_count {
        let value = u16_at(image, vs_off + i * 2)? & 0x7fff;
        if value > D52_MAX_VERSION_RECORDS as u16 + 1 { return Err("D52 DT_VERSYM index exceeds bounded version records"); }
    }
    match (verneed, verneednum) {
        (Some(address), Some(count)) => {
            if count == 0 || count > D52_MAX_VERSION_RECORDS as u64 { return Err("D52 DT_VERNEEDNUM outside bound"); }
            let mut at = vaddr_to_file_offset(image, phoff, phnum, address, 16)?;
            for record in 0..count as usize {
                let version = u16_at(image, at)?;
                let aux_count = u16_at(image, at + 2)? as usize;
                let file_name_offset = u32_at(image, at + 4)?;
                let aux_delta = u32_at(image, at + 8)? as usize;
                let next = u32_at(image, at + 12)? as usize;
                if version != 1 || aux_count == 0 || aux_count > D52_MAX_VERSION_RECORDS || aux_delta < 16 {
                    return Err("D52 malformed Elf_Verneed header");
                }
                let _dependency_file = d52_read_version_name(image, strtab_offset, strtab_size, file_name_offset)?;
                let mut aux = at.checked_add(aux_delta).ok_or("D52 verneed auxiliary overflow")?;
                for aux_index in 0..aux_count {
                    let hash = u32_at(image, aux)?;
                    let other = u16_at(image, aux + 6)? & 0x7fff;
                    let name_offset = u32_at(image, aux + 8)?;
                    let aux_next = u32_at(image, aux + 12)? as usize;
                    if other < 2 || other > D52_MAX_VERSION_RECORDS as u16 + 1 {
                        return Err("D52 Elf_Vernaux version index outside bound");
                    }
                    let (name, name_len) = d52_read_version_name(image, strtab_offset, strtab_size, name_offset)?;
                    d52_add_version_entry(&mut result.needs, &mut result.needs_len, other, hash, name, name_len)?;
                    if aux_index + 1 < aux_count {
                        if aux_next < 16 { return Err("D52 malformed Elf_Vernaux chain"); }
                        aux = aux.checked_add(aux_next).ok_or("D52 Vernaux chain overflow")?;
                        let _ = image.get(aux..aux.checked_add(16).ok_or("D52 Vernaux range overflow")?)
                            .ok_or("D52 Elf_Vernaux outside image")?;
                    } else if aux_next != 0 { return Err("D52 Elf_Vernaux count/chain mismatch"); }
                }
                if record + 1 < count as usize {
                    if next < 16 { return Err("D52 malformed Elf_Verneed chain"); }
                    at = at.checked_add(next).ok_or("D52 Verneed chain overflow")?;
                    let _ = image.get(at..at.checked_add(16).ok_or("D52 Verneed range overflow")?)
                        .ok_or("D52 Elf_Verneed outside image")?;
                } else if next != 0 { return Err("D52 Elf_Verneed count/chain mismatch"); }
            }
        }
        (None, None) => {},
        _ => return Err("D52 incomplete DT_VERNEED metadata"),
    }
    match (verdef, verdefnum) {
        (Some(address), Some(count)) => {
            if count == 0 || count > D52_MAX_VERSION_RECORDS as u64 { return Err("D52 DT_VERDEFNUM outside bound"); }
            let mut at = vaddr_to_file_offset(image, phoff, phnum, address, 20)?;
            for record in 0..count as usize {
                let version = u16_at(image, at)?;
                let index = u16_at(image, at + 4)? & 0x7fff;
                let aux_count = u16_at(image, at + 6)? as usize;
                let hash = u32_at(image, at + 8)?;
                let aux_delta = u32_at(image, at + 12)? as usize;
                let next = u32_at(image, at + 16)? as usize;
                // Index 1 is the legal VER_FLG_BASE definition; it describes
                // the object's base version but is not a versioned export.
                if version != 1 || index == 0 || index > D52_MAX_VERSION_RECORDS as u16 + 1
                    || aux_count == 0 || aux_count > D52_MAX_VERSION_RECORDS || aux_delta < 20 {
                    return Err("D52 malformed Elf_Verdef header");
                }
                let mut aux = at.checked_add(aux_delta).ok_or("D52 Verdef auxiliary overflow")?;
                let mut primary_name = None;
                for aux_index in 0..aux_count {
                    let name_offset = u32_at(image, aux)?;
                    let aux_next = u32_at(image, aux + 4)? as usize;
                    let name = d52_read_version_name(image, strtab_offset, strtab_size, name_offset)?;
                    if aux_index == 0 { primary_name = Some(name); }
                    if aux_index + 1 < aux_count {
                        if aux_next < 8 { return Err("D52 malformed Elf_Verdaux chain"); }
                        aux = aux.checked_add(aux_next).ok_or("D52 Verdaux chain overflow")?;
                        let _ = image.get(aux..aux.checked_add(8).ok_or("D52 Verdaux range overflow")?)
                            .ok_or("D52 Elf_Verdaux outside image")?;
                    } else if aux_next != 0 { return Err("D52 Elf_Verdaux count/chain mismatch"); }
                }
                let (name, name_len) = primary_name.ok_or("D52 missing primary Elf_Verdaux name")?;
                if index >= 2 {
                    d52_add_version_entry(&mut result.definitions, &mut result.definitions_len, index, hash, name, name_len)?;
                }
                if record + 1 < count as usize {
                    if next < 20 { return Err("D52 malformed Elf_Verdef chain"); }
                    at = at.checked_add(next).ok_or("D52 Verdef chain overflow")?;
                    let _ = image.get(at..at.checked_add(20).ok_or("D52 Verdef range overflow")?)
                        .ok_or("D52 Elf_Verdef outside image")?;
                } else if next != 0 { return Err("D52 Elf_Verdef count/chain mismatch"); }
            }
        }
        (None, None) => {},
        _ => return Err("D52 incomplete DT_VERDEF metadata"),
    }
    for need in &result.needs[..result.needs_len] {
        if d52_find_version(&result.definitions, result.definitions_len, need.index).is_some() {
            return Err("D52 version index is duplicated across VERNEED and VERDEF");
        }
    }
    // Every VERSYM index above the reserved local/global entries must map to
    // exactly one retained VERNEED or VERDEF record in this object.
    for i in 0..symbol_count {
        let index = u16_at(image, vs_off + i * 2)? & 0x7fff;
        if index >= 2 && d52_find_version(&result.needs, result.needs_len, index).is_none()
            && d52_find_version(&result.definitions, result.definitions_len, index).is_none() {
            return Err("D52 DT_VERSYM index has no matching VERNEED/VERDEF record");
        }
    }
    Ok(result)
}

#[cfg(test)]
mod d52_symbol_version_tests {
    use super::*;

    #[test]
    fn versym_index_is_bounded_and_hidden_bit_is_ignored_for_index() {
        assert_eq!(0x8002u16 & 0x7fff, 2);
        let raw_versym = 0x8022u16;
        let version_index = raw_versym & 0x7fff;
        assert_eq!(version_index, 0x0022);
        assert!(version_index > D52_MAX_VERSION_RECORDS as u16 + 1);
    }

    #[test]
    fn version_names_are_bounded_nul_terminated_utf8_strings() {
        let strings = b"\0GLIBC_2.2.5\0";
        let (name, len) = d52_read_version_name(strings, 0, strings.len(), 1).unwrap();
        assert_eq!(&name[..len], b"GLIBC_2.2.5");
        assert_eq!(d52_read_version_name(strings, 0, strings.len(), strings.len() as u32),
            Err("D52 version name offset outside DT_STRTAB"));
    }

    fn version_table_fixture() -> [u8; 1024] {
        let mut image = [0u8; 1024];
        // One PT_LOAD maps file offsets directly to 0x1000 + offset.
        put32(&mut image, 64, PT_LOAD);
        put32(&mut image, 68, PF_R);
        put64(&mut image, 72, 0);
        put64(&mut image, 80, 0x1000);
        put64(&mut image, 96, 1024);
        put64(&mut image, 104, 1024);
        put64(&mut image, 112, 1);
        put16(&mut image, 0x100, 0);
        put16(&mut image, 0x102, 2);
        image[0x201..0x209].copy_from_slice(b"LIB_1.0\0");
        image[0x209..0x20d].copy_from_slice(b"lib\0");
        image
    }

    #[test]
    fn retains_exact_verneed_index_hash_and_name_mapping() {
        let mut image = version_table_fixture();
        put16(&mut image, 0x120, 1); // vn_version
        put16(&mut image, 0x122, 1); // vn_cnt
        put32(&mut image, 0x124, 9); // vn_file
        put32(&mut image, 0x128, 16); // vn_aux
        put32(&mut image, 0x12c, 0); // vn_next
        put32(&mut image, 0x130, 0x1234); // vna_hash
        put16(&mut image, 0x134, 0); // vna_flags
        put16(&mut image, 0x136, 2); // vna_other
        put32(&mut image, 0x138, 1); // vna_name
        put32(&mut image, 0x13c, 0); // vna_next
        let parsed = d52_parse_version_metadata(&image, 64, 1, 2, 0x200, 16,
            Some(0x1100), Some(0x1120), Some(1), None, None).unwrap();
        let need = d52_find_version(&parsed.needs, parsed.needs_len, 2).unwrap();
        assert_eq!(need.hash, 0x1234);
        assert_eq!(&need.name[..need.name_len], b"LIB_1.0");
    }

    #[test]
    fn retains_exact_verdef_index_hash_and_name_mapping() {
        let mut image = version_table_fixture();
        put16(&mut image, 0x120, 1); // vd_version
        put16(&mut image, 0x124, 2); // vd_ndx
        put16(&mut image, 0x126, 1); // vd_cnt
        put32(&mut image, 0x128, 0x5678); // vd_hash
        put32(&mut image, 0x12c, 20); // vd_aux
        put32(&mut image, 0x130, 0); // vd_next
        put32(&mut image, 0x134, 1); // vda_name
        put32(&mut image, 0x138, 0); // vda_next
        let parsed = d52_parse_version_metadata(&image, 64, 1, 2, 0x200, 16,
            Some(0x1100), None, None, Some(0x1120), Some(1)).unwrap();
        let definition = d52_find_version(&parsed.definitions, parsed.definitions_len, 2).unwrap();
        assert_eq!(definition.hash, 0x5678);
        assert_eq!(&definition.name[..definition.name_len], b"LIB_1.0");
    }

    #[test]
    fn rejects_verneed_auxiliary_offset_into_its_header() {
        let mut image = version_table_fixture();
        put16(&mut image, 0x120, 1);
        put16(&mut image, 0x122, 1);
        put32(&mut image, 0x124, 9);
        put32(&mut image, 0x128, 8);
        put32(&mut image, 0x12c, 0);
        assert!(matches!(d52_parse_version_metadata(&image, 64, 1, 2, 0x200, 16,
            Some(0x1100), Some(0x1120), Some(1), None, None),
            Err("D52 malformed Elf_Verneed header")));
    }

    #[test]
    fn version_records_have_a_fixed_upper_bound() {
        assert!(D52_MAX_VERSION_RECORDS <= 32);
        assert!(D52_MAX_VERSION_NAME == 64);
    }

    #[test]
    fn rejects_incomplete_verneed_pair() {
        let image = [0u8; 128];
        // No PT_LOAD is needed to reach the pair-consistency check: the
        // missing DT_VERSYM is rejected first and never dereferenced.
        assert!(matches!(d52_parse_version_metadata(&image, 0, 0, 1, 0, image.len(), None, Some(0x1000), None, None, None),
            Err("D52 version records require DT_VERSYM")));
    }

    fn test_version(index: u16, hash: u32, name: &[u8]) -> D52VersionEntry {
        let mut stored = [0u8; D52_MAX_VERSION_NAME];
        stored[..name.len()].copy_from_slice(name);
        D52VersionEntry { index, hash, name: stored, name_len: name.len() }
    }

    fn test_export(version: Option<D52VersionEntry>, default_version: bool, value: u64) -> ExportSymbol {
        let mut name = [0u8; MAX_D46_SYMBOL_NAME];
        name[..3].copy_from_slice(b"foo");
        let (version_hash, version_name, version_name_len, versioned) = match version {
            Some(entry) => (entry.hash, entry.name, entry.name_len, true),
            None => (0, [0; D52_MAX_VERSION_NAME], 0, false),
        };
        ExportSymbol { name, name_len: 3, value, version_hash, version_name,
            version_name_len, versioned, default_version }
    }

    #[test]
    fn exact_version_resolution_matches_name_and_hash_not_symbol_name_alone() {
        let required = test_version(2, 0x1234, b"LIB_1.0");
        let wrong_hash = test_version(3, 0x9999, b"LIB_1.0");
        let mut table = ExportTable { entries: [EMPTY_EXPORT; MAX_D46_SYMBOLS], len: 2 };
        table.entries[0] = test_export(Some(wrong_hash), true, 0x1111);
        table.entries[1] = test_export(Some(required), false, 0x2222);
        assert_eq!(d52_select_export(b"foo", Some(required), &table), Ok(0x2222));
        assert_eq!(d52_select_export(b"foo", Some(test_version(4, 7, b"LIB_2.0")), &table),
            Err("D52 no dependency export satisfies the exact GNU symbol version"));
    }

    #[test]
    fn unversioned_import_uses_default_but_not_hidden_nondefault_definition() {
        let old = test_version(2, 0x1111, b"LIB_1.0");
        let current = test_version(3, 0x2222, b"LIB_2.0");
        let mut table = ExportTable { entries: [EMPTY_EXPORT; MAX_D46_SYMBOLS], len: 2 };
        table.entries[0] = test_export(Some(old), false, 0x1111);
        table.entries[1] = test_export(Some(current), true, 0x2222);
        assert_eq!(d52_select_export(b"foo", None, &table), Ok(0x2222));
    }

    #[test]
    fn first_default_definition_in_dependency_scope_wins_interposition() {
        let first = test_version(2, 0x1111, b"LIB_1.0");
        let second = test_version(3, 0x2222, b"LIB_2.0");
        let mut table = ExportTable { entries: [EMPTY_EXPORT; MAX_D46_SYMBOLS], len: 2 };
        table.entries[0] = test_export(Some(first), true, 0xaaaa);
        table.entries[1] = test_export(Some(second), true, 0xbbbb);
        assert_eq!(d52_select_export(b"foo", None, &table), Ok(0xaaaa));
    }

    #[test]
    fn unversioned_definition_remains_eligible_for_unversioned_import() {
        let mut table = ExportTable { entries: [EMPTY_EXPORT; MAX_D46_SYMBOLS], len: 1 };
        table.entries[0] = test_export(None, true, 0x3333);
        assert_eq!(d52_select_export(b"foo", None, &table), Ok(0x3333));
    }

}

#[cfg(test)]
mod d53_elf_lifecycle_tests {
    use super::*;

    fn fixture() -> [u8; 0x400] {
        let mut image = [0u8; 0x400];
        // PT_LOAD maps file offset 0 to virtual 0x1000 and is executable.
        put32(&mut image, 64, PT_LOAD);
        put32(&mut image, 68, PF_R | PF_X);
        put64(&mut image, 72, 0);
        put64(&mut image, 80, 0x1000);
        let image_len = image.len() as u64;
        put64(&mut image, 96, image_len);
        put64(&mut image, 104, image_len);
        put64(&mut image, 112, 0x1000);
        // PT_DYNAMIC is file-backed at 0x1100.
        put32(&mut image, 120, PT_DYNAMIC);
        put64(&mut image, 128, 0x100);
        put64(&mut image, 136, 0x1100);
        put64(&mut image, 152, 7 * 16);
        put64(&mut image, 160, 7 * 16);
        put64(&mut image, 168, 8);
        image
    }

    fn add_tag(image: &mut [u8], index: usize, tag: u64, value: u64) {
        put64(image, 0x100 + index * 16, tag);
        put64(image, 0x108 + index * 16, value);
    }

    #[test]
    fn dependency_lifecycle_order_is_bounded_unique_postorder() {
        let mut order = DependencyLifecycleOrder::new();
        assert_eq!(order.push_completed(2), Ok(())); // leaf
        assert_eq!(order.push_completed(1), Ok(())); // dependent
        assert_eq!(order.push_completed(3), Ok(())); // sibling
        assert_eq!(&order.indices[..order.len], &[2, 1, 3]);
        assert_eq!(order.push_completed(1),
            Err("D53 dependency lifecycle order contains duplicate object"));
    }

    #[test]
    fn dependency_lifecycle_order_rejects_out_of_range_and_overflow() {
        let mut order = DependencyLifecycleOrder::new();
        assert_eq!(order.push_completed(MAX_D47_DEPENDENCIES),
            Err("D53 dependency lifecycle order exceeds configured bound"));
        for index in 0..MAX_D47_DEPENDENCIES {
            assert_eq!(order.push_completed(index), Ok(()));
        }
        assert_eq!(order.push_completed(0),
            Err("D53 dependency lifecycle order exceeds configured bound"));
    }

    #[test]
    fn runtime_lifecycle_record_applies_load_bias_to_every_address() {
        let metadata = LifecycleMetadata {
            init: Some(0x1050), fini: Some(0x1060),
            init_array: Some(0x1200), init_array_count: 2,
            fini_array: Some(0x1210), fini_array_count: 1,
        };
        let record = d53_runtime_lifecycle_record(metadata, 0x5000_0000).unwrap();
        assert_eq!(record.load_bias, 0x5000_0000);
        assert_eq!(record.init, 0x5000_1050);
        assert_eq!(record.init_array, 0x5000_1200);
        assert_eq!(record.init_array_count, 2);
        assert_eq!(record.fini, 0x5000_1060);
        assert_eq!(record.fini_array, 0x5000_1210);
        assert_eq!(record.fini_array_count, 1);
    }

    #[test]
    fn runtime_lifecycle_manifest_is_bounded_and_rejects_duplicate_bias() {
        let mut manifest = LifecycleRuntimeManifest::new();
        let record = d53_runtime_lifecycle_record(EMPTY_LIFECYCLE, 0x5000_0000).unwrap();
        assert_eq!(manifest.push(record), Ok(()));
        assert_eq!(manifest.push(record),
            Err("D53 lifecycle manifest contains duplicate load bias"));
        for index in 1..MAX_D53_LIFECYCLE_OBJECTS {
            let bias = 0x5000_0000 + index as u64 * D47_DEPENDENCY_SLOT_SIZE;
            assert_eq!(manifest.push(d53_runtime_lifecycle_record(EMPTY_LIFECYCLE, bias).unwrap()), Ok(()));
        }
        assert_eq!(manifest.object_count as usize, MAX_D53_LIFECYCLE_OBJECTS);
        assert_eq!(manifest.push(d53_runtime_lifecycle_record(EMPTY_LIFECYCLE, 0x7000_0000).unwrap()),
            Err("D53 lifecycle manifest exceeds configured object bound"));
        assert_eq!(manifest.magic, D53_LIFECYCLE_MANIFEST_MAGIC);
        assert_eq!(manifest.version, D53_LIFECYCLE_MANIFEST_VERSION);
    }

    #[test]
    fn runtime_lifecycle_record_rejects_load_bias_overflow() {
        let metadata = LifecycleMetadata { init: Some(u64::MAX), ..EMPTY_LIFECYCLE };
        assert_eq!(d53_runtime_lifecycle_record(metadata, 1),
            Err("D53 lifecycle runtime address overflow"));
    }

    #[test]
    fn runtime_manifest_preserves_dependency_postorder_and_main_last() {
        let mut manifest = LifecycleRuntimeManifest::new();
        let leaf = d53_runtime_lifecycle_record(EMPTY_LIFECYCLE, 0x5000_0000).unwrap();
        let parent = d53_runtime_lifecycle_record(EMPTY_LIFECYCLE, 0x5100_0000).unwrap();
        let main = d53_runtime_lifecycle_record(EMPTY_LIFECYCLE, 0).unwrap();
        assert_eq!(manifest.push(leaf), Ok(()));
        assert_eq!(manifest.push(parent), Ok(()));
        assert_eq!(manifest.push(main), Ok(()));
        assert_eq!(manifest.object_count, 3);
        assert_eq!(manifest.objects[0].load_bias, 0x5000_0000);
        assert_eq!(manifest.objects[1].load_bias, 0x5100_0000);
        assert_eq!(manifest.objects[2].load_bias, 0);
        assert!(core::mem::size_of::<LifecycleRuntimeManifest>() <= PAGE as usize);
    }

    #[test]
    fn runtime_lifecycle_target_must_remain_inside_biased_executable_segment() {
        let image = fixture();
        assert_eq!(d53_runtime_target_is_executable(&image, 64, 1, 0x5000_0000,
            0x5000_1050), Ok(()));
        assert_eq!(d53_runtime_target_is_executable(&image, 64, 1, 0x5000_0000,
            0x5000_3000), Err("D53 relocated lifecycle target is outside executable mapped segments"));
    }

    #[test]
    fn validates_init_fini_and_both_arrays() {
        let mut image = fixture();
        add_tag(&mut image, 0, 12, 0x1050);
        add_tag(&mut image, 1, 25, 0x1200);
        add_tag(&mut image, 2, 27, 8);
        add_tag(&mut image, 3, 13, 0x1050);
        add_tag(&mut image, 4, 26, 0x1208);
        add_tag(&mut image, 5, 28, 8);
        add_tag(&mut image, 6, 0, 0);
        put64(&mut image, 0x200, 0x1050);
        put64(&mut image, 0x208, 0x1050);
        let meta = d53_parse_lifecycle_metadata(&image, 64, 2).unwrap();
        assert_eq!(meta.init, Some(0x1050));
        assert_eq!(meta.fini, Some(0x1050));
        assert_eq!(meta.init_array_count, 1);
        assert_eq!(meta.fini_array_count, 1);
    }

    #[test]
    fn rejects_lifecycle_function_outside_executable_segment() {
        let mut image = fixture();
        add_tag(&mut image, 0, 12, 0x3000);
        add_tag(&mut image, 1, 0, 0);
        assert_eq!(d53_parse_lifecycle_metadata(&image, 64, 2),
            Err("D53 lifecycle function pointer is outside executable PT_LOAD"));
    }

    #[test]
    fn rejects_array_function_outside_executable_segment() {
        let mut image = fixture();
        add_tag(&mut image, 0, 25, 0x1200);
        add_tag(&mut image, 1, 27, 8);
        add_tag(&mut image, 2, 0, 0);
        put64(&mut image, 0x200, 0x3000);
        assert_eq!(d53_parse_lifecycle_metadata(&image, 64, 2),
            Err("D53 lifecycle function pointer is outside executable PT_LOAD"));
    }

    #[test]
    fn rejects_unpaired_array_tags_and_unaligned_sizes() {
        let mut unpaired = fixture();
        add_tag(&mut unpaired, 0, 25, 0x1200);
        add_tag(&mut unpaired, 1, 0, 0);
        assert_eq!(d53_parse_lifecycle_metadata(&unpaired, 64, 2),
            Err("D53 lifecycle array address/size tags are incomplete"));
        let mut unaligned = fixture();
        add_tag(&mut unaligned, 0, 25, 0x1200);
        add_tag(&mut unaligned, 1, 27, 7);
        add_tag(&mut unaligned, 2, 0, 0);
        assert_eq!(d53_parse_lifecycle_metadata(&unaligned, 64, 2),
            Err("D53 lifecycle array size is unaligned or exceeds bound"));
    }

    #[test]
    fn rejects_unaligned_lifecycle_array_address() {
        let mut image = fixture();
        add_tag(&mut image, 0, 25, 0x1201);
        add_tag(&mut image, 1, 27, 8);
        add_tag(&mut image, 2, 0, 0);
        assert_eq!(d53_parse_lifecycle_metadata(&image, 64, 2),
            Err("D53 lifecycle array address is not 8-byte aligned"));
    }

    #[test]
    fn rejects_duplicate_lifecycle_tags_and_unterminated_table() {
        let mut duplicate = fixture();
        add_tag(&mut duplicate, 0, 12, 0x1050);
        add_tag(&mut duplicate, 1, 12, 0x1050);
        add_tag(&mut duplicate, 2, 0, 0);
        assert_eq!(d53_parse_lifecycle_metadata(&duplicate, 64, 2),
            Err("D53 duplicate DT_INIT"));
        let mut unterminated = fixture();
        for index in 0..7 { add_tag(&mut unterminated, index, 0x6000 + index as u64, 0); }
        assert_eq!(d53_parse_lifecycle_metadata(&unterminated, 64, 2),
            Err("D53 PT_DYNAMIC lacks DT_NULL"));
    }
}
