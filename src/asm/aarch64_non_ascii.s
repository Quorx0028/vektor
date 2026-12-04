// Pure AArch64 NEON non-ASCII byte detector:
//   usize vektor_asm_has_non_ascii(const u8 *ptr [x0], usize len [x1]) -> 0 or 1
    cbz     x1, L_va_zero
L_va_simd:
    cmp     x1, #16
    b.lo    L_va_scalar
    ldr     q0, [x0], #16
    sub     x1, x1, #16
    umaxv   b1, v0.16b
    umov    w2, v1.b[0]
    tbnz    w2, #7, L_va_one
    cbnz    x1, L_va_simd
L_va_zero:
    mov     x0, #0
    ret
L_va_scalar:
    ldrb    w2, [x0], #1
    tbnz    w2, #7, L_va_one
    subs    x1, x1, #1
    b.ne    L_va_scalar
    mov     x0, #0
    ret
L_va_one:
    mov     x0, #1
    ret
