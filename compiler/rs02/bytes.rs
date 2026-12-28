//! Global byte buffers. Vec and String use the same protected descriptor.
//! RawVec omits length. Box stores length instead of capacity.
use super::*;
use cstring::{at, exact, load_vec, pair, put_vec, read, write};
use fallible::{AllocOp, Anchors, bind, done, jump, release, request};
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ByteOp {
    EmptyVec,
    CowOwn,
    CowView,
    CowMut,
    CowAppend,
    CowAdd,
    RetainLen,

    WtfCapacity,
    WtfBox,
    WtfLossy,
    WtfResult,
    WtfKnown,
    WtfPush,
    WtfOwned,
    WtfBorrow,
    WtfClone,

    Sentinel,
    LayoutSentinel,
    AddressOnly(bool),
    ReadGlobal,
    CheckedPointer,
    Fill,
    GlobalFree,

    GuardMove,
    DrainHint,
    DrainLen,
    DrainNext,
    DrainBack,
    DrainMove,
    DrainCount,
    DrainFold,
    Drain,
    DrainDrop,
    GuardDrop,
    StringDrop,
    DrainView,
    StringHint,
    IntoView,
    IntoHint,
    IntoLen,
    ReplaceIter,
    ClearWtf,
    Current,
    Prefix,
    Suffix,
    Needs,
    Allocator,
    DropCow,
    RawCapacity,
    Len,
    Pointer,
    View,
    Spare,
    Range,
    Clear,
    SetLen,
    Pop,
    Push,
    PushMut,
    WriteChar,
    Append,
    Add,
    CloneInto,
    CloneFrom,
    Move,
    Parts,
    Boxed,
    Reserve {
        vec: bool,
        erased: bool,
        exact: bool,
    },
    Grow(bool),
    Shrink {
        vec: bool,
        erased: bool,
    },
    DropVec,
    DropRaw,
    DropBox,
    DropSizedBox,
    DropDyn,
    DropDynBox(bool),
    DropStringBox,
    DropElements,
    Deallocate,
    RawPtr,
    Capacity,
    RawRead,
    RawMove,
    RawBox,
    CloneBox,
    CloneStr,
    TakeBox,
    ReplaceBox,
    ReadBox,
    EmptyBox,
    Identity,
}
use ByteOp::*;
fn length(a: &mut Asm64, base: u8, r: u8) {
    at(a, 4, base, 16);
    a.pwrite(r, 4, 8)
}
fn box_read(a: &mut Asm64) {
    read(a, 0, 8, 9);
    a.pload(2, 0, 16);
    a.cmpi(9, 0);
    guard_view(a, Cond::Ge);
    a.padd(10, 2, 9)
}
fn clone_box(a: &mut Asm64, anchors: &mut Anchors) -> Result<(), String> {
    a.cmpi(9, 0);
    let live = jump(a);
    anchors.empty(a);
    a.movi(2, 0);
    done(a);
    bind(a, live, Cond::Ne)?;
    a.pmov(6, 2);
    a.mov(11, 9);
    a.movi(10, 1);
    request(a, false);
    guard_view(a, Cond::Eq);
    a.pmov(2, 0);
    a.pmov(4, 6);
    a.pmov(6, 2);
    a.mov(1, 9);
    copy_bytes(a);
    pair(a);
    Ok(())
}
// Source and destination are disjoint by Rust's borrow rules. R6
// retains the source across growth, R8 its length. Reload the target
// after replacement. Publish length only after copying every byte.
fn append(a: &mut Asm64, op: ByteOp) -> Result<(), String> {
    match op {
        Add => {
            check_span(a, 4, 1);
            a.plocal(10, 2);
            a.pstore(4, 10, 0);
            a.mov(8, 6);
            a.pmov(6, 0);
            a.mov(0, 8);
            load_vec(a, 2, 32);
            put_vec(a, 32);
            a.pmov(4, 6);
            a.plocal(10, 2);
            a.pload(6, 10, 0);
            a.mov(8, 0);
        }
        CloneInto => {
            check_span(a, 0, 1);
            a.pmov(6, 0);
            a.mov(8, 2)
        }
        CloneFrom => {
            load_vec(a, 2, 32);
            a.pmov(6, 2);
            a.mov(8, 9);
            a.pmov(4, 0)
        }
        _ => {
            check_span(a, 2, 1);
            a.pmov(6, 2);
            a.mov(8, 4);
            a.pmov(4, 0)
        }
    }
    a.mov(10, 8);
    utf16::reserve_bytes(a, matches!(op, CloneFrom | CloneInto))?;
    a.pmov(2, 4);
    a.pmov(4, 6);
    a.pload(6, 2, 32);
    a.padd(6, 6, 9);
    a.padd(10, 6, 8);
    a.add(9, 9, 8);
    a.mov(1, 8);
    a.cmpi(1, 0);
    let skip = jump(a);
    copy_bytes(a);
    bind(a, skip, Cond::Eq)?;
    length(a, 2, 9);
    a.movi(0, 0);
    done(a);
    Ok(())
}
// Cow<str> uses the high bit of capacity for the borrowed variant.
// Both variants carry a logical length and a protected byte pointer.
pub(super) fn cow_read(a: &mut Asm64, src: u8) -> Result<(), String> {
    a.pread(8, src, 8);
    read(a, src, 16, 9);
    a.pload(2, src, 32);
    a.cmpi(9, 0);
    guard_view(a, Cond::Ge);
    a.movi(12, 1);
    a.movi(11, 63);
    a.shl(12, 12, 11);
    a.cmp(8, 12);
    let owned = jump(a);
    a.padd(4, 2, 9);
    let end = jump(a);
    bind(a, owned, Cond::Ne)?;
    a.cmpi(8, 0);
    guard_view(a, Cond::Ge);
    a.cmp(9, 8);
    guard_view(a, Cond::Ule);
    a.padd(4, 2, 8);
    bind(a, end, Cond::Al)
}
// Copy a borrowed span to an exact-sized Vec in R6. The destination
// can alias its source descriptor, so save the source before publishing.
pub(super) fn own_span(a: &mut Asm64, anchors: &mut Anchors) -> Result<(), String> {
    a.cmpi(9, 0);
    let live = jump(a);
    anchors.empty(a);
    a.pmov(2, 0);
    a.movi(8, 0);
    put_vec(a, 32);
    let end = jump(a);
    bind(a, live, Cond::Ne)?;
    a.pstore(2, 6, 32);
    a.mov(11, 9);
    a.movi(10, 1);
    request(a, false);
    guard_view(a, Cond::Eq);
    a.pload(4, 6, 32);
    a.pstore(0, 6, 32);
    a.pmov(2, 6);
    a.pmov(6, 0);
    a.mov(1, 9);
    copy_bytes(a);
    a.pmov(6, 2);
    a.pload(2, 6, 32);
    a.mov(8, 9);
    put_vec(a, 32);
    bind(a, end, Cond::Al)
}
fn release_owned(a: &mut Asm64) -> Result<(), String> {
    a.cmpi(8, 0);
    let skip = jump(a);
    release(a);
    bind(a, skip, Cond::Le)
}
fn cow_append(a: &mut Asm64, other: bool, anchors: &mut Anchors) -> Result<(), String> {
    // Preserve both operands across allocation and possible replacement.
    a.plocal(6, 4);
    a.pstore(0, 6, 0);
    a.plocal(6, 3);
    if other {
        cow_read(a, 2)?
    } else {
        check_span(a, 2, 1);
        alu::constant(a, 8, i64::MIN);
        a.mov(9, 4)
    }
    put_vec(a, 32);
    cow_read(a, 0)?;
    a.cmpi(9, 0);
    let nonempty = jump(a);
    release_owned(a)?;
    a.plocal(6, 4);
    a.pload(6, 6, 0);
    a.plocal(0, 3);
    cow_read(a, 0)?;
    put_vec(a, 32);
    done(a);
    bind(a, nonempty, Cond::Ne)?;
    a.plocal(6, 3);
    read(a, 6, 16, 10);
    a.cmpi(10, 0);
    let empty = jump(a);
    a.pmov(6, 0);
    a.cmpi(8, 0);
    let owned = jump(a);
    own_span(a, anchors)?;
    bind(a, owned, Cond::Ge)?;
    a.pmov(0, 6);
    a.plocal(2, 3);
    read(a, 2, 16, 8);
    a.pload(2, 2, 32);
    a.mov(4, 8);
    append(a, Append)?;
    bind(a, empty, Cond::Eq)?;
    if other {
        a.plocal(0, 3);
        cow_read(a, 0)?;
        release_owned(a)?
    }
    Ok(())
}

fn known(a: &mut Asm64, base: u8, value: i32) {
    at(a, 4, base, 24);
    a.movi(12, value);
    a.pwrite(12, 4, 1)
}
// R2/R9 describe a well-formed WTF-8 span. Only ED A0..BF xx
// encodes a surrogate. Replacing it preserves every byte offset.
fn surrogates(a: &mut Asm64, replace: bool) -> Result<(), String> {
    a.pmov(0, 2);
    a.mov(10, 9);
    a.movi(11, 0);
    let scan = a.here();
    a.cmpi(10, 3);
    let end = jump(a);
    a.pread(12, 0, 1);
    a.cmpi(12, 0xed);
    let other = jump(a);
    at(a, 4, 0, 1);
    a.pread(12, 4, 1);
    a.cmpi(12, 0xa0);
    let ordinary = jump(a);
    a.movi(11, 1);
    if replace {
        a.movi(12, 0xef);
        a.pwrite(12, 0, 1);
        a.movi(12, 0xbf);
        a.pwrite(12, 4, 1);
        at(a, 4, 0, 2);
        a.movi(12, 0xbd);
        a.pwrite(12, 4, 1)
    }
    bind(a, other, Cond::Ne)?;
    bind(a, ordinary, Cond::Ult)?;
    a.movi(12, 1);
    a.padd(0, 0, 12);
    a.sub(10, 10, 12);
    a.bcc(Cond::Al, scan - a.here());
    bind(a, end, Cond::Ult)
}

impl ByteOp {
    pub(super) fn needs_slot(self) -> bool {
        matches!(
            self,
            WtfClone
                | WtfPush
                | DrainCount
                | DrainFold
                | Push
                | PushMut
                | WriteChar
                | Append
                | CloneFrom
                | CloneInto
                | Add
        )
    }
    pub(super) fn lower(self, a: &mut Asm64, anchors: &mut Anchors) -> Result<(), String> {
        match self {
            RetainLen => {
                read(a, 0, 8, 6);
                read(a, 0, 16, 7);
                a.pload(0, 0, 32);
                load_vec(a, 0, 32);
                a.cmp(7, 6);
                guard_view(a, Cond::Ule);
                a.cmp(6, 9);
                guard_view(a, Cond::Ule);
                a.sub(6, 6, 7);
                length(a, 0, 6)
            }
            EmptyVec => {
                a.pmov(6, 0);
                anchors.empty(a);
                a.pmov(2, 0);
                a.movi(8, 0);
                a.movi(9, 0);
                put_vec(a, 32)
            }
            CowView => {
                cow_read(a, 0)?;
                pair(a);
                return Ok(());
            }
            CowOwn | CowMut => {
                a.pmov(6, 0);
                cow_read(a, if self == CowOwn { 2 } else { 0 })?;
                a.cmpi(8, 0);
                let owned = jump(a);
                own_span(a, anchors)?;
                bind(a, owned, Cond::Ge)?;
                if self == CowOwn {
                    put_vec(a, 32)
                } else {
                    a.pmov(0, 6)
                }
            }
            CowAppend | CowAdd => cow_append(a, self == CowAdd, anchors)?,

            WtfKnown => {
                at(a, 4, 0, 24);
                a.pread(6, 4, 1);
                a.cmpi(6, 1);
                guard_view(a, Cond::Ule);
                a.cmpi(6, 0);
                let some = jump(a);
                for r in 0..4 {
                    a.movi(r, 0)
                }
                done(a);
                bind(a, some, Cond::Ne)?;
                load_vec(a, 0, 32);
                a.pmov(0, 2);
                a.mov(2, 9);
                a.movi(3, 1)
            }
            WtfPush => {
                a.pmov(4, 0);
                a.mov(10, 2);
                utf16::push_code_point(a, true)?
            }
            WtfClone => {
                at(a, 6, 4, 24);
                a.movi(12, 0);
                a.pwrite(12, 6, 1);
                return append(a, CloneInto);
            }
            WtfCapacity => {
                a.pmov(6, 0);
                a.mov(8, 2);
                a.cmpi(8, 0);
                guard_view(a, Cond::Ge);
                let nonzero = jump(a);
                anchors.empty(a);
                let ready = jump(a);
                bind(a, nonzero, Cond::Ne)?;
                a.mov(11, 8);
                a.movi(10, 1);
                request(a, false);
                guard_view(a, Cond::Eq);
                bind(a, ready, Cond::Al)?;
                a.pmov(2, 0);
                a.movi(9, 0);
                put_vec(a, 32);
                known(a, 6, 1)
            }
            WtfBox | WtfOwned | WtfBorrow => {
                a.pmov(6, 0);
                check_span(a, 2, 1);
                a.mov(9, 4);
                if self == WtfBox {
                    a.mov(8, 9);
                    put_vec(a, 32);
                    known(a, 6, 0)
                } else if self == WtfOwned {
                    own_span(a, anchors)?;
                    known(a, 6, 0)
                } else {
                    surrogates(a, false)?;
                    a.cmpi(11, 0);
                    let copy = jump(a);
                    a.movi(8, 1);
                    a.movi(12, 63);
                    a.shl(8, 8, 12);
                    put_vec(a, 32);
                    done(a);
                    bind(a, copy, Cond::Ne)?;
                    own_span(a, anchors)?;
                    surrogates(a, true)?
                }
            }
            WtfLossy | WtfResult => {
                a.pmov(6, 0);
                load_vec(a, 2, 32);
                surrogates(a, self == WtfLossy)?;
                if self == WtfResult {
                    a.cmpi(11, 0);
                    let error = jump(a);
                    // Ok occupies the payload starting at logical offset 8.
                    a.pstore(2, 6, 32);
                    write(a, 8, 8);
                    write(a, 24, 9);
                    alu::constant(a, 8, i64::MIN);
                    write(a, 0, 8);
                    done(a);
                    bind(a, error, Cond::Ne)?;
                    known(a, 6, 0)
                }
                put_vec(a, 32)
            }

            Sentinel => anchors.empty(a),
            AddressOnly(_) | LayoutSentinel => {
                // A provenance-free address is a displacement from the
                // null base with zero extent. It carries no memory rights.
                if self == LayoutSentinel {
                    a.pread(2, 0, 8)
                } else {
                    a.mov(2, 0)
                }
                if self != AddressOnly(false) {
                    a.cmpi(2, 0);
                    guard_view(a, Cond::Ne)
                }
                a.movi(0, 0);
                a.movi(1, 0);
                a.movi(3, 0)
            }
            ReadGlobal | CheckedPointer => {
                a.pmov(0, 0);
                a.or(8, 0, 1);
                a.cmpi(8, 0);
                guard_view(a, Cond::Ne)
            }
            GlobalFree => {
                a.cmpi(5, 0);
                let zero = jump(a);
                release(a);
                bind(a, zero, Cond::Eq)?
            }
            Fill => {
                // Check the complete destination before the first store.
                a.cmpi(3, 0);
                guard_view(a, Cond::Ge);
                a.padd(4, 0, 3);
                a.cmpi(3, 0);
                let empty = jump(a);
                a.movi(12, 1);
                let again = a.here();
                a.pwrite(2, 0, 1);
                a.padd(0, 0, 12);
                a.sub(3, 3, 12);
                a.cmpi(3, 0);
                a.bcc(Cond::Ne, again - a.here());
                bind(a, empty, Cond::Eq)?
            }

            GuardMove => {
                a.pmov(6, 0);
                a.pread(8, 2, 8);
                a.cmpi(8, 0);
                let none = jump(a);
                read(a, 2, 8, 9);
                for tag in [32, 48] {
                    a.pload(4, 2, tag);
                    a.pstore(4, 6, tag);
                }
                write(a, 8, 9);
                bind(a, none, Cond::Eq)?;
                write(a, 0, 8);
            }
            DrainMove => {
                // ManuallyDrop transfers both protected cells intact.

                a.pmov(6, 0);
                for tag in [48, 64] {
                    a.pload(4, 2, tag);
                    a.pstore(4, 6, tag)
                }
                for off in [8, 24, 32] {
                    read(a, 2, off, 9);
                    write(a, off, 9)
                }
            }
            DrainNext | DrainBack => {
                a.pmov(6, 0);
                read(a, 6, 8, 9);
                a.pload(2, 6, 48);
                a.cmpi(9, 0);
                guard_view(a, Cond::Ge);
                a.padd(4, 2, 9);
                a.cmpi(9, 0);
                let live = jump(a);
                a.movi(0, 0);
                a.movi(1, 0);
                done(a);
                bind(a, live, Cond::Ne)?;
                a.movi(12, 1);
                a.sub(9, 9, 12);
                if self == DrainBack {
                    a.padd(2, 2, 9)
                } else {
                    a.padd(4, 2, 12);
                    a.pstore(4, 6, 48)
                }
                a.pread(1, 2, 1);
                write(a, 8, 9);
                a.movi(0, 1);
            }
            Drain => {
                // R0 result, R2 Vec, R4..5 bounds. Keep the original
                // owner and iterator in distinct protected cells.
                a.mov(6, 4);
                a.mov(7, 5);
                a.cmp(6, 7);
                guard_view(a, Cond::Ule);
                a.pread(8, 2, 8);
                read(a, 2, 16, 9);
                a.cmp(7, 9);
                guard_view(a, Cond::Ule);
                a.cmp(9, 8);
                guard_view(a, Cond::Ule);
                a.cmpi(8, 0);
                guard_view(a, Cond::Ge);
                a.pload(10, 2, 32);
                a.padd(4, 10, 8);
                a.padd(10, 10, 6);
                a.pstore(10, 0, 48);
                a.pstore(2, 0, 64);
                a.mov(8, 6);
                a.mov(10, 7);
                a.pmov(6, 0);
                a.sub(9, 9, 10);
                write(a, 32, 9);
                write(a, 24, 10);
                a.sub(10, 10, 8);
                write(a, 8, 10);
                length(a, 2, 8);
            }
            DrainCount | DrainFold | DrainDrop | GuardDrop | StringDrop => {
                if matches!(self, DrainCount | DrainFold) {
                    read(a, 0, 8, 9);
                    a.pload(6, 0, 48);
                    a.cmpi(9, 0);
                    guard_view(a, Cond::Ge);
                    a.padd(4, 6, 9);
                    if self == DrainFold {
                        a.add(9, 9, 2);
                        a.cmp(9, 2);
                        guard_view(a, Cond::Uge);
                    }
                    a.plocal(4, 2);
                    a.pwrite(9, 4, 8)
                }
                // A u8 has no destructor. The guard restores the entire
                // untouched suffix even after partial iterator consumption.
                if self == GuardDrop {
                    a.pload(0, 0, 16)
                }
                a.pmov(6, 0);
                a.pload(0, 6, 64);
                load_vec(a, 0, 32);
                read(a, 6, 24, 10);
                read(a, 6, 32, 11);
                if self == StringDrop {
                    // String keeps its original length until drop.
                    a.cmp(10, 11);
                    let reversed = jump(a);
                    a.cmp(11, 9);
                    let long = jump(a);
                    a.sub(8, 9, 11);
                    a.mov(9, 10);
                    a.mov(10, 11);
                    a.mov(11, 8);
                    let valid = jump(a);
                    bind(a, reversed, Cond::Ugt)?;
                    bind(a, long, Cond::Ugt)?;
                    done(a);
                    bind(a, valid, Cond::Al)?;
                } else {
                    a.cmp(9, 10);
                    guard_view(a, Cond::Ule);
                    a.cmp(10, 8);
                    guard_view(a, Cond::Ule);
                    a.sub(8, 8, 10);
                    a.cmp(11, 8);
                    guard_view(a, Cond::Ule);
                }
                // Destination <= source. Forward byte copying is overlap
                // safe and needs no second allocation or temporary page.
                a.padd(4, 2, 10);
                a.padd(6, 2, 9);
                a.pmov(2, 0);
                a.mov(1, 11);
                a.add(11, 9, 11);
                a.cmp(9, 10);
                let same = jump(a);
                a.cmpi(1, 0);
                let empty = jump(a);
                copy_bytes(a);
                bind(a, empty, Cond::Eq)?;
                bind(a, same, Cond::Eq)?;
                length(a, 2, 11);
                if matches!(self, DrainCount | DrainFold) {
                    a.plocal(4, 2);
                    a.pread(0, 4, 8)
                }
            }
            DrainHint | DrainLen | DrainView | StringHint | IntoView | IntoHint | IntoLen => {
                let hint = matches!(self, DrainHint | StringHint | IntoHint);
                if hint {
                    a.pmov(6, 0);
                    a.pmov(0, 2)
                }
                read(a, 0, 8, 9);
                if matches!(self, DrainHint | DrainLen | DrainView | StringHint) {
                    a.pload(2, 0, 48);
                    a.cmpi(9, 0);
                    guard_view(a, Cond::Ge);
                    a.padd(10, 2, 9);
                } else {
                    read(a, 0, 16, 8);
                    read(a, 0, 24, 10);
                    a.pload(2, 0, 32);
                    a.cmpi(8, 0);
                    guard_view(a, Cond::Ge);
                    a.cmp(10, 8);
                    guard_view(a, Cond::Ule);
                    a.cmp(9, 10);
                    guard_view(a, Cond::Ule);
                    a.padd(4, 2, 8);
                    a.padd(2, 2, 9);
                    a.sub(9, 10, 9);
                }
                if hint {
                    write(a, 16, 9);
                    a.movi(10, 1);
                    write(a, 8, 10);
                    if self == StringHint {
                        a.movi(12, 3);
                        a.add(9, 9, 12);
                        a.movi(12, 2);
                        a.shr(9, 9, 12);
                    }
                    write(a, 0, 9);
                } else if matches!(self, IntoLen | DrainLen) {
                    a.mov(0, 9)
                } else {
                    pair(a);
                    return Ok(());
                }
            }
            ReplaceIter => {
                // A standalone mutable iterator stores front, end,
                // protected root and backing extent. Replace all four.
                check_span(a, 2, 1);
                a.mov(8, 4);
                a.pmov(6, 0);
                read(a, 6, 0, 9);
                read(a, 6, 8, 10);
                read(a, 6, 32, 11);
                a.cmpi(11, 0);
                guard_view(a, Cond::Ge);
                a.cmp(10, 11);
                guard_view(a, Cond::Ule);
                a.cmp(9, 10);
                guard_view(a, Cond::Ule);
                a.pload(0, 6, 16);
                a.padd(4, 0, 11);
                a.padd(0, 0, 9);
                a.pstore(2, 6, 16);
                a.movi(11, 0);
                write(a, 0, 11);
                write(a, 8, 8);
                write(a, 32, 8);
                a.sub(2, 10, 9);
            }
            Identity => a.pmov(0, 0),
            DropElements => {} // No element glue or allocation for this operation.
            Reserve { vec, erased, exact } => {
                return fallible::buffer(
                    a,
                    AllocOp::Reserve { vec, erased, exact },
                    anchors,
                    true,
                    false,
                );
            }
            Grow(erased) => {
                if erased {
                    a.mov(4, 2);
                    a.mov(5, 3)
                }
                a.pread(2, 0, 8);
                a.movi(3, 1);
                return fallible::buffer(
                    a,
                    AllocOp::Reserve {
                        vec: false,
                        erased,
                        exact: false,
                    },
                    anchors,
                    true,
                    false,
                );
            }
            Shrink { vec, erased } => {
                if vec {
                    read(a, 0, 16, 2)
                }
                if !erased {
                    a.movi(3, 1);
                    a.movi(4, 1)
                }
                a.pread(8, 0, 8);
                a.cmp(2, 8);
                let change = jump(a);
                done(a);
                bind(a, change, Cond::Ne)?;
                return fallible::buffer(a, AllocOp::Shrink, anchors, true, vec);
            }
            Current => {
                a.pmov(6, 0);
                a.pread(8, 2, 8);
                a.cmpi(5, 0);
                let zero = jump(a);
                a.cmpi(8, 0);
                let empty = jump(a);
                alu::constant(a, 12, i64::MAX);
                a.udiv(12, 12, 5);
                a.cmp(8, 12);
                guard_view(a, Cond::Ule);
                a.pload(2, 2, 16);
                a.pstore(2, 6, 32);
                a.mov(10, 4);
                a.mul(8, 8, 5);
                write(a, 8, 10);
                a.padd(10, 2, 8);
                write(a, 16, 8);
                done(a);
                bind(a, zero, Cond::Eq)?;
                bind(a, empty, Cond::Eq)?;
                a.movi(2, 0);
                a.movi(3, 0);
                a.pstore(2, 6, 32);
                write(a, 8, 2);
                write(a, 16, 2)
            }
            Allocator => anchors.empty(a),
            RawCapacity => a.pread(0, 0, 8),
            Needs => {
                a.pread(8, 0, 8);
                a.cmpi(5, 0);
                a.bcc(Cond::Ne, 2);
                a.movi(8, -1);
                a.sub(8, 8, 2);
                a.movi(0, 0);
                a.cmp(3, 8);
                a.bcc(Cond::Ule, 2);
                a.movi(0, 1)
            }
            DropDyn => {
                a.pload(8, 2, 0);
                a.or(4, 8, 9);
                a.cmpi(4, 0);
                let trivial = jump(a);
                a.movi(10, 0);
                a.movi(11, 0);
                anchors.data.drop_site = Some(a.here() as u64 * 4);
                a.pcall();
                bind(a, trivial, Cond::Eq)?;
            }
            DropDynBox(glue) => {
                // The protected vtable starts with a nullable callable
                // pair, then the concrete size and alignment at 16 and 24.
                a.plocal(10, 1);
                a.pstore(0, 10, 0);
                a.pload(6, 0, 32);
                if glue {
                    a.pload(8, 6, 0);
                    a.or(4, 8, 9);
                    a.cmpi(4, 0);
                    let trivial = jump(a);
                    a.pload(0, 0, 16);
                    a.movi(10, 0);
                    a.movi(11, 0);
                    anchors.data.drop_site = Some(a.here() as u64 * 4);
                    a.pcall();
                    bind(a, trivial, Cond::Eq)?;
                    a.plocal(10, 1);
                    a.pload(0, 10, 0);
                    a.pload(6, 0, 32);
                }
                read(a, 6, 16, 8);
                a.cmpi(8, 0);
                let zst = jump(a);
                a.pload(2, 0, 16);
                release(a);
                bind(a, zst, Cond::Eq)?;
            }
            DropStringBox => {
                // Each protected String is a 24-byte Vec plus padding
                // and one tagged allocation pair. Drop in index order.
                read(a, 0, 8, 6);
                a.cmpi(6, 0);
                let empty = jump(a);
                a.plocal(10, 1);
                a.pstore(0, 10, 0);
                a.pload(8, 0, 16);
                let again = a.here();
                a.plocal(10, 2);
                a.pstore(8, 10, 0);
                a.plocal(10, 3);
                a.pwrite(6, 10, 8);
                a.pread(4, 8, 8);
                a.cmpi(4, 0);
                let skip = jump(a);
                a.pload(2, 8, 32);
                release(a);
                bind(a, skip, Cond::Eq)?;
                a.plocal(10, 3);
                a.pread(6, 10, 8);
                a.movi(4, 1);
                a.sub(6, 6, 4);
                a.cmpi(6, 0);
                let end = jump(a);
                a.plocal(10, 2);
                a.pload(8, 10, 0);
                a.movi(12, 48);
                a.padd(8, 8, 12);
                a.bcc(Cond::Al, again - a.here());
                bind(a, end, Cond::Eq)?;
                a.plocal(10, 1);
                a.pload(0, 10, 0);
                a.pload(2, 0, 16);
                release(a);
                bind(a, empty, Cond::Eq)?;
            }
            DropSizedBox => {
                a.pload(2, 0, 16);
                release(a);
            }
            DropRaw | DropVec | DropBox | DropCow | Deallocate => {
                if self == DropCow {
                    a.pread(8, 0, 8);
                    a.cmpi(8, 0);
                    let owned = jump(a);
                    done(a);
                    bind(a, owned, Cond::Ge)?
                }

                if self == Deallocate {
                    a.cmpi(3, 0);
                    let nonzero = jump(a);
                    done(a);
                    bind(a, nonzero, Cond::Ne)?;
                }
                if self == DropBox {
                    read(a, 0, 8, 8)
                } else {
                    a.pread(8, 0, 8)
                }
                a.cmpi(8, 0);
                let empty = jump(a);
                a.pload(
                    2,
                    0,
                    if matches!(self, DropVec | DropCow) {
                        32
                    } else {
                        16
                    },
                );
                release(a);
                bind(a, empty, Cond::Eq)?;
            }
            RawPtr => a.pload(0, 0, 16),
            Capacity => {
                a.cmpi(2, 0);
                let live = jump(a);
                a.movi(0, -1);
                done(a);
                bind(a, live, Cond::Ne)?;
                a.pread(0, 0, 8)
            }
            RawRead => {
                a.pread(2, 0, 8);
                a.pload(0, 0, 16)
            }
            RawMove | RawBox => {
                if self == RawBox {
                    a.cmp(0, 4);
                    guard_view(a, Cond::Eq)
                }
                a.mov(8, 0);
                a.pmov(0, 2);
                a.mov(2, 8)
            }
            Move | Parts => {
                a.pmov(6, 0);
                load_vec(a, 2, 32);
                if self == Move {
                    put_vec(a, 32)
                } else {
                    a.pstore(2, 6, 32);
                    write(a, 8, 9);
                    write(a, 16, 8)
                }
            }
            Boxed => {
                load_vec(a, 0, 32);
                a.cmpi(9, 0);
                let live = jump(a);
                a.cmpi(8, 0);
                let empty = jump(a);
                release(a);
                bind(a, empty, Cond::Eq)?;
                anchors.empty(a);
                a.movi(2, 0);
                done(a);
                bind(a, live, Cond::Ne)?;
                exact(a)?;
                pair(a);
                return Ok(());
            }
            EmptyBox => {
                anchors.empty(a);
                a.movi(2, 0)
            }
            CloneBox | CloneStr => {
                if self == CloneStr {
                    box_read(a)
                } else {
                    check_span(a, 0, 1);
                    a.mov(9, 2);
                    a.pmov(2, 0)
                }
                return clone_box(a, anchors);
            }
            ReadBox | ReplaceBox | TakeBox => {
                if self == ReplaceBox {
                    check_span(a, 2, 1);
                    a.pmov(6, 2);
                    a.mov(8, 4)
                }
                if self == TakeBox {
                    a.pmov(6, 0);
                    anchors.empty(a);
                    a.pmov(2, 0);
                    a.pmov(0, 6);
                    a.pmov(6, 2);
                    a.movi(8, 0)
                }
                box_read(a);
                if self != ReadBox {
                    a.pstore(6, 0, 16);
                    at(a, 4, 0, 8);
                    a.pwrite(8, 4, 8)
                }
                pair(a);
                return Ok(());
            }
            WriteChar => {
                a.pmov(4, 0);
                a.mov(10, 2);
                utf16::push(a)?;
                a.movi(0, 0)
            }
            Append | CloneFrom | CloneInto | Add => return append(a, self),
            Push | PushMut => {
                a.mov(8, 2);
                a.pmov(4, 0);
                a.movi(10, 1);
                utf16::reserve_bytes(a, false)?;
                a.pload(0, 4, 32);
                a.padd(0, 0, 9);
                a.pwrite(8, 0, 1);
                a.movi(12, 1);
                a.add(9, 9, 12);
                a.pmov(6, 4);
                length(a, 6, 9)
            }
            ClearWtf => {
                a.movi(8, 0);
                length(a, 0, 8);
                at(a, 4, 0, 24);
                a.movi(8, 1);
                a.pwrite(8, 4, 1)
            }
            Clear | SetLen => {
                if self == Clear {
                    a.movi(2, 0)
                }
                a.pread(8, 0, 8);
                a.cmp(2, 8);
                guard_view(a, Cond::Ule);
                length(a, 0, 2)
            }
            Len => read(a, 0, 16, 0),
            Pointer => a.pload(0, 0, 32),
            View | Spare | Range | Prefix | Suffix | Pop => {
                if matches!(self, Range | Suffix) {
                    a.mov(6, 2);
                    a.mov(7, 3)
                }
                if self == Prefix {
                    a.movi(6, 0);
                    a.mov(7, 2)
                }
                load_vec(a, 0, 32);
                match self {
                    Pop => {
                        a.cmpi(9, 0);
                        let live = jump(a);
                        a.movi(0, 0);
                        a.movi(1, 0);
                        done(a);
                        bind(a, live, Cond::Ne)?;
                        a.movi(12, 1);
                        a.sub(9, 9, 12);
                        a.padd(4, 2, 9);
                        a.pread(8, 4, 1);
                        length(a, 0, 9);
                        a.mov(1, 8);
                        a.movi(0, 1)
                    }
                    Range | Prefix | Suffix => {
                        if self == Suffix {
                            a.mov(7, 9)
                        }
                        a.cmp(6, 7);
                        guard_view(a, Cond::Ule);
                        a.cmp(7, 9);
                        guard_view(a, Cond::Ule);
                        a.padd(0, 2, 6);
                        a.sub(2, 7, 6)
                    }
                    Spare => {
                        a.padd(0, 2, 9);
                        a.sub(2, 8, 9)
                    }
                    _ => {
                        pair(a);
                        return Ok(());
                    }
                }
            }
        }
        done(a);
        Ok(())
    }
}
