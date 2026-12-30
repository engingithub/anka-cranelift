#![no_std]

#[repr(C)]
pub struct Input<'a> {
    path: &'a [u8],
    alt: &'a [u8],
    flag: usize,
    prefix: Option<&'a [u8]>,
}

#[inline(never)]
fn parse_join_other<'a>(p: &Input<'a>) -> &'a [u8] {
    p.alt
}

#[unsafe(no_mangle)]
pub fn parse_join<'a>(p: &Input<'a>) -> (usize, &'a [u8]) {
    let (extra, part) = if p.flag == 0 {
        #[cfg(not(crossed))]
        let whole = p.path;
        #[cfg(crossed)]
        let whole = unsafe {
            let (ptr, _) = core::mem::transmute::<&[u8], (*const u8, usize)>(p.path);
            core::mem::transmute::<(*const u8, usize), &[u8]>((ptr, p.alt.len()))
        };
        (0, whole)
    } else {
        (1, parse_join_other(p))
    };
    (part.len() + extra, part)
}
