//! TC144 Rust calls and shared byte slices. Keep live SSA values
//! in private locals, so argument permutations and caller clobbers are safe.
use super::super::{Frame, typed_calls};
use super::{CopyElement, Imports, IterKind, Returns, Scalar, extend};
use anka::anka64::isa::{Asm64, Cond};
use cranelift_codegen::{
    dominator_tree::DominatorTree,
    flowgraph::ControlFlowGraph,
    ir::{Block, BlockCall, Inst, LibCall, StackSlot},
};
use cranelift_codegen::{
    ir::{ExternalName, Function, InstructionData as D, Opcode as O, Value, types},
    settings, verify_function,
};
use std::collections::BTreeMap;
#[path = "alu.rs"]
pub(super) mod alu;
#[path = "atomic.rs"]
mod atomic;
#[path = "bytes.rs"]
pub(crate) mod bytes;
#[path = "case.rs"]
mod case;
#[path = "cstring.rs"]
pub(crate) mod cstring;
#[path = "data.rs"]
pub(crate) mod data;
#[path = "fallible.rs"]
pub(crate) mod fallible;
#[path = "float.rs"]
mod float;
#[path = "parts.rs"]
pub(crate) mod parts;
#[path = "record.rs"]
mod record;
#[cfg(test)]
pub(crate) use record::iterator_hint_probe;
#[path = "spill.rs"]
mod spill;
#[path = "stack_state.rs"]
mod stack_state;
#[path = "utf16.rs"]
pub(crate) mod utf16;
fn literal(data: &super::Data, a: &mut Asm64, sites: &mut Vec<(u64, u32)>, id: u32, r: u8) {
    a.movi(0, 29);
    sites.push((a.here() as u64 * 4, id));
    a.trap(0);
    if data
        .local
        .get(&id)
        .is_some_and(|(bytes, _, _)| bytes.is_empty())
    {
        a.movi(12, 1);
        a.padd(0, 0, 12);
    }
    if r != 0 {
        a.pmov(r, 0);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Home {
    Scalar(u32),
    Wide(u32, u32),
    // Tagged pointer local tied to its length local. Never materialize the
    // CLIF pointer as an integer, even for an apparent i64 bit copy.
    Slice(View),
    NegCursor(u32, Option<u32>), // pending low-bit alignment query only
    RawPayload(u32, u32, u32, bool), // tagged value and active variant
    MaybeCursor(View, u32, IterKind),
    NullableView(View, u32), // byte view and independent presence word
    Raw(View),               // unchecked wrapping displacement, materialized only for access
    Cursor(View),
    PtrCursor(View),
    PartCursor(View),
    Data(u32),
    StaticSlice(u32),
    EnumTag(u32),
    ArrayCell(u32),
    Fields(u32),
    Location(u32),
    Optional {
        slot: u32,
        bytes: u32,
        present: u32,
        mutable: bool,
    },
    Zst(u32, u32, bool), // opaque tagged slot and alignment
    Part(u32),
    PanicLocationField(u32), // receiver spill, only a verified field load may consume it
    OptionalLocation(u32, u32), // protected slot and independent presence word
    Opaque(u32, bool),       // tagged spill, erased for formatting
    Thin(u32, u32, bool),
    BytePointer(u32),
    // Spill of a borrowed scalar, or a caller-owned addressable cell.
    Ref(u32, u32, bool),
    Cell(u32, u32),
    // Outer shared borrow, leaf width, and whether the cell is local.
    Nested(u32, u32, bool),
    Output(u32, u32), // remaining bytes and logical displacement
    Input(u32, u32, u32),
    Mutable(u32, u32, u32), // protected slot, remaining bytes, byte offset
    FormatRef(u32, bool),   // descriptor slot, local storage vs incoming pair
    Template(u32),
    MaybeTemplate(u32, u32), // protected template slot and paired tag slot
    Tail(u32, u32),          // vector pointer and static tag, both pinned
    Vector(u32, u32, u32),   // widened local, logical bytes left and offset
    IncomingVector(u32, u32),
    // Immutable borrowed Argument. Keep the common source for PCALL.
    ArgumentField(u32, bool),
    DropToken(u32),
    Field(u32, bool), // tagged spill, true for callable
    DynData(u32, bool),
    TakeBox(u32),
    WriteChar(u32),
    WriteStr(u32),
    BorrowedMethod(u32, i32),
    LocalWriteFmt(u32),
    OnceMethod(u32),
    FieldMethod(u32, u32, i32, i32),
    DebugFmt(u32),
    VTable(u32),
    ArrayTable(u32, u32),
    LocalTable(u32),
    InputCell(u32, usize),
    PayloadCell(u32, usize, StackSlot),
    PayloadRef(u32, usize),
    BorrowCell(u32, usize),
    ObjectCell(u32),
    Formatter(u32),
    SharedFormatter(u32, u32, u32),
    StrSlot(u32),
    Buffer(u32, u32, u32),
    // Retain the original protected base separately from the live
    // displacement. A frame allocation can exceed the Rust object.
    Indexed {
        slot: u32,
        local: bool,
        writable: bool,
        start: u32,
        bytes: u32,
        displacement: u32,
    },
    // Symbolic address of a local copy. It cannot escape as a word.
    Local(StackSlot),
    // Array glue keeps the logical displacement separate from the tag table.
    DropElement(u32, u32),
    Variant(u32, u32, u32), // protected slot, active arm, independent integer
}

struct Slots {
    free: Vec<u32>,
    count: u32,
    pointers: u32,
}
fn reserve(next: &mut Slots) -> Home {
    if let Some(slot) = next.free.pop() {
        return Home::Scalar(slot);
    }
    let slot = if next.count == 0 {
        0
    } else {
        next.count + next.pointers
    };
    next.count += 1;
    Home::Scalar(slot)
}
fn store(a: &mut Asm64, h: Home, r: u8) {
    let Home::Scalar(slot) = h else {
        unreachable!()
    };
    a.plocal(10, slot);
    a.pwrite(r, 10, 8);
}
fn save(a: &mut Asm64, next: &mut Slots, r: u8) -> Home {
    let h = reserve(next);
    store(a, h, r);
    h
}
fn load(a: &mut Asm64, home: Home, r: u8) -> Result<(), String> {
    if let Home::Variant(_, flag, number) = home {
        load(a, Home::Scalar(flag), r)?;
        a.cmpi(r, 0);
        guard_view(a, Cond::Eq);
        return load(a, Home::Scalar(number), r);
    }
    if matches!(home, Home::Wide(..)) {
        return Err("wide integer used as one word".into());
    }
    if matches!(home, Home::Ref(..) | Home::Cell(..)) {
        return Err("scalar reference used as integer".into());
    }
    if matches!(
        home,
        Home::Opaque(..)
            | Home::Thin(..)
            | Home::StrSlot(_)
            | Home::FormatRef(..)
            | Home::Optional { .. }
    ) {
        return Err("protected pointer used as integer".into());
    }
    if matches!(home, Home::Data(_)) {
        return Err("data authority used as integer".into());
    }
    let Home::Scalar(slot) = home else {
        return Err("slice authority used as integer".into());
    };
    a.plocal(10, slot);
    a.pread(r, 10, 8);
    Ok(())
}

// Shared byte argument following a protected receiver (r0:r1).
fn writer_bytes(
    data: &super::Data,
    a: &mut Asm64,
    sites: &mut Vec<(u64, u32)>,
    ptr: Home,
    len: Home,
) -> Result<(), String> {
    if let Home::Data(id) = ptr {
        // A direct write of a promoted string (e.g. a run of
        // zeroes) uses the same service as a direct call.
        if !matches!(data.local.get(&id), Some((_, None, _))) {
            return Err("invalid writer literal".into());
        }
        literal(data, a, sites, id, 2);
        load(a, len, 4)?;
        alu::constant(a, 12, data.local[&id].0.len() as i64);
        a.cmp(4, 12);
        guard_view(a, Cond::Ule);
        check_span(a, 2, 1);
    } else {
        let view = match ptr {
            Home::Slice(v) => v,
            Home::NullableView(v, flag) => {
                load(a, Home::Scalar(flag), 8)?;
                a.cmpi(8, 1);
                guard_view(a, Cond::Eq);
                v
            }
            _ => return Err("write_str slice".into()),
        };
        view.address(a, 2, len, 1)?;
        load(a, len, 4)?;
    }
    Ok(())
}

fn save_wide(a: &mut Asm64, next: &mut Slots, r: u8) -> Home {
    let Home::Scalar(lo) = save(a, next, r) else {
        unreachable!()
    };
    let Home::Scalar(hi) = save(a, next, r + 1) else {
        unreachable!()
    };
    Home::Wide(lo, hi)
}
fn load_wide(a: &mut Asm64, h: Home, r: u8) -> Result<(), String> {
    let Home::Wide(lo, hi) = h else {
        return Err("expected wide integer".into());
    };
    load(a, Home::Scalar(lo), r)?;
    load(a, Home::Scalar(hi), r + 1)
}

// fmt::Arguments has two CLIF words. Never overlay an integer
// on a protected pair. R0 holds the template, R2 the vector (null
// for static strings), R4 the odd static length or zero for dynamic.
fn check_template(a: &mut Asm64) -> Result<(), String> {
    a.cmpi(4, 0);
    let dynamic = a.here();
    a.bcc(Cond::Eq, 0);
    a.movi(12, 1);
    a.and(8, 4, 12);
    a.cmpi(8, 1);
    guard_view(a, Cond::Eq);
    a.shr(12, 4, 12);
    a.padd(8, 0, 12);
    a.movi(2, 0);
    a.movi(3, 0);
    let end = a.here();
    a.bcc(Cond::Al, 0);
    let at = a.here();
    patch(a, dynamic, Cond::Eq, at)?;
    a.movi(12, 1);
    a.padd(8, 0, 12);
    a.movi(12, 32);
    a.padd(8, 2, 12);
    let at = a.here();
    patch(a, end, Cond::Al, at)?;
    a.movi(8, 0);
    Ok(())
}
// Static length tags are odd and a dynamic vector has tag zero.
// Reserve two for None on the protected wire. Clear both pairs so
// an inactive payload can never convey authority.
const NO_TEMPLATE: i32 = 2;
fn absent_template(a: &mut Asm64) {
    for r in 0..4 {
        a.movi(r, 0);
    }
    a.movi(4, NO_TEMPLATE);
}
fn check_optional_template(a: &mut Asm64) -> Result<(), String> {
    a.cmpi(4, NO_TEMPLATE);
    let some = a.here();
    a.bcc(Cond::Ne, 0);
    absent_template(a);
    let done = a.here();
    a.bcc(Cond::Al, 0);
    let at = a.here();
    patch(a, some, Cond::Ne, at)?;
    check_template(a)?;
    let at = a.here();
    patch(a, done, Cond::Al, at)
}
fn save_tail(a: &mut Asm64, next: &mut Slots, slot: u32) -> Home {
    a.plocal(10, slot);
    a.pstore(2, 10, 0);
    let Home::Scalar(tag) = save(a, next, 4) else {
        unreachable!()
    };
    Home::Tail(slot, tag)
}
fn format_address(a: &mut Asm64, h: Home, r: u8) -> Result<(), String> {
    match h {
        Home::FormatRef(slot, true) => a.plocal(r, slot),
        Home::FormatRef(slot, false) => {
            a.plocal(10, slot);
            a.pload(r, 10, 0);
        }
        _ => return Err("expected borrowed fmt::Arguments".into()),
    }
    Ok(())
}
fn vector_address(a: &mut Asm64, h: Home, r: u8) -> Result<u32, String> {
    match h {
        Home::Vector(slot, n, off) => {
            a.plocal(r, slot);
            if off != 0 {
                a.movi(12, (2 * off) as i32);
                a.padd(r, r, 12);
            }
            Ok(n)
        }
        Home::IncomingVector(slot, n) => {
            a.plocal(10, slot);
            a.pload(r, 10, 0);
            Ok(n)
        }
        _ => Err("missing protected formatting vector".into()),
    }
}
// PLOAD authenticates the stored pair. Only [0, 0] is null.
// Keep the Argument in R8 for a possible count read.
fn argument_niche(a: &mut Asm64, slot: u32) -> Result<(), String> {
    vector_address(a, Home::IncomingVector(slot, 16), 8)?;
    a.pload(0, 8, 0);
    a.or(0, 0, 1);
    Ok(())
}

fn template(
    a: &mut Asm64,
    sites: &mut Vec<(u64, u32)>,
    data: &super::Data,
    ptr: Home,
    tag: Home,
    optional: bool,
) -> Result<(), String> {
    // A decoded pair must come from the same descriptor. A template
    // borrowed from one value cannot authenticate another value's tail.
    match (ptr, tag) {
        (Home::Template(p), Home::Tail(v, _)) if p + 1 == v => {}
        (Home::MaybeTemplate(p, expected), Home::Tail(v, word))
            if p + 1 == v && expected == word => {}
        (Home::Template(_) | Home::MaybeTemplate(..), _) | (_, Home::Tail(..)) => {
            return Err("mismatched format descriptor fields".into());
        }
        _ => {}
    }
    match ptr {
        Home::Input(slot, _, 0) if matches!(tag, Home::IncomingVector(..)) => {
            a.plocal(10, slot);
            a.pload(0, 10, 0);
        }
        Home::Template(slot) | Home::MaybeTemplate(slot, _) => {
            a.plocal(10, slot);
            a.pload(0, 10, 0);
        }
        Home::Data(id) if data.local[&id].1.is_none() => literal(data, a, sites, id, 0),
        Home::Slice(view) => {
            // Decode the static tag only against the remaining logical window.
            byte_cursor(a, view)?;
            load(a, tag, 4)?;
            a.movi(12, 1);
            a.and(8, 4, 12);
            a.cmpi(8, 1);
            guard_view(a, Cond::Eq);
            a.shr(8, 4, 12);
            a.cmp(8, 2);
            guard_view(a, Cond::Ule);
        }
        _ => return Err("missing protected format template".into()),
    }
    match tag {
        Home::Tail(slot, word) => {
            a.plocal(10, slot);
            a.pload(2, 10, 0);
            load(a, Home::Scalar(word), 4)?;
        }
        Home::IncomingVector(..) | Home::Vector(..) => {
            vector_address(a, tag, 2)?;
            a.movi(4, 0);
        }
        _ => {
            load(a, tag, 4)?;
            a.movi(2, 0);
            a.movi(3, 0);
        }
    }
    // Only optional forwarding preserves None. Borrowing a local or
    // returning Arguments must validate a present descriptor.
    if optional && matches!(ptr, Home::MaybeTemplate(..)) {
        check_optional_template(a)
    } else {
        check_template(a)
    }
}

#[test]
fn link_rs031_reject_mixed_template_fields() {
    for (ptr, tail) in [
        (Home::MaybeTemplate(1, 7), Home::Tail(4, 7)),
        (Home::MaybeTemplate(1, 7), Home::Tail(2, 8)),
        (Home::MaybeTemplate(1, 7), Home::Scalar(7)),
        (Home::Template(1), Home::Tail(4, 7)),
    ] {
        for optional in [false, true] {
            let mut a = Asm64::new();
            assert_eq!(
                template(
                    &mut a,
                    &mut Vec::new(),
                    &Default::default(),
                    ptr,
                    tail,
                    optional
                ),
                Err("mismatched format descriptor fields".into())
            );
            assert_eq!(a.here(), 0);
        }
    }
}

// Only slice lanes use this join representation. Iterators and pointer
// tables have distinct cursor and storage rules even at the same stride.
fn slice_permission(param: &Option<Scalar>) -> Option<bool> {
    match param {
        Some(Scalar::SliceArg(_, _, write)) => Some(*write),
        Some(Scalar::MutSlice(_)) => Some(true),
        None | Some(Scalar::RawSlice(_)) => Some(false),
        _ => None,
    }
}
pub(super) fn stride(param: &Option<Scalar>) -> Option<u32> {
    match param {
        Some(Scalar::Iter(kind) | Scalar::MaybeIter(kind, None)) => Some(kind.stride()),
        None => Some(1),
        Some(Scalar::StrSlots) => Some(16),
        Some(Scalar::NullableMutView | Scalar::NullableSharedView) => Some(1),
        Some(Scalar::PtrSlots) => Some(8),
        Some(
            Scalar::SliceArg(n, ..)
            | Scalar::RawSlice(n)
            | Scalar::MutSlice(n)
            | Scalar::SharedTail(_, n)
            | Scalar::MutTail(_, n),
        ) => Some(*n),
        _ => None,
    }
}
// Check both the sign bit of the length and the end of the protected
// span. PADD authenticates the reference even for an empty slice.
fn check_span(a: &mut Asm64, r: u8, width: u32) {
    if width == 1 {
        a.cmpi(r + 2, 0);
        a.bcc(Cond::Ge, 2);
        a.movi(r, 0);
        a.padd(8, r, r + 2);
    } else {
        // Check prior to multiplication. PADD cannot detect a wrapped
        // product that happens to land inside the backing allocation.
        alu::constant(a, 12, i64::MAX / i64::from(width));
        a.cmp(r + 2, 12);
        guard_view(a, Cond::Ule);
        alu::constant(a, 12, i64::from(width));
        a.mul(12, r + 2, 12);
        a.padd(8, r, 12);
    }
    a.movi(8, 0);
}
// R12 starts as the tail count. Bound it before scaling and adding
// the fixed prefix so a wrapped extent cannot pass the PADD check.
fn tail_bytes(a: &mut Asm64, header: u32, width: u32) {
    alu::constant(a, 8, (i64::MAX - i64::from(header)) / i64::from(width));
    a.cmp(12, 8);
    guard_view(a, Cond::Ule);
    alu::constant(a, 8, i64::from(width));
    a.mul(12, 12, 8);
    a.addi(12, 12, header as i32);
}
fn save_tail_view(
    a: &mut Asm64,
    next: &mut Slots,
    r: u8,
    ptr: u32,
    header: u32,
    width: u32,
    write: bool,
) -> (Home, Home) {
    a.mov(12, r + 2);
    tail_bytes(a, header, width);
    a.padd(8, r, 12);
    a.plocal(10, ptr);
    a.pstore(r, 10, 0);
    let Home::Scalar(length) = save(a, next, 12) else {
        unreachable!()
    };
    (
        Home::Slice(View {
            root: ptr,
            mutable: write,
            length,
            offset: None,
        }),
        save(a, next, r + 2),
    )
}
fn send_tail_view(
    a: &mut Asm64,
    next: &mut Slots,
    h: Home,
    len: Home,
    r: u8,
    header: u32,
    width: u32,
    write: bool,
    returning: bool,
) -> Result<(), String> {
    load(a, len, 12)?;
    tail_bytes(a, header, width);
    let bytes = save(a, next, 12);
    match h {
        Home::Slice(view) if !write || view.mutable => view.address(a, r, bytes, 1),
        Home::Input(..) if write => Err("mutable tail requires writable aggregate".into()),
        Home::Input(..) | Home::Mutable(..) => aggregate_slice(a, h, bytes, 1, r, write),
        Home::Buffer(..) if !returning => aggregate_slice(a, h, bytes, 1, r, write),
        _ => Err("mutable tail requires writable aggregate".into()),
    }
}
fn save_slice(
    a: &mut Asm64,
    next: &mut Slots,
    r: u8,
    ptr: u32,
    width: u32,
    mutable: bool,
) -> (Home, Home) {
    check_span(a, r, width);
    a.plocal(10, ptr);
    a.pstore(r, 10, 0);
    let len = save(a, next, r + 2);
    let bytes = if width == 1 { len } else { save(a, next, 12) };
    let Home::Scalar(slot) = bytes else {
        unreachable!()
    };
    (
        Home::Slice(View {
            root: ptr,
            mutable,
            length: slot,
            offset: None,
        }),
        len,
    )
}

// The wire count is in elements. A thin raw pointer is eight logical
// Rust bytes but occupies one 16-byte tagged cell in the backing table.
// Keep the two endpoints opaque to ordinary scalar memory operations.
fn save_iter(a: &mut Asm64, next: &mut Slots, r: u8, slot: u32, kind: IterKind) -> (Home, Home) {
    let pointers = kind == IterKind::Pointers;
    let view = if pointers || kind == IterKind::Parts {
        check_span(a, r, 16);
        a.plocal(10, slot);
        a.pstore(r, 10, 0);
        // The wire count refers to tagged cells. Rust computes distances
        // and indices using the logical size of the element.
        if kind == IterKind::Parts {
            alu::constant(a, 12, i64::MAX / 24);
            a.cmp(r + 2, 12);
            guard_view(a, Cond::Ule);
        }
        a.movi(8, kind.stride() as i32);
        a.mul(12, r + 2, 8);
        let Home::Scalar(length) = save(a, next, 12) else {
            unreachable!()
        };
        View {
            root: slot,
            offset: None,
            mutable: false,
            length,
        }
    } else {
        let (Home::Slice(view), _) = save_slice(
            a,
            next,
            r,
            slot,
            kind.stride(),
            matches!(kind, IterKind::Mutable(_)),
        ) else {
            unreachable!()
        };
        view
    };
    let wrap = if kind == IterKind::Parts {
        Home::PartCursor
    } else if kind == IterKind::Descriptors {
        Home::Cursor
    } else if pointers {
        Home::PtrCursor
    } else {
        Home::Slice
    };
    (
        wrap(view),
        wrap(View {
            offset: Some(view.length),
            ..view
        }),
    )
}
// A typed null pair carries None. A live one-past cursor with
// zero remaining elements is Some(empty), including across calls.
fn save_maybe_iter(
    a: &mut Asm64,
    next: &mut Slots,
    r: u8,
    slot: u32,
    kind: IterKind,
) -> Result<(Home, Home), String> {
    a.or(8, r, r + 1);
    a.movi(12, 0);
    a.cmpi(8, 0);
    a.bcc(Cond::Eq, 2);
    a.movi(12, 1);
    let Home::Scalar(flag) = save(a, next, 12) else {
        unreachable!()
    };
    a.cmpi(12, 0);
    let absent = a.here();
    a.bcc(Cond::Eq, 0);
    let (first, last) = save_iter(a, next, r, slot, kind);
    patch(a, absent, Cond::Eq, a.here())?;
    let wrap = |h| match h {
        Home::Slice(v) | Home::PtrCursor(v) => Home::MaybeCursor(v, flag, kind),
        _ => unreachable!(),
    };
    Ok((wrap(first), wrap(last)))
}
fn active_cursor(v: View, k: IterKind) -> Home {
    if k == IterKind::Pointers {
        Home::PtrCursor(v)
    } else {
        Home::Slice(v)
    }
}
fn send_maybe_iter(
    a: &mut Asm64,
    first: Home,
    last: Home,
    at: u8,
    packet: Option<u32>,
    kind: IterKind,
) -> Result<(), String> {
    let present = match (first, last) {
        (Home::Scalar(_), _) => {
            load(a, first, 8)?;
            a.cmpi(8, 0);
            guard_view(a, Cond::Eq);
            None
        }
        (Home::MaybeCursor(x, p, k), Home::MaybeCursor(y, q, l))
            if k == kind && l == kind && x.root == y.root =>
        {
            load(a, Home::Scalar(p), 8)?;
            load(a, Home::Scalar(q), 10)?;
            a.cmp(8, 10);
            guard_view(a, Cond::Eq);
            a.cmpi(8, 0);
            let absent = a.here();
            a.bcc(Cond::Eq, 0);
            send_iter(
                a,
                active_cursor(x, k),
                active_cursor(y, k),
                at,
                packet,
                kind,
            )?;
            let end = a.here();
            a.bcc(Cond::Al, 0);
            patch(a, absent, Cond::Eq, a.here())?;
            Some(end)
        }
        _ => return send_iter(a, first, last, at, packet, kind),
    };
    let r = at.min(8);
    a.movi(r, 0);
    a.movi(r + 1, 0);
    if at >= 8 {
        packet_store(a, packet, at, r, true)?;
    }
    a.movi((at + 2).min(8), 0);
    if at + 2 >= 8 {
        packet_store(a, packet, at + 2, 8, false)?;
    }
    if let Some(site) = present {
        patch(a, site, Cond::Al, a.here())?;
    }
    Ok(())
}
// Convert an aligned logical Part offset in R12 to a tagged cell offset.
fn part_offset(a: &mut Asm64) {
    a.movi(10, 24);
    a.udiv(8, 12, 10);
    a.mul(10, 8, 10);
    a.cmp(10, 12);
    guard_view(a, Cond::Eq);
    a.movi(10, 16);
    a.mul(12, 8, 10);
}
fn send_iter(
    a: &mut Asm64,
    first: Home,
    last: Home,
    at: u8,
    packet: Option<u32>,
    kind: IterKind,
) -> Result<(), String> {
    let pointers = kind == IterKind::Pointers;
    let (start, end) = match (first, last, pointers) {
        (Home::PartCursor(x), Home::PartCursor(y), false) if kind == IterKind::Parts => (x, y),
        _ if kind == IterKind::Parts => return Err("expected protected parts".into()),
        (Home::Cursor(x), Home::Cursor(y), false) if kind == IterKind::Descriptors => (x, y),
        (Home::Slice(_), _, false) if kind == IterKind::Descriptors => {
            return Err("expected descriptor table".into());
        }
        (Home::Slice(x), Home::Slice(y), false)
        | (Home::PtrCursor(x), Home::PtrCursor(y), true) => (x, y),
        _ => return Err("unprotected or mismatched iterator".into()),
    };
    if matches!(kind, IterKind::Mutable(_)) && !(start.mutable && end.mutable) {
        return Err("shared cursor in mutable iterator".into());
    }
    if start.root != end.root {
        return Err("unrelated iterator endpoints".into());
    }
    load(a, Home::Scalar(start.length), 8)?;
    end.position(a, 12)?;
    a.cmp(12, 8);
    guard_view(a, Cond::Ule);
    start.position(a, 8)?;
    a.cmp(8, 12);
    guard_view(a, Cond::Ule);
    a.sub(8, 12, 8);
    element_count(a, kind.stride());
    if at + 2 >= 8 {
        packet_store(a, packet, at + 2, 8, false)?;
    } else {
        a.mov(at + 2, 8);
    }
    start.position(a, 12)?;
    if kind == IterKind::Parts {
        part_offset(a);
    } else if pointers {
        a.add(12, 12, 12);
    }
    a.plocal(10, start.root);
    let r = at.min(8);
    a.pload(r, 10, 0);
    a.padd(r, r, 12);
    if at >= 8 {
        packet_store(a, packet, at, 8, true)?;
    }
    Ok(())
}

// Reject partial trailing elements before exporting an element count.
fn element_count(a: &mut Asm64, stride: u32) {
    if stride > 1 {
        a.movi(10, stride as i32);
        a.udiv(12, 8, 10);
        a.mul(10, 12, 10);
        a.cmp(8, 10);
        guard_view(a, Cond::Eq);
        a.mov(8, 12);
    }
}

// The root remains a tagged pair. Only the byte displacement is an
// integer. The length is the original logical extent, which can be
// shorter than the backing allocation.
#[derive(Clone, Copy, PartialEq, Eq)]
struct View {
    mutable: bool,
    root: u32,
    length: u32,
    offset: Option<u32>,
}
impl View {
    fn position(self, a: &mut Asm64, r: u8) -> Result<(), String> {
        if let Some(slot) = self.offset {
            load(a, Home::Scalar(slot), r)?;
        } else {
            a.movi(r, 0);
        }
        Ok(())
    }
    fn save_position(mut self, a: &mut Asm64, next: &mut Slots) -> Home {
        let Home::Scalar(slot) = save(a, next, 0) else {
            unreachable!()
        };
        self.offset = Some(slot);
        Home::Slice(self)
    }
    fn snapshot_cursor(
        self,
        a: &mut Asm64,
        next: &mut Slots,
        source: Home,
    ) -> Result<Home, String> {
        self.position(a, 0)?;
        let Home::Slice(v) = self.save_position(a, next) else {
            unreachable!()
        };
        Ok(if matches!(source, Home::Raw(_)) {
            Home::Raw(v)
        } else if matches!(source, Home::PartCursor(_)) {
            Home::PartCursor(v)
        } else if matches!(source, Home::PtrCursor(_)) {
            Home::PtrCursor(v)
        } else {
            Home::Slice(v)
        })
    }
    // R1 holds a signed byte delta. The current position and length
    // are <= isize::MAX, so unsigned comparison also rejects underflow.
    // One-past is legal only until a byte is read.
    fn advance(self, a: &mut Asm64, next: &mut Slots, subtract: bool) -> Result<Home, String> {
        self.position(a, 0)?;
        if subtract {
            a.sub(0, 0, 1)
        } else {
            a.add(0, 0, 1)
        }
        load(a, Home::Scalar(self.length), 2)?;
        a.cmp(0, 2);
        guard_view(a, Cond::Ule);
        Ok(self.save_position(a, next))
    }
    fn address(self, a: &mut Asm64, r: u8, len: Home, width: u32) -> Result<(), String> {
        // Re-slicing can shorten the view but never extend its end.
        if width != 1 || self.offset.is_some() || len != Home::Scalar(self.length) {
            self.position(a, 12)?;
            load(a, Home::Scalar(self.length), 8)?;
            a.cmp(12, 8);
            guard_view(a, Cond::Ule);
            a.sub(12, 8, 12);
            if width != 1 {
                alu::constant(a, 8, i64::from(width));
                a.udiv(12, 12, 8);
            }
            load(a, len, 8)?;
            a.cmp(8, 12);
            guard_view(a, Cond::Ule);
        }
        if self.offset.is_some() {
            self.position(a, 12)?;
        }
        a.plocal(10, self.root);
        a.pload(r, 10, 0);
        if self.offset.is_some() {
            a.padd(r, r, 12);
        }
        Ok(())
    }
    fn access(self, a: &mut Asm64, disp: i32, bytes: u32, bare: bool) -> Result<(), String> {
        self.position(a, 0)?;
        if disp != 0 {
            alu::constant(a, 1, i64::from(disp));
            a.add(0, 0, 1);
        }
        if !bare {
            load(a, Home::Scalar(self.length), 1)?;
            a.cmp(0, 1);
            guard_view(a, Cond::Ult);
            if bytes > 1 {
                a.sub(1, 1, 0);
                a.cmpi(1, bytes as i32);
                guard_view(a, Cond::Uge);
            }
        }
        a.plocal(10, self.root);
        a.pload(8, 10, 0);
        a.padd(8, 8, 0);
        Ok(())
    }
    fn read(self, a: &mut Asm64, disp: i32, bytes: u32, bare: bool) -> Result<(), String> {
        self.access(a, disp, bytes, bare)?;
        a.pread(0, 8, u64::from(bytes.min(8)));
        if bytes == 16 {
            a.movi(12, 8);
            a.padd(8, 8, 12);
            a.pread(1, 8, 8);
        }
        Ok(())
    }
}
// Cursor positions are byte offsets, including the one-past position.
fn step_view(h: Home, kind: IterKind) -> Result<View, String> {
    match (h, kind) {
        (Home::Raw(v) | Home::Slice(v), IterKind::Plain(_))
        | (Home::PtrCursor(v), IterKind::Pointers)
        | (Home::PartCursor(v), IterKind::Parts)
        | (Home::Cursor(v), IterKind::Descriptors) => Ok(v),
        _ => Err("incompatible NonNull cursor".into()),
    }
}
fn protect_cursor(
    a: &mut Asm64,
    h: Home,
    x: Home,
    y: Option<Home>,
    width: Option<u32>,
) -> Result<Home, String> {
    if matches!(x, Home::PartCursor(_)) || matches!(y, Some(Home::PartCursor(_))) {
        let Home::Slice(v) = h else { unreachable!() };
        v.position(a, 12)?;
        part_offset(a);
        return Ok(Home::PartCursor(v));
    }
    if matches!(x, Home::PtrCursor(_)) || matches!(y, Some(Home::PtrCursor(_))) {
        let Home::Slice(v) = h else { unreachable!() };
        v.position(a, 0)?;
        cursor_alignment(a, 0, 8);
        return Ok(Home::PtrCursor(v));
    }
    if matches!(x, Home::Cursor(_)) || matches!(y, Some(Home::Cursor(_))) {
        let Home::Slice(v) = h else { unreachable!() };
        v.position(a, 0)?;
        cursor_alignment(a, 0, width.unwrap_or(16));
        Ok(Home::Cursor(v))
    } else {
        Ok(h)
    }
}
// R0 is a slot-aligned Rust byte position, R1 the logical byte limit.
// A protected pointer occupies eight logical bytes and a 16-byte tag.
// Return the address in R8, without reading a possibly uninitialized slot.
fn pointer_cell(a: &mut Asm64, root: u32, table: u32) {
    a.cmp(0, 1);
    guard_view(a, Cond::Ult);
    a.add(12, 0, 0);
    a.cmp(12, 0);
    guard_view(a, Cond::Uge);
    if table != 0 {
        alu::constant(a, 10, i64::from(table));
        a.add(12, 12, 10);
        a.cmp(12, 10);
        guard_view(a, Cond::Uge);
    }
    a.plocal(10, root);
    a.pload(8, 10, 0);
    a.padd(8, 8, 12);
}

impl super::PointerArray {
    pub(crate) fn project(mut self, delta: u32) -> Option<Self> {
        self.offset = self.offset.checked_sub(delta)?;
        self.tags = self.tags.checked_sub(delta)?;
        Some(self)
    }

    // R0 is the element index and R1 the supplied slice length. The
    // validated array size bounds both shifts before address arithmetic.
    pub(crate) fn select(self, a: &mut Asm64, root: u32) {
        alu::constant(a, 12, i64::from(self.count));
        a.cmp(1, 12);
        guard_view(a, Cond::Eq);
        a.cmp(0, 1);
        guard_view(a, Cond::Ult);
        a.movi(12, 3);
        a.shl(0, 0, 12);
        a.shl(1, 1, 12);
        pointer_cell(a, root, self.tags);
    }
}
fn cursor_alignment(a: &mut Asm64, reg: u8, width: u32) {
    if width == 1 {
        return;
    }
    if width.is_power_of_two() {
        a.movi(12, (width - 1) as i32);
        a.and(12, reg, 12);
    } else {
        a.movi(12, width as i32);
        // Use the division subset supported by the replay machines.
        a.udiv(8, reg, 12);
        a.mul(12, 8, 12);
        a.cmp(12, reg);
        guard_view(a, Cond::Eq);
        return;
    }
    a.cmpi(12, 0);
    guard_view(a, Cond::Eq);
}
// Fault through a null pointer before any out-of-view memory access.
fn cursor(h: Home) -> Option<(u32, Option<u32>)> {
    match h {
        Home::Thin(root, _, _) => Some((root, None)),
        Home::Raw(v) | Home::Slice(v) => Some((v.root, v.offset)),
        _ => None,
    }
}
fn position(a: &mut Asm64, pos: Option<u32>, r: u8) -> Result<(), String> {
    if let Some(slot) = pos {
        load(a, Home::Scalar(slot), r)
    } else {
        a.movi(r, 0);
        Ok(())
    }
}
// Only the all-zero pair is null. PLOAD authenticates both halves.
// The same LeafNode pointer addresses either a leaf or an internal
// node. Select exactly one protected load. The other offset may be
// outside the allocation or point into uninitialized edge storage.
fn load_parent(a: &mut Asm64, slot: u32, tags: [i32; 2], height: Home) -> Result<(), String> {
    if matches!(height, Home::Ref(_, 64, false)) {
        ref_address(a, height, 4, 64, false)?;
        a.pread(6, 4, 8);
    } else {
        load(a, height, 6)?;
    }
    a.plocal(10, slot);
    a.pload(8, 10, 0);
    a.cmpi(6, 0);
    a.bcc(Cond::Eq, 3);
    a.pload(0, 8, tags[1]);
    a.bcc(Cond::Al, 2);
    a.pload(0, 8, tags[0]);
    Ok(())
}

#[cfg(test)]
pub(crate) fn parent_probe(a: &mut Asm64, captured: bool) {
    let height = if captured {
        Home::Ref(5, 64, false)
    } else {
        Home::Scalar(4)
    };
    load_parent(a, 3, [32, 128], height).unwrap();
}

fn pointer_truth(a: &mut Asm64, slot: u32) {
    a.plocal(10, slot);
    a.pload(0, 10, 0);
    a.or(0, 0, 1);
}

fn query_base(a: &mut Asm64, root: u32) {
    a.plocal(10, root);
    a.pload(2, 10, 0);
    query_address(a);
}
fn query_address(a: &mut Asm64) {
    a.movi(0, 0x4144);
    a.movi(1, 0);
    a.trap(0);
    a.cmpi(1, 0x4144);
    guard_view(a, Cond::Eq);
}
// The address service authenticates even one-past endpoints. The upper
// half identifies the backing object. Never rebuild a tag from these words.
fn endpoint_positions(a: &mut Asm64, left: Home, right: Home) -> Result<(), String> {
    for (i, h) in [left, right].into_iter().enumerate() {
        thin_address(a, h, 2, 0)?;
        if i == 0 {
            a.pmov(4, 2);
        }
        query_address(a);
        if i == 0 {
            a.mov(6, 0);
        }
    }
    check_endpoints(a);
    Ok(())
}

// The core unsigned offset precondition sees erased byte pointers.
// Check both original tags before handing it a span rooted at the origin.
fn record_distance(a: &mut Asm64, left: Home, right: Home, stride: u32) -> Result<(), String> {
    let (Home::Opaque(x, false), Home::Opaque(y, false)) = (left, right) else {
        return Err("missing record endpoints".into());
    };
    if stride == 0 {
        return Err("zero record stride".into());
    }
    // Anka TC169 checks both live views, including their exact bounds
    // and union guards. Two equal address words alone cannot prove that.
    thin_address(a, Home::Thin(x, 0, false), 2, 0)?;
    thin_address(a, Home::Thin(y, 0, false), 6, 0)?;
    a.movi(4, stride as i32);
    a.movi(5, 0);
    a.movi(1, 14);
    a.movi(0, 33);
    a.trap(0);
    // TC169 returns a signed element count. Rust requires a nonnegative
    // gap that fits isize in bytes. CLIF still performs the final division.
    alu::constant(a, 12, i64::MAX / i64::from(stride));
    a.cmp(0, 12);
    guard_view(a, Cond::Ule);
    a.movi(12, stride as i32);
    a.mul(6, 0, 12);
    a.mov(0, 6);
    thin_address(a, Home::Thin(y, 0, false), 2, 0)?;
    Ok(())
}

// Check the original slice, not just the backing allocation. The three
// starts are 0, 4q and 7q. Each recursive subrange contains q elements.
// Never move the payload or either of its two protected slice tags.
fn pivot_starts(a: &mut Asm64, base: Home, count: Home, starts: [Home; 3]) -> Result<(), String> {
    let Home::Opaque(root, false) = base else {
        return Err("missing pivot slice".into());
    };
    for (candidate, factor) in starts.into_iter().zip([0, 4, 7]) {
        let slot = match candidate {
            Home::Thin(id, 0, false) | Home::Opaque(id, false) => id,
            _ => return Err("missing pivot endpoint".into()),
        };
        endpoint_positions(a, Home::Thin(slot, 0, false), Home::Thin(root, 0, false))?;
        a.sub(6, 0, 1);
        load(a, count, 8)?;
        if factor == 0 {
            a.cmpi(8, 8);
            guard_view(a, Cond::Uge);
            alu::constant(a, 12, i64::MAX / 80);
            a.cmp(8, 12);
            guard_view(a, Cond::Ule);
            a.movi(12, 80);
            a.mul(12, 8, 12);
            a.padd(10, 2, 12);
        }
        a.movi(12, 3);
        a.shr(8, 8, 12);
        a.movi(12, factor * 48);
        a.mul(8, 8, 12);
        a.cmp(6, 8);
        guard_view(a, Cond::Eq);
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn pivot_probe(a: &mut Asm64) {
    // The caller supplies length and the byte position of the last sample.
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.pstore(0, 2, 0);
    a.plocal(2, 4);
    a.movi(12, 4 * 48);
    a.padd(4, 0, 12);
    a.pstore(4, 2, 0);
    a.plocal(2, 5);
    a.padd(4, 0, 9);
    a.pstore(4, 2, 0);
    store(a, Home::Scalar(6), 8);
    let base = Home::Opaque(3, false);
    let b = Home::Opaque(4, false);
    let c = Home::Opaque(5, false);
    pivot_starts(a, base, Home::Scalar(6), [Home::Thin(3, 0, false), b, c]).unwrap();
    record_distance(a, c, base, 48).unwrap();
    a.movi(12, 48);
    a.udiv(0, 0, 12);
}

#[cfg(test)]
pub(crate) fn prefix_probe(a: &mut Asm64) {
    let mut records = record::Records::default();
    let i = Inst::from_u32(0);
    records.layouts.insert(
        2,
        record::Layout {
            size: 24,
            fields: vec![
                (0, Scalar::Int(64, false)),
                (8, Scalar::Opaque),
                (16, Scalar::Int(64, false)),
            ],
        },
    );
    records.snapshots.insert(i, 4);
    records.mutable_continuations.insert(2, i64::MIN);
    // The live prefix is four bytes even though the backing slot has eight.
    store(a, Home::Scalar(5), 9);
    a.plocal(0, 2);
    a.pwrite(8, 0, 8);
    let (tags, regs, _) = layout(
        &[Some(Scalar::NullableMutView), Some(Scalar::Opaque)],
        false,
        true,
        &Returns::Record(24, records.layouts[&2].fields.clone()),
    ).unwrap();
    assert_eq!(tags, [1001, 1001, 1, 1, 1001]);
    assert_eq!(regs, [2, 4, 6]);
    a.plocal(2, 3);
    a.movi(4, 4);
    a.movi(5, 1);
    a.plocal(6, 2);
    receive_nullable_view(a, regs[0]).unwrap();
    a.pstore(0, 6, 32);
    a.movi(12, 16);
    a.padd(6, 6, 12);
    a.pwrite(2, 6, 8);
    let mut next = Slots {
        free: vec![6, 7],
        count: 0,
        pointers: 0,
    };
    let h = records
        .read(
            &Default::default(),
            a,
            &mut next,
            i,
            Home::Buffer(2, 24, 0),
            8,
            types::I64,
        )
        .unwrap();
    let Home::Slice(v) = records.byte_view(a, h).unwrap() else {
        unreachable!()
    };
    assert!(v.mutable);
    v.address(a, 0, Home::Scalar(5), 1).unwrap();
    load(a, Home::Scalar(5), 12).unwrap();
    a.cmpi(12, 0);
    a.bcc(Cond::Eq, 6);
    a.movi(8, 1);
    a.sub(12, 12, 8);
    a.padd(0, 0, 12);
    a.movi(8, 73);
    a.pwrite(8, 0, 1);
    a.plocal(0, 3);
    a.movi(12, 3);
    a.padd(0, 0, 12);
    a.pread(0, 0, 1);
}

fn check_endpoints(a: &mut Asm64) {
    a.mov(1, 0);
    a.mov(0, 6);
    a.movi(12, 32);
    a.shr(8, 0, 12);
    a.shr(9, 1, 12);
    a.cmp(8, 9);
    guard_view(a, Cond::Eq);
    a.cmpi(8, 0);
    guard_view(a, Cond::Ne);
    // Distinct frame slots can share a backing object. Check that each
    // capability also permits reaching the other position, including its end.
    a.sub(8, 0, 1);
    a.padd(10, 2, 8);
    a.sub(8, 1, 0);
    a.padd(10, 4, 8);
}
// Equal-origin forward offsets have the same ordering as their addresses.
// A wrapping negative displacement can cross the origin. In that case
// add the authenticated base in temporary registers before comparing.
fn compare_positions(
    a: &mut Asm64,
    root: u32,
    x: Option<u32>,
    y: Option<u32>,
) -> Result<(), String> {
    position(a, x, 0)?;
    position(a, y, 1)?;
    a.or(8, 0, 1);
    a.cmpi(8, 0);
    let forward = a.here();
    a.bcc(Cond::Ge, 0);
    query_base(a, root);
    a.mov(8, 0);
    position(a, x, 0)?;
    position(a, y, 1)?;
    a.add(0, 8, 0);
    a.add(1, 8, 1);
    let end = a.here();
    patch(a, forward, Cond::Ge, end)
}

// Only expose the residue for a constant power-of-two alignment.
// The RS03 address model reserves bits 32..64 for object identity.
fn alignment(a: &mut Asm64, h: Home, mask: i64) -> Result<(), String> {
    let (root, pos, neg) = match h {
        Home::NegCursor(root, pos) => (root, pos, true),
        Home::Cursor(v) => (v.root, v.offset, false),
        Home::Opaque(root, false) => (root, None, false),
        _ => {
            let (root, pos) = cursor(h).ok_or("invalid alignment cursor")?;
            (root, pos, false)
        }
    };
    if !(0..=u32::MAX as i64).contains(&mask) || !(mask as u64 + 1).is_power_of_two() {
        return Err("invalid pointer alignment mask".into());
    }
    query_base(a, root);
    position(a, pos, 1)?;
    a.add(0, 0, 1);
    if neg {
        a.movi(1, 0);
        a.sub(0, 1, 0);
    }
    alu::constant(a, 1, mask);
    a.and(0, 0, 1);
    Ok(())
}

fn guard_view(a: &mut Asm64, ok: Cond) {
    a.bcc(ok, 3);
    a.movi(8, 0);
    a.pread(8, 8, 1);
}

// A byte copy must stay inside both the logical object and the
// underlying capability. PADD checks the one-past cursor before the
// first write. R4 and R6 hold the two cursors across the loop.
fn copy_span(a: &mut Asm64, h: Home, count: Home, r: u8, write: bool) -> Result<(), String> {
    let limit = match h {
        Home::Thin(slot, n, writable) if n != 0 && (!write || writable) => {
            a.plocal(10, slot);
            a.pload(r, 10, 0);
            None
        }
        Home::Raw(view) | Home::Slice(view) if !write || view.mutable => {
            view.address(a, r, count, 1)?;
            None
        }
        Home::Cell(_, bits) | Home::Ref(_, bits, _) => {
            ref_address(a, h, r, bits, write)?;
            Some(bits / 8)
        }
        Home::Indexed {
            bytes,
            displacement,
            ..
        } => {
            // Authenticate the displacement before subtracting. Compare the
            // count to the remaining span without forming offset + count.
            field_address(a, h, 0, write, r)?;
            load(a, Home::Scalar(displacement), 12)?;
            alu::constant(a, 8, i64::from(bytes));
            a.sub(8, 8, 12);
            a.cmp(1, 8);
            guard_view(a, Cond::Ule);
            None
        }
        Home::Input(..) if write => return Err("copy into read-only input".into()),
        Home::Buffer(..) | Home::Mutable(..) | Home::Input(..) | Home::Output(..) => {
            result_address(a, h, r)?;
            Some(extent(h)?)
        }
        _ => return Err("invalid protected copy operand".into()),
    };
    if let Some(n) = limit {
        a.cmpi(1, n as i32);
        guard_view(a, Cond::Ule);
    }
    a.padd(8, r, 1);
    Ok(())
}
// TC134 SYS_BYTE_PAIR validates the complete writable and readable
// ranges in one service call. The result describes overlap only, never
// addresses. R2:R3 and R4:R5 stay at their original bases throughout.
fn memmove(a: &mut Asm64, dst: Home, src: Home, count: Home) -> Result<(), String> {
    load(a, count, 1)?;
    a.cmpi(1, 0);
    guard_view(a, Cond::Ge);
    copy_span(a, src, count, 4, false)?;
    copy_span(a, dst, count, 2, true)?;
    a.mov(6, 1);
    a.movi(0, 31);
    a.trap(0);
    a.cmpi(0, 2);
    guard_view(a, Cond::Ule);
    a.cmpi(1, 0);
    let empty = a.here();
    a.bcc(Cond::Eq, 0);
    // Forward for disjoint ranges and dst <= src. Backward only when
    // the first write would otherwise destroy a later source byte.
    a.movi(6, 0);
    a.movi(7, 1);
    a.cmpi(0, 2);
    let forward = a.here();
    a.bcc(Cond::Ne, 0);
    a.sub(6, 1, 7);
    a.movi(7, -1);
    let again = a.here();
    patch(a, forward, Cond::Ne, again)?;
    a.padd(8, 4, 6);
    a.pread(0, 8, 1);
    a.padd(8, 2, 6);
    a.pwrite(0, 8, 1);
    a.add(6, 6, 7);
    a.movi(12, 1);
    a.sub(1, 1, 12);
    a.cmpi(1, 0);
    a.bcc(Cond::Ne, again - a.here());
    let end = a.here();
    patch(a, empty, Cond::Eq, end)
}

// Only a verified exclusive reborrow can write projection metadata.
// Never copy it as data or use it to fabricate a protected reference.
fn table_projection(
    a: &mut Asm64,
    base: u8,
    count: u32,
    delta: u32,
    kind: CopyElement,
) -> Result<(), String> {
    let (marker, tags, optional) = kind.projection().ok_or("missing array projection")?;
    a.movi(12, marker as i32);
    a.padd(8, base, 12);
    a.movi(10, count as i32);
    a.movi(11, (delta | u32::from(optional)) as i32);
    let again = a.here();
    a.movi(12, 16);
    a.shl(6, 10, 12);
    a.or(6, 6, 11);
    a.pwrite(6, 8, 4);
    a.movi(12, 1);
    a.sub(10, 10, 12);
    a.cmpi(10, 0);
    let last = a.here();
    a.bcc(Cond::Eq, 0);
    a.movi(12, kind.size() as i32);
    a.padd(8, 8, 12);
    a.movi(12, tags as i32 - kind.size() as i32);
    a.add(11, 11, 12);
    a.cmpi(10, 0);
    a.bcc(Cond::Ne, again - a.here());
    patch(a, last, Cond::Eq, a.here())
}

// Compare unsigned distances in both directions. Adjacent spans are legal.
fn disjoint(a: &mut Asm64, x: u8, nx: u8, y: u8, ny: u8) {
    for (start, end, len) in [(x, y, nx), (y, x, ny)] {
        a.sub(12, end, start);
        a.cmp(12, len);
        guard_view(a, Cond::Uge);
    }
}

// R1 holds the element count. Check the remaining logical extent and
// the sidecar endpoint before returning its relative offset in R0.
fn table_displacement(a: &mut Asm64, base: u8, kind: CopyElement) -> Result<(), String> {
    let (marker, tags, optional) = kind.projection().ok_or("missing table projection")?;
    let size = kind.size() as i32;
    a.movi(12, marker as i32);
    a.padd(10, base, 12);
    a.pread(0, 10, 4);
    a.movi(12, 16);
    a.shr(12, 0, 12);
    a.cmp(1, 12);
    guard_view(a, Cond::Ule);
    a.cmpi(12, 4080 / size);
    guard_view(a, Cond::Ule);
    a.movi(10, size);
    a.mul(10, 12, 10);
    a.movi(12, 7);
    a.and(12, 0, 12);
    a.cmpi(12, i32::from(optional));
    guard_view(a, Cond::Eq);
    a.movi(12, 0xfff8);
    a.and(0, 0, 12);
    a.cmpi(0, 4080);
    guard_view(a, Cond::Ule);
    a.cmp(0, 10);
    guard_view(a, Cond::Uge);
    a.padd(10, base, 0);
    a.movi(12, tags as i32);
    a.mul(12, 1, 12);
    a.padd(10, 10, 12);
    Ok(())
}

// R4/R2 hold the payloads, R6/R7 their authenticated addresses, R1 the
// count. Keep tag checks separate from the
// plain byte service, which rejects any protected cell.
fn table_cursors(a: &mut Asm64, kind: CopyElement, overlap: bool) -> Result<(), String> {
    let (_, tags, _) = kind.projection().ok_or("missing table projection")?;
    let size = kind.size() as i32;
    for (base, address, tag) in [(4, 6, 8), (2, 7, 9)] {
        table_displacement(a, base, kind)?;
        a.add(tag, address, 0);
    }
    a.movi(12, size);
    a.mul(10, 1, 12);
    a.movi(12, tags as i32);
    a.mul(11, 1, 12);
    if overlap {
        // Overlapping payloads must denote the very same elements in
        // the tag table. Disjoint payloads may not share any tag.
        for (x, y, tx, ty) in [(6, 7, 8, 9), (7, 6, 9, 8)] {
            a.sub(0, y, x);
            a.cmp(0, 10);
            let separate = a.here();
            a.bcc(Cond::Uge, 0);
            a.movi(12, size);
            a.udiv(10, 0, 12);
            a.mul(12, 10, 12);
            a.cmp(0, 12);
            guard_view(a, Cond::Eq);
            a.movi(12, tags as i32);
            a.mul(10, 10, 12);
            a.sub(12, ty, tx);
            a.cmp(10, 12);
            guard_view(a, Cond::Eq);
            let checked = a.here();
            a.bcc(Cond::Eq, 0);
            patch(a, separate, Cond::Uge, a.here())?;
            a.sub(12, ty, tx);
            a.cmp(12, 11);
            guard_view(a, Cond::Uge);
            patch(a, checked, Cond::Eq, a.here())?;
            a.movi(12, size);
            a.mul(10, 1, 12);
        }
    } else {
        disjoint(a, 8, 11, 9, 11);
    }
    disjoint(a, 6, 10, 9, 11);
    disjoint(a, 7, 10, 8, 11);
    // Preserve the unsigned destination displacement for memmove.
    a.sub(0, 7, 6);
    a.sub(12, 8, 6);
    a.sub(11, 9, 7);
    a.padd(6, 4, 12);
    a.padd(8, 2, 11);
    Ok(())
}

fn copy_pointer_table(
    a: &mut Asm64,
    src: u32,
    dst: u32,
    count: Home,
    element: CopyElement,
    overlap: bool,
    data: &super::Data,
) -> Result<(), String> {
    if matches!(element, CopyElement::Empty) {
        // Core already checked the pointer preconditions. No bytes or tags.
        return Ok(());
    }
    let stride = element.stride();
    for (i, root) in [src, dst].into_iter().enumerate() {
        a.plocal(10, root);
        a.pload(2, 10, 0);
        load(a, count, 4)?;
        check_span(a, 2, stride);
        query_address(a);
        a.mov(6 + i as u8, 0);
    }
    load(a, count, 1)?;
    a.movi(12, stride as i32);
    a.mul(10, 1, 12);
    if !overlap {
        disjoint(a, 6, 10, 7, 10);
    }
    a.cmpi(1, 0);
    let empty = a.here();
    a.bcc(Cond::Eq, 0);
    a.plocal(10, src);
    a.pload(4, 10, 0);
    let layout = if let CopyElement::Record { layout, tags, .. } = element {
        let l =
            record::Layout::argument(Scalar::Typed(layout), data).ok_or("missing move layout")?;
        if l.physical() != l.size.next_multiple_of(16) + tags || l.size != element.size() {
            return Err("inconsistent move layout".into());
        }
        Some(l)
    } else {
        None
    };
    let mut done = vec![empty];
    if overlap {
        a.cmp(6, 7);
        done.push(a.here());
        a.bcc(Cond::Eq, 0);
    }
    if element.projection().is_some() {
        table_cursors(a, element, overlap)?;
    } else {
        a.sub(0, 7, 6);
    }
    if overlap {
        a.cmp(0, 10);
        let forward = a.here();
        a.bcc(Cond::Uge, 0);
        // dst starts inside src. Begin one past the last element.
        table_loop(a, element, true, layout.as_ref())?;
        done.push(a.here());
        a.bcc(Cond::Eq, 0);
        patch(a, forward, Cond::Uge, a.here())?;
    }
    table_loop(a, element, false, layout.as_ref())?;
    for site in done {
        patch(a, site, Cond::Eq, a.here())?;
    }
    Ok(())
}

fn table_loop(
    a: &mut Asm64,
    element: CopyElement,
    back: bool,
    layout: Option<&record::Layout>,
) -> Result<(), String> {
    let stride = element.stride();
    let tags = element.projection().map_or(0, |(_, n, _)| n);
    let advance = |a: &mut Asm64, direction: i32, end: bool| {
        for (base, width) in [(2, stride), (4, stride), (6, tags), (8, tags)] {
            if width == 0 {
                break;
            }
            a.movi(12, direction * width as i32);
            if end {
                a.mul(12, 1, 12);
            }
            a.padd(base, base, 12);
        }
    };
    if back {
        advance(a, 1, true);
    }
    let again = a.here();
    if back {
        advance(a, -1, false);
    }
    transfer_element(a, element, layout)?;
    if !back {
        advance(a, 1, false);
    }
    a.movi(12, 1);
    a.sub(1, 1, 12);
    a.cmpi(1, 0);
    a.bcc(Cond::Ne, again - a.here());
    Ok(())
}

// R4/R2 address the source/destination payloads, R6/R8 their tags.
fn transfer_element(
    a: &mut Asm64,
    element: CopyElement,
    layout: Option<&record::Layout>,
) -> Result<(), String> {
    match element {
        CopyElement::Empty => unreachable!(),
        CopyElement::Record { .. } => layout.ok_or("missing move record")?.move_element(a)?,
        CopyElement::Pointer => {
            a.pload(8, 4, 0);
            a.pstore(8, 2, 0);
        }
        CopyElement::OsString { optional } => {
            a.pread(0, 4, 8);
            a.pwrite(0, 2, 8);
            let absent = if optional {
                a.movi(10, 1);
                a.movi(12, 63);
                a.shl(10, 10, 12);
                a.cmp(0, 10);
                a.movi(10, 0);
                a.movi(11, 0);
                let site = a.here();
                a.bcc(Cond::Eq, 0);
                Some(site)
            } else {
                None
            };
            a.movi(12, 16);
            a.padd(10, 4, 12);
            a.pread(0, 10, 8);
            a.padd(10, 2, 12);
            a.pwrite(0, 10, 8);
            a.pload(10, 6, 0);
            if let Some(site) = absent {
                patch(a, site, Cond::Eq, a.here())?;
            }
            a.pstore(10, 8, 0);
        }
    }
    Ok(())
}

// The reference points at logical bytes inside the node. Its protected
// cells follow the complete allocation, including edges on internal nodes.
fn kv_cell(
    a: &mut Asm64,
    handle: Home,
    root: u32,
    slot: u32,
    (off, width, tags): (u32, u32, [u32; 2]),
    layout: &record::Layout,
    write: bool,
    indexed: bool,
) -> Result<(), String> {
    if width != layout.size {
        return Err("key/value stride mismatch".into());
    }
    result_address(a, handle, 8)?;
    a.movi(12, 8);
    a.padd(10, 8, 12);
    a.pread(0, 10, 8);
    a.movi(12, 16);
    a.padd(10, 8, 12);
    a.pread(1, 10, 8);
    a.movi(12, tags[0] as i32 - off as i32);
    a.cmpi(0, 0);
    a.bcc(Cond::Eq, 2);
    a.movi(12, tags[1] as i32 - off as i32);
    a.movi(
        0,
        (layout.physical() - width.next_multiple_of(16)) as i32 - width as i32,
    );
    a.mul(0, 0, 1);
    a.add(0, 0, 12);
    let (array, local, array_tags, local_tags) = if write { (2, 4, 8, 6) } else { (4, 2, 6, 8) };
    a.plocal(10, root);
    a.pload(array, 10, 0);
    if indexed {
        a.movi(12, width as i32);
        a.mul(12, 12, 1);
        a.padd(array, array, 12);
    }
    a.padd(array_tags, array, 0);
    a.plocal(local, slot);
    a.movi(12, width.next_multiple_of(16) as i32);
    a.padd(local_tags, local, 12);
    layout.move_element(a)
}

// A slice has separate payload and tag strides. Core's single-element
// receiver has its own tag area immediately after its aligned payload.
fn project_cell(
    a: &mut Asm64,
    slot: u32,
    root: u32,
    kind: CopyElement,
    layout: &record::Layout,
    write: bool,
    offset: u32,
) -> Result<(), String> {
    let (array, local, array_tags, local_tags) = if write { (2, 4, 8, 6) } else { (4, 2, 6, 8) };
    a.plocal(10, root);
    a.pload(array, 10, 0);
    a.plocal(local, slot);
    a.movi(12, layout.tagged(0) as i32);
    if matches!(kind, CopyElement::Pointer) {
        a.padd(local, local, 12);
        if offset != 0 {
            alu::constant(a, 12, i64::from(offset));
            a.padd(array, array, 12);
        }
    } else {
        a.padd(local_tags, local, 12);
        a.movi(1, 1);
        table_displacement(a, array, kind)?;
        a.padd(array_tags, array, 0);
    }
    transfer_element(a, kind, Some(layout))
}

fn memcpy(
    a: &mut Asm64,
    dst: Home,
    src: Home,
    count: Home,
    literal_len: Option<u32>,
) -> Result<(), String> {
    load(a, count, 1)?;
    a.cmpi(1, 0);
    let empty = a.here();
    a.bcc(Cond::Eq, 0);
    // PADD interprets a signed displacement.
    guard_view(a, Cond::Gt);
    if let Some(len) = literal_len {
        // SYS_LITERAL supplied R4 before the count was reloaded. Enforce
        // the logical byte length even when backing storage is padded.
        alu::constant(a, 8, i64::from(len));
        a.cmp(1, 8);
        guard_view(a, Cond::Ule);
        a.padd(8, 4, 1);
    } else {
        copy_span(a, src, count, 4, false)?;
    }
    copy_span(a, dst, count, 6, true)?;
    // Forwarding a temporary to its final output field makes this
    // copy redundant. Both ranges have already been checked above.
    if !matches!((dst,src),(Home::Output(_,x),Home::Output(_,y)) if x==y) {
        copy_bytes(a);
    }
    let end = a.here();
    patch(a, empty, Cond::Eq, end)
}

// Non-empty, range-checked spans in R4 and R6, count in R1.
fn copy_bytes(a: &mut Asm64) {
    a.movi(12, 1);
    let again = a.here();
    a.pread(0, 4, 1);
    a.pwrite(0, 6, 1);
    a.padd(4, 4, 12);
    a.padd(6, 6, 12);
    a.sub(1, 1, 12);
    a.cmpi(1, 0);
    a.bcc(Cond::Ne, again - a.here());
}

// Lower only CLIF's trusted memset libcall. Never reconstruct a
// pointer from an integer or permit writes into a by-value input.
fn memset(a: &mut Asm64, dst: Home, byte: Home, count: Home) -> Result<(), String> {
    match dst {
        Home::Cell(..)
        | Home::Ref(_, _, true)
        | Home::Mutable(..)
        | Home::Buffer(..)
        | Home::Output(..)
        | Home::Slice(View { mutable: true, .. })
        | Home::Raw(View { mutable: true, .. }) => {}
        _ => return Err("memset requires protected writable storage".into()),
    }
    // Check the logical remainder and the backing extent before writing.
    // PADD interprets the byte count as a signed displacement.
    load(a, count, 1)?;
    a.cmpi(1, 0);
    guard_view(a, Cond::Ge);
    copy_span(a, dst, count, 4, true)?;
    load(a, byte, 0)?;
    a.cmpi(1, 0);
    let empty = a.here();
    a.bcc(Cond::Eq, 0);
    a.movi(2, 1);
    let again = a.here();
    a.pwrite(0, 4, 1);
    a.padd(4, 4, 2);
    a.sub(1, 1, 2);
    a.cmpi(1, 0);
    a.bcc(Cond::Ne, again - a.here());
    let end = a.here();
    patch(a, empty, Cond::Eq, end)
}

// TC144 assigns R0..R7 first. Higher logical lanes name words of
// the caller's aligned packet. Pointers occupy an even pair in either
// space. PARG indexes the typed snapshot, not a lane or byte offset.
fn packet_store(
    a: &mut Asm64,
    packet: Option<u32>,
    lane: u8,
    src: u8,
    pointer: bool,
) -> Result<(), String> {
    a.plocal(10, packet.ok_or("missing outgoing call packet")?);
    if lane != 8 {
        a.movi(12, 8 * i32::from(lane - 8));
        a.padd(10, 10, 12);
    }
    if pointer {
        a.pstore(src, 10, 0);
    } else {
        a.pwrite(src, 10, 8);
    }
    Ok(())
}

// C byte operations use two aligned protected pairs and one shared
// count. Keep this distinct from a Rust call with two thin pointers.
fn c_byte_query(params: &[Option<Scalar>], ret: &Returns) -> bool {
    matches!(params, [Some(Scalar::Thin(1, false))])
        && matches!(ret,Returns::CInteger(v) if matches!(v.as_slice(),[Scalar::Int(64,false)]))
}

// strlen has no count lane. Before passing a narrower Rust view to
// the C function, verify a terminator exists inside the logical span.
// R0:R1 retains the original pair. R2 is the remaining byte count.
fn check_terminator(a: &mut Asm64) {
    a.movi(3, 0);
    a.movi(4, 1);
    let again = a.here();
    a.cmp(3, 2);
    guard_view(a, Cond::Ult);
    a.padd(8, 0, 3);
    a.pread(5, 8, 1);
    a.add(3, 3, 4);
    a.cmpi(5, 0);
    a.bcc(Cond::Ne, again - a.here());
}

fn byte_ranges(params: &[Option<Scalar>], ret: &Returns) -> bool {
    matches!(ret, Returns::CCopy)
        || matches!(ret,Returns::CInteger(v) if matches!(v.as_slice(),[Scalar::Int(32,true)]))
            && matches!(
                params,
                [
                    Some(Scalar::Thin(1, false)),
                    Some(Scalar::Thin(1, false)),
                    Some(Scalar::Int(64, false))
                ]
            )
}
// Reserve and stage all literal pairs before assigning argument registers.
// A later SYS_LITERAL must not overwrite an earlier argument in R0:R1.
fn may_promote(p: &Option<Scalar>, ranges: bool, multi: bool) -> bool {
    matches!(
        p,
        Some(Scalar::Aggregate(_) | Scalar::Owned(_) | Scalar::Ref { mutable: false, .. })
    ) || (ranges && matches!(p, Some(Scalar::Thin(..))))
        || (multi && stride(p).is_some())
}
fn indirect_result(ret: &Returns) -> bool {
    matches!(
        ret,
        Returns::FloatStatus128
            | Returns::CWideResult
            | Returns::Argument
            | Returns::Aggregate(_)
            | Returns::WakerTable
            | Returns::Record(..)
            | Returns::Option128
            | Returns::Overflow128
    )
}
// A thin pointer's metadata is unit. Keep the displacement symbolic
// across the separate Rust (*const T) -> () call emitted in debug builds.
// Even an out-of-range donor is harmless until an actual memory access.
fn raw_carriers(result: &Returns) -> bool {
    matches!(
        result,
        Returns::NonNull { .. }
            | Returns::ThinCast(..)
            | Returns::RawStep(..)
            | Returns::WithMetadata(..)
            | Returns::UnitMetadata
    )
}
// Slices have two CLIF values and three physical lanes. A wide
// integer has one CLIF value backed by two independent scalar lanes. In
// Anka's register ABI a pointer starts on an even lane and takes two.
// Register numbers >= 8 denote outgoing packet lanes. The hidden
// result contributes a tag but has its own CLIF input before regs[0].
// A tracked caller location occupies the last register entry.
#[derive(PartialEq)]
struct CallPlan {
    tags: Vec<u64>,
    regs: Vec<u8>,
    packet_bytes: usize,
}

impl CallPlan {
    fn new(
        params: &[Option<Scalar>],
        hidden: bool,
        indirect: bool,
        output: &Returns,
    ) -> Result<Self, String> {
        let (tags, regs, packet_bytes) = layout(params, hidden, indirect, output)?;
        if regs.len() != Scalar::clif_count(params) + usize::from(hidden) {
            return Err("call descriptor width mismatch".into());
        }
        Ok(Self {
            tags,
            regs,
            packet_bytes,
        })
    }
}

#[test]
fn link_rs02_mixed_packet_plan() {
    let params = [None, Some(Scalar::NonNull), Some(Scalar::Int(64, false))];
    let plan = CallPlan::new(&params, true, true, &Returns::Aggregate(24)).unwrap();
    // R0 holds sret, R2/R4 the slice, R6 the NonNull tag. Its three
    // scalar metadata words spill before the word and caller location.
    assert_eq!(plan.regs, [2, 4, 6, 11, 12]);
    assert_eq!(plan.tags, [1001, 1001, 1, 1001, 1, 1, 1, 1, 1001]);
    assert_eq!(plan.packet_bytes, 48);
}

fn layout(
    params: &[Option<Scalar>],
    hidden: bool,
    indirect: bool,
    output: &Returns,
) -> Result<(Vec<u64>, Vec<u8>, usize), String> {
    if params
        == [
            Some(Scalar::Formatter),
            Some(Scalar::Int(32, false)),
            Some(Scalar::NullableSharedView),
        ]
        && !hidden
        && !indirect
    {
        return Ok((vec![1001, 1, 1001, 1, 1], vec![0, 2, 4, 6], 0));
    }
    // A fallible slice and its explicit presence flag follow the
    // indirect result. The map_err or ok_or_else capture uses R6:R7.
    if indirect && !hidden && matches!(params,
        [Some(Scalar::NullableMutView), Some(Scalar::Aggregate(16) | Scalar::Opaque)])
    {
        return Ok((vec![1001, 1001, 1, 1, 1001], vec![2, 4, 6], 0));
    }
    if params == [Some(Scalar::NullableMutView)] {
        if indirect || hidden {
            return Err("unsupported nullable slice signature".into());
        }
        return Ok((vec![1001, 1, 1], vec![0, 2], 0));
    }
    // Without provenance the returned raw cursor has no live
    // origin. Its only input is the logical address or a Layout.
    if matches!(output, Returns::ThinCast(1, _)) && !hidden && !indirect {
        match params {
            [Some(Scalar::Int(64, false))] => return Ok((vec![1], vec![0], 0)),
            [
                Some(Scalar::Ref {
                    bits: 128,
                    mutable: false,
                }),
            ] => {
                return Ok((vec![1001], vec![0], 0));
            }
            _ => {}
        }
    }
    // Raw transforms carry the unchanged pair, byte displacement and
    // logical byte limit. No PADD until an actual access is requested.
    if raw_carriers(output) {
        if indirect {
            return Err("indirect raw transform".into());
        }
        let mut tags = vec![1001, 1, 1];
        let mut regs = vec![0];
        match (output, params) {
            (Returns::RawStep(..), [Some(Scalar::Thin(..)), Some(Scalar::Int(64, _))]) => {
                tags.push(1);
                regs.push(4);
            }
            (
                Returns::NonNull { .. } | Returns::ThinCast(..) | Returns::UnitMetadata,
                [Some(Scalar::Thin(..))],
            ) => {}
            (Returns::WithMetadata(..), [Some(Scalar::Thin(..)), Some(Scalar::Thin(_, false))])
                if !hidden =>
            {
                // Independent roots: never assume that the donor aliases
                // the data pointer or materialize either cursor with PADD.
                tags.extend([1001, 1, 1]);
                regs.push(4);
            }
            _ => return Err("unsupported raw transform inputs".into()),
        }
        if hidden {
            tags.push(1001);
            regs.push(if params.len() == 2 { 6 } else { 4 });
        }
        return Ok((tags, regs, 0));
    }
    if matches!(
        params,
        [Some(Scalar::Cursor(_)), Some(Scalar::Cursor(_))]
            | [Some(Scalar::PartPosition), Some(Scalar::PartPosition)]
    ) {
        if indirect {
            return Err("indirect cursor operation".into());
        }
        // R0:R1 base, R2 slot count, R3/R4 logical byte offsets.
        let mut tags = vec![1001, 1, 1, 1];
        let mut regs = vec![3, 4];
        if hidden {
            tags.push(1001);
            regs.push(6);
        }
        return Ok((tags, regs, 0));
    }
    let mut tags = vec![];
    let mut regs = vec![];
    let mut r = if indirect && !matches!(output, Returns::FloatStatus128) {
        tags.push(1001);
        2
    } else {
        0
    };

    let fp_sret = matches!(output, Returns::CWideResult)
        && params.iter().any(|p| matches!(p, Some(Scalar::Float(_))));
    if fp_sret || matches!(output, Returns::Foreign(_)) {
        if fp_sret {
            if !indirect || hidden {
                return Err("invalid FP01 result pointer".into());
            }
            // Replace the private Rust pointer tag with FP03 unsigned char *.
            tags[0] = Scalar::BytePointer.c_tag();
        }
        for param in params {
            tags.push(param.ok_or("invalid C parameter")?.c_tag());
        }
        let regs = anka::anka64::aom::soft_float_registers(output.tag(), &tags)
            .ok_or("invalid FP01 signature or register overflow")?;
        // CLIF handles the result destination separately from ordinary arguments.
        return Ok((tags, regs[usize::from(fp_sret)..].to_vec(), 0));
    }
    for param in params {
        if r > 248 {
            return Err("call packet lane limit".into());
        }
        if matches!(
            param,
            Some(
                Scalar::Vector(_)
                    | Scalar::DynData(_)
                    | Scalar::VTable
                    | Scalar::SharedFormatter(..)
                    | Scalar::StrSlot
                    | Scalar::Formatter
                    | Scalar::Tail
                    | Scalar::Iterator(_)
                    | Scalar::MutAggregate(_)
                    | Scalar::Template(_)
                    | Scalar::Aggregate(_)
                    | Scalar::Owned(_)
                    | Scalar::FormatRef
                    | Scalar::SliceRef(_)
                    | Scalar::Builder(..)
                    | Scalar::SliceReceiver(_)
                    | Scalar::NestedAggregate(_)
                    | Scalar::SlicePair(..)
                    | Scalar::CountedIter(..)
                    | Scalar::IterPair(..)
                    | Scalar::IterGroup(..)
                    | Scalar::FlaggedIter
                    | Scalar::WideIter
                    | Scalar::Typed(_)
                    | Scalar::Closure(..)
                    | Scalar::OwnedRecord(_)
                    | Scalar::Nested(_)
                    | Scalar::Zst(..)
                    | Scalar::Opaque
                    | Scalar::Part
                    | Scalar::NonNull
                    | Scalar::Thin(..)
                    | Scalar::VariantWord(_)
                    | Scalar::TaggedRaw(..)
                    | Scalar::Optional(..)
                    | Scalar::Ref { .. }
            )
        ) {
            r = (r + 1) & !1;
            tags.push(1001);
            regs.push(r);
            r += 2;
            if matches!(param, Some(Scalar::NonNull)) {
                // TC144 aligns the pair and places each trailing scalar
                // independently. R4 and R6 can therefore straddle the packet.
                tags.extend([1, 1, 1]);
                r += 3;
            }
            if matches!(
                param,
                Some(Scalar::VariantWord(_) | Scalar::Tail | Scalar::Optional(..))
            ) {
                tags.push(1);
                r += 1;
            }
            continue;
        }
        if stride(param).is_some() {
            r = (r + 1) & !1;
            tags.push(1001);
            regs.push(r);
            r += 2;
        }
        tags.push(1);
        regs.push(r);
        r += 1;
        // The presence flag is part of the Anka ABI only. Keep the
        // two CLIF operand indices and advance past all four registers.
        if matches!(param, Some(Scalar::NullableSharedView)) {
            if r > 7 {
                return Err("unsupported nullable slice signature".into());
            }
            tags.push(1);
            r += 1;
        }
        if matches!(param, Some(Scalar::Int(128, _) | Scalar::Float(128))) {
            tags.push(1);
            r += 1;
        }
    }
    if hidden {
        r = (r + 1) & !1;
        tags.push(1001);
        regs.push(r);
        r += 2;
    }
    let bytes = (usize::from(r).saturating_sub(8) * 8).next_multiple_of(16);
    Ok((tags, regs, bytes))
}

// Only the private field cell can be redirected. An existing peer
// is already in standalone form and can alias the field at runtime.
fn project_against_peer(
    a: &mut Asm64,
    records: &record::Records,
    slot: u32,
    original: Home,
    view: Home,
    peer: Home,
    fresh: bool,
) -> Result<(), String> {
    let same = if fresh {
        // A wrapper built in this frame cannot alias an incoming field.
        if !matches!(peer, Home::ObjectCell(_)) || !matches!(original, Home::Input(..)) {
            return Err("invalid string comparison".into());
        }
        None
    } else {
        result_address(a, original, 2)?;
        query_address(a);
        a.mov(6, 0);
        match peer {
            Home::BorrowCell(id, _) => {
                a.plocal(8, id);
                a.pload(2, 8, 0);
            }
            Home::Opaque(id, false) => {
                a.plocal(10, id);
                a.pload(8, 10, 0);
                a.pload(2, 8, 0);
            }
            h @ Home::Buffer(..) => {
                let off = records
                    .compact_tag(h)
                    .ok_or("missing comparison peer tag")?;
                result_address(a, h, 8)?;
                a.pload(2, 8, off);
            }
            _ => return Err("invalid comparison peer".into()),
        }
        query_address(a);
        a.cmp(6, 0);
        let site = a.here();
        a.bcc(Cond::Eq, 0);
        Some(site)
    };
    result_address(a, view, 0)?;
    a.plocal(10, slot);
    a.pstore(0, 10, 0);
    if let Some(site) = same {
        patch(a, site, Cond::Eq, a.here())?;
    }
    Ok(())
}

// A CLIF sret address must be a checked incoming capability or a
// private aligned result buffer may supply it.
fn result_address(a: &mut Asm64, h: Home, r: u8) -> Result<(), String> {
    match h {
        Home::Input(slot, _, offset) | Home::Mutable(slot, _, offset) => {
            a.plocal(10, slot);
            a.pload(r, 10, 0);
            if offset != 0 {
                a.movi(12, offset as i32);
                a.padd(r, r, 12);
            }
        }
        Home::Output(_, off) => {
            a.plocal(10, 1);
            a.pload(r, 10, 0);
            if off != 0 {
                a.movi(12, off as i32);
                a.padd(r, r, 12);
            }
        }
        Home::Buffer(slot, _, offset) => {
            a.plocal(r, slot);
            if offset != 0 {
                a.movi(12, offset as i32);
                a.padd(r, r, 12);
            }
        }
        _ => return Err("invalid indirect result authority".into()),
    }
    Ok(())
}

// Keep thin pointers as tagged pairs. Only slice-derived pointers have
// a separate logical byte bound. A scalar can never supply an address.
fn receive_raw(a: &mut Asm64, next: &mut Slots, root: u32, mutable: bool, r: u8) -> Home {
    a.plocal(10, root);
    a.pstore(r, 10, 0);
    let Home::Scalar(pos) = save(a, next, r + 2) else {
        unreachable!()
    };
    let Home::Scalar(length) = save(a, next, r + 3) else {
        unreachable!()
    };
    Home::Raw(View {
        root,
        mutable,
        offset: Some(pos),
        length,
    })
}
fn send_raw(a: &mut Asm64, h: Home, write: bool, r: u8) -> Result<(), String> {
    match h {
        Home::Raw(v) | Home::Slice(v) if !write || v.mutable => {
            a.plocal(10, v.root);
            a.pload(r, 10, 0);
            v.position(a, r + 2)?;
            load(a, Home::Scalar(v.length), r + 3)?;
        }
        Home::Thin(slot, _, w) if !write || w => {
            a.plocal(10, slot);
            a.pload(r, 10, 0);
            a.movi(r + 2, 0);
            // A bare pair has no logical length. Its capability still
            // checks the actual memory range at PADD and PREAD/PWRITE.
            alu::constant(a, r + 3, i64::MAX);
        }
        Home::Ref(_, bits, _) | Home::Cell(_, bits) => {
            ref_address(a, h, r, bits, write)?;
            a.movi(r + 2, 0);
            a.movi(r + 3, (bits / 8) as i32);
        }
        Home::Input(..) | Home::Mutable(..) | Home::Buffer(..) => {
            field_address(a, h, 0, write, r)?;
            a.movi(r + 2, 0);
            a.movi(r + 3, extent(h)? as i32);
        }
        _ => return Err("invalid raw cast argument".into()),
    }
    Ok(())
}
fn byte_cursor(a: &mut Asm64, view: View) -> Result<(), String> {
    // R0:R1 carries the tagged cursor. R2 holds the
    // remaining logical bytes, including zero at the end.
    view.position(a, 12)?;
    load(a, Home::Scalar(view.length), 2)?;
    a.cmp(12, 2);
    guard_view(a, Cond::Ule);
    a.sub(2, 2, 12);
    a.plocal(10, view.root);
    a.pload(0, 10, 0);
    a.padd(0, 0, 12);
    check_span(a, 0, 1);
    Ok(())
}

// Raw retyping transports the same tagged pair. Erased pointers do
// not establish a readable span or authorize a reference reborrow.
fn raw_address(a: &mut Asm64, h: Home, r: u8, n: u32) -> Result<(), String> {
    // read_unaligned copies the representation of a wider element as
    // bytes. A raw byte reborrow preserves the original protected pair.
    if matches!(h, Home::Thin(_, 2 | 4 | 8 | 16, _)) && n == 1 {
        return thin_address(a, h, r, 0);
    }
    thin_address(
        a,
        h,
        r,
        if matches!(h, Home::Thin(_, 0, _)) {
            0
        } else {
            n
        },
    )
}

fn thin_address(a: &mut Asm64, h: Home, r: u8, n: u32) -> Result<(), String> {
    match h {
        Home::Cursor(v) if n == 0 => thin_address(a, Home::Slice(v), r, 0)?,
        Home::Thin(slot, size, _) if size == n || n == 0 => {
            a.plocal(10, slot);
            a.pload(r, 10, 0);
        }
        Home::Raw(view) | Home::Slice(view) => {
            view.position(a, 12)?;
            load(a, Home::Scalar(view.length), 8)?;
            a.cmp(12, 8);
            guard_view(a, Cond::Ule);
            a.sub(8, 8, 12);
            alu::constant(a, 12, i64::from(n));
            a.cmp(8, 12);
            guard_view(a, Cond::Uge);
            view.position(a, 12)?;
            a.plocal(10, view.root);
            a.pload(r, 10, 0);
            a.padd(r, r, 12);
        }
        Home::Ref(_, bits, _) | Home::Cell(_, bits) if n == 0 => ref_address(a, h, r, bits, false)?,
        Home::Ref(..) | Home::Cell(..) => ref_address(a, h, r, n * 8, false)?,
        // NonNull's precondition check sees only the erased data address.
        Home::DynData(slot, _) if n == 0 => {
            a.plocal(10, slot);
            a.pload(r, 10, 0);
        }
        _ => return Err("missing or incompatible thin pointer".into()),
    }
    Ok(())
}

// A nullable view travels in R0:R1, R2 (elements), R3 (presence).
// While spilling its first CLIF word, retain the entire remaining bound.
// Narrow it to the independently stored length only at the return.
fn send_nullable_view(
    a: &mut Asm64,
    width: u32,
    h: Home,
    len: Option<Home>,
    write: bool,
    r: u8,
) -> Result<(), String> {
    // write_prefix uses R0:R1 for the formatter and R2 for Option<char>.
    // The shared view then occupies R4:R5, R6 (length) and R7 (presence).
    debug_assert!(matches!(r, 0 | 2 | 4));
    let (view, absent) = match h {
        Home::Scalar(_) => {
            load(a, h, r)?;
            a.cmpi(r, 0);
            guard_view(a, Cond::Eq);
            for r in r..r + 4 {
                a.movi(r, 0);
            }
            return Ok(());
        }
        Home::Slice(v) => {
            a.movi(r + 3, 1);
            (v, None)
        }
        Home::NullableView(v, present) => {
            load(a, Home::Scalar(present), r + 3)?;
            a.movi(r, 0);
            a.movi(r + 1, 0);
            a.movi(r + 2, 0);
            a.cmpi(r + 3, 0);
            let site = a.here();
            a.bcc(Cond::Eq, 0);
            (v, Some(site))
        }
        _ => return Err("invalid nullable slice view".into()),
    };
    if write && !view.mutable {
        return Err("shared nullable slice".into());
    }
    if let Some(len) = len {
        view.address(a, r, len, width)?;
        load(a, len, r + 2)?;
    } else {
        view.position(a, 12)?;
        load(a, Home::Scalar(view.length), r + 2)?;
        a.cmp(12, r + 2);
        guard_view(a, Cond::Ule);
        a.sub(r + 2, r + 2, 12);
        a.plocal(10, view.root);
        a.pload(r, 10, 0);
        a.padd(r, r, 12);
    }
    check_span(a, r, width);
    if let Some(site) = absent {
        patch(a, site, Cond::Eq, a.here())?;
    }
    Ok(())
}
fn receive_nullable_view(a: &mut Asm64, r: u8) -> Result<(), String> {
    // Validate in place. With an indirect result R2:R3 is
    // the data pair, R4 the length and R5 the presence bit.
    // Never move a protected pair from an absent payload.
    a.cmpi(r + 3, 1);
    guard_view(a, Cond::Ule);
    a.cmpi(r + 3, 0);
    let absent = a.here();
    a.bcc(Cond::Eq, 0);
    check_span(a, r, 1);
    if r != 0 {
        a.pmov(0, r);
    }
    let done = a.here();
    patch(a, absent, Cond::Eq, done)?;
    if r != 0 {
        a.mov(2, r + 2);
        a.mov(3, r + 3);
    }
    Ok(())
}

fn spill_nullable_view(a: &mut Asm64, slot: u32, present: u32, length: u32, mutable: bool) -> Home {
    store(a, Home::Scalar(present), 3);
    store(a, Home::Scalar(length), 2);
    a.cmpi(3, 0);
    a.bcc(Cond::Eq, 3);
    a.plocal(10, slot);
    a.pstore(0, 10, 0);
    Home::NullableView(
        View {
            root: slot,
            length,
            mutable,
            offset: None,
        },
        present,
    )
}
fn save_nullable_view(a: &mut Asm64, next: &mut Slots, slot: u32, mutable: bool) -> (Home, Home) {
    let (Home::Scalar(flag), Home::Scalar(len)) = (reserve(next), reserve(next)) else {
        unreachable!()
    };
    (
        spill_nullable_view(a, slot, flag, len, mutable),
        Home::Scalar(len),
    )
}

// A direct enum tag selects the pointer lane. A valid active pointer
// may itself be null. R12 holds validity independently of its bits.
fn spill_raw(a: &mut Asm64, slot: u32, flag: u32, r: u8, n: u32, w: bool) -> Home {
    store(a, Home::Scalar(flag), 12);
    a.cmpi(12, 0);
    a.bcc(Cond::Eq, 3);
    a.plocal(10, slot);
    a.pstore(r, 10, 0);
    Home::RawPayload(slot, flag, n, w)
}
fn receive_tagged(
    a: &mut Asm64,
    next: &mut Slots,
    slot: u32,
    r: u8,
    tag: Home,
    active: u8,
    n: u32,
    w: bool,
) -> Result<Home, String> {
    load(a, tag, 12)?;
    a.cmpi(12, 1);
    guard_view(a, Cond::Ule);
    if active == 0 {
        a.movi(10, 1);
        a.xor(12, 12, 10);
    }
    let Home::Scalar(flag) = reserve(next) else {
        unreachable!()
    };
    Ok(spill_raw(a, slot, flag, r, n, w))
}
fn raw_pair(a: &mut Asm64, h: Home, n: u32, w: bool, r: u8) -> Result<(), String> {
    match h {
        Home::RawPayload(slot, flag, size, write) if n == size && (!w || write) => {
            load(a, Home::Scalar(flag), 12)?;
            a.movi(r, 0);
            a.movi(r + 1, 0);
            a.cmpi(12, 0);
            a.bcc(Cond::Eq, 3);
            a.plocal(10, slot);
            a.pload(r, 10, 0);
        }
        Home::Thin(slot, size, write) if n == size && (!w || write) => {
            a.plocal(10, slot);
            a.pload(r, 10, 0);
            a.movi(12, 1);
        }
        Home::Raw(v) | Home::Slice(v) if n == 1 && !w && !v.mutable => {
            thin_address(a, h, r, 0)?;
            a.movi(12, 1);
        }
        Home::Scalar(_) => {
            load(a, h, r)?;
            a.cmpi(r, 0);
            guard_view(a, Cond::Eq);
            a.movi(r + 1, 0);
            a.movi(12, 1);
        }
        _ => return Err("incompatible tagged raw payload".into()),
    }
    Ok(())
}
// Never synthesize a pointer from integer bits. Clear the inactive
// representation on every store, including repeated loop iterations.
fn variant_number(a: &mut Asm64, h: Home, r: u8) -> Result<(), String> {
    match h {
        Home::Variant(_, _, number) => load(a, Home::Scalar(number), r)?,
        Home::Scalar(_) => load(a, h, r)?,
        Home::Opaque(_, false) | Home::Thin(..) => a.movi(r, 0),
        _ => return Err("unsupported Result payload".into()),
    }
    Ok(())
}
fn variant_regs(a: &mut Asm64, h: Home, r: u8) -> Result<(), String> {
    // A packet pair occupies R8:R9. Defer its trailing word until
    // the pair has been stored. R10:R11 must remain frame scratch.
    if r < 8 {
        variant_number(a, h, r + 2)?;
    }
    match h {
        Home::Variant(slot, flag, _) => {
            a.plocal(10, slot);
            a.pload(r, 10, 0);
            load(a, Home::Scalar(flag), 12)?;
        }
        Home::Scalar(_) => {
            a.movi(r, 0);
            a.movi(r + 1, 0);
            a.movi(12, 0);
        }
        Home::Opaque(slot, false) | Home::Thin(slot, ..) => {
            a.plocal(10, slot);
            a.pload(r, 10, 0);
            a.movi(12, 1);
        }
        _ => return Err("unsupported Result payload".into()),
    }
    Ok(())
}
// The internal flag is always one for a pointer, regardless of Rust arm order.
fn variant_flag(a: &mut Asm64, active: u8) {
    a.cmpi(12, 1);
    guard_view(a, Cond::Ule);
    if active == 0 {
        a.movi(10, 1);
        a.sub(12, 10, 12);
    }
}
fn send_variant(a: &mut Asm64, tag: Home, h: Home, r: u8, active: u8) -> Result<(), String> {
    // Compare before staging an outgoing packet, which needs R8:R9.
    load(a, tag, 12)?;
    variant_flag(a, active);
    let scalar = match h {
        Home::Variant(_, flag, number) => {
            load(a, Home::Scalar(flag), 8)?;
            a.cmp(8, 12);
            Some(Home::Scalar(number))
        }
        Home::Scalar(_) => {
            a.cmpi(12, 0);
            Some(h)
        }
        Home::Opaque(_, false) | Home::Thin(..) => {
            a.cmpi(12, 1);
            None
        }
        _ => return Err("unsupported Result payload".into()),
    };
    if let Some(number) = scalar {
        // Rust may store null as scalar zero. Only the cleared pair can
        // represent it. Never accept a nonzero integer as a pointer.
        let same = a.here();
        a.bcc(Cond::Eq, 0);
        a.cmpi(12, 1);
        guard_view(a, Cond::Eq);
        load(a, number, 8)?;
        a.cmpi(8, 0);
        guard_view(a, Cond::Eq);
        patch(a, same, Cond::Eq, a.here())?;
    } else {
        guard_view(a, Cond::Eq);
    }
    variant_regs(a, h, r)?;
    load(a, tag, 12)
}
fn spill_variant(a: &mut Asm64, slot: u32, flag: u32, number: u32, r: u8) -> Home {
    a.cmpi(12, 0);
    a.bcc(Cond::Ne, 3);
    a.movi(r, 0);
    a.movi(r + 1, 0);
    a.cmpi(12, 0);
    a.bcc(Cond::Eq, 2);
    a.movi(r + 2, 0);
    store(a, Home::Scalar(flag), 12);
    store(a, Home::Scalar(number), r + 2);
    a.plocal(10, slot);
    a.pstore(r, 10, 0);
    Home::Variant(slot, flag, number)
}
fn save_variant(a: &mut Asm64, next: &mut Slots, slot: u32, r: u8) -> Home {
    let (Home::Scalar(flag), Home::Scalar(number)) = (reserve(next), reserve(next)) else {
        unreachable!()
    };
    spill_variant(a, slot, flag, number, r)
}
fn send_tagged(
    a: &mut Asm64,
    r: u8,
    tag: Home,
    ptr: Home,
    active: u8,
    n: u32,
    w: bool,
) -> Result<(), String> {
    load(a, tag, 12)?;
    a.cmpi(12, 1);
    guard_view(a, Cond::Ule);
    a.movi(r, 0);
    a.movi(r + 1, 0);
    a.cmpi(12, i32::from(active));
    let skip = a.here();
    a.bcc(Cond::Ne, 0);
    raw_pair(a, ptr, n, w, r)?;
    a.cmpi(12, 1);
    guard_view(a, Cond::Eq);
    patch(a, skip, Cond::Ne, a.here())
}

// Anka uses R0:R1 for the pair and R2 for presence. The scalar
// predicate avoids testing the bits of a tagged operand. None never
// spills an untagged value or reloads a stale pair from an earlier Some.
fn spill_optional(a: &mut Asm64, slot: u32, bytes: u32, present: u32, mutable: bool) -> Home {
    spill_optional_at(a, slot, bytes, present, mutable, 0)
}
fn spill_optional_at(
    a: &mut Asm64,
    slot: u32,
    bytes: u32,
    present: u32,
    mutable: bool,
    r: u8,
) -> Home {
    store(a, Home::Scalar(present), r + 2);
    a.cmpi(r + 2, 0);
    a.bcc(Cond::Eq, 3);
    a.plocal(10, slot);
    a.pstore(r, 10, 0);
    Home::Optional {
        slot,
        bytes,
        present,
        mutable,
    }
}
fn save_optional(a: &mut Asm64, next: &mut Slots, slot: u32, bytes: u32, mutable: bool) -> Home {
    let Home::Scalar(present) = reserve(next) else {
        unreachable!()
    };
    spill_optional(a, slot, bytes, present, mutable)
}
// A reference to a descriptor names its whole tagged cell. A one-past
// cursor is a valid iterator endpoint, never a reference to an element.
fn descriptor_address(a: &mut Asm64, v: View, r: u8) -> Result<(), String> {
    v.position(a, 8)?;
    cursor_alignment(a, 8, 16);
    load(a, Home::Scalar(v.length), 12)?;
    a.cmp(8, 12);
    guard_view(a, Cond::Ult);
    a.sub(12, 12, 8);
    a.cmpi(12, 16);
    guard_view(a, Cond::Uge);
    a.mov(12, 8);
    a.plocal(10, v.root);
    a.pload(r, 10, 0);
    a.padd(r, r, 12);
    Ok(())
}

fn optional_address(a: &mut Asm64, h: Home, n: u32, write: bool) -> Result<(), String> {
    optional_at(a, h, n, write, 0, 2)
}
// The presence word follows the even-aligned pair. Never read or spill
// an absent capability, and leave earlier argument lanes intact.
fn optional_at(a: &mut Asm64, h: Home, n: u32, write: bool, r: u8, flag: u8) -> Result<(), String> {
    match h {
        Home::Optional {
            slot,
            bytes,
            present,
            mutable,
        } if bytes == n && (!write || mutable) => {
            load(a, Home::Scalar(present), flag)?;
            a.movi(r, 0);
            a.movi(r + 1, 0);
            a.cmpi(flag, 0);
            a.bcc(Cond::Eq, 3);
            a.plocal(10, slot);
            a.pload(r, 10, 0);
        }
        Home::Scalar(_) => {
            // Rust represents the null niche as a single zero word in CLIF.
            load(a, h, r)?;
            a.cmpi(r, 0);
            guard_view(a, Cond::Eq);
            a.movi(r, 0);
            a.movi(r + 1, 0);
            a.movi(flag, 0);
        }
        Home::Cursor(v) if n == 0 && !write => {
            descriptor_address(a, v, r)?;
            a.movi(flag, 1);
        }
        Home::PartCursor(v) if n == 0 && !write => {
            v.position(a, 12)?;
            load(a, Home::Scalar(v.length), 8)?;
            a.cmp(12, 8);
            guard_view(a, Cond::Ult);
            part_offset(a);
            a.plocal(10, v.root);
            a.pload(8, 10, 0);
            a.padd(8, 8, 12);
            a.pload(r, 8, 0);
            a.movi(flag, 1);
        }
        Home::PtrCursor(v) if n == 0 && !write => {
            v.position(a, 8)?;
            cursor_alignment(a, 8, 8);
            load(a, Home::Scalar(v.length), 12)?;
            a.cmp(8, 12);
            guard_view(a, Cond::Ult);
            a.add(12, 8, 8);
            a.plocal(10, v.root);
            a.pload(r, 10, 0);
            a.padd(r, r, 12);
            a.movi(flag, 1);
        }
        Home::Thin(slot, 0, false) | Home::StrSlot(slot) if n == 0 && !write => {
            a.plocal(10, slot);
            a.pload(r, 10, 0);
            a.movi(flag, 1);
        }
        Home::Mutable(_, 16, 0) if n == 0 && write => {
            result_address(a, h, r)?;
            a.movi(flag, 1);
        }
        _ if n == 0 => return Err("invalid opaque option cell".into()),
        Home::Mutable(_, size, 0) if size == n && matches!(n, 1 | 2 | 4) => {
            result_address(a, h, r)?;
            a.movi(flag, 1);
        }
        Home::Input(_, size, _) if !write && size >= n => {
            result_address(a, h, r)?;
            a.movi(flag, 1);
        }
        Home::Cell(..) | Home::Slice(_) | Home::Ref(..) => {
            if write
                && !matches!(
                    h,
                    Home::Cell(..)
                        | Home::Ref(_, _, true)
                        | Home::Slice(View { mutable: true, .. })
                )
            {
                return Err("mutable option requires writable reference".into());
            }
            thin_address(a, h, r, n)?;
            a.movi(flag, 1);
        }
        _ => return Err("unprotected optional reference".into()),
    }
    Ok(())
}

fn save_ref(a: &mut Asm64, slot: u32, r: u8, bits: u32, mutable: bool) -> Home {
    // Check the entire span without reading the referent. R8:R9 is
    // outside the argument window. Only the original pair is spilled.
    a.movi(12, (bits / 8) as i32);
    a.padd(8, r, 12);
    a.movi(8, 0);
    a.plocal(10, slot);
    a.pstore(r, 10, 0);
    Home::Ref(slot, bits, mutable)
}

fn nested_address(a: &mut Asm64, h: Home, r: u8, bits: u32) -> Result<(), String> {
    match h {
        Home::Nested(slot, width, local) if width == bits => {
            if local {
                a.plocal(r, slot);
            } else {
                a.plocal(10, slot);
                a.pload(r, 10, 0);
            }
            Ok(())
        }
        _ => Err("expected matching protected reference cell".into()),
    }
}
// Unwrap only on a path that uses the payload. None has no saved pair.
// Keep the logical referent extent independent of its enclosing enum.
fn optional_borrow(a: &mut Asm64, h: Home, write: bool) -> Result<Home, String> {
    let Home::Optional {
        slot,
        bytes: bytes @ 1..,
        mutable,
        present,
    } = h
    else {
        return Err("invalid optional aggregate".into());
    };
    if write && !mutable {
        return Err("shared optional aggregate".into());
    }
    load(a, Home::Scalar(present), 12)?;
    a.cmpi(12, 1);
    guard_view(a, Cond::Eq);
    Ok(if write {
        Home::Mutable(slot, bytes, 0)
    } else {
        Home::Input(slot, bytes, 0)
    })
}
fn ref_address(a: &mut Asm64, h: Home, r: u8, bits: u32, write: bool) -> Result<(), String> {
    match h {
        Home::Optional {
            slot,
            bytes,
            present,
            mutable,
        } if (!write || mutable) && bits == bytes * 8 => {
            load(a, Home::Scalar(present), 12)?;
            a.cmpi(12, 1);
            guard_view(a, Cond::Eq);
            a.plocal(10, slot);
            a.pload(r, 10, 0);
        }
        Home::Thin(slot, n, writable) if (!write || writable) && bits == n * 8 => {
            a.plocal(10, slot);
            a.pload(r, 10, 0);
        }
        Home::Ref(slot, width, mutable) if bits == width && (!write || mutable) => {
            a.plocal(10, slot);
            a.pload(r, 10, 0);
        }
        Home::Cell(slot, width) if bits == width || (!write && bits == 48 && width == 64) => {
            a.plocal(r, slot)
        }
        _ => return Err("missing or incompatible scalar reference".into()),
    }
    Ok(())
}

fn scalar_access(
    a: &mut Asm64,
    next: &mut Slots,
    h: Home,
    ty: cranelift_codegen::ir::Type,
    value: Option<Home>,
) -> Result<Home, String> {
    let bits = ty.bits();
    if !(ty.is_int() || ty.is_float()) || !matches!(bits, 8 | 16 | 32 | 64 | 128) {
        return Err("invalid scalar access".into());
    }
    if let Some(v) = value {
        if bits == 128 {
            load_wide(a, v, 0)?;
        } else {
            load(a, v, 0)?;
        }
    }
    ref_address(a, h, 8, bits, value.is_some())?;
    let width = u64::from(ty.bytes()).min(8);
    if bits == 128 {
        a.movi(12, 8);
        a.padd(10, 8, 12);
    }
    if let Some(v) = value {
        a.pwrite(0, 8, width);
        if bits == 128 {
            a.pwrite(1, 10, 8);
        }
        Ok(v)
    } else {
        a.pread(0, 8, width);
        if bits == 128 {
            a.pread(1, 10, 8);
            Ok(save_wide(a, next, 0))
        } else {
            Ok(save(a, next, 0))
        }
    }
}

// A tagged spill is a carrier, not a new allocation. The view's Home
// identifies the original record, its remaining extent, offset and access.
// Backing survives erasure only for the explicit NonNull reborrow path.
#[derive(Default, Clone, Copy)]
struct PointerFacts {
    array: Option<super::PointerArray>,
    view: Option<Home>,
    backing: Option<Home>,
    local: bool,
    incoming: bool,
    readable: bool,
}
#[derive(Default)]
struct Provenance {
    guarded_records: BTreeMap<u32, Home>,
    slots: BTreeMap<u32, PointerFacts>,
    has_locals: bool,
}
impl Provenance {
    fn slot(&mut self, id: u32) -> &mut PointerFacts {
        self.slots.entry(id).or_default()
    }
    fn facts(&self, id: u32) -> PointerFacts {
        self.slots.get(&id).copied().unwrap_or_default()
    }
    fn bind(&mut self, id: u32, h: Home) {
        self.slot(id).view = Some(h);
    }
    fn view(&self, id: u32) -> Option<Home> {
        self.facts(id).view
    }
    fn resolve(&self, h: Home) -> Home {
        match h {
            Home::Opaque(id, false) | Home::Thin(id, 0, false) => self.view(id).unwrap_or(h),
            _ => h,
        }
    }
    // Keep nullable evidence out of resolve(), including ordinary loads,
    // stores and joins. Only a checked record argument may use this view.
    fn guarded_record(
        &mut self,
        records: &mut record::Records,
        data: &super::Data,
        slot: u32,
        proof: Option<&(Scalar, bool)>,
    ) -> Result<(), String> {
        if let Some(&(lane, write)) = proof {
            let layout =
                record::Layout::argument(lane, data).ok_or("missing guarded argument layout")?;
            let view = if write {
                Home::Mutable(slot, layout.size, 0)
            } else {
                Home::Input(slot, layout.size, 0)
            };
            self.guarded_records.insert(slot, view);
            records.layouts.insert(slot, layout);
        }
        Ok(())
    }
    fn argument(&self, a: &mut Asm64, h: Home, lane: Scalar) -> Result<Home, String> {
        match self.resolve(h) {
            Home::Opaque(id, false) | Home::Thin(id, 0, false)
                if self.guarded_records.contains_key(&id) =>
            {
                a.plocal(8, id);
                a.pload(0, 8, 0);
                a.or(0, 0, 1);
                a.cmpi(0, 0);
                guard_view(a, Cond::Ne);
                Ok(self.guarded_records[&id])
            }
            Home::Opaque(id, false) if matches!(lane, Scalar::Typed(_)) => self
                .facts(id)
                .backing
                .ok_or_else(|| "missing typed NonNull backing".into()),
            h => Ok(h),
        }
    }
    fn backing(&self, id: u32) -> Option<&Home> {
        self.slots.get(&id)?.backing.as_ref()
    }
    fn local(&self, id: u32) -> bool {
        self.facts(id).local
    }
    fn mark_local(&mut self, id: u32) {
        self.has_locals = true;
        self.slot(id).local = true;
    }
    fn local_origin(&self, h: Home) -> bool {
        match h {
            Home::Nested(_, _, true)
            | Home::Buffer(..)
            | Home::Cell(..)
            | Home::Indexed { local: true, .. } => true,
            Home::Opaque(id, _)
            | Home::Thin(id, ..)
            | Home::Input(id, ..)
            | Home::Mutable(id, ..)
            | Home::Ref(id, ..)
            | Home::Indexed { slot: id, .. } => self.local(id),
            _ => cursor(h).is_some_and(|(slot, _)| self.local(slot)),
        }
    }
    // A copied tag always identifies the selected object. Only facts
    // proved for every source may be attached to its new frame cell.
    // In particular, never rebase a projection with a nonzero displacement.
    fn join(
        &mut self,
        slot: u32,
        sources: &[Value],
        homes: &BTreeMap<Value, Home>,
        records: &mut record::Records,
        data: &super::Data,
    ) {
        let mut common = None;
        let mut descriptor = None;
        let mut write = true;
        let mut readable = true;
        let mut incoming = true;
        for src in sources {
            let Some(&Home::Opaque(id, false)) = homes.get(src) else {
                return;
            };
            let facts = self.facts(id);
            let Some(h @ (Home::Input(root, n, 0) | Home::Mutable(root, n, 0))) = facts.view else {
                return;
            };
            let Some(layout) = records.layouts.get(&root) else {
                return;
            };
            if id != root || layout.size != n || common.is_some_and(|old| old != layout) {
                return;
            }
            // Matching storage is necessary but insufficient for borrows:
            // &T and *const T can have exactly the same physical fields.
            let next = records.descriptor(root);
            if common.is_none() {
                descriptor = next;
            } else if descriptor != next {
                descriptor = None;
            }
            common = Some(layout);
            write &= matches!(h, Home::Mutable(..));
            readable &= facts.readable;
            incoming &= facts.incoming;
        }
        if let Some(layout) = common.cloned() {
            let facts = self.slot(slot);
            facts.view = Some(if write {
                Home::Mutable(slot, layout.size, 0)
            } else {
                Home::Input(slot, layout.size, 0)
            });
            facts.readable = readable;
            facts.incoming = incoming;
            records.layouts.insert(slot, layout);
            if let Some(id) = descriptor {
                records.attach(slot, id, data);
            }
        }
    }
    fn project(&mut self, root: u32, slot: u32, delta: Option<u32>) {
        let source = self.facts(root);
        let dest = self.slot(slot);
        dest.array = source.array.and_then(|array| array.project(delta?));
        dest.local |= source.local;
        dest.incoming |= source.incoming;
        if let (Some(h @ (Home::Input(id, n, at) | Home::Mutable(id, n, at))), Some(d)) =
            (source.view, delta)
        {
            if let (Some(left), Some(offset)) = (n.checked_sub(d), at.checked_add(d)) {
                if left > 0 {
                    dest.view = Some(if matches!(h, Home::Mutable(..)) {
                        Home::Mutable(id, left, offset)
                    } else {
                        Home::Input(id, left, offset)
                    });
                    dest.readable = source.readable;
                }
            }
        }
    }
}
fn extent(h: Home) -> Result<u32, String> {
    match h {
        Home::Mutable(_, n, _)
        | Home::Output(n, _)
        | Home::Input(_, n, _)
        | Home::Buffer(_, n, _) => Ok(n),
        _ => Err("missing aggregate storage".into()),
    }
}
// Unsize plain storage without exposing the padding of a frame cell or
// the remainder of the backing allocation. Divide before comparing so
// an overflowing element count cannot wrap into range.
fn aggregate_slice(
    a: &mut Asm64,
    h: Home,
    len: Home,
    stride: u32,
    r: u8,
    write: bool,
) -> Result<(), String> {
    let bytes = match h {
        Home::Ref(_, bits, _) | Home::Cell(_, bits) => {
            ref_address(a, h, r, bits, write)?;
            bits / 8
        }
        Home::Indexed {
            bytes,
            displacement,
            ..
        } => {
            load(a, len, 8)?;
            load(a, Home::Scalar(displacement), 12)?;
            compare_limit(a, bytes);
            guard_view(a, Cond::Ule);
            alu::constant(a, 10, i64::from(bytes));
            a.sub(10, 10, 12);
            if stride != 1 {
                alu::constant(a, 12, i64::from(stride));
                a.udiv(10, 10, 12);
            }
            a.cmp(8, 10);
            guard_view(a, Cond::Ule);
            return field_address(a, h, 0, write, r);
        }
        Home::Input(..) if write => return Err("mutable slice requires writable view".into()),
        Home::Input(..) | Home::Mutable(..) | Home::Buffer(..) => {
            result_address(a, h, r)?;
            extent(h)?
        }
        Home::Zst(slot, 1, false) if !write && stride == 1 => {
            // &[u8; 0] supplies a protected token but no readable bytes.
            a.plocal(10, slot);
            a.pload(r, 10, 0);
            0
        }
        _ => return Err("unprotected or mismatched slice argument".into()),
    };
    load(a, len, 12)?;
    a.cmpi(12, (bytes / stride) as i32);
    guard_view(a, Cond::Ule);
    Ok(())
}

// A shared Option comparison takes the address of the entire spill.
// Retain the original checked view only if both words are from one
// call and that comparison is the only possible observer of the address.
fn compared_view(
    f: &Function,
    slot: StackSlot,
    data: &super::Data,
) -> Option<(Value, Value, Inst)> {
    let d = &f.dfg;
    let mut addr = None;
    let mut stores = [None; 2];
    for b in f.layout.blocks() {
        for i in f.layout.block_insts(b) {
            match d.insts[i] {
                D::StackLoad {
                    opcode: O::StackAddr,
                    stack_slot,
                    offset,
                } if stack_slot == slot => {
                    if i32::from(offset) != 0 || addr.replace(d.first_result(i)).is_some() {
                        return None;
                    }
                }
                D::StackStore {
                    stack_slot,
                    arg,
                    offset,
                    ..
                } if stack_slot == slot => {
                    let lane = match i32::from(offset) {
                        0 => 0,
                        8 => 1,
                        _ => return None,
                    };
                    if d.value_type(arg) != types::I64
                        || stores[lane].replace((d.resolve_aliases(arg), i)).is_some()
                    {
                        return None;
                    }
                }
                _ => {}
            }
        }
    }
    let addr = addr?;
    for b in f.layout.blocks() {
        for i in f.layout.block_insts(b) {
            if d.inst_values(i).any(|v| d.resolve_aliases(v) == addr) {
                let D::Call { func_ref, .. } = d.insts[i] else {
                    return None;
                };
                let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
                    return None;
                };
                if !data
                    .optional_byte_eq
                    .contains(&f.params.user_named_funcs()[k].index)
                {
                    return None;
                }
            }
        }
    }
    let [(v, first), (n, last)] = [stores[0]?, stores[1]?];
    let call = d.value_def(v).inst()?;
    (d.insts[call].opcode() == O::Call
        && d.inst_results(call) == [v, n]
        && f.layout.next_inst(first) == Some(last))
    .then_some((v, n, last))
}

// The cell address can only be used for this single, whole pointer load.
// Direct stack loads do not expose the cell to another writer.
fn isolated_reload(f: &Function, v: Value) -> Option<(StackSlot, Value)> {
    private_reload(f, v, false)
}
fn private_reload(f: &Function, v: Value, repeated: bool) -> Option<(StackSlot, Value)> {
    let d = &f.dfg;
    let load = d.value_def(v).inst()?;
    let D::Load {
        opcode: O::Load,
        arg,
        offset,
        flags,
    } = d.insts[load]
    else {
        return None;
    };
    if !flags.notrap() || i32::from(offset) != 0 || d.value_type(v) != types::I64 {
        return None;
    }
    let addr = d.resolve_aliases(arg);
    let base = d.value_def(addr).inst()?;
    let D::StackLoad {
        opcode: O::StackAddr,
        stack_slot,
        offset,
    } = d.insts[base]
    else {
        return None;
    };
    if i32::from(offset) != 0 || f.sized_stack_slots[stack_slot].size != 8 {
        return None;
    }
    let mut owner = None;
    for b in f.layout.blocks() {
        for u in f.layout.block_insts(b) {
            match d.insts[u] {
                D::StackStore {
                    stack_slot: s,
                    offset,
                    arg,
                    ..
                } if s == stack_slot => {
                    if owner.is_some() || i32::from(offset) != 0 || d.value_type(arg) != types::I64
                    {
                        return None;
                    }
                    owner = Some(d.resolve_aliases(arg));
                }
                D::StackLoad {
                    opcode: O::StackAddr,
                    stack_slot: s,
                    offset,
                } if s == stack_slot && u != base => {
                    if i32::from(offset) != 0 || !repeated {
                        return None;
                    }
                    let other = d.first_result(u);
                    for block in f.layout.blocks() {
                        for user in f.layout.block_insts(block) {
                            if d.inst_values(user).any(|x| d.resolve_aliases(x) == other)
                                && !matches!(d.insts[user], D::Load { opcode: O::Load, arg, offset, flags }
                                    if flags.notrap() && i32::from(offset)==0 && d.resolve_aliases(arg)==other
                                    && d.value_type(d.first_result(user))==types::I64)
                            {
                                return None;
                            }
                        }
                    }
                }
                _ => {}
            }
            if u != load
                && d.inst_values(u).any(|x| d.resolve_aliases(x) == addr)
                && !(repeated
                    && matches!(d.insts[u],D::Load{opcode:O::Load,arg,offset,flags}
                    if flags.notrap() && i32::from(offset)==0 && d.resolve_aliases(arg)==addr && d.value_type(d.first_result(u))==types::I64))
            {
                return None;
            }
        }
    }
    Some((stack_slot, owner?))
}

// A borrowed cell may be changed by an alias as soon as its address
// leaves the caller. Keep the input only for reads proven to precede it.
fn unexposed_reads(
    f: &Function,
    slot: StackSlot,
    dom: &DominatorTree,
    early_reads: &mut std::collections::BTreeSet<Inst>,
) {
    let d = &f.dfg;
    let mut work = Vec::new();
    let mut reads = Vec::new();
    let mut store = None;
    for b in f.layout.blocks() {
        let mut exposed = false;
        for inst in f.layout.block_insts(b) {
            if matches!(d.insts[inst],D::StackStore {stack_slot,..} if stack_slot==slot)
                && store.replace(inst).is_some()
            {
                return;
            }
            if let D::StackLoad {
                opcode, stack_slot, ..
            } = d.insts[inst]
            {
                if stack_slot == slot {
                    exposed |= opcode == O::StackAddr;
                    if !exposed && opcode == O::StackLoad {
                        reads.push((b, inst));
                    }
                }
            }
        }
        if exposed {
            work.push(b);
        }
    }
    let Some(store) = store else { return };
    if reads.is_empty() {
        return;
    }
    let mut reached = std::collections::BTreeSet::new();
    while let Some(b) = work.pop() {
        let Some(term) = f.layout.last_inst(b) else {
            continue;
        };
        for dest in d.insts[term].branch_destination(&d.jump_tables, &d.exception_tables) {
            let next = dest.block(&d.value_lists);
            if reached.insert(next) {
                work.push(next);
            }
        }
    }
    early_reads.extend(reads.into_iter().filter_map(|(b, i)| {
        (!reached.contains(&b) && dom.dominates(store, i, &f.layout)).then_some(i)
    }));
}

// A single assignment to &T may be captured as &&T by a closure.
// Require a private capture cell and a single shared use of its address.
fn captured_reloads(
    f: &Function,
    dom: &DominatorTree,
    data: &super::Data,
    store: Inst,
    slot: StackSlot,
    owner: usize,
) -> Option<Vec<Inst>> {
    if f.sized_stack_slots[slot].size != 8 || data.pair_captures.is_empty() {
        return None;
    }
    let d = &f.dfg;
    let instructions = || f.layout.blocks().flat_map(|b| f.layout.block_insts(b));
    let only_use = |v| {
        let mut uses =
            instructions().filter(|&i| d.inst_values(i).any(|x| d.resolve_aliases(x) == v));
        let user = uses.next()?;
        uses.next().is_none().then_some(user)
    };
    let mut reads = vec![];
    let mut capture = None;
    for i in instructions() {
        match d.insts[i] {
            D::StackStore { stack_slot, .. } if stack_slot == slot && i != store => return None,
            D::StackLoad {
                opcode,
                stack_slot,
                offset,
            } if stack_slot == slot => {
                if i32::from(offset) != 0
                    || !dom.dominates(store, i, &f.layout)
                    || d.value_type(d.first_result(i)) != types::I64
                {
                    return None;
                }
                if opcode == O::StackLoad {
                    reads.push(i);
                } else if opcode != O::StackAddr || capture.replace(i).is_some() {
                    return None;
                }
            }
            _ => {}
        }
    }
    let save = only_use(d.first_result(capture?))?;
    let D::StackStore {
        stack_slot: temp,
        offset,
        ..
    } = d.insts[save]
    else {
        return None;
    };
    if i32::from(offset) != 0 || f.sized_stack_slots[temp].size != 8 {
        return None;
    }
    let mut load = None;
    for i in instructions() {
        match d.insts[i] {
            D::StackStore { stack_slot, .. } if stack_slot == temp && i != save => return None,
            D::StackLoad {
                opcode,
                stack_slot,
                offset,
            } if stack_slot == temp => {
                if opcode != O::StackLoad
                    || i32::from(offset) != 0
                    || load.replace(i).is_some()
                    || !dom.dominates(save, i, &f.layout)
                    || d.value_type(d.first_result(i)) != types::I64
                {
                    return None;
                }
            }
            _ => {}
        }
    }
    let arg = d.first_result(load?);
    let call = only_use(arg)?;
    let D::Call { func_ref, .. } = d.insts[call] else {
        return None;
    };
    let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
        return None;
    };
    let id = f.params.user_named_funcs()[k].index;
    let (last, rest) = d.inst_args(call).split_last()?;
    (data.pair_captures.get(&id) == Some(&owner)
        && d.resolve_aliases(*last) == arg
        && !rest.iter().any(|&v| d.resolve_aliases(v) == arg))
    .then_some(reads)
}

// All whole-word reads must be dominated by the unique store. The
// private_reload proof also excludes every escape and indirect write.
fn spill_reads(
    f: &Function,
    dom: &DominatorTree,
    i: Inst,
    stack_slot: StackSlot,
    arg: Value,
) -> Option<Vec<Inst>> {
    let d = &f.dfg;
    let mut reads = Vec::new();
    let mut indirect = false;
    for b in f.layout.blocks() {
        for j in f.layout.block_insts(b) {
            match d.insts[j] {
                D::StackLoad {
                    opcode: O::StackLoad,
                    stack_slot: ss,
                    offset,
                } if ss == stack_slot => {
                    if i32::from(offset) != 0 || d.value_type(d.first_result(j)) != types::I64 {
                        return None;
                    }
                }
                D::Load { arg: addr, .. } => {
                    let Some(base) = d.value_def(d.resolve_aliases(addr)).inst() else {
                        continue;
                    };
                    if !matches!(d.insts[base],
                        D::StackLoad { opcode: O::StackAddr, stack_slot: ss, .. } if ss == stack_slot)
                    {
                        continue;
                    }
                    let (ss, owner) = private_reload(f, d.first_result(j), true)?;
                    if ss != stack_slot || owner != d.resolve_aliases(arg) {
                        return None;
                    }
                    indirect = true;
                }
                _ => continue,
            }
            if !dom.dominates(i, j, &f.layout) {
                return None;
            }
            reads.push(j);
        }
    }
    indirect.then_some(reads)
}

// Dereferencing a spilled Box reloads its tag via stack_addr + load.
// Require a single whole-cell definition and no other access through
// its address. Ordinary stack_loads can still move the owner afterwards.
fn boxed_reload(
    f: &Function,
    v: Value,
    expected: usize,
    data: &super::Data,
    child: &record::Layout,
) -> Option<()> {
    let d = &f.dfg;
    let (_, owner) = isolated_reload(f, v)?;
    let D::Call { func_ref, .. } = d.insts[d.value_def(owner).inst()?] else {
        return None;
    };
    let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
        return None;
    };
    let id = f.params.user_named_funcs()[k].index;
    let &(layout, true) = data.guarded_record_results.get(&id)? else {
        return None;
    };
    (*data.boxed_records.get(&id)? == expected && record::Layout::argument(layout, data)? == *child)
        .then_some(())
}

// Last word of a struct moved into a directly tagged enum. Require
// the same offset in the source and payload, followed by the tag store.
fn payload_tail(
    f: &Function,
    store: Inst,
    v: Value,
    ptr: Value,
    at: i32,
    data: &super::Data,
) -> Option<(Inst, StackSlot, u32)> {
    let d = &f.dfg;
    let def = |v| d.value_def(d.resolve_aliases(v)).inst();
    let D::StackLoad {
        opcode: O::StackLoad,
        stack_slot: src,
        offset,
    } = d.insts[def(v)?]
    else {
        return None;
    };
    if at < 0
        || at % 8 != 0
        || i32::from(offset) != at
        || at as u32 + 8 != f.sized_stack_slots[src].size
    {
        return None;
    }
    let D::StackLoad {
        opcode: O::StackAddr,
        stack_slot: dst,
        offset,
    } = d.insts[def(ptr)?]
    else {
        return None;
    };
    if i32::from(offset) != 8 {
        return None;
    }
    let k = f.layout.next_inst(store)?;
    let D::UnaryImm {
        opcode: O::Iconst,
        imm,
    } = d.insts[k]
    else {
        return None;
    };
    let tag = f.layout.next_inst(k)?;
    let D::StackStore {
        arg,
        stack_slot,
        offset,
        ..
    } = d.insts[tag]
    else {
        return None;
    };
    if d.first_result(k) != arg
        || d.value_type(arg) != types::I64
        || stack_slot != dst
        || i32::from(offset) != 0
    {
        return None;
    }
    let size = f.sized_stack_slots[dst].size;
    // Require a complete copy of this exact local into the prefix of
    // the indirect result. An unrelated local of equal size cannot qualify.
    let block = f.layout.inst_block(tag)?;
    let ret = f.layout.last_inst(block)?;
    if d.insts[ret].opcode() != O::Return {
        return None;
    }
    let copy = f.layout.prev_inst(ret)?;
    let D::Call { func_ref, .. } = d.insts[copy] else {
        return None;
    };
    let [out, from, n] = *d.inst_args(copy) else {
        return None;
    };
    if !matches!(
        d.ext_funcs[func_ref].name,
        ExternalName::LibCall(LibCall::Memcpy)
    ) || d.resolve_aliases(out) != d.block_params(f.layout.entry_block()?)[0]
        || record::count(f, n).ok()? != size
        || !matches!(d.insts[def(from)?], D::StackLoad {opcode:O::StackAddr, stack_slot,offset} if stack_slot==dst && i32::from(offset)==0)
    {
        return None;
    }
    let end = *data.enum_prefixes.get(&(size, imm.bits() as u64))?;
    (size % 8 == 0 && end.next_multiple_of(8) == at as u32 + 8).then_some((tag, dst, end))
}

// Rust copies ArgumentType::Count as two words, but initializes only
// the null niche and a u16. Recognize the entire terminal copy so that
// no other load can observe padding or reuse the niche as a pointer.
fn count_copy(f: &Function, block: Block, out: Value) -> Option<(Inst, StackSlot)> {
    let d = &f.dfg;
    let mut tail = f.layout.block_insts(block).rev();
    if d.insts[tail.next()?].opcode() != O::Return {
        return None;
    }
    let mut store = |at: i32| {
        let D::Store {
            opcode: O::Store,
            args: [v, dst],
            offset,
            flags,
        } = d.insts[tail.next()?]
        else {
            return None;
        };
        (flags.notrap()
            && d.resolve_aliases(dst) == out
            && i32::from(offset) == at
            && d.value_type(v) == types::I64)
            .then_some(d.resolve_aliases(v))
    };
    let payload = store(8)?;
    let niche = store(0)?;
    let mut reload = |v, at: i32| {
        let inst = tail.next()?;
        let D::StackLoad {
            opcode: O::StackLoad,
            stack_slot,
            offset,
        } = d.insts[inst]
        else {
            return None;
        };
        (d.first_result(inst) == v && i32::from(offset) == at).then_some((inst, stack_slot))
    };
    let (_, src) = reload(payload, 8)?;
    let (first, slot) = reload(niche, 0)?;
    if src != slot || f.sized_stack_slots[slot].size != 16 {
        return None;
    }
    let D::StackStore {
        arg,
        stack_slot,
        offset,
        ..
    } = d.insts[tail.next()?]
    else {
        return None;
    };
    let def = d.value_def(d.resolve_aliases(arg)).inst()?;
    (stack_slot == slot
        && i32::from(offset) == 0
        && d.value_type(arg) == types::I64
        && matches!(d.insts[def], D::UnaryImm {opcode:O::Iconst,imm} if imm.bits()==0))
    .then_some((first, slot))
}

// Match adjacent wide loads and stores of the same fields in order.
fn whole_assignment(f: &Function, first: Inst, ptr: Value) -> Option<(Value, u32)> {
    let d = &f.dfg;
    let mut store = first;
    let mut load = None;
    let mut base = None;
    for j in 0..=4 {
        let D::Store {
            opcode: O::Store,
            args: [v, dst],
            offset,
            flags,
        } = d.insts[store]
        else {
            return None;
        };
        if !flags.notrap()
            || d.resolve_aliases(dst) != d.resolve_aliases(ptr)
            || i32::from(offset) != 8 * j
            || d.value_type(v) != types::I64
        {
            return None;
        }
        let read = d.value_def(d.resolve_aliases(v)).inst()?;
        let D::Load {
            opcode: O::Load,
            arg,
            offset: pos,
            flags,
        } = d.insts[read]
        else {
            return None;
        };
        if !flags.notrap()
            || pos != offset
            || (j != 0 && (load != Some(read) || base != Some(d.resolve_aliases(arg))))
        {
            return None;
        }
        base = Some(d.resolve_aliases(arg));
        load = f.layout.next_inst(read);
        if load == Some(first) {
            return Some((base?, j as u32 + 1));
        }
        store = f.layout.next_inst(store)?;
    }
    None
}
// Recognize a complete Rust Argument move. A count has a null data
// pointer and a scalar u16 in place of the formatter function.
fn argument_copy(f: &Function, first: Inst, src: Value) -> Option<Value> {
    let d = &f.dfg;
    let second = f.layout.next_inst(first)?;
    let D::Load {
        opcode: O::Load,
        arg,
        offset,
        flags,
    } = d.insts[second]
    else {
        return None;
    };
    if !flags.notrap() || i32::from(offset) != 8 || d.resolve_aliases(arg) != d.resolve_aliases(src)
    {
        return None;
    }
    let store = |i, source, at| {
        let D::Store {
            opcode: O::Store,
            args: [v, dst],
            offset,
            flags,
        } = d.insts[i]
        else {
            return None;
        };
        (flags.notrap()
            && i32::from(offset) == at
            && d.value_type(v) == types::I64
            && d.resolve_aliases(v) == d.first_result(source))
        .then_some(d.resolve_aliases(dst))
    };
    let a = f.layout.next_inst(second)?;
    let b = f.layout.next_inst(a)?;
    let dst = store(a, first, 0)?;
    (store(b, second, 8)? == dst).then_some(dst)
}

// R8 and R6 address whole local arguments. Authenticate the niche
// before choosing between a protected formatter and a numeric count.
fn copy_argument(a: &mut Asm64) -> Result<(), String> {
    a.pload(0, 8, 0);
    a.pstore(0, 6, 0);
    a.or(4, 0, 1);
    a.cmpi(4, 0);
    let count = a.here();
    a.bcc(Cond::Eq, 0);
    a.pload(2, 8, 16);
    a.pstore(2, 6, 16);
    let end = a.here();
    a.bcc(Cond::Al, 0);
    patch(a, count, Cond::Eq, a.here())?;
    a.movi(12, 16);
    a.padd(8, 8, 12);
    a.pread(2, 8, 2);
    a.padd(6, 6, 12);
    a.pwrite(2, 6, 8);
    patch(a, end, Cond::Al, a.here())?;
    Ok(())
}

fn result_size(ret: &Returns) -> u32 {
    if matches!(ret, Returns::CWideResult) {
        16
    } else if let Returns::Aggregate(n) | Returns::Record(n, _) = ret {
        *n
    } else {
        32
    }
}
// Byte tables may exceed the signed 18-bit immediate range.
fn compare_limit(a: &mut Asm64, limit: u32) {
    if limit <= 131071 {
        a.cmpi(12, limit as i32);
    } else {
        alu::constant(a, 10, i64::from(limit));
        a.cmp(12, 10);
    }
}
// A reborrow uses the same logical bounds and permissions as a direct
// field access. Materialize the pair directly in the destination register.
fn field_address(a: &mut Asm64, h: Home, end: u32, write: bool, r: u8) -> Result<(), String> {
    if let Home::Indexed {
        slot,
        local,
        writable,
        start,
        bytes,
        displacement,
    } = h
    {
        if write && !writable {
            return Err("store through read-only aggregate".into());
        }
        // Test before PADD and before either half of a wide write.
        let limit = bytes
            .checked_sub(end)
            .ok_or("indexed field exceeds aggregate")?;
        load(a, Home::Scalar(displacement), 12)?;
        compare_limit(a, limit);
        guard_view(a, Cond::Ule);
        if local {
            a.plocal(r, slot);
        } else {
            a.plocal(10, slot);
            a.pload(r, 10, 0);
        }
        if start != 0 {
            a.movi(10, start as i32);
            a.add(12, 12, 10);
        }
        a.padd(r, r, 12);
    } else {
        if end > extent(h)? || (write && matches!(h, Home::Input(..))) {
            return Err("invalid indirect result field".into());
        }
        result_address(a, h, r)?;
    }
    Ok(())
}

fn result_field(a: &mut Asm64, h: Home, offset: i32, bits: u32, write: bool) -> Result<(), String> {
    transfer_field(a, h, offset, bits, write, false)
}
fn transfer_field(
    a: &mut Asm64,
    h: Home,
    offset: i32,
    bits: u32,
    write: bool,
    bytewise: bool,
) -> Result<(), String> {
    if !matches!(bits, 8 | 16 | 32 | 64 | 128) || offset < 0 {
        return Err("invalid indirect result field".into());
    }
    let end = offset as u32 + bits / 8;
    field_address(a, h, end, write, 8)?;
    let (words, width) = if bits <= 64 {
        (1, (bits / 8) as u64)
    } else {
        (2, 8)
    };
    // cg_clif can copy a byte array with word transfers even at an
    // odd field offset. Both replay engines require aligned PREAD/PWRITE.
    // Split only after checking the entire logical range above.
    let base = match h {
        Home::Input(_, _, off)
        | Home::Mutable(_, _, off)
        | Home::Buffer(_, _, off)
        | Home::Output(_, off) => off,
        Home::Indexed { start, .. } => start,
        _ => unreachable!(),
    };
    let unaligned = bytewise || (u64::from(base) + offset as u64) % width != 0;
    for r in 0..words {
        if unaligned {
            if !write {
                a.movi(r, 0);
            }
            for byte in 0..width as i32 {
                a.movi(12, offset + 8 * i32::from(r) + byte);
                a.padd(10, 8, 12);
                a.movi(12, byte * 8);
                if write {
                    a.shr(3, r, 12);
                    a.pwrite(3, 10, 1);
                } else {
                    a.pread(3, 10, 1);
                    a.shl(3, 3, 12);
                    a.or(r, r, 3);
                }
            }
            continue;
        }
        a.movi(12, offset + 8 * i32::from(r));
        a.padd(10, 8, 12);
        if write {
            a.pwrite(r, 10, width)
        } else {
            a.pread(r, 10, width)
        }
    }
    Ok(())
}

// For a Rust binary128/status return, adapt the private CLIF sret
// object to R0:R1 (float bits) and R2 (status). No padding crosses
// the call, and the full R0..R7 argument window remains available.
fn float_status(a: &mut Asm64, h: Home, write: bool) -> Result<(), String> {
    result_field(a, h, 0, 128, write)?;
    a.movi(12, 16);
    a.padd(10, 8, 12);
    if write {
        a.pwrite(2, 10, 1);
    } else {
        a.pread(2, 10, 1);
    }
    Ok(())
}

fn read_result(
    a: &mut Asm64,
    next: &mut Slots,
    h: Home,
    offset: i32,
    ty: cranelift_codegen::ir::Type,
) -> Result<Home, String> {
    read_field(a, next, h, offset, ty, false)
}

fn read_field(
    a: &mut Asm64,
    next: &mut Slots,
    h: Home,
    offset: i32,
    ty: cranelift_codegen::ir::Type,
    bytewise: bool,
) -> Result<Home, String> {
    if !ty.is_int() && !ty.is_float() {
        return Err("invalid result field type".into());
    }
    transfer_field(a, h, offset, ty.bits(), false, bytewise)?;
    Ok(if ty.bits() <= 64 {
        save(a, next, 0)
    } else {
        save_wide(a, next, 0)
    })
}

fn has_sret(sig: &cranelift_codegen::ir::Signature) -> bool {
    sig.params.first().is_some_and(|p| {
        p.purpose == cranelift_codegen::ir::ArgumentPurpose::StructReturn
            && p.value_type == types::I64
    })
}

// Displacements are signed instruction counts relative to the branch.
fn patch(a: &mut Asm64, site: i32, cond: Cond, target: i32) -> Result<(), String> {
    let delta = target - site;
    if !(-(1 << 21)..1 << 21).contains(&delta) {
        return Err("branch out of range".into());
    }
    let mut b = Asm64::new();
    b.bcc(cond, delta);
    a.words_mut()[site as usize] = b.words_mut()[0];
    Ok(())
}

fn edge(
    records: &record::Records,
    a: &mut Asm64,
    f: &Function,
    homes: &BTreeMap<Value, Home>,
    incoming_options: &std::collections::BTreeSet<u32>,
    dest: BlockCall,
    data: &super::Data,
    sites: &mut Vec<(u64, u32)>,
    jumps: &mut Vec<(i32, Block)>,
) -> Result<(), String> {
    let d = &f.dfg;
    let target = dest.block(&d.value_lists);
    // Block arguments are parallel copies, independent of the call ABI.
    // Flatten only integer/float homes. A protected pointer cannot be copied
    // as an untagged word. Register 1 breaks cycles on loop back edges.
    let mut moves = Vec::new();
    let mut refs = Vec::new();
    let mut zeros = Vec::new();
    let mut literals = Vec::new();
    let mut presence = Vec::new();
    let mut absent = Vec::new();
    for (arg, p) in dest.args(&d.value_lists).zip(d.block_params(target)) {
        let value = arg.as_value().ok_or("exception block argument")?;
        let src = *homes
            .get(&d.resolve_aliases(value))
            .ok_or("unknown edge argument")?;
        let src = if matches!(homes[p], Home::Slice(_)) {
            records.byte_view(a, src)?
        } else {
            src
        };
        match (src, homes[p]) {
            (Home::Opaque(x, false), Home::Opaque(y, false)) => refs.push((Some(x), y)),
            // Whole record references use the same parallel pair copies.
            // Their source types and permissions were checked during planning.
            (Home::Input(x, n, 0), Home::Input(y, m, 0)) if n == m => refs.push((Some(x), y)),
            (Home::Variant(_, flag, number), Home::Scalar(y)) => {
                load(a, Home::Scalar(flag), 12)?;
                a.cmpi(12, 0);
                guard_view(a, Cond::Eq);
                moves.push((Some(number), y));
            }
            (Home::Opaque(_, false), Home::Scalar(y)) => {
                let Home::Scalar(x) = records.integer_word(a, src, d.value_type(value).bits())?
                else {
                    return Err("invalid block argument home".into());
                };
                moves.push((Some(x), y));
            }
            (Home::Scalar(x), Home::Scalar(y)) => moves.push((Some(x), y)),
            (Home::Wide(x, y), Home::Wide(u, v)) => {
                moves.push((Some(x), u));
                moves.push((Some(y), v));
            }
            (Home::Ref(x, b, m), Home::Ref(y, c, n)) if (b, m) == (c, n) => refs.push((Some(x), y)),
            // A caller's optional borrow can supply a reference on the
            // Some edge. Check presence before any parallel copies rewrite
            // predicates or load the potentially uninitialized pair.
            (
                Home::Optional {
                    slot,
                    bytes,
                    present,
                    mutable,
                },
                Home::Ref(dst, bits, write),
            ) if incoming_options.contains(&slot) && bytes * 8 == bits && mutable == write => {
                load(a, Home::Scalar(present), 12)?;
                a.cmpi(12, 1);
                guard_view(a, Cond::Eq);
                refs.push((Some(slot), dst));
            }
            (Home::Thin(x, n, w), Home::Thin(y, m, u)) if n == m && w == u => {
                refs.push((Some(x), y))
            }
            (Home::Data(id), Home::NullableView(v, present))
                if !v.mutable && data.local[&id].1.is_none() =>
            {
                literals.push((id, v));
                presence.push(present);
            }
            (Home::Scalar(_), Home::NullableView(v, present))
                if !v.mutable
                    && matches!(d.value_def(d.resolve_aliases(value)).inst().map(|i|d.insts[i]),Some(D::UnaryImm{opcode:O::Iconst,imm}) if imm.bits()==0) =>
            {
                zeros.extend([present, v.length]);
                absent.push(v.root);
            }
            (Home::Data(id), Home::Slice(v)) if !v.mutable && data.local[&id].1.is_none() => {
                literals.push((id, v));
                zeros.push(v.offset.ok_or("missing slice join offset")?);
            }
            // A tail returned by split_first can have a new root. Move
            // the tag and both byte quantities as parallel copies. The
            // CLIF element count remains an independent block argument.
            (Home::Slice(u), Home::Slice(v)) if u.mutable == v.mutable => {
                refs.push((Some(u.root), v.root));
                moves.push((Some(u.length), v.length));
                let dst = v.offset.ok_or("missing slice join offset")?;
                if let Some(src) = u.offset {
                    moves.push((Some(src), dst));
                } else {
                    zeros.push(dst);
                }
            }
            // Raw cursors keep the same root and extent on every edge. Move
            // only the byte offset, in parallel with the other arguments.
            (Home::Thin(root, _, w), Home::Raw(v)) if root == v.root && w == v.mutable => {
                zeros.push(v.offset.ok_or("missing loop cursor slot")?)
            }
            (Home::Raw(u), Home::Raw(v))
                if (u.root, u.length, u.mutable) == (v.root, v.length, v.mutable) =>
            {
                let dst = v.offset.ok_or("missing loop cursor slot")?;
                if let Some(src) = u.offset {
                    moves.push((Some(src), dst));
                } else {
                    zeros.push(dst);
                }
            }
            _ => return Err("invalid block argument home".into()),
        }
    }
    // The two classes occupy disjoint locals. Break reference cycles
    // with a spare protected pair, never with a scalar stack temporary.
    for (mut moves, protected) in [(moves, false), (refs, true)] {
        moves.retain(|&(src, dst)| src != Some(dst));
        while !moves.is_empty() {
            if let Some(i) = moves
                .iter()
                .position(|&(_, dst)| !moves.iter().any(|&(src, _)| src == Some(dst)))
            {
                let (src, dst) = moves.swap_remove(i);
                if protected {
                    if let Some(slot) = src {
                        a.plocal(10, slot);
                        a.pload(0, 10, 0);
                    }
                    a.plocal(10, dst);
                    a.pstore(if src.is_some() { 0 } else { 2 }, 10, 0);
                } else if let Some(slot) = src {
                    load(a, Home::Scalar(slot), 0)?;
                    store(a, Home::Scalar(dst), 0);
                } else {
                    store(a, Home::Scalar(dst), 1);
                }
            } else {
                let slot = moves[0].1;
                if protected {
                    a.plocal(10, slot);
                    a.pload(2, 10, 0);
                } else {
                    load(a, Home::Scalar(slot), 1)?;
                }
                for (src, _) in &mut moves {
                    if *src == Some(slot) {
                        *src = None;
                    }
                }
            }
        }
    }
    // Materialize immutable literals after all old homes have been
    // consumed. SYS_LITERAL can clobber the parallel-copy scratch pair.
    for (id, v) in literals {
        literal(data, a, sites, id, 0);
        a.plocal(10, v.root);
        a.pstore(0, 10, 0);
        alu::constant(a, 0, data.local[&id].0.len() as i64);
        store(a, Home::Scalar(v.length), 0);
    }
    for root in absent {
        a.movi(0, 0);
        a.movi(1, 0);
        a.plocal(10, root);
        a.pstore(0, 10, 0);
    }
    for dst in presence {
        a.movi(0, 1);
        store(a, Home::Scalar(dst), 0);
    }
    for dst in zeros {
        a.movi(0, 0);
        store(a, Home::Scalar(dst), 0);
    }
    jumps.push((a.here(), target));
    a.bcc(Cond::Al, 0);
    Ok(())
}

// rustc may put the return in a separate block. Follow only empty
// continuations, with no argument moves, side effects or other uses of
// the result. A cycle is not a return.
fn tail_return(f: &Function, call: Inst) -> bool {
    let d = &f.dfg;
    let [result] = d.inst_results(call) else {
        return false;
    };
    let mut next = f.layout.next_inst(call);
    let mut seen = std::collections::BTreeSet::new();
    while let Some(i) = next {
        next = match d.insts[i] {
            D::Jump { destination, .. } => {
                let block = destination.block(&d.value_lists);
                if !d.block_params(block).is_empty() || !seen.insert(block) {
                    return false;
                }
                f.layout.first_inst(block)
            }
            _ if d.insts[i].opcode() == O::Nop => f.layout.next_inst(i),
            _ => {
                return d.insts[i].opcode() == O::Return
                    && matches!(d.inst_args(i), [v] if d.resolve_aliases(*v) == *result);
            }
        };
    }
    false
}

// The pinned adapter has a mutable writer pair and one state borrow.
// Keep the table next to the slot, never on the returning frame.
pub(crate) fn pad_adapter(
    name: &str,
    params: &[Option<Scalar>],
    ret: &Returns,
    hidden: bool,
    data: &super::Data,
) -> Result<Option<Vec<u8>>, String> {
    use Scalar::*;
    let mut a = Asm64::new();
    a.pframe(0);
    let mut sites = vec![];
    let mut writers = vec![];
    let mut character = None;
    let mut calls = vec![];
    let mut signatures = BTreeMap::<&str, Vec<u64>>::new();
    let packets = BTreeMap::new();
    let mut pointers = 1;
    let mut scalars = 1;
    let (export, _, _) = layout(params, hidden, indirect_result(ret), ret)?;

    let is_slot = |s| record::Layout::argument(s, data).is_some_and(|l| l.is_pad());
    match params {
        [Some(s), tail] if is_slot(*s) && matches!(tail, None | Some(Int(32, false))) => {
            pointers = 2;
            scalars = 3;
            let string = tail.is_none();
            let indent = data
                .local
                .iter()
                .find(|(_, (bytes, file, _))| bytes == b"    " && file.is_none())
                .map(|(&id, _)| id)
                .ok_or("missing adapter indent")?;
            a.plocal(10, 1);
            a.pstore(0, 10, 0);
            let length = Home::Scalar(0);
            let start = Home::Scalar(3);
            let end = Home::Scalar(4);
            if string {
                a.plocal(10, 2);
                a.pstore(2, 10, 0);
                store(&mut a, length, 4);
                a.padd(8, 2, 4);
                a.movi(0, 0);
                store(&mut a, start, 0);
            } else {
                store(&mut a, length, 2);
            }
            let dispatch = |a: &mut Asm64, offset| {
                a.plocal(10, 1);
                a.pload(10, 10, 0);
                a.pload(0, 10, 32);
                a.pload(8, 10, 48);
                a.pload(8, 8, offset);
                a.movi(10, 0);
                a.movi(11, 0);
                let site = a.here() as u64 * 4;
                a.pcall();
                site
            };
            let state = |a: &mut Asm64| {
                a.plocal(10, 1);
                a.pload(10, 10, 0);
                a.pload(8, 10, 64);
            };
            let again = a.here();
            let mut done = vec![];
            if string {
                load(&mut a, start, 0)?;
                load(&mut a, length, 4)?;
                a.cmp(0, 4);
                done.push(a.here());
                a.bcc(Cond::Eq, 0);
            }
            state(&mut a);
            a.pread(0, 8, 1);
            a.cmpi(0, 0);
            let skip = a.here();
            a.bcc(Cond::Eq, 0);
            literal(data, &mut a, &mut sites, indent, 2);
            a.movi(4, 4);
            writers.push(dispatch(&mut a, 32));
            a.cmpi(0, 0);
            let error = a.here();
            a.bcc(Cond::Ne, 0);
            let body = a.here();
            patch(&mut a, skip, Cond::Eq, body)?;
            if string {
                // Newline is ASCII. Scanning to the inclusive boundary
                // preserves UTF-8 and forwards one piece per line.
                load(&mut a, start, 4)?;
                load(&mut a, length, 6)?;
                a.plocal(10, 2);
                a.pload(2, 10, 0);
                let scan = a.here();
                a.padd(8, 2, 4);
                a.pread(0, 8, 1);
                a.addi(4, 4, 1);
                a.cmpi(0, 10);
                a.bcc(Cond::Eq, 3);
                a.cmp(4, 6);
                a.bcc(Cond::Ne, scan - a.here());
                store(&mut a, end, 4);
                load(&mut a, start, 6)?;
                a.padd(2, 2, 6);
                a.sub(4, 4, 6);
            } else {
                load(&mut a, length, 2)?;
                a.mov(0, 2);
            }
            state(&mut a);
            a.cmpi(0, 10);
            a.movi(0, 0);
            a.bcc(Cond::Ne, 2);
            a.movi(0, 1);
            a.pwrite(0, 8, 1);
            if string {
                writers.push(dispatch(&mut a, 32));
                load(&mut a, end, 4)?;
                store(&mut a, start, 4);
                a.cmpi(0, 0);
                a.bcc(Cond::Eq, again - a.here());
                let exit = a.here();
                a.bcc(Cond::Al, 0);
                let success = a.here();
                for branch in done {
                    patch(&mut a, branch, Cond::Eq, success)?
                }
                a.movi(0, 0);
                let finish = a.here();
                patch(&mut a, exit, Cond::Al, finish)?;
            } else {
                character = Some((dispatch(&mut a, 48), 1));
            }
            let finish = a.here();
            patch(&mut a, error, Cond::Ne, finish)?;
        }
        [Some(s)] if is_slot(*s) && matches!(ret, Returns::Thin(24)) => {
            if hidden {
                // unwrap_unchecked still traps on a null pair.
                a.or(8, 0, 1);
                a.cmpi(8, 0);
                guard_view(&mut a, Cond::Ne);
            } else {
                a.pload(2, 0, 32);
                a.or(8, 2, 3);
                a.cmpi(8, 0);
                a.bcc(Cond::Ne, 3);
                a.movi(0, 0);
                a.movi(1, 0);
            }
        }
        [Some(x), Some(y)] if is_slot(*x) && is_slot(*y) && matches!(ret, Returns::Thin(24)) => {
            // Option::insert replaces all three capabilities, even on reuse.
            for off in [32, 48, 64] {
                a.pload(8, 2, off);
                a.pstore(8, 0, off);
            }
        }
        [
            Some(s),
            Some(MutAggregate(1)),
            Some(DynData(true)),
            Some(VTable),
        ]
        | [Some(Formatter), Some(s), Some(MutAggregate(1))]
            if is_slot(*s) && !data.tables.is_empty() =>
        {
            let inline = matches!(ret, Returns::Record(..));
            let [table] = data.tables.values().collect::<Vec<_>>()[..] else {
                return Err("adapter table count".into());
            };
            if !table.writable || table.size != 24 || table.align != 8 || table.methods.len() != 3 {
                return Err("adapter table layout".into());
            }
            if inline {
                // Inlined wrap has (sret, formatter, slot, state).
                a.plocal(10, 1);
                a.pstore(0, 10, 0);
                a.pload(8, 2, 32);
                a.pstore(8, 4, 32);
                a.pload(8, 2, 48);
                a.pstore(8, 4, 48);
                a.pstore(6, 4, 64);
                a.movi(12, 16);
                a.padd(8, 2, 12);
                a.pread(6, 8, 8);
                a.padd(8, 0, 12);
                a.pwrite(6, 8, 8);
                a.pmov(0, 4);
            } else {
                // Out-of-line closure has (slot, state, data, table).
                a.pstore(4, 0, 32);
                a.pstore(6, 0, 48);
                a.pstore(2, 0, 64);
            }
            a.movi(12, 80);
            a.padd(2, 0, 12);
            a.movi(4, 0);
            a.movi(5, 0);
            a.pstore(4, 2, 0);
            for (at, n) in [(16, 24), (24, 8)] {
                a.movi(12, at);
                a.padd(10, 2, 12);
                a.movi(4, n);
                a.pwrite(4, 10, 8);
            }
            for (i, (target, args, result)) in table.methods.iter().enumerate() {
                let (tags, _, _) = layout(args, false, false, result)?;
                if result.tag() != 1 || !matches!(args.first(),Some(Some(lane)) if is_slot(*lane)) {
                    return Err("adapter method signature".into());
                }
                signatures.insert(target.as_str(), tags);
                calls.push((target.as_str(), a.here() as u64 * 4));
                a.pfunc(0);
                a.pstore(4, 2, 32 + 16 * i as i32);
            }
            if inline {
                a.plocal(10, 1);
                a.pload(8, 10, 0);
                a.pstore(0, 8, 32);
                a.pstore(2, 8, 48);
            }
        }
        _ => return Ok(None),
    }
    a.punframe();
    a.ret();
    let object = typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(scalars, pointers, &[])?,
        name,
        &calls,
        &export,
        |s| &signatures[s],
        |s| if s == name { ret.tag() } else { 1 },
    )?;
    Ok(Some(data::attach_writer(
        object,
        data,
        &sites,
        Some(&packets),
        character,
        &writers,
    )?))
}

// Option<&dyn Error> uses two protected pairs. A null first pair carries
// None. Its metadata need not even be initialized in memory.
pub(crate) fn source(
    op: super::SourceOp,
    name: &str,
    params: &[Option<Scalar>],
    ret: &Returns,
    imports: &Imports,
    data: &super::Data,
) -> Result<Vec<u8>, String> {
    use super::SourceOp::*;
    let (export, _, _) = layout(params, false, indirect_result(ret), ret)?;
    let mut a = Asm64::new();
    let mut calls = vec![];
    let mut method = None;
    let mut storage = vec![];
    a.pframe(0);
    match op {
        IsSome => {
            a.pload(0, 0, 0);
            a.or(4, 0, 1);
            a.cmpi(4, 0);
            a.movi(0, 0);
            a.bcc(Cond::Eq, 2);
            a.movi(0, 1);
        }
        SizeHint => {
            let mut targets = imports.values();
            let (symbol, args, result, hidden) = targets.next().ok_or("missing is_some")?;
            if targets.next().is_some()
                || *hidden
                || args.as_slice() != [Some(Scalar::Opaque)]
                || result.tag() != 1
            {
                return Err("invalid is_some".into());
            }
            a.pmov(0, 2);
            a.movi(10, 0);
            a.movi(11, 0);
            calls.push((symbol.as_str(), a.here() as u64 * 4));
            a.call(0);
            // (1,None) or (0,Some(0)). Initialize the inactive payload
            // directly instead of reloading it from uninitialized storage.
            a.parg(4, 0);
            a.pwrite(0, 4, 8);
            a.movi(6, 1);
            a.xor(6, 6, 0);
            a.movi(8, 8);
            a.padd(4, 4, 8);
            a.pwrite(6, 4, 8);
            a.padd(4, 4, 8);
            a.movi(6, 0);
            a.pwrite(6, 4, 8);
        }
        Next | AndThen => {
            let mut targets = imports.values();
            let (symbol, args, result, hidden) =
                targets.next().ok_or("missing error source helper")?;
            if targets.next().is_some()
                || *hidden
                || args.as_slice() != [Some(Scalar::Opaque); 2]
                || !matches!(result, Returns::OptionalError)
            {
                return Err("invalid error source helper".into());
            }
            if op == Next {
                a.pload(0, 0, 0);
            }
            a.or(4, 0, 1);
            a.cmpi(4, 0);
            let none = a.here();
            a.bcc(Cond::Eq, 0);
            if op == Next {
                a.parg(4, 0);
                a.pload(2, 4, 16);
                // Preserve current across and_then, including callbacks
                // that overwrite every caller-saved register.
                storage.push(32);
                a.plocal(4, 2);
                a.pstore(0, 4, 0);
                a.pstore(2, 4, 16);
            }
            a.movi(10, 0);
            a.movi(11, 0);
            calls.push((symbol.as_str(), a.here() as u64 * 4));
            a.call(0);
            if op == Next {
                a.parg(4, 0);
                a.pstore(0, 4, 0);
                a.pstore(2, 4, 16);
                a.plocal(4, 2);
                a.pload(0, 4, 0);
                a.pload(2, 4, 16);
            }
            a.punframe();
            a.ret();
            let end = a.here();
            patch(&mut a, none, Cond::Eq, end)?;
            a.movi(2, 0);
            a.movi(3, 0);
        }
        Dispatch => {
            // Error::source is Rust slot 6 (+48). Three 16-byte
            // entries follow the 32-byte protected header before it.
            a.pload(8, 2, 80);
            a.movi(10, 0);
            a.movi(11, 0);
            method = Some((a.here() as u64 * 4, &[1001, 1001][..]));
            a.pcall();
            // A None result need not define R2:R3. Clear the inactive
            // pair before the caller can spill it as a pointer.
            a.or(4, 0, 1);
            a.cmpi(4, 0);
            a.bcc(Cond::Ne, 3);
            a.movi(2, 0);
            a.movi(3, 0);
        }
    }
    a.punframe();
    a.ret();
    let obj = typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &storage)?,
        name,
        &calls,
        &export,
        |_| {
            if op == SizeHint {
                &[1001]
            } else {
                &[1001, 1001]
            }
        },
        |s| {
            if s == name {
                ret.tag()
            } else if op == SizeHint {
                1
            } else {
                1001
            }
        },
    )?;
    data::attach_method(obj, data, &[], Some(&BTreeMap::new()), method, &[])
}

// Rust orders RawWaker's non-null vtable before its nullable payload.
// Only the two pinned from_fn_ptr statics carry a callable payload.
pub(crate) fn waker(
    op: super::WakeOp,
    name: &str,
    ret: &Returns,
    imports: &Imports,
    data: &super::Data,
) -> Result<Vec<u8>, String> {
    use super::WakeOp::*;
    let mut a = Asm64::new();
    let mut typed = super::Data::default();
    typed.wake_op = Some(op);
    typed.named = data.named.clone();
    let mut sites = vec![];
    let mut calls = vec![];
    let mut method = None;
    a.pframe(0);
    let export: &[u64] = match op {
        New => {
            a.pmov(4, 0);
            a.pmov(0, 2);
            a.pmov(2, 4);
            &[1001, 1001]
        }
        Table => {
            // One 16-byte protected cell per Rust function pointer.
            // The last callback is in the caller's TC144 packet.
            for i in 0..4 {
                typed
                    .callable_args
                    .insert((name.to_owned(), i as usize + 1));
                a.parg(2, i + 1);
                a.pstore(2, 0, 16 * i as i32);
            }
            &[1001, 1001, 1001, 1001, 1001]
        }
        Clone => {
            let mut tables = data.named.iter();
            let (&id, (_, size)) = tables.next().ok_or("missing waker table")?;
            if tables.next().is_some()
                || *size != 32
                || imports.len() != 1
                || !matches!(imports.values().next().unwrap().2, Returns::RawWaker)
            {
                return Err("invalid waker clone".into());
            }
            // Inline the pair constructor here: the data lane is a
            // function token, not an ordinary *const () argument.
            literal(data, &mut a, &mut sites, id, 0);
            a.parg(2, 1);
            &[1001, 1001]
        }
        Wake => {
            a.pmov(8, 2);
            a.movi(10, 0);
            a.movi(11, 0);
            method = Some((a.here() as u64 * 4, &[3][..]));
            a.pcall();
            &[1001, 1001]
        }
        Drop => &[1001, 1001],
        Shim => {
            let mut it = imports.values();
            let (symbol, args, out, hidden) = it.next().ok_or("missing waker closure")?;
            if it.next().is_some()
                || *hidden
                || args.as_slice() != [Some(Scalar::Opaque); 2]
                || out.tag() != ret.tag()
            {
                return Err("invalid waker shim".into());
            }
            a.pmov(2, 0);
            a.plocal(0, 1);
            a.movi(10, 0);
            a.movi(11, 0);
            typed.callable_args.insert((symbol.clone(), 1));
            calls.push((symbol.as_str(), a.here() as u64 * 4));
            a.call(0);
            &[1001]
        }
        AsRef => &[1001],
    };
    match op {
        Shim => {
            typed.callable_args.insert((name.to_owned(), 0));
        }
        Clone | Wake | Drop => {
            typed.callable_args.insert((name.to_owned(), 1));
        }
        _ => {}
    }
    a.punframe();
    a.ret();
    let obj = typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[])?,
        name,
        &calls,
        export,
        |_| &[1001, 1001],
        |_| ret.tag(),
    )?;
    data::attach_method(obj, &typed, &sites, Some(&BTreeMap::new()), method, &[])
}

// Drop is a protected pair, followed by two eight-byte metadata words.
// Each method then occupies a protected pair instead of one Rust word.
fn method_displacement(offset: i32) -> i32 {
    32 + 2 * (offset - 24)
}

// A fresh storage slot has no inactive sidecars to clear. Use the full
// layout for physical tag offsets and the live variant for field reads.
fn copy_owned(
    a: &mut Asm64,
    dst: Home,
    src: Home,
    layout: &record::Layout,
    data: &super::Data,
    lane: usize,
) -> Result<(), String> {
    let transfer = |a: &mut Asm64, active: &record::Layout| {
        record::Records::transfer(a, (dst, layout, 0), (src, layout, 0), active)
    };
    let Some((at, arms)) = data.owned_arms.get(&lane) else {
        return transfer(a, layout);
    };
    result_address(a, src, 4)?;
    a.movi(12, *at as i32);
    a.padd(4, 4, 12);
    a.pread(8, 4, 1);
    a.cmpi(8, arms.len() as i32);
    guard_view(a, Cond::Ult);
    if arms.iter().all(|arm| arm == &arms[0]) {
        return transfer(a, &layout.variant(&arms[0]));
    }
    let mut done = vec![];
    for (tag, arm) in arms.iter().enumerate() {
        a.cmpi(8, tag as i32);
        let next = a.here();
        a.bcc(Cond::Ne, 0);
        transfer(a, &layout.variant(arm))?;
        done.push(a.here());
        a.bcc(Cond::Al, 0);
        let end = a.here();
        patch(a, next, Cond::Ne, end)?;
    }
    let end = a.here();
    for site in done {
        patch(a, site, Cond::Al, end)?;
    }
    Ok(())
}

// Recognize only straight-line forwarding through private spill slots.
// Any conversion, side effect, extra call or altered result uses normal lowering.
fn boxed_forwarder(
    f: &Function,
    params: &[Option<Scalar>],
    data: &super::Data,
    offset: i32,
    owned: Option<&record::Layout>,
) -> Option<(i32, i32)> {
    let layout = record::Layout::argument(data.shared_receiver.or(*params.first()?)?, data)?;
    if layout.size != 16
        || ![0, 8]
            .into_iter()
            .all(|at| matches!(layout.shared_projection(at, 64), Some((_, Scalar::Opaque))))
    {
        return None;
    }
    forwarder(f, offset, owned, None)?;
    Some((layout.tagged(0) as i32, layout.tagged(8) as i32))
}

// For a borrowed object the payload and table already occupy two
// inputs. For a Box both must be loaded from the checked record.
fn forwarder(
    f: &Function,
    offset: i32,
    owned: Option<&record::Layout>,
    borrowed: Option<usize>,
) -> Option<()> {
    let d = &f.dfg;
    let entry = f.layout.entry_block()?;
    let inputs = d.block_params(entry);
    let index = usize::from(has_sret(&f.signature));
    let base = *inputs.get(index)?;
    let mut expected = inputs.to_vec();
    let mut signature = f.signature.clone();
    let mut pair = [None; 2];
    if let Some(pos) = borrowed {
        pair = [Some(*inputs.get(pos)?), Some(*inputs.get(pos + 1)?)];
        expected.remove(pos + 1);
        signature.params.remove(pos + 1);
        expected[index..=pos].rotate_right(1);
        signature.params[index..=pos].rotate_right(1);
    }
    let mut spills = BTreeMap::new();
    let mut copies = BTreeMap::new();
    // Either a full memcpy or ordered word loads and stores must
    // initialize the one private argument slot before dispatch.
    let mut snapshot = None;
    let mut copied = 0;
    let mut words = BTreeMap::new();
    let local = |v| match d.insts[d.value_def(d.resolve_aliases(v)).inst()?] {
        D::StackLoad {
            opcode: O::StackAddr,
            stack_slot,
            offset,
        } if i32::from(offset) == 0 => Some(stack_slot),
        _ => None,
    };
    let mut method = None;
    let mut results = None;
    let mut blocks = f.layout.blocks().peekable();
    while let Some(b) = blocks.next() {
        if b != entry && !d.block_params(b).is_empty() {
            return None;
        }
        for i in f.layout.block_insts(b) {
            let args = d.inst_args(i);
            let origin = |v| {
                let v = d.resolve_aliases(v);
                copies.get(&v).copied().unwrap_or(v)
            };
            match d.insts[i] {
                D::NullAry { opcode: O::Nop } => {}
                D::Jump { destination, .. }
                    if Some(&destination.block(&d.value_lists)) == blocks.peek() => {}
                D::StackLoad {
                    opcode: O::StackAddr,
                    stack_slot,
                    offset,
                } if results.is_none() && i32::from(offset) == 0 && owned.is_some() => {
                    if f.sized_stack_slots[stack_slot].size != owned?.size
                        || snapshot.is_some_and(|s| s != stack_slot)
                        || spills.keys().any(|&(s, _)| s == stack_slot)
                    {
                        return None;
                    }
                    snapshot = Some(stack_slot);
                }
                D::UnaryImm {
                    opcode: O::Iconst, ..
                } if owned.is_some()
                    && record::count(f, d.first_result(i)).ok()? == owned?.size => {}
                D::Call { func_ref, .. }
                    if results.is_none()
                        && owned.is_some()
                        && copied == 0
                        && matches!(
                            d.ext_funcs[func_ref].name,
                            ExternalName::LibCall(LibCall::Memcpy)
                        ) =>
                {
                    let &[dst, src, len] = args else { return None };
                    if local(dst)? != snapshot?
                        || d.resolve_aliases(src) != inputs[index + 1]
                        || record::count(f, len).ok()? != owned?.size
                    {
                        return None;
                    }
                    copied = owned?.size;
                }
                D::Store {
                    opcode: O::Store,
                    args: [v, dst],
                    offset,
                    flags,
                } if flags.notrap() && results.is_none() && owned.is_some() => {
                    if local(dst)? != snapshot?
                        || i32::from(offset) != copied as i32
                        || words.get(&origin(v)) != Some(&copied)
                    {
                        return None;
                    }
                    copied += 8;
                }
                D::StackStore {
                    opcode: O::StackStore,
                    stack_slot,
                    offset,
                    arg,
                } if i32::from(offset) % 8 == 0 && d.value_type(arg).bytes() <= 8 => {
                    if snapshot == Some(stack_slot) {
                        return None;
                    }
                    spills.insert((stack_slot, i32::from(offset)), origin(arg));
                }
                D::StackLoad {
                    opcode: O::StackLoad,
                    stack_slot,
                    offset,
                } if i32::from(offset) % 8 == 0 => {
                    let v = d.first_result(i);
                    let src = *spills.get(&(stack_slot, i32::from(offset)))?;
                    if d.value_type(v) != d.value_type(src) {
                        return None;
                    }
                    copies.insert(v, src);
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset: at,
                    flags,
                } if flags.notrap()
                    && d.value_type(d.first_result(i)) == types::I64
                    && results.is_none() =>
                {
                    let at = i32::from(at);
                    if owned.is_some()
                        && d.resolve_aliases(arg) == inputs[index + 1]
                        && at >= 0
                        && at % 8 == 0
                        && at as u32 + 8 <= owned?.size
                    {
                        words.insert(d.first_result(i), at as u32);
                    } else if borrowed.is_none()
                        && d.resolve_aliases(arg) == base
                        && matches!(at, 0 | 8)
                    {
                        if pair[(at / 8) as usize].replace(d.first_result(i)).is_some() {
                            return None;
                        }
                    } else if at == offset
                        && flags.readonly()
                        && flags.aligned()
                        && origin(arg) == pair[1]?
                        && method.is_none()
                    {
                        method = Some(d.first_result(i));
                    } else {
                        return None;
                    }
                }
                D::CallIndirect {
                    opcode: O::CallIndirect,
                    sig_ref,
                    ..
                } if results.is_none() && d.signatures[sig_ref] == signature => {
                    let (&target, actual) = args.split_first()?;
                    if target != method? || actual.len() != expected.len() {
                        return None;
                    }
                    for (j, &v) in actual.iter().enumerate() {
                        if j == index + 1 && owned.is_some() {
                            if local(v)? != snapshot? || copied != owned?.size {
                                return None;
                            }
                            continue;
                        }
                        let expected = if j == index { pair[0]? } else { expected[j] };
                        if origin(v) != expected {
                            return None;
                        }
                    }
                    results = Some(d.inst_results(i));
                }
                D::MultiAry {
                    opcode: O::Return, ..
                } if blocks.peek().is_none() => {
                    let ret = results?;
                    if args.len() != ret.len()
                        || args.iter().zip(ret).any(|(&v, &r)| origin(v) != r)
                    {
                        return None;
                    }
                    return Some(());
                }
                _ => return None,
            }
        }
    }
    None
}

// Preserve the association of the two words. Neither a stale companion
// nor another slot's metadata can complete an active pair.
fn stored_pair(f: &Function, first: Inst) -> Option<(StackSlot, [Value; 2])> {
    let word = |inst: Inst, at: i32| {
        let D::StackStore {
            stack_slot,
            arg,
            offset,
            ..
        } = f.dfg.insts[inst]
        else {
            return None;
        };
        (i32::from(offset) == at && f.dfg.value_type(arg) == types::I64)
            .then_some((stack_slot, arg))
    };
    let (ss, x) = word(first, 0)?;
    let (other, y) = word(f.layout.next_inst(first)?, 8)?;
    (ss == other && f.sized_stack_slots[ss].size == 16).then_some((ss, [x, y]))
}

// Identify exact scalar or pair reloads. A stack address, partial write
// or unrelated load disqualifies the slot from return-only conversions.
fn return_slots(
    f: &Function,
    eligible: impl Fn(StackSlot) -> bool,
) -> std::collections::BTreeSet<StackSlot> {
    let d = &f.dfg;
    let mut pointer_returns = std::collections::BTreeSet::new();

    let reload = |v: Value, at: i32| {
        let i = d.value_def(d.resolve_aliases(v)).inst()?;
        let D::StackLoad {
            opcode: O::StackLoad,
            stack_slot,
            offset,
        } = d.insts[i]
        else {
            return None;
        };
        (d.value_type(v) == types::I64 && i32::from(offset) == at).then_some(stack_slot)
    };
    for b in f.layout.blocks() {
        let Some(term) = f.layout.last_inst(b) else {
            continue;
        };
        if d.insts[term].opcode() != O::Return {
            continue;
        }
        let args = d.inst_args(term);
        let Some(ss) = args.first().and_then(|&v| reload(v, 0)) else {
            continue;
        };
        if eligible(ss)
            && f.sized_stack_slots[ss].size == 8 * args.len() as u32
            && (args.len() == 1 || reload(args[1], 8) == Some(ss))
        {
            pointer_returns.insert(ss);
        }
    }
    // Never reinterpret a partial store or a second use as an ABI field.
    for b in f.layout.blocks() {
        for i in f.layout.block_insts(b) {
            match d.insts[i] {
                D::StackStore {
                    stack_slot,
                    offset,
                    arg,
                    ..
                } if pointer_returns.contains(&stack_slot) => {
                    let absent = matches!(d.value_def(d.resolve_aliases(arg)).inst().map(|i|d.insts[i]),
                        Some(D::UnaryImm{opcode:O::Iconst,imm}) if imm.bits()==0);
                    let complete = match (f.sized_stack_slots[stack_slot].size, i32::from(offset)) {
                        (8, 0) => true,
                        (16, 0) => absent || stored_pair(f, i).is_some(),
                        (16, 8) => f
                            .layout
                            .prev_inst(i)
                            .and_then(|j| stored_pair(f, j))
                            .is_some(),
                        _ => false,
                    };
                    if !complete || d.value_type(arg) != types::I64 {
                        pointer_returns.remove(&stack_slot);
                    }
                }
                D::StackLoad { stack_slot, .. } if pointer_returns.contains(&stack_slot) => {
                    let term = f.layout.last_inst(b).unwrap();
                    if d.insts[term].opcode() != O::Return
                        || !d.inst_args(term).contains(&d.first_result(i))
                    {
                        pointer_returns.remove(&stack_slot);
                    }
                }
                _ => {}
            }
        }
    }

    pointer_returns
}

pub(super) fn emit(
    f: &Function,
    name: &str,
    params: &[Option<Scalar>],
    returns_abi: &Returns,
    incoming: bool,
    partial: bool,
    packed_return: bool,
    address_return: bool,
    imports: &Imports,
    data: &super::Data,
) -> Result<Vec<u8>, String> {
    verify_function(f, &settings::Flags::new(settings::builder())).map_err(|e| e.to_string())?;
    // Option<((&Cell<u8>, &Cell<u8>), &Cell<u8>)>. The first
    // two arguments share the niche produced by the inner zip.
    if params == [Some(Scalar::Optional(1, true)); 3]
        && matches!(returns_abi,Returns::Record(24,fs) if fs.as_slice()==[(0,Scalar::Optional(1,true)),(8,Scalar::Ref{bits:8,mutable:true}),(16,Scalar::Ref{bits:8,mutable:true})])
    {
        let (tags, _, _) = layout(params, incoming, true, returns_abi)?;
        if incoming || !imports.is_empty() || tags != [1001, 1001, 1, 1001, 1, 1001, 1] {
            return Err("unexpected nested zip signature".into());
        }
        let mut a = Asm64::new();
        a.pframe(0);
        // PARG reads the immutable snapshot, including the overflow packet.
        a.parg(2, 2);
        a.parg(4, 4);
        a.parg(6, 6);
        a.cmp(2, 4);
        guard_view(&mut a, Cond::Eq);
        for r in [2, 6] {
            a.cmpi(r, 1);
            guard_view(&mut a, Cond::Ule);
        }
        a.and(2, 2, 6);
        a.pwrite(2, 0, 8);
        a.cmpi(2, 0);
        let absent = a.here();
        a.bcc(Cond::Eq, 0);
        for (arg, offset) in [(1, 32), (3, 48), (5, 64)] {
            a.parg(2, arg);
            a.movi(12, 1);
            a.padd(8, 2, 12);
            a.pstore(2, 0, offset);
        }
        let end = a.here();
        patch(&mut a, absent, Cond::Eq, end)?;
        a.punframe();
        a.ret();
        return data::tc144(typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            name,
            &[],
            &tags,
            |_| &[],
            |_| returns_abi.tag(),
        )?);
    }
    if let Some(size) = data.search_dispatch {
        // Both functions forward their exact arguments. The forward search
        // returns None without invoking the algorithm on a shorter haystack.
        let (tags, _, bytes) = layout(params, incoming, false, returns_abi)?;
        let wide = size == 64;
        let expected: &[u64] = if wide {
            &[1001, 1001, 1001, 1, 1001, 1]
        } else {
            &[1001, 1001, 1]
        };
        if tags != expected
            || !matches!(returns_abi, Returns::Scalars(v) if v.len()==2)
            || f.layout
                .blocks()
                .flat_map(|b| f.layout.block_insts(b))
                .filter(|&i| matches!(f.dfg.insts[i], D::CallIndirect { .. }))
                .count()
                != 1
        {
            return Err("unexpected memchr dispatcher signature".into());
        }
        let mut a = Asm64::new();
        a.pframe(0);
        let mut packets = BTreeMap::new();
        let mut skip = None;
        if wide {
            a.parg(8, 5);
            a.cmp(6, 8);
            skip = Some(a.here());
            a.bcc(Cond::Ult, 0);
            a.plocal(10, 2);
            a.movi(12, 16);
            a.padd(10, 10, 12);
            a.pwrite(8, 10, 8);
            a.parg(8, 4);
            a.plocal(10, 2);
            a.pstore(8, 10, 0);
        } else {
            a.movi(10, 0);
            a.movi(11, 0);
        }
        a.pload(8, 0, size as i32);
        let site = a.here() as u64 * 4;
        a.pcall();
        if let Some(branch) = skip {
            packets.insert(site, 2);
            a.bcc(Cond::Al, 3);
            let absent = a.here();
            patch(&mut a, branch, Cond::Ult, absent)?;
            a.movi(0, 0);
            a.movi(1, 0);
        }
        a.punframe();
        a.ret();
        let storage = if wide { vec![bytes] } else { vec![] };
        let obj = typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &storage)?,
            name,
            &[],
            &tags,
            |_| &[],
            |_| returns_abi.tag(),
        )?;
        let mut signature = vec![returns_abi.tag()];
        signature.extend(tags);
        return data::attach_method(
            obj,
            data,
            &[],
            Some(&packets),
            Some((site, &signature)),
            &[],
        );
    }
    if data.format_write && data.formatter_call && !incoming {
        return cstring::inlined_write(name, params, returns_abi);
    }
    // Option<&str>::is_some observes only the niche. The caller supplies
    // the validated presence bit without borrowing an inactive payload.
    if params == [Some(Scalar::StrPresence)] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.cmpi(0, 1);
        guard_view(&mut a, Cond::Ule);
        a.punframe();
        a.ret();
        let object = typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            name,
            &[],
            &[1],
            |_| &[],
            |_| 1,
        )?;
        let packets = BTreeMap::new();
        return data::attach(
            object,
            data,
            &[],
            (std::env::var("ANKA_TC144").as_deref() == Ok("1")).then_some(&packets),
            None,
        );
    }
    if let Some(op) = data.wake_op {
        return waker(op, name, returns_abi, imports, data);
    }
    if let Some(op) = data.source_op {
        return source(op, name, params, returns_abi, imports, data);
    }
    if let Some(op) = data.part_op {
        return parts::emit(op, name, params, returns_abi, incoming, imports, data);
    }
    if data.pad_adapter {
        if let Some(obj) = pad_adapter(name, params, returns_abi, incoming, data)? {
            return Ok(obj);
        }
    }
    let result = returns_abi.lanes();
    let d = &f.dfg;
    let entry = f.layout.entry_block().ok_or("missing entry")?;
    let inputs = d.block_params(entry);
    let status = matches!(returns_abi, Returns::FloatStatus128);
    let indirect = indirect_result(returns_abi);
    if indirect != has_sret(&f.signature) {
        return Err("indirect result signature mismatch".into());
    }
    let CallPlan {
        tags: export,
        regs,
        packet_bytes: incoming_bytes,
    } = CallPlan::new(params, incoming, indirect, returns_abi)?;
    let matches = |v: Value, bits: u32| d.value_type(v).is_int() && d.value_type(v).bits() == bits;
    if inputs.len() != regs.len() + usize::from(indirect)
        || f.signature.returns.len() != result.len()
    {
        return Err("invalid call signature".into());
    }
    let finish_method =
        |mut a: Asm64, storage: &[usize], tags: &[u64]| -> Result<Vec<u8>, String> {
            a.movi(10, 0);
            a.movi(11, 0);
            let site = a.here() as u64 * 4;
            a.pcall();
            a.punframe();
            a.ret();
            let obj = typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, storage)?,
                name,
                &[],
                &export,
                |_| &[],
                |_| returns_abi.tag(),
            )?;
            let mut sig = vec![returns_abi.tag()];
            sig.extend_from_slice(tags);
            data::attach_method(
                obj,
                data,
                &[],
                Some(&BTreeMap::new()),
                Some((site, &sig)),
                &[],
            )
        };
    if let Some((offset, trailing)) = data
        .fn_forward
        .filter(|_| !incoming && export.len() == inputs.len() && params.len() >= 3)
    {
        let start = usize::from(indirect);
        let pos = if trailing { inputs.len() - 2 } else { start };
        let lane = if trailing { params.len() - 2 } else { 0 };
        if params[lane..lane + 2] == [Some(Scalar::DynData(offset == 32)), Some(Scalar::VTable)]
            && export[pos..pos + 2] == [1001, 1001]
            && forwarder(f, offset, None, Some(pos)).is_some()
        {
            let mut a = Asm64::new();
            a.pframe(0);
            a.parg(8, (pos + 1) as u32);
            a.pload(8, 8, method_displacement(offset));
            let mut order: Vec<_> = (0..inputs.len()).collect();
            order.remove(pos + 1);
            order[start..=pos].rotate_right(1);
            // Derive the target register assignments with the same ABI
            // planner as a direct call. PARG includes the incoming packet.
            let mut args = params.to_vec();
            args.remove(lane + 1);
            args[..=lane].rotate_right(1);
            let plan = CallPlan::new(&args, false, indirect, returns_abi)?;
            if plan.packet_bytes != 0
                || plan.tags.len() != order.len()
                || plan.regs.len() + start != order.len()
                || order
                    .iter()
                    .enumerate()
                    .any(|(i, &j)| plan.tags[i] != export[j])
            {
                return Err("unsupported borrowed callback lanes".into());
            }
            for (&r, &j) in plan.regs.iter().zip(&order[start..]) {
                a.parg(r, j as u32);
            }
            return finish_method(a, &[], &plan.tags);
        }
    }
    if let Some(offset) = data.boxed_method {
        let owned = match params {
            [_, Some(s @ Scalar::OwnedRecord(_))] if data.owned_arms.contains_key(&1) => {
                record::Layout::argument(*s, data)
            }
            _ => None,
        };
        if let Some((payload, table)) = boxed_forwarder(f, params, data, offset, owned.as_ref()) {
            let r = regs[0];
            if incoming
                || incoming_bytes != 0
                || export.len() != inputs.len()
                || r != 2 * u8::from(indirect)
                || export[usize::from(indirect)] != 1001
                || export.len() > 4
            {
                return Err("invalid boxed forwarder lanes".into());
            }
            // Preserve the caller's return convention and replace only
            // the receiver and any verified by-value snapshot.
            let mut a = Asm64::new();
            a.pframe(0);
            let mut storage = vec![];
            if let Some(layout) = owned {
                // Snapshot into a bounded caller local. Transfer clobbers
                // argument registers, so restore them from TC144's PARG.
                let arg = regs[1];
                if arg != r + 2 || export.iter().any(|&tag| tag != 1001) {
                    return Err("invalid boxed record lanes".into());
                }
                storage.push(layout.physical() as usize);
                save_ref(&mut a, 1, arg, layout.physical() * 8, false);
                copy_owned(
                    &mut a,
                    Home::Buffer(2, layout.size, 0),
                    Home::Input(1, layout.size, 0),
                    &layout,
                    data,
                    1,
                )?;
                if indirect {
                    a.parg(0, 0);
                }
                a.parg(r, u32::from(indirect));
                a.plocal(arg, 2);
            }
            a.pload(8, r, table);
            a.pload(r, r, payload);
            a.pload(8, 8, method_displacement(offset));
            return finish_method(a, &storage, &export);
        }
    }
    let mut homes = BTreeMap::new();
    // Each returned reference needs a separate tagged home so a
    // later call cannot replace an earlier slice or caller location.
    let slice_count = params.iter().filter(|p| stride(p).is_some()).count() as u32;
    let mut slice_slot = u32::from(indirect && !status);
    let mut pointer_count = u32::from(indirect && !status) + slice_count + u32::from(incoming);
    let cursor_width = match params.first() {
        Some(Some(Scalar::Cursor(n))) => Some(*n),
        _ => None,
    };
    pointer_count += u32::from(cursor_width.is_some());
    let mut byte_pointer = pointer_count;
    pointer_count += params
        .iter()
        .filter(|p| {
            matches!(
                p,
                Some(
                    Scalar::Vector(_)
                        | Scalar::DynData(_)
                        | Scalar::VTable
                        | Scalar::SharedFormatter(..)
                        | Scalar::StrSlot
                        | Scalar::Formatter
                        | Scalar::Tail
                        | Scalar::Iterator(_)
                        | Scalar::MutAggregate(_)
                        | Scalar::Template(_)
                        | Scalar::Aggregate(_)
                        | Scalar::Owned(_)
                        | Scalar::BytePointer
                        | Scalar::FormatRef
                        | Scalar::SliceRef(_)
                        | Scalar::Builder(..)
                        | Scalar::SliceReceiver(_)
                        | Scalar::NestedAggregate(_)
                        | Scalar::SlicePair(..)
                        | Scalar::CountedIter(..)
                        | Scalar::IterPair(..)
                        | Scalar::IterGroup(..)
                        | Scalar::FlaggedIter
                        | Scalar::WideIter
                        | Scalar::Typed(_)
                        | Scalar::Closure(..)
                        | Scalar::OwnedRecord(_)
                        | Scalar::Nested(_)
                        | Scalar::Zst(..)
                        | Scalar::Opaque
                        | Scalar::Part
                        | Scalar::NonNull
                        | Scalar::Thin(..)
                        | Scalar::VariantWord(_)
                        | Scalar::TaggedRaw(..)
                        | Scalar::Optional(..)
                        | Scalar::Ref { .. }
                )
            )
        })
        .count() as u32;
    let mut max_formats = 0;
    let mut max_literals = 0;
    let mut packet_sizes = Vec::new();
    let mut outgoing = BTreeMap::new();
    let sentinel = |v: Value, align: u32| {
        matches!(d.value_def(d.resolve_aliases(v)).inst().map(|inst| &d.insts[inst]),
        Some(D::UnaryImm {opcode:O::Iconst,imm}) if imm.bits()==i64::from(align))
    };
    // A dangling Rust reference is represented by the element alignment
    // and a zero count. Never interpret a runtime integer or a raw pointer
    // argument as an empty reference. None denotes &[u8] or &str.
    let empty_slice = |pair: &[Value], align: u32| {
        matches!(align, 1 | 2 | 4 | 8 | 16)
            && matches!(pair,[ptr,len] if sentinel(*ptr,align) && sentinel(*len,0))
    };
    let mut empty_args = std::collections::BTreeSet::new();
    // The CLIF carrier is rounded up, but only the Rust layout bytes
    // belong to the stack slot. Track the exact ABI consumers of loads.
    // A whole word copied to the same offset of an indirect Rust result
    // can contain tail padding. Require a single use and a pointer-free
    // destination range, even for a record with tags in neighboring words.
    let mut payload_tails = BTreeMap::new();
    let mut payload_words = std::collections::BTreeSet::new();
    let mut result_words = std::collections::BTreeSet::new();
    if matches!(returns_abi, Returns::Aggregate(_) | Returns::Record(..)) {
        let mut used = std::collections::BTreeSet::new();
        let mut repeated = std::collections::BTreeSet::new();
        let layout = record::Layout::from(returns_abi);
        for b in f.layout.blocks() {
            for i in f.layout.block_insts(b) {
                for v in d.inst_values(i) {
                    let v = d.resolve_aliases(v);
                    if !used.insert(v) {
                        repeated.insert(v);
                    }
                }
                if let D::Store {
                    opcode: O::Store,
                    args: [v, ptr],
                    flags,
                    offset,
                } = d.insts[i]
                {
                    let v = d.resolve_aliases(v);
                    let at = i32::from(offset);
                    // A direct, single-use word of the untagged payload may
                    // include internal padding just like a whole sret move.
                    if flags.notrap()
                        && matches(v, 64)
                        && at == 0
                        && matches!(returns_abi, Returns::Aggregate(24))
                        && matches!(d.value_def(d.resolve_aliases(ptr)).inst().map(|op|d.insts[op]),Some(D::BinaryImm64{opcode:O::IaddImm,arg,imm}) if d.resolve_aliases(arg)==inputs[0] && i64::from(imm)==8)
                    {
                        payload_words.insert(v);
                    }
                    if !data.enum_prefixes.is_empty() && flags.notrap() && matches(v, 64) {
                        if let Some((tag, slot, end)) = payload_tail(f, i, v, ptr, at, data) {
                            payload_tails.insert(v, (tag, slot, end));
                        }
                    }
                    if flags.notrap()
                        && d.resolve_aliases(ptr) == inputs[0]
                        && matches(v, 64)
                        && at >= 0
                        && at % 8 == 0
                        && at as u32 + 8 <= result_size(returns_abi)
                        && layout.as_ref().is_none_or(|l| l.numeric_word(at as u32))
                    {
                        result_words.insert((v, at));
                    }
                }
            }
        }
        payload_words.retain(|v| !repeated.contains(v));
        payload_tails.retain(|v, _| !repeated.contains(v));
        result_words.retain(|(v, _)| !repeated.contains(v));
    }
    let mut packed_uses = BTreeMap::new();
    let mut tagged_tails = BTreeMap::new();
    let mut concrete_args = BTreeMap::new();
    // Plan each direct call once. Emit from the same register map used
    // to reserve the packet, including concrete dynamic receivers.
    let mut call_plans = BTreeMap::new();
    let mut concrete_receivers = std::collections::BTreeSet::new();
    let mut shared_view_slots = std::collections::BTreeSet::new();
    let mut nullable_args = std::collections::BTreeSet::new();
    let mut maybe_args = std::collections::BTreeSet::new();
    let mut optional_tails = std::collections::BTreeSet::new();
    let mut packet_sites = BTreeMap::new();
    // The wire ABI uses zero readable bytes for both kinds of borrow.
    // Retain the producer's type on its dedicated result spill. Iter<Part>
    // has already followed the cell, whereas Zip returns a slot address.
    let mut part_refs = std::collections::BTreeSet::new();
    let mut name_refs = std::collections::BTreeSet::new();
    let mut returned = BTreeMap::new();
    // A forwarding C wrapper gets a fresh tagged result slot. Only
    // unchanged destination roots and counts may carry this proof.
    let mut copy_destinations = std::collections::BTreeSet::new();
    let mut slices = BTreeMap::new();
    let mut slice_uses = BTreeMap::new();
    let mut slice_inputs = BTreeMap::new();
    let mut refs = BTreeMap::new();
    for (pos, param) in Scalar::clif_inputs(params, usize::from(indirect)) {
        if let Some(Scalar::Ref { bits, mutable }) = *param {
            refs.insert(inputs[pos], (bits, mutable));
        }
        if let Some(write) = slice_permission(param) {
            slices.insert(inputs[pos], write);
            slice_inputs.insert(
                inputs[pos],
                (inputs[pos + 1], stride(param).unwrap(), write),
            );
        }
    }
    for block in f.layout.blocks() {
        for i in f.layout.block_insts(block) {
            if let (O::Return, Returns::Slice(_, write, _), [v, _]) =
                (d.insts[i].opcode(), returns_abi, d.inst_args(i))
            {
                *slice_uses.entry(d.resolve_aliases(*v)).or_insert(false) |= *write;
            }
            if let (O::Return, [Scalar::Packed(bits) | Scalar::Int(bits, false)], [v]) =
                (d.insts[i].opcode(), result, d.inst_args(i))
            {
                if packed_return || matches!(result, [Scalar::Packed(_)]) {
                    packed_uses.insert(d.resolve_aliases(*v), i64::from(*bits / 8));
                }
            }
            if matches!(d.insts[i], D::CallIndirect { .. })
                && (data.local_key.is_some()
                    || data
                        .borrowed_methods
                        .values()
                        .any(|v| matches!(v.1, Returns::TaggedPointer)))
            {
                pointer_count += 1;
                returned.insert(i, pointer_count);
            }
            let D::Call { func_ref, .. } = d.insts[i] else {
                continue;
            };
            let ExternalName::User(key) = d.ext_funcs[func_ref].name else {
                continue;
            };
            let sym = &f.params.user_named_funcs()[key];
            if let Some((_, args, ret, hidden)) = imports.get(&sym.index) {
                let sret = has_sret(&d.signatures[d.ext_funcs[func_ref].signature]);
                // Recover the concrete borrow ABI at a direct unsizing site.
                // Both the original and replacement lanes must be one tagged pair.
                for (lane, (index, param)) in
                    Scalar::clif_inputs(args, usize::from(sret)).enumerate()
                {
                    if let Some(Scalar::DynData(write)) = param {
                        let table = || {
                            let value = *d.inst_args(i).get(index + 1)?;
                            let inst = d.value_def(d.resolve_aliases(value)).inst()?;
                            let D::UnaryGlobalValue {
                                opcode: O::SymbolValue,
                                global_value,
                            } = d.insts[inst]
                            else {
                                return None;
                            };
                            let cranelift_codegen::ir::GlobalValueData::Symbol {
                                name: ExternalName::User(key),
                                ..
                            } = f.global_values[global_value]
                            else {
                                return None;
                            };
                            data.tables.get(&f.params.user_named_funcs()[key].index)
                        };
                        if let Some(table) = table() {
                            if (*write && !table.writable)
                                || matches!(ret, Returns::TraitObject(_))
                                || args.get(lane + 1) != Some(&Some(Scalar::VTable))
                            {
                                return Err("incompatible concrete object".into());
                            }
                            concrete_receivers.insert((i, index - usize::from(sret)));
                            let concrete = concrete_args.entry(i).or_insert_with(|| args.clone());
                            concrete[lane] = Some(table.receiver);
                        }
                    }
                }
                // A complete shared byte-view result can also establish the
                // layout of a local later moved into an indirect return.
                if matches!(ret, Returns::NullableView(false, 1))
                    && matches!(returns_abi, Returns::Record(..))
                {
                    if let Some((slot, values)) =
                        f.layout.next_inst(i).and_then(|j| stored_pair(f, j))
                    {
                        if d.inst_results(i) == values {
                            shared_view_slots.insert(slot);
                        }
                    }
                }
                let signature = CallPlan::new(args, *hidden, sret, ret)?;
                if let Some(replacement) = concrete_args.get(&i) {
                    if CallPlan::new(replacement, *hidden, sret, ret)? != signature {
                        return Err("concrete object ABI mismatch".into());
                    }
                }
                let args = concrete_args.get(&i).unwrap_or(args);
                let bytes = signature.packet_bytes;
                call_plans.insert(i, signature);
                for (index, param) in Scalar::clif_inputs(args, usize::from(sret)) {
                    if let (Some(write), Some(&v)) =
                        (slice_permission(param), d.inst_args(i).get(index))
                    {
                        *slice_uses.entry(d.resolve_aliases(v)).or_insert(false) |= write;
                    }
                    let align = match param {
                        None => Some(1),
                        Some(Scalar::SliceArg(_, align, _)) => Some(*align),
                        _ => None,
                    };
                    if align
                        .zip(d.inst_args(i).get(index..index + 2))
                        .is_some_and(|(a, p)| empty_slice(p, a))
                    {
                        empty_args.insert((i, index - usize::from(sret)));
                    }
                    if matches!(
                        param,
                        Some(Scalar::NullableSharedView | Scalar::StrPresence)
                    ) {
                        if let Some(inst) =
                            d.value_def(d.resolve_aliases(d.inst_args(i)[index])).inst()
                        {
                            match d.insts[inst] {
                                D::StackLoad {
                                    stack_slot, offset, ..
                                } if i32::from(offset) == 0
                                    && f.sized_stack_slots[stack_slot].size == 16 =>
                                {
                                    shared_view_slots.insert(stack_slot);
                                }
                                _ => {}
                            }
                        }
                    }
                    if matches!(
                        param,
                        Some(Scalar::NullableMutView | Scalar::NullableSharedView)
                    ) {
                        nullable_args.insert(i);
                    }
                    if matches!(param, Some(Scalar::MaybeIter(_, None))) {
                        maybe_args.extend([(i, index), (i, index + 1)]);
                    }
                    if let Some(Scalar::TaggedRaw(active, ..)) = param {
                        tagged_tails.insert((i, index), *active);
                    }
                    if matches!(param, Some(Scalar::Template(true))) {
                        optional_tails.insert((i, index + 1));
                    }
                }
                max_formats = max_formats.max(
                    args.iter()
                        .filter(|p| matches!(p, Some(Scalar::Template(_))))
                        .count() as u32,
                );
                if !data.named.is_empty()
                    || data.local.len() > usize::from(data.zst_anchor.is_some())
                {
                    let ranges = byte_ranges(args, ret);
                    let multi = args.iter().filter(|a| stride(a).is_some()).count() > 1;
                    max_literals = max_literals.max(
                        args.iter()
                            .filter(|p| may_promote(p, ranges, multi))
                            .count() as u32,
                    );
                }
                for (index, arg) in Scalar::clif_inputs(args, usize::from(sret)) {
                    if let (Some(Scalar::Packed(bits)), Some(&v)) = (arg, d.inst_args(i).get(index))
                    {
                        packed_uses.insert(d.resolve_aliases(v), i64::from(*bits / 8));
                    }
                }
                if bytes != 0 {
                    // Keep different call shapes separate, including tagged cells.
                    outgoing.insert(i, packet_sizes.len() as u32);
                    packet_sizes.push(bytes);
                }
            }
            if imports
                .get(&sym.index)
                .is_some_and(|(_, _, ret, _)| ret.tag() == 1001)
            {
                pointer_count += 1;
                returned.insert(i, pointer_count);
                match (&imports[&sym.index].1[..], &imports[&sym.index].2) {
                    (
                        [Some(Scalar::CountedIter(_, _, IterKind::Parts, true))],
                        Returns::Optional(0, false),
                    ) => {
                        part_refs.insert(pointer_count);
                    }
                    (
                        _,
                        Returns::BorrowPair {
                            first_str: true, ..
                        },
                    ) => {
                        name_refs.insert(pointer_count);
                    }
                    _ => {}
                }
                if matches!(
                    imports[&sym.index].2,
                    Returns::TaggedPair
                        | Returns::TraitObject(_)
                        | Returns::Format
                        | Returns::BorrowPair { .. }
                ) {
                    pointer_count += 1;
                }
                if let Returns::Slice(width, write, _) = imports[&sym.index].2 {
                    if let &[ptr, len] = d.inst_results(i) {
                        slice_inputs.insert(ptr, (len, width, write));
                    }
                    slices.insert(d.first_result(i), write);
                }
                for (&value, lane) in d.inst_results(i).iter().zip(imports[&sym.index].2.lanes()) {
                    if let Scalar::Ref { bits, mutable } = lane {
                        refs.insert(value, (*bits, *mutable));
                    }
                }
            }
        }
    }
    // Propagate typed provenance along SSA edges before assigning homes.
    // Every actual incoming source must still match in edge(), including
    // back edges and any untyped integer masquerading as an address.
    let mut edges: BTreeMap<Value, Vec<Value>> = BTreeMap::new();
    for block in f.layout.blocks() {
        let Some(term) = f.layout.last_inst(block) else {
            continue;
        };
        for dest in d.insts[term].branch_destination(&d.jump_tables, &d.exception_tables) {
            for (arg, &p) in dest
                .args(&d.value_lists)
                .zip(d.block_params(dest.block(&d.value_lists)))
            {
                if let Some(v) = arg.as_value() {
                    edges.entry(d.resolve_aliases(v)).or_default().push(p);
                }
            }
        }
    }
    // A selected pointer can change roots. Move the tagged pair on
    // each branch instead of merging displacements from unrelated roots.
    if let Returns::SelectedPointer(n, write) = returns_abi {
        let mut todo = inputs[1..].to_vec();
        while let Some(source) = todo.pop() {
            for param in edges.remove(&source).unwrap_or_default() {
                if !homes.contains_key(&param) {
                    pointer_count += 1;
                    homes.insert(param, Home::Thin(pointer_count, *n, *write));
                    todo.push(param);
                }
            }
        }
    }
    // Generic pointer helpers branch on Ordering. Each arm produces
    // a distinct tagged result and the join must also own a pair.
    if let Some(n) = data.atomic_pointer {
        let mut todo = Vec::new();
        for block in f.layout.blocks() {
            for i in f.layout.block_insts(block) {
                if matches!(
                    d.insts[i].opcode(),
                    O::AtomicLoad | O::AtomicRmw | O::AtomicCas
                ) {
                    todo.push(d.first_result(i));
                }
            }
        }
        while let Some(source) = todo.pop() {
            for &param in edges.get(&source).into_iter().flatten() {
                if !homes.contains_key(&param) {
                    pointer_count += 1;
                    homes.insert(param, Home::Thin(pointer_count, n, true));
                    todo.push(param);
                }
            }
        }
    }
    let mut todo: Vec<_> = refs.keys().copied().collect();
    while let Some(v) = todo.pop() {
        let (bits, mutable) = refs[&v];
        for &param in edges.get(&v).into_iter().flatten() {
            if let Some(old) = refs.insert(param, (bits, mutable)) {
                if old != (bits, mutable) {
                    return Err("incompatible reference merge".into());
                }
            } else {
                pointer_count += 1;
                homes.insert(param, Home::Ref(pointer_count, bits, mutable));
                todo.push(param);
            }
        }
    }
    // Address-taken CLIF slots must share storage with stack_load/store.
    let mut iter_slots = BTreeMap::new();
    let mut buffers = BTreeMap::new();
    let mut storage = Vec::new();
    // Give address-taken scalar arguments stable physical storage. The
    // callee may mutate that storage across branches or loop iterations.
    let mut nonnull_cells = std::collections::BTreeSet::new();
    let mut provenance = Provenance::default();
    let mut array_casts = Vec::new();
    let mut erased_receivers = std::collections::BTreeSet::new();
    let mut split_slots = std::collections::BTreeSet::new();
    let mut indexed_slots = std::collections::BTreeSet::new();
    let mut slice_args = std::collections::BTreeSet::new();
    let mut filled = std::collections::BTreeSet::new();
    // After MIR inlining there need not be a call to Arguments::new.
    // Follow only unique stack definitions backwards from a typed
    // format tail. Ambiguous stack versions never grant pointer authority.
    let mut definitions = BTreeMap::new();
    for b in f.layout.blocks() {
        for i in f.layout.block_insts(b) {
            if let D::StackStore {
                stack_slot,
                offset,
                arg,
                ..
            } = d.insts[i]
            {
                definitions
                    .entry((stack_slot, i32::from(offset)))
                    .and_modify(|v| *v = None)
                    .or_insert(Some(arg));
            }
        }
    }
    let source_value = |mut v: Value| {
        for _ in 0..=definitions.len() {
            v = d.resolve_aliases(v);
            let Some(def) = d.value_def(v).inst() else {
                return Some(v);
            };
            match d.insts[def] {
                D::StackLoad {
                    opcode: O::StackLoad,
                    stack_slot,
                    offset,
                } if matches(v, 64) => {
                    v = (*definitions.get(&(stack_slot, i32::from(offset)))?)?;
                }
                _ => return Some(v),
            }
        }
        None
    };
    let source = |v| d.value_def(source_value(v)?).inst();
    // Trace the exact cast and constructor back to the same unique
    // receiver. A cast alone cannot confer access to an opaque pointer.
    let window = (|| {
        let (at, [Some(ptr), Some(cast), Some(count), Some(make)]) = data.byte_window? else {
            return None;
        };
        let [receiver] = inputs else { return None };
        let call = |i: Inst, id| {
            let D::Call { func_ref, .. } = d.insts[i] else {
                return None;
            };
            let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
                return None;
            };
            let sym = &f.params.user_named_funcs()[k];
            (sym.namespace == 0 && sym.index == id).then_some(d.inst_args(i))
        };
        let mut calls = f
            .layout
            .blocks()
            .flat_map(|b| f.layout.block_insts(b))
            .filter(|&i| matches!(d.insts[i], D::Call { .. }));
        let [p, c, n, m] = [calls.next()?, calls.next()?, calls.next()?, calls.next()?];
        let [field] = call(p, ptr)? else { return None };
        let [base] = call(c, cast)? else { return None };
        let [owner] = call(n, count)? else {
            return None;
        };
        let [data, len, ..] = call(m, make)? else {
            return None;
        };
        let D::Load {
            opcode: O::Load,
            arg,
            offset,
            flags,
        } = d.insts[source(*field)?]
        else {
            return None;
        };
        (calls.next().is_none()
            && flags.notrap()
            && i32::from(offset) == at
            && source_value(arg)? == *receiver
            && source_value(*owner)? == *receiver
            && source_value(*base)? == d.first_result(p)
            && source_value(*data)? == d.first_result(c)
            && source_value(*len)? == d.first_result(n))
        .then_some((c, m))
    })();
    // Match by instance and SSA origin. A read-only cursor can pass through
    // a mutable raw spelling only along these identity casts.
    let unique_call = |id| {
        let mut found = f
            .layout
            .blocks()
            .flat_map(|b| f.layout.block_insts(b))
            .filter(|&i| {
                let D::Call { func_ref, .. } = d.insts[i] else {
                    return false;
                };
                let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
                    return false;
                };
                let sym = &f.params.user_named_funcs()[k];
                sym.namespace == 0 && sym.index == id
            });
        let i = found.next()?;
        found.next().is_none().then_some(i)
    };
    let control_cursor = (|| {
        let ([ctrl, mask], [Some(ptr), Some(add), Some(cast)]) = data.control_cursor? else {
            return None;
        };
        let [receiver, index] = inputs else {
            return None;
        };
        let (p, step, c) = (unique_call(ptr)?, unique_call(add)?, unique_call(cast)?);
        let [field] = d.inst_args(p) else { return None };
        let [base, n, ..] = d.inst_args(step) else {
            return None;
        };
        let [cursor] = d.inst_args(c) else {
            return None;
        };
        let D::Load {
            opcode: O::Load,
            arg,
            offset,
            flags,
        } = d.insts[source(*field)?]
        else {
            return None;
        };
        (data.pointer_steps.contains(&add)
            && flags.notrap()
            && i32::from(offset) == ctrl
            && source_value(arg)? == *receiver
            && source_value(*n)? == *index
            && source(*base)? == p
            && source(*cursor)? == step)
            .then_some((step, c, mask))
    })();
    let control_scan = (|| {
        let [
            Some(ctrl),
            Some(bytes),
            Some(nn),
            Some(ptr),
            Some(tag),
            Some(load),
        ] = data.control_scan
        else {
            return None;
        };
        let [_, receiver] = inputs else { return None };
        let chain = [
            unique_call(ctrl)?,
            unique_call(bytes)?,
            unique_call(nn)?,
            unique_call(ptr)?,
            unique_call(tag)?,
            unique_call(load)?,
        ];
        let [owner, n] = d.inst_args(chain[0]) else {
            return None;
        };
        if source_value(*owner)? != *receiver || !sentinel(source_value(*n)?, 0) {
            return None;
        }
        for pair in chain.windows(2) {
            if source(*d.inst_args(pair[1]).first()?)? != pair[0] {
                return None;
            }
        }
        Some(chain)
    })();
    // Recover only the chain load(cast(add(as_ptr(ctrl), pos))).
    // Require both loads to come from the same iterator.
    let group_probe = (|| {
        let ([ctrl, mask, pos], [Some(ptr), Some(add), Some(cast), Some(load)]) =
            data.group_probe?
        else {
            return None;
        };
        let [receiver] = inputs else { return None };
        if !data.pointer_steps.contains(&add) {
            return None;
        }
        let called = |i: Inst, id| {
            let D::Call { func_ref, .. } = d.insts[i] else {
                return None;
            };
            let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
                return None;
            };
            let sym = &f.params.user_named_funcs()[k];
            (sym.namespace == 0 && sym.index == id).then_some(d.inst_args(i))
        };
        let field = |v, at| {
            let D::Load {
                opcode: O::Load,
                arg,
                offset,
                flags,
            } = d.insts[source(v)?]
            else {
                return None;
            };
            (flags.notrap() && i32::from(offset) == at && source_value(arg)? == *receiver)
                .then_some(())
        };
        let mut loads = f
            .layout
            .blocks()
            .flat_map(|b| f.layout.block_insts(b))
            .filter(|&i| called(i, load).is_some());
        let l = loads.next()?;
        let [data] = called(l, load)? else {
            return None;
        };
        let c = source(*data)?;
        let [cursor] = called(c, cast)? else {
            return None;
        };
        let step = source(*cursor)?;
        let [base, index, ..] = called(step, add)? else {
            return None;
        };
        let [origin] = called(source(*base)?, ptr)? else {
            return None;
        };
        field(*origin, ctrl)?;
        field(*index, pos)?;
        loads.next().is_none().then_some((step, c, l, mask))
    })();
    let box_base = |v| matches!(source(v).map(|op|d.insts[op]),Some(D::Load{opcode:O::Load,arg,offset,flags}) if flags.notrap() && i32::from(offset)==0 && source_value(arg)==inputs.get(usize::from(indirect)).copied());
    let format_base_value = |v| source_value(v).unwrap_or_else(|| d.resolve_aliases(v));
    let origin = |v| match d.insts[source(v)?] {
        D::StackLoad {
            opcode: O::StackAddr,
            stack_slot,
            offset,
        } if i32::from(offset) == 0 => Some(stack_slot),
        _ => None,
    };
    let mut cas_flags = BTreeMap::new();
    let mut atomic_results = BTreeMap::new();
    let mut fence = false;
    for b in f.layout.blocks() {
        for i in f.layout.block_insts(b) {
            match d.insts[i].opcode() {
                O::Fence => fence = true,
                O::AtomicLoad | O::AtomicRmw | O::AtomicCas if data.atomic_pointer.is_some() => {
                    pointer_count += 1;
                    atomic_results.insert(i, pointer_count);
                }
                _ => {}
            }
        }
    }
    // Preserve the extra indirection of &&[u8; N]. The child is a
    // sealed literal and each promoted parent has its own tagged cell.
    let mut array_cells = BTreeMap::new();
    for &id in &data.promoted_arrays {
        pointer_count += 1;
        array_cells.insert(id, pointer_count);
    }
    let mut indexed_literals = BTreeMap::new();
    // The literal becomes a checked slice on the first pointer load.
    for &id in data.promoted_slices.keys() {
        pointer_count += 1;
        indexed_literals.insert(id, pointer_count);
    }
    let mut vectors = std::collections::BTreeSet::new();
    let mut format_cells = std::collections::BTreeSet::new();
    let mut dyn_cells = std::collections::BTreeSet::new();
    let mut format_loads = BTreeMap::new();
    let mut format_inputs = std::collections::BTreeSet::new();
    for (k, param) in Scalar::clif_inputs(params, usize::from(indirect)) {
        if matches!(param, Some(Scalar::FormatRef | Scalar::Formatter)) {
            format_inputs.insert(inputs[k]);
        }
    }
    let mut field_slots = BTreeMap::new();
    let mut pre_cells = std::collections::BTreeSet::new();
    let mut aggregate_slots = std::collections::BTreeSet::new();
    // Inlined Argument::new_debug takes the address of a spilled
    // &dyn Debug. Keep its data and vtable in separate tagged cells.
    if matches!(
        params,
        [_, Some(Scalar::DynData(false)), Some(Scalar::VTable)]
    ) && inputs.len() >= 4
    {
        for (&(ss, off), value) in &definitions {
            if off == 0
                && *value == Some(inputs[2])
                && definitions.get(&(ss, 8)) == Some(&Some(inputs[3]))
                && f.sized_stack_slots[ss].size == 16
            {
                dyn_cells.insert(ss);
                aggregate_slots.insert(ss);
            }
        }
    }
    // Keep the opaque forwarding home. A separate read-only view retains
    // the original base for projecting fields and their out-of-line tags.
    // Track projections through single-definition stack copies only.
    let mut referents = BTreeMap::new();
    let mut parent_reads = BTreeMap::new();
    let mut verified_loads = BTreeMap::new();
    let mut projection_bases = BTreeMap::new();
    let mut debug_pair = None;
    let shared = data
        .shared_receiver
        .and_then(|s| record::Layout::argument(s, data));
    if data.vtable_header
        || !data.opaque_fields.is_empty()
        || shared.is_some()
        || !data.shared_slots.is_empty()
    {
        for b in f.layout.blocks() {
            for i in f.layout.block_insts(b) {
                let D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } = d.insts[i]
                else {
                    continue;
                };
                if !flags.notrap() {
                    continue;
                }
                // The drop entry is a protected pair. Only the two read-only
                // header words move from Rust offsets 8/16 to physical 16/24.
                if data.vtable_header
                    && d.resolve_aliases(arg) == inputs[1]
                    && flags.readonly()
                    && flags.aligned()
                    && matches(d.first_result(i), 64)
                    && matches!(i32::from(offset), 8 | 16)
                {
                    verified_loads.insert(i, (1, i32::from(offset) + 8, Scalar::Int(64, false)));
                    continue;
                }
                // CLIF may split PanicInfo.location's logical +8 from its load.
                let (base, logical) = match d
                    .value_def(d.resolve_aliases(arg))
                    .inst()
                    .map(|inst| d.insts[inst])
                {
                    Some(D::BinaryImm64 {
                        opcode: O::IaddImm,
                        arg: base,
                        imm,
                    }) if matches!(returns_abi, Returns::PanicLocation)
                        && imm.bits() == 8
                        && i32::from(offset) == 0 =>
                    {
                        (base, 8)
                    }
                    Some(D::BinaryImm64 {
                        opcode: O::IaddImm,
                        arg: base,
                        imm,
                    }) if shared.is_some() && imm.bits() >= 0 && i32::from(offset) >= 0 => {
                        let Some(at) = i32::try_from(imm.bits())
                            .ok()
                            .and_then(|n| n.checked_add(i32::from(offset)))
                        else {
                            continue;
                        };
                        (base, at)
                    }
                    _ => (arg, i32::from(offset)),
                };
                let Some(root) = source_value(base) else {
                    continue;
                };
                let Some(index) = inputs.iter().position(|&v| v == root) else {
                    continue;
                };
                let hidden = usize::from(indirect || status);
                if let Some(idx) = index.checked_sub(hidden) {
                    if let Some(edge) = data.input_field(idx, logical) {
                        referents.insert(i, edge);
                    }
                }
                if index
                    .checked_sub(hidden)
                    .is_some_and(|idx| data.shared_slots.contains(&idx))
                    && logical == 0
                    && matches(d.first_result(i), 64)
                {
                    verified_loads.insert(i, (index - hidden, 0, Scalar::Opaque));
                } else if let Some(layout) = &shared {
                    // Entry parameters include sret. Emission below indexes
                    // the explicit parameters after removing it.
                    if index == usize::from(indirect) {
                        let ty = d.value_type(d.first_result(i));
                        if ty.is_int() {
                            if let Some((physical, kind)) =
                                layout.shared_projection(logical, ty.bits())
                            {
                                verified_loads.insert(i, (0, physical, kind));
                                if base != arg {
                                    projection_bases.insert(i, base);
                                }
                            }
                        }
                    }
                } else if let Some(&(physical, kind)) = data.opaque_fields.get(&(index, logical)) {
                    verified_loads.insert(i, (index, physical, kind));
                    if kind == Scalar::FormatRef {
                        format_inputs.insert(d.first_result(i));
                    }
                }
            }
        }
    }
    // A fat reference is two adjacent word loads from the same base.
    // The first word alone cannot distinguish Part::Zero from Part::Copy.
    let paired_length = |i, at: i32| {
        let D::Load {
            opcode: O::Load,
            arg,
            offset,
            flags,
        } = d.insts[i]
        else {
            return None;
        };
        if i32::from(offset) != at || !flags.notrap() || !matches(d.first_result(i), 64) {
            return None;
        }
        let j = f.layout.next_inst(i)?;
        let D::Load {
            opcode: O::Load,
            arg: base,
            offset,
            flags,
        } = d.insts[j]
        else {
            return None;
        };
        (d.resolve_aliases(base) == d.resolve_aliases(arg)
            && i32::from(offset) == at + 8
            && flags.notrap()
            && matches(d.first_result(j), 64))
        .then_some(j)
    };
    // Keep each Copy payload live across intervening calls.
    let mut part_pairs = BTreeMap::new();
    if !part_refs.is_empty() || params.contains(&Some(Scalar::Part)) {
        for b in f.layout.blocks() {
            for i in f.layout.block_insts(b) {
                if paired_length(i, 8).is_some() {
                    pointer_count += 1;
                    part_pairs.insert(i, pointer_count);
                }
            }
        }
    }
    // Frame indices are fixed before emission. Only use a reserved
    // pair when the left operand actually carries an opaque tag.
    let mut adjusted = BTreeMap::new();
    let aligned_local = |i| {
        let D::Binary {
            opcode: O::Iadd,
            args: [base, delta],
        } = d.insts[i]
        else {
            return None;
        };
        let D::BinaryImm64 {
            opcode: O::IrsubImm,
            arg,
            imm,
        } = d.insts[d.value_def(d.resolve_aliases(delta)).inst()?]
        else {
            return None;
        };
        let align = u32::try_from(imm.bits()).ok()?;
        let D::BinaryImm64 {
            opcode: O::BandImm,
            arg,
            imm,
        } = d.insts[d.value_def(d.resolve_aliases(arg)).inst()?]
        else {
            return None;
        };
        (align.is_power_of_two()
            && align > 16
            && imm.bits() == i64::from(align) - 1
            && d.resolve_aliases(base) == d.resolve_aliases(arg)
            && origin(base).is_some())
        .then_some(align)
    };
    let may_adjust = matches!(params, [Some(Scalar::OwnedRecord(_))])
        || !data.returned_words.is_empty()
        || !data.dying_cells.is_empty()
        || params.iter().any(|p| matches!(p, Some(Scalar::Typed(_))))
        || params.contains(&Some(Scalar::Opaque))
        || imports
            .values()
            .any(|(_, _, r, _)| matches!(r, Returns::Thin(_) | Returns::Optional(..)))
        || params
            .iter()
            .any(|p| matches!(p, Some(Scalar::Closure(..) | Scalar::Thin(..))))
        || imports.values().any(|(_, _, r, _)| {
            matches!(r, Returns::TaggedPointer | Returns::TaggedPair)
                || r.lanes().contains(&Scalar::Opaque)
        });
    let mut raw_loads = BTreeMap::new();
    let mut reload_cells = BTreeMap::new();
    let mut reference_loads = BTreeMap::new();
    let mut borrow_cells = BTreeMap::new();
    let mut singleton_tables = std::collections::BTreeSet::new();
    let mut compact_cells = BTreeMap::new();
    let mut compact_pairs = BTreeMap::new();
    let mut optional_cells = BTreeMap::new();
    let mut string_cells = BTreeMap::new();
    let mut object_cells = std::collections::BTreeSet::new();
    let mut nested_cells = BTreeMap::new();
    let mut borrowed = std::collections::BTreeSet::new();
    let mut field_borrows = std::collections::BTreeSet::new();
    for b in f.layout.blocks() {
        for i in f.layout.block_insts(b) {
            if (may_adjust || aligned_local(i).is_some())
                && matches!(
                    d.insts[i],
                    D::BinaryImm64 {
                        opcode: O::IaddImm,
                        ..
                    } | D::Binary {
                        opcode: O::Iadd | O::Isub,
                        ..
                    }
                )
                && matches(d.first_result(i), 64)
            {
                pointer_count += 1;
                adjusted.insert(i, pointer_count);
            }
            let parent_read = || {
                let D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } = d.insts[i]
                else {
                    return None;
                };
                if !flags.notrap() || !matches(d.first_result(i), 64) {
                    return None;
                }
                let call = source(arg)?;
                let D::Call { func_ref, .. } = d.insts[call] else {
                    return None;
                };
                let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
                    return None;
                };
                let &(at, tag) = data
                    .parent_links
                    .get(&f.params.user_named_funcs()[k].index)?;
                (at == i32::from(offset)).then_some((*returned.get(&call)?, tag))
            };
            if let Some(read) = parent_read() {
                parent_reads.insert(i, read);
                pointer_count += 1;
                raw_loads.insert(i, pointer_count);
            }
            if let Some(&(_, _, kind)) = verified_loads.get(&i) {
                let cell = match kind {
                    Scalar::DynData(false) | Scalar::VTable => {
                        let base = *debug_pair.get_or_insert_with(|| {
                            pointer_count += 2;
                            pointer_count - 1
                        });
                        base + u32::from(kind == Scalar::VTable)
                    }
                    Scalar::Int(..) => continue,
                    _ => {
                        pointer_count += 1;
                        pointer_count
                    }
                };
                raw_loads.insert(i, cell);
            } else if data.pointer_cells != 0
                && matches!(
                    d.insts[i],
                    D::Load { .. }
                        | D::BinaryImm64 {
                            opcode: O::IaddImm,
                            ..
                        }
                )
            {
                pointer_count += 1;
                raw_loads.insert(i, pointer_count);
            }
            // Small arrays formed with per-element stores may have a
            // scalar-sized slot, but need addressable aggregate storage.
            if let D::Binary {
                opcode: O::Iadd,
                args: [x, y],
            } = d.insts[i]
            {
                if let Some(slot) = origin(x).or_else(|| origin(y)) {
                    indexed_slots.insert(slot);
                }
                // Only address arithmetic needs a persistent tagged root.
                // Ordinary constant loads can still be folded without one.
                for operand in [x, y] {
                    let Some(def) = source(operand) else { continue };
                    let D::UnaryGlobalValue {
                        opcode: O::SymbolValue,
                        global_value,
                    } = d.insts[def]
                    else {
                        continue;
                    };
                    let cranelift_codegen::ir::GlobalValueData::Symbol {
                        name: ExternalName::User(key),
                        ..
                    } = f.global_values[global_value]
                    else {
                        continue;
                    };
                    let id = f.params.user_named_funcs()[key].index;
                    if data.indexable.contains(&id) {
                        indexed_literals.entry(id).or_insert_with(|| {
                            pointer_count += 1;
                            pointer_count
                        });
                    }
                }
            }
            if let D::Store {
                args: [value, ptr], ..
            } = d.insts[i]
            {
                if let Some(slot) = origin(ptr) {
                    if d.value_type(value).bytes() != f.sized_stack_slots[slot].size {
                        split_slots.insert(slot);
                    }
                }
            }
            if let D::Load { arg, .. } = d.insts[i] {
                let base = format_base_value(arg);
                if format_inputs.contains(&base) && matches(d.first_result(i), 64) {
                    // Adjacent spill slots identify both halves of one descriptor.
                    format_loads.entry(base).or_insert_with(|| {
                        pointer_count += 2;
                        pointer_count - 1
                    });
                }
            }
            if matches!(d.insts[i], D::FuncAddr { .. }) {
                pointer_count += 1;
                field_slots.insert(i, pointer_count);
            }
            if let D::StackStore {
                stack_slot, arg, ..
            } = d.insts[i]
            {
                if d.value_type(arg).bytes() != f.sized_stack_slots[stack_slot].size {
                    split_slots.insert(stack_slot);
                }
            }
            if let D::Call { func_ref, .. } = d.insts[i] {
                let ext = &d.ext_funcs[func_ref];
                let mut regions = Vec::new();
                let mut vector_args = Vec::new();
                if let ExternalName::User(key) = ext.name {
                    if let Some((_, args, ret, _)) =
                        imports.get(&f.params.user_named_funcs()[key].index)
                    {
                        let import_id = f.params.user_named_funcs()[key].index;
                        // Both input references stay in tagged homes until staging.
                        if matches!(ret, Returns::Optional(48, true))
                            && matches!(args.as_slice(), [Some(Scalar::MutAggregate(48))])
                        {
                            if let Some(ss) = origin(d.inst_args(i)[0])
                                .filter(|&s| f.sized_stack_slots[s].size == 16)
                            {
                                pre_cells.insert(ss);
                            }
                            continue;
                        }
                        if data.in_place_collect && data.nonnull_eq.contains(&import_id) {
                            for &v in d.inst_args(i) {
                                if let Some(ss) = origin(v) {
                                    object_cells.insert(ss);
                                }
                            }
                        } else if data.nonnull_eq.contains(&import_id) {
                            for &v in d.inst_args(i) {
                                if let Some(slot) = origin(v)
                                    .filter(|&s| matches!(f.sized_stack_slots[s].size, 8 | 16))
                                {
                                    nonnull_cells.insert(slot);
                                    split_slots.insert(slot);
                                }
                            }
                        }
                        if let Some(&width) = data.borrowed_objects.get(&import_id) {
                            if let Some(slot) = origin(d.inst_args(i)[1])
                                .filter(|&s| f.sized_stack_slots[s].size == width)
                            {
                                if width == 8 {
                                    object_cells.insert(slot);
                                } else {
                                    dyn_cells.insert(slot);
                                    aggregate_slots.insert(slot);
                                }
                            }
                        }
                        if matches!(
                            ret,
                            Returns::Opaque {
                                borrow: Some(_),
                                ..
                            } | Returns::NonNull {
                                borrow: Some(_),
                                ..
                            }
                        ) {
                            if let Some(slot) = origin(d.inst_args(i)[0]) {
                                if f.sized_stack_slots[slot].size != 8 {
                                    return Err("invalid NonNull receiver cell".into());
                                }
                                nonnull_cells.insert(slot);
                                split_slots.insert(slot);
                            }
                        }
                        if has_sret(&d.signatures[ext.signature]) {
                            if matches!(ret, Returns::Argument) {
                                vector_args.push(0);
                            }
                            regions.push(true);
                        }
                        if let Some(&lane) = data.compact_eq.get(&import_id) {
                            if let [left, right] = d.inst_args(i) {
                                let mut pair = [origin(*left), origin(*right)];
                                if let Some(&peer) = data.comparison_peer.get(&import_id) {
                                    pair[peer] = None;
                                    if pair[1 - peer].is_some() {
                                        compact_pairs.insert(i, (pair, lane));
                                    }
                                } else if pair[0].is_some()
                                    && pair[1].is_some()
                                    && pair[0] != pair[1]
                                {
                                    compact_pairs.insert(i, (pair, lane));
                                }
                            }
                        }
                        // Restore the storage class of a borrowed closure capture
                        // only for a local with the exact expected size.
                        let sret = has_sret(&d.signatures[ext.signature]);
                        for (lane, (idx, param)) in
                            Scalar::clif_inputs(args, usize::from(sret)).enumerate()
                        {
                            if !matches!(param, Some(Scalar::Opaque)) {
                                continue;
                            }
                            let key = (import_id, idx - usize::from(sret));
                            if data.transport_cells.contains(&key)
                                && !data.shared_cells.contains_key(&key)
                                && !data.compact_eq.contains_key(&import_id)
                            {
                                if let Some(ss) = origin(d.inst_args(i)[idx]) {
                                    if f.sized_stack_slots[ss].size==8 && !f.layout.blocks().any(|b| f.layout.block_insts(b).any(|op|matches!(d.insts[op],D::StackLoad{opcode:O::StackLoad,stack_slot,..} if stack_slot==ss))) && matches!(definitions.get(&(ss,0)),Some(Some(_))) {
                                        object_cells.insert(ss);
                                    }
                                }
                            }
                            if let Some(&contract) = data.shared_cells.get(&key) {
                                if let Some(ss) = origin(d.inst_args(i)[idx]) {
                                    if let Some(&Some(stored)) = definitions
                                        .get(&(ss, 0))
                                        .filter(|_| f.sized_stack_slots[ss].size == 8)
                                    {
                                        compact_cells.insert(ss, contract);
                                        if data.compact_strings.contains(&key) {
                                            if let (Some(local), Some(lane)) =
                                                (origin(stored), contract.1)
                                            {
                                                string_cells.insert(local, lane);
                                            }
                                        }
                                        // Follow an unambiguous Option<&T> input or call
                                        // result to a predicate taking exactly &&T.
                                        if let Some(expected) = data.optional_cell_args.get(&key) {
                                            let producer = || {
                                                let v = source_value(stored)?;
                                                if let Some(k) =
                                                    inputs.iter().position(|&input| input == v)
                                                {
                                                    return data.optional_cell_inputs.get(
                                                        &k.checked_sub(usize::from(
                                                            indirect || status,
                                                        ))?,
                                                    );
                                                }
                                                let D::Call { func_ref, .. } =
                                                    d.insts[d.value_def(v).inst()?]
                                                else {
                                                    return None;
                                                };
                                                let ExternalName::User(id) =
                                                    d.ext_funcs[func_ref].name
                                                else {
                                                    return None;
                                                };
                                                data.optional_cell_results
                                                    .get(&f.params.user_named_funcs()[id].index)
                                            };
                                            if producer() == Some(expected) {
                                                optional_cells.insert(ss, (i, idx));
                                            }
                                        }
                                    }
                                }
                            }
                            if !data.payload_borrows.is_empty() {
                                let payload = || {
                                    let v = d.resolve_aliases(*d.inst_args(i).get(idx)?);
                                    let load = d.value_def(v).inst()?;
                                    let (cell, address) = isolated_reload(f, v)?;
                                    let D::StackLoad {
                                        opcode: O::StackAddr,
                                        stack_slot: local,
                                        offset,
                                    } = d.insts[d.value_def(address).inst()?]
                                    else {
                                        return None;
                                    };
                                    if i32::from(offset) != 0
                                        || f.sized_stack_slots[local].size != 8
                                    {
                                        return None;
                                    }
                                    let root = d.resolve_aliases((*definitions.get(&(local, 0))?)?);
                                    let k = inputs
                                        .iter()
                                        .position(|&x| x == root)?
                                        .checked_sub(usize::from(indirect || status))?;
                                    data.payload_borrows
                                        .contains(&(import_id, idx - usize::from(sret), k))
                                        .then_some((cell, load, k, local))
                                };
                                if let Some((cell, load, k, local)) = payload() {
                                    reload_cells.insert(cell, (load, k, Some(local)));
                                }
                            }
                            // Require one full-width definition from the proven input.
                            if !data.cell_inputs.is_empty() {
                                let cell = || {
                                    let ss = origin(*d.inst_args(i).get(idx)?)?;
                                    if f.sized_stack_slots[ss].size != 8 {
                                        return None;
                                    }
                                    let v = d.resolve_aliases((*definitions.get(&(ss, 0))?)?);
                                    let k = inputs
                                        .iter()
                                        .position(|&x| x == v)?
                                        .checked_sub(usize::from(indirect || status))?;
                                    let key = (import_id, idx - usize::from(sret));
                                    (data.cell_inputs.contains(&(key.0, key.1, k)))
                                        .then_some((ss, k))
                                };
                                if let Some((ss, k)) = cell() {
                                    borrow_cells.insert(ss, k);
                                }
                            }
                            if let Some(&capture) =
                                data.capture_args.get(&(import_id, idx - usize::from(sret)))
                            {
                                let bytes = match capture {
                                    Scalar::SliceRef(1) => 16,
                                    Scalar::Aggregate(size) => size,
                                    Scalar::Ref { bits, .. } => bits / 8,
                                    _ => continue,
                                };
                                if let Some(ss) = d
                                    .inst_args(i)
                                    .get(idx)
                                    .and_then(|&v| origin(v))
                                    .filter(|&ss| f.sized_stack_slots[ss].size == bytes)
                                {
                                    let concrete =
                                        concrete_args.entry(i).or_insert_with(|| args.clone());
                                    concrete[lane] = Some(capture);
                                    if CallPlan::new(concrete, imports[&import_id].3, sret, ret)?
                                        != call_plans[&i]
                                    {
                                        return Err("capture ABI mismatch".into());
                                    }
                                    if matches!(capture, Scalar::Ref { .. }) {
                                        borrowed.insert(ss);
                                    }
                                }
                            }
                        }
                        let args = concrete_args.get(&i).unwrap_or(args);
                        for arg in args {
                            if let (Some(Scalar::FormatRef), Some(slot)) = (
                                arg,
                                d.inst_args(i).get(regions.len()).and_then(|&v| origin(v)),
                            ) {
                                format_cells.insert(slot);
                            }
                            if concrete_receivers.contains(&(
                                i,
                                regions.len() - usize::from(has_sret(&d.signatures[ext.signature])),
                            )) && matches!(arg, Some(Scalar::Opaque))
                            {
                                if let Some(slot) =
                                    d.inst_args(i).get(regions.len()).and_then(|&v| origin(v))
                                {
                                    if f.sized_stack_slots[slot].size != 8 {
                                        return Err("invalid erased cell".into());
                                    }
                                    object_cells.insert(slot);
                                }
                            }
                            if let (Some(Scalar::Ref { bits, .. }), Some(slot)) = (
                                arg,
                                d.inst_args(i).get(regions.len()).and_then(|&v| origin(v)),
                            ) {
                                if bits.div_ceil(8) < f.sized_stack_slots[slot].size {
                                    field_borrows.insert(slot);
                                }
                            }
                            if let (Some(Scalar::Nested(bits)), Some(slot)) = (
                                arg,
                                d.inst_args(i).get(regions.len()).and_then(|&v| origin(v)),
                            ) {
                                if f.sized_stack_slots[slot].size != 8
                                    || nested_cells
                                        .insert(slot, *bits)
                                        .is_some_and(|old| old != *bits)
                                {
                                    return Err("inconsistent nested borrow".into());
                                }
                            }
                            if let (Some(Scalar::Iterator(kind)), Some(slot)) = (
                                arg,
                                d.inst_args(i).get(regions.len()).and_then(|&v| origin(v)),
                            ) {
                                if f.sized_stack_slots[slot].size != 16
                                    || iter_slots
                                        .insert(slot, *kind)
                                        .is_some_and(|old| old != *kind)
                                {
                                    return Err("inconsistent iterator slot".into());
                                }
                            }
                            // Aggregate borrows can reach the constructor via a
                            // temporary tuple of references (e.g. a range).
                            if matches!(arg, Some(Scalar::Aggregate(_))) {
                                if let Some(slot) =
                                    d.inst_args(i).get(regions.len()).and_then(|&v| origin(v))
                                {
                                    aggregate_slots.insert(slot);
                                }
                            }
                            if matches!(arg, Some(Scalar::StrSlots)) {
                                let idx = regions.len();
                                if let Some(ss) = d.inst_args(i).get(idx).and_then(|&v| origin(v)) {
                                    if f.sized_stack_slots[ss].size == 16
                                        && d.inst_args(i)
                                            .get(idx + 1)
                                            .is_some_and(|&v| sentinel(v, 1))
                                    {
                                        singleton_tables.insert(ss);
                                        aggregate_slots.insert(ss);
                                    }
                                }
                            }
                            if matches!(arg, Some(Scalar::Tail)) {
                                if let Some(slot) =
                                    d.inst_args(i).get(regions.len()).and_then(|&v| origin(v))
                                {
                                    let n = f.sized_stack_slots[slot].size;
                                    if n == 0 || n % 16 != 0 || n > 2040 {
                                        return Err("invalid formatting array".into());
                                    }
                                    vectors.insert(slot);
                                    aggregate_slots.insert(slot);
                                }
                            }
                            if matches!(arg, Some(Scalar::Vector(_))) {
                                vector_args.push(regions.len());
                            }
                            if stride(arg).is_some()
                                || c_byte_query(args, ret)
                                || (byte_ranges(args, ret) && matches!(arg, Some(Scalar::Thin(..))))
                            {
                                // A counted range can begin inside a small local array.
                                let base = |v| {
                                    origin(v).or_else(|| {
                                        let inst = d.value_def(d.resolve_aliases(v)).inst()?;
                                        if let D::Binary {
                                            opcode: O::Iadd,
                                            args: [x, y],
                                        } = d.insts[inst]
                                        {
                                            origin(x).or_else(|| origin(y))
                                        } else {
                                            None
                                        }
                                    })
                                };
                                if let Some(slot) =
                                    d.inst_args(i).get(regions.len()).copied().and_then(base)
                                {
                                    slice_args.insert(slot);
                                }
                            }
                            regions.push(matches!(
                                arg,
                                Some(
                                    Scalar::Aggregate(_)
                                        | Scalar::Owned(_)
                                        | Scalar::Iterator(_)
                                        | Scalar::FormatRef
                                        | Scalar::SliceRef(_)
                                        | Scalar::Builder(..)
                                        | Scalar::SliceReceiver(_)
                                        | Scalar::NestedAggregate(_)
                                        | Scalar::SlicePair(..)
                                        | Scalar::CountedIter(..)
                                        | Scalar::IterPair(..)
                                        | Scalar::IterGroup(..)
                                        | Scalar::FlaggedIter
                                        | Scalar::WideIter
                                        | Scalar::Typed(_)
                                        | Scalar::Closure(..)
                                        | Scalar::OwnedRecord(_)
                                        | Scalar::MutAggregate(_)
                                        | Scalar::Vector(_)
                                )
                            ));
                            if stride(arg).is_some() {
                                regions.push(false);
                            }
                        }
                    }
                }
                for (index, &v) in d.inst_args(i).iter().enumerate() {
                    let Some(def) = d.value_def(d.resolve_aliases(v)).inst() else {
                        continue;
                    };
                    let D::StackLoad {
                        opcode: O::StackAddr,
                        stack_slot,
                        offset,
                    } = d.insts[def]
                    else {
                        continue;
                    };
                    // A fill uses the destination's storage class. It
                    // does not turn a by-value array into a scalar borrow.
                    if index == 0 && matches!(ext.name, ExternalName::LibCall(LibCall::Memset)) {
                        filled.insert(stack_slot);
                    } else if regions.get(index) == Some(&true) || dyn_cells.contains(&stack_slot) {
                        if vector_args.contains(&index) {
                            vectors.insert(stack_slot);
                        }
                        aggregate_slots.insert(stack_slot);
                    } else if matches!(f.sized_stack_slots[stack_slot].size, 1 | 2 | 4 | 8 | 16) {
                        if i32::from(offset) != 0 {
                            field_borrows.insert(stack_slot);
                        }
                        borrowed.insert(stack_slot);
                    }
                }
            }
        }
    }
    // A borrow of a field (including Fp.f at offset zero) cannot use the
    // whole-slot scalar cell. Preserve its displacement and field width.
    for slot in field_borrows.intersection(&split_slots) {
        borrowed.remove(slot);
        aggregate_slots.insert(*slot);
    }
    // An indexed local needs bounded storage even when a single word
    // initializes the whole array and it never crosses a call.
    aggregate_slots.extend(indexed_slots.iter().copied());
    for slot in slice_args {
        // A small array initialized through an aggregate result can also
        // feed a slice without ever being split into individual stores.
        if !aggregate_slots.contains(&slot) && !split_slots.contains(&slot) {
            continue;
        }
        borrowed.remove(&slot);
        aggregate_slots.insert(slot);
    }
    for slot in filled {
        if split_slots.contains(&slot)
            || !matches!(f.sized_stack_slots[slot].size, 1 | 2 | 4 | 8 | 16)
        {
            aggregate_slots.insert(slot);
        }
    }
    let take_slot = pointer_count + 1;
    if data.take_box {
        pointer_count += 2;
    }
    let iterator_base = pointer_count;
    let mut iterator_root = iterator_base;
    pointer_count += params
        .iter()
        .filter(|p| matches!(p, Some(Scalar::Iterator(_))))
        .count() as u32;
    let mut erased_captures = std::collections::BTreeSet::new();
    let mut record_slots = record::slots(
        f,
        params,
        incoming,
        returns_abi,
        imports,
        data,
        &concrete_args,
        origin,
        source_value,
        &mut aggregate_slots,
        &mut erased_captures,
    )?;
    compact_cells.retain(|ss, _| {
        !object_cells.contains(ss)
            && !borrow_cells.contains_key(ss)
            && !nested_cells.contains_key(ss)
            && !record_slots.contains_key(ss)
            && !split_slots.contains(ss)
            && !aggregate_slots.contains(ss)
            && !reload_cells.contains_key(ss)
    });
    // A projected address must be private to this comparison. Reject
    // other loads, multiple address users and indirect escapes.
    compact_pairs.retain(|&call, (pair, lane)| {
        pair.iter().zip(d.inst_args(call)).all(|(&slot, &value)| {
            let Some(slot) = slot else { return true };
            if !matches!(compact_cells.get(&slot), Some((_,Some(k))) if k == lane) {
                return false;
            }
            let value = d.resolve_aliases(value);
            let Some(addr) = d.value_def(value).inst() else {return false};
            f.layout.blocks().all(|b| f.layout.block_insts(b).all(|inst| {
                !matches!(d.insts[inst], D::StackLoad{stack_slot,..} if stack_slot == slot && inst != addr)
                    && (inst == call || !d.inst_values(inst).any(|v| d.resolve_aliases(v) == value))
            }))
        })
    });
    let projected_cells: std::collections::BTreeSet<_> = compact_pairs
        .values()
        .flat_map(|(pair, _)| *pair)
        .flatten()
        .collect();
    // A predicate may read the cell through its Rust-call tuple.
    // No other address user may replace the reference before a reload.
    optional_cells.retain(|&ss, &mut (call, idx)| {
        let arg = d.resolve_aliases(d.inst_args(call)[idx]);
        let Some(addr) = source_value(arg) else {
            return false;
        };
        let alias = if arg == addr {
            None
        } else {
            let Some(load) = d.value_def(arg).inst() else {
                return false;
            };
            let D::StackLoad {
                opcode: O::StackLoad,
                stack_slot,
                ..
            } = d.insts[load]
            else {
                return false;
            };
            if f.sized_stack_slots[stack_slot].size != 8 {
                return false;
            }
            Some((stack_slot, load))
        };
        for block in f.layout.blocks() {
            for inst in f.layout.block_insts(block) {
                if let D::StackLoad {
                    opcode, stack_slot, ..
                } = d.insts[inst]
                {
                    if (stack_slot == ss && opcode == O::StackAddr && d.first_result(inst) != addr)
                        || alias.is_some_and(|(s, load)| s == stack_slot && load != inst)
                    {
                        return false;
                    }
                }
                if inst == call {
                    if d.inst_values(inst)
                        .filter(|&v| d.resolve_aliases(v) == arg)
                        .count()
                        != 1
                    {
                        return false;
                    }
                    continue;
                }
                if matches!(d.insts[inst], D::StackStore { stack_slot, arg: v, .. }
                    if alias.is_some_and(|(s, _)| s == stack_slot) && d.resolve_aliases(v) == addr)
                {
                    continue;
                }
                if d.inst_values(inst)
                    .any(|v| [arg, addr].contains(&d.resolve_aliases(v)))
                {
                    return false;
                }
            }
        }
        true
    });
    for (ss, lane) in string_cells {
        let layout = record::Layout::argument(lane, data).ok_or("missing string wrapper layout")?;
        if layout.size != 16
            || f.sized_stack_slots[ss].size != 16
            || record_slots.get(&ss).is_some_and(|l| l != &layout)
        {
            return Err("incompatible string wrapper".into());
        }
        aggregate_slots.insert(ss);
        record_slots.insert(ss, layout);
    }
    object_cells.extend(compact_cells.keys().copied());
    // A captured slice descriptor must keep its length next to the
    // protected base. Require both words of the same incoming slice.
    for &ss in &erased_captures {
        if f.sized_stack_slots[ss].size == 16 && !record_slots.contains_key(&ss) {
            let word = |at| {
                definitions
                    .get(&(ss, at))
                    .copied()
                    .flatten()
                    .map(|v| d.resolve_aliases(v))
            };
            if Scalar::clif_inputs(params, usize::from(indirect || status)).any(|(k, lane)| {
                matches!(lane, None | Some(Scalar::SliceArg(1, 1, false)))
                    && word(0) == Some(inputs[k])
                    && word(8) == inputs.get(k + 1).copied()
            }) {
                record_slots.insert(
                    ss,
                    record::Layout::argument(Scalar::SliceRef(1), data).unwrap(),
                );
                aggregate_slots.insert(ss);
            }
        }
    }
    for &ss in &singleton_tables {
        let layout =
            record::Layout::argument(Scalar::SliceRef(1), data).ok_or("missing str descriptor")?;
        if record_slots.get(&ss).is_some_and(|old| old != &layout) {
            return Err("conflicting str descriptor".into());
        }
        record_slots.insert(ss, layout);
    }
    // An address-taken pointer spill needs a separate tag cell. Trace
    // unique definitions to typed origins, never infer a tag from i64.
    let mut carriers = BTreeMap::<Value, Vec<Value>>::new();
    let mut spills = BTreeMap::new();
    let mut recursive_spills = std::collections::BTreeSet::new();
    let mut integer_returns = std::collections::BTreeSet::new();
    let mut nullable_spills = std::collections::BTreeSet::new();
    let unit_returns;
    let mut pointer_returns = std::collections::BTreeSet::new();
    let mut spill_sources = BTreeMap::<_, Vec<Value>>::new();
    let mut snapshots = BTreeMap::new();
    let direct = inputs
        .get(usize::from(indirect || status)..)
        .unwrap_or_default();
    {
        let input_lane = |root| {
            Scalar::clif_inputs(params, 0)
                .find(|&(k, _)| direct.get(k) == Some(&root))
                .and_then(|(_, &lane)| lane)
        };
        let tagged = |v, known: &BTreeMap<StackSlot, record::Layout>| {
            let Some(v) = source_value(v) else {
                return false;
            };
            let Some(i) = d.value_def(v).inst() else {
                return matches!(input_lane(v), Some(Scalar::Opaque | Scalar::Thin(..)));
            };
            if let D::Load {
                opcode: O::Load,
                arg,
                flags,
                offset,
            } = d.insts[i]
            {
                let mut base = arg;
                let mut at = i32::from(offset);
                if let Some(D::BinaryImm64 {
                    opcode: O::IaddImm,
                    arg,
                    imm,
                }) = source(base).map(|i| d.insts[i])
                {
                    let Some(sum) = i32::try_from(imm.bits())
                        .ok()
                        .and_then(|v| v.checked_add(at))
                    else {
                        return false;
                    };
                    at = sum;
                    base = arg;
                }
                if flags.notrap() {
                    if let Some(D::StackLoad {
                        opcode: O::StackAddr,
                        stack_slot,
                        offset,
                    }) = source(base).map(|i| d.insts[i])
                    {
                        return known
                            .get(&stack_slot)
                            .and_then(|l| {
                                l.shared_projection(at.checked_add(i32::from(offset))?, 64)
                            })
                            .is_some_and(|(_, s)| s == Scalar::Opaque);
                    }
                }
                if flags.notrap()
                    && source_value(base)
                        .and_then(input_lane)
                        .and_then(|s| record::Layout::argument(s, data))
                        .and_then(|l| l.shared_projection(at, 64))
                        .is_some_and(|(_, s)| s == Scalar::Opaque)
                {
                    return true;
                }
            }
            // A static method table is a protected symbol even when a
            // different branch passes through the original box's metadata.
            if let D::UnaryGlobalValue {
                opcode: O::SymbolValue,
                global_value,
            } = d.insts[i]
            {
                if let cranelift_codegen::ir::GlobalValueData::Symbol {
                    name: ExternalName::User(key),
                    ..
                } = f.global_values[global_value]
                {
                    let sym = &f.params.user_named_funcs()[key];
                    return sym.namespace == 1 && data.fn_statics.contains_key(&sym.index);
                }
            }
            if matches!(verified_loads.get(&i), Some((_, _, Scalar::Opaque))) {
                return true;
            }
            let D::Call { func_ref, .. } = d.insts[i] else {
                return false;
            };
            let ExternalName::User(key) = d.ext_funcs[func_ref].name else {
                return false;
            };
            let Some((_, _, ret, _)) = imports.get(&f.params.user_named_funcs()[key].index) else {
                return false;
            };
            matches!(
                ret,
                Returns::TaggedPointer
                    | Returns::TaggedPair
                    | Returns::Thin(_)
                    | Returns::Opaque { borrow: None, .. }
            ) || d
                .inst_results(i)
                .iter()
                .zip(ret.lanes())
                .any(|(&x, &lane)| x == v && lane == Scalar::Opaque)
        };
        let addressed: std::collections::BTreeSet<_> = f
            .layout
            .blocks()
            .flat_map(|b| f.layout.block_insts(b))
            .filter_map(|i| match d.insts[i] {
                D::StackLoad {
                    opcode: O::StackAddr,
                    stack_slot,
                    ..
                } => Some(stack_slot),
                _ => None,
            })
            .collect();
        // rustc can lower a whole record move to stores through StackAddr
        // instead of StackStore. Only infer storage for a complete sequence
        // of uniquely defined words. Actual writes still require a tag.
        let mut typed_spills = BTreeMap::new();
        for block in f.layout.blocks() {
            for i in f.layout.block_insts(block) {
                let D::Call { func_ref, .. } = d.insts[i] else {
                    continue;
                };
                let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
                    continue;
                };
                let id = f.params.user_named_funcs()[k].index;
                let Some(&lane) = data.shared_arguments.get(&id) else {
                    continue;
                };
                let start = usize::from(has_sret(&d.signatures[d.ext_funcs[func_ref].signature]));
                if let Some(slot) = d.inst_args(i).get(start).and_then(|&v| origin(v)) {
                    typed_spills.insert(slot, lane);
                }
            }
        }
        let mut words = definitions.clone();
        for block in f.layout.blocks() {
            for i in f.layout.block_insts(block) {
                if let D::Store {
                    opcode: O::Store,
                    args: [v, ptr],
                    offset,
                    flags,
                } = d.insts[i]
                {
                    if let Some(D::StackLoad {
                        opcode: O::StackAddr,
                        stack_slot: ss,
                        offset: base,
                    }) = source(ptr).map(|k| d.insts[k])
                    {
                        let Some(at) = i32::from(base).checked_add(i32::from(offset)) else {
                            continue;
                        };
                        words
                            .entry((ss, at))
                            .and_modify(|v| *v = None)
                            .or_insert(flags.notrap().then_some(v));
                    }
                }
            }
        }
        for &ss in &addressed {
            let n = f.sized_stack_slots[ss].size;
            if !(8..=4080).contains(&n)
                || n % 8 != 0
                || (n == 8 && split_slots.contains(&ss))
                || object_cells.contains(&ss)
                || nested_cells.contains_key(&ss)
                || record_slots.contains_key(&ss)
                || iter_slots.contains_key(&ss)
                || words.range((ss, i32::MIN)..=(ss, i32::MAX)).count() != n as usize / 8
            {
                continue;
            }
            let fields: Option<Vec<_>> = (0..n)
                .step_by(8)
                .map(|at| {
                    let v = (*words.get(&(ss, at as i32))?)?;
                    if !matches(v, 64) {
                        return None;
                    }
                    // Reserve a tag for a single borrowed input captured by
                    // address. Keep the outer erased field and ABI unchanged.
                    let captured = erased_captures.contains(&ss)
                        && matches!(
                            source_value(v).and_then(input_lane),
                            Some(
                                Scalar::Aggregate(_)
                                    | Scalar::MutAggregate(_)
                                    | Scalar::Closure(_, Some(_))
                                    | Scalar::Typed(_)
                                    | Scalar::Formatter
                                    | Scalar::SliceRef(1)
                                    | Scalar::Ref { mutable: false, .. }
                            )
                        );
                    let kind = if n > 8
                        && source_value(v).and_then(input_lane) == Some(Scalar::Formatter)
                    {
                        Scalar::Formatter
                    } else if captured
                        || tagged(v, &record_slots)
                        || (typed_spills
                            .get(&ss)
                            .and_then(|&k| record::Layout::argument(k, data))
                            .is_some_and(|l| {
                                l.size == n && l.field(at, 64) == Ok(Some(Scalar::Opaque))
                            }))
                    {
                        Scalar::Opaque
                    } else {
                        Scalar::Int(64, false)
                    };
                    Some((at, kind))
                })
                .collect();
            let Some(fields) = fields else {
                continue;
            };
            if !fields
                .iter()
                .any(|&(_, s)| matches!(s, Scalar::Opaque | Scalar::Formatter))
            {
                continue;
            }
            let layout = record::Layout::from(&Returns::Record(n, fields)).unwrap();
            if layout.physical() > 4080 {
                continue;
            }
            borrowed.remove(&ss);
            aggregate_slots.insert(ss);
            record_slots.insert(ss, layout);
        }
        // Plan protected joins before assigning scalar frame offsets.
        // A candidate reserves space only. Every edge still needs a tag.
        let mut work: Vec<_> = edges
            .keys()
            .copied()
            .filter(|&v| tagged(v, &record_slots))
            .collect();
        while let Some(v) = work.pop() {
            for &p in edges.get(&v).into_iter().flatten() {
                if !carriers.contains_key(&p) {
                    carriers.insert(p, vec![]);
                    work.push(p);
                }
            }
        }
        for (&v, targets) in &edges {
            for p in targets {
                if let Some(incoming) = carriers.get_mut(p) {
                    incoming.push(v);
                }
            }
        }
        let mut mixed = std::collections::BTreeSet::new();
        // A private return place has an ABI even when different producers
        // use different homes. Reserve storage only. Each store must still
        // supply a protected value or the exact Rust niche.
        // Result<(), E> can omit the second word on success. Only a
        // complete, private return place may synthesize that inactive pair.
        unit_returns = if data.unit_success && returns_abi.mixed() == Some((1, Scalar::Opaque)) {
            return_slots(f, |ss| {
                definitions.get(&(ss, 8)) == Some(&None)
                    && !addressed.contains(&ss)
                    && !record_slots.contains_key(&ss)
                    && definitions.get(&(ss, 0)) == Some(&None)
            })
        } else {
            Default::default()
        };
        let pair = matches!(returns_abi, Returns::TaggedPair);
        if matches!(returns_abi, Returns::TaggedPointer)
            || (data.null_first_pointer
                && (pair || returns_abi.mixed() == Some((0, Scalar::Opaque))))
        {
            pointer_returns = return_slots(f, |ss| {
                !addressed.contains(&ss)
                    && !record_slots.contains_key(&ss)
                    && definitions.get(&(ss, 0)) == Some(&None)
            });
        }
        // A scalar return can overlap an error pointer in the input
        // enum. Only a complete private integer destination can request
        // the guarded numeric snapshot instead of the protected sidecar.
        if matches!(result, [Scalar::Int(64, false), Scalar::Int(64, false)])
            && !data.input_words.is_empty()
        {
            integer_returns = return_slots(f, |ss| {
                !addressed.contains(&ss)
                    && !record_slots.contains_key(&ss)
                    && definitions.get(&(ss, 0)) == Some(&None)
            });
        }
        // A loop may reset a private Option<&T> input through a unique
        // zero spill. Neither a raw integer nor an arbitrary pointer proves
        // that the slot has this niche.
        if !data.nullable_inputs.is_empty() {
            for b in f.layout.blocks() {
                for i in f.layout.block_insts(b) {
                    if let D::StackStore {
                        stack_slot,
                        offset,
                        arg,
                        ..
                    } = d.insts[i]
                    {
                        if !addressed.contains(&stack_slot)
                            && f.sized_stack_slots[stack_slot].size == 8
                            && i32::from(offset) == 0
                            && matches(arg, 64)
                            && data
                                .nullable_inputs
                                .iter()
                                .any(|&k| direct.get(k) == Some(&d.resolve_aliases(arg)))
                        {
                            nullable_spills.insert(stack_slot);
                        }
                    }
                }
            }
        }
        // Only complete, repeated pointer writes qualify for a shared cell.
        // Reloads get independent snapshots so later stores cannot change SSA.
        for b in f.layout.blocks() {
            for i in f.layout.block_insts(b) {
                if let D::StackStore {
                    stack_slot,
                    offset,
                    arg,
                    ..
                } = d.insts[i]
                {
                    let at = i32::from(offset);
                    let output = (pointer_returns.contains(&stack_slot) && (at == 0 || pair))
                        || (at == 8 && unit_returns.contains(&stack_slot));
                    if !record_slots.contains_key(&stack_slot)
                        && (output || definitions.get(&(stack_slot, at)) == Some(&None))
                        && matches(arg, 64)
                    {
                        let key = (stack_slot, i64::from(at), 8i64);
                        // A call returning a record may initialize a local through
                        // its result address, with no SSA StackStore definition.
                        let record_pointer = || {
                            let Some(D::StackLoad {
                                opcode: O::StackLoad,
                                stack_slot: source,
                                offset,
                            }) = d
                                .value_def(d.resolve_aliases(arg))
                                .inst()
                                .map(|i| d.insts[i])
                            else {
                                return false;
                            };
                            record_slots
                                .get(&source)
                                .and_then(|l| l.shared_projection(i32::from(offset), 64))
                                .is_some_and(|(_, kind)| kind == Scalar::Opaque)
                        };
                        let reset = nullable_spills.contains(&stack_slot)
                            && source_value(arg).is_some_and(|v| sentinel(v, 0));
                        if output
                            || reset
                            || tagged(arg, &record_slots)
                            || record_pointer()
                            || (data.in_place_collect
                                && source(arg)
                                    .is_some_and(|i| matches!(d.insts[i], D::Call { .. })))
                        {
                            spills.entry(key).or_insert(0u32);
                            spill_sources
                                .entry(key)
                                .or_default()
                                .push(d.resolve_aliases(arg));
                        } else {
                            mixed.insert(key);
                        }
                    }
                }
            }
        }
        spills.retain(|k, _| !mixed.contains(k));
        // A private pointer variable can select its entry value or the
        // result of a direct self call. Verify every reaching producer
        // before retaining the pointee across the protected spill.
        if !data.recursive_inputs.is_empty()
            && matches!(returns_abi, Returns::Thin(_) | Returns::TaggedPointer)
        {
            for &key @ (ss, at, _) in spills.keys() {
                if addressed.contains(&ss) || at != 0 || f.sized_stack_slots[ss].size != 8 {
                    continue;
                }
                let mut input = false;
                let mut recursive = false;
                let exact = spill_sources[&key].iter().all(|&v| {
                    if data
                        .recursive_inputs
                        .iter()
                        .any(|&k| direct.get(k) == Some(&v))
                    {
                        input = true;
                        return true;
                    }
                    let Some(D::Call { func_ref, .. }) = d.value_def(v).inst().map(|i| d.insts[i])
                    else {
                        return false;
                    };
                    let ExternalName::User(id) = d.ext_funcs[func_ref].name else {
                        return false;
                    };
                    let symbol = &f.params.user_named_funcs()[id];
                    recursive = matches!(&f.name,
                        cranelift_codegen::ir::UserFuncName::User(me) if me == symbol);
                    recursive
                });
                if exact && input && recursive {
                    recursive_spills.insert(key);
                }
            }
        }
    }
    payload_tails
        .retain(|_, (_, slot, _)| record_slots.get(slot).is_some_and(record::Layout::plain));
    // The code-size arrays are unsized on separate arms. The third
    // arm supplies a slice returned by IndexMut. Keep all three paired.
    if matches!(params.first(), Some(Some(Scalar::MutAggregate(10504)))) {
        for b in f.layout.blocks() {
            let mut stores = f.layout.block_insts(b).peekable();
            while let Some(i) = stores.next() {
                let D::StackStore {
                    stack_slot,
                    offset,
                    arg,
                    ..
                } = d.insts[i]
                else {
                    continue;
                };
                let Some(&j) = stores.peek() else { continue };
                let D::StackStore {
                    stack_slot: ss,
                    offset: off,
                    arg: count,
                    ..
                } = d.insts[j]
                else {
                    continue;
                };
                if ss != stack_slot || i32::from(offset) != 0 || i32::from(off) != 8 {
                    continue;
                }
                let def = |v| d.value_def(d.resolve_aliases(v)).inst().map(|i| d.insts[i]);
                if let (
                    Some(D::BinaryImm64 {
                        opcode: O::IaddImm,
                        imm,
                        ..
                    }),
                    Some(D::UnaryImm {
                        opcode: O::Iconst,
                        imm: n,
                    }),
                ) = (def(arg), def(count))
                {
                    if matches!((imm.bits(), n.bits()), (0x28f1, 19) | (0x28a0, 32)) {
                        slice_inputs
                            .insert(d.resolve_aliases(arg), (d.resolve_aliases(count), 1, true));
                    }
                }
            }
        }
    }
    // A shared byte field can join a slice returned by a call. Require
    // the same two verified loads that back the tagged byte snapshot.
    if let (Some(_), Some(&id)) = (&shared, data.input_descriptors.get(&0)) {
        for (&load, &(index, _, kind)) in &verified_loads {
            if index != 0 || kind != Scalar::Opaque || projection_bases.contains_key(&load) {
                continue;
            }
            let D::Load { offset, .. } = d.insts[load] else { continue };
            let at = i32::from(offset);
            if !data.descriptors[id].bytes.contains(&(at as u32)) {
                continue;
            }
            let Some(count) = paired_length(load, at) else { continue };
            if verified_loads.get(&count) == Some(&(0, at + 8, Scalar::Int(64, false))) {
                slice_inputs.insert(d.first_result(load), (d.first_result(count), 1, false));
            }
        }
    }
    let stack_joins = record::slice_joins(f, &slice_inputs);
    for (&slot, layout) in &stack_joins {
        record_slots.insert(slot, layout.clone());
    }
    let mut local_parts = Vec::new();
    if record_slots.values().any(record::Layout::is_formatted) {
        // A sign may be selected through several joins of static &str
        // constants. Propagate only the shared sign requirement backward.
        let mut signs = std::collections::BTreeSet::new();
        for b in f.layout.blocks() {
            for i in f.layout.block_insts(b) {
                let D::StackStore {
                    stack_slot,
                    offset,
                    arg,
                    ..
                } = d.insts[i]
                else {
                    continue;
                };
                if !record_slots
                    .get(&stack_slot)
                    .is_some_and(record::Layout::is_formatted)
                {
                    continue;
                }
                if i32::from(offset) == 0 {
                    signs.insert(d.resolve_aliases(arg));
                }
                if let Some(table) = parts::LocalTable::find(f, i, &definitions) {
                    local_parts.push(table);
                }
            }
        }
        loop {
            let old = signs.len();
            for (&v, targets) in &edges {
                if targets.iter().any(|p| signs.contains(p)) {
                    signs.insert(v);
                }
            }
            if signs.len() == old {
                break;
            }
        }
        for v in signs {
            slice_uses.entry(v).or_insert(false);
        }
    }
    record::slice_sources(f, &record_slots, &mut slices, &mut shared_view_slots);
    // A loop may start with a descriptor reload whose layout is known
    // only during emission. A typed consumer can request a slice home,
    // but cannot make an integer or raw pointer pass the edge checks.
    let mut slice_joins = BTreeMap::new();
    let mut work: Vec<_> = slices.into_iter().collect();
    for &p in edges.values().flatten() {
        if let Some(&write) = slice_uses.get(&p) {
            if !homes.contains_key(&p) && !slice_joins.contains_key(&p) {
                pointer_count += 1;
                slice_joins.insert(p, (pointer_count, write));
                work.push((p, write));
            }
        }
    }
    while let Some((source, write)) = work.pop() {
        for &v in edges.get(&source).into_iter().flatten() {
            if let Some(&(_, old)) = slice_joins.get(&v) {
                if write != old {
                    return Err("incompatible slice permissions at join".into());
                }
                continue;
            }
            if homes.contains_key(&v) {
                return Err("incompatible slice and reference join".into());
            }
            pointer_count += 1;
            slice_joins.insert(v, (pointer_count, write));
            work.push((v, write));
        }
    }
    // Inlined Argument constructors store the receiver beside a reified
    // formatter. Recover its Rust layout only from a unique, typed pair.
    for (&(pair, at), &code) in &definitions {
        if at != 8 || f.sized_stack_slots[pair].size != 16 {
            continue;
        }
        let Some(inst) = code.and_then(|v| d.value_def(d.resolve_aliases(v)).inst()) else {
            continue;
        };
        let D::FuncAddr { func_ref, .. } = d.insts[inst] else {
            continue;
        };
        let ExternalName::User(key) = d.ext_funcs[func_ref].name else {
            continue;
        };
        let Some((_, params, _, _)) = imports.get(&f.params.user_named_funcs()[key].index) else {
            continue;
        };
        let [Some(receiver), Some(Scalar::Formatter)] = params.as_slice() else {
            continue;
        };
        let Some(slot) = definitions
            .get(&(pair, 0))
            .copied()
            .flatten()
            .and_then(origin)
        else {
            continue;
        };
        if let Some(layout) = record::Layout::argument(*receiver, data) {
            if f.sized_stack_slots[slot].size != layout.size
                || record_slots
                    .insert(slot, layout.clone())
                    .is_some_and(|old| old != layout)
            {
                return Err("inconsistent formatter receiver layout".into());
            }
        } else if matches!(receiver, Scalar::FormatRef) {
            format_cells.insert(slot);
        } else if matches!(receiver, Scalar::Aggregate(_)) {
            aggregate_slots.insert(slot);
        } else if let Scalar::Nested(bits) = *receiver {
            if f.sized_stack_slots[slot].size != 8
                || nested_cells
                    .insert(slot, bits)
                    .is_some_and(|old| old != bits)
            {
                return Err("inconsistent formatter reference cell".into());
            }
        }
    }
    // Inlined format_args! can store the vector address directly in
    // the second word of an address-taken Arguments rather than pass
    // it to an out-of-line constructor.
    for &cell in &format_cells {
        if let Some(slot) = definitions
            .get(&(cell, 8))
            .copied()
            .flatten()
            .and_then(origin)
        {
            let n = f.sized_stack_slots[slot].size;
            if n == 0 || n % 16 != 0 || n > 2040 {
                return Err("invalid formatting array".into());
            }
            vectors.insert(slot);
            aggregate_slots.insert(slot);
        }
    }
    if !vectors.is_empty() {
        // Preserve the value read by each CLIF load even if its source
        // is subsequently overwritten by another constructor.
        for b in f.layout.blocks() {
            for i in f.layout.block_insts(b) {
                if matches!(
                    d.insts[i],
                    D::Load { .. }
                        | D::StackLoad {
                            opcode: O::StackLoad,
                            ..
                        }
                ) && matches(d.first_result(i), 64)
                {
                    pointer_count += 1;
                    field_slots.insert(i, pointer_count);
                }
            }
        }
    }
    for &slot in &format_cells {
        if f.sized_stack_slots[slot].size != 16
            || vectors.contains(&slot)
            || record_slots.contains_key(&slot)
            || iter_slots.contains_key(&slot)
            || nested_cells.contains_key(&slot)
            || [0, 8]
                .iter()
                .any(|&at| !matches!(definitions.get(&(slot, at)), Some(Some(_))))
        {
            return Err("invalid borrowed format storage".into());
        }
        aggregate_slots.insert(slot);
    }
    let mut records = record::Records::default();
    let mut variant_inputs = BTreeMap::new();
    let mut owned_arrays: BTreeMap<u32, super::PointerArray> = BTreeMap::new();
    let mut none_cells = BTreeMap::new();
    let mut returned_refs = BTreeMap::new();
    let mut plain_blocks = BTreeMap::new();
    let mut pair_snapshots = std::collections::BTreeSet::new();
    let mut pair_types = BTreeMap::new();
    let mut pair_reloads = BTreeMap::new();
    let mut pair_fields = BTreeMap::new();
    let mut pair_borrows = std::collections::BTreeSet::new();
    let mut cell_origins = BTreeMap::new();
    let mut pair_cells = std::collections::BTreeSet::new();
    let mut box_destination = None;
    let mut stack_array = None;
    let mut drop_bases = BTreeMap::new();
    let mut uninit_boxes = BTreeMap::new();
    let mut table_bases = BTreeMap::new();
    let mut projected_writes = BTreeMap::new();
    // These SSA results deliberately have no ordinary Home. Only a matching
    // core read may consume the cell. A spill, cast or escape must fail.
    let mut selected_cells = BTreeMap::new();
    let mut indexed_returns = BTreeMap::new();
    if matches!(result, [Scalar::Ref { .. }]) {
        records.front_limits = Some(BTreeMap::new());
    }
    if let Some(layout) = record::Layout::from(returns_abi) {
        if layout.physical() > 4080 {
            return Err("protected result exceeds storage limit".into());
        }
        if let Some(fields) = &data.output_variant {
            records.output_variant = Some(layout.variant(fields));
        }
        records.layouts.insert(1, layout);
    }
    if !name_refs.is_empty()
        || matches!(returns_abi, Returns::TaggedRaw(..))
        || params.contains(&Some(Scalar::PtrSlots))
        || params.contains(&Some(Scalar::Iter(IterKind::Pointers)))
        || imports
            .values()
            .any(|(_, _, ret, _)| matches!(ret, Returns::Iter(IterKind::Pointers)))
        || data.borrowed_inputs.values().any(|&p| {
            record::Layout::argument(p, data)
                .is_some_and(|l| l.fields.iter().any(|&(_, k)| k == Scalar::Opaque))
        })
        || shared.as_ref().is_some_and(|l| {
            l.fields
                .iter()
                .any(|&(_, k)| matches!(k, Scalar::MaybeIter(..)))
        })
        || data.pair_load
        || !data.cell_pointers.is_empty()
        || !nested_cells.is_empty()
        || !record_slots.is_empty()
        || !records.layouts.is_empty()
        || data
            .borrowed_inputs
            .values()
            .any(|&s| matches!(s, Scalar::SliceRef(1)))
        || data.referents().any(|s| {
            record::Layout::argument(s, data)
                .is_some_and(|l| l.physical() > l.size.next_multiple_of(16))
        })
        || params.iter().any(|p| {
            matches!(
                p,
                Some(
                    Scalar::SliceRef(_)
                        | Scalar::Builder(..)
                        | Scalar::SliceReceiver(_)
                        | Scalar::NestedAggregate(_)
                        | Scalar::SlicePair(..)
                        | Scalar::CountedIter(..)
                        | Scalar::IterPair(..)
                        | Scalar::IterGroup(..)
                        | Scalar::FlaggedIter
                        | Scalar::WideIter
                        | Scalar::Typed(_)
                        | Scalar::Closure(..)
                        | Scalar::OwnedRecord(_)
                        | Scalar::Nested(_)
                )
            )
        })
    {
        records.identify_error_reads(f, &record_slots);
        aggregate_slots.extend(record_slots.keys().copied());
        for b in f.layout.blocks() {
            for i in f.layout.block_insts(b) {
                if matches!(
                    d.insts[i],
                    D::Load { .. }
                        | D::StackLoad {
                            opcode: O::StackLoad,
                            ..
                        }
                ) && matches(d.first_result(i), 64)
                {
                    pointer_count += 1;
                    records.snapshots.insert(i, pointer_count);
                }
            }
        }
    }
    // Track the actual return place, not every i64 stack slot. Each
    // reload takes a separate snapshot so a later write cannot alias it.
    let mut optional_slots = BTreeMap::new();
    let mut optional_loads = BTreeMap::new();
    // Back-propagate through stack copies of an optional string.
    loop {
        let before = shared_view_slots.len();
        for b in f.layout.blocks() {
            for i in f.layout.block_insts(b) {
                let D::StackStore {
                    arg,
                    stack_slot,
                    offset,
                    ..
                } = d.insts[i]
                else {
                    continue;
                };
                if i32::from(offset) != 0 || !shared_view_slots.contains(&stack_slot) {
                    continue;
                }
                let Some(prev) = d.value_def(d.resolve_aliases(arg)).inst() else {
                    continue;
                };
                if let D::StackLoad {
                    opcode: O::StackLoad,
                    stack_slot: src,
                    offset,
                    ..
                } = d.insts[prev]
                {
                    if i32::from(offset) == 0 && f.sized_stack_slots[src].size == 16 {
                        shared_view_slots.insert(src);
                    }
                }
            }
        }
        if shared_view_slots.len() == before {
            break;
        }
    }
    for &ss in &shared_view_slots {
        pointer_count += 1;
        optional_slots.insert((ss, 0), (pointer_count, 0, false));
    }
    let nullable_fields = match *returns_abi {
        Returns::NullableView(write, _) => vec![(0, 0, 16, 0, write)],
        Returns::WordResult(_) => vec![(1, 8, 16, 0, false)],
        Returns::TaggedRaw(_, n, w) => vec![(1, 8, 16, n, w)],
        Returns::Optional(n, m) => vec![(0, 0, 8, n, m)],
        Returns::IndexedRef(n, w) => vec![(1, 8, 16, n, w)],
        Returns::Bound(n) => vec![(1, 8, 16, n, false)],
        Returns::BorrowPair {
            first: x,
            second: y,
            write,
            second_write,
            ..
        } => vec![(0, 0, 16, x, write), (1, 8, 16, y, second_write)],
        _ => vec![],
    };
    for (lane, field, size, n, mutable) in nullable_fields {
        for b in f.layout.blocks() {
            let Some(term) = f.layout.last_inst(b) else {
                continue;
            };
            let (O::Return, Some(v)) = (d.insts[term].opcode(), d.inst_args(term).get(lane)) else {
                continue;
            };
            let Some(i) = d.value_def(d.resolve_aliases(*v)).inst() else {
                continue;
            };
            if let D::StackLoad {
                opcode: O::StackLoad,
                stack_slot,
                offset,
            } = d.insts[i]
            {
                if i32::from(offset) == field && f.sized_stack_slots[stack_slot].size == size {
                    optional_slots
                        .entry((stack_slot, i64::from(field)))
                        .or_insert_with(|| {
                            pointer_count += 1;
                            (pointer_count, n, mutable)
                        });
                }
            }
        }
    }
    if !optional_slots.is_empty() {
        for b in f.layout.blocks() {
            for i in f.layout.block_insts(b) {
                let D::StackLoad {
                    opcode: O::StackLoad,
                    stack_slot,
                    offset,
                } = d.insts[i]
                else {
                    continue;
                };
                if optional_slots.contains_key(&(stack_slot, i64::from(i32::from(offset)))) {
                    pointer_count += 1;
                    optional_loads.insert(i, pointer_count);
                }
            }
        }
    }
    let mut nested_locals = BTreeMap::new();
    // A shared input may also be spilled before a match guard. Only
    // retain its layout for a private, single-definition cell.
    let hidden = usize::from(indirect || status);
    let shared_inputs: BTreeMap<_, _> = Scalar::clif_inputs(params, hidden)
        .filter(|(_, lane)| matches!(lane, Some(Scalar::Aggregate(_) | Scalar::Typed(_))))
        .map(|(k, _)| (inputs[k], k - hidden))
        .collect();
    let mut repeated_loads = BTreeMap::<_, Vec<_>>::new();
    if !shared_inputs.is_empty() {
        for b in f.layout.blocks() {
            for i in f.layout.block_insts(b) {
                let D::Load {
                    opcode: O::Load,
                    arg,
                    ..
                } = d.insts[i]
                else {
                    continue;
                };
                let Some(slot) = origin(arg) else { continue };
                let Some(&Some(source)) = definitions.get(&(slot, 0)) else {
                    continue;
                };
                let Some(&input) = shared_inputs.get(&d.resolve_aliases(source)) else {
                    continue;
                };
                if private_reload(f, d.first_result(i), true).is_some() {
                    repeated_loads.entry(slot).or_default().push(i);
                    reload_cells.insert(slot, (i, input, None));
                }
            }
        }
    }
    for (slot, (load, input, payload)) in reload_cells {
        if !object_cells.contains(&slot)
            && !nested_cells.contains_key(&slot)
            && !record_slots.contains_key(&slot)
            && !split_slots.contains(&slot)
            && !aggregate_slots.contains(&slot)
            && !borrow_cells.contains_key(&slot)
        {
            pointer_count += 1;
            let cell = match payload {
                Some(local) => Home::PayloadCell(pointer_count, input, local),
                None => Home::InputCell(pointer_count, input),
            };
            nested_locals.insert(slot, cell);
            pointer_count += 1;
            reference_loads.insert(load, pointer_count);
            if let Some(uses) = repeated_loads.get(&slot) {
                for &other in uses {
                    if other != load {
                        pointer_count += 1;
                        reference_loads.insert(other, pointer_count);
                    }
                }
            }
        }
    }
    let cfg = ControlFlowGraph::with_function(f);
    let dom = DominatorTree::with_function(f, &cfg);
    if !data.receiver_copies.is_empty() && !data.copy_queries.is_empty() {
        records.copy_loads = record::copy_loads(f, &dom, data);
    }
    let mut early_reads = std::collections::BTreeSet::new();
    for (slot, input) in borrow_cells {
        if !object_cells.contains(&slot)
            && !nested_cells.contains_key(&slot)
            && !record_slots.contains_key(&slot)
            && !split_slots.contains(&slot)
            && !aggregate_slots.contains(&slot)
        {
            pointer_count += 1;
            nested_locals.insert(slot, Home::BorrowCell(pointer_count, input));
            unexposed_reads(f, slot, &dom, &mut early_reads);
        }
    }
    for slot in object_cells {
        if nested_cells.contains_key(&slot) || record_slots.contains_key(&slot) {
            return Err("conflicting erased cell".into());
        }
        pointer_count += 1;
        nested_locals.insert(slot, Home::ObjectCell(pointer_count));
    }
    for (slot, bits) in nested_cells {
        pointer_count += 1;
        nested_locals.insert(slot, Home::Nested(pointer_count, bits, true));
    }
    // A named static is resolved by ankald. Its protected root must
    // survive calls and remain distinct from all other live statics.
    let mut static_slots = BTreeMap::new();
    for &id in data.named.keys() {
        pointer_count += 1;
        static_slots.insert(id, pointer_count);
    }
    for &id in data.fn_statics.keys() {
        pointer_count += 1;
        static_slots.insert(id, pointer_count);
    }
    let empty_token = (data.needs_empty_receiver()
        || !empty_args.is_empty()
        || imports
            .values()
            .any(|(_, args, _, _)| args.iter().any(|p| matches!(p, Some(Scalar::Zst(..))))))
    .then(|| {
        pointer_count += 1;
        pointer_count
    });
    // Immutable literal arms have distinct roots and lengths. A null
    // niche must carry neither a stale root nor a length from another arm.
    let mut static_joins = BTreeMap::new();
    if matches!(returns_abi, Returns::NullableView(false, 1)) {
        let mut candidates = BTreeMap::new();
        for (&src, targets) in &edges {
            let literal = matches!(
                d.value_def(src).inst().map(|i| d.insts[i]),
                Some(D::UnaryGlobalValue {
                    opcode: O::SymbolValue,
                    ..
                })
            );
            for &p in targets {
                let flags = candidates.entry(p).or_insert((false, true));
                flags.0 |= literal;
                flags.1 &= literal || sentinel(src, 0);
            }
        }
        for (v, flags) in candidates {
            if flags == (true, true) && !homes.contains_key(&v) && !slice_joins.contains_key(&v) {
                pointer_count += 1;
                static_joins.insert(v, pointer_count);
            }
        }
    }
    // A record join copies a pair, never the pointee. Only direct
    // immutable inputs with identical Rust types and storage qualify.
    // An unknown predecessor (including a back edge) disqualifies it.
    let mut record_joins = BTreeMap::new();
    for (&src, targets) in &edges {
        let candidate = Scalar::clif_inputs(params, 0).find_map(|(k, p)| {
            if direct.get(k) != Some(&src) {
                return None;
            }
            let lane @ (Scalar::Typed(_) | Scalar::Closure(_, Some(false))) = (*p)? else {
                return None;
            };
            Some((*data.input_descriptors.get(&k)?, lane))
        });
        for &dst in targets {
            record_joins
                .entry(dst)
                .and_modify(|old| {
                    if *old != candidate {
                        *old = None;
                    }
                })
                .or_insert(candidate);
        }
    }
    for (v, candidate) in record_joins {
        if let Some((desc, lane)) = candidate {
            if !homes.contains_key(&v) && !slice_joins.contains_key(&v) && matches(v, 64) {
                let layout =
                    record::Layout::argument(lane, data).ok_or("missing joined record layout")?;
                pointer_count += 1;
                homes.insert(v, Home::Input(pointer_count, layout.size, 0));
                records.typed_roots.insert(pointer_count);
                records.layouts.insert(pointer_count, layout);
                records.attach(pointer_count, desc, data);
            }
        }
    }
    let mut join_slots = BTreeMap::new();
    for &v in carriers.keys() {
        if !homes.contains_key(&v) && !slice_joins.contains_key(&v) && matches(v, 64) {
            pointer_count += 1;
            join_slots.insert(v, pointer_count);
        }
    }
    spills.retain(|&(ss, at, _), _| !optional_slots.contains_key(&(ss, at)));
    for slot in spills.values_mut() {
        pointer_count += 1;
        *slot = pointer_count;
    }
    if !spills.is_empty() {
        for b in f.layout.blocks() {
            for i in f.layout.block_insts(b) {
                if let D::StackLoad {
                    opcode: O::StackLoad,
                    stack_slot,
                    offset,
                } = d.insts[i]
                {
                    if spills.contains_key(&(stack_slot, i64::from(i32::from(offset)), 8)) {
                        pointer_count += 1;
                        snapshots.insert(i, pointer_count);
                    }
                }
            }
        }
    }
    let format_base = pointer_count + 1;
    pointer_count += 3 * max_formats;
    let literal_base = pointer_count + 1;
    pointer_count += max_literals;
    // DecompressorOxide::default builds three Huffman tables then
    // copies their array to the caller. Recover each destination from
    // the actual memcpy operands, independent of CLIF slot numbering.
    let mut forwarded = BTreeMap::new();
    if matches!(returns_abi, Returns::Aggregate(10504)) && params.is_empty() {
        let def = |v| source(v).map(|i| d.insts[i]);
        let constant = |v| match def(v) {
            Some(D::UnaryImm {
                opcode: O::Iconst,
                imm,
            }) => Some(imm.bits()),
            _ => None,
        };
        let mut copies = Vec::new();
        for b in f.layout.blocks() {
            for i in f.layout.block_insts(b) {
                let D::Call { func_ref, .. } = d.insts[i] else {
                    continue;
                };
                if !matches!(
                    d.ext_funcs[func_ref].name,
                    ExternalName::LibCall(LibCall::Memcpy)
                ) {
                    continue;
                }
                let &[dst, src, len] = d.inst_args(i) else {
                    continue;
                };
                let Some(ss) = origin(src) else { continue };
                if constant(len) == Some(9600)
                    && f.sized_stack_slots[ss].size == 9600
                    && matches!(def(dst),Some(D::BinaryImm64{opcode:O::IaddImm,arg,imm}) if imm.bits()==512 && d.resolve_aliases(arg)==inputs[0])
                {
                    forwarded.insert(ss, Home::Output(9600, 512));
                }
                if constant(len) == Some(3200) && f.sized_stack_slots[ss].size == 3200 {
                    let Some(D::Binary {
                        opcode: O::Iadd,
                        args: [base, idx],
                    }) = def(dst)
                    else {
                        continue;
                    };
                    if let (Some(array), Some(off @ (0 | 3200 | 6400))) =
                        (origin(base), constant(idx))
                    {
                        copies.push((ss, array, off as u32 / 3200));
                    }
                }
            }
        }
        for (ss, array, n) in copies {
            if forwarded.get(&array) == Some(&Home::Output(9600, 512)) {
                forwarded.insert(ss, Home::Output(3200, 512 + n * 3200));
            }
        }
        if !forwarded.is_empty()
            && (forwarded.len() != 4
                || !(0..3).all(|n| {
                    forwarded
                        .values()
                        .any(|h| *h == Home::Output(3200, 512 + n * 3200))
                }))
        {
            return Err("incomplete Huffman table destinations".into());
        }
    }
    // A scalar-sized slot may be an aggregate with interior addresses.
    // Reserve the whole logical extent before classifying any alias.
    for block in f.layout.blocks() {
        for i in f.layout.block_insts(block) {
            if let D::StackLoad {
                opcode: O::StackAddr,
                stack_slot,
                offset,
            } = d.insts[i]
            {
                if i32::from(offset) > 0 && split_slots.contains(&stack_slot) {
                    aggregate_slots.insert(stack_slot);
                }
            }
        }
    }
    let mut addressed = std::collections::BTreeSet::new();
    for b in f.layout.blocks() {
        for inst in f.layout.block_insts(b) {
            if let D::Load {
                opcode: O::Load,
                arg,
                offset,
                ..
            } = d.insts[inst]
            {
                let Some(D::StackLoad {
                    opcode: O::StackAddr,
                    stack_slot,
                    offset: base,
                }) = source(arg).map(|i| d.insts[i])
                else {
                    continue;
                };
                if i32::from(base) == 0
                    && i32::from(offset) == 0
                    && f.sized_stack_slots[stack_slot].size == 8
                    && matches(d.first_result(inst), 64)
                    && definitions.contains_key(&(stack_slot, 1))
                    && definitions.contains_key(&(stack_slot, 4))
                {
                    aggregate_slots.insert(stack_slot);
                }
            }
        }
    }
    for block in f.layout.blocks() {
        for i in f.layout.block_insts(block) {
            if let D::StackLoad {
                opcode: O::StackAddr,
                stack_slot,
                offset,
            } = d.insts[i]
            {
                if forwarded.contains_key(&stack_slot) {
                    continue;
                }
                addressed.insert(stack_slot);
                // Even when MIR inlines ptr::{read,write}_volatile or
                // spills the address before a call, the access must hit
                // actual storage. Never forward such loads from SSA.
                let slot = &f.sized_stack_slots[stack_slot];
                let scalar_size = matches!(slot.size, 1 | 2 | 4 | 8 | 16);
                if scalar_size
                    && !aggregate_slots.contains(&stack_slot)
                    && !split_slots.contains(&stack_slot)
                {
                    borrowed.insert(stack_slot);
                }
                // A ten-byte escape array needs storage even though it fits in
                // a single aligned allocation. Keep its logical extent exact.
                if (1..=4080).contains(&slot.size)
                    && (!scalar_size || aggregate_slots.contains(&stack_slot))
                    && (0..=slot.size as i32).contains(&i32::from(offset))
                {
                    let index = pointer_count.max(1) + 1 + buffers.len() as u32;
                    buffers.entry(stack_slot).or_insert_with(|| {
                        if dyn_cells.contains(&stack_slot) {
                            storage.push(32);
                            return Home::ObjectCell(index);
                        }
                        if format_cells.contains(&stack_slot) {
                            storage.push(48);
                            return Home::FormatRef(index, true);
                        }
                        if vectors.contains(&stack_slot) {
                            storage.push(2 * slot.size as usize);
                            return Home::Vector(index, slot.size, 0);
                        }
                        if let Some(&kind) = iter_slots.get(&stack_slot) {
                            storage.push(record::IteratorRecord::SIZE);
                            records.iterators.insert(
                                index,
                                record::IteratorRecord {
                                    kind,
                                    root: None,
                                    initialized: 0,
                                },
                            );
                        } else if let Some(layout) = record_slots.get(&stack_slot) {
                            storage.push(layout.physical() as usize);
                            records.layouts.insert(index, layout.clone());
                        } else {
                            storage.push((slot.size as usize).next_multiple_of(16));
                        }
                        Home::Buffer(index, slot.size, 0)
                    });
                }
            }
        }
    }
    // These descriptors have no stack_addr but still need tagged storage.
    for (slot, layout) in record_slots {
        if buffers.contains_key(&slot)
            || !(stack_joins.contains_key(&slot) || layout.is_optional_iter())
        {
            continue;
        }
        let index = pointer_count.max(1) + 1 + buffers.len() as u32;
        addressed.insert(slot);
        buffers.insert(slot, Home::Buffer(index, layout.size, 0));
        storage.push(layout.physical() as usize);
        records.layouts.insert(index, layout);
    }
    let private_result = Home::Buffer(pointer_count.max(1) + 1 + buffers.len() as u32, 32, 0);
    buffers.extend(forwarded);
    if status {
        storage.push(32);
    }
    let whole_copy = |op, root, lane| {
        matches!(d.insts[op], D::Call { func_ref, .. }
            if matches!(d.ext_funcs[func_ref].name, ExternalName::LibCall(LibCall::Memcpy))
                && matches!(d.inst_args(op), [dst, src, len] if d.resolve_aliases(*src) == root
                    && origin(*dst).is_some_and(|ss| record::Layout::argument(lane, data)
                        .is_some_and(|l| f.sized_stack_slots[ss].size == l.size && sentinel(*len, l.size)))))
    };
    // An owned enum may return a shared byte view through a block
    // argument. Read the active pair in place, even if a separate arm
    // moves the whole input to private storage for a helper call.
    if let ([Some(lane @ Scalar::OwnedRecord(_))], [root], Returns::Slice(1, false, _)) =
        (params, inputs, returns_abi)
    {
        let read_only = |op| {
            !d.inst_values(op).any(|v| d.resolve_aliases(v) == *root)
                || matches!(d.insts[op], D::Load { opcode: O::Load, .. })
                || whole_copy(op, *root, *lane)
        };
        if !data.projected_bytes.is_empty()
            && f.layout.blocks().flat_map(|b| f.layout.block_insts(b)).all(read_only)
        {
            for b in f.layout.blocks() {
                let Some(jump) = f.layout.last_inst(b) else { continue };
                let D::Jump { destination, .. } = d.insts[jump] else { continue };
                let end = destination.block(&d.value_lists);
                let Some(ret) = f.layout.last_inst(end) else { continue };
                if d.insts[ret].opcode() != O::Return
                    || d.inst_args(ret) != d.block_params(end)
                    || f.layout.block_insts(end).any(|op| op != ret && d.insts[op].opcode() != O::Nop)
                {
                    continue;
                }
                let Some(count) = f.layout.prev_inst(jump) else { continue };
                let Some(load) = f.layout.prev_inst(count) else { continue };
                let D::Load { arg, offset, .. } = d.insts[load] else { continue };
                let at = i32::from(offset);
                if d.resolve_aliases(arg) != *root
                    || !data.projected_bytes.contains_key(&(at as u32))
                    || paired_length(load, at) != Some(count)
                {
                    continue;
                }
                let mut args = destination.args(&d.value_lists)
                    .map(|a| a.as_value().map(|v| d.resolve_aliases(v)));
                if args.next() == Some(Some(d.first_result(load)))
                    && args.next() == Some(Some(d.first_result(count)))
                    && args.next().is_none()
                {
                    records.projected_loads.insert(load);
                }
            }
        }
    }
    // A shared slice projected directly into Option must keep the
    // original pair and count. Only inspect an indirect enum in place
    // when every use is a load. A full copy may read inactive cells.
    if let ([arg], Returns::NullableView(false, 1)) = (inputs, returns_abi) {
        if !data.projected_bytes.is_empty()
            && f.layout.blocks().flat_map(|b| f.layout.block_insts(b)).all(|op| {
                !d.inst_values(op).any(|v| d.resolve_aliases(v) == *arg)
                    || matches!(d.insts[op], D::Load { opcode: O::Load, .. })
            })
        {
            let slots = return_slots(f, |ss| !addressed.contains(&ss) && !buffers.contains_key(&ss));
            let field = |v| {
                let i = d.value_def(d.resolve_aliases(v)).inst()?;
                match d.insts[i] {
                    D::Load { opcode: O::Load, arg: base, offset, .. }
                        if d.resolve_aliases(base) == *arg =>
                        Some((i, u32::try_from(i32::from(offset)).ok()?)),
                    _ => None,
                }
            };
            for i in f.layout.blocks().flat_map(|b| f.layout.block_insts(b)) {
                let Some((ss, [p, n])) = stored_pair(f, i) else { continue };
                if let (Some((load, at)), Some((count, len))) = (field(p), field(n)) {
                    if slots.contains(&ss)
                        && data.projected_bytes.contains_key(&at)
                        && len == at + 8
                        && f.layout.next_inst(load) == Some(count)
                        && f.layout.next_inst(count) == Some(i)
                    {
                        records.projected_loads.insert(load);
                    }
                }
            }
        }
    }
    // A shared enum may supply multiple views, including a second pair
    // used again after another call. Only promote a load when every use
    // passes its own adjacent count to a matching shared query.
    if let ([Some(Scalar::Closure(_, Some(false)))], [root]) = (params, inputs) {
        if !data.query_bytes.is_empty() {
            let mut rejected = std::collections::BTreeSet::new();
            for op in f.layout.blocks().flat_map(|b| f.layout.block_insts(b)) {
                for v in d.inst_values(op) {
                    let value = d.resolve_aliases(v);
                    let Some(load) = d.value_def(value).inst() else { continue };
                    let D::Load { arg, offset, .. } = d.insts[load] else { continue };
                    if d.resolve_aliases(arg) != *root { continue; }
                    let at = i32::from(offset);
                    let query = (|| {
                        let D::Call { func_ref, .. } = d.insts[op] else { return None };
                        let ExternalName::User(key) = d.ext_funcs[func_ref].name else { return None };
                        let id = f.params.user_named_funcs()[key].index;
                        let paths = data.query_bytes.get(&id)?.get(&u32::try_from(at).ok()?)?;
                        let [ptr, len] = d.inst_args(op) else { return None };
                        let count = paired_length(load, at)?;
                        (d.resolve_aliases(*ptr) == value
                            && d.resolve_aliases(*len) == d.first_result(count))
                            .then_some((id, paths))
                    })();
                    if let Some((id, paths)) = query {
                        if let Some(prev) = records.query_loads.insert(load, id) {
                            if data.query_bytes[&prev].get(&(at as u32)) != Some(paths) {
                                rejected.insert(load);
                            }
                        }
                    } else {
                        rejected.insert(load);
                    }
                }
            }
            records.query_loads.retain(|i, _| !rejected.contains(i));
        }
    }
    // An indirect by-value input might alias a still-live caller variable
    // or immutable data. Never upgrade the imported pair to writable.
    // A single full memcpy to a fresh local already makes the private copy.
    let copied_by_callee = if let ([Some(lane @ Scalar::OwnedRecord(_))], [arg]) = (params, inputs) {
        let mut uses = f
            .layout
            .blocks()
            .flat_map(|b| f.layout.block_insts(b))
            .filter(|&op| {
                d.inst_args(op)
                    .iter()
                    .any(|&v| d.resolve_aliases(v) == *arg)
            });
        uses.next().is_some_and(|op| whole_copy(op, *arg, *lane))
            && uses.next().is_none()
    } else {
        false
    };
    let private_copy = copied_by_callee || !records.projected_loads.is_empty();
    let mut owned_slot = pointer_count.max(1) + 1 + storage.len() as u32;
    for param in params {
        if let Some(Scalar::Owned(n)) = param {
            storage.push((*n as usize).next_multiple_of(16));
        } else if let Some(lane @ (Scalar::Closure(_, None) | Scalar::OwnedRecord(_))) = param {
            if private_copy {
                continue;
            }
            storage.push(
                record::Layout::argument(*lane, data)
                    .ok_or("missing owned record layout")?
                    .physical() as usize,
            );
        }
    }
    let mut record_copies = Vec::new();
    let mut copies = Vec::new();
    let projection_slot = (((!data.direct_records.is_empty()
        && params
            .iter()
            .filter_map(|p| p.and_then(|k| record::Layout::argument(k, data)))
            .any(|l| l.fields.iter().any(|&(_, k)| matches!(k, Scalar::Iter(_)))))
        || params.iter().any(|p| {
            matches!(
                p,
                Some(
                    Scalar::IterGroup(_, true)
                        | Scalar::FlaggedIter
                        | Scalar::WideIter
                        | Scalar::IterPair(_, _, true)
                        | Scalar::CountedIter(
                            _,
                            _,
                            IterKind::Plain(_) | IterKind::Mutable(_),
                            true
                        )
                )
            )
        }))
        && imports
            .values()
            .any(|(_, p, _, _)| matches!(p.first(), Some(Some(Scalar::Iterator(_))))))
    .then(|| {
        storage.push(record::IteratorRecord::SIZE);
        pointer_count.max(1) + storage.len() as u32
    });
    let subrecords = record::Projections::plan(
        data,
        params,
        &records,
        &concrete_args,
        imports,
        &mut storage,
        pointer_count.max(1),
    );
    // Only one receiver is live at a time. Reuse the edge write slot.
    let cell_size = data
        .table_cells
        .values()
        .filter(|_| !data.pointer_table_copies.is_empty())
        .filter_map(|&(_, _, id, _)| record::Layout::argument(Scalar::Typed(id), data))
        .map(|layout| layout.physical() as usize)
        .max()
        .unwrap_or(0);
    let cell_size = cell_size.max(
        data.kv_tables
            .keys()
            .flat_map(|id| (0..2).filter_map(|k| data.pair_record_results.get(&(*id, k))))
            .filter_map(|&(kind, _)| record::Layout::argument(kind, data))
            .map(|l| l.physical() as usize)
            .max()
            .unwrap_or(0),
    );
    let mut boxed_slices: BTreeMap<u32, (record::Layout, Home, u32)> = BTreeMap::new();
    let mut shared_origins = BTreeMap::<u32, (u32, u32, u32)>::new();
    let mut writable_cells = BTreeMap::new();
    let mut dying_slots = BTreeMap::new();
    for (&key, &(_, _, kind)) in &data.dying_cells {
        let child = record::Layout::argument(kind, data).ok_or("invalid node element")?;
        storage.push(child.physical() as usize);
        let slot = pointer_count.max(1) + storage.len() as u32;
        if child.physical() > child.size.next_multiple_of(16) {
            records.layouts.insert(slot, child.clone());
        }
        dying_slots.insert(key, (slot, child));
    }
    let mut kv_cells = BTreeMap::new();
    let write_slot = (!data.node_init_calls.is_empty()
        || cell_size != 0
        || (!data.owned_arrays.is_empty() && !data.pointer_writes.is_empty()))
    .then(|| {
        storage.push(cell_size.max(32));
        pointer_count.max(1) + storage.len() as u32
    });
    // Reborrow the two tagged references as a single caller-owned Pre.
    let pre_slot = imports
        .values()
        .any(|(_, args, out, _)| {
            matches!(out, Returns::Optional(48, true))
                && matches!(args.as_slice(), [Some(Scalar::MutAggregate(48))])
        })
        .then(|| {
            storage.push(48);
            pointer_count.max(1) + storage.len() as u32
        });
    let panic_slot = (!data.panic_handlers.is_empty()).then(|| {
        storage.push(48);
        pointer_count.max(1) + storage.len() as u32
    });
    let fence_slot = fence.then(|| {
        storage.push(16);
        pointer_count.max(1) + storage.len() as u32
    });
    let mut table_slots = BTreeMap::new();
    for (&id, table) in &data.tables {
        storage.push(32 + 16 * table.methods.len());
        table_slots.insert(id, pointer_count.max(1) + storage.len() as u32);
    }
    for table in &mut local_parts {
        table.allocate(pointer_count.max(1), &mut storage);
    }
    // The staged parent is frame-local. Its tagged field points to
    // the sealed static group, which survives return from the constructor.
    let mut empty_tables = BTreeMap::new();
    for &id in &data.empty_controls {
        storage.push(48);
        empty_tables.insert(id, pointer_count.max(1) + storage.len() as u32);
    }
    let buffer_count = storage.len();
    storage.extend_from_slice(&packet_sizes);
    let packet_base = pointer_count.max(1) + buffer_count as u32 + 1;
    let mut template_tags = BTreeMap::new();
    // TC144 uses the same fixed call-site evidence for a local CALL
    // as for a method with a known signature. Include the return tag.
    let self_signature = std::cell::OnceCell::new();
    // A local fmt::Write vtable has a concrete Formatter receiver.
    // Its third entry takes the same template lanes as a borrowed method.
    let mut local_writes = BTreeMap::new();
    for (&id, table) in &data.tables {
        if let Some((_, lanes, ret @ Returns::Scalars(result))) = table.methods.get(2) {
            if table.receiver == Scalar::Formatter
                && table.writable
                && matches!(result.as_slice(), [Scalar::Int(8, _)])
                && matches!(
                    lanes.as_slice(),
                    [
                        Some(Scalar::Formatter),
                        Some(Scalar::Template(false)),
                        Some(Scalar::Tail)
                    ]
                )
            {
                let mut plan = CallPlan::new(lanes, false, false, ret)?;
                plan.tags.insert(0, ret.tag());
                local_writes.insert(id, plan);
            }
        }
    }
    let mut method_plans = BTreeMap::new();
    for (&off, (params, ret)) in &data.borrowed_methods {
        if let Ok(mut plan) = CallPlan::new(params, false, indirect_result(ret), ret) {
            if plan.packet_bytes != 0 {
                continue;
            }
            plan.tags.insert(0, ret.tag());
            method_plans.insert(off, plan);
        }
    }
    let mut key_value = None;
    let mut fixed_sites: Vec<(u64, &[u64])> = Vec::new();
    let mut take_site = None;
    let mut formatter_site = None;
    let mut writers = vec![];
    let mut argument_vectors = std::collections::BTreeSet::new();
    let tc_calls = !data.tables.is_empty()
        || !data.fn_statics.is_empty()
        || !data.drop_consumers.is_empty()
        || data.formatter_call
        || f.layout.blocks().any(|b| {
            f.layout
                .block_insts(b)
                .any(|i| matches!(d.insts[i], D::CallIndirect { .. }))
        })
        || !field_slots.is_empty()
        || incoming_bytes != 0
        || !packet_sizes.is_empty()
        || std::env::var("ANKA_TC144").as_deref() == Ok("1");
    let mut next = Slots {
        free: Vec::new(),
        count: 0,
        pointers: pointer_count.max(1) + buffer_count as u32 + packet_sizes.len() as u32,
    };
    let mut variant_numbers = BTreeMap::new();
    let mut optional_flags = BTreeMap::new();
    let absent_slot = imports
        .values()
        .any(|(_, params, _, _)| {
            params
                .iter()
                .any(|p| matches!(p, Some(Scalar::Optional(..))))
        })
        .then(|| reserve(&mut next));
    let mut view_bounds = BTreeMap::new();
    for &slot in optional_slots.keys() {
        if matches!(returns_abi, Returns::NullableView(..)) || shared_view_slots.contains(&slot.0) {
            let Home::Scalar(length) = reserve(&mut next) else {
                unreachable!()
            };
            view_bounds.insert(slot, length);
        }
        let Home::Scalar(flag) = reserve(&mut next) else {
            unreachable!()
        };
        if matches!(returns_abi, Returns::WordResult(_)) && slot.1 == 8 {
            let Home::Scalar(number) = reserve(&mut next) else {
                unreachable!()
            };
            variant_numbers.insert(slot, number);
        }
        optional_flags.insert(slot, flag);
    }
    for slot in &nonnull_cells {
        borrowed.remove(slot);
    }
    for ss in &shared_view_slots {
        borrowed.remove(ss);
    }
    let mut cells = BTreeMap::new();
    for slot in borrowed {
        // A field borrow and a whole-object argument must observe the same
        // writes. The addressable buffer owns the storage. Each scalar call
        // still validates its own offset, width and access mode.
        if let Some(home) = buffers.get(&slot) {
            if matches!(home, Home::Buffer(..)) && !nested_locals.contains_key(&slot) {
                continue;
            }
            return Err("mixed scalar and aggregate borrow".into());
        }
        if let Some(&nested) = nested_locals.get(&slot) {
            cells.insert(slot, nested);
            continue;
        }
        let Home::Scalar(index) = reserve(&mut next) else {
            unreachable!()
        };
        cells.insert(slot, Home::Cell(index, f.sized_stack_slots[slot].size * 8));
    }
    let mut a = Asm64::new();
    a.pframe(0);
    // Re-enter before the input spills, inside the existing frame.
    let restart = a.here();
    if let Some(width) = data.boxed_width {
        guard_allocation(&mut a, 2, 4, width);
    }
    // Drop glue for [T] takes a tagged base and an element count. Check
    // the entire physical span before running even the first destructor.
    let drop_slice = if let Some(layout) = data
        .drop_element
        .and_then(|s| record::Layout::argument(s, data))
    {
        check_span(&mut a, 0, layout.physical());
        Some((layout, save(&mut a, &mut next, 2)))
    } else {
        None
    };
    let entry_params = params;
    let inputs = if status {
        homes.insert(inputs[0], private_result);
        &inputs[1..]
    } else if indirect {
        a.movi(
            12,
            records
                .layouts
                .get(&1)
                .map_or_else(|| result_size(returns_abi), |l| l.physical()) as i32,
        );
        a.padd(8, 0, 12);
        a.movi(8, 0);
        a.plocal(10, 1);
        a.pstore(0, 10, 0);
        if let Some(variant) = &records.output_variant {
            records.layouts[&1].clear_inactive(&mut a, variant);
        }
        homes.insert(inputs[0], Home::Output(result_size(returns_abi), 0));
        &inputs[1..]
    } else {
        inputs
    };
    let cursor_base = if let Some(width) = cursor_width {
        let (Home::Slice(view), _) = save_slice(&mut a, &mut next, 0, byte_pointer, width, false)
        else {
            unreachable!()
        };
        Some(view)
    } else {
        None
    };
    // Only this exclusive receiver can lend its stop flag and the
    // zero-sized predicate immediately after it to the fold closure.
    let mut flagged_roots = std::collections::BTreeSet::new();
    let mut incoming_options = std::collections::BTreeSet::new();
    let ranges = byte_ranges(params, returns_abi);
    let mut nonnull_permissions = BTreeMap::new();
    let mut ordinal = u32::from(indirect && !status);
    for (k, param) in Scalar::clif_inputs(params, 0) {
        // Consume the two CLIF words together. TC144 snapshots are
        // indexed by typed arguments, independently of register padding.
        if matches!(param, Some(Scalar::Template(_))) {
            if !matches(inputs[k], 64) || !matches(inputs[k + 1], 64) {
                return Err("invalid fmt input".into());
            }
            if regs[k] != 0 {
                a.parg(0, ordinal);
                a.parg(2, ordinal + 1);
                a.parg(4, ordinal + 2);
            }
            let optional = matches!(param, Some(Scalar::Template(true)));
            if optional {
                check_optional_template(&mut a)?;
            } else {
                check_template(&mut a)?;
            }
            byte_pointer += 1;
            a.plocal(10, byte_pointer);
            a.pstore(0, 10, 0);
            let tail = save_tail(&mut a, &mut next, byte_pointer + 1);
            let Home::Tail(_, tag) = tail else {
                unreachable!()
            };
            homes.insert(
                inputs[k],
                if optional {
                    Home::MaybeTemplate(byte_pointer, tag)
                } else {
                    Home::Template(byte_pointer)
                },
            );
            byte_pointer += 1;
            homes.insert(inputs[k + 1], tail);
            ordinal += 3;
            continue;
        }
        if matches!(param, Some(Scalar::Tail)) {
            continue;
        }
        let mut r = regs[k];
        let wide = matches!(param, Some(Scalar::Int(128, _) | Scalar::Float(128)));
        // When a wide operand straddles R7, recover both words from
        // the immutable snapshot. Earlier register inputs are saved.
        let extra = matches!(param, Some(Scalar::Optional(..) | Scalar::VariantWord(_)));
        if matches!(param, Some(Scalar::NonNull)) && r >= 4 {
            // PARG indexes logical arguments, not register lanes. Recover
            // the whole descriptor from the immutable argument snapshot.
            a.parg(0, ordinal);
            a.parg(2, ordinal + 1);
            a.parg(4, ordinal + 2);
            a.parg(6, ordinal + 3);
            a.mov(3, 4);
            a.mov(4, 6);
            r = 0;
        } else if r >= 8 || (wide && r == 7) || ((stride(param).is_some() || extra) && r >= 6) {
            a.parg(0, ordinal);
            if wide || stride(param).is_some() || extra {
                a.parg(2, ordinal + 1);
            }
            if wide {
                a.mov(1, 2);
            }
            r = 0;
        }
        ordinal += if matches!(param, Some(Scalar::NullableSharedView)) {
            3
        } else if wide || extra || stride(param).is_some() {
            2
        } else {
            1
        };
        if let Some(lane) = param.as_ref().filter(|_| stride(param).is_none()) {
            if !lane.matches(d.value_type(inputs[k])) {
                return Err("scalar argument layout".into());
            }
            let h = if let Scalar::Cursor(width) = *lane {
                let mut v = cursor_base.ok_or("missing cursor base")?;
                load(&mut a, Home::Scalar(v.length), 12)?;
                a.cmp(r, 12);
                guard_view(&mut a, Cond::Ule);
                cursor_alignment(&mut a, r, width);
                let Home::Scalar(slot) = save(&mut a, &mut next, r) else {
                    unreachable!()
                };
                v.offset = Some(slot);
                Home::Cursor(v)
            } else if matches!(lane, Scalar::DynData(_) | Scalar::VTable) {
                byte_pointer += 1;
                a.plocal(10, byte_pointer);
                a.pstore(r, 10, 0);
                if let Scalar::DynData(write) = *lane {
                    Home::DynData(byte_pointer, write)
                } else {
                    Home::VTable(byte_pointer)
                }
            } else if matches!(
                lane,
                Scalar::SharedFormatter(..) | Scalar::StrSlot | Scalar::Formatter
            ) {
                byte_pointer += 1;
                a.plocal(10, byte_pointer);
                a.pstore(r, 10, 0);
                match *lane {
                    Scalar::SharedFormatter(at, size) => {
                        Home::SharedFormatter(byte_pointer, at, size)
                    }
                    Scalar::StrSlot => Home::StrSlot(byte_pointer),
                    _ => Home::Formatter(byte_pointer),
                }
            } else if *lane == Scalar::FormatRef {
                byte_pointer += 1;
                save_ref(&mut a, byte_pointer, r, 40 * 8, false);
                Home::FormatRef(byte_pointer, false)
            } else if let Scalar::Vector(n) = *lane {
                byte_pointer += 1;
                save_ref(&mut a, byte_pointer, r, n * 16, false);
                Home::IncomingVector(byte_pointer, n)
            } else if let Some(layout) = record::Layout::argument(*lane, data) {
                byte_pointer += 1;
                let size = layout.size;
                save_ref(
                    &mut a,
                    byte_pointer,
                    r,
                    layout.physical() * 8,
                    matches!(
                        lane,
                        Scalar::Builder(..)
                            | Scalar::Closure(_, Some(true))
                            | Scalar::SliceReceiver(_)
                            | Scalar::IterGroup(_, true)
                            | Scalar::FlaggedIter
                            | Scalar::WideIter
                            | Scalar::IterPair(_, _, true)
                            | Scalar::CountedIter(_, _, _, true)
                    ),
                );
                if matches!(lane, Scalar::FlaggedIter) {
                    flagged_roots.insert(byte_pointer);
                }
                if matches!(lane, Scalar::Typed(_) | Scalar::Closure(_, Some(false))) {
                    records.typed_roots.insert(byte_pointer);
                }
                if k == 0 {
                    if let Some(shared) = data
                        .shared_descriptor
                        .and_then(|s| record::Layout::argument(s, data))
                    {
                        records.shared_descriptor = Some((byte_pointer, shared));
                    }
                }
                records.layouts.insert(byte_pointer, layout.clone());
                if let Some(&arm) = data.input_words.get(&k) {
                    records.arms.insert(byte_pointer, arm);
                }
                if !private_copy
                    && matches!(lane, Scalar::Closure(_, None) | Scalar::OwnedRecord(_))
                {
                    let dst = Home::Buffer(owned_slot, size, 0);
                    records.layouts.insert(owned_slot, layout.clone());
                    if let Some(&arm) = data.input_words.get(&k) {
                        records.arms.insert(owned_slot, arm);
                    }
                    record_copies.push((dst, Home::Input(byte_pointer, size, 0), layout, k));
                    owned_slot += 1;
                    dst
                // Only an exclusive receiver may update the caller's record.
                } else if matches!(
                    lane,
                    Scalar::Builder(..)
                        | Scalar::Closure(_, Some(true))
                        | Scalar::SliceReceiver(_)
                        | Scalar::IterGroup(_, true)
                        | Scalar::FlaggedIter
                        | Scalar::WideIter
                        | Scalar::IterPair(_, _, true)
                        | Scalar::CountedIter(_, _, _, true)
                ) {
                    Home::Mutable(byte_pointer, size, 0)
                } else {
                    Home::Input(byte_pointer, size, 0)
                }
            } else if let Scalar::Iterator(kind) = *lane {
                byte_pointer += 1;
                iterator_root += 1;
                records.iterators.insert(
                    byte_pointer,
                    record::IteratorRecord {
                        kind,
                        root: Some(iterator_root),
                        initialized: 3,
                    },
                );
                save_ref(
                    &mut a,
                    byte_pointer,
                    r,
                    record::IteratorRecord::SIZE as u32 * 8,
                    true,
                );
                Home::Mutable(byte_pointer, 16, 0)
            } else if let Scalar::MutAggregate(size) = *lane {
                byte_pointer += 1;
                save_ref(&mut a, byte_pointer, r, size * 8, true);
                Home::Mutable(byte_pointer, size, 0)
            } else if let Scalar::Owned(size) = *lane {
                byte_pointer += 1;
                save_ref(&mut a, byte_pointer, r, size * 8, false);
                let local = Home::Buffer(owned_slot, size, 0);
                copies.push((local, Home::Input(byte_pointer, size, 0), size));
                owned_slot += 1;
                local
            } else if let Scalar::Aggregate(size) = *lane {
                byte_pointer += 1;
                save_ref(&mut a, byte_pointer, r, size * 8, false);
                Home::Input(byte_pointer, size, 0)
            } else if let Scalar::Nested(bits) = *lane {
                byte_pointer += 1;
                save_ref(&mut a, byte_pointer, r, 128, false);
                Home::Nested(byte_pointer, bits, false)
            } else if let Scalar::Ref { bits, mutable } = *lane {
                byte_pointer += 1;
                save_ref(&mut a, byte_pointer, r, bits, mutable)
            } else if let Scalar::VariantWord(active) = *lane {
                byte_pointer += 1;
                load(&mut a, homes[&inputs[k - 1]], 12)?;
                variant_flag(&mut a, active);
                save_variant(&mut a, &mut next, byte_pointer, r)
            } else if let Scalar::TaggedRaw(active, n, write) = *lane {
                byte_pointer += 1;
                let tag = homes[&inputs[k - 1]];
                receive_tagged(&mut a, &mut next, byte_pointer, r, tag, active, n, write)?
            } else if let Scalar::Optional(bytes, mutable) = *lane {
                byte_pointer += 1;
                a.cmpi(r + 2, 1);
                guard_view(&mut a, Cond::Ule);
                // None has only a placeholder pair. Check the whole
                // referent before admitting a present argument.
                a.cmpi(r + 2, 0);
                a.bcc(Cond::Eq, 3);
                a.movi(12, bytes as i32);
                a.padd(8, r, 12);
                let Home::Scalar(present) = reserve(&mut next) else {
                    unreachable!()
                };
                incoming_options.insert(byte_pointer);
                spill_optional_at(&mut a, byte_pointer, bytes, present, mutable, r)
            } else if let Scalar::Zst(align, write) = *lane {
                byte_pointer += 1;
                a.plocal(10, byte_pointer);
                a.pstore(r, 10, 0);
                Home::Zst(byte_pointer, align, write)
            } else if matches!(lane, Scalar::Part) {
                byte_pointer += 1;
                a.plocal(10, byte_pointer);
                a.pstore(r, 10, 0);
                Home::Part(byte_pointer)
            } else if matches!(lane, Scalar::Opaque) {
                byte_pointer += 1;
                a.plocal(10, byte_pointer);
                a.pstore(r, 10, 0);
                if k == 0 {
                    if let Some(layout) = &shared {
                        records.layouts.insert(byte_pointer, layout.clone());
                        if let Some(&arm) = data.input_words.get(&k) {
                            records.arms.insert(byte_pointer, arm);
                        }
                        provenance.bind(byte_pointer, Home::Input(byte_pointer, layout.size, 0));
                        if let Some(view) = data
                            .shared_descriptor
                            .and_then(|s| record::Layout::argument(s, data))
                        {
                            records.shared_descriptor = Some((byte_pointer, view));
                        }
                    }
                }
                Home::Opaque(byte_pointer, false)
            } else if matches!(lane, Scalar::NonNull) {
                byte_pointer += 1;
                ordinal += 3;
                let h = receive_raw(&mut a, &mut next, byte_pointer, false, r);
                nonnull_permissions.insert(byte_pointer, save(&mut a, &mut next, r + 4));
                if let Returns::NonNullStep(kind) = returns_abi {
                    let Home::Raw(v) = h else { unreachable!() };
                    match kind {
                        IterKind::Pointers => Home::PtrCursor(v),
                        IterKind::Parts => Home::PartCursor(v),
                        IterKind::Descriptors => Home::Cursor(v),
                        _ => Home::Slice(v),
                    }
                } else if matches!(returns_abi, Returns::DescriptorStep) {
                    let Home::Raw(v) = h else { unreachable!() };
                    Home::Cursor(v)
                } else {
                    h
                }
            } else if let Scalar::Thin(n, write) = *lane {
                byte_pointer += 1;
                if raw_carriers(returns_abi) {
                    receive_raw(&mut a, &mut next, byte_pointer, write, r)
                } else {
                    a.plocal(10, byte_pointer);
                    a.pstore(r, 10, 0);
                    if ranges {
                        if write && matches!(returns_abi, Returns::CCopy) {
                            copy_destinations.insert(byte_pointer);
                        }
                        // Validate both complete spans before the first read,
                        // including zero-length cursors. Only a destination is writable.
                        // TC144 places n after a pair and either a word or another pair.
                        let count_reg = regs[2];
                        a.cmpi(count_reg, 0);
                        guard_view(&mut a, Cond::Ge);
                        a.padd(8, r, count_reg);
                        a.movi(8, 0);
                        let Home::Scalar(length) = save(&mut a, &mut next, count_reg) else {
                            unreachable!()
                        };
                        Home::Slice(View {
                            root: byte_pointer,
                            length,
                            mutable: write,
                            offset: None,
                        })
                    } else {
                        Home::Thin(byte_pointer, n, write)
                    }
                }
            } else if *lane == Scalar::BytePointer {
                byte_pointer += 1;
                a.plocal(10, byte_pointer);
                a.pstore(r, 10, 0);
                Home::BytePointer(byte_pointer)
            } else if matches!(lane, Scalar::Int(128, _) | Scalar::Float(128)) {
                save_wide(&mut a, &mut next, r)
            } else {
                if let Scalar::Packed(bits) = *lane {
                    extend(&mut a, r, bits, false);
                }
                save(&mut a, &mut next, r)
            };
            if let Home::Opaque(slot, false) | Home::Thin(slot, 0, false) = h {
                if provenance.view(slot).is_none() {
                    if let Some(layout) = data
                        .borrowed_inputs
                        .get(&k)
                        .and_then(|&s| record::Layout::argument(s, data))
                    {
                        provenance.bind(slot, Home::Input(slot, layout.size, 0));
                        records.layouts.insert(slot, layout);
                    }
                }
            }
            if let Home::Opaque(slot, false) = h {
                provenance.guarded_record(
                    &mut records,
                    data,
                    slot,
                    data.guarded_record_inputs.get(&k),
                )?;
            }
            if let Home::Input(id, _, 0)
            | Home::Mutable(id, _, 0)
            | Home::Opaque(id, false)
            | Home::Thin(id, 0, false) = h
            {
                variant_inputs.insert(id, k);
            }
            if let Some(&desc) = data.input_descriptors.get(&k) {
                if let Home::Input(id, ..)
                | Home::Mutable(id, ..)
                | Home::Buffer(id, ..)
                | Home::Opaque(id, false)
                | Home::Thin(id, 0, false) = h
                {
                    records.attach(id, desc, data);
                }
            }
            if data.exclusive_inputs.contains(&k) {
                if let Home::Opaque(slot, false) | Home::Thin(slot, 0, false) = h {
                    if let Some(Home::Input(id, n, 0)) = provenance.view(slot) {
                        provenance.bind(slot, Home::Mutable(id, n, 0));
                    }
                }
            }
            homes.insert(inputs[k], h);
        } else {
            if !matches(inputs[k], 64) || !matches(inputs[k + 1], 64) {
                return Err("slice layout".into());
            }
            slice_slot += 1;
            let (ptr, len) = if matches!(
                param,
                Some(Scalar::NullableMutView | Scalar::NullableSharedView)
            ) {
                receive_nullable_view(&mut a, r)?;
                save_nullable_view(
                    &mut a,
                    &mut next,
                    slice_slot,
                    matches!(param, Some(Scalar::NullableMutView)),
                )
            } else if matches!(param, Some(Scalar::PtrSlots)) {
                let count = save(&mut a, &mut next, r + 2);
                let kind = if data.part_constructor {
                    IterKind::Parts
                } else {
                    IterKind::Pointers
                };
                let (start, _) = save_iter(&mut a, &mut next, r, slice_slot, kind);
                (start, count)
            } else if let Some(Scalar::MutTail(header, width) | Scalar::SharedTail(header, width)) =
                param
            {
                save_tail_view(
                    &mut a,
                    &mut next,
                    r,
                    slice_slot,
                    *header,
                    *width,
                    matches!(param, Some(Scalar::MutTail(..))),
                )
            } else if let Some(Scalar::MaybeIter(kind, None)) = param {
                save_maybe_iter(&mut a, &mut next, r, slice_slot, *kind)?
            } else if let Some(Scalar::Iter(kind)) = param {
                save_iter(&mut a, &mut next, r, slice_slot, *kind)
            } else {
                save_slice(
                    &mut a,
                    &mut next,
                    r,
                    slice_slot,
                    stride(param).unwrap(),
                    matches!(
                        param,
                        Some(Scalar::MutSlice(_) | Scalar::SliceArg(_, _, true))
                    ),
                )
            };
            let ptr = match (param, ptr) {
                (Some(Scalar::StrSlots), Home::Slice(v)) => Home::Cursor(v),
                _ => ptr,
            };
            homes.insert(inputs[k], ptr);
            homes.insert(inputs[k + 1], len);
        }
    }
    if incoming {
        let k = inputs.len() - 1;
        if !matches(inputs[k], 64) {
            return Err("invalid caller location type".into());
        }
        // Preserve the original authority, including its nested file cell,
        // across all caller-saved register clobbers.
        let r = if regs[k] >= 8 {
            a.parg(0, ordinal);
            0
        } else {
            regs[k]
        };
        a.movi(12, 32);
        a.padd(8, r, 12);
        a.movi(8, 0);
        let location = 1 + u32::from(indirect && !status) + slice_count;
        a.plocal(10, location);
        a.pstore(r, 10, 0);
        homes.insert(inputs[k], Home::Location(location));
    }
    if let Some((k, element)) = data.pointer_table_range {
        let size = element.stride();
        let [x, y, z, w, ..] = inputs else {
            return Err("invalid tag table range".into());
        };
        let (base, len, start, bound) = if k == 0 { (x, y, z, w) } else { (z, w, x, y) };
        let Home::Opaque(root, false) = homes[base] else {
            return Err("invalid tag table base".into());
        };
        a.plocal(10, root);
        a.pload(2, 10, 0);
        load(&mut a, homes[len], 4)?;
        check_span(&mut a, 2, size);
        load(&mut a, homes[start], 0)?;
        load(&mut a, homes[bound], 1)?;
        if k == 0 {
            a.cmp(0, 4);
            guard_view(&mut a, Cond::Ule);
            a.sub(4, 4, 0);
        } else {
            a.cmp(0, 1);
            guard_view(&mut a, Cond::Ule);
        }
        a.cmp(1, 4);
        guard_view(&mut a, Cond::Ule);
    }
    // Only a caller-owned enum may contribute a new optional payload.
    // A matching byte count alone cannot authorize a tag or padding.
    let enum_root = data.payload_offsets.as_ref().map(|_| homes[&inputs[0]]);
    let optional_result = |a: &mut Asm64, h: Home, n: u32, write: bool| -> Result<(), String> {
        if n == 48
            && write
            && matches!(h, Home::Mutable(_, 48, 0))
            && matches!(params, [Some(Scalar::MutAggregate(48))])
        {
            result_address(a, h, 0)?;
            a.movi(2, 1);
            return Ok(());
        }
        if let (Some(offsets), Some(root)) = (&data.payload_offsets, enum_root) {
            let projection = match (root, h) {
                (Home::Mutable(id, _, 0), Home::Mutable(src, _, at)) if id == src => Some(at),
                (Home::Input(id, _, 0), Home::Input(src, _, at)) if id == src && !write => Some(at),
                (_, Home::Input(..) | Home::Mutable(..)) => {
                    return Err("invalid optional payload source".into());
                }
                _ => None,
            };
            if let Some(at) = projection {
                if !offsets.contains(&at) {
                    return Err("invalid optional payload offset".into());
                }
                field_address(a, h, n, write, 0)?;
                a.movi(2, 1);
                return Ok(());
            }
        }
        if let Home::Raw(view) = h {
            // Only core's shared slice-to-array reborrow may export this
            // cast. thin_address checks the remaining span at its cursor.
            if data.slice_as_array && !write && n > 0 && !view.mutable {
                return optional_address(a, Home::Slice(view), n, false);
            }
        }
        optional_address(a, h, n, write)
    };
    if data.closure_output {
        records.closure_inputs = Some(
            inputs
                .iter()
                .filter_map(|v| homes.get(v).copied())
                .collect(),
        );
    }
    // All incoming registers, including the caller location, are now saved.
    for (dst, src, layout, k) in record_copies {
        copy_owned(&mut a, dst, src, &layout, data, k)?;
    }
    for (dst, src, size) in copies {
        a.movi(0, size as i32);
        let count = save(&mut a, &mut next, 0);
        memcpy(&mut a, dst, src, count, None)?;
    }
    // Empty slices and typed ZST references share this protected token.
    // A returned token may outlive this frame, so never use PLOCAL as
    // its origin. The immutable one-past cursor has zero remaining bytes.
    let anchor = |a: &mut Asm64, sites: &mut Vec<(u64, u32)>| -> Result<(), String> {
        literal(
            data,
            a,
            sites,
            data.zst_anchor.ok_or("missing empty reference anchor")?,
            0,
        );
        a.movi(12, 16);
        a.padd(0, 0, 12);
        Ok(())
    };
    let mut sites = vec![];
    // Reject wrapping endpoint steps even for a one-byte element.
    if let ([Some(Scalar::Iterator(kind)), Some(Scalar::Int(64, false))], Returns::ByteCursor(_)) =
        (params, returns_abi)
    {
        load(&mut a, homes[&inputs[1]], 0)?;
        alu::constant(&mut a, 1, i64::MAX / i64::from(kind.stride()));
        a.cmp(0, 1);
        guard_view(&mut a, Cond::Ule);
    }
    if let Returns::NonNullStep(kind) = returns_abi {
        let v = step_view(homes[&inputs[0]], *kind)?;
        let width = kind.stride();
        load(&mut a, Home::Scalar(v.length), 0)?;
        a.cmpi(0, 0);
        guard_view(&mut a, Cond::Ge);
        v.position(&mut a, 1)?;
        a.cmp(1, 0);
        guard_view(&mut a, Cond::Ule);
        load(&mut a, homes[&inputs[1]], 0)?;
        alu::constant(&mut a, 1, i64::MAX / i64::from(width));
        a.cmp(0, 1);
        if matches!(params[1], Some(Scalar::Int(64, true))) {
            guard_view(&mut a, Cond::Le);
            alu::constant(&mut a, 1, i64::MIN / i64::from(width));
            a.cmp(0, 1);
            guard_view(&mut a, Cond::Ge);
        } else {
            guard_view(&mut a, Cond::Ule);
        }
    }
    let mut return_tags = BTreeMap::new();
    let mut calls = vec![];
    let mut signatures = BTreeMap::new();
    // Static tables and local tables declare the same method ABIs.
    for (target, args, output) in data
        .tables
        .values()
        .map(|t| &t.methods)
        .chain(data.fn_statics.values())
        .flatten()
    {
        let (tags, _, _) = layout(args, false, indirect_result(output), output)?;
        if tags.first() != Some(&1001)
            || signatures
                .insert(target.as_str(), tags.clone())
                .is_some_and(|old| old != tags)
            || return_tags
                .insert(target.as_str(), output.tag())
                .is_some_and(|old| old != output.tag())
        {
            return Err("invalid vtable signature".into());
        }
    }
    let references: Vec<_> = data
        .fn_statics
        .values()
        .flatten()
        .map(|(target, _, _)| target.as_str())
        .collect();
    // A null drop pair, two scalar header words, then tagged callables.
    for (&id, table) in &data.tables {
        let slot = table_slots[&id];
        a.plocal(8, slot);
        a.movi(0, 0);
        a.movi(1, 0);
        a.pstore(0, 8, 0);
        for (at, n) in [(16, table.size), (24, table.align)] {
            a.movi(12, at);
            a.padd(10, 8, 12);
            alu::constant(&mut a, 0, n as i64);
            a.pwrite(0, 10, 8);
        }
        for (idx, (target, _, _)) in table.methods.iter().enumerate() {
            calls.push((target.as_str(), a.here() as u64 * 4));
            a.pfunc(0);
            a.plocal(8, slot);
            a.pstore(4, 8, (32 + 16 * idx) as i32);
        }
    }
    let order = dom.cfg_postorder();
    let mut labels = BTreeMap::new();
    let mut jumps = vec![];
    let mut returns = vec![];
    let mut trapped = false;
    let mut loop_limits = BTreeMap::new();
    // All argument registers have been saved before the PAL queries.
    for v in inputs
        .get(..data.address_inputs)
        .ok_or("missing address inputs")?
    {
        let Some(Home::Thin(root, _, false)) = homes.get(v).copied() else {
            return Err("invalid address input".into());
        };
        query_base(&mut a, root);
        homes.insert(*v, save(&mut a, &mut next, 0));
    }
    // Trace incoming cursors back through byte displacements and typed
    // RawStep calls. The merge may start from an already advanced cursor.
    // edge() checks every real input, including permission and root identity.
    for (mut origin, params) in edges.clone() {
        while let Some(inst) = d.value_def(origin).inst() {
            let base = match d.insts[inst] {
                D::Binary {
                    opcode: O::Iadd | O::Isub,
                    args: [x, _],
                } => x,
                D::Call { func_ref, .. } => {
                    let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
                        break;
                    };
                    let sym = &f.params.user_named_funcs()[k];
                    if sym.namespace != 0
                        || !matches!(
                            imports.get(&sym.index),
                            Some((_, _, Returns::RawStep(..), _))
                        )
                    {
                        break;
                    }
                    d.inst_args(inst)[0]
                }
                _ => break,
            };
            origin = d.resolve_aliases(base);
            edges.entry(origin).or_default().extend_from_slice(&params);
        }
    }
    for (v, (root, mutable)) in slice_joins {
        let (Home::Scalar(length), Home::Scalar(offset)) = (reserve(&mut next), reserve(&mut next))
        else {
            unreachable!()
        };
        homes.insert(
            v,
            Home::Slice(View {
                root,
                mutable,
                length,
                offset: Some(offset),
            }),
        );
    }
    // Bare thin parameters can be end cursors. They have no separate
    // slice extent. The signed PADD and the actual access must both
    // succeed within the tag, including when stepping backwards.
    let mut bare_roots = std::collections::BTreeSet::new();
    for input in inputs {
        let Some(Home::Thin(root, _, mutable)) = homes.get(input).copied() else {
            continue;
        };
        bare_roots.insert(root);
        if !edges.contains_key(input) {
            continue;
        }
        alu::constant(&mut a, 3, i64::MAX);
        let Home::Scalar(length) = save(&mut a, &mut next, 3) else {
            unreachable!()
        };
        loop_limits.insert(root, length);
        let mut work = vec![*input];
        while let Some(source) = work.pop() {
            for &v in edges.get(&source).into_iter().flatten() {
                if let Some(existing) = homes.get(&v) {
                    if !matches!(existing, Home::Raw(view) if view.root==root && view.length==length && view.mutable==mutable)
                    {
                        return Err("incompatible byte cursor merge".into());
                    }
                    continue;
                }
                let Home::Scalar(slot) = reserve(&mut next) else {
                    unreachable!()
                };
                homes.insert(
                    v,
                    Home::Raw(View {
                        root,
                        mutable,
                        length,
                        offset: Some(slot),
                    }),
                );
                work.push(v);
            }
        }
    }
    for &block in order {
        if block != entry {
            for &v in d.block_params(block) {
                if homes.contains_key(&v) {
                    continue;
                }
                if let Some(&root) = static_joins.get(&v) {
                    let (Home::Scalar(length), Home::Scalar(present)) =
                        (reserve(&mut next), reserve(&mut next))
                    else {
                        unreachable!()
                    };
                    homes.insert(
                        v,
                        Home::NullableView(
                            View {
                                root,
                                mutable: false,
                                offset: None,
                                length,
                            },
                            present,
                        ),
                    );
                    continue;
                }
                if let Some(&slot) = join_slots.get(&v) {
                    homes.insert(v, Home::Opaque(slot, false));
                    continue;
                }
                if matches!(d.value_type(v), types::I128 | types::F128) {
                    let Home::Scalar(lo) = reserve(&mut next) else {
                        unreachable!()
                    };
                    let Home::Scalar(hi) = reserve(&mut next) else {
                        unreachable!()
                    };
                    homes.insert(v, Home::Wide(lo, hi));
                    continue;
                }
                if !matches!(
                    d.value_type(v),
                    types::I8
                        | types::I16
                        | types::I32
                        | types::I64
                        | types::F16
                        | types::F32
                        | types::F64
                ) {
                    return Err("non-scalar block argument".into());
                }
                homes.insert(v, reserve(&mut next));
            }
        }
    }
    // Give multiply-written numeric fields a common destination on
    // every path. Keep the per-block initialization map below so a
    // missing or overlapping store still invalidates the field at joins.
    let mut writes = BTreeMap::new();
    // A call result survives a private spill only if every byte was
    // written by this one definition. Reject aliases and partial stores.
    let mut pending_reloads = BTreeMap::new();
    let mut stores = BTreeMap::new();
    let mut null_pairs = BTreeMap::new();
    // Such slots can have fields dropped by predecessor intersection.
    // Never infer padding for them, even if a later store sets the tag.
    let mut nonlocal = addressed.clone();
    for &block in order {
        for i in f.layout.block_insts(block) {
            if let D::StackStore {
                stack_slot,
                offset,
                arg,
                ..
            } = d.insts[i]
            {
                if !f
                    .layout
                    .last_inst(block)
                    .is_some_and(|term| d.insts[term].opcode() == O::Return)
                {
                    nonlocal.insert(stack_slot);
                }
                // A NonNull receiver is an SSA spill, including a borrowed
                // iterator front. Calls consume its value, never its address.
                if !addressed.contains(&stack_slot)
                    || nonnull_cells.contains(&stack_slot)
                    || pre_cells.contains(&stack_slot)
                {
                    let key = (
                        stack_slot,
                        i64::from(i32::from(offset)),
                        i64::from(d.value_type(arg).bytes()),
                    );
                    *writes.entry(key).or_insert(0usize) += 1;
                    *stores.entry(stack_slot).or_insert(0usize) += 1;
                    if indirect
                        && (data.size_hint_result || (records.layouts.contains_key(&1)
                            && !data.null_pairs.is_empty()))
                        && !buffers.contains_key(&stack_slot)
                        && !addressed.contains(&stack_slot)
                        && f.sized_stack_slots[stack_slot].size == 16
                        && key.1 == 0
                        && d.value_type(arg) == types::I64
                        && sentinel(arg, 0)
                    {
                        null_pairs.insert(stack_slot, i);
                    }
                }
            }
        }
    }
    // No other write (including a subword overlap) may change the niche.
    null_pairs.retain(|&slot, _| {
        writes
            .range((slot, i64::MIN, 0)..=(slot, i64::MAX, i64::MAX))
            .map(|(_, n)| *n)
            .sum::<usize>()
            == 1
    });
    let mut excluded = addressed.clone();
    excluded.extend(&unit_returns);
    // A null niche explicitly clears the inactive second word below.
    if data.null_first_pointer && result.len() == 2 {
        excluded.extend(&pointer_returns);
        for &ss in &pointer_returns {
            *writes.entry((ss, 8, 8)).or_default() += 1;
        }
    }
    excluded.extend(optional_slots.keys().map(|k| k.0));
    // The ABI seeds inactive union return lanes at entry. Keep those
    // fields under its explicit return contract.
    if partial {
        for &b in order {
            if let Some(term) = f
                .layout
                .last_inst(b)
                .filter(|&t| d.insts[t].opcode() == O::Return)
            {
                for &v in d.inst_args(term) {
                    if let Some(D::StackLoad { stack_slot, .. }) =
                        d.value_def(d.resolve_aliases(v)).inst().map(|i| d.insts[i])
                    {
                        excluded.insert(stack_slot);
                    }
                }
            }
        }
    }
    let mut state =
        stack_state::State::analyze(f, &cfg, order, &excluded, &packed_uses, &mut a, &mut next);
    let mut merged = BTreeMap::new();
    let mut protected_merges = BTreeMap::new();
    let mut stacks: BTreeMap<Block, BTreeMap<_, Home>> = BTreeMap::new();
    // Values used outside their defining block stay pinned. Include
    // branch operands and resolve aliases before classifying a use.
    let mut live_out = std::collections::BTreeSet::new();
    let recycle = f.dynamic_stack_slots.is_empty();
    if recycle {
        for &block in order {
            for i in f.layout.block_insts(block) {
                for v in d.inst_values(i) {
                    let v = d.resolve_aliases(v);
                    if let Some(def) = d.value_def(v).inst() {
                        if f.layout.inst_block(def) != Some(block) {
                            live_out.insert(v);
                        }
                    }
                }
            }
        }
    }
    let mut compared_views = BTreeMap::new();
    if !data.optional_byte_eq.is_empty() {
        for &slot in &shared_view_slots {
            if !buffers.contains_key(&slot) {
                continue;
            }
            if let Some((v, n, store)) = compared_view(f, slot, data) {
                // The view and its scalar length can share a spill slot.
                live_out.insert(n);
                live_out.insert(v);
                compared_views.insert(slot, (v, store));
            }
        }
    }
    // Only an unchanged, single-result call or its private reload can
    // supply this enum tag. A physical record layout alone is insufficient.
    let enum_result = |v: Value| {
        let result = source_value(v)?;
        let call = d.value_def(result).inst()?;
        let D::Call { func_ref, .. } = d.insts[call] else {
            return None;
        };
        let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
            return None;
        };
        let id = f.params.user_named_funcs()[k].index;
        let &(tag, kind) = data.guarded_enum_tags.get(&id)?;
        let &[only] = d.inst_results(call) else { return None };
        (only == result).then_some((*returned.get(&call)?, tag, kind))
    };
    // An edge operand may have no SSA use outside its predecessor.
    // Retain its symbolic tag until all joins and lifetime checks finish.
    // This does not pin numeric temporaries or extend frame lifetimes.
    let join_sources: std::collections::BTreeSet<_> = carriers
        .values()
        .chain(spill_sources.values())
        .flatten()
        .copied()
        .collect();
    let mut numeric_exits = BTreeMap::<Block, std::collections::BTreeSet<u32>>::new();
    for (k, p) in Scalar::clif_inputs(params, 0) {
        if let Some(Scalar::Owned(n)) = p {
            if let Some(&Home::Buffer(id, size, 0)) = inputs.get(k).and_then(|v| homes.get(v)) {
                if size == *n && !records.layouts.contains_key(&id) {
                    records.numeric_inputs.insert(id);
                }
            }
        }
    }
    let mut tuple_first = BTreeMap::new();
    let mut pair_loads = BTreeMap::new();
    let mut back_edges = Vec::new();
    // Reverse postorder places dominating definitions before their uses.
    for &block in order.iter().rev() {
        // A single-write stack slot can forward an immutable zero home.
        // Forget the proof before scalar homes are recycled at block exit.
        records.null_constants.clear();
        // Retain an all-integer projection only on paths which all
        // established it. A pending back edge contributes no evidence.
        let mut flow_sets = cfg.pred_iter(block).map(|p| numeric_exits.get(&p.block));
        records.numeric_copies = flow_sets.next().flatten().cloned().unwrap_or_default();
        for other in flow_sets {
            records
                .numeric_copies
                .retain(|id| other.is_some_and(|s| s.contains(id)));
        }
        // Keep exact zero evidence local to this block. Overlapping
        // stores invalidate it even when they only replace one byte.
        let mut zero_spills = std::collections::BTreeSet::<(StackSlot, i64)>::new();
        labels.insert(block, a.here());
        // Rebase a common whole-record view onto the selected pair. Unknown
        // back edges cannot establish a layout or permission. Check lifetime
        // again after all back edges have been lowered.
        for v in d.block_params(block) {
            let Some(&slot) = join_slots.get(v) else {
                continue;
            };
            if homes[v] != Home::Opaque(slot, false) {
                continue;
            }
            provenance.join(slot, &carriers[v], &homes, &mut records, data);
        }
        // Intersect all forward edges. On a loop, provisionally carry
        // single-definition fields (including borrows) and merge locals.
        // Verify identical homes, permissions and extents on
        // each back edge before emitting an object.
        let mut preds = cfg.pred_iter(block).filter_map(|p| stacks.get(&p.block));
        let mut stack = preds.next().cloned().unwrap_or_default();
        for pred in preds {
            stack.retain(|key, h| pred.get(key) == Some(h));
        }
        for pred in cfg
            .pred_iter(block)
            .filter(|p| !stacks.contains_key(&p.block))
        {
            stack.retain(|key, h| {
                writes.get(key) == Some(&1)
                    || merged.get(key) == Some(h)
                    || protected_merges.get(key) == Some(h)
            });
            for (&key, &h) in &stack {
                back_edges.push((pred.block, key, h));
            }
        }
        // None only writes the niche. Seed the inactive length before
        // control flow forks, then update it on each Some path.
        if block == entry {
            for &ss in &shared_view_slots {
                a.movi(0, 0);
                let key = (ss, 8, 8);
                let len = save(&mut a, &mut next, 0);
                stack.insert(key, len);
                merged.insert(key, len);
            }
        }
        // Some variants leave the second field of the return place
        // uninitialized. Seed only that field and only for a Union lane.
        // A later store must also update this home on its path.
        if block == entry
            && matches!(
                returns_abi,
                Returns::TaggedRaw(..) | Returns::Bound(_) | Returns::BorrowPair { .. }
            )
        {
            // Unbounded initializes only the discriminant. A separate
            // presence flag prevents a reload of an uninitialized pair.
            for (&(ss, at), &(slot, bytes, mutable)) in &optional_slots {
                if at != 8 {
                    continue;
                }
                let present = optional_flags[&(ss, at)];
                a.movi(2, 0);
                let h = if matches!(returns_abi, Returns::TaggedRaw(..)) {
                    store(&mut a, Home::Scalar(present), 2);
                    Home::RawPayload(slot, present, bytes, mutable)
                } else {
                    spill_optional(&mut a, slot, bytes, present, mutable)
                };
                stack.insert((ss, 8, 8), h);
                merged.insert((ss, 8, 8), h);
            }
        }
        // None leaves the first word of the indexed result uninitialized.
        if block == entry && matches!(returns_abi, Returns::IndexedRef(..)) {
            for &(ss, at) in optional_slots.keys() {
                if at == 8 {
                    a.movi(0, 0);
                    let seed = save(&mut a, &mut next, 0);
                    stack.insert((ss, 0, 8), seed);
                    merged.insert((ss, 0, 8), seed);
                }
            }
        }
        if partial
            && !matches!(returns_abi, Returns::MaybeIter(_))
            && block == entry
            && !matches!(
                returns_abi,
                Returns::TaggedRaw(..) | Returns::BorrowPair { .. }
            )
        {
            for &b in order {
                let Some(term) = f.layout.last_inst(b) else {
                    continue;
                };
                if d.insts[term].opcode() != O::Return {
                    continue;
                }
                let [tag, payload] = d.inst_args(term) else {
                    continue;
                };
                let field = |v| {
                    let inst = d.value_def(d.resolve_aliases(v)).inst()?;
                    let D::StackLoad {
                        stack_slot, offset, ..
                    } = d.insts[inst]
                    else {
                        return None;
                    };
                    Some((
                        stack_slot,
                        i64::from(i32::from(offset)),
                        i64::from(d.value_type(v).bytes()),
                    ))
                };
                if let (Some((slot, at, width)), Some(key)) = (field(*tag), field(*payload)) {
                    // The inactive index precedes the char niche. Seed only
                    // the union lane, never the discriminant or an unrelated slot.
                    let same_slot = slot == key.0;
                    let (key, disjoint) = if data.inactive_index {
                        (
                            (slot, at, width),
                            at == 0 && width == 8 && key.1 == 8 && key.2 == 4,
                        )
                    } else {
                        (key, at + width <= key.1)
                    };
                    if same_slot && disjoint && !stack.contains_key(&key) {
                        a.movi(0, 0);
                        let seed = save(&mut a, &mut next, 0);
                        stack.insert(key, seed);
                        if !addressed.contains(&slot) {
                            merged.insert(key, seed);
                        }
                    }
                }
            }
        }
        let mut overwritten = std::collections::BTreeSet::new();
        let count = if matches!(returns_abi, Returns::Argument) {
            count_copy(f, block, d.block_params(entry)[0])
        } else {
            None
        };
        let constructor = if indirect && !data.result_arms.is_empty() {
            records.layouts.get(&1).and_then(|layout| {
                record::Constructor::find(f, block, d.block_params(entry)[0], layout, data)
            })
        } else {
            None
        };
        let mut insts = f.layout.block_insts(block);
        while let Some(i) = insts.next() {
            if let (true, Some(niche), Some(layout)) =
                (indirect, data.empty_result_niche, records.layouts.get(&1))
            {
                if let Some(slot) =
                    record::empty_result(f, i, d.block_params(entry)[0], layout.size, niche)
                {
                    if !addressed.contains(&slot) && stores.get(&slot) == Some(&1) {
                        let dst = Home::Output(layout.size, 0);
                        result_address(&mut a, dst, 0)?;
                        layout.clear_inactive(&mut a, &layout.variant(&[]));
                        a.movi(0, niche);
                        result_field(&mut a, dst, 0, 32, true)?;
                        // Consume both runs of word transfers, leaving the return.
                        insts.nth((2 * (layout.size / 8) - 1) as usize);
                        continue;
                    }
                }
            }
            if data.null_byte_prefix {
                if let Some((slot, dst)) = record::null_byte_move(f, i) {
                    if let (Some(&Home::Scalar(z)), Some(&byte), Some(&Home::Mutable(root, _, 0))) = (
                        stack.get(&(slot, 0, 8)),
                        stack.get(&(slot, 8, 1)),
                        homes.get(&d.resolve_aliases(dst)),
                    ) {
                        if !addressed.contains(&slot)
                            && records.null_constants.contains(&z)
                            && homes[&d.resolve_aliases(dst)] == homes[&inputs[0]]
                            && source_value(dst) == Some(inputs[0])
                        {
                            let (tag, Scalar::Opaque) = records.layouts[&root]
                                .shared_projection(0, 64)
                                .ok_or("missing niche cell")?
                            else {
                                return Err("non-pointer niche".into());
                            };
                            result_address(&mut a, homes[&d.resolve_aliases(dst)], 8)?;
                            a.movi(0, 0);
                            a.movi(1, 0);
                            a.pstore(0, 8, tag);
                            a.movi(12, 8);
                            a.padd(8, 8, 12);
                            load(&mut a, byte, 0)?;
                            a.pwrite(0, 8, 1);
                            insts.nth(6);
                            continue;
                        }
                    }
                }
            }
            if let Some(table) = local_parts.iter().find(|t| t.first == i) {
                table.build(&mut a, &stack, buffers[&table.table])?;
                insts
                    .find(|&i| i == table.last)
                    .ok_or("incomplete Part array")?;
                continue;
            }
            if let Some((_, slot)) = count.filter(|&(first, _)| first == i) {
                let Some(&h @ Home::Scalar(_)) = stack.get(&(slot, 8, 2)) else {
                    return Err("missing formatting count".into());
                };
                if nonlocal.contains(&slot)
                    || overwritten.contains(&slot)
                    || stack.keys().any(|&(s, pos, _)| s == slot && pos > 8)
                {
                    return Err("ambiguous formatting count".into());
                }
                // Same 32-byte destination as a pair of protected fields.
                // Install a typed null, then write only scalar data in lane two.
                result_address(&mut a, homes[&d.block_params(entry)[0]], 8)?;
                a.movi(0, 0);
                a.movi(1, 0);
                a.pstore(0, 8, 0);
                load(&mut a, h, 0)?;
                extend(&mut a, 0, 16, false);
                a.movi(12, 16);
                a.padd(8, 8, 12);
                a.pwrite(0, 8, 8);
                insts.nth(2); // second reload and both stores
                continue;
            }
            if matches!(d.insts[i], D::Call { .. } | D::CallIndirect { .. }) {
                records.boundary()?;
            }
            // A move of None copies two inactive words after the discriminant.
            // Do not read those words, even through the stack validity checker.
            if !data.none_outputs.is_empty() || !none_cells.is_empty() {
                if let Some((ss, ptr, first)) = record::empty_triple(f, i) {
                    let target = match homes.get(&ptr).copied() {
                        Some(h @ Home::Output(_, at)) => {
                            data.none_outputs.get(&at).map(|&v| (h, 1, at, v))
                        }
                        Some(Home::Thin(slot, 0, false)) => none_cells
                            .get(&slot)
                            .map(|&v| (Home::Mutable(slot, 24, 0), slot, 0, v)),
                        _ => None,
                    };
                    if let Some((h, id, at, word)) = target {
                        let exact=definitions.get(&(ss,0)).copied().flatten().is_some_and(|v|
                            d.value_type(v)==types::I64 && matches!(d.value_def(d.resolve_aliases(v)).inst().map(|op|d.insts[op]),Some(D::UnaryImm{opcode:O::Iconst,imm}) if imm.bits()==word));
                        if exact && stores.get(&ss)==Some(&1) && !addressed.contains(&ss)
                            && f.layout.blocks().any(|b|f.layout.block_insts(b).any(|op|matches!(d.insts[op],D::StackStore{stack_slot,..} if stack_slot==ss && dom.dominates(op,first,&f.layout)))) {
                            let l=records.layouts.get(&id).ok_or("missing None layout")?;
                            if matches!(l.shared_projection(at as i32,64),Some((_,Scalar::Int(..)))) && extent(h)? >=24 {
                                result_address(&mut a,h,8)?;
                                a.movi(0,0);a.movi(1,0);
                                for off in [at+8,at+16]{
                                    if let Some((tag,Scalar::Opaque))=l.shared_projection(off as i32,64){
                                        a.pstore(0,8,tag-at as i32);
                                    }
                                }
                                alu::constant(&mut a,0,word);a.pwrite(0,8,8);
                                insts.nth(1);continue;
                            }
                        }
                    }
                }
            }
            // A None store leaves the iterator end word uninitialized.
            // Only the exact inactive tail may bypass scalar validity.
            // Records::write checks the destination niche at runtime and
            // discards the scalar without reading it.
            if let D::Store {
                opcode: O::Store,
                args: [value, ptr],
                offset,
                flags,
            } = d.insts[i]
            {
                if flags.notrap() && d.value_type(value) == cranelift_codegen::ir::types::I64 {
                    if let (Some(&v @ Home::Scalar(_)), Some(&h @ Home::Mutable(..))) = (
                        homes.get(&d.resolve_aliases(value)),
                        homes.get(&d.resolve_aliases(ptr)),
                    ) {
                        if matches!(
                            records.endpoint(h, offset.into(), 64)?,
                            Some((_, true, _, Scalar::MaybeIter(_, None)))
                        ) {
                            records.write(data, &mut a, h, offset.into(), 64, v)?;
                            continue;
                        }
                    }
                }
            }
            // Move an empty nested enum without consuming its uninitialized
            // tail. Both words must come from the same private temporary.
            if !null_pairs.is_empty() {
                if let Some(at) = record::empty_pair(f, i, d.block_params(entry)[0], &null_pairs, &dom) {
                    if data.size_hint_result && at == 8 && result_size(returns_abi) == 24 {
                        a.movi(0, 0);
                        result_field(&mut a, Home::Output(24, 0), at, 64, true)?;
                        insts.next();
                        continue;
                    }
                    if data.null_pairs.contains(&at) {
                        let layout = &records.layouts[&1];
                        if let (Some((tag, Scalar::Opaque)), Some((_, Scalar::Int(..)))) =
                            (layout.shared_projection(at, 64), layout.shared_projection(at + 8, 64))
                        {
                            let dst = Home::Output(layout.size, 0);
                            result_address(&mut a, dst, 8)?;
                            a.movi(0, 0);
                            a.movi(1, 0);
                            a.pstore(0, 8, tag);
                            result_field(&mut a, dst, at + 8, 64, true)?;
                            insts.next();
                            continue;
                        }
                    }
                }
            }
            if state.lower(
                f,
                i,
                &mut a,
                &mut next,
                &mut homes,
                &optional_tails,
                &tagged_tails,
            )? {
                continue;
            }
            let args = d.inst_args(i);
            // Only a proven Option<&[u8]> result field (or shared byte
            // wrapper) can receive an absent view. Keep the tag nullable.
            if let D::Store { opcode: O::Store, args: [v, dst], offset, flags } = d.insts[i] {
                let at = i32::from(offset);
                if flags.notrap() && data.nullable_byte_results.contains(&at)
                    && d.value_type(v) == types::I64
                {
                    if let (Some(&out @ Home::Output(_, 0)), Some(&view @ Home::NullableView(_, _))) =
                        (homes.get(&d.resolve_aliases(dst)), homes.get(&d.resolve_aliases(v)))
                    {
                        records.write(data, &mut a, out, at, 64, view)?;
                        continue;
                    }
                }
            }
            // Stack transport, niche checks and forwarding accept absence.
            // Any ordinary use needs a present, authenticated view.
            let transport = nullable_args.contains(&i)
                || matches!(d.insts[i], D::StackStore { .. } | D::IntCompareImm { .. })
                || (d.insts[i].opcode() == O::Return
                    && matches!(returns_abi, Returns::NullableView(..)));
            let optional_store = if let D::Store {
                args: [value, dst],
                offset,
                ..
            } = d.insts[i]
            {
                matches!(
                    homes.get(&d.resolve_aliases(value)),
                    Some(Home::MaybeCursor(..))
                ) && homes.get(&d.resolve_aliases(dst)).is_some_and(|h| {
                    matches!(
                        records.endpoint(*h, offset.into(), 64),
                        Ok(Some((_, _, _, Scalar::MaybeIter(..))))
                    )
                })
            } else {
                false
            };
            let maybe_transport = transport
                || optional_store
                || (d.insts[i].opcode() == O::Return
                    && matches!(returns_abi, Returns::MaybeIter(_)));
            if !transport {
                for (index, &arg) in args.iter().enumerate() {
                    if let Some(Home::MaybeCursor(_, flag, _)) = homes
                        .get(&d.resolve_aliases(arg))
                        .filter(|_| !maybe_transport && !maybe_args.contains(&(i, index)))
                    {
                        load(&mut a, Home::Scalar(*flag), 12)?;
                        a.cmpi(12, 1);
                        guard_view(&mut a, Cond::Eq);
                    }
                    if tagged_tails.contains_key(&(i, index))
                        || (index == 1
                            && d.insts[i].opcode() == O::Return
                            && matches!(returns_abi, Returns::TaggedRaw(..)))
                    {
                        continue;
                    }
                    if let Some(Home::RawPayload(_, flag, ..) | Home::NullableView(_, flag)) =
                        homes.get(&d.resolve_aliases(arg))
                    {
                        load(&mut a, Home::Scalar(*flag), 12)?;
                        a.cmpi(12, 1);
                        guard_view(&mut a, Cond::Eq);
                    }
                }
            }
            let get = |v| {
                let h = homes
                    .get(&d.resolve_aliases(v))
                    .copied()
                    .ok_or("unknown call operand")?;
                Ok::<_, &str>(match h {
                    Home::RawPayload(slot, _, n, w) if !transport => Home::Thin(slot, n, w),
                    Home::MaybeCursor(v, _, k) if !maybe_transport => active_cursor(v, k),
                    Home::NullableView(v, _) if !transport => Home::Slice(v),
                    _ => h,
                })
            };
            // rustc expands short whole-record assignments into a run of
            // loads followed by stores. Preserve each protected sidecar.
            if let D::Store {
                opcode: O::Store,
                args: [_, ptr],
                offset,
                ..
            } = d.insts[i]
            {
                if i32::from(offset) == 0
                    && (!data.cell_payloads.is_empty()
                        || matches!(data.boxed_owner, Some((_, true))))
                {
                    let destination = || match get(ptr).ok()? {
                        Home::Thin(slot, 0, false) => {
                            let view = *data.cell_payloads.get(cell_origins.get(&slot)?)?;
                            let child = record::Layout::argument(view, data)?;
                            let parent = record::Layout::argument(data.shared_receiver?, data)?;
                            (parent.part(0, child.size).ok()? == child).then_some((slot, parent, 0))
                        }
                        Home::Opaque(slot, false) => {
                            let (view, true) = data.boxed_owner? else {
                                return None;
                            };
                            let D::BinaryImm64 {
                                opcode: O::IaddImm,
                                arg,
                                imm,
                            } = d.insts[source(ptr)?]
                            else {
                                return None;
                            };
                            box_base(arg).then_some((
                                slot,
                                record::Layout::argument(view, data)?,
                                u32::try_from(i64::from(imm)).ok()?,
                            ))
                        }
                        _ => None,
                    };
                    if let Some((slot, parent, at)) = destination() {
                        if let Some((base, words)) = whole_assignment(f, i, ptr) {
                            if let src @ Home::Buffer(from, n, 0) = get(base)? {
                                if let Some(child) = records.layouts.get(&from) {
                                    if n == words * 8
                                        && child.size == n
                                        && parent.part(at, n).as_ref() == Ok(child)
                                    {
                                        record::Records::transfer(
                                            &mut a,
                                            (Home::Mutable(slot, n, 0), &parent, at),
                                            (src, child, 0),
                                            child,
                                        )?;
                                        for _ in 1..words {
                                            insts.next();
                                        }
                                        continue;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let D::Binary {
                opcode: O::Iadd,
                args: [x, y],
            } = d.insts[i]
            {
                if let (Home::Thin(root, 0, false), Some((slot, size))) = (get(x)?, box_destination)
                {
                    if root == slot
                        && data.box_allocation.is_some()
                        && sentinel(y, 16)
                        && size == 32
                    {
                        homes.insert(d.first_result(i), Home::Mutable(slot, 16, 16));
                        continue;
                    }
                }
                if sentinel(y, 0)
                    && matches!(get(x)?,Home::Thin(root,0,false) if plain_blocks.contains_key(&root) || box_destination.is_some_and(|(slot,_)|slot==root))
                {
                    homes.insert(d.first_result(i), get(x)?);
                    continue;
                }
            }
            if let D::Load {
                opcode: O::Load,
                arg,
                offset,
                flags,
            } = d.insts[i]
            {
                if flags.notrap()
                    && !data.capture_refs.is_empty()
                    && get(arg)? == get(inputs[0])?
                    && matches(d.first_result(i), 64)
                    && matches!(get(arg)?, Home::Mutable(..))
                {
                    if let Some(&lane) = data.capture_refs.get(&(i32::from(offset) as u32)) {
                        let h = records.read(
                            data,
                            &mut a,
                            &mut next,
                            i,
                            get(arg)?,
                            offset.into(),
                            types::I64,
                        )?;
                        if let Home::Opaque(id, false) = h {
                            match lane {
                                Scalar::Opaque => {
                                    pair_cells.insert(id);
                                    homes.insert(d.first_result(i), Home::Thin(id, 0, false));
                                    continue;
                                }
                                Scalar::Ref { bits, mutable } => {
                                    homes.insert(d.first_result(i), Home::Ref(id, bits, mutable));
                                    continue;
                                }
                                Scalar::Iter(kind) => {
                                    records.iterators.insert(
                                        id,
                                        record::IteratorRecord {
                                            kind,
                                            root: None,
                                            initialized: 3,
                                        },
                                    );
                                    homes.insert(d.first_result(i), Home::Mutable(id, 16, 0));
                                    continue;
                                }
                                _ => {
                                    if let Some(layout) = record::Layout::argument(lane, data) {
                                        records.layouts.insert(id, layout.clone());
                                        provenance.bind(id, Home::Mutable(id, layout.size, 0));
                                    }
                                }
                            }
                        }
                        homes.insert(d.first_result(i), h);
                        continue;
                    }
                }
                if i32::from(offset) == 0 {
                    if let Some(last) = records.byte_result_copy(f, i, arg, &homes, &mut a)? {
                        insts
                            .find(|&inst| inst == last)
                            .ok_or("incomplete Result copy")?;
                        continue;
                    }
                }
            }
            match d.insts[i].opcode() {
                O::Fence => {
                    atomic::fence(&mut a, fence_slot.ok_or("missing fence scratch")?)?;
                    continue;
                }
                O::AtomicLoad | O::AtomicStore | O::AtomicCas | O::AtomicRmw => {
                    let h = atomic::lower(
                        &mut a,
                        &mut next,
                        f,
                        i,
                        get,
                        if let Some(n) = data.atomic_pointer {
                            Some((get(inputs[0])?, n))
                        } else {
                            None
                        },
                        atomic_results.get(&i).copied(),
                    )?;
                    if d.insts[i].opcode() == O::AtomicCas {
                        cas_flags.insert(
                            (d.first_result(i), d.resolve_aliases(d.inst_args(i)[1])),
                            save(&mut a, &mut next, 8),
                        );
                    }
                    if let Some(old) = h {
                        homes.insert(d.first_result(i), old);
                    }
                    continue;
                }
                _ => {}
            }
            match d.insts[i] {
                // Inlined wrapping_neg is also emitted as 0 - ptr.
                D::Binary {
                    opcode: O::Isub,
                    args: [x, y],
                } if matches(y, 64)
                    && cursor(get(y)?).is_some()
                    && d.value_def(d.resolve_aliases(x)).inst().is_some_and(
                        |k| matches!(d.insts[k],D::UnaryImm{opcode:O::Iconst,imm} if imm.bits()==0),
                    ) =>
                {
                    let (root, pos) = cursor(get(y)?).unwrap();
                    homes.insert(d.first_result(i), Home::NegCursor(root, pos));
                    continue;
                }
                D::Unary {
                    opcode: O::Ineg,
                    arg,
                } if cursor(get(arg)?).is_some() && matches(arg, 64) => {
                    let (root, pos) = cursor(get(arg)?).unwrap();
                    homes.insert(d.first_result(i), Home::NegCursor(root, pos));
                    continue;
                }
                // An out-of-line align_of::<T>() has the same residue
                // contract as masking by align_of::<T>() - 1. Require the
                // direct SSA result, never a general integer divisor.
                D::Binary {
                    opcode: O::Urem,
                    args: [x, y],
                } if matches(x, 64) && matches!(get(x)?, Home::Slice(_)) => {
                    let divisor = || {
                        let call = d.value_def(d.resolve_aliases(y)).inst()?;
                        let D::Call { func_ref, .. } = d.insts[call] else {
                            return None;
                        };
                        let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
                            return None;
                        };
                        data.alignments
                            .get(&f.params.user_named_funcs()[k].index)
                            .copied()
                    };
                    let align = divisor().ok_or("slice authority used as integer")?;
                    alignment(&mut a, get(x)?, i64::from(align) - 1)?;
                }
                D::BinaryImm64 {
                    opcode: O::BandImm,
                    arg,
                    imm,
                } if matches!(get(arg)?, Home::Buffer(..))
                    && (0..=u32::MAX as i64).contains(&imm.bits())
                    && (imm.bits() as u64 + 1).is_power_of_two() =>
                {
                    result_address(&mut a, get(arg)?, 2)?;
                    query_address(&mut a);
                    alu::constant(&mut a, 1, imm.bits());
                    a.and(0, 0, 1);
                }
                D::Binary {
                    opcode: O::Band,
                    args: [x, y],
                } if matches(x, 64)
                    && [get(x)?, get(y)?].iter().any(|&h| {
                        cursor(h).is_some()
                            || matches!(
                                h,
                                Home::NegCursor(..) | Home::Opaque(_, false) | Home::Cursor(_)
                            )
                    }) =>
                {
                    let (ptr, mask) = if matches!(get(x)?, Home::Scalar(_)) {
                        (get(y)?, x)
                    } else {
                        (get(x)?, y)
                    };
                    let inst = d
                        .value_def(d.resolve_aliases(mask))
                        .inst()
                        .ok_or("nonconstant pointer alignment mask")?;
                    let D::UnaryImm {
                        opcode: O::Iconst,
                        imm,
                    } = d.insts[inst]
                    else {
                        return Err("nonconstant pointer alignment mask".into());
                    };
                    alignment(&mut a, ptr, imm.bits())?;
                }
                D::NullAry { opcode: O::Nop } => continue,
                D::FuncAddr { func_ref, .. } => {
                    let ext = &d.ext_funcs[func_ref];
                    let ExternalName::User(key) = ext.name else {
                        return Err("invalid callable".into());
                    };
                    let sym = &f.params.user_named_funcs()[key];
                    let (target, params, ret, hidden) =
                        imports.get(&sym.index).ok_or("missing typed formatter")?;
                    if sym.namespace == 0 && data.drop_shims.contains(&sym.index) {
                        if *hidden || !matches!(params.as_slice(), [Some(Scalar::Thin(1, true))])
                            || ret.tag() != 3 || !matches(d.first_result(i), 64)
                        {
                            return Err("invalid drop shim".into());
                        }
                        signatures.insert(target.as_str(), vec![1001]);
                        return_tags.insert(target.as_str(), ret.tag());
                        calls.push((target.as_str(), a.here() as u64 * 4));
                        a.pfunc(0);
                        let slot = field_slots[&i];
                        a.plocal(10, slot);
                        a.pstore(4, 10, 0);
                        homes.insert(d.first_result(i), Home::DropToken(slot));
                        continue;
                    }
                    if sym.namespace != 0
                        || *hidden
                        || !matches!(
                            params.as_slice(),
                            [
                                Some(receiver),
                                Some(Scalar::Formatter)
                            ] if receiver.format_receiver()
                        )
                        || !matches!(ret.lanes(), [Scalar::Int(8, false)])
                        || !matches(d.first_result(i), 64)
                    {
                        return Err("unsupported callable signature".into());
                    }
                    signatures.insert(target.as_str(), vec![1001, 1001]);
                    calls.push((target.as_str(), a.here() as u64 * 4));
                    a.pfunc(0);
                    let slot = field_slots[&i];
                    a.plocal(10, slot);
                    a.pstore(4, 10, 0);
                    homes.insert(d.first_result(i), Home::Field(slot, true));
                    continue;
                }
                D::UnaryGlobalValue {
                    opcode: O::SymbolValue,
                    global_value,
                } => {
                    let cranelift_codegen::ir::GlobalValueData::Symbol {
                        name: ExternalName::User(key),
                        offset,
                        tls: false,
                        ..
                    } = f.global_values[global_value]
                    else {
                        return Err("unsupported global value".into());
                    };
                    let sym = &f.params.user_named_funcs()[key];
                    if sym.namespace != 1
                        || offset.bits() != 0
                        || !(data.local.contains_key(&sym.index)
                            || data.promoted_tags.contains_key(&sym.index)
                            || data.named.contains_key(&sym.index)
                            || data.tables.contains_key(&sym.index))
                        || !matches(d.first_result(i), 64)
                    {
                        return Err("unsupported data symbol".into());
                    }
                    let id = sym.index;
                    homes.insert(
                        d.first_result(i),
                        if table_slots.contains_key(&id) {
                            Home::LocalTable(id)
                        } else if let Some(&slot) = static_slots.get(&id) {
                            literal(data, &mut a, &mut sites, id, 0);
                            a.plocal(10, slot);
                            a.pstore(0, 10, 0);
                            if data.fn_statics.contains_key(&id) {
                                Home::Opaque(slot, false)
                            } else if data.array_tables.contains(&id) {
                                Home::ArrayTable(slot, data.named[&id].1)
                            } else {
                                Home::Input(slot, data.named[&id].1, 0)
                            }
                        } else if let Some(&slot) = empty_tables.get(&id) {
                            literal(data, &mut a, &mut sites, id, 0);
                            a.plocal(8, slot);
                            a.pstore(0, 8, 32);
                            a.movi(2, 0);
                            for off in [0, 8, 16, 24] {
                                a.movi(12, off);
                                a.padd(10, 8, 12);
                                a.pwrite(2, 10, 8);
                            }
                            Home::ArrayCell(id)
                        } else if let Some(&slot) = array_cells.get(&id) {
                            literal(data, &mut a, &mut sites, id, 0);
                            a.plocal(10, slot);
                            a.pstore(0, 10, 0);
                            Home::ArrayCell(id)
                        } else if data.promoted_tags.contains_key(&id) {
                            Home::EnumTag(id)
                        } else if data.promoted_slices.contains_key(&id) {
                            Home::StaticSlice(id)
                        } else if data.local[&id].2 {
                            Home::Fields(id)
                        } else {
                            Home::Data(id)
                        },
                    );
                    continue;
                }
                D::Jump { destination, .. } => {
                    edge(
                        &records,
                        &mut a,
                        f,
                        &homes,
                        &incoming_options,
                        destination,
                        data,
                        &mut sites,
                        &mut jumps,
                    )?;
                    break;
                }
                D::BranchTable { arg, table, .. } => {
                    // Compare the unsigned index once per arm. Each taken
                    // edge performs its own parallel argument moves.
                    load(&mut a, get(arg)?, 0)?;
                    extend(&mut a, 0, 32, false);
                    let table = &d.jump_tables[table];
                    for (index, &dest) in table.as_slice().iter().enumerate() {
                        alu::constant(&mut a, 1, index as i64);
                        a.cmp(0, 1);
                        let site = a.here();
                        a.bcc(Cond::Ne, 0);
                        edge(
                            &records,
                            &mut a,
                            f,
                            &homes,
                            &incoming_options,
                            dest,
                            data,
                            &mut sites,
                            &mut jumps,
                        )?;
                        let next = a.here();
                        patch(&mut a, site, Cond::Ne, next)?;
                    }
                    edge(
                        &records,
                        &mut a,
                        f,
                        &homes,
                        &incoming_options,
                        table.default_block(),
                        data,
                        &mut sites,
                        &mut jumps,
                    )?;
                    break;
                }
                D::Brif { arg, blocks, .. } => {
                    if matches(arg, 128) {
                        load_wide(&mut a, get(arg)?, 0)?;
                        a.or(0, 0, 1);
                    } else {
                        load(&mut a, get(arg)?, 0)?;
                        extend(&mut a, 0, d.value_type(arg).bits(), false);
                    }
                    a.cmpi(0, 0);
                    let site = a.here();
                    a.bcc(Cond::Eq, 0);
                    edge(
                        &records,
                        &mut a,
                        f,
                        &homes,
                        &incoming_options,
                        blocks[0],
                        data,
                        &mut sites,
                        &mut jumps,
                    )?;
                    let other = a.here();
                    patch(&mut a, site, Cond::Eq, other)?;
                    edge(
                        &records,
                        &mut a,
                        f,
                        &homes,
                        &incoming_options,
                        blocks[1],
                        data,
                        &mut sites,
                        &mut jumps,
                    )?;
                    break;
                }
                D::UnaryIeee16 {
                    opcode: O::F16const,
                    imm,
                } => alu::constant(&mut a, 0, i64::from(imm.bits())),
                D::UnaryConst {
                    opcode: O::F128const,
                    constant_handle,
                } => {
                    let bytes = d.constants.get(constant_handle).as_slice();
                    if bytes.len() != 16 {
                        return Err("invalid f128 constant".into());
                    }
                    for (r, word) in bytes.chunks_exact(8).enumerate() {
                        alu::constant(
                            &mut a,
                            r as u8,
                            i64::from_le_bytes(word.try_into().unwrap()),
                        );
                    }
                    homes.insert(d.first_result(i), save_wide(&mut a, &mut next, 0));
                    continue;
                }
                D::UnaryIeee32 {
                    opcode: O::F32const,
                    imm,
                } => alu::constant(&mut a, 0, i64::from(imm.bits())),
                D::UnaryIeee64 {
                    opcode: O::F64const,
                    imm,
                } => alu::constant(&mut a, 0, imm.bits() as i64),
                D::LoadNoOffset {
                    opcode: O::Bitcast,
                    arg,
                    ..
                } if (d.value_type(arg).is_int() || d.value_type(arg).is_float())
                    && (d.value_type(d.first_result(i)).is_int()
                        || d.value_type(d.first_result(i)).is_float()) =>
                {
                    let home = get(arg)?;
                    if !matches!(home, Home::Scalar(_) | Home::Wide(..)) {
                        return Err("invalid bitcast authority".into());
                    }
                    homes.insert(d.first_result(i), home);
                    continue;
                }
                D::Unary {
                    opcode: O::Fabs | O::Fneg,
                    arg: x,
                }
                | D::Binary {
                    opcode: O::Fcopysign,
                    args: [x, _],
                }
                | D::FloatCompare { args: [x, _], .. }
                    if d.value_type(x).is_float() =>
                {
                    let bits = d.value_type(x).bits();
                    for (index, &v) in d.inst_args(i).iter().enumerate() {
                        let r = (index * 2) as u8;
                        if bits == 128 {
                            load_wide(&mut a, get(v)?, r)?;
                        } else {
                            load(&mut a, get(v)?, r)?;
                        }
                    }
                    if let D::FloatCompare { cond, .. } = d.insts[i] {
                        float::compare(&mut a, cond, bits)?;
                    } else {
                        float::sign(&mut a, d.insts[i].opcode(), bits);
                        if bits == 128 {
                            homes.insert(d.first_result(i), save_wide(&mut a, &mut next, 0));
                            continue;
                        }
                    }
                }
                D::Unary {
                    opcode: op @ (O::FcvtToSintSat | O::FcvtToUintSat | O::Fpromote | O::Fdemote),
                    arg,
                } if d.value_type(arg).is_float() => {
                    let src = d.value_type(arg).bits();
                    let result = d.first_result(i);
                    let dst = d.value_type(result).bits();
                    if src == 128 {
                        load_wide(&mut a, get(arg)?, 0)?;
                    } else {
                        load(&mut a, get(arg)?, 0)?;
                    }
                    float::convert(&mut a, op, src, dst)?;
                    if dst == 128 {
                        homes.insert(result, save_wide(&mut a, &mut next, 0));
                        continue;
                    }
                }
                D::Unary {
                    opcode: op @ (O::FcvtFromSint | O::FcvtFromUint),
                    arg,
                } if d.value_type(arg).is_int() && d.value_type(d.first_result(i)).is_float() => {
                    let width = d.value_type(arg).bits();
                    if width == 128 {
                        load_wide(&mut a, get(arg)?, 0)?;
                    } else {
                        load(&mut a, get(arg)?, 0)?;
                    }
                    let dst = d.value_type(d.first_result(i)).bits();
                    alu::int_to_float(&mut a, width, op == O::FcvtFromSint, dst)?;
                    if dst == 128 {
                        homes.insert(d.first_result(i), save_wide(&mut a, &mut next, 0));
                        continue;
                    }
                }
                D::UnaryImm {
                    opcode: O::Iconst,
                    imm,
                } => alu::constant(&mut a, 0, imm.bits()),
                D::Binary {
                    opcode: O::Iconcat,
                    args: [lo, hi],
                } if matches(d.first_result(i), 128) => {
                    let (Home::Scalar(l), Home::Scalar(h)) = (get(lo)?, get(hi)?) else {
                        return Err("non-integer wide halves".into());
                    };
                    homes.insert(d.first_result(i), Home::Wide(l, h));
                    continue;
                }
                D::Unary {
                    opcode: op @ (O::Clz | O::Ctz | O::Bswap | O::Bitrev | O::Popcnt),
                    arg,
                } if d.value_type(arg).is_int() => {
                    let bits = d.value_type(arg).bits();
                    if bits == 128 {
                        load_wide(&mut a, get(arg)?, 0)?;
                    } else {
                        load(&mut a, get(arg)?, 0)?;
                    }
                    if op == O::Popcnt {
                        alu::popcnt(&mut a, bits)?;
                    } else if matches!(op, O::Bitrev | O::Bswap) {
                        alu::reverse(&mut a, bits, op == O::Bitrev)?;
                    } else if op == O::Ctz {
                        alu::ctz(&mut a, bits)?;
                    } else {
                        alu::clz(&mut a, bits)?;
                    }
                    if bits == 128 {
                        homes.insert(d.first_result(i), save_wide(&mut a, &mut next, 0));
                        continue;
                    }
                }
                D::Unary {
                    opcode: O::Isplit,
                    arg,
                } if matches(arg, 128) => {
                    let Home::Wide(l, h) = get(arg)? else {
                        return Err("invalid wide split".into());
                    };
                    let v = d.inst_results(i);
                    homes.insert(v[0], Home::Scalar(l));
                    homes.insert(v[1], Home::Scalar(h));
                    continue;
                }
                D::Binary {
                    opcode: O::Imul,
                    args: [x, y],
                } if matches(x, 128) => {
                    load_wide(&mut a, get(x)?, 0)?;
                    load_wide(&mut a, get(y)?, 2)?;
                    alu::mul128(&mut a)?;
                    homes.insert(d.first_result(i), save_wide(&mut a, &mut next, 0));
                    continue;
                }
                D::BinaryImm64 {
                    opcode: O::IaddImm,
                    arg,
                    imm,
                } if matches!(get(arg)?, Home::Formatter(_)) => {
                    let Home::Formatter(slot) = get(arg)? else {
                        unreachable!()
                    };
                    if imm.bits() != 16 {
                        return Err("invalid formatter options offset".into());
                    }
                    homes.insert(d.first_result(i), Home::Mutable(slot, 8, 16));
                    continue;
                }
                D::BinaryImm64 {
                    opcode: O::IaddImm,
                    arg,
                    imm,
                } if matches!(get(arg)?, Home::Indexed { .. }) => {
                    let Home::Indexed {
                        slot,
                        local,
                        writable,
                        start,
                        bytes,
                        displacement,
                    } = get(arg)?
                    else {
                        unreachable!()
                    };
                    let delta = u32::try_from(imm.bits()).map_err(|_| "negative indexed offset")?;
                    let bytes = bytes
                        .checked_sub(delta)
                        .ok_or("indexed offset exceeds object")?;
                    load(&mut a, Home::Scalar(displacement), 12)?;
                    compare_limit(&mut a, bytes);
                    guard_view(&mut a, Cond::Ule);
                    homes.insert(
                        d.first_result(i),
                        Home::Indexed {
                            slot,
                            local,
                            writable,
                            start: start + delta,
                            bytes,
                            displacement,
                        },
                    );
                    continue;
                }
                D::Binary {
                    opcode: O::Iadd,
                    args: [x, y],
                } if matches!(get(x)?, Home::Indexed { .. }) => {
                    let Home::Indexed {
                        slot,
                        local,
                        writable,
                        start,
                        bytes,
                        displacement,
                    } = get(x)?
                    else {
                        unreachable!()
                    };
                    let Some(D::BinaryImm64 {
                        opcode: O::ImulImm,
                        imm,
                        arg,
                    }) = d
                        .value_def(d.resolve_aliases(y))
                        .inst()
                        .map(|i| &d.insts[i])
                    else {
                        return Err("unsupported inner index".into());
                    };
                    if imm.bits() <= 0 {
                        return Err("invalid inner stride".into());
                    }
                    if imm.bits() != 1 {
                        // Check the original element index before trusting the
                        // wrapped CLIF product as a byte displacement.
                        load(&mut a, get(*arg)?, 12)?;
                        compare_limit(&mut a, (u64::from(bytes) / imm.bits() as u64) as u32);
                        guard_view(&mut a, Cond::Ule);
                    }
                    load(&mut a, Home::Scalar(displacement), 12)?;
                    compare_limit(&mut a, bytes);
                    guard_view(&mut a, Cond::Ule);
                    load(&mut a, get(y)?, 8)?;
                    alu::constant(&mut a, 10, i64::from(bytes));
                    a.sub(10, 10, 12);
                    a.cmp(8, 10);
                    guard_view(&mut a, Cond::Ule);
                    a.add(12, 12, 8);
                    let Home::Scalar(displacement) = save(&mut a, &mut next, 12) else {
                        unreachable!()
                    };
                    homes.insert(
                        d.first_result(i),
                        Home::Indexed {
                            slot,
                            local,
                            writable,
                            start,
                            bytes,
                            displacement,
                        },
                    );
                    continue;
                }
                D::Binary {
                    opcode: op @ (O::Band | O::Ushr),
                    args: [x, y],
                } if matches!(get(x)?, Home::Tail(..)) => {
                    let Home::Tail(_, word) = get(x)? else {
                        unreachable!()
                    };
                    let Some(D::UnaryImm {
                        opcode: O::Iconst,
                        imm,
                    }) = d
                        .value_def(d.resolve_aliases(y))
                        .inst()
                        .map(|i| &d.insts[i])
                    else {
                        return Err("invalid template tag operation".into());
                    };
                    if imm.bits() != 1 {
                        return Err("invalid template tag mask".into());
                    }
                    load(&mut a, Home::Scalar(word), 0)?;
                    a.movi(1, 1);
                    if op == O::Band {
                        a.and(0, 0, 1);
                    } else {
                        a.shr(0, 0, 1);
                    }
                }
                D::BinaryImm64 {
                    opcode: O::IaddImm,
                    arg,
                    imm,
                } if matches!(get(arg)?, Home::SharedFormatter(..)) => {
                    let Home::SharedFormatter(slot, at, size) = get(arg)? else {
                        unreachable!()
                    };
                    if imm.bits() != i64::from(at) {
                        return Err("invalid formatter projection".into());
                    }
                    homes.insert(d.first_result(i), Home::Input(slot, size, at));
                    continue;
                }
                D::Load { .. }
                | D::StackLoad {
                    opcode: O::StackLoad,
                    ..
                } if pending_reloads.contains_key(&i) => {
                    let (cell, h) = pending_reloads.remove(&i).unwrap();
                    a.plocal(10, cell);
                    a.pload(0, 10, 0);
                    homes.insert(d.first_result(i), h);
                    continue;
                }
                D::Load { arg, .. } if reference_loads.contains_key(&i) => {
                    let snapshot = reference_loads[&i];
                    let (slot, h) = match get(arg)? {
                        Home::PayloadCell(slot, input, local) => {
                            let Some(&(h @ Home::Buffer(root, 8, 0))) = buffers.get(&local) else {
                                return Err("invalid payload buffer".into());
                            };
                            records.compact_tag(h).ok_or("missing payload tag")?;
                            records
                                .layouts
                                .insert(snapshot, records.layouts[&root].clone());
                            (slot, Home::PayloadRef(snapshot, input))
                        }
                        Home::InputCell(slot, input) => {
                            let Home::Input(root, size, 0) = get(inputs[input])? else {
                                return Err("invalid shared reload".into());
                            };
                            if let Some(layout) = records.layouts.get(&root).cloned() {
                                records.layouts.insert(snapshot, layout);
                            }
                            (slot, Home::Input(snapshot, size, 0))
                        }
                        _ => return Err("invalid reference reload".into()),
                    };
                    a.plocal(10, slot);
                    a.pload(0, 10, 0);
                    a.plocal(10, snapshot);
                    a.pstore(0, 10, 0);
                    homes.insert(d.first_result(i), h);
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap() && matches!(get(arg)?, Home::SharedFormatter(..)) => {
                    let Home::SharedFormatter(slot, at, size) = get(arg)? else {
                        unreachable!()
                    };
                    let value = d.first_result(i);
                    let disp = i32::from(offset)
                        .checked_sub(at as i32)
                        .ok_or("invalid formatter offset")?;
                    let h = records.read(
                        data,
                        &mut a,
                        &mut next,
                        i,
                        Home::Input(slot, size, at),
                        disp,
                        d.value_type(value),
                    )?;
                    homes.insert(value, h);
                    continue;
                }
                D::BinaryImm64 {
                    opcode: O::IaddImm,
                    arg,
                    imm,
                } if matches!(returns_abi, Returns::PanicLocation)
                    && imm.bits() == 8
                    && get(arg)? == get(inputs[0])? =>
                {
                    let Home::Opaque(slot, false) = get(arg)? else {
                        return Err("invalid PanicInfo receiver".into());
                    };
                    homes.insert(d.first_result(i), Home::PanicLocationField(slot));
                    continue;
                }
                // Location comparison closures take field addresses for u32::cmp.
                // Use the same verified physical offsets as direct field loads.
                D::BinaryImm64 {
                    opcode: O::IaddImm,
                    arg,
                    imm,
                } if matches!(get(arg)?, Home::Opaque(_, false))
                    && matches!(imm.bits(), 16 | 20)
                    && !data.opaque_fields.is_empty() =>
                {
                    let h = get(arg)?;
                    let Home::Opaque(slot, false) = h else {
                        unreachable!()
                    };
                    let index = inputs
                        .iter()
                        .position(|&v| get(v) == Ok(h))
                        .ok_or("unknown coordinate receiver")?;
                    let Some(&(physical, Scalar::Int(32, false))) =
                        data.opaque_fields.get(&(index, imm.bits() as i32))
                    else {
                        return Err("unverified coordinate field".into());
                    };
                    homes.insert(d.first_result(i), Home::Input(slot, 4, physical as u32));
                    continue;
                }
                D::BinaryImm64 {
                    opcode: O::IaddImm,
                    arg,
                    imm,
                } if matches!(get(arg)?, Home::Opaque(..))
                    && (data.location_fields || data.pointer_cells == 2)
                    && !inputs.is_empty()
                    && get(arg)? == get(inputs[0])? =>
                {
                    let Home::Opaque(slot, false) = get(arg)? else {
                        return Err("erased receiver".into());
                    };
                    let at = imm.bits();
                    let h = if data.location_fields && matches!(at, 16 | 20) {
                        Home::Input(slot, 4, at as u32)
                    } else if data.pointer_cells == 2 && at == 8 {
                        a.plocal(10, slot);
                        a.pload(0, 10, 0);
                        a.movi(12, 16);
                        a.padd(0, 0, 12);
                        let cell = raw_loads[&i];
                        a.plocal(10, cell);
                        a.pstore(0, 10, 0);
                        Home::Opaque(cell, false)
                    } else {
                        return Err("unverified opaque field".into());
                    };
                    homes.insert(d.first_result(i), h);
                    continue;
                }
                D::BinaryImm64 {
                    opcode: O::IaddImm,
                    arg,
                    imm,
                } if records.contains(get(arg)?)
                    || matches!(
                        get(arg)?,
                        Home::Input(..) | Home::Mutable(..) | Home::Buffer(..) | Home::Output(..)
                    ) =>
                {
                    let h = get(arg)?;
                    let delta =
                        u32::try_from(imm.bits()).map_err(|_| "invalid record displacement")?;
                    let n = extent(h)?
                        .checked_sub(delta)
                        .ok_or("record displacement out of bounds")?;
                    let field = match h {
                        Home::Input(id, _, at) => Home::Input(id, n, at + delta),
                        Home::Mutable(id, _, at) => Home::Mutable(id, n, at + delta),
                        Home::Buffer(id, _, at) => Home::Buffer(id, n, at + delta),
                        Home::Output(_, at) => Home::Output(n, at + delta),
                        _ => unreachable!(),
                    };
                    homes.insert(d.first_result(i), field);
                    continue;
                }
                // Array indices can arrive as explicit byte additions.
                // Keep the original capability and narrow the logical span.
                D::Binary {
                    opcode: O::Iadd,
                    args: [x, y],
                } if matches(x, 64)
                    && (matches!(
                        get(x)?,
                        Home::Data(_)
                            | Home::Fields(_)
                            | Home::Input(..)
                            | Home::Vector(..)
                            | Home::Mutable(..)
                            | Home::Buffer(..)
                            | Home::Output(..)
                    ) || matches!(
                        get(y)?,
                        Home::Data(_)
                            | Home::Fields(_)
                            | Home::Input(..)
                            | Home::Vector(..)
                            | Home::Mutable(..)
                            | Home::Buffer(..)
                            | Home::Output(..)
                    )) =>
                {
                    let (root, index) = match get(x)? {
                        h @ (Home::Data(_)
                        | Home::Fields(_)
                        | Home::Input(..)
                        | Home::Vector(..)
                        | Home::Mutable(..)
                        | Home::Buffer(..)
                        | Home::Output(..)) => (h, y),
                        _ => (get(y)?, x),
                    };
                    let root = match root {
                        Home::Data(id) | Home::Fields(id) => {
                            let slot =
                                *indexed_literals.get(&id).ok_or("invalid indexed literal")?;
                            let bytes = u32::try_from(data.local[&id].0.len())
                                .map_err(|_| "oversized literal")?;
                            literal(data, &mut a, &mut sites, id, 0);
                            a.plocal(10, slot);
                            a.pstore(0, 10, 0);
                            Home::Input(slot, bytes, 0)
                        }
                        h => h,
                    };
                    let n = if let Home::Vector(_, n, _) = root {
                        n
                    } else {
                        extent(root)?
                    };
                    let def = d
                        .value_def(d.resolve_aliases(index))
                        .inst()
                        .map(|i| &d.insts[i]);
                    let Some(D::UnaryImm {
                        opcode: O::Iconst,
                        imm,
                    }) = def
                    else {
                        let needle = records.needle(root);
                        let n = if needle { 4 } else { n };
                        if let (Some(lane), Home::Mutable(slot, _, 0)) = (data.drop_array, root) {
                            let layout = record::Layout::argument(lane, data)
                                .ok_or("missing drop element")?;
                            if let Some(D::BinaryImm64 {
                                opcode: O::ImulImm,
                                arg,
                                imm,
                            }) = def
                            {
                                if imm.bits() == i64::from(layout.size) && layout.size != 0 {
                                    load(&mut a, get(*arg)?, 12)?;
                                    compare_limit(&mut a, n / layout.size);
                                    guard_view(&mut a, Cond::Ult);
                                    let Home::Scalar(idx) = save(&mut a, &mut next, 12) else {
                                        unreachable!()
                                    };
                                    homes.insert(d.first_result(i), Home::DropElement(slot, idx));
                                    continue;
                                }
                            }
                        }
                        // The stack slot contains the object plus one alignment
                        // unit. Keep its padding outside the resulting view.
                        if let (Some(align), Home::Buffer(_, bytes, 0)) = (aligned_local(i), root) {
                            let size = bytes.checked_sub(align).ok_or("short aligned storage")?;
                            if size == 0 || records.contains(root) {
                                return Err("invalid aligned local".into());
                            }
                            load(&mut a, get(index)?, 12)?;
                            compare_limit(&mut a, align);
                            guard_view(&mut a, Cond::Ule);
                            result_address(&mut a, root, 0)?;
                            a.padd(0, 0, 12);
                            let slot = adjusted[&i];
                            a.plocal(10, slot);
                            a.pstore(0, 10, 0);
                            provenance.mark_local(slot);
                            homes.insert(d.first_result(i), Home::Mutable(slot, size, 0));
                            continue;
                        }
                        if records.contains(root) && !needle {
                            return Err("dynamic index into protected record".into());
                        }
                        let (slot, start, local, writable) = match root {
                            Home::Input(slot, _, off) => (slot, off, false, false),
                            Home::Mutable(slot, _, off) => (slot, off, false, true),
                            Home::Buffer(slot, _, off) => (slot, off, true, true),
                            Home::Output(_, off) => (1, off, false, true),
                            _ => return Err("dynamic format argument index".into()),
                        };
                        let writable = writable && !needle;
                        // Verify the source index as well as its byte product.
                        // A large index must not wrap back into the object.
                        let scaled = match def {
                            Some(D::BinaryImm64 {
                                opcode: O::ImulImm,
                                arg,
                                imm,
                            }) if imm.bits() > 1 => Some((*arg, imm.bits() as u64)),
                            Some(D::BinaryImm8 {
                                opcode: O::IshlImm,
                                arg,
                                imm,
                            }) => Some((*arg, 1u64 << (*imm & 63))),
                            _ => None,
                        };
                        if let Some((arg, scale)) = scaled {
                            load(&mut a, get(arg)?, 12)?;
                            compare_limit(&mut a, (u64::from(n) / scale) as u32);
                            guard_view(&mut a, Cond::Ule);
                        }
                        let Home::Scalar(displacement) = get(index)? else {
                            return Err("invalid aggregate displacement".into());
                        };
                        homes.insert(
                            d.first_result(i),
                            Home::Indexed {
                                slot,
                                local,
                                writable,
                                start,
                                bytes: n,
                                displacement,
                            },
                        );
                        continue;
                    };
                    let err = "invalid constant aggregate offset";
                    let delta = u32::try_from(imm.bits()).map_err(|_| err)?;
                    let remaining = n
                        .checked_sub(delta)
                        .ok_or("aggregate offset out of bounds")?;
                    let h = match root {
                        Home::Input(slot, _, off) => Home::Input(slot, remaining, off + delta),
                        Home::Output(_, off) => Home::Output(remaining, off + delta),
                        Home::Mutable(slot, _, off) => Home::Mutable(slot, remaining, off + delta),
                        Home::Vector(slot, _, off) if delta % 16 == 0 => {
                            Home::Vector(slot, remaining, off + delta)
                        }
                        Home::Vector(..) => return Err("unaligned format argument".into()),
                        Home::Buffer(slot, _, off) => Home::Buffer(slot, remaining, off + delta),
                        _ => unreachable!(),
                    };
                    homes.insert(d.first_result(i), h);
                    continue;
                }
                D::Binary {
                    opcode: O::Isub,
                    args: [x, y],
                } if data.record_distance.is_some()
                    && inputs.starts_with(&[x, y].map(|v| d.resolve_aliases(v)))
                    && matches!(f.layout.next_inst(i).map(|n| d.insts[n]),
                        Some(D::BinaryImm64 { opcode: O::UdivImm, arg, imm })
                            if arg == d.first_result(i) && imm.bits() == i64::from(data.record_distance.unwrap())) =>
                {
                    record_distance(&mut a, get(x)?, get(y)?, data.record_distance.unwrap())?;
                }
                D::Binary { opcode: O::Isub, args: [x, y] } if data.byte_distance
                    && matches!((get(x)?, get(y)?), (Home::Thin(..), Home::Thin(..))) =>
                {
                    endpoint_positions(&mut a, get(x)?, get(y)?)?;
                    a.sub(0, 0, 1);
                }
                D::Binary {
                    opcode: O::Isub,
                    args: [x, y],
                } if matches!(get(x)?, Home::Cursor(_)) => {
                    let (Home::Cursor(left), Home::Cursor(right)) = (get(x)?, get(y)?) else {
                        return Err("mismatched cursor subtraction".into());
                    };
                    if left.root != right.root {
                        return Err("unrelated protected cursors".into());
                    }
                    left.position(&mut a, 0)?;
                    right.position(&mut a, 1)?;
                    a.cmp(0, 1);
                    guard_view(&mut a, Cond::Uge);
                    a.sub(0, 0, 1);
                }
                // Constant index zero contributes no displacement. Keep the
                // table proof until the field projection selects its tags.
                D::Binary {
                    opcode: O::Iadd,
                    args: [x, y],
                } if sentinel(y, 0)
                    && matches!(get(x)?,
                    Home::Thin(root, 0, false) | Home::Opaque(root, false)
                        if provenance.facts(root).array.is_some()) =>
                {
                    let (Home::Thin(root, ..) | Home::Opaque(root, _)) = get(x)? else {
                        unreachable!()
                    };
                    homes.insert(d.first_result(i), Home::Thin(root, 0, false));
                    continue;
                }
                D::Binary {
                    opcode: op @ (O::Iadd | O::Isub),
                    args: [x, y],
                } if matches!(get(x)?, Home::Raw(_) | Home::Thin(..))
                    && matches!(get(y)?, Home::Scalar(_))
                    && matches(y, 64) =>
                {
                    let mut view = match get(x)? {
                        Home::Raw(v) => v,
                        Home::Thin(root, _, mutable) => {
                            let length = if let Some(&slot) = loop_limits.get(&root) {
                                slot
                            } else {
                                alu::constant(&mut a, 3, i64::MAX);
                                let Home::Scalar(length) = save(&mut a, &mut next, 3) else {
                                    unreachable!()
                                };
                                length
                            };
                            View {
                                root,
                                mutable,
                                length,
                                offset: None,
                            }
                        }
                        _ => unreachable!(),
                    };
                    view.position(&mut a, 0)?;
                    load(&mut a, get(y)?, 1)?;
                    if op == O::Iadd {
                        a.add(0, 0, 1)
                    } else {
                        a.sub(0, 0, 1)
                    }
                    let Home::Scalar(pos) = save(&mut a, &mut next, 0) else {
                        unreachable!()
                    };
                    view.offset = Some(pos);
                    homes.insert(d.first_result(i), Home::Raw(view));
                    continue;
                }
                D::Binary {
                    opcode: op @ (O::Iadd | O::Isub),
                    args: [x, y],
                } if matches(x, 64)
                    && (matches!(
                        get(x)?,
                        Home::Slice(_) | Home::Cursor(_) | Home::PtrCursor(_) | Home::PartCursor(_)
                    ) || matches!(
                        get(y)?,
                        Home::Slice(_) | Home::Cursor(_) | Home::PtrCursor(_) | Home::PartCursor(_)
                    )) =>
                {
                    if let (O::Isub, Home::Slice(left), Home::Slice(right))
                    | (O::Isub, Home::PartCursor(left), Home::PartCursor(right))
                    | (O::Isub, Home::PtrCursor(left), Home::PtrCursor(right)) =
                        (op, get(x)?, get(y)?)
                    {
                        if left.root != right.root {
                            return Err("unrelated protected pointer subtraction".into());
                        }
                        // offset_from uses cursor displacements, never raw addresses.
                        left.position(&mut a, 0)?;
                        right.position(&mut a, 1)?;
                        a.sub(0, 0, 1);
                        homes.insert(d.first_result(i), save(&mut a, &mut next, 0));
                        continue;
                    }
                    let (view, delta) = match (get(x)?, get(y)?) {
                        (
                            Home::Slice(v)
                            | Home::Cursor(v)
                            | Home::PtrCursor(v)
                            | Home::PartCursor(v),
                            n,
                        ) => (v, n),
                        (
                            n,
                            Home::Slice(v)
                            | Home::Cursor(v)
                            | Home::PtrCursor(v)
                            | Home::PartCursor(v),
                        ) if op == O::Iadd => (v, n),
                        _ => return Err("invalid slice arithmetic".into()),
                    };
                    // Check before scaling the index. A wrapping product
                    // must not turn an invalid element into offset zero.
                    let offset = if matches!(
                        get(x)?,
                        Home::Slice(_) | Home::Cursor(_) | Home::PtrCursor(_) | Home::PartCursor(_)
                    ) {
                        y
                    } else {
                        x
                    };
                    if let Some(def) = d.value_def(d.resolve_aliases(offset)).inst() {
                        if let D::BinaryImm64 {
                            opcode: O::ImulImm,
                            arg,
                            imm,
                        } = d.insts[def]
                        {
                            if imm.bits() > 1 && !matches!(returns_abi, Returns::NonNullStep(_)) {
                                load(&mut a, get(arg)?, 0)?;
                                alu::constant(&mut a, 1, i64::MAX / imm.bits());
                                a.cmp(0, 1);
                                guard_view(&mut a, Cond::Ule);
                            }
                        }
                    }
                    load(&mut a, delta, 1)?;
                    // An inlined indexed borrow must stop at the live end,
                    // even when next_back left a larger backing allocation.
                    let mut view = view;
                    if op == O::Iadd {
                        if let Some((end, _)) = records.front_limit(view) {
                            a.cmpi(1, 0);
                            guard_view(&mut a, Cond::Ge);
                            view.length = end;
                        }
                    }
                    let h = view.advance(&mut a, &mut next, op == O::Isub)?;
                    let h = protect_cursor(&mut a, h, get(x)?, Some(get(y)?), cursor_width)?;
                    homes.insert(d.first_result(i), h);
                    continue;
                }
                D::BinaryImm64 {
                    opcode: O::IaddImm,
                    arg,
                    imm,
                } if matches!(
                    get(arg)?,
                    Home::Slice(_) | Home::Cursor(_) | Home::PtrCursor(_) | Home::PartCursor(_)
                ) =>
                {
                    let (Home::Slice(view)
                    | Home::Cursor(view)
                    | Home::PtrCursor(view)
                    | Home::PartCursor(view)) = get(arg)?
                    else {
                        unreachable!()
                    };
                    alu::constant(&mut a, 1, imm.bits());
                    let h = view.advance(&mut a, &mut next, false)?;
                    let h = protect_cursor(&mut a, h, get(arg)?, None, cursor_width)?;
                    homes.insert(d.first_result(i), h);
                    continue;
                }
                D::Binary {
                    opcode: O::Isub,
                    args: [x, y],
                } if matches(x, 128) => {
                    load_wide(&mut a, get(x)?, 0)?;
                    load_wide(&mut a, get(y)?, 2)?;
                    a.sub(1, 1, 3);
                    // Borrow from the high word iff x.lo < y.lo.
                    a.cmp(0, 2);
                    a.bcc(Cond::Uge, 2);
                    a.subi(1, 1, 1);
                    a.sub(0, 0, 2);
                    homes.insert(d.first_result(i), save_wide(&mut a, &mut next, 0));
                    continue;
                }
                D::Binary {
                    opcode: O::Iadd,
                    args: [x, y],
                } if matches(x, 128) => {
                    load_wide(&mut a, get(x)?, 0)?;
                    load_wide(&mut a, get(y)?, 2)?;
                    a.add(0, 0, 2);
                    a.add(1, 1, 3);
                    // Low-word wrap iff the unsigned sum is below y.lo.
                    a.cmp(0, 2);
                    a.bcc(Cond::Uge, 2);
                    a.addi(1, 1, 1);
                    homes.insert(d.first_result(i), save_wide(&mut a, &mut next, 0));
                    continue;
                }
                D::Binary {
                    opcode: op @ (O::Band | O::Bor | O::Bxor),
                    args: [x, y],
                } if matches(x, 128) => {
                    load_wide(&mut a, get(x)?, 0)?;
                    load_wide(&mut a, get(y)?, 2)?;
                    for r in 0..2 {
                        match op {
                            O::Band => a.and(r, r, r + 2),
                            O::Bor => a.or(r, r, r + 2),
                            _ => a.xor(r, r, r + 2),
                        }
                    }
                    homes.insert(d.first_result(i), save_wide(&mut a, &mut next, 0));
                    continue;
                }
                // PAT compares complete tagged values. Cranelift expresses
                // the success result as (observed == expected).
                D::IntCompare {
                    cond: cranelift_codegen::ir::condcodes::IntCC::Equal,
                    args: [x, y],
                    ..
                } if cas_flags.contains_key(&(d.resolve_aliases(x), d.resolve_aliases(y))) => {
                    load(
                        &mut a,
                        cas_flags[&(d.resolve_aliases(x), d.resolve_aliases(y))],
                        0,
                    )?;
                }
                D::IntCompare {
                    cond, args: [x, y], ..
                } if matches(x, 128) => {
                    use cranelift_codegen::ir::condcodes::IntCC::*;
                    load_wide(&mut a, get(x)?, 0)?;
                    load_wide(&mut a, get(y)?, 2)?;
                    // Order unequal high words by the requested signedness.
                    // Low words are always unsigned when the high words tie.
                    a.cmp(1, 3);
                    let low = a.here();
                    a.bcc(Cond::Eq, 0);
                    a.mov(0, 1);
                    a.mov(1, 3);
                    alu::compare(&mut a, cond, 64);
                    let end = a.here();
                    a.bcc(Cond::Al, 0);
                    let here = a.here();
                    patch(&mut a, low, Cond::Eq, here)?;
                    a.mov(1, 2);
                    alu::compare(
                        &mut a,
                        match cond {
                            SignedLessThan => UnsignedLessThan,
                            SignedLessThanOrEqual => UnsignedLessThanOrEqual,
                            SignedGreaterThan => UnsignedGreaterThan,
                            SignedGreaterThanOrEqual => UnsignedGreaterThanOrEqual,
                            other => other,
                        },
                        64,
                    );
                    let here = a.here();
                    patch(&mut a, end, Cond::Al, here)?;
                }
                D::IntCompare {
                    cond, args: [x, y], ..
                } => {
                    use cranelift_codegen::ir::condcodes::IntCC;
                    // Optimized null checks materialize zero as a separate
                    // operand. Only equality with that exact constant can
                    // inspect the authenticated pair as a null predicate.
                    let pointer_slot = |v| match v {
                        Home::Thin(id, ..) | Home::Opaque(id, false) => Some(id),
                        _ => None,
                    };
                    let null_test = |ptr, zero| {
                        let h = get(ptr).ok()?;
                        let pair =
                            cursor(h).or_else(|| pointer_slot(h).map(|slot| (slot, None)))?;
                        let inst = d.value_def(d.resolve_aliases(zero)).inst()?;
                        matches!(d.insts[inst], D::UnaryImm { opcode: O::Iconst, imm } if imm.bits() == 0)
                            .then_some(pair)
                    };
                    if let Some((slot, pos)) = null_test(x, y)
                        .or_else(|| null_test(y, x))
                        .filter(|_| matches!(cond, IntCC::Equal | IntCC::NotEqual))
                    {
                        // A null cursor has neither a tagged root nor a
                        // displacement. Keep the predicate local to equality.
                        pointer_truth(&mut a, slot);
                        if let Some(offset) = pos {
                            load(&mut a, Home::Scalar(offset), 1)?;
                            a.or(0, 0, 1);
                        }
                        a.movi(1, 0);
                    } else if let Some((left,right)) = pointer_slot(get(x)?).zip(pointer_slot(get(y)?)).filter(|_| {
                        matches!(cond, IntCC::Equal | IntCC::NotEqual)
                            || (matches!(cond, IntCC::UnsignedLessThan | IntCC::UnsignedLessThanOrEqual | IntCC::UnsignedGreaterThan | IntCC::UnsignedGreaterThanOrEqual)
                                && matches!((get(x),get(y)),(Ok(Home::Opaque(_,false)),Ok(Home::Opaque(_,false)))))
                    }) {
                        // A cursor with a logical extent still follows the
                        // common-root comparison path below.
                        if left == right {
                            a.movi(0, 0);
                            a.movi(1, 0);
                        } else {
                            query_base(&mut a, left);
                            a.mov(6, 0);
                            query_base(&mut a, right);
                            a.mov(1, 0);
                            a.mov(0, 6);
                        }
                    } else if cond == IntCC::UnsignedGreaterThan && matches!(get(y)?,Home::Cursor(_))
                        && d.value_def(d.resolve_aliases(x)).inst().is_some_and(|k| matches!(d.insts[k],
                            D::Binary {opcode: O::Isub, args: [left, _]} if d.resolve_aliases(left)==d.resolve_aliases(y))) {
                        // The same-root subtraction has already checked left >= right.
                        // Its nonnegative distance cannot exceed the left position.
                        load(&mut a, get(x)?, 0)?;
                        let Home::Cursor(left) = get(y)? else {unreachable!()};
                        left.position(&mut a, 1)?;
                    } else if let (Some((left, xpos)), Some((right, ypos))) =
                        (cursor(get(x)?), cursor(get(y)?))
                    {
                        if left == right {
                            compare_positions(&mut a, left, xpos, ypos)?;
                        } else if data.insertion && cond==IntCC::Equal && bare_roots.contains(&left) && bare_roots.contains(&right){
                            query_base(&mut a,left);a.mov(6,0);
                            query_base(&mut a,right);a.mov(1,0);a.mov(0,6);
                            if let Some(slot)=xpos{load(&mut a,Home::Scalar(slot),12)?;a.add(0,0,12);}
                            if let Some(slot)=ypos{load(&mut a,Home::Scalar(slot),12)?;a.add(1,1,12);}
                        } else if data.search_endpoints {
                            endpoint_positions(&mut a, get(x)?, get(y)?)?;
                        } else {
                            return Err("unrelated protected pointer comparison".into());
                        }
                    } else if let (Home::PartCursor(left), Home::PartCursor(right))
                    | (Home::PtrCursor(left), Home::PtrCursor(right))
                    | (Home::Cursor(left), Home::Cursor(right)) = (get(x)?, get(y)?)
                    {
                        if left.root != right.root {
                            return Err("unrelated protected pointer comparison".into());
                        }
                        left.position(&mut a, 0)?;
                        right.position(&mut a, 1)?;
                    } else {
                        let lhs=records.integer_word(&mut a,get(x)?,d.value_type(x).bits())?;
                        let rhs=records.integer_word(&mut a,get(y)?,d.value_type(y).bits())?;
                        load(&mut a, lhs, 0)?;
                        load(&mut a, rhs, 1)?;
                    }
                    alu::compare(&mut a, cond, d.value_type(x).bits());
                }
                // Signed x < 0 depends only on the upper limb.
                D::IntCompareImm {
                    cond: cranelift_codegen::ir::condcodes::IntCC::SignedLessThan,
                    arg,
                    imm,
                    ..
                } if matches(arg, 128) && imm.bits() == 0 => {
                    load_wide(&mut a, get(arg)?, 0)?;
                    a.movi(2, 63);
                    a.shr(0, 1, 2);
                }
                D::IntCompareImm { cond, arg, imm, .. }
                    if matches!(get(arg)?, Home::ArgumentField(_, false)) =>
                {
                    use cranelift_codegen::ir::condcodes::IntCC;
                    if imm.bits() != 0 || !matches!(cond, IntCC::Equal | IntCC::NotEqual) {
                        return Err("invalid argument niche comparison".into());
                    }
                    let Home::ArgumentField(slot, _) = get(arg)? else {
                        unreachable!()
                    };
                    argument_niche(&mut a, slot)?;
                    a.movi(1, 0);
                    alu::compare(&mut a, cond, 64);
                }
                D::IntCompareImm { cond, arg, imm, .. }
                    if matches!(get(arg)?, Home::MaybeTemplate(..)) =>
                {
                    let Home::MaybeTemplate(_, tag) = get(arg)? else {
                        unreachable!()
                    };
                    use cranelift_codegen::ir::condcodes::IntCC;
                    if imm.bits() != 0 || !matches!(cond, IntCC::Equal | IntCC::NotEqual) {
                        return Err("invalid template niche comparison".into());
                    }
                    load(&mut a, Home::Scalar(tag), 0)?;
                    a.movi(1, NO_TEMPLATE);
                    alu::compare(&mut a, cond, 64);
                }
                D::IntCompareImm { cond, arg, imm, .. }
                    if matches!(
                        get(arg)?,
                        Home::Optional { .. }
                            | Home::OptionalLocation(..)
                            | Home::NullableView(..)
                            | Home::MaybeCursor(_, _, _)
                    ) =>
                {
                    use cranelift_codegen::ir::condcodes::IntCC;
                    if imm.bits() != 0 || !matches!(cond, IntCC::Equal | IntCC::NotEqual) {
                        return Err("invalid optional reference comparison".into());
                    }
                    let (Home::Optional { present, .. }
                    | Home::OptionalLocation(_, present)
                    | Home::NullableView(_, present)
                    | Home::MaybeCursor(View { offset: None, .. }, present, _)) = get(arg)?
                    else {
                        return Err("invalid iterator niche".into());
                    };
                    load(&mut a, Home::Scalar(present), 0)?;
                    a.movi(1, 0);
                    alu::compare(&mut a, cond, 64);
                }
                D::IntCompareImm { cond, arg, imm, .. } => {
                    use cranelift_codegen::ir::condcodes::IntCC;
                    match get(arg)? {
                        Home::Opaque(slot, false) | Home::DynData(slot, _)
                            if imm.bits() == 0
                                && matches!(cond, IntCC::Equal | IntCC::NotEqual) =>
                        {
                            pointer_truth(&mut a, slot)
                        }
                        Home::Thin(slot, ..)
                            if imm.bits() == 0
                                && matches!(cond, IntCC::Equal | IntCC::NotEqual) =>
                        {
                            pointer_truth(&mut a, slot)
                        }
                        h => {
                            let word=records.integer_word(&mut a,h,d.value_type(arg).bits())?;
                            load(&mut a,word,0)?;
                        }
                    }
                    alu::constant(&mut a, 1, imm.bits());
                    alu::compare(&mut a, cond, d.value_type(arg).bits());
                }
                D::Binary {
                    opcode: op @ (O::Rotl | O::Rotr | O::Ishl | O::Ushr | O::Sshr),
                    args: [x, y],
                } if matches(x, 128) => {
                    load_wide(&mut a, get(x)?, 0)?;
                    // CLIF permits i128 counts. Only the low seven bits participate.
                    match get(y)? {
                        Home::Wide(lo, _) => load(&mut a, Home::Scalar(lo), 2)?,
                        count => load(&mut a, count, 2)?,
                    }
                    alu::shift128(&mut a, op)?;
                    homes.insert(d.first_result(i), save_wide(&mut a, &mut next, 0));
                    continue;
                }
                D::BinaryImm8 {
                    opcode: op @ (O::RotlImm | O::RotrImm | O::IshlImm | O::UshrImm | O::SshrImm),
                    arg,
                    imm,
                } if matches(arg, 128) => {
                    load_wide(&mut a, get(arg)?, 0)?;
                    a.movi(2, imm as i32);
                    alu::shift128(&mut a, op)?;
                    homes.insert(d.first_result(i), save_wide(&mut a, &mut next, 0));
                    continue;
                }
                D::Binary {
                    opcode,
                    args: [x, _],
                } if d.value_type(x).is_float() => {
                    return Err(format!(
                        "unsupported software floating-point opcode {opcode}"
                    ));
                }
                D::BinaryImm64 { opcode: O::IaddImm, arg, imm }
                    if matches!(get(arg),Ok(Home::Optional{bytes:1..,..})) =>
                {
                    let Home::Optional {slot, bytes, mutable, ..} = get(arg)? else { unreachable!() };
                    let at = u32::try_from(imm.bits()).ok().filter(|&at| at<=bytes)
                        .ok_or("optional projection outside referent")?;
                    optional_borrow(&mut a,get(arg)?,mutable)?;
                    let view = if mutable { Home::Mutable(slot,bytes-at,at) } else { Home::Input(slot,bytes-at,at) };
                    homes.insert(d.first_result(i),view);
                    continue;
                }
                D::Binary {opcode:O::Iadd,args:[ptr,delta]}
                    if matches!(get(ptr),Ok(Home::Optional{bytes:1..,..})) && matches!(get(delta),Ok(Home::Scalar(_))) => {
                    let Home::Optional{slot,bytes,mutable,..}=get(ptr)? else {unreachable!()};
                    let Home::Scalar(displacement)=get(delta)? else {unreachable!()};
                    optional_borrow(&mut a,get(ptr)?,mutable)?;
                    homes.insert(d.first_result(i),Home::Indexed{slot,local:false,writable:mutable,start:0,bytes,displacement});
                    continue;
                }
                D::Binary{opcode:O::Iadd,args:[x,y]} if matches!(get(x),Ok(Home::Opaque(slot,false)) if records.byte_snapshots.contains_key(&slot)) => {
                    let Home::Slice(view)=records.byte_view(&mut a,get(x)?)? else{unreachable!()};
                    load(&mut a,get(y)?,1)?;
                    let h=view.advance(&mut a,&mut next,false)?;
                    homes.insert(d.first_result(i),h);
                    continue;
                }
                D::Binary {opcode:O::Bor,args:[x,y]} if data.address_or && inputs.len()==2
                    && d.resolve_aliases(y)==inputs[1] && matches!(get(y)?,Home::Opaque(_,false)) =>
                {
                    let Home::Opaque(slot,false)=get(y)? else {unreachable!()};
                    query_base(&mut a,slot);
                    load(&mut a,get(x)?,1)?;
                    a.or(0,1,0);
                }
                D::Binary {opcode: O::Urem, args: [x,y]}
                    if matches!(get(x)?,Home::Thin(_,1,false)) && matches!(get(y)?, Home::Scalar(_)) =>
                {
                    let Some(k)=source(y) else {return Err("unknown alignment divisor".into())};
                    let D::UnaryImm{opcode:O::Iconst,imm}=d.insts[k] else {return Err("nonconstant alignment divisor".into())};
                    let Home::Thin(root,..)=get(x)? else { unreachable!() };
                    alignment(&mut a,Home::Opaque(root,false),imm.bits().checked_sub(1).ok_or("invalid alignment divisor")?)?;
                }
                D::Binary {opcode: O::Isub, args:[x,y]}
                    if matches!(get(x)?, Home::Thin(..)|Home::Opaque(_,false))
                        && matches!(get(y)?, Home::Thin(..)|Home::Opaque(_,false))
                        && f.layout.next_inst(i).is_some_and(|next|matches!(d.insts[next],D::BinaryImm64{opcode:O::SdivImm,arg,..} if arg==d.first_result(i))) =>
                {
                    let as_endpoint=|h|if let Home::Opaque(slot,false)=h { Home::Thin(slot,0,false) }else{h};
                    endpoint_positions(&mut a,as_endpoint(get(x)?),as_endpoint(get(y)?))?;
                    a.sub(0,0,1);
                }
                D::BinaryImm64 {
                    opcode: O::IaddImm,
                    arg,
                    ..
                }
                | D::Binary {
                    opcode: O::Iadd | O::Isub,
                    args: [arg, _],
                } if adjusted.contains_key(&i)
                    && !matches!(get(arg)?,Home::Opaque(slot,false) if records.has_integer(slot))
                    && (matches!(get(arg)?, Home::Opaque(_, false))
                        || (matches!(get(arg)?, Home::Thin(..))
                            && matches!(d.insts[i], D::BinaryImm64 { .. }))) =>
                {
                    if let Some(fields) = data.node_init_fields {
                        let D::BinaryImm64 { imm, .. } = d.insts[i] else {
                            return Err("dynamic node field".into());
                        };
                        if get(arg)? != get(inputs[0])? || !fields.iter().any(|&off| i64::from(off) == imm.bits()) {
                            return Err("invalid node field".into());
                        }
                        // No byte offset into the two-address descriptor is a Rust field.
                        // Resolve this projection only at the checked write below.
                        homes.insert(d.first_result(i), get(arg)?);
                        continue;
                    }
                    // Adjust the protected pair itself. Never expose its
                    // address as a scalar or forget a local origin.
                    let (Home::Opaque(root, false) | Home::Thin(root, ..)) = get(arg)? else {
                        unreachable!()
                    };
                    match d.insts[i] {
                        D::BinaryImm64 { imm, .. } => alu::constant(&mut a, 12, imm.bits()),
                        D::Binary {
                            opcode,
                            args: [_, delta],
                        } => {
                            load(&mut a, get(delta)?, 12)?;
                            if opcode == O::Isub {
                                a.movi(8, 0);
                                a.sub(12, 8, 12);
                            }
                        }
                        _ => unreachable!(),
                    }
                    let slot = adjusted[&i];
                    // Check the original index before scaling. The saved span
                    // includes all sidecars, so physical multiplication fits.
                    if let Some((layout, count, width)) = boxed_slices.get(&root) {
                        if let D::Binary { opcode: O::Iadd, args: [_, delta] } = d.insts[i] {
                            if let Some(D::BinaryImm64 { opcode: O::ImulImm, arg: idx, imm }) =
                                d.value_def(d.resolve_aliases(delta)).inst().map(|op| d.insts[op])
                            {
                                if imm.bits() == i64::from(layout.size) {
                                    load(&mut a, get(idx)?, 8)?;
                                    load(&mut a, *count, 0)?;
                                    a.cmp(8, 0);
                                    guard_view(&mut a, Cond::Ult);
                                    alu::constant(&mut a, 10, i64::from(layout.physical()));
                                    a.mul(12, 8, 10);
                                    records.leading_slices.insert(slot, *width);
                                    records.layouts.insert(slot, layout.clone());
                                    provenance.bind(slot, Home::Input(slot, layout.size, 0));
                                }
                            }
                        }
                    }
                    if let Some((k, element)) = data.pointer_table_range.filter(|(_, e)| e.size() != e.stride()) {
                        if d.resolve_aliases(arg) != inputs[k] {
                            return Err("invalid tag table adjustment".into());
                        }
                        // Convert only an exact logical element displacement.
                        // The physical range was checked before the multiplication.
                        a.movi(10, element.size() as i32);
                        a.udiv(8, 12, 10);
                        a.mul(10, 8, 10);
                        a.cmp(10, 12);
                        guard_view(&mut a, Cond::Eq);
                        a.movi(10, element.stride() as i32);
                        a.mul(12, 8, 10);
                    }
                    if let Some((layout, count)) = &drop_slice {
                        if get(arg)? != get(inputs[0])?
                            || !matches!(
                                d.insts[i],
                                D::Binary {
                                    opcode: O::Iadd,
                                    ..
                                }
                            )
                        {
                            return Err("invalid drop slice base".into());
                        }
                        // The CLIF offset uses size_of::<T>(). Each protected
                        // element has its own tag cells after the payload.
                        alu::constant(&mut a, 10, i64::from(layout.size));
                        a.udiv(8, 12, 10);
                        a.mul(10, 8, 10);
                        a.cmp(10, 12);
                        guard_view(&mut a, Cond::Eq);
                        load(&mut a, *count, 0)?;
                        a.cmp(8, 0);
                        guard_view(&mut a, Cond::Ult);
                        alu::constant(&mut a, 10, i64::from(layout.physical()));
                        a.mul(12, 8, 10);
                        records.layouts.insert(slot, layout.clone());
                        provenance.bind(slot, Home::Mutable(slot, layout.size, 0));
                    }
                    a.plocal(10, root);
                    a.pload(0, 10, 0);
                    a.padd(0, 0, 12);
                    a.plocal(10, slot);
                    a.pstore(0, 10, 0);
                    let delta = match d.insts[i] {
                        D::BinaryImm64 { imm, .. } => u32::try_from(imm.bits()).ok(),
                        _ => None,
                    };
                    if let Some(array) = owned_arrays.get(&root).copied() {
                        let delta = delta.or_else(|| {
                            let D::Binary {
                                opcode: O::Iadd,
                                args: [_, v],
                            } = d.insts[i]
                            else {
                                return None;
                            };
                            let D::UnaryImm {
                                opcode: O::Iconst,
                                imm,
                            } = d.insts[d.value_def(d.resolve_aliases(v)).inst()?]
                            else {
                                return None;
                            };
                            u32::try_from(imm.bits()).ok()
                        });
                        if let Some(view) = delta.and_then(|n| array.project(n)) {
                            owned_arrays.insert(slot, view);
                        }
                    }
                    if data.drop_root.is_some() {
                        drop_bases.insert(slot, (root, delta));
                    }
                    if let Some(&(id, base, off)) = shared_origins.get(&root) {
                        if let Some(at) = delta.and_then(|d| off.checked_add(d)) {
                            shared_origins.insert(slot, (id, base, at));
                        }
                    }
                    provenance.project(root, slot, delta);
                    if let (Some(off),Some(&Home::Input(base,n,0)))=(delta,provenance.guarded_records.get(&root)) {
                        if let Some(field) = pair_types.get(&base)
                            .and_then(|&t| data.pair_fields.get(&(t, off)))
                        {
                            if off + 8 <= n && records.numeric_region(Home::Input(base, n-off, off), 8) {
                                pair_fields.insert(slot, (base, *field));
                            }
                        }
                        if off<n && records.layouts.get(&base).is_some_and(|l|l.shared_projection(off as i32,8)==Some((off as i32,Scalar::Int(8,false)))) {
                            pointer_truth(&mut a,root);
                            a.cmpi(0,0);
                            guard_view(&mut a,Cond::Ne);
                            provenance.bind(slot,Home::Input(base,n-off,off));
                            provenance.slot(slot).readable=true;
                        }
                    }
                    if let (Some(off),Some(&Home::Mutable(base,n,0)))=(delta,provenance.guarded_records.get(&root)){
                        if off==4 && n==8 && records.layouts.get(&base).is_some_and(|l|l.fields==[(0,Scalar::Int(32,false)),(4,Scalar::Int(32,false))]){
                            pointer_truth(&mut a,root);a.cmpi(0,0);guard_view(&mut a,Cond::Ne);
                            provenance.bind(slot,Home::Mutable(base,n-off,off));
                        }
                    }
                    let home = if let Home::Thin(_, _, write) = get(arg)? {
                        Home::Thin(slot, 0, write)
                    } else {
                        Home::Opaque(slot, false)
                    };
                    homes.insert(d.first_result(i), home);
                    continue;
                }
                D::Binary {
                    opcode,
                    args: [x, y],
                } => {
                    let lhs=records.integer_word(&mut a,get(x)?,d.value_type(x).bits())?;
                    let rhs=records.integer_word(&mut a,get(y)?,d.value_type(y).bits())?;
                    load(&mut a,lhs,0)?;
                    load(&mut a,rhs,1)?;
                    alu::binary(&mut a, opcode, d.value_type(x).bits())?;
                }
                D::BinaryImm64 { opcode, arg, imm } => {
                    load(&mut a, get(arg)?, 0)?;
                    alu::constant(&mut a, 1, imm.bits());
                    alu::binary(&mut a, opcode, d.value_type(arg).bits())?;
                }
                D::BinaryImm8 { opcode, arg, imm } => {
                    load(&mut a, get(arg)?, 0)?;
                    a.movi(1, imm as i32);
                    alu::binary(&mut a, opcode, d.value_type(arg).bits())?;
                }
                D::Ternary {
                    opcode: O::Select,
                    args: [p, t, e],
                } => {
                    load(&mut a, get(t)?, 0)?;
                    load(&mut a, get(p)?, 1)?;
                    extend(&mut a, 1, d.value_type(p).bits(), false);
                    a.cmpi(1, 0);
                    a.bcc(Cond::Ne, 3);
                    load(&mut a, get(e)?, 0)?;
                }
                D::Unary {
                    opcode: O::Ineg,
                    arg,
                } if matches(arg, 128) => {
                    // Subtract both limbs from zero, borrowing iff low != 0.
                    load_wide(&mut a, get(arg)?, 0)?;
                    a.movi(2, 0);
                    a.sub(0, 2, 0);
                    a.sub(1, 2, 1);
                    a.cmpi(0, 0);
                    a.bcc(Cond::Eq, 2);
                    a.subi(1, 1, 1);
                    homes.insert(d.first_result(i), save_wide(&mut a, &mut next, 0));
                    continue;
                }
                D::Unary {
                    opcode: O::Bnot,
                    arg,
                } if matches(arg, 128) => {
                    load_wide(&mut a, get(arg)?, 0)?;
                    a.movi(2, -1);
                    a.sub(0, 2, 0);
                    a.sub(1, 2, 1);
                    homes.insert(d.first_result(i), save_wide(&mut a, &mut next, 0));
                    continue;
                }
                D::Unary {
                    opcode: op @ (O::Ineg | O::Bnot),
                    arg,
                } => {
                    load(&mut a, get(arg)?, 0)?;
                    a.movi(1, if op == O::Ineg { 0 } else { -1 });
                    a.sub(0, 1, 0);
                    extend(&mut a, 0, d.value_type(arg).bits(), false);
                }
                D::Unary {
                    opcode: O::Ireduce,
                    arg,
                } if matches(arg, 128) => {
                    load_wide(&mut a, get(arg)?, 0)?;
                    extend(&mut a, 0, d.value_type(d.first_result(i)).bits(), false);
                }
                D::Unary {
                    opcode: op @ (O::Uextend | O::Sextend),
                    arg,
                } if matches(d.first_result(i), 128) => {
                    load(&mut a, get(arg)?, 0)?;
                    extend(&mut a, 0, d.value_type(arg).bits(), op == O::Sextend);
                    if op == O::Sextend {
                        a.movi(2, 63);
                        a.asr(1, 0, 2);
                    } else {
                        a.movi(1, 0);
                    }
                    homes.insert(d.first_result(i), save_wide(&mut a, &mut next, 0));
                    continue;
                }
                D::Unary {
                    opcode: op @ (O::Ireduce | O::Uextend | O::Sextend),
                    arg,
                } => {
                    let value=records.integer_word(&mut a,get(arg)?,d.value_type(arg).bits())?;
                    load(&mut a,value,0)?;
                    let bits = d
                        .value_type(arg)
                        .bits()
                        .min(d.value_type(d.first_result(i)).bits());
                    extend(&mut a, 0, bits, op == O::Sextend);
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap() && matches!(get(arg)?, Home::IncomingVector(_, 16)) => {
                    let Home::IncomingVector(slot, _) = get(arg)? else {
                        unreachable!()
                    };
                    let v = d.first_result(i);
                    match (i32::from(offset), d.value_type(v)) {
                        (off @ (0 | 8), types::I64) => {
                            homes.insert(v, Home::ArgumentField(slot, off == 8));
                            continue;
                        }
                        (8, types::I16) => {
                            // The same lane holds a callable on the placeholder path.
                            argument_niche(&mut a, slot)?;
                            a.cmpi(0, 0);
                            guard_view(&mut a, Cond::Eq);
                            a.movi(12, 16);
                            a.padd(8, 8, 12);
                            a.pread(0, 8, 2);
                        }
                        _ => return Err("invalid argument field".into()),
                    }
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap() && matches!(get(arg)?, Home::Vector(..)) => {
                    let off = i32::from(offset);
                    let n = vector_address(&mut a, get(arg)?, 8)?;
                    if !matches(d.first_result(i), 64)
                        || off < 0
                        || off % 8 != 0
                        || off as u32 + 8 > n
                    {
                        return Err("invalid placeholder load".into());
                    }
                    if off == 0 && n >= 16 {
                        if let Some(dst) = argument_copy(f, i, arg) {
                            if let h @ Home::Vector(_, 16.., _) = get(dst)? {
                                vector_address(&mut a, h, 6)?;
                                copy_argument(&mut a)?;
                                insts.nth(2);
                                continue;
                            }
                        }
                    }
                    a.pload(0, 8, off * 2);
                    let slot = field_slots[&i];
                    a.plocal(10, slot);
                    a.pstore(0, 10, 0);
                    homes.insert(d.first_result(i), Home::Field(slot, off % 16 == 8));
                    continue;
                }
                D::Store {
                    opcode: O::Store, args: [value, ptr], offset, flags,
                } if data.parent_store && flags.notrap() && i32::from(offset) == 0
                    && matches(value, 64) && get(ptr)? == get(inputs[0])?
                    && get(value)? == get(inputs[1])? =>
                {
                    let (Home::Opaque(dst, false), Home::Opaque(src, false)) = (get(ptr)?, get(value)?) else {
                        return Err("invalid parent write".into());
                    };
                    a.plocal(10, src);
                    a.pload(0, 10, 0);
                    a.plocal(10, dst);
                    a.pload(8, 10, 0);
                    a.pstore(0, 8, 0);
                    continue;
                }
                // Small Box constructors use field stores in place of memcpy.
                // Only the exact exchange_malloc result has the extended storage.
                D::Store { opcode: O::Store, args:[value,ptr], offset,flags }
                    if flags.notrap() && data.box_allocation.is_some()
                        && matches!(get(ptr)?,Home::Thin(id,0,false) if box_destination.is_some_and(|(slot,_)|slot==id)) =>
                {
                    let (slot,size) = box_destination.unwrap();
                    if let Home::Scalar(s)=get(value)? {
                        if let Some(D::StackLoad{opcode:O::StackLoad,stack_slot,offset})=d.value_def(d.resolve_aliases(value)).inst().map(|i|d.insts[i]){
                            if definitions.get(&(stack_slot,i32::from(offset))).copied().flatten().is_some_and(|v|sentinel(v,0)){
                                records.null_constants.insert(s);
                            }
                        }
                    }
                    records.write(data,&mut a, Home::Mutable(slot,size,0),offset.into(),d.value_type(value).bits(),get(value)?)?;
                    continue;
                }
                // The first member has no address addition. Require the exact
                // mutable pair contract and check its null niche at use.
                D::Store {opcode:O::Store,args:[value,ptr],offset,flags}
                    if flags.notrap() && i32::from(offset)==0 && d.value_type(value)==types::I32
                    && matches!(get(ptr)?,Home::Opaque(id,false) if matches!(provenance.guarded_records.get(&id),Some(Home::Mutable(_,8,0))) && records.layouts.get(&id).is_some_and(|l|l.fields==[(0,Scalar::Int(32,false)),(4,Scalar::Int(32,false))]))=>{
                    let Home::Opaque(id,false)=get(ptr)? else{unreachable!()};
                    pointer_truth(&mut a,id);a.cmpi(0,0);guard_view(&mut a,Cond::Ne);
                    records.write(data,&mut a,provenance.guarded_records[&id],0,32,get(value)?)?;
                    continue;
                }
                D::Store { opcode: O::Store,args:[value,ptr],offset,flags }
                    if flags.notrap() && matches!(get(ptr),Ok(Home::Opaque(_,false)))
                        && matches!(provenance.resolve(get(ptr)?), Home::Mutable(..)) =>
                {
                    let dst=provenance.resolve(get(ptr)?);
                    records.write(data,&mut a,dst,offset.into(),d.value_type(value).bits(),get(value)?)?;
                    continue;
                }
                D::Store {
                    opcode: O::Store,
                    args: [value, ptr],
                    offset,
                    flags,
                } if flags.notrap()
                    && (matches!(get(ptr)?, Home::Vector(..))
                        || (matches!(returns_abi, Returns::Argument)
                            && matches!(get(ptr)?, Home::Output(..)))) =>
                {
                    let off = i32::from(offset);
                    match get(value)? {
                        Home::Opaque(slot, true)
                            if off % 16 == 0
                                && (!provenance.local(slot)
                                    || matches!(get(ptr)?, Home::Vector(..))) =>
                        {
                            a.plocal(10, slot);
                            a.pload(0, 10, 0);
                        }
                        Home::Raw(v)
                            if off % 16 == 0
                                && !v.mutable
                                && erased_receivers.contains(&v.root) =>
                        {
                            thin_address(&mut a, Home::Raw(v), 0, 0)?;
                        }
                        Home::Zst(slot, _, false) if off % 16 == 0 => {
                            a.plocal(10, slot);
                            a.pload(0, 10, 0);
                        }
                        Home::Field(slot, code) if code == (off % 16 == 8) => {
                            a.plocal(10, slot);
                            a.pload(0, 10, 0);
                        }
                        Home::ObjectCell(slot)
                            if off % 16 == 0
                                && matches!(get(ptr)?, Home::Vector(..))
                                && dyn_cells
                                    .iter()
                                    .any(|ss| buffers.get(ss) == Some(&Home::ObjectCell(slot))) =>
                        {
                            a.plocal(0, slot)
                        }
                        Home::Cell(slot, _)
                            if off % 16 == 0 && matches!(get(ptr)?, Home::Vector(..)) =>
                        {
                            a.plocal(0, slot)
                        }
                        Home::Ref(slot, _, false) | Home::Input(slot, _, 0) if off % 16 == 0 => {
                            a.plocal(10, slot);
                            a.pload(0, 10, 0);
                        }
                        h @ Home::FormatRef(_, local)
                            if off % 16 == 0
                                && (!local || matches!(get(ptr)?, Home::Vector(..))) =>
                        {
                            format_address(&mut a, h, 0)?
                        }
                        h @ Home::Nested(_, bits, local)
                            if off % 16 == 0
                                && (!local || matches!(get(ptr)?, Home::Vector(..))) =>
                        {
                            nested_address(&mut a, h, 0, bits)?
                        }
                        h @ Home::Buffer(..)
                            if off % 16 == 0 && matches!(get(ptr)?, Home::Vector(..)) =>
                        {
                            result_address(&mut a, h, 0)?
                        }
                        _ => return Err("unprotected placeholder field".into()),
                    }
                    // thin_address uses R8 for the remaining byte count.
                    // Form the destination after the receiver is in R0:R1.
                    let n = if matches!(get(ptr)?, Home::Output(..)) {
                        result_address(&mut a, get(ptr)?, 8)?;
                        16
                    } else {
                        vector_address(&mut a, get(ptr)?, 8)?
                    };
                    if !matches(value, 64) || off < 0 || off % 8 != 0 || off as u32 + 8 > n {
                        return Err("invalid placeholder store".into());
                    }
                    a.pstore(0, 8, off * 2);
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap() && matches!(get(arg)?, Home::PtrCursor(_)) => {
                    let Home::PtrCursor(view) = get(arg)? else {
                        unreachable!()
                    };
                    let v = d.first_result(i);
                    if d.value_type(v) != types::I64 || i32::from(offset) != 0 {
                        return Err("partial raw pointer element".into());
                    }
                    view.position(&mut a, 0)?;
                    load(&mut a, Home::Scalar(view.length), 1)?;
                    pointer_cell(&mut a,view.root,0);
                    a.pload(0, 8, 0);
                    let slot = *records
                        .snapshots
                        .get(&i)
                        .ok_or("missing pointer iterator snapshot")?;
                    a.plocal(10, slot);
                    a.pstore(0, 10, 0);
                    homes.insert(v, Home::Thin(slot, 0, false));
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap()
                    && matches!(get(arg)?, Home::Optional { slot, bytes: 0, .. } if !part_refs.contains(&slot)) =>
                {
                    let Home::Optional { slot, .. } = get(arg)? else {
                        unreachable!()
                    };
                    if name_refs.contains(&slot) {
                        let v = d.first_result(i);
                        let j = paired_length(i, 0).ok_or("invalid name descriptor")?;
                        optional_address(&mut a, get(arg)?, 0, false)?;
                        a.cmpi(2, 1);
                        guard_view(&mut a, Cond::Eq);
                        // The table cell points to a protected slice record:
                        // byte bound, logical length, then the tagged data pointer.
                        a.pload(8, 0, 0);
                        a.pread(3, 8, 8);
                        a.movi(12, 8);
                        a.padd(10, 8, 12);
                        a.pread(2, 10, 8);
                        a.cmp(2, 3);
                        guard_view(&mut a, Cond::Ule);
                        a.pload(0, 8, 16);
                        let (ptr, len) =
                            save_slice(&mut a, &mut next, 0, records.snapshots[&i], 1, false);
                        homes.insert(v, ptr);
                        homes.insert(d.first_result(j), len);
                        insts.next();
                        continue;
                    }
                    let v = d.first_result(i);
                    if !matches(v, 64) || i32::from(offset) != 0 {
                        return Err("partial tagged cell".into());
                    }
                    optional_address(&mut a, get(arg)?, 0, false)?;
                    a.cmpi(2, 1);
                    guard_view(&mut a, Cond::Eq);
                    a.pload(2, 0, 0);
                    let slot = *records.snapshots.get(&i).ok_or("missing cell snapshot")?;
                    a.plocal(10, slot);
                    a.pstore(2, 10, 0);
                    homes.insert(v, Home::Thin(slot, 0, false));
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap() && matches!(get(arg)?, Home::Nested(..)) => {
                    let Home::Nested(_, bits, _) = get(arg)? else {
                        unreachable!()
                    };
                    let v = d.first_result(i);
                    if !matches(v, 64) || i32::from(offset) != 0 {
                        return Err("partial nested reference".into());
                    }
                    nested_address(&mut a, get(arg)?, 8, bits)?;
                    a.pload(0, 8, 0);
                    homes.insert(v, save_ref(&mut a, records.snapshots[&i], 0, bits, false));
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap() && matches!(get(arg)?, Home::Optional { bytes: 1.., .. }) => {
                    let h = optional_borrow(&mut a, get(arg)?, false)?;
                    let v = d.first_result(i);
                    let value = read_field(
                        &mut a,
                        &mut next,
                        h,
                        offset.into(),
                        d.value_type(v),
                        !flags.aligned(),
                    )?;
                    homes.insert(v, value);
                    continue;
                }
                D::Store {
                    opcode: O::Store,
                    args: [value, ptr],
                    offset,
                    flags,
                } if flags.notrap() && matches!(get(ptr)?, Home::Optional { bytes: 1.., .. }) => {
                    let h = optional_borrow(&mut a, get(ptr)?, true)?;
                    let bits = d.value_type(value).bits();
                    if bits == 128 {
                        load_wide(&mut a, get(value)?, 0)?;
                    } else {
                        load(&mut a, get(value)?, 0)?;
                    }
                    transfer_field(&mut a, h, offset.into(), bits, true, !flags.aligned())?;
                    continue;
                }
                // A scalar borrow or typed raw read can be split into
                // multiple lanes. Bound each read by the pointee extent.
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap()
                    && matches!(get(arg)?, Home::Thin(_, 1.., _) | Home::Ref(..)) =>
                {
                    let (slot, size) = match get(arg)? {
                        Home::Thin(slot, size, _) => (slot, size),
                        Home::Ref(slot, bits, _) => (slot, bits / 8),
                        _ => unreachable!(),
                    };
                    let v = d.first_result(i);
                    let ty = d.value_type(v);
                    let off = i32::from(offset);
                    let h = if off == 0 && ty.bytes() == size {
                        scalar_access(&mut a, &mut next, get(arg)?, ty, None)?
                    } else {
                        read_field(
                            &mut a,
                            &mut next,
                            Home::Input(slot, size, 0),
                            off,
                            ty,
                            !flags.aligned(),
                        )?
                    };
                    homes.insert(v, h);
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap()
                    && matches!(get(arg)?, Home::Thin(slot, 0, false) if provenance.facts(slot).readable || (provenance.view(slot).is_some() && !provenance.local(slot)) || (provenance.guarded_records.contains_key(&slot) && (data.in_place_collect || pair_cells.contains(&slot)))) =>
                {
                    let Home::Thin(slot, ..) = get(arg)? else {
                        unreachable!()
                    };
                    let h=if let Some(h)=provenance.view(slot){h}else{
                        pointer_truth(&mut a,slot);a.cmpi(0,0);guard_view(&mut a,Cond::Ne);provenance.guarded_records[&slot]
                    };
                    let v = d.first_result(i);
                    let ty = d.value_type(v);
                    if !ty.is_int() || !records.shared_load(h, i32::from(offset), ty.bits()) {
                        return Err("invalid borrowed field".into());
                    }
                    let loaded =
                        records.read(data, &mut a, &mut next, i, h, i32::from(offset), ty)?;
                    if let Some((cell, view)) =
                        records.borrowed_field(data, h, i32::from(offset), loaded, false)
                    {
                        provenance.bind(cell, view);
                    }
                    homes.insert(v, loaded);
                    continue;
                }
                D::Load{opcode:O::Load,arg,offset,flags}
                    if flags.notrap() && i32::from(offset)==0 && matches(d.first_result(i),64)
                    && matches!(get(arg)?,Home::Thin(root,0,_) if pair_cells.contains(&root)
                        || (data.pair_load && get(arg)==get(inputs[0]))) => {
                    let v=d.first_result(i);
                    thin_address(&mut a,get(arg)?,8,0)?;
                    a.pload(0,8,0);
                    let slot=records.snapshots[&i];pair_snapshots.insert(slot);
                    a.plocal(10,slot);a.pstore(0,10,0);
                    homes.insert(v,Home::Opaque(slot,false));
                    continue;
                }
                D::Store{opcode:O::Store,args:[value,ptr],offset,flags}
                    if data.catch_result==Some(d.value_type(value).bits()/8) && i32::from(offset)==0 && get(ptr)==get(inputs[0]) && matches!(get(ptr)?,Home::Thin(_,1,true))=>{
                    let Home::Thin(slot,..)=get(ptr)? else{unreachable!()};
                    let bits=d.value_type(value).bits();
                    load(&mut a,get(value)?,0)?;
                    transfer_field(&mut a,Home::Mutable(slot,bits/8,0),0,bits,true,!flags.aligned())?;
                    continue;
                }
                D::Store{opcode:O::Store,args:[value,ptr],offset,flags}
                    if flags.notrap() && matches!(get(ptr)?,Home::Thin(root,n,write) if plain_blocks.contains_key(&root)
                        || (write && data.plain_store==Some(n) && get(ptr)==get(inputs[0]))) => {
                    let Home::Thin(root,n,_)=get(ptr)? else{unreachable!()};
                    let size=plain_blocks.get(&root).copied().unwrap_or(n);
                    let bits=d.value_type(value).bits();
                    if bits==128 {load_wide(&mut a,get(value)?,0)?;}else{load(&mut a,get(value)?,0)?;}
                    transfer_field(&mut a,Home::Mutable(root,size,0),offset.into(),bits,true,!flags.aligned())?;
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap()
                    && i32::from(offset) == 0
                    && matches!(get(arg)?, Home::Thin(..) | Home::Ref(..) | Home::Cell(..)) =>
                {
                    let v = d.first_result(i);
                    let value=match get(arg)? {
                        Home::Thin(root,0,false) if returned_refs.contains_key(&root)=>{
                            pointer_truth(&mut a,root);a.cmpi(0,0);guard_view(&mut a,Cond::Ne);
                            Home::Ref(root,returned_refs[&root],false)
                        }
                        h=>h,
                    };
                    let h = scalar_access(&mut a, &mut next, value, d.value_type(v), None)?;
                    homes.insert(v, h);
                    continue;
                }
                D::Store {
                    opcode: O::Store,
                    args: [value, ptr],
                    offset,
                    flags,
                } if flags.notrap() && matches!(get(ptr)?, Home::Slice(_) | Home::Raw(_)) => {
                    let (Home::Slice(view) | Home::Raw(view)) = get(ptr)? else {
                        unreachable!()
                    };
                    if !view.mutable {
                        return Err(if matches!(get(ptr)?, Home::Raw(_)) {
                            "missing or incompatible scalar reference"
                        } else {
                            "store through read-only slice"
                        }
                        .into());
                    }
                    let ty = d.value_type(value);
                    if !(ty.is_int() || ty.is_float()) || !matches!(ty.bytes(), 1 | 2 | 4 | 8 | 16)
                    {
                        return Err("unsupported slice field store".into());
                    }
                    view.access(
                        &mut a,
                        i32::from(offset),
                        ty.bytes(),
                        matches!(get(ptr)?, Home::Raw(_)) && bare_roots.contains(&view.root),
                    )?;
                    if ty.bytes() == 16 {
                        load_wide(&mut a, get(value)?, 0)?;
                        a.movi(12, 8);
                        a.padd(10, 8, 12);
                        a.pwrite(0, 8, 8);
                        a.pwrite(1, 10, 8);
                    } else {
                        load(&mut a, get(value)?, 0)?;
                        a.pwrite(0, 8, u64::from(ty.bytes()));
                    }
                    continue;
                }
                D::Store {
                    opcode: O::Store,
                    args: [value, ptr],
                    offset,
                    flags,
                } if flags.notrap()
                    && matches!(get(ptr)?,Home::Thin(id,0,false) if writable_cells.contains_key(&id)) =>
                {
                    let Home::Thin(id, ..) = get(ptr)? else {
                        unreachable!()
                    };
                    let view = writable_cells[&id];
                    let bits = d.value_type(value).bits();
                    if i32::from(offset) < 0 || i32::from(offset) as u32 + bits / 8 > extent(view)? {
                        return Err("cell store out of range".into());
                    }
                    records.write(data, &mut a, view, i32::from(offset), bits, get(value)?)?;
                    continue;
                }
                D::Store {
                    opcode: O::Store,
                    args: [value, ptr],
                    offset,
                    flags,
                } if flags.notrap()
                    && i32::from(offset) == 0
                    && matches!(get(ptr)?, Home::Thin(..) | Home::Ref(..) | Home::Cell(..)) =>
                {
                    scalar_access(
                        &mut a,
                        &mut next,
                        get(ptr)?,
                        d.value_type(value),
                        Some(get(value)?),
                    )?;
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap() && matches!(get(arg)?, Home::Local(_)) => {
                    let Home::Local(slot) = get(arg)? else {
                        unreachable!()
                    };
                    let v = d.first_result(i);
                    let ty = d.value_type(v);
                    let size = f.sized_stack_slots[slot].size;
                    if !field_slots.is_empty()
                        && size == 16
                        && matches(v, 64)
                        && matches!(i32::from(offset), 0 | 8)
                    {
                        let h = *stack
                            .get(&(slot, i64::from(i32::from(offset)), 8))
                            .ok_or("missing placeholder field")?;
                        homes.insert(v, h);
                        continue;
                    }
                    if !ty.is_int() || ty.bytes() != size || i32::from(offset) != 0 {
                        return Err("invalid local copy load".into());
                    }
                    let h = *stack
                        .get(&(slot, 0, i64::from(size)))
                        .ok_or("unknown local copy")?;
                    if !matches!(h, Home::Scalar(_)) {
                        return Err("non-scalar local copy".into());
                    }
                    homes.insert(v, h);
                    continue;
                }
                D::Store {
                    opcode: O::Store,
                    args: [value, ptr],
                    offset,
                    flags,
                } if flags.notrap() && matches!(get(ptr)?, Home::Local(_)) => {
                    let Home::Local(slot) = get(ptr)? else {
                        unreachable!()
                    };
                    let size = f.sized_stack_slots[slot].size;
                    let h = get(value)?;
                    if !field_slots.is_empty()
                        && size == 16
                        && matches(value, 64)
                        && matches!(
                            (i32::from(offset), h),
                            (
                                0,
                                Home::Ref(_, _, false)
                                    | Home::Cell(..)
                                    | Home::Input(..)
                                    | Home::Field(_, false)
                            ) | (8, Home::Field(_, true))
                        )
                    {
                        stack.insert((slot, i64::from(i32::from(offset)), 8), h);
                        continue;
                    }
                    if !matches!(h, Home::Scalar(_))
                        || !matches(value, size * 8)
                        || i32::from(offset) != 0
                    {
                        return Err("invalid local copy store".into());
                    }
                    stack.retain(|&(s, _, _), _| s != slot);
                    stack.insert((slot, 0, i64::from(size)), h);
                    continue;
                }
                D::Store {
                    opcode: O::Store,
                    args: [value, ptr],
                    offset,
                    flags,
                } if flags.notrap()
                    && d.value_type(value) == types::I64
                    && matches!(get(ptr)?, Home::Thin(_, 0, false) | Home::Opaque(_, false))
                    && matches!(provenance.resolve(get(ptr)?), Home::Mutable(..))
                    && !data.resize_buckets.is_empty() =>
                {
                    let view = provenance.resolve(get(ptr)?);
                    records.write(data, &mut a, view, i32::from(offset), 64, get(value)?)?;
                    continue;
                }
                D::Store {
                    opcode: O::Store,
                    args: [_, ptr],
                    ..
                } if matches!(get(ptr)?, Home::Input(..)) => {
                    return Err("store through read-only aggregate".into());
                }
                D::Store {
                    opcode: O::Store,
                    args: [value, ptr],
                    offset,
                    flags,
                } if flags.notrap()
                    && matches!(
                        get(ptr)?,
                        Home::Mutable(..)
                            | Home::Output(..)
                            | Home::Buffer(..)
                            | Home::Indexed { .. }
                    )
                    && (d.value_type(value).is_int() || d.value_type(value).is_float()) =>
                {
                    let bits = d.value_type(value).bits();
                    // cg_clif emits an empty tuple member as either an empty
                    // allocation or the alignment constant followed by zero.
                    let dst = get(ptr)?;
                    let source = get(value)?;
                    let empty_member = || {
                        let Home::Output(_, base) = dst else {
                            return None;
                        };
                        let at = base.checked_add_signed(offset.into())?;
                        let align = *data.result_slice_align.get(&at)?;
                        let D::Store {
                            opcode: O::Store,
                            args: [len, other],
                            offset: count,
                            flags,
                        } = d.insts[f.layout.next_inst(i)?]
                        else {
                            return None;
                        };
                        if !flags.notrap()
                            || d.resolve_aliases(other) != d.resolve_aliases(ptr)
                            || i32::from(offset).checked_add(8)? != i32::from(count)
                            || d.value_type(len) != types::I64
                            || !sentinel(len, 0)
                        {
                            return None;
                        }
                        match source {
                            Home::Scalar(_) if empty_slice(&[value, len], align) => Some(()),
                            Home::Data(id) | Home::Fields(id)
                                if data.local.get(&id).is_some_and(|(bytes, reloc, _)| {
                                    bytes.is_empty() && reloc.is_none()
                                }) =>
                            {
                                Some(())
                            }
                            _ => None,
                        }
                    };
                    if bits == 64 && empty_member().is_some() {
                        anchor(&mut a, &mut sites)?;
                        records.write_literal(&mut a, dst, offset.into(), bits, 0)?;
                        continue;
                    }
                    if let (Home::Buffer(id,remaining,base),Home::Scalar(_))=(dst,source) {
                        let pos=i32::from(offset);
                        if pos>=0 && bits==64 {
                            if let Some(read)=d.value_def(d.resolve_aliases(value)).inst() {
                                if let D::StackLoad{opcode:O::StackLoad,stack_slot:ss,offset:at}=d.insts[read] {
                                    let n=f.sized_stack_slots[ss].size;
                                    let field=base+pos as u32;
                                    if at==offset && n<=remaining && pos as u32+8<n && !nonlocal.contains(&ss) && stores.get(&ss)==Some(&1)
                                        && definitions.get(&(ss,n as i32-8)).copied().flatten().is_some_and(|v|data.byte_niches.iter().any(|&(size,_,k)|n==size && sentinel(v,k as u32)))
                                        && records.layouts.get(&id).is_some_and(|l|l.fields.contains(&(field,Scalar::Opaque))) {
                                        result_address(&mut a,dst,8)?;
                                        a.movi(0,0);a.movi(1,0);
                                        a.pstore(0,8,(records.layouts[&id].tagged(field)-base) as i32);
                                        continue;
                                    }
                                }
                            }
                        }
                    }
                    if let (Home::Output(n,0),Home::Scalar(_))=(dst,source) {
                        let pos=i32::from(offset);
                        if pos>=0 && bits==64 && matches!(returns_abi,Returns::Record(_,fields) if fields.contains(&(pos as u32,Scalar::Opaque))
                            && fields.iter().all(|&(off,k)|off!=pos as u32 || k==Scalar::Opaque)) {
                            if let Some(read)=d.value_def(d.resolve_aliases(value)).inst() {
                                if let D::StackLoad{opcode:O::StackLoad,stack_slot:ss,offset:at}=d.insts[read] {
                                    if at==offset && f.sized_stack_slots[ss].size==n && f.layout.blocks().all(|b|f.layout.block_insts(b).all(|op|match d.insts[op] {
                                        D::StackLoad{opcode:O::StackAddr,stack_slot,..}=>stack_slot!=ss,
                                        D::StackStore{stack_slot,offset,arg,..} if stack_slot==ss=>i32::from(offset)>=pos+8 || i32::from(offset)+d.value_type(arg).bytes() as i32<=pos,
                                        _=>true,
                                    })) {
                                        result_address(&mut a,dst,8)?;
                                        a.movi(0,0);a.movi(1,0);
                                        a.pstore(0,8,records.layouts[&1].tagged(pos as u32) as i32);
                                        continue;
                                    }
                                }
                            }
                        }
                    }
                    if let Home::Data(id) = source {
                        if let (Home::Output(_, base), Some(arm)) = (dst, &constructor) {
                            let (bytes, reloc, _) = &data.local[&id];
                            let string = base.checked_add_signed(offset.into())
                                .and_then(|at| arm.string_length(f, data, i, at));
                            if let Some(len) = string.filter(|_| bits == 64 && reloc.is_none()
                                && std::str::from_utf8(bytes).is_ok())
                            {
                                load(&mut a, get(len)?, 0)?;
                                alu::constant(&mut a, 2, bytes.len() as i64);
                                a.cmp(0, 2);
                                guard_view(&mut a, Cond::Eq);
                                literal(data, &mut a, &mut sites, id, 0);
                                records.write_string(&mut a, dst, offset.into(), bytes.len())?;
                                continue;
                            }
                        }
                        if matches!(dst,Home::Output(16,0)) && i32::from(offset)==0 && bits==64 &&
                            matches!(returns_abi,Returns::Record(16,fields) if fields.as_slice()==[(0,Scalar::Opaque),(8,Scalar::Int(8,false)),(8,Scalar::Int(64,false))])
                            && data.local[&id].1.is_none() {
                            literal(data,&mut a,&mut sites,id,0);
                            result_address(&mut a,dst,8)?;
                            a.pstore(0,8,records.layouts[&1].tagged(0) as i32);
                            continue;
                        }
                        if data.local[&id].1.is_none()
                            && records.shared_literal(dst, i32::from(offset), bits)
                        {
                            literal(data, &mut a, &mut sites, id, 0);
                            records.write_literal(
                                &mut a,
                                dst,
                                i32::from(offset),
                                bits,
                                data.local[&id].0.len(),
                            )?;
                            continue;
                        }
                    }
                    if let (Home::Output(_, base), Some(arm)) = (dst, &constructor) {
                        let full = &records.layouts[&1];
                        if arm.write(
                            &mut a,
                            full,
                            i,
                            Home::Output(full.size, 0),
                            (base as i32)
                                .checked_add(i32::from(offset))
                                .ok_or("invalid constructor offset")?,
                            bits,
                            source,
                        )? {
                            continue;
                        }
                    }
                    records.write(data, &mut a, dst, offset.into(), bits, source)?;
                    continue;
                }
                D::StackLoad {
                    opcode: O::StackAddr,
                    stack_slot,
                    offset,
                } => {
                    if let Some(&cell) = cells.get(&stack_slot) {
                        if i32::from(offset) != 0 {
                            if matches!(cell,Home::Cell(_,bits) if i32::from(offset)>0 && (i32::from(offset) as u32)<bits/8) { let Home::Cell(slot,bits)=cell else{unreachable!()};
                            homes.insert(d.first_result(i),Home::Buffer(slot,bits/8-i32::from(offset) as u32,i32::from(offset) as u32));continue;
                        }
                        return Err("interior scalar address".into());
                        }
                        homes.insert(d.first_result(i), cell);
                        continue;
                    }
                    if !buffers.contains_key(&stack_slot)
                        && matches!(f.sized_stack_slots[stack_slot].size, 1 | 2 | 4 | 8 | 16)
                        && i32::from(offset) == 0
                    {
                        homes.insert(d.first_result(i), Home::Local(stack_slot));
                        continue;
                    }
                    let slot = *buffers
                        .get(&stack_slot)
                        .ok_or("unsupported stack address")?;
                    if i32::from(offset) != 0 {
                        if let Home::Buffer(id, n, 0) = slot {
                            let at = i32::from(offset) as u32;
                            if at < n {
                                homes.insert(d.first_result(i), Home::Buffer(id, n - at, at));
                                continue;
                            }
                        }
                        return Err("interior result address".into());
                    }
                    if let Home::FormatRef(id, true) = slot {
                        // Materialize only a complete, uniquely initialized pair.
                        let field = |at| {
                            stack
                                .get(&(stack_slot, at, 8))
                                .copied()
                                .ok_or("incomplete borrowed format")
                        };
                        template(&mut a, &mut sites, data, field(0)?, field(8)?, false)?;
                        a.plocal(8, id);
                        a.pstore(0, 8, 0);
                        a.pstore(2, 8, 16);
                        a.movi(12, 32);
                        a.padd(10, 8, 12);
                        a.pwrite(4, 10, 8);
                    }
                    homes.insert(d.first_result(i), slot);
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if data.once_cleanup.is_some()
                    && flags.notrap()
                    && flags.readonly()
                    && flags.aligned()
                    && i32::from(offset) == 24
                    && matches(d.first_result(i), 64)
                    && inputs.len() == 2
                    && source_value(arg) == Some(inputs[1]) =>
                {
                    let Home::Opaque(slot, false) = get(arg)? else {
                        return Err("invalid owned vtable".into());
                    };
                    homes.insert(d.first_result(i), Home::OnceMethod(slot));
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if !data.field_methods.is_empty()
                    && flags.notrap()
                    && flags.readonly()
                    && flags.aligned()
                    && matches(d.first_result(i), 64)
                    && matches!(get(arg)?, Home::Opaque(_, false))
                    && i32::from(offset) >= 24 =>
                {
                    let method = || {
                        let table = source(arg)?;
                        let receiver = f.layout.prev_inst(table)?;
                        // The base may be dead at the call. Trace both loads back to
                        // the original argument through unique stack definitions.
                        // Consume this slot only in the immediately following virtual call.
                        let call = f.layout.next_inst(i)?;
                        if !matches!(
                            d.insts[call],
                            D::CallIndirect {
                                opcode: O::CallIndirect,
                                ..
                            }
                        ) || d.inst_args(call).first().copied()? != d.first_result(i)
                        {
                            return None;
                        }
                        let field = |inst| {
                            let D::Load {
                                opcode: O::Load,
                                arg,
                                offset,
                                flags,
                            } = d.insts[inst]
                            else {
                                return None;
                            };
                            if !flags.notrap()
                                || !matches(d.first_result(inst), 64)
                                || source_value(arg)? != inputs[0]
                            {
                                return None;
                            }
                            Some((d.resolve_aliases(arg), i32::from(offset)))
                        };
                        let (base, at) = field(receiver)?;
                        if field(table)? != (base, at.checked_add(8)?) {
                            return None;
                        }
                        let off = i32::from(offset);
                        data.field_methods.get(&(at, off))?;
                        let Home::Opaque(root, false) = get(d.first_result(receiver)).ok()? else {
                            return None;
                        };
                        let Home::Opaque(slot, false) = get(d.first_result(table)).ok()? else {
                            return None;
                        };
                        if get(arg).ok()? != Home::Opaque(slot, false) {
                            return None;
                        }
                        Some(Home::FieldMethod(root, slot, at, off))
                    };
                    homes.insert(
                        d.first_result(i),
                        method().ok_or("unproven field method contract")?,
                    );
                    continue;
                }
                D::Load{opcode:O::Load,arg,offset,flags}
                    if flags.notrap() && flags.readonly() && matches(d.first_result(i),64) && i32::from(offset)==40
                        && matches!(get(arg)?,Home::LocalTable(id) if local_writes.contains_key(&id))=>{
                    let Home::LocalTable(id)=get(arg)? else{unreachable!()};
                    homes.insert(d.first_result(i),Home::LocalWriteFmt(id));continue;
                }
                D::CallIndirect{opcode:O::CallIndirect,sig_ref,..} if matches!(get(args[0])?,Home::LocalWriteFmt(_))=>{
                    use cranelift_codegen::ir::AbiParam;
                    let [target,receiver,text,tail]=args else{return Err("invalid write_fmt arguments".into())};
                    let (Home::LocalWriteFmt(id),Home::Formatter(root))=(get(*target)?,get(*receiver)?) else{return Err("invalid write_fmt receiver".into())};
                    let sig=&d.signatures[sig_ref];
                    if sig.call_conv!=f.signature.call_conv || sig.params!=[AbiParam::new(types::I64);3] || sig.returns!=[AbiParam::new(types::I8).uext()] {
                        return Err("invalid write_fmt signature".into());
                    }
                    template(&mut a,&mut sites,data,get(*text)?,get(*tail)?,false)?;
                    a.mov(6,4);a.pmov(4,2);a.pmov(2,0);
                    a.plocal(10,root);a.pload(0,10,0);
                    a.plocal(10,table_slots[&id]);a.pload(8,10,method_displacement(40));
                    a.movi(10,0);a.movi(11,0);
                    fixed_sites.push((a.here() as u64*4,&local_writes[&id].tags));a.pcall();
                    homes.insert(d.first_result(i),save(&mut a,&mut next,0));continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap()
                    && flags.readonly()
                    && matches(d.first_result(i), 64)
                    && method_plans.contains_key(&i32::from(offset))
                    && matches!(get(arg)?, Home::VTable(_)) =>
                {
                    let Home::VTable(table) = get(arg)? else {
                        unreachable!()
                    };
                    homes.insert(
                        d.first_result(i),
                        Home::BorrowedMethod(table, i32::from(offset)),
                    );
                    continue;
                }
                D::CallIndirect {
                    opcode: O::CallIndirect,
                    sig_ref,
                    ..
                } if matches!(get(args[0])?, Home::BorrowedMethod(..)) => {
                    // The vtable and its data must still belong to the same pair.
                    // Emit the planned argument lanes before reloading the receiver.
                    let Home::BorrowedMethod(table, off) = get(args[0])? else {
                        unreachable!()
                    };
                    let (lanes, output) = &data.borrowed_methods[&off];
                    let plan = &method_plans[&off];
                    let sig = &d.signatures[sig_ref];
                    let sret = usize::from(indirect_result(output));
                    let argv = args.get(1 + sret..).ok_or("missing method receiver")?;
                    if sig.call_conv != f.signature.call_conv
                        || has_sret(sig) != (sret == 1)
                        || sig.params.len() + 1 != args.len()
                        || argv.len() != plan.regs.len()
                        || d.inst_results(i).len()
                            != match output {
                                Returns::TaggedPointer => 1,
                                Returns::Scalars(v) => v.len(),
                                _ => 0,
                            }
                    {
                        return Err("borrowed method ABI mismatch".into());
                    }
                    let Home::DynData(root, write) = get(argv[0])? else {
                        return Err("missing method data".into());
                    };
                    let shared_len = write && off == 24 && lanes.as_slice() == [Some(Scalar::DynData(false))]
                        && matches!(output, Returns::Scalars(v) if v.as_slice() == [Scalar::Int(64, false)]);
                    if root + 1 != table || (!shared_len && lanes[0] != Some(Scalar::DynData(write))) {
                        return Err("unpaired method receiver".into());
                    }
                    for (j, lane) in Scalar::clif_inputs(lanes, 0).skip(1) {
                        let h = get(argv[j])?;
                        let r = plan.regs[j];
                        match (*lane, h) {
                            (Some(Scalar::Int(128, _)), _) => load_wide(&mut a, h, r)?,
                            (Some(Scalar::Int(bits, _)), _) if d.value_type(argv[j]).bits() == bits => {
                                load(&mut a, h, r)?
                            }
                            (Some(Scalar::Thin(_, false)), Home::Thin(id, 0, false))
                            | (Some(Scalar::Thin(_, false)), Home::Opaque(id, false))
                            | (Some(Scalar::Thin(_, true)), Home::Formatter(id)) => {
                                a.plocal(10, id);
                                a.pload(r, 10, 0);
                            }
                            (
                                Some(Scalar::Thin(bytes, m)),
                                Home::Input(..) | Home::Mutable(..) | Home::Buffer(..),
                            ) if (!m || !matches!(h, Home::Input(..))) && extent(h)? >= bytes => {
                                result_address(&mut a, h, r)?
                            }
                            (Some(Scalar::RawSlice(1)), _)
                                if r == 2
                                    && matches!(
                                        h,
                                        Home::Slice(_) | Home::Data(_) | Home::NullableView(..)
                                    ) =>
                            {
                                writer_bytes(data, &mut a, &mut sites, h, get(argv[j + 1])?)?
                            }
                            (Some(Scalar::RawSlice(1)), Home::Slice(view)) => {
                                view.address(&mut a, r, get(argv[j + 1])?, 1)?;
                                load(&mut a, get(argv[j + 1])?, r + 2)?;
                            }
                            (Some(Scalar::RawSlice(1)), Home::Cell(slot, bits)) => {
                                a.plocal(r, slot);
                                load(&mut a, get(argv[j + 1])?, r + 2)?;
                                a.cmpi(r + 2, (bits / 8) as i32);
                                guard_view(&mut a, Cond::Ule);
                            }
                            (Some(Scalar::RawSlice(1)), Home::Input(..) | Home::Buffer(..))
                                if !records.contains(h) =>
                            {
                                result_address(&mut a, h, r)?;
                                load(&mut a, get(argv[j + 1])?, r + 2)?;
                                alu::constant(&mut a, 12, i64::from(extent(h)?));
                                a.cmp(r + 2, 12);
                                guard_view(&mut a, Cond::Ule);
                            }
                            (Some(Scalar::Template(false)), _) if r == 2 => {
                                template(&mut a, &mut sites, data, h, get(argv[j + 1])?, false)?;
                                a.mov(6, 4);
                                a.pmov(4, 2);
                                a.pmov(2, 0);
                            }
                            (Some(Scalar::Tail), _) => {}
                            (Some(Scalar::DynData(false)), Home::DynData(id, false))
                                if get(argv[j + 1])? == Home::VTable(id + 1) =>
                            {
                                a.plocal(10, id);
                                a.pload(r, 10, 0);
                            }
                            (Some(Scalar::VTable), Home::VTable(id)) => {
                                a.plocal(10, id);
                                a.pload(r, 10, 0);
                            }
                            (Some(Scalar::DynData(false)), Home::FormatRef(..))
                                if matches!(get(argv[j + 1])?, Home::LocalTable(_)) =>
                            {
                                format_address(&mut a, h, r)?
                            }
                            (Some(Scalar::VTable), Home::LocalTable(id)) => {
                                a.plocal(r, table_slots[&id])
                            }
                            _ => return Err("unsupported borrowed method argument".into()),
                        }
                    }
                    if let Returns::Aggregate(size) = output {
                        let dst = get(args[1])?;
                        if !matches!(dst, Home::Output(..) | Home::Buffer(..)) || extent(dst)? < *size {
                            return Err("invalid method output".into());
                        }
                        result_address(&mut a, dst, 0)?;
                    }
                    a.plocal(10, root);
                    a.pload(plan.regs[0], 10, 0);
                    a.plocal(10, table);
                    a.pload(8, 10, 0);
                    a.pload(8, 8, method_displacement(off));
                    a.movi(10, 0);
                    a.movi(11, 0);
                    fixed_sites.push((a.here() as u64 * 4, &plan.tags));
                    a.pcall();
                    if matches!(output, Returns::TaggedPointer) {
                        let slot = returned[&i];
                        a.plocal(10, slot);
                        a.pstore(0, 10, 0);
                        homes.insert(d.first_result(i), Home::Opaque(slot, false));
                        continue;
                    }
                    for (reg, &v) in d.inst_results(i).iter().enumerate() {
                        homes.insert(v, save(&mut a, &mut next, reg as u8));
                    }
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap()
                    && flags.readonly()
                    && matches!(i32::from(offset), 24 | 32)
                    && matches!(get(arg)?, Home::VTable(_))
                    && matches(d.first_result(i), 64) =>
                {
                    let Home::VTable(slot) = get(arg)? else {
                        unreachable!()
                    };
                    let writer = format_loads.values().any(|&base| base + 1 == slot);
                    let method = match i32::from(offset) {
                        24 if writer || data.format_write || data.write_bytes => {
                            Home::WriteStr(slot)
                        }
                        32 if data.take_box => Home::TakeBox(slot),
                        32 if writer => Home::WriteChar(slot),
                        24 if debug_pair.is_some_and(|base| base + 1 == slot) => {
                            Home::DebugFmt(slot)
                        }
                        24 if matches!(
                            params,
                            [
                                Some(Scalar::DynData(false)),
                                Some(Scalar::VTable),
                                Some(Scalar::Formatter)
                            ]
                        ) =>
                        {
                            Home::DebugFmt(slot)
                        }
                        _ => return Err("unknown formatter vtable".into()),
                    };
                    homes.insert(d.first_result(i), method);
                    continue;
                }
                D::Store {
                    opcode: O::Store,
                    args: [value, dst],
                    offset,
                    flags,
                } if flags.notrap() && matches!(get(dst)?, Home::Formatter(_)) => {
                    let Home::Formatter(slot) = get(dst)? else {
                        unreachable!()
                    };
                    let at = i32::from(offset);
                    let bits = d.value_type(value).bits();
                    if at < 16 || at >= 24 || !d.value_type(value).is_int() {
                        return Err("invalid formatter options store".into());
                    }
                    records.write(
                        data,
                        &mut a,
                        Home::Mutable(slot, 8, 16),
                        at - 16,
                        bits,
                        get(value)?,
                    )?;
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap() && matches!(get(arg)?, Home::Formatter(_)) => {
                    let Home::Formatter(slot) = get(arg)? else {
                        unreachable!()
                    };
                    let v = d.first_result(i);
                    if i32::from(offset) >= 16 {
                        let h = records.read(
                            data,
                            &mut a,
                            &mut next,
                            i,
                            Home::Input(slot, 8, 16),
                            i32::from(offset) - 16,
                            d.value_type(v),
                        )?;
                        homes.insert(v, h);
                        continue;
                    }
                    if !matches(v, 64) {
                        return Err("partial formatter writer load".into());
                    }
                    let base = *format_loads
                        .get(&format_base_value(arg))
                        .ok_or("missing formatter writer")?;
                    let (at, target, h) = match i32::from(offset) {
                        0 => (32, base, Home::DynData(base, true)),
                        8 => (48, base + 1, Home::VTable(base + 1)),
                        _ => return Err("invalid formatter writer projection".into()),
                    };
                    a.plocal(10, slot);
                    a.pload(8, 10, 0);
                    a.pload(0, 8, at);
                    a.plocal(10, target);
                    a.pstore(0, 10, 0);
                    homes.insert(v, h);
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap() && matches!(get(arg)?, Home::FormatRef(..)) => {
                    let v = d.first_result(i);
                    if !matches(v, 64) {
                        return Err("partial borrowed format load".into());
                    }
                    let slot = *format_loads
                        .get(&format_base_value(arg))
                        .ok_or("missing borrowed format source")?;
                    format_address(&mut a, get(arg)?, 8)?;
                    let h = match i32::from(offset) {
                        0 => {
                            a.pload(0, 8, 0);
                            a.plocal(10, slot);
                            a.pstore(0, 10, 0);
                            Home::Template(slot)
                        }
                        8 => {
                            a.pload(2, 8, 16);
                            a.movi(12, 32);
                            a.padd(10, 8, 12);
                            a.pread(4, 10, 8);
                            let h = save_tail(&mut a, &mut next, slot + 1);
                            let Home::Tail(_, word) = h else {
                                unreachable!()
                            };
                            template_tags.insert(slot, word);
                            h
                        }
                        _ => return Err("invalid borrowed format offset".into()),
                    };
                    homes.insert(v, h);
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap()
                    && matches!(
                        get(arg)?,
                        Home::Input(..)
                            | Home::Mutable(..)
                            | Home::Output(..)
                            | Home::Buffer(..)
                            | Home::Indexed { .. }
                    ) =>
                {
                    let value = d.first_result(i);
                    // The untagged payload is exactly two shared byte slices.
                    // Only the complete contiguous four-load move can recover
                    // the views. Single loads still use the enum transfer path.
                    if let Some(h)=pair_loads.remove(&i) {
                        homes.insert(value,h);
                        continue;
                    }
                    if let Home::Buffer(id,32,0)=get(arg)? {
                        if i32::from(offset)==0 && records.arms.get(&id).is_some_and(|arm|arm.byte_pair) {
                            let mut loads=std::iter::successors(Some(i),|&op|f.layout.next_inst(op)).take(4).enumerate();
                            let mut seq=vec![];
                            while let Some((index,op))=loads.next() {
                                if !matches!(d.insts[op],D::Load{opcode:O::Load,arg:root,offset:at,flags}
                                    if flags.notrap() && root==arg && i32::from(at)==index as i32*8
                                    && d.value_type(d.first_result(op))==types::I64) {break;}
                                seq.push(op);
                            }
                            if let [p,n,q,m]=seq[..] {
                                let layout=&records.layouts[&id];
                                for (at,head,tail) in [(0,p,n),(16,q,m)] {
                                    let slot=*records.snapshots.get(&head).ok_or("missing slice pair snapshot")?;
                                    a.plocal(8,id);
                                    a.pload(0,8,layout.tagged(at) as i32);
                                    a.or(12,0,1);
                                    a.cmpi(12,0);
                                    guard_view(&mut a,Cond::Ne);
                                    a.movi(12,at as i32+8);
                                    a.padd(10,8,12);
                                    a.pread(2,10,8);
                                    let (ptr,len)=save_slice(&mut a,&mut next,0,slot,1,false);
                                    pair_loads.insert(head,ptr);
                                    pair_loads.insert(tail,len);
                                }
                                homes.insert(value,pair_loads.remove(&i).unwrap());
                                continue;
                            }
                        }
                    }
                    let h = records.read(
                        data,
                        &mut a,
                        &mut next,
                        i,
                        get(arg)?,
                        i32::from(offset),
                        d.value_type(value),
                    )?;
                    let parent = get(arg)?;
                    let receiver = inputs.first().is_some_and(|&v| get(v) == Ok(parent));
                    if let Some((cell, view)) =
                        records.borrowed_field(data, parent, i32::from(offset), h, receiver)
                    {
                        provenance.bind(cell, view);
                    }
                    homes.insert(value, h);
                    continue;
                }
                D::StackLoad {
                    opcode: O::StackLoad,
                    stack_slot,
                    offset,
                } if cells.contains_key(&stack_slot) => {
                    if let Home::Cell(slot,bits)=cells[&stack_slot] {
                        let v=d.first_result(i);let ty=d.value_type(v);
                        let at=i32::from(offset);
                        if ty.is_int() && matches!(ty.bits(),8|16|32) && ty.bits()<bits && at>=0 && at as u32+ty.bytes()<=bits/8 && at as u32%ty.bytes()==0 {
                            a.plocal(8,slot);
                            a.movi(12,at);a.padd(8,8,12);
                            a.pread(0,8,ty.bytes().into());
                            homes.insert(v,save(&mut a,&mut next,0));
                            continue;
                        }
                    }
                    if i32::from(offset) != 0 {
                        return Err("interior scalar read".into());
                    }
                    let v = d.first_result(i);
                    if let Home::BorrowCell(_, k) = cells[&stack_slot] {
                        if !matches(v, 64) || !early_reads.contains(&i) {
                            return Err("exposed reference cell reload".into());
                        }
                        homes.insert(v, get(inputs[k])?);
                        continue;
                    }
                    if let Home::InputCell(_, k) = cells[&stack_slot] {
                        if !matches(v, 64) {
                            return Err("partial shared input reload".into());
                        }
                        homes.insert(v, get(inputs[k])?);
                        continue;
                    }
                    // A formatter may take &self while another call reads self.
                    // Only recover the original shared aggregate input through
                    // one full-width definition. The erased cell grants no type.
                    if let Home::ObjectCell(_) = cells[&stack_slot] {
                        if optional_cells.contains_key(&stack_slot) && matches(v, 64) {
                            if let Some(&h @ Home::Optional { mutable: false, .. }) =
                                stack.get(&(stack_slot, 0, 8))
                            {
                                homes.insert(v, h);
                                continue;
                            }
                        }
                        let source = definitions
                            .get(&(stack_slot, 0))
                            .copied()
                            .flatten()
                            .map(|v| d.resolve_aliases(v))
                            .ok_or("ambiguous erased borrow")?;
                        let h = get(source)?;
                        if !matches(v, 64)
                            || !inputs.contains(&source)
                            || !matches!(h, Home::Input(_, _, 0))
                            || records.contains(h)
                        {
                            return Err("invalid erased borrow reload".into());
                        }
                        homes.insert(v, h);
                        continue;
                    }
                    if let Home::Nested(slot, bits, true) = cells[&stack_slot] {
                        if !matches(v, 64) {
                            return Err("partial nested load".into());
                        }
                        a.plocal(8, slot);
                        a.pload(0, 8, 0);
                        homes.insert(v, save_ref(&mut a, records.snapshots[&i], 0, bits, false));
                        continue;
                    }
                    let h = scalar_access(
                        &mut a,
                        &mut next,
                        cells[&stack_slot],
                        d.value_type(v),
                        None,
                    )?;
                    homes.insert(v, h);
                    continue;
                }
                D::StackStore {
                    arg,
                    stack_slot,
                    offset,
                    ..
                } if cells.contains_key(&stack_slot) => {
                    if i32::from(offset) != 0 {
                        return Err("interior scalar write".into());
                    }
                    if let Home::PayloadCell(slot, _, local) = cells[&stack_slot] {
                        let h = get(arg)?;
                        if buffers.get(&local) != Some(&h) || !matches(arg, 64) {
                            return Err("invalid payload borrow".into());
                        }
                        // Borrow the record base. The tag is a field in its backing storage.
                        result_address(&mut a, h, 0)?;
                        a.plocal(10, slot);
                        a.pstore(0, 10, 0);
                        continue;
                    }
                    if let Home::BorrowCell(slot, k) | Home::InputCell(slot, k) = cells[&stack_slot]
                    {
                        if !matches(arg, 64) || d.resolve_aliases(arg) != inputs[k] {
                            return Err("invalid reference cell store".into());
                        }
                        match get(arg)? {
                            h @ (Home::Input(_, _, 0) | Home::Mutable(_, _, 0)) => {
                                result_address(&mut a, h, 0)?
                            }
                            Home::Formatter(id) | Home::Zst(id, ..) | Home::Ref(id, _, false) => {
                                a.plocal(10, id);
                                a.pload(0, 10, 0);
                            }
                            _ => return Err("invalid reference cell source".into()),
                        }
                        a.plocal(10, slot);
                        a.pstore(0, 10, 0);
                        continue;
                    }
                    if let Home::ObjectCell(slot) = cells[&stack_slot] {
                        if !matches(arg, 64) {
                            return Err("partial erased borrow".into());
                        }
                        if let Some(&(size, layout)) = compact_cells.get(&stack_slot) {
                            let h = provenance.resolve(get(arg)?);
                            if let (None,Home::Cell(_,bits))=(layout,h) {
                                if size*8==bits && !projected_cells.contains(&stack_slot) {
                                    ref_address(&mut a,h,0,bits,false)?;
                                    a.plocal(10,slot);
                                    a.pstore(0,10,0);
                                    continue;
                                }
                            }
                            // The defining SSA name may die in a predecessor.
                            // Keep the resolved record only on paths with this store.
                            if projected_cells.contains(&stack_slot) {
                                stack.insert((stack_slot, 0, 8), h);
                            }
                            if optional_cells.contains_key(&stack_slot)
                                && layout.is_none()
                                && matches!(h,Home::Optional{bytes,mutable:false,..} if bytes==size)
                            {
                                // ref_address checks presence before loading the tag.
                                ref_address(&mut a, h, 0, size * 8, false)?;
                                a.plocal(10, slot);
                                a.pstore(0, 10, 0);
                                stack.insert((stack_slot, 0, 8), h);
                                continue;
                            }
                            if !matches!(h, Home::Input(..) | Home::Mutable(..) | Home::Buffer(..))
                                || extent(h)? < size
                                || !match layout {
                                    Some(lane) => {
                                        records.shared_base(h, lane, data)
                                            || projected_cells.contains(&stack_slot)
                                    }
                                    None => {
                                        records.plain_field(h, size)
                                            || records.shared_bytes(h, size)
                                    }
                                }
                            {
                                return Err("incompatible compact borrow".into());
                            }
                        }
                        match get(arg)? {
                            Home::Thin(id, 0, false)
                            | Home::Zst(id, ..)
                            | Home::Opaque(id, false)
                            | Home::Ref(id, ..) => {
                                a.plocal(10, id);
                                a.pload(0, 10, 0);
                            }
                            h @ (Home::Input(..) | Home::Mutable(..) | Home::Buffer(..))
                                if !matches!(h, Home::Buffer(..))
                                    || compact_cells.contains_key(&stack_slot) =>
                            {
                                result_address(&mut a, h, 0)?
                            }
                            _ => return Err("invalid erased borrow".into()),
                        }
                        a.plocal(10, slot);
                        a.pstore(0, 10, 0);
                        continue;
                    }
                    if let Home::Nested(slot, bits, true) = cells[&stack_slot] {
                        if !matches(arg, 64) {
                            return Err("partial nested store".into());
                        }
                        let h = get(arg)?;
                        if matches!(
                            h,
                            Home::Input(..)
                                | Home::Mutable(..)
                                | Home::Buffer(..)
                                | Home::Indexed { .. }
                        ) {
                            if records.contains(h)
                                && !(bits == 64 && records.conversion_tail(h, 8))
                                && !(bits == 8 && records.shared_variant_byte(&mut a, h, data)?)
                            {
                                return Err("scalar borrow of protected record".into());
                            }
                            field_address(&mut a, h, bits / 8, false, 0)?;
                        } else {
                            match h {
                                Home::Opaque(id,false) if data.nested_refs.contains(&bits)=> {a.plocal(10,id);a.pload(0,10,0);}
                                Home::Optional{bytes,..} if bits==32 && bytes==8 && data.nested_refs.contains(&bits)=>ref_address(&mut a,h,0,bytes*8,false)?,
                                _=>ref_address(&mut a,h,0,bits,false)?,
                            }
                        }
                        a.plocal(8, slot);
                        a.pstore(0, 8, 0);
                        continue;
                    }
                    // A private stack_store, stack_addr, load round trip
                    // preserves the exact source, including interior offsets
                    // and local lifetime. Still perform both memory accesses.
                    if let Home::Cell(cell, 64) = cells[&stack_slot] {
                        let h = get(arg)?;
                        // A local record may hold a niche payload. Its address
                        // needs the driver's exact payload_borrows proof above.
                        if matches!(h, Home::Input(..) | Home::Mutable(..) | Home::Slice(..) | Home::Opaque(_, false) | Home::Thin(..) | Home::Optional{..})
                            || (matches!(h, Home::Buffer(..)) && !records.contains(h))
                        {
                            if let Some(reads) = spill_reads(f, &dom, i, stack_slot, arg) {
                                match h {
                                    Home::Opaque(slot,false)|Home::Optional{slot,..}|Home::Thin(slot,..)=>{
                                        a.plocal(10,slot);
                                        a.pload(0,10,0);
                                    }
                                    Home::Slice(_)=>thin_address(&mut a,h,0,0)?,
                                    _=>result_address(&mut a,h,0)?,
                                }
                                a.plocal(10, cell);
                                a.pstore(0, 10, 0);
                                pending_reloads.extend(reads.into_iter().map(|j| (j, (cell, h))));
                                continue;
                            }
                        }
                    }
                    let value=records.integer_word(&mut a,get(arg)?,d.value_type(arg).bits())?;
                    scalar_access(
                        &mut a,
                        &mut next,
                        cells[&stack_slot],
                        d.value_type(arg),
                        Some(value),
                    )?;
                    continue;
                }
                D::StackLoad {
                    opcode: O::StackLoad,
                    stack_slot,
                    offset,
                } if buffers.contains_key(&stack_slot) && !format_cells.contains(&stack_slot) => {
                    let value = d.first_result(i);
                    let buf=buffers[&stack_slot];
                    if i32::from(offset) == 0 && d.value_type(value) == types::I64 {
                        if let Some(&h @ Home::NullableView(_, _)) = compared_views.get(&stack_slot)
                            .filter(|&&(_, store)| dom.dominates(store, i, &f.layout))
                            .and_then(|(src, _)| homes.get(src))
                        {
                            homes.insert(value, h);
                            continue;
                        }
                    }
                    if i32::from(offset)==0 && !records.contains(buf) && packed_uses.get(&value)==Some(&3) && extent(buf)?==3 && d.value_type(value)==types::I32{
                        result_address(&mut a,buf,8)?;
                        a.pread(0,8,2);a.movi(12,2);a.padd(10,8,12);a.pread(2,10,1);a.movi(12,16);a.shl(2,2,12);a.or(0,0,2);
                        homes.insert(value,save(&mut a,&mut next,0));continue;
                    }
                    let h = records.read(
                        data,
                        &mut a,
                        &mut next,
                        i,
                        buffers[&stack_slot],
                        i32::from(offset),
                        d.value_type(value),
                    )?;
                    if let (Home::Opaque(slot, false), Some(&(owner, t))) = (h, pair_reloads.get(&i)) {
                        let layout = records.layouts[&owner].clone();
                        provenance.guarded_records.insert(slot, Home::Input(slot, layout.size, 0));
                        records.layouts.insert(slot, layout);
                        pair_borrows.insert(slot);
                        pair_types.insert(slot, t);
                    }
                    // An address-taken spill still transports the original borrow
                    // on an immediate exact reload. Never look through another
                    // store, a call or a block boundary.
                    if let (Home::Opaque(slot, false), Some(prev)) = (h, f.layout.prev_inst(i)) {
                        if let D::StackStore {
                            stack_slot: src,
                            offset: pos,
                            arg,
                            ..
                        } = d.insts[prev]
                        {
                            if src == stack_slot
                                && pos == offset
                                && d.value_type(arg) == types::I64
                                && d.value_type(value) == types::I64
                            {
                                let original = get(arg)?;
                                let view = provenance.resolve(original);
                                if inputs.contains(&d.resolve_aliases(arg))
                                    && matches!(view, Home::Mutable(_, _, 0) | Home::Input(_, _, 0))
                                    && records.contains(view)
                                {
                                    if provenance.local_origin(original) {
                                        provenance.mark_local(slot);
                                    }
                                    provenance.bind(slot, view);
                                }
                            }
                        }
                    }
                    homes.insert(value, h);
                    continue;
                }
                D::StackStore {
                    stack_slot,
                    offset,
                    arg,
                    ..
                } if dyn_cells.contains(&stack_slot) => {
                    let Home::ObjectCell(slot) = buffers[&stack_slot] else {
                        unreachable!()
                    };
                    let (source, off) = match (i32::from(offset), get(arg)?) {
                        (0, Home::DynData(id, false)) => (id, 0),
                        (8, Home::VTable(id)) => {
                            let data = definitions
                                .get(&(stack_slot, 0))
                                .copied()
                                .flatten()
                                .ok_or("ambiguous dynamic receiver")?;
                            if !matches!(get(data)?,Home::DynData(root,false) if root+1==id) {
                                return Err("unpaired dynamic receiver".into());
                            }
                            (id, 16)
                        }
                        _ => return Err("invalid dynamic receiver cell".into()),
                    };
                    a.plocal(10, source);
                    a.pload(0, 10, 0);
                    a.plocal(10, slot);
                    a.pstore(0, 10, off);
                    continue;
                }
                D::StackStore {
                    arg,
                    stack_slot,
                    offset,
                    ..
                } if buffers.contains_key(&stack_slot) && !format_cells.contains(&stack_slot) => {
                    // Initialize only the inactive suffix before the typed
                    // record transfer. The tag and live payload are real stores.
                    if let Some(&(_, _, end)) = payload_tails.values().find(|(tag, _, _)| *tag == i)
                    {
                        let size = f.sized_stack_slots[stack_slot].size;
                        result_address(&mut a, buffers[&stack_slot], 6)?;
                        a.movi(0, 0);
                        for off in (8 + end.next_multiple_of(8)..size).step_by(8) {
                            a.movi(12, off as i32);
                            a.padd(10, 6, 12);
                            a.pwrite(0, 10, 8);
                        }
                    }
                    let bits = d.value_type(arg).bits();
                    if let Some(table) = local_parts.iter().find(|t| t.store == i) {
                        table.publish(&mut a, buffers[&table.table], buffers[&stack_slot])?;
                        continue;
                    }
                    if let Home::Data(id) | Home::Fields(id) = get(arg)? {
                        if data.local[&id].1.is_some() {
                            return Err("relocated literal in slice".into());
                        }
                        literal(data, &mut a, &mut sites, id, 0);
                        records.write_literal(
                            &mut a,
                            buffers[&stack_slot],
                            i32::from(offset),
                            bits,
                            data.local[&id].0.len(),
                        )?;
                        continue;
                    }
                    let dst = buffers[&stack_slot];
                    let mut value = get(arg)?;
                    if let Home::Opaque(slot, false) = value {
                        if let Some(&t) = pair_types.get(&slot) {
                            if let Some(reads) = captured_reloads(f, &dom, data, i, stack_slot, t) {
                                pair_reloads.extend(reads.into_iter().map(|j| (j, (slot, t))));
                            }
                        }
                    }
                    // A captured shared ZST reference can be rustc's
                    // alignment sentinel. Only the precise typed cell can
                    // turn that immediate into the existing empty anchor.
                    if let (Some(slot), Home::Buffer(id, _, 0), Home::Scalar(_)) =
                        (empty_token, dst, value)
                    {
                        if let Some(Scalar::Zst(align, false)) = records
                            .layouts
                            .get(&id)
                            .and_then(|l| l.field(i32::from(offset) as u32, bits).ok().flatten())
                        {
                            if sentinel(arg, align) {
                                anchor(&mut a, &mut sites)?;
                                a.plocal(10, slot);
                                a.pstore(0, 10, 0);
                                value = Home::Zst(slot, align, false);
                            }
                        }
                    }
                    records.write(data, &mut a, dst, i32::from(offset), bits, value)?;
                    continue;
                }
                D::StackStore {
                    arg,
                    stack_slot,
                    offset,
                    ..
                } => {
                    let ty = d.value_type(arg);
                    if !(ty.is_int() || ty.is_float()) || ty.bits() > 128 {
                        return Err("invalid stack field".into());
                    }
                    let at = i64::from(i32::from(offset));
                    let width = i64::from(ty.bytes());
                    // An overlapping store invalidates the entire old
                    // symbolic home, including any pointer authority.
                    stack.retain(|&(slot, pos, len), _| {
                        let keep = slot != stack_slot || pos + len <= at || pos >= at + width;
                        if !keep && (pos != at || len != width) {
                            overwritten.insert(slot);
                        }
                        keep
                    });
                    let mut h = get(arg)?;
                    if integer_returns.contains(&stack_slot) {
                        h = records.integer_word(&mut a, h, 64)?;
                    }
                    let key = (stack_slot, at, width);
                    zero_spills.retain(|&(ss, pos)| {
                        ss != stack_slot || pos + 8 <= at || at + width <= pos
                    });
                    if ty == types::I64 && sentinel(arg, 0) {
                        zero_spills.insert((stack_slot, at));
                        if at==0 && unit_returns.contains(&stack_slot) {
                            let tail=(stack_slot,8,8);
                            let id=*spills.get(&tail).ok_or("missing result error slot")?;
                            a.plocal(10,id);a.movi(0,0);a.movi(1,0);a.pstore(0,10,0);
                            let empty=Home::Opaque(id,false);
                            protected_merges.insert(tail,empty);stack.insert(tail,empty);
                        }
                    }
                    // fmt::write advances the template only on the dynamic arm.
                    // Its tag is zero and the protected allocation bounds each read.
                    if data.format_write && writes.get(&key).is_some_and(|n| *n > 1) {
                        if let Home::Template(root) = h {
                            let Home::Tail(vector, tag) = get(inputs[3])? else {
                                return Err("missing format tail".into());
                            };
                            if vector != root + 1 {
                                return Err("mismatched format template".into());
                            }
                            load(&mut a, Home::Scalar(tag), 0)?;
                            a.cmpi(0, 0);
                            guard_view(&mut a, Cond::Eq);
                            alu::constant(&mut a, 0, i64::MAX);
                            let Home::Scalar(length) = save(&mut a, &mut next, 0) else {
                                unreachable!()
                            };
                            h = Home::Slice(View {
                                root,
                                length,
                                mutable: false,
                                offset: None,
                            });
                        }
                    }
                    if let Some(&(slot, n, mutable)) = optional_slots.get(&(stack_slot, at)) {
                        if width != 8 {
                            return Err("partial optional reference store".into());
                        }
                        let dest = if let Some(&number) = variant_numbers.get(&(stack_slot, at)) {
                            variant_regs(&mut a, h, 0)?;
                            spill_variant(
                                &mut a,
                                slot,
                                optional_flags[&(stack_slot, at)],
                                number,
                                0,
                            )
                        } else if matches!(returns_abi, Returns::TaggedRaw(..)) {
                            raw_pair(&mut a, h, n, mutable, 0)?;
                            spill_raw(
                                &mut a,
                                slot,
                                optional_flags[&(stack_slot, at)],
                                0,
                                n,
                                mutable,
                            )
                        } else if let Some(&length) = view_bounds.get(&(stack_slot, at)) {
                            if let Home::Data(id) = h {
                                if mutable || data.local[&id].1.is_some() {
                                    return Err("invalid nullable slice view".into());
                                }
                                literal(data, &mut a, &mut sites, id, 0);
                                alu::constant(&mut a, 2, data.local[&id].0.len() as i64);
                                a.movi(3, 1);
                            } else {
                                send_nullable_view(&mut a, 1, h, None, mutable, 0)?;
                            }
                            spill_nullable_view(
                                &mut a,
                                slot,
                                optional_flags[&(stack_slot, at)],
                                length,
                                mutable,
                            )
                        } else {
                            optional_result(&mut a, h, n, mutable)?;
                            spill_optional(
                                &mut a,
                                slot,
                                n,
                                optional_flags[&(stack_slot, at)],
                                mutable,
                            )
                        };
                        merged.insert(key, dest);
                        stack.insert(key, dest);
                        continue;
                    }
                    // Reused scalar storage is independent of the tag cell.
                    // A local borrow must retain its original lifetime proof.
                    if let Some(&slot) = spills.get(&key) {
                        let output = pointer_returns.contains(&stack_slot);
                        let store = match h {
                            Home::Optional {
                                bytes,
                                mutable,
                                slot,
                                ..
                            } if output
                                && incoming_options.contains(&slot)
                                && matches!(returns_abi, Returns::TaggedPointer)
                                && data.null_first_pointer =>
                            {
                                optional_address(&mut a, h, bytes, mutable)?;
                                true
                            }
                            Home::Mutable(..) | Home::Input(..)
                                if output
                                    && matches!(returns_abi, Returns::TaggedPointer)
                                    && !provenance.local_origin(h)
                                    && data.record_borrow.is_some_and(|(layout, write)| {
                                        (!write || matches!(h, Home::Mutable(..)))
                                            && records.shared_base(h, layout, data)
                                    }) =>
                            {
                                result_address(&mut a, h, 0)?;
                                true
                            }
                            Home::Thin(id, n, write)
                                if !provenance.local(id)
                                    && (output || data.in_place_collect
                                        || (!write
                                            && recursive_spills.contains(&key)
                                            && matches!(returns_abi, Returns::Thin(width) if *width == n))) =>
                            {
                                a.plocal(10, id);
                                a.pload(0, 10, 0);
                                true
                            }
                            Home::DynData(id, _) | Home::VTable(id)
                                if output && matches!(returns_abi, Returns::TaggedPair) =>
                            {
                                // The erased result can only transport a complete
                                // trait object from one protected producer.
                                let first = if at == 0 {
                                    Some(i)
                                } else {
                                    f.layout.prev_inst(i)
                                };
                                let Some((_, [receiver, table])) =
                                    first.and_then(|j| stored_pair(f, j))
                                else {
                                    return Err("missing trait object companion".into());
                                };
                                if !matches!((get(receiver)?,get(table)?),
                                    (Home::DynData(root,_),Home::VTable(t)) if root+1==t && !provenance.local(root))
                                {
                                    return Err("unpaired trait object result".into());
                                }
                                a.plocal(10, id);
                                a.pload(0, 10, 0);
                                true
                            }
                            Home::Opaque(id, false) if !provenance.local(id) => {
                                a.plocal(10, id);
                                a.pload(0, 10, 0);
                                true
                            }
                            Home::NullableView(view, present)
                                if output
                                    && returns_abi.mixed() == Some((0, Scalar::Opaque))
                                    && !provenance.local_origin(h) =>
                            {
                                load(&mut a, Home::Scalar(present), 12)?;
                                a.cmpi(12, 1);
                                guard_view(&mut a, Cond::Eq);
                                thin_address(&mut a, Home::Slice(view), 0, 0)?;
                                true
                            }
                            Home::Slice(_)
                                if output
                                    && returns_abi.mixed() == Some((0, Scalar::Opaque))
                                    && !provenance.local_origin(h) =>
                            {
                                thin_address(&mut a, h, 0, 0)?;
                                true
                            }
                            Home::Scalar(id)
                                if nullable_spills.contains(&stack_slot)
                                    && (sentinel(arg, 0)
                                        || records.null_constants.contains(&id)) =>
                            {
                                a.movi(0, 0);
                                a.movi(1, 0);
                                true
                            }
                            Home::Scalar(_)
                                if output
                                    && data.null_first_pointer
                                    && at == 0
                                    && sentinel(arg, 0) =>
                            {
                                a.movi(0, 0);
                                a.movi(1, 0);
                                // None writes only the niche. Define its inactive
                                // companion here, never on a live payload path.
                                let tail = (stack_slot, 8, 8);
                                if matches!(returns_abi, Returns::TaggedPair) {
                                    let id =
                                        *spills.get(&tail).ok_or("missing second result tag")?;
                                    a.plocal(10, id);
                                    a.pstore(0, 10, 0);
                                    let empty = Home::Opaque(id, false);
                                    protected_merges.insert(tail, empty);
                                    stack.insert(tail, empty);
                                } else if result.len() == 2 {
                                    let dst =
                                        *merged.entry(tail).or_insert_with(|| reserve(&mut next));
                                    store(&mut a, dst, 0);
                                    stack.insert(tail, dst);
                                }
                                true
                            }
                            _ => false,
                        };
                        if store {
                            a.plocal(10, slot);
                            a.pstore(0, 10, 0);
                            h = Home::Opaque(slot, false);
                            protected_merges.insert(key, h);
                        }
                    }
                    // A loop cursor initialized from a checked optional
                    // borrow needs a stable offset for its back edge.
                    if writes.get(&key).is_some_and(|n| *n > 1) {
                        if let Home::NullableView(view, present) = h {
                            load(&mut a, Home::Scalar(present), 12)?;
                            a.cmpi(12, 1);
                            guard_view(&mut a, Cond::Eq);
                            h = Home::Slice(view);
                        }
                    }
                    // Paths through a slice pattern may select different
                    // positions in the same root. Merge only the offsets.
                    if let (
                        Home::Raw(view) | Home::Slice(view) | Home::PtrCursor(view) | Home::PartCursor(view),
                        true,
                    ) = (h, writes.get(&key).is_some_and(|n| *n > 1))
                    {
                        if let Some(&dest) = merged.get(&key) {
                            let other = match (h, dest) {
                                (Home::Raw(_),Home::Raw(v)) | (Home::Slice(_), Home::Slice(v))
                                | (Home::PartCursor(_), Home::PartCursor(v))
                                | (Home::PtrCursor(_), Home::PtrCursor(v)) => v,
                                _ => return Err("incompatible slice cursor merge".into()),
                            };
                            view.position(&mut a, 0)?;
                            if view.root != other.root
                                || view.length != other.length
                                || view.mutable != other.mutable
                            {
                                return Err("different slice roots at merge".into());
                            }
                            store(
                                &mut a,
                                Home::Scalar(other.offset.ok_or("missing slice displacement")?),
                                0,
                            );
                            h = dest;
                        } else {
                            h = view.snapshot_cursor(&mut a, &mut next, h)?;
                            merged.insert(key, h);
                        }
                    }
                    if (merged.contains_key(&key) || writes.get(&key).is_some_and(|n| *n > 1))
                        && matches!(h, Home::Scalar(_) | Home::Wide(..))
                    {
                        if width == 16 {
                            load_wide(&mut a, h, 0)?;
                        } else {
                            load(&mut a, h, 0)?;
                        }
                        if let Some(&dest) = merged.get(&key) {
                            match dest {
                                Home::Scalar(_) if width <= 8 => store(&mut a, dest, 0),
                                Home::Wide(lo, hi) if width == 16 => {
                                    store(&mut a, Home::Scalar(lo), 0);
                                    store(&mut a, Home::Scalar(hi), 1);
                                }
                                _ => return Err("inconsistent stack merge width".into()),
                            }
                            h = dest;
                        } else {
                            h = if width == 16 {
                                save_wide(&mut a, &mut next, 0)
                            } else {
                                save(&mut a, &mut next, 0)
                            };
                            merged.insert(key, h);
                        }
                    }
                    stack.insert(key, h);
                    continue;
                }
                D::StackLoad {
                    stack_slot, offset, ..
                } => {
                    let ty = d.value_type(d.first_result(i));
                    if !(ty.is_int() || ty.is_float()) || ty.bits() > 128 {
                        return Err("invalid stack field".into());
                    }
                    let key = (
                        stack_slot,
                        i64::from(i32::from(offset)),
                        i64::from(ty.bytes()),
                    );
                    let Some(&h) = stack.get(&key) else {
                        let (slot, start, width) = key;
                        if ty==types::I8 && (0..3).contains(&start) {
                            if let Some(&packed)=stack.get(&(slot,0,8)) {
                                if records.packed_byte(&mut a,packed,start as u32)? {
                                    homes.insert(d.first_result(i),save(&mut a,&mut next,0));
                                    continue;
                                }
                            }
                        }
                        let size = i64::from(f.sized_stack_slots[slot].size);
                        let partial = packed_uses.get(&d.first_result(i)).copied().filter(|&n| {
                            start == 0
                                && n == size
                                && width == (n as u64).next_power_of_two() as i64
                        });
                        // Require every live byte, excluding only rustc-proven
                        // tail padding of a single-use aggregate move.
                        let tail = payload_tails
                            .get(&d.first_result(i))
                            .filter(|_| !nonlocal.contains(&slot) && !overwritten.contains(&slot));
                        let end = tail
                            .map_or(start + partial.unwrap_or(width), |(_, _, n)| i64::from(*n));
                        let unknown = || {
                            format!(
                                "unknown stack value at {slot}+{start} ({width} bytes) in {block}"
                            )
                        };
                        if !matches!(width, 1 | 2 | 4 | 8 | 16)
                            || start < 0
                            || end > i64::from(f.sized_stack_slots[slot].size)
                        {
                            return Err(unknown());
                        }
                        // Only a pointer-free Rust ABI cast may have padding
                        // or inactive variant bytes. Require a local construction
                        // in this block so a join cannot silently lose a field.
                        let cast = (packed_return || partial.is_some())
                            && !nonlocal.contains(&slot)
                            && !overwritten.contains(&slot)
                            && start == 0
                            && end == i64::from(f.sized_stack_slots[slot].size)
                            && (partial.is_some() || f.layout.last_inst(block).is_some_and(|term| {
                                d.insts[term].opcode() == O::Return
                                    && matches!(d.inst_args(term), [v] if d.resolve_aliases(*v) == d.first_result(i))
                            }));
                        let output_word = (width==8 && size==16 && start==0 && payload_words.contains(&d.first_result(i))
                            && !nonlocal.contains(&slot) && !overwritten.contains(&slot)
                            && stack.contains_key(&(slot,0,1)) && stack.contains_key(&(slot,1,1)) && stack.contains_key(&(slot,8,8)))
                            || width == 8
                            && !result_words.is_empty()
                            && size == i64::from(result_size(returns_abi))
                            && !nonlocal.contains(&slot)
                            && !overwritten.contains(&slot)
                            && result_words.contains(&(d.first_result(i), start as i32));
                        let niche=width==8 && start+8==size && !nonlocal.contains(&slot) && !overwritten.contains(&slot)
                            && stores.get(&slot)==Some(&1) && stack.contains_key(&(slot,start,1))
                            && definitions.get(&(slot,start as i32)).copied().flatten().is_some_and(|v|
                                data.byte_niches.iter().any(|&(n,p,k)|i64::from(n)==size && i64::from(p)==start && sentinel(v,k as u32)));
                        let mut covered = 0;
                        a.movi(0, 0);
                        if width == 16 {
                            a.movi(1, 0);
                        }
                        for (&(s, pos, len), &home) in &stack {
                            if s != slot || pos >= end || pos + len <= start {
                                continue;
                            }
                            // Wide values live in two independent spill slots. Intersect
                            // each word separately, including unaligned reads across bit 63.
                            // Never disassemble protected homes into numeric bytes.
                            let (first, second) = match home {
                                Home::Scalar(word) if len <= 8 => (word, None),
                                Home::Wide(lo, hi) if len == 16 => (lo, Some(hi)),
                                _ => return Err(unknown()),
                            };
                            for (k, word) in std::iter::once(first).chain(second).enumerate() {
                                let pos = pos + 8 * k as i64;
                                let len = len.min(8);
                                if pos >= end || pos + len <= start {
                                    continue;
                                }
                                let home = Home::Scalar(word);
                                // A field can be a subrange of a packed store.
                                // Extract only the intersecting little-endian bytes.
                                let skip = (start - pos).max(0);
                                let len = (pos + len).min(end) - pos - skip;
                                let pos = pos + skip;
                                covered += len;
                                // Mask sign extension before packing little-endian
                                // bytes. Also handle fields straddling a word.
                                load(&mut a, home, 2)?;
                                if skip != 0 {
                                    a.movi(12, (skip * 8) as i32);
                                    a.shr(2, 2, 12);
                                }
                                extend(&mut a, 2, (len * 8) as u32, false);
                                let word = ((pos - start) / 8) as u8;
                                let shift = (((pos - start) % 8) * 8) as i32;
                                if shift + len as i32 * 8 > 64 {
                                    a.movi(12, 64 - shift);
                                    a.shr(3, 2, 12);
                                    a.or(1, 1, 3);
                                }
                                if shift != 0 {
                                    a.movi(12, shift);
                                    a.shl(2, 2, 12);
                                }
                                a.or(word, word, 2);
                            }
                        }
                        if covered == 0 || (covered != end - start && !cast && !output_word && !niche) {
                            return Err(unknown());
                        }
                        let packed = if width == 16 {
                            save_wide(&mut a, &mut next, 0)
                        } else {
                            save(&mut a, &mut next, 0)
                        };
                        homes.insert(d.first_result(i), packed);
                        continue;
                    };
                    // Preserve SSA snapshots across subsequent writes.
                    let value = if merged.get(&key) == Some(&h)
                        || protected_merges.get(&key) == Some(&h)
                    {
                        if let Home::Opaque(id, false) = h {
                            let slot = *snapshots.get(&i).ok_or("missing protected snapshot")?;
                            if !pointer_returns.contains(&stack_slot) {
                                provenance.join(
                                    slot,
                                    &spill_sources[&key],
                                    &homes,
                                    &mut records,
                                    data,
                                );
                            }
                            a.plocal(10, id);
                            a.pload(0, 10, 0);
                            a.plocal(10, slot);
                            a.pstore(0, 10, 0);
                            if recursive_spills.contains(&key) {
                                if let Returns::Thin(width) = returns_abi {
                                    Home::Thin(slot, *width, false)
                                } else {
                                    // A raw result does not authorize field loads.
                                    // Check presence at a consuming record call.
                                    provenance.guarded_record(
                                        &mut records,
                                        data,
                                        slot,
                                        data.recursive_record.map(|lane| (lane, false)).as_ref(),
                                    )?;
                                    Home::Opaque(slot, false)
                                }
                            } else {
                                Home::Opaque(slot, false)
                            }
                        } else if let Home::NullableView(view, _) = h {
                            send_nullable_view(&mut a, 1, h, None, view.mutable, 0)?;
                            save_nullable_view(&mut a, &mut next, optional_loads[&i], view.mutable)
                                .0
                        } else if matches!(h, Home::Variant(..)) {
                            variant_regs(&mut a, h, 0)?;
                            save_variant(&mut a, &mut next, optional_loads[&i], 0)
                        } else if let Home::RawPayload(_, _, n, w) = h {
                            raw_pair(&mut a, h, n, w, 0)?;
                            let Home::Scalar(p) = reserve(&mut next) else {
                                unreachable!()
                            };
                            spill_raw(&mut a, optional_loads[&i], p, 0, n, w)
                        } else if let Home::Optional { bytes, mutable, .. } = h {
                            optional_address(&mut a, h, bytes, mutable)?;
                            save_optional(&mut a, &mut next, optional_loads[&i], bytes, mutable)
                        } else if let Home::Raw(view) | Home::Slice(view)
                        | Home::PtrCursor(view)
                        | Home::PartCursor(view) = h
                        {
                            view.snapshot_cursor(&mut a, &mut next, h)?
                        } else if ty.bits() == 128 {
                            load_wide(&mut a, h, 0)?;
                            save_wide(&mut a, &mut next, 0)
                        } else {
                            load(&mut a, h, 0)?;
                            save(&mut a, &mut next, 0)
                        }
                    } else {
                        h
                    };
                    if ty == types::I64 && zero_spills.contains(&(stack_slot, key.1)) {
                        if let Home::Scalar(slot) = value {
                            records.null_constants.insert(slot);
                        }
                    }
                    homes.insert(d.first_result(i), value);
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    ..
                } if matches!(get(arg)?, Home::StaticSlice(_)) => {
                    let Home::StaticSlice(id) = get(arg)? else {
                        unreachable!()
                    };
                    let value = d.first_result(i);
                    if d.value_type(value) != types::I64 {
                        return Err("invalid promoted slice load".into());
                    }
                    if data.local[&id].0.is_empty() {
                        return Err("invalid empty option load".into());
                    }
                    let stride = data.promoted_slices[&id];
                    let n = data.local[&id].0.len() as i64 / i64::from(stride);
                    let h = match i32::from(offset) {
                        0 => {
                            literal(data, &mut a, &mut sites, id, 0);
                            alu::constant(&mut a, 2, n);
                            save_slice(&mut a, &mut next, 0, indexed_literals[&id], stride, false).0
                        }
                        8 => {
                            alu::constant(&mut a, 0, n);
                            save(&mut a, &mut next, 0)
                        }
                        _ => return Err("invalid promoted slice offset".into()),
                    };
                    homes.insert(value, h);
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if matches!(get(arg)?, Home::Fields(_))
                    || ((!flags.notrap()
                        || d.value_type(d.first_result(i)) != types::I8
                        || i32::from(offset) != 0)
                        && matches!(get(arg)?, Home::Data(_))) =>
                {
                    // A missing notrap flag requires proof from the allocation.
                    // Only immutable, relocation-free bytes may be folded.
                    let (Home::Fields(id) | Home::Data(id)) = get(arg)? else {
                        unreachable!()
                    };
                    let (bytes, file, _) = &data.local[&id];
                    let value = d.first_result(i);
                    let ty = d.value_type(value);
                    if file.is_some()
                        || !(ty.is_int() || ty.is_float())
                        || !matches!(ty.bytes(), 1 | 2 | 4 | 8 | 16)
                    {
                        return Err("invalid constant field".into());
                    }
                    let start =
                        usize::try_from(i32::from(offset)).map_err(|_| "negative field offset")?;
                    // cg_clif rounds a packed argument up to its register
                    // width. Read only the ABI-proven bytes and zero the rest.
                    let width = ty.bytes() as usize;
                    let len = match packed_uses.get(&value) {
                        Some(&n)
                            if start == 0
                                && n as usize == bytes.len()
                                && bytes.len().next_power_of_two() == width =>
                        {
                            bytes.len()
                        }
                        _ => width,
                    };
                    let field = bytes
                        .get(start..start + len)
                        .ok_or("constant field out of bounds")?;
                    if len == 16 {
                        for (r, bytes) in field.chunks_exact(8).enumerate() {
                            alu::constant(
                                &mut a,
                                r as u8,
                                i64::from_le_bytes(bytes.try_into().unwrap()),
                            );
                        }
                        homes.insert(d.first_result(i), save_wide(&mut a, &mut next, 0));
                        continue;
                    }
                    let mut word = [0; 8];
                    word[..len].copy_from_slice(field);
                    alu::constant(&mut a, 0, i64::from_le_bytes(word));
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if matches!(get(arg)?, Home::ArrayTable(..)) => {
                    let Home::ArrayTable(slot, n) = get(arg)? else {
                        unreachable!()
                    };
                    if !flags.notrap() || i32::from(offset) != 0 || !matches(d.first_result(i), 64)
                    {
                        return Err("invalid array table load".into());
                    }
                    homes.insert(d.first_result(i), Home::Input(slot, n, 0));
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap()
                    && (matches!(get(arg)?, Home::Part(_))
                        || matches!(get(arg)?, Home::Optional { slot, .. } if part_refs.contains(&slot))) =>
                {
                    let h = get(arg)?;
                    let v = d.first_result(i);
                    let off = i32::from(offset);
                    let bits = d.value_type(v).bits();
                    // The Copy arm of Part::len also projects its unused data
                    // pointer. Never read the pointer field as an integer.
                    // Zero's count may only appear as a branch argument.
                    if off == 8
                        && bits == 64
                        && !edges.contains_key(&v)
                        && !f.layout.blocks().any(|b| {
                            f.layout.block_insts(b).any(|inst| {
                                d.inst_args(inst).iter().any(|x| d.resolve_aliases(*x) == v)
                            })
                        })
                    {
                        continue;
                    }
                    if let Home::Part(slot) = h {
                        a.plocal(10, slot);
                        a.pload(8, 10, 0);
                    } else {
                        optional_at(&mut a, h, 0, false, 8, 2)?;
                        a.cmpi(2, 1);
                        guard_view(&mut a, Cond::Eq);
                    }
                    a.pread(0, 8, 2);
                    a.cmpi(0, 2);
                    guard_view(&mut a, Cond::Ule);
                    if let Some(&cell) = part_pairs.get(&i) {
                        // Only the active Copy arm owns the tagged pointer at +32.
                        a.cmpi(0, 2);
                        guard_view(&mut a, Cond::Eq);
                        a.movi(12, 16);
                        a.padd(10, 8, 12);
                        a.pread(2, 10, 8);
                        a.pload(0, 8, 32);
                        let (ptr, len) = save_slice(&mut a, &mut next, 0, cell, 1, false);
                        homes.insert(v, ptr);
                        homes.insert(d.first_result(insts.next().unwrap()), len);
                        continue;
                    }
                    if (off, bits) != (0, 16) {
                        let tag = match (off, bits) {
                            (8, 64) => 0,
                            (2, 16) => 1,
                            (16, 64) => 2,
                            _ => return Err("unsupported Part field".into()),
                        };
                        a.cmpi(0, tag);
                        guard_view(&mut a, Cond::Eq);
                        a.movi(12, off);
                        a.padd(10, 8, 12);
                        a.pread(0, 10, (bits / 8) as u64);
                    }
                    homes.insert(v, save(&mut a, &mut next, 0));
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if matches!(get(arg)?, Home::Opaque(..) | Home::PanicLocationField(_)) => {
                    if let Home::Opaque(slot,false)=get(arg)? {
                        if flags.notrap() && i32::from(offset)==0 && matches(d.first_result(i),8) && records.byte_refs.contains(&slot) {
                            a.plocal(10,slot);
                            a.pload(8,10,0);
                            a.pread(0,8,1);
                            homes.insert(d.first_result(i),save(&mut a,&mut next,0));
                            continue;
                        }
                    }
                    if let Some(&(index, physical, kind)) = verified_loads.get(&i) {
                        // A split logical offset must not be added twice.
                        // Select the physical scalar or tag from the original base.
                        let base = projection_bases.get(&i).copied().unwrap_or(arg);
                        let slot = match get(base)? {
                            Home::Opaque(slot, false) => slot,
                            Home::PanicLocationField(slot)
                                if (index, physical, kind) == (0, 16, Scalar::Opaque)
                                    && i32::from(offset) == 0 =>
                            {
                                slot
                            }
                            _ => return Err("invalid opaque receiver".into()),
                        };
                        if Home::Opaque(slot, false) != get(inputs[index])? {
                            return Err("opaque receiver changed".into());
                        }
                        let v = d.first_result(i);
                        a.plocal(10, slot);
                        a.pload(8, 10, 0);
                        let h = if let Scalar::Int(bits, false) = kind {
                            if !matches(v, bits) {
                                return Err("partial opaque scalar load".into());
                            }
                            a.movi(12, physical);
                            a.padd(8, 8, 12);
                            a.pread(0, 8, u64::from(bits / 8));
                            save(&mut a, &mut next, 0)
                        } else {
                            if !matches(v, 64) {
                                return Err("partial opaque pointer load".into());
                            }
                            let cell = raw_loads[&i];
                            a.pload(0, 8, physical);
                            a.plocal(10, cell);
                            a.pstore(0, 10, 0);
                            match kind {
                                Scalar::Opaque => {
                                    if let Ok(pos)=u32::try_from(i32::from(offset)) {
                                        if base == arg && index == 0 && shared.as_ref().is_some_and(|l|
                                            l.shared_projection(pos as i32 + 8, 64)
                                                == Some((pos as i32 + 8, Scalar::Int(64, false))))
                                        {
                                            if let Some(&(lane, width)) = data.input_descriptors.get(&index)
                                                .and_then(|&id| data.descriptors[id].boxed_slices.get(&pos))
                                            {
                                                let layout = record::Layout::argument(lane, data)
                                                    .ok_or("missing boxed slice layout")?;
                                                a.movi(12, pos as i32 + 8);
                                                a.padd(10, 8, 12);
                                                a.pread(2, 10, 8);
                                                check_span(&mut a, 0, layout.physical());
                                                let count = save(&mut a, &mut next, 2);
                                                boxed_slices.insert(cell, (layout, count, width));
                                            }
                                        }
                                        if base==arg && index==0 && data.input_descriptors.get(&index).is_some_and(|&id| data.descriptors[id].bytes.contains(&pos))
                                            && shared.as_ref().is_some_and(|l|l.shared_projection(pos as i32+8,64)==Some((pos as i32+8,Scalar::Int(64,false)))) {
                                            a.movi(12,pos as i32+8);
                                            a.padd(10,8,12);
                                            a.pread(2,10,8);
                                            check_span(&mut a,0,1);
                                            let Home::Scalar(length)=save(&mut a,&mut next,2) else{unreachable!()};
                                            a.movi(6,1);
                                            let present=save(&mut a,&mut next,6);
                                            records.byte_snapshots.insert(cell,(View{root:cell,length,mutable:false,offset:None},present));
                                        }
                                    }
                                    if let Some(&(s, child)) = referents.get(&i) {
                                        let layout = record::Layout::argument(s, data)
                                            .ok_or("missing referenced layout")?;
                                        records.attach(cell, child, data);
                                        provenance.bind(cell, Home::Input(cell, layout.size, 0));
                                        records.layouts.insert(cell, layout);
                                    }
                                    Home::Opaque(cell, false)
                                }
                                Scalar::Thin(n, false) => Home::Thin(cell, n, false),
                                Scalar::FormatRef => Home::FormatRef(cell, false),
                                Scalar::Zst(n, false) => Home::Zst(cell, n, false),
                                Scalar::Aggregate(n) => Home::Input(cell, n, 0),
                                Scalar::DynData(false) => Home::DynData(cell, false),
                                Scalar::VTable => Home::VTable(cell),
                                _ => return Err("invalid opaque projection".into()),
                            }
                        };
                        homes.insert(v, h);
                        continue;
                    }
                    if data.pointer_cells != 0
                        && flags.notrap()
                        && i32::from(offset) == 0
                        && get(arg)? == get(inputs[0])?
                        && matches(d.first_result(i), 64)
                    {
                        let Home::Opaque(slot, false) = get(arg)? else {
                            return Err("erased receiver".into());
                        };
                        a.plocal(10, slot);
                        a.pload(8, 10, 0);
                        a.pload(0, 8, 0);
                        let cell = raw_loads[&i];
                        a.plocal(10, cell);
                        a.pstore(0, 10, 0);
                        homes.insert(
                            d.first_result(i),
                            if data.arc_strong {
                                Home::Thin(cell, 8, true)
                            } else {
                                Home::Thin(cell, 0, false)
                            },
                        );
                        continue;
                    }
                    if let (true, Home::Opaque(slot, false), Some(def)) = (flags.notrap(), get(arg)?, source(arg)) {
                        if let Some(&(root, tag)) = parent_reads.get(&i) {
                            if slot != root {
                                let reload = d
                                    .value_def(d.resolve_aliases(arg))
                                    .inst()
                                    .ok_or("missing leaf reload")?;
                                let prev = f.layout.prev_inst(reload).ok_or("missing leaf spill")?;
                                let (
                                    D::StackLoad {
                                        stack_slot, offset, ..
                                    },
                                    D::StackStore {
                                        stack_slot: dst,
                                        offset: at,
                                        arg: val,
                                        ..
                                    },
                                ) = (d.insts[reload], d.insts[prev])
                                else {
                                    return Err("changed parent link receiver".into());
                                };
                                if dst != stack_slot || at != offset || get(val)? != Home::Thin(root, 0, false) {
                                    return Err("changed parent link receiver".into());
                                }
                            }
                            let cell = raw_loads[&i];
                            load_parent(&mut a, slot, tag, get(inputs[1])?)?;
                            a.plocal(10, cell);
                            a.pstore(0, 10, 0);
                            homes.insert(d.first_result(i), Home::Opaque(cell, false));
                            continue;
                        }
                        if let Some((tag, at)) = data.parent_index {
                            if verified_loads.get(&def) == Some(&(1, 0, Scalar::Opaque))
                                && raw_loads.get(&def) == Some(&slot)
                                && i32::from(offset) == at as i32
                                && matches(d.first_result(i), 16)
                            {
                                let Home::Opaque(p, false) = get(inputs[2])? else {
                                    return Err("invalid parent cell".into());
                                };
                                // parent_idx is initialized only for this live parent.
                                load_parent(&mut a, slot, tag, get(inputs[0])?)?;
                                a.or(6, 0, 1);
                                a.cmpi(6, 0);
                                guard_view(&mut a, Cond::Ne);
                                a.plocal(10, p);
                                a.pload(4, 10, 0);
                                a.pload(2, 4, 0);
                                for j in 0..2 {
                                    a.cmp(j, 2 + j);
                                    guard_view(&mut a, Cond::Eq);
                                }
                                alu::constant(&mut a, 12, i64::from(at));
                                a.padd(10, 8, 12);
                                a.pread(0, 10, 2);
                                homes.insert(d.first_result(i), save(&mut a, &mut next, 0));
                                continue;
                            }
                        }
                    }
                    // A call can mutate the boxed record through a projected
                    // borrow. Read the committed field from the owner, never
                    // from the temporary or an adjusted pointer.
                    let v = d.first_result(i);
                    let ty = d.value_type(v);
                    let at = i32::from(offset);
                    let boxed_field = || {
                        if !flags.notrap() || !ty.is_int() || data.boxed_integers.is_empty() {
                            return None;
                        }
                        let Home::Opaque(slot, false) = get(arg).ok()? else {
                            return None;
                        };
                        let call = source(arg)?;
                        let D::Call { func_ref, .. } = d.insts[call] else {
                            return None;
                        };
                        let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
                            return None;
                        };
                        let id = f.params.user_named_funcs()[k].index;
                        if returned.get(&call) != Some(&slot)
                            || !data.boxed_integers.contains(&(
                                id,
                                u32::try_from(at).ok()?,
                                ty.bits(),
                            ))
                        {
                            return None;
                        }
                        let &view = provenance.guarded_records.get(&slot)?;
                        let (_, Scalar::Int(..)) = records
                            .layouts
                            .get(&slot)?
                            .shared_projection(at, ty.bits())?
                        else {
                            return None;
                        };
                        Some((slot, view))
                    };
                    if let Some((slot, view)) = boxed_field() {
                        pointer_truth(&mut a, slot);
                        a.cmpi(0, 0);
                        guard_view(&mut a, Cond::Ne);
                        let h = records.read(data, &mut a, &mut next, i, view, at, ty)?;
                        homes.insert(v, h);
                        continue;
                    }
                    // Resolve only a complete, unambiguous field of a proven referent.
                    if let Home::Opaque(id, false) = get(arg)? {
                        if let Some(h) = provenance.view(id) {
                            let value = d.first_result(i);
                            let ty = d.value_type(value);
                            if flags.notrap()
                                && ty.is_int()
                                && matches!(ty.bits(), 16 | 32 | 64)
                                && records.integer_copy(f, value, h, at)
                            {
                                let loaded =
                                    read_field(&mut a, &mut next, h, at, ty, !flags.aligned())?;
                                homes.insert(value, loaded);
                                continue;
                            }
                            let recursive=if let Home::Input(root,_,pos)=h {
                                records.recursive_boxes.get(&root).and_then(|(l,fields)|{
                                    let addr=pos.checked_add_signed(at)?;
                                    (ty.bits()==64 && l.fields.contains(&(addr,Scalar::Opaque)) && fields.iter().any(|&(p,_)|p==addr)).then(||(root,l.clone(),fields.clone(),addr))
                                })
                            }else{None};
                            if flags.notrap()
                                && ty.is_int()
                                && (recursive.is_some() || records.shared_load(h, i32::from(offset), ty.bits()) || matches!(records.endpoint(h,at,ty.bits()),Ok(Some((_,false,_,Scalar::MaybeIter(..))))))
                            {
                                if let Some((root,_,fields,pos))=&recursive {
                                    a.plocal(10,*root);
                                    a.pload(8,10,0);
                                    a.pread(0,8,8);
                                    let mut valid=vec![];
                                    for &(off,value) in fields {
                                        if off==*pos {
                                            a.cmpi(0,value);
                                            valid.push(a.here());
                                            a.bcc(Cond::Eq,0);
                                        }
                                    }
                                    guard_view(&mut a,Cond::Eq);
                                    let end=a.here();
                                    for site in valid {patch(&mut a,site,Cond::Eq,end)?;}
                                }
                                let loaded = records.read(
                                    data,
                                    &mut a,
                                    &mut next,
                                    i,
                                    h,
                                    i32::from(offset),
                                    ty,
                                )?;
                                if let (Some((_,layout,_,_)),Home::Opaque(cell,false))=(recursive,loaded) {
                                    provenance.bind(cell,Home::Input(cell,layout.size,0));
                                    records.layouts.insert(cell,layout);
                                }
                                if let Some((cell, view)) = records.borrowed_field(
                                    data,
                                    h,
                                    i32::from(offset),
                                    loaded,
                                    false,
                                ) {
                                    provenance.bind(cell, view);
                                }
                                homes.insert(value, loaded);
                                continue;
                            }
                        }
                    }
                    // Check the returned pair again at each read. A nullable
                    // borrow grants no access to unrelated fields or writes.
                    if let Home::Opaque(slot, false) = get(arg)? {
                        if flags.notrap() && ty == types::I64 && matches!(at, 0 | 8)
                            && records.leading_slices.contains_key(&slot)
                        {
                            if let Some(&h @ Home::Input(root, _, 0)) = provenance.guarded_records.get(&slot) {
                                if root == slot && records.shared_load(h, at, 64) {
                                    pointer_truth(&mut a, slot);
                                    a.cmpi(0, 0);
                                    guard_view(&mut a, Cond::Ne);
                                    let loaded = records.read(data, &mut a, &mut next, i, h, at, ty)?;
                                    homes.insert(v, loaded);
                                    continue;
                                }
                            }
                        }
                    }
                    // Check presence on the same tagged pair before reading
                    // the enum tag. This does not grant a payload projection.
                    if let (Home::Opaque(slot, false), Some((root, tag, _))) = (get(arg)?, enum_result(arg)) {
                        if flags.notrap() && ty == types::I8 && slot == root
                            && u32::try_from(at) == Ok(tag)
                            && matches!(provenance.guarded_records.get(&slot),
                                Some(Home::Input(id, n, 0)) if *id == slot && tag < *n)
                        {
                            pointer_truth(&mut a, slot);
                            a.cmpi(0, 0);
                            guard_view(&mut a, Cond::Ne);
                            a.plocal(10, slot);
                            a.pload(2, 10, 0);
                            a.movi(12, at);
                            a.padd(2, 2, 12);
                            a.pread(0, 2, 1);
                            homes.insert(v, save(&mut a, &mut next, 0));
                            continue;
                        }
                    }
                    // A niche pair proves presence only on its own reference lane.
                    // Recheck that lane before each declared numeric field read.
                    if let Home::Opaque(id,false)=get(arg)? {
                        if flags.notrap() && pair_borrows.contains(&id) && ty.is_int() {
                            if let Some(&h @ Home::Input(root,_,0))=provenance.guarded_records.get(&id){
                                if matches!(records.layouts[&root].shared_projection(at,ty.bits()),Some((_,Scalar::Int(..)))){
                                    pointer_truth(&mut a,id);a.cmpi(0,0);guard_view(&mut a,Cond::Ne);
                                    let h=records.read(data,&mut a,&mut next,i,h,at,ty)?;
                                    homes.insert(v,h);continue;
                                }
                            }
                        }
                    }
                    // Recover field access only for unerased, typed backing.
                    if let Home::Opaque(id, false) = get(arg)? {
                        if let Some(&h @ Home::Input(root, ..)) = provenance.backing(id) {
                            if flags.notrap() && records.typed_roots.contains(&root) {
                                let value = d.first_result(i);
                                let h = records.read(
                                    data,
                                    &mut a,
                                    &mut next,
                                    i,
                                    h,
                                    i32::from(offset),
                                    d.value_type(value),
                                )?;
                                homes.insert(value, h);
                                continue;
                            }
                        }
                    }
                    if !flags.notrap()
                        || !matches!(
                            returns_abi,
                            Returns::Opaque {
                                borrow: Some(_),
                                ..
                            }
                        )
                        || d.resolve_aliases(arg) != inputs[0]
                        || i32::from(offset) != 0
                        || !matches(d.first_result(i), 64)
                    {
                        return Err("opaque NonNull byte access".into());
                    }
                    homes.insert(d.first_result(i), get(arg)?);
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap() && matches!(get(arg)?, Home::Slice(_) | Home::Raw(_)) => {
                    if matches!(
                        returns_abi,
                        Returns::NonNull {
                            borrow: Some(_),
                            ..
                        }
                    ) && d.resolve_aliases(arg) == inputs[0]
                    {
                        if i32::from(offset) != 0 || !matches(d.first_result(i), 64) {
                            return Err("partial NonNull receiver load".into());
                        }
                        homes.insert(d.first_result(i), get(arg)?);
                        continue;
                    }
                    let (Home::Slice(view) | Home::Raw(view)) = get(arg)? else {
                        unreachable!()
                    };
                    let v = d.first_result(i);
                    let ty = d.value_type(v);
                    if !(ty.is_int() || ty.is_float()) || !matches!(ty.bytes(), 1 | 2 | 4 | 8 | 16)
                    {
                        return Err("unsupported slice field load".into());
                    }
                    view.read(
                        &mut a,
                        i32::from(offset),
                        ty.bytes(),
                        matches!(get(arg)?, Home::Raw(_)) && bare_roots.contains(&view.root),
                    )?;
                    if ty.bytes() == 16 {
                        homes.insert(v, save_wide(&mut a, &mut next, 0));
                        continue;
                    }
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap() && d.value_type(d.first_result(i)) == types::I8 => {
                    match get(arg)? {
                        Home::Data(id) if i32::from(offset) == 0 && data.local[&id].1.is_none() => {
                            literal(data, &mut a, &mut sites, id, 0);
                            a.pread(0, 0, 1);
                        }

                        _ => return Err("unprotected byte load".into()),
                    }
                }
                D::CallIndirect {
                    opcode: O::CallIndirect,
                    sig_ref,
                    ..
                } if data.local_key.is_some() => {
                    let key = data.local_key.as_ref().unwrap();
                    let sig = &d.signatures[sig_ref];
                    let &[token, init] = args else {
                        return Err("invalid LocalKey arity".into());
                    };
                    let word = cranelift_codegen::ir::AbiParam::new(types::I64);
                    if key_value.is_some()
                        || !box_base(token)
                        || !source_value(init).is_some_and(|v| sentinel(v, 0))
                        || sig.call_conv != f.signature.call_conv
                        || sig.params != [word]
                        || sig.returns != [word]
                    {
                        return Err("invalid LocalKey lookup".into());
                    }
                    let Home::Opaque(code, false) = get(token)? else {
                        return Err("untagged LocalKey accessor".into());
                    };
                    a.plocal(10, code);
                    a.pload(8, 10, 0);
                    // None carries no initialization authority. The optional
                    // ABI adds a presence flag to the protected operand.
                    let signature: &[u64] = if key.optional {
                        a.plocal(0, returned[&i]);
                        a.movi(2, 0);
                        &[1001, 1001, 1]
                    } else {
                        a.movi(0, 0);
                        a.movi(1, 0);
                        &[1001, 1001]
                    };
                    a.movi(10, 0);
                    a.movi(11, 0);
                    fixed_sites.push((a.here() as u64 * 4, signature));
                    a.pcall();
                    let slot = returned[&i];
                    a.plocal(10, slot);
                    a.pstore(0, 10, 0);
                    let v = d.first_result(i);
                    homes.insert(v, Home::Opaque(slot, false));
                    key_value = Some((v, slot, 0usize));
                    continue;
                }
                D::CallIndirect {
                    opcode: O::CallIndirect,
                    sig_ref,
                    ..
                } if matches!(get(args[0])?, Home::OnceMethod(_)) => {
                    let &[target, receiver] = args else {
                        return Err("invalid FnOnce arity".into());
                    };
                    let (Home::OnceMethod(table), Home::Opaque(root, false)) =
                        (get(target)?, get(receiver)?)
                    else {
                        return Err("invalid FnOnce receiver".into());
                    };
                    let sig = &d.signatures[sig_ref];
                    if source_value(receiver) != Some(inputs[0])
                        || !fixed_sites.is_empty()
                        || sig.call_conv != f.signature.call_conv
                        || sig.params != [cranelift_codegen::ir::AbiParam::new(types::I64)]
                        || !sig.returns.is_empty()
                    {
                        return Err("invalid FnOnce contract".into());
                    }
                    a.plocal(10, root);
                    a.pload(0, 10, 0);
                    a.plocal(10, table);
                    a.pload(8, 10, 0);
                    a.pload(8, 8, method_displacement(24));
                    a.movi(10, 0);
                    a.movi(11, 0);
                    fixed_sites.push((a.here() as u64 * 4, &[3, 1001]));
                    a.pcall();
                    continue;
                }
                D::CallIndirect {
                    opcode: O::CallIndirect,
                    sig_ref,
                    ..
                } if matches!(get(args[0])?, Home::FieldMethod(..)) => {
                    use cranelift_codegen::ir::AbiParam;
                    let Home::FieldMethod(root, table, at, off) = get(args[0])? else {
                        unreachable!()
                    };
                    let extra = data.field_methods[&(at, off)];
                    let physical = method_displacement(off);
                    let sig = &d.signatures[sig_ref];
                    let word = AbiParam::new(types::I64);
                    if args.len() < 2
                        || get(args[1])? != Home::Opaque(root, false)
                        || sig.call_conv != f.signature.call_conv
                        || args.len() != sig.params.len() + 1
                        || f.layout.prev_inst(i) != d.value_def(args[0]).inst()
                    {
                        return Err("incompatible field method receiver".into());
                    }
                    let tags: &[u64] = match extra {
                        None if sig.params == [word] && sig.returns == [word] => &[1, 1001],
                        Some(Scalar::Int(64, false))
                            if sig.params == [word; 2] && sig.returns.is_empty() =>
                        {
                            load(&mut a, get(args[2])?, 2)?;
                            &[3, 1001, 1]
                        }
                        Some(Scalar::RawSlice(1))
                            if sig.params == [word; 3] && sig.returns.is_empty() =>
                        {
                            writer_bytes(data, &mut a, &mut sites, get(args[2])?, get(args[3])?)?;
                            &[3, 1001, 1001, 1]
                        }
                        _ => return Err("invalid field method signature".into()),
                    };
                    a.plocal(10, root);
                    a.pload(0, 10, 0);
                    a.plocal(10, table);
                    a.pload(8, 10, 0);
                    a.pload(8, 8, physical);
                    a.movi(10, 0);
                    a.movi(11, 0);
                    fixed_sites.push((a.here() as u64 * 4, tags));
                    a.pcall();
                    if extra.is_some() {
                        continue;
                    }
                }
                D::CallIndirect {
                    opcode: O::CallIndirect,
                    sig_ref,
                    ..
                } if matches!(get(args[0])?, Home::WriteStr(_)) => {
                    use cranelift_codegen::ir::AbiParam;
                    let [target, receiver, ptr, len] = args else {
                        return Err("write_str arity".into());
                    };
                    let (Home::WriteStr(t), Home::DynData(root, true)) =
                        (get(*target)?, get(*receiver)?)
                    else {
                        return Err("write_str receiver".into());
                    };
                    let sig = &d.signatures[sig_ref];
                    if t != root + 1
                        || sig.call_conv != f.signature.call_conv
                        || sig.params != [AbiParam::new(types::I64); 3]
                        || sig.returns != [AbiParam::new(types::I8).uext()]
                    {
                        return Err("write_str signature".into());
                    }
                    writer_bytes(data, &mut a, &mut sites, get(*ptr)?, get(*len)?)?;
                    a.plocal(10, root);
                    a.pload(0, 10, 0);
                    a.plocal(10, t);
                    a.pload(8, 10, 0);
                    a.pload(8, 8, 32);
                    a.movi(10, 0);
                    a.movi(11, 0);
                    writers.push(a.here() as u64 * 4);
                    a.pcall();
                }
                D::CallIndirect {
                    opcode: O::CallIndirect,
                    sig_ref,
                    ..
                } if matches!(get(args[0])?, Home::TakeBox(_)) => {
                    use cranelift_codegen::ir::AbiParam;
                    let [target, receiver] = args else {
                        return Err("invalid take_box arity".into());
                    };
                    let (Home::TakeBox(table), Home::DynData(src, true)) =
                        (get(*target)?, get(*receiver)?)
                    else {
                        return Err("invalid take_box receiver".into());
                    };
                    let sig = &d.signatures[sig_ref];
                    if table != src + 1
                        || take_site.is_some()
                        || sig.call_conv != f.signature.call_conv
                        || sig.params != [AbiParam::new(types::I64)]
                        || sig.returns != [AbiParam::new(types::I64); 2]
                    {
                        return Err("invalid take_box signature".into());
                    }
                    a.plocal(10, src);
                    a.pload(0, 10, 0);
                    a.plocal(10, table);
                    a.pload(8, 10, 0);
                    a.pload(8, 8, 48);
                    a.movi(10, 0);
                    a.movi(11, 0);
                    take_site = Some(a.here() as u64 * 4);
                    a.pcall();
                    for j in 0..2 {
                        a.plocal(10, take_slot + j);
                        a.pstore((2 * j) as u8, 10, 0);
                    }
                    let results = d.inst_results(i);
                    homes.insert(results[0], Home::DynData(take_slot, true));
                    homes.insert(results[1], Home::VTable(take_slot + 1));
                    continue;
                }
                D::CallIndirect {
                    opcode: O::CallIndirect,
                    sig_ref,
                    ..
                } if matches!(get(args[0])?, Home::WriteChar(_)) => {
                    use cranelift_codegen::ir::AbiParam;
                    let [target, value, ch] = args else {
                        return Err("invalid write_char arity".into());
                    };
                    let (Home::WriteChar(table), Home::DynData(receiver, true)) =
                        (get(*target)?, get(*value)?)
                    else {
                        return Err("invalid write_char receiver".into());
                    };
                    let sig = &d.signatures[sig_ref];
                    if table != receiver + 1
                        || formatter_site.is_some()
                        || sig.call_conv != f.signature.call_conv
                        || sig.params != [AbiParam::new(types::I64), AbiParam::new(types::I32)]
                        || sig.returns != [AbiParam::new(types::I8).uext()]
                    {
                        return Err("invalid write_char signature".into());
                    }
                    a.plocal(10, receiver);
                    a.pload(0, 10, 0);
                    load(&mut a, get(*ch)?, 2)?;
                    extend(&mut a, 2, 32, false);
                    a.plocal(10, table);
                    a.pload(8, 10, 0);
                    // Write::write_char is method 1. Each protected
                    // entry occupies 16 bytes after a 32-byte header.
                    a.pload(8, 8, 48);
                    a.movi(10, 0);
                    a.movi(11, 0);
                    formatter_site = Some((a.here() as u64 * 4, 1));
                    a.pcall();
                }
                D::CallIndirect {
                    opcode: O::CallIndirect,
                    sig_ref,
                    ..
                } if data.formatter_call || matches!(get(args[0])?, Home::DebugFmt(_)) => {
                    use cranelift_codegen::ir::AbiParam;
                    let sig = &d.signatures[sig_ref];
                    let [target, value, fmt] = args else {
                        return Err("invalid formatter call".into());
                    };
                    let Home::Formatter(formatter) = get(*fmt)? else {
                        return Err("unprotected formatter call".into());
                    };
                    if formatter_site.is_some()
                        || sig.call_conv != f.signature.call_conv
                        || sig.params != [AbiParam::new(types::I64); 2]
                        || sig.returns != [AbiParam::new(types::I8).uext()]
                    {
                        return Err("invalid formatter signature".into());
                    }
                    a.plocal(10, formatter);
                    a.pload(2, 10, 0);
                    let site = match (get(*target)?, get(*value)?) {
                        (Home::ArgumentField(code, true), Home::ArgumentField(receiver, false))
                            if data.formatter_call && code == receiver =>
                        {
                            vector_address(&mut a, Home::IncomingVector(code, 16), 0)?;
                            super::call_formatter(&mut a)
                        }
                        // Debug::fmt occupies the first protected method slot.
                        (Home::DebugFmt(table), Home::DynData(receiver, false))
                            if table == receiver + 1 =>
                        {
                            a.plocal(10, receiver);
                            a.pload(0, 10, 0);
                            a.plocal(10, table);
                            a.pload(8, 10, 0);
                            a.pload(8, 8, 32);
                            a.movi(10, 0);
                            a.movi(11, 0);
                            let site = a.here() as u64 * 4;
                            a.pcall();
                            site
                        }
                        _ => return Err("unprotected formatter call".into()),
                    };
                    formatter_site = Some((site, 1001));
                }
                D::Call {
                    opcode: O::Call,
                    func_ref,
                    ..
                } => {
                    let ext = &d.ext_funcs[func_ref];
                    if let Some((element, overlap)) = data.pointer_table_copy
                        .filter(|_| matches!(ext.name, ExternalName::LibCall(LibCall::Memcpy | LibCall::Memmove)))
                    {
                        let [dst, src, n] = *args else {
                            return Err("invalid pointer table copy".into());
                        };
                        if overlap != matches!(ext.name, ExternalName::LibCall(LibCall::Memmove)) {
                            return Err("incompatible pointer table alias contract".into());
                        }
                        let [x, y, count] = inputs else {
                            return Err("invalid pointer table signature".into());
                        };
                        let (Home::Opaque(from, false), Home::Opaque(to, false)) =
                            (get(src)?, get(dst)?)
                        else {
                            return Err("invalid pointer table operands".into());
                        };
                        if d.resolve_aliases(src) != *x || d.resolve_aliases(dst) != *y
                            || !matches!(d.value_def(d.resolve_aliases(n)).inst().map(|i| &d.insts[i]),
                                Some(D::BinaryImm64 { opcode: O::ImulImm, arg, imm })
                                if d.resolve_aliases(*arg) == *count && i64::from(*imm) == i64::from(element.size()))
                        {
                            return Err("invalid pointer table extent".into());
                        }
                        copy_pointer_table(&mut a, from, to, get(*count)?, element, overlap, data)?;
                        homes.insert(d.first_result(i), get(dst)?);
                        continue;
                    }
                    if matches!(ext.name, ExternalName::LibCall(LibCall::Memmove)) {
                        let ([dst, src, n], [v]) = (args, d.inst_results(i)) else {
                            return Err("invalid memmove arity".into());
                        };
                        if ![*dst, *src, *n, *v].into_iter().all(|x| matches(x, 64)) {
                            return Err("invalid memmove signature".into());
                        }
                        let (to, from) = (get(*dst)?, get(*src)?);
                        if records.contains(to) || records.contains(from) {
                            return Err("memmove of protected record".into());
                        }
                        memmove(&mut a, to, from, get(*n)?)?;
                        homes.insert(*v, to);
                        continue;
                    }
                    if matches!(ext.name, ExternalName::LibCall(LibCall::Memcpy)) {
                        let [dst, src, n] = *args else {
                            return Err("invalid memcpy".into());
                        };
                        let mut h = provenance.resolve(get(dst)?);
                        let source = provenance.resolve(get(src)?);
                        // The allocation pair survives exact spills. Only the whole
                        // input move may use its writable record view.
                        if let (Home::Thin(root, 0, false), Some((slot, size))) = (h, box_destination) {
                            if root == slot
                                && sentinel(n, size)
                                && (inputs.first()==Some(&d.resolve_aliases(src))
                                    || (data.drop_stack_alloc.is_some()
                                        && matches!(source,Home::Buffer(_,n,0) if n==size)
                                        && records.shared_base(source, data.drop_root.unwrap(), data)))
                            {
                                if data.drop_stack_alloc.is_some() {
                                    stack_array = Some(slot);
                                }
                                h = Home::Mutable(root, size, 0);
                                box_destination = None;
                            }
                        }
                        if !data.numeric_arms.is_empty() && matches!(source,Home::Input(root,..) if matches!(inputs.first().and_then(|&v|get(v).ok()),Some(Home::Input(s,..)) if root==s))
                            && records.numeric_arm(&mut a,h,source,record::count(f,n)?,&data.numeric_arms)? {continue;}
                        if records.contains(h) || records.contains(source) {
                            records.copy(&mut a, f, h, source, n)?;
                            if let (Home::Buffer(to,size,0), Home::Buffer(from,len,0)) = (h,source) {
                                if size==len && sentinel(n,size) && records.layouts.get(&to)==records.layouts.get(&from) {
                                    records.mutable_continuations.remove(&to);
                                    if let Some(paths)=records.returned_bytes.get(&from).cloned() {
                                        records.returned_bytes.insert(to,paths);
                                    }else{
                                        records.returned_bytes.remove(&to);
                                    }
                                    if let Some(&arm)=records.arms.get(&from) {
                                        records.arms.insert(to,arm);
                                    } else {
                                        records.arms.remove(&to);
                                    }
                                }
                            }
                        } else {
                            if !matches(dst, 64)
                                || !matches(src, 64)
                                || !matches(n, 64)
                                || !matches(d.first_result(i), 64)
                            {
                                return Err("invalid memcpy signature".into());
                            }
                            let literal_len = match source {
                                Home::Data(id) | Home::Fields(id)
                                    if data.local[&id].1.is_none() =>
                                {
                                    let len = u32::try_from(data.local[&id].0.len())
                                        .map_err(|_| "oversized copy literal")?;
                                    literal(data, &mut a, &mut sites, id, 4);
                                    Some(len)
                                }
                                _ => None,
                            };
                            memcpy(&mut a, h, source, get(n)?, literal_len)?;
                        }
                        let original = get(dst)?;
                        homes.insert(d.first_result(i), original);
                        continue;
                    }
                    if matches!(ext.name, ExternalName::LibCall(LibCall::Memset)) {
                        let [dst, byte, count] = *args else {
                            return Err("invalid memset arity".into());
                        };
                        let [v] = *d.inst_results(i) else {
                            return Err("invalid memset result".into());
                        };
                        if !matches(dst, 64)
                            || !matches(byte, 32)
                            || !matches(count, 64)
                            || !matches(v, 64)
                        {
                            return Err("invalid memset signature".into());
                        }
                        let h = get(dst)?;
                        if records.contains(h) {
                            return Err("memset of protected record".into());
                        }
                        memset(&mut a, h, get(byte)?, get(count)?)?;
                        // Return the original capability, never the loop cursor.
                        homes.insert(v, h);
                        continue;
                    }
                    let ExternalName::User(key) = ext.name else {
                        return Err("non-Rust call target".into());
                    };
                    let symbol = &f.params.user_named_funcs()[key];
                    if symbol.namespace != 0 {
                        return Err("invalid call namespace".into());
                    }
                    let (target, params, output, hidden) = imports
                        .get(&symbol.index)
                        .ok_or("unsupported direct call ABI")?;
                    if let Some(step) = data
                        .local_key
                        .as_ref()
                        .and_then(|key| key.helpers.iter().position(|&id| id == symbol.index))
                    {
                        let Some((value, slot, expected)) = key_value else {
                            return Err("missing LocalKey lookup".into());
                        };
                        let sig = &d.signatures[ext.signature];
                        let word = cranelift_codegen::ir::AbiParam::new(types::I64);
                        if step != expected
                            || sig.params != [word]
                            || sig.returns != [word]
                            || source_value(args[0]) != Some(value)
                            || get(args[0])? != Home::Opaque(slot, false)
                        {
                            return Err("invalid LocalKey niche chain".into());
                        }
                        let v = d.first_result(i);
                        homes.insert(v, Home::Opaque(slot, false));
                        key_value = Some((v, slot, step + 1));
                        continue;
                    }
                    if let Some(fields) = data.node_init_fields {
                        let &field = data
                            .node_writes
                            .get(&symbol.index)
                            .ok_or("unexpected node initializer call")?;
                        let ptr = args[0];
                        let base = match source(ptr).map(|def| d.insts[def]) {
                            Some(D::BinaryImm64 {
                                opcode: O::IaddImm,
                                arg,
                                imm,
                            }) if imm.bits() == i64::from(fields[field]) => arg,
                            _ if fields[field] == 0 => ptr,
                            _ => return Err("invalid node write offset".into()),
                        };
                        if source_value(base) != Some(inputs[0]) || get(ptr)? != get(inputs[0])? {
                            return Err("changed node write receiver".into());
                        }
                    }
                    let params = concrete_args.get(&i).unwrap_or(params);
                    if let Some((len, element, write, origin)) = (|| {
                        let &(slice, element, write) = data.pointer_table_bases.get(&symbol.index)?;
                        let [base, len] = args else { return None };
                        let Home::Opaque(root, false) = get(*base).ok()? else { return None };
                        let &k = variant_inputs.get(&root)?;
                        (!data.pointer_table_copies.is_empty()
                            && data.exclusive_slices.get(&k) == Some(&slice)
                            && *inputs.get(k)? == source_value(*base)?
                            && *inputs.get(k + 1)? == source_value(*len)?)
                            .then_some((*len, element, write, k))
                    })() {
                        load(&mut a, get(len)?, 0)?;
                        table_bases.insert(d.first_result(i), (element, write, save(&mut a, &mut next, 0), origin));
                    }
                    // Only the exact core *mut T::add may advance the exclusive
                    // projection. Keep the remaining logical bound at each step.
                    if let Some((element, size, base, index, ty, len, origin)) = (|| {
                        let &(element, size) = data.pointer_table_steps.get(&symbol.index)?;
                        let [base, index, ..] = args else { return None };
                        let &(ty, true, len, origin) = table_bases.get(&d.resolve_aliases(*base))? else { return None };
                        Some((element, size, base, index, ty, len, origin))
                    })() {
                        if ty != element { return Err("incompatible pointer table step".into()); }
                        load(&mut a, len, 0)?;
                        load(&mut a, get(*index)?, 4)?;
                        a.cmp(4, 0);
                        guard_view(&mut a, Cond::Ule);
                        a.sub(0, 0, 4);
                        let remaining = save(&mut a, &mut next, 0);
                        table_bases.insert(d.first_result(i), (element, true, remaining, origin));
                        if size != 0 {
                            let Home::Thin(root, 0, _) = get(*base)? else {
                                return Err("invalid pointer table step".into());
                            };
                            a.plocal(10, root);
                            a.pload(2, 10, 0);
                            check_span(&mut a, 2, size);
                            a.padd(2, 2, 12);
                            let slot = returned[&i];
                            a.plocal(10, slot);
                            a.pstore(2, 10, 0);
                            let home = if matches!(output, Returns::Thin(0)) {
                                projected_writes.insert(slot, element);
                                Home::Thin(slot, 0, true)
                            } else {
                                Home::Opaque(slot, false)
                            };
                            homes.insert(d.first_result(i), home);
                            continue;
                        }
                    }
                    if let Some(&(element, overlap)) = data.pointer_table_copies.get(&symbol.index) {
                        let [src, dst, count] = args else {
                            return Err("invalid pointer table call".into());
                        };
                        let mut source = None;
                        for (v, write) in [(*src, false), (*dst, true)] {
                            let Some(&(ty, mutable, len, origin)) = table_bases.get(&d.resolve_aliases(v)) else {
                                return Err("missing pointer table projection".into());
                            };
                            if overlap && source.replace(origin).is_some_and(|root| root != origin) {
                                return Err("unrelated mutable move projections".into());
                            }
                            if element != ty || (write || overlap) != mutable {
                                return Err("incompatible pointer table projection".into());
                            }
                            load(&mut a, get(*count)?, 0)?;
                            load(&mut a, len, 1)?;
                            a.cmp(0, 1);
                            guard_view(&mut a, Cond::Ule);
                        }
                    }
                    let recur = target == name;
                    let mut tail = false;
                    if recur {
                        if !matches!(&f.name, cranelift_codegen::ir::UserFuncName::User(id) if id == symbol)
                            || incoming
                            || *hidden
                            || returns_abi.is_foreign()
                            || output.is_foreign()
                            || !f.dynamic_stack_slots.is_empty()
                            || d.signatures[ext.signature] != f.signature
                            || params.as_slice() != entry_params
                        {
                            return Err("recursive import unsupported".into());
                        }
                        tail = incoming_bytes == 0
                            && f.sized_stack_slots.is_empty()
                            && params.iter().all(|p| matches!(p, Some(Scalar::Int(64, _))))
                            && matches!(returns_abi, Returns::Scalars(_))
                            && matches!(output, Returns::Scalars(_))
                            && matches!(result, [Scalar::Int(64, _)])
                            && output.lanes() == result
                            && tail_return(f, i);
                        let compatible = match (returns_abi, output) {
                            (Returns::Scalars(a), Returns::Scalars(b)) => {
                                (a.is_empty() && b.is_empty()) || (a==b && matches!(a.as_slice(),[Scalar::Int(64,false)]) && matches!(entry_params,[Some(Scalar::Opaque),Some(Scalar::Opaque),Some(Scalar::Ref{mutable:true,..}),Some(Scalar::Closure(_,Some(true))),Some(Scalar::Closure(_,Some(true)))]))
                            }
                            (Returns::Thin(a), Returns::Thin(b)) => {
                                a == b && !data.recursive_inputs.is_empty()
                            }
                            (Returns::TaggedPointer, Returns::TaggedPointer) => {
                                !data.recursive_inputs.is_empty()
                            }
                            _ => false,
                        };
                        if !tail
                            && !(tc_calls
                                && compatible
                                && export.iter().all(|t| matches!(t, 1 | 1001))
                                && call_plans.get(&i).is_some_and(|plan| {
                                    plan.tags == export
                                        && plan.regs == regs
                                        && plan.packet_bytes == incoming_bytes
                                }))
                        {
                            return Err("recursive import unsupported".into());
                        }
                    }
                    // Dying handles own the removed entries. Stage each element
                    // once, until its read or the guard's destructor consumes it.
                    if !data.dying_cells.is_empty() && args.len() >= 3 {
                        let offset = match source(args[0]).map(|i| d.insts[i]) {
                            Some(D::BinaryImm64 {
                                opcode: O::IaddImm,
                                imm,
                                ..
                            }) => u32::try_from(imm.bits()).ok(),
                            _ => Some(0),
                        };
                        let key = (symbol.index, offset.unwrap_or(u32::MAX));
                        if let Some(&(count, table, _)) = data.dying_cells.get(&key) {
                            let (slot, child) = &dying_slots[&key];
                            if !sentinel(args[1], count)
                                || !matches!(source(args[2]).map(|i|d.insts[i]),
                                Some(D::Load{opcode:O::Load,arg,offset,flags}) if flags.notrap() && i32::from(offset)==16 && source_value(arg)==Some(direct[0]))
                            {
                                return Err("invalid dying handle index".into());
                            }
                            let handle = get(direct[0])?;
                            let root = match get(args[0])? {
                                Home::Thin(root, ..) | Home::Opaque(root, false) => root,
                                _ => return Err("invalid dying array".into()),
                            };
                            load(&mut a, get(args[2])?, 0)?;
                            a.cmpi(0, count as i32);
                            guard_view(&mut a, Cond::Ult);
                            kv_cell(&mut a, handle, root, *slot, table, child, false, true)?;
                            homes.insert(d.first_result(i), Home::Buffer(*slot, child.size, 0));
                            continue;
                        }
                    }
                    if let Some((root, array, slot)) = (|| {
                        let &element = data.pointer_indices.get(&symbol.index)?;
                        let Home::Thin(root, 0, false) = get(*args.first()?).ok()? else {
                            return None;
                        };
                        let array = provenance.facts(root).array?;
                        (args.len() == 3 + usize::from(*hidden) && array.offset == 0 && array.element == element)
                            .then_some((root, array, *returned.get(&i)?))
                    })() {
                        let element = array.element;
                        load(&mut a, get(args[1])?, 1)?;
                        load(&mut a, get(args[2])?, 0)?;
                        array.select(&mut a, root);
                        a.plocal(10, slot);
                        a.pstore(8, 10, 0);
                        selected_cells.insert(d.first_result(i), (slot, element));
                        continue;
                    }
                    if let Some((cell, slot, offset)) = (|| {
                        let &element = data.pointer_reads.get(&symbol.index)?;
                        let arg = d.resolve_aliases(*args.first()?);
                        if let Ok(Home::Thin(root, 0, false)) = get(arg) {
                            let array = provenance.facts(root).array?;
                            if array.offset == 0
                                && array.element == element
                                && args.len() == 1 + usize::from(*hidden)
                            {
                                return Some((root, *returned.get(&i)?, array.tags));
                            }
                        }
                        let &(cell, id) = selected_cells.get(&arg)?;
                        (args.len() == 1 + usize::from(*hidden) && element == id).then_some((
                            cell,
                            *returned.get(&i)?,
                            0,
                        ))
                    })() {
                        a.plocal(10, cell);
                        a.pload(8, 10, 0);
                        if offset != 0 {
                            alu::constant(&mut a, 12, i64::from(offset));
                            a.padd(8, 8, 12);
                        }
                        a.pload(0, 8, 0);
                        a.plocal(10, slot);
                        a.pstore(0, 10, 0);
                        homes.insert(d.first_result(i), Home::Thin(slot, 0, false));
                        continue;
                    }
                    // core::mem::forget consumes its argument without reading
                    // or dropping it. Argument evaluation has already run.
                    if data.forget_values.contains(&symbol.index)
                        && matches!(args.len(),1|2)
                        && d.inst_results(i).is_empty()
                        && records.contains(get(args[0])?)
                    {
                        continue;
                    }
                    // Compare the front with the saved end only within one iterator.
                    if data.in_place_collect && data.nonnull_eq.contains(&symbol.index) && args.len()==2 {
                        if let (Home::ObjectCell(base),Home::Thin(root,0,false))=(get(args[0])?,get(args[1])?){
                            let l=records.layouts.get(&root).ok_or("missing current iterator")?;
                            let (tag,Scalar::Opaque)=l.shared_projection(0,64).ok_or("missing iterator pointer")? else{return Err("missing iterator tag".into())};
                            query_base(&mut a,base);a.mov(6,0);a.plocal(10,root);a.pload(8,10,0);a.pload(2,8,tag);query_address(&mut a);
                            a.mov(1,6);alu::compare(&mut a,cranelift_codegen::ir::condcodes::IntCC::Equal,64);
                            homes.insert(d.first_result(i),save(&mut a,&mut next,0));continue;
                        }
                    }
                    if data.nonnull_eq.contains(&symbol.index) && args.len() == 2 {
                        if let (left, Home::Local(slot)) = (get(args[0])?, get(args[1])?) {
                            if let (Some(iter), Some(Home::Slice(end))) =
                                (records.iterator(left), stack.get(&(slot, 0, 8)))
                            {
                                if iter.root != Some(end.root)
                                    || iter.initialized != 3
                                    || record::IteratorRecord::field(left, 0, 64)? != 0
                                {
                                    return Err("unrelated iterator comparison".into());
                                }
                                result_address(&mut a, left, 8)?;
                                a.pread(0, 8, 8);
                                end.position(&mut a, 1)?;
                                a.cmp(0, 1);
                                a.bcc(Cond::Eq, 3);
                                a.movi(0, 0);
                                a.bcc(Cond::Al, 2);
                                a.movi(0, 1);
                                homes.insert(d.first_result(i), save(&mut a, &mut next, 0));
                                continue;
                            }
                        }
                    }
                    let ret = output.lanes();
                    let status_call = matches!(output, Returns::FloatStatus128);
                    let sret = indirect_result(output);
                    if sret != has_sret(&d.signatures[ext.signature]) {
                        return Err("indirect call signature mismatch".into());
                    }
                    let CallPlan { tags, regs, .. } =
                        call_plans.remove(&i).ok_or("missing direct call plan")?;
                    let packet = outgoing.get(&i).map(|&index| packet_base + index);
                    let (dest, args) = if sret {
                        (Some(get(args[0])?), &args[1..])
                    } else {
                        (None, args)
                    };
                    if let Some(Home::Buffer(slot, _, 0)) = dest {
                        records.numeric_copies.remove(&slot);
                        records.byte_pairs.remove(&slot);
                        if data.zipped_bytes.contains(&symbol.index){records.byte_pairs.insert(slot);}
                        records.mutable_continuations.remove(&slot);
                        if let Some(&tag) = data.mutable_continuations.get(&symbol.index) {
                            records.mutable_continuations.insert(slot, tag);
                        }
                        records.returned_bytes.remove(&slot);
                        if let Some(paths)=data.returned_bytes.get(&symbol.index){
                            records.returned_bytes.insert(slot,paths.clone());
                        }
                        records.arms.remove(&slot);
                        if let Some(&arm) = data.returned_words.get(&symbol.index) {
                            records.arms.insert(slot, arm);
                        }
                    }
                    // Arguments::as_str borrows only the static template.
                    // Recover its checked logical byte length from the odd tag.
                    let mut static_template = None;
                    if matches!(
                        output,
                        Returns::NonNull {
                            from: None,
                            borrow: None,
                            ..
                        }
                    ) && matches!(params.as_slice(), [Some(Scalar::Thin(1, false))])
                    {
                        if let Home::Template(slot) = get(args[0])? {
                            a.plocal(10, slot);
                            a.pload(0, 10, 0);
                            a.plocal(10, slot + 1);
                            a.pload(2, 10, 0);
                            let tag = *template_tags
                                .get(&slot)
                                .ok_or("missing static template length")?;
                            load(&mut a, Home::Scalar(tag), 4)?;
                            a.cmpi(4, 0);
                            guard_view(&mut a, Cond::Ne);
                            check_template(&mut a)?;
                            a.movi(10, 1);
                            a.shr(12, 4, 10);
                            let Home::Scalar(length) = save(&mut a, &mut next, 12) else {
                                unreachable!()
                            };
                            static_template = Some(Home::Raw(View {
                                root: slot,
                                offset: None,
                                length,
                                mutable: false,
                            }));
                        }
                    }
                    let nn_source = if let Returns::Opaque { borrow, .. }
                    | Returns::NonNull { borrow, .. } = output
                    {
                        let h = static_template
                            .unwrap_or(get(*args.first().ok_or("missing NonNull input")?)?);
                        Some(if borrow.is_some() {
                            let Home::Local(slot) = h else {
                                return Err("missing protected NonNull receiver cell".into());
                            };
                            *stack
                                .get(&(slot, 0, 8))
                                .ok_or("uninitialized NonNull receiver")?
                        } else {
                            h
                        })
                    } else {
                        None
                    };
                    if args.len() != regs.len()
                        || d.inst_results(i).len() != ret.len()
                        || d.inst_results(i)
                            .iter()
                            .zip(ret)
                            .any(|(&v, ty)| !ty.matches(d.value_type(v)))
                    {
                        return Err("call signature mismatch".into());
                    }
                    // rustc passes the offending address as the second usize
                    // of the misalignment lang item. Query before filling R0.
                    let diagnostic = if data.misaligned_panic == Some(symbol.index)
                        && matches!(params.get(1), Some(Some(Scalar::Int(64, false))))
                    {
                        match get(args[1])? {
                            Home::Thin(slot, ..) | Home::Opaque(slot, false) => {
                                query_base(&mut a, slot);
                                Some(save(&mut a, &mut next, 0))
                            }
                            h @ (Home::Slice(_) | Home::Raw(_)) => {
                                thin_address(&mut a, h, 2, 0)?;
                                query_address(&mut a);
                                Some(save(&mut a, &mut next, 0))
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };
                    // CLIF erases a pointer-to-usize cast. Query the authenticated
                    // address before staging registers only for a proven MIR cast.
                    // The hidden result pointer has already been split from args.
                    let mut address_keys=[None;2];
                    for (pos,key) in address_keys.iter_mut().enumerate() {
                        if data.address_keys.contains(&(symbol.index,pos))
                            && matches!(params.get(pos),Some(Some(Scalar::Int(64,false)))) && pos<args.len() {
                            match get(args[pos])? {
                                h @ Home::Input(..) => {result_address(&mut a,h,2)?;query_address(&mut a);}
                                Home::Opaque(slot,false)|Home::Thin(slot,..)=>query_base(&mut a,slot),
                                _=>continue,
                            }
                            *key=Some(save(&mut a,&mut next,0));
                        }
                    }
                    // Resolve promoted aggregates before staging registers. Each
                    // SYS_LITERAL overwrites R0:R1, so keep tagged temporaries
                    // through this call and reuse the slots at the next one.
                    let ranges = byte_ranges(params, output);
                    // A slice descriptor may only live for one comparison.
                    if data.compact_eq.get(&symbol.index) == Some(&Scalar::SliceRef(1))
                        && !compact_pairs.contains_key(&i)
                    {
                        return Err("non-private comparison slice".into());
                    }
                    // Stage both shared fields before filling any call registers.
                    if let Some(&(pair, lane)) = compact_pairs.get(&i) {
                        let child = record::Layout::argument(lane, data)
                            .ok_or("missing comparison layout")?;
                        let mut views = Vec::new();
                        for (index, ss) in pair.into_iter().enumerate() {
                            let Some(ss) = ss else { continue };
                            let Home::ObjectCell(slot) = get(args[index])? else {
                                return Err("missing comparison cell".into());
                            };
                            let h = *stack.get(&(ss, 0, 8)).ok_or("missing comparison source")?;
                            let guards = match h {
                                Home::Input(root, _, off) | Home::Mutable(root, _, off) => {
                                    variant_inputs.get(&root).and_then(|&k| {
                                        data.compact_variants.get(&(symbol.index, k, off))
                                    })
                                }
                                _ => None,
                            };
                            let view = if lane == Scalar::SliceRef(1) {
                                let Home::Input(root, _, at) = h else {
                                    return Err("missing shared comparison input".into());
                                };
                                if !records.descriptor(root).is_some_and(|id|
                                    data.comparison_slices.contains(&(symbol.index, id, at)))
                                {
                                    return Err("mismatched comparison slice".into());
                                }
                                subrecords.stage(false, &records, &mut a, index, h, lane, child.clone())?
                                    .ok_or("missing guarded comparison slice")?.temp
                            } else if records.shared_base(h, lane, data)
                                || (child.plain()
                                    && (records.plain_field(h, child.size)
                                        || records.shared_bytes(h, child.size)))
                            {
                                h
                            } else if let Some(guards) = guards {
                                subrecords
                                    .comparison(&records, &mut a, index, h, &child, guards)?
                                    .temp
                            } else {
                                // MIR proved T on both sides. Let stage check the
                                // exact subrecord or its one-way tag erasure.
                                subrecords
                                    .stage_checked(true,false, &records, &mut a, index, h, lane, child.clone())?
                                    .map_or(h, |p| p.temp)
                            };
                            views.push((slot, h, view));
                        }
                        if let [(slot, original, view)] = views[..] {
                            if original != view {
                                let peer = data.comparison_peer[&symbol.index];
                                project_against_peer(
                                    &mut a,
                                    &records,
                                    slot,
                                    original,
                                    view,
                                    get(args[peer])?,
                                    data.compact_strings.contains(&(symbol.index, peer)),
                                )?;
                            }
                        } else if let [(x, left, l), (y, right, r)] = views[..] {
                            if l != left || r != right {
                                result_address(&mut a, l, 0)?;
                                a.plocal(10, x);
                                a.pstore(0, 10, 0);
                                // Equal source addresses must remain one reference,
                                // even when they arrive through different parameters.
                                result_address(&mut a, left, 2)?;
                                query_address(&mut a);
                                a.mov(6, 0);
                                result_address(&mut a, right, 2)?;
                                query_address(&mut a);
                                a.cmp(6, 0);
                                let distinct = a.here();
                                a.bcc(Cond::Ne, 0);
                                result_address(&mut a, l, 0)?;
                                let done = a.here();
                                a.bcc(Cond::Al, 0);
                                let target = a.here();
                                patch(&mut a, distinct, Cond::Ne, target)?;
                                result_address(&mut a, r, 0)?;
                                let target = a.here();
                                patch(&mut a, done, Cond::Al, target)?;
                                a.plocal(10, y);
                                a.pstore(0, 10, 0);
                            }
                        }
                    }
                    // Resolving a template may issue SYS_LITERAL and uses
                    // R0..R4. Stage all pairs before filling any call lanes.
                    let mut nested = BTreeMap::new();
                    if let (Some(&lane), Some(&arg)) =
                        (data.shared_arguments.get(&symbol.index), args.first())
                    {
                        let h = provenance.resolve(get(arg)?);
                        let child = record::Layout::argument(lane, data)
                            .ok_or("missing shared record layout")?;
                        let guards = match h {
                            Home::Input(root, _, off) | Home::Mutable(root, _, off) => variant_inputs
                                .get(&root)
                                .and_then(|&k| data.variant_reads.get(&(symbol.index, k, off))),
                            _ => None,
                        };
                        if let Some(path) = data
                            .drop_vec
                            .get(&symbol.index)
                            .filter(|_| get(inputs[0]) == Ok(h))
                        {
                            nested.insert(
                                0,
                                subrecords.variant_read(&records, &mut a, 0, h, &child, path)?,
                            );
                        } else if let Some(guards) = guards {
                            nested.insert(
                                0,
                                if guards.len()>1 && guards.iter().all(|g|g.3 && (g.0,g.1)==(guards[0].0,guards[0].1)){
                                    subrecords.comparison(&records,&mut a,0,h,&child,guards)?
                                }else{subrecords.variant_read(&records, &mut a, 0, h, &child, guards)?},
                            );
                        } else if (records.shared_child(h, &child)
                            || (data.capacity_receivers.contains_key(&symbol.index) && records.contains(h)))
                            && !records.shared_base(h, lane, data)
                        {
                            if let Some(projected) =
                                subrecords.stage(false, &records, &mut a, 0, h, lane, child)?
                            {
                                nested.insert(0, projected);
                            }
                        }
                    }
                    let mut formats = BTreeMap::new();
                    // Empty sentinels share one tagged slot independent of the
                    // ordinary literal slots counted by may_promote.
                    // Restrict both projections to the checked iterator and u16 fields.
                    let wide_field = |records: &record::Records, h, at| {
                        matches!(h, Home::Mutable(id, remaining, off)
                        if off == at && remaining == 24 - at
                            && records.layouts.get(&id).is_some_and(record::Layout::is_wide_iter))
                    };
                    let flagged_field = |h, at| matches!(h, Home::Mutable(id, _, off) if off == at && flagged_roots.contains(&id));
                    // Resolve and guard before writing any outgoing argument registers.
                    let mut record_sources = BTreeMap::new();
                    let pivot = data.pivot_calls.get(&symbol.index);
                    if let Some(&recursive) = pivot {
                        let [x, y, z, ..] = args else { return Err("missing pivot inputs".into()) };
                        pivot_starts(&mut a, get(inputs[0])?, get(inputs[1])?, [get(*x)?, get(*y)?, get(*z)?])?;
                        if recursive {
                            load(&mut a, get(inputs[1])?, 8)?;
                            a.movi(12, 3);
                            a.shr(8, 8, 12);
                            load(&mut a, get(args[3])?, 12)?;
                            a.cmp(8, 12);
                            guard_view(&mut a, Cond::Eq);
                        }
                    }
                    let mut kv_commit = None;
                    let mut cell_commit = None;
                    let mut staged_empty = false;
                    let mut next_literal = literal_base;
                    let mut promoted = BTreeMap::new();
                    let multi = params.iter().filter(|p| stride(p).is_some()).count() > 1;
                    for (index, param) in Scalar::clif_inputs(params, 0) {
                        if let (Some(lane), Some(child)) = (
                            *param,
                            param.and_then(|s| record::Layout::argument(s, data)),
                        ) {
                            if (matches!(lane, Scalar::SliceRef(1)) || (matches!(lane,Scalar::Closure(_,Some(false))) && child.fields==[(0,Scalar::Opaque),(8,Scalar::Int(64,false))]))
                                && matches!(get(args[index])?, Home::StaticSlice(_))
                            {
                                let h = get(args[index])?;
                                let Home::StaticSlice(id) = h else {
                                    unreachable!()
                                };
                                if data.local[&id].0.is_empty() && !data.optional_byte_eq.contains(&symbol.index) {
                                    return Err("invalid empty option comparison".into());
                                }
                                if data.promoted_slices[&id] != 1 {
                                    return Err("non-byte static slice".into());
                                }
                                literal(data, &mut a, &mut sites, id, 0);
                                nested.insert(
                                    index,
                                    subrecords.promoted(
                                        &mut a,
                                        index,
                                        h,
                                        child,
                                        data.local[&id].0.len(),
                                    )?,
                                );
                            } else if data.location_fields
                                && index == 0
                                && lane == Scalar::SliceRef(1)
                                && get(args[index])? == get(inputs[0])?
                            {
                                nested.insert(
                                    index,
                                    subrecords.filename(&mut a, get(inputs[0])?, child)?,
                                );
                            } else if child.is_pre()
                                && matches!(
                                    get(args[index])?,
                                    Home::Optional {
                                        bytes: 48,
                                        mutable: true,
                                        ..
                                    }
                                )
                            {
                                // Already materialized by Option::as_mut.
                            } else if data.drop_box
                                && matches!(get(args[index])?, Home::Opaque(_, false))
                            {
                                // The pointee has its own allocation and independent tag table.
                            } else {
                                let h = get(args[index])?;
                                if let Some((root, (handle, table, kind))) = match h {
                                    Home::Opaque(root, false) => {
                                        kv_cells.get(&root).copied().map(|v| (root, v))
                                    }
                                    _ => None,
                                } {
                                    if index != 0
                                        || !matches!(lane, Scalar::Closure(_, Some(true)))
                                        || record::Layout::argument(kind, data).as_ref() != Some(&child)
                                        || !matches!(output, Returns::Record(..))
                                    {
                                        return Err("incompatible key/value replacement".into());
                                    }
                                    let slot = write_slot.ok_or("missing key/value temporary")?;
                                    kv_cell(&mut a, handle, root, slot, table, &child, false, false)?;
                                    record_sources.insert(index, Home::Buffer(slot, child.size, 0));
                                    kv_commit = Some((handle, root, slot, table, child));
                                    continue;
                                }
                                // A staged write cannot return a borrow into the scratch slot.
                                let unused_borrow = || {
                                    let [v] = d.inst_results(i) else { return false };
                                    !f.layout.blocks().any(|b| {
                                        f.layout.block_insts(b).any(|u| {
                                            d.inst_values(u).any(|arg| d.resolve_aliases(arg) == *v)
                                        })
                                    })
                                };
                                // Require the exact SSA projection from the original
                                // exclusive slice. No raw cast or one-past dereference.
                                if let (0, Some(&(ty, kind, layout, write)), Some(&(element, true, len, _))) = (
                                    index, data.table_cells.get(&symbol.index),
                                    source_value(args[index]).and_then(|v| table_bases.get(&v)),
                                ) {
                                    let Home::Opaque(root, false) = h else {
                                        return Err("invalid indexed cell receiver".into());
                                    };
                                    if source(args[index]).and_then(|call| returned.get(&call)) != Some(&root)
                                        || ty != element || child.size != kind.size()
                                        || record::Layout::argument(Scalar::Typed(layout), data).as_ref() != Some(&child)
                                        || !matches!(lane, Scalar::Closure(_, Some(m)) if m == write)
                                    {
                                        return Err("incompatible indexed cell receiver".into());
                                    }
                                    let slot = write_slot.ok_or("missing indexed cell slot")?;
                                    load(&mut a, len, 0)?;
                                    a.cmpi(0, 0);
                                    guard_view(&mut a, Cond::Ne);
                                    record_sources.insert(index, Home::Buffer(slot, child.size, 0));
                                    if write {
                                        // Never read the old (possibly uninitialized) cell.
                                        if !unused_borrow() {
                                            return Err("escaping indexed write borrow".into());
                                        }
                                        cell_commit = Some((slot, root, kind, child, 0));
                                    } else {
                                        project_cell(&mut a, slot, root, kind, &child, false, 0)?;
                                    }
                                    continue;
                                }
                                // Core write initializes a standalone tag at +16. Never
                                // load the old edge, or let the temporary borrow escape.
                                let edge_write = || {
                                    let slot = write_slot?;
                                    let &element = data.pointer_writes.get(&symbol.index)?;
                                    let Home::Opaque(root, false) = h else {
                                        return None;
                                    };
                                    let array = owned_arrays.get(&root)?;
                                    (index == 0
                                        && matches!(
                                            params.as_slice(),
                                            [
                                                Some(Scalar::Closure(_, Some(true))),
                                                Some(Scalar::Opaque)
                                            ]
                                        )
                                        && child.size == 8
                                        && child.shared_projection(0, 64)
                                            == Some((16, Scalar::Opaque))
                                        && array.offset == 0
                                        && array.element == element
                                        && unused_borrow())
                                    .then_some((slot, root, array.tags))
                                };
                                if let Some((slot, root, offset)) = edge_write() {
                                    record_sources.insert(index, Home::Buffer(slot, 8, 0));
                                    cell_commit = Some((slot, root, CopyElement::Pointer, child, offset));
                                    continue;
                                }
                                // Follow only a single SSA producer through exact spills.
                                // The raw pointer stays opaque for all other uses.
                                let cell = || {
                                    if index != 0 || data.cell_transfers.is_empty() {
                                        return None;
                                    }
                                    let Home::Thin(slot, 0, false) = h else {
                                        return None;
                                    };
                                    let mut v = d.resolve_aliases(args[index]);
                                    if let D::StackLoad {
                                        opcode: O::StackLoad,
                                        stack_slot,
                                        offset,
                                    } = d.insts[d.value_def(v).inst()?]
                                    {
                                        if addressed.contains(&stack_slot)
                                            || stores.get(&stack_slot) != Some(&1)
                                        {
                                            return None;
                                        }
                                        v = d.resolve_aliases(
                                            (*definitions
                                                .get(&(stack_slot, i32::from(offset)))?)?,
                                        );
                                    }
                                    let D::Call { func_ref, .. } =
                                        d.insts[d.value_def(v).inst()?]
                                    else {
                                        return None;
                                    };
                                    let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
                                        return None;
                                    };
                                    let id = f.params.user_named_funcs()[k].index;
                                    let &(storage, write) =
                                        data.cell_transfers.get(&(id, symbol.index))?;
                                    if !matches!(lane, Scalar::Closure(_,Some(m)) if m==write)
                                        || record::Layout::argument(storage, data)? != child
                                    {
                                        return None;
                                    }
                                    Some((slot, write))
                                };
                                let boxed = || {
                                    let expected =
                                        *data.mutable_records.get(&(symbol.index, index))?;
                                    let Home::Opaque(slot, false) = h else {
                                        return None;
                                    };
                                    let v = source_value(args[index])?;
                                    if get(v) != Ok(h) {
                                        return None;
                                    }
                                    boxed_reload(f, v, expected, data, &child)?;
                                    Some((slot, true))
                                };
                                if let Some((slot, write)) = cell().or_else(boxed) {
                                    pointer_truth(&mut a, slot);
                                    a.cmpi(0, 0);
                                    guard_view(&mut a, Cond::Ne);
                                    let view = if write {
                                        Home::Mutable(slot, child.size, 0)
                                    } else {
                                        Home::Input(slot, child.size, 0)
                                    };
                                    record_sources.insert(index, view);
                                    continue;
                                }
                                if index == 0 && data.drop_root.is_some() {
                                    let root = data.drop_root.unwrap();
                                    if let Some(path) = data.drop_vec.get(&symbol.index) {
                                        if let Home::Buffer(id,n,8)=h {
                                            if path.len()>1 && path.iter().all(|g|g.0==0 && g.1==8 && g.3)
                                                && records.shared_base(Home::Buffer(id,n+8,0),root,data){
                                                let mut view=subrecords.comparison(&records,&mut a,index,h,&child,path)?;
                                                view.write=true;
                                                nested.insert(index,view);
                                                continue;
                                            }
                                        }
                                        if !matches!(h, Home::Buffer(_, _, 0))
                                            || !records.shared_base(h, root, data)
                                        {
                                            return Err("invalid drain owner".into());
                                        }
                                        let mut view = subrecords
                                            .variant_read(&records, &mut a, index, h, &child, path)?;
                                        view.write = true;
                                        nested.insert(index, view);
                                        continue;
                                    }
                                    if data.drop_children.contains(&symbol.index)
                                        && matches!(h, Home::Opaque(_, false))
                                    {
                                        let mut base =
                                            source_value(args[index]).ok_or("missing child source")?;
                                        let mut delta = 0;
                                        if let Some(D::BinaryImm64 {
                                            opcode: O::IaddImm,
                                            arg,
                                            imm,
                                        }) = source(base).map(|i| d.insts[i])
                                        {
                                            delta = u32::try_from(imm.bits())
                                                .map_err(|_| "invalid boxed offset")?;
                                            base = arg;
                                        }
                                        let Home::Opaque(slot, false) = h else {
                                            unreachable!()
                                        };
                                        let slot = if delta == 0 {
                                            slot
                                        } else {
                                            drop_bases
                                                .get(&slot)
                                                .filter(|(_, off)| *off == Some(delta))
                                                .ok_or("lost box base")?
                                                .0
                                        };
                                        let Some(D::Load {
                                            opcode: O::Load,
                                            arg,
                                            offset,
                                            flags,
                                        }) = source(base).map(|i| d.insts[i])
                                        else {
                                            return Err("missing boxed field".into());
                                        };
                                        let mut parent_arg = arg;
                                        let mut at = i32::from(offset);
                                        if let Some(D::BinaryImm64 {
                                            opcode: O::IaddImm,
                                            arg,
                                            imm,
                                        }) = source(arg).map(|i| d.insts[i])
                                        {
                                            at = at
                                                .checked_add(
                                                    i32::try_from(imm.bits())
                                                        .map_err(|_| "invalid field offset")?,
                                                )
                                                .ok_or("child offset overflow")?;
                                            parent_arg = arg;
                                        }
                                        let owner = if source_value(parent_arg) == Some(inputs[0]) {
                                            get(inputs[0])?
                                        } else if let Some(D::StackLoad{opcode:O::StackAddr,stack_slot,offset})=source(parent_arg).map(|i|d.insts[i]){
                                            at=at.checked_add(i32::from(offset)).ok_or("child offset overflow")?;
                                            *buffers.get(&stack_slot).ok_or("missing boxed owner")?
                                        } else {
                                            return Err("missing parent address".into());
                                        };
                                        if !flags.notrap()
                                            || !records.shared_base(owner, root, data)
                                            || !matches!(
                                                owner,
                                                Home::Mutable(_, _, 0) | Home::Buffer(_, _, 0)
                                            )
                                            || record::Layout::argument(root, data).as_ref() != Some(&child)
                                        {
                                            return Err("invalid child owner".into());
                                        }
                                        let (parent, path) = data
                                            .drop_boxes
                                            .get(&(at as u32, delta))
                                            .ok_or("missing child type")?;
                                        record::Projections::guard_variant(&records, &mut a, owner, path)?;
                                        pointer_truth(&mut a, slot);
                                        a.cmpi(0, 0);
                                        guard_view(&mut a, Cond::Ne);
                                        let parent = record::Layout::argument(*parent, data)
                                            .ok_or("invalid box layout")?;
                                        let remaining =
                                            parent.size.checked_sub(delta).ok_or("child bounds")?;
                                        if records
                                            .layouts
                                            .insert(slot, parent.clone())
                                            .is_some_and(|old| old != parent)
                                        {
                                            return Err("changed box layout".into());
                                        }
                                        let view = if matches!(lane, Scalar::Closure(_, Some(true))) {
                                            Home::Mutable(slot, remaining, delta)
                                        } else {
                                            Home::Input(slot, remaining, delta)
                                        };
                                        record_sources.insert(index, view);
                                        if let Some(temp) = subrecords
                                            .stage(false, &records, &mut a, index, view, lane, child)?
                                        {
                                            nested.insert(index, temp);
                                        }
                                        continue;
                                    }
                                }
                                // A loaded &mut T is already a pointer to the complete
                                // object. Reuse it directly, including its original tag table.
                                if let (Home::Opaque(slot,false),Some(D::Load{opcode:O::Load,arg,flags,offset}))=(h,source(args[index]).map(|op|d.insts[op])) { if index==0 && matches!(lane,Scalar::Closure(_,Some(true)))
                                    && flags.notrap() && inputs.first()==Some(&d.resolve_aliases(arg))
                                    && data.record_borrows.contains(&(symbol.index,i32::from(offset) as u32)) {
                                    record_sources.insert(index,Home::Mutable(slot,child.size,0));
                                    continue;
                                }}
                                if let Home::EnumTag(id) = h {
                                    let (kind, size, value) = data.promoted_tags[&id];
                                    if index != 1 || size != child.size
                                        || data.tag_comparisons.get(&symbol.index) != Some(&lane)
                                        || data.shared_enum_args.get(&(symbol.index, index)) != Some(&kind)
                                    {
                                        return Err("invalid promoted enum comparison".into());
                                    }
                                    nested.insert(index, subrecords.inactive(&mut a, index, h, child, value)?);
                                    continue;
                                }
                                if let Home::Fields(id)=h {
                                    let (bytes,None,true)=&data.local[&id] else{return Err("unsupported literal record".into())};
                                    if matches!(lane,Scalar::Closure(_,Some(false))) && child.size==16 && child.fields==[(0,Scalar::Int(8,false)),(1,Scalar::Int(8,false)),(8,Scalar::Opaque)] && bytes.len()==16 && bytes[0]==0 && bytes[1]<=1 && bytes[2..].iter().all(|&v|v==0){
                                        nested.insert(index,subrecords.inactive(&mut a,index,h,child,bytes[1])?);
                                        continue;
                                    }
                                }
                                if let (Home::Opaque(slot,false),Some((layout,false)))=(h,data.boxed_owner) {
                                    if box_base(args[index]) && matches!(lane,Scalar::Closure(_,Some(false))|Scalar::Typed(_)) {
                                        if let Some(parent)=record::Layout::argument(layout,data){
                                            let owner=Home::Input(slot,parent.size,0);
                                            records.layouts.insert(slot,parent);
                                            record_sources.insert(index,owner);
                                            if let Some(p)=subrecords.stage(false,&records,&mut a,index,owner,lane,child)?{nested.insert(index,p);}
                                            continue;
                                        }
                                    }
                                }
                                if index < 3 && pivot == Some(&false) && matches!(lane, Scalar::Typed(_)) {
                                    let word = Scalar::Int(64, false);
                                    let slice = Scalar::RawSlice(1);
                                    if child.size != 48 || child.fields != [(0, word), (8, word), (16, slice),
                                        (24, word), (32, slice), (40, word)] {
                                        return Err("incompatible pivot record".into());
                                    }
                                    let slot = match h {
                                        Home::Thin(id, 0, false) | Home::Opaque(id, false) => id,
                                        _ => return Err("missing pivot element".into()),
                                    };
                                    record_sources.insert(index, Home::Input(slot, child.size, 0));
                                    continue;
                                }
                                let direct=data.direct_records.contains(&(symbol.index,index));
                                let raw=data.raw_records.contains(&(symbol.index,index));
                                match h {
                                    Home::Thin(slot,0,false) if direct && matches!(lane,Scalar::Closure(_,Some(false))) && matches!(source(args[index]).map(|i|d.insts[i]),Some(D::Call{..}))=>{
                                        record_sources.insert(index,Home::Input(slot,child.size,0));continue;
                                    }
                                    Home::Thin(slot,0,false) if raw || (direct && matches!(source(args[index]).map(|i|d.insts[i]),Some(D::BinaryImm64{opcode:O::IaddImm,..})))=>{
                                        record_sources.insert(index,Home::Input(slot,child.size,0));continue;
                                    }
                                    Home::Thin(slot,1,true) if raw || direct=>{
                                        record_sources.insert(index,Home::Mutable(slot,child.size,0));continue;
                                    }
                                    Home::Opaque(slot,false) if raw => {
                                        let owner=if matches!(lane,Scalar::Closure(_,Some(true))){Home::Mutable(slot,child.size,0)}else{Home::Input(slot,child.size,0)};
                                        record_sources.insert(index,owner);continue;
                                    }
                                    Home::Opaque(slot,false) if direct && !provenance.guarded_records.contains_key(&slot) && provenance.view(slot).is_none()=>{
                                        record_sources.insert(index,Home::Input(slot,child.size,0));continue;
                                    }
                                    Home::Cursor(_) if lane==Scalar::SliceRef(1) && direct=>{ record_sources.insert(index,h);continue; }
                                    Home::Input(slot,16,0) if direct && lane==Scalar::SliceRef(1) && static_slots.values().any(|&s|s==slot)=>{
                                        record_sources.insert(index,h);continue;
                                    }
                                    Home::Optional{slot,bytes:0,present,mutable:false} if lane==Scalar::SliceRef(1) && direct=>{
                                        load(&mut a,Home::Scalar(present),8)?;a.cmpi(8,1);guard_view(&mut a,Cond::Eq);
                                        record_sources.insert(index,Home::Input(slot,16,0));continue;
                                    }
                                    _=>{}
                                }
                                // Match arms can forward the same nullable enum borrow.
                                // Require the exact Rust type and original pair on every
                                // edge before using the selected slot as a shared record.
                                if let Home::Opaque(slot, false) = h {
                                    let arg = d.resolve_aliases(args[index]);
                                    let joined = || {
                                        let sources = carriers.get(&arg)?;
                                        let (root, _, kind) = enum_result(*sources.first()?)?;
                                        let &Home::Input(base, size, 0) =
                                            provenance.guarded_records.get(&root)? else { return None };
                                        (base == root && size == child.size
                                            && data.shared_enum_args.get(&(symbol.index, index)) == Some(&kind)
                                            && join_slots.get(&arg) == Some(&slot)
                                            && records.layouts.get(&root) == Some(&child)
                                            && sources.iter().all(|x| {
                                                homes.get(x) == Some(&Home::Opaque(root, false))
                                            }))
                                            .then_some(size)
                                    };
                                    if let Some(size) = joined() {
                                        pointer_truth(&mut a, slot);
                                        a.cmpi(0, 0);
                                        guard_view(&mut a, Cond::Ne);
                                        record_sources.insert(index, Home::Input(slot, size, 0));
                                        continue;
                                    }
                                }
                                let source = provenance.argument(&mut a, h, lane)?;
                                record_sources.insert(index, source);
                                if let Home::Input(root, _, at) = source {
                                    let hints = records.descriptor(root)
                                        .and_then(|node| data.iterator_hints.get(&(symbol.index, node)));
                                    if let Some(paths) = hints.and_then(|p| p.get(&at)) {
                                        if index == 0 && direct && matches!(lane, Scalar::Typed(_)) {
                                            nested.insert(index, subrecords.iterator_hint(&records, &mut a, source, child, paths)?);
                                            continue;
                                        }
                                    }
                                }
                                if let Some(projected) = subrecords.stage_checked(
                                    direct || raw,
                                    data.drop_glue || data.drop_arguments.contains(&(symbol.index,index)),
                                    &records,
                                    &mut a,
                                    index,
                                    source,
                                    lane,
                                    child,
                                )? {
                                    nested.insert(index, projected);
                                }
                            }
                        }
                        let empty_zst = if let Some(Scalar::Zst(align, write)) = param {
                            let h = get(args[index])?;
                            // Ignored ZST arguments can be spilled as the alignment
                            // sentinel inside a closure or formatting temporary.
                            // Require the exact SSA home as well as a unique source.
                            // Packed, overwritten or merged integers cannot qualify.
                            (matches!(h, Home::Scalar(_)) && source_value(args[index])
                                .is_some_and(|v| sentinel(v, *align) && get(v) == Ok(h)))
                                // A trailing ZST closure has no storage. Never
                                // forward the adjacent record's tagged sidecar.
                                || (*align == 1 && !write && matches!(h, Home::Input(id,0,at)
                                    if records.layouts.get(&id).is_some_and(|layout| layout.size==at)))
                                || (*align == 1 && matches!(h, Home::Mutable(id,0,at)
                                    if records.layouts.get(&id).is_some_and(|layout| layout.size==at) || (at==16 && records.iterators.contains_key(&id))))
                                || (*align == 1 && flagged_field(h, 17))
                                || (matches!(h,Home::Data(id) if !write && *align==1 && data.local[&id].0.is_empty()))
                        } else {
                            false
                        };
                        if empty_zst || empty_args.contains(&(i, index)) {
                            let slot = empty_token.ok_or("missing empty reference slot")?;
                            if !staged_empty {
                                anchor(&mut a, &mut sites)?;
                                a.plocal(10, slot);
                                a.pstore(0, 10, 0);
                                staged_empty = true;
                            }
                            promoted.insert(index, slot);
                        }
                        if matches!(param, Some(Scalar::Template(_))) {
                            if !matches(args[index], 64) || !matches(args[index + 1], 64) {
                                return Err("invalid fmt argument".into());
                            }
                            let ptr = get(args[index])?;
                            let tail = get(args[index + 1])?;
                            let optional = matches!(param, Some(Scalar::Template(true)));
                            if optional && matches!(ptr, Home::Scalar(_)) {
                                load(&mut a, ptr, 0)?;
                                a.cmpi(0, 0);
                                guard_view(&mut a, Cond::Eq);
                                absent_template(&mut a);
                            } else {
                                template(&mut a, &mut sites, data, ptr, tail, optional)?;
                            }
                            let slot = format_base + 3 * formats.len() as u32;
                            a.plocal(10, slot);
                            a.pstore(0, 10, 0);
                            a.plocal(10, slot + 1);
                            a.pstore(2, 10, 0);
                            let tag = Home::Scalar(slot + 2);
                            store(&mut a, tag, 4);
                            formats.insert(index, (slot, tag));
                        }
                        if may_promote(param, ranges, multi) {
                            if let Home::Data(id) | Home::Fields(id) = get(args[index])? {
                                if let Some(Scalar::Ref {
                                    bits,
                                    mutable: false,
                                }) = param
                                {
                                    if !data.indexable.contains(&id)
                                        || data.local[&id].0.len() != (*bits / 8) as usize
                                    {
                                        return Err("invalid promoted scalar reference".into());
                                    }
                                } else if let Some(Scalar::Aggregate(size) | Scalar::Owned(size)) =
                                    param
                                {
                                    if data.local[&id].1.is_some()
                                        || data.local[&id].0.len() != *size as usize
                                    {
                                        return Err("invalid shared static".into());
                                    }
                                } else if data.local[&id].1.is_some()
                                    || !matches(args[index + 1], 64)
                                {
                                    return Err("invalid static byte slice".into());
                                }
                                literal(data, &mut a, &mut sites, id, 0);
                                let slot = next_literal;
                                next_literal += 1;
                                a.plocal(10, slot);
                                a.pstore(0, 10, 0);
                                promoted.insert(index, slot);
                            }
                        }
                    }
                    // Checking both endpoints uses r6. Finish that work
                    // before reloading the caller location into r6:r7.
                    let distance = data.record_distance.filter(|_| {
                        *hidden && params.as_slice() == [Some(Scalar::Cursor(1)); 2]
                            && args.len() == 3 && matches!(get(args[2]), Ok(Home::Location(_)))
                            && inputs.starts_with(&[args[0], args[1]].map(|v| d.resolve_aliases(v)))
                    });
                    if let Some(width) = distance {
                        record_distance(&mut a, get(args[0])?, get(args[1])?, width)?;
                        a.pmov(0, 2);
                        a.mov(2, 6);
                        a.mov(3, 6);
                        a.movi(4, 0);
                    }
                    // SYS_LITERAL clobbers r0:r1. Materialize the last
                    // argument first, then restore earlier argument lanes.
                    if *hidden {
                        let lane = *regs.last().unwrap();
                        let r = lane.min(8);
                        match get(*args.last().unwrap())? {
                            Home::Data(id) if data.local[&id].1.is_some() => {
                                literal(data, &mut a, &mut sites, id, r)
                            }
                            Home::Location(slot) => {
                                a.plocal(10, slot);
                                a.pload(r, 10, 0);
                            }
                            _ => return Err("invalid caller location".into()),
                        }
                        if lane >= 8 {
                            packet_store(&mut a, packet, lane, 8, true)?;
                        }
                    }
                    if let Some((j, _)) = Scalar::clif_inputs(params, 0)
                        .find(|(_, p)| stride(p).is_some())
                        .filter(|_| !multi)
                    {
                        if let Home::Data(id) | Home::Fields(id) = get(args[j])? {
                            if data.local[&id].1.is_some() || !matches(args[j + 1], 64) {
                                return Err("invalid static byte slice".into());
                            }
                            literal(data, &mut a, &mut sites, id, regs[j].min(8));
                            if regs[j] >= 8 {
                                packet_store(&mut a, packet, regs[j], 8, true)?;
                            }
                        }
                    }
                    let mut projection = None;
                    let mut thin_record = None;
                    for (j, param) in Scalar::clif_inputs(params, 0) {
                        let at = regs[j];
                        let r = at.min(8);
                        if let Some(lane) = param.as_ref().filter(|_| stride(param).is_none()) {
                            if let Some(key) = data
                                .local_key
                                .as_ref()
                                .filter(|key| symbol.index == key.callback && j + 1 == args.len())
                            {
                                let Some((value, slot, 3)) = key_value else {
                                    return Err("missing LocalKey borrow".into());
                                };
                                if at >= 8
                                    || source_value(args[j]) != Some(value)
                                    || get(args[j])? != Home::Opaque(slot, false)
                                {
                                    return Err("unrelated LocalKey borrow".into());
                                }
                                // Check the original allocation before forwarding
                                // &T. Never test the pointer using a scalar reload.
                                a.plocal(10, slot);
                                a.pload(r, 10, 0);
                                a.movi(12, key.bytes as i32);
                                a.padd(8, r, 12);
                                key_value = Some((value, slot, 4));
                                continue;
                            }

                            if matches!(lane, Scalar::StrPresence) {
                                let Home::Local(ss) = get(args[j])? else {
                                    return Err("expected optional string slot".into());
                                };
                                let Some(Home::NullableView(_, p)) = stack.get(&(ss, 0, 8)) else {
                                    return Err("missing optional string".into());
                                };
                                load(&mut a, Home::Scalar(*p), r)?;
                                continue;
                            }
                            if matches!(lane, Scalar::Template(_) | Scalar::Tail) {
                                let tail = *lane == Scalar::Tail;
                                let (slot, tag) = formats[&(j - usize::from(tail))];
                                a.plocal(10, slot + u32::from(tail));
                                a.pload(r, 10, 0);
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                if tail {
                                    load(&mut a, tag, (at + 2).min(8))?;
                                    if at + 2 >= 8 {
                                        packet_store(&mut a, packet, at + 2, 8, false)?;
                                    }
                                }
                                continue;
                            }
                            if *lane == Scalar::VTable {
                                if let Home::LocalTable(id) = get(args[j])? {
                                    if j == 0 || !concrete_receivers.contains(&(i, j - 1)) {
                                        return Err("unpaired concrete vtable".into());
                                    }
                                    if data.tables[&id].type_id {
                                        a.plocal(10, table_slots[&id]);
                                        a.pload(r, 10, 32);
                                    } else {
                                        a.plocal(r, table_slots[&id]);
                                    }
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                            }
                            if matches!(lane, Scalar::DynData(_) | Scalar::VTable) {
                                // Both halves must be adjacent loads through the
                                // original exclusive receiver, with the exact trait type.
                                if j<2 && args.len()>=2 && data.dynamic_arguments.contains_key(&symbol.index) {
                                    let pair=||{
                                        let i0=source(args[0])?;
                                        let i1=source(args[1])?;
                                        let D::Load{opcode:O::Load,arg,offset,flags}=d.insts[i0] else{return None};
                                        let D::Load{opcode:O::Load,arg:other,offset:at,flags:second}=d.insts[i1] else{return None};
                                        let h=get(arg).ok()?;
                                        let off=i32::from(offset);
                                        (flags.notrap() && second.notrap() && f.layout.next_inst(i0)==Some(i1)
                                            && arg==other && matches!(h,Home::Mutable(_,_,0))
                                            && h==get(inputs[usize::from(indirect)]).ok()? && i32::from(at)==off+8
                                            && data.dynamic_arguments[&symbol.index].contains(&off)).then_some(())
                                    };
                                    if pair().is_some() {
                                        if let (Home::Opaque(x,false),Home::Opaque(y,false))=(get(args[0])?,get(args[1])?) {
                                            a.plocal(10,if j==0{x}else{y});
                                            a.pload(r,10,0);
                                            continue;
                                        }
                                    }
                                }
                                let slot = match (*lane, get(args[j])?) {
                                    (Scalar::DynData(write), Home::DynData(slot, mutable))
                                        if !write || mutable =>
                                    {
                                        slot
                                    }
                                    (Scalar::VTable, Home::VTable(slot))
                                        if j > 0
                                            && matches!(get(args[j-1])?,Home::DynData(data,_) if data+1==slot) =>
                                    {
                                        slot
                                    }
                                    _ => return Err("mismatched protected trait object".into()),
                                };
                                a.plocal(10, slot);
                                a.pload(r, 10, 0);
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                continue;
                            }
                            if matches!(output, Returns::DescriptorCast)
                                && matches!(lane, Scalar::Opaque | Scalar::StrSlot)
                            {
                                if let Home::Cursor(v) = get(args[j])? {
                                    thin_address(&mut a, Home::Slice(v), r, 0)?;
                                    continue;
                                }
                            }
                            if matches!(
                                lane,
                                Scalar::SharedFormatter(..) | Scalar::StrSlot | Scalar::Formatter
                            ) {
                                if let (Scalar::Formatter, h @ Home::Buffer(id, 24, 0)) =
                                    (*lane, get(args[j])?)
                                {
                                    if records
                                        .layouts
                                        .get(&id)
                                        .is_some_and(record::Layout::is_formatter)
                                    {
                                        result_address(&mut a, h, r)?;
                                        if at >= 8 {
                                            packet_store(&mut a, packet, at, 8, true)?;
                                        }
                                        continue;
                                    }
                                }
                                let slot = match (*lane, get(args[j])?) {
                                    (Scalar::Formatter,Home::Opaque(slot,false)) if data.direct_records.contains(&(symbol.index,j))=>slot,
                                    (Scalar::StrSlot, Home::StrSlot(slot)) => slot,
                                    (Scalar::StrSlot, Home::Opaque(slot, false))
                                        if matches!(provenance.backing(slot),Some(Home::Input(id,16,0)|Home::Buffer(id,16,0))
                                            if records.layouts.get(id)==record::Layout::argument(Scalar::SliceRef(1),data).as_ref()) =>
                                    {
                                        slot
                                    }
                                    (
                                        Scalar::Formatter | Scalar::SharedFormatter(..),
                                        Home::Formatter(slot),
                                    ) => slot,
                                    (
                                        Scalar::SharedFormatter(at, n),
                                        Home::SharedFormatter(slot, off, size),
                                    ) if at == off && n == size => slot,
                                    _ => return Err("incompatible protected descriptor".into()),
                                };
                                a.plocal(10, slot);
                                a.pload(r, 10, 0);
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                continue;
                            }
                            if *lane == Scalar::FormatRef {
                                format_address(&mut a, get(args[j])?, r)?;
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                continue;
                            }
                            if let Scalar::Vector(size) = *lane {
                                if vector_address(&mut a, get(args[j])?, r)? != size {
                                    return Err("format vector size".into());
                                }
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                continue;
                            }
                            if record::Layout::argument(*lane, data).is_some() {
                                let h = if let Some(child) = nested.get(&j) {
                                    child.temp
                                } else {
                                    match get(args[j])? {
                                        h @ Home::Optional {
                                            bytes: 48,
                                            mutable: true,
                                            ..
                                        } if record::Layout::argument(*lane, data)
                                            .is_some_and(|l| l.is_pre()) =>
                                        {
                                            optional_borrow(&mut a, h, true)?
                                        }
                                        Home::Opaque(id, false) if data.drop_box => {
                                            a.plocal(10, id);
                                            a.pload(r, 10, 0);
                                            if at >= 8 {
                                                packet_store(&mut a, packet, at, 8, true)?;
                                            }
                                            continue;
                                        }
                                        _ => *record_sources
                                            .get(&j)
                                            .ok_or("unstaged record argument")?,
                                    }
                                };
                                if let Home::Cursor(v)=h {descriptor_address(&mut a,v,r)?;}else{result_address(&mut a,h,r)?;}
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                continue;
                            }
                            if let Scalar::Iterator(kind) = *lane {
                                let h = get(args[j])?;
                                // With inlining, Fuse can pass its active record directly.
                                // Otherwise as_mut and branch pass an opaque mutable borrow.
                                let h = match h {
                                    Home::Optional {
                                        slot,
                                        bytes: 0,
                                        present,
                                        mutable: true,
                                    } if j == 0 && kind == IterKind::Plain(1) => {
                                        load(&mut a, Home::Scalar(present), 8)?;
                                        a.cmpi(8, 1);
                                        guard_view(&mut a, Cond::Eq);
                                        Home::Mutable(slot, 16, 0)
                                    }
                                    _ => h,
                                };
                                if let (Home::Opaque(slot,false),Some(D::Call{func_ref,..}))=(h,source(args[j]).map(|op|d.insts[op])) {
                                    if data.direct_records.contains(&(symbol.index,j)) && matches!(d.ext_funcs[func_ref].name,ExternalName::User(name) if data.inserted_iters.get(&f.params.user_named_funcs()[name].index)==Some(&kind)){
                                    a.plocal(10,slot);a.pload(r,10,0);
                                    if at>=8{packet_store(&mut a,packet,at,8,true)?;}
                                    continue;
                                }}
                                let map = kind == IterKind::Plain(1)
                                    && matches!(h, Home::Mutable(slot,16,0) if records.layouts.get(&slot).is_some_and(|l|l.is_optional_iter()));
                                if records.iterator(h).is_none()
                                    && (r == 0 || (map && sret && r == 2))
                                    && j == 0
                                    && (data.direct_records.contains(&(symbol.index,j)) && matches!(ret,[Scalar::Int(32|64,_)]|[Scalar::Int(64,_),Scalar::Int(64,_)]) || matches!(ret, [Scalar::Ref { .. }])
                                        // Fuse::try_fold returns a byte. Map::next may use
                                        // two integer lanes or an indirect result.
                                        || (map && (sret || matches!(ret,
                                            [Scalar::Int(8, false)] | [Scalar::Int(64, _), Scalar::Int(64, _)])))
                                        // CharIndices and the wide adapter both have a
                                        // 24-byte record. A code point uses a niche in
                                        // core and two lanes in the consumer crate.
                                        || (kind == IterKind::Plain(1)
                                            && matches!(h, Home::Mutable(_, 24, 0))
                                            && matches!(ret, [Scalar::Int(32, false)] | [Scalar::Int(32, false), Scalar::Int(32, false)]))
                                        // try_fold returns ControlFlow in two integer lanes.
                                        || (flagged_field(h, 0) && matches!(ret, [Scalar::Int(64, _), Scalar::Int(64, _)]))
                                        || (kind == IterKind::Descriptors
                                            && matches!(output, Returns::StrSlot))
                                        || matches!(output,Returns::Optional(n,w) if *n==kind.stride() && (!*w || matches!(kind, IterKind::Mutable(_)))))
                                {
                                    let slot =
                                        projection_slot.ok_or("expected protected iterator")?;
                                    let tag = records.project(&mut a, h, kind, slot)?;
                                    if r != 0 {
                                        a.pmov(r, 0);
                                    }
                                    projection = Some((h, slot, tag, kind));
                                    continue;
                                }
                                let it =
                                    records.iterator(h).ok_or("expected protected iterator")?;
                                if extent(h)? != 16 || it.kind != kind || it.initialized != 3 {
                                    return Err("incompatible iterator argument".into());
                                }
                                result_address(&mut a, h, r)?;
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                continue;
                            }
                            if let Scalar::MutAggregate(size)
                            | Scalar::Aggregate(size)
                            | Scalar::Owned(size) = *lane
                            {
                                let h = get(args[j])?;
                                let h = if matches!(lane, Scalar::Owned(_)) {
                                    h
                                } else {
                                    provenance.resolve(h)
                                };
                                if let (Scalar::Aggregate(8), Home::Opaque(slot, false)) = (*lane, h) {
                                    if let Some(&(base, field)) = pair_fields.get(&slot) {
                                        if data.plain_borrows.get(&(symbol.index, j)) == Some(&field) {
                                            pointer_truth(&mut a, base);
                                            a.cmpi(0, 0);
                                            guard_view(&mut a, Cond::Ne);
                                            thin_address(&mut a, Home::Thin(slot, 8, false), r, 8)?;
                                            a.movi(12, 8);
                                            a.padd(10, r, 12);
                                            if at >= 8 { packet_store(&mut a, packet, at, 8, true)?; }
                                            continue;
                                        }
                                    }
                                }
                                if let (
                                    48,
                                    Returns::Optional(48, true),
                                    Some(slot),
                                    Home::Local(ss),
                                ) = (size, output, pre_slot, h)
                                {
                                    let (
                                        Some(Home::Optional {
                                            slot: state,
                                            present: p,
                                            bytes: 8,
                                            mutable: true,
                                        }),
                                        Some(Home::Optional {
                                            slot: strategy,
                                            present: q,
                                            bytes: 32,
                                            mutable: false,
                                        }),
                                    ) = (stack.get(&(ss, 0, 8)), stack.get(&(ss, 8, 8)))
                                    else {
                                        return Err("invalid prefilter pair".into());
                                    };
                                    load(&mut a, Home::Scalar(*p), 2)?;
                                    load(&mut a, Home::Scalar(*q), 3)?;
                                    a.cmp(2, 3);
                                    guard_view(&mut a, Cond::Eq);
                                    a.plocal(r, slot);
                                    a.pwrite(2, r, 8);
                                    a.cmpi(2, 0);
                                    a.bcc(Cond::Eq, 7);
                                    for (id, off) in [(*state, 16), (*strategy, 32)] {
                                        a.plocal(10, id);
                                        a.pload(8, 10, 0);
                                        a.pstore(8, r, off);
                                    }
                                    continue;
                                }
                                if let Home::Optional { bytes, .. } = h {
                                    let write = matches!(lane, Scalar::MutAggregate(_));
                                    if !matches(args[j], 64)
                                        || bytes != size
                                        || matches!(lane, Scalar::Owned(_))
                                    {
                                        return Err("optional aggregate argument layout".into());
                                    }
                                    let payload = optional_borrow(&mut a, h, write)?;
                                    result_address(&mut a, payload, r)?;
                                    a.movi(12, size as i32);
                                    a.padd(10, r, 12);
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                if let (Scalar::MutAggregate(_), Home::Thin(slot, n, writable)) =
                                    (*lane, h)
                                {
                                    if !writable || n != size || !matches(args[j], 64) {
                                        return Err("invalid mutable aggregate reborrow".into());
                                    }
                                    a.plocal(10, slot);
                                    a.pload(r, 10, 0);
                                    // Validate the complete object before the call, even
                                    // when the callee never accesses its last byte.
                                    a.movi(12, size as i32);
                                    a.padd(10, r, 12);
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                if let Some(&slot) = promoted.get(&j) {
                                    a.plocal(10, slot);
                                    a.pload(r, 10, 0);
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                // Fixed-size borrows keep the source's write permission.
                                // A raw cursor still needs the complete span checked before
                                // handing the callee a single protected address.
                                let write = matches!(lane, Scalar::MutAggregate(_));
                                let bounded = match h {
                                    Home::Slice(view) | Home::Raw(view) => !write || view.mutable,
                                    Home::Thin(_, n, _) => n == size && !write,
                                    Home::Ref(_, bits, writable) => {
                                        bits == size * 8 && (!write || writable)
                                    }
                                    Home::Cell(_, bits) => bits == size * 8,
                                    _ => false,
                                };
                                if bounded
                                    && !matches!(lane, Scalar::Owned(_))
                                    && matches(args[j], 64)
                                {
                                    thin_address(&mut a, h, r, size)?;
                                    if matches!(h, Home::Thin(..)) {
                                        a.movi(12, size as i32);
                                        a.padd(10, r, 12);
                                    }
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                // By-value copies still require a whole object. A
                                // borrow may select a smaller field at the current
                                // cursor. The callee binds exactly its declared
                                // size, even when the parent has trailing fields.
                                if !matches(args[j], 64)
                                    || (!records.plain_field(h, size)
                                        && !(matches!(
                                            lane,
                                            Scalar::Aggregate(_) | Scalar::MutAggregate(_)
                                        ) && records.numeric_region(h, size))
                                        && !(write
                                            && matches!(h, Home::Mutable(..))
                                            && records.shared_bytes(h, size))
                                        && !(matches!(lane, Scalar::Aggregate(_))
                                            && records.shared_bytes(h, size))
                                        && !(write && data.option_takes.contains(&symbol.index) && records.plain_payload(h,size))
                                        && !(data.drop_glue && records.plain_drop_field(h, size))
                                        && !(matches!(lane, Scalar::Aggregate(16))
                                            && records.conversion_tail(h, size))
                                        && !(matches!(lane, Scalar::Aggregate(4))
                                            && records.needle(h))
                                        && !(write && size == 1 && records.map_byte(h, 11)))
                                    || (matches!(lane, Scalar::Owned(_)) && extent(h)? != size)
                                    || !matches!(
                                        h,
                                        Home::Input(..)
                                            | Home::Mutable(..)
                                            | Home::Buffer(..)
                                            | Home::Indexed { .. }
                                    )
                                {
                                    return Err("aggregate argument size".into());
                                }
                                field_address(&mut a, h, size, write, r)?;
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                continue;
                            }
                            if let Scalar::Nested(bits) = *lane {
                                nested_address(&mut a, get(args[j])?, r, bits)?;
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                continue;
                            }
                            if let Scalar::Ref { bits, mutable } = *lane {
                                if !matches(args[j], 64) {
                                    return Err("reference argument layout".into());
                                }
                                let h = provenance.resolve(get(args[j])?);
                                if let Some(&slot) = promoted.get(&j) {
                                    a.plocal(10, slot);
                                    a.pload(r, 10, 0);
                                } else if matches!(
                                    h,
                                    Home::Input(..)
                                        | Home::Mutable(..)
                                        | Home::Buffer(..)
                                        | Home::Indexed { .. }
                                ) {
                                    if records.contains(h)
                                        && !(!mutable && records.shared_bytes(h, bits / 8))
                                        && !records.numeric_member(h, bits)
                                        && !(!mutable
                                            && bits == 64
                                            && records.conversion_tail(h, 8))
                                        && !(data.direct_records.contains(&(symbol.index,j)) && records.numeric_region(h,bits/8) && records.integer_field(h,bits))
                                        && !(mutable && bits==64 && data.length_borrows.contains(&symbol.index) && matches!(h,Home::Mutable(_,8,16)) && records.integer_field(h,bits))
                                        && !(mutable && bits == 64 && records.adapter_word(h))
                                        && !(mutable && bits == 8 && flagged_field(h, 16))
                                        && !(!mutable && bits == 8 && records.map_byte(h, 10))
                                        && !(mutable && bits == 16 && wide_field(&records, h, 16))
                                        && !(!mutable
                                            && concrete_receivers.contains(&(i, j))
                                            && records.integer_field(h, bits))
                                    {
                                        return Err("scalar borrow of protected record".into());
                                    }
                                    field_address(&mut a, h, bits / 8, mutable, r)?;
                                } else if matches!(h,Home::Cell(_,width) if !mutable && bits<width) { let Home::Cell(slot,_)=h else{unreachable!()};
                                    a.plocal(r,slot);
                                } else if let Home::Slice(view) | Home::Raw(view) = h {
                                    // Iterator predicates borrow one element at the saved
                                    // position. Never forward an end cursor as a reference.
                                    if mutable && !view.mutable {
                                        return Err("shared iterator element used mutably".into());
                                    }
                                    view.position(&mut a, 8)?;
                                    cursor_alignment(&mut a, 8, bits / 8);
                                    if matches!(h,Home::Raw(_)) && bare_roots.contains(&view.root) {
                                        // A raw tail pointer may move backwards within its allocation.
                                        view.position(&mut a,12)?;
                                        a.plocal(10,view.root);
                                        a.pload(r,10,0);
                                        a.padd(r,r,12);
                                        a.movi(12,(bits/8) as i32);
                                        a.padd(8,r,12);
                                    }else{
                                        thin_address(&mut a,h,r,bits/8)?;
                                    }
                                } else {
                                    if matches!(h,Home::Optional{slot,bytes:8,mutable:false,..} if bits==32 && !mutable && tuple_first.get(&slot).is_some_and(|t|Some(t)==data.tuple_readers.get(&symbol.index))) {
                                        let payload=optional_borrow(&mut a,h,false)?;
                                        result_address(&mut a,payload,r)?;
                                    }else{
                                        if j==0 && data.forwarded_refs.contains(&(symbol.index,bits,mutable)) && matches!(h,Home::Opaque(_,false)) {
                                            let Home::Opaque(id,false)=h else{unreachable!()};
                                            a.plocal(10,id);a.pload(r,10,0);
                                        }else{ref_address(&mut a, h, r, bits, mutable)?;}
                                    }
                                }
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                continue;
                            }
                            if let Scalar::VariantWord(active) = *lane {
                                send_variant(&mut a, get(args[j - 1])?, get(args[j])?, r, active)?;
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                    variant_number(&mut a, get(args[j])?, 8)?;
                                    packet_store(&mut a, packet, at + 2, 8, false)?;
                                } else if at == 6 {
                                    packet_store(&mut a, packet, 8, 8, false)?;
                                }
                                continue;
                            }
                            if let Scalar::TaggedRaw(active, n, w) = *lane {
                                send_tagged(
                                    &mut a,
                                    r,
                                    get(args[j - 1])?,
                                    homes[&d.resolve_aliases(args[j])],
                                    active,
                                    n,
                                    w,
                                )?;
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                continue;
                            }
                            if let Scalar::Optional(n, mutable) = *lane {
                                // TC144 snapshots require a tagged pointer even for None.
                                // Give absent arguments a dedicated empty local, never
                                // a reference to the caller's data or another argument.
                                let Some(Home::Scalar(slot)) = absent_slot else {
                                    unreachable!()
                                };
                                let flag = if at >= 8 { 12 } else { r + 2 };
                                let h = get(args[j])?;
                                let pre = matches!(
                                    params.as_slice(),
                                    [
                                        _,
                                        Some(Scalar::Optional(8, true)),
                                        Some(Scalar::Optional(32, false)),
                                        ..
                                    ]
                                );
                                if pre
                                    && j == 1
                                    && (n, mutable) == (8, true)
                                    && matches!(h, Home::Mutable(_, 8, 0))
                                {
                                    result_address(&mut a, h, r)?;
                                    a.movi(flag, 1);
                                } else if let (32, false, Some(off)) = (
                                    n,
                                    mutable,
                                    records.opaque_offset(h).filter(|_| pre && j == 2),
                                ) {
                                    result_address(&mut a, h, 8)?;
                                    a.movi(12, off);
                                    a.padd(8, 8, 12);
                                    a.pload(r, 8, 0);
                                    a.movi(flag, 1);
                                } else {
                                    optional_at(&mut a, h, n, mutable, r, flag)?;
                                }
                                a.cmpi(flag, 0);
                                a.bcc(Cond::Ne, 2);
                                a.plocal(r, slot);
                                if at >= 8 {
                                    // Preserve R12 until the tagged pair has been stored.
                                    a.plocal(10, packet.ok_or("missing optional packet")?);
                                    a.pstore(8, 10, 8 * i32::from(at - 8));
                                    a.mov(8, 12);
                                }
                                if at + 2 >= 8 {
                                    packet_store(&mut a, packet, at + 2, 8, false)?;
                                }
                                continue;
                            }
                            if let Scalar::Zst(align, write) = *lane {
                                match get(args[j])? {
                                    Home::Zst(slot, actual, mutable)
                                        if actual >= align && (!write || mutable) =>
                                    {
                                        a.plocal(10, slot);
                                        a.pload(r, 10, 0);
                                    }
                                    _ if promoted.contains_key(&j) => {
                                        a.plocal(10, promoted[&j]);
                                        a.pload(r, 10, 0);
                                    }
                                    // Byte-aligned markers need a non-null identity
                                    // but no byte access. Keep the original tag.
                                    Home::Opaque(slot, false) if align == 1 && !write => {
                                        a.plocal(10, slot);
                                        a.pload(r, 10, 0);
                                        a.or(12, r, r + 1);
                                        a.cmpi(12, 0);
                                        guard_view(&mut a, Cond::Ne);
                                    }
                                    h @ Home::Thin(_, _, writable)
                                        if align == 1 && (!write || writable) =>
                                    {
                                        thin_address(&mut a, h, r, 0)?;
                                        a.or(12, r, r + 1);
                                        a.cmpi(12, 0);
                                        guard_view(&mut a, Cond::Ne);
                                    }
                                    h @ (Home::Mutable(..) | Home::Buffer(..)) if align == 1 => {
                                        field_address(&mut a, h, 0, write, r)?;
                                    }
                                    // A shared, byte-aligned marker can be at the end
                                    // of a plain input. Validate its address without a read.
                                    h @ Home::Input(..)
                                        if align == 1 && !write && !records.contains(h) =>
                                    {
                                        field_address(&mut a, h, 0, false, r)?;
                                    }
                                    _ => {
                                        return Err("invalid zero-sized reference".into());
                                    }
                                }
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                continue;
                            }
                            if c_byte_query(params, output) {
                                let h = get(args[j])?;
                                if records.contains(h) {
                                    return Err("protected record used as string".into());
                                }
                                let bounded = match h {
                                    Home::Buffer(..) | Home::Mutable(..) | Home::Input(..) => {
                                        field_address(&mut a, h, 1, false, 0)?;
                                        a.movi(2, extent(h)? as i32);
                                        true
                                    }
                                    Home::Data(id) | Home::Fields(id)
                                        if data.local[&id].1.is_none() =>
                                    {
                                        literal(data, &mut a, &mut sites, id, 0);
                                        alu::constant(&mut a, 2, data.local[&id].0.len() as i64);
                                        true
                                    }
                                    Home::Raw(v) | Home::Slice(v) => {
                                        raw_address(&mut a, h, 0, 1)?;
                                        v.position(&mut a, 12)?;
                                        load(&mut a, Home::Scalar(v.length), 2)?;
                                        a.sub(2, 2, 12);
                                        true
                                    }
                                    _ => {
                                        raw_address(&mut a, h, 0, 1)?;
                                        false
                                    }
                                };
                                if bounded && target == "strlen" {
                                    check_terminator(&mut a);
                                }
                                continue;
                            }
                            if ranges && matches!(lane, Scalar::Thin(..)) {
                                let write = matches!(lane, Scalar::Thin(_, true));
                                let count = get(args[2])?;
                                let h = provenance.resolve(get(args[j])?);
                                if let Some(&slot) = promoted.get(&j) {
                                    if write {
                                        return Err("immutable copy destination".into());
                                    }
                                    if let Home::Data(id) | Home::Fields(id) = h {
                                        load(&mut a, count, 12)?;
                                        alu::constant(&mut a, 8, data.local[&id].0.len() as i64);
                                        a.cmp(12, 8);
                                        guard_view(&mut a, Cond::Ule);
                                    }
                                    a.plocal(10, slot);
                                    a.pload(r, 10, 0);
                                } else if let Home::Raw(view) | Home::Slice(view) = h {
                                    if write && !view.mutable {
                                        return Err("shared copy destination".into());
                                    }
                                    view.address(&mut a, r, count, 1)?;
                                } else if let Home::Thin(slot, 1, writable) = h {
                                    if write && !writable {
                                        return Err("read-only copy destination".into());
                                    }
                                    a.plocal(10, slot);
                                    a.pload(r, 10, 0);
                                } else if !write
                                    && records.needle(h)
                                    && matches!(h, Home::Mutable(..))
                                {
                                    let Home::Mutable(slot, _, off) = h else {
                                        unreachable!()
                                    };
                                    aggregate_slice(
                                        &mut a,
                                        Home::Input(slot, 4, off),
                                        count,
                                        1,
                                        r,
                                        false,
                                    )?;
                                } else if !records.contains(h) {
                                    aggregate_slice(&mut a, h, count, 1, r, write)?;
                                } else {
                                    return Err("protected record used as bytes".into());
                                }
                                continue;
                            }
                            if matches!(lane, Scalar::Cursor(_) | Scalar::PartPosition) {
                                let width = if let Scalar::Cursor(width) = *lane {
                                    width
                                } else {
                                    1
                                };
                                let operand = |v| -> Result<Home, String> {
                                    match get(v)? {
                                        Home::Local(slot)
                                            if data.nonnull_eq.contains(&symbol.index) =>
                                        {
                                            stack
                                                .get(&(slot, 0, 8))
                                                .copied()
                                                .ok_or("missing NonNull comparator cell".into())
                                        }
                                        h => Ok(h),
                                    }
                                };
                                let (left, right) = (operand(args[0])?, operand(args[1])?);
                                if matches!(lane, Scalar::PartPosition)
                                    && !matches!((left, right), (Home::PartCursor(x), Home::PartCursor(y)) if x.length == y.length)
                                {
                                    return Err("expected matching Part cursors".into());
                                }
                                if distance.is_some() {
                                    continue;
                                }
                                let (x, y) = match (left, right) {
                                    (Home::PartCursor(x), Home::PartCursor(y))
                                    | (Home::PtrCursor(x), Home::PtrCursor(y))
                                        if width == 1 =>
                                    {
                                        (x, y)
                                    }
                                    (Home::Cursor(x), Home::Cursor(y))
                                        if width == 1 || width == cursor_width.unwrap_or(16) =>
                                    {
                                        (x, y)
                                    }
                                    (Home::Slice(x), Home::Slice(y)) => (x, y),
                                    (Home::Raw(x), Home::Raw(y)) if x.length == y.length => (x, y),
                                    _ => return Err("incompatible protected cursors".into()),
                                };
                                if x.root != y.root {
                                    return Err("unrelated protected cursors".into());
                                }
                                if j == 0 {
                                    a.plocal(10, x.root);
                                    a.pload(0, 10, 0);
                                    load(&mut a, Home::Scalar(x.length), 2)?;
                                    cursor_alignment(&mut a, 2, width);
                                    if width.is_power_of_two() {
                                        a.movi(12, width.trailing_zeros() as i32);
                                        a.shr(2, 2, 12);
                                    } else {
                                        a.movi(12, width as i32);
                                        a.udiv(2, 2, 12);
                                    }
                                    x.position(&mut a, 3)?;
                                    y.position(&mut a, 4)?;
                                    // A table is measured in cells at this boundary.
                                    if matches!(left, Home::PartCursor(_) | Home::PtrCursor(_)) {
                                        let stride = if matches!(left, Home::PartCursor(_)) {
                                            24
                                        } else {
                                            8
                                        };
                                        for r in 2..=4 {
                                            cursor_alignment(&mut a, r, stride);
                                            a.movi(12, stride as i32);
                                            a.udiv(r, r, 12);
                                        }
                                    }
                                }
                                continue;
                            }
                            if matches!(lane, Scalar::Part) {
                                match get(args[j])? {
                                    Home::PartCursor(v) => {
                                        v.position(&mut a, 12)?;
                                        load(&mut a, Home::Scalar(v.length), 8)?;
                                        a.cmp(12, 8);
                                        guard_view(&mut a, Cond::Ult);
                                        part_offset(&mut a);
                                        a.plocal(10, v.root);
                                        a.pload(8, 10, 0);
                                        a.padd(8, 8, 12);
                                        a.pload(r, 8, 0);
                                    }
                                    Home::Part(slot) => {
                                        a.plocal(10, slot);
                                        a.pload(r, 10, 0);
                                    }
                                    Home::Optional {
                                        slot,
                                        bytes: 0,
                                        present,
                                        ..
                                    } => {
                                        load(&mut a, Home::Scalar(present), 12)?;
                                        a.cmpi(12, 1);
                                        guard_view(&mut a, Cond::Eq);
                                        a.plocal(10, slot);
                                        if part_refs.contains(&slot) {
                                            a.pload(r, 10, 0);
                                        } else {
                                            a.pload(8, 10, 0);
                                            a.pload(r, 8, 0);
                                        }
                                    }
                                    _ => return Err("missing protected Part".into()),
                                }
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                continue;
                            }
                            if matches!(lane, Scalar::Opaque) {
                                if let Home::ArrayCell(id) = get(args[j])? {
                                    if j == 0 && data.control_consumers.contains(&symbol.index) {
                                        if let Some(&slot) = empty_tables.get(&id) {
                                            a.plocal(r, slot);
                                            continue;
                                        }
                                    }
                                    if j != 1
                                        || data.array_comparisons.get(&symbol.index) != Some(&data.local[&id].0.len())
                                    {
                                        return Err("invalid promoted array comparison".into());
                                    }
                                    a.plocal(r, array_cells[&id]);
                                    continue;
                                }
                                if j == 0 {
                                    if let Some(&(owner, tag, len)) = data.node_init_calls.get(&symbol.index) {
                                        let Home::Thin(root, 0, true) = get(args[j])? else {
                                            return Err("missing writable node".into());
                                        };
                                        if projected_writes.get(&root) != Some(&owner) {
                                            return Err("mismatched node allocation".into());
                                        }
                                        a.plocal(10, root);
                                        a.pload(8, 10, 0);
                                        a.plocal(r, write_slot.ok_or("missing node slot")?);
                                        for (offset, at) in [(tag, 0), (len, 16)] {
                                            a.movi(12, offset);
                                            a.padd(4, 8, 12);
                                            a.pstore(4, r, at);
                                        }
                                        continue;
                                    }
                                    if data.node_writes.get(&symbol.index) == Some(&0) {
                                        let Home::Opaque(slot, false) = get(args[j])? else {
                                            return Err("invalid parent address".into());
                                        };
                                        a.plocal(10, slot);
                                        a.pload(8, 10, 0);
                                        a.pload(r, 8, 0);
                                        continue;
                                    }
                                }
                                if data.drop_stack_vec == Some(symbol.index)
                                    && j == 0
                                    && matches!(args,[_,n] if source_value(*n).is_some_and(|v|sentinel(v,1)))
                                {
                                    if let Home::Thin(slot, 0, false) = get(args[j])? {
                                        if stack_array == Some(slot) {
                                            a.plocal(10, slot);
                                            a.pload(r, 10, 0);
                                            continue;
                                        }
                                    }
                                }
                                // The no-drop arm uses the null niche of the same
                                // callable lane, including in an overflow packet.
                                if j + 1 == args.len() && data.drop_consumers.contains(target)
                                    && matches!(get(args[j])?, Home::Scalar(_))
                                    && source_value(args[j]).is_some_and(|v| sentinel(v, 0))
                                {
                                    a.movi(r, 0);
                                    a.movi(r + 1, 0);
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                if let Home::DropToken(slot) = get(args[j])? {
                                    if j + 1 != args.len() || !data.drop_consumers.contains(target) {
                                        return Err("untyped drop token argument".into());
                                    }
                                    a.plocal(10, slot);
                                    a.pload(r, 10, 0);
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                let key = (symbol.index, j);
                                let value = match get(args[j])? {
                                    Home::Variant(slot, flag, _) => {
                                        load(&mut a, Home::Scalar(flag), 12)?;
                                        a.cmpi(12, 1);
                                        guard_view(&mut a, Cond::Eq);
                                        Home::Opaque(slot, false)
                                    }
                                    h => h,
                                };
                                // Reborrow the actual tag table, including the tags of
                                // earlier fields in the enclosing record. No temporary.
                                if let Some(&(elem, count)) = data.pointer_table_arrays.get(&symbol.index).filter(|_| j == 0) {
                                    let h = provenance.resolve(value);
                                    let table = match value {
                                        Home::Thin(root, 0, _) | Home::Opaque(root, false) =>
                                            provenance.facts(root).array.filter(|a| a.mutable)
                                                .or_else(|| owned_arrays.get(&root).copied())
                                                .map(|a| (root, a)),
                                        _ => None,
                                    };
                                    if let Some((root, array)) = table {
                                        if array.offset != 0 || array.count != count || array.element != elem {
                                            return Err("incompatible embedded tag table".into());
                                        }
                                        a.plocal(10, root);
                                        a.pload(r, 10, 0);
                                        alu::constant(&mut a, 12, i64::from(array.tags));
                                    } else {
                                        let &(layout, true) = data.record_args.get(&key).ok_or("missing tag table layout")? else {
                                            return Err("read-only tag table".into());
                                        };
                                        if !matches!(h, Home::Mutable(..) | Home::Buffer(..))
                                            || !record::Layout::argument(layout, data).is_some_and(|l|
                                                records.shared_base(h, layout, data) || records.shared_child(h, &l))
                                        {
                                            return Err("incompatible tag table layout".into());
                                        }
                                        result_address(&mut a, h, r)?;
                                        a.movi(12, records.compact_tag(h).ok_or("missing tag table")?);
                                    }
                                    a.padd(r, r, 12);
                                    continue;
                                }
                                if let Home::PayloadRef(slot, input) = value {
                                    if !data.payload_borrows.contains(&(symbol.index, j, input)) {
                                        return Err("incompatible payload borrow".into());
                                    }
                                    let h = Home::Input(slot, 8, 0);
                                    let layout = match data.record_args.get(&key) {
                                        Some(&(layout, false)) => Some(layout),
                                        None if j == 0 => {
                                            data.shared_arguments.get(&symbol.index).copied()
                                        }
                                        _ => None,
                                    };
                                    if !layout.is_some_and(|l| records.shared_base(h, l, data)) {
                                        return Err("incompatible payload layout".into());
                                    }
                                    result_address(&mut a, h, r)?;
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                if let Home::BorrowCell(slot, input) = value {
                                    if !data.cell_inputs.contains(&(symbol.index, j, input)) {
                                        return Err("incompatible reference cell".into());
                                    }
                                    a.plocal(r, slot);
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                if data.single_refs.contains(&key) && args.get(j+1).is_some_and(|&v|sentinel(v,1)) {
                                    if let Home::Buffer(slot,8,0)=value {
                                        let tag=records.compact_tag(value).ok_or("missing singleton tag")?;
                                        a.plocal(r,slot);
                                        a.movi(12,tag);
                                        a.padd(r,r,12);
                                        if at>=8 {packet_store(&mut a,packet,at,8,true)?;}
                                        continue;
                                    }
                                }
                                if let Home::Cell(_,bits)=value {
                                    if data.format_cells.get(&key)==Some(&(bits/8)) {
                                        ref_address(&mut a,value,r,bits,false)?;
                                        if at>=8 {packet_store(&mut a,packet,at,8,true)?;}
                                        continue;
                                    }
                                }
                                if data.nullable_args.contains(&key)
                                    && matches!(value,Home::Scalar(id) if sentinel(args[j],0)||records.null_constants.contains(&id))
                                {
                                    a.movi(r, 0);
                                    a.movi(r + 1, 0);
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                // Precise capture can borrow the first scalar of a larger
                                // local. Keep the logical extent check and exclude sidecars.
                                let capture_size = match (data.capture_args.get(&key), value) {
                                    (
                                        Some(Scalar::Ref { bits, mutable: false }),
                                        Home::Buffer(_, _, 0),
                                    ) => Some(bits / 8),
                                    (Some(Scalar::Aggregate(size)), Home::Input(_, n, 0))
                                        if n == *size => Some(n),
                                    _ => None,
                                };
                                if let Some(size) = capture_size.filter(|_| !records.contains(value)) {
                                    field_address(&mut a, value, size, false, r)?;
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                if data.format_captures.contains(&key)
                                    && matches!(value, Home::FormatRef(..))
                                {
                                    format_address(&mut a, value, r)?;
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                let exclusive_cell = data.mutable_cells.get(&key).is_some_and(|&expected| {
                                    let Home::Mutable(root, _, at) = provenance.resolve(value) else {
                                        return false;
                                    };
                                    records.descriptor(root).is_some_and(|id| {
                                        let node = &data.descriptors[id];
                                        node.direct_mut.contains(&at)
                                            && node.refs.get(&at).is_some_and(|&(_, child)| child == expected)
                                    })
                                });
                                if data.compact_args.contains(&key) {
                                    if let Home::ObjectCell(slot)=value {
                                        a.plocal(r,slot);
                                        if at>=8 {packet_store(&mut a,packet,at,8,true)?;}
                                        continue;
                                    }
                                }
                                if data.compact_args.contains(&key)
                                    || exclusive_cell
                                    || (j == 0
                                        && data.thin_next.contains(&symbol.index)
                                        && matches!(value, Home::Buffer(_, 8, 0)))
                                {
                                    // A reference to a pointer cell addresses its physical tag.
                                    let base = match value {
                                        Home::Opaque(id, false) | Home::Thin(id, 0, false) => {
                                            provenance.view(id).unwrap_or(value)
                                        }
                                        _ => value,
                                    };
                                    if let Some(off) = records.compact_tag(base) {
                                        result_address(&mut a, base, r)?;
                                        a.movi(12, off);
                                        a.padd(r, r, 12);
                                        if at >= 8 {
                                            packet_store(&mut a, packet, at, 8, true)?;
                                        }
                                        continue;
                                    }
                                }
                                if let Some(&(layout, write)) = data.record_args.get(&key) {
                                    let value = provenance.resolve(value);
                                    if (!write
                                        || matches!(value, Home::Mutable(..) | Home::Buffer(..)))
                                        && (records.shared_base(value, layout, data)
                                            // Do not copy a subarray into a temporary:
                                            // the resulting slice must alias the parent.
                                            || (j == 0 && write && data.array_reborrows.contains(&symbol.index)
                                                && record::Layout::argument(layout, data).is_some_and(|child|
                                                    extent(value).is_ok_and(|n| n >= child.size)
                                                    && records.shared_child(value, &child))))
                                    {
                                        result_address(&mut a, value, r)?;
                                        if j == 0 {
                                            if let Some(&(count, kind)) = data.record_arrays.get(&symbol.index) {
                                                let delta = records.record_table(value, count, kind, data)
                                                    .ok_or("incompatible projected array")?;
                                                table_projection(&mut a, r, count, delta, kind)?;
                                            }
                                        }
                                        if at >= 8 {
                                            packet_store(&mut a, packet, at, 8, true)?;
                                        }
                                        continue;
                                    }
                                }
                                if j == 0 && data.record_arrays.contains_key(&symbol.index) {
                                    return Err("missing mutable projected array".into());
                                }
                                if j == 0 {
                                    let h = get(args[j])?;
                                    if let Some(&expected) =
                                        data.shared_arguments.get(&symbol.index)
                                    {
                                        let temp = nested.get(&j).map(|child| child.temp);
                                        let h = provenance.resolve(h);
                                        if temp.is_some() || records.shared_base(h, expected, data)
                                        {
                                            result_address(&mut a, temp.unwrap_or(h), r)?;
                                            if at >= 8 {
                                                packet_store(&mut a, packet, at, 8, true)?;
                                            }
                                            continue;
                                        }
                                    }
                                }
                                if let Home::Zst(slot, align, writable) = value {
                                    if data.empty_pointees.get(&key).is_some_and(|&n| align >= n)
                                        && (writable || data.pointer_args.get(&key) == Some(&false))
                                    {
                                        a.plocal(10, slot);
                                        a.pload(r, 10, 0);
                                        if at >= 8 {
                                            packet_store(&mut a, packet, at, 8, true)?;
                                        }
                                        continue;
                                    }
                                }
                                // NonNull::new_unchecked only carries the tag. Do not
                                // infer write permission from its *mut argument.
                                if control_scan.is_some_and(|c| c[2] == i) && j == 0 && r == 0 {
                                    thin_address(&mut a, get(args[j])?, r, 1)?;
                                    continue;
                                }
                                if (data.pointer_args.contains_key(&key)
                                    || data.tagged_values.contains(&key))
                                    && matches!(
                                        get(args[j])?,
                                        Home::Thin(..) | Home::Slice(_) | Home::Raw(_)
                                    )
                                {
                                    let h = get(args[j])?;
                                    if data.pointer_args.get(&key) == Some(&true)
                                        && !(j==0 && matches!(h,Home::Thin(slot,0,false) if cell_origins.get(&slot).is_some_and(|&g|data.cell_writes.contains(&(g,symbol.index)))))
                                        && !matches!(
                                            h,
                                            Home::Thin(_, _, true)
                                                | Home::Raw(View { mutable: true, .. })
                                                | Home::Slice(View { mutable: true, .. })
                                        )
                                    {
                                        return Err(
                                            "mutable raw argument requires writable storage".into(),
                                        );
                                    }
                                    thin_address(&mut a, h, r, 0)?;
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                if let Some(off) = records.opaque_offset(get(args[j])?) {
                                    result_address(&mut a, get(args[j])?, 8)?;
                                    a.movi(12, off);
                                    a.padd(8, 8, 12);
                                    a.pload(r, 8, 0);
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                if data.panic_handlers.contains(&symbol.index)
                                    && records.panic_info(get(args[j])?)
                                {
                                    // The constructor uses ordinary tagged record storage.
                                    // The panic handler borrows a compact, immutable view.
                                    result_address(&mut a, get(args[j])?, 8)?;
                                    a.plocal(r, panic_slot.ok_or("missing panic descriptor")?);
                                    for (src, dst) in [(32, 0), (48, 16)] {
                                        a.pload(2, 8, src);
                                        a.pstore(2, r, dst);
                                    }
                                    a.movi(12, 16);
                                    a.padd(10, 8, 12);
                                    a.pread(2, 10, 2);
                                    a.movi(12, 32);
                                    a.padd(10, r, 12);
                                    a.pwrite(2, 10, 2);
                                    continue;
                                }
                                if let (Some(contract), Home::ObjectCell(slot)) =
                                    (origin(args[j]).and_then(|ss| compact_cells.get(&ss)), value)
                                {
                                    if data.shared_cells.get(&key) != Some(contract) {
                                        return Err("incompatible compact borrow".into());
                                    }
                                    a.plocal(r, slot);
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                if concrete_receivers.contains(&(i, j))
                                    || data.borrowed_objects.contains_key(&symbol.index)
                                {
                                    if let Home::ObjectCell(slot) = get(args[j])? {
                                        a.plocal(r, slot);
                                        if at >= 8 {
                                            packet_store(&mut a, packet, at, 8, true)?;
                                        }
                                        continue;
                                    }
                                }
                                if let Some(h @ Home::Input(root, _, 0)) = nn_source {
                                    if records.typed_roots.contains(&root) {
                                        result_address(&mut a, h, r)?;
                                        if at >= 8 {
                                            packet_store(&mut a, packet, at, 8, true)?;
                                        }
                                        continue;
                                    }
                                }
                                if let Home::Optional {
                                    slot,
                                    bytes: 0,
                                    present,
                                    ..
                                } = get(args[j])?
                                {
                                    load(&mut a, Home::Scalar(present), 12)?;
                                    a.cmpi(12, 1);
                                    guard_view(&mut a, Cond::Eq);
                                    a.plocal(10, slot);
                                    a.pload(8, 10, 0);
                                    a.pload(r, 8, 0);
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                if let Some(
                                    source @ (Home::PtrCursor(_)
                                    | Home::PartCursor(_)
                                    | Home::Cursor(_)),
                                ) = nn_source
                                {
                                    if matches!(
                                        output,
                                        Returns::Opaque {
                                            borrow: Some(false),
                                            ..
                                        }
                                    ) {
                                        optional_at(&mut a, source, 0, false, r, 8)?;
                                        continue;
                                    }
                                }
                                if let Some(&layout)=data.shared_arguments.get(&symbol.index) {
                                    if let Home::Thin(slot,0,false)=value {
                                        if j==0 && at==0 && provenance.guarded_records.get(&slot).is_some_and(|&h|
                                            matches!(h,Home::Input(..)) && records.shared_base(h,layout,data)) {
                                            pointer_truth(&mut a,slot);
                                            a.cmpi(0,0);guard_view(&mut a,Cond::Ne);
                                            a.plocal(10,slot);
                                            a.pload(r,10,0);
                                            continue;
                                        }
                                    }
                                    if j==0 && matches!(params.as_slice(),[Some(Scalar::Opaque),Some(Scalar::Formatter)])
                                        && records.shared_variant(&mut a,value,layout,data)? {
                                        result_address(&mut a,value,r)?;
                                        continue;
                                    }
                                }
                                let slot = match nn_source.unwrap_or(value) {
                                    Home::Thin(slot,0,false) if plain_blocks.contains_key(&slot)||box_destination.is_some_and(|(id,_)|id==slot)=>slot,
                                    Home::Buffer(slot,_,off) if data.pointer_cells_mut.contains(&key) && records.layouts.get(&slot).is_some_and(|l|matches!(l.shared_projection(off as i32,64),Some((_,Scalar::Opaque))))=>{
                                        a.plocal(10,slot);a.movi(12,records.layouts[&slot].tagged(off) as i32);a.padd(r,10,12);
                                        if at>=8{packet_store(&mut a,packet,at,8,true)?;}
                                        continue;
                                    }
                                    Home::Nested(_,width,true) if data.record_captures.contains(&(symbol.index,j))=>{
                                        nested_address(&mut a,value,r,width)?;
                                        if at>=8{packet_store(&mut a,packet,at,8,true)?;}
                                        continue;
                                    }
                                    Home::Mutable(..)|Home::Input(..)|Home::Buffer(..) if data.record_captures.contains(&(symbol.index,j))=>{
                                        result_address(&mut a,value,r)?;
                                        if at>=8{packet_store(&mut a,packet,at,8,true)?;}
                                        continue;
                                    }
                                    Home::ObjectCell(slot) if data.in_place_collect=>{a.plocal(r,slot);continue;}
                                    Home::Thin(slot,0,false) if data.in_place_collect=>{
                                        if let Some((off,Scalar::Opaque))=records.layouts.get(&slot).and_then(|l|l.shared_projection(0,64)){
                                            a.plocal(10,slot);a.pload(r,10,0);a.movi(12,off);a.padd(r,r,12);continue;
                                        }
                                        slot
                                    }
                                    Home::Opaque(slot, false) => slot,
                                    Home::OptionalLocation(slot, present) => {
                                        load(&mut a, Home::Scalar(present), 12)?;
                                        a.cmpi(12, 1);
                                        guard_view(&mut a, Cond::Eq);
                                        slot
                                    }
                                    _ => return Err("missing opaque NonNull authority".into()),
                                };
                                a.plocal(10, slot);
                                a.pload(r, 10, 0);
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                continue;
                            }
                            if matches!(lane, Scalar::NonNull) {
                                if let (Some(n),Home::Opaque(slot,false))=(data.nn_load,get(args[j])?) {
                                    if pair_snapshots.contains(&slot){
                                        a.plocal(10,slot);a.pload(r,10,0);
                                        a.movi(r+2,0);a.movi(r+3,n as i32);a.movi(r+4,0);continue;
                                    }
                                }
                                if matches!(output, Returns::DescriptorStep)
                                    && !matches!(get(args[j])?, Home::Cursor(_))
                                {
                                    return Err("expected descriptor cursor".into());
                                }
                                if data.in_place_collect && matches!(output,Returns::NonNullStep(IterKind::Plain(_))) {
                                    if let Home::Opaque(slot,false)=get(args[j])?{
                                        a.plocal(10,slot);a.pload(r,10,0);a.movi(r+2,0);
                                        alu::constant(&mut a,r+3,i64::MAX);a.movi(r+4,0);continue;
                                    }
                                }
                                if data.format_write
                                    && matches!(output, Returns::NonNullStep(IterKind::Plain(32)))
                                    && j == 0
                                    && r == 0
                                {
                                    let Home::Tail(vector, tag) = get(args[j])? else {
                                        return Err("missing format arguments".into());
                                    };
                                    load(&mut a, Home::Scalar(tag), 4)?;
                                    a.cmpi(4, 0);
                                    guard_view(&mut a, Cond::Eq);
                                    a.plocal(10, vector);
                                    a.pload(0, 10, 0);
                                    a.movi(2, 0);
                                    alu::constant(&mut a, 3, i64::MAX);
                                    continue;
                                }
                                if let (Some(&width), Home::Opaque(slot, false)) =
                                    (data.owned_parts.get(&symbol.index), get(args[j])?)
                                {
                                    load(&mut a, get(args[2])?, r + 3)?;
                                    load(&mut a, get(args[1])?, 8)?;
                                    a.cmp(8, r + 3);
                                    guard_view(&mut a, Cond::Ule);
                                    alu::constant(&mut a, 12, i64::MAX / i64::from(width));
                                    a.cmp(r + 3, 12);
                                    guard_view(&mut a, Cond::Ule);
                                    a.movi(12, width as i32);
                                    a.mul(r + 3, r + 3, 12);
                                    a.plocal(10, slot);
                                    a.pload(r, 10, 0);
                                    a.padd(8, r, r + 3);
                                    a.movi(r + 2, 0);
                                    a.movi(r + 4, 1);
                                    continue;
                                }
                                let v = if let Returns::NonNullStep(kind) = output {
                                    step_view(get(args[j])?, *kind)?
                                } else if let Home::Raw(v) | Home::Slice(v) | Home::Cursor(v) =
                                    get(args[j])?
                                {
                                    v
                                } else {
                                    return Err("missing NonNull descriptor".into());
                                };
                                a.plocal(10, v.root);
                                a.pload(r, 10, 0);
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                // R8 is scratch for each spilled word. Never
                                // stage a descriptor over the packet pair R10:R11.
                                for delta in 2..=4 {
                                    let lane = at + delta;
                                    let dst = lane.min(8);
                                    match delta {
                                        2 => v.position(&mut a, dst)?,
                                        3 => load(&mut a, Home::Scalar(v.length), dst)?,
                                        _ => {
                                            if let Some(&permission) =
                                                nonnull_permissions.get(&v.root)
                                            {
                                                load(&mut a, permission, dst)?;
                                            } else {
                                                a.movi(dst, i32::from(v.mutable));
                                            }
                                        }
                                    }
                                    if lane >= 8 {
                                        packet_store(&mut a, packet, lane, 8, false)?;
                                    }
                                }
                                continue;
                            }
                            if let Scalar::Thin(n, write) = *lane {
                                if j == 0 && n == 2 && write && data.node_writes.get(&symbol.index) == Some(&1) {
                                    let Home::Opaque(slot, false) = get(args[j])? else {
                                        return Err("invalid length address".into());
                                    };
                                    a.plocal(10, slot);
                                    a.pload(8, 10, 0);
                                    a.pload(r, 8, 16);
                                    continue;
                                }
                                if let (0, 0, true, Home::Opaque(slot, false)) = (
                                    j,
                                    n,
                                    data.slice_checks.contains(&symbol.index),
                                    get(args[j])?,
                                ) {
                                    a.plocal(10, slot);
                                    a.pload(r, 10, 0);
                                    continue;
                                }
                                let h = get(args[j])?;
                                if raw_carriers(output) {
                                    if records.contains(h) {
                                        return Err("raw cast of protected record".into());
                                    }
                                    let h = match nn_source.unwrap_or(h) {
                                        Home::Cursor(v) | Home::Slice(v) if nn_source.is_some() => {
                                            Home::Raw(v)
                                        }
                                        other => other,
                                    };
                                    if let Returns::NonNull {
                                        from: Some(_),
                                        bytes,
                                        align,
                                        ..
                                    } = output
                                    {
                                        match h {
                                            Home::Scalar(_)
                                                if *bytes == 0 && sentinel(args[j], *align) =>
                                            {
                                                anchor(&mut a, &mut sites)?
                                            }
                                            Home::Data(id) | Home::Fields(id)
                                                if !write
                                                    && data.local[&id].1.is_none()
                                                    && data.local[&id].0.len()
                                                        == *bytes as usize =>
                                            {
                                                if *bytes == 0 {
                                                    anchor(&mut a, &mut sites)?;
                                                } else {
                                                    literal(data, &mut a, &mut sites, id, r);
                                                }
                                            }
                                            Home::Zst(slot, actual, w)
                                                if *bytes == 0
                                                    && actual >= *align
                                                    && (!write || w) =>
                                            {
                                                a.plocal(10, slot);
                                                a.pload(r, 10, 0);
                                            }
                                            Home::Input(..)
                                            | Home::Mutable(..)
                                            | Home::Buffer(..)
                                            | Home::Indexed { .. } => {
                                                field_address(&mut a, h, *bytes, write, r)?
                                            }
                                            Home::Raw(v) | Home::Slice(v)
                                                if !write || v.mutable =>
                                            {
                                                thin_address(&mut a, h, r, *bytes)?
                                            }
                                            _ => ref_address(&mut a, h, r, *bytes * 8, write)?,
                                        }
                                        a.movi(r + 2, 0);
                                        a.movi(r + 3, *bytes as i32);
                                    } else {
                                        let h = if matches!(
                                            output,
                                            Returns::NonNull {
                                                borrow: Some(true),
                                                ..
                                            }
                                        ) {
                                            let Home::Raw(mut v) = h else {
                                                return Err(
                                                    "missing writable NonNull descriptor".into()
                                                );
                                            };
                                            if let Some(&permission) =
                                                nonnull_permissions.get(&v.root)
                                            {
                                                load(&mut a, permission, 12)?;
                                                a.cmpi(12, 1);
                                                guard_view(&mut a, Cond::Eq);
                                                v.mutable = true;
                                            }
                                            Home::Raw(v)
                                        } else {
                                            h
                                        };
                                        // An opaque NonNull can cross an identity transform
                                        // without exposing its bytes. Pass an empty window and
                                        // recover the original tagged home on return.
                                        if let (
                                            Home::Opaque(id, false),
                                            Returns::NonNull {
                                                from: None,
                                                borrow: None,
                                                ..
                                            },
                                        ) = (h, output)
                                        {
                                            a.plocal(10, id);
                                            a.pload(r, 10, 0);
                                            a.movi(r + 2, 0);
                                            a.movi(r + 3, 0);
                                            continue;
                                        }
                                        if nn_source.is_some()
                                            && !matches!(h, Home::Raw(_) | Home::Thin(..))
                                        {
                                            return Err("missing protected NonNull value".into());
                                        }
                                        // Iter::ptr is NonNull<T>. Its as_ptr() spells *mut T
                                        // even for a shared iterator. A raw step only moves the
                                        // cursor. Keep the original permission and live end.
                                        let mut writable = write;
                                        if let (Home::Slice(v), Returns::RawStep(n, _)) =
                                            (h, output)
                                        {
                                            if let Some((end, width)) =
                                                records.front_limit(v).filter(|&(_, width)| {
                                                    width == *n
                                                        && v.root > iterator_base
                                                        && v.root <= iterator_root
                                                })
                                            {
                                                writable &= v.mutable;
                                                indexed_returns.insert(
                                                    returned[&i],
                                                    (v, end, width, get(args[1])?),
                                                );
                                            }
                                        }
                                        if data.pointer_steps.contains(&symbol.index)
                                            && matches!(
                                                h,
                                                Home::Thin(..) | Home::Slice(..) | Home::Raw(..)
                                            )
                                        {
                                            // The step needs no write permission. The
                                            // result retains the original restriction.
                                            writable = false;
                                        }
                                        if let (Some((step, _, mask)), Home::Opaque(slot, false)) =
                                            (control_cursor, h)
                                        {
                                            if i == step && j == 0 && r == 0 {
                                                let Home::Opaque(root, false) = get(inputs[0])?
                                                else {
                                                    return Err("invalid control receiver".into());
                                                };
                                                let record = provenance
                                                    .view(root)
                                                    .ok_or("missing control record")?;
                                                result_field(&mut a, record, mask, 64, false)?;
                                                alu::constant(&mut a, 12, i64::MAX - 9);
                                                a.cmp(0, 12);
                                                guard_view(&mut a, Cond::Ule);
                                                a.addi(3, 0, 9);
                                                // The empty singleton holds just the static group.
                                                a.cmpi(0, 0);
                                                a.bcc(Cond::Ne, 2);
                                                a.movi(3, 8);
                                                load(&mut a, get(args[1])?, 12)?;
                                                a.cmp(12, 3);
                                                guard_view(&mut a, Cond::Ult);
                                                a.plocal(10, slot);
                                                a.pload(0, 10, 0);
                                                a.padd(8, 0, 3);
                                                // Keep the logical end on the returned thin pair.
                                                // TC135 authenticates the original allocation and
                                                // narrows it without changing the cursor identity.
                                                // Preserve the hidden caller location across SYS_AGGREGATE.
                                                a.pmov(8, 6);
                                                a.mov(6, 3);
                                                a.pmov(2, 0);
                                                a.movi(4, 0);
                                                a.movi(5, 0);
                                                a.movi(7, 0);
                                                a.movi(1, 1);
                                                a.movi(0, 33);
                                                a.trap(0);
                                                a.mov(3, 6);
                                                a.pmov(6, 8);
                                                a.movi(2, 0);
                                                continue;
                                            }
                                        }
                                        if control_scan.is_some_and(|c| c[4] == i)
                                            && j == 0
                                            && r == 0
                                        {
                                            if let Home::Opaque(slot, false) = h {
                                                a.plocal(10, slot);
                                                a.pload(0, 10, 0);
                                                a.movi(2, 0);
                                                a.movi(3, 8);
                                                a.padd(8, 0, 3);
                                                continue;
                                            }
                                        }
                                        if control_cursor.is_some_and(|(_, cast, _)| cast == i)
                                            || control_scan.is_some_and(|c| c[1..5].contains(&i))
                                        {
                                            writable = false;
                                        }
                                        if let (
                                            Some((step, _, _, mask)),
                                            Home::Opaque(slot, false),
                                        ) = (group_probe, h)
                                        {
                                            if i == step && j == 0 && r == 0 {
                                                // ProbeSeq masks the index. Check before forming
                                                // buckets + one trailing group or stepping the tag.
                                                result_field(
                                                    &mut a,
                                                    get(inputs[0])?,
                                                    mask,
                                                    64,
                                                    false,
                                                )?;
                                                alu::constant(&mut a, 12, i64::MAX - 9);
                                                a.cmp(0, 12);
                                                guard_view(&mut a, Cond::Ule);
                                                load(&mut a, get(args[1])?, 12)?;
                                                a.cmp(12, 0);
                                                guard_view(&mut a, Cond::Ule);
                                                a.addi(3, 0, 9);
                                                a.plocal(10, slot);
                                                a.pload(0, 10, 0);
                                                a.padd(8, 0, 3);
                                                a.movi(2, 0);
                                                continue;
                                            }
                                        }
                                        if group_probe.is_some_and(|(_, cast, _, _)| i == cast) {
                                            writable = false;
                                        }
                                        // Preserve the protected pair with an empty byte window.
                                        if let (true, Home::Opaque(slot, false)) =
                                            (window.is_some_and(|(cast, _)| cast == i), h)
                                        {
                                            a.plocal(10, slot);
                                            a.pload(r, 10, 0);
                                            a.movi(r + 2, 0);
                                            a.movi(r + 3, 0);
                                            continue;
                                        }
                                        if data.thin_step.contains(&symbol.index)
                                            && !writable
                                            && matches!(h, Home::Opaque(_, false))
                                        {
                                            let Home::Opaque(slot, _) = h else { unreachable!() };
                                            send_raw(&mut a, Home::Thin(slot, 1, false), false, r)?;
                                        } else {
                                            let h=match h {
                                                Home::Opaque(slot,false) if data.pair_writers.iter().any(|&k|inputs.get(k).is_some_and(|&v|get(v)==Ok(h))) && data.pointer_steps.contains(&symbol.index)=>Home::Thin(slot,8,true),
                                                _=>h,
                                            };
                                            send_raw(&mut a, h, writable, r)?;
                                        }
                                    }
                                    continue;
                                }
                                // Both bucket calls and the copy must use the same layout size.
                                // Follow aliases and single-definition spills, never equal values.
                                if write
                                    && j == 1
                                    && data.byte_copies.contains(&symbol.index)
                                    && !data.resize_buckets.is_empty()
                                {
                                    let called = |v| {
                                        let call = source(v)?;
                                        let D::Call { func_ref, .. } = d.insts[call] else {
                                            return None;
                                        };
                                        let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
                                            return None;
                                        };
                                        Some((f.params.user_named_funcs()[k].index, d.inst_args(call)))
                                    };
                                    let resize = || -> Option<()> {
                                        let [src, dst, count] = args else { return None };
                                        let (key, [owner, _, width]) = called(*dst)? else {
                                            return None;
                                        };
                                        let (guard, [_]) = called(*owner)? else {
                                            return None;
                                        };
                                        let (other, [_, _, size]) = called(*src)? else {
                                            return None;
                                        };
                                        (data.resize_buckets.contains(&key)
                                            && data.resize_guard.contains(&guard)
                                            && other == key
                                            && source_value(*size)? == source_value(*count)?
                                            && source_value(*width)? == source_value(*count)?
                                            && matches!(h, Home::Thin(_, 1, false)))
                                        .then_some(())
                                    };
                                    if resize().is_some() {
                                        thin_address(&mut a, h, r, 1)?;
                                        continue;
                                    }
                                }
                                if write && j == 1 && data.thin_copies.contains(&symbol.index) {
                                    let fields=data.copy_fields.get(&symbol.index).is_some_and(|fields| {
                                        fields.iter().zip(args).all(|(&off,&v)|{
                                            matches!(source_value(v).and_then(source).map(|i|d.insts[i]),
                                                Some(D::Load{opcode:O::Load,arg,offset,flags}) if flags.notrap() && i32::from(offset)==off && source_value(arg)==Some(direct[0]))
                                        })
                                    });
                                    if let Home::Opaque(slot, false) = h {
                                        if fields || data.owned_copy.contains(&symbol.index) {
                                            a.plocal(10, slot);
                                            a.pload(r, 10, 0);
                                            continue;
                                        }
                                    }
                                }
                                if write
                                    && n != 0
                                    && matches!(
                                        h,
                                        Home::Mutable(..)
                                            | Home::Buffer(..)
                                            | Home::Indexed { writable: true, .. }
                                    )
                                {
                                    if records.contains(h) {
                                        return Err("raw reborrow of protected record".into());
                                    }
                                    field_address(&mut a, h, n, true, r)?;
                                    if at >= 8 {
                                        packet_store(&mut a, packet, at, 8, true)?;
                                    }
                                    continue;
                                }
                                if matches!(h,Home::Opaque(_,false)) && ((n==8 && data.insertion && data.thin_copies.contains(&symbol.index)) || (data.in_place_collect && matches!(n,4|8))){
                                    let Home::Opaque(slot,_)=h else{unreachable!()};
                                    a.plocal(10,slot);a.pload(r,10,0);continue;
                                }
                                if control_scan.is_some_and(|c| c[5] == i) && j == 0 && !write {
                                    alignment(&mut a, h, 7)?;
                                    a.cmpi(0, 0);
                                    guard_view(&mut a, Cond::Eq);
                                    thin_address(&mut a, h, r, 8)?;
                                    continue;
                                }
                                if group_probe.is_some_and(|(_, _, load, _)| load == i)
                                    && j == 0
                                    && !write
                                {
                                    thin_address(&mut a, h, r, 8)?;
                                    continue;
                                }
                                // The unsafe constructor supplies the logical length.
                                // Check its complete span against the original tag.
                                if let (0, 0, true, 1, true, Home::Opaque(slot, false)) =
                                    (j, r, write, n, window.is_some_and(|(_, make)| make == i), h)
                                {
                                    a.plocal(10, slot);
                                    a.pload(0, 10, 0);
                                    load(&mut a, get(args[1])?, 2)?;
                                    check_span(&mut a, 0, 1);
                                    continue;
                                }
                                if write && n==8 && matches!(h,Home::Opaque(_,false))
                                    && data.pair_writers.iter().any(|&k|inputs.get(k).is_some_and(|&v|get(v)==Ok(h))) {
                                    let Home::Opaque(slot,_)=h else{unreachable!()};
                                    a.plocal(10,slot);
                                    a.pload(r,10,0);
                                    if at>=8 {packet_store(&mut a,packet,at,8,true)?;}
                                    continue;
                                }
                                if write
                                    && !matches!(
                                        get(args[j])?,
                                        Home::Thin(_, _, true)
                                            | Home::Raw(View { mutable: true, .. })
                                            | Home::Ref(_, _, true)
                                            | Home::Cell(..)
                                            | Home::Slice(View { mutable: true, .. })
                                    )
                                {
                                    return Err(
                                        "mutable raw argument requires writable storage".into()
                                    );
                                }
                                // Slice construction can begin one past the end.
                                // Check the entire requested span, including zero.
                                match (h, params.as_slice(), output) {
                                    (
                                        Home::Raw(view) | Home::Slice(view),
                                        [Some(Scalar::Thin(1, true)), Some(Scalar::Int(64, false))],
                                        Returns::Slice(1, true, _),
                                    ) => view.address(&mut a, r, get(args[1])?, 1)?,
                                    (
                                        Home::Raw(view) | Home::Slice(view),
                                        [
                                            Some(Scalar::Thin(width, false)),
                                            Some(Scalar::Int(64, false)),
                                        ],
                                        Returns::Slice(stride, false, _),
                                    ) if width == stride
                                        && data.slice_constructors.contains(&symbol.index) =>
                                    {
                                        let len=records.integer_word(&mut a,get(args[1])?,64)?;
                                        view.address(&mut a, r, len, *stride)?
                                    }
                                    // A zero-byte copy may start at the end of either view.
                                    (Home::Raw(view) | Home::Slice(view), _, _)
                                        if data.byte_copies.contains(&symbol.index) =>
                                    {
                                        view.address(&mut a, r, get(args[2])?, 1)?
                                    }
                                    (
                                        Home::Mutable(..) | Home::Buffer(..) | Home::Input(..),
                                        _,
                                        _,
                                    ) if n == 0
                                        && !write
                                        && data
                                            .record_args
                                            .get(&(symbol.index, j))
                                            .is_some_and(|&(layout, exclusive)| {
                                                (!exclusive || !matches!(h, Home::Input(..)))
                                                    && records.shared_base(h, layout, data)
                                            }) =>
                                    {
                                        thin_record = Some(data.record_args[&(symbol.index, j)].0);
                                        result_address(&mut a, h, r)?;
                                    }
                                    // A zero-width transport moves the protected pair only.
                                    (Home::Opaque(slot, false), _, _) if n == 0 && !write => {
                                        a.plocal(10, slot);
                                        a.pload(r, 10, 0);
                                    }
                                    (Home::Input(..) | Home::Buffer(..) | Home::Mutable(..), _, _)
                                        if !write
                                            && data.thin_address.contains(&symbol.index)
                                            && extent(h)? >= n
                                            && (n == 0 || !records.contains(h)) =>
                                    {
                                        result_address(&mut a, h, r)?;
                                    }
                                    (Home::Input(..) | Home::Buffer(..) | Home::Mutable(..), _, _)
                                        if n == 0
                                            && !write
                                            && data.thin_identity.contains(&symbol.index)
                                            && data.record_args.get(&(symbol.index, j)).is_some_and(
                                                |&(k, m)| {
                                                    (!m || !matches!(h, Home::Input(..)))
                                                        && record::Layout::argument(k, data).is_some_and(
                                                            |l| {
                                                                l.size <= extent(h).unwrap_or(0)
                                                                    && (l.size == extent(h).unwrap_or(0)
                                                                        || records.shared_child(h, &l)
                                                                        || records.shared_base(h, k, data))
                                                            },
                                                        )
                                                },
                                            ) =>
                                    {
                                        result_address(&mut a, h, r)?;
                                    }
                                    (Home::Zst(id, align, w), _, _)
                                        if n == 0
                                            && data
                                                .empty_pointees
                                                .get(&(symbol.index, j))
                                                .is_some_and(|&a| align >= a)
                                            && (w || data.thin_raw.contains(&(symbol.index, j))) =>
                                    {
                                        a.plocal(10, id);
                                        a.pload(r, 10, 0);
                                    }
                                    (Home::StrSlot(id), _, _)
                                        if n == 0 && data.thin_address.contains(&symbol.index) =>
                                    {
                                        a.plocal(10, id);
                                        a.pload(r, 10, 0);
                                    }
                                    (Home::Opaque(id, false), _, _)
                                        if !write && data.thin_raw.contains(&(symbol.index, j)) =>
                                    {
                                        a.plocal(10, id);
                                        a.pload(r, 10, 0);
                                    }
                                    (Home::Thin(id, size, _), _, _)
                                        if n > 0
                                            && size > 0
                                            && ((data.thin_copies.contains(&symbol.index)
                                                && size % n == 0)
                                                || (!write && data.thin_address.contains(&symbol.index))) =>
                                    {
                                        a.plocal(10, id);
                                        a.pload(r, 10, 0);
                                    }
                                    (Home::Cursor(v), _, _)
                                        if !write && data.thin_address.contains(&symbol.index) =>
                                    {
                                        thin_address(&mut a, Home::Slice(v), r, 0)?
                                    }
                                    (Home::Cell(slot,bits),_,_) if n==1 && data.thin_copies.contains(&symbol.index) && args.len()==3 => {
                                        load(&mut a,get(args[2])?,12)?;
                                        compare_limit(&mut a,bits/8);guard_view(&mut a,Cond::Ule);
                                        a.plocal(r,slot);
                                    }
                                    (Home::Raw(v),_,_) if bare_roots.contains(&v.root) && data.thin_copies.contains(&symbol.index) && (!write||v.mutable)=>{
                                        v.position(&mut a,12)?;
                                        a.plocal(10,v.root);
                                        a.pload(r,10,0);
                                        a.padd(r,r,12);
                                    }
                                    _ => raw_address(&mut a, h, r, n)?,
                                }
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, true)?;
                                }
                                continue;
                            }
                            if *lane == Scalar::BytePointer {
                                let Home::BytePointer(slot) = get(args[j])? else {
                                    return Err("missing C pointer authority".into());
                                };
                                a.plocal(10, slot);
                                a.pload(r, 10, 0);
                                continue;
                            }
                            let (width, signed) = lane.word();
                            if !lane.matches(d.value_type(args[j])) {
                                return Err("call width mismatch".into());
                            }
                            if width == 128 {
                                load_wide(&mut a, get(args[j])?, r)?;
                                for half in 0..2 {
                                    if at + half >= 8 {
                                        packet_store(&mut a, packet, at + half, r + half, false)?;
                                    }
                                }
                            } else {
                                let value = if j == 0 {
                                    address_keys[0].unwrap_or(get(args[j])?)
                                } else if j == 1 {
                                    address_keys[1].or(diagnostic).unwrap_or(get(args[j])?)
                                } else {
                                    get(args[j])?
                                };
                                let value = if matches!(lane, Scalar::Int(64, _) | Scalar::Packed(64)) {
                                    records.integer_word(&mut a, value, width)?
                                } else {
                                    value
                                };
                                load(&mut a, value, r)?;
                                extend(&mut a, r, width, signed);
                                if at >= 8 {
                                    packet_store(&mut a, packet, at, 8, false)?;
                                }
                            }
                        } else {
                            if let Some(Scalar::MaybeIter(kind, None)) = param {
                                let raw = |v| {
                                    homes
                                        .get(&d.resolve_aliases(v))
                                        .copied()
                                        .ok_or("missing optional iterator")
                                };
                                send_maybe_iter(
                                    &mut a,
                                    raw(args[j])?,
                                    raw(args[j + 1])?,
                                    at,
                                    packet,
                                    *kind,
                                )?;
                                continue;
                            }
                            if matches!(
                                param,
                                Some(Scalar::NullableMutView | Scalar::NullableSharedView)
                            ) {
                                send_nullable_view(
                                    &mut a,
                                    1,
                                    get(args[j])?,
                                    Some(get(args[j + 1])?),
                                    matches!(param, Some(Scalar::NullableMutView)),
                                    r,
                                )?;
                                continue;
                            }
                            if let Some(Scalar::Iter(kind)) = param {
                                send_iter(
                                    &mut a,
                                    get(args[j])?,
                                    get(args[j + 1])?,
                                    at,
                                    packet,
                                    *kind,
                                )?;
                                continue;
                            }
                            let len = get(args[j + 1])?;
                            let source = if param.is_none()
                                || matches!(param, Some(Scalar::MutSlice(1) | Scalar::SliceArg(1, _, true)))
                            {
                                records.byte_view(&mut a, get(args[j])?)?
                            } else {
                                get(args[j])?
                            };
                            if matches!(param, Some(Scalar::PtrSlots))
                                != matches!(source, Home::PtrCursor(_))
                            {
                                return Err("pointer slice requires a tagged table".into());
                            }
                            let slots = matches!(param, Some(Scalar::StrSlots));
                            if slots && data.direct_records.contains(&(symbol.index,j)) {
                                if let Home::Opaque(slot,false)=source {
                                    a.plocal(10,slot);a.pload(r,10,0);load(&mut a,len,r+2)?;
                                    check_span(&mut a,r,16);continue;
                                }
                            }
                            let singleton = slots
                                && matches!(source, Home::Buffer(_, 16, 0))
                                && sentinel(args[j + 1], 1)
                                && origin(args[j]).is_some_and(|ss| singleton_tables.contains(&ss));
                            if !singleton
                                && (slots != matches!(source, Home::Cursor(_))
                                    || (slots && cursor_width.is_some()))
                            {
                                return Err("incompatible string table argument".into());
                            }
                            let write = matches!(
                                param,
                                Some(Scalar::MutSlice(_) | Scalar::SliceArg(_, _, true))
                            );
                            let width = stride(param).unwrap();
                            if let Some(
                                Scalar::MutTail(header, width) | Scalar::SharedTail(header, width),
                            ) = param
                            {
                                if records.contains(source) {
                                    return Err("protected record used as slice tail".into());
                                }
                                send_tail_view(
                                    &mut a,
                                    &mut next,
                                    source,
                                    len,
                                    r,
                                    *header,
                                    *width,
                                    matches!(param, Some(Scalar::MutTail(..))),
                                    false,
                                )?;
                            } else {
                                match source {
                                    Home::PtrCursor(v) => {
                                        // Cursor creation enforces eight-byte alignment.
                                        // Validate the logical subslice, then double its
                                        // displacement for sixteen-byte tagged cells.
                                        v.address(&mut a, r, len, 8)?;
                                        if v.offset.is_some() {
                                            v.position(&mut a, 12)?;
                                            a.padd(r, r, 12);
                                        }
                                    }
                                    Home::Opaque(slot, false)
                                        if !write
                                            && width == 4
                                            && !data.char_chunks.is_empty()
                                            && source_value(args[j])
                                                .and_then(|v| d.value_def(v).inst())
                                                .is_some_and(|i| {
                                                    let D::Call { func_ref, .. } = d.insts[i] else {
                                                        return false;
                                                    };
                                                    let ExternalName::User(k) = d.ext_funcs[func_ref].name
                                                    else {
                                                        return false;
                                                    };
                                                    data.char_chunks
                                                        .contains(&f.params.user_named_funcs()[k].index)
                                                        && d.inst_results(i).get(1).copied()
                                                            == source_value(args[j + 1])
                                                }) =>
                                    {
                                        pointer_truth(&mut a, slot);
                                        a.cmpi(0, 0);
                                        guard_view(&mut a, Cond::Ne);
                                        a.plocal(10, slot);
                                        a.pload(r, 10, 0);
                                    }
                                    Home::Buffer(..) if singleton => {
                                        result_address(&mut a, source, r)?
                                    }
                                    Home::Scalar(_) if empty_args.contains(&(i, j)) => {
                                        a.plocal(10, promoted[&j]);
                                        a.pload(r, 10, 0);
                                    }
                                    Home::Data(_) | Home::Fields(_) if !write => {
                                        if let Some(&slot) = promoted.get(&j) {
                                            a.plocal(10, slot);
                                            a.pload(r, 10, 0);
                                            if at >= 8 {
                                                packet_store(&mut a, packet, at, 8, true)?;
                                            }
                                        }
                                    }
                                    Home::Slice(view) | Home::Cursor(view)
                                        if !write || view.mutable =>
                                    {
                                        view.address(&mut a, r, len, width)?;
                                    }
                                    Home::Data(_) | Home::Fields(_) | Home::Slice(_) => {
                                        return Err("mutable slice requires writable view".into());
                                    }
                                    h @ Home::Mutable(slot, _, off)
                                        if !write && width == 1 && records.needle(h) =>
                                    {
                                        aggregate_slice(
                                            &mut a,
                                            Home::Input(slot, 4, off),
                                            len,
                                            1,
                                            r,
                                            false,
                                        )?
                                    }
                                    h if !records.contains(h) => {
                                        aggregate_slice(&mut a, h, len, width, r, write)?
                                    }
                                    _ => return Err("protected record used as plain slice".into()),
                                }
                            }
                            if at >= 8 && !matches!(source, Home::Data(_) | Home::Fields(_)) {
                                packet_store(&mut a, packet, at, 8, true)?;
                            }
                            load(&mut a, len, (at + 2).min(8))?;
                            if at + 2 >= 8 {
                                packet_store(&mut a, packet, at + 2, 8, false)?;
                            }
                        }
                    }
                    if matches!(output, Returns::Argument) {
                        if !matches!(dest, Some(Home::Vector(_, 16, _)))
                            || vector_address(&mut a, dest.unwrap(), 0)? != 16
                        {
                            return Err("invalid format output".into());
                        }
                    } else if let Some(h) = dest {
                        if let (Home::Buffer(id,n,0),Returns::Aggregate(size))=(h,output){
                            if n==*size && records.layouts.get(&id).is_some_and(|l|l.size==n && (0..n).all(|p|l.fields.contains(&(p,Scalar::Int(8,false))))) {
                                records.numeric_copies.insert(id);
                            }
                        }
                        records.check(h, output)?;
                        if matches!(h, Home::Input(..)) || extent(h)? != result_size(output) {
                            return Err("aggregate result size".into());
                        }
                    }
                    if let Some(h) =
                        dest.filter(|_| !status_call && !matches!(output, Returns::Argument))
                    {
                        result_address(&mut a, h, 0)?;
                    }
                    if tail {
                        // Argument selection above already staged every new
                        // word in its ABI register from the old SSA homes.
                        let site = a.here();
                        a.bcc(Cond::Al, 0);
                        patch(&mut a, site, Cond::Al, restart)?;
                    } else if data.system_heap.contains(&symbol.index) {
                        // ABI staging has already loaded the protected pair
                        // and words. A refusal leaves R0:R1 null and the old
                        // allocation live. Fabric zeroes fresh storage.
                        let w = Some(Scalar::Int(64, false));
                        let p = Some(Scalar::Thin(1, true));
                        match (target.as_str(), output) {
                            ("__ankaThin1___anka_system_alloc", Returns::Thin(1))
                                if params.as_slice() == [w, w] =>
                            {
                                a.mov(11, 0);
                                a.mov(10, 1);
                                fallible::request(&mut a, false);
                            }
                            ("__ankaThin1___anka_system_realloc", Returns::Thin(1))
                                if params.as_slice() == [p, w, w, w] =>
                            {
                                a.mov(11, 4);
                                a.mov(10, 3);
                                a.mov(4, 2);
                                a.pmov(2, 0);
                                fallible::request(&mut a, true);
                            }
                            ("__anka_system_free", Returns::Scalars(r))
                                if params.as_slice() == [p] && r.is_empty() =>
                            {
                                a.pmov(2, 0);
                                fallible::release(&mut a);
                            }
                            _ => return Err("invalid System heap service ABI".into()),
                        }
                    } else {
                        if signatures
                            .insert(target.as_str(), tags.clone())
                            .is_some_and(|old| old != tags)
                        {
                            return Err("conflicting import types".into());
                        }
                        if let Some((_, align)) = data.drop_stack_alloc.filter(|&(id, _)| id == symbol.index)
                        {
                            let layout = record::Layout::argument(data.drop_root.unwrap(), data).unwrap();
                            if !matches!(args,[n,a] if sentinel(*n,layout.size)&&sentinel(*a,align))
                                || !matches!(output, Returns::Thin(0))
                            {
                                return Err("invalid drop stack allocation".into());
                            }
                            let slot = returned[&i];
                            alu::constant(&mut a, 0, layout.physical() as i64);
                            alu::constant(&mut a, 1, i64::from(align.max(16)));
                            box_destination = Some((slot, layout.size));
                            records.layouts.insert(slot, layout);
                        }
                        if let Some((_, align, lane)) =
                            data.box_allocation.filter(|&(id, _, _)| id == symbol.index)
                        {
                            let layout = record::Layout::argument(lane, data)
                                .ok_or("missing Box layout")?;
                            let word = Some(Scalar::Int(64, false));
                            if params.as_slice() != [word, word]
                                || !matches!(output, Returns::Thin(0))
                                || !matches!(args, [size, alignment] if sentinel(*size, layout.size) && sentinel(*alignment, align))
                            {
                                return Err("invalid Box allocation layout".into());
                            }
                            // Rust's size excludes the trailing protected pointer cells.
                            // Keep the logical copy length, enlarge only the heap request.
                            let slot = returned[&i];
                            alu::constant(&mut a, 0, i64::from(layout.physical()));
                            alu::constant(&mut a, 1, i64::from(align.max(16)));
                            box_destination = Some((slot, layout.size));
                            records.layouts.insert(slot, layout);
                        }
                        // TC144 requires a null packet pair for register-only
                        // calls. Argument reloads use R10:R11 as scratch.
                        if let Some(slot) = packet {
                            a.plocal(10, slot);
                            packet_sites.insert(a.here() as u64 * 4, slot);
                        } else if tc_calls || output.is_foreign() {
                            a.movi(10, 0);
                            a.movi(11, 0);
                        }
                        if recur {
                            // Enter at PFRAME, not at the tail restart. The
                            // caller resumes with its own locals and packet.
                            // AOM relocations may only refer to imports.
                            let site = a.here();
                            if site > 1 << 21 || packet.is_some() != (incoming_bytes != 0) {
                                return Err("invalid recursive call plan".into());
                            }
                            let signature = self_signature.get_or_init(|| {
                                let mut sig = vec![returns_abi.tag()];
                                sig.extend_from_slice(&export);
                                sig
                            });
                            fixed_sites.push((site as u64 * 4, signature));
                            a.call(-site);
                        } else {
                            calls.push((target.as_str(), a.here() as u64 * 4));
                            a.call(0);
                        }
                        if output.tag() != 1 {
                            return_tags.insert(target.as_str(), output.tag());
                        }
                    }
                    let values = d.inst_results(i);
                    if let Some((handle, root, slot, table, child)) = kv_commit {
                        kv_cell(&mut a, handle, root, slot, table, &child, true, false)?;
                    }
                    if let Some((slot, root, kind, child, offset)) = cell_commit {
                        project_cell(&mut a, slot, root, kind, &child, true, offset)?;
                        continue;
                    }
                    if status_call {
                        float_status(&mut a, dest.ok_or("missing status destination")?, true)?;
                    } else if let Returns::Reborrow(sources) = output {
                        let forwarded = sources
                            .iter()
                            .map(|&source| get(args[source]))
                            .collect::<Result<Vec<_>, _>>()?;
                        for (&value, h) in values.iter().zip(forwarded) {
                            homes.insert(value, h);
                        }
                    } else if let Some((p, lane)) = output.mixed() {
                        let slot = returned[&i];
                        let h = match lane {
                            Scalar::Thin(n, w) => {
                                a.plocal(10, slot);
                                a.pstore(0, 10, 0);
                                Home::Thin(slot, n, w)
                            }
                            Scalar::Opaque => {
                                a.plocal(10, slot);
                                a.pstore(0, 10, 0);
                                Home::Opaque(slot, false)
                            }
                            Scalar::Ref { bits, mutable } => {
                                save_ref(&mut a, slot, 0, bits, mutable)
                            }
                            Scalar::MutAggregate(n) | Scalar::Aggregate(n) => {
                                let write = matches!(lane, Scalar::MutAggregate(_));
                                save_ref(&mut a, slot, 0, n * 8, write);
                                if write {
                                    Home::Mutable(slot, n, 0)
                                } else {
                                    Home::Input(slot, n, 0)
                                }
                            }
                            _ => unreachable!(),
                        };
                        if matches!(h, Home::Opaque(_, false)) {
                            provenance.guarded_record(
                                &mut records,
                                data,
                                slot,
                                data.pair_record_results.get(&(symbol.index, p)),
                            )?;
                            if let Some(&t) = data.pair_types.get(&(symbol.index, p)) {
                                pair_types.insert(slot, t);
                            }
                            if matches!(data.pair_record_results.get(&(symbol.index,p)),Some((_,false))){pair_borrows.insert(slot);}
                        }
                        homes.insert(values[p], h);
                        homes.insert(values[1 - p], save(&mut a, &mut next, 2));
                    } else if let [Scalar::Zst(align, write)] = ret {
                        let slot = returned[&i];
                        a.plocal(10, slot);
                        a.pstore(0, 10, 0);
                        homes.insert(values[0], Home::Zst(slot, *align, *write));
                    } else if let [Scalar::Ref { bits, mutable }] = ret {
                        homes.insert(
                            values[0],
                            save_ref(&mut a, returned[&i], 0, *bits, *mutable),
                        );
                    } else if let Returns::TraitObject(write) = output {
                        let slot = returned[&i];
                        a.plocal(10, slot);
                        a.pstore(0, 10, 0);
                        a.plocal(10, slot + 1);
                        a.pstore(2, 10, 0);
                        homes.insert(values[0], Home::DynData(slot, *write));
                        homes.insert(values[1], Home::VTable(slot + 1));
                    } else if matches!(output, Returns::Format) {
                        let slot = returned[&i];
                        check_template(&mut a)?;
                        a.plocal(10, slot);
                        a.pstore(0, 10, 0);
                        homes.insert(values[0], Home::Template(slot));
                        homes.insert(values[1], save_tail(&mut a, &mut next, slot + 1));
                    } else if let Returns::BorrowPair {
                        first: x,
                        second: y,
                        write,
                        second_write,
                        ..
                    } = output
                    {
                        // Two tagged pairs (R0:R1 and R4:R5) share R2 as their niche flag.
                        let slot = returned[&i];
                        let first = save_optional(&mut a, &mut next, slot, *x, *write);
                        let Home::Optional { present, .. } = first else {
                            unreachable!()
                        };
                        a.cmpi(2, 0);
                        a.bcc(Cond::Eq, 3);
                        a.plocal(10, slot + 1);
                        a.pstore(4, 10, 0);
                        homes.insert(values[0], first);
                        homes.insert(
                            values[1],
                            Home::Optional {
                                slot: slot + 1,
                                bytes: *y,
                                present,
                                mutable: *second_write,
                            },
                        );
                    } else if let Returns::NullableView(write, width) = output {
                        // Preserve the CLIF element count, but bound all memory
                        // operations by the checked byte extent of this chunk.
                        let elements = if *width == 1 {
                            None
                        } else {
                            // None has neither a valid pair nor live metadata.
                            let len = save(&mut a, &mut next, 2);
                            a.cmpi(3, 0);
                            let absent = a.here();
                            a.bcc(Cond::Eq, 0);
                            check_span(&mut a, 0, *width);
                            a.mov(2, 12);
                            let end = a.here();
                            patch(&mut a, absent, Cond::Eq, end)?;
                            Some(len)
                        };
                        let (ptr, bytes) =
                            save_nullable_view(&mut a, &mut next, returned[&i], *write);
                        let len = elements.unwrap_or(bytes);
                        homes.insert(values[0], ptr);
                        homes.insert(values[1], len);
                    } else if let Returns::WordResult(active) = *output {
                        homes.insert(values[0], save(&mut a, &mut next, 2));
                        a.mov(12, 2);
                        variant_flag(&mut a, active);
                        a.mov(2, 3);
                        homes.insert(values[1], save_variant(&mut a, &mut next, returned[&i], 0));
                    } else if let Returns::TaggedRaw(active, n, w) = *output {
                        let tag = save(&mut a, &mut next, 2);
                        let ptr =
                            receive_tagged(&mut a, &mut next, returned[&i], 0, tag, active, n, w)?;
                        homes.insert(values[0], tag);
                        homes.insert(values[1], ptr);
                    } else if let Returns::IndexedRef(n, _) | Returns::Bound(n) = output {
                        homes.insert(values[0], save(&mut a, &mut next, 3));
                        homes.insert(
                            values[1],
                            save_optional(
                                &mut a,
                                &mut next,
                                returned[&i],
                                *n,
                                matches!(output, Returns::IndexedRef(_, true)),
                            ),
                        );
                    } else if let Returns::Optional(n, mutable) = output {
                        if let Some(&t)=data.tuple_first.get(&symbol.index){tuple_first.insert(returned[&i],t);}
                        if *n == 0 && *mutable {
                            records
                                .layouts
                                .insert(returned[&i], record::Layout::optional_byte_iter());
                        }
                        homes.insert(
                            values[0],
                            save_optional(&mut a, &mut next, returned[&i], *n, *mutable),
                        );
                    } else if let Returns::ArrayRef(bytes, mutable) = output {
                        let slot = returned[&i];
                        save_ref(&mut a, slot, 0, *bytes * 8, *mutable);
                        homes.insert(
                            values[0],
                            if *mutable {
                                Home::Mutable(slot, *bytes, 0)
                            } else {
                                Home::Input(slot, *bytes, 0)
                            },
                        );
                    } else if let Returns::FormatRef(erased) = output {
                        let slot = returned[&i];
                        save_ref(&mut a, slot, 0, 40 * 8, false);
                        homes.insert(
                            values[0],
                            if *erased {
                                Home::Field(slot, false)
                            } else {
                                Home::FormatRef(slot, false)
                            },
                        );
                    } else if matches!(output, Returns::DescriptorCast) {
                        homes.insert(values[0], get(args[0])?);
                    } else if let Returns::NonNullStep(kind) = output {
                        let source = get(args[0])?;
                        if data.in_place_collect && matches!(source,Home::Opaque(_,false)) && matches!(kind,IterKind::Plain(_)){
                            let slot=returned[&i];a.padd(0,0,2);a.plocal(10,slot);a.pstore(0,10,0);
                            homes.insert(values[0],Home::Opaque(slot,false));continue;
                        }
                        if data.format_write
                            && matches!(source, Home::Tail(..))
                            && *kind == IterKind::Plain(32)
                        {
                            let slot = returned[&i];
                            argument_vectors.insert(slot);
                            a.movi(12, 32);
                            a.padd(8, 0, 12);
                            a.plocal(10, slot);
                            a.pstore(0, 10, 0);
                            homes.insert(values[0], Home::Opaque(slot, false));
                            continue;
                        }
                        let mut v = step_view(source, *kind)?;
                        let Home::Scalar(pos) = save(&mut a, &mut next, 2) else {
                            unreachable!()
                        };
                        v.offset = Some(pos);
                        homes.insert(
                            values[0],
                            match source {
                                Home::Raw(_) => Home::Raw(v),
                                Home::PtrCursor(_) => Home::PtrCursor(v),
                                Home::PartCursor(_) => Home::PartCursor(v),
                                Home::Cursor(_) => Home::Cursor(v),
                                _ => Home::Slice(v),
                            },
                        );
                    } else if matches!(output, Returns::DescriptorStep) {
                        let Home::Cursor(mut v) = get(args[0])? else {
                            return Err("missing descriptor table".into());
                        };
                        let Home::Scalar(pos) = save(&mut a, &mut next, 2) else {
                            unreachable!()
                        };
                        v.offset = Some(pos);
                        homes.insert(values[0], Home::Cursor(v));
                    } else if matches!(output, Returns::PanicLocation) {
                        let Home::Optional { slot, present, .. } =
                            save_optional(&mut a, &mut next, returned[&i], 0, false)
                        else {
                            unreachable!()
                        };
                        homes.insert(values[0], Home::OptionalLocation(slot, present));
                    } else if matches!(output, Returns::CallerLocation) {
                        let slot = returned[&i];
                        a.plocal(10, slot);
                        a.pstore(0, 10, 0);
                        homes.insert(values[0], Home::Opaque(slot, false));
                    } else if matches!(output, Returns::StrSlot) {
                        let slot = returned[&i];
                        a.plocal(10, slot);
                        a.pstore(0, 10, 0);
                        let h = if matches!(returns_abi, Returns::Opaque { .. })
                            && matches!(get(args[0])?, Home::StrSlot(_))
                        {
                            get(args[0])?
                        } else {
                            Home::StrSlot(slot)
                        };
                        homes.insert(values[0], h);
                    } else if let Returns::ByteCursor(write) = output {
                        let (ptr, _) = save_slice(&mut a, &mut next, 0, returned[&i], 1, *write);
                        homes.insert(values[0], ptr);
                    } else if matches!(output, Returns::CCopy) {
                        if matches!(returns_abi, Returns::CCopy)
                            && d.resolve_aliases(args[2]) == d.resolve_aliases(inputs[2])
                            && matches!(get(args[0])?,Home::Slice(dst) if dst.mutable && dst.offset.is_none() && copy_destinations.contains(&dst.root))
                        {
                            copy_destinations.insert(returned[&i]);
                        }
                        // The count is a caller SSA value, not a C result register.
                        load(&mut a, get(args[2])?, 2)?;
                        let (view, _) = save_slice(&mut a, &mut next, 0, returned[&i], 1, true);
                        homes.insert(values[0], view);
                    } else if let Returns::Opaque { erased, borrow } = output {
                        let source = nn_source.unwrap();
                        let backing = match source {
                            Home::Opaque(slot, false) => {
                                provenance.backing(slot).copied().unwrap_or(source)
                            }
                            _ => source,
                        };
                        if let Some(write) = borrow {
                            if *write && !matches!(backing, Home::Mutable(..) | Home::Buffer(..)) {
                                return Err("opaque NonNull requires writable backing".into());
                            }
                            let view = match (write, backing) {
                                (false, Home::Opaque(slot, false))
                                    if argument_vectors.contains(&slot) =>
                                {
                                    Home::IncomingVector(slot, 16)
                                }
                                (false, Home::Mutable(slot, size, off)) => {
                                    Home::Input(slot, size, off)
                                }
                                (false, Home::Buffer(..)) => {
                                    return Err("shared opaque local has no read-only view".into());
                                }
                                _ => backing,
                            };
                            homes.insert(values[0], view);
                        } else {
                            if !nested.is_empty() {
                                return Err("escaping projected NonNull record".into());
                            }
                            let slot = returned[&i];
                            if provenance.local_origin(source) {
                                provenance.mark_local(slot);
                            }
                            a.plocal(10, slot);
                            a.pstore(0, 10, 0);
                            // Only an exclusive receiver can establish
                            // write permission. A shared view into writable
                            // storage cannot restore that permission later.
                            let backing = match (params.as_slice(), backing) {
                                (
                                    [
                                        Some(
                                            Scalar::SliceReceiver(_)
                                            | Scalar::IterPair(_, _, true)
                                            | Scalar::CountedIter(_, _, _, true)
                                            | Scalar::Opaque,
                                        ),
                                    ],
                                    _,
                                ) => backing,
                                (_, Home::Mutable(id, n, at)) => Home::Input(id, n, at),
                                (_, Home::Buffer(..)) => Home::Opaque(slot, false),
                                _ => backing,
                            };
                            provenance.slot(slot).backing = Some(backing);
                            homes.insert(values[0], Home::Opaque(slot, *erased));
                        }
                    } else if let Returns::NonNull {
                        from,
                        borrow,
                        bytes,
                        align,
                        aggregate,
                    } = output
                    {
                        let source = nn_source.unwrap();
                        let write = from.or(*borrow).unwrap_or_else(|| {
                            matches!(
                                source,
                                Home::Raw(View { mutable: true, .. }) | Home::Thin(_, _, true)
                            )
                        });
                        let slot = returned[&i];
                        if provenance.local_origin(source) {
                            provenance.mark_local(slot);
                        }
                        // Nested as_ptr in cast and as_ref returns the very
                        // same root and displacement. Preserve SSA identity.
                        let raw = if matches!(
                            source,
                            Home::Raw(_)
                                | Home::Cursor(_)
                                | Home::Slice(_)
                                | Home::Opaque(_, false)
                        ) && from.is_none()
                            && borrow.is_none()
                        {
                            source
                        } else {
                            receive_raw(&mut a, &mut next, slot, write, 0)
                        };
                        if *bytes == 0
                            && from.is_none()
                            && borrow.is_none()
                            && !write
                            && matches!(returns_abi, Returns::Argument)
                        {
                            if let Home::Raw(v) = raw {
                                erased_receivers.insert(v.root);
                            }
                        }

                        let h = if borrow.is_some() {
                            // Forming a reference requires an aligned, complete
                            // window now, even if the next use is a field load.
                            if *align > 1 {
                                alignment(&mut a, raw, i64::from(*align - 1))?;
                                a.cmpi(0, 0);
                                guard_view(&mut a, Cond::Eq);
                            }
                            thin_address(&mut a, raw, 0, *bytes)?;
                            a.movi(2, *bytes as i32);
                            check_span(&mut a, 0, 1);
                            a.plocal(10, slot);
                            a.pstore(0, 10, 0);
                            if *bytes == 0 {
                                Home::Zst(slot, *align, write)
                            } else if !aggregate {
                                Home::Ref(slot, *bytes * 8, write)
                            } else if write {
                                Home::Mutable(slot, *bytes, 0)
                            } else {
                                Home::Input(slot, *bytes, 0)
                            }
                        } else {
                            raw
                        };
                        homes.insert(values[0], h);
                    } else if let Returns::ThinCast(_, write)
                    | Returns::WithMetadata(_, write)
                    | Returns::RawStep(_, write) = output
                    {
                        // The callee cannot replace its base or extend its limit.
                        // Keep their identity across forwarding calls. A cast
                        // also preserves the exact displacement, even outside
                        // the logical window.
                        let base = get(args[0])?;
                        let h = if window.is_some_and(|(cast, _)| cast == i)
                            && matches!(base, Home::Opaque(_, false))
                        {
                            base
                        } else if let Home::Raw(mut v) = base {
                            if matches!(output, Returns::RawStep(..)) {
                                let Home::Scalar(pos) = save(&mut a, &mut next, 2) else {
                                    unreachable!()
                                };
                                v.offset = Some(pos);
                            }
                            v.mutable &= *write;
                            Home::Raw(v)
                        } else if let Home::Thin(root, _, mutable) = base {
                            // RawStep and thin casts cannot replace the caller's
                            // tag. Preserve that identity on loop back edges.
                            let Home::Scalar(pos) = save(&mut a, &mut next, 2) else {
                                unreachable!()
                            };
                            let length = if let Some(&slot) = loop_limits.get(&root) {
                                slot
                            } else {
                                let Home::Scalar(slot) = save(&mut a, &mut next, 3) else {
                                    unreachable!()
                                };
                                slot
                            };
                            Home::Raw(View {
                                root,
                                mutable: mutable && *write,
                                length,
                                offset: Some(pos),
                            })
                        } else {
                            let writable = *write
                                && !control_scan.is_some_and(|c| c[4] == i)
                                && !control_cursor.is_some_and(|(step, _, _)| step == i)
                                && !group_probe.is_some_and(|(step, _, _, _)| step == i)
                                && !matches!(base, Home::Slice(View { mutable: false, .. }))
                                && indexed_returns
                                    .get(&returned[&i])
                                    .is_none_or(|(v, ..)| v.mutable);
                            receive_raw(&mut a, &mut next, returned[&i], writable, 0)
                        };
                        // Only an unchanged thin cast can reborrow an incoming
                        // object as a singleton array. Keep the entire view so
                        // a later cursor step cannot reuse the original borrow.
                        if let (Returns::ThinCast(n, _), Home::Raw(v)) = (output, h) {
                            let same_size = match base {
                                Home::Ref(_, bits, _) => bits == *n * 8,
                                Home::Input(_, bytes, 0) | Home::Mutable(_, bytes, 0) => {
                                    bytes == *n && !records.contains(base)
                                }
                                _ => false,
                            };
                            if same_size && inputs.iter().any(|arg| homes.get(arg) == Some(&base)) {
                                array_casts.push((v, base, *n));
                            }
                        }
                        homes.insert(values[0], h);
                    } else if let Returns::Projection(n, write, lane) = output {
                        let source = get(args[*lane])?;
                        let slot = returned[&i];
                        provenance.guarded_record(
                            &mut records,
                            data,
                            slot,
                            data.guarded_record_results.get(&symbol.index),
                        )?;

                        // A tagged spill can also point into this frame. Grant
                        // return permission only for an original input borrow.
                        if (inputs.iter().any(|v| homes.get(v) == Some(&source))
                            && matches!(
                                source,
                                Home::Slice(_) | Home::Input(..) | Home::Mutable(..)
                            ))
                            || matches!(source, Home::Thin(id, ..) if provenance.facts(id).incoming)
                        {
                            provenance.slot(slot).incoming = true;
                        }
                        a.plocal(10, slot);
                        a.pstore(0, 10, 0);
                        homes.insert(values[0], Home::Thin(slot, *n, *write));
                    } else if let Returns::SelectedPointer(n, write) = output {
                        let slot = returned[&i];
                        a.plocal(10, slot);
                        a.pstore(0, 10, 0);
                        homes.insert(values[0], Home::Thin(slot, *n, *write));
                    } else if matches!(output, Returns::TaggedPair) {
                        let slot = returned[&i];
                        for (lane, reg) in [0, 2].into_iter().enumerate() {
                            let cell = slot + lane as u32;
                            a.plocal(10, cell);
                            a.pstore(reg, 10, 0);
                            if let (Some(tables), Some(&(kind, true))) = (
                                data.kv_tables.get(&symbol.index),
                                data.pair_record_results.get(&(symbol.index, lane)),
                            ) {
                                kv_cells.insert(
                                    cell,
                                    (
                                        *homes
                                            .get(&d.resolve_aliases(args[0]))
                                            .ok_or("missing key/value handle")?,
                                        tables[lane],
                                        kind,
                                    ),
                                );
                            }
                            provenance.guarded_record(
                                &mut records,
                                data,
                                cell,
                                data.pair_record_results.get(&(symbol.index, lane)),
                            )?;
                            if matches!(data.pair_record_results.get(&(symbol.index,lane)),Some((_,false))){pair_borrows.insert(cell);}
                            homes.insert(values[lane], Home::Opaque(cell, false));
                        }
                    } else if matches!(output, Returns::TaggedPointer | Returns::Thin(_)) {
                        let slot = returned[&i];
                        if data.cow_borrows.contains(&symbol.index) {
                            let h = get(args[0])?;
                            for child in nested.values() {
                                child.commit(&records, &mut a)?;
                            }
                            homes.insert(values[0], h);
                            continue;
                        }
                        // UnsafeCell::get returns the same address. Keep the enclosing
                        // allocation's sidecar offsets. Only this field is writable.
                        if let Some(&kind) = data.cell_get.get(&symbol.index) {
                            if let Home::Thin(id, 0, false) = get(args[0])? {
                                if let Some(&(key, base, off)) = shared_origins.get(&id) {
                                    let &(p, c) = data
                                        .shared_cells_at
                                        .get(&(key, off))
                                        .ok_or("missing interior cell")?;
                                    let parent =
                                        record::Layout::argument(p, data).ok_or("missing cell owner")?;
                                    let child =
                                        record::Layout::argument(c, data).ok_or("missing cell layout")?;
                                    let view = Home::Mutable(base, child.size, off);
                                    records.layouts.insert(base, parent);
                                    if kind != c || !records.shared_child(view, &child) {
                                        return Err("incompatible interior cell".into());
                                    }
                                    provenance.bind(slot, view);
                                    writable_cells.insert(slot, view);
                                }
                            }
                        }
                        if data.thin_shared.contains(&symbol.index) {
                            shared_origins.insert(slot, (symbol.index, slot, 0));
                        }
                        if data.thin_identity.contains(&symbol.index)
                            && !data.thin_address.contains(&symbol.index)
                            && matches!(output, Returns::Thin(0))
                        {
                            let h = get(args[0])?;
                            if matches!(h, Home::Buffer(..) | Home::Input(..) | Home::Mutable(..)) {
                                homes.insert(values[0], h);
                                continue;
                            }
                        }
                        provenance.guarded_record(
                            &mut records,
                            data,
                            slot,
                            data.guarded_record_results.get(&symbol.index),
                        )?;
                        if let Some(&width) = data.guarded_box_widths.get(&symbol.index) {
                            records.leading_slices.insert(slot, width);
                        }
                        if let Some(&view)=data.mutable_slice_views.get(&symbol.index) {
                            if let Some(l)=record::Layout::argument(Scalar::Typed(view),data){
                                records.typed_views.insert(slot,l);
                            }
                        }
                        if let Some((owner,item,fields))=data.recursive_boxes.get(&symbol.index) {
                            if let (Some(root),Some(child))=(record::Layout::argument(*owner,data),record::Layout::argument(*item,data)){
                                if root.in_place(0,&child) {records.recursive_boxes.insert(slot,(child,fields.clone()));}
                            }
                        }
                        let local_record =
                            thin_record.is_some() && provenance.local_origin(get(args[0])?);
                        if let Some(&(lane, write)) = data
                            .borrowed_results
                            .get(&symbol.index)
                            .filter(|&&(layout, write)| {
                                !write
                                    || !matches!(output, Returns::Thin(0))
                                    || (thin_record.is_some()
                                        && (!local_record
                                            || thin_record == Some(layout)
                                            || data.mutable_derefs.contains(&symbol.index)))
                            })
                        {
                            let layout = record::Layout::argument(lane, data)
                                .ok_or("missing shared result")?;
                            // A mutable reborrow can target a different Rust
                            // record (for example DerefMut on a guard). Keep
                            // the local lifetime even when the layouts differ.
                            if local_record && (write || thin_record == Some(lane)) {
                                provenance.mark_local(slot);
                            }
                            if matches!(output, Returns::Thin(0)) && thin_record == Some(lane) {
                                provenance.slot(slot).readable = true;
                            }
                            provenance.bind(
                                slot,
                                if write {
                                    Home::Mutable(slot, layout.size, 0)
                                } else {
                                    Home::Input(slot, layout.size, 0)
                                },
                            );
                            records.layouts.insert(slot, layout);
                        }
                        if records.layouts.contains_key(&slot) {
                            if let Some(&desc) = data.result_descriptors.get(&symbol.index) {
                                records.attach(slot, desc, data);
                            }
                        }
                        a.plocal(10, slot);
                        a.pstore(0, 10, 0);
                        if let Some(&array) = data.pointer_arrays.get(&symbol.index) {
                            if data.owned_arrays.contains(&symbol.index) {
                                owned_arrays.insert(slot, array);
                            } else {
                                provenance.slot(slot).array = Some(array);
                            }
                        }
                        if let Some(&word)=data.none_cells.get(&symbol.index){none_cells.insert(slot,word);}if let Some(&bits)=data.ref_results.get(&symbol.index){returned_refs.insert(slot,bits);}if let Some(&(size,align))=data.plain_alloc.get(&symbol.index) {
                            if matches!(args,[n,a] if sentinel(*n,size) && sentinel(*a,align)){
                                plain_blocks.insert(slot,size);
                            }
                        }
                        cell_origins.insert(slot,symbol.index);if data.cell_pointers.contains(&symbol.index){pair_cells.insert(slot);}
                        let home = if let Some(&bits) = data.scalar_reborrows.get(&symbol.index) {
                            Home::Ref(slot, bits, true)
                        } else if let Returns::Thin(n) = output {
                            // An erased slice must retain both halves of the
                            // same exclusive input. A Box must come from the
                            // matching allocation, not a cast to *mut T.
                            let projected = (|| {
                                if let Some(&(receiver, element)) =
                                    data.write_projections.get(&symbol.index)
                                {
                                    let valid = match args {
                                        [ptr, len] => {
                                            let Home::Opaque(root, false) = get(*ptr).ok()? else {
                                                return None;
                                            };
                                            let &k = variant_inputs.get(&root)?;
                                            data.exclusive_slices.get(&k) == Some(&receiver)
                                                && get(*inputs.get(k + 1)?).ok()?
                                                    == get(*len).ok()?
                                        }
                                        [ptr] => match get(*ptr).ok()? {
                                            Home::Opaque(root, false) | Home::Thin(root, 0, _) => {
                                                uninit_boxes.get(&root) == Some(&receiver)
                                            }
                                            _ => false,
                                        },
                                        _ => false,
                                    };
                                    return valid.then_some(element);
                                }
                                // Only core's same-element add continues this proof.
                                let &element = data.write_steps.get(&symbol.index)?;
                                let Home::Thin(root, 0, true) = get(*args.first()?).ok()? else {
                                    return None;
                                };
                                (projected_writes.get(&root) == Some(&element)).then_some(element)
                            })();
                            if let Some(element) = projected {
                                projected_writes.insert(slot, element);
                            }
                            Home::Thin(
                                slot,
                                *n,
                                projected.is_some()
                                    || data.writable_vectors.contains(&symbol.index) || (data.control_bytes.contains(&symbol.index) && get(args[0])?==get(inputs[0])?),
                            )
                        } else {
                            Home::Opaque(slot, false)
                        };
                        if let Some(&id) = data.uninit_boxes.get(&symbol.index) {
                            uninit_boxes.insert(slot, id);
                        }
                        homes.insert(values[0], home);
                    } else if let Returns::MaybeIter(kind) = output {
                        let (first, last) =
                            save_maybe_iter(&mut a, &mut next, 0, returned[&i], *kind)?;
                        homes.insert(values[0], first);
                        homes.insert(values[1], last);
                    } else if let Returns::Iter(kind) = output {
                        let (first, last) = save_iter(&mut a, &mut next, 0, returned[&i], *kind);
                        homes.insert(values[0], first);
                        homes.insert(values[1], last);
                    } else if let Returns::Tail(header, width, write) = output {
                        let (ptr, len) = save_tail_view(
                            &mut a,
                            &mut next,
                            0,
                            returned[&i],
                            *header,
                            *width,
                            *write,
                        );
                        homes.insert(values[0], ptr);
                        homes.insert(values[1], len);
                    } else if matches!(output, Returns::StrSlots) {
                        let (Home::Slice(v), len) =
                            save_slice(&mut a, &mut next, 0, returned[&i], 16, false)
                        else {
                            unreachable!()
                        };
                        homes.insert(values[0], Home::Cursor(v));
                        homes.insert(values[1], len);
                    } else if matches!(output, Returns::NonNullSlice(_)) {
                        // The callee proves exact identity. Preserve the
                        // caller's logical span and permission, even for *mut.
                        let h = get(args[0])?;
                        if !matches!(h, Home::Slice(_) | Home::Cursor(_) | Home::PtrCursor(_)) {
                            return Err("missing NonNull slice".into());
                        }
                        let len = get(args[1])?;
                        homes.insert(values[0], h);
                        homes.insert(values[1], len);
                    } else if let Returns::Slice(width, mutable, _) = output {
                        let (ptr, len) =
                            save_slice(&mut a, &mut next, 0, returned[&i], *width, *mutable);
                        homes.insert(values[0], ptr);
                        homes.insert(values[1], len);
                    } else if matches!(ret, [Scalar::Int(128, _) | Scalar::Float(128)]) {
                        homes.insert(values[0], save_wide(&mut a, &mut next, 0));
                    } else {
                        for (r, &v) in values.iter().enumerate() {
                            if let Scalar::Packed(bits) = ret[r] {
                                extend(&mut a, r as u8, bits, false);
                            }
                            homes.insert(v, save(&mut a, &mut next, r as u8));
                        }
                    }
                    // Preserve all returned lanes before using scratch registers.
                    if let Some((h, slot, tag, kind)) = projection {
                        record::Records::commit_projection(&mut a, h, slot, tag, kind)?;
                    }
                    for child in nested.values() {
                        child.commit(&records, &mut a)?;
                    }
                    continue;
                }
                D::Trap {
                    opcode: O::Trap, ..
                } => {
                    // Anka TRAP is a returning syscall gate. Use the PAL
                    // abort convention and contain even a spurious resume.
                    a.movi(1, 101);
                    a.movi(0, anka::anka64::os::SYS_EXIT as i32);
                    a.trap(0);
                    a.bcc(Cond::Al, 0);
                    trapped = true;
                    break;
                }
                D::MultiAry {
                    opcode: O::Return, ..
                } => {
                    if provenance.has_locals {
                        for &value in args {
                            if provenance.local_origin(get(value)?) {
                                return Err("escaping local NonNull reference".into());
                            }
                        }
                    }
                    if args.len() != result.len() {
                        return Err("return arity mismatch".into());
                    }
                    if status {
                        float_status(&mut a, private_result, false)?;
                    } else if let Some((p, lane)) = returns_abi.mixed() {
                        if args
                            .iter()
                            .zip(result)
                            .any(|(&v, t)| !t.matches(d.value_type(v)))
                        {
                            return Err("invalid mixed result types".into());
                        }
                        let h = get(args[p])?;
                        match (lane, h) {
                            (Scalar::Thin(n, w), Home::Thin(slot, m, u)) if n == m && w == u => {
                                a.plocal(10, slot);
                                a.pload(0, 10, 0);
                            }
                            // Result<(), E> leaves the error pointer uninitialized on Ok.
                            (Scalar::Opaque,Home::Scalar(_)) if data.unit_success && p==1
                                && matches!(get(args[0])?,Home::Scalar(tag) if records.null_constants.contains(&tag)) =>
                            {a.movi(0,0);a.movi(1,0);}
                            (Scalar::Opaque, Home::Scalar(id))
                                if sentinel(args[p], 0) || records.null_constants.contains(&id) =>
                            {
                                a.movi(0, 0);
                                a.movi(1, 0);
                            }
                            (Scalar::Opaque, Home::Slice(_)) => thin_address(&mut a, h, 0, 0)?,
                            (
                                Scalar::Opaque,
                                Home::Opaque(slot, false) | Home::Thin(slot, _, _),
                            ) => {
                                a.plocal(10, slot);
                                a.pload(0, 10, 0);
                            }
                            (Scalar::Ref { bits, mutable }, Home::Ref(..)) => {
                                ref_address(&mut a, h, 0, bits, mutable)?
                            }
                            (
                                Scalar::MutAggregate(n) | Scalar::Aggregate(n),
                                Home::Mutable(..) | Home::Input(..),
                            ) if !records.contains(h)
                                && extent(h)? >= n
                                && (matches!(lane, Scalar::Aggregate(_))
                                    || matches!(h, Home::Mutable(..))) =>
                            {
                                result_address(&mut a, h, 0)?
                            }
                            (Scalar::Aggregate(n), Home::Data(id) | Home::Fields(id))
                                if data.local[&id].1.is_none()
                                    && data.local[&id].0.len() == n as usize =>
                            {
                                literal(data, &mut a, &mut sites, id, 0)
                            }
                            _ => return Err("invalid mixed reference return".into()),
                        }
                        let (bits, signed) = result[1 - p].word();
                        load(&mut a, get(args[1 - p])?, 2)?;
                        extend(&mut a, 2, bits, signed);
                    } else if let [Scalar::Ref { bits, mutable }] = result {
                        let h = get(args[0])?;
                        match h {
                            Home::Ref(..) => ref_address(&mut a, h, 0, *bits, *mutable)?,
                            // The stack holds a snapshot of a caller capability.
                            // Validate presence, width and write permission before extraction.
                            Home::Optional { slot, .. } if incoming_options.contains(&slot) => {
                                ref_address(&mut a, h, 0, *bits, *mutable)?
                            }

                            Home::Thin(slot, ..) if provenance.facts(slot).incoming => {
                                ref_address(&mut a, h, 0, *bits, *mutable)?
                            }
                            Home::Raw(v) if indexed_returns.contains_key(&v.root) => {
                                let (front, end, width, index) = indexed_returns[&v.root];
                                if width != *bits / 8 || (*mutable && !(front.mutable && v.mutable))
                                {
                                    return Err("incompatible iterator borrow".into());
                                }
                                // Check the scale before multiplying and verify
                                // the callee returned the requested position.
                                load(&mut a, index, 0)?;
                                alu::constant(&mut a, 1, i64::MAX / i64::from(width));
                                a.cmp(0, 1);
                                guard_view(&mut a, Cond::Ule);
                                a.movi(1, width as i32);
                                a.mul(0, 0, 1);
                                front.position(&mut a, 1)?;
                                a.add(0, 0, 1);
                                v.position(&mut a, 1)?;
                                a.cmp(0, 1);
                                guard_view(&mut a, Cond::Eq);
                                thin_address(
                                    &mut a,
                                    Home::Slice(View {
                                        length: end,
                                        offset: v.offset,
                                        ..front
                                    }),
                                    0,
                                    width,
                                )?;
                            }
                            Home::Slice(v)
                                if (!*mutable || v.mutable)
                                    && v.root > iterator_base
                                    && v.root <= iterator_root =>
                            {
                                thin_address(&mut a, h, 0, *bits / 8)?
                            }
                            _ => return Err("escaping local reference".into()),
                        }
                    } else if let [Scalar::Zst(align, write)] = result {
                        match get(args[0])? {
                            Home::Zst(slot, actual, mutable)
                                if actual >= *align && (!*write || mutable) =>
                            {
                                a.plocal(10, slot);
                                a.pload(0, 10, 0);
                            }
                            Home::Scalar(_) if sentinel(args[0], *align) => {
                                anchor(&mut a, &mut sites)?
                            }
                            Home::Data(id)
                                if !write && *align == 1 && data.local[&id].0.is_empty() =>
                            {
                                anchor(&mut a, &mut sites)?
                            }
                            _ => return Err("invalid zero-sized reference return".into()),
                        }
                    } else if let Returns::TraitObject(write) = returns_abi {
                        if let Home::LocalTable(id) = get(args[1])? {
                            // A returned ZST Any has no data bytes. Its only
                            // operation is type_id. Return the persistent callable
                            // and empty anchor, never the local table address.
                            let table = &data.tables[&id];
                            let methods = &table.methods;
                            if *write
                                || table.writable
                                || !table.type_id
                                || table.size != 0
                                || table.align != 1
                                || methods.len() != 1
                                || !matches!(methods[0].1.as_slice(), [Some(Scalar::Zst(1, false))])
                                || !sentinel(args[0], 1)
                            {
                                return Err("escaping local vtable".into());
                            }
                            anchor(&mut a, &mut sites)?;
                            a.plocal(10, table_slots[&id]);
                            a.pload(2, 10, 32);
                        } else {
                            let (Home::DynData(slot, mutable), Home::VTable(table)) =
                                (get(args[0])?, get(args[1])?)
                            else {
                                return Err("unprotected trait object return".into());
                            };
                            if (*write && !mutable) || table != slot + 1 {
                                return Err("mismatched protected trait object".into());
                            }
                            a.plocal(10, slot);
                            a.pload(0, 10, 0);
                            a.plocal(10, table);
                            a.pload(2, 10, 0);
                        }
                    } else if matches!(returns_abi, Returns::Format) {
                        if !matches(args[0], 64) || !matches(args[1], 64) {
                            return Err("invalid fmt return".into());
                        }
                        template(
                            &mut a,
                            &mut sites,
                            data,
                            get(args[0])?,
                            get(args[1])?,
                            false,
                        )?;
                    } else if let Returns::Reborrow(sources) = returns_abi {
                        for (i, &source) in sources.iter().enumerate() {
                            let h = get(args[i])?;
                            if h != get(inputs[source])? {
                                return Err("closure result must reborrow its inputs".into());
                            }
                            let r = (2 * i) as u8;
                            match h {
                                Home::Mutable(..) | Home::Input(..) => {
                                    result_address(&mut a, h, r)?
                                }
                                Home::Ref(slot, ..)
                                | Home::Thin(slot, ..)
                                | Home::Opaque(slot, false)
                                | Home::Formatter(slot)
                                | Home::Zst(slot, ..) => {
                                    a.plocal(10, slot);
                                    a.pload(r, 10, 0);
                                }
                                _ => return Err("unprotected closure return".into()),
                            }
                        }
                    } else if let Returns::BorrowPair {
                        first: x,
                        second: y,
                        write,
                        second_write,
                        ..
                    } = returns_abi
                    {
                        optional_address(&mut a, get(args[0])?, *x, *write)?;
                        a.movi(4, 0);
                        a.movi(5, 0);
                        a.cmpi(2, 0);
                        let absent = a.here();
                        a.bcc(Cond::Eq, 0);
                        optional_at(&mut a, get(args[1])?, *y, *second_write, 4, 6)?;
                        a.cmpi(6, 1);
                        guard_view(&mut a, Cond::Eq);
                        let done = a.here();
                        patch(&mut a, absent, Cond::Eq, done)?;
                    } else if let Returns::NullableView(write, width) = returns_abi {
                        send_nullable_view(
                            &mut a,
                            *width,
                            get(args[0])?,
                            Some(get(args[1])?),
                            *write,
                            0,
                        )?;
                    } else if let Returns::WordResult(active) = *returns_abi {
                        send_variant(&mut a, get(args[0])?, get(args[1])?, 0, active)?;
                        a.mov(3, 2);
                        a.mov(2, 12);
                    } else if let Returns::TaggedRaw(active, n, w) = *returns_abi {
                        let tag = get(args[0])?;
                        send_tagged(
                            &mut a,
                            0,
                            tag,
                            homes[&d.resolve_aliases(args[1])],
                            active,
                            n,
                            w,
                        )?;
                        load(&mut a, tag, 2)?;
                    } else if let Returns::IndexedRef(n, w) = returns_abi {
                        // R0:R1 is the tagged element, R2 presence and R3 index.
                        optional_address(&mut a, get(args[1])?, *n, *w)?;
                        load(&mut a, get(args[0])?, 3)?;
                    } else if let Returns::Bound(n) = returns_abi {
                        // R0:R1 is the protected payload, R2 its presence,
                        // R3 the original Included/Excluded/Unbounded tag.
                        load(&mut a, get(args[0])?, 3)?;
                        a.cmpi(3, 2);
                        guard_view(&mut a, Cond::Ule);
                        a.movi(0, 0);
                        a.movi(1, 0);
                        a.movi(2, 0);
                        a.cmpi(3, 2);
                        let absent = a.here();
                        a.bcc(Cond::Eq, 0);
                        optional_address(&mut a, get(args[1])?, *n, false)?;
                        a.cmpi(2, 1);
                        guard_view(&mut a, Cond::Eq);
                        let done = a.here();
                        patch(&mut a, absent, Cond::Eq, done)?;
                    } else if let Returns::Optional(n, mutable) = returns_abi {
                        optional_result(&mut a, get(args[0])?, *n, *mutable)?;
                    } else if let Returns::ArrayRef(bytes, mutable) = returns_abi {
                        // Only caller-owned or immutable static storage may escape.
                        // array::from_ref reborrows a single object as [T; 1].
                        let h = match get(args[0])? {
                            Home::Raw(v) if !*mutable || v.mutable => array_casts
                                .iter()
                                .find(|(cast, _, n)| *cast == v && n == bytes)
                                .map(|&(_, source, _)| source)
                                .ok_or("invalid protected array reference return")?,
                            h => h,
                        };
                        // Mutable array projections must retain the caller's
                        // exclusive slice root and its original logical bound.
                        let incoming_slice = match h {
                            Home::Slice(view) if view.mutable => inputs.iter().any(|v| {
                                matches!(homes.get(v), Some(Home::Slice(base))
                                    if base.mutable && base.root == view.root && base.length == view.length)
                            }),
                            _ => false,
                        };
                        match h {
                            Home::Ref(slot,..) if data.scalar_prefix && !*mutable=>{a.plocal(10,slot);a.pload(0,10,0);},
                            Home::Ref(..) => ref_address(&mut a, h, 0, *bytes * 8, *mutable)?,
                            Home::Optional { slot, .. } if incoming_options.contains(&slot) => {
                                ref_address(&mut a, h, 0, *bytes * 8, *mutable)?
                            }

                            Home::Thin(slot, ..) if provenance.facts(slot).incoming => {
                                ref_address(&mut a, h, 0, *bytes * 8, *mutable)?
                            }
                            Home::Thin(slot, 0, false)
                                if !*mutable
                                    && shared_origins.get(&slot).is_some_and(|&(key, _, off)| {
                                        data.shared_fields.get(&(key, off)) == Some(bytes)
                                    }) =>
                            {
                                thin_address(&mut a, h, 0, 0)?;
                                alu::constant(&mut a, 12, i64::from(*bytes));
                                a.padd(8, 0, 12);
                            }
                            Home::Slice(_) | Home::Thin(..) if !*mutable || incoming_slice => {
                                thin_address(&mut a, h, 0, *bytes)?;
                                alu::constant(&mut a, 12, i64::from(*bytes));
                                a.padd(8, 0, 12);
                                a.movi(8, 0);
                            }
                            Home::Input(..) | Home::Mutable(..)
                                if !records.contains(h)
                                    && extent(h)? >= *bytes
                                    && (!*mutable || matches!(h, Home::Mutable(..))) =>
                            {
                                result_address(&mut a, h, 0)?;
                            }
                            Home::Data(id) | Home::Fields(id)
                                if !mutable
                                    && data.local[&id].1.is_none()
                                    && data.local[&id].0.len() == *bytes as usize =>
                            {
                                literal(data, &mut a, &mut sites, id, 0)
                            }
                            _ => return Err("invalid protected array reference return".into()),
                        }
                    } else if matches!(returns_abi, Returns::FormatRef(_)) {
                        let h = get(args[0])?;
                        match (returns_abi, h) {
                            (Returns::FormatRef(true), Home::Field(slot, false)) => {
                                a.plocal(10, slot);
                                a.pload(0, 10, 0);
                            }
                            (_, Home::FormatRef(_, false)) => format_address(&mut a, h, 0)?,
                            _ => return Err("escaping local format descriptor".into()),
                        }
                    } else if matches!(returns_abi, Returns::DescriptorCast) {
                        let h = get(args[0])?;
                        if h != get(inputs[0])? {
                            return Err("descriptor cast changed source".into());
                        }
                        match h {
                            Home::Part(slot) | Home::StrSlot(slot) | Home::Opaque(slot, false) => {
                                a.plocal(10, slot);
                                a.pload(0, 10, 0);
                            }
                            Home::Slice(v) | Home::Cursor(v) => {
                                thin_address(&mut a, Home::Slice(v), 0, 0)?
                            }
                            Home::PtrCursor(v) if v.offset.is_none() => {
                                a.plocal(10, v.root);
                                a.pload(0, 10, 0);
                            }
                            _ => return Err("invalid descriptor cast".into()),
                        }
                    } else if let Returns::NonNullStep(kind) = returns_abi {
                        let v = step_view(get(args[0])?, *kind)?;
                        let base = step_view(get(inputs[0])?, *kind)?;
                        if v.root != base.root || v.length != base.length {
                            return Err("NonNull step changed root".into());
                        }
                        v.position(&mut a, 2)?;
                        a.mov(12, 2);
                        match kind {
                            IterKind::Parts => part_offset(&mut a),
                            IterKind::Pointers => {
                                cursor_alignment(&mut a, 2, 8);
                                a.add(12, 2, 2);
                            }
                            _ => {}
                        }
                        a.plocal(10, v.root);
                        a.pload(0, 10, 0);
                        a.padd(0, 0, 12);
                    } else if matches!(returns_abi, Returns::DescriptorStep) {
                        let (Home::Cursor(v), Home::Cursor(base)) =
                            (get(args[0])?, get(inputs[0])?)
                        else {
                            return Err("invalid descriptor cursor".into());
                        };
                        if v.root != base.root || v.length != base.length {
                            return Err("descriptor step changed source".into());
                        }
                        v.position(&mut a, 2)?;
                        cursor_alignment(&mut a, 2, 16);
                        thin_address(&mut a, Home::Slice(v), 0, 0)?;
                    } else if matches!(returns_abi, Returns::PanicLocation) {
                        let Home::Opaque(slot, false) = get(args[0])? else {
                            return Err("missing panic location".into());
                        };
                        if !verified_loads.iter().any(|(inst, field)| {
                            *field == (0, 16, Scalar::Opaque) && raw_loads.get(inst) == Some(&slot)
                        }) {
                            return Err("unverified panic location".into());
                        }
                        a.plocal(10, slot);
                        a.pload(0, 10, 0);
                        a.movi(2, 1);
                    } else if matches!(returns_abi, Returns::CallerLocation) {
                        let Home::Location(slot) = get(args[0])? else {
                            return Err("expected tracked caller location".into());
                        };
                        a.plocal(10, slot);
                        a.pload(0, 10, 0);
                    } else if matches!(returns_abi, Returns::StrSlot) {
                        match get(args[0])? {
                            Home::StrSlot(slot) => {
                                a.plocal(10, slot);
                                a.pload(0, 10, 0);
                            }
                            Home::Cursor(v) => descriptor_address(&mut a, v, 0)?,
                            _ => return Err("missing protected string slot".into()),
                        }
                    } else if let Returns::ByteCursor(write) = returns_abi {
                        let Home::Slice(view) = get(args[0])? else {
                            return Err("byte cursor requires bounded view".into());
                        };
                        if *write && !view.mutable {
                            return Err("mutable byte cursor requires writable view".into());
                        }
                        byte_cursor(&mut a, view)?;
                    } else if matches!(returns_abi, Returns::CCopy) {
                        // Only the original writable destination can fulfill this contract.
                        let Home::Slice(view) = get(args[0])? else {
                            return Err("missing copy destination".into());
                        };
                        if !view.mutable
                            || view.offset.is_some()
                            || !copy_destinations.contains(&view.root)
                        {
                            return Err("invalid copy result alias".into());
                        }
                        a.plocal(10, view.root);
                        a.pload(0, 10, 0);
                    } else if matches!(returns_abi, Returns::Opaque { .. }) {
                        let h = match get(args[0])? {
                            value @ Home::Opaque(id, _) => {
                                provenance.backing(id).copied().unwrap_or(value)
                            }
                            value => value,
                        };
                        if h != get(inputs[0])? {
                            return Err("opaque NonNull changed authority".into());
                        }
                        match h {
                            Home::Opaque(slot, false) | Home::StrSlot(slot) => {
                                a.plocal(10, slot);
                                a.pload(0, 10, 0);
                            }
                            Home::Nested(_, bits, false) => nested_address(&mut a, h, 0, bits)?,
                            Home::Input(_, _, 0) | Home::Mutable(_, _, 0)
                                if records.contains(h) =>
                            {
                                result_address(&mut a, h, 0)?
                            }
                            _ => return Err("missing protected NonNull backing".into()),
                        }
                    } else if let Returns::NonNull { from, borrow, .. } = returns_abi {
                        let h = get(args[0])?;
                        if h != get(inputs[0])? {
                            return Err("NonNull transform changed authority".into());
                        }
                        send_raw(&mut a, h, from.or(*borrow).unwrap_or(false), 0)?;
                    } else if let Returns::ThinCast(_, write)
                    | Returns::WithMetadata(_, write)
                    | Returns::RawStep(_, write) = returns_abi
                    {
                        let h = get(args[0])?;
                        let (Home::Raw(v), Home::Raw(base)) = (h, get(inputs[0])?) else {
                            return Err("invalid raw transform result".into());
                        };
                        if v.root != base.root
                            || v.length != base.length
                            || (matches!(
                                returns_abi,
                                Returns::ThinCast(..) | Returns::WithMetadata(..)
                            ) && v.offset != base.offset)
                        {
                            return Err("raw transform changed the original authority".into());
                        }
                        send_raw(&mut a, h, *write, 0)?;
                    } else if let Returns::Projection(n, write, lane) = returns_abi {
                        let h = get(args[0])?;
                        let source = get(inputs[*lane])?;
                        match (source, h) {
                            (Home::Slice(base), Home::Slice(v))
                                if base.root == v.root
                                    && base.length == v.length
                                    && (!*write || (base.mutable && v.mutable)) =>
                            {
                                thin_address(&mut a, h, 0, *n)?;
                            }
                            (Home::Input(_, size, 0) | Home::Mutable(_, size, 0), _)
                                if h == source
                                    && size == *n
                                    && !records.contains(h)
                                    && (!*write || matches!(h, Home::Mutable(..))) =>
                            {
                                result_address(&mut a, h, 0)?;
                            }
                            _ => return Err("invalid borrowed pointer projection".into()),
                        }
                    } else if let Returns::SelectedPointer(n, write) = returns_abi {
                        let Home::Thin(slot, width, writable) = get(args[0])? else {
                            return Err("unprotected pointer selection".into());
                        };
                        if *n != width || *write != writable {
                            return Err("mismatched pointer selection".into());
                        }
                        a.plocal(10, slot);
                        a.pload(0, 10, 0);
                    } else if matches!(returns_abi, Returns::TaggedPointer | Returns::TaggedPair) {
                        let absent = data.null_first_pointer
                            && matches!(get(args[0])?, Home::Scalar(id)
                                if sentinel(args[0], 0) || records.null_constants.contains(&id));
                        for (&arg, reg) in args.iter().zip([0, 2]) {
                            if absent {
                                a.movi(reg, 0);
                                a.movi(reg + 1, 0);
                                continue;
                            }
                            match get(arg)? {
                                h @ Home::Input(_, 8, 0) if data.option_cell_ref && h == get(inputs[0])? => {
                                    let off = records.compact_tag(h).ok_or("missing optional cell tag")?;
                                    result_address(&mut a, h, reg)?;
                                    a.movi(12, off);
                                    a.padd(reg, reg, 12);
                                }
                                h @ Home::Input(_, _, 0)
                                    if records.contains(h)
                                        && data.raw_aliases.iter().any(|&index| {
                                            inputs.get(index).is_some_and(|&v| get(v) == Ok(h))
                                        }) =>
                                {
                                    result_address(&mut a, h, reg)?
                                }
                                h @ (Home::Input(_, _, 0) | Home::Mutable(_, _, 0))
                                    if data.return_receiver && get(inputs[0])? == h =>
                                {
                                    result_address(&mut a, h, reg)?
                                }
                                h @ (Home::Input(..) | Home::Mutable(..))
                                    if data.record_borrow.is_some_and(|(layout, write)| {
                                        (!write || matches!(h, Home::Mutable(..)))
                                            && records.shared_base(h, layout, data)
                                    }) =>
                                {
                                    result_address(&mut a, h, reg)?
                                }
                                h @ Home::Raw(_)
                                    if data.nonnull_return
                                        || (data.wrapped_nonnull && get(inputs[0])? == h) =>
                                {
                                    thin_address(&mut a, h, reg, 0)?
                                }
                                // An erased closure result cannot prove that a shared
                                // reference will stay shared in its environment.
                                h @ Home::Raw(View { mutable: true, .. })
                                    if matches!(returns_abi, Returns::TaggedPointer)
                                        || (matches!(returns_abi,Returns::TaggedPair) && reg==2 && !data.pair_writers.is_empty()) =>
                                {
                                    thin_address(&mut a, h, reg, 0)?
                                }
                                Home::Opaque(slot, false) | Home::Thin(slot, _, _) => {
                                    a.plocal(10, slot);
                                    a.pload(reg, 10, 0);
                                }
                                Home::Scalar(id)
                                    if sentinel(arg, 0) || records.null_constants.contains(&id) =>
                                {
                                    a.movi(reg, 0);
                                    a.movi(reg + 1, 0);
                                }
                                _ => return Err("unprotected thin pointer return".into()),
                            }
                        }
                    } else if let Returns::Thin(n) = returns_abi {
                        let h = get(args[0])?;
                        match h {
                            Home::Input(..) | Home::Mutable(..)
                                if *n == 0
                                    && data.record_borrow.is_some_and(|(layout, write)| {
                                        (!write || matches!(h, Home::Mutable(..)))
                                            && records.shared_base(h, layout, data)
                                    }) =>
                            {
                                result_address(&mut a, h, 0)?;
                            }
                            Home::Opaque(slot, false) if *n == 0 => {
                                a.plocal(10, slot);
                                a.pload(0, 10, 0);
                            }
                            // A shared aggregate (including MaybeUninit<T>)
                            // can expose its own base without reading any bytes.
                            Home::Input(_, size, 0)
                                if size == *n
                                    && !records.contains(h)
                                    && matches!(params, [Some(Scalar::Aggregate(bytes))] if *bytes == size)
                                    && get(inputs[0])? == h =>
                            {
                                result_address(&mut a, h, 0)?;
                            }
                            Home::Raw(_) | Home::Thin(..) | Home::Ref(..) | Home::Slice(_) => {
                                raw_address(&mut a, h, 0, *n)?;
                            }
                            Home::Scalar(_) if sentinel(args[0], 0) => {
                                a.movi(0, 0);
                                a.movi(1, 0);
                            }
                            _ => return Err("unprotected thin pointer return".into()),
                        }
                    } else if let Returns::MaybeIter(kind) = returns_abi {
                        send_maybe_iter(&mut a, get(args[0])?, get(args[1])?, 0, None, *kind)?;
                    } else if let Returns::Iter(kind) = returns_abi {
                        send_iter(&mut a, get(args[0])?, get(args[1])?, 0, None, *kind)?;
                    } else if let Returns::Tail(header, width, write) = returns_abi {
                        let source = get(args[0])?;
                        let len = get(args[1])?;
                        if !matches(args[0], 64)
                            || !matches(args[1], 64)
                            || records.contains(source)
                        {
                            return Err("invalid slice tail result".into());
                        }
                        send_tail_view(
                            &mut a, &mut next, source, len, 0, *header, *width, *write, true,
                        )?;
                        load(&mut a, len, 2)?;
                        a.mov(12, 2);
                        tail_bytes(&mut a, *header, *width);
                        a.padd(8, 0, 12);
                    } else if matches!(returns_abi, Returns::StrSlots) {
                        let Home::Cursor(v) = get(args[0])? else {
                            return Err("missing protected string table".into());
                        };
                        if cursor_width.is_some() || !matches(args[0], 64) || !matches(args[1], 64)
                        {
                            return Err("invalid string table return".into());
                        }
                        let len = get(args[1])?;
                        v.position(&mut a, 8)?;
                        cursor_alignment(&mut a, 8, 16);
                        v.address(&mut a, 0, len, 16)?;
                        load(&mut a, len, 2)?;
                        check_span(&mut a, 0, 16);
                    } else if let Returns::NonNullSlice(width) = returns_abi {
                        let h = get(args[0])?;
                        let len = get(args[1])?;
                        if h != get(inputs[0])? || len != get(inputs[1])? {
                            return Err("NonNull slice changed data or metadata".into());
                        }
                        if let Home::PtrCursor(v) = h {
                            a.plocal(10, v.root);
                            a.pload(0, 10, 0);
                            load(&mut a, len, 2)?;
                            check_span(&mut a, 0, 16);
                        } else {
                            let (Home::Slice(v) | Home::Cursor(v)) = h else {
                                return Err("missing NonNull slice".into());
                            };
                            v.address(&mut a, 0, len, *width)?;
                            load(&mut a, len, 2)?;
                            check_span(&mut a, 0, *width);
                        }
                    } else if let Returns::Slice(width, mutable, align) = returns_abi {
                        if !matches(args[0], 64) || !matches(args[1], 64) {
                            return Err("invalid slice result".into());
                        }
                        let len = get(args[1])?;
                        let source = get(args[0])?;
                        let direct = || {
                            let load = d.value_def(d.resolve_aliases(args[0])).inst()?;
                            let D::Load { arg, offset, .. } = d.insts[load] else { return None };
                            let at = i32::from(offset);
                            if inputs.first() != Some(&d.resolve_aliases(arg))
                                || !data.shared_byte_returns.contains(&(at as u32))
                            {
                                return None;
                            }
                            let count = paired_length(load, at)?;
                            (d.resolve_aliases(args[1]) == d.first_result(count)
                                && f.layout.next_inst(count) == Some(i)).then_some(())
                        };
                        let source = if !data.shared_byte_returns.is_empty() && direct().is_some() {
                            records.byte_view(&mut a, source)?
                        } else {
                            source
                        };
                        match source {
                            Home::Scalar(_)
                                if align.is_some_and(|align| empty_slice(args, align)) =>
                            {
                                anchor(&mut a, &mut sites)?;
                            }
                            Home::Raw(view) | Home::Slice(view) if !*mutable || view.mutable => {
                                view.address(&mut a, 0, len, *width)?
                            }
                            Home::Input(..) | Home::Mutable(..) | Home::Ref(..)
                                if !records.contains(source) =>
                            {
                                aggregate_slice(&mut a, source, len, *width, 0, *mutable)?;
                            }
                            // with_metadata_of takes only the count from the
                            // second view. check_span validates the data pair.
                            h @ Home::Thin(_, n, write) if !*mutable || write => {
                                thin_address(&mut a, h, 0, n)?
                            }
                            Home::Data(id) | Home::Fields(id)
                                if !*mutable && data.local[&id].1.is_none() =>
                            {
                                literal(data, &mut a, &mut sites, id, 0)
                            }
                            _ if *mutable => {
                                return Err("mutable slice return requires writable view".into());
                            }
                            _ => return Err("unprotected or mismatched slice return".into()),
                        }
                        load(&mut a, len, 2)?;
                        check_span(&mut a, 0, *width);
                    } else if matches!(result, [Scalar::Int(128, _) | Scalar::Float(128)]) {
                        if !result[0].matches(d.value_type(args[0])) {
                            return Err("invalid wide result".into());
                        }
                        load_wide(&mut a, get(args[0])?, 0)?;
                    } else {
                        for (r, (&v, lane)) in args.iter().zip(result).enumerate() {
                            let (bits, signed) = lane.word();
                            if !lane.matches(d.value_type(v)) {
                                return Err("return width mismatch".into());
                            }
                            let h = get(v)?;
                            if address_return
                                && matches!(h, Home::Thin(..) | Home::Opaque(_,false))
                                && result.len() == 1
                                && bits == 64
                            {
                                // Private Rust PAL address query. Require an explicit success
                                // marker. An unimplemented service must not look like null.
                                let (Home::Thin(slot, ..) | Home::Opaque(slot, false)) = h else { unreachable!() };
                                query_base(&mut a, slot);
                            } else {
                                load(&mut a, h, r as u8)?;
                                extend(&mut a, r as u8, bits, signed);
                            }
                        }
                    }
                    returns.push(a.here());
                    a.bcc(Cond::Al, 0);
                    break;
                }
        D::Load {opcode: O::Load, arg, offset, flags}
            if flags.notrap() && d.value_type(d.first_result(i)).is_int()
            && matches!(get(arg)?, Home::Thin(slot,0,false) if shared_origins.get(&slot).is_some_and(|&(key,_,base)| {
                base.checked_add_signed(i32::from(offset)).is_some_and(|at|data.scalar_fields.contains(&(key,at,d.value_type(d.first_result(i)).bytes())))
            })) =>
        {
            thin_address(&mut a,get(arg)?,0,0)?;
            alu::constant(&mut a,12,i64::from(i32::from(offset)));
            a.padd(8,0,12);
            a.pread(0,8,d.value_type(d.first_result(i)).bytes() as u64);
        }
        D::Load {opcode: O::Load, arg, offset, flags}
            if flags.notrap() && matches(d.first_result(i), 16)
            && !data.leaf_lengths.is_empty()
            && source(arg).is_some_and(|call| {
                let D::Call { func_ref, .. } = d.insts[call] else {return false};
                let ExternalName::User(k) = d.ext_funcs[func_ref].name else {return false};
                data.leaf_lengths.get(&f.params.user_named_funcs()[k].index) == Some(&i32::from(offset))
                    && matches!(get(arg), Ok(Home::Thin(slot,0,false)) if returned.get(&call)==Some(&slot))
            }) =>
        {
            thin_address(&mut a, get(arg)?, 0, 0)?;
            alu::constant(&mut a, 12, i64::from(i32::from(offset)));
            a.padd(8, 0, 12);
            a.pread(0, 8, 2);
        }
                op => return Err(format!("unsupported call-path opcode {}", op.opcode())),
            }
            let value = d.first_result(i);
            if !matches!(
                d.value_type(value),
                types::I8
                    | types::I16
                    | types::I32
                    | types::I64
                    | types::F16
                    | types::F32
                    | types::F64
            ) {
                return Err("unsupported call value".into());
            }
            let h = save(&mut a, &mut next, 0);
            if d.value_type(value) == types::I64 && sentinel(value, 0) {
                if let Home::Scalar(id) = h {
                    records.null_constants.insert(id);
                }
            }
            homes.insert(value, h);
        }
        records.boundary()?;
        if recycle {
            // Bitcasts, iconcat and isplit may alias another value. Only
            // return a slot once its last live name is gone.
            let mut dead = std::collections::BTreeSet::new();
            for i in f.layout.block_insts(block) {
                for v in d.inst_results(i) {
                    if !live_out.contains(v) {
                        if matches!(homes.get(v), Some(Home::Opaque(_, false)))
                            && join_sources.contains(v)
                        {
                            continue;
                        }
                        match homes.remove(v) {
                            Some(Home::Scalar(x)) => {
                                dead.insert(x);
                            }
                            Some(Home::Wide(x, y)) => dead.extend([x, y]),
                            _ => {}
                        }
                    }
                }
            }
            // A symbolic stack store can outlive every SSA name for
            // its value. Also pin stack versions on other outgoing paths,
            // stable merge slots and address-taken cells.
            for h in homes
                .values()
                .chain(stack.values())
                .chain(stacks.values().flat_map(|s| s.values()))
                .chain(merged.values())
                .chain(cells.values())
            {
                match *h {
                    Home::NegCursor(_, Some(slot)) => {
                        dead.remove(&slot);
                    }
                    Home::Variant(_, flag, number) => {
                        dead.remove(&flag);
                        dead.remove(&number);
                    }
                    Home::RawPayload(_, p, ..) => {
                        dead.remove(&p);
                    }
                    Home::NullableView(v, p) | Home::MaybeCursor(v, p, _) => {
                        dead.remove(&v.length);
                        dead.remove(&p);
                    }
                    Home::Indexed { displacement, .. } => {
                        dead.remove(&displacement);
                    }
                    Home::Raw(v)
                    | Home::Slice(v)
                    | Home::PtrCursor(v)
                    | Home::PartCursor(v)
                    | Home::Cursor(v) => {
                        dead.remove(&v.length);
                        if let Some(x) = v.offset {
                            dead.remove(&x);
                        }
                    }
                    Home::Scalar(x) | Home::Cell(x, _) => {
                        dead.remove(&x);
                    }
                    Home::Wide(x, y) => {
                        dead.remove(&x);
                        dead.remove(&y);
                    }
                    _ => {}
                }
            }
            next.free.extend(dead);
        }
        numeric_exits.insert(block, std::mem::take(&mut records.numeric_copies));
        stacks.insert(block, stack);
    }
    for (pred, key, h) in back_edges {
        if stacks.get(&pred).and_then(|s| s.get(&key)) != Some(&h) {
            return Err("inconsistent stack field on loop back edge".into());
        }
    }
    for (site, target) in jumps {
        patch(&mut a, site, Cond::Al, labels[&target])?;
    }
    if returns.is_empty() && !trapped {
        return Err("no scalar return".into());
    }
    if returns_abi.tag() != 1 {
        return_tags.insert(name, returns_abi.tag());
    }
    // This includes back edges that were not yet known at join entry.
    for (v, sources) in &carriers {
        if matches!(homes.get(v), Some(Home::Opaque(_, false)))
            && sources
                .iter()
                .any(|x| homes.get(x).is_some_and(|&h| provenance.local_origin(h)))
        {
            return Err("escaping local pointer at join".into());
        }
    }
    // Protected frame manifests require this structural exit even
    // when every reachable path terminates in a trap.
    let exit = a.here();
    for site in returns {
        patch(&mut a, site, Cond::Al, exit)?;
    }
    a.punframe();
    a.ret();
    // Preserve the established layout when it fits. At high pressure
    // compact scalar homes after branch offsets and edge moves are final.
    let mut pointers = pointer_count.max(1) as usize;
    let mut scalars = next.count as usize;
    if scalars + pointers + storage.iter().sum::<usize>() / 16 > 255 {
        scalars = spill::compact(a.words_mut(), next.pointers as usize, scalars)?;
    }
    if scalars + pointers + storage.iter().sum::<usize>() / 16 > 255 {
        let mut record_classes = BTreeMap::new();
        let candidates = buffers
            .iter()
            .filter_map(|(&slot, &h)| match h {
                Home::Buffer(id, _, 0) if records.iterator(h).is_none() => {
                    let index = id as usize - pointers - 1;
                    if records.contains(h) {
                        let layout = records.layouts.get(&id)?;
                        if layout.physical() as usize != storage[index] {
                            return None;
                        }
                        record_classes.insert(index, layout.clone());
                    }
                    Some((slot, index))
                }
                _ => None,
            })
            .collect();
        let map = spill::aggregates(
            f,
            &cfg,
            imports,
            &candidates,
            storage.len(),
            &record_classes,
        );
        pointers = spill::protected(
            a.words_mut(),
            pointers,
            &mut storage,
            &map,
            &mut packet_sites,
        )?;
    }
    let object = super::super::typed_with_refs(
        &a.to_bytes(),
        &Frame::with_storage(scalars, pointers, &storage)?,
        name,
        &calls,
        &export,
        |symbol| &signatures[symbol],
        |symbol| return_tags.get(symbol).copied().unwrap_or(1),
        &references,
    )?;
    if !tc_calls && sites.is_empty() && !return_tags.is_empty() {
        anka::anka64::ankald_bridge::validate_data(&object)?;
    }
    // Use the ordinary direct call path to preserve the two tagged
    // fields for Box::drop. Full drop glue would drop the moved value.
    if let Some(id) = data.once_cleanup {
        let (cleanup, _, ret, _) = imports.get(&id).ok_or("missing FnOnce cleanup")?;
        if !matches!((fixed_sites.as_slice(), calls.as_slice()),
            ([(dispatch, _)], [(target, site)]) if dispatch < site && *target == cleanup && ret.tag() == 3)
        {
            return Err("expected FnOnce dispatch followed by Box::drop".into());
        }
    }
    if data.local_key.is_some() && !matches!(key_value, Some((_, _, 4))) {
        return Err("incomplete LocalKey dispatch".into());
    }
    if !fixed_sites.is_empty() {
        if data.take_box || formatter_site.is_some() {
            return Err("mixed field method dispatch".into());
        }
        return data::attach_methods(
            object,
            data,
            &sites,
            Some(&packet_sites),
            &fixed_sites,
            &writers,
        );
    }
    if data.take_box {
        let sig = [Returns::TraitObject(true).tag(), 1001];
        return data::attach_method(
            object,
            data,
            &sites,
            Some(&packet_sites),
            Some((take_site.ok_or("missing take_box")?, &sig)),
            &writers,
        );
    }
    data::attach_writer(
        object,
        data,
        &sites,
        tc_calls.then_some(&packet_sites),
        formatter_site,
        &writers,
    )
}

// Validate the one-past address without reading a single element. A
// dangling empty or ZST base need only survive the tagged move.
fn guard_allocation(a: &mut Asm64, base: u8, count: u8, width: u64) {
    if width == 0 {
        return;
    }
    alu::constant(a, 12, (i64::MAX as u64 / width) as i64);
    a.cmp(count, 12);
    guard_view(a, Cond::Ule);
    alu::constant(a, 12, width as i64);
    a.mul(12, count, 12);
    a.cmpi(count, 0);
    a.bcc(Cond::Eq, 2);
    a.padd(8, base, 12);
}

impl super::Data {
    // Box and its raw pair share R0:R1 + R2. RawVec reverses the
    // logical field order but TC144 still puts the pointer first.
    pub fn raw_parts(
        name: &str,
        params: &[Option<Scalar>],
        result: &Returns,
        width: Option<u64>,
    ) -> Result<Vec<u8>, String> {
        let rec = record::Layout::from(result);
        let (tags, regs, _) = layout(params, false, rec.is_some(), result)?;
        let mut a = Asm64::new();
        a.pframe(0);
        match (width, regs.as_slice(), rec) {
            (None, [0, 2], None) => {}
            (Some(width), [0, 2], None) => {
                guard_allocation(&mut a, 0, 2, width);
                if width == 0 {
                    a.movi(2, 0)
                }
            }
            (Some(width), [2, 4, 5], Some(rec)) => {
                a.cmp(4, 5);
                guard_view(&mut a, Cond::Ule);
                guard_allocation(&mut a, 2, 5, width);
                if width == 0 {
                    a.movi(5, 0)
                }
                a.pstore(2, 0, rec.tagged(8) as i32);
                a.pwrite(5, 0, 8);
                a.movi(12, 16);
                a.padd(8, 0, 12);
                a.pwrite(4, 8, 8);
            }
            _ => return Err("invalid raw parts signature".into()),
        }
        a.punframe();
        a.ret();
        let obj = typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            name,
            &[],
            &tags,
            |_| &[],
            |_| result.tag(),
        )?;
        if std::env::var("ANKA_TC144").as_deref() == Ok("1") {
            data::tc144(obj)
        } else {
            Ok(obj)
        }
    }
}

impl super::Data {
    // Shared Global constructors. TC144 passes an indirect Vec result
    // first, whereas a RawVec returns the tagged base in R0 and cap in R2.
    pub fn allocate_vec(
        name: &str,
        params: &[Option<Scalar>],
        result: &Returns,
        elem: super::VecLayout,
        tc144: bool,
    ) -> Result<Vec<u8>, String> {
        let rec = record::Layout::from(result);
        let (tags, regs, _) = layout(params, false, rec.is_some(), result)?;
        let mut a = Asm64::new();
        a.pframe(0);
        if let Some(ref r) = rec {
            a.movi(12, r.physical() as i32);
            a.padd(8, 0, 12);
            a.pmov(6, 0);
        }
        // R6 is the descriptor, R8 the borrowed base, R10 the capacity.
        use super::VecLayout;
        let copy = match params {
            [] => {
                a.movi(10, 0);
                false
            }
            [Some(Scalar::Int(64, false))] => {
                a.mov(10, regs[0]);
                false
            }
            [Some(Scalar::SliceArg(_, _, false))] => {
                a.mov(10, 4);
                true
            }
            [Some(Scalar::Closure(_, Some(false)))] => {
                let r = rec.as_ref().ok_or("missing clone layout")?;
                a.pload(0, 2, r.tagged(8) as i32);
                a.pread(4, 2, 8);
                a.movi(12, 16);
                a.padd(2, 2, 12);
                a.pread(10, 2, 8);
                a.cmp(10, 4);
                guard_view(&mut a, Cond::Ule);
                a.pmov(2, 0);
                true
            }
            [
                Some(Scalar::Int(64, false)),
                Some(Scalar::Int(64, false)),
                Some(Scalar::Int(64, false)),
            ] if rec.is_none() => {
                a.mov(10, 0);
                false
            }
            _ => return Err("invalid collection constructor".into()),
        };
        // R4 is the stride and R5 the allocation alignment. Keep
        // the borrowed base in R2 until the last constant is built.
        match elem {
            VecLayout::Fixed { width, align } => {
                alu::constant(&mut a, 4, width.into());
                a.movi(5, align as i32);
            }
            VecLayout::Erased { size_first } => {
                a.mov(4, if size_first { 1 } else { 2 });
                a.mov(5, if size_first { 2 } else { 1 });
            }
            VecLayout::Empty => {
                a.movi(4, 0);
                a.movi(5, 1);
            }
        }
        // The stored capacity of a ZST buffer is always zero.
        a.cmpi(4, 0);
        a.bcc(Cond::Ne, 2);
        a.movi(10, 0);
        let mut data = Self::default();
        data.local.insert(0, (vec![0; 16], None, false));
        let mut sites = vec![];
        a.cmpi(10, 0);
        let nonempty = a.here();
        a.bcc(Cond::Ne, 0);
        // Return an immutable one-past token independent of the source
        // lifetime. Anka returns no pointer at all for malloc(0).
        literal(&data, &mut a, &mut sites, 0, 0);
        a.movi(12, 16);
        a.padd(0, 0, 12);
        let empty = a.here();
        a.bcc(Cond::Al, 0);
        let start = a.here();
        patch(&mut a, nonempty, Cond::Ne, start)?;
        alu::constant(&mut a, 12, i64::MAX);
        a.udiv(12, 12, 4);
        a.cmp(10, 12);
        guard_view(&mut a, Cond::Ule);
        a.mul(11, 10, 4);
        // Materializing a large constant uses R9 and R11. Preserve
        // the source in R2 until after the checked multiply.
        if copy {
            a.padd(8, 2, 11);
            a.pmov(8, 2);
        }
        a.movi(0, anka::anka64::os::SYS_ALLOC_LAYOUT as i32);
        a.mov(1, 11);
        for r in 2..5 {
            a.movi(r, 0);
        }
        a.trap(0);
        a.cmpi(2, 0);
        guard_view(&mut a, Cond::Eq);
        a.padd(2, 0, 11);
        if copy {
            // The new allocation cannot overlap the live source. Keep
            // both the original base and the descriptor across the loop.
            a.pmov(2, 0);
            a.pmov(4, 8);
            a.pmov(8, 6);
            a.pmov(6, 2);
            a.mov(1, 11);
            copy_bytes(&mut a);
            a.pmov(0, 2);
            a.pmov(6, 8);
        }
        let finish = a.here();
        patch(&mut a, empty, Cond::Al, finish)?;
        if let Some(r) = rec {
            a.pstore(0, 6, r.tagged(8) as i32);
            a.pwrite(10, 6, 8);
            a.movi(12, 16);
            a.padd(6, 6, 12);
            if !copy {
                a.movi(10, 0)
            }
            a.pwrite(10, 6, 8);
        } else {
            a.mov(2, 10)
        }
        a.punframe();
        a.ret();
        let obj = typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            name,
            &[],
            &tags,
            |_| &[],
            |_| result.tag(),
        )?;
        let packets = BTreeMap::new();
        data::attach(obj, &data, &sites, tc144.then_some(&packets), None)
    }
}
