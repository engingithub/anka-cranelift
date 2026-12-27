#![no_std]

#[unsafe(no_mangle)]
pub fn real<'a>(it: &mut core::str::Utf8Chunks<'a>) -> Option<core::str::Utf8Chunk<'a>> {
    it.next()
}

pub struct Chunks<'a> {
    source: &'a [u8],
}
pub struct Pair<'a> {
    valid: &'a str,
    invalid: &'a [u8],
}

// Split off one byte at a time. Preserve an empty first slice on
// non-ASCII input to exercise the null niche independently of length.
#[unsafe(no_mangle)]
#[inline(never)]
pub fn step<'a>(it: &mut Chunks<'a>) -> Option<Pair<'a>> {
    let s = it.source;
    if s.len() == 0 {
        return None;
    }
    let (one, rest) = unsafe { s.split_at_unchecked(1) };
    it.source = rest;
    let n = if one[0] < 128 { 1 } else { 0 };
    let (a, b) = unsafe { one.split_at_unchecked(n) };
    Some(Pair {
        valid: unsafe { core::str::from_utf8_unchecked(a) },
        invalid: b,
    })
}
#[unsafe(no_mangle)]
pub fn walk(s: &[u8]) -> usize {
    let mut it = Chunks { source: s };
    let mut sum = 0;
    while let Some(pair) = step(&mut it) {
        sum += if pair.valid.len() != 0 {
            pair.valid.as_bytes()[0] as usize
        } else {
            256 + pair.invalid[0] as usize
        };
    }
    sum
}
pub struct Range {
    start: usize,
    end: usize,
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn inner(r: &Range) -> usize {
    r.end - r.start
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn outer(r: &&mut Range) -> usize {
    inner(*r)
}
#[unsafe(no_mangle)]
pub fn range(r: &mut Range) -> usize {
    outer(&r)
}

// Mirror Utf8Chunks::fold's tuple of accumulator and two shared views.
#[inline(never)]
fn fold_pairs<'a, F: FnMut(usize, Pair<'a>) -> usize>(
    mut it: Chunks<'a>,
    mut sum: usize,
    mut f: F,
) -> usize {
    while let Some(pair) = step(&mut it) {
        sum = f(sum, pair);
    }
    sum
}
#[unsafe(no_mangle)]
pub fn folded(s: &[u8]) -> usize {
    fold_pairs(Chunks { source: s }, 0, |sum, pair| {
        sum + if !pair.valid.is_empty() {
            pair.valid.as_bytes()[0] as usize
        } else {
            256 + pair.invalid[0] as usize
        }
    })
}
