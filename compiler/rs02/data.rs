//! Extend a fresh function module with TC140 statics and ATY1 evidence.
//! A site names a TRAP instruction, never an address embedded in the code.
use super::super::{super::words, Data};
use anka::anka64::{ankald_bridge, aom::*};
use std::collections::BTreeMap;

fn patch(out: &mut [u8], offset: usize, value: u64) {
    out[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}
fn name(out: &mut Vec<u8>, s: &str) {
    let end = out.len() + 64;
    out.extend_from_slice(s.as_bytes());
    out.resize(end, 0);
}
fn reference(out: &mut Vec<u8>, ty: u64, tag: &str, quals: u64) {
    words(out, &[ty % 1000, ty / 1000]);
    name(out, tag);
    words(out, &[quals, 0]);
}

// Store pointer-free Rust objects as immutable byte arrays. Both sides
// describe the exact extent in ATY1, even for an undefined data symbol.
fn byte_array(types: &mut Vec<u8>, tag: &str, size: u64) {
    name(types, tag);
    words(types, &[1, size, 1, 1, 1, 2]);
    name(types, "element");
    reference(types, 2, "", 1);
    words(types, &[0, size]);
}

fn named_symbol(
    symbols: &mut Vec<u8>,
    signatures: &mut Vec<u8>,
    label: &str,
    tag: &str,
    definition: Option<u64>,
) {
    let binding = if definition.is_some() {
        AOM_BINDING_EXPORT
    } else {
        AOM_BINDING_IMPORT
    };
    let section = if definition.is_some() {
        AOM_SECTION_STATIC
    } else {
        AOM_SECTION_UNDEFINED
    };
    let end = symbols.len() + AOM_SYMBOL_SIZE as usize;
    words(symbols, &[label.len() as u64]);
    name(symbols, label);
    words(
        symbols,
        &[
            binding,
            AOM_SYMBOL_DATA,
            section,
            0,
            definition.unwrap_or(0),
            1004,
            0,
        ],
    );
    symbols.resize(end, 0);
    name(signatures, label);
    words(signatures, &[binding, 0]);
    reference(signatures, 1004, tag, if tag == TABLE { 4 } else { 0 });
    signatures.resize(signatures.len() + 8 * 96, 0);
}

// A pinned fn() waker has a callable payload. TC144 rejects a PFUNC
// token in an ordinary data-pointer lane. Use the same callable signature
// on the declaration, call site and static relocation.
const PAYLOAD: &str = "@FFFFF00";
const CLONE: &str = "@FFFFF01";
const ACTION: &str = "@FFFFF02";
const TABLE: &str = "@FFFFF03";

fn callback_tag(tag: u64, index: usize, table_ctor: bool) -> &'static str {
    if tag != 1004 {
        ""
    } else if !table_ctor {
        PAYLOAD
    } else if index == 1 {
        CLONE
    } else {
        ACTION
    }
}

fn callable(types: &mut Vec<u8>, tag: &str, result: u64, arg: Option<&str>) {
    name(types, tag);
    words(types, &[1, 0, 0, 1 + u64::from(arg.is_some()), 0, 5]);
    name(types, "p0");
    reference(types, result, "", 0);
    words(types, &[0, 1]);
    if let Some(t) = arg {
        name(types, "p1");
        reference(types, if t.is_empty() { 1001 } else { 1004 }, t, 0);
        words(types, &[1, 1]);
    }
}

fn wake_types(types: &mut Vec<u8>, payload: &str) {
    callable(types, CLONE, 1001, Some(payload));
    callable(types, ACTION, 3, Some(payload));
}
fn wake_table(types: &mut Vec<u8>) {
    name(types, TABLE);
    words(types, &[1, 64, 16, 4, 1, 1]);
    for (i, field) in ["clone", "wake", "wake_by_ref", "drop"]
        .into_iter()
        .enumerate()
    {
        name(types, field);
        reference(types, 1004, if i == 0 { CLONE } else { ACTION }, 0);
        words(types, &[16 * i as u64, 1]);
    }
}

pub fn emit_waker_static(label: &str, methods: &[String; 4]) -> Result<Vec<u8>, String> {
    use super::super::super::symbol;
    if label.is_empty() || label.len() > 63 {
        return Err("invalid waker static name".into());
    }
    let mut out = AOM_MAGIC.to_vec();
    words(
        &mut out,
        &[
            AOM_VERSION,
            AOM_HEADER_SIZE,
            0,
            AOM_HEADER_SIZE,
            0,
            4,
            AOM_HEADER_SIZE,
            0,
            8,
            0,
            5,
            0,
            0,
        ],
    );
    words(&mut out, &[1345400887, 7, 0, 0, 0, 1, 0]);
    words(&mut out, &[0, 64, 16, 0, 4, 4, 0]);
    out.resize(out.len() + 64, 0);
    words(&mut out, &[0, 16, 32, 48]);
    for i in 0..4 {
        words(&mut out, &[i * 16, i + 1, 0, 0, 0, 0]);
    }
    let sym = out.len() as u64;
    patch(&mut out, 64, sym - AOM_HEADER_SIZE);
    patch(&mut out, 80, sym);
    let mut types = b"ANKATY1\0".to_vec();
    words(&mut types, &[6, 0, 4, 5]);
    callable(&mut types, PAYLOAD, 3, None);
    wake_types(&mut types, PAYLOAD);
    wake_table(&mut types);
    named_symbol(&mut out, &mut types, label, TABLE, Some(64));
    for (i, method) in methods.iter().enumerate() {
        let result = if i == 0 { 1001 } else { 3 };
        symbol(&mut out, method, AOM_BINDING_IMPORT, result, &[1004])?;
        name(&mut types, method);
        words(&mut types, &[AOM_BINDING_IMPORT, 1]);
        reference(&mut types, result, "", 0);
        reference(&mut types, 1004, PAYLOAD, 0);
        types.resize(types.len() + 7 * 96, 0);
    }
    let reloc = out.len() as u64;
    patch(&mut out, 96, reloc);
    let len = types.len() as u64;
    patch(&mut types, 16, len);
    out.extend(types);
    patch(&mut out, 24, reloc + len);
    ankald_bridge::validate_data(&out)?;
    Ok(out)
}

pub fn emit_static(label: &str, bytes: &[u8]) -> Result<Vec<u8>, String> {
    if label.is_empty() || label.len() > 63 || bytes.is_empty() {
        return Err("invalid static definition".into());
    }
    let size = bytes.len() as u64;
    let mut out = AOM_MAGIC.to_vec();
    // A data-only member has no executable entry and no frames.
    words(
        &mut out,
        &[
            AOM_VERSION,
            AOM_HEADER_SIZE,
            0,
            AOM_HEADER_SIZE,
            0,
            4,
            AOM_HEADER_SIZE,
            0,
            8,
            0,
            1,
            0,
            0,
        ],
    );
    words(&mut out, &[1345400887, 7, 0, 0, 0, 1, 0]);
    words(&mut out, &[0, size, 1, 0, 0, 0, 0]);
    out.extend_from_slice(bytes);
    out.resize(out.len().next_multiple_of(8), 0);
    let sym = out.len() as u64;
    patch(&mut out, 64, sym - AOM_HEADER_SIZE);
    patch(&mut out, 80, sym);
    let mut types = b"ANKATY1\0".to_vec();
    words(&mut types, &[6, 0, 1, 1]);
    byte_array(&mut types, "@0000000", size);
    named_symbol(&mut out, &mut types, label, "@0000000", Some(size));
    let reloc = out.len() as u64;
    patch(&mut out, 96, reloc);
    let len = types.len() as u64;
    patch(&mut types, 16, len);
    out.extend(types);
    patch(&mut out, 24, reloc + len);
    ankald_bridge::validate_data(&out)?;
    Ok(out)
}

pub(crate) fn attach(
    old: Vec<u8>,
    data: &Data,
    sites: &[(u64, u32)],
    packets: Option<&BTreeMap<u64, u32>>,
    formatter_site: Option<(u64, u64)>,
) -> Result<Vec<u8>, String> {
    attach_writer(old, data, sites, packets, formatter_site, &[])
}
pub(crate) fn attach_writer(
    old: Vec<u8>,
    data: &Data,
    sites: &[(u64, u32)],
    packets: Option<&BTreeMap<u64, u32>>,
    formatter_site: Option<(u64, u64)>,
    writers: &[u64],
) -> Result<Vec<u8>, String> {
    let method = formatter_site.map(|(site, second)| (site, [1, 1001, second]));
    attach_method(
        old,
        data,
        sites,
        packets,
        method.as_ref().map(|(site, sig)| (*site, sig.as_slice())),
        writers,
    )
}

// TC144 describes the return tag first, then one tag per argument.
pub(crate) fn attach_method(
    old: Vec<u8>,
    data: &Data,
    sites: &[(u64, u32)],
    packets: Option<&BTreeMap<u64, u32>>,
    method: Option<(u64, &[u64])>,
    writers: &[u64],
) -> Result<Vec<u8>, String> {
    attach_methods(old, data, sites, packets, method.as_slice(), writers)
}

pub(crate) fn attach_methods(
    old: Vec<u8>,
    data: &Data,
    sites: &[(u64, u32)],
    packets: Option<&BTreeMap<u64, u32>>,
    methods: &[(u64, &[u64])],
    writers: &[u64],
) -> Result<Vec<u8>, String> {
    if sites.is_empty() && packets.is_none() {
        return Ok(old);
    }
    let mut module = AomModule::parse(&old).map_err(|e| format!("{e:?}"))?;
    let h = &module.header;
    // Descriptor pointers require ATY1. Promote the selected plain pointer
    // slots only while attaching the corresponding callable evidence.
    let mut byte_drop = false;
    for s in &mut module.symbols {
        if data.drop_consumers.contains(&s.name) {
            let Some(arg @ 1001) = s.parameter_types.last_mut() else {
                return Err("invalid drop callback lane".into());
            };
            *arg = 1004;
            byte_drop = true;
        }
    }
    if byte_drop && !data.callable_args.is_empty() {
        return Err("mixed callable payloads".into());
    }
    for (name, i) in &data.callable_args {
        let s = module
            .symbols
            .iter_mut()
            .find(|s| &s.name == name)
            .ok_or("missing callable symbol")?;
        let Some(arg @ 1001) = s.parameter_types.get_mut(*i) else {
            return Err("invalid callable lane".into());
        };
        *arg = 1004;
    }
    let symbols = &module.symbols;
    let Some((entry, imports)) = symbols.split_first() else {
        return Err("missing TC144 entry".into());
    };
    if !entry.is_export()
        || entry.value != 0
        || !module.interface.is_empty()
        || !module.rodata.ends_with(&[0; 24])
        || imports.iter().any(|s| !s.is_import())
    {
        return Err("expected a single fresh function module".into());
    }
    let sym = h.symbol_offset as usize;
    let reloc = h.relocation_offset as usize;
    if !module.rodata.ends_with(&[0; 24]) || !module.interface.is_empty() {
        return Err("expected empty static tables".into());
    }
    // Fixed method declarations follow imports and the optional write_str declaration.
    let method_type = imports.len() + usize::from(!writers.is_empty());
    let mut objects = vec![];
    let mut roots = BTreeMap::new();
    let mut files = BTreeMap::new();
    let mut file_targets = BTreeMap::new();
    for &(_, id) in sites {
        if data.named.contains_key(&id) {
            continue;
        }
        roots.entry(id).or_insert_with(|| {
            let index = h.symbol_count + objects.len() as u64;
            let (bytes, file, _) = &data.local[&id];
            objects.push((bytes, file.as_ref()));
            if let Some(file) = file {
                // Keep each Location object distinct, even when its
                // filename allocation has already been emitted.
                let key = data.location_files.get(&id).copied().unwrap_or(id);
                let target = files.entry((key, file.as_slice())).or_insert_with(|| {
                    let target = h.symbol_count + objects.len() as u64;
                    objects.push((file, None));
                    target
                });
                file_targets.insert(index, *target);
            }
            index
        });
    }
    let table = if data.error_table || data.string_writer {
        let index = *roots.get(&0).ok_or("missing method table")?;
        // The optional empty-string anchor is an independent byte array.
        // Keep the Display upcast adjacent to the Error table.
        if packets.is_none()
            || index + 1 != h.symbol_count + objects.len() as u64
            || (data.error_table && !matches!(imports.len(), 7 | 8))
            || (data.string_writer && imports.len() != 4)
        {
            return Err("invalid method table".into());
        }
        if data.error_table {
            objects.push(*objects.last().unwrap());
        }
        Some(index)
    } else {
        None
    };
    // Resolve by symbol after direct-call imports and method references
    // have been deduplicated. Preserve the exact Rust slot order.
    let mut static_methods = BTreeMap::new();
    for (id, methods) in &data.fn_statics {
        if packets.is_none() || methods.len() != 3 {
            return Err("invalid static function table".into());
        }
        let Some(&index) = roots.get(id) else {
            continue;
        };
        let entries = methods
            .iter()
            .map(|(name, _, _)| {
                imports
                    .iter()
                    .position(|s| s.name == *name)
                    .map(|i| i as u64 + 1)
                    .ok_or("missing function table import")
            })
            .collect::<Result<Vec<_>, _>>()?;
        static_methods.insert(index, entries);
    }
    let count = objects.len() as u64;
    let defined = h.symbol_count + count;
    let mut named = vec![];
    for &(_, id) in sites {
        if let Some((label, size)) = data.named.get(&id) {
            roots.entry(id).or_insert_with(|| {
                let index = defined + named.len() as u64;
                named.push((label, *size));
                index
            });
        }
    }
    let total = defined + named.len() as u64;
    let mut out = old[..sym - 16].to_vec();
    words(&mut out, &[count, sites.len() as u64]);
    let mut symbols = if !byte_drop && data.callable_args.is_empty() {
        old[sym..reloc].to_vec()
    } else {
        let mut symbols = vec![];
        for s in &module.symbols {
            super::super::super::symbol(
                &mut symbols,
                &s.name,
                s.binding,
                s.return_type,
                &s.parameter_types,
            )?;
        }
        symbols
    };
    let mut types = b"ANKATY1\0".to_vec();
    use super::super::WakeOp;
    let table_ctor = data.wake_op == Some(WakeOp::Table);
    let table_ref = data.wake_op == Some(WakeOp::Clone);
    if table_ref && named.len() != 1 {
        return Err("expected one waker static".into());
    }
    let payload = module
        .symbols
        .iter()
        .any(|s| s.parameter_types.contains(&1004));
    let wake_decls = if table_ctor {
        2
    } else if table_ref {
        4
    } else {
        u64::from(payload)
    };
    // ATY1 declarations are repeated in the protected call directory.
    // Intern identical function types for location-bearing direct calls.
    // Fixed tables keep their prescribed slot numbering.
    let mut declarations = BTreeMap::new();
    let mut import_tags: Vec<_> = (0..imports.len()).collect();
    if packets.is_some()
        && file_targets.len() > 1
        && table.is_none()
        && static_methods.is_empty()
        && !table_ctor
        && !table_ref
    {
        for (i, s) in imports.iter().enumerate() {
            let key = (s.return_type, &s.parameter_types);
            import_tags[i] = *declarations.entry(key).or_insert(i);
        }
    }
    let aliases = import_tags
        .iter()
        .enumerate()
        .filter(|&(i, &j)| i != j)
        .count();
    let extra_types = if packets.is_some() {
        imports.len() as u64 + methods.len() as u64 + u64::from(!writers.is_empty())
    } else {
        0
    };
    words(
        &mut types,
        &[
            6,
            0,
            total - h.symbol_count + extra_types + wake_decls
                - u64::from(table_ref)
                - aliases as u64
                - file_targets.len().saturating_sub(1) as u64,
            total,
        ],
    );
    if packets.is_some() {
        if table_ctor {
            wake_types(&mut types, "");
        } else if payload {
            if byte_drop {
                callable(&mut types, PAYLOAD, 3, Some(""));
            } else if data.ascii_callback {
                callable(&mut types, PAYLOAD, 1, Some(""));
            } else {
                callable(&mut types, PAYLOAD, 3, None);
            }
            if table_ref {
                wake_types(&mut types, PAYLOAD);
                wake_table(&mut types);
            }
        }
        // Keep each import symbol and each call site, even for a shared type.
        for (i, s) in imports.iter().enumerate() {
            if import_tags[i] != i {
                continue;
            }
            name(&mut types, &format!("@{i:07X}"));
            words(
                &mut types,
                &[1, 0, 0, 1 + s.parameter_types.len() as u64, 0, 5],
            );
            for (j, ty) in std::iter::once(&s.return_type)
                .chain(&s.parameter_types)
                .enumerate()
            {
                name(&mut types, &format!("p{j}"));
                reference(
                    &mut types,
                    *ty,
                    callback_tag(*ty, j.saturating_sub(1), table_ctor),
                    0,
                );
                words(&mut types, &[j as u64, 1]);
            }
        }
    }
    if !writers.is_empty() {
        name(&mut types, &format!("@{:07X}", imports.len()));
        words(&mut types, &[1, 0, 0, 4, 0, 5]);
        for (j, ty) in [1, 1001, 1001, 1].into_iter().enumerate() {
            name(&mut types, &format!("p{j}"));
            reference(&mut types, ty, "", 0);
            words(&mut types, &[j as u64, 1]);
        }
    }
    for (idx, &(_, sig)) in methods.iter().enumerate() {
        let method_type = method_type + idx;
        name(&mut types, &format!("@{method_type:07X}"));
        words(&mut types, &[1, 0, 0, sig.len() as u64, 0, 5]);
        for (j, ty) in sig.iter().copied().enumerate() {
            name(&mut types, &format!("p{j}"));
            reference(&mut types, ty, if ty == 1004 { PAYLOAD } else { "" }, 0);
            words(&mut types, &[j as u64, 1]);
        }
    }
    let mut signatures = vec![];
    signatures_for(&mut signatures, &module, table_ctor);
    for (i, (bytes, file)) in objects.into_iter().enumerate() {
        let index = h.symbol_count + i as u64;
        let label = format!("__ankaS_{index:016x}");
        // Location has one fixed layout, regardless of filename length.
        let declaration = if file.is_some() {
            *file_targets.keys().next().unwrap()
        } else {
            index
        };
        let tag = format!("@{:07X}", declaration + extra_types);
        if declaration == index {
            name(&mut types, &tag);
        }
        let primary = table == Some(index);
        let callable = static_methods.get(&index);
        let is_table =
            callable.is_some() || primary || (data.error_table && table == Some(index - 1));
        let size = if is_table {
            // Rust slots 3..10 widen to complete protected cells. Slot 5
            // points to the second static, the Display supertrait table.
            let entries: &[u64] = if let Some(entries) = callable {
                entries
            } else if data.string_writer {
                &[2, 3, 4]
            } else if primary {
                &[1, 2, index + 1, 3, 4, 5, 6, 7]
            } else {
                &[2]
            };
            let drop = callable.is_none() && imports.len() == 8;
            let n = entries.len() as u64 + u64::from(drop);
            let size = 32 + 16 * entries.len() as u64;
            words(&mut out, &[index, size, 16, 0, n, n, 0]);
            words(
                &mut out,
                if callable.is_some() {
                    &[0, 0, 0, 1]
                } else if drop || data.string_writer {
                    &[0, 0, 48, 16]
                } else {
                    &[0, 0, 16, 8]
                },
            );
            out.resize(out.len() + 16 * entries.len(), 0);
            if drop {
                words(&mut out, &[0]);
            }
            for j in 0..entries.len() as u64 {
                words(&mut out, &[32 + 16 * j])
            }
            words(&mut types, &[1, size, 16, n + 1, 1, 1]);
            if drop {
                words(&mut out, &[0, 8, 0, 0, 0, 0]);
                name(&mut types, "drop");
                reference(&mut types, 1004, "@0000007", 0);
                words(&mut types, &[0, 1]);
            }
            name(&mut types, "header");
            reference(&mut types, 2, "", 1);
            words(&mut types, if drop { &[16, 16] } else { &[0, 32] });
            for (j, &target) in entries.iter().enumerate() {
                let at = 32 + 16 * j as u64;
                let display = data.error_table && primary && j == 2;
                words(
                    &mut out,
                    &[at, target, 0, 0, if display { 48 } else { 0 }, 0],
                );
                name(&mut types, &format!("slot{j}"));
                if display {
                    reference(&mut types, 1002, "", 4)
                } else {
                    reference(&mut types, 1004, &format!("@{:07X}", target - 1), 0)
                }
                words(&mut types, &[at, 1]);
            }
            size
        } else if let Some(file) = file {
            // Widen the file pointer to one tagged cell. Its bounds
            // cover only the filename. Length, line and column follow.
            words(&mut out, &[index, 32, 16, 0, 1, 1, 0]);
            words(&mut out, &[0, 0]);
            out.extend_from_slice(&bytes[8..]);
            words(
                &mut out,
                &[0, 0, file_targets[&index], 0, 0, file.len() as u64, 0],
            );
            if declaration == index {
                words(&mut types, &[1, 32, 16, 2, 1, 1]);
                name(&mut types, "file");
                reference(&mut types, 1002, "", 4);
                words(&mut types, &[0, 1]);
                name(&mut types, "tail");
                reference(&mut types, 1, "", 0);
                words(&mut types, &[16, 2]);
            }
            32
        } else {
            // AOM objects must have storage. The emitted reference is
            // one-past this immutable byte, never at the byte itself.
            let bytes: &[u8] = if bytes.is_empty() { &[0] } else { bytes };
            let size = bytes.len() as u64;
            words(&mut out, &[index, size, 1, 0, 0, 0, 0]);
            out.extend_from_slice(bytes);
            out.resize(out.len().next_multiple_of(8), 0);
            words(&mut types, &[1, size, 1, 1, 1, 2]);
            name(&mut types, "element");
            reference(&mut types, 2, "", 1);
            words(&mut types, &[0, size]);
            size
        };
        let end = symbols.len() + AOM_SYMBOL_SIZE as usize;
        words(&mut symbols, &[label.len() as u64]);
        name(&mut symbols, &label);
        words(
            &mut symbols,
            &[
                AOM_BINDING_INTERNAL,
                AOM_SYMBOL_DATA,
                AOM_SECTION_STATIC,
                index,
                size,
                1004,
                0,
            ],
        );
        symbols.resize(end, 0);
        name(&mut signatures, &label);
        words(&mut signatures, &[AOM_BINDING_INTERNAL, 0]);
        reference(
            &mut signatures,
            1004,
            &tag,
            if is_table || file.is_some() { 4 } else { 0 },
        );
        signatures.resize(signatures.len() + 8 * 96, 0);
    }
    for (i, (label, size)) in named.into_iter().enumerate() {
        let tag = format!("@{:07X}", defined + i as u64 + extra_types);
        if table_ref {
            named_symbol(&mut symbols, &mut signatures, label, TABLE, None);
            continue;
        }
        byte_array(&mut types, &tag, u64::from(size));
        named_symbol(&mut symbols, &mut signatures, label, &tag, None);
    }
    for &(site, id) in sites {
        words(&mut out, &[site, roots[&id]]);
    }
    types.extend(signatures);
    let size = types.len() as u64;
    patch(&mut types, 16, size);
    if let Some(packets) = packets {
        // One module at base zero. The single entry uses function record 0.
        let mut calls = Vec::new();
        words(
            &mut calls,
            &[
                144,
                1,
                0,
                1,
                0,
                h.code_size,
                1,
                module
                    .relocations
                    .iter()
                    .filter(|r| r.kind == AOM_RELOC_CALL_PC22)
                    .count() as u64
                    + methods.len() as u64
                    + writers.len() as u64,
                size,
                0,
                0,
            ],
        );
        for r in &module.relocations {
            if r.kind == 2 {
                continue;
            }
            let index = r.symbol_index as usize;
            let s = module
                .symbols
                .get(index)
                .filter(|s| s.is_import() && r.kind == AOM_RELOC_CALL_PC22)
                .ok_or("expected direct TC144 import")?;
            words(&mut calls, &[r.offset, 0]);
            reference(
                &mut calls,
                1004,
                &format!("@{:07X}", import_tags[index - 1]),
                0,
            );
            words(
                &mut calls,
                &[
                    s.parameter_types.len() as u64,
                    packets
                        .get(&r.offset)
                        .map_or(u64::MAX, |&slot| u64::from(slot)),
                ],
            );
            for (i, &arg) in s.parameter_types.iter().enumerate() {
                reference(&mut calls, arg, callback_tag(arg, i, table_ctor), 0);
            }
        }
        for &site in writers {
            words(&mut calls, &[site, 0]);
            reference(&mut calls, 1004, &format!("@{:07X}", imports.len()), 0);
            words(&mut calls, &[3, u64::MAX]);
            for tag in [1001, 1001, 1] {
                reference(&mut calls, tag, "", 0);
            }
        }
        for (idx, &(site, sig)) in methods.iter().enumerate() {
            let method_type = method_type + idx;
            words(&mut calls, &[site, 0]);
            reference(&mut calls, 1004, &format!("@{method_type:07X}"), 0);
            words(
                &mut calls,
                &[
                    (sig.len() - 1) as u64,
                    packets.get(&site).map_or(u64::MAX, |&slot| u64::from(slot)),
                ],
            );
            for &tag in &sig[1..] {
                reference(&mut calls, tag, if tag == 1004 { PAYLOAD } else { "" }, 0);
            }
        }
        calls.extend_from_slice(&types);
        let extra = calls.len() as u64;
        patch(&mut calls, 16, extra);
        out.extend(calls);
    }
    let offset = out.len() as u64;
    patch(&mut out, 64, offset - h.rodata_offset);
    patch(&mut out, 80, offset);
    patch(&mut out, 88, total);
    patch(&mut out, 96, offset + symbols.len() as u64);
    out.extend(symbols);
    out.extend_from_slice(&old[reloc..]);
    out.extend(types);
    let len = out.len() as u64;
    patch(&mut out, 24, len);
    ankald_bridge::validate_data(&out)?;
    Ok(out)
}

fn signatures_for(signatures: &mut Vec<u8>, module: &AomModule, table_ctor: bool) {
    for s in &module.symbols {
        name(signatures, &s.name);
        words(signatures, &[s.binding, s.parameter_types.len() as u64]);
        reference(signatures, s.return_type, "", 0);
        for (i, &arg) in s.parameter_types.iter().enumerate() {
            let tag = callback_tag(arg, i, table_ctor);
            reference(signatures, arg, tag, 0);
        }
        signatures.resize(
            signatures.len() + 96 * 8usize.saturating_sub(s.parameter_types.len()),
            0,
        );
    }
}

// TC144 covers the complete linked image. Encode one freshly emitted
// function and its direct imports. Link each overflow site to its
// exact caller frame local. Register-only sites use the absent sentinel.
pub(crate) fn tc144(old: Vec<u8>) -> Result<Vec<u8>, String> {
    attach(old, &Data::default(), &[], Some(&BTreeMap::new()), None)
}
