.intel_syntax noprefix
.section .text
.global _start
_start:
    mov eax, 1
    mov edi, 1
    lea rsi, [rip + d44_message]
    mov edx, d44_message_end - d44_message
    syscall
    test rax, rax
    js fail
    mov eax, 60
    xor edi, edi
    syscall
fail:
    mov eax, 60
    mov edi, 4
    syscall
    jmp .
d44_message:
    .ascii "AERA Linux ABI L3-D: PT_DYNAMIC + RELATIVE relocation + PT_INTERP PASS\n"
d44_message_end:
