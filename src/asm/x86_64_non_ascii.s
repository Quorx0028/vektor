// Pure x86_64 SSE2 non-ASCII detector (expects SysV rdi=ptr, rsi=len, exits via L_xva_done)
    xor     eax, eax
    test    rsi, rsi
    jz      L_xva_done
L_xva_simd:
    cmp     rsi, 16
    jb      L_xva_scalar
    movdqu  xmm0, xmmword ptr [rdi]
    pmovmskb r8d, xmm0
    test    r8d, r8d
    jnz     L_xva_found
    add     rdi, 16
    sub     rsi, 16
    jnz     L_xva_simd
    jmp     L_xva_done
L_xva_scalar:
    test    byte ptr [rdi], 0x80
    jnz     L_xva_found
    inc     rdi
    dec     rsi
    jnz     L_xva_scalar
    jmp     L_xva_done
L_xva_found:
    mov     eax, 1
