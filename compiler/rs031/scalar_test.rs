//! Run actual rlib members under the sibling Anka64Core and Fabric.
use super::{ankald_bridge, typed_module, Frame};
use anka::anka64::{
    aom::AomModule,
    core::{Anka64Core, StepResult},
    fabric::Fabric,
    isa::{Asm64, SP},
    state::*,
};
use std::{fs, path::PathBuf};
fn map(f: &mut Fabric, c: &mut Anka64Core, base: u64, pa: u64, data: &[u8], rx: bool) {
    let size = data.len() as u64;
    let o = f.alloc_object("audit", size, ObjectKind::Memory);
    assert!(f.place_object(o, pa) && f.initialize_object(o, 0, data));
    if rx {
        assert!(f.seal_object(o));
    }
    f.grant(
        c.domain,
        o,
        0,
        size,
        if rx { Permissions::RX } else { Permissions::RW },
    )
    .unwrap();
    c.address_map.add(base, size, o);
}

fn execute(image: &[u8], n: usize, x: u64, y: u32, stop: u64) -> Result<u64, u32> {
    let mut f = Fabric::new(65536);
    let domain = f.create_domain();
    let agent = AgentId(1);
    f.register_agent(agent, AgentKind::Cpu(CoreId(1)), domain);
    let mut c = Anka64Core::new(agent, domain);
    map(&mut f, &mut c, 0, 0x1000, image, true);
    map(&mut f, &mut c, 0x8000, 0x2000, &[0; 4096], false);
    c.r[SP as usize] = 0x9000;
    c.r[8] = x;
    c.r[9] = u64::from(y);
    c.admit_frame_image(
        &mut f,
        &image[..n],
        &image[n.next_multiple_of(8)..],
        0x8000,
        0x9000,
    )
    .unwrap();
    for _ in 0..256 {
        let pc = c.pc;
        let step = c.step(&mut f);
        if let StepResult::Fault(fault) = step {
            assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
            assert_eq!(pc, c.pc);
            let at = pc as usize;
            return Err(u32::from_le_bytes(image[at..at + 4].try_into().unwrap()) >> 26);
        }
        assert!(matches!(step, StepResult::Continue), "{pc:#x}: {step:?}");
        if c.pc == stop {
            assert!(c.return_stack.is_empty());
            return Ok(c.r[0]);
        }
    }
    panic!("did not reach caller return");
}

#[test]
fn link_rs031_integers() {
    let root = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap()).join("integers");
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for entry in fs::read_dir(&root).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) != Some("aom") {
            continue;
        }
        let leaf = fs::read(path).unwrap();
        let obj = AomModule::parse(&leaf).unwrap();
        let symbol = &obj.symbols[0];
        let name = symbol.name.as_str();
        assert!(seen.insert(name.to_owned()));
        let rotate = matches!(name, "turn" | "back");
        let args = vec![1; if rotate { 2 } else { 1 }];
        assert_eq!(symbol.parameter_types, args);
        let mut a = Asm64::new();
        a.pframe(0);
        a.mov(0, 8);
        if rotate {
            a.mov(1, 9);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = typed_module(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[(name, site)],
            &[],
            &args,
        )
        .unwrap();
        let image = ankald_bridge::link_pair(&linker, &main, &leaf).unwrap();
        let n = image.code_size as usize;
        for x in [
            0,
            1,
            127,
            128,
            255,
            0x8001,
            0x8000_0001,
            0x8123_4567_89ab_cdef,
            u64::MAX,
        ] {
            for &y in if rotate {
                &[0, 1, 7, 8, 9, 63, 64, 65, u32::MAX][..]
            } else {
                &[0][..]
            } {
                let (arg, expected) = match name {
                    "sign8" => (x as i8 as u64, x as i8 as u64),
                    "wide16" => (x as u16 as u64, x as u16 as u64),
                    "narrow32" => (x, x as i32 as u64),
                    "change" => (x, x as u8 as u64),
                    "sign16" => (x as i16 as u64, x as i16 as u64),
                    "word" => (x as u32 as u64, x as u32 as u64),
                    "boolean" => (x & 1, x & 1),
                    "character" => (x % 0xd800, x % 0xd800),
                    "convert" => (x as i32 as u64, x as u16 as u64),
                    "reverse" => (x as u8 as u64, x as i8 as u64),
                    "turn" => (x as u8 as u64, (x as u8).rotate_left(y) as u64),
                    "back" => (x, x.rotate_right(y)),
                    _ => panic!("unknown export {name}"),
                };
                assert_eq!(
                    execute(&image.bytes, n, arg, y, stop),
                    Ok(expected),
                    "{name} {arg} {y}"
                );
            }
        }
    }
    assert_eq!(seen.len(), 12);
}

#[test]
fn link_rs031_chain() {
    let root = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap()).join("chain");
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut objects = std::collections::BTreeMap::new();
    for entry in fs::read_dir(&root).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) != Some("aom") {
            continue;
        }
        let bytes = fs::read(path).unwrap();
        let obj = AomModule::parse(&bytes).unwrap();
        assert!(objects.insert(obj.symbols[0].name.clone(), bytes).is_none());
    }
    for (name, deps) in [
        ("route", &["narrow", "choose"][..]),
        ("forward", &["length"][..]),
        ("first", &[][..]),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        let args = if name == "route" {
            a.mov(0, 8);
            a.mov(1, 9);
            vec![1, 1]
        } else {
            // Present a view starting one byte into a 16-byte local.
            a.plocal(0, 0);
            a.movi(3, 1);
            a.padd(0, 0, 3);
            a.pwrite(9, 0, 1);
            a.mov(2, 8);
            vec![1001, 1]
        };
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = typed_module(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[(name, site)],
            &[],
            &args,
        )
        .unwrap();
        let mut modules = vec![main.as_slice(), objects[name].as_slice()];
        modules.extend(deps.iter().map(|s| objects[*s].as_slice()));
        let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
        fs::write(root.join(format!("{name}.bin")), &image.bytes).unwrap();
        let run = |x, y| execute(&image.bytes, image.code_size as usize, x, y, stop);
        if name == "route" {
            for x in [0, 1, 256, 0xabcd, u64::MAX] {
                assert_eq!(run(x, 0), Ok(x));
                assert_eq!(run(x, 1), Ok(x & 255));
            }
        } else {
            for len in [1, 7, 15] {
                assert_eq!(run(len, 173), Ok(if name == "forward" { len } else { 173 }));
            }
            assert_eq!(
                run(0, 173),
                if name == "forward" { Ok(0) } else { Err(0x2a) }
            );
            for len in [16, u64::MAX] {
                assert_eq!(run(len, 173), Err(0x27));
            }
        }
    }
}

#[test]
fn link_rs031_chain_layout() {
    let root = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap()).join("layout");
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut leaves = Vec::new();
    let mut entry = None;
    for i in 0..3 {
        let leaf = fs::read(root.join(format!("liblayout-{i}.aom"))).unwrap();
        let obj = AomModule::parse(&leaf).unwrap();
        if obj.symbols[0].name.contains("byte_width") {
            entry = Some(obj.symbols[0].name.clone());
        }
        leaves.push(leaf);
    }
    let mut a = Asm64::new();
    a.pframe(0);
    a.call(0);
    a.punframe();
    a.ret();
    let main = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[(&entry.unwrap(), 4)],
        &[],
        &[],
    )
    .unwrap();
    let mut modules = vec![main.as_slice()];
    modules.extend(leaves.iter().map(Vec::as_slice));
    let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
    assert_eq!(
        execute(&image.bytes, image.code_size as usize, 0, 0, 12),
        Ok(1)
    );
}
