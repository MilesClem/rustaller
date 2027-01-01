// 100% pure x86_64 Microsoft x64 (EFIAPI) assembly UEFI bootloader (rushb-uefi).
// Reads /rushb/config.toml (GRUB-like kernel configuration) from the ESP FAT32
// volume, displays a ConOut+Serial menu, validates the bzImage/PE32+ EFI stub,
// concatenates CPIO-aligned initrds via EFI_LOAD_FILE2_PROTOCOL, and boots Linux.
//
// Zero external Rust crates; portable COFF+ELF assembly directives only.

.text

// ---------------------------------------------------------------------------
// Entry point: EFI_STATUS EFIAPI efi_main(EFI_HANDLE ImageHandle, EFI_SYSTEM_TABLE *SystemTable)
// ---------------------------------------------------------------------------
.p2align 4
.globl efi_main
efi_main:
    push rbx
    push rbp
    push rdi
    push rsi
    push r12
    push r13
    push r14
    push r15
    sub rsp, 88
    // Alignment: 8 pushes (64) + 8 ret + 88 = 160 (16-byte aligned!)
    // Outgoing stack args up to 7 args: [rsp+0..32] shadow, [rsp+32..56] args 5..7
    // Local scratch: [rsp+64..88]

    // Save ImageHandle and SystemTable pointers
    mov qword ptr [rip + g_image_handle], rcx
    mov qword ptr [rip + g_st], rdx
    mov rax, qword ptr [rdx + 0x30]
    mov qword ptr [rip + g_con_in], rax
    mov rax, qword ptr [rdx + 0x40]
    mov qword ptr [rip + g_con_out], rax
    mov rax, qword ptr [rdx + 0x58]
    mov qword ptr [rip + g_rs], rax
    mov rax, qword ptr [rdx + 0x60]
    mov qword ptr [rip + g_bs], rax
    mov qword ptr [rip + g_serial], 0
    mov qword ptr [rip + g_root], 0
    mov qword ptr [rip + g_cfg], 0
    mov dword ptr [rip + g_started], 0

    // Print banner (ASCII string also embeds RUSHB-UEFI-1 marker for verify_efi)
    lea rcx, [rip + uefi_s_banner]
    call uefi_print_ascii

    // --- 1. Check SecureBoot variable ---
    mov qword ptr [rsp + 64], 1       // data_size = 1
    mov byte ptr [rsp + 72], 0        // data_byte = 0
    lea rcx, [rip + uefi_w_secureboot]
    lea rdx, [rip + uefi_g_global_var]
    xor r8d, r8d                      // Attributes = NULL
    lea r9, [rsp + 64]                // &data_size
    lea rax, [rsp + 72]
    mov qword ptr [rsp + 32], rax     // &data_byte
    mov r10, qword ptr [rip + g_rs]
    call qword ptr [r10 + 0x48]       // RuntimeServices->GetVariable
    test rax, rax
    jnz 10f
    // Success: require data_size == 1 && data_byte == 0
    cmp qword ptr [rsp + 64], 1
    jne 12f
    cmp byte ptr [rsp + 72], 0
    jne 12f
    jmp 15f
10:
    // Allow EFI_NOT_FOUND (0x800000000000000e) or EFI_UNSUPPORTED (0x8000000000000003)
    mov rcx, 0x800000000000000e
    cmp rax, rcx
    je 15f
    mov rcx, 0x8000000000000003
    cmp rax, rcx
    je 15f
12:
    lea rcx, [rip + uefi_s_secboot]
    call uefi_print_ascii
    mov rax, 0x800000000000001a       // EFI_SECURITY_VIOLATION
    jmp 99f

15:
    // --- 2. Open ESP root volume via LoadedImage -> SimpleFileSystem ---
    mov r12, qword ptr [rip + g_bs]
    mov rcx, qword ptr [rip + g_image_handle]
    lea rdx, [rip + uefi_g_loaded_image]
    lea r8, [rsp + 64]                // &loaded_image
    call qword ptr [r12 + 0x98]       // BootServices->HandleProtocol
    test rax, rax
    jnz 90f

    mov rax, qword ptr [rsp + 64]
    mov rcx, qword ptr [rax + 0x18]   // LoadedImage->DeviceHandle
    test rcx, rcx
    jz 91f
    mov qword ptr [rip + g_device_handle], rcx

    lea rdx, [rip + uefi_g_simple_fs]
    lea r8, [rsp + 64]                // &sfs
    call qword ptr [r12 + 0x98]       // BootServices->HandleProtocol
    test rax, rax
    jnz 90f

    mov rcx, qword ptr [rsp + 64]     // sfs
    lea rdx, [rip + g_root]           // &root
    call qword ptr [rcx + 0x08]       // SimpleFileSystem->OpenVolume
    test rax, rax
    jnz 90f

    // --- 3. Allocate RawBootConfig (0x12000 bytes) ---
    mov ecx, 2                        // EfiLoaderData
    mov edx, 0x12000
    lea r8, [rip + g_cfg]
    call qword ptr [r12 + 0x40]       // BootServices->AllocatePool
    test rax, rax
    jnz 90f

    // --- 4. Load /rushb/config.toml, fallback to /rushb/config.toml.previous ---
    lea rcx, [rip + uefi_s_cfg_path]
    call uefi_load_config
    test rax, rax
    jz 20f
    lea rcx, [rip + uefi_s_recovery]
    call uefi_print_ascii
    lea rcx, [rip + uefi_s_cfg_prev]
    call uefi_load_config
    test rax, rax
    jnz 90f

20:
    // --- 5. Optional Serial I/O initialization ---
    mov r13, qword ptr [rip + g_cfg]
    cmp dword ptr [r13 + 0x0058], 0   // cfg.serial
    je 25f
    lea rcx, [rip + uefi_g_serial_io]
    xor edx, edx                      // Registration = NULL
    lea r8, [rip + g_serial]
    call qword ptr [r12 + 0x140]      // BootServices->LocateProtocol
    test rax, rax
    jnz 24f
    mov rcx, qword ptr [rip + g_serial]
    test rcx, rcx
    jz 24f
    mov r10, qword ptr [rcx + 0x38]   // Serial->Mode
    test r10, r10
    jz 24f
    // SetAttributes(This, BaudRate, ReceiveFifoDepth, Timeout, Parity, DataBits, StopBits)
    mov edx, dword ptr [r13 + 0x005C] // cfg.baudrate (zero-extended u64)
    mov r8d, dword ptr [r10 + 0x10]   // ReceiveFifoDepth
    mov r9d, 1000                     // Timeout = 1000 us
    mov eax, dword ptr [r10 + 0x18]   // Parity (zero-extended u64)
    mov qword ptr [rsp + 32], rax
    movzx eax, byte ptr [r10 + 0x14]  // DataBits (u8 zero-extended u64)
    mov qword ptr [rsp + 40], rax
    mov eax, dword ptr [r10 + 0x1c]   // StopBits (zero-extended u64)
    mov qword ptr [rsp + 48], rax
    call qword ptr [rcx + 0x10]       // Serial->SetAttributes
    test rax, rax
    jz 25f
24:
    mov qword ptr [rip + g_serial], 0

25:
    // --- 6. Display menu and select entry ---
    call uefi_select_entry
    mov r14d, eax                     // r14d = selected entry index

    // --- 7. Attempt selected entry; if failed before StartImage, try previous once ---
    mov ecx, r14d
    call uefi_attempt_entry
    test rax, rax
    jz 80f
    mov r15, rax                      // save first error status

    // Never retry after StartImage was invoked
    cmp dword ptr [rip + g_started], 0
    jne 75f

    // Check if a distinct previous entry exists (differing kernel or initrds)
    mov r13, qword ptr [rip + g_cfg]
    mov ebx, dword ptr [r13 + 0x0068] // previous_index (i32)
    test ebx, ebx
    js 75f
    cmp ebx, r14d
    je 75f
    mov ecx, r14d
    mov edx, ebx
    call uefi_entries_differ
    test eax, eax
    jz 75f

    lea rcx, [rip + uefi_s_fallback]
    call uefi_print_ascii
    mov ecx, ebx
    call uefi_attempt_entry
    mov r15, rax
    test r15, r15
    jz 80f

75:
    mov rax, r15
    jmp 90f

80:
    xor eax, eax
    jmp 95f

91:
    mov rax, 0x800000000000000e       // EFI_NOT_FOUND
90:
    mov r15, rax
    mov rcx, r15
    call uefi_print_boot_error
    mov rax, r15
95:
    // Close ESP root handle and free RawBootConfig pool allocation if present
    mov r15, rax
    mov rcx, qword ptr [rip + g_root]
    test rcx, rcx
    jz 96f
    mov qword ptr [rip + g_root], 0
    call qword ptr [rcx + 0x10]       // File->Close
96:
    mov rcx, qword ptr [rip + g_cfg]
    test rcx, rcx
    jz 98f
    mov qword ptr [rip + g_cfg], 0
    mov r12, qword ptr [rip + g_bs]
    call qword ptr [r12 + 0x48]       // BootServices->FreePool
98:
    mov rax, r15
99:
    add rsp, 88
    pop r15
    pop r14
    pop r13
    pop r12
    pop rsi
    pop rdi
    pop rbp
    pop rbx
    ret

// ---------------------------------------------------------------------------
// uefi_print_boot_error(rcx = EFI_STATUS)
// Formats "rushb: boot failed (0x<16-HEX>)\r\n" and writes to ConOut/Serial.
// ---------------------------------------------------------------------------
.p2align 4
uefi_print_boot_error:
    push rbx
    push rdi
    push rsi
    sub rsp, 32
    // 3 pushes (24) + 8 ret + 32 = 64 (16-byte aligned!)

    mov rbx, rcx
    lea rdi, [rip + g_ascii_buf]
    lea rsi, [rip + uefi_s_err_prefix]
1:
    mov al, byte ptr [rsi]
    test al, al
    jz 2f
    mov byte ptr [rdi], al
    inc rsi
    inc rdi
    jmp 1b
2:
    lea rsi, [rip + uefi_s_hex_digits]
    mov ecx, 16
3:
    rol rbx, 4
    mov eax, ebx
    and eax, 0x0f
    mov al, byte ptr [rsi + rax]
    mov byte ptr [rdi], al
    inc rdi
    dec ecx
    jnz 3b

    mov byte ptr [rdi], ')'
    mov byte ptr [rdi + 1], 0x0d
    mov byte ptr [rdi + 2], 0x0a
    mov byte ptr [rdi + 3], 0

    lea rcx, [rip + g_ascii_buf]
    call uefi_print_ascii

    add rsp, 32
    pop rsi
    pop rdi
    pop rbx
    ret

// ---------------------------------------------------------------------------
// uefi_entries_differ(ecx = idx_a, edx = idx_b) -> eax = 1 if payloads differ, 0 if identical
// Compares kernel path, initrd_count, and ordered initrd paths of two entries in g_cfg.
// ---------------------------------------------------------------------------
.p2align 4
uefi_entries_differ:
    push rbx
    push rdi
    push rsi
    mov r8, qword ptr [rip + g_cfg]
    mov eax, ecx
    shl rax, 12
    lea r9, [r8 + 0x2000 + rax]       // r9 = &entries[idx_a]
    mov eax, edx
    shl rax, 12
    lea r10, [r8 + 0x2000 + rax]      // r10 = &entries[idx_b]

    // Compare kernel paths
    lea rsi, [r9 + 0x0D8]
    lea rdi, [r10 + 0x0D8]
    xor ecx, ecx
1:
    mov al, byte ptr [rsi + rcx]
    cmp al, byte ptr [rdi + rcx]
    jne 8f
    test al, al
    jz 2f
    inc ecx
    jmp 1b
2:
    // Compare initrd_count
    mov ebx, dword ptr [r9 + 0x1CC]
    cmp ebx, dword ptr [r10 + 0x1CC]
    jne 8f

    // Compare each initrd path
    xor edx, edx
3:
    cmp edx, ebx
    jae 9f
    imul rax, rdx, 244
    lea rsi, [r9 + 0x1D0 + rax]
    lea rdi, [r10 + 0x1D0 + rax]
    xor ecx, ecx
4:
    mov al, byte ptr [rsi + rcx]
    cmp al, byte ptr [rdi + rcx]
    jne 8f
    test al, al
    jz 5f
    inc ecx
    jmp 4b
5:
    inc edx
    jmp 3b
8:
    mov eax, 1
    pop rsi
    pop rdi
    pop rbx
    ret
9:
    xor eax, eax
    pop rsi
    pop rdi
    pop rbx
    ret

// ---------------------------------------------------------------------------
// uefi_print_ascii(rcx = NUL-terminated ASCII string)
// Outputs to ConOut (UTF-16LE) and optional Serial I/O (ASCII).
// ---------------------------------------------------------------------------
.p2align 4
uefi_print_ascii:
    push rbx
    push r12
    push r13
    sub rsp, 48
    // 3 pushes (24) + 8 ret + 48 = 80 (16-byte aligned!)

    mov r12, rcx                      // ASCII string ptr
    // Convert up to 2048 ASCII chars into g_utf16_msg_buf and measure len
    lea r13, [rip + g_utf16_msg_buf]
    xor ebx, ebx
1:
    movzx eax, byte ptr [r12 + rbx]
    mov word ptr [r13 + rbx * 2], ax
    test al, al
    jz 2f
    inc rbx
    cmp rbx, 2047
    jb 1b
    mov word ptr [r13 + rbx * 2], 0
2:
    // ConOut->OutputString(ConOut, g_utf16_msg_buf)
    mov rcx, qword ptr [rip + g_con_out]
    test rcx, rcx
    jz 3f
    mov rdx, r13
    call qword ptr [rcx + 0x08]
3:
    // Optional Serial->Write(Serial, &len, ascii)
    mov rcx, qword ptr [rip + g_serial]
    test rcx, rcx
    jz 9f
    test rbx, rbx
    jz 9f
    mov qword ptr [rsp + 32], rbx
    lea rdx, [rsp + 32]
    mov r8, r12
    call qword ptr [rcx + 0x28]
9:
    add rsp, 48
    pop r13
    pop r12
    pop rbx
    ret

// ---------------------------------------------------------------------------
// uefi_ascii_to_utf16_path(rcx = ASCII path, rdx = dst u16 buf, r8 = max_u16_chars) -> rax = char_count (excl NUL) or -1 on overflow
// Converts '/' to '\' and NUL-terminates.
// ---------------------------------------------------------------------------
.p2align 4
uefi_ascii_to_utf16_path:
    xor eax, eax
1:
    movzx r9d, byte ptr [rcx + rax]
    test r9b, r9b
    jz 3f
    cmp rax, r8
    jae 9f
    cmp r9b, '/'
    jne 2f
    mov r9b, 0x5c                     // backslash
2:
    mov word ptr [rdx + rax * 2], r9w
    inc rax
    jmp 1b
3:
    mov word ptr [rdx + rax * 2], 0
    ret
9:
    mov rax, -1
    ret

// ---------------------------------------------------------------------------
// uefi_open_file(rcx = ASCII path, rdx = *mut *mut EFI_FILE_PROTOCOL, r8 = *mut u64 file_size) -> rax = EFI_STATUS
// Opens regular file on ESP root and retrieves FileSize via GetInfo.
// ---------------------------------------------------------------------------
.p2align 4
uefi_open_file:
    push rbx
    push r12
    push r13
    push r14
    sub rsp, 56
    // 4 pushes (32) + 8 ret + 56 = 96 (16-byte aligned!)

    mov r12, rdx                      // &out_handle
    mov r13, r8                       // &out_size

    lea rdx, [rip + g_utf16_path_buf]
    mov r8d, 255
    call uefi_ascii_to_utf16_path
    test rax, rax
    jns 10f
    mov rax, 0x8000000000000005       // EFI_BAD_BUFFER_SIZE
    jmp 99f
10:
    // g_root->Open(g_root, &handle, path_utf16, EFI_FILE_MODE_READ(1), 0)
    mov rcx, qword ptr [rip + g_root]
    lea rdx, [rsp + 40]               // &tmp_handle
    lea r8, [rip + g_utf16_path_buf]
    mov r9d, 1
    mov qword ptr [rsp + 32], 0       // Attributes = 0
    call qword ptr [rcx + 0x08]
    test rax, rax
    jnz 99f

    mov r14, qword ptr [rsp + 40]     // file handle

    // file->GetInfo(file, &EFI_FILE_INFO_ID, &info_size(640), g_file_info)
    mov qword ptr [rsp + 48], 640
    mov rcx, r14
    lea rdx, [rip + uefi_g_file_info]
    lea r8, [rsp + 48]
    lea r9, [rip + g_file_info]
    call qword ptr [r14 + 0x40]
    test rax, rax
    jnz 80f

    // Reject directories (EFI_FILE_DIRECTORY = 0x10)
    lea rbx, [rip + g_file_info]
    test qword ptr [rbx + 0x48], 0x10
    jnz 79f

    mov rax, qword ptr [rbx + 0x08]   // FileSize
    mov qword ptr [r13], rax
    mov qword ptr [r12], r14
    xor eax, eax
    jmp 99f

79:
    mov rax, 0x8000000000000002       // EFI_INVALID_PARAMETER
80:
    mov rbx, rax
    mov rcx, r14
    call qword ptr [r14 + 0x10]       // file->Close
    mov rax, rbx
99:
    add rsp, 56
    pop r14
    pop r13
    pop r12
    pop rbx
    ret

// ---------------------------------------------------------------------------
// uefi_read_exact(rcx = file, rdx = buf, r8 = total_len) -> rax = EFI_STATUS
// Reads exact bytes in <= 1 MiB chunks.
// ---------------------------------------------------------------------------
.p2align 4
uefi_read_exact:
    push rbx
    push r12
    push r13
    push r14
    sub rsp, 56
    // 4 pushes (32) + 8 ret + 56 = 96 (16-byte aligned!)

    mov r12, rcx                      // file
    mov r13, rdx                      // cur buf
    mov r14, r8                       // remaining

1:
    test r14, r14
    jz 80f
    mov rax, r14
    mov ecx, 0x100000                 // 1 MiB chunk limit
    cmp rax, rcx
    cmova rax, rcx
    mov rbx, rax                      // requested chunk
    mov qword ptr [rsp + 40], rax

    // file->Read(file, &chunk, cur_buf)
    mov rcx, r12
    lea rdx, [rsp + 40]
    mov r8, r13
    call qword ptr [r12 + 0x20]
    test rax, rax
    jnz 99f

    mov rax, qword ptr [rsp + 40]     // actual bytes read
    test rax, rax
    jz 90f
    cmp rax, rbx
    ja 90f
    add r13, rax
    sub r14, rax
    jmp 1b

80:
    xor eax, eax
    jmp 99f
90:
    mov rax, 0x8000000000000007       // EFI_DEVICE_ERROR
99:
    add rsp, 56
    pop r14
    pop r13
    pop r12
    pop rbx
    ret

// ---------------------------------------------------------------------------
// uefi_load_config(rcx = ASCII path) -> rax = EFI_STATUS
// Opens, reads (<= 32 KiB), and parses config.toml via rushb_parse_config (SysV).
// ---------------------------------------------------------------------------
.p2align 4
uefi_load_config:
    push rbx
    push rdi
    push rsi
    push r12
    push r13
    sub rsp, 64
    // 5 pushes (40) + 8 ret + 64 = 112 (16-byte aligned!)

    lea rdx, [rsp + 40]               // &file
    lea r8, [rsp + 48]                // &file_size
    call uefi_open_file
    test rax, rax
    jnz 99f

    mov r12, qword ptr [rsp + 40]     // file
    mov r13, qword ptr [rsp + 48]     // file_size
    test r13, r13
    jz 70f
    cmp r13, 32768
    ja 70f

    // Allocate pool buffer for config text
    mov rax, qword ptr [rip + g_bs]
    mov ecx, 2                        // EfiLoaderData
    mov rdx, r13
    lea r8, [rsp + 56]                // &buf
    call qword ptr [rax + 0x40]
    test rax, rax
    jnz 75f

    mov rbx, qword ptr [rsp + 56]     // buf
    mov rcx, r12
    mov rdx, rbx
    mov r8, r13
    call uefi_read_exact
    mov rdi, rax                      // save read status temporarily

    // Always close file
    mov rcx, r12
    call qword ptr [r12 + 0x10]

    test rdi, rdi
    jnz 80f

    // Call SysV rushb_parse_config(rdi=buf, rsi=size, rdx=g_cfg)
    mov rdi, rbx
    mov rsi, r13
    mov rdx, qword ptr [rip + g_cfg]
    call rushb_parse_config
    test eax, eax
    jnz 78f
    xor edi, edi
    jmp 80f

78:
    mov rdi, 0x8000000000000002       // EFI_INVALID_PARAMETER
80:
    mov rcx, rbx
    mov rax, qword ptr [rip + g_bs]
    call qword ptr [rax + 0x48]       // FreePool
    mov rax, rdi
    jmp 99f

70:
    mov rax, 0x8000000000000005       // EFI_BUFFER_TOO_SMALL / BAD_BUFFER_SIZE
75:
    mov rbx, rax
    mov rcx, r12
    call qword ptr [r12 + 0x10]
    mov rax, rbx
99:
    add rsp, 64
    pop r13
    pop r12
    pop rsi
    pop rdi
    pop rbx
    ret

// ---------------------------------------------------------------------------
// uefi_select_entry() -> eax = chosen entry index
// Prints menu and waits timeout seconds (polling ConIn + Serial every 50 ms).
// ---------------------------------------------------------------------------
.p2align 4
uefi_select_entry:
    push rbx
    push rbp
    push rdi
    push rsi
    push r12
    push r13
    push r14
    push r15
    sub rsp, 56
    // 8 pushes (64) + 8 ret + 56 = 128 (16-byte aligned!)

    mov r12, qword ptr [rip + g_cfg]
    mov r13d, dword ptr [r12 + 0x0060] // entry_count
    xor r14d, r14d                    // i = 0

10:
    cmp r14d, r13d
    jae 30f
    // Format: "[<key>] <name> <version>[ (default)]\r\n" into g_ascii_buf
    lea rdi, [rip + g_ascii_buf]
    mov byte ptr [rdi], '['
    lea rax, [rip + uefi_s_menu_keys]
    mov cl, byte ptr [rax + r14]
    mov byte ptr [rdi + 1], cl
    mov byte ptr [rdi + 2], ']'
    mov byte ptr [rdi + 3], ' '
    add rdi, 4

    mov rax, r14
    shl rax, 12
    lea r15, [r12 + 0x2000 + rax]     // &entries[i]

    // Append entry.name
    mov rsi, r15
11:
    mov al, byte ptr [rsi]
    test al, al
    jz 12f
    mov byte ptr [rdi], al
    inc rsi
    inc rdi
    jmp 11b
12:
    // If version non-empty, append ' ' + version
    lea rsi, [r15 + 0x054]
    cmp byte ptr [rsi], 0
    je 14f
    mov byte ptr [rdi], ' '
    inc rdi
13:
    mov al, byte ptr [rsi]
    test al, al
    jz 14f
    mov byte ptr [rdi], al
    inc rsi
    inc rdi
    jmp 13b
14:
    // If i == default_index, append " (default)"
    cmp r14d, dword ptr [r12 + 0x0064]
    jne 16f
    lea rsi, [rip + uefi_s_default_tag]
15:
    mov al, byte ptr [rsi]
    test al, al
    jz 16f
    mov byte ptr [rdi], al
    inc rsi
    inc rdi
    jmp 15b
16:
    mov byte ptr [rdi], 0x0d
    mov byte ptr [rdi + 1], 0x0a
    mov byte ptr [rdi + 2], 0

    lea rcx, [rip + g_ascii_buf]
    call uefi_print_ascii

    inc r14d
    jmp 10b

30:
    // Timeout loop: timeout * 20 ticks of 50 ms
    mov eax, dword ptr [r12 + 0x0054] // timeout
    imul r14d, eax, 20
    mov ebx, dword ptr [r12 + 0x0064] // default selection

35:
    test r14d, r14d
    jz 90f

    xor ebp, ebp                      // key = 0

    // Poll ConIn->ReadKeyStroke(ConIn, &input_key)
    mov rcx, qword ptr [rip + g_con_in]
    test rcx, rcx
    jz 40f
    lea rdx, [rsp + 40]
    call qword ptr [rcx + 0x08]
    test rax, rax
    jnz 40f
    movzx eax, word ptr [rsp + 42]    // UnicodeChar
    test eax, eax
    jz 40f
    cmp eax, 0x7f
    ja 40f
    mov ebp, eax

40:
    // Poll optional Serial if no console key
    test ebp, ebp
    jnz 45f
    mov rcx, qword ptr [rip + g_serial]
    test rcx, rcx
    jz 45f
    lea rdx, [rsp + 40]               // &control_bits
    call qword ptr [rcx + 0x20]       // Serial->GetControl
    test rax, rax
    jnz 45f
    test dword ptr [rsp + 40], 0x100  // INPUT_BUFFER_EMPTY
    jnz 45f
    mov qword ptr [rsp + 40], 1       // size = 1
    mov rcx, qword ptr [rip + g_serial]
    lea rdx, [rsp + 40]
    lea r8, [rsp + 48]                // &byte
    call qword ptr [rcx + 0x30]       // Serial->Read
    test rax, rax
    jnz 45f
    movzx ebp, byte ptr [rsp + 48]

45:
    test ebp, ebp
    jz 50f
    cmp ebp, 13                       // Enter -> boot default immediately
    je 90f
    // Match against BOOT_MENU_KEYS[0..entry_count]
    lea rsi, [rip + uefi_s_menu_keys]
    xor ecx, ecx
46:
    cmp ecx, r13d
    jae 50f
    cmp byte ptr [rsi + rcx], bpl
    je 47f
    inc ecx
    jmp 46b
47:
    mov ebx, ecx
    jmp 90f

50:
    mov rcx, 50000                    // 50 ms
    mov rax, qword ptr [rip + g_bs]
    call qword ptr [rax + 0xf8]       // BootServices->Stall
    dec r14d
    jmp 35b

90:
    mov eax, ebx
    add rsp, 56
    pop r15
    pop r14
    pop r13
    pop r12
    pop rsi
    pop rdi
    pop rbp
    pop rbx
    ret

// ---------------------------------------------------------------------------
// uefi_build_kernel_dp(rcx = ASCII kernel path) -> rax = EFI_STATUS
// Builds DevicePath (DeviceHandle prefix + Media FilePath + End) in g_dp_buf.
// ---------------------------------------------------------------------------
.p2align 4
uefi_build_kernel_dp:
    push rbx
    push rdi
    push rsi
    push r12
    sub rsp, 56
    // 4 pushes (32) + 8 ret + 56 = 96 (16-byte aligned!)

    mov r12, rcx                      // ASCII kernel path

    // HandleProtocol(g_device_handle, &EFI_DEVICE_PATH_PROTOCOL_GUID, &prefix_dp)
    mov rax, qword ptr [rip + g_bs]
    mov rcx, qword ptr [rip + g_device_handle]
    lea rdx, [rip + uefi_g_device_path]
    lea r8, [rsp + 40]
    call qword ptr [rax + 0x98]
    test rax, rax
    jnz 99f

    mov rsi, qword ptr [rsp + 40]     // prefix_dp
    test rsi, rsi
    jz 90f

    // Measure prefix_dp length up to End-of-Hardware-Device-Path (0x7f, 0xff)
    xor ebx, ebx
1:
    cmp ebx, 3000
    ja 90f
    mov al, byte ptr [rsi + rbx]
    mov cl, byte ptr [rsi + rbx + 1]
    cmp al, 0x7f
    jne 2f
    cmp cl, 0xff
    je 3f
    cmp cl, 0x01
    je 90f                            // reject multi-instance DevicePath
2:
    movzx edx, word ptr [rsi + rbx + 2]
    cmp edx, 4
    jb 90f
    add ebx, edx
    jmp 1b

3:
    // Copy prefix_dp[0..ebx] into g_dp_buf
    lea rdi, [rip + g_dp_buf]
    mov rcx, rbx
    cld
    rep movsb

    // Write Media FilePath node: type=0x04, subtype=0x04, length=4+utf16_bytes
    mov byte ptr [rdi], 0x04
    mov byte ptr [rdi + 1], 0x04
    mov rbx, rdi                      // save node header ptr
    add rdi, 4

    mov rcx, r12
    mov rdx, rdi
    mov r8d, 250
    call uefi_ascii_to_utf16_path     // rax = utf16 chars excl NUL or -1 on overflow
    test rax, rax
    js 90f
    inc rax                           // include NUL
    shl rax, 1                        // bytes
    lea rcx, [rax + 4]                // node length
    mov word ptr [rbx + 2], cx
    add rdi, rax

    // Append End-of-Hardware-Device-Path node: 0x7f, 0xff, 4, 0
    mov dword ptr [rdi], 0x0004ff7f
    xor eax, eax
    jmp 99f

90:
    mov rax, 0x8000000000000005       // EFI_BAD_BUFFER_SIZE
99:
    add rsp, 56
    pop r12
    pop rsi
    pop rdi
    pop rbx
    ret

// ---------------------------------------------------------------------------
// uefi_start_kernel_cb(rcx = start_ctx: u32 load_options_bytes) -> rax = EFI_STATUS
// Called by rushb_uefi_with_initrd_provider while LoadFile2 protocol is active.
// ---------------------------------------------------------------------------
.p2align 4
uefi_start_kernel_cb:
    push rbx
    push r12
    push r13
    push r14
    sub rsp, 72
    // 4 pushes (32) + 8 ret + 72 = 112 (16-byte aligned!)

    mov r13d, ecx                     // r13d = load_options_bytes
    mov r12, qword ptr [rip + g_bs]

    // BootServices->LoadImage(0, g_image_handle, g_dp_buf, NULL, 0, &child)
    xor ecx, ecx
    mov rdx, qword ptr [rip + g_image_handle]
    lea r8, [rip + g_dp_buf]
    xor r9d, r9d
    mov qword ptr [rsp + 32], 0       // SourceSize = 0
    lea rax, [rsp + 56]               // &child_handle
    mov qword ptr [rsp + 40], rax
    call qword ptr [r12 + 0xc8]       // LoadImage
    test rax, rax
    jnz 99f

    mov r14, qword ptr [rsp + 56]     // child_handle

    // HandleProtocol(child, &EFI_LOADED_IMAGE_PROTOCOL_GUID, &child_li)
    mov rcx, r14
    lea rdx, [rip + uefi_g_loaded_image]
    lea r8, [rsp + 64]
    call qword ptr [r12 + 0x98]
    test rax, rax
    jnz 80f

    // Install UTF-16LE LoadOptions on child LoadedImage
    mov rax, qword ptr [rsp + 64]
    mov dword ptr [rax + 0x30], r13d  // LoadOptionsSize
    lea rcx, [rip + g_utf16_cmdline]
    mov qword ptr [rax + 0x38], rcx   // LoadOptions

    // Release serial reference before leaving loader; mark irreversible boundary
    mov qword ptr [rip + g_serial], 0
    mov dword ptr [rip + g_started], 1

    // BootServices->StartImage(child, NULL, NULL)
    mov rcx, r14
    xor edx, edx
    xor r8d, r8d
    call qword ptr [r12 + 0xd0]       // StartImage
    mov rbx, rax                      // save StartImage status

    // Best-effort UnloadImage if kernel returned
    mov rcx, r14
    call qword ptr [r12 + 0xe0]       // UnloadImage
    test rax, rax
    jz 70f
    // If firmware still holds the image (status != EFI_INVALID_PARAMETER),
    // clear LoadOptions so it never retains a dangling pointer.
    mov rcx, 0x8000000000000002       // EFI_INVALID_PARAMETER
    cmp rax, rcx
    je 70f
    mov rcx, qword ptr [rsp + 64]
    test rcx, rcx
    jz 70f
    mov dword ptr [rcx + 0x30], 0     // LoadOptionsSize = 0
    mov qword ptr [rcx + 0x38], 0     // LoadOptions = NULL
70:
    mov rax, rbx
    jmp 99f

80:
    mov rbx, rax
    mov rcx, r14
    call qword ptr [r12 + 0xe0]       // UnloadImage
    mov rax, rbx
99:
    add rsp, 72
    pop r14
    pop r13
    pop r12
    pop rbx
    ret

// ---------------------------------------------------------------------------
// uefi_attempt_entry(ecx = entry_idx) -> rax = EFI_STATUS
// Validates kernel, concatenates CPIO-aligned initrds, installs LoadFile2, boots.
// ---------------------------------------------------------------------------
.p2align 4
uefi_attempt_entry:
    push rbx
    push rbp
    push rdi
    push rsi
    push r12
    push r13
    push r14
    push r15
    sub rsp, 152
    // 8 pushes (64) + 8 ret + 152 = 224 (16-byte aligned!)
    // Locals:
    //   [rsp + 48..72]  : initrd_handles[3] (24B)
    //   [rsp + 72..96]  : initrd_starts[3]  (24B)
    //   [rsp + 96..120] : initrd_sizes[3]   (24B)
    //   [rsp + 120..128]: total_initrd_size (8B)
    //   [rsp + 128..136]: initrd_buf ptr    (8B)
    //   [rsp + 136..144]: kernel_handle/size scratch

    mov r12, qword ptr [rip + g_cfg]
    mov eax, ecx
    mov ebp, ecx                      // ebp = entry_idx
    shl rax, 12
    lea r13, [r12 + 0x2000 + rax]     // r13 = &entries[entry_idx]

    mov qword ptr [rsp + 48], 0
    mov qword ptr [rsp + 56], 0
    mov qword ptr [rsp + 64], 0
    mov qword ptr [rsp + 128], 0

    // Print "Booting <name> (<kernel>)\r\n"
    lea rdi, [rip + g_ascii_buf]
    lea rsi, [rip + uefi_s_booting]
1:
    mov al, byte ptr [rsi]
    test al, al
    jz 2f
    mov byte ptr [rdi], al
    inc rsi
    inc rdi
    jmp 1b
2:
    mov rsi, r13
3:
    mov al, byte ptr [rsi]
    test al, al
    jz 4f
    mov byte ptr [rdi], al
    inc rsi
    inc rdi
    jmp 3b
4:
    mov byte ptr [rdi], ' '
    mov byte ptr [rdi + 1], '('
    add rdi, 2
    lea rsi, [r13 + 0x0D8]
5:
    mov al, byte ptr [rsi]
    test al, al
    jz 6f
    mov byte ptr [rdi], al
    inc rsi
    inc rdi
    jmp 5b
6:
    mov byte ptr [rdi], ')'
    mov byte ptr [rdi + 1], 0x0d
    mov byte ptr [rdi + 2], 0x0a
    mov byte ptr [rdi + 3], 0
    lea rcx, [rip + g_ascii_buf]
    call uefi_print_ascii

    // Build ASCII cmdline via SysV rushb_build_cmdline
    mov rdi, r12
    mov esi, ebp
    lea rdx, [rip + g_cmdline_buf]
    mov ecx, 2048
    call rushb_build_cmdline
    test rax, rax
    js 91f
    mov r14, rax                      // r14 = cmdline_len

    // Open kernel file and read 4096-byte header
    lea rcx, [r13 + 0x0D8]
    lea rdx, [rsp + 136]              // &kfile
    lea r8, [rsp + 144]               // &ksize
    call uefi_open_file
    test rax, rax
    jnz 99f

    mov rbx, qword ptr [rsp + 136]    // kfile
    mov r15, qword ptr [rsp + 144]    // ksize
    cmp r15, 4096
    jb 69f

    mov rcx, rbx
    lea rdx, [rip + g_header_buf]
    mov r8d, 4096
    call uefi_read_exact
    mov rdi, rax
    mov rcx, rbx
    call qword ptr [rbx + 0x10]       // close kfile
    test rdi, rdi
    jnz 70f

    // Verify bzImage + PE32+ EFI stub LoadFile2 via SysV rushb_verify_linux_kernel
    lea rdi, [rip + g_header_buf]
    mov esi, 4096
    mov rdx, r15
    mov ecx, 1                        // KernelMode::Efi
    mov r8, r14                       // cmdline_len
    lea r9, [rip + g_raw_kernel]
    call rushb_verify_linux_kernel
    test eax, eax
    jnz 92f

    // --- Open initrds and compute 4-byte CPIO-aligned stream layout ---
    xor ebx, ebx                      // idx = 0
    xor r15d, r15d                    // running total = 0
20:
    cmp ebx, dword ptr [r13 + 0x1CC]  // entry.initrd_count
    jae 25f
    imul rax, rbx, 244
    lea rcx, [r13 + 0x1D0 + rax]
    lea rdx, [rsp + 48 + rbx * 8]     // &handles[ebx]
    lea r8, [rsp + 96 + rbx * 8]      // &sizes[ebx]
    call uefi_open_file
    test rax, rax
    jnz 85f

    // Validate size in 1..=512 MiB
    mov rax, qword ptr [rsp + 96 + rbx * 8]
    test rax, rax
    jz 84f
    cmp rax, 0x20000000
    ja 84f

    // Align start = (total + 3) & ~3
    add r15, 3
    and r15, -4
    mov qword ptr [rsp + 72 + rbx * 8], r15 // starts[ebx]
    add r15, rax
    cmp r15, 0x20000000
    ja 84f

    inc ebx
    jmp 20b

25:
    mov qword ptr [rsp + 120], r15    // total_initrd_size

    // Allocate single contiguous initrd buffer via BootServices->AllocatePool
    mov rax, qword ptr [rip + g_bs]
    mov ecx, 2                        // EfiLoaderData
    mov rdx, r15
    lea r8, [rsp + 128]               // &initrd_buf
    call qword ptr [rax + 0x40]
    test rax, rax
    jnz 85f

    // Zero initrd buffer (so 4-byte CPIO padding is NUL)
    mov rdi, qword ptr [rsp + 128]
    xor eax, eax
    mov rcx, r15
    cld
    mov rdx, rcx
    shr rcx, 3
    rep stosq
    mov rcx, rdx
    and rcx, 7
    rep stosb

    // Read each initrd into initrd_buf + starts[i] and close handle
    xor ebx, ebx
30:
    cmp ebx, dword ptr [r13 + 0x1CC]
    jae 35f
    mov rcx, qword ptr [rsp + 48 + rbx * 8]
    mov rdx, qword ptr [rsp + 128]
    add rdx, qword ptr [rsp + 72 + rbx * 8]
    mov r8, qword ptr [rsp + 96 + rbx * 8]
    call uefi_read_exact
    mov rdi, rax
    mov rcx, qword ptr [rsp + 48 + rbx * 8]
    mov qword ptr [rsp + 48 + rbx * 8], 0
    call qword ptr [rcx + 0x10]       // close handle
    test rdi, rdi
    jnz 86f
    inc ebx
    jmp 30b

35:
    // Convert ASCII cmdline to UTF-16LE in g_utf16_cmdline
    lea rsi, [rip + g_cmdline_buf]
    lea rdi, [rip + g_utf16_cmdline]
    xor ecx, ecx
36:
    cmp rcx, r14
    jae 37f
    movzx eax, byte ptr [rsi + rcx]
    mov word ptr [rdi + rcx * 2], ax
    inc rcx
    jmp 36b
37:
    mov word ptr [rdi + rcx * 2], 0
    lea rbx, [r14 + 1]
    shl rbx, 1                        // rbx = load_options_bytes

    // Build full kernel DevicePath in g_dp_buf
    lea rcx, [r13 + 0x0D8]
    call uefi_build_kernel_dp
    test rax, rax
    jnz 85f

    // Boot via rushb_uefi_with_initrd_provider(bs, initrd_buf, total_size, uefi_start_kernel_cb, load_options_bytes)
    mov rcx, qword ptr [rip + g_bs]
    mov rdx, qword ptr [rsp + 128]
    mov r8, qword ptr [rsp + 120]
    lea r9, [rip + uefi_start_kernel_cb]
    mov qword ptr [rsp + 32], rbx
    call rushb_uefi_with_initrd_provider
    jmp 85f

69:
    mov rcx, rbx
    call qword ptr [rbx + 0x10]
    jmp 92f
70:
    mov rax, rdi
    jmp 99f
84:
    mov rax, 0x8000000000000005       // EFI_BAD_BUFFER_SIZE
    jmp 85f
86:
    mov rax, rdi
85:
    // Cleanup any still-open initrd handles and free initrd_buf
    mov rdi, rax
    xor ebx, ebx
87:
    cmp ebx, 3
    jae 88f
    mov rcx, qword ptr [rsp + 48 + rbx * 8]
    test rcx, rcx
    jz 871f
    call qword ptr [rcx + 0x10]
871:
    inc ebx
    jmp 87b
88:
    mov rcx, qword ptr [rsp + 128]
    test rcx, rcx
    jz 89f
    mov rax, qword ptr [rip + g_bs]
    call qword ptr [rax + 0x48]       // FreePool
89:
    mov rax, rdi
    jmp 99f

91:
    mov rax, 0x8000000000000002       // EFI_INVALID_PARAMETER
    jmp 99f
92:
    mov rax, 0x8000000000000003       // EFI_UNSUPPORTED
99:
    add rsp, 152
    pop r15
    pop r14
    pop r13
    pop r12
    pop rsi
    pop rdi
    pop rbp
    pop rbx
    ret

// ---------------------------------------------------------------------------
// Read-only GUIDs and constant strings
// ---------------------------------------------------------------------------
.p2align 4
uefi_g_global_var:
    // 8be4df61-93ca-11d2-aa0d-00e098032b8c
    .long 0x8be4df61
    .word 0x93ca
    .word 0x11d2
    .byte 0xaa, 0x0d, 0x00, 0xe0, 0x98, 0x03, 0x2b, 0x8c

.p2align 4
uefi_g_loaded_image:
    // 5b1b31a1-9562-11d2-8e3f-00a0c969723b
    .long 0x5b1b31a1
    .word 0x9562
    .word 0x11d2
    .byte 0x8e, 0x3f, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b

.p2align 4
uefi_g_device_path:
    // 09576e91-6d3f-11d2-8e39-00a0c969723b
    .long 0x09576e91
    .word 0x6d3f
    .word 0x11d2
    .byte 0x8e, 0x39, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b

.p2align 4
uefi_g_simple_fs:
    // 964e5b22-6459-11d2-8e39-00a0c969723b
    .long 0x964e5b22
    .word 0x6459
    .word 0x11d2
    .byte 0x8e, 0x39, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b

.p2align 4
uefi_g_file_info:
    // 09576e92-6d3f-11d2-8e39-00a0c969723b
    .long 0x09576e92
    .word 0x6d3f
    .word 0x11d2
    .byte 0x8e, 0x39, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b

.p2align 4
uefi_g_serial_io:
    // bb25cf6f-f1d4-11d2-9a0c-0090273fc1fd
    .long 0xbb25cf6f
    .word 0xf1d4
    .word 0x11d2
    .byte 0x9a, 0x0c, 0x00, 0x90, 0x27, 0x3f, 0xc1, 0xfd

.p2align 2
uefi_w_secureboot:
    .word 'S','e','c','u','r','e','B','o','o','t',0

uefi_s_banner:      .asciz "RUSHB-UEFI-1\r\n"
uefi_s_secboot:     .asciz "Secure Boot enabled or unreadable\r\n"
uefi_s_cfg_path:    .asciz "/rushb/config.toml"
uefi_s_cfg_prev:    .asciz "/rushb/config.toml.previous"
uefi_s_recovery:    .asciz "Opening recovery configuration\r\n"
uefi_s_fallback:    .asciz "Trying previous generation once\r\n"
uefi_s_booting:     .asciz "Booting "
uefi_s_default_tag: .asciz " (default)"
uefi_s_menu_keys:   .ascii "123456789abcdefg"
uefi_s_err_prefix:  .asciz "rushb: boot failed (0x"
uefi_s_hex_digits:  .ascii "0123456789ABCDEF"

// ---------------------------------------------------------------------------
// Zero-initialized runtime state (.bss)
// ---------------------------------------------------------------------------
.bss
.p2align 4
g_image_handle:   .space 8
g_st:             .space 8
g_bs:             .space 8
g_rs:             .space 8
g_con_in:         .space 8
g_con_out:        .space 8
g_serial:         .space 8
g_root:           .space 8
g_device_handle:  .space 8
g_cfg:            .space 8
g_started:        .space 4
.p2align 4
g_raw_kernel:     .space 40
.p2align 4
g_file_info:      .space 640
.p2align 4
g_ascii_buf:      .space 512
.p2align 4
g_cmdline_buf:    .space 2048
.p2align 4
g_utf16_path_buf: .space 512
.p2align 4
g_utf16_msg_buf:  .space 4096
.p2align 4
g_utf16_cmdline:  .space 4104
.p2align 4
g_dp_buf:         .space 4096
.p2align 4
g_header_buf:     .space 4096

.text
