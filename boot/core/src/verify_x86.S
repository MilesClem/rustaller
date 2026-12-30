// x86 (32-bit cdecl) assembly implementations of PE32+ EFI and Linux bzImage
// header verification for the 32-bit flat protected-mode BIOS loader.

.text

// i64 rushb_verify_efi_version(const u8 *header, usize header_len, u32 image_size)
//   [ebp + 8]  = header
//   [ebp + 12] = header_len
//   [ebp + 16] = image_size
// Returns edx:eax = -1 on error, or (0 : (major << 16 | minor)) on success.
.p2align 4
.globl rushb_verify_efi_version
rushb_verify_efi_version:
    push ebp
    mov ebp, esp
    push ebx
    push esi
    push edi
    sub esp, 24
    // Locals:
    //   [ebp - 16] = optional ptr
    //   [ebp - 20] = image_end
    //   [ebp - 24] = headers_end
    //   [ebp - 28] = entry
    //   [ebp - 32] = entry_in_code
    //   [ebp - 36] = count

    mov esi, dword ptr [ebp + 8]   // esi = header
    mov ecx, dword ptr [ebp + 12]  // ecx = header_len
    cmp ecx, 0x40
    jb 90f
    cmp word ptr [esi], 0x5a4d     // "MZ"
    jne 90f

    mov eax, dword ptr [esi + 0x3c] // offset = e_lfanew
    cmp eax, 64
    jb 90f
    cmp eax, ecx
    ja 90f
    sub ecx, eax                   // ecx = pe_len = header_len - offset
    cmp ecx, 24
    jb 90f

    lea edi, [esi + eax]           // edi = pe = header + offset
    cmp dword ptr [edi], 0x00004550 // "PE\0\0"
    jne 90f
    cmp word ptr [edi + 4], 0x8664 // IMAGE_FILE_MACHINE_AMD64
    jne 90f

    movzx edx, word ptr [edi + 6]  // edx = count
    cmp edx, 1
    jb 90f
    cmp edx, 96
    ja 90f
    mov dword ptr [ebp - 36], edx

    test word ptr [edi + 22], 0x2  // IMAGE_FILE_EXECUTABLE_IMAGE
    jz 90f

    movzx ebx, word ptr [edi + 20] // ebx = optional_size
    cmp ebx, 112
    jb 90f

    // section_offset = 24 + optional_size
    // sections_end   = section_offset + count * 40
    imul edx, edx, 40
    lea edx, [edx + ebx + 24]      // edx = sections_end
    cmp edx, ecx                   // sections_end <= pe_len
    ja 90f

    // Check offset + sections_end overflow and compare with headers_end later
    add eax, edx
    jc 90f
    push eax                       // save (offset + sections_end) on stack temporarily

    lea esi, [edi + 24]            // esi = optional header
    mov dword ptr [ebp - 16], esi

    cmp word ptr [esi], 0x020b     // PE32+
    jne 91f
    cmp word ptr [esi + 68], 10    // EFI_APPLICATION
    jne 91f

    mov ecx, ebx
    sub ecx, 112
    shr ecx, 3
    cmp dword ptr [esi + 108], ecx // directories <= (optional_size - 112) / 8
    ja 91f

    mov eax, dword ptr [esi + 56]  // image_end
    mov ecx, dword ptr [esi + 60]  // headers_end
    mov edx, dword ptr [esi + 16]  // entry
    mov dword ptr [ebp - 20], eax
    mov dword ptr [ebp - 24], ecx
    mov dword ptr [ebp - 28], edx

    // min_end = min(image_size, image_end)
    mov esi, dword ptr [ebp + 16]  // image_size
    cmp esi, eax
    jbe 10f
    mov esi, eax
10:
    cmp ecx, esi                   // headers_end <= min_end
    ja 91f

    pop esi                        // esi = offset + sections_end
    cmp esi, ecx                   // offset + sections_end <= headers_end
    ja 90f

    // entry >= headers_end && entry < image_end
    cmp edx, ecx
    jb 90f
    cmp edx, eax
    jae 90f

    // Section loop: edi + 24 + optional_size
    lea esi, [edi + ebx + 24]      // esi = current section
    mov dword ptr [ebp - 32], 0    // entry_in_code = 0

20:
    mov eax, dword ptr [esi + 8]   // virtual_size
    mov ecx, dword ptr [esi + 12]  // virtual_offset
    mov edx, dword ptr [esi + 16]  // raw_size
    mov ebx, dword ptr [esi + 20]  // raw_offset

    test edx, edx
    jz 25f
    cmp ebx, dword ptr [ebp - 24]  // raw_offset >= headers_end
    jb 90f
    add ebx, edx
    jc 90f
    cmp ebx, dword ptr [ebp + 16]  // raw_offset + raw_size <= image_size
    ja 90f

25:
    // span = max(virtual_size, raw_size)
    cmp eax, edx
    jae 26f
    mov eax, edx
26:
    add eax, ecx
    jc 90f
    cmp eax, dword ptr [ebp - 20]  // virtual_offset + span <= image_end
    ja 90f

    // Check entry in executable section
    mov eax, dword ptr [ebp - 28]  // entry
    sub eax, ecx
    jc 30f
    cmp eax, edx
    jae 30f
    test dword ptr [esi + 36], 0x20000000
    jz 30f
    mov dword ptr [ebp - 32], 1

30:
    add esi, 40
    dec dword ptr [ebp - 36]
    jnz 20b

    cmp dword ptr [ebp - 32], 0
    je 90f

    mov esi, dword ptr [ebp - 16]
    movzx eax, word ptr [esi + 44]
    shl eax, 16
    movzx ecx, word ptr [esi + 46]
    or eax, ecx
    xor edx, edx
    jmp 99f

91:
    add esp, 4
90:
    mov eax, -1
    mov edx, -1
99:
    add esp, 24
    pop edi
    pop esi
    pop ebx
    pop ebp
    ret

// u32 rushb_verify_linux_kernel(
//   [ebp + 8]  = header: *const u8,
//   [ebp + 12] = header_len: usize,
//   [ebp + 16] = image_size_lo: u32,
//   [ebp + 20] = image_size_hi: u32,
//   [ebp + 24] = mode: u32 (0 = Bios, 1 = Efi),
//   [ebp + 28] = cmdline_bytes: usize,
//   [ebp + 32] = out: *mut RawLinuxKernel
// ) -> u32
.p2align 4
.globl rushb_verify_linux_kernel
rushb_verify_linux_kernel:
    push ebp
    mov ebp, esp
    push ebx
    push esi
    push edi

    mov esi, dword ptr [ebp + 8]   // esi = header
    mov edi, dword ptr [ebp + 32]  // edi = out

    // 1. boot_payload_size: 1 <= image_size <= 512 MiB
    cmp dword ptr [ebp + 20], 0
    jne 91f
    mov eax, dword ptr [ebp + 16]  // eax = image_size
    test eax, eax
    jz 91f
    cmp eax, 0x20000000
    ja 91f

    // 2. bzImage header checks
    cmp dword ptr [ebp + 12], 4096
    jb 92f
    cmp eax, 4096
    jb 92f
    cmp word ptr [esi + 0x1fe], 0xaa55
    jne 92f
    cmp byte ptr [esi + 0x200], 0xeb
    jne 92f
    movzx ecx, byte ptr [esi + 0x201]
    cmp ecx, 0x7f
    ja 92f
    cmp dword ptr [esi + 0x202], 0x53726448 // "HdrS"
    jne 92f
    cmp word ptr [esi + 0x206], 0x020c
    jb 92f
    test byte ptr [esi + 0x211], 1
    jz 92f
    cmp byte ptr [esi + 0x234], 0
    je 92f
    test word ptr [esi + 0x236], 1
    jz 92f

    // 3. header_end = 0x202 + header[0x201] >= 0x264
    add ecx, 0x202
    cmp ecx, 0x264
    jb 93f
    mov dword ptr [edi + 0], ecx
    mov dword ptr [edi + 4], 0

    // 4. setup_sectors & protected_offset / protected_size
    movzx ecx, byte ptr [esi + 0x1f1]
    test ecx, ecx
    jnz 10f
    mov ecx, 4
10:
    inc ecx
    shl ecx, 9                     // ecx = protected_offset
    mov dword ptr [edi + 24], ecx

    mov edx, dword ptr [esi + 0x1f4] // syssize
    test edx, edx
    jz 94f
    cmp edx, 0x0fffffff
    ja 94f
    shl edx, 4                     // edx = protected_size
    sub eax, ecx                   // image_size - protected_offset
    jc 94f
    cmp edx, eax
    ja 94f
    mov dword ptr [edi + 28], edx

    // 5. payload_offset + payload_size <= protected_size
    mov eax, dword ptr [esi + 0x248]
    mov ecx, dword ptr [esi + 0x24c]
    test ecx, ecx
    jz 95f
    add eax, ecx
    jc 95f
    cmp eax, edx
    ja 95f

    // 6. alignment & workspace
    mov eax, dword ptr [esi + 0x230] // alignment
    mov ecx, dword ptr [esi + 0x260] // workspace
    cmp ecx, edx                   // workspace >= protected_size
    jb 96f
    cmp eax, 4096
    jb 96f
    lea ebx, [eax - 1]
    test eax, ebx
    jnz 96f
    mov dword ptr [edi + 32], eax
    mov dword ptr [edi + 36], ecx

    // 7. cmdline_bytes <= 2047 && <= cmdline_size
    mov edx, dword ptr [ebp + 28]
    cmp edx, 2047
    ja 97f
    cmp edx, dword ptr [esi + 0x238]
    ja 97f

    // preferred_address & initrd_limit
    mov edx, dword ptr [esi + 0x258]
    mov ebx, dword ptr [esi + 0x25c]
    mov dword ptr [edi + 8], edx
    mov dword ptr [edi + 12], ebx

    mov edx, dword ptr [esi + 0x22c]
    xor ebx, ebx
    add edx, 1
    adc ebx, 0
    mov dword ptr [edi + 16], edx
    mov dword ptr [edi + 20], ebx

    // 8/9. Mode check
    cmp dword ptr [ebp + 24], 0
    jne 50f

    // BIOS mode: preferred_address must fit below 0xfffff000
    cmp dword ptr [edi + 12], 0    // pref_hi == 0
    jne 98f
    mov edx, dword ptr [edi + 8]   // pref_lo
    cmp edx, 0x100000
    jae 40f
    mov edx, 0x100000
40:
    // edx = min_addr, eax = alignment (power of 2), ecx = workspace
    lea ebx, [eax - 1]
    add edx, ebx
    jc 98f
    not ebx
    and edx, ebx
    add edx, ecx
    jc 98f
    cmp edx, 0xfffff000
    ja 98f
    jmp 80f

50:
    // EFI mode: call rushb_verify_efi_version(header, header_len, image_size_lo)
    push dword ptr [ebp + 16]
    push dword ptr [ebp + 12]
    push esi
    call rushb_verify_efi_version
    add esp, 12
    test edx, edx
    js 99f
    test ax, ax                    // minor == 0
    jnz 99f
    shr eax, 16                    // major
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
    pop edi
    pop esi
    pop ebx
    pop ebp
    ret
