.intel_syntax noprefix
.section .text
.global aera_version_probe_ver1
aera_version_probe_ver1:
    mov eax, 0x1111
    ret

.org 0x10
.global aera_version_probe_ver2
aera_version_probe_ver2:
    mov eax, 0x2222
    ret


# D53 constructor fixture. The dependency constructor must execute before
# the main executable's constructor; it claims the shared marker from zero.
.org 0x100
.global aera_d53_dependency_constructor
aera_d53_dependency_constructor:
    movabs rax, 0x402018
    cmp qword ptr [rax], 1
    jne .constructor_bad
    mov qword ptr [rax], 0x11
    ret
.constructor_bad:
    mov qword ptr [rax], 0xBAD
    ret

# DT_INIT is called before this object's DT_INIT_ARRAY. It claims the marker
# first; the array callback then proves the required same-object ordering.
.org 0x120
.global aera_d53_dependency_init
aera_d53_dependency_init:
    movabs rax, 0x402018
    cmp qword ptr [rax], 0
    jne .init_bad
    mov qword ptr [rax], 1
    ret
.init_bad:
    mov qword ptr [rax], 0xBAD
    ret

# D53-R2-R2-R4 finalizer fixture: dependency finalizers run after the main
# executable. The dependency's array finalizer precedes its direct DT_FINI.
.org 0x140
.global aera_d53_dependency_fini_array
aera_d53_dependency_fini_array:
    movabs rax, 0x402018
    cmp qword ptr [rax], 0x44
    jne .dependency_fini_array_bad
    mov qword ptr [rax], 0x55
    ret
.dependency_fini_array_bad:
    mov qword ptr [rax], 0xBAD
    ret

.org 0x160
.global aera_d53_dependency_fini
aera_d53_dependency_fini:
    movabs rax, 0x402018
    cmp qword ptr [rax], 0x55
    jne .dependency_fini_bad
    mov qword ptr [rax], 0x66
    mov eax, 1
    mov edi, 1
    lea rsi, [rip + .dependency_fini_ok]
    mov edx, .dependency_fini_ok_end - .dependency_fini_ok
    syscall
    ret
.dependency_fini_bad:
    mov qword ptr [rax], 0xBAD
    mov eax, 1
    mov edi, 1
    lea rsi, [rip + .dependency_fini_fail]
    mov edx, .dependency_fini_fail_end - .dependency_fini_fail
    syscall
    ret
.dependency_fini_ok:
    .ascii "AERA D53 finalizer order main->dependency PASS\n"
.dependency_fini_ok_end:
.dependency_fini_fail:
    .ascii "AERA D53 FAIL: dependency finalizer order mismatch\n"
.dependency_fini_fail_end:
