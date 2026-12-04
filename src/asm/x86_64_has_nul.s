// Pure x86_64 SSE2 NUL (0x00) detector (expects SysV rdi=ptr, rsi=len, exits via L_xvn_done)
    xor     eax, eax
    test    rsi, rsi
    jz      L_xvn_done
    pxor    xmm1, xmm1
L_xvn_simd:
    cmp     rsi, 16
    jb      L_xvn_scalar
    movdqu  xmm0, xmmword ptr [rdi]
    pcmpeqb xmm0, xmm1
    pmovmskb r8d, xmm0
    test    r8d, r8d
    jnz     L_xvn_found
    add     rdi, 16
    sub     rsi, 16
    jnz     L_xvn_simd
    jmp     L_xvn_done
L_xvn_scalar:
    cmp     byte ptr [rdi], 0
    je      L_xvn_found
    inc     rdi
    dec     rsi
    jnz     L_xvn_scalar
    jmp     L_xvn_done
L_xvn_found:
    mov     eax, 1
