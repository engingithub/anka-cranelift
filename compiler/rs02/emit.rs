//! Encode a Wasmtime scalar plan as a typed Anka64 AOM.
use super::{Frame, typed_module};
use anka::anka64::isa::{Asm64, Cond};
use cranelift_codegen::{
    ir::Function,
    isa::riscv64::anka::scalar::{Op, Word, lower},
};

// One scalar occupies one AOM word. Rust signedness is absent from CLIF.
// The caller supplies canonical arguments. Canonicalize results even when
// the last Rust conversion (e.g. i8 as u8) generated no instruction.
fn extend(a: &mut Asm64, r: u8, bits: u32, signed: bool) {
    if bits == 64 {
        return;
    }
    a.movi(11, (64 - bits) as i32);
    a.shl(r, r, 11);
    if signed {
        a.asr(r, r, 11);
    } else {
        a.shr(r, r, 11);
    }
}

fn materialize(mut w: Word, ops: &[(Word, Op)], result: (u32, bool)) -> Result<Asm64, String> {
    let mut a = Asm64::new();
    let mut chain = Vec::new();
    while let Word::Derived(i) = w {
        let (source, op) = &ops[i];
        chain.push(op);
        w = *source;
    }
    // Preserve all argument lanes until the last shift count is read.
    let dst = if chain.is_empty() { 0 } else { 8 };
    match w {
        Word::Literal(n) => calls::alu::constant(&mut a, dst, n),
        Word::Lane(r) if r == dst => (),
        Word::Lane(r) if dst == 0 => {
            a.plocal(10, 0);
            a.pwrite(r, 10, 8);
            a.pread(0, 10, 8);
        }
        Word::Lane(r) => a.mov(dst, r),
        Word::Derived(_) => unreachable!(),
    }
    for op in chain.into_iter().rev() {
        match *op {
            Op::Extend(bits, signed) => extend(&mut a, dst, bits, signed),
            Op::Rotate(bits, count, left) => {
                extend(&mut a, dst, bits, false);
                a.movi(10, bits as i32 - 1);
                match count {
                    Word::Lane(r) => a.and(9, r, 10),
                    Word::Literal(n) => a.movi(9, (n as u32 % bits) as i32),
                    _ => return Err("computed rotation count".into()),
                }
                a.movi(10, bits as i32);
                a.sub(10, 10, 9);
                let (l, r) = if left { (9, 10) } else { (10, 9) };
                a.shl(11, dst, l);
                a.shr(dst, dst, r);
                a.or(dst, dst, 11);
            }
        }
    }
    if dst != 0 {
        a.mov(0, dst);
    }
    extend(&mut a, 0, result.0, result.1);
    Ok(a)
}

#[path = "calls.rs"]
mod calls;
pub(crate) use calls::data::tc144;
#[cfg(test)]
pub(crate) use calls::{
    data::{attach, attach_method, attach_writer},
    iterator_hint_probe, pad_adapter, parent_probe, pivot_probe, prefix_probe,
    parts::emit as emit_parts,
    source, waker,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum IterKind {
    Plain(u32),
    Mutable(u32),
    Pointers,
    Parts,
    Descriptors,
}
impl IterKind {
    pub fn stride(self) -> u32 {
        match self {
            Self::Plain(n) | Self::Mutable(n) => n,
            Self::Pointers => 8,
            Self::Parts => 24,
            Self::Descriptors => 16,
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
pub enum WakeOp {
    New,
    Table,
    Clone,
    Wake,
    Drop,
    Shim,
    AsRef,
}
#[derive(Clone, Copy, PartialEq)]
pub enum SourceOp {
    Next,
    SizeHint,
    AndThen,
    IsSome,
    Dispatch,
}
#[derive(Clone, Copy, PartialEq)]
pub enum PartOp {
    Distance,
    Advance,
    CastConst,
    Uninit,
    New,
    CloneFormatted,
    Assume,
    Offset,
    Prefix,
    Range,
    RangeTo,
    Digits { exp: bool },
    Float { exp: bool, exact: bool },
    Common { exp: bool, exact: bool },
}
#[derive(Clone, Copy, PartialEq)]
pub enum Scalar {
    // Embedded opaque search state is forwarded by protected reference only.
    OpaqueField(u32),
    Int(u32, bool),
    Float(u32),
    BytePointer,
    // Logical bit width of an aggregate in a rounded integer register.
    Packed(u32),
    Owned(u32),
    Iter(IterKind),
    // Overlapping Result payloads have one always-live tagged base.
    // Keep the coincident scalar word separate from its out-of-line cell.
    UnionData,
    IterTag, // explicit outer Option around an already nullable iterator
    // Optional cursor, optionally guarded by an outer (offset, niche).
    MaybeIter(IterKind, Option<(u32, i16)>),
    Nested(u32),
    ResultView(bool),
    CountedIter(u32, u32, IterKind, bool), // size, iterator offset, element layout, exclusive receiver
    OptionPtr,                             // tagged pointer in a direct-tag indexed option
    IterPair(u32, [(u32, IterKind); 2], bool),
    IterGroup(u32, bool), // interned record layout, exclusive receiver
    WideIter,
    FlaggedIter, // exclusive byte iterator with a stop flag and zero-sized predicate
    // Shared reference to a counted, protected slice descriptor.
    FormatRef, // shared &fmt::Arguments, one protected descriptor
    SliceRef(u32),
    SliceReceiver(u32),
    NestedAggregate(u32),
    MaybeSlice(u32),
    SlicePair(u32, u32),
    Zst(u32, bool),
    NullableMutView,
    NullableSharedView,
    StrPresence,
    PtrSlots, // shared table of protected thin pointers
    StrSlots,
    Cursor(u32),
    PartPosition, // element index within a shared Part table
    Thin(u32, bool),
    Closure(u32, Option<bool>), // field map, borrowed mutability (None for owned)
    OwnedRecord(u32),
    Typed(u32),               // index into this function’s protected record layouts
    Part,                     // shared formatting part
    Opaque,                   // one non-byte-addressable protected object
    NonNull,                  // tagged root, byte position, limit, dynamic write permission
    VariantWord(u8),          // Result payload, protected pair plus an independent integer
    TaggedRaw(u8, u32, bool), // active discriminant, pointee bytes, writable
    Optional(u32, bool),
    // Direct Rust slice reference: stride, ABI alignment, writable.
    SliceArg(u32, u32, bool),
    RawSlice(u32),
    MutSlice(u32),
    SharedTail(u32, u32),
    MutTail(u32, u32),
    Template(bool), // true for the null niche of Option<fmt::Arguments>
    Tail,
    Vector(u32),
    DynData(bool),
    VTable,
    // Logical size, formatter offset, byte-field mask and optional word offset.
    Builder(u32, u32, u32, Option<u32>),
    Formatter,
    SharedFormatter(u32, u32), // options offset and logical size
    StrSlot,                   // opaque pointer to a shared str descriptor
    Iterator(IterKind),
    MutAggregate(u32),
    Aggregate(u32),
    Ref { bits: u32, mutable: bool },
}
// RawVecInner receives Layout as two scalar words. Preserve the
// compiler's field order even if it differs from declaration order.
pub enum VecLayout {
    Fixed { width: u32, align: u32 },
    Erased { size_first: bool },
    Empty,
}

#[cfg(test)]
#[test]
fn link_rs02_clif_input_plan() {
    let ptr = Some(Scalar::Opaque);
    let word = Some(Scalar::Int(64, false));
    let wide = Some(Scalar::Int(128, false));
    let params = [None, ptr, word, wide, Some(Scalar::NonNull)];
    let starts = |leading| {
        Scalar::clif_inputs(&params, leading)
            .map(|(i, _)| i)
            .collect::<Vec<_>>()
    };
    assert_eq!(starts(1), [1, 3, 4, 5, 6]);
    assert_eq!(Scalar::clif_count(&params), 6);
    let plan = Scalar::rust_inputs(&params, [0, 2, 0, 2, 1, 1].into_iter())
        .map(|(arg, start, _)| (arg, start))
        .collect::<Vec<_>>();
    assert_eq!(plan, [(1, 0), (3, 2), (4, 4), (5, 5)]);
    assert_eq!(Scalar::rust_inputs(&params, [1, 1].into_iter()).count(), 0);
    assert_eq!(Scalar::rust_inputs(&[ptr], [2].into_iter()).count(), 0);
    assert_eq!(
        Scalar::rust_inputs(&[ptr, None], [2].into_iter()).count(),
        0
    );
}

impl Scalar {
    fn clif_count(params: &[Option<Self>]) -> usize {
        params.iter().map(Self::clif_width).sum()
    }

    fn clif_width(param: &Option<Self>) -> usize {
        1 + usize::from(calls::stride(param).is_some())
    }

    /// First CLIF input of each ABI descriptor. A slice has two inputs,
    /// but a protected pointer or i128 has one even if TC144 uses several
    /// registers. Split descriptors (Template and Tail) each own one.
    /// The caller supplies the number of leading hidden inputs.
    pub fn clif_inputs(
        params: &[Option<Self>],
        leading: usize,
    ) -> impl Iterator<Item = (usize, &Option<Self>)> {
        params.iter().scan(leading, |next, param| {
            let start = *next;
            *next += Self::clif_width(param);
            Some((start, param))
        })
    }

    pub const VEC_FIELDS: [(u32, Self); 3] = [
        (0, Self::Int(64, false)),
        (8, Self::Opaque),
        (16, Self::Int(64, false)),
    ];

    /// Join Rust argument widths to CLIF descriptor boundaries. An
    /// ignored argument consumes nothing. A pair consumes one two-input
    /// descriptor or two scalars. Stop at the first inconsistent boundary.
    pub fn rust_inputs<'a>(
        params: &'a [Option<Self>],
        widths: impl Iterator<Item = usize> + 'a,
    ) -> impl Iterator<Item = (usize, usize, Option<Self>)> + 'a {
        let mut descriptors = Self::clif_inputs(params, 0);
        widths
            .enumerate()
            .filter(|&(_, n)| n != 0)
            .map_while(move |(arg, width)| {
                let (start, lane) = descriptors.next()?;
                match (width, Self::clif_width(lane)) {
                    (1, 1) | (2, 2) => {}
                    (2, 1) if Self::clif_width(descriptors.next()?.1) == 1 => {}
                    _ => return None,
                }
                Some((arg, start, *lane))
            })
            .fuse()
    }

    pub fn format_receiver(&self) -> bool {
        matches!(
            self,
            Self::Ref { mutable: false, .. }
                | Self::Typed(_)
                | Self::Opaque
                | Self::Zst(_, false)
                | Self::Aggregate(_)
                | Self::Nested(_)
                | Self::FormatRef
                | Self::SliceRef(_)
                | Self::SlicePair(..)
                | Self::IterGroup(_, false)
        )
    }

    pub const PANIC_FIELDS: [(u32, Self); 4] = [
        (0, Self::FormatRef),
        (8, Self::Opaque),
        (16, Self::Int(8, false)),
        (17, Self::Int(8, false)),
    ];
    pub const WIDE_FIELDS: [(u32, Self); 2] = [
        (0, Self::Iter(IterKind::Plain(1))),
        (16, Self::Int(16, false)),
    ];
    pub const FLAGGED_FIELDS: [(u32, Self); 2] = [
        (0, Self::Iter(IterKind::Plain(1))),
        (16, Self::Int(8, false)),
    ];

    pub fn counted_fields(size: u32, at: u32, iter: Self) -> Vec<(u32, Self)> {
        (0..size)
            .step_by(8)
            .filter(|&i| i != at + 8)
            .map(|i| (i, if i == at { iter } else { Self::Int(64, false) }))
            .collect()
    }
    // Reconstruct a fully covered record from physical iterator offsets.
    pub fn paired_fields(size: u32, pair: [(u32, IterKind); 2]) -> Vec<(u32, Self)> {
        (0..size)
            .step_by(8)
            .filter_map(|at| {
                for (off, kind) in pair {
                    if at == off {
                        return Some((at, Self::Iter(kind)));
                    }
                    if at == off + 8 {
                        return None;
                    }
                }
                Some((at, Self::Int(64, false)))
            })
            .collect()
    }
    pub fn iter_group_fields(size: u32) -> Vec<(u32, Self)> {
        let mut fields = vec![(0, Self::MaybeIter(IterKind::Plain(1), None))];
        fields.extend((16..size).step_by(4).map(|i| (i, Self::Int(32, false))));
        fields
    }
    fn c_tag(self) -> u64 {
        match self {
            Self::Float(16) => 16,
            Self::Float(32) => 17,
            Self::Float(64) => 18,
            Self::Float(128) => 19,
            Self::Int(8, s) => 7 - u64::from(s),
            Self::Int(16, s) => 9 - u64::from(s),
            Self::Int(32, s) => 21 - u64::from(s),
            Self::Int(64, s) => 12 - u64::from(s),
            // FP01 passes an indirect 128-bit integer as a protected
            // pointer to the caller's 16-byte argument copy.
            Self::BytePointer | Self::Aggregate(16) => 1007,
            // FP03 transports the output as writable bytes. The Rust
            // reference lane retains the exact store width.
            Self::Ref {
                bits: 32,
                mutable: true,
            } => 1007,
            _ => unreachable!("unsupported foreign scalar"),
        }
    }
    fn matches(self, t: cranelift_codegen::ir::Type) -> bool {
        match self {
            Self::Owned(_)
            | Self::Iter(_)
            | Self::FormatRef
            | Self::SliceRef(_)
            | Self::SliceReceiver(_)
            | Self::NestedAggregate(_)
            | Self::MaybeSlice(_)
            | Self::SlicePair(..)
            | Self::UnionData
            | Self::IterTag
            | Self::MaybeIter(..)
            | Self::Nested(_)
            | Self::ResultView(_)
            | Self::OptionPtr
            | Self::CountedIter(..)
            | Self::IterPair(..)
            | Self::IterGroup(..)
            | Self::FlaggedIter
            | Self::WideIter
            | Self::Zst(..)
            | Self::NullableMutView
            | Self::NullableSharedView
            | Self::StrPresence
            | Self::PtrSlots
            | Self::StrSlots
            | Self::Cursor(_)
            | Self::PartPosition
            | Self::Closure(..)
            | Self::OwnedRecord(_)
            | Self::Typed(_)
            | Self::OpaqueField(_)
            | Self::Opaque
            | Self::Part
            | Self::NonNull
            | Self::Thin(..)
            | Self::VariantWord(_)
            | Self::TaggedRaw(..)
            | Self::Optional(..)
            | Self::SharedTail(..)
            | Self::MutTail(..)
            | Self::MutSlice(_)
            | Self::SliceArg(..)
            | Self::RawSlice(_)
            | Self::Vector(_)
            | Self::Tail
            | Self::DynData(_)
            | Self::VTable
            | Self::Builder(..)
            | Self::SharedFormatter(..)
            | Self::StrSlot
            | Self::Formatter
            | Self::Iterator(_)
            | Self::MutAggregate(_)
            | Self::Template(_)
            | Self::Aggregate(_)
            | Self::BytePointer
            | Self::Ref { .. } => t == cranelift_codegen::ir::types::I64,
            Self::Packed(bits) => t.is_int() && t.bits() == bits.next_power_of_two(),
            Self::Int(bits, _) => t.is_int() && t.bits() == bits,
            Self::Float(bits) => t.is_float() && t.bits() == bits,
        }
    }
    // Software floating-point ABI: preserve raw bits, zero-extend f16 and f32.
    fn word(self) -> (u32, bool) {
        match self {
            Self::Owned(_)
            | Self::Iter(_)
            | Self::FormatRef
            | Self::SliceRef(_)
            | Self::SliceReceiver(_)
            | Self::NestedAggregate(_)
            | Self::MaybeSlice(_)
            | Self::SlicePair(..)
            | Self::UnionData
            | Self::IterTag
            | Self::MaybeIter(..)
            | Self::Nested(_)
            | Self::ResultView(_)
            | Self::OptionPtr
            | Self::CountedIter(..)
            | Self::IterPair(..)
            | Self::IterGroup(..)
            | Self::FlaggedIter
            | Self::WideIter
            | Self::Zst(..)
            | Self::NullableMutView
            | Self::NullableSharedView
            | Self::StrPresence
            | Self::PtrSlots
            | Self::StrSlots
            | Self::Cursor(_)
            | Self::PartPosition
            | Self::Closure(..)
            | Self::OwnedRecord(_)
            | Self::Typed(_)
            | Self::OpaqueField(_)
            | Self::Opaque
            | Self::Part
            | Self::NonNull
            | Self::Thin(..)
            | Self::VariantWord(_)
            | Self::TaggedRaw(..)
            | Self::Optional(..)
            | Self::SharedTail(..)
            | Self::MutTail(..)
            | Self::MutSlice(_)
            | Self::SliceArg(..)
            | Self::RawSlice(_)
            | Self::Vector(_)
            | Self::Tail
            | Self::DynData(_)
            | Self::VTable
            | Self::Builder(..)
            | Self::SharedFormatter(..)
            | Self::StrSlot
            | Self::Formatter
            | Self::Iterator(_)
            | Self::MutAggregate(_)
            | Self::Template(_)
            | Self::Aggregate(_)
            | Self::BytePointer
            | Self::Ref { .. } => {
                unreachable!("protected pointer used as word")
            }
            Self::Int(bits, signed) => (bits, signed),
            Self::Float(bits) | Self::Packed(bits) => (bits, false),
        }
    }
}
type Inputs = Vec<Option<Scalar>>;
pub enum Returns {
    WordResult(u8), // R0:R1 protected arm, R2 discriminant, R3 integer arm
    Scalars(Vec<Scalar>),
    Foreign(Vec<Scalar>),
    CWideResult,
    CInteger(Vec<Scalar>),
    CCopy, // protected destination result of a counted byte copy or fill
    Optional(u32, bool),
    // Protected closure lanes in rustc layout order, indexed by source input.
    Reborrow(Vec<usize>),
    // Zero-width descriptors are tagged cells. Only a proven &&str
    // in the first lane permits loading a shared string descriptor.
    BorrowPair {
        first: u32,
        second: u32,
        write: bool,
        second_write: bool,
        first_str: bool,
    },
    NullableView(bool, u32),
    TaggedRaw(u8, u32, bool),
    IndexedRef(u32, bool), // element bytes and write permission
    Bound(u32),
    Record(u32, Vec<(u32, Scalar)>),
    ArrayRef(u32, bool),
    CallerLocation,
    PanicLocation,
    FormatRef(bool), // erased to a placeholder value
    DescriptorCast,
    DescriptorStep,
    NonNullStep(IterKind),
    StrSlot,
    StrSlots,
    ByteCursor(bool),
    SelectedPointer(u32, bool),
    // Opaque owner or nullable pointer, transported without byte access.
    TaggedPointer,
    TaggedPair,
    Thin(u32),
    // Checked pointer projection (width, writable, source CLIF lane).
    Projection(u32, bool, usize),
    UnitMetadata,
    WithMetadata(u32, bool),
    ThinCast(u32, bool),
    // Opaque objects have no byte-accessible view.
    Opaque {
        erased: bool,
        borrow: Option<bool>,
    },
    // Thin identity transport. Only a mutable reference can introduce
    // write permission. A raw projection or cast inherits the caller's.
    NonNull {
        bytes: u32,
        align: u32,
        from: Option<bool>,
        borrow: Option<bool>,
        aggregate: bool,
    },
    RawStep(u32, bool),
    Iter(IterKind),
    MaybeIter(IterKind),
    NonNullSlice(u32),             // exact two-lane identity, inherited permission
    Slice(u32, bool, Option<u32>), // stride, writable, reference alignment (None for raw)
    Tail(u32, u32, bool),          // fixed prefix bytes, element stride, writable
    RawWaker,
    WakerTable,
    OptionalError,
    TraitObject(bool),
    Format,
    Argument,
    Option128,
    Overflow128,
    Aggregate(u32),
    // CLIF sret in each function, three scalar words at a Rust call.
    FloatStatus128,
}
impl Returns {
    // Physical result registers are always R0:R1 for the reference and
    // R2 for the number. The CLIF lane order follows the Rust layout.
    fn mixed(&self) -> Option<(usize, Scalar)> {
        let Self::Scalars(v) = self else { return None };
        match v.as_slice() {
            [Scalar::Opaque, Scalar::Int(8 | 16 | 32 | 64, _)] => return Some((0, Scalar::Opaque)),
            [Scalar::Int(64, false), p @ Scalar::Thin(..)] => return Some((1, *p)),
            [Scalar::Int(8 | 16 | 32 | 64, _), Scalar::Opaque] => return Some((1, Scalar::Opaque)),
            _ => {}
        }
        if v.len() != 2 {
            return None;
        }
        v.iter().copied().enumerate().find(|(_, s)| {
            matches!(
                s,
                Scalar::Ref { .. } | Scalar::MutAggregate(_) | Scalar::Aggregate(_)
            )
        })
    }

    pub fn is_foreign(&self) -> bool {
        matches!(
            self,
            Self::CCopy | Self::Foreign(_) | Self::CInteger(_) | Self::CWideResult
        )
    }
    fn lanes(&self) -> &[Scalar] {
        match self {
            Self::Scalars(lanes) | Self::Foreign(lanes) | Self::CInteger(lanes) => lanes,
            Self::UnitMetadata
            | Self::Argument
            | Self::CWideResult
            | Self::Aggregate(_)
            | Self::WakerTable
            | Self::Record(..)
            | Self::Option128
            | Self::Overflow128
            | Self::FloatStatus128 => &[],
            // CLIF represents the protected pointer by a single i64.
            Self::CCopy
            | Self::ArrayRef(..)
            | Self::Optional(..)
            | Self::CallerLocation
            | Self::PanicLocation
            | Self::FormatRef(_)
            | Self::StrSlot
            | Self::DescriptorCast
            | Self::DescriptorStep
            | Self::NonNullStep(_)
            | Self::ByteCursor(_)
            | Self::RawStep(..)
            | Self::WithMetadata(..)
            | Self::Opaque { .. }
            | Self::NonNull { .. }
            | Self::ThinCast(..)
            | Self::Projection(..)
            | Self::SelectedPointer(..)
            | Self::TaggedPointer
            | Self::Thin(_) => &[Scalar::Int(64, false)],
            Self::Reborrow(v) if v.len() == 1 => &[Scalar::Int(64, false)],
            Self::Reborrow(_)
            | Self::BorrowPair { .. }
            | Self::WordResult(_)
            | Self::TaggedRaw(..)
            | Self::NullableView(..)
            | Self::IndexedRef(..)
            | Self::Bound(_)
            | Self::RawWaker
            | Self::OptionalError
            | Self::TaggedPair
            | Self::TraitObject(_)
            | Self::Format
            | Self::Iter(_)
            | Self::MaybeIter(_)
            | Self::Tail(..)
            | Self::StrSlots
            | Self::NonNullSlice(_)
            | Self::Slice(..) => &[Scalar::Int(64, false), Scalar::Int(64, false)],
        }
    }
    fn tag(&self) -> u64 {
        if self.mixed().is_some() {
            return 1001;
        }
        match self {
            Self::Foreign(v) => v.first().map_or(3, |s| s.c_tag()),
            Self::CCopy
            | Self::Reborrow(_)
            | Self::BorrowPair { .. }
            | Self::WordResult(_)
            | Self::TaggedRaw(..)
            | Self::NullableView(..)
            | Self::IndexedRef(..)
            | Self::Bound(_)
            | Self::ArrayRef(..)
            | Self::Optional(..)
            | Self::CallerLocation
            | Self::PanicLocation
            | Self::FormatRef(_)
            | Self::StrSlot
            | Self::DescriptorCast
            | Self::DescriptorStep
            | Self::NonNullStep(_)
            | Self::ByteCursor(_)
            | Self::RawStep(..)
            | Self::WithMetadata(..)
            | Self::Opaque { .. }
            | Self::NonNull { .. }
            | Self::ThinCast(..)
            | Self::Projection(..)
            | Self::SelectedPointer(..)
            | Self::TaggedPointer
            | Self::Thin(_)
            | Self::RawWaker
            | Self::OptionalError
            | Self::TaggedPair
            | Self::TraitObject(_)
            | Self::Format
            | Self::Iter(_)
            | Self::MaybeIter(_)
            | Self::Tail(..)
            | Self::StrSlots
            | Self::NonNullSlice(_)
            | Self::Slice(..) => 1001,
            Self::Scalars(v) if matches!(v.as_slice(), [Scalar::Ref { .. } | Scalar::Zst(..)]) => {
                1001
            }
            Self::UnitMetadata
            | Self::Argument
            | Self::CWideResult
            | Self::Aggregate(_)
            | Self::WakerTable
            | Self::Record(..)
            | Self::Option128
            | Self::Overflow128 => 3,
            Self::Scalars(v) | Self::CInteger(v) if v.is_empty() => 3,
            _ => 1,
        }
    }
}
type Imports = std::collections::BTreeMap<u32, (String, Inputs, Returns, bool)>;

// (bytes, relocated filename, immediate field reads only)
pub use calls::bytes::ByteOp;
pub use calls::cstring::{CStringOp, emit_error_source};
pub use calls::data::{emit_static, emit_waker_static};
pub use calls::fallible::{AllocOp, TryPlan};
pub use calls::utf16::Utf16Op;
impl Data {
    fn referents(&self) -> impl Iterator<Item = Scalar> + '_ {
        self.descriptors
            .iter()
            .flat_map(|node| node.refs.values().map(|&(s, _)| s))
    }
    fn input_field(&self, input: usize, offset: i32) -> Option<(Scalar, usize)> {
        let id = *self.input_descriptors.get(&input)?;
        self.descriptors[id]
            .refs
            .get(&u32::try_from(offset).ok()?)
            .copied()
    }

    /// The first tagged cell follows the aligned logical payload. Passing
    /// the number of preceding tags gives a field address, all tags the extent.
    pub fn tag_offset(size: u32, preceding: u32) -> Option<u32> {
        size.checked_next_multiple_of(16)?
            .checked_add(preceding.checked_mul(16)?)
    }

    fn is_empty(&self) -> bool {
        self.local.is_empty() && self.named.is_empty() && self.tables.is_empty()
    }
}
// The driver's MIR check ties a concrete receiver to the exact allocation.
// Methods retain their Rust ABI until the call emitter derives TC144 tags.
pub struct MethodTable {
    pub receiver: Scalar,
    pub writable: bool,
    pub type_id: bool,
    pub size: u64,
    pub align: u64,
    pub methods: Vec<(String, Inputs, Returns)>,
}
impl Data {
    pub fn integer_arm(word: u32, tag: u32, bytes: u32, value: i64, equal: bool) -> IntegerArm {
        IntegerArm {
            pointer_tag: false,
            reverse: None,
            extra: None,
            byte_pair: false,
            narrow: false,
            plain_tail: None,
            packed_bytes: 0,
            word,
            tag,
            bytes,
            value,
            equal,
        }
    }
    pub fn add_table(
        &mut self,
        id: u32,
        receiver: Scalar,
        writable: bool,
        type_id: bool,
        size: u64,
        align: u64,
        methods: Vec<(String, Inputs, Returns)>,
    ) {
        self.tables.insert(
            id,
            MethodTable {
                receiver,
                writable,
                type_id,
                size,
                align,
                methods,
            },
        );
    }
    pub fn needs_empty_receiver(&self) -> bool {
        self.drop_root.is_some() || self.tables.values().any(|table| table.size == 0 || matches!(
            table.receiver,
            Scalar::Closure(id, _) if self.layouts.get(id as usize)
                .is_some_and(|(_,fields)| fields.iter().any(|(_,f)| matches!(f,Scalar::Zst(_,false))))
        ))
    }
}
// An integer payload shares a logical offset with a pointer in the
// other arm. Only the discriminant can select the integer word.
#[derive(Clone, Copy)]
pub struct IntegerArm {
    pub pointer_tag: bool,
    pub reverse: Option<u32>,
    pub extra: Option<(u32, u32)>,
    pub byte_pair: bool,
    pub narrow: bool,
    pub plain_tail: Option<(u32, u32)>,
    pub packed_bytes: u32,
    pub word: u32,
    pub tag: u32,
    pub bytes: u32,
    pub value: i64,
    pub equal: bool,
}
// Each byte field can be live on multiple paths. Every test on one path
// must pass in order (tag offset, width in bytes, value, equality).
pub type VariantBytes = std::collections::BTreeMap<u32, Vec<Vec<(u32, u8, i64, bool)>>>;

// Storage layouts are interned by shape. Keep source-type evidence separate:
// a raw pointer and a reference can have identical storage. Each node spans
// one allocation, with inline fields at rustc offsets and edges across borrows.
#[derive(Default)]
pub struct RecordDescriptor {
    pub view: Option<Scalar>,
    pub boxed_slices: std::collections::BTreeMap<u32, (Scalar, u32)>,
    pub direct_mut: std::collections::BTreeSet<u32>,
    pub refs: std::collections::BTreeMap<u32, (Scalar, usize)>,
    pub bytes: std::collections::BTreeSet<u32>,
    pub variant_bytes: VariantBytes,
    // Direct u8 payloads, distinct from shared byte slice descriptors.
    pub variant_u8: VariantBytes,
    // A null tag suppresses the count. Never treat this as an unconditional borrow.
    pub optional_bytes: std::collections::BTreeSet<u32>,
}
#[derive(Clone, Copy)]
pub enum CopyElement {
    Empty,
    Record { layout: u32, size: u32, marker: u32, tags: u32 },
    Pointer,
    OsString { optional: bool },
}
impl CopyElement {
    pub fn projection(self) -> Option<(u32, u32, bool)> {
        match self {
            Self::Record { marker, tags, .. } => Some((marker, tags, false)),
            Self::OsString { optional } => Some((8, 16, optional)),
            _ => None,
        }
    }

    pub fn stride(self) -> u32 {
        match self {
            Self::Pointer => 16,
            _ => self.size(),
        }
    }

    pub fn size(self) -> u32 {
        match self {
            Self::Empty => 0,
            Self::Record { size, .. } => size,
            Self::Pointer => 8,
            Self::OsString { .. } => 24,
        }
    }
}

// A record's inline pointer array and its separate table of protected pairs.
#[derive(Clone, Copy)]
pub struct PointerArray {
    pub mutable: bool,
    pub offset: u32,
    pub count: u32,
    pub tags: u32,
    pub element: usize,
}
impl Data {
    // Use the same complete, normalized field map as the record ABI. The
    // frame-size limit does not apply to a projected heap allocation.
    pub fn pointer_array(
        &mut self,
        id: u32,
        size: u32,
        fields: &[(u32, Scalar)],
        offset: u32,
        count: u32,
        element: usize,
    ) {
        let Some(end) = count.checked_mul(8).and_then(|n| offset.checked_add(n)) else {
            return;
        };
        if count == 0 || end > size || offset % 8 != 0 {
            return;
        }
        let mut tags = fields
            .iter()
            .filter_map(|&(at, s)| (s == Scalar::Opaque).then_some(at))
            .peekable();
        let mut preceding = 0;
        while tags.next_if(|&at| at < offset).is_some() {
            preceding += 1;
        }
        if !tags
            .take_while(|&at| at < end)
            .eq((0..count).map(|i| offset + 8 * i))
        {
            return;
        }
        let Some(tags) = Self::tag_offset(size, preceding) else {
            return;
        };
        self.pointer_arrays.insert(
            id,
            PointerArray {
                mutable: false,
                offset,
                count,
                tags,
                element,
            },
        );
    }
}
pub struct LocalKeyCall {
    pub optional: bool,
    pub bytes: u32,
    pub helpers: [u32; 3],
    pub callback: u32,
}

#[derive(Default)]
pub struct Data {
    pub local_key: Option<LocalKeyCall>,
    // Borrowed call slot and whether the object follows its argument.
    pub fn_forward: Option<(i32, bool)>,
    // Direct Box::drop import after consuming the boxed FnOnce receiver.
    pub once_cleanup: Option<u32>,
    // Logical vtable byte offset of a matching borrowed Box forwarder.
    pub boxed_method: Option<i32>,
    // Input lane -> byte discriminator and initialized fields for each value.
    pub owned_arms: std::collections::BTreeMap<usize, (u32, Vec<Vec<(u32, Scalar)>>)>,
    // (data field, logical method offset). A shared getter returns usize.
    // A mutable method takes the specified extra argument and returns ().
    pub field_methods: std::collections::BTreeMap<(i32, i32), Option<Scalar>>,
    pub descriptors: Vec<RecordDescriptor>,
    pub result_descriptors: std::collections::BTreeMap<u32, usize>,
    pub projected_bytes: VariantBytes,
    pub shared_byte_returns: std::collections::BTreeSet<u32>,
    // Shared enum fields keyed by the exact argument type of each query.
    pub query_bytes: std::collections::BTreeMap<u32, VariantBytes>,
    // Calls that produce the receiver type, borrow it or a field,
    // or consume a direct shared byte field of that exact type.
    pub receiver_copies: std::collections::BTreeSet<u32>,
    pub copy_borrows: std::collections::BTreeSet<(u32, u32)>,
    pub copy_queries: std::collections::BTreeSet<(u32, u32)>,
    pub input_descriptors: std::collections::BTreeMap<usize, usize>,
    // (callee, input lane, byte offset) -> discriminant tests from outer
    // to inner. Each test has a root-relative offset, width, value and sense.
    pub variant_reads: std::collections::BTreeMap<(u32, usize, u32), Vec<(u32, u8, i32, bool)>>,
    pub result_word: Option<IntegerArm>,
    pub pair_writers: std::collections::BTreeSet<usize>,
    pub input_words: std::collections::BTreeMap<usize, IntegerArm>,
    pub mutable_continuations: std::collections::BTreeMap<u32, i64>,
    pub returned_bytes: std::collections::BTreeMap<u32, VariantBytes>,
    pub dynamic_arguments: std::collections::BTreeMap<u32, std::collections::BTreeSet<i32>>,
    pub transport_cells: std::collections::BTreeSet<(u32, usize)>,
    pub single_refs: std::collections::BTreeSet<(u32, usize)>,
    pub format_cells: std::collections::BTreeMap<(u32, usize), u32>,
    pub returned_words: std::collections::BTreeMap<u32, IntegerArm>,
    pub drop_glue: bool,
    pub drop_array: Option<Scalar>,
    pub drop_element: Option<Scalar>,
    // Import ID to the alignment guaranteed by core::mem::align_of::<T>.
    pub alignments: std::collections::BTreeMap<u32, u32>,
    pub misaligned_panic: Option<u32>,
    pub drop_box: bool,
    pub drop_site: Option<u64>,
    pub(crate) error_table: bool,
    pub(crate) string_writer: bool,
    pub(crate) ascii_callback: bool,
    pub address_inputs: usize,
    // rustc-verified operations keyed by import id.
    pub nonnull_eq: std::collections::BTreeSet<u32>,
    pub borrowed_objects: std::collections::BTreeMap<u32, u32>,
    // Direct result fields with an empty null variant and one inactive word.
    pub size_hint_result: bool,
    pub nullable_byte_results: std::collections::BTreeSet<i32>,
    pub null_pairs: std::collections::BTreeSet<i32>,
    // Return variants keyed by the logical tag offset, width and encoding.
    pub nonnull_arm: Option<Vec<(u32, Scalar)>>,
    pub empty_result_niche: Option<i32>,
    // Direct discriminant and logical offset of a shared string in the non-null arm.
    pub result_strings: std::collections::BTreeSet<(i64, u32)>,
    pub result_arms: std::collections::BTreeMap<(i32, u32, i64), Vec<(u32, Scalar)>>,
    pub exclusive_inputs: std::collections::BTreeSet<usize>,
    pub output_variant: Option<Vec<(u32, Scalar)>>,
    pub slice_checks: std::collections::BTreeSet<u32>,
    pub slice_constructors: std::collections::BTreeSet<u32>,
    pub panic_handlers: std::collections::BTreeSet<u32>,
    pub system_heap: std::collections::BTreeSet<u32>,
    pub byte_copies: std::collections::BTreeSet<u32>,
    pub array_tables: std::collections::BTreeSet<u32>,
    pub shared_descriptor: Option<Scalar>,
    // Exact UnsafeCell producer and core receiver, indexed by import IDs.
    pub cell_transfers: std::collections::BTreeMap<(u32, u32), (Scalar, bool)>,
    // (Box producer, byte offset, bit width) for live Rust integer fields.
    pub boxed_integers: std::collections::BTreeSet<(u32, u32, u32)>,
    // Match Box<T> results to &mut T lanes by monomorphized pointee.
    pub boxed_records: std::collections::BTreeMap<u32, usize>,
    pub mutable_records: std::collections::BTreeMap<(u32, usize), usize>,
    // Guard the borrowed lane independently of its sibling.
    pub copy_fields: std::collections::BTreeMap<u32, [i32; 3]>,
    pub owned_copy: std::collections::BTreeSet<u32>,
    // NonNull<u8> field, as_ptr, byte cast, length getter and slice constructor.
    pub byte_window: Option<(i32, [Option<u32>; 4])>,
    // Offsets of ctrl, bucket_mask and probe_seq.pos, plus the four
    // typed calls from NonNull::as_ptr through the shared group load.
    pub group_probe: Option<([i32; 3], [Option<u32>; 4])>,
    pub thin_step: std::collections::BTreeSet<u32>,
    pub owned_parts: std::collections::BTreeMap<u32, u32>,
    pub cell_get: std::collections::BTreeMap<u32, Scalar>,
    pub cow_borrows: std::collections::BTreeSet<u32>,
    pub char_chunks: std::collections::BTreeSet<u32>,
    pub thin_raw: std::collections::BTreeSet<(u32, usize)>,
    pub thin_address: std::collections::BTreeSet<u32>,
    pub thin_identity: std::collections::BTreeSet<u32>,
    pub thin_next: std::collections::BTreeSet<u32>,
    pub thin_copies: std::collections::BTreeSet<u32>,
    pub shared_fields: std::collections::BTreeMap<(u32, u32), u32>,
    pub shared_cells_at: std::collections::BTreeMap<(u32, u32), (Scalar, Scalar)>,
    pub thin_shared: std::collections::BTreeSet<u32>,
    pub dying_cells: std::collections::BTreeMap<(u32, u32), (u32, (u32, u32, [u32; 2]), Scalar)>,
    pub kv_tables: std::collections::BTreeMap<u32, [(u32, u32, [u32; 2]); 2]>,
    pub pair_types: std::collections::BTreeMap<(u32, usize), usize>,
    pub pair_captures: std::collections::BTreeMap<u32, usize>,
    pub pair_fields: std::collections::BTreeMap<(usize, u32), usize>,
    pub plain_borrows: std::collections::BTreeMap<(u32, usize), usize>,
    pub pair_record_results: std::collections::BTreeMap<(u32, usize), (Scalar, bool)>,
    // Shared enum tag offset and exact pointee identity across nullable calls.
    pub guarded_enum_tags: std::collections::BTreeMap<u32, (u32, usize)>,
    // Symbol -> (exact enum type, logical size, initialized discriminant).
    pub promoted_tags: std::collections::BTreeMap<u32, (usize, u32, u8)>,
    pub tag_comparisons: std::collections::BTreeMap<u32, Scalar>,
    pub shared_enum_args: std::collections::BTreeMap<(u32, usize), usize>,
    // Record layouts and write permissions usable after a non-null check.
    pub guarded_box_widths: std::collections::BTreeMap<u32, u32>,
    pub guarded_record_results: std::collections::BTreeMap<u32, (Scalar, bool)>,
    pub guarded_record_inputs: std::collections::BTreeMap<usize, (Scalar, bool)>,
    // Direct borrowed inputs use exclusive_inputs for write permission.
    pub borrowed_inputs: std::collections::BTreeMap<usize, Scalar>,
    // Exclusive guard receivers whose returned borrow may change layout.
    pub mutable_derefs: std::collections::BTreeSet<u32>,
    pub borrowed_results: std::collections::BTreeMap<u32, (Scalar, bool)>,
    // Direct inputs that point to compact tagged pointer cells.
    pub option_cell_ref: bool,
    // Private alloc initializer. The two borrowed addresses refer to
    // the parent's physical tag and the length in the original allocation.
    pub node_init_calls: std::collections::BTreeMap<u32, (usize, i32, i32)>,
    pub node_init_fields: Option<[i32; 2]>,
    pub node_writes: std::collections::BTreeMap<u32, usize>,
    pub parent_store: bool,
    pub null_byte_prefix: bool,
    pub drop_root: Option<Scalar>,
    pub drop_boxes: std::collections::BTreeMap<(u32, u32), (Scalar, Vec<(u32, u8, i32, bool)>)>,
    pub drop_vec: std::collections::BTreeMap<u32, Vec<(u32, u8, i32, bool)>>,
    pub drop_children: std::collections::BTreeSet<u32>,
    pub drop_stack_alloc: Option<(u32, u32)>,
    pub drop_stack_vec: Option<u32>,
    pub borrowed_methods: std::collections::BTreeMap<i32, (Vec<Option<Scalar>>, Returns)>,
    pub scalar_fields: std::collections::BTreeSet<(u32, u32, u32)>,
    pub resize_buckets: std::collections::BTreeSet<u32>,
    pub resize_guard: std::collections::BTreeSet<u32>,
    pub leaf_lengths: std::collections::BTreeMap<u32, i32>,
    pub parent_links: std::collections::BTreeMap<u32, (i32, [i32; 2])>,
    pub parent_index: Option<([i32; 2], u32)>,
    pub shared_slots: std::collections::BTreeSet<usize>,
    // Direct *const T inputs matching the exact recursive result type.
    pub recursive_inputs: std::collections::BTreeSet<usize>,
    pub recursive_record: Option<Scalar>,
    pub nullable_inputs: std::collections::BTreeSet<usize>,
    pub nullable_args: std::collections::BTreeSet<(u32, usize)>,
    // Required alignment of a direct raw pointer to a sized zero-byte object.
    pub empty_pointees: std::collections::BTreeMap<(u32, usize), u32>,
    pub pointer_steps: std::collections::BTreeSet<u32>,
    pub pointer_args: std::collections::BTreeMap<(u32, usize), bool>,
    pub forget_values: std::collections::BTreeSet<u32>,
    pub pointer_arrays: std::collections::BTreeMap<u32, PointerArray>,
    // exchange_malloc import and Rust alignment for a typed Box::new move.
    pub box_allocation: Option<(u32, u32, Scalar)>,
    pub owned_arrays: std::collections::BTreeSet<u32>,
    // Core receiver, exact MaybeUninit<T> identity, storage and access.
    pub table_cells: std::collections::BTreeMap<u32, (usize, CopyElement, u32, bool)>,
    pub pointer_writes: std::collections::BTreeMap<u32, usize>,
    pub pointer_indices: std::collections::BTreeMap<u32, usize>,
    // Copy operands retain the original logical count and exact element type.
    pub pointer_table_range: Option<(usize, CopyElement)>,
    pub pointer_table_arrays: std::collections::BTreeMap<u32, (usize, u32)>,
    pub pointer_table_copy: Option<(CopyElement, bool)>,
    pub pointer_table_steps: std::collections::BTreeMap<u32, (usize, u32)>,
    pub record_arrays: std::collections::BTreeMap<u32, (u32, CopyElement)>,
    pub pointer_table_copies: std::collections::BTreeMap<u32, (usize, bool)>,
    pub pointer_table_bases: std::collections::BTreeMap<u32, (usize, usize, bool)>,
    pub pointer_reads: std::collections::BTreeMap<u32, usize>,
    // Core range/unsizing operations on arrays of MaybeUninit.
    pub array_reborrows: std::collections::BTreeSet<u32>,
    // Descriptor of the inner T for a direct &mut &mut T parameter.
    pub mutable_cells: std::collections::BTreeMap<(u32, usize), usize>,
    pub capture_args: std::collections::BTreeMap<(u32, usize), Scalar>,
    pub format_captures: std::collections::BTreeSet<(u32, usize)>,
    // (import, argument lane, caller input) for a single tagged reference cell.
    pub cell_inputs: std::collections::BTreeSet<(u32, usize, usize)>,
    // (import, argument lane, caller input) for &T into a null-niche enum.
    pub payload_borrows: std::collections::BTreeSet<(u32, usize, usize)>,
    pub address_keys: std::collections::BTreeSet<(u32, usize)>,
    pub unit_success: bool,
    pub integer_pointer_cast: bool,
    pub address_or: bool,
    pub shared_cells: std::collections::BTreeMap<(u32, usize), (u32, Option<Scalar>)>,
    // For a shared comparison, positive tags are alternatives. A niche
    // payload instead requires every listed tag to be absent.
    pub compact_variants: std::collections::BTreeMap<(u32, usize, u32), Vec<(u32, u8, i32, bool)>>,
    // Monomorphized &T identity for Some(&T) producers and &&T consumers.
    pub optional_cell_inputs: std::collections::BTreeMap<usize, usize>,
    pub zipped_bytes: std::collections::BTreeSet<u32>,
    pub mutable_slice_views: std::collections::BTreeMap<u32, u32>,
    pub recursive_boxes: std::collections::BTreeMap<u32, (Scalar, Scalar, Vec<(u32, i32)>)>,
    pub byte_niches: std::collections::BTreeSet<(u32, u32, i64)>,
    pub tuple_first: std::collections::BTreeMap<u32, usize>,
    pub tuple_readers: std::collections::BTreeMap<u32, usize>,
    pub optional_cell_results: std::collections::BTreeMap<u32, usize>,
    pub optional_cell_args: std::collections::BTreeMap<(u32, usize), usize>,
    pub compact_strings: std::collections::BTreeSet<(u32, usize)>,
    pub comparison_peer: std::collections::BTreeMap<u32, usize>,
    // (comparison import, source descriptor, byte offset) after MIR type checks.
    pub comparison_slices: std::collections::BTreeSet<(u32, usize, u32)>,
    pub compact_eq: std::collections::BTreeMap<u32, Scalar>,
    pub compact_args: std::collections::BTreeSet<(u32, usize)>,
    pub record_args: std::collections::BTreeMap<(u32, usize), (Scalar, bool)>,
    pub record_borrow: Option<(Scalar, bool)>,
    pub shared_arguments: std::collections::BTreeMap<u32, Scalar>,
    pub wrapped_nonnull: bool,
    pub null_first_pointer: bool,
    pub nonnull_return: bool,
    pub return_receiver: bool,
    // CLIF input indices whose shared Rust referent is the raw return target.
    pub raw_aliases: std::collections::BTreeSet<usize>,
    pub shared_receiver: Option<Scalar>,
    pub capacity_receivers: std::collections::BTreeMap<u32, Scalar>,
    pub tagged_values: std::collections::BTreeSet<(u32, usize)>,
    pub control_bytes: std::collections::BTreeSet<u32>,
    pub in_place_collect: bool,
    pub insertion: bool,
    pub capture_refs: std::collections::BTreeMap<u32, Scalar>,
    pub none_outputs: std::collections::BTreeMap<u32, i64>,
    pub none_cells: std::collections::BTreeMap<u32, i64>,
    // Exact reference fields in a borrowed receiver, keyed by callee and offset.
    pub record_captures: std::collections::BTreeSet<(u32, usize)>,
    pub raw_records: std::collections::BTreeSet<(u32, usize)>,
    // (callee, source descriptor) -> exact shared slice iterator paths.
    pub iterator_hints: std::collections::BTreeMap<(u32, usize), VariantBytes>,
    pub direct_records: std::collections::BTreeSet<(u32, usize)>,
    pub record_borrows: std::collections::BTreeSet<(u32, u32)>,
    pub forwarded_refs: std::collections::BTreeSet<(u32, u32, bool)>,
    pub nested_refs: std::collections::BTreeSet<u32>,
    pub scalar_prefix: bool,
    pub ref_results: std::collections::BTreeMap<u32, u32>,
    pub nn_load: Option<u32>,
    pub plain_store: Option<u32>,
    pub plain_alloc: std::collections::BTreeMap<u32, (u32, u32)>,
    pub pair_load: bool,
    pub option_takes: std::collections::BTreeSet<u32>,
    pub pointer_cells_mut: std::collections::BTreeSet<(u32, usize)>,
    pub boxed_owner: Option<(Scalar, bool)>,
    pub numeric_arms: Vec<(u32, u32, u32, i64)>,
    pub cell_payloads: std::collections::BTreeMap<u32, Scalar>,
    pub length_borrows: std::collections::BTreeSet<u32>,
    pub inserted_iters: std::collections::BTreeMap<u32, IterKind>,
    pub cell_writes: std::collections::BTreeSet<(u32, u32)>,
    pub drop_arguments: std::collections::BTreeSet<(u32, usize)>,
    pub catch_result: Option<u32>,
    pub cell_pointers: std::collections::BTreeSet<u32>,
    pub scalar_reborrows: std::collections::BTreeMap<u32, u32>,
    // Local type ids connect exclusive storage to core pointer projections.
    pub exclusive_slices: std::collections::BTreeMap<usize, usize>,
    pub uninit_boxes: std::collections::BTreeMap<u32, usize>,
    pub write_projections: std::collections::BTreeMap<u32, (usize, usize)>,
    pub write_steps: std::collections::BTreeMap<u32, usize>,
    pub writable_vectors: std::collections::BTreeSet<u32>,
    // Second lane of a raw pointer to a dynamically sized trait object.
    pub vtable_header: bool,
    // (entry parameter, Rust offset) -> (wire offset, field ABI)
    pub opaque_fields: std::collections::BTreeMap<(usize, i32), (i32, Scalar)>,
    pub pointer_cells: u32,
    pub location_fields: bool,
    // Immutable vtables for boxed zero-sized function items.
    pub fn_statics: std::collections::BTreeMap<u32, Vec<(String, Inputs, Returns)>>,
    pub(crate) tables: std::collections::BTreeMap<u32, MethodTable>,
    // MIR verified the erased Rust function pointer signature.
    pub formatter_call: bool,
    pub format_write: bool,
    pub write_bytes: bool,
    pub pad_adapter: bool,
    pub drop_shims: std::collections::BTreeSet<u32>,
    pub drop_consumers: std::collections::BTreeSet<String>,
    pub callable_args: std::collections::BTreeSet<(String, usize)>,
    pub boxed_width: Option<u64>,
    pub wake_op: Option<WakeOp>,
    pub source_op: Option<SourceOp>,
    pub part_op: Option<PartOp>,
    pub part_calls: std::collections::BTreeMap<String, u32>,
    pub part_constructor: bool,
    pub closure_output: bool,
    pub direct_captures: bool,
    pub slice_as_array: bool,
    pub arc_strong: bool,
    pub atomic_pointer: Option<u32>,
    pub take_box: bool,
    pub search_dispatch: Option<u32>,
    pub byte_distance: bool,
    pub pivot_calls: std::collections::BTreeMap<u32, bool>,
    pub record_distance: Option<u32>,
    pub search_endpoints: bool,
    // Allowed offsets for borrowing a plain variant field from the sole
    // enum receiver. Some(empty) means no field matches the result type.
    pub payload_offsets: Option<Vec<u32>>,
    pub layouts: Vec<(u32, Vec<(u32, Scalar)>)>,
    // A private immutable backing object for cg_clif's dangling ZST and empty slice
    // constants. Its one-past cursor survives the callee's return.
    pub zst_anchor: Option<u32>,
    // Byte offset to element alignment for shared slice fields of a tuple result.
    // Option<(usize, char)> carries its null niche in the second lane.
    pub inactive_index: bool,
    // (enum size, discriminant) -> occupied bytes of a plain struct payload.
    pub enum_prefixes: std::collections::BTreeMap<(u32, u64), u32>,
    pub result_slice_align: std::collections::BTreeMap<u32, u32>,
    // Slice descriptor symbol -> element stride in bytes. Local data holds
    // the immutable child bytes, never the raw descriptor.
    pub optional_byte_eq: std::collections::BTreeSet<u32>,
    pub control_consumers: std::collections::BTreeSet<u32>,
    pub empty_controls: std::collections::BTreeSet<u32>,
    // Shared control address and aligned scan, with monomorphized call identities.
    pub control_cursor: Option<([i32; 2], [Option<u32>; 3])>,
    pub control_scan: [Option<u32>; 6],
    pub promoted_arrays: std::collections::BTreeSet<u32>,
    pub array_comparisons: std::collections::BTreeMap<u32, usize>,
    pub promoted_slices: std::collections::BTreeMap<u32, u32>,
    // Only fully initialized immutable storage without relocations can
    // supply a dynamically indexed byte range.
    pub indexable: std::collections::BTreeSet<u32>,
    pub location_files: std::collections::BTreeMap<u32, u32>,
    pub local: std::collections::BTreeMap<u32, (Vec<u8>, Option<Vec<u8>>, bool)>,
    pub named: std::collections::BTreeMap<u32, (String, u32)>,
}
pub fn emit_rs02(
    f: &Function,
    name: &str,
    params: &[Option<Scalar>],
    result: &Returns,
    incoming: bool,
    partial: bool,
    packed_return: bool,
    address_return: bool,
    imports: &Imports,
    data: &Data,
) -> Result<Vec<u8>, String> {
    let emit_calls = || {
        calls::emit(
            f,
            name,
            params,
            result,
            incoming,
            partial,
            packed_return,
            address_return,
            imports,
            data,
        )
    };
    // A protected Stage-3 link requires TC144 on every input. Leave
    // the compact Rust-only profile unchanged unless explicitly selected.
    if f.layout
        .blocks()
        .flat_map(|b| f.layout.block_insts(b))
        .any(|i| {
            matches!(
                f.dfg.insts[i].opcode(),
                cranelift_codegen::ir::Opcode::AtomicLoad
                    | cranelift_codegen::ir::Opcode::AtomicStore
                    | cranelift_codegen::ir::Opcode::AtomicCas
                    | cranelift_codegen::ir::Opcode::AtomicRmw
                    | cranelift_codegen::ir::Opcode::Fence
            )
        })
    {
        return emit_calls();
    }
    if std::env::var("ANKA_TC144").as_deref() == Ok("1") {
        return emit_calls();
    }
    let [scalar] = result.lanes() else {
        return emit_calls();
    };
    if params.len() > 8
        || matches!(
            result,
            Returns::Reborrow(_)
                | Returns::ArrayRef(..)
                | Returns::CallerLocation
                | Returns::PanicLocation
                | Returns::FormatRef(_)
                | Returns::StrSlot
                | Returns::DescriptorCast
                | Returns::DescriptorStep
                | Returns::NonNullStep(_)
                | Returns::ByteCursor(_)
                | Returns::RawStep(..)
                | Returns::WithMetadata(..)
                | Returns::Opaque { .. }
                | Returns::NonNull { .. }
                | Returns::ThinCast(..)
                | Returns::Projection(..)
                | Returns::SelectedPointer(..)
                | Returns::TaggedPointer
                | Returns::Thin(_)
                | Returns::Optional(..)
        )
        || result.is_foreign()
        || matches!(
            scalar,
            Scalar::Zst(..)
                | Scalar::Packed(_)
                | Scalar::Ref { .. }
                | Scalar::Int(128, _)
                | Scalar::Float(_)
        )
        || params.iter().any(|p| {
            matches!(
                p,
                Some(
                    Scalar::Packed(_)
                        | Scalar::Owned(_)
                        | Scalar::Iter(_)
                        | Scalar::FormatRef
                        | Scalar::SliceRef(_)
                        | Scalar::SliceReceiver(_)
                        | Scalar::NestedAggregate(_)
                        | Scalar::MaybeSlice(_)
                        | Scalar::SlicePair(..)
                        | Scalar::UnionData
                        | Scalar::IterTag
                        | Scalar::MaybeIter(..)
                        | Scalar::Nested(_)
                        | Scalar::ResultView(_)
                        | Scalar::CountedIter(..)
                        | Scalar::IterPair(..)
                        | Scalar::IterGroup(..)
                        | Scalar::FlaggedIter
                        | Scalar::WideIter
                        | Scalar::Zst(..)
                        | Scalar::NullableMutView
                        | Scalar::NullableSharedView
                        | Scalar::StrPresence
                        | Scalar::PtrSlots
                        | Scalar::StrSlots
                        | Scalar::Cursor(_)
                        | Scalar::PartPosition
                        | Scalar::Closure(..)
                        | Scalar::OwnedRecord(_)
                        | Scalar::Typed(_)
                        | Scalar::Opaque
                        | Scalar::Part
                        | Scalar::NonNull
                        | Scalar::Thin(..)
                        | Scalar::VariantWord(_)
                        | Scalar::TaggedRaw(..)
                        | Scalar::Optional(..)
                        | Scalar::SharedTail(..)
                        | Scalar::MutTail(..)
                        | Scalar::MutSlice(_)
                        | Scalar::SliceArg(..)
                        | Scalar::RawSlice(_)
                        | Scalar::Vector(_)
                        | Scalar::Tail
                        | Scalar::DynData(_)
                        | Scalar::VTable
                        | Scalar::Builder(..)
                        | Scalar::SharedFormatter(..)
                        | Scalar::StrSlot
                        | Scalar::Formatter
                        | Scalar::Iterator(_)
                        | Scalar::MutAggregate(_)
                        | Scalar::Template(_)
                        | Scalar::Aggregate(_)
                        | Scalar::Ref { .. }
                        | Scalar::Int(128, _)
                        | Scalar::Float(_)
                )
            )
        })
        || incoming
        || !data.is_empty()
        || params.iter().any(Option::is_none)
        || f.layout.blocks().any(|b| {
            f.layout
                .block_insts(b)
                .any(|i| f.dfg.insts[i].opcode() == cranelift_codegen::ir::Opcode::Call)
        })
    {
        return emit_calls();
    }
    // Retain the compact, board-compatible encoding for simple leaves.
    // Use the same CFG lowerer as calls and slices for all other bodies.
    let Ok(plan) = lower(f) else {
        return emit_calls();
    };
    let result = scalar.word();
    if params.len() != f.signature.params.len()
        || params
            .iter()
            .zip(&f.signature.params)
            .any(|(arg, p)| !arg.unwrap().matches(p.value_type))
        || result.0 != f.signature.returns[0].value_type.bits()
    {
        return Err("Rust and CLIF scalar layouts disagree".into());
    }
    let mut a = Asm64::new();
    a.pframe(0);
    let zero = materialize(plan.zero, &plan.ops, result)?;
    let nonzero = materialize(plan.nonzero, &plan.ops, result)?;
    let mut code = if let Some(lane) = plan.lane {
        a.cmpi(lane, 0);
        a.bcc(Cond::Ne, zero.here() as i32 + 2);
        let mut jump = Asm64::new();
        jump.bcc(Cond::Al, nonzero.here() as i32 + 1);
        [
            a.to_bytes(),
            zero.to_bytes(),
            jump.to_bytes(),
            nonzero.to_bytes(),
        ]
        .concat()
    } else {
        [a.to_bytes(), zero.to_bytes()].concat()
    };
    let mut end = Asm64::new();
    end.punframe();
    end.ret();
    code.extend(end.to_bytes());
    typed_module(
        &code,
        &Frame::fixture(),
        name,
        &[],
        &vec![1; f.signature.params.len()],
        &[],
    )
}

#[cfg(test)]
pub(super) fn high_product(a: &mut Asm64, bits: u32) {
    calls::alu::binary(a, cranelift_codegen::ir::Opcode::Umulhi, bits).unwrap();
}

/// TC144 runtime entry for one widened Placeholder. The incoming
/// Formatter remains in R2:R3. Only PCALL can consume the callable.
pub fn formatter_dispatch() -> Result<Vec<u8>, String> {
    let mut a = Asm64::new();
    a.pframe(0);
    let site = call_formatter(&mut a);
    a.punframe();
    a.ret();
    let object = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "__anka_fmt_dispatch",
        &[],
        &[1001, 1001],
        &[],
    )?;
    calls::data::attach(
        object,
        &Data::default(),
        &[],
        Some(&std::collections::BTreeMap::new()),
        Some((site, 1001)),
    )
}

// R0 points to the widened Argument. R2 holds the Formatter borrow.
fn call_formatter(a: &mut Asm64) -> u64 {
    a.pload(8, 0, 16);
    a.pload(0, 0, 0);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.pcall();
    site
}

#[cfg(test)]
pub(crate) fn ascii_caller(obj: Vec<u8>, name: &str) -> Result<Vec<u8>, String> {
    let mut data = Data::default();
    data.ascii_callback = true;
    data.callable_args.insert((name.into(), 3));
    calls::data::attach(
        obj,
        &data,
        &[],
        Some(&std::collections::BTreeMap::new()),
        None,
    )
}

#[cfg(test)]
pub(crate) use calls::{cstring::inlined_write, data::attach as attach_test};
