.intel_syntax noprefix
.section .text
.global _start
_start:
    # Main-image GLOB_DAT for the first dependency.
    movabs rbx, 0x402000
    mov rax, qword ptr [rbx]
    movabs rcx, 0x50001000
    cmp rax, rcx
    jne .fail

    # Main-image JUMP_SLOT into AERALIB.SO.
    movabs rbx, 0x402008
    call qword ptr [rbx]

    # Main-image JUMP_SLOT into AERASEC.SO. That function itself exercises
    # dependency-side GLOB_DAT, JUMP_SLOT and RELATIVE relocations.
    movabs rbx, 0x402010
    call qword ptr [rbx]

    mov eax, 1
    mov edi, 1
    lea rsi, [rip + success_message]
    mov edx, success_message_end - success_message
    syscall
    test rax, rax
    js .fail

    mov eax, 59
    lea rdi, [rip + d45_path]
    xor esi, esi
    xor edx, edx
    syscall
.fail:
    mov eax, 60
    mov edi, 127
    syscall
    jmp .
success_message:
    .ascii "AERA Linux ABI L3-D49: GNU hash validation + dependency RELATIVE + GLOB_DAT + JUMP_SLOT PASS\n"
success_message_end:
d45_path:
    .asciz "/bin/aera-d45-dynamic-test"
