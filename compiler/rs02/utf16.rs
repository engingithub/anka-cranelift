//! Protected DecodeUtf16 state, its pinned String folds and residuals.
use super::*;
#[derive(Debug, Clone, Copy)]
pub enum Utf16Op {
    Wide,
    DecodeSlice {
        big: bool,
        strict: bool,
        bytes: bool,
    },
    Residual,
    Output,
    MapError,
    Capture,
    PushChar {
        captured: bool,
    },
    Push {
        strict: bool,
    },
    Next {
        big: bool,
    },
    Hint {
        shunt: bool,
    },
    Move {
        shunt: bool,
    },
    Collect {
        big: bool,
        shunt: bool,
        strict: bool,
        factory: bool,
    },
    Append {
        big: bool,
        shunt: bool,
        reverse: bool,
    },
    TryFold {
        big: bool,
    },
}
use Utf16Op::*;
use fallible::{Anchors, bind, done, jump, release, request};

fn addr(a: &mut Asm64, d: u8, s: u8, n: i32) {
    a.movi(12, n);
    a.padd(d, s, 12)
}

// R6 is the descriptor. Iter stores a rebased, authenticated pointer
// and a remaining count in elements. GenericShunt has one more tag.
fn state(a: &mut Asm64, shunt: bool) {
    let delta = if shunt { 8 } else { 0 };
    addr(a, 10, 6, 8 + delta);
    a.pread(8, 10, 8);
    addr(a, 10, 6, 16 + delta);
    a.pread(9, 10, 4);
    a.movi(12, 65535);
    a.and(10, 9, 12);
    a.cmpi(10, 1);
    guard_view(a, Cond::Ule);
    // Check before scaling. A wrapped displacement could pass PADD.
    a.movi(12, 62);
    a.shr(11, 8, 12);
    a.cmpi(11, 0);
    guard_view(a, Cond::Eq);
    a.pload(2, 6, if shunt { 48 } else { 32 });
    a.add(12, 8, 8);
    a.padd(10, 2, 12);
}
fn hint(a: &mut Asm64, shunt: bool) -> Result<(), String> {
    a.pmov(6, 2);
    bounds(a, shunt)?;
    a.pwrite(10, 0, 8);
    addr(a, 2, 0, 8);
    a.movi(11, 1);
    a.pwrite(11, 2, 8);
    addr(a, 2, 0, 16);
    a.pwrite(8, 2, 8);
    done(a);
    Ok(())
}
// Return lower and upper counts in R10 and R8.
fn bounds(a: &mut Asm64, shunt: bool) -> Result<(), String> {
    state(a, shunt);
    // low=ceil(count/2), high=count. A buffered high surrogate
    // may pair with the first remaining unit, so need not add to low.
    a.movi(12, 1);
    a.add(10, 8, 12);
    a.shr(10, 10, 12);
    a.and(11, 9, 12);
    a.cmpi(11, 0);
    let empty = jump(a);
    a.add(8, 8, 12);
    a.movi(12, 16);
    a.shr(9, 9, 12);
    a.cmpi(8, 1);
    let eof = jump(a);
    a.cmpi(9, 0xd800);
    let bmp = jump(a);
    a.cmpi(9, 0xdfff);
    let maybe = jump(a);
    bind(a, eof, Cond::Eq)?;
    bind(a, bmp, Cond::Ult)?;
    a.movi(12, 1);
    a.add(10, 10, 12);
    bind(a, maybe, Cond::Ule)?;
    bind(a, empty, Cond::Eq)?;
    if shunt {
        a.movi(10, 0);
        a.pload(2, 6, 32);
        a.pread(11, 2, 2);
        a.cmpi(11, 0);
        a.bcc(Cond::Eq, 2);
        a.movi(8, 0);
    }
    Ok(())
}
fn take(a: &mut Asm64, r: u8, big: bool) {
    // Byte slices can start unaligned and straddle a page.
    a.pread(r, 2, 1);
    addr(a, 0, 2, 1);
    a.pread(0, 0, 1);
    a.movi(12, 8);
    let hi = if big { r } else { 0 };
    a.shl(hi, hi, 12);
    a.or(r, r, 0);
    addr(a, 2, 2, 2);
    a.movi(12, 1);
    a.sub(8, 8, 12);
}

// Consume one item. R10 carries a scalar or the original unpaired
// unit, R11 distinguishes them. Return the branch for exhaustion.
fn decode(a: &mut Asm64, big: bool, shunt: bool) -> Result<i32, String> {
    state(a, shunt);
    a.movi(12, 1);
    a.and(10, 9, 12);
    a.cmpi(10, 0);
    let buffered = jump(a);
    a.cmpi(8, 0);
    let end = jump(a);
    take(a, 10, big);
    let got = jump(a);
    bind(a, buffered, Cond::Ne)?;
    a.movi(12, 16);
    a.shr(10, 9, 12);
    bind(a, got, Cond::Al)?;
    a.movi(9, 0);
    a.cmpi(10, 0xd800);
    let plain = jump(a);
    a.cmpi(10, 0xdfff);
    let high = jump(a);
    a.cmpi(10, 0xdc00);
    let lone = jump(a);
    a.cmpi(8, 0);
    let short = jump(a);
    take(a, 11, big);
    a.cmpi(11, 0xdc00);
    let low = jump(a);
    a.cmpi(11, 0xdfff);
    let over = jump(a);
    a.movi(12, 1023);
    a.and(10, 10, 12);
    a.and(11, 11, 12);
    a.movi(12, 10);
    a.shl(10, 10, 12);
    a.or(10, 10, 11);
    a.movi(12, 65536);
    a.add(10, 10, 12);
    bind(a, plain, Cond::Ult)?;
    bind(a, high, Cond::Ugt)?;
    a.movi(11, 0);
    let ok = jump(a);
    bind(a, low, Cond::Ult)?;
    bind(a, over, Cond::Ugt)?;
    a.movi(12, 16);
    a.shl(9, 11, 12);
    a.movi(12, 1);
    a.or(9, 9, 12);
    bind(a, lone, Cond::Uge)?;
    bind(a, short, Cond::Eq)?;
    a.movi(11, 1);
    bind(a, ok, Cond::Al)?;
    a.pstore(2, 6, if shunt { 48 } else { 32 });
    addr(a, 2, 6, if shunt { 16 } else { 8 });
    a.pwrite(8, 2, 8);
    addr(a, 2, 2, 8);
    a.pwrite(9, 2, 4);
    Ok(end)
}
fn next(a: &mut Asm64, big: bool) -> Result<(), String> {
    a.pmov(6, 0);
    let end = decode(a, big, false)?;
    // Option<Result<char,E>> is one cast word. None uses tag 2.
    a.movi(12, 32);
    a.cmpi(11, 0);
    a.bcc(Cond::Eq, 2);
    a.movi(12, 16);
    a.shl(0, 10, 12);
    a.or(0, 0, 11);
    done(a);
    bind(a, end, Cond::Eq)?;
    a.movi(0, 2);
    done(a);
    Ok(())
}
fn move_state(a: &mut Asm64, shunt: bool) {
    if shunt {
        a.pload(4, 2, 32);
        a.pstore(4, 0, 32)
    }
    let tag = if shunt { 48 } else { 32 };
    a.pload(4, 2, tag);
    a.pstore(4, 0, tag);
    let start = if shunt { 8 } else { 0 };
    for i in [0, 8, 16] {
        let width = if i == 16 { 4 } else { 8 };
        addr(a, 4, 2, start + i);
        a.pread(8, 4, width);
        addr(a, 4, 0, start + i);
        a.pwrite(8, 4, width)
    }
    done(a)
}
// R10 is the requested additional byte count. R9 receives the old length.
// R4 is a String record. The global heap service replaces the entire
// backing object. Keep the descriptor, scalar and byte length live
// independently, never a cursor into the old object across the trap.
pub(super) fn reserve_bytes(a: &mut Asm64, overwrite: bool) -> Result<(), String> {
    addr(a, 2, 4, 16);
    a.pread(9, 2, 8);
    a.pread(11, 4, 8);
    a.cmp(9, 11);
    guard_view(a, Cond::Ule);
    // clone_from starts at zero but leaves the old length intact
    // until the replacement request and byte copy have succeeded.
    if overwrite {
        a.movi(9, 0)
    }
    a.add(10, 9, 10);
    a.cmpi(10, 0);
    guard_view(a, Cond::Ge);
    a.cmp(10, 11);
    let enough = jump(a);
    a.plocal(2, 2);
    a.pstore(4, 2, 0);
    a.cmpi(11, 0);
    let fresh = jump(a);
    a.pload(2, 4, 32);
    a.mov(4, 11);
    a.add(11, 11, 11);
    a.cmpi(11, 0);
    guard_view(a, Cond::Ge);
    a.cmp(11, 10);
    a.bcc(Cond::Uge, 2);
    a.mov(11, 10);
    a.cmpi(11, 8);
    a.bcc(Cond::Uge, 2);
    a.movi(11, 8);
    a.movi(10, 1);
    request(a, true);
    let reply = jump(a);
    bind(a, fresh, Cond::Eq)?;
    a.mov(11, 10);
    a.cmpi(11, 8);
    a.bcc(Cond::Uge, 2);
    a.movi(11, 8);
    a.movi(10, 1);
    request(a, false);
    bind(a, reply, Cond::Al)?;
    guard_view(a, Cond::Eq);
    a.plocal(2, 2);
    a.pload(4, 2, 0);
    a.pstore(0, 4, 32);
    a.pwrite(11, 4, 8);
    bind(a, enough, Cond::Ule)?;
    Ok(())
}
pub(super) fn push(a: &mut Asm64) -> Result<(), String> {
    push_code_point(a, false)
}
pub(super) fn push_code_point(a: &mut Asm64, wtf: bool) -> Result<(), String> {
    a.mov(8, 10);
    alu::constant(a, 12, 0x10ffff);
    a.cmp(8, 12);
    guard_view(a, Cond::Ule);
    if !wtf {
        a.cmpi(8, 0xd800);
        let bmp = jump(a);
        a.cmpi(8, 0xdfff);
        guard_view(a, Cond::Ugt);
        bind(a, bmp, Cond::Ult)?;
    }
    a.movi(10, 1);
    for (i, v) in [128, 2048, 65536].into_iter().enumerate() {
        a.cmpi(8, v);
        a.bcc(Cond::Ult, 2);
        a.movi(10, i as i32 + 2)
    }
    reserve_bytes(a, false)?;
    a.pload(2, 4, 32);
    a.padd(2, 2, 9);
    let mut ends = vec![];
    for (bytes, limit, lead) in [(1, 128, 0), (2, 2048, 192), (3, 65536, 224), (4, 0, 240)] {
        let longer = (limit != 0).then(|| {
            a.cmpi(8, limit);
            jump(a)
        });
        addr(a, 0, 2, bytes);
        for i in 0..bytes {
            a.movi(12, 6 * (bytes - i - 1));
            a.shr(10, 8, 12);
            if i > 0 {
                a.movi(12, 63);
                a.and(10, 10, 12)
            }
            a.movi(12, if i == 0 { lead } else { 128 });
            a.or(10, 10, 12);
            a.pwrite(10, 2, 1);
            addr(a, 2, 2, 1)
        }
        a.movi(12, bytes);
        a.add(9, 9, 12);
        ends.push(jump(a));
        if let Some(site) = longer {
            bind(a, site, Cond::Uge)?
        }
    }
    for site in ends {
        bind(a, site, Cond::Al)?
    }
    addr(a, 2, 4, 16);
    a.pwrite(9, 2, 8);
    Ok(())
}
fn init(a: &mut Asm64, anchors: &mut Anchors) {
    anchors.empty(a);
    a.pstore(0, 4, 32);
    a.movi(8, 0);
    a.pwrite(8, 4, 8);
    addr(a, 2, 4, 16);
    a.pwrite(8, 2, 8)
}
// The pinned String result uses the high bit of Cap as the Err
// niche. Canonicalize the inactive cell to an empty literal before
// transporting it in a protected Vec record.
fn failure(a: &mut Asm64, anchors: &mut Anchors) {
    init(a, anchors);
    alu::constant(a, 8, i64::MIN);
    a.pwrite(8, 4, 8);
    addr(a, 2, 4, 8);
    a.pwrite(10, 2, 8);
    done(a)
}
fn residual(a: &mut Asm64) {
    a.movi(8, 1);
    a.pwrite(8, 2, 2);
    addr(a, 2, 2, 2);
    a.pwrite(10, 2, 2);
    a.movi(0, 1);
    done(a)
}
fn fold(a: &mut Asm64, op: Utf16Op, anchors: &mut Anchors) -> Result<(), String> {
    let (big, shunt, strict) = match op {
        Wide => {
            check_span(a, 2, 2);
            a.plocal(6, 3);
            a.pstore(2, 6, 32);
            a.mov(8, 4);
            a.pmov(4, 0);
            addr(a, 2, 6, 8);
            a.pwrite(8, 2, 8);
            addr(a, 2, 6, 16);
            a.movi(9, 0);
            a.pwrite(9, 2, 4);
            addr(a, 2, 4, 24);
            a.movi(9, 1);
            a.pwrite(9, 2, 1);
            init(a, anchors);
            (false, false, false)
        }
        DecodeSlice { big, strict, bytes } => {
            // Reuse the decoder with a private cursor. The last byte
            // of an odd input is an error or a final replacement.
            check_span(a, 2, if bytes { 1 } else { 2 });
            a.plocal(6, 3);
            a.pstore(2, 6, 32);
            a.mov(8, 4);
            a.pmov(4, 0);
            if bytes {
                a.movi(12, 1);
                a.and(10, 8, 12);
                a.shr(8, 8, 12);
                addr(a, 2, 6, 24);
                a.pwrite(10, 2, 8);
                if strict {
                    a.cmpi(10, 0);
                    let even = jump(a);
                    a.movi(10, 0);
                    failure(a, anchors);
                    bind(a, even, Cond::Eq)?;
                }
            }
            addr(a, 2, 6, 8);
            a.pwrite(8, 2, 8);
            addr(a, 2, 6, 16);
            a.movi(9, 0);
            a.pwrite(9, 2, 4);
            init(a, anchors);
            (big, false, strict)
        }
        Collect {
            big,
            shunt,
            strict,
            factory,
        } => {
            a.pmov(6, if factory { 4 } else { 2 });
            a.pmov(4, 0);
            init(a, anchors);
            (big, shunt, strict)
        }
        Append {
            big,
            shunt,
            reverse,
        } => {
            a.pmov(6, if reverse { 2 } else { 0 });
            a.pmov(4, if reverse { 0 } else { 2 });
            (big, shunt, false)
        }
        TryFold { big } => {
            // Capture (&mut wrapped push, &mut residual).
            a.pmov(6, 0);
            a.plocal(0, 3);
            a.pstore(4, 0, 0);
            a.pload(4, 2, 16);
            (big, false, false)
        }
        _ => unreachable!(),
    };
    // Extend<char> reserves the iterator lower bound before for_each.
    // GenericShunt reports zero. Direct folds skip the reservation.
    if matches!(
        op,
        Collect {
            strict: false,
            shunt: false,
            ..
        } | Append {
            reverse: true,
            shunt: false,
            ..
        }
    ) {
        bounds(a, false)?;
        reserve_bytes(a, false)?;
    }
    let again = a.here();
    let end = decode(a, big, shunt)?;
    a.cmpi(11, 0);
    let valid = jump(a);
    let mut stop = None;
    if strict {
        // The partially built String is owned by try_process.
        a.pread(8, 4, 8);
        a.cmpi(8, 0);
        let empty = jump(a);
        // SYS_FREE clears R4:R5. Retire the backing before publishing Err.
        a.pmov(6, 4);
        a.pload(2, 4, 32);
        release(a);
        a.pmov(4, 6);
        bind(a, empty, Cond::Eq)?;
        failure(a, anchors)
    } else if shunt {
        a.pload(2, 6, 32);
        a.movi(8, 1);
        a.pwrite(8, 2, 2);
        addr(a, 2, 2, 2);
        a.pwrite(10, 2, 2);
        stop = Some(jump(a))
    } else if matches!(op, Wide) {
        addr(a, 2, 4, 24);
        a.movi(12, 0);
        a.pwrite(12, 2, 1)
    } else if matches!(op, TryFold { .. }) {
        a.plocal(2, 3);
        a.pload(2, 2, 0);
        residual(a)
    } else {
        a.movi(10, 0xfffd)
    }
    bind(a, valid, Cond::Eq)?;
    push_code_point(a, matches!(op, Wide))?;
    a.bcc(Cond::Al, again - a.here());
    if let Some(site) = stop {
        bind(a, site, Cond::Al)?
    }
    bind(a, end, Cond::Eq)?;
    if matches!(
        op,
        DecodeSlice {
            strict: false,
            bytes: true,
            ..
        }
    ) {
        addr(a, 2, 6, 24);
        a.pread(8, 2, 8);
        a.cmpi(8, 0);
        let even = jump(a);
        a.movi(10, 0xfffd);
        push(a)?;
        bind(a, even, Cond::Eq)?;
    }
    a.movi(0, 0);
    done(a);
    Ok(())
}
impl Utf16Op {
    pub fn emit(
        self,
        name: &str,
        params: &[Option<Scalar>],
        ret: &Returns,
        hidden: bool,
        tc144: bool,
    ) -> Result<Vec<u8>, String> {
        let (tags, _, _) = layout(params, hidden, indirect_result(ret), ret)?;
        let mut anchors = Anchors::default();
        let mut code = Asm64::new();
        let a = &mut code;
        a.pframe(0);
        match self {
            Next { big } => next(a, big)?,
            Hint { shunt } => hint(a, shunt)?,
            Move { shunt } => move_state(a, shunt),
            Output | MapError => {
                a.pread(8, 2, 8);
                a.cmpi(8, 0);
                let ok = jump(a);
                if matches!(self, MapError) {
                    a.pmov(4, 0);
                    a.movi(10, 0);
                    failure(a, &mut anchors)
                } else {
                    guard_view(a, Cond::Ge)
                }
                bind(a, ok, Cond::Ge)?;
                a.pload(4, 2, 32);
                a.pstore(4, 0, 32);
                a.pwrite(8, 0, 8);
                addr(a, 2, 2, 16);
                a.pread(8, 2, 8);
                addr(a, 0, 0, 16);
                a.pwrite(8, 0, 8);
                done(a)
            }
            Residual => {
                a.pmov(4, 0);
                a.mov(10, 2);
                failure(a, &mut anchors)
            }
            Capture => {
                a.pmov(0, 0);
                done(a)
            }
            PushChar { captured } => {
                if captured {
                    a.pload(4, 0, 16)
                } else {
                    a.pmov(4, 0)
                }
                a.mov(10, 2);
                push(a)?;
                done(a)
            }
            Push { strict } => {
                a.movi(12, 65535);
                a.and(10, 2, 12);
                a.cmpi(10, 1);
                guard_view(a, Cond::Ule);
                a.movi(12, 32);
                a.shr(10, 2, 12);
                a.movi(12, 65535);
                a.and(11, 2, 12);
                a.cmpi(11, 0);
                let ok = jump(a);
                if strict {
                    a.movi(12, 16);
                    a.shr(10, 2, 12);
                    a.movi(12, 65535);
                    a.and(10, 10, 12);
                    a.pload(2, 0, 32);
                    residual(a)
                } else {
                    a.movi(10, 0xfffd)
                }
                bind(a, ok, Cond::Eq)?;
                a.pload(4, 0, 16);
                if strict {
                    a.pload(4, 4, 16)
                }
                push(a)?;
                a.movi(0, 0);
                done(a)
            }
            _ => fold(a, self, &mut anchors)?,
        }
        let frame = match self {
            Wide | DecodeSlice { .. } => Frame::with_storage(1, 1, &[16, 48])?,
            TryFold { .. } => Frame::with_storage(1, 1, &[16, 16])?,
            Append { .. } | Collect { .. } | Push { .. } | PushChar { .. } => {
                Frame::with_storage(1, 1, &[16])?
            }
            _ => Frame::independent(),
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
        let packets = BTreeMap::new();
        data::attach(
            obj,
            &anchors.data,
            &anchors.sites,
            tc144.then_some(&packets),
            None,
        )
    }
}
