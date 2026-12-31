//! Built only into the probe's private Anka source copy.
use super::ankald::{
    AnkaldError, AnkaldLinkedImage, run_protected_ankald, validate_protected_link_result,
};
use super::dev_compiler::{bootstrap_extended_ccb, compile_c_with_extended_ccb};
use super::pointer_frames::{PointerModuleError, ValidatedPointerModule};

pub fn bootstrap() -> Result<Vec<u8>, String> {
    let cc = bootstrap_extended_ccb().map_err(|e| format!("CC_B bootstrap: {e:?}"))?;
    let source = include_bytes!("../../userspace/system/compiler/ankald.c");
    let linker =
        compile_c_with_extended_ccb(&cc, source).map_err(|e| format!("compile ankald: {e:?}"))?;
    Ok(linker.bytes)
}

fn admit(bytes: &[u8]) -> Result<ValidatedPointerModule, String> {
    ValidatedPointerModule::from_aom(bytes).map_err(|e| format!("protected AOM admission: {e:?}"))
}

pub fn link(linker: &[u8], bytes: &[u8]) -> Result<AnkaldLinkedImage, String> {
    let input = admit(bytes)?;
    let inputs = std::slice::from_ref(&input);
    let image =
        run_protected_ankald(linker, inputs).map_err(|e| format!("protected ankald: {e:?}"))?;

    // A well-formed object with a bad manifest must fail before linking.
    let header = &input.module().header;
    let mut malformed = bytes.to_vec();
    malformed[header.rodata_offset as usize] ^= 1;
    if !matches!(
        ValidatedPointerModule::from_aom(&malformed),
        Err(PointerModuleError::Frames(_))
    ) {
        return Err(
            "corrupt frame manifest passed admission or failed at the wrong boundary".into(),
        );
    }

    // Same-length export name, same frame. The guest selects the entry.
    let mut renamed = bytes.to_vec();
    renamed[header.symbol_offset as usize + 8] = b'p';
    let other = ValidatedPointerModule::from_aom(&renamed)
        .map_err(|e| format!("renamed module admission: {e:?}"))?;
    if !matches!(
        run_protected_ankald(linker, &[other]),
        Err(AnkaldError::LinkerRejected(8))
    ) {
        return Err("expected ankald missing entry status 8".into());
    }
    let mut changed = image.clone();
    changed.bytes[0] ^= 1;
    if !matches!(
        validate_protected_link_result(inputs, &changed),
        Err(AnkaldError::InvalidProtectedResult)
    ) {
        return Err("altered linked PFRAME passed result validation".into());
    }
    Ok(image)
}

pub fn link_pair(linker: &[u8], first: &[u8], second: &[u8]) -> Result<AnkaldLinkedImage, String> {
    let inputs = [admit(first)?, admit(second)?];
    let image =
        run_protected_ankald(linker, &inputs).map_err(|e| format!("protected pair link: {e:?}"))?;

    // Redirect the linked call to main. It is a real frame with a matching
    // signature, but the relocation names a different export.
    let mut wrong = image.clone();
    let offset = inputs
        .iter()
        .flat_map(|input| &input.module().relocations)
        .next()
        .ok_or("missing linked CALL")?
        .offset;
    let site = (image.entry + offset) as usize;
    let mut redirected = super::isa::Asm64::new();
    redirected.call(-((offset / 4) as i32));
    wrong.bytes[site..site + 4].copy_from_slice(&redirected.to_bytes());
    if !matches!(
        validate_protected_link_result(&inputs, &wrong),
        Err(AnkaldError::InvalidProtectedResult)
    ) {
        return Err("CALL to the wrong export passed validation".into());
    }
    Ok(image)
}

pub fn check_import(linker: &[u8], caller: &[u8], callee: &[u8]) -> Result<(), String> {
    let input = admit(caller)?;
    let target = admit(callee)?;
    let mut malformed = caller.to_vec();
    let [reloc] = input.module().relocations.as_slice() else {
        return Err("expected one caller relocation".into());
    };
    let slot = (input.module().header.code_offset + reloc.offset) as usize;
    malformed[slot] ^= 1;
    if !matches!(
        ValidatedPointerModule::from_aom(&malformed),
        Err(PointerModuleError::Relocation)
    ) {
        return Err("nonzero CALL placeholder accepted".into());
    }
    // Change just the callee's public return type. Each object must still
    // pass its own admission before ankald checks the cross-module signature.
    let mut wrong = callee.to_vec();
    let at = target.module().header.symbol_offset as usize + 112;
    wrong[at..at + 8].copy_from_slice(&2u64.to_le_bytes());
    for (modules, status) in [
        (vec![input.clone()], 4),
        (vec![input.clone(), target.clone(), target], 3),
        (vec![input, admit(&wrong)?], 5),
    ] {
        match run_protected_ankald(linker, &modules) {
            Err(AnkaldError::LinkerRejected(code)) if code == status => (),
            other => return Err(format!("expected ankald status {status}, got {other:?}")),
        }
    }
    Ok(())
}

// Bind the validated linker's entry to the exact sealed test object.
// A raw BootImage entry alone does not select a protected frame.
pub fn bind_entry(
    k: &mut super::os::Kernel,
    obj: super::state::ObjectId,
    image: &AnkaldLinkedImage,
) -> Result<(), String> {
    let generation = k
        .fabric
        .objects
        .get(&obj)
        .ok_or("missing sealed object")?
        .generation;
    k.select_direct_application_entry(
        obj,
        generation,
        image.code_size,
        image.bytes.len() as u64,
        image.lit_start,
        image.entry,
    )
    .map_err(|_| "protected application entry rejected".into())
}

pub fn link_sum(linker: &[u8], modules: [&[u8]; 3]) -> Result<AnkaldLinkedImage, String> {
    let [a, b, c] = modules;
    let inputs = [admit(a)?, admit(b)?, admit(c)?];
    let image =
        run_protected_ankald(linker, &inputs).map_err(|e| format!("protected sum link: {e:?}"))?;
    let caller = inputs
        .iter()
        .find(|m| m.module().symbol("main").is_some())
        .ok_or("missing sum caller")?;
    let [first, second] = caller.module().relocations.as_slice() else {
        return Err("expected two CALL relocations".into());
    };
    // Both destinations have the right type. Each relocation must still match
    // its own symbol, even when redirected to the other valid entry.
    for (site, other) in [(first, second), (second, first)] {
        let mut wrong = image.clone();
        let pc = (image.entry + site.offset) as usize;
        let src = (image.entry + other.offset) as usize;
        let word = u32::from_le_bytes(image.bytes[src..src + 4].try_into().unwrap());
        let displacement = super::isa::decode(word).imm + (src as i64 - pc as i64) / 4;
        let mut asm = super::isa::Asm64::new();
        asm.call(displacement as i32);
        wrong.bytes[pc..pc + 4].copy_from_slice(&asm.to_bytes());
        if !matches!(
            validate_protected_link_result(&inputs, &wrong),
            Err(AnkaldError::InvalidProtectedResult)
        ) {
            return Err("CALL redirected to sibling export passed validation".into());
        }
    }
    Ok(image)
}

/// Link an ordered set of compiler-produced modules through the real guest linker.
pub fn link_modules(linker: &[u8], modules: &[&[u8]]) -> Result<AnkaldLinkedImage, String> {
    let inputs = modules
        .iter()
        .map(|bytes| admit(bytes))
        .collect::<Result<Vec<_>, _>>()?;
    run_protected_ankald(linker, &inputs).map_err(|e| format!("protected link: {e:?}"))
}

pub fn validate_data(bytes: &[u8]) -> Result<(), String> {
    admit(bytes).map(|_| ())
}

pub fn admit_statics(
    c: &mut super::core::Anka64Core,
    f: &mut super::fabric::Fabric,
    code: &[u8],
    meta: &[u8],
    stack: std::ops::Range<u64>,
) {
    let program = super::pointer_frames::ValidatedPointerProgram::from_image(code, meta)
        .unwrap()
        .unwrap();
    c.admit_pointer_program(f, program, 0, stack.start, stack.end)
        .unwrap();
}

pub fn service_literal(c: &mut super::core::Anka64Core, f: &super::fabric::Fabric) {
    if let Some((words, kinds)) = c.protected_syscall_image() {
        // TC135 operation 1. Delegate authentication and narrowing to
        // the same core routines as the guest aggregate service.
        if words[0] == super::os::SYS_AGGREGATE && words[1] == 1 {
            let pointer = kinds[1].expect("missing aggregate parent");
            assert_eq!(words[2..4], pointer.words());
            assert!(kinds[0].is_none() && kinds[2].is_none() && kinds[3].is_none());
            let view = c.aggregate_view(f, pointer, words[4], words[6]).unwrap();
            c.commit_aggregate_view(words, kinds, view).unwrap();
            c.pc = c.event_return().unwrap();
            return;
        }
        // Mirror SYS_AGGREGATE operation 14 using Anka's own TC169
        // comparison. In the kernel a denied difference ends the process.
        // In this probe a negative count trips the unsigned caller's guard.
        if words[0] == super::os::SYS_AGGREGATE && words[1] == 14 {
            let count = (|| {
                let (left, right) = (kinds[1]?, kinds[3]?);
                if kinds[0].is_some() || kinds[2].is_some() || words[5] != 0
                    || words[2..4] != left.words() || words[6..8] != right.words()
                {
                    return None;
                }
                c.protected_pointer_difference(f, left, right, words[4]).ok()
            })();
            c.write_syscall_result(0, count.unwrap_or(u64::MAX));
            c.pc = c.event_return().unwrap();
            return;
        }
        // Private strict-provenance address service for the RS03 probe.
        // A segment identifies the backing object, not the capability or
        // view. An empty span validates one-past without reading a byte.
        const ADDRESS: u64 = 0x4144;
        if words[0] == ADDRESS && kinds[0].is_none() {
            let address = match kinds[1] {
                None if words[2..4] == [0, 0] => Some(0),
                Some(p) if words[2..4] == p.words() => {
                    c.syscall_read_span(f, p, 0)
                        .ok()
                        .and_then(|(object, offset)| {
                            let segment = u32::try_from(object.0).ok()?.checked_add(1)?;
                            Some(
                                (u64::from(segment) << 32) | u64::from(u32::try_from(offset).ok()?),
                            )
                        })
                }
                _ => None,
            };
            c.write_syscall_result(0, address.unwrap_or(0));
            c.write_syscall_result(1, if address.is_some() { ADDRESS } else { 0 });
            c.pc = c.event_return().unwrap();
            return;
        }
        // Mirror TC134 os/strings.rs. Authenticate both complete spans
        // against the same Fabric snapshot, including aliased subviews.
        if words[0] == super::os::SYS_BYTE_PAIR {
            let direction = (|| {
                if kinds[0].is_some() || kinds[3].is_some() {
                    return None;
                }
                let (d, s) = (kinds[1]?, kinds[2]?);
                if words[2..4] != d.words() || words[4..6] != s.words() {
                    return None;
                }
                let (dn, sn) = (words[1], words[6]);
                let dst = c.string_span(f, d, dn, true).ok()?;
                let src = c.string_span(f, s, sn, false).ok()?;
                let de = dst.1.checked_add(dn)?;
                let se = src.1.checked_add(sn)?;
                Some(
                    if dn == 0 || sn == 0 || dst.0 != src.0 || de <= src.1 || se <= dst.1 {
                        0
                    } else if dst.1 <= src.1 {
                        1
                    } else {
                        2
                    },
                )
            })();
            // The kernel terminates on failure. In the isolated probe
            // the invalid direction trips the generated fault guard.
            c.write_syscall_result(0, direction.unwrap_or(u64::MAX));
            c.pc = c.event_return().unwrap();
            return;
        }
        assert_eq!(words[0], 29);
        c.commit_literal_reference(f, words, kinds).unwrap();
        c.pc = c.event_return().unwrap();
    }
}

pub fn exit_status(c: &super::core::Anka64Core) -> Option<u64> {
    let (words, kinds) = c.protected_syscall_image()?;
    if words[0] != super::os::SYS_EXIT {
        return None;
    }
    assert!(kinds[0].is_none());
    Some(words[1])
}

/// The single-process test machine needs an owner for TC144 opaque
/// callable tokens, just as a launched application does.
pub fn bind_test_process(c: &mut super::core::Anka64Core) {
    c.bind_heap_process(super::state::ProcessKey {
        slot: 1,
        generation: 1,
    });
}
