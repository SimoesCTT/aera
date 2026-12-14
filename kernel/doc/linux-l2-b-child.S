.intel_syntax noprefix
.section .text
.global _start
_start:
    mov eax, 1
    mov edi, 1
    lea rsi, [rip + success_message]
    mov edx, success_message_end - success_message
    syscall
    test rax, rax
    js fail
    # Continue with a second execve into the D48 dependency-relocation test. D48 then execs D45,
    # preserving both the new symbol-resolution gate and the prior D45 regression.
    mov eax, 59
    lea rdi, [rip + d48_path]
    xor esi, esi
    xor edx, edx
    syscall
fail:
    mov eax, 60
    mov edi, 3
    syscall
    jmp .
success_message:
    .ascii "AERA Linux ABI L2-B: failed-execve-preserved + image-replacement PASS\n"
success_message_end:
d48_path:
    .asciz "/bin/aera-d48-dynamic-test"
