#![no_std]
macro_rules! probe {
    ($shared:ident,$writable:ident,$pass:ident,$passmut:ident,$t:ty) => {
        #[inline(never)]
        #[unsafe(no_mangle)]
        pub fn $pass(x: &[$t]) -> &[$t] {
            x
        }
        #[inline(never)]
        #[unsafe(no_mangle)]
        pub fn $passmut(x: &mut [$t]) -> &mut [$t] {
            x
        }
        #[unsafe(no_mangle)]
        pub fn $shared() -> &'static [$t] {
            $pass(&[])
        }
        #[unsafe(no_mangle)]
        pub fn $writable() -> &'static mut [$t] {
            $passmut(&mut [])
        }
    };
}
probe!(s1, m1, a1, b1, u8);
probe!(s2, m2, a2, b2, u16);
probe!(s4, m4, a4, b4, u32);
probe!(s8, m8, a8, b8, u64);
probe!(s16, m16, a16, b16, u128);
probe!(bytes, bytesmut, ab, bb, [u8; 8]);
#[unsafe(no_mangle)]
pub fn direct() -> &'static [u64] {
    &[]
}
#[unsafe(no_mangle)]
pub fn directmut() -> &'static mut [u64] {
    &mut []
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn mix(n: usize, x: &[u64], y: &mut [u16], z: &[u32], b: &[u8]) -> usize {
    n ^ x.len() ^ y.len() ^ z.len() ^ b.len()
}
#[unsafe(no_mangle)]
pub fn mixed(n: usize) -> usize {
    mix(n, &[], &mut [], &[], b"abc")
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn pieces(x: &[u8]) -> (&[u8], &[(usize, usize)], &[u8]) {
    (x, &[], &[])
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn maybe_text(x: &[u8], n: usize) -> Option<&[u8]> {
    if n == 0 { None } else { Some(x) }
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn text_bytes(x: &&[u8]) -> usize {
    x.len()
}

#[unsafe(no_mangle)]
pub fn text_record(n: usize) -> usize {
    match maybe_text(b"record", n) {
        Some(s) => text_bytes(&s),
        None => 77,
    }
}
