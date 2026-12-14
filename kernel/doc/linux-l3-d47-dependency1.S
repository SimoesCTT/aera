.intel_syntax noprefix
.section .text
.global aera_dep_probe
aera_dep_probe:
    mov eax, 1
    mov edi, 1
    lea rsi, [rip + dependency_message]
    mov edx, dependency_message_end - dependency_message
    syscall
    ret
dependency_message:
    .ascii "[D47] dependency function executed\n"
dependency_message_end:
