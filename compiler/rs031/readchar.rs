#![no_std]
pub struct Parser<'a> {
    state: &'a [u8],
}
impl Parser<'_> {
    #[inline(never)]
    pub fn read_char(&mut self) -> Option<char> {
        self.state.split_first().map(|(&b, tail)| {
            self.state = tail;
            char::from(b)
        })
    }
}
#[unsafe(no_mangle)]
pub fn consume(s: &[u8]) -> usize {
    let mut p = Parser { state: s };
    let c = match p.read_char() {
        None => 256,
        Some(c) => c as usize,
    };
    let d = match p.read_char() {
        None => 256,
        Some(c) => c as usize,
    };
    // Each nine-bit value distinguishes EOF (256) from every byte.
    c + d * 512 + p.state.len() * 262144
}
#[unsafe(no_mangle)]
pub fn first_word(s: &[u16]) -> usize {
    match s.split_first() {
        None => 65536,
        Some((x, rest)) => *x as usize + rest.len() * 131072,
    }
}
