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
    reference(signatures, 1004, tag, 0);
    signatures.resize(signatures.len() + 8 * 96, 0);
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
    if sites.is_empty() && packets.is_none() {
        return Ok(old);
    }
    let module = AomModule::parse(&old).map_err(|e| format!("{e:?}"))?;
    let h = &module.header;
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
    // PadAdapter::write_char can call both write_str and write_char.
    let method_type = imports.len() + usize::from(!writers.is_empty());
    let mut objects = vec![];
    let mut roots = BTreeMap::new();
    for &(_, id) in sites {
        if data.named.contains_key(&id) {
            continue;
        }
        roots.entry(id).or_insert_with(|| {
            let index = h.symbol_count + objects.len() as u64;
            let (bytes, file, _) = &data.local[&id];
            objects.push((bytes, file.as_ref()));
            if let Some(file) = file {
                objects.push((file, None));
            }
            index
        });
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
    let mut symbols = old[sym..reloc].to_vec();
    let mut types = b"ANKATY1\0".to_vec();
    let extra_types = if packets.is_some() {
        imports.len() as u64 + u64::from(method.is_some()) + u64::from(!writers.is_empty())
    } else {
        0
    };
    words(
        &mut types,
        &[6, 0, total - h.symbol_count + extra_types, total],
    );
    if packets.is_some() {
        // One anonymous fixed function declaration per unique import.
        for (i, s) in imports.iter().enumerate() {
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
                reference(&mut types, *ty, "", 0);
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
    if let Some((_, sig)) = method {
        name(&mut types, &format!("@{method_type:07X}"));
        words(&mut types, &[1, 0, 0, sig.len() as u64, 0, 5]);
        for (j, ty) in sig.iter().copied().enumerate() {
            name(&mut types, &format!("p{j}"));
            reference(&mut types, ty, "", 0);
            words(&mut types, &[j as u64, 1]);
        }
    }
    let mut signatures = vec![];
    signatures_for(&mut signatures, &module);
    for (i, (bytes, file)) in objects.into_iter().enumerate() {
        let index = h.symbol_count + i as u64;
        let label = format!("__ankaS_{index:016x}");
        let tag = format!("@{:07X}", index + extra_types);
        name(&mut types, &tag);
        let size = if let Some(file) = file {
            // Widen the file pointer to one tagged cell. Its bounds
            // cover only the filename. Length, line and column follow.
            words(&mut out, &[index, 32, 16, 0, 1, 1, 0]);
            words(&mut out, &[0, 0]);
            out.extend_from_slice(&bytes[8..]);
            words(&mut out, &[0, 0, index + 1, 0, 0, file.len() as u64, 0]);
            words(&mut types, &[1, 32, 16, 2, 1, 1]);
            name(&mut types, "file");
            reference(&mut types, 1002, "", 4);
            words(&mut types, &[0, 1]);
            name(&mut types, "tail");
            reference(&mut types, 1, "", 0);
            words(&mut types, &[16, 2]);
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
            if file.is_some() { 4 } else { 0 },
        );
        signatures.resize(signatures.len() + 8 * 96, 0);
    }
    for (i, (label, size)) in named.into_iter().enumerate() {
        let tag = format!("@{:07X}", defined + i as u64 + extra_types);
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
                    + u64::from(method.is_some())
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
            reference(&mut calls, 1004, &format!("@{:07X}", index - 1), 0);
            words(
                &mut calls,
                &[
                    s.parameter_types.len() as u64,
                    packets
                        .get(&r.offset)
                        .map_or(u64::MAX, |&slot| u64::from(slot)),
                ],
            );
            for &arg in &s.parameter_types {
                reference(&mut calls, arg, "", 0);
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
        if let Some((site, sig)) = method {
            words(&mut calls, &[site, 0]);
            reference(&mut calls, 1004, &format!("@{method_type:07X}"), 0);
            words(&mut calls, &[(sig.len() - 1) as u64, u64::MAX]);
            for &tag in &sig[1..] {
                reference(&mut calls, tag, "", 0);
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

fn signatures_for(signatures: &mut Vec<u8>, module: &AomModule) {
    for s in &module.symbols {
        name(signatures, &s.name);
        words(signatures, &[s.binding, s.parameter_types.len() as u64]);
        reference(signatures, s.return_type, "", 0);
        for &arg in &s.parameter_types {
            reference(signatures, arg, "", 0);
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
