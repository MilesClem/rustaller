// Pure x86_64 System V ABI (extern "sysv64") parser and Linux command-line
// builder for /boot/rushb/config.toml. Portable across ELF (Linux) and COFF (UEFI).
//
// RawBootConfig layout (total size 0x12000 = 73728 bytes):
//   +0x0000 : default_name [84]
//   +0x0054 : timeout u32
//   +0x0058 : serial u32
//   +0x005C : baudrate u32
//   +0x0060 : entry_count u32
//   +0x0064 : default_index u32
//   +0x0068 : previous_index i32
//   +0x006C : has_consoles u32
//   +0x0070 : console_count u32
//   +0x0074 : has_rootflags u32
//   +0x0078 : has_cmdline_override u32
//   +0x0080 : root [80]
//   +0x00D0 : rootfstype [16]
//   +0x00E0 : mode [8]
//   +0x00E8 : rootflags [264]
//   +0x01F0 : consoles [4][68]
//   +0x0300 : cmdline [2048]
//   +0x0B00 : cmdline_override [2048]
//   +0x2000 : entries [16] (stride 0x1000 = 4096 bytes)
//
// RawEntry layout (stride 0x1000):
//   +0x000 : name [84]
//   +0x054 : version [132]
//   +0x0D8 : kernel [244]
//   +0x1CC : initrd_count u32
//   +0x1D0 : initrds [3][244]
//   +0x4AC : cmdline [2048]

.text

// Internal helper: compare slice (rdi, rsi) with NUL-terminated ASCII string rdx.
// Returns eax = 1 if equal, 0 otherwise. Preserves r12-r15, rbx.
.p2align 4
cfg_streq:
    xor ecx, ecx
1:
    cmp rcx, rsi
    je 2f
    mov al, byte ptr [rdx + rcx]
    test al, al
    jz 3f
    cmp al, byte ptr [rdi + rcx]
    jne 3f
    inc rcx
    jmp 1b
2:
    cmp byte ptr [rdx + rcx], 0
    jne 3f
    mov eax, 1
    ret
3:
    xor eax, eax
    ret

// Internal helper: compare two NUL-terminated strings (rdi, rsi).
// Returns eax = 1 if equal, 0 otherwise.
.p2align 4
cfg_cstreq:
    xor ecx, ecx
1:
    mov al, byte ptr [rdi + rcx]
    cmp al, byte ptr [rsi + rcx]
    jne 3f
    test al, al
    jz 2f
    inc rcx
    jmp 1b
2:
    mov eax, 1
    ret
3:
    xor eax, eax
    ret

// Internal helper: copy NUL-terminated string from rsi to rdi.
.p2align 4
cfg_strcpy:
    xor ecx, ecx
1:
    mov al, byte ptr [rsi + rcx]
    mov byte ptr [rdi + rcx], al
    inc rcx
    test al, al
    jnz 1b
    ret

// Internal helper: skip spaces, tabs, CR, LF, and # comments. Uses r12 (cur), r13 (end).
.p2align 4
cfg_skip_ws_nl:
1:
    cmp r12, r13
    jae 9f
    mov al, byte ptr [r12]
    cmp al, ' '
    je 2f
    cmp al, 0x09
    je 2f
    cmp al, 0x0d
    je 2f
    cmp al, 0x0a
    je 2f
    cmp al, '#'
    je 3f
    ret
2:
    inc r12
    jmp 1b
3:
    inc r12
    cmp r12, r13
    jae 9f
    cmp byte ptr [r12], 0x0a
    jne 3b
    inc r12
    jmp 1b
9:
    ret

// Internal helper: skip horizontal whitespace (space, tab).
.p2align 4
cfg_skip_hws:
1:
    cmp r12, r13
    jae 9f
    mov al, byte ptr [r12]
    cmp al, ' '
    je 2f
    cmp al, 0x09
    jne 9f
2:
    inc r12
    jmp 1b
9:
    ret

// Internal helper: skip optional hws + optional # comment + require EOL or EOF.
// Returns eax = 0 on ok, 1 on trailing garbage.
.p2align 4
cfg_skip_eol:
    call cfg_skip_hws
    cmp r12, r13
    jae 8f
    mov al, byte ptr [r12]
    cmp al, '#'
    jne 2f
1:
    inc r12
    cmp r12, r13
    jae 8f
    cmp byte ptr [r12], 0x0a
    jne 1b
    inc r12
    jmp 8f
2:
    cmp al, 0x0d
    jne 3f
    inc r12
    cmp r12, r13
    jae 8f
    cmp byte ptr [r12], 0x0a
    jne 8f
    inc r12
    jmp 8f
3:
    cmp al, 0x0a
    jne 9f
    inc r12
8:
    xor eax, eax
    ret
9:
    mov eax, 1
    ret

// Internal helper: parse unsigned decimal integer at r12.
// Returns rax = value (>= 0) or -1 on error.
.p2align 4
cfg_parse_uint:
    xor eax, eax
    xor ecx, ecx
1:
    cmp r12, r13
    jae 2f
    movzx edx, byte ptr [r12]
    sub edx, '0'
    cmp edx, 9
    ja 2f
    cmp rax, 100000000
    ja 9f
    imul rax, rax, 10
    add rax, rdx
    inc r12
    inc ecx
    jmp 1b
2:
    test ecx, ecx
    jz 9f
    ret
9:
    mov rax, -1
    ret

// Internal helper: parse quoted TOML string ("..." or '...') at r12 into rdi (max rsi chars).
// Returns eax = 0 on ok, 1 on error.
.p2align 4
cfg_parse_string:
    cmp r12, r13
    jae 9f
    mov dl, byte ptr [r12]
    cmp dl, 0x22
    je 1f
    cmp dl, 0x27                  // single quote
    jne 9f
1:
    inc r12
    xor ecx, ecx
2:
    cmp r12, r13
    jae 9f
    mov al, byte ptr [r12]
    inc r12
    cmp al, dl
    je 8f
    cmp dl, 0x22
    jne 4f
    cmp al, 0x5c
    jne 4f
    // Handle basic-string escape \" or \\
    cmp r12, r13
    jae 9f
    mov al, byte ptr [r12]
    inc r12
    cmp al, 0x22
    je 4f
    cmp al, 0x5c
    jne 9f
4:
    cmp al, 0x20
    jb 9f
    cmp al, 0x7e
    ja 9f
    cmp rcx, rsi
    jae 9f
    mov byte ptr [rdi + rcx], al
    inc rcx
    jmp 2b
8:
    mov byte ptr [rdi + rcx], 0
    xor eax, eax
    ret
9:
    mov eax, 1
    ret

// Internal helper: parse TOML string array [ "...", ... ]
//   rdi = dst_base
//   rsi = stride
//   edx = max_items
//   ecx = max_item_len
//   r8  = out_count_ptr (*mut u32)
// Returns eax = 0 on ok, 1 on error.
.p2align 4
cfg_parse_str_array:
    push rbp
    push rbx
    sub rsp, 40
    // [rsp+0]  = dst_base
    // [rsp+8]  = stride
    // [rsp+16] = max_items
    // [rsp+24] = max_item_len
    // [rsp+32] = out_count_ptr
    mov qword ptr [rsp + 0], rdi
    mov qword ptr [rsp + 8], rsi
    mov dword ptr [rsp + 16], edx
    mov qword ptr [rsp + 24], rcx
    mov qword ptr [rsp + 32], r8

    cmp r12, r13
    jae 9f
    cmp byte ptr [r12], '['
    jne 9f
    inc r12

    xor ebp, ebp                  // count = 0
1:
    call cfg_skip_ws_nl
    cmp r12, r13
    jae 9f
    cmp byte ptr [r12], ']'
    je 8f
    cmp ebp, dword ptr [rsp + 16]
    jae 9f

    // dst = dst_base + count * stride
    mov rax, rbp
    imul rax, qword ptr [rsp + 8]
    add rax, qword ptr [rsp + 0]
    mov rdi, rax
    mov rsi, qword ptr [rsp + 24]
    call cfg_parse_string
    test eax, eax
    jnz 9f
    inc ebp

    call cfg_skip_ws_nl
    cmp r12, r13
    jae 9f
    mov al, byte ptr [r12]
    cmp al, ','
    jne 2f
    inc r12
    jmp 1b
2:
    cmp al, ']'
    jne 9f
8:
    inc r12                       // consume ']'
    mov rax, qword ptr [rsp + 32]
    mov dword ptr [rax], ebp
    xor eax, eax
    add rsp, 40
    pop rbx
    pop rbp
    ret
9:
    mov eax, 1
    add rsp, 40
    pop rbx
    pop rbp
    ret

// Internal helper: validate FAT boot path (NUL-terminated in rdi).
// Rules: starts with '/', total len <= 240, each segment 1..=128 chars,
// does not end in '.', chars in [A-Za-z0-9_-.+]. Returns eax = 1 ok, 0 err.
.p2align 4
cfg_valid_path:
    cmp byte ptr [rdi], '/'
    jne 9f
    mov rcx, 1                    // total index
    xor edx, edx                  // current segment len
    xor r8d, r8d                  // last char of segment
1:
    movzx eax, byte ptr [rdi + rcx]
    test eax, eax
    jz 6f
    cmp rcx, 240
    jae 9f
    cmp eax, '/'
    jne 3f
    // End of segment
    test edx, edx
    jz 9f
    cmp edx, 128
    ja 9f
    cmp r8b, '.'
    je 9f
    xor edx, edx
    xor r8d, r8d
    inc rcx
    jmp 1b
3:
    // Allowed: 0-9, A-Z, a-z, '_', '-', '.', '+'
    cmp eax, '0'
    jb 4f
    cmp eax, '9'
    jbe 5f
    cmp eax, 'A'
    jb 4f
    cmp eax, 'Z'
    jbe 5f
    cmp eax, 'a'
    jb 4f
    cmp eax, 'z'
    jbe 5f
4:
    cmp eax, '_'
    je 5f
    cmp eax, '-'
    je 5f
    cmp eax, '.'
    je 5f
    cmp eax, '+'
    jne 9f
5:
    inc edx
    mov r8d, eax
    inc rcx
    jmp 1b
6:
    // Final segment check
    test edx, edx
    jz 9f
    cmp edx, 128
    ja 9f
    cmp r8b, '.'
    je 9f
    mov eax, 1
    ret
9:
    xor eax, eax
    ret

// Internal helper: ASCII case-insensitive equality for two NUL-terminated strings (rdi, rsi).
// Returns eax = 1 if equal, 0 otherwise.
.p2align 4
cfg_cstr_ieq:
    xor ecx, ecx
1:
    movzx eax, byte ptr [rdi + rcx]
    movzx edx, byte ptr [rsi + rcx]
    cmp eax, 'A'
    jb 2f
    cmp eax, 'Z'
    ja 2f
    or eax, 0x20
2:
    cmp edx, 'A'
    jb 3f
    cmp edx, 'Z'
    ja 3f
    or edx, 0x20
3:
    cmp eax, edx
    jne 5f
    test eax, eax
    jz 4f
    inc rcx
    jmp 1b
4:
    mov eax, 1
    ret
5:
    xor eax, eax
    ret

// Internal helper: compare console device names (prefix before ',' or NUL) of rdi and rsi.
// Returns eax = 1 if equal, 0 otherwise.
.p2align 4
cfg_console_dev_eq:
    xor ecx, ecx
1:
    movzx eax, byte ptr [rdi + rcx]
    movzx edx, byte ptr [rsi + rcx]
    cmp eax, ','
    jne 2f
    xor eax, eax
2:
    cmp edx, ','
    jne 3f
    xor edx, edx
3:
    cmp eax, edx
    jne 5f
    test eax, eax
    jz 4f
    inc rcx
    jmp 1b
4:
    mov eax, 1
    ret
5:
    xor eax, eax
    ret

// Internal helper: check NUL-terminated cmdline string in rdi.
// Splits on ASCII whitespace (' ', 0x09), extracts key before '=', trims surrounding '"',
// and checks for managed kernel arguments (root, rootfstype, rootflags, ro, rw, console, initrd).
// Returns:
//   eax = 0 : non-empty and no managed arguments
//   eax = 1 : empty or whitespace-only
//   eax = 2 : contains a managed kernel argument
.p2align 4
cfg_check_cmdline:
    push rbx
    push r12
    push r13
    push r14
    mov r12, rdi
    xor ebx, ebx                  // saw_token = 0
1:
    mov al, byte ptr [r12]
    test al, al
    jz 8f
    cmp al, ' '
    je 2f
    cmp al, 0x09
    jne 3f
2:
    inc r12
    jmp 1b
3:
    // Start of token
    mov ebx, 1
    mov r13, r12                  // token start
4:
    mov al, byte ptr [r12]
    test al, al
    jz 5f
    cmp al, ' '
    je 5f
    cmp al, 0x09
    je 5f
    inc r12
    jmp 4b
5:
    // Token is [r13, r12). Find first '=' within token -> r14 = key_end.
    mov r14, r13
6:
    cmp r14, r12
    jae 7f
    cmp byte ptr [r14], '='
    je 7f
    inc r14
    jmp 6b
7:
    // Key is [r13, r14). Trim leading and trailing '"' (0x22).
71:
    cmp r13, r14
    jae 72f
    cmp byte ptr [r13], 0x22
    jne 72f
    inc r13
    jmp 71b
72:
    cmp r13, r14
    jae 73f
    cmp byte ptr [r14 - 1], 0x22
    jne 73f
    dec r14
    jmp 72b
73:
    mov rdi, r13
    mov rsi, r14
    sub rsi, r13
    lea rdx, [rip + cfg_s_root]
    call cfg_streq
    test eax, eax
    jnz 9f
    lea rdx, [rip + cfg_s_rootfstype]
    call cfg_streq
    test eax, eax
    jnz 9f
    lea rdx, [rip + cfg_s_rootflags]
    call cfg_streq
    test eax, eax
    jnz 9f
    lea rdx, [rip + cfg_s_ro]
    call cfg_streq
    test eax, eax
    jnz 9f
    lea rdx, [rip + cfg_s_rw]
    call cfg_streq
    test eax, eax
    jnz 9f
    lea rdx, [rip + cfg_s_console]
    call cfg_streq
    test eax, eax
    jnz 9f
    lea rdx, [rip + cfg_s_initrd]
    call cfg_streq
    test eax, eax
    jnz 9f
    jmp 1b
8:
    mov eax, 1
    test ebx, ebx
    jz 81f
    xor eax, eax
81:
    pop r14
    pop r13
    pop r12
    pop rbx
    ret
9:
    mov eax, 2
    pop r14
    pop r13
    pop r12
    pop rbx
    ret

// Internal helper: validate entry.version (NUL-terminated in rdi).
// Rules: 1..=128 chars, all in [A-Za-z0-9_.+-]. Returns eax = 1 ok, 0 err.
.p2align 4
cfg_valid_version:
    xor ecx, ecx
1:
    movzx eax, byte ptr [rdi + rcx]
    test eax, eax
    jz 6f
    cmp rcx, 128
    jae 9f
    cmp eax, '0'
    jb 2f
    cmp eax, '9'
    jbe 5f
    cmp eax, 'A'
    jb 2f
    cmp eax, 'Z'
    jbe 5f
    cmp eax, 'a'
    jb 2f
    cmp eax, 'z'
    jbe 5f
2:
    cmp eax, '_'
    je 5f
    cmp eax, '.'
    je 5f
    cmp eax, '+'
    je 5f
    cmp eax, '-'
    jne 9f
5:
    inc rcx
    jmp 1b
6:
    test rcx, rcx
    jz 9f
    mov eax, 1
    ret
9:
    xor eax, eax
    ret

// Internal helper: validate rootflags (NUL-terminated in rdi).
// Rules: len <= 256, all chars in [A-Za-z0-9,=_:@./+-]. Returns eax = 1 ok, 0 err.
.p2align 4
cfg_valid_rootflags:
    xor ecx, ecx
1:
    movzx eax, byte ptr [rdi + rcx]
    test eax, eax
    jz 6f
    cmp rcx, 256
    jae 9f
    cmp eax, '0'
    jb 2f
    cmp eax, '9'
    jbe 5f
    cmp eax, 'A'
    jb 2f
    cmp eax, 'Z'
    jbe 5f
    cmp eax, 'a'
    jb 2f
    cmp eax, 'z'
    jbe 5f
2:
    cmp eax, ','
    je 5f
    cmp eax, '='
    je 5f
    cmp eax, '_'
    je 5f
    cmp eax, ':'
    je 5f
    cmp eax, '@'
    je 5f
    cmp eax, '.'
    je 5f
    cmp eax, '/'
    je 5f
    cmp eax, '+'
    je 5f
    cmp eax, '-'
    jne 9f
5:
    inc rcx
    jmp 1b
6:
    mov eax, 1
    ret
9:
    xor eax, eax
    ret

// Internal helper: validate console entry (NUL-terminated in rdi).
// Rules: device (before first ',') non-empty, len <= 64, chars in [A-Za-z0-9,].
// Returns eax = 1 ok, 0 err.
.p2align 4
cfg_valid_console:
    movzx eax, byte ptr [rdi]
    test eax, eax
    jz 9f
    cmp eax, ','
    je 9f
    xor ecx, ecx
1:
    movzx eax, byte ptr [rdi + rcx]
    test eax, eax
    jz 6f
    cmp rcx, 64
    jae 9f
    cmp eax, ','
    je 5f
    cmp eax, '0'
    jb 9f
    cmp eax, '9'
    jbe 5f
    cmp eax, 'A'
    jb 9f
    cmp eax, 'Z'
    jbe 5f
    cmp eax, 'a'
    jb 9f
    cmp eax, 'z'
    ja 9f
5:
    inc rcx
    jmp 1b
6:
    mov eax, 1
    ret
9:
    xor eax, eax
    ret

// u32 rushb_parse_config(const u8 *text, usize len, RawBootConfig *out)
//   rdi = text, rsi = len, rdx = out
// Returns 0 on success, non-zero error code on failure.
.p2align 4
.globl rushb_parse_config
rushb_parse_config:
    push rbp
    push rbx
    push r12
    push r13
    push r14
    push r15
    sub rsp, 152
    // Stack alignment: 6 pushes (48) + 8 ret + 152 = 208 (16-byte aligned!)
    // Local stack slots:
    //   [rsp + 0]       : scratch ptr (8B)
    //   [rsp + 8]       : scratch len (8B)
    //   [rsp + 16]      : seen_sections bitmask (bit0=boot, bit1=linux)
    //   [rsp + 20]      : seen_top_keys bitmask (0=schema, 1=default, 2=timeout, 3=serial, 4=baudrate)
    //   [rsp + 24]      : seen_boot_keys bitmask (1=default, 2=timeout, 3=serial, 4=baudrate)
    //   [rsp + 28]      : seen_linux_keys bitmask (0=root, 1=rootfstype, 2=rootflags, 3=mode, 4=consoles, 5=cmdline, 6=override)
    //   [rsp + 32]      : seen_entry_keys bitmask (0=version, 1=kernel, 2=initrds, 3=cmdline)
    //   [rsp + 48..136] : scratch string buffer (88B)

    cmp rsi, 32768
    ja 91f

    mov r12, rdi                  // r12 = cursor
    lea r13, [rdi + rsi]          // r13 = end
    mov r14, rdx                  // r14 = out
    xor r15d, r15d                // r15 = cur_entry (NULL)
    xor ebx, ebx                  // ebx = section (0=TOP, 1=BOOT, 2=LINUX, 3=ENTRY)

    mov dword ptr [rsp + 16], 0
    mov dword ptr [rsp + 20], 0
    mov dword ptr [rsp + 24], 0
    mov dword ptr [rsp + 28], 0
    mov dword ptr [rsp + 32], 0

    // Zero out entire RawBootConfig (0x12000 bytes = 0x2400 qwords)
    mov rdi, r14
    xor eax, eax
    mov ecx, 0x2400
    cld
    rep stosq

    // Set defaults
    lea rdi, [r14 + 0x0000]
    lea rsi, [rip + cfg_s_current]
    call cfg_strcpy
    mov dword ptr [r14 + 0x0054], 3      // timeout = 3
    mov dword ptr [r14 + 0x0058], 1      // serial = true
    mov dword ptr [r14 + 0x005C], 115200 // baudrate = 115200
    mov dword ptr [r14 + 0x0068], -1     // previous_index = -1
    lea rdi, [r14 + 0x00E0]
    lea rsi, [rip + cfg_s_rw]
    call cfg_strcpy

// Main line loop
10:
    call cfg_skip_ws_nl
    cmp r12, r13
    jae 70f

    cmp byte ptr [r12], '['
    jne 30f

    // --- Section header: [boot], [linux], or [entries.<name>] ---
    inc r12
    mov rdi, r12                  // section start
11:
    cmp r12, r13
    jae 92f
    mov al, byte ptr [r12]
    cmp al, ']'
    je 12f
    cmp al, 0x0a
    je 92f
    cmp al, 0x0d
    je 92f
    inc r12
    jmp 11b
12:
    mov rsi, r12
    sub rsi, rdi                  // rsi = section len
    inc r12                       // consume ']'
    // Trim leading horizontal whitespace from section header
121:
    test rsi, rsi
    jz 92f
    mov al, byte ptr [rdi]
    cmp al, ' '
    je 122f
    cmp al, 0x09
    jne 123f
122:
    inc rdi
    dec rsi
    jmp 121b
    // Trim trailing horizontal whitespace from section header
123:
    test rsi, rsi
    jz 92f
    mov al, byte ptr [rdi + rsi - 1]
    cmp al, ' '
    je 124f
    cmp al, 0x09
    jne 125f
124:
    dec rsi
    jmp 123b
125:
    mov qword ptr [rsp + 0], rdi
    mov qword ptr [rsp + 8], rsi
    call cfg_skip_eol
    test eax, eax
    jnz 92f
    mov rdi, qword ptr [rsp + 0]
    mov rsi, qword ptr [rsp + 8]

    // Check [boot]
    lea rdx, [rip + cfg_s_boot]
    call cfg_streq
    test eax, eax
    jz 13f
    test dword ptr [rsp + 16], 1
    jnz 92f                       // duplicate [boot]
    or dword ptr [rsp + 16], 1
    mov ebx, 1
    xor r15d, r15d
    jmp 10b

13:
    // Check [linux]
    lea rdx, [rip + cfg_s_linux]
    call cfg_streq
    test eax, eax
    jz 14f
    test dword ptr [rsp + 16], 2
    jnz 92f                       // duplicate [linux]
    or dword ptr [rsp + 16], 2
    mov ebx, 2
    xor r15d, r15d
    jmp 10b

14:
    // Check [entries.<name>] (prefix "entries." is 8 bytes)
    cmp rsi, 9
    jb 92f
    mov qword ptr [rsp + 0], rdi
    mov qword ptr [rsp + 8], rsi
    mov rsi, 8
    lea rdx, [rip + cfg_s_entries_dot]
    call cfg_streq
    test eax, eax
    jz 92f

    mov rdi, qword ptr [rsp + 0]
    mov rsi, qword ptr [rsp + 8]
    add rdi, 8
    sub rsi, 8                    // (rdi, rsi) = entry name
    cmp rsi, 80
    ja 92f

    // Validate entry name chars: [A-Za-z0-9_-]
    xor ecx, ecx
15:
    cmp rcx, rsi
    jae 16f
    movzx eax, byte ptr [rdi + rcx]
    cmp eax, '0'
    jb 151f
    cmp eax, '9'
    jbe 152f
    cmp eax, 'A'
    jb 151f
    cmp eax, 'Z'
    jbe 152f
    cmp eax, 'a'
    jb 151f
    cmp eax, 'z'
    jbe 152f
151:
    cmp eax, '_'
    je 152f
    cmp eax, '-'
    jne 92f
152:
    inc rcx
    jmp 15b

16:
    // Check entry_count < 16 and no duplicate name
    mov ecx, dword ptr [r14 + 0x0060]
    cmp ecx, 16
    jae 92f
    mov qword ptr [rsp + 0], rdi
    mov qword ptr [rsp + 8], rsi
    xor ebp, ebp
17:
    cmp ebp, ecx
    jae 18f
    mov rax, rbp
    shl rax, 12
    lea rdx, [r14 + 0x2000 + rax]
    mov rdi, qword ptr [rsp + 0]
    mov rsi, qword ptr [rsp + 8]
    call cfg_streq
    test eax, eax
    jnz 92f                       // duplicate entry name
    inc ebp
    jmp 17b

18:
    // Allocate entries[entry_count]
    mov eax, dword ptr [r14 + 0x0060]
    mov ebp, eax
    inc dword ptr [r14 + 0x0060]
    shl rax, 12
    lea r15, [r14 + 0x2000 + rax]
    mov rdi, qword ptr [rsp + 0]
    mov rsi, qword ptr [rsp + 8]
    xor ecx, ecx
19:
    cmp rcx, rsi
    jae 191f
    mov al, byte ptr [rdi + rcx]
    mov byte ptr [r15 + rcx], al
    inc rcx
    jmp 19b
191:
    mov byte ptr [r15 + rcx], 0
    // Record previous_index if name == "previous"
    lea rdx, [rip + cfg_s_previous]
    call cfg_streq
    test eax, eax
    jz 192f
    mov dword ptr [r14 + 0x0068], ebp
192:
    mov dword ptr [rsp + 32], 0   // reset seen_entry_keys
    mov ebx, 3
    jmp 10b

    // --- Key = Value ---
30:
    mov rdi, r12                  // key start
31:
    cmp r12, r13
    jae 92f
    movzx eax, byte ptr [r12]
    cmp eax, '0'
    jb 311f
    cmp eax, '9'
    jbe 312f
    cmp eax, 'A'
    jb 311f
    cmp eax, 'Z'
    jbe 312f
    cmp eax, 'a'
    jb 311f
    cmp eax, 'z'
    jbe 312f
311:
    cmp eax, '_'
    je 312f
    cmp eax, '-'
    jne 32f
312:
    inc r12
    jmp 31b
32:
    mov rsi, r12
    sub rsi, rdi                  // key len
    test rsi, rsi
    jz 92f
    mov qword ptr [rsp + 0], rdi
    mov qword ptr [rsp + 8], rsi
    call cfg_skip_hws
    cmp r12, r13
    jae 92f
    cmp byte ptr [r12], '='
    jne 92f
    inc r12
    call cfg_skip_hws

    mov rdi, qword ptr [rsp + 0]
    mov rsi, qword ptr [rsp + 8]

    cmp ebx, 1
    je 37f                        // [boot]
    cmp ebx, 2
    je 40f                        // [linux]
    cmp ebx, 3
    je 50f                        // [entries.<name>]

    // --- TOP (0) keys ---
    lea rdx, [rip + cfg_s_schema_version]
    call cfg_streq
    test eax, eax
    jz 33f
    test dword ptr [rsp + 20], 1
    jnz 92f
    or dword ptr [rsp + 20], 1
    call cfg_parse_uint
    test rax, rax
    js 92f
    cmp rax, 1
    jne 93f
    jmp 60f

33:
    lea rdx, [rip + cfg_s_default]
    call cfg_streq
    test eax, eax
    jz 34f
    test dword ptr [rsp + 20], 2
    jnz 92f
    or dword ptr [rsp + 20], 2
    lea rdi, [r14 + 0x0000]
    mov rsi, 80
    call cfg_parse_string
    test eax, eax
    jnz 92f
    jmp 60f

34:
    lea rdx, [rip + cfg_s_timeout]
    call cfg_streq
    test eax, eax
    jz 35f
    test dword ptr [rsp + 20], 4
    jnz 92f
    or dword ptr [rsp + 20], 4
    call cfg_parse_uint
    test rax, rax
    js 92f
    cmp rax, 60
    ja 94f
    mov dword ptr [r14 + 0x0054], eax
    jmp 60f

35:
    lea rdx, [rip + cfg_s_serial]
    call cfg_streq
    test eax, eax
    jz 36f
    test dword ptr [rsp + 20], 8
    jnz 92f
    or dword ptr [rsp + 20], 8
    // Parse "true" or "false"
    mov rax, r13
    sub rax, r12
    cmp rax, 4
    jb 92f
    cmp dword ptr [r12], 0x65757274 // "true"
    jne 351f
    add r12, 4
    mov dword ptr [r14 + 0x0058], 1
    jmp 60f
351:
    cmp rax, 5
    jb 92f
    cmp dword ptr [r12], 0x736c6166 // "fals"
    jne 92f
    cmp byte ptr [r12 + 4], 'e'
    jne 92f
    add r12, 5
    mov dword ptr [r14 + 0x0058], 0
    jmp 60f

36:
    lea rdx, [rip + cfg_s_baudrate]
    call cfg_streq
    test eax, eax
    jz 92f
    test dword ptr [rsp + 20], 16
    jnz 92f
    or dword ptr [rsp + 20], 16
    call cfg_parse_uint
    test rax, rax
    js 92f
    cmp rax, 9600
    je 362f
    cmp rax, 19200
    je 362f
    cmp rax, 38400
    je 362f
    cmp rax, 57600
    je 362f
    cmp rax, 115200
    jne 94f
362:
    mov dword ptr [r14 + 0x005C], eax
    jmp 60f

    // --- [boot] (1) keys (top-level takes precedence if also specified) ---
37:
    lea rdx, [rip + cfg_s_default]
    call cfg_streq
    test eax, eax
    jz 38f
    test dword ptr [rsp + 24], 2
    jnz 92f
    or dword ptr [rsp + 24], 2
    lea rdi, [r14 + 0x0000]
    test dword ptr [rsp + 20], 2
    jz 371f
    lea rdi, [rsp + 48]           // discard into scratch if top-level already set
371:
    mov rsi, 80
    call cfg_parse_string
    test eax, eax
    jnz 92f
    jmp 60f

38:
    lea rdx, [rip + cfg_s_timeout]
    call cfg_streq
    test eax, eax
    jnz 381f
    lea rdx, [rip + cfg_s_timeout_seconds]
    call cfg_streq
    test eax, eax
    jz 39f
381:
    test dword ptr [rsp + 24], 4
    jnz 92f
    or dword ptr [rsp + 24], 4
    call cfg_parse_uint
    test rax, rax
    js 92f
    test dword ptr [rsp + 20], 4
    jnz 60f                       // top-level takes precedence
    cmp rax, 60
    ja 94f
    mov dword ptr [r14 + 0x0054], eax
    jmp 60f

39:
    lea rdx, [rip + cfg_s_serial]
    call cfg_streq
    test eax, eax
    jz 395f
    test dword ptr [rsp + 24], 8
    jnz 92f
    or dword ptr [rsp + 24], 8
    mov rax, r13
    sub rax, r12
    cmp rax, 4
    jb 92f
    cmp dword ptr [r12], 0x65757274 // "true"
    jne 391f
    add r12, 4
    test dword ptr [rsp + 20], 8
    jnz 60f
    mov dword ptr [r14 + 0x0058], 1
    jmp 60f
391:
    cmp rax, 5
    jb 92f
    cmp dword ptr [r12], 0x736c6166 // "fals"
    jne 92f
    cmp byte ptr [r12 + 4], 'e'
    jne 92f
    add r12, 5
    test dword ptr [rsp + 20], 8
    jnz 60f
    mov dword ptr [r14 + 0x0058], 0
    jmp 60f

395:
    lea rdx, [rip + cfg_s_baudrate]
    call cfg_streq
    test eax, eax
    jnz 396f
    lea rdx, [rip + cfg_s_serial_baudrate]
    call cfg_streq
    test eax, eax
    jz 92f
396:
    test dword ptr [rsp + 24], 16
    jnz 92f
    or dword ptr [rsp + 24], 16
    call cfg_parse_uint
    test rax, rax
    js 92f
    test dword ptr [rsp + 20], 16
    jnz 60f                       // top-level takes precedence
    cmp rax, 9600
    je 397f
    cmp rax, 19200
    je 397f
    cmp rax, 38400
    je 397f
    cmp rax, 57600
    je 397f
    cmp rax, 115200
    jne 94f
397:
    mov dword ptr [r14 + 0x005C], eax
    jmp 60f

    // --- [linux] keys ---
40:
    lea rdx, [rip + cfg_s_root]
    call cfg_streq
    test eax, eax
    jz 41f
    test dword ptr [rsp + 28], 1
    jnz 92f
    or dword ptr [rsp + 28], 1
    lea rdi, [r14 + 0x0080]
    mov rsi, 79
    call cfg_parse_string
    test eax, eax
    jnz 92f
    jmp 60f

41:
    lea rdx, [rip + cfg_s_rootfstype]
    call cfg_streq
    test eax, eax
    jz 42f
    test dword ptr [rsp + 28], 2
    jnz 92f
    or dword ptr [rsp + 28], 2
    lea rdi, [r14 + 0x00D0]
    mov rsi, 15
    call cfg_parse_string
    test eax, eax
    jnz 92f
    jmp 60f

42:
    lea rdx, [rip + cfg_s_rootflags]
    call cfg_streq
    test eax, eax
    jz 43f
    test dword ptr [rsp + 28], 4
    jnz 92f
    or dword ptr [rsp + 28], 4
    lea rdi, [r14 + 0x00E8]
    mov rsi, 256
    call cfg_parse_string
    test eax, eax
    jnz 92f
    mov dword ptr [r14 + 0x0074], 1
    jmp 60f

43:
    lea rdx, [rip + cfg_s_mode]
    call cfg_streq
    test eax, eax
    jz 44f
    test dword ptr [rsp + 28], 8
    jnz 92f
    or dword ptr [rsp + 28], 8
    lea rdi, [r14 + 0x00E0]
    mov rsi, 7
    call cfg_parse_string
    test eax, eax
    jnz 92f
    jmp 60f

44:
    lea rdx, [rip + cfg_s_consoles]
    call cfg_streq
    test eax, eax
    jz 45f
    test dword ptr [rsp + 28], 16
    jnz 92f
    or dword ptr [rsp + 28], 16
    lea rdi, [r14 + 0x01F0]
    mov rsi, 68
    mov edx, 4
    mov ecx, 64
    lea r8, [r14 + 0x0070]
    call cfg_parse_str_array
    test eax, eax
    jnz 92f
    mov dword ptr [r14 + 0x006C], 1
    jmp 60f

45:
    lea rdx, [rip + cfg_s_cmdline]
    call cfg_streq
    test eax, eax
    jnz 451f
    lea rdx, [rip + cfg_s_extra_cmdline]
    call cfg_streq
    test eax, eax
    jz 46f
451:
    test dword ptr [rsp + 28], 32
    jnz 92f
    or dword ptr [rsp + 28], 32
    lea rdi, [r14 + 0x0300]
    mov rsi, 2047
    call cfg_parse_string
    test eax, eax
    jnz 92f
    jmp 60f

46:
    lea rdx, [rip + cfg_s_cmdline_override]
    call cfg_streq
    test eax, eax
    jz 92f
    test dword ptr [rsp + 28], 64
    jnz 92f
    or dword ptr [rsp + 28], 64
    lea rdi, [r14 + 0x0B00]
    mov rsi, 2047
    call cfg_parse_string
    test eax, eax
    jnz 92f
    mov dword ptr [r14 + 0x0078], 1
    jmp 60f

    // --- [entries.<name>] keys ---
50:
    test r15, r15
    jz 92f
    lea rdx, [rip + cfg_s_version]
    call cfg_streq
    test eax, eax
    jz 51f
    test dword ptr [rsp + 32], 1
    jnz 92f
    or dword ptr [rsp + 32], 1
    lea rdi, [r15 + 0x054]
    mov rsi, 128
    call cfg_parse_string
    test eax, eax
    jnz 92f
    lea rdi, [r15 + 0x054]
    call cfg_valid_version
    test eax, eax
    jz 96f
    jmp 60f

51:
    lea rdx, [rip + cfg_s_kernel]
    call cfg_streq
    test eax, eax
    jz 52f
    test dword ptr [rsp + 32], 2
    jnz 92f
    or dword ptr [rsp + 32], 2
    lea rdi, [r15 + 0x0D8]
    mov rsi, 240
    call cfg_parse_string
    test eax, eax
    jnz 92f
    jmp 60f

52:
    lea rdx, [rip + cfg_s_initrds]
    call cfg_streq
    test eax, eax
    jz 53f
    test dword ptr [rsp + 32], 4
    jnz 92f
    or dword ptr [rsp + 32], 4
    lea rdi, [r15 + 0x1D0]
    mov rsi, 244
    mov edx, 3
    mov ecx, 240
    lea r8, [r15 + 0x1CC]
    call cfg_parse_str_array
    test eax, eax
    jnz 92f
    jmp 60f

53:
    lea rdx, [rip + cfg_s_cmdline]
    call cfg_streq
    test eax, eax
    jnz 531f
    lea rdx, [rip + cfg_s_extra_cmdline]
    call cfg_streq
    test eax, eax
    jz 92f
531:
    test dword ptr [rsp + 32], 8
    jnz 92f
    or dword ptr [rsp + 32], 8
    lea rdi, [r15 + 0x4AC]
    mov rsi, 2047
    call cfg_parse_string
    test eax, eax
    jnz 92f
    lea rdi, [r15 + 0x4AC]
    call cfg_check_cmdline
    test eax, eax
    jnz 95f                       // reject blank or managed args in entry cmdline

60:
    call cfg_skip_eol
    test eax, eax
    jnz 92f
    jmp 10b

// --- Post-parse defaults and validation ---
70:
    // Default consoles if omitted
    cmp dword ptr [r14 + 0x006C], 0
    jne 71f
    lea rdi, [r14 + 0x01F0]
    lea rsi, [rip + cfg_s_ttyS0]
    call cfg_strcpy
    lea rdi, [r14 + 0x0234]       // 0x01F0 + 68
    lea rsi, [rip + cfg_s_tty0]
    call cfg_strcpy
    mov dword ptr [r14 + 0x0070], 2

71:
    // Validate rootfstype: "ext4" | "xfs" | "btrfs"
    lea rdi, [r14 + 0x00D0]
    lea rsi, [rip + cfg_s_ext4]
    call cfg_cstreq
    test eax, eax
    jnz 72f
    lea rsi, [rip + cfg_s_xfs]
    call cfg_cstreq
    test eax, eax
    jnz 72f
    lea rsi, [rip + cfg_s_btrfs]
    call cfg_cstreq
    test eax, eax
    jz 95f
    // Default btrfs rootflags = "subvol=@" if unspecified
    cmp dword ptr [r14 + 0x0074], 0
    jne 72f
    lea rdi, [r14 + 0x00E8]
    lea rsi, [rip + cfg_s_subvol]
    call cfg_strcpy

72:
    // Validate rootflags charset
    lea rdi, [r14 + 0x00E8]
    call cfg_valid_rootflags
    test eax, eax
    jz 95f

    // Validate mode: "rw" | "ro"
    lea rdi, [r14 + 0x00E0]
    lea rsi, [rip + cfg_s_rw]
    call cfg_cstreq
    test eax, eax
    jnz 725f
    lea rsi, [rip + cfg_s_ro]
    call cfg_cstreq
    test eax, eax
    jz 95f

725:
    // Validate consoles: charset, non-empty device, no duplicate device names
    xor ebp, ebp
726:
    cmp ebp, dword ptr [r14 + 0x0070]
    jae 728f
    imul rax, rbp, 68
    lea rbx, [r14 + 0x01F0 + rax]
    mov rdi, rbx
    call cfg_valid_console
    test eax, eax
    jz 95f
    xor r12d, r12d
727:
    cmp r12d, ebp
    jae 7271f
    imul rax, r12, 68
    lea rdi, [r14 + 0x01F0 + rax]
    mov rsi, rbx
    call cfg_console_dev_eq
    test eax, eax
    jnz 95f                       // repeated console device
    inc r12d
    jmp 727b
7271:
    inc ebp
    jmp 726b

728:
    // Validate cmdline_override (if present: non-blank) or [linux] cmdline (no managed args)
    cmp dword ptr [r14 + 0x0078], 0
    je 729f
    lea rdi, [r14 + 0x0B00]
    call cfg_check_cmdline
    cmp eax, 1
    je 95f                        // blank cmdline_override rejected
    jmp 73f
729:
    lea rdi, [r14 + 0x0300]
    call cfg_check_cmdline
    cmp eax, 2
    je 95f                        // managed arg in [linux] cmdline rejected

73:
    // Validate root starts with "UUID=" and has hex/- chars
    lea rdi, [r14 + 0x0080]
    cmp dword ptr [rdi], 0x44495555 // "UUID"
    jne 95f
    cmp byte ptr [rdi + 4], '='
    jne 95f
    add rdi, 5
    xor ecx, ecx
    xor edx, edx                  // hex_seen
731:
    movzx eax, byte ptr [rdi + rcx]
    test eax, eax
    jz 734f
    cmp rcx, 64
    jae 95f
    cmp eax, '-'
    je 733f
    cmp eax, '0'
    jb 95f
    cmp eax, '9'
    jbe 732f
    cmp eax, 'A'
    jb 95f
    cmp eax, 'F'
    jbe 732f
    cmp eax, 'a'
    jb 95f
    cmp eax, 'f'
    ja 95f
732:
    mov edx, 1
733:
    inc rcx
    jmp 731b
734:
    test edx, edx
    jz 95f

    // Validate entries: count 1..=16, must have "current" and default_name, valid unique paths
    mov ecx, dword ptr [r14 + 0x0060]
    test ecx, ecx
    jz 96f
    xor ebp, ebp                  // index
    xor r12d, r12d                // found_current
    mov r13d, -1                  // found_default
74:
    cmp ebp, dword ptr [r14 + 0x0060]
    jae 76f
    mov rax, rbp
    shl rax, 12
    lea rbx, [r14 + 0x2000 + rax] // rbx = &entries[ebp]

    // Check name == "current"
    mov rdi, rbx
    lea rsi, [rip + cfg_s_current]
    call cfg_cstreq
    test eax, eax
    jz 741f
    mov r12d, 1
741:
    // Check name == default_name
    mov rdi, rbx
    lea rsi, [r14 + 0x0000]
    call cfg_cstreq
    test eax, eax
    jz 742f
    mov r13d, ebp
742:
    // Validate kernel path
    lea rdi, [rbx + 0x0D8]
    call cfg_valid_path
    test eax, eax
    jz 96f
    // Validate initrd_count in 1..=3, each initrd path valid, distinct from kernel & prior initrds
    mov ecx, dword ptr [rbx + 0x1CC]
    test ecx, ecx
    jz 96f
    cmp ecx, 3
    ja 96f
    xor r15d, r15d
75:
    cmp r15d, dword ptr [rbx + 0x1CC]
    jae 751f
    imul rax, r15, 244
    lea rdi, [rbx + 0x1D0 + rax]
    mov qword ptr [rsp + 0], rdi
    call cfg_valid_path
    test eax, eax
    jz 96f
    // Reject initrd == kernel (ASCII case-insensitive)
    mov rdi, qword ptr [rsp + 0]
    lea rsi, [rbx + 0x0D8]
    call cfg_cstr_ieq
    test eax, eax
    jnz 96f
    // Reject duplicate initrds[0..r15d] (ASCII case-insensitive)
    xor edx, edx
750:
    cmp edx, r15d
    jae 7501f
    imul rax, rdx, 244
    lea rsi, [rbx + 0x1D0 + rax]
    mov rdi, qword ptr [rsp + 0]
    mov dword ptr [rsp + 8], edx
    call cfg_cstr_ieq
    mov edx, dword ptr [rsp + 8]
    test eax, eax
    jnz 96f
    inc edx
    jmp 750b
7501:
    inc r15d
    jmp 75b
751:
    // Dry-run assembled cmdline length check (<= 2047 bytes) for this entry
    mov rdi, r14
    mov esi, ebp
    xor edx, edx                  // NULL out_buf = length check only
    mov ecx, 2048
    call rushb_build_cmdline
    test rax, rax
    js 95f

    inc ebp
    jmp 74b

76:
    test r12d, r12d
    jz 96f
    cmp r13d, 0
    jl 97f
    mov dword ptr [r14 + 0x0064], r13d

    // Success!
    xor eax, eax
    jmp 99f

91: mov eax, 1                    // oversize (> 32 KiB)
    jmp 99f
92: mov eax, 2                    // syntax / unknown or duplicate field
    jmp 99f
93: mov eax, 3                    // unsupported schema_version
    jmp 99f
94: mov eax, 4                    // invalid timeout / baudrate
    jmp 99f
95: mov eax, 5                    // invalid root / rootfstype / rootflags / mode / consoles / cmdline
    jmp 99f
96: mov eax, 6                    // invalid entries / version / paths
    jmp 99f
97: mov eax, 7                    // default entry absent

99:
    add rsp, 152
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    pop rbp
    ret

// Internal helper: append NUL-terminated ASCII string rdi to buffer (r12 = dst or NULL, r13 = cur_len, r14 = max_len).
// Returns eax = 0 ok, 1 overflow.
.p2align 4
cmd_append:
    xor ecx, ecx
1:
    mov al, byte ptr [rdi + rcx]
    test al, al
    jz 8f
    cmp r13, r14
    jae 9f
    test r12, r12
    jz 2f
    mov byte ptr [r12 + r13], al
2:
    inc r13
    inc rcx
    jmp 1b
8:
    xor eax, eax
    ret
9:
    mov eax, 1
    ret

// Internal helper: append trimmed non-empty NUL-terminated string rdi with a leading space.
// r12 may be NULL for length-only dry run. Returns eax = 0 ok, 1 overflow.
.p2align 4
cmd_append_trimmed:
    // Trim leading spaces/tabs
1:
    mov al, byte ptr [rdi]
    cmp al, ' '
    je 2f
    cmp al, 0x09
    jne 3f
2:
    inc rdi
    jmp 1b
3:
    test al, al
    jz 8f                         // empty after trim -> no-op
    // Find length and trim trailing spaces/tabs
    xor ecx, ecx
4:
    cmp byte ptr [rdi + rcx], 0
    je 5f
    inc rcx
    jmp 4b
5:
    test rcx, rcx
    jz 8f
    mov al, byte ptr [rdi + rcx - 1]
    cmp al, ' '
    je 51f
    cmp al, 0x09
    jne 6f
51:
    dec rcx
    jmp 5b
6:
    // Append ' ' + rcx bytes
    lea rax, [r13 + rcx + 1]
    cmp rax, r14
    ja 9f
    test r12, r12
    jz 71f
    mov byte ptr [r12 + r13], ' '
    inc r13
    xor edx, edx
7:
    cmp rdx, rcx
    jae 8f
    mov al, byte ptr [rdi + rdx]
    mov byte ptr [r12 + r13], al
    inc r13
    inc rdx
    jmp 7b
71:
    mov r13, rax
8:
    xor eax, eax
    ret
9:
    mov eax, 1
    ret

// i64 rushb_build_cmdline(const RawBootConfig *cfg, u32 entry_idx, u8 *out_buf, usize out_cap)
//   rdi = cfg, esi = entry_idx, rdx = out_buf (may be NULL for length check), rcx = out_cap
// Returns length (>= 0, <= 2047) on success, -1 on error/overflow.
.p2align 4
.globl rushb_build_cmdline
rushb_build_cmdline:
    push rbx
    push r12
    push r13
    push r14
    push r15

    cmp esi, dword ptr [rdi + 0x0060]
    jae 90f
    cmp rcx, 2
    jb 90f

    mov rbx, rdi                  // rbx = cfg
    mov eax, esi
    shl rax, 12
    lea r15, [rbx + 0x2000 + rax] // r15 = &entries[entry_idx]
    mov r12, rdx                  // r12 = out_buf (or NULL)
    xor r13d, r13d                // r13 = cur_len = 0

    // max_len = min(2047, out_cap - 1)
    lea r14, [rcx - 1]
    cmp r14, 2047
    jbe 1f
    mov r14, 2047
1:
    // Check cmdline_override
    cmp dword ptr [rbx + 0x0078], 0
    je 10f
    lea rdi, [rbx + 0x0B00]
    call cmd_append
    test eax, eax
    jnz 90f
    test r13, r13
    jz 90f
    jmp 30f

10:
    // Build managed Linux command line:
    // root=<root> rootfstype=<fstype>[ rootflags=<flags>] <mode>[ console=<c>...] [cmdline]
    lea rdi, [rip + cfg_s_p_root]
    call cmd_append
    test eax, eax
    jnz 90f
    lea rdi, [rbx + 0x0080]
    call cmd_append
    test eax, eax
    jnz 90f

    lea rdi, [rip + cfg_s_p_fstype]
    call cmd_append
    test eax, eax
    jnz 90f
    lea rdi, [rbx + 0x00D0]
    call cmd_append
    test eax, eax
    jnz 90f

    cmp byte ptr [rbx + 0x00E8], 0
    je 11f
    lea rdi, [rip + cfg_s_p_flags]
    call cmd_append
    test eax, eax
    jnz 90f
    lea rdi, [rbx + 0x00E8]
    call cmd_append
    test eax, eax
    jnz 90f

11:
    lea rdi, [rip + cfg_s_space]
    call cmd_append
    test eax, eax
    jnz 90f
    lea rdi, [rbx + 0x00E0]
    call cmd_append
    test eax, eax
    jnz 90f

    // Append consoles
    xor esi, esi
12:
    cmp esi, dword ptr [rbx + 0x0070]
    jae 13f
    lea rdi, [rip + cfg_s_p_console]
    call cmd_append
    test eax, eax
    jnz 90f
    imul rax, rsi, 68
    lea rdi, [rbx + 0x01F0 + rax]
    call cmd_append
    test eax, eax
    jnz 90f
    inc esi
    jmp 12b

13:
    // Append [linux] cmdline
    lea rdi, [rbx + 0x0300]
    call cmd_append_trimmed
    test eax, eax
    jnz 90f

30:
    // Append per-entry cmdline
    lea rdi, [r15 + 0x4AC]
    call cmd_append_trimmed
    test eax, eax
    jnz 90f

    test r12, r12
    jz 31f
    mov byte ptr [r12 + r13], 0
31:
    mov rax, r13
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

// Constant ASCII strings (kept in .text for ELF+COFF portability)
cfg_s_boot:            .asciz "boot"
cfg_s_linux:           .asciz "linux"
cfg_s_entries_dot:     .asciz "entries."
cfg_s_current:         .asciz "current"
cfg_s_previous:        .asciz "previous"
cfg_s_schema_version:  .asciz "schema_version"
cfg_s_default:         .asciz "default"
cfg_s_timeout:         .asciz "timeout"
cfg_s_timeout_seconds: .asciz "timeout_seconds"
cfg_s_serial:          .asciz "serial"
cfg_s_baudrate:        .asciz "baudrate"
cfg_s_serial_baudrate: .asciz "serial_baudrate"
cfg_s_root:            .asciz "root"
cfg_s_rootfstype:      .asciz "rootfstype"
cfg_s_rootflags:       .asciz "rootflags"
cfg_s_mode:            .asciz "mode"
cfg_s_consoles:        .asciz "consoles"
cfg_s_console:         .asciz "console"
cfg_s_initrd:          .asciz "initrd"
cfg_s_cmdline:         .asciz "cmdline"
cfg_s_extra_cmdline:   .asciz "extra_cmdline"
cfg_s_cmdline_override:.asciz "cmdline_override"
cfg_s_version:         .asciz "version"
cfg_s_kernel:          .asciz "kernel"
cfg_s_initrds:         .asciz "initrds"
cfg_s_ext4:            .asciz "ext4"
cfg_s_xfs:             .asciz "xfs"
cfg_s_btrfs:           .asciz "btrfs"
cfg_s_subvol:          .asciz "subvol=@"
cfg_s_rw:              .asciz "rw"
cfg_s_ro:              .asciz "ro"
cfg_s_ttyS0:           .asciz "ttyS0,115200n8"
cfg_s_tty0:            .asciz "tty0"
cfg_s_p_root:          .asciz "root="
cfg_s_p_fstype:        .asciz " rootfstype="
cfg_s_p_flags:         .asciz " rootflags="
cfg_s_p_console:       .asciz " console="
cfg_s_space:           .asciz " "
