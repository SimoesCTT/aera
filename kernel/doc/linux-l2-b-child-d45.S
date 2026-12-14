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
    # Continue with a second execve whose main image has PT_INTERP. This keeps
    # the D43 static VFS-exec regression and adds the D45 dynamic-interpreter regression.
    mov eax, 59
    lea rdi, [rip + d45_path]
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
d45_path:
    .asciz "/bin/aera-d45-dynamic-test"
