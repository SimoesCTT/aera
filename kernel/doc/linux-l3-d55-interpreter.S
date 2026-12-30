.intel_syntax noprefix
.section .text
.global _start
_start:
    # The D45 loader must apply R_X86_64_RELATIVE to 0x40003000.
    movabs rbx, 0x40003000
    mov rax, qword ptr [rbx]
    movabs rcx, 0x40001234
    cmp rax, rcx
    jne .fail

    # Validate Linux x86-64 auxiliary-vector values before AT_ENTRY transfer.
    # D74: walk argc/argv/envp generically instead of assuming the
    # old argc=0 layout with auxv at a fixed rsp+24. argc is at
    # least 1 (empty argv becomes one empty argv[0]); argv and envp
    # are NULL-terminated pointer vectors before the auxv.
    mov rax, qword ptr [rsp]
    test rax, rax
    jz .fail
    lea rbx, [rsp + 8]
.skip_argv:
    cmp qword ptr [rbx], 0
    je .argv_done
    add rbx, 8
    jmp .skip_argv
.argv_done:
    add rbx, 8
.skip_envp:
    cmp qword ptr [rbx], 0
    je .envp_done
    add rbx, 8
    jmp .skip_envp
.envp_done:
    add rbx, 8
    xor r12, r12                # AT_ENTRY value
    xor r13, r13                # AT_* validation bitset
    xor r14, r14                # D53 lifecycle manifest pointer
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
    cmp rax, 5                  # AT_PHNUM (D45: 3 headers; D46 main: 4 headers)
    jne .check_pagesz
    cmp rdx, 3
    je .phnum_ok
    cmp rdx, 4
    jne .fail
.phnum_ok:
    or r13, 8
.check_pagesz:
    cmp rax, 6                  # AT_PAGESZ
    jne .check_lifecycle
    cmp rdx, 4096
    jne .fail
    or r13, 16
.check_lifecycle:
    cmp rax, 0x6fff0001         # AT_AERA_LIFECYCLE (private D53 tag)
    jne .next
    test rdx, rdx
    jz .fail
    mov r14, rdx
    or r13, 32
.next:
    add rbx, 16
    jmp .scan_auxv
.finish:
    cmp r13, 63
    jne .fail
    test r12, r12
    jz .fail

    # Validate the fixed-layout, read-only D53 descriptor and ensure the
    # main executable is the final lifecycle record (load_bias == 0).
    movabs rcx, 0x414552414c494645
    cmp qword ptr [r14], rcx
    jne .fail
    cmp qword ptr [r14 + 8], 1
    jne .fail
    mov r15, qword ptr [r14 + 16]
    cmp r15, 1
    jb .fail
    cmp r15, 5
    ja .fail
    dec r15
    imul r15, r15, 56
    add r15, 24
    add r15, r14
    cmp qword ptr [r15], 0
    jne .fail

    mov eax, 1
    mov edi, 1
    lea rsi, [rip + .manifest_ok]
    mov edx, .manifest_ok_end - .manifest_ok
    syscall

    # D53-R2-R2-R3: dispatch constructors in manifest order. The kernel has
    # already checked every target against the owning object's executable
    # PT_LOAD ranges after relocation. The manifest is read-only to Ring 3.
    # SysV AMD64 callee-saved registers retain the iteration state across
    # constructor calls; RSP is 16-byte aligned immediately before each call.
    mov r13, qword ptr [r14 + 16]       # bounded object_count (1..5)
    xor r15d, r15d                     # object index
.object_loop:
    cmp r15, r13
    jae .constructors_done
    imul rdi, r15, 56
    lea rdi, [r14 + rdi + 24]          # current LifecycleRuntimeRecord
    mov rax, qword ptr [rdi + 8]       # DT_INIT
    test rax, rax
    jz .init_array
    call rax
.init_array:
    imul rdi, r15, 56
    lea rdi, [r14 + rdi + 24]
    mov rbx, qword ptr [rdi + 16]      # relocated DT_INIT_ARRAY
    mov rbp, qword ptr [rdi + 24]      # bounded entry count
    cmp rbp, 256
    ja .fail
    test rbp, rbp
    jz .next_object
    test rbx, rbx
    jz .fail
    xor esi, esi                      # array index
.array_loop:
    cmp rsi, rbp
    jae .next_object
    mov rax, qword ptr [rbx + rsi*8]
    inc rsi
    test rax, rax                     # ELF permits null slots
    jz .array_loop
    cmp rax, -1                       # ignore the reserved -1 sentinel
    je .array_loop
    push rsi
    sub rsp, 8                        # maintain 16-byte call-site alignment
    call rax
    add rsp, 8
    pop rsi
    jmp .array_loop
.next_object:
    inc r15
    jmp .object_loop

.constructors_done:
    mov eax, 1
    mov edi, 1
    lea rsi, [rip + .constructors_ok]
    mov edx, .constructors_ok_end - .constructors_ok
    syscall
    jmp r12                           # Transfer to the main ET_EXEC entry.
.fail:
    mov eax, 60
    mov edi, 127
    syscall
    jmp .

.manifest_ok:
    .ascii "AERA D53 lifecycle manifest handoff PASS\n"
.manifest_ok_end:
.constructors_ok:
    .ascii "AERA D53 Ring-3 constructor dispatch PASS\n"
.constructors_ok_end:

# D53-R2-R2-R4: process-exit finalizers. The kernel redirects the first
# Linux SYS_EXIT back to this Ring-3 entry with RDI=read-only manifest and
# RSI=original exit status. Manifest records are dependency post-order with
# main last, so teardown walks records in reverse: main, then dependencies.
# Within each object, DT_FINI_ARRAY is reverse-iterated before DT_FINI.
.global aera_d53_fini_entry
.org 0x400
aera_d53_fini_entry:
    # Use the interpreter-owned RW PT_LOAD finalizer stack rather than
    # trusting the exiting application's possibly unaligned/near-guard RSP.
    mov rsp, 0x40008000
    and rsp, -16
    mov r13, rdi                       # manifest pointer
    mov r12, rsi                       # preserve requested exit status
    movabs rcx, 0x414552414c494645
    cmp qword ptr [r13], rcx
    jne .fini_fail
    cmp qword ptr [r13 + 8], 1
    jne .fini_fail
    mov rbx, qword ptr [r13 + 16]      # object count
    cmp rbx, 1
    jb .fini_fail
    cmp rbx, 5
    ja .fini_fail
    dec rbx                            # reverse object index
.fini_object_loop:
    imul rax, rbx, 56
    lea r15, [r13 + rax + 24]         # current lifecycle record
    mov r14, qword ptr [r15 + 40]     # DT_FINI_ARRAY (callee-saved across callbacks)
    mov rbp, qword ptr [r15 + 48]     # bounded array count
    cmp rbp, 256
    ja .fini_fail
    test rbp, rbp
    jz .fini_direct
    test r14, r14
    jz .fini_fail
.fini_array_loop:
    test rbp, rbp
    jz .fini_direct
    dec rbp
    mov rax, qword ptr [r14 + rbp*8]
    test rax, rax                     # null entries are ignored
    jz .fini_array_loop
    cmp rax, -1                       # reserved sentinel is ignored
    je .fini_array_loop
    call rax
    jmp .fini_array_loop
.fini_direct:
    mov rax, qword ptr [r15 + 32]     # DT_FINI follows DT_FINI_ARRAY
    test rax, rax
    jz .fini_next_object
    call rax
.fini_next_object:
    test rbx, rbx
    jz .fini_complete
    dec rbx
    jmp .fini_object_loop
.fini_complete:
    mov eax, 1
    mov edi, 1
    lea rsi, [rip + .finalizers_ok]
    mov edx, .finalizers_ok_end - .finalizers_ok
    syscall

    # D55 deliberately faults only after the complete D53 callback sequence
    # has returned. The dependency DT_FINI leaves the shared marker at 0x66;
    # this unique fixture state arms a CPL3 #UD while the one-shot lifecycle
    # claim is still active. The kernel must contain the fault and reap this
    # process without re-entering any finalizer callback.
    movabs rax, 0x402018
    cmp qword ptr [rax], 0x66
    jne .normal_finalizer_exit
    mov eax, 1
    mov edi, 1
    lea rsi, [rip + .d55_fault_injected]
    mov edx, .d55_fault_injected_end - .d55_fault_injected
    syscall
    ud2
.normal_finalizer_exit:
    mov eax, 60
    mov edi, r12d
    syscall
    jmp .
.fini_fail:
    mov eax, 1
    mov edi, 1
    lea rsi, [rip + .finalizers_fail]
    mov edx, .finalizers_fail_end - .finalizers_fail
    syscall
    mov eax, 60
    mov edi, 127
    syscall
    jmp .
.finalizers_ok:
    .ascii "AERA D53 Ring-3 finalizer dispatch PASS\n"
.finalizers_ok_end:
.d55_fault_injected:
    .ascii "AERA D55 deliberate finalizer fault injected\n"
.d55_fault_injected_end:
.finalizers_fail:
    .ascii "AERA D53 FAIL: Ring-3 finalizer manifest/dispatch invalid\n"
.finalizers_fail_end:
