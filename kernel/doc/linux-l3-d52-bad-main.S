.intel_syntax noprefix
.section .text
.global _start
_start:
    mov eax, 1
    mov edi, 1
    lea rsi, [rip + failure_message]
    mov edx, failure_message_end - failure_message
    syscall
    mov eax, 60
    mov edi, 127
    syscall
    jmp .
failure_message:
    .ascii "AERA Linux ABI D52 FAIL: mismatched VER_MISSING image was committed\n"
failure_message_end:
