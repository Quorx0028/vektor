// Pure x86_64 SSE2 BGRA -> RGBA opaque converter (expects SysV rdi=src, rsi=dst, rdx=pixel_count; uses ONLY xmm0..xmm5)
    test    rdx, rdx
    jz      L_xvb_done
    mov     eax, 0x0000ff00
    movd    xmm3, eax
    pshufd  xmm3, xmm3, 0
    mov     eax, 0xff000000
    movd    xmm4, eax
    pshufd  xmm4, xmm4, 0
    mov     eax, 0x000000ff
    movd    xmm5, eax
    pshufd  xmm5, xmm5, 0
L_xvb_simd:
    cmp     rdx, 4
    jb      L_xvb_scalar
    movdqu  xmm0, xmmword ptr [rdi]
    movdqa  xmm1, xmm0
    psrld   xmm1, 16
    pand    xmm1, xmm5
    movdqa  xmm2, xmm0
    pand    xmm2, xmm5
    pslld   xmm2, 16
    pand    xmm0, xmm3
    por     xmm0, xmm1
    por     xmm0, xmm2
    por     xmm0, xmm4
    movdqu  xmmword ptr [rsi], xmm0
    add     rdi, 16
    add     rsi, 16
    sub     rdx, 4
    jnz     L_xvb_simd
    jmp     L_xvb_done
L_xvb_scalar:
    movzx   eax, byte ptr [rdi]
    movzx   r8d, byte ptr [rdi + 1]
    movzx   r9d, byte ptr [rdi + 2]
    mov     byte ptr [rsi], r9b
    mov     byte ptr [rsi + 1], r8b
    mov     byte ptr [rsi + 2], al
    mov     byte ptr [rsi + 3], 0xff
    add     rdi, 4
    add     rsi, 4
    dec     rdx
    jnz     L_xvb_scalar
