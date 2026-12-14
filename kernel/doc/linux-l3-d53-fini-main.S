.intel_syntax noprefix
.section .text
.global _start
_start:
    # The shared dependency constructor has completed DT_INIT and its
    # DT_INIT_ARRAY entry; this main object's constructor must have advanced
    # the marker to 0x22 before the executable entry is reached.
    movabs rbx, 0x402018
    cmp qword ptr [rbx], 0x22
    jne .constructor_fail

    mov eax, 1
    mov edi, 1
    lea rsi, [rip + .constructor_ok]
    mov edx, .constructor_ok_end - .constructor_ok
    syscall

    mov eax, 1
    mov edi, 1
    lea rsi, [rip + .d45_ok]
    mov edx, .d45_ok_end - .d45_ok
    syscall

    mov eax, 1
    mov edi, 1
    lea rsi, [rip + .main_ok]
    mov edx, .main_ok_end - .main_ok
    syscall

    # The first SYS_EXIT is intercepted by the kernel and returned to the
    # Ring-3 interpreter's D53 finalizer trampoline. The second SYS_EXIT is
    # issued by that trampoline after all callbacks have completed.
    mov eax, 60
    xor edi, edi
    syscall
    jmp .

.constructor_fail:
    mov eax, 1
    mov edi, 1
    lea rsi, [rip + .constructor_fail_message]
    mov edx, .constructor_fail_end - .constructor_fail_message
    syscall
    mov eax, 60
    mov edi, 127
    syscall
    jmp .

# ET_EXEC text base is 0x401000. The main object's init-array callback runs
# after the dependency's direct DT_INIT and init-array callback.
.org 0x400
.global aera_d53_main_constructor
aera_d53_main_constructor:
    movabs rax, 0x402018
    cmp qword ptr [rax], 0x11
    jne .main_constructor_bad
    mov qword ptr [rax], 0x22
    ret
.main_constructor_bad:
    mov qword ptr [rax], 0xBAD
    ret

# Reverse finalization begins with the main object's DT_FINI_ARRAY callback.
.org 0x420
.global aera_d53_main_fini_array
aera_d53_main_fini_array:
    movabs rax, 0x402018
    cmp qword ptr [rax], 0x22
    jne .main_fini_array_bad
    mov qword ptr [rax], 0x33
    ret
.main_fini_array_bad:
    mov qword ptr [rax], 0xBAD
    ret

# DT_FINI follows the main object's reverse DT_FINI_ARRAY traversal.
.org 0x440
.global aera_d53_main_fini
aera_d53_main_fini:
    movabs rax, 0x402018
    cmp qword ptr [rax], 0x33
    jne .main_fini_bad

    # Attempts to remove the interpreter finalizer code page or change the
    # dedicated finalizer stack permissions must fail with Linux EINVAL.
    mov eax, 10                  # SYS_mprotect
    mov edi, 0x40001000          # interpreter finalizer text page
    mov esi, 0x1000
    xor edx, edx                  # PROT_NONE
    syscall
    cmp rax, -22
    jne .main_fini_bad

    mov eax, 11                  # SYS_munmap
    mov edi, 0x40004000          # first page of dedicated finalizer stack
    mov esi, 0x1000
    syscall
    cmp rax, -22
    jne .main_fini_bad

    mov eax, 11                  # SYS_munmap
    movabs rdi, 0x7fffffffd000   # read-only lifecycle manifest page
    mov esi, 0x1000
    syscall
    cmp rax, -22
    jne .main_fini_bad

    mov eax, 10                  # SYS_mprotect
    movabs rdi, 0x7fffffffd000   # read-only lifecycle manifest page
    mov esi, 0x1000
    mov edx, 3                   # attempt to make the manifest writable
    syscall
    cmp rax, -22
    jne .main_fini_bad

    mov eax, 10                  # SYS_mprotect
    mov edi, 0x40007000          # last page of dedicated finalizer stack
    mov esi, 0x1000
    mov edx, 3                   # PROT_READ | PROT_WRITE
    syscall
    cmp rax, -22
    jne .main_fini_bad

    # RAX contains the last syscall errno; restore the marker through its
    # absolute address after all protection probes have completed.
    movabs rax, 0x402018
    mov qword ptr [rax], 0x44
    mov eax, 1
    mov edi, 1
    lea rsi, [rip + .d54_protection_ok]
    mov edx, .d54_protection_ok_end - .d54_protection_ok
    syscall
    ret
.main_fini_bad:
    movabs rax, 0x402018
    mov qword ptr [rax], 0xBAD
    ret

.constructor_ok:
    .ascii "AERA D53 constructor order dependency->main PASS\n"
.constructor_ok_end:
.main_ok:
    .ascii "AERA D53 finalizer fixture main entry PASS\n"
.main_ok_end:
.d45_ok:
    .ascii "AERA D53 finalizer fixture PT_DYNAMIC + PT_INTERP handoff PASS\n"
.d45_ok_end:
.constructor_fail_message:
    .ascii "AERA D53 FAIL: dependency/main constructor order mismatch\n"
.constructor_fail_end:

.d54_protection_ok:
    .ascii "AERA D54 finalizer mappings immutable PASS\n"
.d54_protection_ok_end:
