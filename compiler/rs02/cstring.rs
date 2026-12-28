use super::*;
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CStringOp {
    NewStringError,
    BoxStr,
    BoxString,
    BoxCow,
    Lower,
    Upper,
    AsciiPrefix,
    Estimate,
    FormatString,
    WriteString,
    NoSource,
    Provide,
    MapError,
    Rebuild,
    DefaultC,
    Generic,
    CloneInto,
    LossyVec,
    LossyBytes,
    LossyBorrow,
    CloneC,
    New,
    Identity,
    IntoVec { strip: bool },
    IntoString,
    DropUtf,
    FromRaw,
    Deref,
    AsBytes,
    Position,
    Error { offset: i32 },
    Source,
    Validate,
    Checked,
    BoxVec { append: bool },
    Recover { tag: i32 },
    LossyOwned,
    RecoverC,
    NulBytes,
    RecoverNul,
}
use CStringOp::*;
use fallible::{bind, done, jump, release, request};

// R2 is the protected base, R8 capacity, R9 length, R6 the separate
// result descriptor. Preserve lengths as scalars, including the NUL.
pub(super) fn at(a: &mut Asm64, d: u8, base: u8, n: i32) {
    a.movi(12, n);
    a.padd(d, base, 12)
}
pub(super) fn write(a: &mut Asm64, off: i32, r: u8) {
    at(a, 4, 6, off);
    a.pwrite(r, 4, 8)
}
pub(super) fn read(a: &mut Asm64, base: u8, off: i32, r: u8) {
    at(a, 4, base, off);
    a.pread(r, 4, 8)
}
fn span(a: &mut Asm64) {
    a.cmpi(9, 0);
    guard_view(a, Cond::Ge);
    a.padd(10, 2, 9)
}
pub(super) fn load_vec(a: &mut Asm64, base: u8, tag: i32) {
    a.pread(8, base, 8);
    read(a, base, 16, 9);
    a.pload(2, base, tag);
    a.cmp(9, 8);
    guard_view(a, Cond::Ule);
    a.cmpi(8, 0);
    guard_view(a, Cond::Ge);
    a.padd(10, 2, 8);
}
pub(super) fn put_vec(a: &mut Asm64, tag: i32) {
    a.pstore(2, 6, tag);
    write(a, 0, 8);
    write(a, 16, 9)
}
pub(super) fn pair(a: &mut Asm64) {
    a.pmov(0, 2);
    a.mov(2, 9);
    done(a)
}
// Box uses the exact allocation size on release. Shrinking spare
// capacity needs a fresh heap identity just as growth does.
pub(super) fn exact(a: &mut Asm64) -> Result<(), String> {
    a.cmpi(9, 0);
    guard_view(a, Cond::Gt);
    a.cmp(8, 9);
    let same = jump(a);
    a.mov(11, 9);
    a.movi(10, 1);
    a.mov(4, 8);
    a.cmpi(8, 0);
    let fresh = jump(a);
    request(a, true);
    let reply = jump(a);
    bind(a, fresh, Cond::Eq)?;
    request(a, false);
    bind(a, reply, Cond::Al)?;
    guard_view(a, Cond::Eq);
    a.pmov(2, 0);
    bind(a, same, Cond::Eq)?;
    Ok(())
}
fn append_nul(a: &mut Asm64) -> Result<(), String> {
    a.movi(12, 1);
    a.add(9, 9, 12);
    exact(a)?;
    a.movi(12, 1);
    a.sub(12, 9, 12);
    a.padd(4, 2, 12);
    a.movi(12, 0);
    a.pwrite(12, 4, 1);
    Ok(())
}
fn terminator(a: &mut Asm64) {
    a.cmpi(9, 0);
    guard_view(a, Cond::Gt);
    a.movi(12, 1);
    a.sub(12, 9, 12);
    a.padd(4, 2, 12);
    a.pread(10, 4, 1);
    a.cmpi(10, 0);
    guard_view(a, Cond::Eq)
}
// First NUL or the logical end. Never search the rounded heap extent.
fn scan(a: &mut Asm64) -> Result<(), String> {
    span(a);
    a.movi(10, 0);
    let again = a.here();
    a.cmp(10, 9);
    let end = jump(a);
    a.padd(4, 2, 10);
    a.pread(0, 4, 1);
    a.cmpi(0, 0);
    let found = jump(a);
    a.movi(12, 1);
    a.add(10, 10, 12);
    a.bcc(Cond::Al, again - a.here());
    bind(a, found, Cond::Eq)?;
    bind(a, end, Cond::Eq)?;
    Ok(())
}
fn zero(a: &mut Asm64, offset: i32) {
    a.movi(0, 0);
    write(a, offset, 0)
}
fn copy(a: &mut Asm64, op: CStringOp) -> Result<(), String> {
    if op == DefaultC {
        a.movi(10, 1);
        a.movi(11, 1);
        request(a, false);
        guard_view(a, Cond::Eq);
        a.movi(2, 1);
        done(a);
        return Ok(());
    }
    if op == New {
        a.pmov(6, 0);
        a.mov(9, 4)
    } else {
        if op == CloneInto {
            a.pmov(6, 4)
        }
        a.mov(9, 2);
        a.pmov(2, 0);
        terminator(a);
    }
    span(a);
    a.plocal(4, 3);
    a.pstore(2, 4, 0);
    if op == CloneInto {
        read(a, 6, 8, 8);
        a.pload(2, 6, 16);
        exact(a)?;
    } else {
        a.mov(11, 9);
        if op == New {
            a.movi(12, 1);
            a.add(11, 11, 12);
            a.cmpi(11, 0);
            guard_view(a, Cond::Gt)
        }
        a.movi(10, 1);
        request(a, false);
        guard_view(a, Cond::Eq);
        a.pmov(2, 0)
    }
    a.plocal(4, 3);
    if op != CloneC {
        a.pstore(6, 4, 16)
    }
    a.pload(4, 4, 0);
    a.pmov(6, 2);
    a.mov(1, 9);
    a.cmpi(1, 0);
    let empty = jump(a);
    copy_bytes(a);
    bind(a, empty, Cond::Eq)?;
    if op == CloneC {
        pair(a);
        return Ok(());
    }
    a.plocal(4, 3);
    a.pload(6, 4, 16);
    if op == CloneInto {
        a.pstore(2, 6, 16);
        write(a, 8, 9);
        done(a);
        return Ok(());
    }
    scan(a)?;
    a.movi(12, 1);
    a.add(8, 9, 12);
    a.cmp(10, 9);
    let nul = jump(a);
    // The allocation service zeroes the last byte.
    a.pstore(2, 6, 32);
    write(a, 16, 8);
    alu::constant(a, 8, i64::MIN);
    write(a, 0, 8);
    zero(a, 8);
    zero(a, 24);
    done(a);
    bind(a, nul, Cond::Ne)?;
    put_vec(a, 32);
    zero(a, 8);
    write(a, 24, 10);
    done(a);
    Ok(())
}
fn checked(a: &mut Asm64) -> Result<(), String> {
    a.pmov(6, 0);
    load_vec(a, 2, 32);
    scan(a)?;
    a.cmp(10, 9);
    let missing = jump(a);
    a.movi(12, 1);
    a.add(12, 10, 12);
    a.cmp(12, 9);
    let interior = jump(a);
    exact(a)?;
    a.pstore(2, 6, 48);
    a.movi(0, 2);
    write(a, 0, 0);
    zero(a, 8);
    write(a, 16, 9);
    zero(a, 24);
    zero(a, 32);
    done(a);
    bind(a, missing, Cond::Eq)?;
    a.movi(0, 1);
    a.movi(10, 0);
    let emit = jump(a);
    bind(a, interior, Cond::Ne)?;
    a.movi(0, 0);
    bind(a, emit, Cond::Al)?;
    write(a, 0, 0);
    write(a, 8, 10);
    write(a, 16, 8);
    zero(a, 24);
    write(a, 32, 9);
    a.pstore(2, 6, 48);
    done(a);
    Ok(())
}
// Result<String,FromUtf8Error> uses Cap's high bit for Ok. The
// mapped result instead uses 2 in the error length's Option<u8> tag.
fn map_error(a: &mut Asm64, op: CStringOp) -> Result<(), String> {
    a.pmov(6, 0);
    if op == MapError {
        a.pread(8, 2, 8);
        a.cmpi(8, 0);
        let err = jump(a);
        read(a, 2, 8, 8);
        read(a, 2, 24, 9);
        a.pload(2, 2, 48);
        a.cmp(9, 8);
        guard_view(a, Cond::Ule);
        span(a);
        put_vec(a, 32);
        zero(a, 8);
        a.movi(0, 2);
        write(a, 24, 0);
        done(a);
        bind(a, err, Cond::Ge)?;
    }
    // The only admitted callback is CString::into_string's closure.
    read(a, 2, 24, 10);
    read(a, 2, 32, 11);
    write(a, 16, 10);
    write(a, 24, 11);
    load_vec(a, 2, 48);
    append_nul(a)?;
    a.pstore(2, 6, 32);
    zero(a, 0);
    write(a, 8, 9);
    done(a);
    Ok(())
}
// Decode one UTF-8 scalar in R10. R6 is advanced by the maximal
// valid prefix of this sequence. Do not consume a bad continuation.
// On failure R11 is error_len, or zero for an incomplete suffix.
fn advance(a: &mut Asm64) {
    at(a, 6, 6, 1);
    a.sub(8, 8, 12);
    a.add(11, 11, 12)
}
fn scalar(a: &mut Asm64) -> Result<i32, String> {
    a.movi(11, 0);
    a.pread(10, 6, 1);
    advance(a);
    a.cmpi(10, 128);
    let ascii = jump(a);
    let mut bad = vec![];
    a.cmpi(10, 0xc2);
    bad.push((jump(a), Cond::Ult));
    a.cmpi(10, 0xf4);
    bad.push((jump(a), Cond::Ugt));
    a.movi(0, 128);
    a.movi(1, 191);
    // The first continuation excludes overlong encodings, surrogate
    // values and code points above U+10FFFF.
    for (lead, r, limit) in [
        (0xe0, 0, 0xa0),
        (0xed, 1, 0x9f),
        (0xf0, 0, 0x90),
        (0xf4, 1, 0x8f),
    ] {
        a.cmpi(10, lead);
        a.bcc(Cond::Ne, 2);
        a.movi(r, limit);
    }
    a.movi(2, 1);
    a.movi(3, 31);
    for (lead, n, mask) in [(0xe0, 2, 15), (0xf0, 3, 7)] {
        a.cmpi(10, lead);
        a.bcc(Cond::Ult, 3);
        a.movi(2, n);
        a.movi(3, mask)
    }
    a.and(10, 10, 3);
    let more = a.here();
    a.cmpi(8, 0);
    let partial = jump(a);
    a.pread(3, 6, 1);
    a.cmp(3, 0);
    bad.push((jump(a), Cond::Ult));
    a.cmp(3, 1);
    bad.push((jump(a), Cond::Ugt));
    a.movi(12, 6);
    a.shl(10, 10, 12);
    a.movi(12, 63);
    a.and(3, 3, 12);
    a.or(10, 10, 3);
    a.movi(0, 128);
    a.movi(1, 191);
    advance(a);
    a.sub(2, 2, 12);
    a.cmpi(2, 0);
    a.bcc(Cond::Ne, more - a.here());
    let complete = jump(a);
    bind(a, partial, Cond::Eq)?;
    a.movi(11, 0);
    for (site, cond) in bad {
        bind(a, site, cond)?
    }
    let error = jump(a);
    bind(a, ascii, Cond::Ult)?;
    bind(a, complete, Cond::Al)?;
    Ok(error)
}
fn restore(a: &mut Asm64) {
    a.pmov(6, 4);
    a.plocal(2, 3);
    read(a, 2, 16, 9);
    read(a, 2, 24, 8);
    a.pload(2, 2, 0)
}
fn lossy(a: &mut Asm64, owned: bool) -> Result<(), String> {
    a.plocal(2, 3);
    a.pload(6, 2, 0);
    at(a, 2, 2, 16);
    a.pread(8, 2, 8);
    // Use the same protected UTF-8 writer and replacement service as
    // DecodeUtf16. Malformed input is nonempty and must allocate.
    a.movi(10, 1);
    a.mov(11, 8);
    a.pmov(2, 4);
    a.plocal(4, 3);
    a.pstore(2, 4, 32);
    request(a, false);
    guard_view(a, Cond::Eq);
    a.plocal(2, 3);
    a.pload(4, 2, 32);
    a.pstore(0, 4, 32);
    a.pwrite(8, 4, 8);
    at(a, 2, 4, 16);
    a.movi(12, 0);
    a.pwrite(12, 2, 8);
    let again = a.here();
    a.cmpi(8, 0);
    let end = jump(a);
    let bad = scalar(a)?;
    let valid = jump(a);
    bind(a, bad, Cond::Al)?;
    a.movi(10, 0xfffd);
    bind(a, valid, Cond::Al)?;
    a.plocal(2, 3);
    at(a, 2, 2, 16);
    a.pwrite(8, 2, 8);
    super::utf16::push(a)?;
    a.plocal(2, 3);
    at(a, 2, 2, 16);
    a.pread(8, 2, 8);
    a.bcc(Cond::Al, again - a.here());
    bind(a, end, Cond::Eq)?;
    if owned {
        a.plocal(2, 3);
        a.pload(2, 2, 0);
        release(a)
    }
    done(a);
    Ok(())
}
fn validate(a: &mut Asm64, op: CStringOp) -> Result<(), String> {
    if matches!(op, Validate | LossyVec | LossyOwned) {
        load_vec(a, 2, if op == LossyOwned { 48 } else { 32 })
    } else {
        a.mov(9, 4);
        if op == LossyBytes {
            a.mov(8, 9);
            span(a);
        } else {
            terminator(a);
            a.mov(8, 9);
            a.movi(12, 1);
            a.sub(9, 9, 12);
            span(a);
        }
    }
    a.plocal(6, 3);
    a.pstore(2, 6, 0);
    write(a, 16, 9);
    write(a, 24, 8);
    a.pmov(4, 0);
    if op == LossyOwned {
        return lossy(a, true);
    }
    a.pmov(6, 2);
    a.mov(8, 9);
    a.movi(9, 0);
    let again = a.here();
    a.cmpi(8, 0);
    let end = jump(a);
    let bad = scalar(a)?;
    a.add(9, 9, 11);
    a.bcc(Cond::Al, again - a.here());
    bind(a, end, Cond::Eq)?;
    restore(a);
    match op {
        Validate => {
            a.pstore(2, 6, 48);
            write(a, 8, 8);
            write(a, 24, 9);
            zero(a, 16);
            zero(a, 32);
            alu::constant(a, 8, i64::MIN);
            write(a, 0, 8)
        }
        IntoString => {
            put_vec(a, 32);
            zero(a, 8);
            a.movi(0, 2);
            write(a, 24, 0)
        }
        LossyVec => put_vec(a, 32),
        LossyBorrow | LossyBytes => {
            a.pstore(2, 6, 32);
            zero(a, 8);
            write(a, 16, 9);
            alu::constant(a, 8, i64::MIN);
            write(a, 0, 8)
        }
        _ => unreachable!(),
    }
    done(a);
    bind(a, bad, Cond::Al)?;
    if op == LossyVec {
        return lossy(a, true);
    }
    if matches!(op, LossyBorrow | LossyBytes) {
        return lossy(a, false);
    }
    a.mov(10, 9);
    a.cmpi(11, 0);
    let incomplete = jump(a);
    a.movi(12, 8);
    a.shl(11, 11, 12);
    a.movi(12, 1);
    a.or(11, 11, 12);
    bind(a, incomplete, Cond::Eq)?;
    restore(a);
    if op == Validate {
        put_vec(a, 48);
        zero(a, 8);
        write(a, 24, 10);
        write(a, 32, 11)
    } else {
        a.pstore(2, 6, 32);
        zero(a, 0);
        write(a, 8, 8);
        write(a, 16, 10);
        write(a, 24, 11)
    }
    done(a);
    Ok(())
}
impl CStringOp {
    pub fn emit(
        self,
        name: &str,
        params: &[Option<Scalar>],
        ret: &Returns,
        hidden: bool,
        tc144: bool,
    ) -> Result<Vec<u8>, String> {
        let (tags, _, _) = layout(params, hidden, indirect_result(ret), ret)?;
        let mut code = Asm64::new();
        let a = &mut code;
        a.pframe(0);
        match self {
            NoSource => {
                for r in 0..4 {
                    a.movi(r, 0)
                }
                done(a)
            }
            Provide => done(a),
            NewStringError => {
                new_error(a);
                a.pmov(0, 6);
                done(a)
            }
            Estimate => {
                a.pmov(6, 0);
                a.pload(0, 6, 0);
                a.pload(2, 6, 16);
                read(a, 6, 32, 4);
                estimate(a)?;
                a.mov(0, 9);
                done(a)
            }
            Lower | Upper | AsciiPrefix | WriteString | FormatString | Generic | BoxStr
            | BoxString | BoxCow | Source => {
                return Err("unsupported concrete source table".into());
            }
            MapError | Rebuild => map_error(a, self)?,
            New | DefaultC | CloneInto | CloneC => copy(a, self)?,
            Validate | IntoString | LossyVec | LossyBytes | LossyBorrow | LossyOwned => {
                validate(a, self)?
            }
            Checked => checked(a)?,
            BoxVec { append } => {
                load_vec(a, 0, 32);
                if append {
                    append_nul(a)?
                } else {
                    terminator(a);
                    exact(a)?
                }
                pair(a)
            }
            IntoVec { strip } => {
                a.pmov(6, 0);
                a.mov(9, 4);
                terminator(a);
                a.mov(8, 9);
                if strip {
                    a.movi(12, 1);
                    a.sub(9, 9, 12)
                }
                put_vec(a, 32);
                done(a)
            }
            Identity | Deref => {
                a.pmov(0, 0);
                done(a)
            }
            NulBytes | RecoverNul => {
                // FromVecWithNulError holds the kind and optional index
                // before its Vec. The original bytes may have no NUL.
                a.pmov(6, 0);
                at(a, 2, if self == NulBytes { 0 } else { 2 }, 16);
                load_vec(a, 2, 32);
                if self == NulBytes {
                    pair(a)
                } else {
                    put_vec(a, 32);
                    done(a)
                }
            }
            Recover { tag } => {
                a.pmov(6, 0);
                load_vec(a, 2, tag);
                put_vec(a, 32);
                done(a)
            }
            DropUtf => {
                a.pread(8, 0, 8);
                a.cmpi(8, 0);
                let empty = jump(a);
                a.pload(2, 0, 48);
                release(a);
                bind(a, empty, Cond::Eq)?;
                done(a)
            }
            AsBytes | RecoverC => {
                read(a, 0, 8, 9);
                a.pload(2, 0, if self == AsBytes { 16 } else { 32 });
                terminator(a);
                pair(a)
            }
            Position => {
                read(a, 0, 24, 0);
                done(a)
            }
            Error { offset } => {
                read(a, 2, offset, 8);
                read(a, 2, offset + 8, 9);
                a.pwrite(8, 0, 8);
                at(a, 4, 0, 8);
                a.pwrite(9, 4, 8);
                done(a)
            }
            FromRaw => {
                // The only limit available to this unsafe raw constructor is the
                // authenticated object. PREAD faults on an unterminated object.
                a.movi(2, 0);
                let again = a.here();
                a.padd(4, 0, 2);
                a.pread(8, 4, 1);
                a.movi(12, 1);
                a.add(2, 2, 12);
                a.cmpi(8, 0);
                a.bcc(Cond::Ne, again - a.here());
                done(a)
            }
        }
        let frame = if matches!(
            self,
            New | CloneC
                | CloneInto
                | Validate
                | IntoString
                | LossyVec
                | LossyBytes
                | LossyBorrow
                | LossyOwned
        ) {
            Frame::with_storage(1, 1, &[16, 48])?
        } else {
            Frame::independent()
        };
        let obj = typed_calls(
            &code.to_bytes(),
            &frame,
            name,
            &[],
            &tags,
            |_| &[],
            |_| ret.tag(),
        )?;
        if tc144 { data::tc144(obj) } else { Ok(obj) }
    }
}

pub fn emit_error_source(
    name: &str,
    methods: &[(String, Vec<Option<Scalar>>, Returns)],
) -> Result<Vec<u8>, String> {
    Source.emit_error_table(name, methods, &[Some(Scalar::Opaque)])
}
// Allocate the widened descriptor separately from the string buffer.
fn error_storage(a: &mut Asm64) {
    a.movi(11, 48);
    a.movi(10, 16);
    request(a, false);
    guard_view(a, Cond::Eq);
}
fn new_error(a: &mut Asm64) {
    a.pmov(6, 0);
    error_storage(a);
    load_vec(a, 6, 32);
    a.pmov(6, 0);
    put_vec(a, 32)
}
impl CStringOp {
    pub fn emit_error_table(
        self,
        name: &str,
        methods: &[(String, Vec<Option<Scalar>>, Returns)],
        params: &[Option<Scalar>],
    ) -> Result<Vec<u8>, String> {
        let mut a = Asm64::new();
        a.pframe(0);
        let mut anchors = fallible::Anchors::default();
        anchors.data.error_table = true;
        anchors.data.local.insert(0, (vec![0], None, false));
        match self {
            Source => at(&mut a, 6, 0, 16),
            BoxString => new_error(&mut a),
            BoxStr | BoxCow => {
                let a = &mut a;
                // Stage the borrowed pointer only in private frame storage.
                let owned = if self == BoxCow {
                    bytes::cow_read(a, 0)?;
                    a.cmpi(8, 0);
                    Some(jump(a))
                } else {
                    a.mov(9, 2);
                    a.pmov(2, 0);
                    span(a);
                    None
                };
                a.plocal(6, 2);
                bytes::own_span(a, &mut anchors)?;
                let copied = jump(a);
                if let Some(j) = owned {
                    bind(a, j, Cond::Ge)?;
                    a.plocal(6, 2);
                    put_vec(a, 32);
                }
                bind(a, copied, Cond::Al)?;
                a.plocal(0, 2);
                new_error(a);
            }
            _ => return Err("invalid Error constructor".into()),
        }
        let fallible::Anchors {
            data: meta,
            mut sites,
        } = anchors;
        literal(&meta, &mut a, &mut sites, 0, 0);
        a.pmov(2, 0);
        a.pmov(0, 6);
        done(&mut a);
        let mut tags = BTreeMap::new();
        let mut refs = vec![];
        for (symbol, params, ret) in methods {
            let (args, _, _) = layout(params, false, indirect_result(ret), ret)?;
            if args.first() != Some(&1001)
                || tags.insert(symbol.as_str(), (args, ret.tag())).is_some()
            {
                return Err("invalid Error method".into());
            }
            refs.push(symbol.as_str());
        }
        let frame = if matches!(self, BoxStr | BoxCow) {
            Frame::with_storage(1, 1, &[48])?
        } else {
            Frame::independent()
        };
        let obj = super::super::super::typed_with_refs(
            &a.to_bytes(),
            &frame,
            name,
            &[],
            &layout(params, false, false, &Returns::OptionalError)?.0,
            |s| &tags[s].0,
            |s| if s == name { 1001 } else { tags[s].1 },
            &refs,
        )?;
        data::attach(obj, &meta, &sites, Some(&BTreeMap::new()), None)
    }
}
// Match the pinned fmt template encoding. An odd tag is a literal
// length, while a zero tag selects the terminated template stream.
fn estimate(a: &mut Asm64) -> Result<(), String> {
    check_template(a)?;
    a.movi(12, 1);
    a.shr(9, 4, 12);
    a.cmpi(4, 0);
    let literal = jump(a);
    a.movi(6, 0);
    let again = a.here();
    a.pread(4, 0, 1);
    a.movi(12, 1);
    a.padd(0, 0, 12);
    a.cmpi(4, 0);
    let end = jump(a);
    a.cmpi(4, 128);
    let short = jump(a);
    let marker = jump(a);
    a.pread(4, 0, 1);
    a.padd(0, 0, 12);
    a.pread(5, 0, 1);
    a.padd(0, 0, 12);
    a.movi(12, 8);
    a.shl(5, 5, 12);
    a.add(4, 4, 5);
    bind(a, short, Cond::Ult)?;
    a.add(9, 9, 4);
    a.padd(0, 0, 4);
    a.bcc(Cond::Al, again - a.here());
    bind(a, marker, Cond::Ugt)?;
    a.cmpi(4, 192);
    guard_view(a, Cond::Uge);
    a.cmpi(9, 0);
    let later = jump(a);
    a.movi(6, 1);
    bind(a, later, Cond::Ne)?;
    for (mask, n) in [(1, 4), (2, 2), (4, 2), (8, 2)] {
        a.movi(12, mask);
        a.and(5, 4, 12);
        a.cmpi(5, 0);
        let skip = jump(a);
        a.movi(12, n);
        a.padd(0, 0, 12);
        bind(a, skip, Cond::Eq)?
    }
    a.bcc(Cond::Al, again - a.here());
    bind(a, end, Cond::Eq)?;
    a.cmpi(6, 0);
    let double = jump(a);
    a.cmpi(9, 16);
    let large = jump(a);
    a.movi(9, 0);
    bind(a, large, Cond::Uge)?;
    bind(a, double, Cond::Eq)?;
    a.add(9, 9, 9);
    bind(a, literal, Cond::Ne)
}
impl CStringOp {
    pub fn emit_writer(
        self,
        name: &str,
        methods: &[(String, Vec<Option<Scalar>>, Returns)],
        params: &[Option<Scalar>],
        ret: &Returns,
    ) -> Result<Vec<u8>, String> {
        let mut a = Asm64::new();
        a.pframe(0);
        let inner = self == FormatString;
        let mut anchors = fallible::Anchors::default();
        anchors.data.string_writer = true;
        anchors.data.local.insert(0, (vec![0], None, false));
        // Preserve both protected arguments across the allocation service.
        a.plocal(10, 2);
        a.pstore(0, 10, 0);
        a.pstore(2, 10, 16);
        a.pstore(4, 10, 32);
        a.plocal(10, 3);
        a.pwrite(6, 10, 8);
        if inner {
            a.pmov(0, 2);
            a.pmov(2, 4);
            a.mov(4, 6);
            estimate(&mut a)?;
            a.cmpi(9, 0);
            let live = jump(&mut a);
            anchors.empty(&mut a);
            let end = jump(&mut a);
            bind(&mut a, live, Cond::Ne)?;
            a.mov(11, 9);
            a.movi(10, 1);
            request(&mut a, false);
            guard_view(&mut a, Cond::Eq);
            bind(&mut a, end, Cond::Al)?;
            a.pmov(2, 0);
            a.mov(8, 9);
            a.movi(9, 0);
            a.plocal(10, 2);
            a.pload(6, 10, 0);
            put_vec(&mut a, 32);
        }
        literal(&anchors.data, &mut a, &mut anchors.sites, 0, 0);
        a.pmov(2, 0);
        a.plocal(10, 2);
        a.pload(0, 10, 0);
        a.pload(4, 10, 16);
        a.pload(6, 10, 32);
        a.plocal(10, 3);
        let site = a.here() as u64 * 4;
        a.call(0);
        if inner {
            a.cmpi(0, 0);
            guard_view(&mut a, Cond::Eq);
            a.plocal(10, 2);
            a.pload(0, 10, 0)
        }
        done(&mut a);
        let mut tags = BTreeMap::new();
        let mut refs = vec![];
        for (s, p, r) in methods {
            let (args, _, _) = layout(p, false, false, r)?;
            tags.insert(s.as_str(), (args, r.tag()));
            refs.push(s.as_str());
        }
        if refs.len() != 4 || tags[refs[0]].0 != [1001, 1001, 1001, 1001, 1] {
            return Err("invalid Write methods".into());
        }
        let obj = super::super::super::typed_with_refs(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 16])?,
            name,
            &[(refs[0], site)],
            &layout(params, false, inner, ret)?.0,
            |s| &tags[s].0,
            |s| if s == name { ret.tag() } else { tags[s].1 },
            &refs[1..],
        )?;
        data::attach(
            obj,
            &anchors.data,
            &anchors.sites,
            Some(&BTreeMap::from([(site, 3)])),
            None,
        )
    }
}

// The optimized core body inlines both Argument::fmt calls. Decode the
// same stream once, with one typed dispatch site per callback signature.
// R2 is the template cursor. Argument indices count widened 32-byte rows.
pub(crate) fn inlined_write(
    name: &str,
    params: &[Option<Scalar>],
    ret: &Returns,
) -> Result<Vec<u8>, String> {
    let (tags, _, _) = layout(params, false, false, ret)?;
    if tags != [1001, 1001, 1001, 1001, 1] || ret.tag() != 1 {
        return Err("invalid format writer".into());
    }
    let mut code = Asm64::new();
    let a = &mut code;
    a.pframe(0);
    a.plocal(10, 2);
    a.pstore(0, 10, 32);
    a.pstore(2, 10, 48);
    a.pmov(0, 4);
    a.pmov(2, 6);
    a.parg(4, 4);
    check_template(a)?;
    a.plocal(10, 3);
    a.pstore(2, 10, 0);
    a.movi(8, 0);
    a.plocal(10, 4);
    a.pwrite(8, 10, 8);
    a.pmov(2, 0);
    a.cmpi(4, 0);
    let dynamic = jump(a);
    a.movi(12, 1);
    a.shr(4, 4, 12);
    let single = jump(a);
    bind(a, dynamic, Cond::Eq)?;
    let again = a.here();
    a.pread(4, 2, 1);
    a.movi(12, 1);
    a.padd(2, 2, 12);
    a.cmpi(4, 0);
    let ok = jump(a);
    a.cmpi(4, 128);
    let placeholder = jump(a);
    let short = jump(a);
    let take = |a: &mut Asm64, d: u8, n: i32| {
        a.pread(d, 2, 1);
        a.movi(12, 1);
        a.padd(2, 2, 12);
        for j in 1..n {
            a.pread(8, 2, 1);
            a.padd(2, 2, 12);
            a.movi(9, j * 8);
            a.shl(8, 8, 9);
            a.or(d, d, 8)
        }
    };
    take(a, 4, 2);
    bind(a, short, Cond::Ult)?;
    a.padd(6, 2, 4);
    a.plocal(10, 3);
    a.pstore(6, 10, 16);
    a.movi(6, 0);
    let piece = jump(a);
    bind(a, single, Cond::Al)?;
    a.movi(6, 1);
    bind(a, piece, Cond::Al)?;
    a.plocal(10, 5);
    a.pwrite(6, 10, 8);
    a.plocal(10, 2);
    a.pload(0, 10, 32);
    a.pload(8, 10, 48);
    a.pload(8, 8, 32);
    a.movi(10, 0);
    a.movi(11, 0);
    let writer = a.here() as u64 * 4;
    a.pcall();
    a.cmpi(0, 0);
    let failed = jump(a);
    a.plocal(10, 5);
    a.pread(6, 10, 8);
    a.cmpi(6, 0);
    let only = jump(a);
    a.plocal(10, 3);
    a.pload(2, 10, 16);
    a.bcc(Cond::Al, again - a.here());
    bind(a, placeholder, Cond::Ugt)?;
    a.cmpi(4, 192);
    guard_view(a, Cond::Uge);
    a.plocal(10, 2);
    at(a, 6, 10, 16);
    alu::constant(a, 0, 0x60000020);
    a.pwrite(0, 6, 8);
    for (mask, off, n) in [(1, 16, 4), (2, 20, 2), (4, 22, 2), (8, 0, 2)] {
        a.movi(12, mask);
        a.and(8, 4, 12);
        a.cmpi(8, 0);
        let skip = jump(a);
        take(a, 0, n);
        if mask == 8 {
            a.plocal(6, 4);
            a.pwrite(0, 6, 8)
        } else {
            a.plocal(10, 2);
            at(a, 6, 10, off);
            a.pwrite(0, 6, n as u64)
        }
        bind(a, skip, Cond::Eq)?;
    }
    a.plocal(10, 3);
    a.pstore(2, 10, 16);
    let argument = |a: &mut Asm64| {
        a.plocal(10, 3);
        a.pload(0, 10, 0);
        a.movi(12, 5);
        a.shl(8, 8, 12);
        a.padd(0, 0, 8);
    };
    for (mask, off) in [(16, 20), (32, 22)] {
        a.movi(12, mask);
        a.and(8, 4, 12);
        a.cmpi(8, 0);
        let skip = jump(a);
        a.plocal(10, 2);
        at(a, 6, 10, off);
        a.pread(8, 6, 2);
        argument(a);
        a.pload(2, 0, 0);
        a.or(8, 2, 3);
        a.cmpi(8, 0);
        guard_view(a, Cond::Eq);
        at(a, 2, 0, 16);
        a.pread(8, 2, 2);
        a.pwrite(8, 6, 2);
        bind(a, skip, Cond::Eq)?;
    }
    a.plocal(10, 4);
    a.pread(8, 10, 8);
    a.movi(12, 1);
    a.add(9, 8, 12);
    a.pwrite(9, 10, 8);
    argument(a);
    a.plocal(2, 2);
    let method = super::super::call_formatter(a);
    a.cmpi(0, 0);
    a.plocal(10, 3);
    a.pload(2, 10, 16);
    a.bcc(Cond::Eq, again - a.here());
    let error = jump(a);
    bind(a, ok, Cond::Eq)?;
    a.movi(0, 0);
    bind(a, only, Cond::Ne)?;
    bind(a, failed, Cond::Ne)?;
    bind(a, error, Cond::Al)?;
    done(a);
    let obj = typed_calls(
        &code.to_bytes(),
        &Frame::with_storage(1, 1, &[64, 32, 16, 16])?,
        name,
        &[],
        &tags,
        |_| &[],
        |_| 1,
    )?;
    data::attach_writer(
        obj,
        &super::super::Data::default(),
        &[],
        Some(&BTreeMap::new()),
        Some((method, 1001)),
        &[writer],
    )
}
