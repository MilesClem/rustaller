// x86_64 Microsoft x64 (EFIAPI) assembly implementation of the Linux EFI stub
// initrd LoadFile2 protocol provider and BootServices install/uninstall lifecycle.

.text

// EFI_STATUS EFIAPI rushb_uefi_load_file2(
//   rcx = this (*mut Provider: +0 load_file, +8 data_ptr, +16 data_len),
//   rdx = file_path (*const EFI_DEVICE_PATH_PROTOCOL),
//   r8b = boot_policy (BOOLEAN),
//   r9  = buffer_size (*mut usize),
//   [rsp + 40] = buffer (*mut c_void)
// )
.p2align 4
.globl rushb_uefi_load_file2
rushb_uefi_load_file2:
    test rcx, rcx
    jz 90f
    test rdx, rdx
    jz 90f
    test r9, r9
    jz 90f
    test r8b, r8b
    jnz 91f

    // Remaining device path must be End-of-Hardware-Device-Path: [0x7f, 0xff, 4, 0]
    cmp dword ptr [rdx], 0x0004ff7f
    jne 92f

    mov r10, qword ptr [rcx + 16] // data_len
    mov r11, qword ptr [r9]       // offered buffer size
    mov qword ptr [r9], r10       // advertise required size

    mov rax, qword ptr [rsp + 40] // buffer pointer (5th arg)
    test rax, rax
    jz 93f
    cmp r11, r10
    jb 93f

    // Copy initrd bytes to caller buffer, preserving MS x64 callee-saved rdi/rsi
    push rdi
    push rsi
    mov rdi, rax
    mov rsi, qword ptr [rcx + 8]  // data_ptr
    mov rcx, r10
    cld
    mov rdx, rcx
    shr rcx, 3
    rep movsq
    mov rcx, rdx
    and rcx, 7
    rep movsb
    pop rsi
    pop rdi

    xor eax, eax                  // EFI_SUCCESS
    ret

90:
    mov rax, 0x8000000000000002   // EFI_INVALID_PARAMETER
    ret
91:
    mov rax, 0x8000000000000003   // EFI_UNSUPPORTED
    ret
92:
    mov rax, 0x800000000000000e   // EFI_NOT_FOUND
    ret
93:
    mov rax, 0x8000000000000005   // EFI_BUFFER_TOO_SMALL
    ret

// EFI_STATUS EFIAPI rushb_uefi_with_initrd_provider(
//   rcx = bs (*const EFI_BOOT_SERVICES),
//   rdx = data_ptr (*const u8),
//   r8  = data_len (usize),
//   r9  = start_fn (extern "efiapi" fn(*mut c_void) -> usize),
//   [rsp + 40] = start_ctx (*mut c_void)
// ) -> usize (EFI_STATUS)
.p2align 4
.globl rushb_uefi_with_initrd_provider
rushb_uefi_with_initrd_provider:
    push rbx
    push r12
    push r13
    push r14
    push r15
    sub rsp, 64
    // Stack layout (rsp is 16-byte aligned before every call):
    //   [rsp + 0..32]  : MS x64 shadow space
    //   [rsp + 32..40] : EFI_HANDLE (initialized to 0)
    //   [rsp + 40..64] : Provider { load_file, data_ptr, data_len }
    //   [rsp + 144]    : 5th argument (start_ctx)

    mov r12, rcx                  // r12 = BootServices*
    mov r13, r9                   // r13 = start_fn
    mov r14, qword ptr [rsp + 144] // r14 = start_ctx

    mov qword ptr [rsp + 32], 0   // handle = NULL
    lea rax, [rip + rushb_uefi_load_file2]
    mov qword ptr [rsp + 40], rax // provider.interface.load_file
    mov qword ptr [rsp + 48], rdx // provider.data_ptr
    mov qword ptr [rsp + 56], r8  // provider.data_len

    // InstallProtocolInterface(&handle, &EFI_DEVICE_PATH_PROTOCOL_GUID, 0, &rushb_initrd_dp)
    lea rcx, [rsp + 32]
    lea rdx, [rip + rushb_dp_guid]
    xor r8d, r8d                  // EFI_NATIVE_INTERFACE
    lea r9, [rip + rushb_initrd_dp]
    call qword ptr [r12 + 0x80]
    test rax, rax
    jnz 99f

    // InstallProtocolInterface(&handle, &EFI_LOAD_FILE2_PROTOCOL_GUID, 0, &provider)
    lea rcx, [rsp + 32]
    lea rdx, [rip + rushb_lf2_guid]
    xor r8d, r8d
    lea r9, [rsp + 40]
    call qword ptr [r12 + 0x80]
    mov r15, rax
    test r15, r15
    jnz 50f

    // Invoke start_fn(start_ctx)
    mov rcx, r14
    call r13
    mov r15, rax

    // UninstallProtocolInterface(handle, &EFI_LOAD_FILE2_PROTOCOL_GUID, &provider)
    mov rcx, qword ptr [rsp + 32]
    lea rdx, [rip + rushb_lf2_guid]
    lea r8, [rsp + 40]
    call qword ptr [r12 + 0x90]
    test rax, rax
    jnz 80f

50:
    // UninstallProtocolInterface(handle, &EFI_DEVICE_PATH_PROTOCOL_GUID, &rushb_initrd_dp)
    mov rcx, qword ptr [rsp + 32]
    lea rdx, [rip + rushb_dp_guid]
    lea r8, [rip + rushb_initrd_dp]
    call qword ptr [r12 + 0x90]
    test rax, rax
    jnz 80f

    mov rax, r15
99:
    add rsp, 64
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    ret

80:
    // Never return with a dangling protocol pointer installed in firmware.
    mov ecx, 1000000
    call qword ptr [r12 + 0xf8]   // BootServices->Stall(1s)
    jmp 80b

.p2align 4
rushb_dp_guid:
    // EFI_DEVICE_PATH_PROTOCOL_GUID = 09576e91-6d3f-11d2-8e39-00a0c969723b
    .long 0x09576e91
    .word 0x6d3f
    .word 0x11d2
    .byte 0x8e, 0x39, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b

.p2align 4
rushb_lf2_guid:
    // EFI_LOAD_FILE2_PROTOCOL_GUID = 4006c0c1-fcb3-403e-996d-4a6c8724e06d
    .long 0x4006c0c1
    .word 0xfcb3
    .word 0x403e
    .byte 0x99, 0x6d, 0x4a, 0x6c, 0x87, 0x24, 0xe0, 0x6d

.p2align 4
rushb_initrd_dp:
    // Vendor Media Device Path (Linux EFI initrd GUID 5568e427-68fc-4f3d-ac74-ca555231cc68)
    .byte 0x04, 0x03
    .word 20
    .long 0x5568e427
    .word 0x68fc
    .word 0x4f3d
    .byte 0xac, 0x74, 0xca, 0x55, 0x52, 0x31, 0xcc, 0x68
    // End of Hardware Device Path
    .byte 0x7f, 0xff
    .word 4
