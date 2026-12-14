.intel_syntax noprefix
.section .text
.global _start
_start:
    # Linux initial stack: argc, argv[] (NULL), envp[] (NULL), auxv.
    # Validate the metadata needed by an interpreter before transferring to
    # the main ET_EXEC image through AT_ENTRY.
    lea rbx, [rsp + 24]
    xor r12, r12                # AT_ENTRY value
    xor r13, r13                # auxv validation bitset
.scan_auxv:
    mov rax, qword ptr [rbx]
    test rax, rax
    jz .finish
    mov rdx, qword ptr [rbx + 8]
    cmp rax, 9                  # AT_ENTRY
    jne .check_base
    test rdx, rdx
    jz .fail
    mov r12, rdx
.check_base:
    cmp rax, 7                  # AT_BASE
    jne .check_phdr
    cmp rdx, 0x40000000
    jne .fail
    or r13, 1
.check_phdr:
    cmp rax, 3                  # AT_PHDR
    jne .check_phent
    cmp rdx, 0x400040
    jne .fail
    or r13, 2
.check_phent:
    cmp rax, 4                  # AT_PHENT
    jne .check_phnum
    cmp rdx, 56
    jne .fail
    or r13, 4
.check_phnum:
    cmp rax, 5                  # AT_PHNUM
    jne .check_pagesz
    cmp rdx, 2
    jne .fail
    or r13, 8
.check_pagesz:
    cmp rax, 6                  # AT_PAGESZ
    jne .next
    cmp rdx, 4096
    jne .fail
    or r13, 16
.next:
    add rbx, 16
    jmp .scan_auxv
.finish:
    cmp r13, 31
    jne .fail
    test r12, r12
    jz .fail
    jmp r12                     # Transfer to the main ET_EXEC entry.
.fail:
    mov eax, 60
    mov edi, 127
    syscall
    jmp .
