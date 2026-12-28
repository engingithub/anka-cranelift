//! Pinned alloc string casing. Keep output positions as offsets across
//! reserve, since a replacement allocation invalidates every old cursor.
use super::*;
use cstring::CStringOp::{self, *};
use fallible::{Anchors, bind, done, jump, request};

fn save_ptr(a: &mut Asm64, slot: u32, r: u8) {
    a.plocal(10, slot);
    a.pstore(r, 10, 0)
}
fn ptr(a: &mut Asm64, slot: u32, r: u8) {
    a.plocal(10, slot);
    a.pload(r, 10, 0)
}
fn set(a: &mut Asm64, slot: u32, r: u8) {
    a.plocal(10, slot);
    a.pwrite(r, 10, 8)
}
fn get(a: &mut Asm64, slot: u32, r: u8) {
    a.plocal(10, slot);
    a.pread(r, 10, 8)
}

// One sorted 16-byte row per changed or context-sensitive scalar.
// The key and replacement are packed UTF-8, not machine addresses.
fn table(lower: bool, properties: impl Fn(char) -> (bool, bool)) -> Result<Vec<u8>, String> {
    let mut rows = BTreeMap::new();
    for c in char::MIN..=char::MAX {
        let (cased, ignore) = if lower { properties(c) } else { (false, false) };
        let mut key = [0; 4];
        let src = c.encode_utf8(&mut key);
        let mut buf = [0; 12];
        let mut n = 0;
        let mut emit = |v: char| n += v.encode_utf8(&mut buf[n..]).len();
        if lower {
            c.to_lowercase().for_each(&mut emit)
        } else {
            c.to_uppercase().for_each(&mut emit)
        }
        if !cased && !ignore && src.as_bytes() == &buf[..n] {
            continue;
        }
        if n > 8 {
            return Err("case expansion exceeds packed row".into());
        }
        let mut row = [0; 16];
        row[..4].copy_from_slice(&key);
        row[4] = n as u8;
        row[5] = if ignore { 2 } else { u8::from(cased) };
        row[8..].copy_from_slice(&buf[..8]);
        rows.insert(u32::from_le_bytes(key), row);
    }
    Ok(rows.into_values().flatten().collect())
}

// R6 holds the input key, R7 its byte count. Leave replacement bytes,
// length and context class in R6, R7 and R3 respectively.
fn lookup(a: &mut Asm64, n: i32) -> Result<(), String> {
    a.movi(8, 0);
    a.movi(9, n);
    a.movi(3, 0);
    let again = a.here();
    a.cmp(8, 9);
    let miss = jump(a);
    a.add(4, 8, 9);
    a.movi(12, 1);
    a.shr(4, 4, 12);
    a.movi(12, 4);
    a.shl(5, 4, 12);
    ptr(a, 4, 0);
    a.padd(0, 0, 5);
    a.pread(5, 0, 4);
    a.cmp(6, 5);
    let hit = jump(a);
    let less = jump(a);
    a.movi(12, 1);
    a.add(8, 4, 12);
    a.bcc(Cond::Al, again - a.here());
    bind(a, less, Cond::Ult)?;
    a.mov(9, 4);
    a.bcc(Cond::Al, again - a.here());
    bind(a, hit, Cond::Eq)?;
    a.movi(12, 4);
    a.padd(0, 0, 12);
    a.pread(7, 0, 1);
    a.padd(2, 0, 12);
    a.pread(6, 2, 8);
    a.movi(12, 1);
    a.padd(0, 0, 12);
    a.pread(3, 0, 1);
    bind(a, miss, Cond::Eq)
}

// A pending final sigma becomes medial if the next non-ignorable
// scalar is cased. Slot 7 holds its last byte offset, zero means none.
fn sigma(a: &mut Asm64) -> Result<(), String> {
    a.cmpi(3, 2);
    let ignored = jump(a);
    get(a, 7, 8);
    a.cmpi(8, 0);
    let none = jump(a);
    a.cmpi(3, 1);
    let boundary = jump(a);
    ptr(a, 2, 0);
    a.pload(2, 0, 32);
    a.padd(2, 2, 8);
    a.movi(12, 0x83);
    a.pwrite(12, 2, 1);
    bind(a, boundary, Cond::Ne)?;
    bind(a, none, Cond::Eq)?;
    a.movi(8, 0);
    set(a, 7, 8);
    get(a, 6, 8);
    set(a, 6, 3);
    a.cmpi(8, 0);
    let initial = jump(a);
    get(a, 8, 8);
    a.cmpi(8, 0xa3ce);
    let other = jump(a);
    a.movi(6, 0x82cf);
    ptr(a, 2, 0);
    cstring::read(a, 0, 16, 8);
    a.movi(12, 1);
    a.add(8, 8, 12);
    set(a, 7, 8);
    bind(a, other, Cond::Ne)?;
    bind(a, initial, Cond::Eq)?;
    bind(a, ignored, Cond::Eq)
}
fn convert(a: &mut Asm64, lower: bool, count: i32) -> Result<(), String> {
    a.movi(8, 0);
    set(a, 6, 8);
    set(a, 7, 8);
    let again = a.here();
    get(a, 5, 2);
    a.cmpi(2, 0);
    let end = jump(a);
    ptr(a, 3, 0);
    a.pread(6, 0, 1);
    a.movi(7, 1);
    a.movi(12, 1);
    a.padd(0, 0, 12);
    a.sub(2, 2, 12);
    let mut done_char = vec![];
    for (j, limit) in [192, 224, 240].into_iter().enumerate() {
        a.cmpi(6, limit);
        if j > 0 {
            a.movi(12, 255);
            a.and(4, 6, 12);
            a.cmpi(4, limit)
        }
        done_char.push(jump(a));
        a.cmpi(2, 0);
        guard_view(a, Cond::Ne);
        a.pread(4, 0, 1);
        a.movi(12, (j as i32 + 1) * 8);
        a.shl(4, 4, 12);
        a.or(6, 6, 4);
        a.movi(12, 1);
        a.padd(0, 0, 12);
        a.sub(2, 2, 12);
        a.add(7, 7, 12);
    }
    for j in done_char {
        bind(a, j, Cond::Ult)?
    }
    save_ptr(a, 3, 0);
    set(a, 5, 2);
    if lower {
        set(a, 8, 6)
    }
    lookup(a, count)?;
    if lower {
        sigma(a)?
    }
    ptr(a, 2, 4);
    a.mov(10, 7);
    utf16::reserve_bytes(a, false)?;
    a.pload(0, 4, 32);
    a.padd(0, 0, 9);
    a.add(9, 9, 7);
    let copy = a.here();
    a.pwrite(6, 0, 1);
    a.movi(12, 8);
    a.shr(6, 6, 12);
    a.movi(12, 1);
    a.padd(0, 0, 12);
    a.sub(7, 7, 12);
    a.cmpi(7, 0);
    a.bcc(Cond::Ne, copy - a.here());
    a.movi(12, 16);
    a.padd(4, 4, 12);
    a.pwrite(9, 4, 8);
    a.bcc(Cond::Al, again - a.here());
    bind(a, end, Cond::Eq)
}

fn prefix(a: &mut Asm64) -> Result<u64, String> {
    let again = a.here();
    get(a, 5, 2);
    a.cmpi(2, 0);
    let end = jump(a);
    ptr(a, 3, 0);
    a.pread(4, 0, 1);
    a.cmpi(4, 128);
    let nonascii = jump(a);
    ptr(a, 4, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.pcall();
    ptr(a, 2, 6);
    cstring::read(a, 6, 16, 9);
    a.pload(4, 6, 48);
    a.padd(4, 4, 9);
    a.pwrite(0, 4, 1);
    a.movi(12, 1);
    a.add(9, 9, 12);
    cstring::write(a, 16, 9);
    ptr(a, 3, 0);
    get(a, 5, 2);
    a.movi(12, 1);
    a.padd(0, 0, 12);
    a.sub(2, 2, 12);
    save_ptr(a, 3, 0);
    set(a, 5, 2);
    a.bcc(Cond::Al, again - a.here());
    bind(a, nonascii, Cond::Uge)?;
    bind(a, end, Cond::Eq)?;
    ptr(a, 3, 0);
    ptr(a, 2, 6);
    a.pstore(0, 6, 64);
    cstring::write(a, 32, 2);
    Ok(site)
}
impl CStringOp {
    pub fn emit_case(
        self,
        name: &str,
        params: &[Option<Scalar>],
        ret: &Returns,
        properties: impl Fn(char) -> (bool, bool),
    ) -> Result<Vec<u8>, String> {
        let mut code = Asm64::new();
        let a = &mut code;
        a.pframe(0);
        let mut anchors = Anchors::default();
        save_ptr(a, 2, 0);
        save_ptr(a, 3, 2);
        set(a, 5, 4);
        a.padd(8, 2, 4);
        if self == AsciiPrefix {
            save_ptr(a, 4, 6)
        }
        a.mov(8, 4);
        a.cmpi(8, 0);
        let live = jump(a);
        anchors.empty(a);
        let ready = jump(a);
        bind(a, live, Cond::Ne)?;
        a.mov(11, 8);
        a.movi(10, 1);
        request(a, false);
        guard_view(a, Cond::Eq);
        bind(a, ready, Cond::Al)?;
        ptr(a, 2, 6);
        a.pmov(2, 0);
        a.movi(9, 0);
        cstring::put_vec(a, if self == AsciiPrefix { 48 } else { 32 });
        let site = if self == AsciiPrefix {
            anchors.data.ascii_callback = true;
            anchors.data.callable_args.insert((name.into(), 3));
            Some(prefix(a)?)
        } else {
            let rows = table(self == Lower, properties)?;
            let count = i32::try_from(rows.len() / 16).map_err(|_| "case rows")?;
            anchors.data.local.insert(1, (rows, None, false));
            literal(&anchors.data, a, &mut anchors.sites, 1, 0);
            save_ptr(a, 4, 0);
            convert(a, self == Lower, count)?;
            None
        };
        ptr(a, 2, 0);
        done(a);
        let obj = typed_calls(
            &code.to_bytes(),
            &Frame::with_storage(1, 1, &[16; 7])?,
            name,
            &[],
            &layout(params, false, true, ret)?.0,
            |_| &[],
            |_| ret.tag(),
        )?;
        data::attach_method(
            obj,
            &anchors.data,
            &anchors.sites,
            Some(&BTreeMap::new()),
            site.map(|s| (s, &[1, 1001][..])),
            &[],
        )
    }
}
