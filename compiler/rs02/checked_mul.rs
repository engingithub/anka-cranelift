// Included in the staged cg_clif codegen_i128 module. CLIF's native
// mul_overflow opcodes stop at 64 bits. Keep this operation in SSA so
// neither a compiler-builtins call nor an addressable flag is needed.
fn anka_mul_checked<'tcx>(
    fx: &mut FunctionCx<'_, '_, 'tcx>,
    lhs: CValue<'tcx>,
    rhs: CValue<'tcx>,
    signed: bool,
) -> CValue<'tcx> {
    let x = lhs.load_scalar(fx);
    let y = rhs.load_scalar(fx);
    let b = &mut fx.bcx;
    let (xl, xh) = b.ins().isplit(x);
    let (yl, yh) = b.ins().isplit(y);
    let mut product = |a, c| {
        let lo = b.ins().imul(a, c);
        let hi = b.ins().umulhi(a, c);
        b.ins().iconcat(lo, hi)
    };
    let ll = product(xl, yl);
    let hl = product(xh, yl);
    let lh = product(xl, yh);
    let hh = product(xh, yh);

    // In base B=2^64 each cross product plus one carry limb fits
    // in 128 bits: (B-1)^2 + (B-1) < B^2.
    let (lo, carry) = b.ins().isplit(ll);
    let carry = b.ins().uextend(types::I128, carry);
    let first = b.ins().iadd(hl, carry);
    let (mid, carry1) = b.ins().isplit(first);
    let mid = b.ins().uextend(types::I128, mid);
    let second = b.ins().iadd(lh, mid);
    let (hi, carry2) = b.ins().isplit(second);
    let result = b.ins().iconcat(lo, hi);
    let carry1 = b.ins().uextend(types::I128, carry1);
    let carry2 = b.ins().uextend(types::I128, carry2);
    let upper = b.ins().iadd(hh, carry1);
    let mut upper = b.ins().iadd(upper, carry2);

    // Each negative factor subtracts 2^128 from its unsigned value.
    // The signed product fits iff its top half is the sign extension.
    let expected = if signed {
        for (word, other) in [(xh, y), (yh, x)] {
            let mask = b.ins().sshr_imm(word, 63);
            let mask = b.ins().iconcat(mask, mask);
            let correction = b.ins().band(mask, other);
            upper = b.ins().isub(upper, correction);
        }
        b.ins().sshr_imm(hi, 63)
    } else {
        b.ins().iconst(types::I64, 0)
    };
    let expected = b.ins().iconcat(expected, expected);
    let overflow = b.ins().icmp(IntCC::NotEqual, upper, expected);
    let layout = fx.layout_of(Ty::new_tup(fx.tcx, &[lhs.layout().ty, fx.tcx.types.bool]));
    CValue::by_val_pair(result, overflow, layout)
}
