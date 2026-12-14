.intel_syntax noprefix
.section .text
.global aera_dep_probe2
aera_dep_probe2:
    # These two slots are relocated by D48 from AERALIB.SO's export.
    movabs rbx, 0x51003000
    call qword ptr [rbx]       # dependency-side R_X86_64_GLOB_DAT
    movabs rbx, 0x51003008
    call qword ptr [rbx]       # dependency-side R_X86_64_JUMP_SLOT

    # The RELATIVE relocation must point at this object's own entry.
    movabs rbx, 0x51003010
    movabs rax, 0x51001000
    cmp qword ptr [rbx], rax
    jne .bad
    ret
.bad:
    ud2
