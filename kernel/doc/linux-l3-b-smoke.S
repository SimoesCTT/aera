.intel_syntax noprefix
.code64
.global _start
.section .text
_start:
    cld
    sub rsp, 64

    /* Preserve the exact L3-A /AERA.TXT open/read/close regression. */
    mov eax, 257
    mov rdi, -100
    lea rsi, [rip + aera_path]
    xor edx, edx
    xor r10d, r10d
    syscall
    test rax, rax
    js fail
    mov r12, rax
    xor eax, eax
    mov rdi, r12
    mov rsi, rsp
    mov edx, 24
    syscall
    cmp rax, 24
    jne fail_close
    lea rsi, [rip + aera_expected]
    mov rdi, rsp
    mov ecx, 24
    repe cmpsb
    jne fail_close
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
    lea rsi, [rip + l3a_pass]
    mov edx, 44
    syscall

    /* O_RDWR the preallocated writable test file. */
    mov eax, 257
    mov rdi, -100
    lea rsi, [rip + path]
    mov edx, 2
    xor r10d, r10d
    syscall
    test rax, rax
    js fail
    mov r12, rax

    /* Overwrite the complete fixed-size file, then force device cache flush. */
    mov eax, 1
    mov rdi, r12
    lea rsi, [rip + replacement]
    mov edx, 24
    syscall
    cmp rax, 24
    jne fail_close
    mov eax, 74
    mov rdi, r12
    syscall
    test rax, rax
    jne fail_close

    /* Seek to start, dup the fd, and prove both descriptors share one offset. */
    mov eax, 8
    mov rdi, r12
    xor esi, esi
    xor edx, edx
    syscall
    test rax, rax
    jne fail_close
    mov eax, 32
    mov rdi, r12
    syscall
    test rax, rax
    js fail_close
    mov r13, rax

    xor eax, eax
    mov rdi, r13
    mov rsi, rsp
    mov edx, 24
    syscall
    cmp rax, 24
    jne fail_both
    lea rsi, [rip + replacement]
    mov rdi, rsp
    mov ecx, 24
    repe cmpsb
    jne fail_both

    /* Original fd observes EOF because dup shares the open-file offset. */
    xor eax, eax
    mov rdi, r12
    mov rsi, rsp
    mov edx, 1
    syscall
    test rax, rax
    jne fail_both

    mov eax, 3
    mov rdi, r13
    syscall
    test rax, rax
    jne fail_close
    mov eax, 3
    mov rdi, r12
    syscall
    test rax, rax
    jne fail
    /* A closed descriptor must not retain usable authority. */
    xor eax, eax
    mov rdi, r12
    mov rsi, rsp
    mov edx, 1
    syscall
    cmp rax, -9
    jne fail

    /* Reopen read-only and verify data survived close/reopen + fsync. */
    mov eax, 257
    mov rdi, -100
    lea rsi, [rip + path]
    xor edx, edx
    xor r10d, r10d
    syscall
    test rax, rax
    js fail
    mov r12, rax
    xor eax, eax
    mov rdi, r12
    mov rsi, rsp
    mov edx, 24
    syscall
    cmp rax, 24
    jne fail_close
    lea rsi, [rip + replacement]
    mov rdi, rsp
    mov ecx, 24
    repe cmpsb
    jne fail_close
    /* A read-only descriptor must reject writes with EBADF. */
    mov eax, 1
    mov rdi, r12
    lea rsi, [rip + replacement]
    mov edx, 1
    syscall
    cmp rax, -9
    jne fail_close
    mov eax, 3
    mov rdi, r12
    syscall
    test rax, rax
    jne fail

    mov eax, 1
    mov edi, 1
    lea rsi, [rip + pass]
    mov edx, 48
    syscall
    xor edi, edi
    jmp exit

fail_both:
    mov eax, 3
    mov rdi, r13
    syscall
fail_close:
    mov eax, 3
    mov rdi, r12
    syscall
fail:
    mov eax, 1
    mov edi, 1
    lea rsi, [rip + failed]
    mov edx, 48
    syscall
    mov edi, 1
exit:
    mov eax, 60
    syscall
1:  hlt
    jmp 1b

aera_path:   .asciz "/AERA.TXT"
aera_expected: .ascii "AERA FAT32 READ TEST OK\n"
path:        .asciz "/WRITE.TXT"
replacement: .ascii "AERA FAT32 WRITE TEST!!\n"
l3a_pass:    .ascii "AERA Linux ABI L3-A: openat/read/close PASS\n"
pass:        .ascii "AERA Linux ABI L3-B: write/fsync/lseek/dup PASS\n"
failed:      .ascii "AERA Linux ABI L3-B: write/fsync/lseek/dup FAIL\n"
