.intel_syntax noprefix
.section .text
.global _start
_start:
    # GLOB_DAT must populate 0x402000 with the dependency's exported address.
    movabs rbx, 0x402000
    mov rax, qword ptr [rbx]
    movabs rcx, 0x50001000
    cmp rax, rcx
    jne .fail

    # JUMP_SLOT must populate 0x402008 with the same exported function.
    movabs rbx, 0x402008
    call qword ptr [rbx]

    mov eax, 1
    mov edi, 1
    lea rsi, [rip + success_message]
    mov edx, success_message_end - success_message
    syscall
    test rax, rax
    js .fail

    # Continue into the D45 regression so the prior PT_DYNAMIC/RELA path
    # remains exercised in the same end-to-end process replacement chain.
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
    .ascii "AERA Linux ABI L3-D47: multi-dependency graph + GLOB_DAT + JUMP_SLOT PASS\n"
success_message_end:
d45_path:
    .asciz "/bin/aera-d45-dynamic-test"
