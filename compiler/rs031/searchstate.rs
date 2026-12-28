#![no_std]

pub struct Search<'a> {
    haystack: &'a str,
    needle: &'a str,
    state: State,
}
enum State {
    Empty(Empty),
    Full([usize; 8]),
}
struct Empty {
    position: usize,
    end: usize,
    forward: bool,
    backward: bool,
    finished: bool,
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn search<'a>(haystack: &'a str, needle: &'a str) -> Search<'a> {
    if needle.is_empty() {
        Search {
            haystack,
            needle,
            state: State::Empty(Empty {
                position: 0,
                end: haystack.len(),
                forward: true,
                backward: true,
                finished: false,
            }),
        }
    } else {
        Search {
            haystack,
            needle,
            state: State::Full(full(needle.as_bytes(), haystack.len())),
        }
    }
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn full(n: &[u8], end: usize) -> [usize; 8] {
    [1, 2, 3, 4, n.len(), end, 7, 8]
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn check(h: &str, n: &str) -> usize {
    let s = search(h, n);
    let result = match &s.state {
        State::Empty(e) => {
            e.position
                + e.end
                + (e.forward as usize) * 10
                + (e.backward as usize) * 100
                + (e.finished as usize) * 1000
        }
        State::Full(a) => a[0] + a[4] + a[5] + a[7],
    };
    result + s.haystack.len() + s.needle.len()
}

#[unsafe(no_mangle)]
pub fn exercise(which: u8) -> usize {
    match which {
        0 => check("", ""),
        1 => check("abc", ""),
        _ => check("abc", "bc"),
    }
}
