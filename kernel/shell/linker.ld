/* aera-sh user-image layout (D75).
 *
 * The AERA ELF loader (kernel/src/elf.rs) accepts static ET_EXEC
 * images whose PT_LOAD segments are readable, never writable and
 * executable at once, page-disjoint, at or above one page, and
 * clear of the one-page initial stack at 0x801000..0x802000.
 * This script lays the shell out at the conventional 0x400000
 * base with separate R+X text, R rodata, and R+W data/BSS pages
 * so the built ELF matches that shape. shell/build.rs passes
 * this script for x86_64-unknown-none builds.
 */
OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_start)

PHDRS {
    text   PT_LOAD FLAGS(0x05);
    rodata PT_LOAD FLAGS(0x04);
    data   PT_LOAD FLAGS(0x06);
}

SECTIONS {
    . = 0x400000;

    .text : ALIGN(4K) {
        *(.text .text.*)
    } :text

    . = ALIGN(4K);
    .rodata : {
        *(.rodata .rodata.*)
    } :rodata

    . = ALIGN(4K);
    .data : {
        *(.data .data.*)
    } :data

    .bss : {
        *(.bss .bss.*)
        *(COMMON)
    } :data

    /DISCARD/ : {
        *(.eh_frame .eh_frame.*)
        *(.note .note.*)
        *(.comment)
    }
}
