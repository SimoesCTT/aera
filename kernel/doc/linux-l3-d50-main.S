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

    # Continue into D52 on the same Ring-3 process. D52 performs exact/default
    # GNU version selection and failed-execve rollback, then chains to D45.
    mov eax, 59
    lea rdi, [rip + d52_path]
    xor esi, esi
    xor edx, edx
    syscall
.fail:
    # The kernel emits the precise loader rejection for the attempted D52
    # execve. Keep an explicit guest-side marker too, so a returned ENOENT
    # cannot be mistaken for a silently skipped handoff.
    mov eax, 1
    mov edi, 1
    lea rsi, [rip + d52_exec_fail]
    mov edx, d52_exec_fail_end - d52_exec_fail
    syscall
    mov eax, 60
    mov edi, 127
    syscall
    jmp .
success_message:
    .ascii "AERA Linux ABI L3-D50: GNU-hash-only dependency + D49 dual-hash regression + RELA PASS\n"
success_message_end:
d52_path:
    .asciz "/D52MAIN.ELF"

d52_exec_fail:
    .ascii "AERA Linux ABI D52 FAIL: D50-to-D52 execve returned an error\n"
d52_exec_fail_end:
