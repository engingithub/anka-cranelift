//! Indirect Rust results with protected references. Keep the logical offsets
//! used by CLIF. Each reference gets a separate 16-byte tagged cell after
//! the logical object. The original pointer word stores the available
//! byte count for views, never a numeric representation of the address.
use super::*;
use cranelift_codegen::ir::{Inst, StackSlot, Type};

// Only a unique, dominating result can establish a local's field types.
// Reject other writes, escaping addresses and crossed pointer/count loads.
pub(super) fn copy_loads(
    f: &Function,
    dom: &DominatorTree,
    data: &super::super::Data,
) -> std::collections::BTreeSet<Inst> {
    let d = &f.dfg;
    let ops = || f.layout.blocks().flat_map(|b| f.layout.block_insts(b));
    let callee = |i| {
        let D::Call { func_ref, .. } = d.insts[i] else {
            return None;
        };
        let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
            return None;
        };
        Some(f.params.user_named_funcs()[k].index)
    };
    let field = |v| {
        let i = d.value_def(d.resolve_aliases(v)).inst()?;
        let D::StackLoad {
            opcode: O::StackLoad,
            stack_slot,
            offset,
        } = d.insts[i]
        else {
            return None;
        };
        (d.value_type(v) == cranelift_codegen::ir::types::I64).then_some((
            i,
            stack_slot,
            u32::try_from(i32::from(offset)).ok()?,
        ))
    };
    let mut producers = BTreeMap::new();
    let mut rejected = std::collections::BTreeSet::new();
    let mut used = std::collections::BTreeSet::new();
    let mut repeated = std::collections::BTreeSet::new();
    for op in ops() {
        if let D::StackStore { stack_slot, .. } = d.insts[op] {
            rejected.insert(stack_slot);
        }
        for v in d.inst_values(op) {
            let v = d.resolve_aliases(v);
            if !used.insert(v) {
                repeated.insert(v);
            }
            let Some(def) = d.value_def(v).inst() else {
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
            let at = i32::from(offset) as u32;
            if let Some(id) = callee(op) {
                let args = d.inst_args(op);
                if args.first().is_some_and(|&a| d.resolve_aliases(a) == v)
                    && !args[1..].iter().any(|&a| d.resolve_aliases(a) == v)
                {
                    if at == 0 && data.receiver_copies.contains(&id) {
                        if producers.insert(stack_slot, op).is_some() {
                            rejected.insert(stack_slot);
                        }
                        continue;
                    }
                    if data.copy_borrows.contains(&(id, at)) {
                        continue;
                    }
                }
            }
            rejected.insert(stack_slot);
        }
    }
    ops()
        .filter_map(|call| {
            let id = callee(call)?;
            let [ptr, len] = d.inst_args(call) else {
                return None;
            };
            let (load, ss, at) = field(*ptr)?;
            let (count, other, tail) = field(*len)?;
            (ss == other
                && !rejected.contains(&ss)
                && at.checked_add(8) == Some(tail)
                && !repeated.contains(&d.resolve_aliases(*ptr))
                && data.copy_queries.contains(&(id, at))
                && f.layout.next_inst(load) == Some(count)
                && f.layout.next_inst(count) == Some(call)
                && dom.dominates(*producers.get(&ss)?, load, &f.layout))
            .then_some(load)
        })
        .collect()
}

#[derive(Clone, PartialEq)]
pub(super) struct Layout {
    pub(super) size: u32,
    pub(super) fields: Vec<(u32, Scalar)>,
}
// Field copies can address an sret or stack subrecord through
// constant additions. Follow only the same nonnegative offsets
// as the aggregate address lowerer. Layout::part checks bounds
// and rejects copies that split a protected field.
fn destination(f: &Function, dst: Value) -> (Value, u32) {
    let d = &f.dfg;
    let mut dst = d.resolve_aliases(dst);
    let mut delta = 0u32;
    while let Some(i) = d.value_def(dst).inst() {
        let D::BinaryImm64 {
            opcode: O::IaddImm,
            arg,
            imm,
        } = d.insts[i]
        else {
            break;
        };
        let Some(offset) = u32::try_from(imm.bits())
            .ok()
            .and_then(|n| delta.checked_add(n))
        else {
            break;
        };
        delta = offset;
        dst = d.resolve_aliases(arg);
    }
    (dst, delta)
}
pub(super) fn empty_triple(f: &Function, first: Inst) -> Option<(StackSlot, Value, Inst)> {
    let d = &f.dfg;
    let field = |op| {
        let D::Store {
            opcode: O::Store,
            args: [v, ptr],
            offset,
            flags,
        } = d.insts[op]
        else {
            return None;
        };
        let load = d.value_def(d.resolve_aliases(v)).inst()?;
        let D::StackLoad {
            opcode: O::StackLoad,
            stack_slot,
            offset: src,
        } = d.insts[load]
        else {
            return None;
        };
        (flags.notrap()
            && d.value_type(v) == types::I64
            && src == offset
            && f.sized_stack_slots[stack_slot].size == 24)
            .then_some((stack_slot, d.resolve_aliases(ptr), i32::from(offset), load))
    };
    let (ss, ptr, 0, load) = field(first)? else {
        return None;
    };
    let second = f.layout.next_inst(first)?;
    let third = f.layout.next_inst(second)?;
    for (op, n) in [(second, 8), (third, 16)] {
        let (s, p, off, _) = field(op)?;
        if (s, p, off) != (ss, ptr, n) {
            return None;
        }
    }
    Some((ss, ptr, load))
}

pub(super) fn empty_pair(
    f: &Function,
    first: Inst,
    out: Value,
    pairs: &BTreeMap<StackSlot, Inst>,
    dom: &DominatorTree,
) -> Option<i32> {
    let d = &f.dfg;
    let word = |i: Inst| {
        let D::Store {
            opcode: O::Store,
            args: [v, p],
            offset,
            flags,
        } = d.insts[i]
        else {
            return None;
        };
        let v = d.resolve_aliases(v);
        if !flags.notrap() || d.resolve_aliases(p) != out || d.value_type(v) != types::I64 {
            return None;
        }
        let load = d.value_def(v).inst()?;
        let D::StackLoad {
            opcode: O::StackLoad,
            stack_slot,
            offset: src,
        } = d.insts[load]
        else {
            return None;
        };
        Some((stack_slot, i32::from(src), i32::from(offset), load))
    };
    let (slot, 0, at, load) = word(first)? else {
        return None;
    };
    let (other, 8, end, tail) = word(f.layout.next_inst(first)?)? else {
        return None;
    };
    if slot != other
        || end != at + 8
        || !dom.dominates(*pairs.get(&slot)?, load, &f.layout)
        || !dom.dominates(*pairs.get(&slot)?, tail, &f.layout)
    {
        return None;
    }
    Some(at)
}

// cg_clif widens a tag-only temporary into a whole-record return.
// Match the complete terminal copy before skipping any uninitialized load.
pub(super) fn empty_result(
    f: &Function,
    store: Inst,
    out: Value,
    size: u32,
    niche: i32,
) -> Option<StackSlot> {
    use cranelift_codegen::ir::types;
    let d = &f.dfg;
    let D::StackStore {
        stack_slot,
        offset,
        arg,
        ..
    } = d.insts[store]
    else {
        return None;
    };
    if i32::from(offset) != 0
        || size < 8
        || size % 8 != 0
        || f.sized_stack_slots[stack_slot].size != size
        || d.value_type(arg) != types::I32
        || !matches!(d.insts[d.value_def(d.resolve_aliases(arg)).inst()?],
            D::UnaryImm { opcode: O::Iconst, imm } if imm.bits() == i64::from(niche))
    {
        return None;
    }
    let mut load = f.layout.next_inst(store)?;
    let mut write = load;
    for _ in 0..size / 8 {
        write = f.layout.next_inst(write)?;
    }
    for at in (0..size).step_by(8) {
        if !matches!(d.insts[load], D::StackLoad { opcode: O::StackLoad, stack_slot: ss, offset }
            if ss == stack_slot && i32::from(offset) == at as i32)
            || !matches!(d.insts[write], D::Store { opcode: O::Store, args: [v, p], offset, flags }
                if flags.notrap() && d.resolve_aliases(p) == out && i32::from(offset) == at as i32
                && d.value_type(v) == types::I64 && d.resolve_aliases(v) == d.first_result(load))
        {
            return None;
        }
        load = f.layout.next_inst(load)?;
        write = f.layout.next_inst(write)?;
    }
    (d.insts[write].opcode() == O::Return && d.inst_args(write).is_empty()).then_some(stack_slot)
}

// Per-block evidence for a direct sret constructor. A transfer of a
// complete record still uses the full layout, including every sidecar.
pub(super) struct Constructor {
    tag: Inst,
    active: Layout,
    stores: Vec<Inst>,
    check_nonnull: Option<u32>,
}
impl Constructor {
    pub(super) fn find(
        f: &Function,
        block: Block,
        out: Value,
        layout: &Layout,
        data: &super::super::Data,
    ) -> Option<Self> {
        let &(at, width, _) = data.result_arms.keys().next()?;
        let d = &f.dfg;
        let mut selected = None;
        let mut stores = Vec::new();
        for inst in f.layout.block_insts(block) {
            let D::Store {
                opcode: O::Store,
                args: [v, p],
                offset,
                flags,
            } = d.insts[inst]
            else {
                if d.insts[inst].opcode().is_call() || d.insts[inst].opcode().can_store() {
                    stores.clear();
                    selected = None;
                }
                continue;
            };
            let (root, base) = destination(f, p);
            if root != out || !flags.notrap() {
                return None;
            }
            let bits = d.value_type(v).bits();
            let off = i32::try_from(base).ok()?.checked_add(i32::from(offset))?;
            if off >= at + (width / 8) as i32 || off.checked_add((bits / 8) as i32)? <= at {
                stores.push(inst);
                continue;
            }
            if selected.is_some() || off != at || bits != width {
                return None;
            }
            let constant = match d.value_def(d.resolve_aliases(v)).inst().map(|i| d.insts[i]) {
                Some(D::UnaryImm {
                    opcode: O::Iconst,
                    imm,
                }) => Some(imm.bits()),
                _ => None,
            };
            let (fields, guard) = if let Some(c) = constant {
                (data.result_arms.get(&(at, width, c))?, None)
            } else {
                // Only a previously stored pair can prove the live arm.
                stores.clear();
                (data.nonnull_arm.as_ref()?, Some(layout.tagged(at as u32)))
            };
            selected = Some((inst, layout.variant(fields), guard));
        }
        let (tag, active, check_nonnull) = selected?;
        Some(Self {
            tag,
            active,
            stores,
            check_nonnull,
        })
    }
    // Require adjacent pointer and length stores in the selected constructor.
    pub(super) fn string_length(
        &self, f: &Function, data: &super::super::Data, inst: Inst, at: u32,
    ) -> Option<Value> {
        let d = &f.dfg;
        let D::Store { args: [tag, _], .. } = d.insts[self.tag] else { return None };
        let D::UnaryImm { opcode: O::Iconst, imm } =
            d.insts[d.value_def(d.resolve_aliases(tag)).inst()?] else { return None };
        if !data.result_strings.contains(&(imm.bits(), at))
            || !self.stores.contains(&inst)
            || !self.active.fields.contains(&(at, Scalar::Opaque))
            || !self.active.fields.contains(&(at + 8, Scalar::Int(64, false)))
        {
            return None;
        }
        let next = f.layout.next_inst(inst)?;
        let D::Store { args: [len, p], offset, .. } = d.insts[next] else { return None };
        (self.stores.contains(&next) && d.value_type(len) == cranelift_codegen::ir::types::I64
            && destination(f, p).1.checked_add_signed(offset.into()) == Some(at + 8))
            .then_some(len)
    }
    pub(super) fn write(
        &self,
        a: &mut Asm64,
        full: &Layout,
        inst: Inst,
        dst: Home,
        offset: i32,
        bits: u32,
        value: Home,
    ) -> Result<bool, String> {
        if inst == self.tag && self.check_nonnull.is_none() {
            result_address(a, dst, 0)?;
            full.clear_inactive(a, &self.active);
        }
        if bits > 64
            || !matches!(value, Home::Scalar(_))
            || !self.stores.contains(&inst)
            || !matches!(
                self.active.shared_projection(offset, bits),
                Some((_, Scalar::Int(..)))
            )
            || full.numeric_word(offset as u32)
        {
            return Ok(false);
        }
        if let Some(pos) = self.check_nonnull {
            result_address(a, dst, 8)?;
            a.pload(0, 8, pos as i32);
            a.or(0, 0, 1);
            a.cmpi(0, 0);
            guard_view(a, Cond::Ne);
            result_address(a, dst, 0)?;
            full.clear_inactive(a, &self.active);
        }
        load(a, value, 0)?;
        result_field(a, dst, offset, bits, true)?;
        Ok(true)
    }
}
fn iterator_kind(kind: Scalar) -> IterKind {
    match kind {
        Scalar::Iter(k) => k,
        Scalar::MaybeIter(k, _) => k,
        _ => unreachable!(),
    }
}
fn pointer(s: Scalar) -> bool {
    matches!(
        s,
        Scalar::UnionData
            | Scalar::Builder(..)
            | Scalar::FormatRef
            | Scalar::OpaqueField(_)
            | Scalar::Opaque
            | Scalar::DynData(_)
            | Scalar::VTable
            | Scalar::Formatter
            | Scalar::Zst(..)
            | Scalar::Closure(_, Some(true))
            | Scalar::Iterator(_)
            | Scalar::MutAggregate(_)
            | Scalar::Ref { .. }
            | Scalar::SliceRef(1)
            | Scalar::Aggregate(_)
            | Scalar::MaybeSlice(_)
            | Scalar::Optional(_, _)
            | Scalar::PtrSlots
            | Scalar::RawSlice(_)
            | Scalar::MutSlice(_)
            | Scalar::Iter(_)
            | Scalar::Thin(1, false)
            | Scalar::OptionPtr
            | Scalar::ResultView(_)
            | Scalar::MaybeIter(..)
    )
}
fn width(s: Scalar) -> u32 {
    match s {
        Scalar::Iter(_) | Scalar::MaybeIter(..) => 16,
        Scalar::OpaqueField(size) => size,
        Scalar::Int(bits, _) => bits / 8,
        _ => 8,
    }
}
#[derive(PartialEq)]
enum StorageRun {
    Bytes(u32, u32),
    Tag(u32),
}

impl Layout {
    pub(super) fn is_pre(&self) -> bool {
        self.size == 16 && self.fields == [(0, Scalar::MutAggregate(8)), (8, Scalar::Opaque)]
    }
    pub(super) fn is_formatted(&self) -> bool {
        self.size == 32
            && self.fields
                == [
                    (0, Scalar::RawSlice(1)),
                    (8, Scalar::Int(64, false)),
                    (16, Scalar::PtrSlots),
                    (24, Scalar::Int(64, false)),
                ]
    }
    pub(super) fn is_wide_iter(&self) -> bool {
        self.size == 24 && self.fields == Scalar::WIDE_FIELDS
    }
    pub(super) fn is_formatter(&self) -> bool {
        matches!(
            self.fields.as_slice(),
            [
                (0, Scalar::DynData(true)),
                (8, Scalar::VTable),
                (16, Scalar::Int(64, false))
            ]
        )
    }
    pub(super) fn optional_byte_iter() -> Self {
        Self {
            size: 16,
            fields: Scalar::iter_group_fields(16),
        }
    }
    fn byte_iter(&self) -> bool {
        self.size == 16 && self.fields == [(0, Scalar::Iter(IterKind::Plain(1)))]
    }
    pub(super) fn is_optional_iter(&self) -> bool {
        self.size == 16 && matches!(self.fields.as_slice(), [(0, Scalar::MaybeIter(_, None))])
    }

    pub(super) fn argument(s: Scalar, data: &super::super::Data) -> Option<Self> {
        match s {
            Scalar::IterGroup(id, _)
            | Scalar::Typed(id)
            | Scalar::OwnedRecord(id)
            | Scalar::Closure(id, _) => {
                let (size, fields) = data.layouts.get(id as usize)?;
                Some(Self {
                    size: *size,
                    fields: fields.clone(),
                })
            }
            Scalar::Builder(size, fmt, bytes, word) => {
                let mut fields = vec![(fmt, Scalar::Formatter)];
                if let Some(at) = word {
                    fields.push((at, Scalar::Int(64, false)));
                }
                for at in 0..size {
                    if bytes & (1 << at) != 0 {
                        fields.push((at, Scalar::Int(8, false)));
                    }
                }
                fields.sort_by_key(|f| f.0);
                Some(Self { size, fields })
            }
            Scalar::NestedAggregate(n) => Some(Self {
                size: 8,
                fields: vec![(0, Scalar::Aggregate(n))],
            }),
            Scalar::SliceReceiver(stride) | Scalar::SliceRef(stride) => Some(Self {
                size: 16,
                fields: vec![(0, Scalar::RawSlice(stride)), (8, Scalar::Int(64, false))],
            }),
            Scalar::SlicePair(x, y) => Some(Self::pair(x, y)),
            Scalar::CountedIter(size, at, kind, _) => Some(Self {
                size,
                fields: Scalar::counted_fields(size, at, Scalar::Iter(kind)),
            }),
            Scalar::IterPair(size, pair, _) => Some(Self {
                size,
                fields: Scalar::paired_fields(size, pair),
            }),
            Scalar::WideIter => Some(Self {
                size: 24,
                fields: Scalar::WIDE_FIELDS.to_vec(),
            }),
            Scalar::FlaggedIter => Some(Self {
                size: 24,
                fields: Scalar::FLAGGED_FIELDS.to_vec(),
            }),

            _ => None,
        }
    }
    fn pair(x: u32, y: u32) -> Self {
        Self {
            size: 32,
            fields: vec![
                (0, Scalar::RawSlice(x)),
                (8, Scalar::Int(64, false)),
                (16, Scalar::RawSlice(y)),
                (24, Scalar::Int(64, false)),
            ],
        }
    }
    pub(super) fn from(ret: &Returns) -> Option<Self> {
        if let Returns::Record(size, fields) = ret {
            Some(Self {
                size: *size,
                fields: fields.clone(),
            })
        } else {
            None
        }
    }
    pub(super) fn plain(&self) -> bool {
        let mut end = 0;
        for &(off, kind) in &self.fields {
            if off > end || !matches!(kind, Scalar::Int(..)) {
                return false;
            }
            end = end.max(off + width(kind));
        }
        end == self.size
    }
    pub(super) fn is_pad(&self) -> bool {
        self.size == 24
            && self.fields
                == [
                    (0, Scalar::DynData(true)),
                    (8, Scalar::VTable),
                    (16, Scalar::MutAggregate(1)),
                ]
    }
    pub(super) fn physical(&self) -> u32 {
        // Three tags after the logical payload, then the persistent
        // Write table. Its lifetime is the caller's adapter slot.
        if self.is_pad() {
            return 160;
        }
        self.tagged(self.size)
    }
    // Only project complete, unambiguous fields. Integer bytes stay
    // at rustc offsets, pointer fields use the full layout's tag table.
    pub(super) fn shared_projection(&self, offset: i32, bits: u32) -> Option<(i32, Scalar)> {
        let at = u32::try_from(offset).ok()?;
        if !matches!(bits, 8 | 16 | 32 | 64) {
            return None;
        }
        let mut hits = self
            .fields
            .iter()
            .filter(|&&(p, k)| p < at + bits / 8 && at < p + width(k));
        // Different numeric variants can cover a complete integer word.
        // No overlapping pointer field may participate in this projection.
        if self.fields.contains(&(at, Scalar::Int(bits, false)))
            && hits.clone().all(|&(_, k)| matches!(k, Scalar::Int(..)))
        {
            return Some((offset, Scalar::Int(bits, false)));
        }
        let &(pos, k) = hits.next()?;
        if hits.next().is_some() || pos != at || width(k) * 8 != bits {
            return None;
        }
        match k {
            Scalar::Opaque => Some((self.tagged(at) as i32, k)),
            Scalar::Int(..) => Some((offset, Scalar::Int(bits, false))),
            _ => None,
        }
    }
    fn numeric_bytes(&self, at: u32, n: u32) -> bool {
        (at..at + n).all(|x| {
            self.fields
                .iter()
                .any(|&(p, k)| matches!(k, Scalar::Int(..)) && p <= x && x < p + width(k))
        })
    }
    pub(super) fn numeric_word(&self, at: u32) -> bool {
        self.fields.iter().all(|&(pos, s)| {
            pos >= at + 8 || pos + width(s) <= at || matches!(s, Scalar::Int(..) | Scalar::IterTag)
        })
    }
    pub(super) fn tagged(&self, offset: u32) -> u32 {
        let preceding = self
            .fields
            .iter()
            .filter(|(at, s)| *at < offset && pointer(*s))
            .count();
        super::super::Data::tag_offset(self.size, preceding as u32)
            .expect("validated record extent")
    }
    pub(super) fn in_place(&self, at: u32, child: &Self) -> bool {
        self.part(at, child.size).as_ref() == Ok(child)
            && child
                .fields
                .iter()
                .all(|&(off, k)| !pointer(k) || self.tagged(at + off) == at + child.tagged(off))
    }
    pub(super) fn variant(&self, fields: &[(u32, Scalar)]) -> Self {
        Self {
            size: self.size,
            fields: fields.to_vec(),
        }
    }
    // Reused result storage may still carry another variant's authority.
    // Physical offsets always come from the full layout.
    pub(super) fn clear_inactive(&self, a: &mut Asm64, variant: &Self) {
        a.movi(8, 0);
        a.movi(9, 0);
        for &(at, s) in &self.fields {
            if pointer(s) && !variant.fields.contains(&(at, s)) {
                a.pstore(8, 0, self.tagged(at) as i32);
            }
        }
    }
    pub(super) fn part(&self, base: u32, size: u32) -> Result<Self, String> {
        let end = base
            .checked_add(size)
            .filter(|&n| n <= self.size)
            .ok_or("record copy bounds")?;
        let mut fields = vec![];
        for &(at, s) in &self.fields {
            let last = at
                + if matches!(
                    s,
                    Scalar::PtrSlots
                        | Scalar::RawSlice(_)
                        | Scalar::MutSlice(_)
                        | Scalar::MaybeSlice(_)
                ) {
                    16
                } else {
                    width(s)
                };
            if at >= end || last <= base {
                continue;
            }
            if at < base || last > end {
                return Err("partial record field copy".into());
            }
            if matches!(s, Scalar::MaybeIter(_, Some((delta,_))) if at+delta+4>end) {
                return Err("missing outer iterator tag".into());
            }
            if matches!(
                s,
                Scalar::UnionData
                    | Scalar::ResultView(_)
                    | Scalar::IterTag
                    | Scalar::Thin(1, false)
                    | Scalar::OptionPtr
                    | Scalar::MaybeSlice(_)
                    | Scalar::Optional(_, _)
            ) && (base != 0 || size != self.size)
            {
                return Err("partial result payload copy".into());
            }
            fields.push((at - base, s));
        }
        Ok(Self { size, fields })
    }
    // Option<FlatMap> uses an integer niche in the adapter state,
    // independent of the nullable cursor inside Fuse.
    fn payload_niche(&self, child: &Self) -> Option<(u32, i16)> {
        let &(0, Scalar::MaybeIter(kind, Some(tag))) = self.fields.first()? else {
            return None;
        };
        (self.size == child.size
            && child.fields.first() == Some(&(0, Scalar::MaybeIter(kind, None)))
            && self.fields[1..] == child.fields[1..])
            .then_some(tag)
    }
    // Normalize only the numeric runs between protected tags. Rustc
    // can expose the same bytes as a word, smaller fields, or overlapping
    // integer alternatives. Padding and pointer positions stay distinct.
    fn storage_map(&self, erase: bool) -> Option<Vec<StorageRun>> {
        let mut runs = Vec::new();
        for (i, &(at, k)) in self.fields.iter().enumerate() {
            let end = at.checked_add(width(k))?;
            if end > self.size {
                return None;
            }
            if let Some(last) = runs.last_mut() {
                match last {
                    StorageRun::Bytes(start, stop)
                        if at >= *start && at <= *stop && matches!(k, Scalar::Int(..)) =>
                    {
                        *stop = (*stop).max(end);
                        continue;
                    }
                    StorageRun::Bytes(_, stop) if at < *stop => return None,
                    StorageRun::Tag(pos) if at < *pos + 8 => return None,
                    _ => {}
                }
            }
            runs.push(match k {
                Scalar::Int(..) => StorageRun::Bytes(at, end),
                Scalar::Opaque => StorageRun::Tag(at),
                // An opaque consumer needs the tag and count, not the
                // checked span. No conversion in the opposite direction.
                Scalar::RawSlice(_) | Scalar::MutSlice(_)
                    if erase
                        && self.fields.get(i + 1) == Some(&(at + 8, Scalar::Int(64, false))) =>
                {
                    StorageRun::Tag(at)
                }
                Scalar::Ref { .. }
                | Scalar::Aggregate(_)
                | Scalar::MutAggregate(_)
                | Scalar::SliceRef(1)
                | Scalar::Zst(..)
                    if erase =>
                {
                    StorageRun::Tag(at)
                }
                _ => return None,
            });
        }
        Some(runs)
    }
    // Same-type MaybeUninit moves do not select a Rust variant. A scalar
    // and a pointer at the same logical offset use distinct physical cells.
    // Normalize numeric runs alone, keeping holes and every tag separate.
    // R4/R2 hold payloads. R6/R8 hold their separately checked tag tables.
    pub(super) fn move_element(&self, a: &mut Asm64) -> Result<(), String> {
        let mut bytes = self.clone();
        bytes.fields.retain(|&(_, kind)| kind != Scalar::Opaque);
        for run in bytes.storage_map(false).ok_or("invalid move payload")? {
            let StorageRun::Bytes(mut at, end) = run else {
                return Err("unexpected move tag".into());
            };
            while at < end {
                let n = [8, 4, 2, 1]
                    .into_iter()
                    .find(|n| at % n == 0 && end - at >= *n)
                    .unwrap();
                a.movi(12, at as i32);
                a.padd(10, 4, 12);
                a.pread(0, 10, u64::from(n));
                a.padd(10, 2, 12);
                a.pwrite(0, 10, u64::from(n));
                at += n;
            }
        }
        for &(at, kind) in &self.fields {
            if kind == Scalar::Opaque {
                let tag = (self.tagged(at) - self.size.next_multiple_of(16)) as i32;
                a.pload(10, 6, tag);
                a.pstore(10, 8, tag);
            }
        }
        Ok(())
    }
    fn erases_to(&self, dst: &Self) -> bool {
        self.size == dst.size
            && self
                .storage_map(true)
                .is_some_and(|source| dst.storage_map(false).as_ref() == Some(&source))
    }

    fn accepts_erasure(lane: Scalar) -> bool {
        matches!(
            lane,
            Scalar::Typed(_) | Scalar::OwnedRecord(_) | Scalar::Closure(_, None | Some(false))
        )
    }

    // Match relative fields including each iterator kind and stride.
    // A larger allocation alone cannot establish a nested record.
    // Some enum layouts list more than one integer width at a field.
    // A narrower map is compatible only if it retains every tag and
    // every declared child field at its exact logical position.
    fn matches_projection(&self, child: &Self) -> bool {
        self == child
            || (self.size == child.size
                && self.fields.len() > child.fields.len()
                && child.fields.iter().all(|f| self.fields.contains(f))
                && self.fields.iter().all(|f| {
                    child.fields.contains(f)
                        || matches!(f.1, Scalar::Int(..))
                            && child.fields.iter().any(|&(o, k)| {
                                o == f.0 && matches!(k, Scalar::Int(..)) && width(k) >= width(f.1)
                            })
                }))
    }
    pub(super) fn contains_layout(&self, child: &Self) -> bool {
        if self.size <= child.size {
            return false;
        }
        if self
            .part(0, child.size)
            .ok()
            .and_then(|p| p.payload_niche(child))
            .is_some()
        {
            return true;
        }
        if child.byte_iter()
            && self.fields.first() == Some(&(0, Scalar::MaybeIter(IterKind::Plain(1), None)))
        {
            return true;
        }
        // Anchor on a protected field rather than testing every scalar
        // word of a potentially large adapter.
        let Some(&(offset, kind)) = child.fields.iter().find(|(_, kind)| pointer(*kind)) else {
            return false;
        };
        self.fields.iter().any(|&(at, s)| {
            (s == kind || (kind == Scalar::Opaque && pointer(s)))
                && at.checked_sub(offset).is_some_and(|base| {
                    self.part(base, child.size)
                        .is_ok_and(|part| part.matches_projection(child) || part.erases_to(child))
                })
        })
    }
    pub(super) fn field(&self, at: u32, bits: u32) -> Result<Option<Scalar>, String> {
        let end = at
            .checked_add(bits / 8)
            .filter(|&n| n <= self.size)
            .ok_or("record field bounds")?;
        for &(pos, s) in &self.fields {
            if matches!(s, Scalar::OpaqueField(_)) && pos < end && pos + width(s) > at {
                return Err("opaque state byte access".into());
            }
            if pointer(s) && pos < end && pos + 8 > at {
                if at == pos && bits == 64 {
                    return Ok(Some(s));
                }
                return Err("partial protected field".into());
            }
        }
        Ok(None)
    }
}

// A returned descriptor (align_to, as_chunks) may enter a loop before
// a typed consumer is visible. Seed SSA joins from exact pointer loads.
// Follow stack copies separately to find niche-tested slots holding an
// optional shared slice or a single cursor. These hints reserve storage
// only. Each incoming store still checks for a protected view or zero.
pub(super) fn slice_sources(
    f: &Function,
    layouts: &BTreeMap<StackSlot, Layout>,
    slices: &mut BTreeMap<Value, bool>,
    optional: &mut std::collections::BTreeSet<StackSlot>,
) {
    use cranelift_codegen::ir::condcodes::IntCC;
    use std::collections::BTreeSet;
    if layouts.is_empty() {
        return;
    }
    let d = &f.dfg;
    let reload = |v| {
        let i = d.value_def(d.resolve_aliases(v)).inst()?;
        let D::StackLoad {
            opcode: O::StackLoad,
            stack_slot,
            offset,
        } = d.insts[i]
        else {
            return None;
        };
        (d.value_type(v) == cranelift_codegen::ir::types::I64)
            .then_some((stack_slot, i32::from(offset)))
    };
    let mut tested = BTreeSet::new();
    let mut copies = BTreeMap::<_, Vec<_>>::new();
    let mut pending = Vec::new();
    for b in f.layout.blocks() {
        for i in f.layout.block_insts(b) {
            match d.insts[i] {
                D::StackLoad {
                    opcode: O::StackLoad,
                    ..
                } => {
                    let v = d.first_result(i);
                    let Some((slot, at)) = reload(v) else {
                        continue;
                    };
                    match layouts
                        .get(&slot)
                        .and_then(|l| l.field(at as u32, 64).ok().flatten())
                    {
                        Some(Scalar::RawSlice(_)) => {
                            slices.insert(v, false);
                            pending.push((slot, at));
                        }
                        Some(Scalar::MutSlice(_)) => {
                            slices.insert(v, true);
                        }
                        _ => {}
                    }
                }
                D::IntCompareImm {
                    cond: IntCC::Equal | IntCC::NotEqual,
                    arg,
                    imm,
                    ..
                } if imm.bits() == 0 => {
                    if let Some((slot, 0)) = reload(arg) {
                        tested.insert(slot);
                    }
                }
                D::StackStore {
                    arg,
                    stack_slot,
                    offset,
                    ..
                } if i32::from(offset) == 0
                    && matches!(f.sized_stack_slots[stack_slot].size, 8 | 16) =>
                {
                    if let Some(src) = reload(arg) {
                        copies.entry(src).or_default().push(stack_slot);
                    }
                }
                _ => {}
            }
        }
    }
    while let Some(src) = pending.pop() {
        for dst in copies.remove(&src).unwrap_or_default() {
            if tested.contains(&dst) {
                optional.insert(dst);
            }
            pending.push((dst, 0));
        }
    }
}

pub(super) fn count(f: &Function, v: Value) -> Result<u32, String> {
    let d = &f.dfg;
    if let Some(i) = d.value_def(d.resolve_aliases(v)).inst() {
        if let D::UnaryImm {
            opcode: O::Iconst,
            imm,
        } = d.insts[i]
        {
            if let Ok(n @ 1..=4080) = u32::try_from(imm.bits()) {
                return Ok(n);
            }
        }
    }
    Err("expected constant record copy size".into())
}

// Some branches spill a chosen slice before reborrowing it. Require
// every slice store to use a complete argument or call result pair. A
// separate integer may follow the pair or precede a shared byte slice.
// Reject address-taken slots and mismatched pointer/length pairs.
pub(super) fn slice_joins(
    f: &Function,
    inputs: &BTreeMap<Value, (Value, u32, bool)>,
) -> BTreeMap<StackSlot, Layout> {
    let mut joins = BTreeMap::new();
    if inputs.len() < 2 {
        return joins;
    }
    let d = &f.dfg;
    let mut sources = BTreeMap::new();
    let mut rejected = std::collections::BTreeSet::new();
    // A 24-byte tuple can also start with a scalar and end in a shared
    // slice. No slot may alternate layouts, even on disjoint paths.
    let mut trailing = std::collections::BTreeSet::new();
    for b in f.layout.blocks() {
        let mut stores = f.layout.block_insts(b).peekable();
        while let Some(i) = stores.next() {
            match d.insts[i] {
                D::StackLoad {
                    opcode: O::StackAddr,
                    stack_slot,
                    ..
                } => {
                    rejected.insert(stack_slot);
                }
                D::StackStore {
                    stack_slot,
                    offset,
                    arg,
                    ..
                } if matches!(f.sized_stack_slots[stack_slot].size, 16 | 24) => {
                    let size = f.sized_stack_slots[stack_slot].size;
                    let at = i32::from(offset);
                    let word = size == 24 && d.value_type(arg) == cranelift_codegen::ir::types::I64;
                    if word && at == 16 {
                        trailing.insert(stack_slot);
                        continue;
                    }
                    if at != 0 {
                        rejected.insert(stack_slot);
                        continue;
                    }
                    let mut ptr = d.resolve_aliases(arg);
                    let leading = word && !inputs.contains_key(&ptr);
                    if leading {
                        // Require all three words together on each incoming path.
                        match stores.peek().map(|&j| d.insts[j]) {
                            Some(D::StackStore { stack_slot: ss, offset, arg, .. })
                                if ss == stack_slot && i32::from(offset) == 8 =>
                            {
                                ptr = d.resolve_aliases(arg);
                                stores.next();
                            }
                            _ => {
                                rejected.insert(stack_slot);
                                continue;
                            }
                        }
                    }
                    let Some(&(len, width, write)) = inputs.get(&ptr) else {
                        rejected.insert(stack_slot);
                        continue;
                    };
                    let paired = stores.peek().is_some_and(|&j| match d.insts[j] {
                        D::StackStore {
                            stack_slot: slot,
                            offset: tail,
                            arg: count,
                            ..
                        } => {
                            slot == stack_slot
                                && i32::from(tail) == if leading { 16 } else { 8 }
                                && d.resolve_aliases(count) == len
                        }
                        _ => false,
                    });
                    if !paired || (leading && (width != 1 || write)) {
                        rejected.insert(stack_slot);
                        continue;
                    }
                    stores.next();
                    let (first, n, w, old_leading) =
                        *sources.entry(stack_slot).or_insert((ptr, width, write, leading));
                    if (n, w, old_leading) != (width, write, leading) {
                        rejected.insert(stack_slot);
                    } else if first != ptr {
                        let kind = if write {
                            Scalar::MutSlice(width)
                        } else {
                            Scalar::RawSlice(width)
                        };
                        joins.insert(
                            stack_slot,
                            Layout {
                                size,
                                fields: if leading {
                                    vec![
                                        (0, Scalar::Int(64, false)),
                                        (8, kind),
                                        (16, Scalar::Int(64, false)),
                                    ]
                                } else if size == 24 {
                                    vec![
                                        (0, kind),
                                        (8, Scalar::Int(64, false)),
                                        (16, Scalar::Int(64, false)),
                                    ]
                                } else {
                                    vec![(0, kind), (8, Scalar::Int(64, false))]
                                },
                            },
                        );
                    }
                }
                _ => {}
            }
        }
    }
    joins.retain(|s, _| {
        !rejected.contains(s) && !(trailing.contains(s) && sources[s].3)
    });
    joins
}

#[test]
fn link_rs031_leading_slice_layout() {
    use cranelift_codegen::{
        cursor::{Cursor, FuncCursor},
        ir::{InstBuilder, StackSlotData, StackSlotKind, types::I64},
    };
    let mut f = Function::new();
    let b = f.dfg.make_block();
    f.layout.append_block(b);
    let [a, n, p, m, code] = std::array::from_fn(|_| f.dfg.append_block_param(b, I64));
    let [valid, crossed, mixed, overwritten, addressed] = std::array::from_fn(|_| {
        f.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 24, 3))
    });
    let mut c = FuncCursor::new(&mut f);
    c.goto_bottom(b);
    for slot in [valid, crossed, mixed, overwritten, addressed] {
        c.ins().stack_store(code, slot, 0);
        c.ins().stack_store(a, slot, 8);
        c.ins().stack_store(n, slot, 16);
        if slot == mixed {
            c.ins().stack_store(p, slot, 0);
            c.ins().stack_store(m, slot, 8);
        } else {
            c.ins().stack_store(code, slot, 0);
            c.ins().stack_store(p, slot, 8);
            c.ins().stack_store(if slot == crossed { n } else { m }, slot, 16);
        }
    }
    c.ins().stack_store(n, overwritten, 16);
    c.ins().stack_addr(I64, addressed, 0);
    let inputs = |width, write| BTreeMap::from([(a, (n, width, write)), (p, (m, width, write))]);
    let layouts = slice_joins(&f, &inputs(1, false));
    assert_eq!(layouts.len(), 1);
    assert!(layouts[&valid].fields.contains(&(8, Scalar::RawSlice(1))));
    assert!(slice_joins(&f, &inputs(2, false)).is_empty());
    assert!(slice_joins(&f, &inputs(1, true)).is_empty());
}

fn entry_root(f: &Function) -> impl Fn(Value) -> Option<Value> + '_ {
    let d = &f.dfg;
    // A typed input can be reloaded separately for each access.
    // Only follow a private, single-store pointer spill of an entry argument.
    let inputs = d.block_params(f.layout.entry_block().unwrap());
    let mut spills = BTreeMap::new();
    for block in f.layout.blocks() {
        for i in f.layout.block_insts(block) {
            match d.insts[i] {
                D::StackStore {
                    stack_slot,
                    arg,
                    offset,
                    ..
                } => {
                    let v = d.resolve_aliases(arg);
                    let input = (i32::from(offset) == 0
                        && f.sized_stack_slots[stack_slot].size == 8
                        && d.value_type(v) == types::I64
                        && inputs.contains(&v))
                    .then_some(v);
                    spills
                        .entry(stack_slot)
                        .and_modify(|old| *old = None)
                        .or_insert(input);
                }
                D::StackLoad {
                    opcode: O::StackAddr,
                    stack_slot,
                    ..
                } => {
                    spills.insert(stack_slot, None);
                }
                _ => {}
            }
        }
    }
    move |v| {
        let v = d.resolve_aliases(v);
        if inputs.contains(&v) {
            return Some(v);
        }
        match d.insts[d.value_def(v).inst()?] {
            D::StackLoad {
                opcode: O::StackLoad,
                stack_slot,
                offset,
            } if i32::from(offset) == 0 && d.value_type(v) == types::I64 => {
                spills.get(&stack_slot).copied().flatten()
            }
            _ => None,
        }
    }
}

// Seed from the Rust signatures, then follow whole-slot copies backwards
// from a known destination and forwards from typed arguments and locals.
pub(super) fn slots(
    f: &Function,
    params: &[Option<Scalar>],
    incoming: bool,
    ret: &Returns,
    imports: &Imports,
    data: &super::super::Data,
    concrete: &BTreeMap<Inst, Vec<Option<Scalar>>>,
    origin: impl Fn(Value) -> Option<StackSlot>,
    source_value: impl Fn(Value) -> Option<Value>,
    aggregates: &mut std::collections::BTreeSet<StackSlot>,
    erased_captures: &mut std::collections::BTreeSet<StackSlot>,
) -> Result<BTreeMap<StackSlot, Layout>, String> {
    let d = &f.dfg;
    let output = Layout::from(ret);
    let mut slots = BTreeMap::new();
    let addr = |v| {
        let i = d.value_def(d.resolve_aliases(v)).inst()?;
        if let D::StackLoad {
            opcode: O::StackAddr,
            stack_slot,
            offset,
        } = d.insts[i]
        {
            Some((stack_slot, u32::try_from(i32::from(offset)).ok()?))
        } else {
            None
        }
    };
    let stack_word = |v, at: i32, size| {
        let j = d.value_def(d.resolve_aliases(v)).inst()?;
        let D::StackLoad {
            opcode: O::StackLoad,
            stack_slot,
            offset,
        } = d.insts[j]
        else {
            return None;
        };
        (i32::from(offset) == at
            && d.value_type(v) == cranelift_codegen::ir::types::I64
            && f.sized_stack_slots[stack_slot].size == size)
            .then_some(stack_slot)
    };
    let pair_source = |v, at| stack_word(v, at, 16);
    // Inlined Fuse::clone may forward both cursor words through local
    // pairs before storing them at the start of a FlatMap result.
    if matches!(
        output.as_ref().and_then(|l| l.fields.first()),
        Some((0, Scalar::MaybeIter(IterKind::Plain(1), None)))
    ) {
        let out = d.block_params(f.layout.entry_block().unwrap())[0];
        let mut pairs = vec![];
        for b in f.layout.blocks() {
            let mut stores = f.layout.block_insts(b).peekable();
            while let Some(i) = stores.next() {
                let dest = |inst| match d.insts[inst] {
                    D::Store {
                        opcode: O::Store,
                        args: [v, p],
                        offset,
                        ..
                    } if d.resolve_aliases(p) == out => Some((None, i32::from(offset), v)),
                    D::StackStore {
                        stack_slot,
                        offset,
                        arg,
                        ..
                    } if f.sized_stack_slots[stack_slot].size == 16 => {
                        Some((Some(stack_slot), i32::from(offset), arg))
                    }
                    _ => None,
                };
                let Some((dst, 0, x)) = dest(i) else {
                    continue;
                };
                let Some((other, 8, y)) = stores.peek().and_then(|&j| dest(j)) else {
                    continue;
                };
                if other != dst {
                    continue;
                }
                if let Some(slot) = pair_source(x, 0).filter(|&s| pair_source(y, 8) == Some(s)) {
                    pairs.push((dst, slot));
                }
            }
        }
        loop {
            let n = slots.len();
            for &(dst, slot) in &pairs {
                if dst.is_none_or(|d| slots.contains_key(&d)) {
                    slots.insert(slot, Layout::optional_byte_iter());
                }
            }
            if n == slots.len() {
                break;
            }
        }
    }
    // A return join can write just the null niche on one path. Use
    // the typed record layout for both words of the return place.
    if let Returns::MaybeIter(k) = ret {
        for b in f.layout.blocks() {
            let Some(term) = f.layout.last_inst(b) else {
                continue;
            };
            if d.insts[term].opcode() != O::Return {
                continue;
            }
            let [x, y] = d.inst_args(term) else { continue };
            if let Some(slot) = pair_source(*x, 0).filter(|&s| pair_source(*y, 8) == Some(s)) {
                slots.insert(
                    slot,
                    Layout {
                        size: 16,
                        fields: vec![(0, Scalar::MaybeIter(*k, None))],
                    },
                );
            }
        }
    }
    let mut captures = vec![];
    let mut forward = vec![];
    let inputs = d.block_params(f.layout.entry_block().unwrap());
    let first = usize::from(has_sret(&f.signature));
    let mut roots = BTreeMap::new();
    for (index, &arg) in Scalar::clif_inputs(params, first) {
        if let Some(kind) = arg {
            // An erased argument can still have a Rust-proven referent.
            // Match the direct input indexing used by the entry spills.
            let layout = Layout::argument(kind, data).or_else(|| {
                if !matches!(kind, Scalar::Opaque | Scalar::Thin(0, false)) {
                    return None;
                }
                data.borrowed_inputs
                    .get(&(index - first))
                    .and_then(|&lane| Layout::argument(lane, data))
            });
            if let Some(layout) = layout {
                if let Some(&input) = inputs.get(index) {
                    roots.insert(input, layout);
                }
            }
        }
    }
    let explicit = Scalar::clif_count(params);
    if first + explicit + usize::from(incoming) != inputs.len() {
        roots.clear();
    }
    let mut copies = vec![];
    let mut nested = vec![];
    let mut moves = vec![];
    let mut pairs = vec![];
    let mut addresses = std::collections::BTreeSet::new();
    for b in f.layout.blocks() {
        for i in f.layout.block_insts(b) {
            match d.insts[i] {
                D::Store {
                    opcode: O::Store,
                    args: [first, dst],
                    offset,
                    ..
                } if i32::from(offset) == 0 => {
                    if let Some((target, start)) = addr(dst) {
                        moves.push((target, start, first, i));
                    }
                }
                D::StackLoad {
                    opcode: O::StackAddr,
                    stack_slot,
                    ..
                } => {
                    addresses.insert(stack_slot);
                }
                D::StackStore {
                    opcode: O::StackStore,
                    stack_slot,
                    offset,
                    arg,
                } if i32::from(offset) == 0 && d.value_type(arg) == types::I64 => {
                    if let Some(src) = stack_word(arg, 0, 24) {
                        pairs.push((stack_slot, src, i));
                    }
                }
                _ => {}
            }
            if let D::StackStore {
                stack_slot,
                offset,
                arg,
                ..
            } = d.insts[i]
            {
                if let Some((child, 0)) = addr(arg).filter(|_| d.value_type(arg).bits() == 64) {
                    captures.push((stack_slot, i32::from(offset), child));
                }
            }
            let D::Call { func_ref, .. } = d.insts[i] else {
                continue;
            };
            let args = d.inst_args(i);
            match d.ext_funcs[func_ref].name {
                ExternalName::User(key) => {
                    let id = f.params.user_named_funcs()[key].index;
                    if let Some((_, params, _, _)) = imports.get(&id) {
                        let params = concrete.get(&i).unwrap_or(params);
                        let sret = has_sret(&d.signatures[d.ext_funcs[func_ref].signature]);
                        for (k, p) in Scalar::clif_inputs(params, usize::from(sret)) {
                            if k == usize::from(sret) && *p == Some(Scalar::Opaque) {
                                if let Some((ss, 0)) = args.get(k).and_then(|&v| addr(v)) {
                                    if let Some(layout) = data
                                        .shared_arguments
                                        .get(&id)
                                        .and_then(|&lane| Layout::argument(lane, data))
                                    {
                                        if f.sized_stack_slots[ss].size==layout.size && layout.fields==[(0,Scalar::Opaque),(8,Scalar::Int(64,false))]
                                            && f.layout.blocks().any(|b|f.layout.block_insts(b).any(|op|matches!(d.insts[op],
                                                D::StackStore{stack_slot,offset,arg,..} if stack_slot==ss && i32::from(offset)==0 && pair_source(arg,0).is_some()))) {
                                            slots.entry(ss).or_insert(layout);
                                        }
                                    }
                                }
                            }
                            if data.single_refs.contains(&(id, k - usize::from(sret)))
                                && args.get(k + 1).is_some_and(|&v| count(f, v) == Ok(1))
                            {
                                if let Some((ss, 0)) = args.get(k).and_then(|&v| addr(v)) {
                                    if f.sized_stack_slots[ss].size == 8 {
                                        slots.entry(ss).or_insert(Layout {
                                            size: 8,
                                            fields: vec![(0, Scalar::Opaque)],
                                        });
                                    }
                                }
                            }
                            // The fold accumulator precedes a complete pair of shared views.
                            if let (Some(Scalar::SlicePair(x, y)), Some((slot, 8))) = (
                                p,
                                args.get(k)
                                    .and_then(|&v| addr(v))
                                    .filter(|(s, _)| f.sized_stack_slots[*s].size == 40),
                            ) {
                                let mut layout = Layout::pair(*x, *y);
                                layout.size = 40;
                                for (at, _) in &mut layout.fields {
                                    *at += 8;
                                }
                                if slots
                                    .insert(slot, layout.clone())
                                    .is_some_and(|old| old != layout)
                                {
                                    return Err("inconsistent fold record".into());
                                }
                            }
                            if let (Some(layout), Some(slot)) = (
                                p.and_then(|s| Layout::argument(s, data)),
                                args.get(k).and_then(|&v| origin(v)),
                            ) {
                                if f.sized_stack_slots[slot].size > layout.size {
                                    // A prefix borrow cannot define the parent. Require
                                    // independent evidence from a full-size producer.
                                    if data.drop_vec.contains_key(&id)
                                        && data
                                            .drop_root
                                            .and_then(|k| Layout::argument(k, data))
                                            .is_some_and(|root| {
                                                root.size == f.sized_stack_slots[slot].size
                                            })
                                    {
                                        continue;
                                    }
                                    nested.push((
                                        slot,
                                        layout,
                                        p.is_some_and(Layout::accepts_erasure),
                                    ));
                                } else if p.is_some_and(Layout::accepts_erasure)
                                    && slots.get(&slot).is_some_and(|old| old.erases_to(&layout))
                                {
                                    // Retain the producer's richer storage contract.
                                    continue;
                                } else if f.sized_stack_slots[slot].size != layout.size
                                    || slots
                                        .insert(slot, layout.clone())
                                        .is_some_and(|old| old != layout)
                                {
                                    return Err("inconsistent record argument slot".into());
                                }
                            }
                        }
                    }
                    let Some(layout) = imports.get(&id).and_then(|t| Layout::from(&t.2)) else {
                        continue;
                    };
                    if let Some((s, 0)) = args.first().and_then(|&v| addr(v)) {
                        if f.sized_stack_slots[s].size != layout.size
                            || slots
                                .insert(s, layout.clone())
                                .is_some_and(|old| old != layout)
                        {
                            return Err("inconsistent record call slot".into());
                        }
                    }
                }
                ExternalName::LibCall(LibCall::Memcpy) => {
                    if let [dst, src, n] = *args {
                        if let Some((target, 0)) = addr(dst) {
                            let (base, delta) = destination(f, src);
                            forward.push((target, base, delta, n, i));
                        }
                        if let Some((s, 0)) = addr(src) {
                            let (dst, delta) = destination(f, dst);
                            copies.push((dst, delta, s, n))
                        }
                    }
                }
                _ => {}
            }
        }
    }
    // A tuple temporary may have no ABI of its own. Require a complete
    // typed prefix and a contiguous initialization of the remaining fields
    // in this block. Only reserve storage here. The normal move checks
    // still validate every stored value and every downstream projection.
    let combined = |known: &BTreeMap<StackSlot, Layout>, target, head: &Layout, inst| {
        let size = f.sized_stack_slots[target].size;
        let split = head.size;
        if split >= size || split % 8 != 0 {
            return None;
        }
        let mut fields = head.fields.clone();
        let mut pos = split;
        let mut next = inst;
        let mut owner = None;
        while pos < size {
            next = f.layout.next_inst(next)?;
            match d.insts[next] {
                D::StackLoad { .. }
                | D::UnaryImm {
                    opcode: O::Iconst, ..
                } => continue,
                // rustc unrolls small copies into aligned words. Each word
                // must come from the same offset in one typed parent, even
                // when it passed through a unique stack spill.
                D::Store {
                    opcode: O::Store,
                    args: [word, ptr],
                    offset,
                    flags,
                } if flags.notrap() && flags.aligned() => {
                    if addr(ptr)? != (target, split)
                        || i32::from(offset) != (pos - split) as i32
                        || d.value_type(word) != types::I64
                    {
                        return None;
                    }
                    let load = d.value_def(source_value(word)?).inst()?;
                    let D::Load {
                        opcode: O::Load,
                        arg,
                        offset: off,
                        flags: read,
                        ..
                    } = d.insts[load]
                    else {
                        return None;
                    };
                    let (slot, at) = addr(arg)?;
                    if !read.notrap()
                        || !read.aligned()
                        || at != split
                        || off != offset
                        || owner.replace(slot).is_some_and(|s| s != slot)
                    {
                        return None;
                    }
                    let parent = known.get(&slot)?;
                    if parent.size != size {
                        return None;
                    }
                    let (_, kind) = parent.shared_projection(pos as i32, 64)?;
                    fields.push((pos, kind));
                    pos += 8;
                }
                // An entire second record has its own source map. Rebase
                // logical fields only. The joined layout assigns new tags.
                D::Call { func_ref, .. }
                    if pos == split
                        && matches!(
                            d.ext_funcs[func_ref].name,
                            ExternalName::LibCall(LibCall::Memcpy)
                        ) =>
                {
                    let [dst, src, len] = *d.inst_args(next) else {
                        return None;
                    };
                    let (slot, 0) = addr(src)? else { return None };
                    let tail = known.get(&slot)?;
                    if addr(dst)? != (target, split)
                        || tail.size != size - split
                        || count(f, len).ok()? != tail.size
                    {
                        return None;
                    }
                    fields.extend(tail.fields.iter().map(|&(at, k)| (split + at, k)));
                    pos = size;
                }
                // An explicit u32 argument may occupy the last aligned
                // word with four bytes of trailing padding.
                D::StackStore {
                    opcode: O::StackStore,
                    stack_slot,
                    offset,
                    arg,
                } if pos == split
                    && size - split == 8
                    && stack_slot == target
                    && i32::from(offset) == split as i32
                    && d.value_type(arg) == types::I32 =>
                {
                    let lane = Scalar::clif_inputs(params, first)
                        .find(|(k, _)| inputs.get(*k) == Some(&d.resolve_aliases(arg)))?
                        .1;
                    let Some(kind @ Scalar::Int(32, _)) = *lane else {
                        return None;
                    };
                    fields.push((split, kind));
                    pos = size;
                }
                _ => return None,
            }
        }
        let layout = Layout { size, fields };
        (pos == size
            && layout
                .fields
                .iter()
                .all(|&(_, k)| matches!(k, Scalar::Int(..) | Scalar::Opaque))
            && layout.fields.iter().any(|&(_, k)| pointer(k))
            && layout.physical() <= 4080)
            .then_some(layout)
    };
    // A fieldwise load/store sequence can make a private copy of a
    // complete by-value argument. Require exact coverage and identical
    // offsets before reserving sidecars for the destination.
    for block in f.layout.blocks() {
        let mut sequence = None;
        for op in f.layout.block_insts(block) {
            let D::Store {
                opcode: O::Store,
                args: [value, dst],
                offset,
                ..
            } = d.insts[op]
            else {
                sequence = None;
                continue;
            };
            let Some((ss, 0)) = addr(dst) else {
                sequence = None;
                continue;
            };
            let Some(load) = d.value_def(d.resolve_aliases(value)).inst() else {
                sequence = None;
                continue;
            };
            let D::Load {
                opcode: O::Load,
                arg,
                offset: at,
                ..
            } = d.insts[load]
            else {
                sequence = None;
                continue;
            };
            let root = d.resolve_aliases(arg);
            let Some(layout) = roots.get(&root) else {
                sequence = None;
                continue;
            };
            if offset != at
                || layout.size != f.sized_stack_slots[ss].size
                || slots.contains_key(&ss)
                || !matches!(
                    Scalar::clif_inputs(params, first).find(|(k, _)| inputs.get(*k) == Some(&root)),
                    Some((_, Some(Scalar::OwnedRecord(_))))
                )
            {
                sequence = None;
                continue;
            }
            if i32::from(at) == 0 {
                sequence = Some((ss, root, 0));
            }
            let Some((dest, source, pos)) = sequence else {
                continue;
            };
            if dest != ss || source != root || i32::from(at) != pos as i32 {
                sequence = None;
                continue;
            }
            let end = pos + d.value_type(value).bytes();
            sequence = Some((ss, root, end));
            if end == layout.size && layout.physical() <= 4080 {
                slots.insert(ss, layout.clone());
            }
        }
    }
    let input_root = (!copies.is_empty() && !roots.is_empty()).then(|| entry_root(f));
    loop {
        let mut changed = false;
        for &(target, start, first, inst) in &moves {
            if slots.contains_key(&target) {
                continue;
            }
            let loaded = |v| {
                let read = d.value_def(source_value(v)?).inst()?;
                let D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } = d.insts[read]
                else {
                    return None;
                };
                if !flags.notrap() || !flags.aligned() || d.value_type(v) != types::I64 {
                    return None;
                }
                let (ss, base) = addr(arg)?;
                Some((ss, base.checked_add_signed(i32::from(offset))?))
            };
            let Some((ss, 0)) = loaded(first) else {
                continue;
            };
            let Some(src) = slots.get(&ss) else { continue };
            let size = f.sized_stack_slots[target].size;
            if start == 8
                && src.size + 8 == size
                && src.size % 8 == 0
                && src.fields.contains(&(0, Scalar::Opaque))
            {
                if let Some(full) = output.as_ref().filter(|l| {
                    l.size == size + 8
                        && l.fields.contains(&(0, Scalar::Opaque))
                        && l.fields.contains(&(0, Scalar::Int(8, false)))
                        && l.fields.contains(&(8, Scalar::Opaque))
                }) {
                    if let Ok(mut layout) = full.part(0, size) {
                        layout.fields.retain(|&f| f != (0, Scalar::Opaque));
                        if layout
                            .fields
                            .iter()
                            .all(|&(at, k)| at < 8 || src.fields.contains(&(at - 8, k)))
                        {
                            slots.insert(target, layout);
                            changed = true;
                            continue;
                        }
                    }
                }
            }
            if start != 0 || size > 4080 || src.size >= size || src.size % 8 != 0 || src.size == 0 {
                continue;
            }
            let mut last = inst;
            if !(0..src.size).step_by(8).all(|pos|{
                if pos!=0 {
                    let Some(next)=f.layout.next_inst(last) else{return false};
                    last=next;
                }
                matches!(d.insts[last], D::Store{opcode:O::Store,args:[word,ptr],offset,flags}
                    if flags.notrap() && flags.aligned() && addr(ptr)==Some((target,0)) && i32::from(offset)==pos as i32 && loaded(word)==Some((ss,pos)))
            }){continue;}
            if let Some(layout) = combined(&slots, target, src, last) {
                slots.insert(target, layout);
                changed = true;
            }
        }
        for &(target, src, inst) in &pairs {
            if slots.contains_key(&target) || !addresses.contains(&target) {
                continue;
            }
            let Some(parent) = slots.get(&src) else {
                continue;
            };
            if parent.size != 24 || f.sized_stack_slots[target].size != 16 {
                continue;
            }
            let Some(next) = f.layout.next_inst(inst) else {
                continue;
            };
            if !matches!(d.insts[next],D::StackStore{opcode:O::StackStore,stack_slot,offset,arg}
                if stack_slot==target && i32::from(offset)==8 && d.value_type(arg)==types::I64 && stack_word(arg,8,24)==Some(src))
            {
                continue;
            }
            let Ok(layout) = parent.part(0, 16) else {
                continue;
            };
            if layout.fields == [(0, Scalar::Opaque), (8, Scalar::Opaque)] {
                slots.insert(target, layout);
                changed = true;
            }
        }
        // A nested FnMut can be address-taken only by its parent.
        // Propagate exact layout evidence back through stack borrows.
        for &(parent, offset, child) in &captures {
            let Some(l) = slots.get(&parent) else {
                continue;
            };
            // Even a two-word scalar pair needs storage when its address
            // is captured. Only a complete, matching aggregate qualifies.
            if l.fields.iter().any(|&(at, kind)| {
                at as i32 == offset && kind == Scalar::Aggregate(f.sized_stack_slots[child].size)
            }) {
                aggregates.insert(child);
                continue;
            }
            let Some(&(_, lane @ (Scalar::Closure(_, Some(true)) | Scalar::SliceRef(1)))) = l
                .fields
                .iter()
                .find(|(at, _)| i32::try_from(*at) == Ok(offset))
            else {
                continue;
            };
            let expected = Layout::argument(lane, data).ok_or("missing captured closure layout")?;
            if f.sized_stack_slots[child].size != expected.size
                || slots.get(&child).is_some_and(|old| old != &expected)
            {
                return Err("inconsistent captured closure layout".into());
            }
            if slots.insert(child, expected).is_none() {
                changed = true;
            }
        }
        // A complete write can establish storage for an otherwise untyped
        // temporary. It cannot change an existing contract. Actual transfers
        // still compare field maps and move each tag separately.
        for &(target, base, delta, n, inst) in &forward {
            if slots.contains_key(&target) {
                continue;
            }
            let size = f.sized_stack_slots[target].size;
            if size == 0 || size > 4080 {
                continue;
            }
            let source = if let Some((slot, at)) = addr(base) {
                slots.get(&slot).zip(at.checked_add(delta))
            } else {
                roots.get(&base).map(|l| (l, delta))
            };
            if let Some((layout, at)) = source {
                if count(f, n) != Ok(size) {
                    if at == 0 && count(f, n) == Ok(layout.size) {
                        if let Some(joined) = combined(&slots, target, layout, inst) {
                            slots.insert(target, joined);
                            changed = true;
                        }
                    }
                    continue;
                }
                let Ok(part) = layout.part(at, size) else {
                    continue;
                };
                if part.fields.iter().any(|&(_, kind)| pointer(kind)) && part.physical() <= 4080 {
                    slots.insert(target, part);
                    changed = true;
                }
            }
        }
        for &(dst, delta, s, n) in &copies {
            // A whole temporary can be copied into a field of an
            // incoming record. The receiving field determines where to
            // reserve tags, never what values may be stored in them.
            // Leave existing source maps to the normal copy checks.
            let target = if let Some((slot, off)) = addr(dst) {
                slots.get(&slot).map(|r| (r, off))
            } else if first == 1 && inputs.first() == Some(&d.resolve_aliases(dst)) {
                output.as_ref().map(|r| (r, 0))
            } else {
                if slots.contains_key(&s) {
                    continue;
                }
                let Some(parent) = input_root
                    .as_ref()
                    .and_then(|root| root(dst))
                    .and_then(|v| roots.get(&v))
                else {
                    continue;
                };
                let size = f.sized_stack_slots[s].size;
                if count(f, n) != Ok(size) {
                    continue;
                }
                let Ok(part) = parent.part(delta, size) else {
                    continue;
                };
                if part.physical() <= 4080 && part.fields.iter().any(|&(_, kind)| pointer(kind)) {
                    slots.insert(s, part);
                    changed = true;
                }
                continue;
            };
            let Some((layout, off)) = target else {
                continue;
            };
            let size = count(f, n)?;
            if size != f.sized_stack_slots[s].size {
                continue;
            }
            let off = off
                .checked_add(delta)
                .ok_or("record copy offset overflow")?;
            let Ok(part) = layout.part(off, size) else {
                continue;
            };
            if let Some(old) = slots.get(&s) {
                if old != &part && !old.erases_to(&part) && part.payload_niche(old).is_none() {
                    return Err("inconsistent protected copy layout".into());
                }
            } else {
                slots.insert(s, part);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for (slot, child, erase) in nested {
        if slots
            .get(&slot)
            .and_then(|parent| parent.part(0, child.size).ok())
            .is_none_or(|part| part != child && !(erase && part.erases_to(&child)))
        {
            return Err("inconsistent record argument slot".into());
        }
    }
    // The callee sees the address of the capture, not its contents.
    // Only the producer can establish the type of the inner word.
    for (parent, offset, child) in captures {
        if matches!(f.sized_stack_slots[child].size, 8 | 16)
            && slots.get(&parent).is_some_and(|layout| {
                layout
                    .fields
                    .iter()
                    .any(|&(at, kind)| at as i32 == offset && kind == Scalar::Opaque)
            })
        {
            erased_captures.insert(child);
        }
    }
    Ok(slots)
}

// Leave half the local budget for control-flow spills and other
// descriptors. Larger projections keep only their heap pair locally.
const DROP_LOCAL_BYTES: u32 = 2048;

// Copy only complete typed subrecords. Each simultaneous projection gets
// its own frame object. Reuse it at subsequent calls with the same layout.
#[derive(Default)]
pub(super) struct Projections(Vec<(usize, Layout, u32)>);
impl Projections {
    pub fn plan(
        data: &super::super::Data,
        params: &[Option<Scalar>],
        records: &Records,
        concrete: &BTreeMap<Inst, Vec<Option<Scalar>>>,
        imports: &Imports,
        storage: &mut Vec<usize>,
        base: u32,
    ) -> Self {
        let parents = params
            .iter()
            .filter_map(|p| p.and_then(|s| Layout::argument(s, data)))
            .chain(
                data.borrowed_results
                    .values()
                    .chain(data.guarded_record_results.values())
                    .chain(data.pair_record_results.values())
                    .chain(data.guarded_record_inputs.values())
                    .map(|(s, _)| s)
                    .chain(data.borrowed_inputs.values())
                    .filter_map(|&s| Layout::argument(s, data)),
            )
            .chain(data.referents().filter_map(|s| Layout::argument(s, data)))
            .chain(
                data.boxed_owner
                    .and_then(|(s, _)| Layout::argument(s, data)),
            )
            .chain(data.shared_receiver.and_then(|s| Layout::argument(s, data)))
            .chain(records.layouts.values().cloned())
            .collect::<Vec<_>>();
        let mut slots = Self::default();
        // Shared callees can require a different sidecar position even
        // when their argument travels as one opaque address.
        let shared: Vec<_> = data.shared_arguments.values().map(|&s| [Some(s)]).collect();
        let pairs: Vec<_> = data.compact_eq.values().map(|&s| [Some(s); 2]).collect();
        for args in imports
            .values()
            .map(|(_, args, _, _)| args.as_slice())
            .chain(concrete.values().map(Vec::as_slice))
            .chain(shared.iter().map(|v| v.as_slice()))
            .chain(pairs.iter().map(|v| v.as_slice()))
        {
            for (index, p) in Scalar::clif_inputs(args, 0) {
                if let Some(layout) = p.and_then(|s| Layout::argument(s, data)).filter(|l| {
                    ((!data.local.is_empty()
                        && l.fields
                            == [
                                (0, Scalar::Int(8, false)),
                                (1, Scalar::Int(8, false)),
                                (8, Scalar::Opaque),
                            ])
                        || (!data.direct_records.is_empty()
                            && parents.iter().any(|v| {
                                v.size >= l.size
                                    && v != l
                                    && v.fields.iter().any(|&(off, s)| {
                                        if s != Scalar::Opaque {
                                            return false;
                                        }
                                        l.fields
                                            .iter()
                                            .filter(|&&(_, k)| pointer(k))
                                            .next()
                                            .is_some_and(|&(at, _)| {
                                                off >= at
                                                    && v.part(off - at, l.size).is_ok_and(|part| {
                                                        l.fields.iter().all(|&(p, k)| {
                                                            !pointer(k)
                                                                || part
                                                                    .fields
                                                                    .contains(&(p, Scalar::Opaque))
                                                                || part.fields.contains(&(p, k))
                                                        })
                                                    })
                                            })
                                    })
                            }))
                        || (matches!(l.fields.as_slice(), [(0, Scalar::Iter(IterKind::Plain(_)))])
                            && ((index == 0 && !data.iterator_hints.is_empty())
                                || params.contains(&Some(l.fields[0].1))
                                || (l.byte_iter()
                                    && parents.iter().any(|v| {
                                        v.fields.iter().any(|&(_, k)| {
                                            k == Scalar::MaybeIter(IterKind::Plain(1), None)
                                        })
                                    }))))
                        || (l.fields == [(0, Scalar::Iter(IterKind::Descriptors))]
                            && params.contains(&Some(Scalar::Iterator(IterKind::Descriptors))))
                        || (!data.promoted_slices.is_empty()
                            && l.fields == [(0, Scalar::Opaque), (8, Scalar::Int(64, false))])
                        || (index == 0 && !data.drop_vec.is_empty() && l.size == 24)
                        || (index == 0
                            && data
                                .drop_root
                                .and_then(|k| Layout::argument(k, data))
                                .as_ref()
                                == Some(l))
                        || (index == 1 && data.tag_comparisons.values().any(|s| Some(*s) == *p))
                        || (index < 2 && data.compact_eq.values().any(|s| Some(*s) == *p))
                        || (data.drop_glue
                            && parents
                                .iter()
                                .any(|parent| parent.size >= l.size && parent != l))
                        || parents.iter().any(|parent| parent.contains_layout(l))
                        || (index == 0
                            && data
                                .variant_reads
                                .keys()
                                .any(|(id, _, _)| data.shared_arguments.get(id) == p.as_ref()))
                        || (matches!(p, Some(Scalar::Typed(_)))
                            && data
                                .shared_descriptor
                                .and_then(|s| Layout::argument(s, data))
                                .as_ref()
                                == Some(l))
                        || (matches!(
                            p,
                            Some(
                                Scalar::Typed(_)
                                    | Scalar::SliceRef(1)
                                    | Scalar::Closure(_, Some(false))
                            )
                        ) && data
                            .descriptors
                            .iter()
                            .filter_map(|node| node.view.and_then(|s| Layout::argument(s, data)))
                            .any(|view| view == *l || view.contains_layout(l)))
                        || (data.descriptors.iter().any(|node| !node.bytes.is_empty())
                            && matches!(
                                p,
                                Some(
                                    Scalar::Typed(_)
                                        | Scalar::SliceRef(1)
                                        | Scalar::SliceReceiver(1)
                                        | Scalar::Closure(_, Some(true))
                                )
                            )
                            && l.fields.iter().any(|&(_, k)| k == Scalar::RawSlice(1)))
                        || ((!data.promoted_slices.is_empty()
                            || data.descriptors.iter().any(|node| {
                                !node.optional_bytes.is_empty() || !node.variant_bytes.is_empty()
                            }))
                            && matches!(p, Some(Scalar::SliceRef(1))))
                        || (matches!(p, Some(Scalar::Typed(_)))
                            && l.byte_iter()
                            && (params.contains(&Some(Scalar::Iterator(IterKind::Plain(1))))
                                || records
                                    .iterators
                                    .values()
                                    .any(|it| it.kind == IterKind::Plain(1))))
                        || (data.location_fields
                            && matches!(p, Some(Scalar::SliceRef(1)))
                            && index == 0))
                        && !slots.0.iter().any(|(j, old, _)| *j == index && old == l)
                }) {
                    // Glue calls one destructor at a time. Its projected
                    // argument is committed before the next call.
                    let size = if data.drop_glue && layout.physical() > DROP_LOCAL_BYTES {
                        16
                    } else {
                        layout.physical() as usize
                    };
                    // Alternative layouts of one argument are mutually exclusive.
                    // Each projection is committed before the next call.
                    if let Some(&(_, _, slot)) = slots.0.iter().find(|(j, _, _)| *j == index) {
                        let bytes = &mut storage[(slot - base - 1) as usize];
                        *bytes = (*bytes).max(size);
                        slots.0.push((index, layout, slot));
                        continue;
                    }
                    if data.drop_glue && !slots.0.is_empty() {
                        let last = storage.last_mut().unwrap();
                        *last = (*last).max(size);
                    } else {
                        storage.push(size);
                    }
                    slots.0.push((index, layout, base + storage.len() as u32));
                }
            }
        }
        slots
    }
    pub fn inactive(
        &self,
        a: &mut Asm64,
        index: usize,
        source: Home,
        child: Layout,
        value: u8,
    ) -> Result<Projection, String> {
        let &(_, _, slot) = self
            .0
            .iter()
            .find(|(j, l, _)| *j == index && *l == child)
            .ok_or("missing literal slot")?;
        a.plocal(8, slot);
        if matches!(source, Home::EnumTag(_)) {
            // Only the discriminant is initialized. No payload or
            // pointer sidecar is needed for a fieldless variant.
            a.movi(0, i32::from(value));
            a.pwrite(0, 8, 1);
        } else {
            a.movi(0, 0);
            a.movi(1, 0);
            a.pstore(0, 8, 16);
            a.movi(0, (value as i32) << 8);
            a.pwrite(0, 8, 2);
        }
        Ok(Projection {
            source,
            temp: Home::Buffer(slot, child.size, 0),
            child,
            write: false,
        })
    }
    // A promoted &str in DebugStruct::field needs a live descriptor.
    // R0:R1 is the immutable child supplied by SYS_LITERAL.
    pub fn promoted(
        &self,
        a: &mut Asm64,
        index: usize,
        source: Home,
        child: Layout,
        len: usize,
    ) -> Result<Projection, String> {
        let &(_, _, slot) = self
            .0
            .iter()
            .find(|(j, l, _)| *j == index && *l == child)
            .ok_or("missing promoted slice slot")?;
        a.plocal(8, slot);
        a.pstore(0, 8, 16);
        alu::constant(a, 2, len as i64);
        a.pwrite(2, 8, 8);
        a.movi(12, 8);
        a.padd(10, 8, 12);
        a.pwrite(2, 10, 8);
        Ok(Projection {
            source,
            temp: Home::Buffer(slot, 16, 0),
            child,
            write: false,
        })
    }
    // Static Location stores the protected filename first, then its
    // length and source coordinates. SliceRef uses a trailing tagged cell.
    pub fn filename(
        &self,
        a: &mut Asm64,
        source: Home,
        child: Layout,
    ) -> Result<Projection, String> {
        let Home::Opaque(id, false) = source else {
            return Err("invalid filename receiver".into());
        };
        let &(_, _, slot) = self
            .0
            .iter()
            .find(|(index, l, _)| *index == 0 && *l == child)
            .ok_or("missing filename projection")?;
        a.plocal(10, id);
        a.pload(8, 10, 0);
        a.pload(0, 8, 0);
        a.movi(12, 16);
        a.padd(8, 8, 12);
        a.pread(2, 8, 8);
        a.plocal(10, slot);
        // The view capacity and the string length both exclude the NUL.
        a.pwrite(2, 10, 8);
        a.pstore(0, 10, 16);
        a.movi(12, 8);
        a.padd(10, 10, 12);
        a.pwrite(2, 10, 8);
        Ok(Projection {
            source,
            temp: Home::Buffer(slot, child.size, 0),
            child,
            write: false,
        })
    }
    pub fn comparison(
        &self,
        records: &Records,
        a: &mut Asm64,
        index: usize,
        h: Home,
        child: &Layout,
        guards: &[(u32, u8, i32, bool)],
    ) -> Result<Projection, String> {
        let (parent, at) = records.lookup(h).ok_or("missing comparison record")?;
        if guards.iter().all(|g| !g.3) || guards.len() == 1 {
            return self.variant_read(records, a, index, h, child, guards);
        }
        let &(pos, bytes, _, _) = guards.first().ok_or("missing comparison discriminant")?;
        if !parent
            .fields
            .contains(&(pos, Scalar::Int(u32::from(bytes) * 8, false)))
        {
            return Err("missing comparison tag".into());
        }
        result_address(a, h, 8)?;
        a.movi(12, pos as i32 - at as i32);
        a.padd(10, 8, 12);
        a.pread(0, 10, bytes.into());
        let mut valid = Vec::new();
        for &(p, b, value, equal) in guards {
            if !equal || (p, b) != (pos, bytes) {
                return Err("ambiguous comparison tag".into());
            }
            a.cmpi(0, value);
            valid.push(a.here());
            a.bcc(Cond::Eq, 0);
        }
        guard_view(a, Cond::Eq);
        for site in valid {
            patch(a, site, Cond::Eq, a.here())?;
        }
        self.variant_read(records, a, index, h, child, &[])
    }
    pub fn guard_variant(
        records: &Records,
        a: &mut Asm64,
        h: Home,
        guards: &[(u32, u8, i32, bool)],
    ) -> Result<(), String> {
        let (parent, at) = records.lookup(h).ok_or("missing variant owner")?;
        // Recheck at consumption, after any possible mutation. Never load
        // the overlapping pair until every enclosing discriminant matches.
        // Large niche constants use r9 and r11. Keep the parent in r6:r7.
        result_address(a, h, 6)?;
        for &(pos, bytes, value, equal) in guards {
            if !parent
                .fields
                .contains(&(pos, Scalar::Int(u32::from(bytes) * 8, false)))
            {
                return Err("missing enum discriminant".into());
            }
            a.movi(12, pos as i32 - at as i32);
            a.padd(10, 6, 12);
            a.pread(0, 10, bytes.into());
            alu::constant(a, 12, i64::from(value));
            a.cmp(0, 12);
            guard_view(a, if equal { Cond::Eq } else { Cond::Ne });
        }
        Ok(())
    }
    pub fn variant_read(
        &self,
        records: &Records,
        a: &mut Asm64,
        index: usize,
        h: Home,
        child: &Layout,
        guards: &[(u32, u8, i32, bool)],
    ) -> Result<Projection, String> {
        let (parent, at) = records.lookup(h).ok_or("missing enum parent")?;
        if child.size > extent(h)?
            || !child.fields.iter().all(|&(off, k)| {
                matches!(k, Scalar::Int(..) | Scalar::Opaque)
                    && parent.fields.contains(&(at + off, k))
            })
        {
            return Err("invalid enum read projection".into());
        }
        let &(_, _, slot) = self
            .0
            .iter()
            .find(|(j, l, _)| *j == index && l == child)
            .ok_or("missing enum projection slot")?;
        Self::guard_variant(records, a, h, guards)?;
        let temp = Home::Buffer(slot, child.size, 0);
        Records::transfer(a, (temp, child, 0), (h, parent, at), child)?;
        Ok(Projection {
            source: h,
            temp,
            child: child.clone(),
            write: false,
        })
    }
    pub fn stage(
        &self,
        glue: bool,
        records: &Records,
        a: &mut Asm64,
        index: usize,
        h: Home,
        lane: Scalar,
        child: Layout,
    ) -> Result<Option<Projection>, String> {
        self.stage_checked(false, glue, records, a, index, h, lane, child)
    }
    pub fn iterator_hint(
        &self,
        records: &Records,
        a: &mut Asm64,
        h: Home,
        child: Layout,
        paths: &[Vec<(u32, u8, i64, bool)>],
    ) -> Result<Projection, String> {
        let (parent, at) = records.lookup(h).ok_or("missing iterator parent")?;
        let [(0, Scalar::Iter(IterKind::Plain(stride)))] = *child.fields.as_slice() else {
            return Err("invalid iterator hint layout".into());
        };
        if !matches!(h, Home::Input(..))
            || child.size != 16
            || stride == 0
            || extent(h)? < 16
            || at + 16 > parent.size
            || paths.is_empty()
            || ![at, at + 8]
                .iter()
                .all(|&p| parent.fields.contains(&(p, Scalar::Opaque)))
        {
            return Err("invalid iterator endpoints".into());
        }
        let &(_, _, slot) = self
            .0
            .iter()
            .find(|(j, l, _)| *j == 0 && *l == child)
            .ok_or("missing iterator hint slot")?;
        Records::test_paths(a, h, parent, at, paths)?;
        a.cmpi(6, 1);
        guard_view(a, Cond::Eq);
        // Authenticate end then front. Both capabilities must span the
        // distance. Keep the original front pair for the counted record.
        result_address(a, h, 8)?;
        a.pload(2, 8, (parent.tagged(at + 8) - at) as i32);
        a.pmov(4, 2);
        query_address(a);
        a.mov(6, 0);
        result_address(a, h, 8)?;
        a.pload(2, 8, (parent.tagged(at) - at) as i32);
        query_address(a);
        check_endpoints(a);
        a.cmp(0, 1);
        guard_view(a, Cond::Uge);
        a.sub(8, 0, 1);
        element_count(a, stride);
        a.plocal(10, slot);
        a.pstore(2, 10, child.tagged(0) as i32);
        a.movi(0, 0);
        a.pwrite(0, 10, 8);
        a.movi(12, 8);
        a.padd(10, 10, 12);
        a.pwrite(8, 10, 8);
        Ok(Projection {
            source: h,
            temp: Home::Buffer(slot, 16, 0),
            child,
            write: false,
        })
    }

    pub fn stage_checked(
        &self,
        direct: bool,
        glue: bool,
        records: &Records,
        a: &mut Asm64,
        index: usize,
        h: Home,
        lane: Scalar,
        child: Layout,
    ) -> Result<Option<Projection>, String> {
        if matches!(h, Home::Buffer(_, 16, 0))
            && matches!(lane, Scalar::Typed(_))
            && matches!(
                child.fields.as_slice(),
                [(0, Scalar::Iter(IterKind::Plain(_)))]
            )
            && records
                .iterator(h)
                .is_some_and(|it| it.initialized == 3 && Scalar::Iter(it.kind) == child.fields[0].1)
        {
            let &(_, _, slot) = self
                .0
                .iter()
                .find(|(j, l, _)| *j == index && *l == child)
                .ok_or("missing counted cursor slot")?;
            let temp = Home::Buffer(slot, 16, 0);
            a.plocal(8, slot);
            a.movi(0, 0);
            a.pwrite(0, 8, 8);
            result_address(a, h, 8)?;
            Records::copy_cursor(a, temp, 16, records.iterator(h).unwrap().kind)?;
            return Ok(Some(Projection {
                source: h,
                temp,
                child,
                write: false,
            }));
        }
        if matches!(h, Home::Mutable(_, 16, 0))
            && lane == Scalar::CountedIter(16, 0, IterKind::Descriptors, true)
            && records
                .iterator(h)
                .is_some_and(|it| it.initialized == 3 && it.kind == IterKind::Descriptors)
        {
            let &(_, _, slot) = self
                .0
                .iter()
                .find(|(j, l, _)| *j == index && *l == child)
                .ok_or("missing descriptor cursor slot")?;
            let temp = Home::Buffer(slot, 16, 0);
            a.plocal(8, slot);
            a.movi(0, 0);
            a.pwrite(0, 8, 8);
            result_address(a, h, 8)?;
            Records::copy_cursor(a, temp, 16, IterKind::Descriptors)?;
            return Ok(Some(Projection {
                source: h,
                temp,
                child,
                write: true,
            }));
        }
        // Chars::as_str borrows the unconsumed range after Chars::next.
        // Rebase into the same counted representation as an embedded cursor.
        if let Home::Buffer(_, 16, 0) | Home::Mutable(_, 16, 0) = h {
            if matches!(lane, Scalar::Typed(_))
                && child.byte_iter()
                && records
                    .iterator(h)
                    .is_some_and(|it| it.kind == IterKind::Plain(1) && it.initialized == 3)
            {
                let &(_, _, slot) = self
                    .0
                    .iter()
                    .find(|(j, l, _)| *j == index && *l == child)
                    .ok_or("missing shared iterator projection")?;
                let temp = Home::Buffer(slot, 16, 0);
                a.plocal(8, slot);
                a.movi(0, 0);
                a.pwrite(0, 8, 8);
                result_address(a, h, 8)?;
                Records::copy_cursor(a, temp, 16, IterKind::Plain(1))?;
                return Ok(Some(Projection {
                    source: h,
                    temp,
                    child,
                    write: false,
                }));
            }
        }
        if glue
            && matches!(h,Home::Mutable(_,size,0) if size==child.size)
            && !records.contains(h)
            && child
                .fields
                .iter()
                .all(|&(_, s)| matches!(s, Scalar::Int(..)))
        {
            return Ok(None);
        }
        if let Home::DropElement(id, index_slot) = h {
            let &(_, _, slot) = self
                .0
                .iter()
                .find(|(j, l, _)| *j == index && *l == child)
                .ok_or("missing array projection slot")?;
            if !glue
                || !matches!(lane, Scalar::Closure(_, Some(true)))
                || child.physical() > DROP_LOCAL_BYTES
            {
                return Err("invalid array drop projection".into());
            }
            let temp = Home::Buffer(slot, child.size, 0);
            records.array_element(a, id, index_slot, &child, temp, false)?;
            return Ok(Some(Projection {
                source: h,
                temp,
                child,
                write: true,
            }));
        }
        let Some((parent, at)) = records.lookup(h) else {
            return Err("incompatible record argument".into());
        };
        let write = matches!(
            lane,
            Scalar::Closure(_, Some(true))
                | Scalar::Builder(..)
                | Scalar::SliceReceiver(_)
                | Scalar::IterGroup(_, true)
                | Scalar::FlaggedIter
                | Scalar::WideIter
                | Scalar::IterPair(_, _, true)
                | Scalar::CountedIter(_, _, _, true)
        );
        // A private copy can own its scalar state, but copying a shared
        // environment must never recreate an exclusive captured borrow.
        if matches!(lane, Scalar::Closure(_, None))
            && matches!(h, Home::Input(..))
            && child.fields.iter().any(|(_, s)| {
                matches!(
                    s,
                    Scalar::Ref { mutable: true, .. }
                        | Scalar::MutSlice(_)
                        | Scalar::Formatter
                        | Scalar::Builder(..)
                        | Scalar::Closure(_, Some(true))
                        | Scalar::Iterator(_)
                        | Scalar::MutAggregate(_)
                )
            })
        {
            return Err("shared closure cannot supply exclusive captures".into());
        }
        if write && !matches!(h, Home::Mutable(..) | Home::Buffer(..)) {
            return Err("iterator pair requires writable storage".into());
        }
        if at == 0
            && (parent.matches_projection(&child)
                || (Layout::accepts_erasure(lane) && parent.erases_to(&child)))
        {
            return Ok(None);
        }
        if !write
            && at == 0
            && child.size == 16
            && child.fields == [(0, Scalar::MutSlice(1)), (8, Scalar::Int(64, false))]
            && parent.fields == [(0, Scalar::Opaque), (8, Scalar::Int(64, false))]
            && matches!(h,Home::Mutable(id,16,0) if records.typed_views.get(&id)==Some(&child))
        {
            return Ok(None);
        }
        // Reuse the original tag cells only when the source descriptor
        // proves the capture types and the physical offsets also agree.
        if let (Scalar::Closure(_, Some(true)), Home::Mutable(root, ..)) = (lane, h) {
            if child.size <= extent(h)?
                && records
                    .typed_views
                    .get(&root)
                    .is_some_and(|view| view.part(at, child.size).as_ref() == Ok(&child))
                && child
                    .fields
                    .iter()
                    .all(|&(_, k)| matches!(k, Scalar::Int(..) | Scalar::Ref { .. }))
            {
                let mut erased = child.clone();
                for (_, k) in &mut erased.fields {
                    if matches!(k, Scalar::Ref { .. }) {
                        *k = Scalar::Opaque;
                    }
                }
                if parent.in_place(at, &erased) {
                    return Ok(None);
                }
            }
        }
        let optional = matches!(lane, Scalar::SliceRef(1))
            && matches!(h, Home::Input(root,..) | Home::Mutable(root,..)
                if records.optional_bytes.get(&root).is_some_and(|fields|fields.contains(&at)));
        let paths = match (lane, h) {
            (Scalar::SliceRef(1), Home::Input(root, ..) | Home::Mutable(root, ..)) => records
                .variant_bytes
                .get(&root)
                .and_then(|fields| fields.get(&at)),
            _ => None,
        };
        // Exclusive access permits replacing a shared slice, never writing
        // through its cursor. Require the actual Rust field, even for locals.
        let replace = matches!(
            lane,
            Scalar::SliceReceiver(1) | Scalar::Closure(_, Some(true))
        ) && child.fields == [(0, Scalar::RawSlice(1)), (8, Scalar::Int(64, false))]
            && matches!(h, Home::Mutable(root,..) | Home::Buffer(root,..)
                if records.byte_members.get(&root).is_some_and(|fields| fields.contains(&at)));
        // Materialize a descriptor for the same Rust type.
        // Copy the protected pairs and counts first. The opaque form
        // leaves the byte-span words uninitialized, so rebuild each
        // span only after checking the one-past cursor against the tag.
        let proved = direct
            && child.fields.iter().all(|&(_, k)| {
                matches!(
                    k,
                    Scalar::Int(..)
                        | Scalar::Opaque
                        | Scalar::RawSlice(_)
                        | Scalar::MutSlice(_)
                        | Scalar::Ref { .. }
                        | Scalar::Zst(..)
                        | Scalar::Closure(_, Some(true))
                        | Scalar::SliceRef(1)
                        | Scalar::Formatter
                        | Scalar::Aggregate(_)
                        | Scalar::MutAggregate(_)
                )
            });
        if child.size <= extent(h)?
            && (replace
                || proved
                || paths.is_some()
                || optional
                || (matches!(
                    lane,
                    Scalar::Typed(_) | Scalar::SliceRef(1) | Scalar::Closure(_, Some(false))
                ) && records.shared_view(h, &child)))
        {
            let mut opaque = child.clone();
            for (_, s) in &mut opaque.fields {
                if !matches!(s, Scalar::Int(..)) {
                    *s = Scalar::Opaque;
                }
            }
            if parent.part(at, child.size).is_ok_and(|l| {
                l == opaque
                    || (proved
                        && (l.erases_to(&opaque)
                            || opaque.fields.iter().all(|f| l.fields.contains(f))))
            }) {
                if let Some(paths) = paths {
                    Records::test_paths(a, h, parent, at, paths)?;
                    a.cmpi(6, 1);
                    guard_view(a, Cond::Eq);
                }
                // Test the protected niche before transfer reads the count.
                if optional {
                    result_address(a, h, 8)?;
                    a.pload(0, 8, (parent.tagged(at) - at) as i32);
                    a.or(0, 0, 1);
                    a.cmpi(0, 0);
                    guard_view(a, Cond::Ne);
                }
                if !child
                    .fields
                    .iter()
                    .any(|&(_, k)| matches!(k, Scalar::RawSlice(_) | Scalar::MutSlice(_)))
                    && child.fields.iter().all(|&(off, k)| {
                        !pointer(k) || parent.tagged(at + off) == at + child.tagged(off)
                    })
                {
                    return Ok(None);
                }
                let &(_, _, slot) = self
                    .0
                    .iter()
                    .find(|(j, l, _)| *j == index && *l == child)
                    .ok_or("missing shared descriptor slot")?;
                let temp = Home::Buffer(slot, child.size, 0);
                Records::transfer(a, (temp, &child, 0), (h, parent, at), &opaque)?;
                for &(off, kind) in &child.fields {
                    let (Scalar::RawSlice(width) | Scalar::MutSlice(width)) = kind else {
                        continue;
                    };
                    a.plocal(4, slot);
                    a.pload(0, 4, child.tagged(off) as i32);
                    a.movi(12, (off + 8) as i32);
                    a.padd(6, 4, 12);
                    a.pread(2, 6, 8);
                    check_span(a, 0, width);
                    if width != 1 {
                        a.mov(2, 12);
                    }
                    a.movi(12, off as i32);
                    a.padd(6, 4, 12);
                    a.pwrite(2, 6, 8);
                }
                return Ok(Some(Projection {
                    source: h,
                    temp,
                    child,
                    write: replace || write,
                }));
            }
        }
        // Option::clone projects &I only on the Some path. The
        // shared byte cursor reads the same count and protected root
        // as the payload. Check the active arm before reborrowing it.
        if !write
            && at == 0
            && parent.is_optional_iter()
            && child.size == 16
            && matches!((parent.fields.as_slice(),child.fields.as_slice()),
                ([(0,Scalar::MaybeIter(IterKind::Plain(x),None))],[(0,Scalar::Iter(IterKind::Plain(y)))]) if x==y)
        {
            result_address(a, h, 8)?;
            a.pread(0, 8, 8);
            a.cmpi(0, 1);
            guard_view(a, Cond::Eq);
            return Ok(None);
        }
        if child.size > extent(h)? {
            return Err("incompatible record argument".into());
        }
        // A shared opaque region can hide bytes but must retain
        // the original sidecar entry and all other tag positions.
        if direct
            && !write
            && at == 0
            && child.size == parent.size
            && child
                .fields
                .iter()
                .any(|&(_, k)| matches!(k, Scalar::OpaqueField(_)))
            && child.fields.iter().all(|&(p, k)| match k {
                Scalar::OpaqueField(n) => {
                    parent.fields.contains(&(p, Scalar::Opaque))
                        && parent.tagged(p) == child.tagged(p)
                        && p + n <= parent.size
                }
                Scalar::Opaque => {
                    parent.fields.contains(&(p, k)) && parent.tagged(p) == child.tagged(p)
                }
                Scalar::Int(..) => parent.numeric_bytes(p, width(k)),
                _ => false,
            })
            && parent.fields.iter().all(|&(p, k)| {
                !pointer(k) || child.fields.iter().any(|&(q, t)| p == q && pointer(t))
            })
        {
            return Ok(None);
        }
        // Counted cursors agree exactly. Integer runs may differ only
        // in how the same initialized bytes are grouped.
        if direct
            && at == 0
            && parent.size == child.size
            && parent.fields.first() == child.fields.first()
            && matches!(child.fields.first(), Some((0, Scalar::Iter(_))))
            && [parent, &child].iter().all(|l| {
                l.fields[1..]
                    .iter()
                    .all(|&(o, k)| o >= 16 && matches!(k, Scalar::Int(..)))
            })
        {
            let tail = |l: &Layout| Layout {
                size: l.size,
                fields: l.fields[1..].to_vec(),
            };
            if tail(parent).erases_to(&tail(&child)) {
                return Ok(None);
            }
        }
        // In drop glue rustc has already selected the active variant.
        // Only its pointer fields may be projected, with each tag
        // accounted for at the corresponding parent offset.
        let part = if glue
            && child.fields.iter().all(|&(off, kind)| {
                matches!(kind, Scalar::Int(..)) || parent.fields.contains(&(at + off, kind))
            }) {
            if child.fields.iter().all(|&(off, kind)| {
                !pointer(kind) || parent.tagged(at + off) == at + child.tagged(off)
            }) {
                return Ok(None);
            }
            child.clone()
        } else {
            parent.part(at, child.size)?
        };
        if !write && child.byte_iter() && part == Layout::optional_byte_iter() {
            result_address(a, h, 8)?;
            a.pread(0, 8, 8);
            a.cmpi(0, 1);
            guard_view(a, Cond::Eq);
        } else if let Some((delta, niche)) = part.payload_niche(&child) {
            result_address(a, h, 8)?;
            a.movi(12, delta as i32);
            a.padd(10, 8, 12);
            a.pread(0, 10, 4);
            a.cmpi(0, niche as i32);
            guard_view(a, Cond::Ne);
            if at == 0 && parent.size == child.size {
                return Ok(None);
            }
        } else if !(direct && child.fields.iter().all(|f| part.fields.contains(f)))
            && !part.matches_projection(&child)
            && !(Layout::accepts_erasure(lane) && part.erases_to(&child))
        {
            return Err("incompatible record argument".into());
        }
        let &(_, _, slot) = self
            .0
            .iter()
            .find(|(j, l, _)| *j == index && *l == child)
            .ok_or("missing record projection slot")?;
        let temp = if glue && child.physical() > DROP_LOCAL_BYTES {
            a.movi(
                11,
                i32::try_from(child.physical()).map_err(|_| "drop projection too large")?,
            );
            a.movi(10, 16);
            fallible::request(a, false);
            guard_view(a, Cond::Eq);
            a.plocal(10, slot);
            a.pstore(0, 10, 0);
            Home::Mutable(slot, child.size, 0)
        } else {
            Home::Buffer(slot, child.size, 0)
        };
        Records::transfer(a, (temp, &child, 0), (h, parent, at), &child)?;
        if child.byte_iter() && part.is_optional_iter() {
            a.plocal(8, slot);
            a.movi(0, 0);
            a.pwrite(0, 8, 8);
        }
        Ok(Some(Projection {
            source: h,
            temp,
            child,
            write,
        }))
    }
}
pub(super) struct Projection {
    source: Home,
    pub temp: Home,
    child: Layout,
    pub(super) write: bool,
}
impl Projection {
    pub fn commit(&self, records: &Records, a: &mut Asm64) -> Result<(), String> {
        if let Home::DropElement(id, idx) = self.source {
            return records.array_element(a, id, idx, &self.child, self.temp, true);
        }
        if self.write {
            if self.child.fields == [(0, Scalar::Iter(IterKind::Descriptors))]
                && records
                    .iterator(self.source)
                    .is_some_and(|it| it.kind == IterKind::Descriptors)
            {
                // next() consumes zero or one descriptor. Preserve the original end and limit.
                result_address(a, self.temp, 8)?;
                a.movi(12, 8);
                a.padd(8, 8, 12);
                a.pread(2, 8, 8);
                result_address(a, self.source, 8)?;
                a.pread(4, 8, 8);
                a.padd(10, 8, 12);
                a.pread(6, 10, 8);
                a.movi(12, 16);
                a.mul(2, 2, 12);
                a.sub(6, 6, 2);
                a.cmp(6, 4);
                guard_view(a, Cond::Uge);
                a.sub(2, 6, 4);
                a.cmpi(2, 16);
                guard_view(a, Cond::Ule);
                a.pwrite(6, 8, 8);
                return Ok(());
            }
            if self.child.size == 16 && self.child.fields == [(0, Scalar::Iter(IterKind::Pointers))]
            {
                let Home::Buffer(slot, ..) = self.temp else {
                    unreachable!()
                };
                return Records::commit_table(a, self.source, slot);
            }
            let (parent, at) = records
                .lookup(self.source)
                .ok_or("missing projection parent")?;
            // An erased parent stores only the protected pair and count.
            // The temporary span is not an integer field of that parent.
            let erased;
            let fields = if self.child.fields.iter().any(|&(off, k)| {
                matches!(k, Scalar::RawSlice(_) | Scalar::MutSlice(_))
                    && parent.fields.contains(&(at + off, Scalar::Opaque))
            }) {
                erased = parent.part(at, self.child.size)?;
                &erased
            } else {
                &self.child
            };
            Records::transfer(
                a,
                (self.source, parent, at),
                (self.temp, &self.child, 0),
                fields,
            )?;
        }
        if let Home::Mutable(slot, ..) = self.temp {
            a.plocal(10, slot);
            a.pload(2, 10, 0);
            fallible::release(a);
        }
        Ok(())
    }
}

// An Iter<T> has two pointers into the same slice. Its physical
// representation is two byte offsets, a tagged base and the original byte extent. This keeps
// equality in the integer ISA without comparing capability bits.
pub(super) struct IteratorRecord {
    pub kind: IterKind,
    pub root: Option<u32>,
    pub initialized: u8,
}
impl IteratorRecord {
    pub const SIZE: usize = 48;
    pub fn field(h: Home, offset: i32, bits: u32) -> Result<u32, String> {
        let (_, base) = Self::key(h).ok_or("missing iterator record")?;
        base.checked_add_signed(offset)
            .filter(|off| bits == 64 && matches!(off, 0 | 8))
            .ok_or_else(|| "invalid iterator field".into())
    }
    pub fn key(h: Home) -> Option<(u32, u32)> {
        match h {
            Home::Buffer(id, _, off) | Home::Mutable(id, _, off) => Some((id, off)),
            _ => None,
        }
    }
    fn read(
        &self,
        a: &mut Asm64,
        next: &mut Slots,
        h: Home,
        offset: i32,
        bits: u32,
        limits: Option<&mut BTreeMap<u32, (u32, u32)>>,
    ) -> Result<Home, String> {
        let field = Self::field(h, offset, bits)?;
        if self.initialized != 3 {
            return Err("incomplete iterator record".into());
        }
        let root = self.root.ok_or("missing iterator base")?;
        result_address(a, h, 8)?;
        let base = Self::key(h).unwrap().1;
        a.movi(12, -(base as i32));
        a.padd(8, 8, 12);
        a.pread(0, 8, 8);
        a.movi(12, 8);
        a.padd(10, 8, 12);
        a.pread(1, 10, 8);
        // next_back updates the end before reloading and reading that
        // element. The remaining range and backing extent are distinct.
        a.movi(12, 32);
        a.padd(10, 8, 12);
        a.pread(4, 10, 8);
        a.cmpi(4, 0);
        guard_view(a, Cond::Ge);
        a.cmp(1, 4);
        guard_view(a, Cond::Ule);
        a.cmp(0, 1);
        guard_view(a, Cond::Ule);
        a.pload(2, 8, 16);
        a.padd(8, 2, 4);
        a.plocal(10, root);
        a.pstore(2, 10, 0);
        // Descriptor references must fit inside the remaining iterator,
        // even when its backing allocation extends beyond the end.
        if self.kind == IterKind::Descriptors {
            cursor_alignment(a, 0, 16);
            cursor_alignment(a, 1, 16);
            a.mov(4, 1);
        }
        let Home::Scalar(length) = save(a, next, 4) else {
            unreachable!()
        };
        let Home::Scalar(position) = save(a, next, if field == 0 { 0 } else { 1 }) else {
            unreachable!()
        };
        // An indexed reference must fit before the snapshot's end,
        // even after next_back has shortened the original allocation.
        if let (0, Some(limits)) = (field, limits) {
            let Home::Scalar(end) = save(a, next, 1) else {
                unreachable!()
            };
            limits.insert(position, (end, self.kind.stride()));
        }
        let wrap = if self.kind == IterKind::Descriptors {
            Home::Cursor
        } else {
            Home::Slice
        };
        Ok(wrap(View {
            mutable: matches!(self.kind, IterKind::Mutable(_)),
            root,
            length,
            offset: Some(position),
        }))
    }
    fn write(
        &mut self,
        a: &mut Asm64,
        h: Home,
        offset: i32,
        bits: u32,
        value: Home,
    ) -> Result<(), String> {
        let field = Self::field(h, offset, bits)?;
        let Home::Slice(view) = value else {
            return Err("iterator requires a protected slice".into());
        };
        if (matches!(self.kind, IterKind::Mutable(_)) && !view.mutable)
            || *self.root.get_or_insert(view.root) != view.root
        {
            return Err("incompatible iterator base".into());
        }
        view.position(a, 0)?;
        result_address(a, h, 8)?;
        // Neither endpoint may cross the other, even when the allocation
        // still holds elements removed by next_back or next.
        if matches!(h, Home::Mutable(..)) {
            let base = Self::key(h).unwrap().1;
            a.movi(12, (8 - field) as i32 - base as i32);
            a.padd(10, 8, 12);
            a.pread(1, 10, 8);
            a.cmp(0, 1);
            guard_view(a, if field == 0 { Cond::Ule } else { Cond::Uge });
        }
        a.movi(12, offset);
        a.padd(10, 8, 12);
        a.pwrite(0, 10, 8);
        if matches!(h, Home::Buffer(..)) {
            let base = Self::key(h).unwrap().1;
            a.plocal(10, view.root);
            a.pload(2, 10, 0);
            a.pstore(2, 8, 16 - base as i32);
            load(a, Home::Scalar(view.length), 4)?;
            a.movi(12, 32 - base as i32);
            a.padd(10, 8, 12);
            a.pwrite(4, 10, 8);
        }
        self.initialized |= if field == 0 { 1 } else { 2 };
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Records {
    pub byte_pairs: std::collections::BTreeSet<u32>,
    pub byte_refs: std::collections::BTreeSet<u32>,
    pub numeric_inputs: std::collections::BTreeSet<u32>,
    pub recursive_boxes: BTreeMap<u32, (Layout, Vec<(u32, i32)>)>,
    pub numeric_copies: std::collections::BTreeSet<u32>,
    pub mutable_continuations: BTreeMap<u32, i64>,
    pub returned_bytes: BTreeMap<u32, super::super::VariantBytes>,
    pub byte_snapshots: BTreeMap<u32, (View, Home)>,
    pub arms: BTreeMap<u32, super::super::IntegerArm>,
    // Copy-only scalar bytes beside an opaque pair. Unlike payloads these
    // never authorize a scalar use, even when the pointer is null.
    copy_words: BTreeMap<u32, (u32, u32, Home)>,
    payloads: BTreeMap<u32, (super::super::IntegerArm, Home, Home)>,
    pub null_constants: std::collections::BTreeSet<u32>,
    descriptors: BTreeMap<u32, usize>,
    pub typed_views: BTreeMap<u32, Layout>,
    pub leading_slices: BTreeMap<u32, u32>,
    pub byte_members: BTreeMap<u32, std::collections::BTreeSet<u32>>,
    variant_bytes: BTreeMap<u32, super::super::VariantBytes>,
    optional_bytes: BTreeMap<u32, std::collections::BTreeSet<u32>>,
    pub output_variant: Option<Layout>,
    pub front_limits: Option<BTreeMap<u32, (u32, u32)>>,
    pub closure_inputs: Option<Vec<Home>>,
    pub shared_descriptor: Option<(u32, Layout)>,
    pub typed_roots: std::collections::BTreeSet<u32>,
    pub iterators: BTreeMap<u32, IteratorRecord>,
    pub layouts: BTreeMap<u32, Layout>,
    error_reads: std::collections::BTreeSet<Inst>,
    pub projected_loads: std::collections::BTreeSet<Inst>,
    pub query_loads: BTreeMap<Inst, u32>,
    pub copy_loads: std::collections::BTreeSet<Inst>,
    pub snapshots: BTreeMap<Inst, u32>,
    // CLIF accesses the two endpoints independently. Pair stores only
    // within one block, and retain a common snapshot for paired loads.
    pending: BTreeMap<(u32, u32), (bool, Home)>,
    // Keep the source identity across the branch on iter exhaustion.
    // The tagged snapshot must survive advancing the iterator itself.
    fronts: BTreeMap<(u32, u32), u32>,
    table_roots: BTreeMap<(u32, u32), u32>,
    roots: BTreeMap<(u32, u32), u32>,
}
impl Records {
    pub fn descriptor(&self, root: u32) -> Option<usize> {
        self.descriptors.get(&root).copied()
    }

    pub fn attach(&mut self, root: u32, id: usize, data: &super::super::Data) {
        let node = &data.descriptors[id];
        self.descriptors.insert(root, id);
        if let Some(view) = node.view.and_then(|s| Layout::argument(s, data)) {
            self.typed_views.insert(root, view);
        }
        if !node.variant_bytes.is_empty() {
            self.variant_bytes.insert(root, node.variant_bytes.clone());
        }
        if !node.optional_bytes.is_empty() {
            self.optional_bytes
                .insert(root, node.optional_bytes.clone());
        }
        if !node.bytes.is_empty() {
            self.byte_members.insert(root, node.bytes.clone());
        }
    }
    // Only an exact, tagged field in the original allocation can lead to
    // another allocation. Never infer this edge from the callee's layout.
    pub fn borrowed_field(
        &mut self,
        data: &super::super::Data,
        parent: Home,
        off: i32,
        loaded: Home,
        receiver: bool,
    ) -> Option<(u32, Home)> {
        let Home::Opaque(cell, false) = loaded else {
            return None;
        };
        let (Home::Input(root, _, base)
        | Home::Mutable(root, _, base)
        | Home::Buffer(root, _, base)) = parent
        else {
            return None;
        };
        let at = base.checked_add(u32::try_from(off).ok()?)?;
        let (_, Scalar::Opaque) = self
            .layouts
            .get(&root)?
            .shared_projection(i32::try_from(at).ok()?, 64)?
        else {
            return None;
        };
        let node = &data.descriptors[*self.descriptors.get(&root)?];
        let &(lane, child) = node.refs.get(&at)?;
        let layout = Layout::argument(lane, data)?;
        // Preserve the original exclusive case only for a direct &mut
        // field of the mutable receiver. All recursive edges are shared.
        let h = if receiver
            && matches!(parent, Home::Mutable(_, _, 0))
            && node.direct_mut.contains(&at)
        {
            Home::Mutable(cell, layout.size, 0)
        } else {
            Home::Input(cell, layout.size, 0)
        };
        self.layouts.insert(cell, layout);
        self.attach(cell, child, data);
        Some((cell, h))
    }

    // On a Result match, cg_clif reduces the tag to i32 and switches on it.
    // Match the same stack result or incoming record in the Err arm.
    // A dynamic tag check below also protects joins and reused slots.
    pub fn identify_error_reads(&mut self, f: &Function, slots: &BTreeMap<StackSlot, Layout>) {
        let d = &f.dfg;
        let definition = |v| d.value_def(d.resolve_aliases(v)).inst();
        if !f.layout.blocks().any(|b| {
            f.layout
                .last_inst(b)
                .is_some_and(|i| matches!(d.insts[i], D::BranchTable { .. }))
        }) {
            return;
        }
        let input_root = entry_root(f);
        for block in f.layout.blocks() {
            let Some(term) = f.layout.last_inst(block) else {
                continue;
            };
            let D::BranchTable { arg, table, .. } = d.insts[term] else {
                continue;
            };
            let Some(reduce) = definition(arg) else {
                continue;
            };
            let D::Unary {
                opcode: O::Ireduce,
                arg,
            } = d.insts[reduce]
            else {
                continue;
            };
            let Some(load) = definition(arg) else {
                continue;
            };
            let same_result = |i: Inst| match d.insts[load] {
                D::StackLoad {
                    opcode: O::StackLoad,
                    stack_slot,
                    offset,
                } if i32::from(offset) == 0
                    && slots.get(&stack_slot).is_some_and(|l| {
                        l.fields
                            .iter()
                            .any(|(_, k)| matches!(k, Scalar::ResultView(_)))
                    }) =>
                {
                    let source = match d.insts[i] {
                        D::Load { arg, .. } => definition(arg),
                        D::StackLoad {
                            opcode: O::StackLoad,
                            ..
                        } => Some(i),
                        _ => None,
                    };
                    matches!(source.map(|inst| &d.insts[inst]),
                        Some(D::StackLoad { stack_slot: s, .. }) if *s == stack_slot)
                }
                D::Load {
                    opcode: O::Load,
                    arg: root,
                    offset,
                    ..
                } if i32::from(offset) == 0 && d.value_type(d.first_result(load)) == types::I64 => {
                    let D::Load {
                        opcode: O::Load,
                        arg,
                        offset,
                        ..
                    } = d.insts[i]
                    else {
                        return false;
                    };
                    let (base, delta) = destination(f, arg);
                    delta.checked_add_signed(i32::from(offset)) == Some(8)
                        && input_root(base).is_some_and(|v| Some(v) == input_root(root))
                }
                _ => false,
            };
            let [ok, err] = d.jump_tables[table].as_slice() else {
                continue;
            };
            let arm = err.block(&d.value_lists);
            if ok.block(&d.value_lists) == arm {
                continue;
            }
            for i in f.layout.block_insts(arm) {
                if same_result(i) {
                    self.error_reads.insert(i);
                }
            }
        }
    }

    pub(super) fn front_limit(&self, view: View) -> Option<(u32, u32)> {
        self.front_limits.as_ref()?.get(&view.offset?).copied()
    }

    pub fn iterator(&self, h: Home) -> Option<&IteratorRecord> {
        self.iterators.get(&IteratorRecord::key(h)?.0)
    }
    // An embedded iterator has a rebased tag and an element count. A
    // standalone iterator receiver uses byte cursors and an immutable
    // byte limit. Adapt exactly one field for an indexed borrow call.
    pub fn project(
        &self,
        a: &mut Asm64,
        h: Home,
        kind: IterKind,
        slot: u32,
    ) -> Result<i32, String> {
        let Some((_, false, tag, field)) = self.endpoint(h, 0, 64)? else {
            return Err("expected protected iterator".into());
        };
        let (actual, marker) = match field {
            Scalar::Iter(k) => (k, 0),
            Scalar::MaybeIter(k, None) => (k, 1),
            _ => return Err("invalid projected cursor".into()),
        };
        if kind != actual
            || !matches!(h, Home::Mutable(..) | Home::Buffer(..))
            || matches!(kind, IterKind::Pointers | IterKind::Parts)
        {
            return Err("incompatible iterator projection".into());
        }
        result_address(a, h, 8)?;
        a.pread(2, 8, 8);
        a.cmpi(2, marker);
        guard_view(a, Cond::Eq);
        a.movi(12, tag);
        a.padd(10, 8, 12);
        a.pload(0, 10, 0);
        a.movi(12, 8);
        a.padd(10, 8, 12);
        a.pread(2, 10, 8);
        check_span(a, 0, kind.stride());
        a.movi(12, kind.stride() as i32);
        a.mul(2, 2, 12);
        a.plocal(4, slot);
        a.pstore(0, 4, 16);
        a.movi(6, 0);
        a.pwrite(6, 4, 8);
        for off in [8, 32] {
            a.movi(12, off);
            a.padd(10, 4, 12);
            a.pwrite(2, 10, 8);
        }
        a.plocal(0, slot);
        Ok(tag)
    }
    // Commit the cursor update only after saving the returned element.
    pub fn commit_projection(
        a: &mut Asm64,
        h: Home,
        slot: u32,
        tag: i32,
        kind: IterKind,
    ) -> Result<(), String> {
        a.plocal(8, slot);
        Self::copy_cursor(a, h, tag, kind)
    }
    fn copy_cursor(a: &mut Asm64, h: Home, tag: i32, kind: IterKind) -> Result<(), String> {
        a.pread(2, 8, 8);
        a.movi(12, 8);
        a.padd(10, 8, 12);
        a.pread(3, 10, 8);
        a.movi(12, 32);
        a.padd(10, 8, 12);
        a.pread(4, 10, 8);
        a.cmp(2, 3);
        guard_view(a, Cond::Ule);
        a.cmp(3, 4);
        guard_view(a, Cond::Ule);
        a.pload(0, 8, 16);
        a.padd(0, 0, 2);
        a.sub(3, 3, 2);
        a.movi(12, kind.stride() as i32);
        a.udiv(4, 3, 12);
        a.mul(6, 4, 12);
        a.cmp(6, 3);
        guard_view(a, Cond::Eq);
        result_address(a, h, 8)?;
        a.movi(12, tag);
        a.padd(10, 8, 12);
        a.pstore(0, 10, 0);
        a.movi(12, 8);
        a.padd(10, 8, 12);
        a.pwrite(4, 10, 8);
        Ok(())
    }
    fn lookup(&self, h: Home) -> Option<(&Layout, u32)> {
        let (id, off) = match h {
            Home::Output(_, off) => (1, off),
            Home::Mutable(id, _, off) | Home::Input(id, _, off) | Home::Buffer(id, _, off) => {
                (id, off)
            }
            _ => return None,
        };
        Some((self.layouts.get(&id)?, off))
    }
    // Only a Rust field map for this source can refine an opaque pair.
    // The callee's expected layout alone does not establish a borrow.
    fn shared_view(&self, h: Home, child: &Layout) -> bool {
        let (root, at) = match h {
            Home::Input(id, _, at) | Home::Mutable(id, _, at) | Home::Buffer(id, _, at) => (id, at),
            _ => return false,
        };
        if !child.fields.iter().all(|&(_, k)| {
            matches!(
                k,
                Scalar::Int(..)
                    | Scalar::RawSlice(1)
                    | Scalar::Ref { mutable: false, .. }
                    | Scalar::Aggregate(_)
            )
        }) {
            return false;
        }
        if !matches!(h, Home::Buffer(..))
            && self
                .typed_views
                .get(&root)
                .is_some_and(|l| l.part(at, child.size).as_ref() == Ok(child))
        {
            return true;
        }
        if at == 0
            && !matches!(h, Home::Buffer(..))
            && self
                .shared_descriptor
                .as_ref()
                .is_some_and(|(id, l)| *id == root && l == child)
        {
            return true;
        }
        self.byte_members.get(&root).is_some_and(|fields| {
            child.fields.iter().all(|&(off, k)| match k {
                Scalar::RawSlice(1) => fields.contains(&(at + off)),
                Scalar::Int(..) => true,
                _ => false,
            })
        })
    }
    pub fn shared_child(&self, h: Home, child: &Layout) -> bool {
        self.lookup(h).is_some_and(|(parent, at)| {
            parent.size > child.size && parent.part(at, child.size).as_ref() == Ok(child)
        })
    }
    // A field can be forwarded in place only if the callee sees the same
    // logical fields AND every sidecar at the same relative address.
    pub fn shared_variant(
        &self,
        a: &mut Asm64,
        h: Home,
        expected: Scalar,
        data: &super::super::Data,
    ) -> Result<bool, String> {
        let Home::Input(id, n, 0) = h else {
            return Ok(false);
        };
        let (Some((parent, 0)), Some(child), Some(&arm)) = (
            self.lookup(h),
            Layout::argument(expected, data),
            self.arms.get(&id),
        ) else {
            return Ok(false);
        };
        if arm.pointer_tag
            || arm.extra.is_some()
            || n != child.size
            || parent.size != n
            || !child.fields.contains(&(arm.word, Scalar::Opaque))
            || parent.fields.len() != child.fields.len() + 1
            || !child.fields.iter().all(|f| parent.fields.contains(f))
            || !parent.fields.contains(&(arm.word, Scalar::Int(64, false)))
        {
            return Ok(false);
        }
        result_address(a, h, 8)?;
        a.movi(12, arm.tag as i32);
        a.padd(10, 8, 12);
        a.pread(0, 10, arm.bytes.into());
        alu::constant(a, 12, arm.value);
        a.cmp(0, 12);
        guard_view(a, if arm.equal { Cond::Ne } else { Cond::Eq });
        Ok(true)
    }
    pub fn shared_base(&self, h: Home, expected: Scalar, data: &super::super::Data) -> bool {
        let (Some((parent, at)), Some(child)) = (self.lookup(h), Layout::argument(expected, data))
        else {
            return false;
        };
        matches!(h, Home::Input(..) | Home::Mutable(..) | Home::Buffer(..))
            && extent(h).is_ok_and(|n| child.size <= n)
            && parent.in_place(at, &child)
    }
    // Verify the complete repeated field map before borrowing the
    // parent's payload and tag table. A subslice retains both aliases.
    pub fn record_table(
        &self,
        h: Home,
        count: u32,
        kind: CopyElement,
        data: &super::super::Data,
    ) -> Option<u32> {
        let (l, base) = self.lookup(h)?;
        let child = match kind {
            CopyElement::Record { layout, .. } => Layout::argument(Scalar::Typed(layout), data)?,
            CopyElement::OsString { .. } => {
                let word = Scalar::Int(64, false);
                Layout {
                    size: 24,
                    fields: vec![(0, word), (8, Scalar::Opaque), (16, word)],
                }
            }
            _ => return None,
        };
        let first = l.tagged(base);
        let (_, tags, _) = kind.projection()?;
        for i in 0..count {
            let at = base + i * child.size;
            if l.part(at, child.size).as_ref() != Ok(&child) || l.tagged(at) != first + i * tags {
                return None;
            }
        }
        first.checked_sub(base)
    }
    pub fn compact_tag(&self, h: Home) -> Option<i32> {
        let (l, base) = self.lookup(h)?;
        let (physical, kind) = l.shared_projection(base as i32, 64)?;
        (kind == Scalar::Opaque).then_some(physical - base as i32)
    }
    pub fn opaque_offset(&self, h: Home) -> Option<i32> {
        let (l, at) = self.lookup(h)?;
        l.fields
            .iter()
            .any(|&(p, k)| p == at && matches!(k, Scalar::OpaqueField(_)))
            .then(|| (l.tagged(at) - at) as i32)
    }
    pub fn adapter_word(&self, h: Home) -> bool {
        self.integer_field(h, 64)
            && self.lookup(h).is_some_and(|(l, _)| {
                l.fields
                    .iter()
                    .filter(|(_, s)| matches!(s, Scalar::Iter(_)))
                    .count()
                    == 2
            })
    }
    pub fn shared_variant_byte(
        &self,
        a: &mut Asm64,
        h: Home,
        data: &super::super::Data,
    ) -> Result<bool, String> {
        let Home::Input(root, remaining, at) = h else {
            return Ok(false);
        };
        let Some(id) = self.descriptor(root) else {
            return Ok(false);
        };
        let Some(paths) = data.descriptors[id].variant_u8.get(&at) else {
            return Ok(false);
        };
        let Some((parent, _)) = self.lookup(h) else {
            return Ok(false);
        };
        if remaining == 0 || parent.size.checked_sub(at) != Some(remaining) {
            return Ok(false);
        }
        Self::test_paths(a, h, parent, at, paths)?;
        a.cmpi(6, 1);
        guard_view(a, Cond::Eq);
        Ok(true)
    }
    // Permit a complete scalar field even when a different field needs
    // a tag. Never expose descriptor metadata, padding or a union overlay.
    pub fn numeric_member(&self, h: Home, bits: u32) -> bool {
        self.numeric_region(h, bits / 8) && self.integer_field(h, bits)
    }
    pub fn numeric_region(&self, h: Home, bytes: u32) -> bool {
        if matches!(h, Home::Mutable(..))
            && bytes == 12
            && self.lookup(h).is_some_and(|(l, p)| {
                l.part(p, bytes).is_ok_and(|f| {
                    f.fields
                        == [
                            (0, Scalar::Int(32, false)),
                            (4, Scalar::Int(8, false)),
                            (5, Scalar::Int(8, false)),
                            (8, Scalar::Int(32, false)),
                        ]
                })
            })
        {
            return true;
        }
        self.lookup(h).is_some_and(|(layout, at)| {
            !layout.fields.starts_with(&Scalar::VEC_FIELDS)
                && layout.fields.iter().all(|(_, kind)| {
                    matches!(
                        kind,
                        Scalar::Opaque
                            | Scalar::Int(..)
                            | Scalar::RawSlice(_)
                            | Scalar::MutSlice(_)
                            | Scalar::Iter(_)
                            | Scalar::MaybeIter(..)
                    )
                })
                && layout.part(at, bytes).is_ok_and(|field| field.plain())
        })
    }
    pub fn plain_payload(&self, h: Home, n: u32) -> bool {
        self.lookup(h).is_some_and(|(l, at)| {
            l.part(at, n).is_ok_and(|part| {
                part.fields
                    .iter()
                    .all(|&(_, k)| matches!(k, Scalar::Int(..)))
            })
        })
    }
    pub fn integer_field(&self, h: Home, bits: u32) -> bool {
        self.lookup(h).is_some_and(|(l, at)| {
            l.fields
                .iter()
                .any(|&(off, s)| off == at && matches!(s,Scalar::Int(b,_) if b==bits))
        })
    }
    // DebugMap keeps has_key and PadAdapterState beside the result
    // and has_fields bytes. Never expose the formatter or padding.
    pub fn map_byte(&self, h: Home, offset: u32) -> bool {
        matches!(h, Home::Mutable(_,_,at) if at==offset)
            && self.lookup(h).is_some_and(|(l, _)| {
                l.size == 16
                    && l.fields
                        == [
                            (0, Scalar::Formatter),
                            (8, Scalar::Int(8, false)),
                            (9, Scalar::Int(8, false)),
                            (10, Scalar::Int(8, false)),
                            (11, Scalar::Int(8, false)),
                        ]
            })
    }
    // CharSearcher stores the encoded needle inline. Bound a shared
    // projection to those four bytes, before the other scalar fields.
    pub fn needle(&self, h: Home) -> bool {
        let Some((l, at)) = self.lookup(h) else {
            return false;
        };
        l.size == 48
            && at == 32
            && l.fields.contains(&(0, Scalar::RawSlice(1)))
            && (32..36).all(|n| l.fields.contains(&(n, Scalar::Int(8, false))))
    }
    // Only the tail of the pinned NulError / FromUtf8Error is public
    // scalar state. Never reborrow the owning Vec prefix as bytes.
    pub fn conversion_tail(&self, h: Home, n: u32) -> bool {
        matches!(h, Home::Input(..))
            && self.lookup(h).is_some_and(|(l, at)| {
                at == 24
                    && l.size == 24 + n
                    && matches!(n, 8 | 16)
                    && l.fields.starts_with(&Scalar::VEC_FIELDS)
                    && l.fields[3..]
                        .iter()
                        .enumerate()
                        .all(|(i, &(at, k))| at == 24 + i as u32 * 8 && k == Scalar::Int(64, false))
                    && l.fields.len() == 3 + (n / 8) as usize
            })
    }
    // A CLIF record copy can combine adjacent integers into one word.
    // Require exact, disjoint coverage. No gaps, tags or partial fields.
    pub fn integer_copy(&self, f: &Function, v: Value, h: Home, off: i32) -> bool {
        let d = &f.dfg;
        let bytes = d.value_type(v).bytes();
        let Home::Input(root, _, _) = h else {
            return false;
        };
        if self.typed_roots.contains(&root) || off < 0 {
            return false;
        }
        let Some((layout, base)) = self.lookup(h) else {
            return false;
        };
        let Some(start) = base.checked_add(off as u32) else {
            return false;
        };
        let Ok(part) = layout.part(start, bytes) else {
            return false;
        };
        let mut end = 0;
        for &(pos, kind) in &part.fields {
            if pos != end || !matches!(kind, Scalar::Int(..)) {
                return false;
            }
            end += width(kind);
        }
        if end != bytes || part.fields.len() < 2 {
            return false;
        }
        // Only a copy may combine fields. Keep the destination's normal
        // store checks and reject a second use or a scalar interpretation.
        let mut uses = f
            .layout
            .blocks()
            .flat_map(|b| f.layout.block_insts(b))
            .filter(|&i| d.inst_values(i).any(|x| d.resolve_aliases(x) == v));
        let Some(i) = uses.next() else { return false };
        uses.next().is_none()
            && match d.insts[i] {
                D::StackStore { arg, .. } => d.resolve_aliases(arg) == v,
                D::Store {
                    opcode: O::Store,
                    args: [word, dst],
                    flags,
                    ..
                } => flags.notrap() && d.resolve_aliases(word) == v && d.resolve_aliases(dst) != v,
                _ => false,
            }
    }
    pub fn shared_load(&self, h: Home, offset: i32, bits: u32) -> bool {
        self.lookup(h).is_some_and(|(layout, base)| {
            if bits == 64
                && offset == 0
                && base == 0
                && layout.size == 16
                && layout.fields == [(0, Scalar::RawSlice(1)), (8, Scalar::Int(64, false))]
            {
                return true;
            }
            offset >= 0
                && offset
                    .checked_add(base as i32)
                    .and_then(|at| layout.shared_projection(at, bits))
                    .is_some()
        })
    }
    pub fn shared_literal(&self, h: Home, off: i32, bits: u32) -> bool {
        matches!(
            self.locate(h, off, bits),
            Ok(Some((Scalar::RawSlice(_) | Scalar::MaybeSlice(_), _)))
        )
    }
    // A shared borrow must cover complete adjacent integers. Reject
    // padding, overlapping variant fields and special descriptor encodings.
    pub fn shared_bytes(&self, h: Home, n: u32) -> bool {
        self.lookup(h).is_some_and(|(l, at)| {
            l.fields
                .iter()
                .all(|(_, k)| matches!(k, Scalar::Opaque | Scalar::Int(..)))
                && l.part(at, n).is_ok_and(|p| p.plain())
        })
    }
    pub fn plain_drop_field(&self, h: Home, n: u32) -> bool {
        self.lookup(h).is_some_and(|(l, at)| {
            l.part(at, n)
                .is_ok_and(|p| p.fields.iter().all(|&(_, kind)| !pointer(kind)))
        })
    }
    pub fn plain_field(&self, h: Home, n: u32) -> bool {
        if matches!(h,Home::Buffer(id,size,0) if size==n && self.numeric_copies.contains(&id)) {
            return true;
        }
        let Some((l, at)) = self.lookup(h) else {
            return !self.contains(h);
        };
        // A complete numeric temporary may have inherited a field map
        // from a larger record copy. It carries no protected sidecars.
        if matches!(h, Home::Buffer(_, _, 0)) && l.size == n && l.plain() {
            return true;
        }
        // Only the separate scalar beside a Vec can be reborrowed.
        // Never expose capacity, length or the allocation cell as bytes.
        if matches!(h, Home::Mutable(..))
            && l.fields.starts_with(&Scalar::VEC_FIELDS)
            && l.fields.len() == 4
            && at == 24
            && l.fields[3] == (24, Scalar::Int(n * 8, false))
        {
            return l.part(at, n).is_ok_and(|p| p.plain());
        }
        if l.fields
            .iter()
            .any(|(_, s)| matches!(s, Scalar::RawSlice(1)))
            && l.fields.iter().all(|(_, s)| {
                matches!(
                    s,
                    Scalar::RawSlice(1) | Scalar::Int(..) | Scalar::OpaqueField(_)
                )
            })
        {
            return l.part(at, n).is_ok_and(|p| p.plain());
        }
        if matches!(h, Home::Input(..))
            && matches!(l.size, 16 | 64)
            && l.fields.first() == Some(&(0, Scalar::Opaque))
            && at >= 8
        {
            return l.part(at, n).is_ok_and(|p| p.plain());
        }
        // Shared adapters may reborrow their ordinary scalar state.
        // Opaque records and shared captures keep their typed field rules.
        if !matches!(l.fields.first(), Some((0, Scalar::MaybeIter(_, Some(_)))))
            && (!matches!(h, Home::Mutable(..) | Home::Input(..))
                || l.fields != Scalar::iter_group_fields(l.size))
        {
            return false;
        }
        let Ok(part) = l.part(at, n) else {
            return false;
        };
        part.plain()
    }
    pub fn panic_info(&self, h: Home) -> bool {
        self.lookup(h)
            .is_some_and(|(l, off)| off == 0 && l.size == 24 && l.fields == Scalar::PANIC_FIELDS)
    }
    pub fn contains(&self, h: Home) -> bool {
        self.iterator(h).is_some() || self.lookup(h).is_some()
    }
    pub fn commit_table(a: &mut Asm64, h: Home, slot: u32) -> Result<(), String> {
        // Transfer only the new front, never the projected authority.
        a.plocal(4, slot);
        a.pread(0, 4, 8);
        cursor_alignment(a, 0, 8);
        result_address(a, h, 8)?;
        a.pread(1, 8, 8);
        a.cmp(1, 0);
        guard_view(a, Cond::Ule);
        a.movi(12, 8);
        a.padd(10, 8, 12);
        a.pread(1, 10, 8);
        a.movi(12, 3);
        a.shr(2, 0, 12);
        a.cmp(2, 1);
        guard_view(a, Cond::Ule);
        a.pwrite(0, 8, 8);
        Ok(())
    }
    pub fn check(&self, h: Home, ret: &Returns) -> Result<(), String> {
        // Copy propagation can type a plain temporary from the numeric
        // fields it will initialize. A plain sret can fill that entire
        // destination only when every byte belongs to an integer field.
        if let (
            Home::Buffer(_, size, 0) | Home::Output(size, 0),
            Returns::Aggregate(n),
            Some((layout, 0)),
        ) = (h, ret, self.lookup(h))
        {
            if size == *n
                && layout.size == size
                && (layout.plain()
                    || matches!(h,Home::Buffer(id,..) if self.numeric_copies.contains(&id))
                    || (matches!(h, Home::Buffer(..))
                        && layout
                            .fields
                            .iter()
                            .all(|&(_, k)| matches!(k, Scalar::Int(..)))))
                && self.iterator(h).is_none()
            {
                return Ok(());
            }
        }
        if matches!(h,Home::Output(n,0) if self.lookup(h).is_none() && Layout::from(ret).is_some_and(|l|l.size==n && l.fields.iter().all(|&(_,k)|matches!(k,Scalar::Int(..)))))
        {
            return Ok(());
        }
        if self.iterator(h).is_some()
            || self.lookup(h) != Layout::from(ret).as_ref().map(|l| (l, 0))
        {
            return Err("incompatible protected result destination".into());
        }
        Ok(())
    }
    pub fn boundary(&mut self) -> Result<(), String> {
        self.roots.clear();
        if !self.pending.is_empty() {
            return Err("incomplete iterator field".into());
        }
        Ok(())
    }
    // Return the record identity, endpoint selector, and displacement
    // to the tagged cell relative to the address supplied by CLIF.
    pub(super) fn endpoint(
        &self,
        h: Home,
        offset: i32,
        bits: u32,
    ) -> Result<Option<((u32, u32), bool, i32, Scalar)>, String> {
        let Some((layout, base)) = self.lookup(h) else {
            return Ok(None);
        };
        let at = base.checked_add_signed(offset).ok_or("record offset")?;
        let end = at.checked_add(bits / 8).ok_or("record bounds")?;
        for &(pos, kind) in &layout.fields {
            if !matches!(kind, Scalar::Iter(_) | Scalar::MaybeIter(..))
                || end <= pos
                || at >= pos + 16
            {
                continue;
            }
            if bits != 64 || (at != pos && at != pos + 8) {
                return Err("partial iterator field".into());
            }
            let id = match h {
                Home::Output(..) => 1,
                Home::Mutable(id, ..) | Home::Buffer(id, ..) | Home::Input(id, ..) => id,
                _ => unreachable!(),
            };
            return Ok(Some((
                (id, pos),
                at != pos,
                (layout.tagged(pos) - base) as i32,
                kind,
            )));
        }
        Ok(None)
    }
    fn trait_capture(h: Home, offset: i32, kind: Scalar) -> Result<((u32, u32), bool), String> {
        let (id, base) = match h {
            Home::Buffer(id, _, base) => (id, base),
            Home::Output(_, base) => (1, base),
            _ => return Err("invalid trait capture".into()),
        };
        let last = kind == Scalar::VTable;
        let at = base
            .checked_add_signed(offset)
            .and_then(|at| at.checked_sub(if last { 8 } else { 0 }))
            .ok_or("invalid trait offset")?;
        Ok(((id, at), last))
    }
    fn locate(&self, h: Home, offset: i32, bits: u32) -> Result<Option<(Scalar, i32)>, String> {
        let Some((layout, base)) = self.lookup(h) else {
            return Ok(None);
        };
        let at = base.checked_add_signed(offset).ok_or("record offset")?;
        let active = if matches!(h, Home::Output(..)) {
            self.output_variant.as_ref().unwrap_or(layout)
        } else {
            layout
        };
        Ok(active
            .field(at, bits)?
            .map(|s| (s, (layout.tagged(at) - base) as i32)))
    }
    // SYS_LITERAL has supplied the immutable root in R0:R1. Store its
    // actual byte extent separately from the Rust element count.
    pub(super) fn write_string(
        &self, a: &mut Asm64, h: Home, offset: i32, len: usize,
    ) -> Result<(), String> {
        let Some((Scalar::Opaque, tag)) = self.locate(h, offset, 64)? else {
            return Err("missing string result field".into());
        };
        self.store_literal(a, h, offset, 64, tag, len)
    }
    pub fn write_literal(
        &self,
        a: &mut Asm64,
        h: Home,
        offset: i32,
        bits: u32,
        len: usize,
    ) -> Result<(), String> {
        let Some((kind @ (Scalar::RawSlice(_) | Scalar::MaybeSlice(_)), tag)) =
            self.locate(h, offset, bits)?
        else {
            return Err("literal requires a shared slice field".into());
        };
        let extent = len + usize::from(matches!(kind, Scalar::MaybeSlice(_)));
        self.store_literal(a, h, offset, bits, tag, extent)
    }
    fn store_literal(
        &self, a: &mut Asm64, h: Home, offset: i32, bits: u32, tag: i32, extent: usize,
    ) -> Result<(), String> {
        result_address(a, h, 8)?;
        a.movi(12, tag);
        a.padd(10, 8, 12);
        a.pstore(0, 10, 0);
        alu::constant(a, 0, extent as i64);
        result_field(a, h, offset, bits, true)
    }
    fn integer_condition(
        a: &mut Asm64,
        arm: super::super::IntegerArm,
        tag: Home,
    ) -> Result<(Cond, Cond), String> {
        load(a, tag, 12)?;
        if (-131072..=131071).contains(&arm.value) {
            a.cmpi(12, arm.value as i32);
        } else {
            // A full-width niche can use the high bit of a capacity.
            alu::constant(a, 8, arm.value);
            a.cmp(12, 8);
        }
        Ok(if arm.equal {
            (Cond::Eq, Cond::Ne)
        } else {
            (Cond::Ne, Cond::Eq)
        })
    }
    fn test_paths(
        a: &mut Asm64,
        h: Home,
        parent: &Layout,
        at: u32,
        paths: &[Vec<(u32, u8, i64, bool)>],
    ) -> Result<(), String> {
        // Test outer tags first. An inner discriminant may be
        // uninitialized when the enclosing variant is inactive.
        a.movi(6, 0);
        for path in paths {
            if path.is_empty() {
                return Err("missing slice discriminant".into());
            }
            let mut skip = Vec::new();
            for &(pos, bytes, value, equal) in path {
                if bytes == 0 && value == 0 && parent.fields.contains(&(pos, Scalar::Opaque)) {
                    result_address(a, h, 8)?;
                    a.pload(0, 8, parent.tagged(pos) as i32 - at as i32);
                    a.or(0, 0, 1);
                } else {
                    if !parent
                        .fields
                        .contains(&(pos, Scalar::Int(u32::from(bytes) * 8, false)))
                    {
                        return Err("missing slice discriminant".into());
                    }
                    result_address(a, h, 8)?;
                    a.movi(12, pos as i32 - at as i32);
                    a.padd(10, 8, 12);
                    a.pread(0, 10, bytes.into());
                }
                alu::constant(a, 12, value);
                a.cmp(0, 12);
                let miss = if equal { Cond::Ne } else { Cond::Eq };
                skip.push((a.here(), miss));
                a.bcc(miss, 0);
            }
            a.movi(6, 1);
            let end = a.here();
            for (site, cond) in skip {
                patch(a, site, cond, end)?;
            }
        }
        Ok(())
    }
    pub fn byte_view(&self, a: &mut Asm64, h: Home) -> Result<Home, String> {
        if let Home::Opaque(slot, false) = h {
            if let Some(&(view, flag)) = self.byte_snapshots.get(&slot) {
                load(a, flag, 12)?;
                a.cmpi(12, 1);
                guard_view(a, Cond::Eq);
                return Ok(Home::Slice(view));
            }
        }
        Ok(h)
    }
    pub fn packed_byte(&self, a: &mut Asm64, h: Home, index: u32) -> Result<bool, String> {
        let Home::Opaque(slot, false) = h else {
            return Ok(false);
        };
        let Some(&(arm, tag, value)) = self.payloads.get(&slot) else {
            return Ok(false);
        };
        if index >= arm.packed_bytes {
            return Ok(false);
        }
        let (active, _) = Self::integer_condition(a, arm, tag)?;
        guard_view(a, active);
        load(a, value, 0)?;
        a.movi(12, index as i32 * 8);
        a.shr(0, 0, 12);
        a.movi(12, 255);
        a.and(0, 0, 12);
        Ok(true)
    }
    pub fn has_integer(&self, slot: u32) -> bool {
        self.payloads.contains_key(&slot)
    }
    pub fn integer_word(&self, a: &mut Asm64, h: Home, bits: u32) -> Result<Home, String> {
        if let (Home::Opaque(slot, false), 64) = (h, bits) {
            if let Some(&(arm, tag, value)) = self.payloads.get(&slot) {
                let (active, _) = Self::integer_condition(a, arm, tag)?;
                guard_view(a, active);
                return Ok(value);
            }
        }
        Ok(h)
    }
    pub fn write(
        &mut self,
        data: &super::super::Data,
        a: &mut Asm64,
        h: Home,
        offset: i32,
        bits: u32,
        value: Home,
    ) -> Result<(), String> {
        if let Home::Buffer(id, ..) = h {
            self.numeric_copies.remove(&id);
        }
        // A nested direct enum can share its first word with the outer
        // error variant. Write the packed bytes and clear the inactive tag.
        if let (Home::Buffer(id, n, 0), Home::Scalar(_), 0, 64) = (h, value, offset, bits) {
            if let Some(layout) = self.layouts.get(&id) {
                if n >= 16
                    && layout.fields.contains(&(0, Scalar::Opaque))
                    && layout.fields.contains(&(8, Scalar::Opaque))
                    && layout.fields.contains(&(4, Scalar::Int(32, false)))
                    && (0..4).all(|p| layout.fields.contains(&(p, Scalar::Int(8, false))))
                    && layout.fields.iter().all(|&(p, k)| {
                        p >= 8
                            || (p == 0 && k == Scalar::Opaque)
                            || matches!(k, Scalar::Int(8 | 32, _))
                    })
                {
                    result_address(a, h, 8)?;
                    a.movi(0, 0);
                    a.movi(1, 0);
                    a.pstore(0, 8, layout.tagged(0) as i32);
                    load(a, value, 0)?;
                    return result_field(a, h, 0, 64, true);
                }
            }
        }
        if let Some(it) = IteratorRecord::key(h).and_then(|(id, _)| self.iterators.get_mut(&id)) {
            return it.write(a, h, offset, bits, value);
        }
        if let Some((key, last, tag, kind)) = self.endpoint(h, offset, bits)? {
            if let (
                Home::Mutable(..),
                Scalar::Iter(
                    k @ (IterKind::Plain(_)
                    | IterKind::Mutable(_)
                    | IterKind::Parts
                    | IterKind::Descriptors),
                ),
                Home::Slice(v) | Home::PartCursor(v) | Home::Cursor(v),
            ) = (h, kind, value)
            {
                if last || self.fronts.remove(&key) != Some(v.root) {
                    return Err("invalid iterator front update".into());
                }
                // An inlined next writes only the front. Rebase the record
                // and shorten its count while keeping the old element live.
                self.roots.remove(&key);
                let end = View {
                    offset: Some(v.length),
                    ..v
                };
                let end = if k == IterKind::Parts {
                    Home::PartCursor(end)
                } else if k == IterKind::Descriptors {
                    Home::Cursor(end)
                } else {
                    Home::Slice(end)
                };
                send_iter(a, value, end, 0, None, k)?;
                result_address(a, h, 8)?;
                a.movi(12, tag);
                a.padd(10, 8, 12);
                a.pstore(0, 10, 0);
                a.movi(12, offset + 8);
                a.padd(10, 8, 12);
                a.pwrite(2, 10, 8);
                return Ok(());
            }
            // A mutable pointer iterator retains its base and total count.
            // A front update is a displacement in that same table.
            if matches!(h, Home::Mutable(..)) && kind == Scalar::Iter(IterKind::Pointers) {
                let Home::PtrCursor(view) = value else {
                    return Err("expected pointer cursor".into());
                };
                if last || self.table_roots.get(&key) != Some(&view.root) {
                    return Err("invalid pointer iterator update".into());
                }
                view.position(a, 0)?;
                cursor_alignment(a, 0, 8);
                load(a, Home::Scalar(view.length), 1)?;
                a.cmp(0, 1);
                guard_view(a, Cond::Ule);
                result_address(a, h, 8)?;
                a.movi(12, offset);
                a.padd(10, 8, 12);
                a.pread(1, 10, 8);
                a.cmp(1, 0);
                guard_view(a, Cond::Ule);
                a.pwrite(0, 10, 8);
                return Ok(());
            }
            self.roots.remove(&key);
            let optional = matches!(kind, Scalar::MaybeIter(..));
            // A None constant can include an arbitrary second word.
            if optional && last && matches!(value, Home::Scalar(_)) {
                result_address(a, h, 8)?;
                a.movi(12, offset - 8);
                a.padd(10, 8, 12);
                a.pread(0, 10, 8);
                a.cmpi(0, 0);
                guard_view(a, Cond::Eq);
                return Ok(());
            }
            if optional && !last && matches!(value, Home::Scalar(_)) {
                load(a, value, 0)?;
                a.cmpi(0, 0);
                guard_view(a, Cond::Eq);
                result_address(a, h, 8)?;
                a.movi(12, offset);
                a.padd(10, 8, 12);
                a.pwrite(0, 10, 8);
                return Ok(());
            }
            let Some((other, prior)) = self.pending.remove(&key) else {
                self.pending.insert(key, (last, value));
                return Ok(());
            };
            if last == other {
                return Err("duplicate iterator endpoint".into());
            }
            let (cursor, end) = if last { (prior, value) } else { (value, prior) };
            if optional {
                send_maybe_iter(a, cursor, end, 0, None, iterator_kind(kind))?;
            } else {
                send_iter(a, cursor, end, 0, None, iterator_kind(kind))?;
            }
            result_address(a, h, 8)?;
            a.movi(12, tag);
            a.padd(10, 8, 12);
            a.pstore(0, 10, 0);
            // Rebase the protected cursor at zero. End becomes the
            // remaining byte count, separate from the front offset.
            a.movi(12, offset - if last { 8 } else { 0 });
            a.padd(10, 8, 12);
            if optional {
                a.or(4, 0, 1);
                a.movi(0, 0);
                a.cmpi(4, 0);
                a.bcc(Cond::Eq, 2);
                a.movi(0, 1);
            } else {
                a.movi(0, 0);
            }
            a.pwrite(0, 10, 8);
            a.movi(12, 8);
            a.padd(10, 10, 12);
            a.pwrite(2, 10, 8);
            return Ok(());
        }
        if let Some((kind, tag)) = self.locate(h, offset, bits)? {
            // An indirect return can carry an incoming reference, never
            // the address of an environment allocated in this frame.
            if let (Scalar::Opaque, Home::Scalar(_)) = (kind, value) {
                if !data.integer_pointer_cast
                    && bits == 64
                    && self.lookup(h).is_some_and(|(l, base)| {
                        base.checked_add_signed(offset).is_some_and(|p| {
                            (matches!(h, Home::Buffer(..))
                                && l.fields.contains(&(p, Scalar::Int(64, false))))
                                || (matches!(h, Home::Output(..))
                                    && data.result_word.is_some_and(|arm| {
                                        !arm.narrow && !arm.pointer_tag && p == arm.word
                                    }))
                        })
                    })
                {
                    load(a, value, 0)?;
                    result_field(a, h, offset, bits, true)?;
                    a.movi(0, 0);
                    a.movi(1, 0);
                    result_address(a, h, 8)?;
                    a.movi(12, tag);
                    a.padd(10, 8, 12);
                    a.pstore(0, 10, 0);
                    return Ok(());
                }
            }
            if let (Scalar::Opaque, Home::Variant(slot, _, number)) = (kind, value) {
                if self.lookup(h).is_some_and(|(layout, base)| {
                    base.checked_add_signed(offset)
                        .is_some_and(|p| layout.fields.contains(&(p, Scalar::Int(64, false))))
                }) {
                    load(a, Home::Scalar(number), 0)?;
                    result_field(a, h, offset, bits, true)?;
                    a.plocal(10, slot);
                    a.pload(0, 10, 0);
                    result_address(a, h, 8)?;
                    a.movi(12, tag);
                    a.padd(10, 8, 12);
                    a.pstore(0, 10, 0);
                    return Ok(());
                }
            }
            let value = if kind == Scalar::RawSlice(1) {
                self.byte_view(a, value)?
            } else {
                value
            };
            let returning = matches!(h, Home::Output(..)) && self.closure_inputs.is_some();
            if returning
                && self
                    .closure_inputs
                    .as_ref()
                    .is_some_and(|v| !v.contains(&value))
            {
                return Err("escaping local closure capture".into());
            }
            // Stack transport preserves the niche. Materializing a required
            // shared slice from an optional byte view needs an active payload.
            let value = match (kind, value) {
                (Scalar::RawSlice(1), Home::NullableView(view, present)) => {
                    load(a, Home::Scalar(present), 12)?;
                    a.cmpi(12, 1);
                    guard_view(a, Cond::Eq);
                    Home::Slice(view)
                }
                _ => value,
            };
            // A fieldwise enum move must carry the active scalar as well
            // as the independent protected sidecar. Never copy pointer bits
            // into the logical word, even when the destination overlaps.
            if let (Scalar::Opaque, Home::Opaque(slot, false)) = (kind, value) {
                if let Some(&(src, at, word)) = self.copy_words.get(&slot) {
                    let layout = &self.layouts[&src];
                    if bits == 64
                        && offset == at as i32
                        && self.lookup(h) == Some((layout, 0))
                        && extent(h)? == layout.size
                        && !(matches!(h, Home::Output(..)) && self.output_variant.is_some())
                    {
                        load(a, word, 0)?;
                        result_field(a, h, offset, bits, true)?;
                    }
                } else if let Some(&(arm, tag_word, number)) = self.payloads.get(&slot) {
                    if self.lookup(h).is_some_and(|(l, base)| {
                        base.checked_add_signed(offset) == Some(arm.word)
                            && l.fields.contains(&(arm.word, Scalar::Int(64, false)))
                    }) {
                        let (_, inactive) = Self::integer_condition(a, arm, tag_word)?;
                        let skip = a.here();
                        a.bcc(inactive, 0);
                        load(a, number, 0)?;
                        result_field(a, h, offset, bits, true)?;
                        patch(a, skip, inactive, a.here())?;
                    }
                }
            }
            match (kind, value) {
                (Scalar::Zst(align, write), Home::Zst(slot, actual, mutable))
                    if align == actual && (!write || mutable) =>
                {
                    a.plocal(10, slot);
                    a.pload(0, 10, 0);
                }
                (Scalar::Iterator(k), v @ Home::Mutable(_, 16, 0))
                    if matches!(h, Home::Buffer(..))
                        && self
                            .iterator(v)
                            .is_some_and(|it| it.kind == k && it.initialized == 3) =>
                {
                    result_address(a, v, 0)?
                }
                // A captured environment aliases its original tagged storage.
                (
                    lane @ (Scalar::Builder(..)
                    | Scalar::Closure(_, Some(true))
                    | Scalar::SliceRef(1)),
                    v @ (Home::Mutable(..) | Home::Buffer(..)),
                ) if (matches!(h, Home::Buffer(..)) || returning)
                    && self.lookup(v).is_some_and(|(parent, at)| {
                        at == 0 && Some(parent) == Layout::argument(lane, data).as_ref()
                    }) =>
                {
                    result_address(a, v, 0)?
                }
                (Scalar::MutAggregate(n), v @ (Home::Mutable(..) | Home::Buffer(..)))
                    if (matches!(h, Home::Buffer(..)) || returning) && self.plain_field(v, n) =>
                {
                    field_address(a, v, n, true, 0)?
                }
                (Scalar::Aggregate(n), v @ Home::Buffer(_, bytes, 0))
                    if matches!(h, Home::Buffer(..)) && n == bytes && !self.contains(v) =>
                {
                    result_address(a, v, 0)?
                }
                (Scalar::Aggregate(n), v @ Home::Input(_, bytes, 0))
                    if matches!(h, Home::Buffer(..)) && n == bytes && !self.contains(v) =>
                {
                    result_address(a, v, 0)?
                }
                (Scalar::Aggregate(n), v @ Home::Mutable(_, bytes, _))
                    if n == bytes && !self.contains(v) =>
                {
                    result_address(a, v, 0)?
                }
                (Scalar::DynData(true), Home::Scalar(_))
                    if matches!(h, Home::Buffer(..))
                        && offset == 0
                        && self.lookup(h).is_some_and(|(l, base)| {
                            base == 0
                                && matches!(
                                    l.fields.as_slice(),
                                    [
                                        (0, Scalar::DynData(true)),
                                        (8, Scalar::VTable),
                                        (16, Scalar::MutAggregate(1))
                                    ]
                                )
                        }) =>
                {
                    load(a, value, 0)?;
                    a.cmpi(0, 0);
                    guard_view(a, Cond::Eq);
                    a.movi(1, 0);
                    result_address(a, h, 8)?;
                    a.pstore(0, 8, 32);
                    return Ok(());
                }
                (Scalar::DynData(true), Home::DynData(_, true))
                | (Scalar::DynData(false), Home::DynData(_, false))
                | (Scalar::VTable, Home::VTable(_)) => {
                    // Publish both tags together. A lone store must never combine
                    // a fresh receiver with the previous vtable in this slot.
                    let (key, last) = Self::trait_capture(h, offset, kind)?;
                    self.roots.remove(&key);
                    let Some((other, prior)) = self.pending.remove(&key) else {
                        self.pending.insert(key, (last, value));
                        return Ok(());
                    };
                    let (data, table) = if last { (prior, value) } else { (value, prior) };
                    let (Home::DynData(x, _), Home::VTable(y)) = (data, table) else {
                        return Err("invalid dynamic capture".into());
                    };
                    if last == other || x + 1 != y {
                        return Err("unpaired dynamic capture".into());
                    }
                    result_address(a, h, 8)?;
                    a.movi(12, if last { tag - 16 } else { tag });
                    a.padd(6, 8, 12);
                    for (src, off) in [(x, 0), (y, 16)] {
                        a.plocal(10, src);
                        a.pload(0, 10, 0);
                        a.pstore(0, 6, off);
                    }
                    return Ok(());
                }
                (
                    Scalar::Thin(1, false),
                    Home::Raw(_) | Home::Slice(_) | Home::Thin(_, 1, false),
                ) => {
                    thin_address(a, value, 0, 0)?;
                }
                // Copy only a proven tag or an exact null. A slice's
                // length is stored separately by its metadata lane.
                (
                    Scalar::Opaque,
                    Home::Slice(_) | Home::Raw(_) | Home::Thin(..) | Home::Ref(..),
                ) => thin_address(a, value, 0, 0)?,
                // A local address may only be staged in another frame-local record.
                (Scalar::Opaque, Home::Cell(..)) if matches!(h, Home::Buffer(..)) => {
                    thin_address(a, value, 0, 0)?
                }
                (Scalar::Opaque, Home::Zst(slot, ..)) => {
                    a.plocal(10, slot);
                    a.pload(0, 10, 0);
                }
                (Scalar::Opaque, v @ (Home::Input(..) | Home::Mutable(..))) => {
                    result_address(a, v, 0)?
                }
                (Scalar::Opaque, v @ Home::Buffer(_, _, 0)) if matches!(h, Home::Buffer(..)) => {
                    result_address(a, v, 0)?
                }
                (Scalar::Opaque, Home::Formatter(slot)) if matches!(h, Home::Buffer(..)) => {
                    a.plocal(10, slot);
                    a.pload(0, 10, 0);
                }
                (Scalar::Opaque, Home::NullableView(view, present)) => {
                    load(a, Home::Scalar(present), 12)?;
                    a.movi(0, 0);
                    a.movi(1, 0);
                    a.cmpi(12, 0);
                    let absent = a.here();
                    a.bcc(Cond::Eq, 0);
                    thin_address(a, Home::Slice(view), 0, 0)?;
                    let end = a.here();
                    patch(a, absent, Cond::Eq, end)?;
                }
                (Scalar::Opaque, Home::Scalar(id)) if self.null_constants.contains(&id) => {
                    a.movi(0, 0);
                    a.movi(1, 0);
                }
                (Scalar::FormatRef, Home::FormatRef(slot, false))
                | (Scalar::Opaque, Home::Opaque(slot, false))
                | (Scalar::Formatter, Home::Formatter(slot))
                | (Scalar::OptionPtr, Home::Thin(slot, 0, false)) => {
                    a.plocal(10, slot);
                    a.pload(0, 10, 0);
                }
                (Scalar::MaybeSlice(_) | Scalar::Optional(_, _), Home::Scalar(_)) => {
                    // Only null can construct the inactive niche. Do not
                    // touch either tag on an exhausted iterator.
                    load(a, value, 0)?;
                    a.cmpi(0, 0);
                    guard_view(a, Cond::Eq);
                    return result_field(a, h, offset, bits, true);
                }
                (Scalar::ResultView(_), Home::Scalar(_)) => {
                    // Err stores valid_up_to in the same word as Ok's cursor.
                    load(a, value, 0)?;
                    return result_field(a, h, offset, bits, true);
                }
                (
                    Scalar::ResultView(true) | Scalar::MutSlice(_),
                    Home::Raw(view) | Home::Slice(view),
                ) if !view.mutable => {
                    return Err("shared view in mutable result".into());
                }
                (
                    Scalar::MaybeSlice(_)
                    | Scalar::RawSlice(_)
                    | Scalar::MutSlice(_)
                    | Scalar::ResultView(_),
                    Home::Raw(view) | Home::Slice(view),
                ) => {
                    view.position(a, 2)?;
                    load(a, Home::Scalar(view.length), 3)?;
                    a.cmp(2, 3);
                    guard_view(a, Cond::Ule);
                    a.sub(3, 3, 2);
                    a.plocal(10, view.root);
                    a.pload(0, 10, 0);
                    a.padd(0, 0, 2);
                    result_address(a, h, 8)?;
                    a.movi(12, offset);
                    a.padd(10, 8, 12);
                    // Encode remaining capacity plus one. Even an empty
                    // valid substring has a non-null reference.
                    if matches!(kind, Scalar::MaybeSlice(_)) {
                        a.addi(3, 3, 1);
                    }
                    a.pwrite(3, 10, 8);
                }
                (Scalar::MutSlice(1), v @ Home::Mutable(_, bytes, at))
                    if matches!(h, Home::Buffer(..))
                        && self.plain_field(v, bytes)
                        && matches!(at, 0x28f1 | 0x28a0) =>
                {
                    let n = if at == 0x28f1 { 19 } else { 32 };
                    field_address(a, v, n, true, 0)?;
                    result_address(a, h, 8)?;
                    a.movi(12, offset);
                    a.padd(10, 8, 12);
                    a.movi(3, n as i32);
                    a.pwrite(3, 10, 8);
                }
                (Scalar::Optional(n, false), Home::Slice(v) | Home::Raw(v)) => {
                    // The head needs one complete element, even when the
                    // following tail has zero length.
                    v.access(a, 0, n, false)?;
                    a.movi(12, 0);
                    a.padd(0, 8, 12);
                    result_address(a, h, 8)?;
                    a.movi(12, offset);
                    a.padd(10, 8, 12);
                    a.movi(2, 1);
                    a.pwrite(2, 10, 8);
                }
                (
                    Scalar::Ref {
                        bits,
                        mutable: false,
                    },
                    v @ Home::Optional { .. },
                ) => ref_address(a, v, 0, bits, false)?,
                (Scalar::Ref { bits, mutable }, v @ Home::Mutable(..))
                    if matches!(h, Home::Buffer(..)) && self.plain_field(v, bits / 8) =>
                {
                    field_address(a, v, bits / 8, mutable, 0)?
                }
                (Scalar::Ref { bits, mutable }, v @ Home::Ref(..)) => {
                    ref_address(a, v, 0, bits, mutable)?
                }
                (
                    Scalar::Ref {
                        bits,
                        mutable: false,
                    },
                    v @ Home::Buffer(_, n, 0),
                ) if matches!(h, Home::Buffer(..)) && bits == n * 8 && !self.contains(v) => {
                    result_address(a, v, 0)?
                }
                (Scalar::Ref { bits, mutable }, v @ Home::Cell(..))
                    if matches!(h, Home::Buffer(..)) =>
                {
                    ref_address(a, v, 0, bits, mutable)?
                }
                (
                    Scalar::Ref {
                        bits,
                        mutable: false,
                    },
                    Home::Input(slot, n, 0),
                ) if bits == n * 8 => {
                    a.plocal(10, slot);
                    a.pload(0, 10, 0);
                }
                _ => return Err("unprotected record field".into()),
            }
            result_address(a, h, 8)?;
            a.movi(12, tag);
            a.padd(10, 8, 12);
            a.pstore(0, 10, 0);
            return Ok(());
        }
        if bits <= 64 {
            // Fieldwise extraction of a complete Vec-like record. Its
            // capacity is in logical storage even when a different variant
            // has a sidecar at that offset. Require the whole tagged shape.
            if let (Home::Opaque(slot, false), 64) = (value, bits) {
                if let Some(&(id, at, number)) = self.copy_words.get(&slot) {
                    if let Some((child, 0)) = self.lookup(h) {
                        let parent = &self.layouts[&id];
                        if (offset == 0 || offset == 16)
                            && at >= offset as u32
                            && child.size >= 24
                            && child.size == extent(h)?
                            && at - offset as u32 + child.size <= parent.size
                            && child.fields.starts_with(&Scalar::VEC_FIELDS)
                            && child
                                .fields
                                .iter()
                                .all(|&(p, k)| parent.fields.contains(&(at - offset as u32 + p, k)))
                        {
                            load(a, number, 0)?;
                            return result_field(a, h, offset, bits, true);
                        }
                    }
                }
            }
            let value = self.integer_word(a, value, bits)?;
            load(a, value, 0)?
        } else {
            load_wide(a, value, 0)?
        }
        result_field(a, h, offset, bits, true)
    }
    pub fn read(
        &mut self,
        data: &super::super::Data,
        a: &mut Asm64,
        next: &mut Slots,
        i: Inst,
        h: Home,
        offset: i32,
        ty: Type,
    ) -> Result<Home, String> {
        if matches!(h,Home::Buffer(id,_,_) if self.numeric_copies.contains(&id))
            && ty.is_int()
            && ty.bits() == 64
        {
            return read_field(a, next, h, offset, ty, false);
        }
        // An opaque receiver permits only a declared field, never
        // padding, a prefix of a tag, or a word spanning adjacent fields.
        if let Home::Input(id, _, base) = h {
            if self.typed_roots.contains(&id) {
                let at = base
                    .checked_add_signed(offset)
                    .ok_or("typed record offset")?;
                if !self.layouts[&id].fields.iter().any(|&(pos, s)| match s {
                    Scalar::Iter(_) | Scalar::MaybeIter(..) => {
                        ty.bits() == 64 && (at == pos || at == pos + 8)
                    }
                    _ => at == pos && ty.bytes() == width(s),
                }) {
                    return Err("invalid typed record field".into());
                }
            }
        }
        // A reused None may still have an old tagged tail. Check the
        // niche before reading either the tail pointer or its count.
        if let Some((_, base)) = self.lookup(h).filter(|(layout, base)| {
            matches!(layout.fields.first(), Some((0, Scalar::Optional(_, _))))
                && base.checked_add_signed(offset).is_some_and(|at| at >= 8)
        }) {
            result_address(a, h, 8)?;
            a.movi(12, -(base as i32));
            a.padd(10, 8, 12);
            a.pread(0, 10, 8);
            a.cmpi(0, 1);
            guard_view(a, Cond::Eq);
        }
        if let Some(it) = IteratorRecord::key(h).and_then(|(id, _)| self.iterators.get(&id)) {
            return it.read(a, next, h, offset, ty.bits(), self.front_limits.as_mut());
        }
        if let Some((key, last, tag, kind)) = self.endpoint(h, offset, ty.bits())? {
            if self.pending.contains_key(&key) {
                return Err("incomplete iterator load".into());
            }
            let table = kind == Scalar::Iter(IterKind::Pointers);
            let roots = if table && matches!(h, Home::Mutable(..)) {
                &mut self.table_roots
            } else {
                &mut self.roots
            };
            let slot = *roots
                .entry(key)
                .or_insert(*self.snapshots.get(&i).ok_or("missing iterator snapshot")?);
            result_address(a, h, 8)?;
            a.movi(12, tag);
            a.padd(10, 8, 12);
            if !last
                && matches!(
                    (h, kind),
                    (
                        Home::Mutable(..),
                        Scalar::Iter(
                            IterKind::Plain(_)
                                | IterKind::Mutable(_)
                                | IterKind::Parts
                                | IterKind::Descriptors
                        )
                    )
                )
            {
                self.fronts.insert(key, slot);
            }
            if let Scalar::MaybeIter(_, outer) = kind {
                let start = offset - if last { 8 } else { 0 };
                if let Some((d, v)) = outer {
                    a.movi(12, start + d as i32);
                    a.padd(10, 8, 12);
                    a.pread(0, 10, 4);
                    a.cmpi(0, v as i32);
                    guard_view(a, Cond::Ne);
                }
                // An explicit outer None leaves both inner words inactive.
                let inactive = if self
                    .lookup(h)
                    .is_some_and(|(l, _)| l.fields.first() == Some(&(0, Scalar::IterTag)))
                {
                    a.movi(12, start - 8);
                    a.padd(10, 8, 12);
                    a.pread(4, 10, 8);
                    a.cmpi(4, 1);
                    guard_view(a, Cond::Ule);
                    a.cmpi(4, 0);
                    let site = a.here();
                    a.bcc(Cond::Eq, 0);
                    Some(site)
                } else {
                    None
                };
                a.movi(12, start);
                a.padd(10, 8, 12);
                a.pread(4, 10, 8);
                if let Some(site) = inactive {
                    patch(a, site, Cond::Eq, a.here())?;
                }
                a.cmpi(4, 1);
                guard_view(a, Cond::Ule);
                // An inactive record may retain a stale protected field.
                a.movi(0, 0);
                a.movi(1, 0);
                a.movi(2, 0);
                a.cmpi(4, 0);
                let absent = a.here();
                a.bcc(Cond::Eq, 0);
                a.movi(12, tag);
                a.padd(10, 8, 12);
                a.pload(0, 10, 0);
                a.or(4, 0, 1);
                a.cmpi(4, 0);
                guard_view(a, Cond::Ne);
                a.movi(12, start + 8);
                a.padd(10, 8, 12);
                a.pread(2, 10, 8);
                patch(a, absent, Cond::Eq, a.here())?;
                let mut k = iterator_kind(kind);
                if let (Home::Input(id, ..), IterKind::Mutable(n)) = (h, k) {
                    if self.typed_roots.contains(&id) {
                        k = IterKind::Plain(n);
                    }
                }
                let (cursor, end) = save_maybe_iter(a, next, 0, slot, k)?;
                return Ok(if last { end } else { cursor });
            }
            a.pload(0, 10, 0);
            a.movi(12, offset + if last { 0 } else { 8 });
            a.padd(10, 8, 12);
            a.pread(2, 10, 8);
            let kind = match (h, iterator_kind(kind)) {
                (Home::Input(id, ..), IterKind::Mutable(n)) if self.typed_roots.contains(&id) => {
                    IterKind::Plain(n)
                }
                (_, k) => k,
            };
            let (cursor, end) = save_iter(a, next, 0, slot, kind);
            if table && !last {
                let Home::PtrCursor(mut v) = cursor else {
                    unreachable!()
                };
                result_address(a, h, 8)?;
                a.movi(12, offset);
                a.padd(10, 8, 12);
                a.pread(0, 10, 8);
                cursor_alignment(a, 0, 8);
                load(a, Home::Scalar(v.length), 1)?;
                a.cmp(0, 1);
                guard_view(a, Cond::Ule);
                let Home::Scalar(pos) = save(a, next, 0) else {
                    unreachable!()
                };
                v.offset = Some(pos);
                return Ok(Home::PtrCursor(v));
            }
            return Ok(if last { end } else { cursor });
        }
        // A packed numeric arm can contain two separate 32-bit fields.
        // Validate the actual tag before reading either half.
        if let Home::Buffer(id, _, base) = h {
            if let Some(&arm) = self.arms.get(&id) {
                if let Some(at) = base.checked_add_signed(offset) {
                    if !arm.pointer_tag
                        && ty.bits() == 64
                        && arm.plain_tail == Some((at, 8))
                        && at + 4 == arm.word
                        && arm.tag + arm.bytes <= at
                    {
                        a.plocal(8, id);
                        a.movi(12, arm.tag as i32);
                        a.padd(10, 8, 12);
                        a.pread(0, 10, arm.bytes.into());
                        let tag = save(a, next, 0);
                        let (active, _) = Self::integer_condition(a, arm, tag)?;
                        guard_view(a, active);
                        return read_field(a, next, h, offset, ty, true);
                    }
                    if !arm.pointer_tag
                        && ty.bits() < 64
                        && at >= arm.word
                        && at + ty.bytes() <= arm.word + 8
                        && self.layouts[&id]
                            .fields
                            .contains(&(at, Scalar::Int(ty.bits(), false)))
                    {
                        a.plocal(8, id);
                        a.movi(12, arm.tag as i32);
                        a.padd(10, 8, 12);
                        a.pread(0, 10, arm.bytes.into());
                        let tag = save(a, next, 0);
                        let (active, _) = Self::integer_condition(a, arm, tag)?;
                        guard_view(a, active);
                        return read_result(a, next, h, offset, ty);
                    }
                }
            }
        }
        let Some((kind, tag)) = self.locate(h, offset, ty.bits())? else {
            return read_result(a, next, h, offset, ty);
        };
        if matches!(kind, Scalar::ResultView(_)) {
            result_address(a, h, 8)?;
            a.movi(12, offset - 8);
            a.padd(10, 8, 12);
            a.pread(0, 10, 8);
            let error = self.error_reads.contains(&i);
            a.cmpi(0, i32::from(error));
            guard_view(a, Cond::Eq);
            if error {
                return read_result(a, next, h, offset, ty);
            }
        }
        if kind == Scalar::OptionPtr {
            result_address(a, h, 8)?;
            a.movi(12, offset - 16);
            a.padd(10, 8, 12);
            a.pread(0, 10, 8);
            a.cmpi(0, 1);
            guard_view(a, Cond::Eq);
        }
        let slot = *self.snapshots.get(&i).ok_or("invalid protected load")?;
        // Check the active variant before loading either the protected
        // pair or its length. A different arm can reuse both offsets.
        let projection = self.query_loads.get(&i)
            .map(|id| &data.query_bytes[id])
            .or_else(|| self.projected_loads.contains(&i).then_some(&data.projected_bytes));
        if let Some(fields) = projection {
            let (Scalar::Opaque, Home::Input(root, _, 0)) = (kind, h) else {
                return Err("invalid projected slice source".into());
            };
            let layout = self.layouts.get(&root).ok_or("missing projected slice layout")?;
            let at = u32::try_from(offset).map_err(|_| "invalid projected slice offset")?;
            let paths = fields.get(&at).ok_or("missing projected slice path")?;
            if !layout.fields.contains(&(at + 8, Scalar::Int(64, false))) {
                return Err("missing projected slice length".into());
            }
            Self::test_paths(a, h, layout, 0, paths)?;
            a.cmpi(6, 1);
            guard_view(a, Cond::Eq);
        }
        if let Scalar::Optional(bytes, write) = kind {
            result_address(a, h, 8)?;
            a.movi(12, offset);
            a.padd(10, 8, 12);
            a.pread(2, 10, 8);
            a.cmpi(2, 1);
            guard_view(a, Cond::Ule);
            a.cmpi(2, 0);
            let absent = a.here();
            a.bcc(Cond::Eq, 0);
            a.movi(12, tag);
            a.padd(10, 8, 12);
            a.pload(0, 10, 0);
            patch(a, absent, Cond::Eq, a.here())?;
            return Ok(save_optional(a, next, slot, bytes, write));
        }
        if let Scalar::MaybeSlice(stride) = kind {
            result_address(a, h, 8)?;
            a.movi(12, offset);
            a.padd(10, 8, 12);
            a.pread(4, 10, 8);
            a.movi(3, 0);
            a.movi(2, 0);
            a.cmpi(4, 0);
            let absent = a.here();
            a.bcc(Cond::Eq, 0);
            a.subi(4, 4, 1);
            a.movi(12, offset + 8);
            a.padd(10, 8, 12);
            a.pread(2, 10, 8);
            alu::constant(a, 12, i64::from(stride));
            a.udiv(4, 4, 12);
            a.cmp(2, 4);
            guard_view(a, Cond::Ule);
            a.mul(2, 2, 12);
            a.movi(12, tag);
            a.padd(10, 8, 12);
            a.pload(0, 10, 0);
            check_span(a, 0, 1);
            a.movi(3, 1);
            patch(a, absent, Cond::Eq, a.here())?;
            return Ok(save_nullable_view(a, next, slot, false).0);
        }
        // Retain the discriminant and bound at the same time as the tag.
        // An inactive view cannot read the other arm's metadata.
        if let (Scalar::Opaque, Home::Buffer(id, _, base) | Home::Input(id, _, base)) = (kind, h) {
            let at = base
                .checked_add_signed(offset)
                .ok_or("invalid slice offset")?;
            if matches!(h, Home::Buffer(..)) && self.byte_pairs.contains(&id) && matches!(at, 8 | 16) {
                self.byte_refs.insert(slot);
            }
            let unique = self.mutable_continuations.get(&id).filter(|_| at == 8)
                .map(|&tag| vec![vec![(0, 8, tag, true)]]);
            let paths = if matches!(h, Home::Input(..)) {
                // An inactive arm can leave its length uninitialized.
                self.variant_bytes.get(&id).and_then(|fields| fields.get(&at))
                    .filter(|paths| paths.iter().all(|path| matches!(path.as_slice(), [(0, 0, 0, _)])))
            } else {
                unique.as_ref().or_else(|| self.returned_bytes.get(&id)
                    .and_then(|paths| paths.get(&at)))
            };
            if let Some(paths) = paths {
                let parent = &self.layouts[&id];
                if parent.fields.contains(&(at + 8, Scalar::Int(64, false))) {
                    let root = if matches!(h, Home::Input(..)) {
                        Home::Input(id, parent.size, 0)
                    } else {
                        Home::Buffer(id, parent.size, 0)
                    };
                    Self::test_paths(a, root, parent, 0, paths)?;
                    let present = save(a, next, 6);
                    a.cmpi(6, 1);
                    let skip = a.here();
                    a.bcc(Cond::Ne, 0);
                    result_address(a, root, 8)?;
                    a.pload(0, 8, parent.tagged(at) as i32);
                    a.movi(12, at as i32 + 8);
                    a.padd(10, 8, 12);
                    a.pread(2, 10, 8);
                    check_span(a, 0, 1);
                    let len = save(a, next, 2);
                    patch(a, skip, Cond::Ne, a.here())?;
                    let Home::Scalar(length) = len else {
                        unreachable!()
                    };
                    self.byte_snapshots.insert(
                        slot,
                        (
                            View {
                                root: slot,
                                length,
                                offset: None,
                                mutable: unique.is_some(),
                            },
                            present,
                        ),
                    );
                }
            }
        }
        // Snapshot both logical words at load time. A later scalar use
        // checks the saved discriminant before using the payload. The
        // protected pair is always read from its independent sidecar.
        if let (
            Scalar::Opaque,
            Home::Buffer(id, _, base) | Home::Input(id, _, base) | Home::Mutable(id, _, base),
        ) = (kind, h)
        {
            if let Some(mut arm) = self.arms.get(&id).copied() {
                if let Some(word) = arm
                    .reverse
                    .filter(|&p| Some(p) == base.checked_add_signed(offset))
                {
                    arm.word = word;
                    arm.equal = true;
                }
                let mut width = 64;
                if let Some((p, bits)) = arm
                    .extra
                    .filter(|&(p, _)| Some(p) == base.checked_add_signed(offset))
                {
                    arm.word = p;
                    width = bits;
                    arm.narrow = false;
                }
                if arm.packed_bytes >= 2
                    && arm.narrow
                    && base.checked_add_signed(offset) == Some(arm.word)
                    && ty.bits() == 64
                    && self.layouts[&id]
                        .fields
                        .contains(&(arm.word, Scalar::Int(8, false)))
                    && self.layouts[&id]
                        .fields
                        .contains(&(arm.word + 1, Scalar::Int(8, false)))
                {
                    width = 16;
                    arm.narrow = false;
                }
                if !arm.narrow
                    && base.checked_add_signed(offset) == Some(arm.word)
                    && ty.bits() == 64
                {
                    if matches!(h, Home::Buffer(..)) {
                        a.plocal(8, id);
                    } else {
                        a.plocal(10, id);
                        a.pload(8, 10, 0);
                    }
                    if arm.pointer_tag {
                        let layout = &self.layouts[&id];
                        if !layout.fields.contains(&(arm.tag, Scalar::Opaque))
                            || !layout
                                .fields
                                .contains(&(arm.word, Scalar::Int(width, false)))
                        {
                            return Err("invalid pointer niche layout".into());
                        }
                        a.pload(0, 8, layout.tagged(arm.tag) as i32);
                        a.or(0, 0, 1);
                    } else {
                        a.movi(12, arm.tag as i32);
                        a.padd(10, 8, 12);
                        a.pread(0, 10, u64::from(arm.bytes));
                    }
                    let tag_word = save(a, next, 0);
                    // An inactive arm may initialize only the sidecar.
                    let (_, inactive) = Self::integer_condition(a, arm, tag_word)?;
                    let absent = a.here();
                    a.bcc(inactive, 0);
                    result_field(a, h, offset, width, false)?;
                    if width == 16 && arm.packed_bytes == 3 {
                        a.mov(6, 0);
                        result_field(a, h, offset + 2, 8, false)?;
                        a.movi(12, 16);
                        a.shl(0, 0, 12);
                        a.or(0, 6, 0);
                    }
                    patch(a, absent, inactive, a.here())?;
                    let value = save(a, next, 0);
                    self.payloads.insert(slot, (arm, tag_word, value));
                }
            }
            // A word in a complete local enum can be an integer in one
            // variant and a protected field in another. Preserve the two
            // representations separately across CLIF spills and reloads.
            if matches!(h, Home::Buffer(..))
                && ty.bits() == 64
                && offset >= 0
                && extent(h)? + base == self.layouts[&id].size
                && !self.payloads.contains_key(&slot)
                && self.layouts[&id]
                    .fields
                    .iter()
                    .any(|&(pos, k)| pos == base + offset as u32 && matches!(k, Scalar::Int(64, _)))
            {
                result_field(a, h, offset, 64, false)?;
                self.copy_words
                    .insert(slot, (id, base + offset as u32, save(a, next, 0)));
            }
        }
        result_address(a, h, 8)?;
        a.movi(12, tag);
        a.padd(10, 8, 12);
        a.pload(0, 10, 0);
        match kind {
            Scalar::Zst(align, write) => {
                a.plocal(10, slot);
                a.pstore(0, 10, 0);
                Ok(Home::Zst(
                    slot,
                    align,
                    write && !matches!(h, Home::Input(..)),
                ))
            }
            Scalar::Iterator(kind) => {
                if !matches!(h, Home::Mutable(..) | Home::Buffer(..)) {
                    return Err("shared iterator capture".into());
                }
                save_ref(a, slot, 0, IteratorRecord::SIZE as u32 * 8, true);
                // Forward only the exclusive record borrow. The receiving
                // method supplies its own root slot and verifies the bounds.
                self.iterators.insert(
                    slot,
                    IteratorRecord {
                        kind,
                        root: None,
                        initialized: 3,
                    },
                );
                Ok(Home::Mutable(slot, 16, 0))
            }
            Scalar::Builder(..) | Scalar::Closure(_, Some(true)) | Scalar::MutAggregate(_) => {
                if !matches!(h, Home::Mutable(..) | Home::Buffer(..)) {
                    return Err("shared environment cannot reborrow mutably".into());
                }
                let size = if let Scalar::MutAggregate(n) = kind {
                    save_ref(a, slot, 0, n * 8, true);
                    n
                } else {
                    let child =
                        Layout::argument(kind, data).ok_or("missing nested closure layout")?;
                    save_ref(a, slot, 0, child.physical() * 8, true);
                    let size = child.size;
                    self.layouts.insert(slot, child);
                    size
                };
                Ok(Home::Mutable(slot, size, 0))
            }
            Scalar::SliceRef(1) => {
                let layout = Layout::argument(kind, data).unwrap();
                save_ref(a, slot, 0, layout.physical() * 8, false);
                self.layouts.insert(slot, layout);
                Ok(Home::Input(slot, 16, 0))
            }
            Scalar::Aggregate(n) => {
                // A direct reload of the caller's own cell retains its
                // original borrow. A shared outer reference never does.
                let owner = matches!(h, Home::Buffer(..));
                save_ref(a, slot, 0, n * 8, owner);
                Ok(if owner {
                    Home::Mutable(slot, n, 0)
                } else {
                    Home::Input(slot, n, 0)
                })
            }
            Scalar::Formatter
                if matches!(h, Home::Mutable(..) | Home::Buffer(..) | Home::Output(..)) =>
            {
                a.plocal(10, slot);
                a.pstore(0, 10, 0);
                Ok(Home::Formatter(slot))
            }
            Scalar::Formatter if matches!(h, Home::Input(id,..) if self.typed_roots.contains(&id)) =>
            {
                // A shared debug builder exposes only Formatter::options.
                a.plocal(10, slot);
                a.pstore(0, 10, 0);
                Ok(Home::SharedFormatter(slot, 16, 8))
            }
            Scalar::Formatter => return Err("shared formatter capture".into()),
            Scalar::DynData(true) if !matches!(h,Home::Buffer(id,16,0) if self.layouts.get(&id).is_some_and(|l| l.fields==[(0,Scalar::DynData(true)),(8,Scalar::VTable)])) => {
                Err("unpaired mutable writer field".into())
            }
            Scalar::DynData(_) | Scalar::VTable => {
                let (key, last) = Self::trait_capture(h, offset, kind)?;
                if self.pending.contains_key(&key) {
                    return Err("incomplete dynamic capture".into());
                }
                // Adjacent snapshots are the data/vtable contract of a direct call.
                if last {
                    if self.roots.remove(&key) != Some(slot - 1) {
                        return Err("unpaired trait capture load".into());
                    }
                } else {
                    self.roots.insert(key, slot);
                }
                a.plocal(10, slot);
                a.pstore(0, 10, 0);
                Ok(if last {
                    Home::VTable(slot)
                } else {
                    Home::DynData(slot, kind == Scalar::DynData(true))
                })
            }
            Scalar::Opaque => {
                // An erased byte slice still has a Rust-proven adjacent count.
                // Snapshot it before the source record can be overwritten.
                if let Home::Input(root, _, base)
                | Home::Mutable(root, _, base)
                | Home::Buffer(root, _, base) = h
                {
                    if base == 0 && offset == 0 && matches!(h, Home::Input(..)) {
                        if let Some(&width) = self.leading_slices.get(&root) {
                            a.movi(12, 8);
                            a.padd(10, 8, 12);
                            a.pread(2, 10, 8);
                            return Ok(save_slice(a, next, 0, slot, width, false).0);
                        }
                    }
                    if projection.is_some() || base.checked_add_signed(offset).is_some_and(|at| {
                        (self.copy_loads.contains(&i) || self.byte_members
                            .get(&root)
                            .is_some_and(|fields| fields.contains(&at)))
                            && self.layouts.get(&root).is_some_and(|l| {
                                l.shared_projection(at as i32, 64).is_some()
                                    && matches!(
                                        l.shared_projection(at as i32 + 8, 64),
                                        Some((_, Scalar::Int(..)))
                                    )
                            })
                    }) {
                        a.movi(12, offset + 8);
                        a.padd(10, 8, 12);
                        a.pread(2, 10, 8);
                        return Ok(save_slice(a, next, 0, slot, 1, false).0);
                    }
                }
                a.plocal(10, slot);
                a.pstore(0, 10, 0);
                let tag = Home::Opaque(slot, false);
                // The tag came from an owned argument. The address of
                // the local copy itself must still stay in this frame.
                if data.direct_captures && matches!(h, Home::Buffer(..)) {
                    if let Some(inputs) = self.closure_inputs.as_mut().filter(|v| v.contains(&h)) {
                        inputs.push(tag);
                    }
                }
                Ok(tag)
            }
            Scalar::Thin(1, false) => {
                a.plocal(10, slot);
                a.pstore(0, 10, 0);
                Ok(Home::Thin(slot, 1, false))
            }
            Scalar::OptionPtr => {
                a.plocal(10, slot);
                a.pstore(0, 10, 0);
                Ok(Home::Thin(slot, 0, false))
            }
            Scalar::Ref { bits, mutable } => Ok(save_ref(
                a,
                slot,
                0,
                bits,
                mutable && !matches!(h, Home::Input(..)),
            )),
            Scalar::PtrSlots
            | Scalar::RawSlice(_)
            | Scalar::MutSlice(_)
            | Scalar::ResultView(_) => {
                let stride = if kind == Scalar::PtrSlots {
                    8
                } else if let Scalar::RawSlice(n) | Scalar::MutSlice(n) = kind {
                    n
                } else {
                    1
                };
                a.movi(12, offset);
                a.padd(10, 8, 12);
                a.pread(3, 10, 8);
                a.movi(12, offset + 8);
                a.padd(10, 8, 12);
                a.pread(2, 10, 8);
                alu::constant(a, 12, i64::from(stride));
                a.udiv(3, 3, 12);
                a.cmp(2, 3);
                guard_view(a, Cond::Ule);
                if kind == Scalar::PtrSlots {
                    return Ok(save_iter(a, next, 0, slot, IterKind::Pointers).0);
                }
                Ok(save_slice(
                    a,
                    next,
                    0,
                    slot,
                    stride,
                    matches!(kind, Scalar::ResultView(true) | Scalar::MutSlice(_))
                        && !matches!(h,Home::Input(id,..) if self.typed_roots.contains(&id)),
                )
                .0)
            }
            _ => unreachable!(),
        }
    }
    // cg_clif may expand an indirect argument copy to three loads followed
    // by three stores. The middle word is a cursor only on Ok. Require a
    // complete move between matching records with a private destination.
    pub fn byte_result_copy(
        &self,
        f: &Function,
        first: Inst,
        arg: Value,
        homes: &BTreeMap<Value, Home>,
        a: &mut Asm64,
    ) -> Result<Option<Inst>, String> {
        let d = &f.dfg;
        let root = d.resolve_aliases(arg);
        let Some(&src @ (Home::Buffer(_, 24, 0) | Home::Input(_, 24, 0) | Home::Mutable(_, 24, 0))) =
            homes.get(&root)
        else {
            return Ok(None);
        };
        let Some((layout, 0)) = self.lookup(src) else {
            return Ok(None);
        };
        if !matches!(
            layout.fields.as_slice(),
            [
                (0, Scalar::Int(64, false)),
                (8, Scalar::ResultView(_)),
                (16, Scalar::Int(64, false))
            ]
        ) {
            return Ok(None);
        }
        let mut inst = first;
        let mut words = [root; 3];
        for (j, word) in words.iter_mut().enumerate() {
            let D::Load {
                opcode: O::Load,
                arg,
                offset,
                flags,
            } = d.insts[inst]
            else {
                return Ok(None);
            };
            *word = d.first_result(inst);
            if !flags.notrap()
                || !flags.aligned()
                || d.resolve_aliases(arg) != root
                || i32::from(offset) != j as i32 * 8
                || d.value_type(*word) != types::I64
            {
                return Ok(None);
            }
            inst = f.layout.next_inst(inst).ok_or("missing Result store")?;
        }
        let mut target = None;
        for (j, word) in words.into_iter().enumerate() {
            let D::Store {
                opcode: O::Store,
                args: [v, dst],
                offset,
                flags,
            } = d.insts[inst]
            else {
                return Ok(None);
            };
            let dst = d.resolve_aliases(dst);
            if !flags.notrap()
                || !flags.aligned()
                || d.resolve_aliases(v) != word
                || i32::from(offset) != j as i32 * 8
                || target.replace(dst).is_some_and(|old| old != dst)
            {
                return Ok(None);
            }
            if j != 2 {
                inst = f.layout.next_inst(inst).ok_or("missing Result store")?;
            }
        }
        let Some(&dst @ Home::Buffer(_, 24, 0)) = target.and_then(|v| homes.get(&v)) else {
            return Ok(None);
        };
        if dst == src || self.lookup(dst) != Some((layout, 0)) {
            return Ok(None);
        }
        // Each load already has one use in the stores above. Another use
        // would require an independently validated interpretation of the arm.
        let uses = f
            .layout
            .blocks()
            .flat_map(|b| f.layout.block_insts(b))
            .flat_map(|i| d.inst_args(i))
            .filter(|&&v| words.contains(&d.resolve_aliases(v)))
            .take(4)
            .count();
        if uses != 3 {
            return Ok(None);
        }
        Self::transfer(a, (dst, layout, 0), (src, layout, 0), layout)?;
        Ok(Some(inst))
    }

    // A plain local has no tag table. Validate this one move without
    // changing the stack slot's ABI for later calls or other control paths.
    pub fn numeric_arm(
        &mut self,
        a: &mut Asm64,
        dst: Home,
        src: Home,
        n: u32,
        arms: &[(u32, u32, u32, i64)],
    ) -> Result<bool, String> {
        let (Home::Buffer(to, cap, 0), Home::Input(root, _, at)) = (dst, src) else {
            return Ok(false);
        };
        if cap != n || self.contains(dst) {
            return Ok(false);
        }
        let Some((parent, _)) = self.lookup(src) else {
            return Ok(false);
        };
        let mut tags = arms
            .iter()
            .filter(|&&(size, pos, len, _)| parent.size == size && pos == at && len == n);
        let Some(&(_, _, _, tag)) = tags.next() else {
            return Ok(false);
        };
        if tags.next().is_some() {
            return Ok(false);
        }
        result_address(a, Home::Input(root, parent.size, 0), 8)?;
        a.pread(0, 8, 8);
        alu::constant(a, 12, tag);
        a.cmp(0, 12);
        guard_view(a, Cond::Eq);
        let l = Layout {
            size: n,
            fields: (0..n)
                .step_by(8)
                .map(|off| (off, Scalar::Int(64, false)))
                .collect(),
        };
        Self::transfer(a, (dst, &l, 0), (src, &l, 0), &l)?;
        self.numeric_copies.insert(to);
        Ok(true)
    }
    fn numeric_local(&self, dst: Home, src: Home, size: u32) -> Option<Layout> {
        if !matches!(dst, Home::Buffer(_, n, 0) if n == size) || self.contains(dst) {
            return None;
        }
        let (parent, at) = self.lookup(src)?;
        let part = parent.part(at, size).ok()?;
        (matches!(part.fields.first(), Some((0, _)))
            && part
                .fields
                .iter()
                .all(|&(_, k)| matches!(k, Scalar::Int(..))))
        .then_some(part)
    }

    pub fn copy(
        &mut self,
        a: &mut Asm64,
        f: &Function,
        dst: Home,
        src: Home,
        n: Value,
    ) -> Result<(), String> {
        if matches!(dst, Home::Input(..)) {
            return Err("copy into read-only input".into());
        }
        let size = count(f, n)?;
        // A full projection can select a plain variant even when another
        // variant puts a tag at its first word. Keep that proof block-local.
        if let (Home::Buffer(to, cap, start), Home::Buffer(from, available, base)) = (dst, src) {
            let inherited = self.numeric_copies.contains(&from);
            self.numeric_copies.remove(&to);
            if cap >= size && available >= size && from != to {
                if let Some((parent, mut part)) = self
                    .layouts
                    .get(&from)
                    .and_then(|l| Some((l, l.part(base, size).ok()?)))
                {
                    let typed = self
                        .lookup(dst)
                        .is_some_and(|(l, at)| at == 0 && *l == part);
                    if typed && start == 0 && cap == size && size % 8 == 0 {
                        if let Some(arm) = self.arms.get(&from).filter(|arm| {
                            arm.plain_tail.is_some_and(|(at, n)| {
                                at == base
                                    && n <= size
                                    && (n == size
                                        || (n + 8 == size
                                            && part.fields.iter().all(|&(p, _)| p < n)))
                            })
                        }) {
                            a.plocal(8, from);
                            a.movi(12, arm.tag as i32);
                            a.padd(10, 8, 12);
                            a.pread(0, 10, arm.bytes.into());
                            alu::constant(a, 12, arm.value);
                            a.cmp(0, 12);
                            guard_view(a, if arm.equal { Cond::Eq } else { Cond::Ne });
                            let fields = (0..arm.plain_tail.unwrap().1)
                                .step_by(8)
                                .map(|p| (p, Scalar::Int(64, false)))
                                .collect();
                            let numeric = Layout { size, fields };
                            self.numeric_copies.insert(to);
                            return Self::transfer(
                                a,
                                (dst, &numeric, 0),
                                (src, &numeric, 0),
                                &numeric,
                            );
                        }
                    }
                    let projected = self.arms.get(&from).filter(|arm| {
                        !arm.narrow
                            && (!arm.pointer_tag
                                || parent.fields.contains(&(arm.tag, Scalar::Opaque)))
                            && arm.word == base
                            && (arm.tag + arm.bytes <= base || arm.tag >= base + size)
                    });
                    if (typed || !self.contains(dst))
                        && part.fields.contains(&(0, Scalar::Opaque))
                        && part.fields.contains(&(0, Scalar::Int(64, false)))
                        && (projected.is_some() || (inherited && base == 0 && size == parent.size))
                    {
                        part.fields.retain(|&p| p != (0, Scalar::Opaque));
                        if part
                            .fields
                            .iter()
                            .all(|&(_, k)| matches!(k, Scalar::Int(..)))
                        {
                            if let Some(arm) = projected {
                                a.plocal(8, from);
                                if arm.pointer_tag {
                                    a.pload(0, 8, parent.tagged(arm.tag) as i32);
                                    a.or(0, 0, 1);
                                } else {
                                    a.movi(12, arm.tag as i32);
                                    a.padd(10, 8, 12);
                                    a.pread(0, 10, arm.bytes.into());
                                }
                                alu::constant(a, 12, arm.value);
                                a.cmp(0, 12);
                                guard_view(a, if arm.equal { Cond::Eq } else { Cond::Ne });
                            }
                            if start == 0 && cap == size {
                                self.numeric_copies.insert(to);
                            }
                            return Self::transfer(a, (dst, &part, 0), (src, &part, 0), &part);
                        }
                    }
                }
            }
        }
        if let Some(part) = self.numeric_local(dst, src, size) {
            // Both addresses already include the projection. Transfer only
            // the integer fields, leaving padding and adjacent tags alone.
            return Self::transfer(a, (dst, &part, 0), (src, &part, 0), &part);
        }
        let (to, t) = self
            .lookup(dst)
            .ok_or("missing protected copy destination")?;
        // A local enum value can replace an adapter's numeric state.
        // The source must be a complete plain local, and the destination
        // may not overlap any protected cursor or its metadata.
        if matches!(src, Home::Buffer(..))
            && !self.contains(src)
            && extent(src)? == size
            && (self.plain_field(dst, size)
                || (matches!(dst, Home::Buffer(_, _, 0)) && to.size == size && to.plain()))
        {
            let layout = to.part(t, size)?;
            return Self::transfer(a, (dst, to, t), (src, &layout, 0), &layout);
        }
        if let Home::Buffer(id, n, 0) = src {
            if n == size && !self.contains(src) {
                if t > 0
                    && size <= 8
                    && t + size <= to.size
                    && (t..t + size).all(|p| to.fields.contains(&(p, Scalar::Int(8, false))))
                    && !to
                        .fields
                        .iter()
                        .any(|&(at, k)| pointer(k) && at < t + size && at + 8 > t)
                {
                    let bytes = Layout {
                        size,
                        fields: (0..size).map(|p| (p, Scalar::Int(8, false))).collect(),
                    };
                    return Self::transfer(a, (dst, &bytes, 0), (src, &bytes, 0), &bytes);
                }
                let mut part = to.part(t, size)?;
                if matches!(dst,Home::Buffer(_,cap,0) if cap==size)
                    && (self.numeric_copies.contains(&id) || self.numeric_inputs.contains(&id))
                    && part.fields.contains(&(0, Scalar::Int(64, false)))
                {
                    part.fields.retain(|&f| f != (0, Scalar::Opaque));
                }
                if part.fields.first().is_some_and(|f| f.0 == 0)
                    && part
                        .fields
                        .iter()
                        .all(|&(_, k)| matches!(k, Scalar::Int(..)))
                {
                    return Self::transfer(a, (dst, &part, 0), (src, &part, 0), &part);
                }
            }
        }
        let (from, s) = self.lookup(src).ok_or("missing protected copy source")?;
        let layout = from.part(s, size)?;
        if matches!(dst, Home::Output(..))
            && layout.fields.iter().any(|(_, s)| pointer(*s))
            && self
                .closure_inputs
                .as_ref()
                .is_some_and(|v| !v.contains(&src))
        {
            return Err("escaping local closure copy".into());
        }
        let dest = if matches!(dst, Home::Output(..)) {
            self.output_variant.as_ref().unwrap_or(to)
        } else {
            to
        }
        .part(t, size)?;
        if layout != dest && layout.erases_to(&dest) {
            // Use the destination map to avoid reading or writing a span
            // that the opaque representation does not carry.
            return Self::transfer(a, (dst, to, t), (src, from, s), &dest);
        }
        if let Home::Buffer(id, _, _) = src {
            if layout != dest
                && matches!(dst, Home::Buffer(..))
                && dest.fields.contains(&(0, Scalar::RawSlice(1)))
                && dest.fields.iter().all(|&f| {
                    layout.fields.contains(&f)
                        || (f == (0, Scalar::RawSlice(1))
                            && layout.fields.contains(&(0, Scalar::Opaque)))
                })
            {
                if let Some(paths) = self.returned_bytes.get(&id).and_then(|p| p.get(&s)) {
                    Self::test_paths(a, Home::Buffer(id, from.size, 0), from, 0, paths)?;
                    a.cmpi(6, 1);
                    guard_view(a, Cond::Eq);
                    return Self::transfer(a, (dst, to, t), (src, from, s), &dest);
                }
            }
        }
        if layout != dest && dest.payload_niche(&layout).is_none() {
            return Err("incompatible record copy".into());
        }
        Self::transfer(a, (dst, to, t), (src, from, s), &layout)
    }

    // Logical offsets and sidecar offsets are independent in each layout.
    // A fixed array shares a single sidecar table. Its payload and tags
    // therefore have different strides. Validate the repeated field map
    // before staging the element, then commit through the same index.
    fn array_element(
        &self,
        a: &mut Asm64,
        id: u32,
        idx: u32,
        child: &Layout,
        temp: Home,
        write: bool,
    ) -> Result<(), String> {
        let parent = self.layouts.get(&id).ok_or("missing array layout")?;
        let n = child.size;
        if n == 0
            || parent.size % n != 0
            || !child
                .fields
                .iter()
                .all(|(_, s)| matches!(s, Scalar::Opaque | Scalar::Int(..)))
            || !(0..parent.size)
                .step_by(n as usize)
                .all(|o| parent.part(o, n).as_ref() == Ok(child))
        {
            return Err("inconsistent array element layout".into());
        }
        result_address(a, Home::Mutable(id, parent.size, 0), 4)?;
        result_address(a, temp, 6)?;
        load(a, Home::Scalar(idx), 12)?;
        alu::constant(a, 8, i64::from(child.physical() - n.next_multiple_of(16)));
        a.mul(8, 12, 8);
        alu::constant(a, 10, i64::from(parent.size.next_multiple_of(16)));
        a.add(8, 8, 10);
        a.padd(2, 4, 8);
        alu::constant(a, 8, i64::from(n));
        a.mul(8, 12, 8);
        a.padd(4, 4, 8);
        for &(off, k) in &child.fields {
            if pointer(k) {
                let tag = child.tagged(off);
                let delta = tag - n.next_multiple_of(16);
                if write {
                    a.pload(0, 6, tag as i32);
                    a.pstore(0, 2, delta as i32);
                } else {
                    a.pload(0, 2, delta as i32);
                    a.pstore(0, 6, tag as i32);
                }
            } else {
                for pos in (off..off + width(k)).step_by(8) {
                    a.movi(12, pos as i32);
                    a.padd(8, 4, 12);
                    a.padd(10, 6, 12);
                    let (src, dst) = if write { (10, 8) } else { (8, 10) };
                    let bytes = u64::from(width(k).min(8));
                    a.pread(0, src, bytes);
                    a.pwrite(0, dst, bytes);
                }
            }
        }
        Ok(())
    }
    pub(super) fn transfer(
        a: &mut Asm64,
        (dst, to, t): (Home, &Layout, u32),
        (src, from, s): (Home, &Layout, u32),
        layout: &Layout,
    ) -> Result<(), String> {
        result_address(a, src, 4)?;
        result_address(a, dst, 6)?;
        // Copy the discriminant first and skip both inactive payload
        // words on None. A previously used destination can contain a stale tag.
        let mut absent = None;
        let nullable = matches!(
            layout.fields.first(),
            Some((0, Scalar::MaybeSlice(_) | Scalar::Optional(_, _)))
        );
        if nullable {
            a.pread(0, 4, 8);
            a.pwrite(0, 6, 8);
            a.cmpi(0, 0);
            absent = Some(a.here());
            a.bcc(Cond::Eq, 0);
        }
        if layout.fields.contains(&(16, Scalar::OptionPtr))
            || layout.fields.first() == Some(&(0, Scalar::IterTag))
        {
            a.pread(0, 4, 8);
            a.cmpi(0, 1);
            guard_view(a, Cond::Ule);
            a.pwrite(0, 6, 8);
            a.cmpi(0, 0);
            absent = Some(a.here());
            a.bcc(Cond::Eq, 0);
        }
        for &(off, kind) in &layout.fields {
            if !nullable && absent.is_some() && off == 0 {
                continue;
            }
            let mut inactive = vec![];
            if let Scalar::MaybeIter(_, outer) = kind {
                if let Some((delta, niche)) = outer {
                    a.movi(12, (off + delta) as i32);
                    a.padd(10, 4, 12);
                    a.pread(0, 10, 4);
                    a.cmpi(0, niche as i32);
                    inactive.push(a.here());
                    a.bcc(Cond::Eq, 0);
                }
                a.movi(12, off as i32);
                a.padd(10, 4, 12);
                a.pread(0, 10, 8);
                a.cmpi(0, 1);
                guard_view(a, Cond::Ule);
                a.padd(10, 6, 12);
                a.pwrite(0, 10, 8);
                a.cmpi(0, 0);
                inactive.push(a.here());
                a.bcc(Cond::Eq, 0);
            }
            let mut error = None;
            if matches!(kind, Scalar::ResultView(_)) {
                a.pread(0, 4, 8);
                a.cmpi(0, 1);
                guard_view(a, Cond::Ule);
                a.cmpi(0, 1);
                error = Some(a.here());
                a.bcc(Cond::Eq, 0);
            }
            if pointer(kind) {
                a.movi(12, (from.tagged(s + off) - s) as i32);
                a.padd(10, 4, 12);
                a.pload(0, 10, 0);
                a.movi(12, (to.tagged(t + off) - t) as i32);
                a.padd(10, 6, 12);
                a.pstore(0, 10, 0);
                if matches!(
                    kind,
                    Scalar::Formatter
                        | Scalar::Builder(..)
                        | Scalar::OpaqueField(_)
                        | Scalar::Opaque
                        | Scalar::DynData(false)
                        | Scalar::VTable
                        | Scalar::Zst(..)
                        | Scalar::Ref { .. }
                        | Scalar::SliceRef(1)
                        | Scalar::Aggregate(_)
                        | Scalar::Thin(1, false)
                        | Scalar::OptionPtr
                        | Scalar::Closure(_, Some(true))
                        | Scalar::Iterator(_)
                        | Scalar::MutAggregate(_)
                ) {
                    continue;
                }
            }
            if let Some(site) = error {
                let end = a.here();
                patch(a, site, Cond::Eq, end)?;
            }
            let bytes = width(kind);
            for delta in (0..bytes).step_by(8) {
                a.movi(12, (off + delta) as i32);
                a.padd(10, 4, 12);
                a.pread(0, 10, u64::from(bytes.min(8)));
                a.padd(10, 6, 12);
                a.pwrite(0, 10, u64::from(bytes.min(8)));
            }
            let end = a.here();
            for site in inactive {
                patch(a, site, Cond::Eq, end)?;
            }
        }
        if let Some(site) = absent {
            patch(a, site, Cond::Eq, a.here())?;
        }
        Ok(())
    }
}

#[test]
fn link_rs02_numeric_local() {
    let mut records = Records::default();
    let word = Scalar::Int(64, false);
    let parent = Layout {
        size: 32,
        fields: vec![
            (0, Scalar::Opaque),
            (8, Scalar::Int(32, false)),
            (16, word),
            (24, Scalar::Opaque),
        ],
    };
    records.layouts.insert(2, parent);
    let dst = Home::Buffer(3, 16, 0);
    let src = Home::Input(2, 24, 8);
    let part = records.numeric_local(dst, src, 16).unwrap();
    assert_eq!(part.size, 16);
    assert!(part.fields == [(0, Scalar::Int(32, false)), (8, word)]);
    assert!(
        records
            .numeric_local(dst, Home::Input(2, 32, 0), 16)
            .is_none()
    );
    assert!(
        records
            .numeric_local(dst, Home::Input(2, 28, 4), 16)
            .is_none()
    );
    assert!(records.numeric_local(dst, src, 8).is_none());
    assert!(
        records
            .numeric_local(Home::Buffer(3, 16, 8), src, 16)
            .is_none()
    );
    assert!(
        records
            .numeric_local(Home::Output(16, 0), src, 16)
            .is_none()
    );
    records.layouts.insert(3, part);
    assert!(records.numeric_local(dst, src, 16).is_none());
}

#[test]
fn link_rs02_aggregate_storage() {
    let word = Scalar::Int(64, false);
    let half = Scalar::Int(32, false);
    let tag = Scalar::Opaque;
    let layout = |fields| Layout { size: 24, fields };
    let slice = layout(vec![(0, Scalar::RawSlice(1)), (8, word), (16, word)]);
    let erased = layout(vec![(0, tag), (8, word), (16, half), (20, half)]);
    assert!(slice.erases_to(&erased));
    assert!(!erased.erases_to(&slice));
    assert!(!slice.erases_to(&layout(vec![(0, word), (8, tag), (16, word)])));
    assert!(!slice.erases_to(&layout(vec![(0, tag), (8, word), (16, half)])));
    assert!(!slice.erases_to(&layout(vec![(0, tag), (0, word), (8, word), (16, word)])));
    assert!(
        !layout(vec![(0, Scalar::RawSlice(1)), (16, word)])
            .erases_to(&layout(vec![(0, tag), (16, word)]))
    );
    let numeric = layout(vec![(0, word), (8, half), (8, word), (16, word)]);
    assert!(numeric.plain());
    assert!(numeric.erases_to(&layout(vec![(0, word), (8, word), (16, word)])));
    assert!(!layout(vec![(0, word), (8, half), (16, word)]).plain());
    assert!(!erased.plain());
}

#[test]
fn link_rs02_capture_layout() {
    let layout = |kind| Layout {
        size: 8,
        fields: vec![(0, kind)],
    };
    let capture = layout(Scalar::Ref {
        bits: 64,
        mutable: true,
    });
    let mut records = Records::default();
    records.layouts.insert(2, layout(Scalar::Opaque));
    let stage = |records: &Records| {
        Projections::default().stage(
            false,
            records,
            &mut Asm64::new(),
            0,
            Home::Mutable(2, 8, 0),
            Scalar::Closure(0, Some(true)),
            capture.clone(),
        )
    };
    assert!(stage(&records).is_err());
    records.typed_views.insert(
        2,
        layout(Scalar::Ref {
            bits: 64,
            mutable: false,
        }),
    );
    assert!(stage(&records).is_err());
    records.typed_views.insert(2, capture.clone());
    assert!(matches!(stage(&records), Ok(None)));
    records.layouts.insert(
        2,
        Layout {
            size: 24,
            fields: vec![(0, Scalar::Opaque)],
        },
    );
    assert!(stage(&records).is_err());
}

pub(super) fn null_byte_move(f: &Function, first: Inst) -> Option<(StackSlot, Value)> {
    let d = &f.dfg;
    let D::StackLoad {
        opcode: O::StackLoad,
        stack_slot: slot,
        offset,
    } = d.insts[first]
    else {
        return None;
    };
    if i32::from(offset) != 0 || f.sized_stack_slots[slot].size != 32 {
        return None;
    }
    let mut i = first;
    let mut words = vec![];
    for off in [0, 8, 16, 24] {
        let D::StackLoad {
            opcode: O::StackLoad,
            stack_slot,
            offset,
        } = d.insts[i]
        else {
            return None;
        };
        let v = d.first_result(i);
        if stack_slot != slot || i32::from(offset) != off || d.value_type(v) != types::I64 {
            return None;
        }
        words.push(v);
        i = f.layout.next_inst(i)?;
    }
    let mut dst = None;
    for (k, &word) in words.iter().enumerate() {
        let D::Store {
            opcode: O::Store,
            args: [v, p],
            offset,
            flags,
        } = d.insts[i]
        else {
            return None;
        };
        if !flags.notrap()
            || i32::from(offset) != k as i32 * 8
            || word != v
            || *dst.get_or_insert(p) != p
        {
            return None;
        }
        if k < 3 {
            i = f.layout.next_inst(i)?;
        }
    }
    let uses = f
        .layout
        .blocks()
        .flat_map(|b| f.layout.block_insts(b))
        .flat_map(|i| d.inst_values(i))
        .filter(|&v| words.contains(&d.resolve_aliases(v)))
        .count();
    (uses == 4).then_some((slot, dst?))
}

#[cfg(test)]
pub(crate) fn iterator_hint_probe(a: &mut Asm64) {
    let mut records = Records::default();
    records.layouts.insert(
        3,
        Layout {
            size: 56,
            fields: vec![
                (0, Scalar::Int(64, false)),
                (8, Scalar::Opaque),
                (16, Scalar::Opaque),
                (16, Scalar::Int(64, false)),
                (24, Scalar::Opaque),
                (32, Scalar::Opaque),
                (32, Scalar::Int(64, false)),
                (40, Scalar::Opaque),
                (48, Scalar::Int(64, false)),
            ],
        },
    );
    let child = Layout {
        size: 16,
        fields: vec![(0, Scalar::Iter(IterKind::Plain(2)))],
    };
    let projections = Projections(vec![(0, child.clone(), 4)]);
    let paths = [vec![(0, 8, 5, true)]];
    let source = Home::Input(3, 32, 24);
    let stage = |a: &mut Asm64, h, guards: &[Vec<_>]| {
        projections.iterator_hint(&records, a, h, child.clone(), guards)
    };
    assert!(stage(a, source, &[]).is_err());
    assert!(stage(a, Home::Input(3, 8, 24), &paths).is_err());
    assert!(stage(a, Home::Input(3, 16, 40), &paths).is_err());
    let p = stage(a, source, &paths).unwrap();
    assert!(!p.write && p.temp == Home::Buffer(4, 16, 0));
}

#[test]
fn link_rs02_record_borrow_projection() {
    // Only the reference in the middle of the parent belongs to this
    // child. Its tag has a different relative offset in the callee.
    let mut records = Records::default();
    records.layouts.insert(
        1,
        Layout {
            size: 24,
            fields: vec![
                (0, Scalar::Opaque),
                (8, Scalar::Opaque),
                (16, Scalar::Opaque),
            ],
        },
    );
    let field = Layout {
        size: 8,
        fields: vec![(
            0,
            Scalar::Ref {
                bits: 64,
                mutable: true,
            },
        )],
    };
    let projections = Projections(vec![(0, field.clone(), 2)]);
    let lane = Scalar::Closure(0, Some(true));
    let source = Home::Mutable(1, 16, 8);
    let mut a = Asm64::new();
    let stage = |a: &mut Asm64, direct, h| {
        projections.stage_checked(direct, false, &records, a, 0, h, lane, field.clone())
    };
    assert!(stage(&mut a, false, source).is_err());
    assert!(stage(&mut a, true, Home::Input(1, 16, 8)).is_err());
    assert!(stage(&mut a, true, Home::Mutable(1, 4, 20)).is_err());
    let p = stage(&mut a, true, source).unwrap().unwrap();
    assert!(p.temp == Home::Buffer(2, 8, 0));
    assert!(p.write);
    p.commit(&records, &mut a).unwrap();
}
