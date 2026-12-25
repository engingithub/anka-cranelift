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

fn execute(image: &[u8], n: usize, x: u64, y: u32, stop: u64) -> u64 {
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
    for _ in 0..64 {
        let pc = c.pc;
        let step = c.step(&mut f);
        assert!(matches!(step, StepResult::Continue), "{pc:#x}: {step:?}");
        if c.pc == stop {
            assert!(c.return_stack.is_empty());
            return c.r[0];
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
                    expected,
                    "{name} {arg} {y}"
                );
            }
        }
    }
    assert_eq!(seen.len(), 12);
}
