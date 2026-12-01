//! Assembly-only helpers avoid introducing SIMD compiler requirements into
//! the soft-float userspace target. The SysV caller-saved FP registers are
//! deliberately kept live across arbitrary timer interrupts and int80 calls.
core::arch::global_asm!(
    r#"
    .global stoat_fpu_begin
    .type stoat_fpu_begin,@function
stoat_fpu_begin:
    fninit
    push rdi
    fld qword ptr [rsp]
    add rsp, 8
    movq xmm15, rdi
    punpcklqdq xmm15, xmm15
    ret
    .global stoat_fpu_check
    .type stoat_fpu_check,@function
stoat_fpu_check:
    sub rsp, 16
    fstp qword ptr [rsp]
    cmp qword ptr [rsp], rdi
    jne 2f
    movq rax, xmm15
    cmp rax, rdi
    jne 2f
    psrldq xmm15, 8
    movq rax, xmm15
    cmp rax, rdi
    jne 2f
    mov eax, 1
    jmp 3f
2:
    xor eax, eax
3:
    add rsp, 16
    ret
    "#
);
unsafe extern "C" {
    fn stoat_fpu_begin(bits: u64);
    fn stoat_fpu_check(bits: u64) -> usize;
}
pub fn begin(bits: u64) {
    // SAFETY: scheduler enables x87/SSE and saves/restores their state. This
    // test owns its FP registers; the Rust target uses no FP/SIMD instructions.
    unsafe { stoat_fpu_begin(bits) };
}
pub fn check(bits: u64) -> bool {
    // SAFETY: called once after begin; assembly only reads owned FP state.
    unsafe { stoat_fpu_check(bits) == 1 }
}
