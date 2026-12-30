// x86 (32-bit cdecl) assembly implementation of the E820 highest-aligned-gap
// physical memory allocator for rushb-bios.
// Reserved E820 entries take precedence even when firmware supplies overlapping records.

.text

// u32 rushb_e820_allocate(
//   [ebp + 8]  = map: *const Region (packed 20B: start u64, size u64, kind u32)
//   [ebp + 12] = map_len: u32
//   [ebp + 16] = size: u32
//   [ebp + 20] = align: u32
//   [ebp + 24] = min_lo: u32
//   [ebp + 28] = min_hi: u32
//   [ebp + 32] = lim_lo: u32
//   [ebp + 36] = lim_hi: u32
//   [ebp + 40] = used: *const (u32, u32)
//   [ebp + 44] = used_len: u32
// ) -> u32 (0 on failure)
.p2align 4
.globl rushb_e820_allocate
rushb_e820_allocate:
    push ebp
    mov ebp, esp
    push ebx
    push esi
    push edi
    sub esp, 40
    // Locals:
    //   [ebp - 16] = best
    //   [ebp - 20] = eff_lim
    //   [ebp - 24] = low
    //   [ebp - 28] = high
    //   [ebp - 32] = start
    //   [ebp - 36] = end
    //   [ebp - 40] = cur_region ptr
    //   [ebp - 44] = rem_regions
    //   [ebp - 48] = found_overlap
    //   [ebp - 52] = min_p

    mov dword ptr [ebp - 16], 0    // best = 0

    // Validate size != 0 and align is power of two
    mov eax, dword ptr [ebp + 16]
    test eax, eax
    jz 99f
    mov eax, dword ptr [ebp + 20]
    test eax, eax
    jz 99f
    lea ecx, [eax - 1]
    test eax, ecx
    jnz 99f

    // eff_lim = min(limit, BIOS_LOAD_LIMIT = 0xfffff000)
    mov eax, 0xfffff000
    cmp dword ptr [ebp + 36], 0
    jne 10f
    cmp dword ptr [ebp + 32], eax
    jae 10f
    mov eax, dword ptr [ebp + 32]
10:
    mov dword ptr [ebp - 20], eax  // eff_lim

    // If minimum >= eff_lim, nothing can fit
    cmp dword ptr [ebp + 28], 0
    jne 99f
    cmp dword ptr [ebp + 24], eax
    jae 99f

    mov ecx, dword ptr [ebp + 12]
    test ecx, ecx
    jz 99f
    mov esi, dword ptr [ebp + 8]
    mov dword ptr [ebp - 40], esi
    mov dword ptr [ebp - 44], ecx

20:
    // Outer loop over E820 regions
    mov esi, dword ptr [ebp - 40]
    cmp dword ptr [esi + 16], 1    // kind == 1 (usable RAM)
    jne 70f

    // Skip if r.start >= eff_lim
    cmp dword ptr [esi + 4], 0
    jne 70f
    mov eax, dword ptr [esi + 0]   // r.start_lo
    cmp eax, dword ptr [ebp - 20]
    jae 70f

    // low = max(r.start_lo, min_lo)
    cmp eax, dword ptr [ebp + 24]
    jae 22f
    mov eax, dword ptr [ebp + 24]
22:
    mov dword ptr [ebp - 24], eax  // low

    // r_end = r.start + r.size (64-bit)
    mov ecx, dword ptr [esi + 0]
    mov edx, dword ptr [esi + 4]
    add ecx, dword ptr [esi + 8]
    adc edx, dword ptr [esi + 12]

    // high = min(r_end, eff_lim)
    mov eax, dword ptr [ebp - 20]
    test edx, edx
    jnz 24f
    cmp ecx, eax
    jae 24f
    mov eax, ecx
24:
    mov dword ptr [ebp - 28], eax  // high

30:
    // Inner loop: try placing [start, start + size) at top of [low, high)
    mov eax, dword ptr [ebp - 28]  // high
    sub eax, dword ptr [ebp + 16]  // high - size
    jc 70f
    mov ecx, dword ptr [ebp + 20]  // align
    dec ecx
    not ecx
    and eax, ecx                   // start = (high - size) & !(align - 1)
    cmp eax, dword ptr [ebp - 24]  // start >= low?
    jb 70f
    mov dword ptr [ebp - 32], eax  // start
    add eax, dword ptr [ebp + 16]  // end = start + size
    mov dword ptr [ebp - 36], eax  // end

    mov dword ptr [ebp - 48], 0    // found_overlap = 0
    mov dword ptr [ebp - 52], 0xffffffff // min_p

    // Obstacle scan 1: non-usable E820 entries with size != 0
    mov edi, dword ptr [ebp + 8]
    mov ecx, dword ptr [ebp + 12]
40:
    cmp dword ptr [edi + 16], 1
    je 45f
    mov eax, dword ptr [edi + 8]
    or eax, dword ptr [edi + 12]
    jz 45f

    // p < end?
    cmp dword ptr [edi + 4], 0
    jne 45f
    mov eax, dword ptr [edi + 0]   // p_lo
    cmp eax, dword ptr [ebp - 36]  // p_lo < end
    jae 45f

    // q = p + size; start < q?
    mov ebx, eax
    xor edx, edx
    add ebx, dword ptr [edi + 8]
    adc edx, dword ptr [edi + 12]
    test edx, edx
    jnz 42f
    cmp ebx, dword ptr [ebp - 32]  // q_lo > start
    jbe 45f
42:
    mov dword ptr [ebp - 48], 1
    cmp eax, dword ptr [ebp - 52]
    jae 45f
    mov dword ptr [ebp - 52], eax
45:
    add edi, 20
    dec ecx
    jnz 40b

    // Obstacle scan 2: caller-provided used ranges (u32, u32)
    mov ecx, dword ptr [ebp + 44]
    test ecx, ecx
    jz 60f
    mov edi, dword ptr [ebp + 40]
50:
    mov eax, dword ptr [edi + 0]   // p
    cmp eax, dword ptr [ebp - 36]  // p < end
    jae 55f
    mov ebx, eax
    xor edx, edx
    add ebx, dword ptr [edi + 4]   // q = p + n
    adc edx, 0
    test edx, edx
    jnz 52f
    cmp ebx, dword ptr [ebp - 32]  // q > start
    jbe 55f
52:
    mov dword ptr [ebp - 48], 1
    cmp eax, dword ptr [ebp - 52]
    jae 55f
    mov dword ptr [ebp - 52], eax
55:
    add edi, 8
    dec ecx
    jnz 50b

60:
    cmp dword ptr [ebp - 48], 0
    je 65f
    // Overlap found: lower high to min_p and retry
    mov eax, dword ptr [ebp - 52]
    mov dword ptr [ebp - 28], eax
    jmp 30b

65:
    // No overlap: update best = max(best, start) and move to next E820 region
    mov eax, dword ptr [ebp - 32]
    cmp eax, dword ptr [ebp - 16]
    jbe 70f
    mov dword ptr [ebp - 16], eax

70:
    add dword ptr [ebp - 40], 20
    dec dword ptr [ebp - 44]
    jnz 20b

99:
    mov eax, dword ptr [ebp - 16]
    add esp, 40
    pop edi
    pop esi
    pop ebx
    pop ebp
    ret
