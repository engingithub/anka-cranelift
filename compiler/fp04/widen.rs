// Unsigned 128 x 128 -> 256 product. The middle carries are each folded
// into the high word before the next addition so no u128 sum overflows.
macro_rules! wide_product {
    ($a:expr, $b:expr) => {{
        let (a, b) = ($a, $b);
        let lo = u64::MAX as u128;
        let al = a & lo;
        let ah = a >> 64;
        let bl = b & lo;
        let bh = b >> 64;
        let mid = ah * bl + ((al * bl) >> 64);
        let hi = ah * bh + (mid >> 64) + (((mid & lo) + al * bh) >> 64);
        (a.wrapping_mul(b), hi)
    }};
}
