#![no_std]
type Outcome<'a> = Result<&'a [u8], (usize, usize)>;

#[inline(never)]
#[unsafe(no_mangle)]
pub fn produce(bytes: &[u8], tag: usize) -> Outcome<'_> {
    if tag == 0 { Ok(bytes) } else { Err((tag, 7)) }
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn owned(value: Outcome<'_>) -> usize {
    match value {
        Ok(bytes) => match bytes.first() {
            Some(b) => bytes.len() + *b as usize,
            None => 0,
        },
        Err((code, n)) => code + n,
    }
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn borrowed(value: &Outcome<'_>) -> usize {
    match value {
        Ok(bytes) => match bytes.first() {
            Some(b) => bytes.len() + *b as usize,
            None => 0,
        },
        Err((code, n)) => *code + *n,
    }
}

#[unsafe(no_mangle)]
pub fn inspect(bytes: &[u8], tag: usize) -> usize {
    let value = produce(bytes, tag);
    borrowed(&value) + owned(value)
}
