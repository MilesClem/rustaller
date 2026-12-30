// x86_64 System V ABI (extern "sysv64") validators for PE32+ EFI applications
// and Linux x86-64 bzImage headers. Portable across ELF (Linux) and COFF (UEFI).

.text

// i64 rushb_verify_efi_version(const u8 *header, usize header_len, u32 image_size)
//   rdi = header
//   rsi = header_len
//   edx = image_size
// Returns:
//   -1 on error
//   ((major_u16 << 16) | minor_u16) >= 0 on success
.p2align 4
.globl rushb_verify_efi_version
rushb_verify_efi_version:
    push rbx
    push r12
    push r13
    push r14
    push r15

    mov r12d, edx                 // r12 = image_size (zero-extended u64)

    // Need at least 0x40 bytes for DOS header ("MZ" + e_lfanew at 0x3c)
    cmp rsi, 0x40
    jb 90f
    cmp word ptr [rdi], 0x5a4d    // "MZ"
    jne 90f

    mov eax, dword ptr [rdi + 0x3c] // offset = e_lfanew (zero-extended u64)
    cmp rax, 64
    jb 90f
    cmp rax, rsi
    ja 90f
    mov rcx, rsi
    sub rcx, rax                  // rcx = pe_len = header_len - offset
    cmp rcx, 24
    jb 90f

    lea r8, [rdi + rax]           // r8 = pe = header + offset
    cmp dword ptr [r8], 0x00004550 // "PE\0\0"
    jne 90f
    cmp word ptr [r8 + 4], 0x8664 // IMAGE_FILE_MACHINE_AMD64
    jne 90f

    movzx r9d, word ptr [r8 + 6]  // r9 = count (NumberOfSections)
    cmp r9d, 1
    jb 90f
    cmp r9d, 96
    ja 90f

    test word ptr [r8 + 22], 0x2  // IMAGE_FILE_EXECUTABLE_IMAGE
    jz 90f

    movzx r10d, word ptr [r8 + 20] // r10 = optional_size
    cmp r10d, 112
    jb 90f

    // section_offset = 24 + optional_size
    // sections_end   = section_offset + count * 40
    lea r11, [r10 + 24]           // r11 = section_offset
    imul rdx, r9, 40
    add rdx, r11                  // rdx = sections_end
    cmp rdx, rcx                  // sections_end <= pe_len?
    ja 90f

    lea rbx, [r8 + 24]            // rbx = optional header

    cmp word ptr [rbx], 0x020b    // PE32+ magic
    jne 90f
    cmp word ptr [rbx + 68], 10   // IMAGE_SUBSYSTEM_EFI_APPLICATION
    jne 90f

    // directories <= (optional_size - 112) / 8
    mov rcx, r10
    sub rcx, 112
    shr rcx, 3
    mov r13d, dword ptr [rbx + 108] // directories (zero-extended)
    cmp r13, rcx
    ja 90f

    mov r13d, dword ptr [rbx + 56]  // r13 = image_end (SizeOfImage)
    mov r14d, dword ptr [rbx + 60]  // r14 = headers_end (SizeOfHeaders)
    mov r15d, dword ptr [rbx + 16]  // r15 = entry (AddressOfEntryPoint)

    // min_end = min(image_size, image_end)
    mov rcx, r12
    cmp rcx, r13
    cmova rcx, r13
    cmp r14, rcx                  // headers_end <= min(image_size, image_end)
    ja 90f

    // offset + sections_end <= headers_end
    add rax, rdx
    cmp rax, r14
    ja 90f

    // entry >= headers_end && entry < image_end
    cmp r15, r14
    jb 90f
    cmp r15, r13
    jae 90f

    // Iterate over sections: r8 + r11, count = r9
    lea rsi, [r8 + r11]           // rsi = current section ptr
    xor ecx, ecx                  // ecx = entry_in_code (0 or 1)

10:
    mov eax, dword ptr [rsi + 8]  // rax = virtual_size
    mov edx, dword ptr [rsi + 12] // rdx = virtual_offset
    mov r10d, dword ptr [rsi + 16] // r10 = raw_size
    mov r11d, dword ptr [rsi + 20] // r11 = raw_offset

    test r10d, r10d
    jz 20f
    // raw_size != 0: raw_offset >= headers_end && raw_offset + raw_size <= image_size
    cmp r11, r14
    jb 90f
    add r11, r10                  // u64 addition cannot overflow u64
    cmp r11, r12
    ja 90f

20:
    // span = max(virtual_size, raw_size)
    cmp rax, r10
    cmovb rax, r10
    // virtual_offset + span <= image_end
    add rax, rdx
    cmp rax, r13
    ja 90f

    // Check if entry is inside [virtual_offset, virtual_offset + raw_size) and executable
    cmp r15, rdx
    jb 30f
    mov rax, r15
    sub rax, rdx
    cmp rax, r10
    jae 30f
    test dword ptr [rsi + 36], 0x20000000 // IMAGE_SCN_MEM_EXECUTE
    jz 30f
    mov ecx, 1

30:
    add rsi, 40
    dec r9
    jnz 10b

    test ecx, ecx
    jz 90f

    // Return ((major_u16 << 16) | minor_u16)
    movzx eax, word ptr [rbx + 44]
    shl eax, 16
    movzx edx, word ptr [rbx + 46]
    or eax, edx

    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    ret

90:
    mov rax, -1
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    ret

// u32 rushb_verify_linux_kernel(
//   rdi = header: *const u8,
//   rsi = header_len: usize,
//   rdx = image_size: u64,
//   ecx = mode: u32 (0 = Bios, 1 = Efi),
//   r8  = cmdline_bytes: usize,
//   r9  = out: *mut RawLinuxKernel
// ) -> u32 (0 = ok, 1..=9 = error code)
//
// RawLinuxKernel layout:
//   +0 : header_end: u64
//   +8 : preferred_address: u64
//   +16: initrd_limit: u64
//   +24: protected_offset: u32
//   +28: protected_size: u32
//   +32: alignment: u32
//   +36: workspace: u32
.p2align 4
.globl rushb_verify_linux_kernel
rushb_verify_linux_kernel:
    push rbx
    push r12
    push r13
    push r14
    push r15

    mov r12, rdi                  // r12 = header
    mov r13, rsi                  // r13 = header_len
    mov r14, rdx                  // r14 = image_size
    mov r15d, ecx                 // r15d = mode
    mov rbx, r9                   // rbx = out

    // 1. boot_payload_size: 1 <= image_size <= 512 MiB (0x2000_0000)
    test r14, r14
    jz 91f
    cmp r14, 0x20000000
    ja 91f

    // 2. bzImage header magic & flags
    cmp r13, 4096
    jb 92f
    cmp r14, 4096
    jb 92f
    cmp word ptr [r12 + 0x1fe], 0xaa55
    jne 92f
    cmp byte ptr [r12 + 0x200], 0xeb
    jne 92f
    movzx eax, byte ptr [r12 + 0x201]
    cmp eax, 0x7f
    ja 92f
    cmp dword ptr [r12 + 0x202], 0x53726448 // "HdrS"
    jne 92f
    cmp word ptr [r12 + 0x206], 0x020c
    jb 92f
    test byte ptr [r12 + 0x211], 1
    jz 92f
    cmp byte ptr [r12 + 0x234], 0
    je 92f
    test word ptr [r12 + 0x236], 1
    jz 92f

    // 3. header_end = 0x202 + header[0x201] >= 0x264
    add rax, 0x202
    cmp rax, 0x264
    jb 93f
    mov qword ptr [rbx + 0], rax  // out.header_end

    // 4. setup_sectors and protected_offset / protected_size
    movzx ecx, byte ptr [r12 + 0x1f1]
    test ecx, ecx
    jnz 10f
    mov ecx, 4
10:
    inc ecx
    shl ecx, 9                    // ecx = protected_offset = (setup_sectors + 1) * 512
    mov dword ptr [rbx + 24], ecx // out.protected_offset

    mov edx, dword ptr [r12 + 0x1f4] // syssize (u32 -> u64)
    test edx, edx
    jz 94f
    cmp edx, 0x0fffffff           // checked_mul(16) must fit in u32
    ja 94f
    shl edx, 4                    // edx = protected_size (u32)
    mov eax, r14d                 // image_size <= 512 MiB fits in u32
    sub eax, ecx                  // image_size - protected_offset (check borrow!)
    jc 94f
    cmp edx, eax
    ja 94f
    mov dword ptr [rbx + 28], edx // out.protected_size

    // 5. payload_offset + payload_size <= protected_size, payload_size != 0
    mov eax, dword ptr [r12 + 0x248] // payload_offset (u64)
    mov ecx, dword ptr [r12 + 0x24c] // payload_size (u64)
    test ecx, ecx
    jz 95f
    add rax, rcx                  // u64 sum catches u32 overflow
    cmp rax, rdx                  // rdx = protected_size (zero-extended)
    ja 95f

    // 6. alignment & workspace
    mov eax, dword ptr [r12 + 0x230] // alignment
    mov ecx, dword ptr [r12 + 0x260] // workspace
    cmp ecx, edx                  // workspace >= protected_size
    jb 96f
    cmp eax, 4096                 // alignment >= 4096
    jb 96f
    lea r10d, [eax - 1]
    test eax, r10d                // is_power_of_two
    jnz 96f
    mov dword ptr [rbx + 32], eax // out.alignment
    mov dword ptr [rbx + 36], ecx // out.workspace

    // 7. cmdline_bytes <= 2047 && cmdline_bytes <= cmdline_size
    cmp r8, 2047
    ja 97f
    mov r10d, dword ptr [r12 + 0x238] // zero-extended u64
    cmp r8, r10
    ja 97f

    // Store preferred_address and initrd_limit
    mov r10, qword ptr [r12 + 0x258] // preferred_address
    mov qword ptr [rbx + 8], r10
    mov r11d, dword ptr [r12 + 0x22c] // initrd_addr_max
    inc r11                       // u64(initrd_addr_max) + 1
    mov qword ptr [rbx + 16], r11

    // 8/9. Mode-specific check
    test r15d, r15d
    jnz 50f

    // BIOS mode:
    // min_addr = max(0x100000, preferred_address)
    mov rdx, 0x100000
    cmp r10, rdx
    cmovb r10, rdx
    // checked_next_multiple_of(alignment) (eax is power of 2, zero-extended in rax)
    lea rdx, [rax - 1]            // mask = alignment - 1
    add r10, rdx
    jc 98f
    not rdx
    and r10, rdx
    // checked_add(workspace) (ecx zero-extended in rcx)
    add r10, rcx
    jc 98f
    mov rdx, 0xfffff000
    cmp r10, rdx
    ja 98f
    jmp 80f

50:
    // EFI mode: call rushb_verify_efi_version(header, header_len, image_size as u32)
    mov rdi, r12
    mov rsi, r13
    mov edx, r14d
    call rushb_verify_efi_version
    test rax, rax
    js 99f
    // minor = ax, major = (eax >> 16)
    test ax, ax
    jnz 99f
    shr eax, 16
    // valid iff major == 2 || (major & 1) != 0
    cmp eax, 2
    je 80f
    test eax, 1
    jz 99f

80:
    xor eax, eax
    jmp 999f

91: mov eax, 1
    jmp 999f
92: mov eax, 2
    jmp 999f
93: mov eax, 3
    jmp 999f
94: mov eax, 4
    jmp 999f
95: mov eax, 5
    jmp 999f
96: mov eax, 6
    jmp 999f
97: mov eax, 7
    jmp 999f
98: mov eax, 8
    jmp 999f
99: mov eax, 9

999:
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    ret
