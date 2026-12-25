//! Extend a fresh function module with TC140 statics and ATY1 evidence.
//! A site names a TRAP instruction, never an address embedded in the code.
use super::super::{super::words, Data};
use anka::anka64::{ankald_bridge, aom::*};
use std::collections::{BTreeMap, BTreeSet};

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

pub(super) fn attach(
    mut old: Vec<u8>,
    data: &Data,
    sites: &[(u64, u32)],
    units: &BTreeSet<&str>,
) -> Result<Vec<u8>, String> {
    if sites.is_empty() && units.is_empty() {
        return Ok(old);
    }
    let module = AomModule::parse(&old).map_err(|e| format!("{e:?}"))?;
    let h = &module.header;
    let sym = h.symbol_offset as usize;
    // AOM tag 3 represents an empty result, including diverging
    // functions. Keep the symbol table and ATY1 signatures in sync.
    for (i, s) in module.symbols.iter().enumerate() {
        if units.contains(s.name.as_str()) {
            patch(&mut old, sym + i * AOM_SYMBOL_SIZE as usize + 112, 3);
        }
    }
    if sites.is_empty() {
        ankald_bridge::validate_data(&old)?;
        return Ok(old);
    }
    let reloc = h.relocation_offset as usize;
    if !module.rodata.ends_with(&[0; 24]) || !module.interface.is_empty() {
        return Err("expected empty static tables".into());
    }
    let mut objects = vec![];
    let mut roots = BTreeMap::new();
    for &(_, id) in sites {
        roots.entry(id).or_insert_with(|| {
            let index = h.symbol_count + objects.len() as u64;
            let (bytes, file, _) = &data[&id];
            objects.push((bytes, file.as_ref()));
            if let Some(file) = file {
                objects.push((file, None));
            }
            index
        });
    }
    let count = objects.len() as u64;
    let total = h.symbol_count + count;
    let mut out = old[..sym - 16].to_vec();
    words(&mut out, &[count, sites.len() as u64]);
    let mut symbols = old[sym..reloc].to_vec();
    let mut types = b"ANKATY1\0".to_vec();
    words(&mut types, &[6, 0, count, total]);
    let mut signatures = vec![];
    for s in &module.symbols {
        name(&mut signatures, &s.name);
        words(
            &mut signatures,
            &[s.binding, s.parameter_types.len() as u64],
        );
        let mut ret = s.return_type;
        if units.contains(s.name.as_str()) {
            ret = 3;
        }
        reference(&mut signatures, ret, "", 0);
        for &arg in &s.parameter_types {
            reference(&mut signatures, arg, "", 0);
        }
        signatures.resize(signatures.len() + 96 * (8 - s.parameter_types.len()), 0);
    }
    for (i, (bytes, file)) in objects.into_iter().enumerate() {
        let index = h.symbol_count + i as u64;
        let label = format!("__ankaS_{index:016x}");
        let tag = format!("@{index:07x}");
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
    for &(site, id) in sites {
        words(&mut out, &[site, roots[&id]]);
    }
    let offset = out.len() as u64;
    patch(&mut out, 64, offset - h.rodata_offset);
    patch(&mut out, 80, offset);
    patch(&mut out, 88, total);
    patch(&mut out, 96, offset + symbols.len() as u64);
    out.extend(symbols);
    out.extend_from_slice(&old[reloc..]);
    let len = (types.len() + signatures.len()) as u64;
    patch(&mut types, 16, len);
    out.extend(types);
    out.extend(signatures);
    let len = out.len() as u64;
    patch(&mut out, 24, len);
    ankald_bridge::validate_data(&out)?;
    Ok(out)
}
