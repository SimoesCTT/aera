.intel_syntax noprefix
.section .text
.global _start
_start:
    # The interpreter must have run the dependency constructor first and the
    # main-object constructor second. Both write the shared marker at 0x402018.
    movabs rbx, 0x402018
    cmp qword ptr [rbx], 0x22
    jne .fail_constructor_order

    mov eax, 1
    mov edi, 1
    lea rsi, [rip + constructor_ok]
    mov edx, constructor_ok_end - constructor_ok
    syscall

    # Relocation 1 requires the hidden/non-default VER_1 definition.
    movabs rbx, 0x402000
    mov rax, qword ptr [rbx]
    call rax
    cmp eax, 0x1111
    jne .fail_exact

    # Relocation 2 is unversioned and must select the default VER_2 definition,
    # not the earlier hidden VER_1 definition with the same symbol name.
    movabs rbx, 0x402008
    mov rax, qword ptr [rbx]
    call rax
    cmp eax, 0x2222
    jne .fail_default

    mov eax, 1
    mov edi, 1
    lea rsi, [rip + exact_ok]
    mov edx, exact_ok_end - exact_ok
    syscall

    # Deliberately request an unavailable GNU symbol version. The execve must
    # fail and leave this already-running image intact.
    mov eax, 59
    lea rdi, [rip + bad_path]
    xor esi, esi
    xor edx, edx
    syscall
    test rax, rax
    jns .fail_bad_loaded

    mov eax, 1
    mov edi, 1
    lea rsi, [rip + rollback_ok]
    mov edx, rollback_ok_end - rollback_ok
    syscall

    # Replace this image with the D53 finalizer fixture. It still uses the
    # established D45 interpreter/RELATIVE path, but also exercises a
    # dependency lifecycle record and the process-exit finalizer handoff.
    mov eax, 59
    lea rdi, [rip + d53_path]
    xor esi, esi
    xor edx, edx
    syscall
    jmp .fail_d53

.fail_constructor_order:
    lea rsi, [rip + constructor_fail]
    mov edx, constructor_fail_end - constructor_fail
    jmp .write_fail
.fail_exact:
    lea rsi, [rip + exact_fail]
    mov edx, exact_fail_end - exact_fail
    jmp .write_fail
.fail_default:
    lea rsi, [rip + default_fail]
    mov edx, default_fail_end - default_fail
    jmp .write_fail
.fail_bad_loaded:
    lea rsi, [rip + bad_loaded_fail]
    mov edx, bad_loaded_fail_end - bad_loaded_fail
    jmp .write_fail
.fail_d53:
    lea rsi, [rip + d53_fail]
    mov edx, d53_fail_end - d53_fail
.write_fail:
    mov eax, 1
    mov edi, 1
    syscall
    mov eax, 60
    mov edi, 127
    syscall
    jmp .

constructor_ok:
    .ascii "AERA D53 constructor order dependency->main PASS\n"
constructor_ok_end:
constructor_fail:
    .ascii "AERA D53 FAIL: dependency/main constructor order was not honored\n"
constructor_fail_end:
exact_ok:
    .ascii "AERA Linux ABI D52: exact VER_1 + default VER_2 guest relocations PASS\n"
exact_ok_end:
rollback_ok:
    .ascii "AERA Linux ABI D52: VER_MISSING rejected; original Ring-3 image preserved PASS\n"
rollback_ok_end:
exact_fail:
    .ascii "AERA Linux ABI D52 FAIL: exact VER_1 binding selected the wrong function\n"
exact_fail_end:
default_fail:
    .ascii "AERA Linux ABI D52 FAIL: unversioned import did not select default VER_2\n"
default_fail_end:
bad_loaded_fail:
    .ascii "AERA Linux ABI D52 FAIL: mismatched VER_MISSING image was committed\n"
bad_loaded_fail_end:
d53_fail:
    .ascii "AERA Linux ABI D52 FAIL: could not continue to D53 finalizer fixture\n"
d53_fail_end:
bad_path:
    .asciz "/D52BAD.ELF"
d53_path:
    .asciz "/D53FINI.ELF"


# Main-object constructor runs after all dependency constructors. Its array
# entry is at 0x402020 and points to this function at 0x401400.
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
