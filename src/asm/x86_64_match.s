// Pure x86_64 SSE2 case-insensitive ASCII substring search kernel body.
// Expects SysV registers (rdi=haystack, rsi=hlen, rdx=needle, rcx=nlen) and rbx pushed.
// Windows wrapper also preserves xmm6, xmm7, rsi, rdi, rbx.
// Signature:
//   isize vektor_asm_find_ci(
//       const u8 *haystack_ptr,
//       usize     haystack_len,
//       const u8 *needle_ptr,     // pre-lowercased ASCII A-Z
//       usize     needle_len
//   );

    test    rcx, rcx
    jz      L_vk_ret_zero
    cmp     rsi, rcx
    jb      L_vk_not_found

    mov     r8, rsi
    sub     r8, rcx
    inc     r8

    xor     r9, r9
    movzx   r10d, byte ptr [rdx]

    cmp     r8, 16
    jb      L_vk_scalar_loop

    movd    xmm0, r10d
    punpcklbw xmm0, xmm0
    punpcklwd xmm0, xmm0
    pshufd  xmm0, xmm0, 0

    mov     eax, 0x41414141
    movd    xmm1, eax
    pshufd  xmm1, xmm1, 0

    mov     eax, 0x80808080
    movd    xmm2, eax
    pshufd  xmm2, xmm2, 0

    mov     eax, 0x9A9A9A9A
    movd    xmm3, eax
    pshufd  xmm3, xmm3, 0

    mov     eax, 0x20202020
    movd    xmm5, eax
    pshufd  xmm5, xmm5, 0

L_vk_simd_loop:
    mov     rax, r8
    sub     rax, r9
    cmp     rax, 16
    jb      L_vk_scalar_loop

    movdqu  xmm4, xmmword ptr [rdi + r9]
    movdqa  xmm6, xmm4
    psubb   xmm6, xmm1
    pxor    xmm6, xmm2
    movdqa  xmm7, xmm3
    pcmpgtb xmm7, xmm6
    pand    xmm7, xmm5
    por     xmm4, xmm7
    pcmpeqb xmm4, xmm0
    pmovmskb eax, xmm4

L_vk_check_mask:
    test    eax, eax
    jz      L_vk_simd_next
    bsf     ebx, eax
    btr     eax, ebx
    lea     r11, [r9 + rbx]
    cmp     rcx, 1
    je      L_vk_found_r11

    mov     esi, eax
    lea     rbx, [rdi + r11]
    push    rcx
    mov     rcx, 1
L_vk_verify_simd:
    movzx   eax, byte ptr [rbx + rcx]
    mov     r10d, eax
    sub     r10d, 0x41
    cmp     r10d, 25
    ja      L_vk_verify_simd_nofold
    add     eax, 0x20
L_vk_verify_simd_nofold:
    cmp     al, byte ptr [rdx + rcx]
    jne     L_vk_verify_simd_fail
    inc     rcx
    cmp     rcx, qword ptr [rsp]
    jb      L_vk_verify_simd
    pop     rcx
    jmp     L_vk_found_r11

L_vk_verify_simd_fail:
    pop     rcx
    mov     eax, esi
    movzx   r10d, byte ptr [rdx]
    jmp     L_vk_check_mask

L_vk_simd_next:
    add     r9, 16
    jmp     L_vk_simd_loop

L_vk_scalar_loop:
    cmp     r9, r8
    jae     L_vk_not_found

    movzx   eax, byte ptr [rdi + r9]
    mov     ebx, eax
    sub     ebx, 0x41
    cmp     ebx, 25
    ja      L_vk_scalar_first_nofold
    add     eax, 0x20
L_vk_scalar_first_nofold:
    cmp     al, r10b
    jne     L_vk_scalar_next

    cmp     rcx, 1
    je      L_vk_found_r9

    lea     rbx, [rdi + r9]
    mov     rsi, 1
L_vk_verify_scalar:
    movzx   eax, byte ptr [rbx + rsi]
    mov     r11d, eax
    sub     r11d, 0x41
    cmp     r11d, 25
    ja      L_vk_verify_scalar_nofold
    add     eax, 0x20
L_vk_verify_scalar_nofold:
    cmp     al, byte ptr [rdx + rsi]
    jne     L_vk_scalar_next
    inc     rsi
    cmp     rsi, rcx
    jb      L_vk_verify_scalar
    jmp     L_vk_found_r9

L_vk_scalar_next:
    inc     r9
    jmp     L_vk_scalar_loop

L_vk_found_r11:
    mov     rax, r11
    jmp     L_vk_done

L_vk_found_r9:
    mov     rax, r9
    jmp     L_vk_done

L_vk_ret_zero:
    xor     rax, rax
    jmp     L_vk_done

L_vk_not_found:
    mov     rax, -1
    jmp     L_vk_done
