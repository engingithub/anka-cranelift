//! Fallible Global allocation. Errors never expose an inactive pointer.
use super::*;
use anka::anka64::os::{SYS_ALLOC_LAYOUT, SYS_FREE, SYS_REALLOC};

#[derive(Clone, Copy, Debug)]
pub enum AllocOp {
    Bytes(super::bytes::ByteOp),
    RcLayout,
    RcSize,
    RcAlign,
    RcAllocate,
    RcCopy,
    RcAttach,
    RcTail,
    RcBorrow,
    RcRecover,
    RcInner,
    Downgrade,
    Upgrade,
    WeakRelease,
    StrongRelease,
    CheckedIncrement,
    NewArc,
    InitArc,
    UnwrapArc,
    AbortRc,
    MapError,
    PassSlice,
    PassThin,
    PassRecord,
    FailSlice,
    FailRc,
    FailRecord,
    UniqueBytes,
    DanglingBytes,
    Project,
    MakeSlice,
    SliceLength,
    UnwrapRc,
    CloneBytes,
    Exchange,
    Allocate,
    Replace {
        shrink: bool,
    },
    RcAlloc {
        fallible: bool,
    },
    TryBox {
        bytes: u32,
        align: u32,
    },
    EnsureInit,
    CowChar,
    ClearParent {
        tags: [i32; 2],
    },
    SetParent {
        tags: [i32; 2],
        at: u32,
    },
    KeyValue {
        len: u32,
        count: u32,
        arrays: [(u32, u32, [u32; 2]); 2],
    },
    EmptyUnit,
    StringSlot(bool),
    ReplacePointer,
    TryAllocate,
    Set,
    Finish,
    Shrink,
    Reserve {
        vec: bool,
        erased: bool,
        exact: bool,
    },
}
use AllocOp::*;

pub(super) fn jump(a: &mut Asm64) -> i32 {
    let site = a.here();
    a.bcc(Cond::Al, 0);
    site
}
pub(super) fn bind(a: &mut Asm64, site: i32, cond: Cond) -> Result<(), String> {
    let end = a.here();
    patch(a, site, cond, end)
}
pub(super) fn done(a: &mut Asm64) {
    a.punframe();
    a.ret()
}

// Result<NonNull<[u8]>, AllocError> uses the existing nullable slice
// convention. Never put an untagged failure in a protected spill.
fn fail_slice(a: &mut Asm64) {
    for r in 0..4 {
        a.movi(r, 0)
    }
    done(a)
}
fn success(a: &mut Asm64, n: u8) {
    a.mov(2, n);
    a.movi(3, 1);
    done(a)
}

// All indirect results have tag at 0, active payload words at 8/16,
// and an out-of-line pointer cell at 32, accessed only for Ok.
fn payload(a: &mut Asm64, base: u8, err: bool, x: u8, y: u8) {
    a.movi(12, i32::from(err));
    a.pwrite(12, base, 8);
    a.movi(12, 8);
    a.padd(4, base, 12);
    a.pwrite(x, 4, 8);
    a.padd(4, 4, 12);
    a.pwrite(y, 4, 8);
    done(a);
}
fn pair(a: &mut Asm64, base: u8) {
    a.pread(10, base, 8);
    a.movi(12, 8);
    a.padd(4, base, 12);
    a.pread(11, 4, 8);
}
fn map_error(a: &mut Asm64) -> Result<(), String> {
    // R2:R3, R4, R5 = base, byte count, presence. R6:R7 is
    // the captured &Layout, which is not read on success.
    a.cmpi(5, 1);
    guard_view(a, Cond::Ule);
    let absent = jump(a);
    check_span(a, 2, 1);
    a.pstore(2, 0, 32);
    a.mov(10, 4);
    payload(a, 0, false, 10, 10);
    bind(a, absent, Cond::Ne)?;
    pair(a, 6);
    payload(a, 0, true, 10, 11);
    Ok(())
}
fn forward(a: &mut Asm64, unwrap: bool) -> Result<(), String> {
    let src = if unwrap { 0 } else { 2 };
    a.pread(8, src, 8);
    a.cmpi(8, 1);
    guard_view(a, Cond::Ule);
    a.movi(12, 8);
    a.padd(4, src, 12);
    pair(a, 4);
    a.cmpi(8, 0);
    if unwrap {
        guard_view(a, Cond::Eq);
        a.pload(0, src, 32);
        a.mov(2, 11);
        done(a)
    } else {
        let err = jump(a);
        a.pload(6, src, 32);
        a.pstore(6, 0, 32);
        bind(a, err, Cond::Ne)?;
        a.cmpi(8, 1);
        let ok = jump(a);
        payload(a, 0, true, 10, 11);
        bind(a, ok, Cond::Ne)?;
        payload(a, 0, false, 10, 11)
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Anchors {
    pub(super) data: super::super::Data,
    pub(super) sites: Vec<(u64, u32)>,
}
impl Anchors {
    pub(super) fn empty(&mut self, a: &mut Asm64) {
        // An empty String must never point inside a method table.
        // Reserve literal zero for the table in constructors that have one.
        let anchor = u32::from(self.data.error_table || self.data.string_writer);
        self.data
            .local
            .entry(anchor)
            .or_insert_with(|| (vec![0; 16], None, false));
        literal(&self.data, a, &mut self.sites, anchor, 0);
        a.movi(12, 16);
        a.padd(0, 0, 12);
    }
}

// The allocation request is (new bytes, old capability, old bytes,
// alignment). SYS_REALLOC reserves a distinct object and closes the
// old identity on commit, even if both requests fit on one page.
// The service zeroes the new extent beyond the retained prefix.
pub(super) fn request(a: &mut Asm64, replace: bool) {
    a.movi(
        0,
        if replace {
            SYS_REALLOC
        } else {
            SYS_ALLOC_LAYOUT
        } as i32,
    );
    a.mov(1, 11);
    if !replace {
        for r in 2..5 {
            a.movi(r, 0)
        }
    }
    a.mov(5, 10);
    a.trap(0);
    // Only resource refusal is recoverable. An invalid old capability
    // or mismatched layout is a contract violation.
    a.cmpi(2, 1);
    guard_view(a, Cond::Ule);
    a.cmpi(2, 0);
}
pub(super) fn release(a: &mut Asm64) {
    a.movi(0, SYS_FREE as i32);
    for i in [1, 4, 5] {
        a.movi(i, 0)
    }
    a.trap(0);
}
fn global(a: &mut Asm64, op: AllocOp, first: u8, anchors: &mut Anchors) -> Result<(), String> {
    match op {
        Exchange => {
            a.mov(10, 1);
            a.mov(11, 0)
        }
        Allocate => {
            a.mov(10, first);
            a.mov(11, first + 1)
        }
        CloneBytes => {
            check_span(a, 0, 1);
            a.pmov(6, 0);
            a.movi(10, 1);
            a.mov(11, 2)
        }
        Replace { shrink } => {
            a.mov(10, 6);
            a.mov(11, 7);
            a.cmp(11, 5);
            guard_view(a, if shrink { Cond::Ule } else { Cond::Uge });
            a.cmpi(5, 0);
            let fresh = jump(a);
            if shrink {
                a.cmpi(11, 0);
                let live = jump(a);
                release(a);
                anchors.empty(a);
                success(a, 11);
                bind(a, live, Cond::Ne)?;
            }
            // The private replacement service requires identical alignments.
            // Refuse a realignment without consuming the old allocation.
            a.cmp(4, 10);
            let aligned = jump(a);
            fail_slice(a);
            bind(a, aligned, Cond::Eq)?;
            a.mov(4, 5);
            request(a, true);
            let failed = jump(a);
            success(a, 11);
            bind(a, failed, Cond::Ne)?;
            fail_slice(a);
            bind(a, fresh, Cond::Eq)?;
        }
        _ => unreachable!(),
    }
    a.cmpi(11, 0);
    let nonempty = jump(a);
    anchors.empty(a);
    if matches!(op, Exchange) {
        done(a)
    } else {
        success(a, 11)
    }
    bind(a, nonempty, Cond::Ne)?;
    request(a, false);
    if matches!(op, Exchange) {
        guard_view(a, Cond::Eq);
        done(a);
        return Ok(());
    }
    let ok = jump(a);
    fail_slice(a);
    bind(a, ok, Cond::Eq)?;
    if matches!(op, CloneBytes) {
        a.padd(2, 0, 11);
        a.pmov(2, 0);
        a.pmov(4, 6);
        a.pmov(6, 0);
        a.mov(1, 11);
        copy_bytes(a);
        a.pmov(0, 2)
    }
    success(a, 11);
    Ok(())
}

// Only the pinned Rc<[u8]> closure pair is admitted. The slice length
// is captured by reference. Two Cell<usize> counts precede the tail.
fn rc_alloc(a: &mut Asm64, fallible: bool) -> Result<(), String> {
    let r = if fallible { 2 } else { 0 };
    if fallible {
        a.pmov(6, 0)
    }
    a.cmpi(r, 1);
    guard_view(a, Cond::Eq);
    a.pread(8, r + 2, 8);
    a.cmp(8, r + 1);
    guard_view(a, Cond::Eq);
    rc_block(a, fallible)?;
    if fallible {
        a.pstore(0, 6, 32);
        payload(a, 6, false, 11, 8)
    } else {
        a.mov(2, 8);
        done(a)
    }
    Ok(())
}
// R8 holds the logical byte count. Two usize counts precede the
// payload. Round up to alignment without overflowing isize.
fn rc_size(a: &mut Asm64) {
    alu::constant(a, 12, i64::MAX - 23);
    a.cmp(8, 12);
    guard_view(a, Cond::Ule);
    a.movi(11, 23);
    a.add(11, 11, 8);
    a.movi(12, -8);
    a.and(11, 11, 12);
}

fn rc_bytes(a: &mut Asm64, op: AllocOp) -> Result<(), String> {
    match op {
        RcSize | RcAlign | RcLayout => {
            // Raw layout queries depend only on metadata, not live backing.
            if matches!(op, RcAlign) {
                a.movi(0, 8)
            } else {
                a.mov(8, 2);
                rc_size(a);
                if matches!(op, RcSize) {
                    a.mov(0, 11)
                } else {
                    a.movi(0, 8);
                    a.mov(1, 11)
                }
            }
        }
        RcAllocate | RcCopy => {
            if matches!(op, RcCopy) {
                check_span(a, 0, 1);
                a.pmov(6, 0);
                a.mov(8, 2)
            } else {
                a.mov(8, 0)
            }
            rc_block(a, false)?;
            if matches!(op, RcCopy) {
                a.cmpi(8, 0);
                let empty = jump(a);
                a.pmov(2, 0);
                a.pmov(4, 6);
                a.movi(12, 16);
                a.padd(6, 0, 12);
                a.mov(1, 8);
                copy_bytes(a);
                a.pmov(0, 2);
                bind(a, empty, Cond::Eq)?;
            }
            a.mov(2, 8);
        }
        RcAttach => {
            // The allocator's closure only combines the allocation with
            // its captured length. Its caller initializes the counts.
            a.pread(8, 0, 8);
            a.pmov(0, 2);
            a.mov(2, 8)
        }
        RcTail | RcBorrow | RcRecover | RcInner => {
            if matches!(op, RcBorrow) {
                a.movi(12, 8);
                a.padd(4, 0, 12);
                a.pread(2, 4, 8);
                a.pload(0, 0, 16)
            }
            if matches!(op, RcRecover) {
                a.movi(12, -16);
                a.padd(0, 0, 12)
            }
            a.mov(8, 2);
            rc_size(a);
            a.padd(4, 0, 11);
            if matches!(op, RcTail | RcBorrow) {
                a.movi(12, 16);
                a.padd(0, 0, 12)
            }
        }
        _ => unreachable!(),
    }
    done(a);
    Ok(())
}

// R6 retains either the fallible result descriptor or a copy source.
fn rc_block(a: &mut Asm64, fallible: bool) -> Result<(), String> {
    rc_size(a);
    a.movi(10, 8);
    request(a, false);
    if fallible {
        let ok = jump(a);
        a.movi(10, 0);
        payload(a, 6, true, 10, 10);
        bind(a, ok, Cond::Eq)?
    } else {
        guard_view(a, Cond::Eq)
    }
    init_counts(a);
    Ok(())
}
fn init_counts(a: &mut Asm64) {
    a.movi(4, 1);
    a.pwrite(4, 0, 8);
    a.movi(12, 8);
    a.padd(2, 0, 12);
    a.pwrite(4, 2, 8);
}
// The pinned Result<(),TryReserveError> uses 0 for CapacityOverflow,
// a valid alignment and byte size for AllocError, and the first value
// beyond Alignment's valid range for Ok(()).
fn unit_ok(a: &mut Asm64) {
    alu::constant(a, 0, i64::MIN + 1);
    a.movi(1, 0);
    done(a)
}
fn capacity_error(a: &mut Asm64, indirect: bool) {
    if indirect {
        a.movi(10, 0);
        payload(a, 6, true, 10, 10)
    } else {
        a.movi(0, 0);
        a.movi(1, 0);
        done(a)
    }
}
fn publish(a: &mut Asm64, op: AllocOp, offset: i32) {
    match op {
        TryAllocate => {
            a.pstore(0, 6, 32);
            payload(a, 6, false, 8, 11)
        }
        Finish => {
            a.pstore(0, 6, 32);
            payload(a, 6, false, 11, 11)
        }
        _ => {
            // R6 still names the descriptor, never the retired backing.
            a.pstore(0, 6, offset);
            a.pwrite(8, 6, 8);
            unit_ok(a)
        }
    }
}

// R6 holds either &mut RawVec/Vec or the independent indirect result.
// R8 = proposed element capacity, R9 = old capacity, R10 = alignment,
// R11 = requested bytes. Only the successful path mutates the owner.
pub(super) fn buffer(
    a: &mut Asm64,
    op: AllocOp,
    anchors: &mut Anchors,
    infallible: bool,
    vec_shrink: bool,
) -> Result<(), String> {
    let indirect = matches!(op, TryAllocate | Finish);
    let off = if vec_shrink || matches!(op, Reserve { vec: true, .. }) {
        32
    } else {
        16
    };
    if matches!(op, Finish) {
        a.mov(11, 6)
    }
    a.pmov(6, 0);
    match op {
        Reserve { vec, erased, exact } => {
            a.pread(9, 6, 8);
            if vec {
                a.movi(12, 16);
                a.padd(0, 6, 12);
                a.pread(3, 0, 8);
            }
            // len + additional, in either argument order.
            a.add(8, 2, 3);
            a.cmp(8, 2);
            if infallible {
                guard_view(a, Cond::Uge)
            } else {
                let fits = jump(a);
                capacity_error(a, false);
                bind(a, fits, Cond::Uge)?;
            }
            if !erased {
                a.movi(4, 1);
                a.movi(5, 1)
            }
            a.mov(10, 4);
            a.cmpi(5, 0);
            let zst = jump(a);
            a.cmp(8, 9);
            let grow = jump(a);
            bind(a, zst, Cond::Eq)?;
            unit_ok(a);
            bind(a, grow, Cond::Ugt)?;
            if !exact {
                a.add(12, 9, 9);
                a.cmp(8, 12);
                a.bcc(Cond::Uge, 2);
                a.mov(8, 12);
                // RawVec::min_non_zero_cap for 1, 2..=1024 and larger T.
                a.movi(12, 1);
                a.cmpi(5, 1024);
                a.bcc(Cond::Ugt, 2);
                a.movi(12, 4);
                a.cmpi(5, 1);
                a.bcc(Cond::Ne, 2);
                a.movi(12, 8);
                a.cmp(8, 12);
                a.bcc(Cond::Uge, 2);
                a.mov(8, 12);
            }
        }
        Finish => {
            a.pread(9, 2, 8);
            a.mov(8, 4);
            a.mov(10, 5);
            a.mov(5, 11);
        }
        TryAllocate => {
            a.mov(8, 2);
            a.mov(10, 4);
            a.movi(9, 0);
            a.cmpi(5, 0);
            a.bcc(Cond::Ne, 2);
            a.movi(8, 0);
            a.cmpi(8, 0);
            let live = jump(a);
            a.movi(11, 0);
            anchors.empty(a);
            publish(a, op, off);
            bind(a, live, Cond::Ne)?;
        }
        Shrink => {
            a.pread(9, 6, 8);
            a.mov(8, 2);
            a.mov(10, 3);
            a.mov(5, 4);
            a.cmpi(5, 0);
            let zst = jump(a);
            a.cmp(8, 9);
            guard_view(a, Cond::Ule);
            a.cmpi(9, 0);
            let live = jump(a);
            bind(a, zst, Cond::Eq)?;
            unit_ok(a);
            bind(a, live, Cond::Ne)?;
            a.cmpi(8, 0);
            let nonempty = jump(a);
            a.pload(2, 6, off);
            release(a);
            anchors.empty(a);
            publish(a, op, off);
            bind(a, nonempty, Cond::Ne)?;
        }
        _ => unreachable!(),
    }
    a.cmpi(5, 0);
    let zero = jump(a);
    a.movi(12, -1);
    a.movi(1, 1);
    a.shr(12, 12, 1);
    a.udiv(12, 12, 5);
    a.cmp(8, 12);
    let fits = jump(a);
    bind(a, zero, Cond::Eq)?;
    if infallible {
        a.movi(8, 0);
        a.pread(8, 8, 1)
    } else {
        capacity_error(a, indirect)
    }
    bind(a, fits, Cond::Ule)?;
    a.mul(11, 8, 5);
    a.cmpi(9, 0);
    let fresh = jump(a);
    a.mul(4, 9, 5);
    a.pload(2, if matches!(op, Finish) { 2 } else { 6 }, off);
    request(a, true);
    let reply = jump(a);
    bind(a, fresh, Cond::Eq)?;
    request(a, false);
    bind(a, reply, Cond::Al)?;
    a.cmpi(2, 0);
    if infallible {
        guard_view(a, Cond::Eq)
    } else {
        let success = jump(a);
        if indirect {
            payload(a, 6, true, 10, 11)
        } else {
            a.mov(0, 10);
            a.mov(1, 11);
            done(a)
        }
        bind(a, success, Cond::Eq)?;
    }
    publish(a, op, off);
    Ok(())
}

impl AllocOp {
    pub fn emit(
        self,
        name: &str,
        params: &[Option<Scalar>],
        ret: &Returns,
        hidden: bool,
        tc144: bool,
    ) -> Result<Vec<u8>, String> {
        let indirect = indirect_result(ret);
        let (tags, regs, _) = layout(params, hidden, indirect, ret)?;
        let mut code = Asm64::new();
        let a = &mut code;
        let mut anchors = Anchors::default();
        a.pframe(0);
        if indirect {
            let extent = match self {
                Bytes(
                    super::bytes::ByteOp::DrainHint
                    | super::bytes::ByteOp::IntoHint
                    | super::bytes::ByteOp::StringHint,
                ) => 24,
                Bytes(super::bytes::ByteOp::Drain | super::bytes::ByteOp::DrainMove) => 80,
                Bytes(super::bytes::ByteOp::GuardMove) => 64,
                _ => 48,
            };
            a.movi(12, extent);
            a.padd(8, 0, 12);
        }
        match self {
            EnsureInit => {
                if indirect || hidden || regs != [0] || tags != [1001] {
                    return Err("invalid cursor ABI".into());
                }
                // Keep the incoming cursor in R0:R1. Validate the whole tail
                // before zeroing any byte and publish init only afterwards.
                a.pload(2, 0, 16);
                a.movi(12, 8);
                a.padd(8, 2, 12);
                a.pread(4, 8, 8);
                a.movi(12, 24);
                a.padd(8, 2, 12);
                a.pread(5, 8, 8);
                a.cmp(5, 4);
                guard_view(a, Cond::Ule);
                a.cmp(5, 4);
                let empty = jump(a);
                a.pload(6, 2, 32);
                a.padd(10, 6, 4);
                a.padd(6, 6, 5);
                a.movi(12, 1);
                a.movi(3, 0);
                let again = a.here();
                a.pwrite(3, 6, 1);
                a.padd(6, 6, 12);
                a.add(5, 5, 12);
                a.cmp(5, 4);
                a.bcc(Cond::Ne, again - a.here());
                a.pwrite(4, 8, 8);
                bind(a, empty, Cond::Eq)?;
                done(a);
            }
            CowChar => {
                if indirect || hidden || regs != [0] || tags != [1001] {
                    return Err("invalid Cow receiver".into());
                }
                a.pread(4, 0, 4);
                a.cmpi(4, 1);
                guard_view(a, Cond::Ule);
                a.cmpi(4, 0);
                let owned = jump(a);
                a.pload(0, 0, 16);
                done(a);
                bind(a, owned, Cond::Ne)?;
                a.movi(12, 4);
                a.padd(0, 0, 12);
                done(a);
            }
            SetParent { tags: offsets, .. } | ClearParent { tags: offsets } => {
                let clear = matches!(self, ClearParent { .. });
                if indirect
                    || hidden
                    || !matches!(ret,Returns::Scalars(v) if v.is_empty())
                    || if clear {
                        regs != [0] || tags != [1001]
                    } else {
                        regs != [0, 2, 4] || tags != [1001, 1001, 1]
                    }
                {
                    return Err("invalid parent link ABI".into());
                }
                if clear {
                    // None clears the pair and leaves the uninitialized
                    // parent index and adjacent node length untouched.
                    a.movi(2, 0);
                    a.movi(3, 0);
                }
                a.pload(6, 0, 16);
                a.movi(12, 8);
                a.padd(8, 0, 12);
                a.pread(8, 8, 8);
                a.cmpi(8, 0);
                a.bcc(Cond::Eq, 3);
                a.pstore(2, 6, offsets[1]);
                a.bcc(Cond::Al, 2);
                a.pstore(2, 6, offsets[0]);
                if let SetParent { at, .. } = self {
                    a.movi(12, at as i32);
                    a.padd(8, 6, 12);
                    a.pwrite(4, 8, 2);
                }
                done(a)
            }
            KeyValue { len, count, arrays } => {
                if indirect || hidden || regs != [0] || tags != [1001] || !matches!(ret, Returns::TaggedPair)
                {
                    return Err("invalid key/value borrow ABI".into());
                }
                a.pload(4, 0, 32);
                a.movi(12, 16);
                a.padd(8, 0, 12);
                a.pread(6, 8, 8);
                a.movi(12, len as i32);
                a.padd(8, 4, 12);
                a.pread(8, 8, 2);
                a.cmpi(8, count as i32);
                guard_view(a, Cond::Ule);
                a.cmp(6, 8);
                guard_view(a, Cond::Ult);
                for (r, (off, width, _)) in [0, 2].into_iter().zip(arrays) {
                    a.movi(12, width as i32);
                    a.mul(8, 6, 12);
                    a.movi(12, off as i32);
                    a.add(8, 8, 12);
                    a.padd(r, 4, 8);
                }
                done(a)
            }
            EmptyUnit => done(a),
            StringSlot(write) => {
                if indirect || params.first() != Some(&Some(Scalar::StrSlot)) || regs.first() != Some(&0) {
                    return Err("invalid string slot ABI".into());
                }
                a.movi(12, 8);
                a.padd(8, 0, 12);
                if write {
                    a.pstore(2, 0, 16);
                    a.pwrite(4, 8, 8);
                } else {
                    a.pread(2, 8, 8);
                    a.pload(0, 0, 16);
                    check_span(a, 0, 1);
                }
                done(a)
            }
            ReplacePointer => {
                if hidden || regs != [0, 2] || ret.tag() != 1001 || indirect || tags != [1001, 1001] {
                    return Err("invalid pointer replacement".into());
                }
                a.pload(4, 0, 16);
                a.pstore(2, 0, 16);
                a.pmov(0, 4);
                done(a)
            }
            TryBox { bytes, align } => {
                if hidden || !params.is_empty() || !matches!(ret, Returns::TaggedPointer) {
                    return Err("invalid fallible Box ABI".into());
                }
                alu::constant(a, 11, i64::from(bytes));
                alu::constant(a, 10, i64::from(align));
                request(a, false);
                let success = jump(a);
                fail_slice(a);
                bind(a, success, Cond::Eq)?;
                done(a)
            }
            Bytes(op) => op.lower(a, &mut anchors)?,
            RcLayout | RcSize | RcAlign | RcAllocate | RcCopy | RcAttach | RcTail | RcBorrow
            | RcRecover | RcInner => rc_bytes(a, self)?,
            Downgrade | Upgrade | WeakRelease | StrongRelease | CheckedIncrement => {
                super::atomic::counted_word(a, self)?
            }
            UnwrapArc => {
                // NullableMutView carries the success bit in R3.
                a.cmpi(3, 1);
                guard_view(a, Cond::Eq);
                done(a)
            }
            NewArc => {
                a.mov(8, 0);
                a.movi(11, 24);
                a.movi(10, 8);
                request(a, false);
                guard_view(a, Cond::Eq);
                init_counts(a);
                a.padd(2, 2, 12);
                a.pwrite(8, 2, 8);
                done(a)
            }
            InitArc => {
                // NonNull<[u8]>, Layout, captured tail length. Initialize
                // both counters before publication or PAT reservation.
                a.pread(8, regs[4], 8);
                rc_size(a);
                a.cmpi(3, 8);
                guard_view(a, Cond::Eq);
                a.cmp(4, 11);
                guard_view(a, Cond::Eq);
                a.cmp(2, 11);
                guard_view(a, Cond::Uge);
                a.padd(6, 0, 11);
                init_counts(a);
                a.mov(2, 8);
                done(a)
            }
            AbortRc => {
                // As for CLIF Trap, contain even a spurious resume.
                a.movi(1, 101);
                a.movi(0, anka::anka64::os::SYS_EXIT as i32);
                a.trap(0);
                a.bcc(Cond::Al, 0);
                done(a)
            }
            MapError => map_error(a)?,
            FailSlice => fail_slice(a),
            PassSlice | PassThin => {
                let flag = if matches!(self, PassThin) { 2 } else { 3 };
                a.cmpi(flag, 1);
                guard_view(a, Cond::Ule);
                done(a)
            }
            UniqueBytes => {
                // PMOV authenticates the original pair but also accepts
                // null. Unique forbids null even for empty slices. Do
                // not probe the pointee or use the length as authority.
                a.pmov(0, 0);
                a.or(8, 0, 1);
                a.cmpi(8, 0);
                guard_view(a, Cond::Ne);
                done(a)
            }
            DanglingBytes => {
                // One-past immutable storage, never an integer address.
                anchors.empty(a);
                done(a)
            }
            SliceLength => {
                // The count is in elements. R0:R1 carries only the data authority.
                a.mov(0, 2);
                done(a)
            }
            MakeSlice | Project => {
                a.pmov(0, 0);
                done(a)
            }
            PassRecord | UnwrapRc => forward(a, matches!(self, UnwrapRc))?,
            FailRecord => payload(a, 0, true, 2, 3),
            FailRc => {
                a.movi(10, 0);
                payload(a, 0, true, 10, 10)
            }
            RcAlloc { fallible } => rc_alloc(a, fallible)?,
            Exchange | Allocate | Replace { .. } | CloneBytes => {
                let first = if matches!(params.first(), Some(Some(Scalar::Zst(..)))) {
                    regs[1]
                } else {
                    0
                };
                global(a, self, first, &mut anchors)?
            }
            TryAllocate | Finish | Reserve { .. } | Shrink => {
                buffer(a, self, &mut anchors, false, false)?
            }
            Set => {
                a.pstore(2, 0, 16);
                a.pwrite(5, 0, 8);
                done(a)
            }
        }
        let frame = if matches!(self, Bytes(super::bytes::ByteOp::DropStringBox)) {
            Frame::with_storage(1, 3, &[])?
        } else if matches!(
            self,
            Bytes(super::bytes::ByteOp::CowAppend | super::bytes::ByteOp::CowAdd)
        ) {
            Frame::with_storage(1, 1, &[16, 48, 16])?
        } else if matches!(self,Bytes(op) if op.needs_slot()) {
            Frame::with_storage(1, 1, &[16])?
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
        let packets = BTreeMap::new();
        if let Some(site) = anchors.data.drop_site {
            if !tc144 {
                return Err("dynamic drop needs TC144".into());
            }
            return data::attach_method(
                obj,
                &anchors.data,
                &[],
                Some(&packets),
                Some((site, &[3, 1001])),
                &[],
            );
        }
        data::attach(
            obj,
            &anchors.data,
            &anchors.sites,
            tc144.then_some(&packets),
            None,
        )
    }
}
// Rust Try conversions are moves. Rustc describes the logical discriminant
// and payload offsets. The protected layout stores tags after the logical
// bytes, so embedding an error can change every physical tag offset.
pub struct TryPlan {
    pub input: u32,
    pub output: u32,
    pub payload: u32,
    pub cells: Vec<Option<usize>>,
    // Logical offset, byte width and value. Pointer niches are represented
    // by an absent cell, never by manufacturing a numeric address.
    pub tag: Option<(u32, u32, u128)>,
    pub invert: bool,
}

impl TryPlan {
    pub fn emit(
        self,
        name: &str,
        params: &[Option<Scalar>],
        ret: &Returns,
        hidden: bool,
        tc144: bool,
    ) -> Result<Vec<u8>, String> {
        let indirect = indirect_result(ret);
        let (tags, regs, packet) = layout(params, hidden, indirect, ret)?;
        if packet != 0 {
            return Err("unexpected Try packet".into());
        }
        let mut a = Asm64::new();
        a.pframe(0);
        if indirect {
            a.pmov(6, 0)
        } else {
            a.plocal(6, 2)
        }
        let addr = |a: &mut Asm64, base, off: u32| {
            a.movi(12, off as i32);
            a.padd(10, base, 12);
        };
        let record = matches!(params, [Some(Scalar::OwnedRecord(_))]);
        // Logical bytes hold no authority. Move those independently
        // of the tagged cells, including when the error is embedded.
        if record {
            if !indirect || regs[0] != 2 || self.input == 0 {
                return Err("invalid Try record move".into());
            }
            a.pmov(4, 2);
            a.movi(12, self.payload as i32);
            a.padd(6, 6, 12);
            a.movi(1, self.input as i32);
            copy_bytes(&mut a);
            a.movi(12, -((self.payload + self.input) as i32));
            a.padd(6, 6, 12);
        }
        a.movi(8, 0);
        a.movi(9, 0);
        let clear = |a: &mut Asm64, start: u32, end: u32| {
            if start >= end {
                return;
            }
            addr(a, 6, start);
            a.movi(0, (end - start) as i32);
            a.movi(12, 1);
            let again = a.here();
            a.pwrite(8, 10, 1);
            a.padd(10, 10, 12);
            a.sub(0, 0, 12);
            a.cmpi(0, 0);
            a.bcc(Cond::Ne, again - a.here());
        };
        if record {
            clear(&mut a, 0, self.payload);
            clear(&mut a, self.payload + self.input, self.output);
        } else {
            // Direct returns may still have live inputs in R0:R1.
            if indirect {
                clear(&mut a, 0, self.output)
            } else {
                for off in (0..self.output).step_by(8) {
                    addr(&mut a, 6, off);
                    a.pwrite(8, 10, 8);
                }
            }
        }
        for (i, src) in self.cells.iter().enumerate() {
            let off = (self.output.next_multiple_of(16) + 16 * i as u32) as i32;
            if let Some(j) = *src {
                if record {
                    a.pload(
                        4,
                        regs[0],
                        (self.input.next_multiple_of(16) + 16 * j as u32) as i32,
                    );
                    a.pstore(4, 6, off);
                } else {
                    a.pstore(regs[j], 6, off);
                }
            } else {
                a.pstore(8, 6, off);
            }
        }
        for (i, p) in params.iter().enumerate() {
            if let Some(Scalar::Int(bits, _)) = p {
                addr(&mut a, 6, self.payload + 8 * i as u32);
                a.pwrite(regs[i], 10, u64::from(bits / 8));
            }
        }
        if let Some((at, width, value)) = self.tag {
            let low = width.min(8) as u64;
            if self.invert {
                addr(&mut a, 6, at);
                a.pread(8, 10, low);
                a.movi(12, 1);
                a.xor(8, 8, 12);
            } else {
                alu::constant(&mut a, 8, value as i64);
                addr(&mut a, 6, at);
            }
            a.pwrite(8, 10, low);
            if width == 16 && !self.invert {
                alu::constant(&mut a, 8, (value >> 64) as i64);
                addr(&mut a, 6, at + 8);
                a.pwrite(8, 10, 8);
            }
        }
        match ret {
            Returns::Record(..) => (),
            Returns::Thin(_) => a.pload(0, 6, 16),
            Returns::TraitObject(_) => {
                a.pload(0, 6, 16);
                a.pload(2, 6, 32);
            }
            Returns::Scalars(v) => {
                for (i, s) in v.iter().enumerate() {
                    match s {
                        Scalar::Opaque => a.pload(0, 6, 16),
                        Scalar::Int(bits, signed) => {
                            addr(&mut a, 6, 8 * i as u32);
                            let r = if v.contains(&Scalar::Opaque) {
                                2
                            } else {
                                i as u8
                            };
                            a.pread(r, 10, u64::from(bits / 8));
                            extend(&mut a, r, *bits, *signed);
                        }
                        _ => return Err("invalid Try result lane".into()),
                    }
                }
            }
            _ => return Err("invalid Try result".into()),
        }
        done(&mut a);
        let frame = if indirect {
            Frame::independent()
        } else {
            Frame::with_storage(1, 1, &[48])?
        };
        let obj = typed_calls(
            &a.to_bytes(),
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
