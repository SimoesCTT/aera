.intel_syntax noprefix
.code64
.global _start
.section .text
_start:
    cld
    sub rsp, 64

    /* A descriptor value owned by another process must not be visible here. */
    mov eax, 0                  /* read */
    mov edi, 3
    mov rsi, rsp
    mov edx, 1
    syscall
    cmp rax, -9                 /* EBADF */
    jne fail

    /* fd = openat(AT_FDCWD, "/AERA.TXT", O_RDONLY, 0) */
    mov eax, 257
    mov rdi, -100
    lea rsi, [rip + path]
    xor edx, edx
    xor r10d, r10d
    syscall
    test rax, rax
    js fail
    mov r12, rax

    /* Read in two pieces to verify that the offset belongs to this fd. */
    xor eax, eax
    mov rdi, r12
    mov rsi, rsp
    mov edx, 5
    syscall
    cmp rax, 5
    jne fail_close

    xor eax, eax
    mov rdi, r12
    lea rsi, [rsp + 5]
    mov edx, 19
    syscall
    cmp rax, 19
    jne fail_close

    /* Verify EOF after the exact 24-byte file contents. */
    xor eax, eax
    mov rdi, r12
    lea rsi, [rsp + 24]
    mov edx, 1
    syscall
    test rax, rax
    jne fail_close

    lea rsi, [rip + expected]
    mov rdi, rsp
    mov ecx, 24
    repe cmpsb
    jne fail_close

    /* close(fd), then prove the stale descriptor is rejected. */
    mov eax, 3
    mov rdi, r12
    syscall
    test rax, rax
    jne fail

    xor eax, eax
    mov rdi, r12
    mov rsi, rsp
    mov edx, 1
    syscall
    cmp rax, -9
    jne fail

    mov eax, 1
    mov edi, 1
    lea rsi, [rip + pass]
    mov edx, 44
    syscall
    xor edi, edi
    jmp exit

fail_close:
    mov eax, 3
    mov rdi, r12
    syscall
fail:
    mov eax, 1
    mov edi, 1
    lea rsi, [rip + failed]
    mov edx, 44
    syscall
    mov edi, 1
exit:
    mov eax, 60
    syscall
1:  hlt
    jmp 1b

path:     .asciz "/AERA.TXT"
expected: .ascii "AERA FAT32 READ TEST OK\n"
pass:     .ascii "AERA Linux ABI L3-A: openat/read/close PASS\n"
.set pass_len, . - pass
failed:   .ascii "AERA Linux ABI L3-A: openat/read/close FAIL\n"
.set failed_len, . - failed
