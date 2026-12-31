//! Run actual rlib members under the sibling Anka64Core and Fabric.
use super::{Frame, ankald_bridge, typed_module};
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
    execute_words(image, n, x, u64::from(y), stop)
}

fn execute_words(image: &[u8], n: usize, x: u64, y: u64, stop: u64) -> Result<u64, u32> {
    run_image(image, n, x, y, stop, FaultReason::ControlFlowViolation)
}

fn run_image(
    image: &[u8],
    n: usize,
    x: u64,
    y: u64,
    stop: u64,
    expected_fault: FaultReason,
) -> Result<u64, u32> {
    run_image_limit(image, n, x, y, stop, expected_fault, 1024)
}

fn run_image_limit(
    image: &[u8],
    n: usize,
    x: u64,
    y: u64,
    stop: u64,
    expected_fault: FaultReason,
    limit: usize,
) -> Result<u64, u32> {
    let (mut c, mut f) = machine(image, n, x, y);
    for _ in 0..limit {
        let pc = c.pc;
        let step = c.step(&mut f);
        if let StepResult::Fault(fault) = step {
            assert_eq!(fault.reason, expected_fault);
            assert_eq!(pc, c.pc);
            let at = pc as usize;
            return Err(u32::from_le_bytes(image[at..at + 4].try_into().unwrap()) >> 26);
        }
        assert!(matches!(step, StepResult::Continue), "{pc:#x}: {step:?}");
        ankald_bridge::service_literal(&mut c, &f);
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

#[test]
fn link_rs031_math() {
    let root = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap()).join("math");
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut seen = std::collections::BTreeSet::new();
    let mut runs = 0;
    for entry in fs::read_dir(&root).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) != Some("aom") {
            continue;
        }
        let leaf = fs::read(path).unwrap();
        let obj = AomModule::parse(&leaf).unwrap();
        let name = obj.symbols[0].name.as_str();
        assert!(seen.insert(name.to_owned()));
        let mut a = Asm64::new();
        a.pframe(0);
        a.mov(0, 8);
        let args = if name == "fits" {
            // R9 packs the boolean and the length of a view of local 0.
            a.movi(5, 1);
            a.and(1, 9, 5);
            a.plocal(2, 0);
            a.shr(4, 9, 5);
            vec![1, 1, 1001, 1]
        } else if name == "guarded" {
            a.plocal(0, 0);
            a.pwrite(9, 0, 1);
            a.mov(2, 8);
            vec![1001, 1]
        } else if name == "big" {
            vec![]
        } else if name == "plus" {
            vec![1]
        } else {
            a.mov(1, 9);
            vec![1, 1]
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
        let image = ankald_bridge::link_pair(&linker, &main, &leaf).unwrap();
        fs::write(root.join(format!("{name}.bin")), &image.bytes).unwrap();
        // Probe exceptional CLIF semantics on the emitted machine code
        // only. Never pass invalid inputs to Rust unchecked intrinsics.
        if matches!(name, "sd" | "ud" | "sr" | "ur") {
            assert!(
                run_image(
                    &image.bytes,
                    image.code_size as usize,
                    1,
                    0,
                    stop,
                    FaultReason::DivideByZero
                )
                .is_err()
            );
        }
        if name == "sd" {
            assert!(
                run_image(
                    &image.bytes,
                    image.code_size as usize,
                    i8::MIN as u64,
                    u64::MAX,
                    stop,
                    FaultReason::ArithmeticOverflow
                )
                .is_err()
            );
        }
        if name == "sr" {
            assert_eq!(
                execute_words(
                    &image.bytes,
                    image.code_size as usize,
                    i64::MIN as u64,
                    u64::MAX,
                    stop
                ),
                Ok(0)
            );
        }
        let mut check = |x, y, answer| {
            assert_eq!(
                execute_words(&image.bytes, image.code_size as usize, x, y, stop),
                Ok(answer),
                "{name} {x:#x} {y:#x}"
            );
            runs += 1;
        };
        if name == "guarded" {
            check(0, 173, 0);
            check(1, 173, 173);
            continue;
        }
        if name == "big" {
            check(0, 0, 131072);
            continue;
        }
        if name == "plus" {
            check(u64::MAX, 0, 0);
            check(0, 0, 1);
            continue;
        }
        if name == "fits" {
            for radix in [0, 16, 17, u32::MAX as u64] {
                for len in [0, 1, 2, 3, 16] {
                    for sign in [0, 1] {
                        check(
                            radix,
                            len * 2 + sign,
                            (radix <= 16 && len <= 2 - sign) as u64,
                        );
                    }
                }
            }
            continue;
        }
        for x in [
            0,
            1,
            127,
            128,
            0x7fff,
            0x8000,
            0x8000_0001,
            1 << 63,
            u64::MAX,
        ] {
            for y in [0, 1, 31, 32, 33, 1 << 63, u64::MAX] {
                let (a, b) = (x as i16, y as i16);
                match name {
                    "ud" | "ur" => {
                        let (x, y) = (x as u16, (y as u16).max(1));
                        check(
                            x as u64,
                            y as u64,
                            if name == "ud" { x / y } else { x % y } as u64,
                        )
                    }
                    "sd" => {
                        let (x, mut y) = (x as i8, y as i8);
                        if x.checked_div(y).is_none() {
                            y = 1;
                        }
                        check(x as u64, y as u64, (x / y) as u64)
                    }
                    "sr" => {
                        let (x, mut y) = (x as i64, y as i64);
                        if x.checked_rem(y).is_none() {
                            y = 1;
                        }
                        check(x as u64, y as u64, (x % y) as u64)
                    }
                    "sum" => check(
                        x as i8 as u64,
                        y as i8 as u64,
                        (x as i8).wrapping_add(y as i8) as u64,
                    ),
                    "mix" => check(
                        a as u64,
                        b as u64,
                        (if a < b {
                            a.wrapping_sub(b)
                        } else {
                            a.wrapping_add(b)
                        })
                        .wrapping_mul(3) as u64,
                    ),
                    "rotate_bits" => check(
                        x as u32 as u64,
                        y as u32 as u64,
                        ((x as u32).wrapping_shl(y as u32) ^ (x as u32).wrapping_shr(y as u32))
                            as u64,
                    ),
                    "shift_signed" => check(
                        x as i32 as u64,
                        y as u32 as u64,
                        (x as i32).wrapping_shr(y as u32) as u64,
                    ),
                    "overflows" => check(x, y, x.overflowing_mul(y).1 as u64),
                    "full" => check(x, y, x.wrapping_mul(y).wrapping_add(0xfedc_ba98_7654_3210)),
                    "count" => check(x, y % 6, x.wrapping_add(3 * (y % 6))),
                    op => {
                        let (a, b) = (x as i64, y as i64);
                        let answer = match op {
                            "eq" => x == y,
                            "ne" => x != y,
                            "lt" => a < b,
                            "le" => a <= b,
                            "gt" => a > b,
                            "ge" => a >= b,
                            "ult" => x < y,
                            "ule" => x <= y,
                            "ugt" => x > y,
                            "uge" => x >= y,
                            _ => panic!("unexpected function {op}"),
                        };
                        check(x, y, answer as u64);
                    }
                }
            }
        }
    }
    assert_eq!(seen.len(), 25);
    assert_eq!(runs, 1368);
}

#[test]
fn link_rs031_data() {
    let root = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap());
    let object = fs::read(root.join("datum.aom")).unwrap();
    let parsed = AomModule::parse(&object).unwrap();
    assert_eq!(parsed.symbols.len(), 2);
    assert!(!parsed.interface.is_empty());
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&object]).unwrap();
    assert_eq!(
        execute_words(
            &image.bytes,
            image.code_size as usize,
            0,
            0,
            image.code_size - 4
        ),
        Ok(b'a' as u64)
    );
}

#[test]
fn link_rs031_high_product() {
    let linker = ankald_bridge::bootstrap().unwrap();
    for bits in [8, 16, 32, 64] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.mov(0, 8);
        a.mov(1, 9);
        super::rs02::high_product(&mut a, bits);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let object =
            typed_module(&a.to_bytes(), &Frame::independent(), "main", &[], &[], &[]).unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&object]).unwrap();
        let mask = u64::MAX >> (64 - bits);
        let inputs = [
            0,
            1,
            mask,
            mask - 1,
            mask / 2 + 1,
            0xffff_ffff,
            0x1_0000_0001,
            0xffff_ffff_0000_0001,
            u64::MAX,
            0xabcdef9876543210,
        ];
        for x in inputs {
            for y in inputs {
                let expected = ((u128::from(x & mask) * u128::from(y & mask)) >> bits) as u64;
                assert_eq!(
                    execute_words(&image.bytes, image.code_size as usize, x, y, stop),
                    Ok(expected),
                    "{bits} {x} {y}"
                );
            }
        }
    }
}

#[test]
fn link_rs031_shared_location_file() {
    use super::rs02::{attach, tc144, Data};
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut data = Data::default();
    let mut a = Asm64::new();
    a.pframe(0);
    let mut sites = vec![];
    let mut calls = vec![];
    for (id, name) in [(1u32, "first"), (2, "second")] {
        let mut bytes = vec![0; 24];
        bytes[8..16].copy_from_slice(&3u64.to_le_bytes());
        bytes[16..20].copy_from_slice(&id.to_le_bytes());
        data.local.insert(id, (bytes, Some(b"abc".to_vec()), false));
        data.location_files.insert(id, 1);
        a.movi(0, 29);
        sites.push((a.here() as u64 * 4, id));
        a.trap(0);
        a.movi(10, 0);
        a.movi(11, 0);
        calls.push((name, a.here() as u64 * 4));
        a.call(0);
        a.cmpi(0, id as i32);
        a.bcc(anka::anka64::isa::Cond::Eq, 2);
        a.trap(0);
    }
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let raw = super::typed_calls(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &calls,
        &[],
        |_| &[1001],
        |_| 1,
    )
    .unwrap();
    let build = |data: &Data| attach(raw.clone(), data, &sites, Some(&Default::default()), None).unwrap();
    let main = build(&data);
    // Identical text alone must not merge distinct allocations.
    data.location_files.clear();
    assert_eq!(AomModule::parse(&build(&data)).unwrap().symbols.len(), 7);
    assert_eq!(AomModule::parse(&main).unwrap().symbols.len(), 6);
    let reader = |name: &str| {
        let mut b = Asm64::new();
        b.pframe(0);
        b.pload(2, 0, 0);
        b.movi(12, 2);
        b.padd(2, 2, 12);
        b.pread(4, 2, 1);
        b.cmpi(4, b'c' as i32);
        b.bcc(anka::anka64::isa::Cond::Eq, 2);
        b.trap(0);
        b.movi(12, 24);
        b.padd(2, 0, 12);
        b.pread(0, 2, 4);
        b.punframe();
        b.ret();
        tc144(
            super::typed_calls(
                &b.to_bytes(),
                &Frame::independent(),
                name,
                &[],
                &[1001],
                |_| &[],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap()
    };
    let image = ankald_bridge::link_modules(&linker, &[&main, &reader("first"), &reader("second")])
        .unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(2)
    );
}

#[test]
fn link_rs031_location() {
    let root = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap());
    let object = fs::read(root.join("location.aom")).unwrap();
    let parsed = AomModule::parse(&object).unwrap();
    assert_eq!(parsed.symbols.len(), 4);
    assert_eq!(parsed.symbols[1].parameter_types, [1, 1001]);
    assert_eq!(parsed.symbols[1].return_type, 3);
    assert_eq!(parsed.symbols[2].size, 32);
    assert!(parsed.rodata.windows(11).any(|w| w == b"location.rs"));
    ankald_bridge::validate_data(&object).unwrap();
    // The actual Rust caller must deliver both the explicit scalar and
    // a readable filename through the relocated protected pointer cell.
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.movi(0, 42);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[("locate", site)],
        &[],
        &[1],
    )
    .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.pload(4, 2, 0);
    a.movi(6, 16);
    a.padd(2, 2, 6);
    a.pread(6, 2, 8);
    a.movi(7, 1);
    a.sub(6, 6, 7);
    a.padd(4, 4, 6);
    a.pread(6, 4, 1);
    for (r, expected) in [(6, b's' as i32), (0, 42)] {
        a.cmpi(r, expected);
        a.bcc(anka::anka64::isa::Cond::Eq, 2);
        a.trap(0);
    }
    a.punframe();
    a.ret();
    let mut reader = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "inspect",
        &[],
        &[1, 1001],
        &[],
    )
    .unwrap();
    // This assembly fixture implements a unit-returning Rust import.
    let offset = AomModule::parse(&reader).unwrap().header.symbol_offset as usize + 112;
    reader[offset] = 3;
    let image = ankald_bridge::link_modules(&linker, &[&main, &object, &reader]).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(42)
    );
    // Redirect the only site to a nonexistent symbol.
    let mut bad = object;
    let end = parsed.header.symbol_offset as usize;
    bad[end - 8..end].fill(255);
    assert!(ankald_bridge::validate_data(&bad).is_err());
}

#[test]
fn link_rs031_static_slice() {
    let root = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap()).join("bytes");
    let mut members = [0, 1].map(|i| fs::read(root.join(format!("libbytes-{i}.aom"))).unwrap());
    members.sort_by_key(|m| AomModule::parse(m).unwrap().symbols[0].name != "main");
    let stop = AomModule::parse(&members[0]).unwrap().header.code_size - 4;
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&members[0], &members[1]]).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(6)
    );
}

// The sealed image and its metadata precede the stack. The physical
// mapping starts one page higher than the guest address range.
const PAGE: usize = 4096;
const STACK: &[u8] = &[0; 128 * 1024];

fn stack_range(image: &[u8]) -> std::ops::Range<u64> {
    let base = image.len().next_multiple_of(PAGE).max(0x8000);
    base as u64..(base + STACK.len()) as u64
}

// Inspect the same mapped object even when metadata moves the stack.
// The initial SP is a guest address, not the physical stack base.
fn stack_bytes<'a>(fabric: &'a Fabric, image: &[u8]) -> &'a [u8] {
    fabric.read_physical(stack_range(image).start + PAGE as u64, STACK.len() as u64)
}

fn machine(image: &[u8], n: usize, x: u64, y: u64) -> (Anka64Core, Fabric) {
    let stack = stack_range(image);
    let f = Fabric::new(PAGE + stack.end as usize);
    machine_with_fabric(image, n, x, y, f)
}

fn machine_with_fabric(
    image: &[u8],
    n: usize,
    x: u64,
    y: u64,
    mut f: Fabric,
) -> (Anka64Core, Fabric) {
    let stack = stack_range(image);
    let domain = f.create_domain();
    let agent = AgentId(1);
    f.register_agent(agent, AgentKind::Cpu(CoreId(1)), domain);
    let mut c = Anka64Core::new(agent, domain);
    ankald_bridge::bind_test_process(&mut c);
    map(&mut f, &mut c, 0, PAGE as u64, image, true);
    map(
        &mut f,
        &mut c,
        stack.start,
        stack.start + PAGE as u64,
        STACK,
        false,
    );
    c.r[SP as usize] = stack.end;
    c.r[8] = x;
    c.r[9] = y;
    ankald_bridge::admit_statics(
        &mut c,
        &mut f,
        &image[..n],
        &image[n.next_multiple_of(8)..],
        stack,
    );
    (c, f)
}

// The caller and callee each fit in one page, but the two live
// frames exceed it. Exercise the admitted range as well as the mapping.
#[test]
fn link_rs031_nested_stack() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let frame = Frame::with_storage(1, 1, &[3072]).unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(2, 2);
    a.movi(4, 37);
    a.pwrite(4, 2, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let call = a.here() as u64 * 4;
    a.call(0);
    a.plocal(2, 2);
    a.pread(4, 2, 8);
    a.add(0, 0, 4);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = typed_module(&a.to_bytes(), &frame, "main", &[("nested", call)], &[], &[]).unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(2, 2);
    a.movi(0, 5);
    a.pwrite(0, 2, 8);
    a.pread(0, 2, 8);
    a.punframe();
    a.ret();
    let nested = typed_module(&a.to_bytes(), &frame, "nested", &[], &[], &[]).unwrap();
    let image = ankald_bridge::link_pair(&linker, &main, &nested).unwrap();
    assert_eq!(
        run_image(
            &image.bytes,
            image.code_size as usize,
            0,
            0,
            stop,
            FaultReason::ControlFlowViolation
        ),
        Ok(42)
    );
}

fn expect_abort(image: &[u8], n: usize, x: u64, y: u64) {
    let (mut c, mut f) = machine(image, n, x, y);
    for _ in 0..512 {
        assert!(matches!(c.step(&mut f), StepResult::Continue));
        if let Some(status) = ankald_bridge::exit_status(&c) {
            assert_eq!(status, 101);
            // A real supervisor retires the context. Even an erroneous
            // resume must stay in the guard, never reach the epilogue.
            let guard = c.event_return().unwrap();
            c.pc = guard;
            for _ in 0..3 {
                assert!(matches!(c.step(&mut f), StepResult::Continue));
                assert_eq!(c.pc, guard);
            }
            return;
        }
        ankald_bridge::service_literal(&mut c, &f);
    }
    panic!("did not observe SYS_EXIT");
}

#[test]
fn link_rs031_panic() {
    let root = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap());
    let linker = ankald_bridge::bootstrap().unwrap();
    for (case, args, ret) in [("fatal", vec![], 3), ("product", vec![1, 1], 1)] {
        let object = fs::read(root.join(format!("{case}.aom"))).unwrap();
        let module = AomModule::parse(&object).unwrap();
        assert_eq!(module.symbols[0].return_type, ret);
        let mut a = Asm64::new();
        a.pframe(0);
        a.mov(0, 8);
        a.mov(1, 9);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let mut main = typed_module(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[(case, site)],
            &[],
            &args,
        )
        .unwrap();
        if case == "fatal" {
            let offset = AomModule::parse(&main).unwrap().header.symbol_offset as usize + 192 + 112;
            main[offset] = 3;
            let image = ankald_bridge::link_modules(&linker, &[&main, &object]).unwrap();
            expect_abort(&image.bytes, image.code_size as usize, 0, 0);
            continue;
        }
        let panic = &module.symbols[1];
        assert!(panic.is_import());
        assert_eq!(panic.parameter_types, [1001]);
        assert_eq!(panic.return_type, 3);
        // Deliberately return after authenticating the nested filename.
        // This forces execution of the post-panic CLIF unreachable trap.
        let mut a = Asm64::new();
        a.pframe(0);
        a.pload(2, 0, 0);
        a.pread(4, 2, 1);
        a.punframe();
        a.ret();
        let mut stub = typed_module(
            &a.to_bytes(),
            &Frame::independent(),
            &panic.name,
            &[],
            &[1001],
            &[],
        )
        .unwrap();
        let offset = AomModule::parse(&stub).unwrap().header.symbol_offset as usize + 112;
        stub[offset] = 3;
        let image = ankald_bridge::link_modules(&linker, &[&main, &object, &stub]).unwrap();
        let n = image.code_size as usize;
        assert_eq!(execute_words(&image.bytes, n, 6, 7, stop), Ok(42));
        assert_eq!(
            execute_words(&image.bytes, n, u64::MAX, 1, stop),
            Ok(u64::MAX)
        );
        expect_abort(&image.bytes, n, u64::MAX, 2);
    }
}

#[test]
fn link_rs031_pairs() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let modules = named_objects("paircases");
    for (target, peers) in [
        ("route", vec!["__ankaPi8_u64_make", "take"]),
        ("choose_pair", vec!["__ankaPu8_i8_optional", "unwrap_pair"]),
        ("__ankaPu64_u64_words", vec![]),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.mov(0, 8);
        a.mov(1, 9);
        let site = a.here() as u64 * 4;
        a.call(0);
        if peers.is_empty() {
            a.sub(0, 0, 1);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = typed_module(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[(target, site)],
            &[],
            &[1, 1],
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), &modules[target][..]];
        for peer in peers {
            parts.push(&modules[peer]);
        }
        let linked = ankald_bridge::link_modules(&linker, &parts).unwrap();
        for x in [0, 1, 127, -128i64 as u64, u64::MAX] {
            for y in [0u64, 1, 0x123456789abcdef0, u64::MAX] {
                let expected = match target {
                    "route" => x ^ y,
                    "choose_pair" if y > 1 => continue,
                    "choose_pair" => {
                        if y == 0 {
                            1000
                        } else {
                            x
                        }
                    }
                    _ => y.wrapping_sub(x),
                };
                assert_eq!(
                    execute_words(&linked.bytes, linked.code_size as usize, x, y, stop),
                    Ok(expected),
                    "{target} {x} {y}"
                );
            }
        }
    }

    // Verify both incoming references survive two calls, including an
    // intentional clobber of all four argument pairs by the reader.
    let main = &modules["main"];
    let relay = &modules["relay"];
    assert_eq!(
        AomModule::parse(relay).unwrap().symbols[0].parameter_types,
        [1, 1001, 1, 1001]
    );
    let mut a = Asm64::new();
    a.pframe(0);
    a.pload(4, 2, 0);
    a.pread(6, 4, 1);
    a.cmpi(0, 42);
    a.bcc(anka::anka64::isa::Cond::Eq, 2);
    a.trap(0);
    for r in 0..8 {
        a.movi(r, 0);
    }
    a.punframe();
    a.ret();
    let mut reader = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "inspect",
        &[],
        &[1, 1001],
        &[],
    )
    .unwrap();
    let offset = AomModule::parse(&reader).unwrap().header.symbol_offset as usize + 112;
    reader[offset] = 3;
    let image = ankald_bridge::link_modules(&linker, &[main, relay, &reader]).unwrap();
    let stop = AomModule::parse(main).unwrap().header.code_size - 4;
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(65)
    );
    // Keep the slice valid. Reject a short location and a destroyed
    // location tag before the first nested call.
    for clear_tag in [false, true] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.movi(0, 42);
        a.plocal(2, 0);
        a.movi(4, 1);
        a.plocal(6, 0);
        if clear_tag {
            a.movi(6, 0);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let bad = typed_module(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[("relay", site)],
            &[],
            &[1, 1001, 1, 1001],
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&bad, relay, &reader]).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Err(0x27)
        );
    }
}

fn add_reachable<'a>(
    objects: &mut Vec<&'a [u8]>,
    modules: &'a std::collections::BTreeMap<String, Vec<u8>>,
    name: &str,
) {
    let mut seen = std::collections::BTreeSet::new();
    let mut todo = vec![name.to_string()];
    while let Some(key) = todo.pop() {
        if !seen.insert(key.clone()) {
            continue;
        }
        let obj = &modules[&key];
        objects.push(obj.as_slice());
        for sym in AomModule::parse(obj).unwrap().symbols.iter().skip(1) {
            if modules.contains_key(&sym.name) {
                todo.push(sym.name.clone());
            }
        }
    }
}

fn named_objects(folder: &str) -> std::collections::BTreeMap<String, Vec<u8>> {
    let root = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap()).join(folder);
    let mut objects = std::collections::BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) != Some("aom") {
            continue;
        }
        let data = fs::read(path).unwrap();
        let module = AomModule::parse(&data).unwrap();
        assert!(
            objects
                .insert(module.symbols[0].name.clone(), data)
                .is_none()
        );
    }
    objects
}

#[test]
fn link_rs031_views() {
    let modules = named_objects("views");
    let linker = ankald_bridge::bootstrap().unwrap();
    let main = &modules["main"];
    let view = &modules["__ankaSlice_bytes_of"];
    let keep = &modules["__ankaSlice_keep"];
    let first = &modules["first"];
    let abi = AomModule::parse(view).unwrap();
    assert_eq!(abi.symbols[0].parameter_types, [1001, 1]);
    assert_eq!(abi.symbols[0].return_type, 1001);
    let image = ankald_bridge::link_modules(&linker, &[main, view, keep, first]).unwrap();
    let stop = AomModule::parse(main).unwrap().header.code_size - 4;
    // Élan starts with 0xc3 and occupies five UTF-8 bytes. The second
    // returned view must not replace the first one's tagged home.
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(0xc35a05)
    );
    for tagged in [true, false] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 0);
        if !tagged {
            a.movi(0, 0);
        }
        a.mov(2, 8);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.mov(0, 2);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let mut caller = typed_module(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[("__ankaSlice_bytes_of", site)],
            &[],
            &[1001, 1],
        )
        .unwrap();
        let offset = AomModule::parse(&caller).unwrap().header.symbol_offset as usize + 192 + 112;
        caller[offset..offset + 8].copy_from_slice(&1001u64.to_le_bytes());
        let image = ankald_bridge::link_modules(&linker, &[&caller, view]).unwrap();
        for len in [0, 1, 16, 17, u64::MAX] {
            let expected = if tagged && len <= 16 {
                Ok(len)
            } else {
                Err(0x27)
            };
            assert_eq!(
                execute_words(&image.bytes, image.code_size as usize, len, 0, stop),
                expected
            );
        }
    }
}

#[test]
fn link_rs031_wide() {
    let modules = named_objects("wide");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in [
        "__ankaW_left",
        "__ankaW_right",
        "__ankaW_by_shifts",
        "__ankaW_relay128",
    ] {
        let relay = name == "__ankaW_relay128";
        let mut a = Asm64::new();
        a.pframe(0);
        // R8:R9 contain two independent data words. R7 holds the count.
        let r = u8::from(relay);
        a.mov(r, 8);
        a.mov(r + 1, 9);
        a.mov(if relay { 0 } else { 2 }, 7);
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
            &[1, 1, 1],
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), &modules[name][..]];
        if relay {
            parts.extend([&modules["__ankaW_left"][..], &modules["__ankaW_right"][..]]);
        }
        let linked = ankald_bridge::link_modules(&linker, &parts).unwrap();
        for x in [
            0,
            1,
            1 << 63,
            1 << 64,
            1 << 127,
            u128::MAX,
            0xdead_beef_8000_0001_1234_5678_9abc_def0,
        ] {
            for n in (0..=129u32).chain([255, 256, u32::MAX]) {
                let expected = match name {
                    "__ankaW_left" | "__ankaW_by_shifts" => (x as i128).rotate_left(n) as u128,
                    "__ankaW_right" => x.rotate_right(n),
                    _ => x.rotate_left(n).rotate_right(1),
                };
                let (mut c, mut f) = machine(
                    &linked.bytes,
                    linked.code_size as usize,
                    x as u64,
                    (x >> 64) as u64,
                );
                c.r[7] = u64::from(n);
                for _ in 0..512 {
                    assert!(matches!(c.step(&mut f), StepResult::Continue));
                    if c.pc == stop {
                        break;
                    }
                }
                assert_eq!(c.pc, stop);
                assert!(c.return_stack.is_empty());
                let got = u128::from(c.r[0]) | (u128::from(c.r[1]) << 64);
                assert_eq!(got, expected, "{name} {x:#x} {n}");
            }
        }
    }
}

#[test]
fn link_rs031_wide_arithmetic() {
    let modules = named_objects("wide");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, words) in [
        ("__ankaPi64_u8_product64", 2),
        ("__ankaW_sum128", 4),
        ("__ankaW_difference128", 4),
        ("__ankaW_tuple_value", 4),
        ("__ankaW_product128", 4),
        ("__ankaW_checked_value", 4),
        ("__ankaW_consume", 3),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.mov(0, 8);
        a.mov(1, 9);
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
            &vec![1; words],
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), modules[name].as_slice()];
        match name {
            "__ankaW_checked_value" => parts.push(&modules["__ankaOpt128_checked128"]),
            "__ankaW_tuple_value" => {
                parts.push(&modules["__ankaOpt128_checked_tuple"]);
                parts.push(&modules["__ankaOverflow128_overflow128"]);
            }
            "__ankaW_consume" => {
                parts.push(&modules["__ankaOpt128_relay_option"]);
                parts.push(&modules["__ankaOpt128_optional"]);
            }
            _ => {}
        }
        let linked = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y, z, w| {
            let (mut c, mut f) = machine(&linked.bytes, linked.code_size as usize, x, y);
            c.r[2] = z;
            c.r[3] = w;
            for _ in 0..512 {
                assert!(matches!(c.step(&mut f), StepResult::Continue));
                if c.pc == stop {
                    assert!(c.return_stack.is_empty());
                    return (c.r[0], c.r[1]);
                }
            }
            panic!("failed to return from {name}");
        };
        if words == 2 {
            let values = [
                i64::MIN,
                i64::MIN + 1,
                -(1 << 32),
                -3037000500,
                -2,
                -1,
                0,
                1,
                2,
                3037000499,
                3037000500,
                (1 << 32) - 1,
                1 << 32,
                i64::MAX,
            ];
            for x in values {
                for y in values {
                    let (lo, overflow) = x.overflowing_mul(y);
                    assert_eq!(
                        run(x as u64, y as u64, 0, 0),
                        (lo as u64, u64::from(overflow)),
                        "{x} * {y}"
                    );
                }
            }
        } else {
            let values = [
                0,
                1,
                1 << 63,
                u64::MAX as u128,
                1 << 64,
                (1 << 64) + 1,
                1 << 127,
                i128::MAX as u128,
                u128::MAX,
                0xdead_beef_8000_0001_1234_5678_9abc_def0,
            ];
            for x in values {
                if words == 3 {
                    for present in [false, true] {
                        let expected = if present { x } else { 17 };
                        assert_eq!(
                            run(x as u64, (x >> 64) as u64, u64::from(present), 0),
                            (expected as u64, (expected >> 64) as u64)
                        );
                    }
                    continue;
                }
                for y in values {
                    let expected = match name {
                        "__ankaW_product128" => x.wrapping_mul(y),
                        "__ankaW_difference128" => x.wrapping_sub(y),
                        "__ankaW_checked_value" | "__ankaW_tuple_value" => {
                            (x as i128).checked_add(y as i128).unwrap_or(17) as u128
                        }
                        _ => x.wrapping_add(y),
                    };
                    assert_eq!(
                        run(x as u64, (x >> 64) as u64, y as u64, (y >> 64) as u64),
                        (expected as u64, (expected >> 64) as u64),
                        "{name} {x} {y}"
                    );
                }
            }
        }
    }
}

#[test]
fn link_rs031_wide_result_bounds() {
    let modules = named_objects("wide");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaOpt128_optional";
    let opt = &modules[name];
    let abi = AomModule::parse(opt).unwrap();
    assert_eq!(abi.symbols[0].parameter_types, [1001, 1, 1, 1]);
    assert_eq!(abi.symbols[0].return_type, 3);
    for tagged in [true, false] {
        let mut a = Asm64::new();
        a.pframe(0);
        // Isolate a short tagged local from a full buffer with a lost tag.
        a.plocal(0, if tagged { 0 } else { 2 });
        if !tagged {
            a.movi(0, 0);
        }
        a.movi(2, 1);
        a.movi(3, 2);
        a.movi(4, 1);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let mut main = typed_module(
            &a.to_bytes(),
            &Frame::call(1, 1, 1).unwrap(),
            "main",
            &[(name, site)],
            &[],
            &[1001, 1, 1, 1],
        )
        .unwrap();
        let at = AomModule::parse(&main).unwrap().header.symbol_offset as usize + 192 + 112;
        main[at] = 3;
        let linked = ankald_bridge::link_modules(&linker, &[&main, opt]).unwrap();
        assert_eq!(
            execute_words(&linked.bytes, linked.code_size as usize, 0, 0, stop),
            Err(0x27)
        );
    }
}

#[test]
fn link_rs031_wide_multiply() {
    let objects = named_objects("wide");
    let linker = ankald_bridge::bootstrap().unwrap();
    for signed in [true, false] {
        let name = if signed {
            "__ankaOverflow128_signed_product"
        } else {
            "__ankaOverflow128_unsigned_product"
        };
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.mov(2, 8);
        a.mov(3, 9);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(8, 2);
        for r in 0..3 {
            a.movi(12, 8 * i32::from(r));
            a.padd(10, 8, 12);
            a.pread(r, 10, if r == 2 { 1 } else { 8 });
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let mut main = typed_module(
            &a.to_bytes(),
            &Frame::call(1, 1, 1).unwrap(),
            "main",
            &[(name, site)],
            &[],
            &[1001, 1, 1, 1, 1],
        )
        .unwrap();
        let at = AomModule::parse(&main).unwrap().header.symbol_offset as usize + 192 + 112;
        main[at] = 3;
        let image = ankald_bridge::link_modules(&linker, &[&main, &objects[name]]).unwrap();
        let inputs = [
            0,
            1,
            2,
            3,
            (1 << 63) - 1,
            1 << 63,
            u64::MAX as u128,
            1 << 64,
            (1 << 64) + 1,
            i128::MAX as u128,
            1 << 127,
            (1 << 127) + 1,
            u128::MAX - 1,
            u128::MAX,
            0xdead_beef_8000_0001_1234_5678_9abc_def0,
        ];
        for x in inputs {
            for y in inputs {
                let expected = if signed {
                    let (v, o) = (x as i128).overflowing_mul(y as i128);
                    (v as u128, o)
                } else {
                    x.overflowing_mul(y)
                };
                let (mut c, mut f) = machine(
                    &image.bytes,
                    image.code_size as usize,
                    x as u64,
                    (x >> 64) as u64,
                );
                c.r[4] = y as u64;
                c.r[5] = (y >> 64) as u64;
                for _ in 0..1024 {
                    assert!(matches!(c.step(&mut f), StepResult::Continue));
                    if c.pc == stop {
                        break;
                    }
                }
                assert_eq!(c.pc, stop);
                assert!(c.return_stack.is_empty());
                assert_eq!(
                    (u128::from(c.r[0]) | (u128::from(c.r[1]) << 64), c.r[2]),
                    (expected.0, u64::from(expected.1)),
                    "{name} {x:#x} * {y:#x}"
                );
            }
        }
    }
}

#[test]
fn link_rs031_wide_zero_counts() {
    let objects = named_objects("wide");
    let linker = ankald_bridge::bootstrap().unwrap();
    for op in ["lead", "trail"] {
        for bits in [8u32, 16, 32, 64, 128] {
            let name = format!("{op}{bits}");
            let mut a = Asm64::new();
            a.pframe(0);
            a.mov(0, 8);
            if bits == 128 {
                a.mov(1, 9);
            }
            let site = a.here() as u64 * 4;
            a.call(0);
            a.punframe();
            let stop = a.here() as u64 * 4;
            a.ret();
            let tags: &[u64] = if bits == 128 { &[1, 1] } else { &[1] };
            let main = typed_module(
                &a.to_bytes(),
                &Frame::independent(),
                "main",
                &[(&name, site)],
                &[],
                tags,
            )
            .unwrap();
            let image = ankald_bridge::link_modules(&linker, &[&main, &objects[&name]]).unwrap();
            let check = |x: u128| {
                let got = execute_words(
                    &image.bytes,
                    image.code_size as usize,
                    x as u64,
                    (x >> 64) as u64,
                    stop,
                );
                assert_eq!(
                    got,
                    Ok(u64::from(if op == "lead" {
                        x.leading_zeros() - (128 - bits)
                    } else {
                        x.trailing_zeros().min(bits)
                    })),
                    "{name} {x:#x}"
                );
            };
            if bits == 8 {
                for x in 0..=255 {
                    check(x);
                }
            } else {
                check(0);
                for bit in 0..bits {
                    check(1 << bit);
                    let mask = u128::MAX >> (128 - bits);
                    check(if op == "lead" {
                        u128::MAX >> (127 - bit)
                    } else {
                        mask & (u128::MAX << bit)
                    });
                }
            }
        }
    }
}

#[test]
fn link_rs031_wide_cast() {
    let objects = named_objects("unoptimized");
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.mov(0, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[("relay", site)],
        &[],
        &[1],
    )
    .unwrap();
    let wrap = &objects["wrap"];
    let callee = AomModule::parse(wrap).unwrap();
    let bytes = &objects[&callee.symbols[1].name];
    let image =
        ankald_bridge::link_modules(&linker, &[&main, &objects["relay"], wrap, bytes]).unwrap();
    for x in [0, 1, u64::MAX, 0x0123_4567_89ab_cdef, 1 << 63]
        .into_iter()
        .chain((0..64).map(|i| 1u64 << i))
    {
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, x, 0, stop),
            Ok(x)
        );
    }
}

fn check_conversion(name: &str, object: &[u8]) {
    // Baseline Anka64 has no FP unit. No conversion may rely on
    // an imported helper, a host trap, or an optional opcode.
    let module = AomModule::parse(object).unwrap();
    assert_eq!(module.symbols.len(), 1, "unexpected import in {name}");
    assert!(module.relocations.is_empty());
    for word in module.code.chunks_exact(4) {
        let insn = anka::anka64::isa::decode(u32::from_le_bytes(word.try_into().unwrap()));
        assert!(
            matches!(
                insn.desc.name,
                "add"
                    | "sub"
                    | "and"
                    | "or"
                    | "shl"
                    | "shr"
                    | "asr"
                    | "cmp"
                    | "mov"
                    | "addi"
                    | "subi"
                    | "cmpi"
                    | "movi"
                    | "pread"
                    | "pwrite"
                    | "pframe"
                    | "plocal"
                    | "punframe"
                    | "b"
                    | "ret"
            ),
            "{name}: {}",
            insn.desc.name
        );
    }
}

fn numeric_caller(
    linker: &[u8],
    objects: &std::collections::BTreeMap<String, Vec<u8>>,
    name: &str,
    pair: bool,
) -> impl Fn(u128) -> u128 {
    let mut a = Asm64::new();
    a.pframe(0);
    a.mov(0, 8);
    if pair {
        a.mov(1, 9);
    }
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let tags: &[u64] = if pair { &[1, 1] } else { &[1] };
    let main = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[(name, site)],
        &[],
        tags,
    )
    .unwrap();
    let target = &objects[name];
    let module = AomModule::parse(target).unwrap();
    let mut parts = vec![main.as_slice(), target.as_slice()];
    for sym in &module.symbols[1..] {
        parts.push(&objects[&sym.name]);
    }
    let image = ankald_bridge::link_modules(linker, &parts).unwrap();
    let capture = Replay::new(name, &image);
    let wide = name.starts_with("__ankaW_") || name.starts_with("__ankaP");
    move |x: u128| {
        let (mut c, mut f) = machine(
            &image.bytes,
            image.code_size as usize,
            x as u64,
            (x >> 64) as u64,
        );
        let initial = c.r[..10].try_into().unwrap();
        let mut path = 0u64;
        for step_count in 1..1024 {
            path = path.rotate_left(7) ^ c.pc;
            assert!(matches!(c.step(&mut f), StepResult::Continue));
            if c.pc == stop {
                capture.record(&initial, &c, step_count, path, if wide { 2 } else { 1 });
                assert!(c.return_stack.is_empty());
                return u128::from(c.r[0]) | (u128::from(c.r[1]) << 64);
            }
        }
        panic!("numeric call did not return")
    }
}

#[test]
fn link_rs031_fp05() {
    let objects = named_objects("fp05");
    let linker = ankald_bridge::bootstrap().unwrap();
    let root = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap()).join("fp05");
    let reference = fs::read_to_string(root.join("reference.txt")).unwrap();
    let mut cases = std::collections::BTreeMap::<_, Vec<_>>::new();
    for line in reference.lines() {
        let mut fields = line.split_whitespace();
        let name = fields.next().unwrap();
        let x = u128::from_str_radix(fields.next().unwrap(), 16).unwrap();
        let want = u128::from_str_radix(fields.next().unwrap(), 16).unwrap();
        cases.entry(name).or_default().push((x, want));
    }
    assert_eq!(objects.len(), 60);
    assert_eq!(cases.len(), 60);
    let mut count = 0;
    for (name, rows) in cases {
        let (src, dst) = name.split_once("_to_").unwrap();
        let wide = dst.ends_with("128");
        let symbol = if wide {
            format!("__ankaW_{name}")
        } else {
            name.to_owned()
        };
        check_conversion(name, &objects[&symbol]);
        let run = numeric_caller(&linker, &objects, &symbol, src == "f128");
        let mask = if wide { u128::MAX } else { u64::MAX as u128 };
        for (x, want) in rows {
            let got = run(x) & mask;
            assert_eq!(
                got, want,
                "{name}({x:#x}) gave {got:#x}, expected {want:#x}"
            );
            count += 1;
        }
    }
    let sweep = std::env::var("ANKA_FP05_ALL_HALF").as_deref() == Ok("1");
    assert_eq!(count, if sweep { 996_090 } else { 15_900 });
}

#[test]
fn link_rs031_numeric() {
    let objects = named_objects("numeric");
    let linker = ankald_bridge::bootstrap().unwrap();
    let root = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap()).join("numeric");
    let reference = fs::read_to_string(root.join("reference.txt")).unwrap();
    let link = |name: &str, pair: bool| numeric_caller(&linker, &objects, name, pair);
    for kind in ["i", "u"] {
        for width in ["8", "16", "32", "64", "128", "size"] {
            let ty = format!("{kind}{width}");
            let wide = width == "128";
            let cases: Vec<_> = reference
                .lines()
                .filter_map(|line| {
                    let mut words = line.split_whitespace();
                    (words.next() == Some(ty.as_str())).then(|| {
                        words
                            .map(|s| s.parse::<u128>().unwrap())
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            assert!(!cases.is_empty());
            for (column, op) in ["via", "h", "s", "d", "q"].iter().enumerate() {
                let two = *op == "q" || (*op == "via" && wide);
                let prefix = if two { "__ankaW_" } else { "" };
                let name = format!("{prefix}{op}{ty}");
                if column != 0 {
                    check_conversion(&name, &objects[&name]);
                }
                let run = link(&name, wide);
                let mask = if two { u128::MAX } else { u64::MAX as u128 };
                for row in &cases {
                    let x = row[0];
                    let expected = if column == 0 && x == 0 {
                        17
                    } else {
                        row[column]
                    };
                    assert_eq!(run(x) & mask, expected & mask, "{name} {x:#x}");
                }
            }
        }
    }
    for (width, negzero, inf) in [
        (16, 1u128 << 15, 0x7c00u128),
        (32, 1 << 31, 0x7f800000),
        (64, 1 << 63, 0x7ff0000000000000),
        (128, 1 << 127, 0x7fff_u128 << 112),
    ] {
        let name = format!("{}relay{width}", if width == 128 { "__ankaW_" } else { "" });
        let run = link(&name, width == 128);
        for x in [0, negzero, 1, inf, inf | negzero, inf | 123, inf - 1] {
            let got = run(x);
            assert_eq!(
                if width == 128 {
                    got
                } else {
                    got & u64::MAX as u128
                },
                x,
                "{name}"
            );
        }
    }
    let mixed = link("__ankaPf64_f32_swap", true);
    let x = 0x7fc01234u128;
    let y = 0x8000000000000000u128;
    assert_eq!(mixed(x | (y << 64)), y | (x << 64));
}

#[test]
fn link_rs031_fp02() {
    let objects = named_objects("fp02");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (width, fraction, inf) in [
        (16, 10, 0x7c00u128),
        (32, 23, 0x7f800000),
        (64, 52, 0x7ff0000000000000),
        (128, 112, 0x7fff_u128 << 112),
    ] {
        let sign = 1u128 << (width - 1);
        let normal = 1u128 << fraction;
        // Increasing magnitude, then signaling and quiet NaNs. Use the
        // position as the oracle so the test never executes host FP.
        let magnitudes = [
            0,
            1,
            normal - 1,
            normal,
            normal + 1,
            inf - 1,
            inf,
            inf + 1,
            inf + (normal >> 1) + 7,
        ];
        let mut cases = vec![];
        for (i, m) in magnitudes.into_iter().enumerate() {
            for negative in [false, true] {
                let x = if negative { sign | m } else { m };
                let rank = (i <= 6).then_some(if negative { -(i as i32) } else { i as i32 });
                let category = match i {
                    0 => 4,
                    1 | 2 => 4 | 16,
                    3..=5 => 4 | 8,
                    6 => 2,
                    _ => 1,
                };
                cases.push((x, rank, category | if negative { 32u128 } else { 64 }));
            }
        }
        for op in [
            "neg", "abs", "copy", "cmp", "class", "bits", "from", "category",
        ] {
            let wide = width == 128;
            let pair_result = wide && !matches!(op, "cmp" | "class" | "category");
            let prefix = if pair_result { "__ankaW_" } else { "" };
            let name = format!("{prefix}{op}{width}");
            let target = &objects[&name];
            let module = AomModule::parse(target).unwrap();
            assert_eq!(module.symbols.len(), 1, "unexpected import in {name}");
            let binary = matches!(op, "cmp" | "copy");
            let lanes = (1 + usize::from(binary)) * (1 + usize::from(wide));
            let mut a = Asm64::new();
            a.pframe(0);
            let site = a.here() as u64 * 4;
            a.call(0);
            a.punframe();
            let stop = a.here() as u64 * 4;
            a.ret();
            let main = typed_module(
                &a.to_bytes(),
                &Frame::independent(),
                "main",
                &[(&name, site)],
                &[],
                &[1; 4][..lanes],
            )
            .unwrap();
            let image = ankald_bridge::link_modules(&linker, &[&main, target]).unwrap();
            let capture = Replay::new(&name, &image);
            // Check every binary16 payload for both classification paths.
            let exhaustive = width == 16 && matches!(op, "class" | "category");
            let extra = (0..if exhaustive { 65536u128 } else { 0 }).map(|x| {
                let flags = match x & 0x7fff {
                    0 => 4,
                    1..=0x03ff => 4 | 16,
                    0x0400..=0x7bff => 4 | 8,
                    0x7c00 => 2,
                    _ => 1,
                };
                (x, None, flags | if x < 0x8000 { 64u128 } else { 32 })
            });
            for (x, rx, class) in cases.iter().copied().chain(extra) {
                for &(y, ry, _) in &cases {
                    let expected = match op {
                        "neg" => x ^ sign,
                        "abs" => x & !sign,
                        "copy" => (x & !sign) | (y & sign),
                        "bits" | "from" => x,
                        "category" => match class & 31 {
                            4 => 1,
                            20 => 2,
                            12 => 3,
                            2 => 4,
                            1 => 5,
                            _ => unreachable!(),
                        },
                        "class" => class,
                        "cmp" => match rx.zip(ry).map(|(l, r)| l.cmp(&r)) {
                            None => 2,
                            Some(std::cmp::Ordering::Equal) => 1 | 8 | 32,
                            Some(std::cmp::Ordering::Less) => 2 | 4 | 8,
                            Some(std::cmp::Ordering::Greater) => 2 | 16 | 32,
                        },
                        _ => unreachable!(),
                    };
                    let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
                    c.r[0] = x as u64;
                    if wide {
                        c.r[1] = (x >> 64) as u64;
                        c.r[2] = y as u64;
                        c.r[3] = (y >> 64) as u64;
                    } else {
                        c.r[1] = y as u64;
                    }
                    let initial = c.r[..10].try_into().unwrap();
                    let mut path = 0u64;
                    for step_count in 1..4096 {
                        path = path.rotate_left(7) ^ c.pc;
                        assert!(
                            matches!(c.step(&mut f), StepResult::Continue),
                            "{name} at {}",
                            c.pc
                        );
                        if c.pc == stop {
                            capture.record(
                                &initial,
                                &c,
                                step_count,
                                path,
                                if pair_result { 2 } else { 1 },
                            );
                            break;
                        }
                    }
                    assert_eq!(c.pc, stop, "{name}");
                    assert!(c.return_stack.is_empty());
                    let mut actual = u128::from(c.r[0]);
                    if pair_result {
                        actual |= u128::from(c.r[1]) << 64;
                    }
                    assert_eq!(actual, expected, "{name}({x:#x}, {y:#x})");
                    if !binary {
                        break;
                    }
                }
            }
        }
    }
}
#[test]
fn link_rs031_fp03() {
    let objects = named_objects("fp03");
    let defs = named_objects("fp03_defs");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (width, mode, tag) in [
        (16, "hf", 16),
        (32, "sf", 17),
        (64, "df", 18),
        (128, "tf", 19),
    ] {
        let (name, symbol) = match width {
            16 => ("fused16", "fmaf16"),
            32 => ("fused32", "fmaf"),
            64 => ("fused64", "fma"),
            128 => ("__ankaW_fused128", "fmaf128"),
            _ => unreachable!(),
        };
        let fused = AomModule::parse(&objects[name]).unwrap();
        assert_eq!(fused.symbols.len(), 2);
        assert_eq!(fused.relocations.len(), 1);
        let import = &fused.symbols[1];
        assert_eq!(import.name, symbol);
        assert_eq!(import.parameter_types, [tag; 3]);
        assert_eq!(import.return_type, tag);
        for op in ["add", "sub", "mul", "div"] {
            let prefix = if width == 128 { "__ankaW_" } else { "" };
            let module = AomModule::parse(&objects[&format!("{prefix}{op}{width}")]).unwrap();
            assert_eq!(module.symbols.len(), 2);
            let import = &module.symbols[1];
            assert_eq!(import.name, format!("__{op}{mode}3"));
            assert_eq!(import.parameter_types, [tag, tag]);
            assert_eq!(import.return_type, tag);
            assert_eq!(module.relocations.len(), 1);
        }
    }
    let forward = AomModule::parse(&objects["forward"]).unwrap();
    for s in &forward.symbols {
        assert_eq!(s.return_type, 19);
        assert_eq!(s.parameter_types, [17, 19, 1007, 16]);
    }
    assert_eq!(
        anka::anka64::aom::soft_float_registers(19, &[17, 19, 1007, 16]).unwrap(),
        [0, 1, 4, 6]
    );
    let captures = std::cell::RefCell::new(std::collections::BTreeMap::new());
    let run = |name: &str, callee: &str, words: &[u64]| {
        let mut a = Asm64::new();
        a.pframe(0);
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
            &vec![1; words.len()],
        )
        .unwrap();
        let caller = &objects[name];
        let def = &defs[callee];
        let link = |d: &[u8]| ankald_bridge::link_modules(&linker, &[&main, caller, d]);
        let image = link(def).unwrap();
        assert!(ankald_bridge::link_modules(&linker, &[&main, caller]).is_err());
        let h = AomModule::parse(def).unwrap().header;
        for index in [112, 128] {
            let mut wrong = def.clone();
            let at = h.symbol_offset as usize + index;
            wrong[at..at + 8].copy_from_slice(&18u64.to_le_bytes());
            AomModule::parse(&wrong).unwrap();
            assert!(link(&wrong).is_err());
        }
        if callee == "__addtf3" {
            // Same number of physical words. One logical f128 has been
            // substituted with two f64s in the definition.
            let mut split = def.clone();
            let at = h.symbol_offset as usize + 120;
            for (i, word) in [3u64, 18, 18, 19].iter().enumerate() {
                split[at + i * 8..at + i * 8 + 8].copy_from_slice(&word.to_le_bytes());
            }
            AomModule::parse(&split).unwrap();
            assert!(link(&split).is_err());
        }
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
        c.r[..words.len()].copy_from_slice(words);
        let initial = c.r[..10].try_into().unwrap();
        let mut path = 0u64;
        for step_count in 1..512 {
            path = path.rotate_left(7) ^ c.pc;
            assert!(
                matches!(c.step(&mut f), StepResult::Continue),
                "{name} at {}",
                c.pc
            );
            if c.pc == stop {
                assert!(c.return_stack.is_empty());
                // The two mixed-call inputs are linked separately.
                let mut captures = captures.borrow_mut();
                let (bytes, capture) = captures.entry(name.to_owned()).or_insert_with(|| {
                    (
                        image.bytes.clone(),
                        Replay::new(&format!("fp03_{name}"), &image),
                    )
                });
                assert_eq!(bytes, &image.bytes);
                capture.record(
                    &initial,
                    &c,
                    step_count,
                    path,
                    if name.starts_with("__ankaW_") { 2 } else { 1 },
                );
                return [c.r[0], c.r[1]];
            }
        }
        panic!("foreign call failed to return");
    };
    let x = [0xabcdefff11112222, 0xffff800000000001];
    let y = [0x777788889999aaaa, 0x123456789abcdef0];
    assert_eq!(
        run("__ankaW_add128", "__addtf3", &[x[0], x[1], y[0], y[1]]),
        y
    );
    assert_eq!(
        run("add32", "__addsf3", &[0xff800007, 0x80000000])[0],
        0xff800007
    );
    for flag in [0, 1] {
        assert_eq!(
            run(
                "__ankaW_mixed_call",
                "fp_pick",
                &[0x80000000, x[0], x[1], flag, y[0], y[1]]
            ),
            if flag == 0 { x } else { y }
        );
    }
}

#[test]
fn link_rs031_references() {
    let objects = named_objects("references");
    let linker = ankald_bridge::bootstrap().unwrap();
    assert_eq!(objects.len(), 20);
    for (name, expected) in [
        ("digit", &[1001][..]),
        ("less", &[1001, 1001]),
        ("change", &[1001, 1, 1]),
        ("unicode", &[1, 1001, 1001]),
    ] {
        let obj = AomModule::parse(&objects[name]).unwrap();
        assert_eq!(obj.symbols[0].parameter_types, expected);
    }
    let link = |name: &str, deps: &[&str], args: &[u64], mut a: Asm64| {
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
            args,
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), objects[name].as_slice()];
        parts.extend(deps.iter().map(|&n| objects[n].as_slice()));
        (ankald_bridge::link_modules(&linker, &parts).unwrap(), stop)
    };
    let execute =
        |name: &str, image: &super::AnkaldLinkedImage, stop: u64, rows: &[([u64; 4], [u64; 2])]| {
            for &(input, want) in rows {
                let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
                c.r[..4].copy_from_slice(&input);
                for _ in 0..2048 {
                    assert!(
                        matches!(c.step(&mut f), StepResult::Continue),
                        "{name} at {}",
                        c.pc
                    );
                    if c.pc == stop {
                        break;
                    }
                }
                assert_eq!(c.pc, stop);
                assert!(c.return_stack.is_empty());
                let words = if name.starts_with("__ankaW_") { 2 } else { 1 };
                assert_eq!(&c.r[..words], &want[..words], "{name} {input:x?}");
            }
        };
    let run = |name: &str, deps: &[&str], n: usize, rows: &[([u64; 4], [u64; 2])]| {
        let mut a = Asm64::new();
        a.pframe(0);
        let (image, stop) = link(name, deps, &vec![1; n], a);
        execute(name, &image, stop, rows);
    };
    let all = |test: fn(u8) -> bool| {
        (0..=255u8)
            .map(|v| ([v as u64, 0, 0, 0], [test(v) as u64, 0]))
            .collect::<Vec<_>>()
    };
    run("byte", &["digit"], 1, &all(|v| v.is_ascii_digit()));
    run(
        "control_byte",
        &["control"],
        1,
        &all(|v| v.is_ascii_control()),
    );
    run(
        "compare",
        &["less"],
        2,
        &[([0xffff, 1, 0, 0], [0, 0]), ([1, 0x100, 0, 0], [1, 0])],
    );
    run(
        "__ankaW_swap",
        &["change"],
        4,
        &[(
            [1, 2, 0x8899aabbccddeeff, 0xffff01234567890a],
            [0x8899aabbccddeeff, 0xffff01234567890a],
        )],
    );
    let chars = [
        ([0x1f980, 0x10ffff, 1, 0], [0x1f980, 0]),
        ([0xe9, 0x10ffff, 0, 0], [0x10ffff, 0]),
    ];
    run("letter", &["unicode", "echo"], 3, &chars);
    run("pick", &["select"], 3, &chars);
    // Initialize exactly the referent size. A widened load must fault.
    for (name, width, lo, hi, expected) in [
        ("truth", 1, 1, 0, 1),
        ("sign", 1, 0x80, 0, 0xffffffffffffff80),
        ("half", 2, 0xfe01, 0, 0xfe01),
        ("single", 4, 0x80000000, 0, 0x80000000),
        ("double", 8, 0x7ff0000000000042, 0, 0x7ff0000000000042),
        ("__ankaW_quad", 16, 0x42, 0xffff800000000000, 0x42),
        ("__ankaW_wide", 16, 0x4321, 0x8000000000000000, 0x4321),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 0);
        a.pwrite(2, 0, width.min(8));
        if width == 16 {
            a.movi(12, 8);
            a.padd(4, 0, 12);
            a.pwrite(3, 4, 8);
        }
        let (image, stop) = link(name, &[], &[1001], a);
        execute(name, &image, stop, &[([0, 0, lo, hi], [expected, hi])]);
    }
    // A raw integer or a short span cannot authorize a scalar read.
    for tagged in [false, true] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 0);
        if tagged {
            a.movi(2, 15);
            a.padd(0, 0, 2);
        } else {
            a.movi(0, 0);
        }
        let (image, stop) = link("double", &[], &[1001], a);
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
        let mut rejected = false;
        for _ in 0..64 {
            let pc = c.pc;
            if let StepResult::Fault(_) = c.step(&mut f) {
                assert_eq!(
                    u32::from_le_bytes(
                        image.bytes[pc as usize..pc as usize + 4]
                            .try_into()
                            .unwrap()
                    ) >> 26,
                    39
                );
                rejected = true;
                break;
            }
            assert_ne!(c.pc, stop);
        }
        assert!(rejected);
    }
}

#[test]
fn link_rs031_widths() {
    let modules = named_objects("widths");
    let linker = ankald_bridge::bootstrap().unwrap();
    assert_eq!(modules.len(), 20);
    let run = |name: &str, deps: &[&str], lanes: usize, rows: &[(Vec<u64>, Vec<u64>)]| {
        let mut a = Asm64::new();
        a.pframe(0);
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
            &vec![1; lanes],
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), modules[name].as_slice()];
        parts.extend(deps.iter().map(|&n| modules[n].as_slice()));
        let image =
            ankald_bridge::link_modules(&linker, &parts).unwrap_or_else(|e| panic!("{name}: {e}"));
        let capture = Replay::new(&format!("widths-{name}"), &image);
        for (args, expected) in rows {
            assert_eq!(args.len(), lanes);
            let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
            c.r[..lanes].copy_from_slice(args);
            let initial = c.r[..10].try_into().unwrap();
            let mut path = 0u64;
            for steps in 1..=2048 {
                path = path.rotate_left(7) ^ c.pc;
                let pc = c.pc;
                let step = c.step(&mut f);
                assert!(matches!(step, StepResult::Continue), "{name} {pc} {step:?}");
                if c.pc == stop {
                    capture.record(&initial, &c, steps, path, expected.len());
                    break;
                }
            }
            assert_eq!(c.pc, stop);
            assert!(c.return_stack.is_empty());
            assert_eq!(&c.r[..expected.len()], expected, "{name} {args:x?}");
        }
    };
    for bits in [8, 16, 32, 64, 128] {
        for signed in [false, true] {
            let name = format!(
                "{}{}{bits}",
                if bits == 128 { "__ankaW_" } else { "" },
                if signed { "signed" } else { "swap" }
            );
            let words = |x: u128| {
                if bits == 128 {
                    return vec![x as u64, (x >> 64) as u64];
                }
                let value = x << (128 - bits);
                vec![if signed {
                    ((value as i128) >> (128 - bits)) as u64
                } else {
                    (value >> (128 - bits)) as u64
                }]
            };
            let mut rows = vec![];
            for x in (0..bits).map(|i| 1u128 << i).chain([
                0,
                u128::MAX,
                0x0123456789abcdeffedcba9876543210,
            ]) {
                rows.push((words(x), words(x.swap_bytes() >> (128 - bits))));
            }
            run(&name, &[], if bits == 128 { 2 } else { 1 }, &rows);
        }
    }
    run(
        "signed_mode",
        &["direction"],
        1,
        &[
            (vec![(-7i64) as u64], vec![(-7i64) as u64]),
            (vec![300], vec![300]),
        ],
    );
    for (name, payload) in [
        ("__ankaPf16_u8_half", 0x8000),
        ("__ankaPf32_u8_single", 0x7f800001),
        ("__ankaPf64_u8_double", 0xfff8000000001234),
    ] {
        run(name, &[], 2, &[(vec![payload, 0xa5], vec![payload, 0xa5])]);
    }
    let x = [0x123456789abcdef0, 0xffff800000000001];
    let y = [0, 1 << 63];
    let z = [1, 0];
    run(
        "__ankaF128Status_quad",
        &[],
        3,
        &[(vec![x[0], x[1], 0xa5], vec![x[0], x[1], 0xa5])],
    );
    let mut rows = vec![];
    let mut payloads = vec![];
    let mut flags = vec![];
    for (mode, want) in [x, y, z, z].into_iter().enumerate() {
        let input = vec![x[0], x[1], y[0], y[1], z[0], z[1], mode as u64];
        rows.push((input.clone(), vec![want[0], want[1], mode as u64]));
        payloads.push((input.clone(), want.to_vec()));
        flags.push((input, vec![mode as u64]));
    }
    let choose = "__ankaF128Status_choose";
    let relay = "__ankaF128Status_relay";
    run(relay, &[choose], 7, &rows);
    run("__ankaW_extract", &[relay, choose], 7, &payloads);
    run("flags", &[relay, choose], 7, &flags);
}

#[test]
fn link_rs031_aggregate() {
    let modules = named_objects("aggregate");
    assert_eq!(modules.len(), 10);
    let run = linked_scalar_runner(&modules);
    run("two", &[], 1, &[(vec![0x1234], vec![0x3412])]);
    run(
        "__ankaW_roundtrip",
        &["__ankaAggregate16_out16", "__ankaW_sixteen"],
        2,
        &[(
            vec![0x1234, 0xabcd],
            vec![0xabcdu64.swap_bytes(), 0x1234u64.swap_bytes()],
        )],
    );
    run(
        "__ankaW_take",
        &["__ankaAggregate32_triple"],
        4,
        &[
            (vec![5, 11, 0xffff_fffd, 1], vec![0xffff_fff9, 11]),
            (vec![7, 21, 12, 0], vec![11, 21]),
        ],
    );
    run(
        "tuple",
        &["__ankaAggregate24_identity"],
        3,
        &[(vec![1, 4, 32], vec![37])],
    );
    run(
        "__ankaW_low",
        &["__ankaAggregate32_halves"],
        4,
        &[(vec![1, 2, 3, 4], vec![3, 4])],
    );
}

fn linked_scalar_runner(
    modules: &std::collections::BTreeMap<String, Vec<u8>>,
) -> impl Fn(&str, &[&str], usize, &[(Vec<u64>, Vec<u64>)]) + '_ {
    let linker = ankald_bridge::bootstrap().unwrap();
    move |name: &str, deps: &[&str], lanes: usize, rows: &[(Vec<u64>, Vec<u64>)]| {
        let mut a = Asm64::new();
        a.pframe(0);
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
            &vec![1; lanes],
        )
        .unwrap();
        let main = if AomModule::parse(&modules[name])
            .unwrap()
            .interface
            .is_empty()
        {
            main
        } else {
            super::rs02::tc144(main).unwrap()
        };
        let mut parts = vec![main.as_slice(), modules[name].as_slice()];
        parts.extend(deps.iter().map(|&n| modules[n].as_slice()));
        let image =
            ankald_bridge::link_modules(&linker, &parts).unwrap_or_else(|e| panic!("{name}: {e}"));
        for (args, expected) in rows {
            assert_eq!(args.len(), lanes);
            let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
            c.r[..lanes].copy_from_slice(args);
            for _ in 1..=8192 {
                let pc = c.pc;
                let step = c.step(&mut f);
                assert!(matches!(step, StepResult::Continue), "{name} {pc} {step:?}");
                ankald_bridge::service_literal(&mut c, &f);
                if c.pc == stop {
                    break;
                }
            }
            assert_eq!(c.pc, stop);
            assert!(c.return_stack.is_empty());
            assert_eq!(&c.r[..expected.len()], expected, "{name} {args:x?}");
        }
    }
}
#[test]
fn link_rs031_merge() {
    let modules = named_objects("merge");
    let run = linked_scalar_runner(&modules);
    run(
        "update",
        &["change"],
        2,
        &[(vec![0x81, 1], vec![0x85]), (vec![0xff, 0], vec![0xfb])],
    );
    run(
        "__ankaPu64_u64_countdown",
        &[],
        2,
        &[(vec![5, 2], vec![0]), (vec![4, 8], vec![1, 8])],
    );
    let power = modules.keys().find(|s| s.ends_with("checked_pow")).unwrap();
    run(
        "__ankaPu64_u64_power",
        &[power],
        2,
        &[
            (vec![7, 0], vec![1, 1]),
            (vec![3, 5], vec![1, 243]),
            (vec![2, 63], vec![1, 1 << 63]),
            (vec![u64::MAX, 3], vec![0]),
            (vec![1 << 32, 2], vec![0]),
        ],
    );
}

#[test]
fn link_rs031_packet() {
    let modules = named_objects("packet");
    let run = linked_scalar_runner(&modules);
    run("caller", &["ten"], 2, &[(vec![0x100, 0x20], vec![0x128])]);
    run(
        "__ankaW_halves",
        &["__ankaAggregate32_pair"],
        4,
        &[(vec![10, 20, 30, 40], vec![10 ^ 30 ^ 3, 20 ^ 40])],
    );
    run(
        "borrow",
        &["tagged"],
        2,
        &[(vec![0x100, 0x20], vec![0x128])],
    );
    run(
        "__ankaW_across",
        &["__ankaW_split"],
        2,
        &[(vec![0x125, 0x856], vec![0x125 ^ 15, 0x856])],
    );
    run("literal_len", &["length"], 0, &[(vec![], vec![6])]);
}

#[test]
fn link_rs031_packet_ankacc() {
    let stage = anka::anka64::dev_compiler::fp06_stage();
    let compile = |source: &[u8]| anka::anka64::dev_compiler::fp06_compile(&stage, source);
    let c_callee=compile(b"int ten(int a,int b,int c,int d,int e,int f,int g,int h,int i,int j){return a^b^c^d^e^f^g^h^i^j;}\n");
    let c_caller=compile(b"int ten(int a,int b,int c,int d,int e,int f,int g,int h,int i,int j); int caller(int x,int y){return ten(1,2,3,4,5,6,7,8,x,y);}\n");
    for (name, object) in [("ten", c_callee), ("caller", c_caller)] {
        let mut modules = named_objects("packet");
        modules.insert(name.to_owned(), object);
        let run = linked_scalar_runner(&modules);
        run(
            "caller",
            &["ten"],
            2,
            &[
                (vec![0x100, 0x20], vec![0x128]),
                (
                    vec![0x12345678, 0x87654321],
                    vec![0x12345678 ^ 0x87654321 ^ 8],
                ),
            ],
        );
    }
}

#[test]
fn link_rs031_idx() {
    let modules = named_objects("idx");
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut stub = Asm64::new();
    stub.pframe(0);
    stub.trap(0);
    stub.punframe();
    stub.ret();
    let bounds = &AomModule::parse(&modules["indexed"]).unwrap().symbols[1];
    assert!(bounds.is_import());
    assert_eq!(bounds.parameter_types, [1, 1, 1001]);
    let panic = super::typed_calls(
        &stub.to_bytes(),
        &Frame::independent(),
        &bounds.name,
        &[],
        &bounds.parameter_types,
        |_| &[],
        |_| 3,
    )
    .unwrap();
    for name in ["indexed", "raw", "backwards", "second", "forward"] {
        let mut a = Asm64::new();
        a.pframe(0);
        // Fill the whole backing local, including bytes outside the Rust view.
        a.plocal(0, 0);
        for i in 0..16 {
            a.movi(4, i);
            a.padd(6, 0, 4);
            a.movi(5, 128 + i);
            a.pwrite(5, 6, 1);
        }
        a.movi(4, 1);
        a.padd(0, 0, 4);
        a.mov(2, 8);
        a.mov(3, 9);
        let sig: &[u64] = if matches!(name, "second" | "forward") {
            &[1001, 1]
        } else {
            &[1001, 1, 1]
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
            sig,
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), modules[name].as_slice()];
        if name == "indexed" {
            parts.push(&panic);
        }
        if name == "second" {
            parts.push(&modules["__ankaSlice_tail"]);
        }
        if name == "forward" {
            parts.push(&modules["width"]);
        }
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |n, i| execute_words(&image.bytes, image.code_size as usize, n, i, stop);
        for n in [0, 1, 5, 15] {
            for i in [0, 1, 4, 5, 14, 15, 16, u64::MAX] {
                let want = match name {
                    "indexed" if i >= n => Ok(256),
                    "forward" => Ok(n.saturating_sub(1)),
                    "second" => Ok(if n < 2 { 256 } else { 130 }),
                    "backwards" if i > 0 && i <= n => Ok(128 + i),
                    "raw" | "indexed" if i < n => Ok(129 + i),
                    _ => Err(0x2a),
                };
                assert_eq!(run(n, i), want, "{name} length {n} index {i}");
            }
        }
    }
    let public = AomModule::parse(&modules["visible_c"]).unwrap();
    let helper = &public.symbols[1].name;
    assert!(helper.starts_with("__ankaR_") && helper.len() <= 63);
    let mut a = Asm64::new();
    a.pframe(0);
    a.mov(0, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[("visible_c", site)],
        &[],
        |_| &[18],
        |s| if s == "main" { 1 } else { 18 },
    )
    .unwrap();
    let image =
        ankald_bridge::link_modules(&linker, &[&main, &modules["visible_c"], &modules[helper]])
            .unwrap();
    assert_eq!(
        execute_words(
            &image.bytes,
            image.code_size as usize,
            1f64.to_bits(),
            0,
            stop
        ),
        Ok((-1f64).to_bits())
    );
}

#[test]
fn link_rs031_packed() {
    let modules = named_objects("packed");
    let run = linked_scalar_runner(&modules);
    run(
        "pack_result",
        &[],
        2,
        &[
            (vec![0x89abcdef, 0], vec![0x89abcdef00000000]),
            (vec![0xffffffff, 0xfe], vec![0xfe01]),
        ],
    );
    for (name, count) in [("vol_float", 1), ("vol_pair", 2)] {
        let obj = AomModule::parse(&modules[if count == 2 { "vol_inner" } else { name }]).unwrap();
        let deps: Vec<_> = obj
            .symbols
            .iter()
            .filter(|s| s.is_import())
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(deps.len(), count);
        for dep in &deps {
            let helper = AomModule::parse(&modules[*dep]).unwrap();
            let sig = &helper.symbols[0].parameter_types;
            assert!(sig == &[1001, 1001] || sig == &[1001, 1, 1001]);
        }
        if count == 1 {
            run(
                name,
                &deps,
                1,
                &[
                    (vec![0xffc12345], vec![0xffc12345]),
                    (vec![0x80000000], vec![0x80000000]),
                ],
            );
        } else {
            run(
                "vol_sites",
                &deps,
                2,
                &[(vec![0x89abcdef, 0x76543210], vec![0x89abcdef76543210])],
            );
            let mut deps = deps;
            deps.push("vol_inner");
            run(
                name,
                &deps,
                2,
                &[(vec![0x89abcdef, 0x76543210], vec![0x89abcdef76543210])],
            );
        }
    }

    let inlined = named_objects("packed_inline");
    // An SSA copy could produce the same numeric answer. Check the
    // actual four-byte operations separately from eight-byte spills.
    let accesses = |name: &str| {
        let obj = AomModule::parse(&inlined[name]).unwrap();
        obj.code
            .chunks_exact(4)
            .filter_map(|bytes| {
                let word = u32::from_le_bytes(bytes.try_into().unwrap());
                let op = anka::anka64::isa::decode(word).desc.name;
                (matches!(op, "pread" | "pwrite") && word & 3 == 2).then_some(op)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(accesses("vol_float"), ["pwrite", "pread"]);
    assert_eq!(
        accesses("vol_inner"),
        ["pwrite", "pread", "pwrite", "pread"]
    );
    let run = linked_scalar_runner(&inlined);
    run("vol_float", &[], 1, &[(vec![0xffc12345], vec![0xffc12345])]);
    run(
        "vol_pair",
        &["vol_inner"],
        2,
        &[(vec![0x89abcdef, 0x76543210], vec![0x89abcdef76543210])],
    );
}

#[test]
fn link_rs031_indir() {
    let modules = named_objects("indir");
    let run = linked_scalar_runner(&modules);
    run(
        "check",
        &["__ankaAggregate16_choose"],
        2,
        &[
            (vec![u64::MAX, 0], vec![u64::MAX]),
            (vec![55, 0xfe], vec![0xfe]),
        ],
    );
    let sig = &AomModule::parse(&modules["wide_shl"]).unwrap().symbols[0];
    assert_eq!(sig.parameter_types, [1001, 1001, 1]);
    assert_eq!(sig.return_type, 3);
    let x = 0x836172635465768798a9bacbdcedfe0fu128;
    let rows: Vec<_> = [0, 1, 63, 64, 65, 127]
        .into_iter()
        .map(|n| {
            let y = x << n;
            (
                vec![x as u64, (x >> 64) as u64, n],
                vec![y as u64, (y >> 64) as u64],
            )
        })
        .collect();
    run("__ankaW_shift", &["wide_shl"], 3, &rows);
    run(
        "signed",
        &["make_signed", "signed_pair"],
        3,
        &[
            (vec![u64::MAX, 0x55, 0x77], vec![!0x55u64]),
            (vec![1, 0x55, 0x77], vec![0x55]),
        ],
    );
    let (l, h) = (x as u64, (x >> 64) as u64);
    run(
        "__ankaW_packet_read",
        &["__ankaAggregate48_packet_make"],
        3,
        &[
            (vec![l, h, 0], vec![l & 255, 0]),
            (vec![l, h, 1], vec![l ^ 1, 0]),
            (vec![l, h, 2], vec![l, h]),
        ],
    );
}

#[test]
fn link_rs031_fill() {
    let modules = named_objects("fill");
    let run = linked_scalar_runner(&modules);
    let rows: Vec<_> = [0u8, 1, 0x80, 0xff]
        .into_iter()
        .map(|b| (vec![b as u64], vec![u64::from_le_bytes([b; 8])]))
        .collect();
    run("repeat", &[], 1, &rows);
    run(
        "__ankaW_make",
        &["__ankaW_sixteen"],
        1,
        &[(vec![0x81], vec![0x8181818181818181; 2])],
    );
    let x = 0x8877665544332211u64;
    let rows: Vec<_> = (0..=8)
        .map(|n| {
            let mut bytes = x.to_le_bytes();
            bytes[..n].fill(0xab);
            (vec![x, 0xab, n as u64], vec![u64::from_le_bytes(bytes)])
        })
        .collect();
    run("prefix", &[], 3, &rows);
    run("via_ref", &["write_prefix"], 3, &rows);
    run(
        "via_narrow",
        &["narrow"],
        1,
        &[(vec![0x286], vec![(-122i64) as u64])],
    );
    run(
        "via_swap",
        &["swap32"],
        1,
        &[(vec![0x12345680], vec![0x80563412])],
    );
    let rows: Vec<_> = [0u64, 0x8877665580ff0080, u64::MAX]
        .into_iter()
        .map(|x| {
            (
                vec![x],
                vec![x ^ (x as i8 as u64) ^ (x as u16 as u64) ^ (x as i32 as u64)],
            )
        })
        .collect();
    run("via_mix", &["mix"], 1, &rows);
    // The 8-byte object has a 16-byte physical frame slot. Reject
    // writes into its padding before the first byte store.
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.movi(0, 0);
    a.movi(1, 42);
    a.mov(2, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[("prefix", site)],
        &[],
        &[1, 1, 1],
    )
    .unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &modules["prefix"]]).unwrap();
    for n in [9, 16, u64::MAX] {
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, n, 0, stop),
            Err(0x2a)
        );
    }
    // A full aggregate destination spans three words. Confirm the last
    // word is initialized, and the caller's trailing sentinel is intact.
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.movi(4, 24);
    a.padd(6, 0, 4);
    a.movi(4, 93);
    a.pwrite(4, 6, 1);
    a.mov(2, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(2, 2);
    for offset in [0, 8, 16, 24] {
        a.movi(4, offset);
        a.padd(6, 2, 4);
        a.pread(0, 6, if offset == 24 { 1 } else { 8 });
        if offset == 24 {
            a.cmpi(0, 93);
        } else {
            a.cmpi(0, -1);
        }
        a.bcc(anka::anka64::isa::Cond::Eq, 2);
        a.trap(0);
    }
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let name = "__ankaAggregate24_fill24";
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::call(1, 1, 1).unwrap(),
        "main",
        &[(name, site)],
        &[],
        |_| &[1001, 1],
        |n| if n == name { 3 } else { 1 },
    )
    .unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &modules[name]]).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 255, 0, stop),
        Ok(93)
    );
}

#[test]
fn link_rs031_slice_fill() {
    let modules = named_objects("fill");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["fill_u8", "fill_i8", "fill_tail"] {
        let tail = name == "fill_tail";
        let mut a = Asm64::new();
        a.pframe(0);
        // The destination starts two bytes into a 16-byte allocation.
        a.plocal(0, 2);
        for i in 0..16 {
            a.movi(4, i);
            a.padd(6, 0, 4);
            a.movi(4, 0x60 + i);
            a.pwrite(4, 6, 1);
        }
        a.movi(4, 2);
        a.padd(0, 0, 4);
        if tail {
            a.movi(2, 10);
            a.mov(3, 8);
            a.mov(4, 9);
        } else {
            a.mov(2, 8);
            a.mov(3, 9);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        let stop = a.here() as u64 * 4;
        a.punframe();
        a.ret();
        let tags: &[u64] = if tail {
            &[1001, 1, 1, 1]
        } else {
            &[1001, 1, 1]
        };
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| tags,
            |s| if s == name { 3 } else { 1 },
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &modules[name]]).unwrap();
        let check = |x: u64, y: u64, span: Option<std::ops::Range<usize>>, byte: u8| {
            let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, x, y);
            let mut expected: Vec<u8> = (0x60..0x70).collect();
            let valid = span.is_some();
            if let Some(range) = span {
                expected[range].fill(byte);
            }
            let mut completed = false;
            for _ in 0..1024 {
                match c.step(&mut f) {
                    StepResult::Continue if c.pc == stop => {
                        assert!(valid, "{name} {x} {y}");
                        completed = true;
                        break;
                    }
                    StepResult::Continue => continue,
                    StepResult::Fault(fault) => {
                        assert!(!valid, "{name} {x} {y} {fault:?}");
                        assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                        completed = true;
                        break;
                    }
                    _ => panic!("unexpected stop"),
                }
            }
            assert!(completed, "timeout in {name}");
            // Include both sentinels. A rejected fill must leave every byte intact.
            assert!(
                stack_bytes(&f, &image.bytes)
                    .windows(expected.len())
                    .any(|w| w == expected),
                "{name} {x} {y}"
            );
        };
        if tail {
            check(3, 7, Some(5..12), 0xab);
            check(10, 0, Some(12..12), 0xab);
            for (offset, n) in [(3, 8), (10, 1), (0, u64::MAX)] {
                check(offset, n, None, 0);
            }
        } else {
            for n in [0, 1, 10, 14] {
                for b in [0, 0x7f, 0x80, 0xff] {
                    let arg = if name == "fill_i8" {
                        b as i8 as i64 as u64
                    } else {
                        b as u64
                    };
                    check(n, arg, Some(2..2 + n as usize), b);
                }
            }
        }
    }
}

#[test]
fn link_rs031_fill_c() {
    let stage = anka::anka64::dev_compiler::fp06_stage();
    let compile = |source: &[u8]| anka::anka64::dev_compiler::fp06_compile(&stage, source);
    let c_callee = compile(b"int xorword(int a,int b){return a^b;}\n");
    let c_caller =
        compile(b"int xorword(int a,int b); int via_word(int a,int b){return xorword(a,b);}\n");
    for (caller, callee) in [(Some(c_caller), None), (None, Some(c_callee))] {
        let mut modules = named_objects("fill");
        for (name, c) in [("via_word", caller), ("xorword", callee)] {
            let object =
                c.unwrap_or_else(|| super::rs02::tc144(modules.remove(name).unwrap()).unwrap());
            modules.insert(name.into(), object);
        }
        let run = linked_scalar_runner(&modules);
        run(
            "via_word",
            &["xorword"],
            2,
            &[(vec![u64::MAX, 0x1234], vec![!0x1234u64])],
        );
    }
}

#[test]
fn link_rs031_debugabi() {
    let m = named_objects("debugabi");
    let run = linked_scalar_runner(&m);
    run("folded", &[], 1, &[(vec![88], vec![88])]);
    let add = m.keys().find(|s| s.ends_with("wrapping_add")).unwrap();
    run(
        "ranged",
        &["advance", add],
        2,
        &[
            (vec![7, 10], vec![(8 << 32) | 7]),
            (vec![9, 3], vec![(9 << 32) | 9]),
        ],
    );
    let module = AomModule::parse(&m["debug_check"]).unwrap();
    let panic = module
        .symbols
        .iter()
        .find(|s| s.name.ends_with("panic_nounwind_fmt"))
        .unwrap();
    assert_eq!(panic.parameter_types, [1001, 1001, 1, 1, 1001]);
    let ctor = &module.symbols[1].name;
    let mut a = Asm64::new();
    a.pframe(0);
    a.mov(0, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[("debug_check", site)],
        &[],
        &[1],
    )
    .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.pread(8, 0, 1);
    a.movi(9, 8);
    a.padd(0, 0, 9);
    a.pread(9, 0, 1);
    a.pload(6, 6, 0);
    a.pread(10, 6, 1);
    for (r, x) in [(4, 19), (5, 0), (8, 98), (9, 116)] {
        a.cmpi(r, x);
        a.bcc(anka::anka64::isa::Cond::Eq, 2);
        a.trap(0);
    }
    a.punframe();
    a.ret();
    let stub = super::typed_calls(
        &a.to_bytes(),
        &Frame::independent(),
        &panic.name,
        &[],
        &panic.parameter_types,
        |_| &[],
        |_| 3,
    )
    .unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let image =
        ankald_bridge::link_modules(&linker, &[&main, &m["debug_check"], &m[ctor], &stub]).unwrap();
    let n = image.code_size as usize;
    assert_eq!(execute_words(&image.bytes, n, 47, 0, stop), Ok(47));
    expect_abort(&image.bytes, n, 0, 0);

    // Only zero identifies dynamic arguments. An even nonzero tag is invalid.
    let mut a = Asm64::new();
    a.pframe(0);
    a.movi(4, 18);
    a.punframe();
    a.ret();
    let bad = super::typed_calls(
        &a.to_bytes(),
        &Frame::independent(),
        ctor,
        &[],
        &[1001, 1],
        |_| &[],
        |_| 1001,
    )
    .unwrap();
    let image =
        ankald_bridge::link_modules(&linker, &[&main, &m["debug_check"], &bad, &stub]).unwrap();
    assert!(execute_words(&image.bytes, image.code_size as usize, 0, 0, stop).is_err());
}

#[test]
fn link_rs031_debugabi_real_range() {
    let m = named_objects("range");
    let run = linked_scalar_runner(&m);
    run(
        "swapped",
        &["swap_pair"],
        2,
        &[(vec![3, 8], vec![(8 << 32) | 3])],
    );
    run(
        "next_range",
        &["__ankaPu32_u32_step"],
        2,
        &[
            (vec![7, 10], vec![(8 << 32) | 7]),
            (vec![9, 3], vec![(9 << 32) | 0xffffffff]),
        ],
    );
}
#[test]
fn link_rs031_dynamic() {
    let linker = ankald_bridge::bootstrap().unwrap();
    for (case, input) in [
        ("dynamic", 73),
        ("dynamic_inline", 73),
        ("fmtview", 0),
        ("fmtview", 1),
        ("fmtview_inline", 0),
        ("fmtview_inline", 1),
    ] {
        let m = named_objects(case);
        let parsed = AomModule::parse(&m["check"]).unwrap();
        let panic = parsed
            .symbols
            .iter()
            .find(|s| s.name.ends_with("panic_fmt"))
            .unwrap();
        assert_eq!(panic.parameter_types, [1001, 1001, 1, 1001]);
        let mut a = Asm64::new();
        a.pframe(0);
        a.mov(0, 8);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                "main",
                &[("check", site)],
                &[],
                |_| &[1],
                |s| if s == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        a.pread(8, 0, 1);
        for (reg, x) in [(8, 6), (4, 0)] {
            a.cmpi(reg, x);
            a.bcc(anka::anka64::isa::Cond::Eq, 2);
            a.trap(0);
        }
        a.pload(8, 6, 0);
        a.pread(10, 8, 1);
        a.movi(12, if case.starts_with("fmtview") { 0 } else { 32 });
        a.padd(0, 2, 12);
        // The test formatter only examines self. Pass live scratch storage.
        a.plocal(2, 0);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.cmpi(0, 0);
        a.bcc(anka::anka64::isa::Cond::Eq, 2);
        a.trap(0);
        a.punframe();
        a.ret();
        let stub = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                &panic.name,
                &[("__anka_fmt_dispatch", site)],
                &panic.parameter_types,
                |_| &[1001, 1001],
                |s| if s == panic.name { 3 } else { 1 },
            )
            .unwrap(),
        )
        .unwrap();
        let dispatch = super::rs02::formatter_dispatch().unwrap();
        let mut parts = vec![main.as_slice(), stub.as_slice(), dispatch.as_slice()];
        parts.extend(
            m.iter()
                .filter(|(n, _)| !matches!(n.as_str(), "call_pair" | "read_pair"))
                .map(|(_, v)| v.as_slice()),
        );
        let terminal;
        if case.starts_with("fmtview") {
            // Execute the real blanket Display impl through PCALL. Replace
            // only the terminal str formatter with a counted-byte oracle.
            let (name, params) = m
                .values()
                .find_map(|bytes| {
                    AomModule::parse(bytes)
                        .unwrap()
                        .symbols
                        .iter()
                        .find(|s| s.name.ends_with("Display3fmt") && !m.contains_key(&s.name))
                        .map(|s| (s.name.clone(), s.parameter_types.clone()))
                })
                .unwrap();
            assert_eq!(params, [1001, 1, 1001]);
            let mut a = Asm64::new();
            a.pframe(0);
            let text: &[u8] = if input == 0 { b"" } else { "a\0é".as_bytes() };
            a.cmpi(2, text.len() as i32);
            a.bcc(anka::anka64::isa::Cond::Eq, 2);
            a.trap(0);
            for &byte in text {
                a.pread(8, 0, 1);
                a.cmpi(8, byte as i32);
                a.bcc(anka::anka64::isa::Cond::Eq, 2);
                a.trap(0);
                a.movi(12, 1);
                a.padd(0, 0, 12);
            }
            a.movi(0, 0);
            a.punframe();
            a.ret();
            terminal = super::rs02::tc144(
                typed_module(
                    &a.to_bytes(),
                    &Frame::independent(),
                    &name,
                    &[],
                    &params,
                    &[],
                )
                .unwrap(),
            )
            .unwrap();
            parts.push(&terminal);
        } else {
            let run = linked_scalar_runner(&m);
            run("call_pair", &["read_pair"], 2, &[(vec![7, 45], vec![42])]);
        }
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        expect_abort(&image.bytes, image.code_size as usize, input, 0);

        // A data capability in the target pair is never callable. Keep
        // the exact same PCALL contract but load the value field instead.
        let mut forged = dispatch.clone();
        let offset = AomModule::parse(&dispatch).unwrap().header.code_offset as usize + 4;
        let mut wrong = Asm64::new();
        wrong.pload(8, 0, 0);
        forged[offset..offset + 4].copy_from_slice(&wrong.to_bytes());
        parts[2] = &forged;
        let bad = ankald_bridge::link_modules(&linker, &parts).unwrap();
        assert_eq!(
            execute_words(&bad.bytes, bad.code_size as usize, input, 0, u64::MAX),
            Err(49)
        );
    }
}

#[test]
fn link_rs031_raw() {
    let m = named_objects("raw");
    let run = linked_scalar_runner(&m);
    run(
        "send",
        &["decode"],
        2,
        &[
            (vec![0, 11], vec![13]),
            (vec![1, 41], vec![41]),
            (vec![7, 45], vec![42]),
        ],
    );
    run(
        "choose",
        &["unpack"],
        2,
        &[(vec![0, 45], vec![123]), (vec![7, 45], vec![42])],
    );
    run("missing", &["unpack"], 0, &[(vec![], vec![123])]);
    let linker = ankald_bridge::bootstrap().unwrap();
    let main = &m["main"];
    let image = ankald_bridge::link_modules(
        &linker,
        &[main, &m["__ankaSlice_text"], &m["__ankaSlice_raw_bytes"]],
    )
    .unwrap();
    let stop = AomModule::parse(main).unwrap().header.code_size - 4;
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(5)
    );
    for (name, width) in [("__ankaMutSlice4_forward", 4), ("__ankaSlice_window", 1)] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 0);
        a.mov(2, 8);
        let tags: &[u64] = if width == 1 {
            a.movi(3, 2);
            a.mov(4, 9);
            &[1001, 1, 1, 1]
        } else {
            &[1001, 1]
        };
        let site = a.here() as u64 * 4;
        a.call(0);
        a.mov(0, 2);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let caller = super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[(name, site)],
            &[],
            |_| tags,
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap();
        let mut parts = vec![caller.as_slice(), m[name].as_slice()];
        if width == 4 {
            parts.push(&m["__ankaMutSlice4_words"]);
        }
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let call = |len, n| execute_words(&image.bytes, image.code_size as usize, len, n, stop);
        if width == 4 {
            for n in [0, 1, 4] {
                assert_eq!(call(n, 0), Ok(n));
            }
            for n in [5, 1 << 62, u64::MAX] {
                assert!(call(n, 0).is_err());
            }
        } else {
            assert_eq!(call(2, 0), Ok(0));
            assert_eq!(call(5, 3), Ok(3));
            assert!(call(5, 4).is_err());
            assert!(call(1, 0).is_err());
        }
    }
}

#[test]
fn link_rs031_casts() {
    let modules = named_objects("casts");
    let run = linked_scalar_runner(&modules);
    for (name, x, y) in [
        ("bound", u64::MAX, u64::MAX),
        ("signed_wrapper", 0xfffe, (-2i64) as u64),
        ("float_wrapper", 0xffc12345, 0xffc12345),
    ] {
        run(name, &[], 1, &[(vec![x], vec![y])]);
    }
    for (name, n) in [("array3", 3), ("array5", 5), ("array6", 6), ("array7", 7)] {
        let x = 0xfedc_ba98_7654_3210;
        run(
            name,
            &[],
            1,
            &[(vec![x], vec![x & ((1u64 << (8 * n)) - 1)])],
        );
    }
    run(
        "send3",
        &["array3"],
        3,
        &[(vec![0x81, 0x82, 0x83], vec![0x838281])],
    );
    run(
        "pack_pair",
        &[],
        2,
        &[(vec![0xabcd, 0x9876], vec![0x9876_abcd_0001])],
    );
    run(
        "take_pair",
        &[],
        1,
        &[
            (vec![0xffff_9876_abcd_0001], vec![0xabcd9876]),
            (vec![0], vec![0]),
        ],
    );
    run(
        "pass_pair",
        &["pack_pair", "take_pair"],
        2,
        &[(vec![0xabcd, 0x9876], vec![0xabcd9876])],
    );
}

#[test]
fn link_rs031_ptr() {
    let modules = named_objects("ptr");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (target, dependencies, params) in [
        (
            "__ankaThin16_forward",
            &["__ankaThin16_element"][..],
            &[1001, 1, 1][..],
        ),
        (
            "inspect",
            &["__ankaRecord56s8x1_nest", "__ankaRecord48s0x1_make"][..],
            &[1001, 1, 1][..],
        ),
        ("read", &["__ankaRecord24r0x64_borrow"][..], &[1001][..]),
    ] {
        let thin = target.starts_with("__ankaThin");
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(4, 31);
        a.pwrite(4, 0, 8);
        a.movi(4, 16);
        a.padd(6, 0, 4);
        a.movi(4, 42);
        a.pwrite(4, 6, 8);
        a.mov(2, 8);
        a.mov(3, 9);
        let site = a.here() as u64 * 4;
        a.call(0);
        if thin {
            a.pread(0, 0, 8);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[64]).unwrap(),
            "main",
            &[(target, site)],
            &[],
            |_| params,
            |s| if thin && s == target { 1001 } else { 1 },
        )
        .unwrap();
        let main = if AomModule::parse(&modules[target])
            .unwrap()
            .interface
            .is_empty()
        {
            main
        } else {
            super::rs02::tc144(main).unwrap()
        };
        let mut parts = vec![main.as_slice(), modules[target].as_slice()];
        parts.extend(dependencies.iter().map(|&n| modules[n].as_slice()));
        let image =
            ankald_bridge::link_modules(&linker, &parts).unwrap_or_else(|e| panic!("{target} {e}"));
        let run = |n, i| execute_words(&image.bytes, image.code_size as usize, n, i, stop);
        if thin {
            assert_eq!(run(2, 0), Ok(31));
            assert_eq!(run(2, 1), Ok(42));
            // The allocation has room for four elements but the view has two.
            for (n, i) in [(0, 0), (2, 2), (2, 1 << 60), (2, u64::MAX)] {
                assert!(run(n, i).is_err(), "{n} {i}");
            }
        } else if target == "read" {
            assert_eq!(run(0, 0), Ok(42));
        } else {
            assert_eq!(run(5, 30), Ok(73));
        }
    }
}

#[test]
fn link_rs031_nullable() {
    let modules = named_objects("nullable");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, deps, tags) in [
        ("inspect", &["__ankaOptRef8_at"][..], &[1, 1001, 1][..]),
        (
            "__ankaMutSlice1_relay",
            &["__ankaMutSlice1_rebuild", "__ankaMutSlice1_join"][..],
            &[1001, 1001, 1][..],
        ),
        ("check", &["__ankaOptRef4_choose"][..], &[1001, 1][..]),
        ("__ankaThin4_raw", &[][..], &[1001][..]),
        ("__ankaSlice_words", &[][..], &[1001, 1][..]),
        ("read_word", &[][..], &[1001, 1, 1][..]),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 0);
        a.movi(6, 31);
        a.pwrite(6, 0, 8);
        a.movi(6, 8);
        a.padd(4, 0, 6);
        a.movi(6, 42);
        a.pwrite(6, 4, 8);
        match name {
            "inspect" => {
                a.plocal(2, 0);
                a.mov(0, 9);
                a.mov(4, 8);
            }
            "__ankaMutSlice1_relay" => {
                // Eight bytes remain in data, sixteen in the metadata source.
                a.movi(6, 8);
                a.padd(0, 0, 6);
                a.plocal(2, 2);
                a.movi(6, 99);
                a.pwrite(6, 2, 1);
                a.mov(4, 8);
            }
            _ => {
                a.mov(2, 8);
                a.mov(3, 9);
            }
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        match name {
            "__ankaMutSlice1_relay" => {
                a.pread(0, 0, 1);
                a.add(0, 0, 2);
            }
            "__ankaThin4_raw" => a.pread(0, 0, 4),
            "__ankaSlice_words" => a.mov(0, 2),
            _ => {}
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[(name, site)],
            &[],
            |_| tags,
            |s| if s.starts_with("__anka") { 1001 } else { 1 },
        )
        .unwrap();
        let main = if AomModule::parse(&modules[name])
            .unwrap()
            .interface
            .is_empty()
        {
            main
        } else {
            super::rs02::tc144(main).unwrap()
        };
        let mut parts = vec![main.as_slice(), modules[name].as_slice()];
        parts.extend(deps.iter().map(|&n| modules[n].as_slice()));
        let image =
            ankald_bridge::link_modules(&linker, &parts).unwrap_or_else(|e| panic!("{name}: {e}"));
        let run = |n, i| execute_words(&image.bytes, image.code_size as usize, n, i, stop);
        match name {
            "inspect" => {
                for (len, index, want) in [
                    (2, 0, 31),
                    (2, 1, 42),
                    (1, 1, u64::MAX),
                    (0, 0, u64::MAX),
                    (2, u64::MAX, u64::MAX),
                ] {
                    assert_eq!(run(len, index), Ok(want), "{len} {index}");
                }
                assert!(run(1 << 61, 0).is_err());
            }
            "__ankaMutSlice1_relay" => {
                assert_eq!(run(5, 0), Ok(47));
                assert_eq!(run(8, 0), Ok(50));
                assert!(run(9, 0).is_err());
            }
            "check" => {
                assert_eq!(run(0, 0), Ok(11));
                assert_eq!(run(1, 0), Ok(31));
            }
            "__ankaThin4_raw" => assert_eq!(run(0, 0), Ok(31)),
            "__ankaSlice_words" => {
                assert_eq!(run(8, 0), Ok(8));
                assert!(run(9, 0).is_err());
                assert!(run(1 << 63, 0).is_err());
            }
            "read_word" => {
                assert_eq!(run(5, 4), Ok(42));
                assert_eq!(run(4, 4), Ok(0));
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn link_rs031_mutref() {
    let modules = named_objects("mutref");
    let linker = ankald_bridge::bootstrap().unwrap();
    // Reference values printed by the matching e7d44143a bootstrap rustc.
    for (name, deps, tags, hash) in [
        (
            "__ankaAggregate16_integer_id",
            &[][..],
            &[1001][..],
            Some(0x9ed91be891e304132cb86891e578f4a5u128),
        ),
        (
            "__ankaAggregate16_float_id",
            &[][..],
            &[1001][..],
            Some(0xc45c25bfe577a84e0b073a6684adcb7cu128),
        ),
        (
            "raw_write",
            &["__ankaMutSlice2_make"][..],
            &[1001, 1, 1][..],
            None,
        ),
        ("update", &["__ankaOptMut8_at"][..], &[1, 1001, 1][..], None),
        (
            "direct",
            &["__ankaMutSlice2_pass"][..],
            &[1001, 1, 1][..],
            None,
        ),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 0);
        if hash.is_none() {
            a.movi(6, 31);
            a.pwrite(6, 0, 8);
            a.movi(6, 8);
            a.padd(4, 0, 6);
            a.movi(6, 55);
            a.pwrite(6, 4, 8);
            if name == "update" {
                a.plocal(2, 0);
                a.mov(0, 9);
                a.mov(4, 8);
            } else {
                a.mov(2, 8);
                a.mov(3, 9);
            }
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        // Read caller storage again after the callee's frame has gone.
        a.plocal(4, 0);
        a.movi(6, 8);
        a.padd(6, 4, 6);
        if hash.is_some() {
            a.pread(0, 4, 8);
        } else {
            a.pread(2, 4, 8);
        }
        a.pread(1, 6, 8);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[(name, site)],
            &[],
            |_| tags,
            |s| if s == name && hash.is_some() { 3 } else { 1 },
        )
        .unwrap();
        let main = if AomModule::parse(&modules[name])
            .unwrap()
            .interface
            .is_empty()
        {
            main
        } else {
            super::rs02::tc144(main).unwrap()
        };
        let mut parts = vec![main.as_slice(), modules[name].as_slice()];
        parts.extend(deps.iter().map(|&n| modules[n].as_slice()));
        let image =
            ankald_bridge::link_modules(&linker, &parts).unwrap_or_else(|e| panic!("{name}: {e}"));
        let run = |n, i, expected: &[u64]| {
            let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, n, i);
            for _ in 0..1024 {
                assert!(
                    matches!(c.step(&mut f), StepResult::Continue),
                    "{name} {n} {i} pc={}",
                    c.pc
                );
                if c.pc == stop {
                    break;
                }
            }
            assert_eq!(c.pc, stop);
            assert!(c.return_stack.is_empty());
            assert_eq!(&c.r[..expected.len()], expected, "{name} {n} {i}");
        };
        if let Some(id) = hash {
            run(0, 0, &[id as u64, (id >> 64) as u64]);
        } else if name == "update" {
            run(2, 1, &[55, 42, 31]);
            run(2, 0, &[31, 55, 42]);
            for (len, i) in [(0, 0), (1, 1), (2, u64::MAX)] {
                run(len, i, &[u64::MAX, 55, 31]);
            }
            for n in [3, 1 << 61] {
                assert!(execute_words(&image.bytes, image.code_size as usize, n, 0, stop).is_err());
            }
        } else {
            run(5, 4, &[55, 77, 31]);
            run(4, 4, &[0, 55, 31]);
            run(0, 0, &[0, 55, 31]);
            for len in [9, 1 << 63] {
                assert!(
                    execute_words(&image.bytes, image.code_size as usize, len, 0, stop).is_err()
                );
            }
        }
    }
}
#[test]
fn link_rs031_memargs() {
    let modules = named_objects("memargs");
    let run = linked_scalar_runner(&modules);
    let rows = [
        (vec![0x80000001, 0xfffffffe], vec![0xfffffffe80000001]),
        (vec![5, 7], vec![7 << 32 | 5]),
    ];
    run("required", &["put"], 2, &rows);
    run("present", &["maybe"], 2, &rows);
    run("stacked", &["packet"], 2, &rows);
    run("straddle", &["split"], 2, &rows);
    run("absent", &["maybe"], 2, &[(vec![5, 7], vec![7])]);
    let dst = 0x1122334455667788u64;
    let src = 0x8899aabbccddeeffu64;
    let rows: Vec<_> = (0..=8)
        .map(|n| {
            let mut expected = dst.to_le_bytes();
            expected[..n].copy_from_slice(&src.to_le_bytes()[..n]);
            (vec![dst, src, n as u64], vec![u64::from_le_bytes(expected)])
        })
        .collect();
    run("prefix", &[], 3, &rows);
    // Each direction puts a different cursor eight bytes from the end
    // of the frame slot. Both spans must fit before the loop starts.
    let linker = ankald_bridge::bootstrap().unwrap();
    for reverse in [false, true] {
        let mut a = Asm64::new();
        a.pframe(0);
        let (src, dst) = if reverse { (0, 2) } else { (2, 0) };
        a.plocal(dst, 0);
        a.movi(4, 8);
        a.padd(src, dst, 4);
        a.movi(4, 93);
        a.pwrite(4, 2, 8);
        a.movi(4, 17);
        a.pwrite(4, 0, 8);
        a.mov(4, 8);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 0);
        if reverse {
            a.movi(4, 8);
            a.padd(2, 2, 4);
        }
        a.pread(0, 2, 8);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[("raw", site)],
            &[],
            |_| &[1001, 1001, 1],
            |s| if s == "raw" { 3 } else { 1 },
        )
        .unwrap();
        let main = if AomModule::parse(&modules["raw"])
            .unwrap()
            .interface
            .is_empty()
        {
            main
        } else {
            super::rs02::tc144(main).unwrap()
        };
        let image = ankald_bridge::link_modules(&linker, &[&main, &modules["raw"]]).unwrap();
        let run = |n| execute_words(&image.bytes, image.code_size as usize, n, 0, stop);
        assert_eq!(run(0), Ok(17));
        assert_eq!(run(8), Ok(93));
        for n in [9, 1 << 63, u64::MAX] {
            assert!(run(n).is_err());
        }
    }
}

#[test]
fn link_rs031_memargs_c() {
    let stage = anka::anka64::dev_compiler::fp06_stage();
    let compile = |source: &[u8]| anka::anka64::dev_compiler::fp06_compile(&stage, source);
    let c_callee = compile(b"int replaceword(int *p,int v){int old=*p;*p=v;return old;}\n");
    let c_caller=compile(b"int replaceword(int *p,int v); int viaword(int a,int b){int x=a;int old=replaceword(&x,b);return old^x;}\n");
    for (name, obj) in [("viaword", c_caller), ("replaceword", c_callee)] {
        let mut modules = named_objects("memargs");
        let other = if name == "viaword" {
            "replaceword"
        } else {
            "viaword"
        };
        let rust = modules.remove(other).unwrap();
        let rust = if AomModule::parse(&rust).unwrap().interface.is_empty() {
            super::rs02::tc144(rust).unwrap()
        } else {
            rust
        };
        modules.insert(other.into(), rust);
        modules.insert(name.into(), obj);
        let run = linked_scalar_runner(&modules);
        run(
            "viaword",
            &["replaceword"],
            2,
            &[
                (vec![u64::MAX, 0x1234], vec![!0x1234u64]),
                (vec![7, 3], vec![4]),
            ],
        );
    }
}
#[test]
fn link_rs031_iter() {
    let modules = named_objects("iter");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (entry, step) in [("consume", "advance"), ("reverse", "back")] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 0);
        a.movi(4, 0x6241);
        a.pwrite(4, 0, 8);
        a.movi(6, 2);
        a.padd(6, 0, 6);
        a.movi(4, 37);
        a.pwrite(4, 6, 2);
        a.mov(2, 8);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = typed_module(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[(entry, site)],
            &[],
            &[1001, 1],
        )
        .unwrap();
        let main = if AomModule::parse(&modules[entry])
            .unwrap()
            .interface
            .is_empty()
        {
            main
        } else {
            super::rs02::tc144(main).unwrap()
        };
        let image = ankald_bridge::link_modules(&linker, &[&main, &modules[entry], &modules[step]])
            .unwrap();
        let run = |n| execute_words(&image.bytes, image.code_size as usize, n, 0, stop);
        if entry == "consume" {
            assert_eq!(run(0), Ok(0x01000100));
            assert_eq!(run(1), Ok(0x01000041));
            assert_eq!(run(2), Ok(0x00620041));
        } else {
            assert_eq!(run(0), Ok(65536 ^ (65536 << 8)));
            assert_eq!(run(1), Ok(0x6241 ^ (65536 << 8)));
            assert_eq!(run(2), Ok(37 ^ (0x6241 << 8)));
            assert!(run(9).is_err());
        }
        assert!(run(17).is_err());
    }
    let run = linked_scalar_runner(&modules);
    let rows: Vec<_> = [
        (0u128, 0u128),
        (1, 0x3fffu128 << 112),
        ((1u128 << 100) + 7, (0x4063u128 << 112) + (7 << 12)),
        (u128::MAX, 0x407fu128 << 112),
    ]
    .into_iter()
    .map(|(x, y)| {
        (
            vec![x as u64, (x >> 64) as u64],
            vec![y as u64, (y >> 64) as u64],
        )
    })
    .collect();
    run("__ankaW_via", &["convert"], 2, &rows);
}
#[test]
fn link_rs031_flow() {
    let modules = named_objects("flow");
    let run = linked_scalar_runner(&modules);
    run(
        "read",
        &["__ankaOptRef1_branch"],
        1,
        &[(vec![0], vec![0]), (vec![255], vec![255])],
    );
    run(
        "empty",
        &["__ankaOptRef1_branch"],
        0,
        &[(vec![], vec![256])],
    );
    run("write", &["__ankaOptMut8_stop"], 1, &[(vec![19], vec![42])]);
    // Verify a raw reborrow and the adjacent field after both calls return.
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 0);
    a.movi(4, 31);
    a.pwrite(4, 0, 8);
    a.movi(4, 8);
    a.padd(2, 0, 4);
    a.movi(4, 55);
    a.pwrite(4, 2, 8);
    a.padd(0, 0, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(4, 0);
    a.pread(1, 4, 8);
    a.movi(6, 8);
    a.padd(4, 4, 6);
    a.pread(2, 4, 8);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[("forward", site)],
        &[],
        &[1001],
    )
    .unwrap();
    let main = if AomModule::parse(&modules["forward"])
        .unwrap()
        .interface
        .is_empty()
    {
        main
    } else {
        super::rs02::tc144(main).unwrap()
    };
    let image =
        ankald_bridge::link_modules(&linker, &[&main, &modules["forward"], &modules["replace"]])
            .unwrap();
    let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
    for _ in 0..1024 {
        assert!(matches!(c.step(&mut f), StepResult::Continue));
        if c.pc == stop {
            break;
        }
    }
    assert_eq!(c.pc, stop);
    assert_eq!(&c.r[..3], &[55, 31, 77]);
    // Move the raw pointer by one word so only eight bytes remain.
    assert!(execute_words(&image.bytes, image.code_size as usize, 8, 0, stop).is_err());
}

#[test]
fn link_rs031_bound() {
    let modules = named_objects("bound");
    let run = linked_scalar_runner(&modules);
    run("erased", &["check"], 1, &[(vec![73], vec![73])]);
    run("get", &["__ankaBound4_last"], 0, &[(vec![], vec![56])]);
    run(
        "read",
        &["__ankaBound4_choose"],
        2,
        &[
            (vec![41, 0], vec![41]),
            (vec![41, 1], vec![42]),
            (vec![41, 2], vec![99]),
        ],
    );
}

#[test]
fn link_rs031_arrays() {
    let modules = named_objects("arrays");
    let run = linked_scalar_runner(&modules);
    run(
        "read",
        &["__ankaArray4_single", "first"],
        1,
        &[(vec![91], vec![91])],
    );
    run(
        "promoted",
        &["fetch"],
        1,
        &[(vec![2], vec![11]), (vec![4], vec![0])],
    );
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, deps) in [
        ("ascii", &["__ankaSlice_view", "__ankaArray1_one"][..]),
        ("limb", &["fetch"][..]),
        ("mutate", &["__ankaMutArray6_as_array", "replace"][..]),
        ("__ankaArray8_identity", &[][..]),
        ("__ankaSlice_prefix", &[][..]),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        for k in 0..4 {
            a.movi(4, k * 8);
            a.padd(6, 0, 4);
            a.movi(4, 65 + k);
            a.pwrite(4, 6, 8);
        }
        a.mov(2, 8);
        let site = a.here() as u64 * 4;
        a.call(0);
        if name == "__ankaSlice_prefix" {
            a.mov(0, 2);
        }
        if name == "__ankaArray8_identity" {
            a.pread(0, 0, 8);
        }
        if name == "mutate" {
            // Include caller storage after the callee's frame is gone.
            a.plocal(4, 2);
            a.pread(2, 4, 8);
            a.add(0, 0, 2);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let tags: &[u64] = if matches!(name, "ascii" | "__ankaArray8_identity") {
            &[1001]
        } else {
            &[1001, 1]
        };
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[32]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| tags,
            |s| {
                if matches!(s, "__ankaSlice_prefix" | "__ankaArray8_identity") {
                    1001
                } else {
                    1
                }
            },
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let mut parts = vec![main.as_slice(), modules[name].as_slice()];
        parts.extend(deps.iter().map(|&n| modules[n].as_slice()));
        let image =
            ankald_bridge::link_modules(&linker, &parts).unwrap_or_else(|e| panic!("{name} {e}"));
        let call = |i| execute_words(&image.bytes, image.code_size as usize, i, 0, stop);
        match name {
            "ascii" | "__ankaArray8_identity" => assert_eq!(call(0), Ok(65)),
            "limb" => {
                assert_eq!(call(3), Ok(68));
                assert_eq!(call(4), Ok(0));
            }
            "mutate" => {
                assert_eq!(call(0), Ok(65 + 77));
                assert_eq!(call(2), Ok(65 + (77 << 32)));
                assert_eq!(call(3), Ok(65));
            }
            _ => {
                // The backing allocation has 32 bytes, the array only six.
                for n in [0, 2, 3] {
                    assert_eq!(call(n), Ok(n));
                }
                for n in [4, 1 << 63, u64::MAX] {
                    assert!(call(n).is_err());
                }
            }
        }
    }
}

#[test]
fn link_rs031_indexing() {
    let modules = named_objects("indexing");
    let run = linked_scalar_runner(&modules);
    run("flags", &["consume"], 0, &[(vec![], vec![5])]);
    run(
        "local",
        &[],
        2,
        &[
            (vec![53, 0], vec![53]),
            (vec![53, 3], vec![4]),
            (vec![53, 4], vec![0]),
        ],
    );
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in [
        "word",
        "replace",
        "unchecked",
        "wide",
        "partial",
        "nested",
        "second",
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        // Deliberately leave extra backing capacity beyond the 32-byte array.
        for k in 0..8 {
            a.movi(4, k * 8);
            a.padd(6, 0, 4);
            a.movi(4, 10 + k);
            a.pwrite(4, 6, 8);
        }
        a.mov(2, 8);
        if name == "nested" {
            a.mov(3, 9);
        } else {
            a.movi(3, 57);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(4, 2);
        for (r, off) in [(1, 16), (2, 24), (3, 32)] {
            a.movi(6, off);
            a.padd(6, 4, 6);
            a.pread(r, 6, 8);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let tags: &[u64] = if matches!(name, "word" | "wide" | "partial" | "second") {
            &[1001, 1]
        } else {
            &[1001, 1, 1]
        };
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[64]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| tags,
            |s| if s == "unchecked" { 3 } else { 1 },
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &modules[name]])
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let check = |i: u64, want: [u64; 4]| {
            let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, i, 8);
            for _ in 0..1024 {
                assert!(
                    matches!(c.step(&mut f), StepResult::Continue),
                    "{name} {i} {}",
                    c.pc
                );
                if c.pc == stop {
                    break;
                }
            }
            assert_eq!(c.pc, stop);
            assert_eq!(&c.r[..4], &want, "{name} {i}");
        };
        match name {
            "nested" => check(1, [13, 12, 13, 14]),
            "second" => check(1, [13, 12, 13, 14]),
            "word" => {
                check(3, [13, 12, 13, 14]);
                check(4, [0, 12, 13, 14]);
            }
            "replace" => {
                check(2, [12, 57, 13, 14]);
                check(4, [0, 12, 13, 14]);
            }
            "wide" => check(
                1,
                [
                    0x1122334455667788,
                    0x99aabbccddeeff00,
                    0x1122334455667788,
                    14,
                ],
            ),
            _ => {}
        }
        if matches!(name, "unchecked" | "wide" | "partial" | "second" | "nested") {
            let rows = if name == "partial" {
                [1, 1 << 60, u64::MAX]
            } else if matches!(name, "wide" | "nested" | "second") {
                [2, 1 << 60, u64::MAX]
            } else {
                [4, 1 << 61, u64::MAX]
            };
            let mut invalid = rows.map(|row| (row, 0)).to_vec();
            if name == "nested" {
                invalid.extend([(1, 16), (1, u64::MAX)]);
            }
            for (i, byte) in invalid {
                let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, i, byte);
                let intact: Vec<_> = (10u64..18).flat_map(u64::to_le_bytes).collect();
                let mut faulted = false;
                for _ in 0..1024 {
                    let pc = c.pc;
                    match c.step(&mut f) {
                        StepResult::Fault(fault) => {
                            assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                            assert_eq!(c.pc, pc);
                            faulted = true;
                            break;
                        }
                        StepResult::Continue => assert_ne!(c.pc, stop, "{name} {i}"),
                        _ => panic!("unexpected stop"),
                    }
                }
                assert!(faulted, "{name} {i}");
                assert!(
                    stack_bytes(&f, &image.bytes)
                        .windows(intact.len())
                        .any(|w| w == intact),
                    "{name} {i}"
                );
            }
        }
    }
}

#[test]
fn link_rs031_liveness() {
    let modules = named_objects("liveness");
    let run = linked_scalar_runner(&modules);
    let deps: Vec<_> = modules
        .keys()
        .map(String::as_str)
        .filter(|n| !matches!(*n, "check" | "pressure"))
        .collect();
    assert_eq!(deps.len(), 2);
    run(
        "check",
        &deps,
        1,
        &[(vec![0], vec![0]), (vec![17], vec![1])],
    );
    run(
        "pressure",
        &[],
        2,
        &[
            (vec![7, 0], vec![7]),
            (vec![3, 1], vec![771]),
            (vec![1, 2], vec![65793]),
            (vec![u64::MAX, 1], vec![u64::MAX - 256]),
        ],
    );
}

#[test]
fn link_rs031_chunks() {
    let modules = named_objects("chunks");
    let run = linked_scalar_runner(&modules);
    run("check", &["send", "inspect"], 0, &[(vec![], vec![2582])]);
    run("mixed", &["three"], 1, &[(vec![42], vec![21562])]);
}

#[test]
fn link_rs031_charabi() {
    let modules = named_objects("charabi");
    let run = linked_scalar_runner(&modules);
    run(
        "runchars",
        &["__ankaByteIter_make", "take"],
        1,
        &[(vec![65], vec![833]), (vec![0], vec![0])],
    );
    run(
        "runwords",
        &["__ankaAggregate32_combine"],
        2,
        &[(vec![1, 2], vec![511]), (vec![5, 8], vec![535])],
    );
}

#[test]
fn link_rs031_strabi() {
    let modules = named_objects("strabi");
    let run = linked_scalar_runner(&modules);
    run(
        "edit",
        &["__ankaMutBytes_cursor", "__ankaMutSlice1_pass"],
        1,
        &[
            (vec![0], vec![0x7aa9c361]),
            (vec![65], vec![0x41a9c361]),
            (vec![255], vec![0x7fa9c361]),
        ],
    );
    let rows = [
        0u128,
        u128::MAX,
        1 << 127,
        0x112233445566778899aabbccddeeff00,
    ]
    .map(|x| {
        let lo = x as u64;
        let hi = (x >> 64) as u64;
        (vec![lo, hi], vec![!lo, !hi])
    });
    for name in ["__ankaW_complement", "__ankaW_signed"] {
        run(name, &[], 2, &rows);
    }
}

#[test]
fn link_rs031_indices() {
    let modules = named_objects("indices");
    let run = linked_scalar_runner(&modules);
    run(
        "inspect",
        &["__ankaRecord24i0_make"],
        1,
        &[
            (vec![65], vec![833]),
            (vec![0], vec![0]),
            (vec![255], vec![895]),
        ],
    );
    run(
        "offset",
        &["__ankaRecord24i8_shifted"],
        1,
        &[(vec![65], vec![66243])],
    );
    let shim = named_objects("itemshim");
    let deps: Vec<_> = shim
        .keys()
        .map(String::as_str)
        .filter(|&n| n != "entry")
        .collect();
    assert_eq!(deps.len(), 3);
    linked_scalar_runner(&shim)(
        "entry",
        &deps,
        1,
        &[
            (vec![0], vec![0x1234]),
            (vec![0xffffffff], vec![0xffffedcb]),
        ],
    );
}

#[test]
fn link_rs031_escape() {
    let m = named_objects("compare");
    let run = linked_scalar_runner(&m);
    run(
        "check",
        &["memcmp"],
        3,
        &[
            (vec![255, 0, 3], vec![255]),
            (vec![0, 255, 2], vec![u64::MAX - 254]),
            (vec![1, 3, 0], vec![0]),
            (vec![3, 3, 3], vec![0]),
            (vec![0, 255, 1], vec![0]),
        ],
    );
    let n = named_objects("nest");
    let nested = linked_scalar_runner(&n);
    nested(
        "test",
        &["__ankaRecord24m0_make"],
        1,
        &[(vec![65], vec![7])],
    );
    nested(
        "state",
        &["__ankaRecord24m0_absent", "__ankaRecord24m0_empty"],
        1,
        &[(vec![17], vec![17]), (vec![0], vec![0])],
    );
    let linker = ankald_bridge::bootstrap().unwrap();
    // Each span must fit even when byte zero already differs.
    for reverse in [false, true] {
        let mut a = Asm64::new();
        a.pframe(0);
        let (left, right) = if reverse { (2, 0) } else { (0, 2) };
        a.plocal(left, 0);
        a.movi(4, 8);
        a.padd(right, left, 4);
        a.movi(4, 93);
        a.pwrite(4, 0, 1);
        a.movi(4, 17);
        a.pwrite(4, 2, 1);
        a.mov(4, 8);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[("memcmp", site)],
            &[],
            |_| &[1001, 1001, 1],
            |_| 1,
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &m["memcmp"]]).unwrap();
        let run = |n| execute_words(&image.bytes, image.code_size as usize, n, 0, stop);
        assert_eq!(run(0), Ok(0));
        assert_eq!(run(8), Ok(76));
        for n in [9, 1 << 63, u64::MAX] {
            assert!(run(n).is_err());
        }
    }
    // Read the actual tagged cursor after the callee's frame is gone.
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 0);
    a.movi(4, 65);
    a.pwrite(4, 2, 1);
    a.movi(4, 1);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(2, 2);
    a.movi(4, 32);
    a.padd(2, 2, 4);
    a.pload(4, 2, 0);
    a.pread(0, 4, 1);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let make = "__ankaRecord24m0_make";
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[48]).unwrap(),
        "main",
        &[(make, site)],
        &[],
        |_| &[1001, 1001, 1],
        |s| if s == make { 3 } else { 1 },
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &n[make]]).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(65)
    );
}

#[test]
fn link_rs031_result_references() {
    let refs = named_objects("nested");
    let deps: Vec<_> = refs
        .keys()
        .map(String::as_str)
        .filter(|&name| name != "entry")
        .collect();
    assert_eq!(deps.len(), 3);
    linked_scalar_runner(&refs)(
        "entry",
        &deps,
        2,
        &[
            (vec![2, 3], vec![1]),
            (vec![3, 3], vec![0]),
            (vec![4, 3], vec![0]),
            (vec![0x80000000, 0x7fffffff], vec![1]),
            (vec![0, 0xffffffff], vec![0]),
        ],
    );
    let views = named_objects("resview");
    assert!(views.contains_key("__ankaRecord24resultmut_choose"));
    let deps: Vec<_> = views
        .keys()
        .map(String::as_str)
        .filter(|&name| name != "inspect")
        .collect();
    linked_scalar_runner(&views)(
        "inspect",
        &deps,
        2,
        &[
            (vec![65, 0], vec![93]),
            (vec![65, 2], vec![2]),
            (vec![65, u64::MAX], vec![2]),
        ],
    );
}

#[test]
fn link_rs031_mutable_pairs() {
    let fields = named_objects("fieldref");
    let deps: Vec<_> = fields
        .keys()
        .map(String::as_str)
        .filter(|&name| name != "entry")
        .collect();
    linked_scalar_runner(&fields)(
        "entry",
        &deps,
        2,
        &[
            (vec![1, 2], vec![0]),
            (vec![2, 2], vec![0]),
            (vec![3, 2], vec![1]),
            (vec![u64::MAX, 0], vec![1]),
            (vec![0, u64::MAX], vec![0]),
        ],
    );
    let views = named_objects("pairstr");
    let rows: Vec<_> = (0..=4usize)
        .map(|mid| {
            let mut data = *b"ABCD";
            let (x, y) = data.split_at_mut(mid);
            if let Some(v) = x.last_mut() {
                *v = b'X';
            }
            if let Some(v) = y.first_mut() {
                *v = b'Y';
            }
            let lengths = (x.len() * 100 + y.len()) as u64;
            let want = data
                .into_iter()
                .fold(lengths, |v, b| v * 100 + u64::from(b));
            (vec![mid as u64], vec![want])
        })
        .collect();
    linked_scalar_runner(&views)(
        "inspect",
        &["__ankaRecord32w0x1w16x1_divide", "__ankaStep1x1_advance"],
        1,
        &rows,
    );
}

#[test]
fn link_rs031_transparent_dst() {
    let m = named_objects("dstabi");
    linked_scalar_runner(&m)(
        "entry",
        &["__ankaSlice_sub", "__ankaSlice_wrap", "inspect"],
        1,
        &[
            (vec![0], vec![0]),
            (vec![65], vec![577]),
            (vec![255], vec![767]),
        ],
    );
    let fp = named_objects("fpwide");
    for key in ["pack", "__ankaW_via"] {
        let obj = AomModule::parse(&fp[key]).unwrap();
        let sig = obj.symbols.iter().find(|s| s.name == "pack").unwrap();
        assert_eq!(sig.parameter_types, [1007, 18]);
        assert_eq!(sig.return_type, 3);
    }
    let rows: Vec<_> = [
        0u64,
        1,
        0x8000_0000_0000_0000,
        0x3ff0_0000_0000_0000,
        0x7ff8_0012_3456_789a,
        u64::MAX,
    ]
    .into_iter()
    .map(|x| (vec![x], vec![x, !x]))
    .collect();
    linked_scalar_runner(&fp)("__ankaW_via", &["pack"], 1, &rows);
    // Check saturating Rust casts across the same C boundary.
    let casts: Vec<_> = [
        0.0f64,
        -1.5,
        42.875,
        2f64.powi(80),
        f64::NAN,
        f64::INFINITY,
        f64::MAX,
    ]
    .into_iter()
    .map(|x| {
        let u = x as u128;
        (vec![x.to_bits()], vec![u as u64, (u >> 64) as u64])
    })
    .collect();
    linked_scalar_runner(&fp)("__ankaW_converted", &["convert"], 1, &casts);
}

#[test]
fn link_rs031_offsets() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let strings = named_objects("offstr");
    let items = named_objects("itemview");
    for name in ["forward", "from_table", "__ankaArray16_relay"] {
        let table = name != "__ankaArray16_relay";
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.mov(3, 8);
        if table {
            a.movi(2, 3);
            a.mov(4, 9);
        } else {
            a.mov(2, 9);
            // Only initialize the first word of each MaybeUninit slot.
            for k in 0..4 {
                a.movi(4, k * 16);
                a.padd(6, 0, 4);
                a.movi(4, 17 + k);
                a.pwrite(4, 6, 8);
            }
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        if !table {
            a.pread(4, 0, 8);
            a.mov(0, 4);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let tags: &[u64] = if table {
            &[1001, 1, 1, 1]
        } else {
            &[1001, 1, 1]
        };
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[64]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| tags,
            |s| if s == name && !table { 1001 } else { 1 },
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let mut parts = vec![main.as_slice()];
        if table {
            parts.push(&strings[name]);
            parts.push(&strings["distance"]);
        } else {
            for key in [
                "__ankaArray16_relay",
                "__ankaArray16_element",
                "__ankaArray16_identity",
            ] {
                parts.push(&items[key]);
            }
        }
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| execute_words(&image.bytes, image.code_size as usize, x, y, stop);
        if table {
            let scale = if name == "forward" { 16 } else { 1 };
            for (x, y) in [(0, 0), (3, 0), (3, 1), (2, 2)] {
                assert_eq!(run(x * scale, y * scale), Ok(x - y));
            }
            for (x, y) in [
                (scale, 2 * scale),
                (4 * scale, 0),
                (0, 4 * scale),
                (1 << 60, 0),
                (u64::MAX, 0),
            ] {
                assert!(run(x, y).is_err(), "{name} {x} {y}");
            }
            if scale == 16 {
                assert!(run(1, 0).is_err());
                assert!(run(16, 1).is_err());
            }
        } else {
            for x in 0..3 {
                assert_eq!(run(x, 3), Ok(17 + x));
            }
            for (x, y) in [(2, 2), (3, 3), (0, 0), (0, 1 << 60), (1 << 60, 3)] {
                assert!(run(x, y).is_err());
            }
        }
    }
}

#[test]
fn link_rs031_address() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut objects = named_objects("addrprobe");
    objects.extend(named_objects("expose"));
    for name in [
        "through",
        "address",
        "__ankaThin1_restore",
        "expose_void",
        "expose_unit",
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.padd(0, 0, 8);
        let read = name == "__ankaThin1_restore";
        if read {
            a.movi(4, 87);
            a.pwrite(4, 0, 1);
        }
        if name.starts_with("expose_") {
            a.cmpi(9, 0);
            a.bcc(anka::anka64::isa::Cond::Eq, 3);
            a.movi(0, 0);
            a.movi(1, 0);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        if read {
            a.pread(4, 0, 1);
            a.mov(0, 4);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |s| if s == name && read { 1001 } else { 1 },
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &objects, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x| execute_words(&image.bytes, image.code_size as usize, x, 0, stop);
        if read {
            assert_eq!(run(15), Ok(87));
        } else {
            // A supervisor returning without servicing the trap cannot silently
            // turn a missing address operation into an integer.
            let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
            let mut resumed = false;
            let mut faulted = false;
            for _ in 0..1024 {
                match c.step(&mut f) {
                    StepResult::Continue => {}
                    StepResult::Fault(fault) => {
                        assert!(resumed);
                        assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                        faulted = true;
                        break;
                    }
                    other => panic!("{other:?}"),
                }
                if c.privilege == Privilege::Supervisor && !resumed {
                    c.pc = c.event_return().unwrap();
                    resumed = true;
                }
                assert_ne!(c.pc, stop);
            }
            assert!(resumed && faulted);
            if name.starts_with("expose_") {
                assert_eq!(
                    execute_words(&image.bytes, image.code_size as usize, 0, 1, stop),
                    Ok(0)
                );
            }
            let base = run(0).unwrap();
            assert_ne!(base >> 32, 0);
            for x in [1, 7, 15, 16] {
                assert_eq!(run(x), Ok(base + x));
            }
        }
    }
}

#[test]
fn link_rs031_captured() {
    let m = named_objects("capenv");
    let deps = m
        .keys()
        .map(String::as_str)
        .filter(|&s| s != "choose")
        .collect::<Vec<_>>();
    let run = linked_scalar_runner(&m);
    let sign = 1u64 << 63;
    run(
        "choose",
        &deps,
        2,
        &[
            (vec![0, 0], vec![i32::MAX as u64]),
            (vec![0, sign], vec![i32::MIN as u64]),
            (vec![1, 0], vec![17]),
            (vec![1, sign], vec![(-17i32) as u64]),
        ],
    );
}
#[test]
fn link_rs031_cap_distances() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let objects = named_objects("distances");
    for (name, width) in [
        ("bytes", 1),
        ("halves", 2),
        ("triples", 3),
        ("words", 4),
        ("doubles", 8),
        ("quads", 16),
        ("indexed", 1),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(2, 3);
        a.mov(3, 8);
        a.mov(4, 9);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[64]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1, 1, 1],
            |_| 1,
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let mut parts = vec![main.as_slice(), &objects[name]];
        if name == "indexed" {
            parts.push(&objects["words"]);
        }
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| execute_words(&image.bytes, image.code_size as usize, x, y, stop);
        for (x, y) in [(0, 0), (3, 0), (3, 1), (2, 2)] {
            assert_eq!(run(x * width, y * width), Ok(x - y), "{name}");
        }
        for (x, y) in [
            (width, 2 * width),
            (4 * width, 0),
            (0, 4 * width),
            (1 << 62, 0),
            (u64::MAX, 0),
        ] {
            assert!(run(x, y).is_err(), "{name} {x} {y}");
        }
        if width > 1 {
            assert!(run(1, 0).is_err());
            assert!(run(width, 1).is_err());
        }
    }
}

#[test]
fn link_rs031_cap_fields() {
    let m = named_objects("capfields");
    let run = linked_scalar_runner(&m);
    for (name, args, value) in [
        ("moved", vec![41], 42),
        ("both", vec![83, 12], 71),
        ("read", vec![61], 61),
    ] {
        let deps = m
            .keys()
            .map(String::as_str)
            .filter(|s| !matches!(*s, "moved" | "both" | "read"))
            .collect::<Vec<_>>();
        run(name, &deps, args.len(), &[(args, vec![value])]);
    }
}

#[test]
fn link_rs031_take() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let m = named_objects("takeiter");
    let raw = named_objects("rawagg");
    for iter in [true, false] {
        let mut a = Asm64::new();
        a.pframe(0);
        let name = if iter {
            "__ankaRecord32i0_relay"
        } else {
            "pass"
        };
        a.plocal(0, 2);
        if iter {
            // The logical iterator and count use 24 bytes. Its separate tagged
            // pointer cell starts at the next 16-byte boundary.
            a.plocal(2, 3);
            a.plocal(6, 4);
            a.movi(4, 73);
            a.pwrite(4, 6, 1);
            a.movi(4, 32);
            a.padd(10, 2, 4);
            a.pstore(6, 10, 0);
            a.movi(4, 0);
            a.pwrite(4, 2, 8);
            a.movi(4, 8);
            a.padd(10, 2, 4);
            a.pwrite(8, 10, 8);
            a.movi(4, 16);
            a.padd(10, 2, 4);
            a.movi(4, 13);
            a.pwrite(4, 10, 8);
            a.mov(4, 9);
        } else {
            a.pwrite(8, 0, 8);
            a.movi(4, 16);
            a.padd(6, 0, 4);
            a.pwrite(9, 6, 8);
        }
        // A register-only call must clear both packet lanes.
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(0, 2);
        if iter {
            a.movi(4, 32);
            a.padd(10, 0, 4);
            a.pload(6, 10, 0);
            a.pread(4, 6, 1);
        } else {
            a.pread(4, 0, 8);
        }
        for off in if iter { &[8, 16, 24][..] } else { &[8, 16][..] } {
            a.movi(12, *off);
            a.padd(10, 0, 12);
            a.pread(6, 10, 8);
            a.movi(12, 8);
            a.shl(4, 4, 12);
            a.or(4, 4, 6);
        }
        a.mov(0, 4);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let tags: &[u64] = if iter { &[1001, 1001, 1] } else { &[1001] };
        let sizes: &[usize] = if iter { &[48, 48, 16] } else { &[32] };
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, sizes).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| tags,
            |s| if s == name { 3 } else { 1 },
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend(if iter { &m } else { &raw }.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| execute_words(&image.bytes, image.code_size as usize, x, y, stop);
        if iter {
            for (len, limit) in [(1, 0), (3, 2), (16, 23)] {
                assert_eq!(
                    run(len, limit),
                    Ok((73 << 24) | (len << 16) | (13 << 8) | limit)
                );
            }
            assert!(run(17, 2).is_err());
        } else {
            assert_eq!(run(37, 99), Ok((37 << 16) | (42 << 8) | 99));
        }
    }
}

#[test]
fn link_rs031_pointer_elements() {
    let m = named_objects("ptriter");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in [
        "__ankaThin0_read",
        "__ankaThin0_from_slice",
        "__ankaThin0_advance",
        "__ankaRecord24p0_relay",
    ] {
        let direct = name != "__ankaRecord24p0_relay";
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(2, 2);
        for k in 0..2 {
            a.plocal(6, 3 + k);
            a.movi(4, 37 + k as i32);
            a.pwrite(4, 6, 1);
            a.pstore(6, 2, 16 * k as i32);
        }
        if direct {
            a.pmov(0, 2);
            a.mov(2, 8);
            a.mov(3, 9);
        } else {
            a.plocal(0, 5);
            a.mov(4, 8);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        if !direct {
            // Recover the backing table through the returned iterator tag.
            a.plocal(2, 5);
            a.pload(6, 2, 32);
            a.pload(0, 6, 16);
        }
        a.pread(4, 0, 1);
        if !direct {
            for offset in [8, 16] {
                a.movi(12, offset);
                a.padd(10, 2, 12);
                a.pread(6, 10, 8);
                a.movi(12, 8);
                a.shl(4, 4, 12);
                a.or(4, 4, 6);
            }
        }
        a.mov(0, 4);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let tags: &[u64] = if direct {
            &[1001, 1, 1]
        } else {
            &[1001, 1001, 1]
        };
        let sizes: &[usize] = if direct {
            &[32, 16, 16]
        } else {
            &[32, 16, 16, 48]
        };
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, sizes).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| tags,
            |s| {
                if s != name {
                    1
                } else if direct {
                    1001
                } else {
                    3
                }
            },
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let mut parts = vec![main.as_slice(), &m[name]];
        if name == "__ankaThin0_advance" {
            parts.push(&m["__ankaPtrIter_begin"]);
        }
        if name == "__ankaThin0_from_slice" {
            parts.push(&m["__ankaPtrIter_begin"]);
            parts.push(&m["__ankaThin0_read"]);
        }
        if !direct {
            parts.push(&m["__ankaPtrIter_identity"]);
            parts.push(&m["__ankaRecord24p0_pass"]);
            parts.push(&m["__ankaRecord24p0_wrap"]);
        }
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| execute_words(&image.bytes, image.code_size as usize, x, y, stop);
        if direct {
            assert_eq!(run(2, 0), Ok(37));
            assert_eq!(run(2, 1), Ok(38));
            if name == "__ankaThin0_advance" {
                assert_eq!(run(1, 0), Ok(37));
                assert_eq!(run(2, u64::MAX), Ok(38));
                assert!(run(3, 0).is_err());
                continue;
            }
            for (len, i) in [(0, 0), (1, 1), (2, 2), (2, 1 << 61), (2, u64::MAX)] {
                assert!(run(len, i).is_err());
            }
        } else {
            assert_eq!(run(2, 0), Ok((38 << 16) | (2 << 8)));
        }
        assert!(run(3, 0).is_err());
        assert!(run(1 << 60, 0).is_err());
    }
}

#[test]
fn link_rs031_float_sign_output() {
    let m = named_objects("mixedout");
    for name in ["call", "set_sign"] {
        let obj = AomModule::parse(&m[name]).unwrap();
        let sig = obj.symbols.iter().find(|s| s.name == "set_sign").unwrap();
        assert_eq!(sig.parameter_types, [18, 1007]);
        assert_eq!(sig.return_type, 18);
    }
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.mov(0, 8);
    a.plocal(2, 2);
    a.movi(4, 4);
    a.padd(6, 2, 4);
    a.movi(4, 71);
    a.pwrite(4, 6, 4);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(2, 2);
    a.pread(4, 2, 8);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[16]).unwrap(),
        "main",
        &[("call", site)],
        &[],
        |_| &[1, 1001],
        |_| 1,
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &m["call"], &m["set_sign"]]).unwrap();
    for x in [
        0,
        1 << 63,
        1f64.to_bits(),
        (-1f64).to_bits(),
        0xfff8000000000042,
    ] {
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, x, 0);
        for _ in 0..1024 {
            assert!(matches!(c.step(&mut f), StepResult::Continue));
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        assert!(c.return_stack.is_empty());
        assert_eq!(c.r[0], x);
        assert_eq!(
            c.r[4],
            (71 << 32) | if x >> 63 == 0 { 1 } else { u32::MAX as u64 }
        );
    }
}

#[test]
fn link_rs031_stride_fp() {
    let m = named_objects("widetofp");
    let run = linked_scalar_runner(&m);
    for (name, callee, tag) in [
        ("via64", "signed64", 18),
        ("via32", "unsigned32", 17),
        ("via16", "signed16", 16),
        ("__ankaW_via128", "unsigned128", 19),
    ] {
        for key in [name, callee] {
            let obj = AomModule::parse(&m[key]).unwrap();
            let sig = obj.symbols.iter().find(|s| s.name == callee).unwrap();
            assert_eq!(sig.parameter_types, [1007]);
            assert_eq!(sig.return_type, tag);
        }
        let values = [
            0u128,
            1,
            u128::MAX,
            1 << 127,
            (1 << 80) + (1 << 27) + 7,
            0x123456789abcdef0_0123456789abcdef,
        ];
        // Binary16 and binary128 use exact bit patterns since the host
        // test crate does not enable unstable float types.
        let count = if tag == 19 { 4 } else { values.len() };
        let rows: Vec<_> = values
            .into_iter()
            .take(count)
            .map(|x| {
                let expected = match tag {
                    18 => vec![(x as i128 as f64).to_bits()],
                    17 => vec![u64::from((x as f32).to_bits())],
                    16 => vec![match x as i128 {
                        0 => 0,
                        1 => 0x3c00,
                        -1 => 0xbc00,
                        n if n < 0 => 0xfc00,
                        _ => 0x7c00,
                    }],
                    _ => match x {
                        0 => vec![0, 0],
                        1 => vec![0, 0x3fff000000000000],
                        u128::MAX => vec![0, 0x407f000000000000],
                        _ => vec![0, 0x407e000000000000],
                    },
                };
                (vec![x as u64, (x >> 64) as u64], expected)
            })
            .collect();
        run(name, &[callee], 2, &rows);
    }
}

#[test]
fn link_rs031_stride_iter() {
    let mut m = named_objects("strideiter");
    m.extend(named_objects("moveiter"));
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, callee, width) in [
        ("len1", "__ankaByteIter_bytes", 1),
        ("len2", "__ankaIter2_halves", 2),
        ("len3", "__ankaIter3_triples", 3),
        ("len4", "__ankaIter4_words", 4),
        ("len8", "__ankaIter8_doubles", 8),
        ("len16", "__ankaIter16_quads", 16),
        ("put", "__ankaIterMut4_transfer", 4),
        ("__ankaRecord24m0x1_relay", "__ankaRecord24m0x1_count", 1),
        ("get", "__ankaIter4_words", 4),
        (
            "__ankaRecord24i0x4_relay",
            "__ankaRecord24i0x4_enumerate",
            4,
        ),
    ] {
        let record = name.ends_with("relay");
        let mut a = Asm64::new();
        a.pframe(0);
        let base = if record { 2 } else { 0 };
        a.plocal(base, 2);
        if width == 4 || record {
            for k in 0..3 {
                a.movi(4, 4 * k);
                a.padd(6, base, 4);
                a.movi(4, 91 + k);
                a.pwrite(4, 6, 4);
            }
        }
        a.mov(base + 2, 8);
        if record {
            a.plocal(0, 3);
        } else if matches!(name, "get" | "put") {
            a.mov(3, 9);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        if record {
            a.plocal(2, 3);
            a.pload(6, 2, 32);
            a.pread(0, 6, 4);
            for offset in [8, 16] {
                a.movi(12, offset);
                a.padd(10, 2, 12);
                a.pread(6, 10, 8);
                a.movi(12, 8);
                a.shl(0, 0, 12);
                a.or(0, 0, 6);
            }
        }
        if name == "put" {
            a.plocal(2, 2);
            a.pread(0, 2, 8);
            a.movi(12, 8);
            a.padd(2, 2, 12);
            a.pread(4, 2, 4);
            a.movi(12, 48);
            a.shl(4, 4, 12);
            a.or(0, 0, 4);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let tags: &[u64] = if record {
            &[1001, 1001, 1]
        } else if matches!(name, "get" | "put") {
            &[1001, 1, 1]
        } else {
            &[1001, 1]
        };
        let sizes: &[usize] = if record { &[32, 48] } else { &[32] };
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, sizes).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| tags,
            |s| if s == name && record { 3 } else { 1 },
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let mut parts = vec![main.as_slice(), &m[name], &m[callee]];
        if name == "put" {
            parts.extend(
                m.iter()
                    .filter(|(key, _)| key.starts_with("__ankaR_"))
                    .map(|(_, v)| v.as_slice()),
            );
        }
        if record && width == 4 {
            parts.push(&m["__ankaRecord24i0x4_again"]);
        }
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| execute_words(&image.bytes, image.code_size as usize, x, y, stop);
        if record {
            assert_eq!(run(3, 0), Ok((91 << 16) | (3 << 8)));
        } else if name == "put" {
            assert_eq!(run(3, 1), Ok((93u64 << 48) | (123 << 32) | 91));
            assert!(run(2, 2).is_err());
            assert!(run(0, 0).is_err());
            assert!(run(3, 1 << 62).is_err());
        } else if name == "get" {
            assert_eq!(run(3, 2), Ok(93));
            assert!(run(2, 2).is_err());
            assert!(run(3, 1 << 62).is_err());
        } else {
            for n in [0, 1, 32 / width] {
                assert_eq!(run(n, 0), Ok(n), "{name}");
            }
        }
        assert!(run(32 / width + 1, 0).is_err(), "{name}");
        assert!(
            run((u64::MAX / width).saturating_add(1), 0).is_err(),
            "{name}"
        );
    }
}

#[test]
fn link_rs031_stride_literal_copy() {
    let mut m = named_objects("litcopy");
    let main = m.remove("main").unwrap();
    let stop = AomModule::parse(&main).unwrap().header.code_size - 4;
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut parts = vec![main.as_slice()];
    parts.extend(m.values().map(Vec::as_slice));
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok((-5.25f64).to_bits())
    );
}
#[test]
fn link_rs031_named_static() {
    let m = named_objects("stockuse");
    let defs = named_objects("stock");
    let mut a = Asm64::new();
    a.pframe(0);
    a.mov(0, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[("lookup", site)],
        &[],
        &[1],
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let other = defs.iter().find(|(s, _)| s.as_str() != "WORDS").unwrap().1;
    let parts: [&[u8]; 4] = [&main, &m["lookup"], &defs["WORDS"], other];
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    let run = |n| execute_words(&image.bytes, image.code_size as usize, n, 0, stop);
    assert_eq!(run(0), Ok(28));
    assert_eq!(run(127), Ok(1246));
    assert!(run(128).is_err());
    assert!(run(1 << 63).is_err());
    assert!(ankald_bridge::link_modules(&linker, &parts[..3]).is_err());
    let wrong = super::rs02::emit_static("WORDS", &[0; 254]).unwrap();
    assert!(ankald_bridge::link_modules(&linker, &[&main, &m["lookup"], &wrong, other]).is_err());
}
#[test]
fn link_rs031_named_mut_return() {
    let m = named_objects("aggmove");
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.movi(4, 1);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[176, 16]).unwrap(),
        "main",
        &[("update", site)],
        &[],
        |_| &[1001, 1001, 1],
        |_| 1,
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_modules(
        &linker,
        &[&main, &m["update"], &m["__ankaMutArray168_relay"]],
    )
    .unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(99)
    );
}

#[test]
fn link_rs031_layout_transport() {
    let modules = named_objects("layoutabi");
    let run = linked_scalar_runner(&modules);
    run(
        "relay",
        &["status", "decode"],
        1,
        &[(vec![0], vec![81]), (vec![1], vec![37])],
    );
    run(
        "check",
        &["choice"],
        1,
        &[(vec![0], vec![17]), (vec![1], vec![91])],
    );
    run("zst", &["empty"], 1, &[(vec![45], vec![45])]);
}

// CLIF alone can express an uninitialized payload without invoking Rust UB.
// Copy it twice, then conditionally initialize the destination. A read on
// the missing path must fault even though the placeholder happens to be 0.
#[test]
fn link_rs031_layout_stack() {
    use super::rs02::{Returns, Scalar, emit_rs02};
    use cranelift_codegen::{
        cursor::{Cursor, FuncCursor},
        ir::{AbiParam, Function, InstBuilder, StackSlotData, StackSlotKind, types::I64},
    };
    let mut f = Function::new();
    f.signature.params.push(AbiParam::new(I64));
    f.signature.returns.push(AbiParam::new(I64));
    let [start, write, end] = std::array::from_fn(|_| {
        let b = f.dfg.make_block();
        f.layout.append_block(b);
        b
    });
    let cond = f.dfg.append_block_param(start, I64);
    let [src, tmp, dst] = std::array::from_fn(|_| {
        f.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 3))
    });
    let mut c = FuncCursor::new(&mut f);
    c.goto_bottom(start);
    c.ins().stack_store(cond, src, 0);
    let v = c.ins().stack_load(I64, src, 8);
    c.ins().stack_store(v, tmp, 8);
    let w = c.ins().stack_load(I64, tmp, 8);
    c.ins().stack_store(w, dst, 8);
    c.ins().brif(cond, write, &[], end, &[]);
    c.goto_bottom(write);
    c.ins().stack_store(cond, dst, 8);
    c.ins().jump(end, &[]);
    c.goto_bottom(end);
    let result = c.ins().stack_load(I64, dst, 8);
    c.ins().return_(&[result]);
    let int = Scalar::Int(64, false);
    let obj = emit_rs02(
        &f,
        "payload",
        &[Some(int)],
        &Returns::Scalars(vec![int]),
        false,
        false,
        false,
        false,
        &Default::default(),
        &Default::default(),
    )
    .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.mov(0, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[("payload", site)],
        &[],
        &[1],
    )
    .unwrap();
    let main = if AomModule::parse(&obj).unwrap().interface.is_empty() {
        main
    } else {
        super::rs02::tc144(main).unwrap()
    };
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &obj]).unwrap();
    let run = |n| execute_words(&image.bytes, image.code_size as usize, n, 0, stop);
    assert_eq!(run(93), Ok(93));
    assert!(run(0).is_err());
}

#[test]
fn link_rs031_layout_loop_borrow() {
    use super::rs02::{Returns, Scalar, emit_rs02};
    use cranelift_codegen::{
        cursor::{Cursor, FuncCursor},
        ir::{AbiParam, Function, InstBuilder, StackSlotData, StackSlotKind, types::I64},
    };
    let mut f = Function::new();
    f.signature
        .params
        .extend([AbiParam::new(I64), AbiParam::new(I64)]);
    f.signature.returns.push(AbiParam::new(I64));
    let [start, header, body, end] = std::array::from_fn(|_| {
        let b = f.dfg.make_block();
        f.layout.append_block(b);
        b
    });
    let ptr = f.dfg.append_block_param(start, I64);
    let n = f.dfg.append_block_param(start, I64);
    let count = f.dfg.append_block_param(header, I64);
    let slot = f.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
    let mut c = FuncCursor::new(&mut f);
    c.goto_bottom(start);
    c.ins().stack_store(ptr, slot, 0);
    c.ins().jump(header, &[n.into()]);
    c.goto_bottom(header);
    c.ins().brif(count, body, &[], end, &[]);
    c.goto_bottom(body);
    let next = c.ins().iadd_imm(count, -1);
    c.ins().jump(header, &[next.into()]);
    c.goto_bottom(end);
    let result = c.ins().stack_load(I64, slot, 0);
    c.ins().return_(&[result]);
    let borrow = Scalar::Ref {
        bits: 64,
        mutable: true,
    };
    let obj = emit_rs02(
        &f,
        "carry",
        &[Some(borrow), Some(Scalar::Int(64, false))],
        &Returns::Scalars(vec![borrow]),
        false,
        false,
        false,
        false,
        &Default::default(),
        &Default::default(),
    )
    .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 0);
    a.mov(2, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.movi(4, 91);
    a.pwrite(4, 0, 8);
    a.plocal(2, 0);
    a.pread(0, 2, 8);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[("carry", site)],
        &[],
        |_| &[1001, 1],
        |s| if s == "carry" { 1001 } else { 1 },
    )
    .unwrap();
    let main = if AomModule::parse(&obj).unwrap().interface.is_empty() {
        main
    } else {
        super::rs02::tc144(main).unwrap()
    };
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &obj]).unwrap();
    for n in [0, 1, 12] {
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, n, 0, stop),
            Ok(91)
        );
    }
}

#[test]
fn link_rs031_pairabi() {
    let modules = named_objects("pairabi");
    let run = linked_scalar_runner(&modules);
    run(
        "relay",
        &["__ankaPm16_u32_split", "apply"],
        1,
        &[(vec![0], vec![7]), (vec![74], vec![81])],
    );
    run(
        "shared",
        &["__ankaPi16_r0x64_reverse", "readback"],
        1,
        &[(vec![2], vec![u64::MAX]), (vec![94], vec![91])],
    );
    let (x, y) = (0x8877665544332211u64, 0xfedcba9876543210u64);
    run(
        "words",
        &[],
        2,
        &[
            (
                vec![x, y],
                vec![0x8877665576543210u64.wrapping_sub(0xfedcba9844332211)],
            ),
            (vec![0, u64::MAX], vec![0x1ffffffff]),
        ],
    );
}

#[test]
fn link_rs031_pairabi_cross() {
    use super::rs02::{Returns, Scalar, emit_rs02};
    use cranelift_codegen::{
        cursor::{Cursor, FuncCursor},
        ir::{
            AbiParam, Function, InstBuilder, StackSlotData, StackSlotKind,
            types::{I32, I64},
        },
    };
    let int = Scalar::Int(64, false);
    let mut f = Function::new();
    f.signature
        .params
        .extend([AbiParam::new(I64), AbiParam::new(I64)]);
    f.signature.returns.push(AbiParam::new(I64));
    let b = f.dfg.make_block();
    f.layout.append_block(b);
    let [x, y] = std::array::from_fn(|_| f.dfg.append_block_param(b, I64));
    let s = f.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 3));
    let mut c = FuncCursor::new(&mut f);
    c.goto_bottom(b);
    let v = c.ins().iconcat(x, y);
    c.ins().stack_store(v, s, 0);
    let r = c.ins().stack_load(I64, s, 5);
    c.ins().return_(&[r]);
    let obj = emit_rs02(
        &f,
        "cross",
        &[Some(int), Some(int)],
        &Returns::Scalars(vec![int]),
        false,
        false,
        false,
        false,
        &Default::default(),
        &Default::default(),
    )
    .unwrap();
    let modules = std::collections::BTreeMap::from([("cross".into(), obj)]);
    linked_scalar_runner(&modules)(
        "cross",
        &[],
        2,
        &[(
            vec![0x7766554433221100, 0xffeeddccbbaa9988],
            vec![0xccbbaa9988776655],
        )],
    );
    let mut g = Function::new();
    g.signature.params.push(AbiParam::new(I64));
    g.signature.returns.push(AbiParam::new(I32));
    let b = g.dfg.make_block();
    g.layout.append_block(b);
    let x = g.dfg.append_block_param(b, I64);
    let s = g.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
    let mut c = FuncCursor::new(&mut g);
    c.goto_bottom(b);
    c.ins().stack_store(x, s, 0);
    let r = c.ins().stack_load(I32, s, 2);
    c.ins().return_(&[r]);
    let err = emit_rs02(
        &g,
        "invalid",
        &[Some(Scalar::Ref {
            bits: 64,
            mutable: false,
        })],
        &Returns::Scalars(vec![Scalar::Int(32, false)]),
        false,
        false,
        false,
        false,
        &Default::default(),
        &Default::default(),
    )
    .unwrap_err();
    assert!(err.contains("unknown stack value"), "{err}");
}

#[test]
fn link_rs031_wrapabi() {
    let modules = named_objects("wrapabi");
    let run = linked_scalar_runner(&modules);
    run(
        "filled",
        &["memset", "fill_bytes"],
        2,
        &[
            (vec![12, 0], vec![0x0607080c]),
            (vec![0x12a, 2], vec![0x062a2b2a]),
            (vec![u64::MAX, 3], vec![0xffff00ff]),
        ],
    );
    run(
        "copied",
        &["memcpy", "copy_bytes"],
        2,
        &[
            (vec![12, 0], vec![0x06070809]),
            (vec![12, 2], vec![0x0607020d]),
            (vec![12, 4], vec![0x0403020d]),
        ],
    );
    run(
        "shifted",
        &["memmove", "memcpy", "copy_bytes"],
        2,
        &[
            (vec![12, 0], vec![0x0403020c]),
            (vec![12, 3], vec![0x03020c0c]),
        ],
    );
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 0);
    a.movi(4, 11);
    a.pwrite(4, 0, 8);
    a.movi(6, 4);
    a.padd(6, 0, 6);
    a.movi(4, 37);
    a.pwrite(4, 6, 4);
    a.mov(2, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[("drain", site)],
        &[],
        &[1001, 1],
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &modules["drain"], &modules["bump"]])
        .unwrap();
    let run = |n| execute_words(&image.bytes, image.code_size as usize, n, 0, stop);
    assert_eq!(run(0), Ok(0));
    assert_eq!(run(1), Ok(1200));
    assert_eq!(run(2), Ok(3812));
    assert!(run(9).is_err());

    // The C fill uses R3 for n. The returned pair must still designate
    // the interior destination even on a zero-byte fill.
    {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 0);
        a.movi(4, 8);
        a.padd(0, 0, 4);
        a.movi(4, 93);
        a.pwrite(4, 0, 8);
        a.movi(2, 0x12a);
        a.mov(3, 8);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.pread(4, 0, 1);
        a.mov(0, 4);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[("memset", site)],
            &[],
            |_| &[1001, 1, 1],
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let image = ankald_bridge::link_modules(
            &linker,
            &[&main, &modules["memset"], &modules["fill_bytes"]],
        )
        .unwrap();
        let run = |n| execute_words(&image.bytes, image.code_size as usize, n, 0, stop);
        assert_eq!(run(0), Ok(93));
        assert_eq!(run(8), Ok(42));
        for n in [9, 1 << 63, u64::MAX] {
            assert!(run(n).is_err());
        }
    }
    // Either span can be shorter. Read the tagged destination after return.
    for reverse in [false, true] {
        let mut a = Asm64::new();
        a.pframe(0);
        let (left, right) = if reverse { (2, 0) } else { (0, 2) };
        a.plocal(left, 0);
        a.movi(4, 8);
        a.padd(right, left, 4);
        a.movi(4, 93);
        a.pwrite(4, 0, 8);
        a.movi(4, 17);
        a.pwrite(4, 2, 8);
        a.mov(4, 8);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.pread(4, 0, 1);
        a.mov(0, 4);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[("memcpy", site)],
            &[],
            |_| &[1001, 1001, 1],
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let image = ankald_bridge::link_modules(
            &linker,
            &[&main, &modules["memcpy"], &modules["copy_bytes"]],
        )
        .unwrap();
        let run = |n| execute_words(&image.bytes, image.code_size as usize, n, 0, stop);
        assert_eq!(run(0), Ok(93));
        assert_eq!(run(8), Ok(17));
        for n in [9, 1 << 63, u64::MAX] {
            assert!(run(n).is_err());
        }
    }
}

#[test]
fn link_rs031_fieldabi() {
    let modules = named_objects("fieldabi");
    let run = linked_scalar_runner(&modules);
    run(
        "packet",
        &["edit", "read"],
        1,
        &[(vec![0], vec![0x70009]), (vec![255], vec![0x7ff09])],
    );
    run(
        "through",
        &["__ankaRawCast1x1_byte"],
        1,
        &[
            (vec![0x12345678], vec![0x12345625]),
            (vec![u64::MAX], vec![u64::MAX - 218]),
        ],
    );
    let linker = ankald_bridge::bootstrap().unwrap();
    for (entry, deps, tags) in [
        ("load", &["__ankaRawCast0x4_wide"][..], &[1001, 1][..]),
        (
            "at",
            &["__ankaRawCast1x8_word", "__ankaRawCast1x1_byte"][..],
            &[1001, 1, 1][..],
        ),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 0);
        a.movi(4, 0x1234);
        a.pwrite(4, 0, 8);
        a.mov(2, 8);
        a.mov(3, 9);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = typed_module(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[(entry, site)],
            &[],
            tags,
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let mut parts = vec![main.as_slice(), modules[entry].as_slice()];
        parts.extend(deps.iter().map(|&n| modules[n].as_slice()));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |n, i| execute_words(&image.bytes, image.code_size as usize, n, i, stop);
        if entry == "load" {
            assert_eq!(run(4, 0), Ok(0x1234));
            assert!(run(3, 0).is_err());
        } else {
            assert_eq!(run(6, 5), Ok(81));
            assert!(run(6, 6).is_err());
            assert!(run(0, 0).is_err());
            assert!(run(6, u64::MAX).is_err());
        }
    }

    // The trailing byte is accessible to the parent but outside the field.
    let mut a = Asm64::new();
    a.pframe(0);
    a.mov(0, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[("guarded", site)],
        &[],
        &[1],
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let image = ankald_bridge::link_modules(
        &linker,
        &[
            &main,
            &modules["guarded"],
            &modules["update_field"],
            &modules["at"],
            &modules["__ankaRawCast1x8_word"],
            &modules["__ankaRawCast1x1_byte"],
        ],
    )
    .unwrap();
    let run = |i| execute_words(&image.bytes, image.code_size as usize, i, 0, stop);
    assert_eq!(run(5), Ok(0x75109));
    assert!(run(6).is_err());
}

#[test]
fn link_rs031_zipid() {
    let modules = named_objects("zipid");
    let name = "__ankaRecord48m0x4i16x4_relay";
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    // Two disjoint arrays. The second iterator begins one element in.
    a.plocal(2, 4);
    for (slot, tag, value, skip) in [(2, 48, 11, 0), (3, 64, 29, 4)] {
        a.plocal(4, slot);
        a.movi(12, skip);
        a.padd(4, 4, 12);
        a.movi(6, value);
        a.pwrite(6, 4, 4);
        a.pstore(4, 2, tag);
    }
    for (off, n) in [(0, 0), (8, 2), (16, 0), (24, 1), (32, 0), (40, 1)] {
        a.movi(12, off);
        a.padd(10, 2, 12);
        a.movi(6, n);
        a.pwrite(6, 10, 8);
    }
    a.plocal(0, 5);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(2, 5);
    a.pload(4, 2, 48);
    a.pload(6, 2, 64);
    a.pread(0, 4, 4);
    a.pread(1, 6, 4);
    a.add(0, 0, 1);
    a.pwrite(0, 4, 4);
    a.plocal(4, 2);
    a.pread(0, 4, 4);
    for off in [8, 24, 40] {
        a.movi(12, off);
        a.padd(10, 2, 12);
        a.pread(4, 10, 8);
        a.movi(12, 8);
        a.shl(0, 0, 12);
        a.or(0, 0, 4);
    }
    a.pread(1, 6, 4);
    a.movi(12, 8);
    a.shl(0, 0, 12);
    a.or(0, 0, 1);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[16, 16, 80, 80]).unwrap(),
        "main",
        &[(name, site)],
        &[],
        |_| &[1001, 1001],
        |s| if s == name { 3 } else { 1 },
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let image = ankald_bridge::link_modules(
        &linker,
        &[
            &main,
            &modules[name],
            &modules["__ankaRecord48m0x4i16x4_again"],
        ],
    )
    .unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(0x280201011d)
    );
}

#[test]
fn link_rs031_zipraw() {
    let modules = named_objects("zipraw");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["round", "step", "forwarded"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 0);
        a.movi(4, 0);
        a.pwrite(4, 0, 8);
        a.movi(12, 5);
        a.padd(6, 0, 12);
        a.movi(4, 77);
        a.pwrite(4, 6, 1);
        a.mov(2, 8);
        let tags: &[u64] = if name == "step" {
            a.plocal(4, 2);
            a.movi(6, 0x1234);
            a.pwrite(6, 4, 8);
            a.mov(6, 8);
            a.mov(7, 9);
            &[1001, 1, 1001, 1, 1]
        } else {
            a.mov(3, 9);
            &[1001, 1, 1]
        };
        let site = a.here() as u64 * 4;
        a.call(0);
        if name == "step" {
            a.plocal(2, 0);
            a.pread(0, 2, 2);
            a.plocal(2, 2);
            a.pread(4, 2, 2);
            a.add(0, 0, 4);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = typed_module(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[(name, site)],
            &[],
            tags,
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let mut parts = vec![
            main.as_slice(),
            modules[name].as_slice(),
            if name == "forwarded" {
                &modules["__ankaStep1x1_unsigned"]
            } else {
                &modules["__ankaStep1x8_offset"]
            },
            &modules["__ankaRawCast1x1_to_byte"],
        ];
        if name == "forwarded" {
            parts.push(&modules["__ankaStep1x1_signed"]);
        }
        if name == "step" {
            parts.extend([
                modules["__ankaStep0x8_source"].as_slice(),
                modules["__ankaRawCast0x1_from_byte"].as_slice(),
            ]);
        }
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |n, i| execute_words(&image.bytes, image.code_size as usize, n, i, stop);
        if name == "step" {
            assert_eq!(run(1, 0), Ok(0x1234 + 0x34));
            assert_eq!(run(1, 1), Ok(0x1234 + 0x1200));
            assert!(run(1, 8).is_err());
            assert!(run(1, u64::MAX).is_err());
        } else {
            for i in [0, 5, 8, 100, u64::MAX] {
                assert_eq!(run(1, i), Ok(77));
            }
            assert!(run(0, 5).is_err());
        }
    }
}

#[test]
fn link_rs031_partsum() {
    let modules = named_objects("partsum");
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    // Leave one slot unused at the beginning. The next four tagged
    // entries point to Zero(7), Num(0), Copy of length 3 and Num(65535).
    a.plocal(0, 2);
    a.movi(12, 16);
    a.padd(0, 0, 12);
    for (i, (tag, offset, n, width)) in
        [(0, 8, 7, 8), (1, 2, 0, 2), (2, 16, 3, 8), (1, 2, 65535, 2)]
            .into_iter()
            .enumerate()
    {
        a.plocal(2, 3 + i as u32);
        a.pstore(2, 0, 16 * i as i32);
        a.movi(4, tag);
        a.pwrite(if i == 0 { 9 } else { 4 }, 2, 2);
        a.movi(12, offset);
        a.padd(10, 2, 12);
        a.movi(4, n);
        a.pwrite(4, 10, width);
    }
    a.plocal(2, 5);
    a.plocal(4, 7);
    a.pstore(4, 2, 32);
    a.mov(2, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    let stop = a.here() as u64 * 4;
    a.punframe();
    a.ret();
    let name = "sum_parts";
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[80, 32, 32, 48, 32, 16]).unwrap(),
        "main",
        &[(name, site)],
        &[],
        |_| &[1001, 1],
        |_| 1,
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    for (n, tag, expected) in [
        (1, 3, None),
        (0, 0, Some(0)),
        (1, 0, Some(7)),
        (2, 0, Some(8)),
        (3, 0, Some(11)),
        (4, 0, Some(16)),
        (5, 0, None),
        (1u64 << 60, 0, None),
    ] {
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, n, tag);
        let mut done = false;
        for _ in 0..20000 {
            let pc = c.pc;
            let step = c.step(&mut f);
            if let StepResult::Fault(_) = step {
                assert!(
                    expected.is_none(),
                    "{n} {pc} {step:?} {:?} {:?}",
                    c.return_stack,
                    &c.r[..13]
                );
                done = true;
                break;
            }
            assert!(matches!(step, StepResult::Continue));
            ankald_bridge::service_literal(&mut c, &f);
            if c.pc == stop {
                assert_eq!(Some(c.r[0]), expected, "{n}");
                done = true;
                break;
            }
        }
        assert!(done);
    }
}

#[test]
fn link_rs031_takewhile() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "printable_prefix";
    let m = named_objects("takewhile");
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.pwrite(8, 0, 8);
    a.mov(2, 9);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    let stop = a.here() as u64 * 4;
    a.punframe();
    a.ret();
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[16]).unwrap(),
        "main",
        &[(name, site)],
        &[],
        |_| &[1001, 1],
        |_| 1,
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &m, name);
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    for bytes in [
        b"" as &[u8],
        b"abc",
        b" a~",
        b"a\0x",
        b"a'b",
        b"\\",
        b"XX\"x",
        b"\x7f",
        b"X\x80",
        b"12345678",
    ] {
        // Printable padding catches scans beyond the logical end.
        let mut b = [b'x'; 8];
        b[..bytes.len()].copy_from_slice(bytes);
        let (mut c, mut f) = machine(
            &image.bytes,
            image.code_size as usize,
            u64::from_le_bytes(b),
            bytes.len() as u64,
        );
        let mut done = false;
        for _ in 0..30000 {
            let pc = c.pc;
            let step = c.step(&mut f);
            assert!(
                matches!(step, StepResult::Continue),
                "{bytes:?} {pc} {step:?} {:?}",
                &c.r[..13]
            );
            ankald_bridge::service_literal(&mut c, &f);
            if c.pc == stop {
                assert_eq!(
                    c.r[0],
                    bytes
                        .iter()
                        .take_while(|&&b| (32..=126).contains(&b) && !b"\\'\"".contains(&b))
                        .count() as u64,
                    "{bytes:?}"
                );
                done = true;
                break;
            }
        }
        assert!(done);
    }
}

#[test]
fn link_rs031_zipdesc() {
    let modules = named_objects("zipdesc");
    let linker = ankald_bridge::bootstrap().unwrap();
    let make = "__ankaRecord48dsc0dsc16_make_zip";
    let advance = "__ankaOptPair0x0_advance_zip";
    for (x, y) in [(3, 2), (1, 3), (0, 2), (3, 0)] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 4);
        a.plocal(2, 2);
        a.movi(4, x);
        a.plocal(6, 3);
        a.plocal(10, 5);
        a.movi(8, y);
        a.pwrite(8, 10, 8);
        // The hidden result occupies R0:R1. The second count spills to local 5.
        let mut sites = vec![(make, a.here() as u64 * 4)];
        a.call(0);
        for _ in 0..x.min(y) + 2 {
            a.plocal(0, 4);
            a.movi(10, 0);
            a.movi(11, 0);
            sites.push((advance, a.here() as u64 * 4));
            a.call(0);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 48, 80, 16]).unwrap(),
            "main",
            &sites,
            &[],
            |n| {
                if n == make {
                    &[1001, 1001, 1, 1001, 1]
                } else {
                    &[1001]
                }
            },
            |n| {
                if n == make {
                    3
                } else if n == advance {
                    1001
                } else {
                    1
                }
            },
        )
        .unwrap();
        let main = super::rs02::attach(
            main,
            &Default::default(),
            &[],
            Some(&[(sites[0].1, 5)].into()),
            None,
        )
        .unwrap();
        let mut objects = vec![main.as_slice()];
        add_reachable(&mut objects, &modules, make);
        add_reachable(&mut objects, &modules, advance);
        let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
        let mut roots = [0; 2];
        let mut i = 0;
        for _ in 0..20000 {
            if c.pc == sites[0].1 && c.return_stack.is_empty() {
                roots = [c.r[2], c.r[6]];
                assert_ne!(roots[0], roots[1]);
            }
            let step = c.step(&mut f);
            assert!(
                matches!(step, StepResult::Continue),
                "{step:?} pc {} {:?} {:?}",
                c.pc,
                c.return_stack,
                &c.r[..13]
            );
            if c.return_stack.is_empty() && i + 1 < sites.len() && c.pc == sites[i + 1].1 + 4 {
                // Both tagged pairs share the first reference’s presence flag.
                let got = [c.r[0], c.r[1], c.r[2], c.r[4], c.r[5]];
                let offset = i as u64 * 16;
                assert_eq!(
                    got,
                    if i < x.min(y) as usize {
                        [roots[0], offset, 1, roots[1], offset]
                    } else {
                        [0; 5]
                    }
                );
                i += 1;
            }
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(i, sites.len() - 1);
    }
}

#[test]
fn link_rs031_zipnext() {
    let modules = named_objects("zipnext");
    let name = "apply";
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    // Two disjoint arrays. The second iterator begins one element in.
    a.plocal(2, 4);
    for (slot, tag, value, skip) in [(2, 48, 11, 0), (3, 64, 29, 4)] {
        a.plocal(4, slot);
        a.movi(12, skip);
        a.padd(4, 4, 12);
        a.movi(6, value);
        a.pwrite(6, 4, 4);
        a.pstore(4, 2, tag);
    }
    for (off, n) in [(0, 0), (8, 2), (16, 0), (24, 1), (32, 0), (40, 1)] {
        a.movi(12, off);
        a.padd(10, 2, 12);
        a.movi(6, n);
        a.pwrite(6, 10, 8);
    }

    let mut sites = vec![];
    for i in 0..2 {
        a.plocal(0, 4);
        a.movi(10, 0);
        a.movi(11, 0);
        sites.push((name, a.here() as u64 * 4));
        a.call(0);
        if i == 0 {
            a.plocal(10, 2);
            a.pread(1, 10, 4);
            a.add(0, 0, 1);
            a.pwrite(0, 10, 4);
        }
    }
    a.plocal(10, 2);
    a.pread(1, 10, 4);
    a.add(0, 0, 1);
    a.plocal(2, 4);
    a.movi(12, 32);
    a.padd(10, 2, 12);
    a.pread(1, 10, 8);
    a.add(0, 0, 1);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[16, 16, 80]).unwrap(),
        "main",
        &sites,
        &[],
        |_| &[1001],
        |_| 1,
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let mut objects = vec![main.as_slice()];
    // Link only the reachable helpers so code and stack mappings stay disjoint.
    assert!(modules.contains_key("__ankaOptPair2x8_mixed"));
    add_reachable(&mut objects, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    // Two calls through advance, Zip and both indexed helpers exceed
    // the small scalar runner's 1024-step budget.
    let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
    for _ in 0..4096 {
        assert!(matches!(c.step(&mut f), StepResult::Continue));
        if c.pc == stop {
            assert!(c.return_stack.is_empty());
            // First return + destination after copy + None + final index.
            assert_eq!(c.r[0], 59);
            return;
        }
    }
    panic!("Zip caller did not return");
}

#[test]
fn link_rs031_cstrview() {
    let modules = named_objects("cstrview");
    linked_scalar_runner(&modules)(
        "inspect",
        &["__ankaRecord24result_choose"],
        2,
        &[
            (vec![0, 0], vec![769]),
            (vec![254, 0], vec![1023]),
            (vec![42, 1], vec![0]),
            (vec![7, 2], vec![2]),
            (vec![9, u64::MAX], vec![u64::MAX]),
        ],
    );
}

#[test]
fn link_rs031_metaview() {
    let modules = named_objects("metaview");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["update", "read", "back"] {
        let mut a = Asm64::new();
        a.pframe(0);
        // The donor has a larger span and different contents. Neither
        // its address nor its length may replace the data cursor's.
        a.plocal(0, 0);
        a.movi(2, 0x2211);
        a.pwrite(2, 0, 8);
        a.mov(2, 8);
        a.plocal(4, 2);
        a.movi(6, 99);
        a.pwrite(6, 4, 8);
        a.movi(6, 1);
        a.mov(7, 9);
        let site = a.here() as u64 * 4;
        a.call(0);
        if name == "update" {
            a.plocal(2, 0);
            a.pread(0, 2, 2);
            a.plocal(2, 2);
            a.pread(4, 2, 1);
            a.movi(6, 16);
            a.shl(4, 4, 6);
            a.or(0, 0, 4);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = typed_module(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[(name, site)],
            &[],
            &[1001, 1, 1001, 1, 1],
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let mut parts = vec![main.as_slice(), modules[name].as_slice()];
        let deps: &[&str] = if name == "read" {
            &["__ankaMeta0x8_shared", "__ankaRawCast0x1_readbyte"]
        } else {
            &[
                "__ankaMeta1x8_recover",
                "__ankaStep1x1_add",
                "__ankaRawCast1x1_byte",
            ]
        };
        for &dep in deps {
            parts.push(&modules[dep]);
        }
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |n, i| execute_words(&image.bytes, image.code_size as usize, n, i, stop);
        match name {
            "read" => {
                assert_eq!(run(1, 0), Ok(17));
                assert!(run(0, 0).is_err());
            }
            "back" => {
                for i in [0, 2, 100, u64::MAX] {
                    assert_eq!(run(2, i), Ok(34));
                }
                assert!(run(1, 100).is_err());
            }
            _ => {
                assert_eq!(run(2, 0), Ok(0x632237));
                assert_eq!(run(2, 1), Ok(0x633711));
                assert!(run(2, 2).is_err());
                assert!(run(2, u64::MAX).is_err());
            }
        }
    }
}

#[test]
fn link_rs031_until() {
    let modules = named_objects("until");
    linked_scalar_runner(&modules)(
        "inspect",
        &["__ankaNullableView_choose", "__ankaNullableView_relay"],
        2,
        &[
            (vec![0, 0], vec![769]),
            (vec![254, 0], vec![1023]),
            (vec![42, 1], vec![0]),
            (vec![9, u64::MAX], vec![0]),
        ],
    );
}

#[test]
fn link_rs031_popcounts() {
    let modules = named_objects("popcounts");
    let run = linked_scalar_runner(&modules);
    for bits in [8u32, 16, 32, 64, 128] {
        let mask = u128::MAX >> (128 - bits);
        let mut samples = vec![
            0u128,
            1,
            mask,
            !mask,
            u128::MAX,
            u128::MAX / 3,
            0xfe703a1bf430652e_0359a180d5029734,
        ];
        samples.extend((0..bits).map(|i| 1u128 << i));
        if bits == 8 {
            samples.extend(0..=255);
        }
        let lanes = if bits == 128 { 2 } else { 1 };
        let reversed: Vec<_> = samples
            .iter()
            .map(|&x| {
                let y = x.reverse_bits() >> (128 - bits);
                let words = |v: u128| (0..lanes).map(|i| (v >> (64 * i)) as u64).collect();
                (words(x), words(y))
            })
            .collect();
        let prefix = if bits == 128 { "__ankaW_" } else { "" };
        run(&format!("{prefix}rev{bits}"), &[], lanes, &reversed);
        let rows: Vec<_> = samples
            .into_iter()
            .map(|x| {
                let mut args = vec![x as u64];
                if bits == 128 {
                    args.push((x >> 64) as u64);
                }
                (args, vec![u64::from((x & mask).count_ones())])
            })
            .collect();
        for prefix in ["bits", "signed"] {
            run(
                &format!("{prefix}{bits}"),
                &[],
                if bits == 128 { 2 } else { 1 },
                &rows,
            );
            if bits == 64 {
                run(&format!("{prefix}_word"), &[], 1, &rows);
            }
        }
    }
}

#[test]
fn link_rs031_enumraw() {
    let m = named_objects("enumraw");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaRecord24optptr_caller";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(2, 2);
    for k in 0..2 {
        a.plocal(6, 3 + k);
        a.movi(4, 37 + k as i32);
        a.pwrite(4, 6, 1);
        a.pstore(6, 2, 16 * k as i32);
    }
    a.plocal(0, 5);
    a.mov(4, 8);
    a.mov(5, 9);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(2, 5);
    a.pread(0, 2, 8);
    a.cmpi(0, 0);
    let empty = a.here();
    a.bcc(anka::anka64::isa::Cond::Eq, 8);
    a.pload(6, 2, 32);
    a.pread(0, 6, 1);
    a.movi(12, 8);
    a.padd(10, 2, 12);
    a.pread(4, 10, 8);
    a.shl(4, 4, 12);
    a.or(0, 0, 4);
    assert_eq!(a.here() - empty, 8);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[32, 16, 16, 48]).unwrap(),
        "main",
        &[(name, site)],
        &[],
        |_| &[1001, 1001, 1, 1],
        |s| if s == name { 3 } else { 1 },
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let debug = named_objects("step");
    for separate in [false, true] {
        let mut parts = vec![main.as_slice(), m[name].as_slice()];
        if separate {
            parts.extend(debug.values().map(Vec::as_slice));
        } else {
            parts.push(&m["__ankaRecord24optptr_step"]);
        }
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |n, skip| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                n,
                skip,
                stop,
                FaultReason::ControlFlowViolation,
                8192,
            )
        };
        assert_eq!(run(0, 0), Ok(0));
        assert_eq!(run(1, 0), Ok(37));
        assert_eq!(run(1, 1), Ok(0));
        assert_eq!(run(2, 1), Ok(256 + 38));
        assert!(run(3, 0).is_err());
        assert!(run(1 << 60, 0).is_err());
    }
}
#[test]
fn link_rs031_cstrlen() {
    let m = named_objects("cstrlen");
    linked_scalar_runner(&m)(
        "measured",
        &["strlen", "scan"],
        2,
        &[
            (vec![0, 42], vec![0]),
            (vec![255, 0], vec![1]),
            (vec![128, 255], vec![2]),
        ],
    );
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.movi(4, 0x4241);
    a.pwrite(4, 0, 8);
    a.mov(2, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[16]).unwrap(),
        "main",
        &[("bounded", site)],
        &[],
        |_| &[1001, 1],
        |_| 1,
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let image =
        ankald_bridge::link_modules(&linker, &[&main, &m["bounded"], &m["strlen"], &m["scan"]])
            .unwrap();
    let run = |n| execute_words(&image.bytes, image.code_size as usize, n, 0, stop);
    assert_eq!(run(3), Ok(2));
    assert!(run(2).is_err());
    assert!(run(0).is_err());
}

#[test]
fn link_rs031_runtime_hash() {
    let modules = named_objects("runtime");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaW_hash_words";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.pwrite(8, 0, 8);
    a.movi(4, 8);
    a.padd(2, 0, 4);
    a.pwrite(9, 2, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[16]).unwrap(),
        "main",
        &[(name, site)],
        &[],
        |_| &[1001],
        |_| 1,
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &modules[name]]).unwrap();
    for x in [
        0u128,
        1,
        1 << 64,
        1 << 127,
        u128::MAX,
        0x9ed91be891e304132cb86891e578f4a5,
        0xc45c25bfe577a84e0b073a6684adcb7c,
    ] {
        let (mut c, mut f) = machine(
            &image.bytes,
            image.code_size as usize,
            x as u64,
            (x >> 64) as u64,
        );
        for _ in 0..512 {
            assert!(matches!(c.step(&mut f), StepResult::Continue));
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        assert!(c.return_stack.is_empty());
        assert_eq!(u128::from(c.r[0]) | (u128::from(c.r[1]) << 64), x);
    }
}
#[test]
fn link_rs031_runtime_move() {
    let modules = named_objects("runtime");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "relocate";
    // Two aliases with different offsets, equal cursors, and two roots.
    for (dst, src, separate) in [
        (1, 0, false),
        (0, 1, false),
        (0, 0, false),
        (4, 0, false),
        (0, 0, true),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, if separate { 3 } else { 2 });
        a.pwrite(8, 2, 8);
        if separate {
            a.movi(4, 0);
            a.pwrite(4, 0, 8);
            // The first 16 source bytes are plain. Byte 17 intersects a tag.
            a.pstore(0, 2, 16);
        }
        a.movi(6, dst);
        a.padd(0, 0, 6);
        a.movi(6, src);
        a.padd(2, 2, 6);
        a.mov(4, 9);
        let site = a.here() as u64 * 4;
        a.call(0);
        // Use the returned pair to read the whole destination buffer.
        a.movi(4, -dst);
        a.padd(2, 0, 4);
        a.pread(0, 2, 8);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[32, 32]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1001, 1],
            |s| if s == name { 1001 } else { 1 },
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &modules[name]]).unwrap();
        let x = 0x0807060504030201u64;
        let run = |n| execute_words(&image.bytes, image.code_size as usize, x, n, stop);
        for n in 0..=8 - dst.max(src) as usize {
            let mut expected = if separate { [0; 8] } else { x.to_le_bytes() };
            expected[dst as usize..][..n].copy_from_slice(&x.to_le_bytes()[src as usize..][..n]);
            assert_eq!(
                run(n as u64),
                Ok(u64::from_le_bytes(expected)),
                "dst={dst} src={src} n={n} separate={separate}"
            );
        }
        assert!(run(u64::MAX).is_err());
        if separate {
            assert_eq!(run(16), Ok(x));
            let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, x, 17);
            let mut denied = false;
            for _ in 0..1024 {
                match c.step(&mut f) {
                    StepResult::Continue => ankald_bridge::service_literal(&mut c, &f),
                    StepResult::Fault(fault) => {
                        assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                        denied = true;
                        break;
                    }
                    other => panic!("{other:?}"),
                }
            }
            assert!(denied);
            // The unique source marker must not have been copied to the destination.
            assert_eq!(
                stack_bytes(&f, &image.bytes)
                    .windows(8)
                    .filter(|w| *w == x.to_le_bytes())
                    .count(),
                1
            );
        }
    }
}

#[test]
fn link_rs031_cursorabi() {
    let m = named_objects("cursorabi");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["pad", "residue", "before", "looped", "offset8", "previous"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        let tags: &[u64] = match name {
            "previous" => {
                a.movi(4, 31);
                a.padd(2, 0, 4);
                a.movi(4, 73);
                a.pwrite(4, 2, 1);
                a.padd(0, 0, 8);
                &[1001]
            }
            "pad" => {
                a.padd(0, 0, 8);
                &[1001]
            }
            "before" => {
                a.mov(2, 8);
                a.mov(3, 9);
                &[1001, 1, 1]
            }
            _ => {
                a.mov(2, 8);
                &[1001, 1]
            }
        };
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[32]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| tags,
            |_| 1,
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &m[name]]).unwrap();
        let run = |x, y| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                y,
                stop,
                FaultReason::ControlFlowViolation,
                8192,
            )
        };
        match name {
            "previous" => {
                assert_eq!(run(32, 0), Ok(73));
                assert!(run(0, 0).is_err());
            }
            "pad" => {
                for x in 0..=32u64 {
                    assert_eq!(run(x, 0), Ok(x.wrapping_neg() & 7));
                }
            }
            "residue" => {
                for x in [0, 1, 7, 15, 16, 31, 32, u64::MAX] {
                    assert_eq!(run(x, 0), Ok(x & 15));
                }
            }
            "before" => {
                for (x, y, want) in [
                    (0, 1, 1),
                    (3, 3, 0),
                    (4, 3, 0),
                    (31, 32, 1),
                    (u64::MAX, 0, 1),
                    (0, u64::MAX, 0),
                ] {
                    assert_eq!(run(x, y), Ok(want));
                }
            }
            "offset8" => {
                for (n, want) in [(0, 0), (1, 1), (4, 1), (1 << 61, 0)] {
                    assert_eq!(run(n, 0), Ok(want));
                }
            }
            _ => {
                for n in [0, 1, 16, 32] {
                    assert_eq!(run(n, 0), Ok(n));
                }
            }
        }
    }
}
#[test]
fn link_rs031_empty_constants() {
    let m = named_objects("cursorabi");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["__ankaSlice_empty", "__ankaSlice_empty_bytes"] {
        for read in [false, true] {
            let mut a = Asm64::new();
            a.pframe(0);
            let site = a.here() as u64 * 4;
            a.call(0);
            a.padd(4, 0, 2);
            if read {
                a.pread(0, 4, 1);
            } else {
                a.mov(0, 2);
            }
            a.punframe();
            let stop = a.here() as u64 * 4;
            a.ret();
            let main = super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                "main",
                &[(name, site)],
                &[],
                |_| &[],
                |s| if s == name { 1001 } else { 1 },
            )
            .unwrap();
            let main = super::rs02::tc144(main).unwrap();
            let image = ankald_bridge::link_modules(&linker, &[&main, &m[name]]).unwrap();
            let result = execute_words(&image.bytes, image.code_size as usize, 0, 0, stop);
            if read {
                assert!(result.is_err());
            } else {
                assert_eq!(result, Ok(0));
            }
        }
    }
}

#[test]
fn link_rs031_lookup() {
    let m = named_objects("lookup");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, values, wrap) in [
        ("byte", &[0u64, 10, 30, 50, 255][..], u64::MAX),
        ("word", &[0xabcde, 0, 0x12345678][..], 1 << 62),
        ("wide_word", &[0, 0x123456789abcdef0][..], 1 << 60),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.mov(0, 8);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            typed_module(
                &a.to_bytes(),
                &Frame::independent(),
                "main",
                &[(name, site)],
                &[],
                &[1],
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &m[name]]).unwrap();
        let run = |i| execute_words(&image.bytes, image.code_size as usize, i, 0, stop);
        for (i, &value) in values.iter().enumerate() {
            assert_eq!(run(i as u64), Ok(value), "{name}[{i}]");
        }
        for i in [values.len() as u64, wrap, u64::MAX] {
            assert!(run(i).is_err(), "{name}[{i}]");
        }
    }
    for name in ["extract", "extract_mut", "__ankaArray12_array"] {
        let module = AomModule::parse(&m[name]).unwrap();
        let failed = module
            .symbols
            .iter()
            .find(|s| s.name.ends_with("unwrap_failed"))
            .unwrap();
        assert_eq!(failed.parameter_types, [1001]);
        // Authenticate the caller location before allowing the unreachable
        // guard after unwrap_failed to handle a returning test stub.
        let mut a = Asm64::new();
        a.pframe(0);
        a.pload(2, 0, 0);
        a.pread(4, 2, 1);
        a.punframe();
        a.ret();
        let stub = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                &failed.name,
                &[],
                &[1001],
                |_| &[],
                |_| 3,
            )
            .unwrap(),
        )
        .unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 0);
        a.pwrite(8, 0, 8);
        a.mov(2, 9);
        // None must never spill or reload a capability.
        a.cmpi(2, 0);
        a.bcc(anka::anka64::isa::Cond::Ne, 3);
        a.movi(0, 0);
        a.movi(1, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        if name == "extract_mut" {
            a.movi(4, 75);
            a.pwrite(4, 0, 8);
            a.plocal(0, 0);
        }
        a.pread(0, 0, if name == "extract_mut" { 8 } else { 4 });
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1],
                |s| if s == "main" { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &m[name], &stub]).unwrap();
        let n = image.code_size as usize;
        for x in [0, 0x3f800000, 0x7fc01234] {
            assert_eq!(
                execute_words(&image.bytes, n, x, 1, stop),
                Ok(if name == "extract_mut" { 75 } else { x }),
                "{name}"
            );
        }
        expect_abort(&image.bytes, n, 0, 0);
        assert!(execute_words(&image.bytes, n, 0, 2, stop).is_err());
    }
}

#[test]
fn link_rs031_forward() {
    let objects = named_objects("forward");
    let run = linked_scalar_runner(&objects);
    run(
        "compare",
        &["equal"],
        1,
        &[(vec![0x3f800000], vec![1]), (vec![0x3f800001], vec![0])],
    );
    let mask = 0xab ^ 0xcdef ^ 0xfedcba98 ^ 0x123456789abcdef0u64;
    run(
        "constants",
        &["combine"],
        1,
        &[(vec![0], vec![mask]), (vec![u64::MAX], vec![!mask])],
    );
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "forward";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.movi(2, 3);
    a.mov(3, 8);
    a.mov(4, 9);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[64]).unwrap(),
        "main",
        &[(name, site)],
        &[],
        |_| &[1001, 1, 1, 1],
        |_| 1,
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();

    let image =
        ankald_bridge::link_modules(&linker, &[&main, &objects[name], &objects["ge"]]).unwrap();
    let compare = |x, y| execute_words(&image.bytes, image.code_size as usize, x, y, stop);
    // Three u32 elements. The erased helper receives twelve bytes.
    for x in [0, 4, 8, 12] {
        for y in [0, 4, 8, 12] {
            assert_eq!(compare(x, y), Ok(u64::from(x >= y)));
        }
    }
    for bad in [1, 13, 16, u64::MAX] {
        assert!(compare(bad, 0).is_err());
        assert!(compare(0, bad).is_err());
    }
}

#[test]
fn link_rs031_counted() {
    let linker = ankald_bridge::bootstrap().unwrap();
    for dir in ["counted", "uncounted"] {
        let m = named_objects(dir);
        for (name, width) in [
            ("__ankaIndex1_pick8", 1),
            ("__ankaIndex3_pick24", 3),
            ("__ankaIndex4_pick32", 4),
            ("__ankaIndex8_pick64", 8),
            ("__ankaIndexMut1_select8", 1),
            ("__ankaIndexMut2_select16", 2),
            ("__ankaIndexMut3_select24", 3),
            ("__ankaIndexMut4_select32", 4),
            ("__ankaIndexMut8_select64", 8),
            ("__ankaIndexMut16_select128", 16),
            ("edit", 4),
            ("walk", 4),
        ] {
            let scalar = matches!(name, "walk" | "edit");
            let mutable = name.starts_with("__ankaIndexMut");
            let access = if matches!(width, 3 | 16) {
                1
            } else {
                width as u64
            };
            let mut a = Asm64::new();
            a.pframe(0);
            a.plocal(0, 2);
            for (k, val) in [0, 37, 90].into_iter().enumerate() {
                a.movi(4, k as i32 * width);
                a.padd(6, 0, 4);
                a.movi(4, val);
                a.pwrite(4, 6, access);
            }
            a.mov(2, 8);
            a.mov(3, 9);
            let site = a.here() as u64 * 4;
            a.call(0);
            if name == "edit" {
                // Both borrows survive the second call. Check the writes and the untouched neighbor.
                a.plocal(2, 2);
                for offset in [0, 4, 8] {
                    a.movi(4, offset);
                    a.padd(6, 2, 4);
                    a.pread(6, 6, 4);
                    a.movi(4, 8);
                    a.shl(0, 0, 4);
                    a.or(0, 0, 6);
                }
            } else if !scalar {
                // Distinguish None from Some((0, &0)). Only read a present element.
                a.cmpi(2, 0);
                a.bcc(anka::anka64::isa::Cond::Ne, 3);
                a.movi(0, -1);
                a.bcc(anka::anka64::isa::Cond::Al, if mutable { 8 } else { 6 });
                // Read before writing so a wrong stride cannot hide behind the new value.
                a.pread(6, 0, access);
                if mutable {
                    a.movi(4, 99);
                    a.pwrite(4, 0, 1);
                }
                a.mov(0, 6);
                a.movi(4, 8);
                a.shl(3, 3, 4);
                a.or(0, 0, 3);
            }
            a.punframe();
            let stop = a.here() as u64 * 4;
            a.ret();
            let tags: &[u64] = if scalar { &[1001, 1] } else { &[1001, 1, 1] };
            let main = super::rs02::tc144(
                super::typed_calls(
                    &a.to_bytes(),
                    &Frame::with_storage(1, 1, &[48]).unwrap(),
                    "main",
                    &[(name, site)],
                    &[],
                    |_| tags,
                    |s| if s == "main" || scalar { 1 } else { 1001 },
                )
                .unwrap(),
            )
            .unwrap();
            let mut parts = vec![main.as_slice()];
            add_reachable(&mut parts, &m, name);
            let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
            let run = |n, i| {
                run_image_limit(
                    &image.bytes,
                    image.code_size as usize,
                    n,
                    i,
                    stop,
                    FaultReason::ControlFlowViolation,
                    8192,
                )
            };
            if mutable {
                if width == 16 {
                    // AnkaCC's scaled-index regression wraps the byte product to zero.
                    assert!(run(1 << 60, 0).is_err());
                }
                assert!(
                    run(48 / width as u64 + 1, 0).is_err(),
                    "{dir} {name} bounds"
                );
                assert!(run(u64::MAX, 0).is_err(), "{dir} {name} overflow");
            }
            for n in 0..=3 {
                if name == "edit" {
                    let expected = if n < 2 {
                        (n << 24) | (37 << 8) | 90
                    } else {
                        (3 << 24) | (42 << 16) | (71 << 8) | 90
                    };
                    assert_eq!(run(n, 0), Ok(expected), "{dir} edit len {n}");
                } else if name == "walk" {
                    let expected = [0, 0, 37 ^ 1, 37 ^ 1 ^ 90 ^ 2][n as usize];
                    assert_eq!(run(n, 0), Ok(expected), "{dir} walk len {n}");
                } else {
                    for i in 0..=1 {
                        let expected = if n <= i {
                            u64::MAX
                        } else if i == 0 {
                            0
                        } else {
                            256 + 37
                        };
                        assert_eq!(run(n, i), Ok(expected), "{dir} {name} len {n} skip {i}");
                    }
                }
            }
        }
        if dir == "counted" {
            let run = linked_scalar_runner(&m);
            let rows = [
                0i128,
                1,
                -1,
                1 << 64,
                -(1 << 64),
                i128::MIN,
                i128::MAX,
                0x123456789abcdef0fedcba9876543210,
            ]
            .into_iter()
            .map(|x| {
                let split = |v: i128| vec![v as u64, (v >> 64) as u64];
                (split(x), split(x.wrapping_neg()))
            })
            .collect::<Vec<_>>();
            run("__ankaW_negate", &[], 2, &rows);
        }
    }
}

fn add_panic_stubs(modules: &mut std::collections::BTreeMap<String, Vec<u8>>) {
    let mut stub = Asm64::new();
    stub.pframe(0);
    stub.trap(0);
    stub.punframe();
    stub.ret();
    for obj in modules.values().cloned().collect::<Vec<_>>() {
        let m = AomModule::parse(&obj).unwrap();
        for s in m.symbols.iter().filter(|s| s.is_import()) {
            if s.return_type == 3 && !modules.contains_key(&s.name) {
                let p = super::typed_calls(
                    &stub.to_bytes(),
                    &Frame::independent(),
                    &s.name,
                    &[],
                    &s.parameter_types,
                    |_| &[],
                    |_| 3,
                )
                .unwrap();
                modules.insert(s.name.clone(), super::rs02::tc144(p).unwrap());
            }
        }
    }
}

#[test]
fn link_rs031_slice_residue() {
    let mut modules = named_objects("slice_residue");
    add_panic_stubs(&mut modules);
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "slice_residue";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.padd(0, 0, 8);
    a.mov(2, 9);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    for at in [0, 1, 7, 8, 15, 16] {
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, at, 16 - at, stop),
            Ok(at % 8)
        );
    }
}

#[test]
fn link_rs031_divrem() {
    let mut modules = named_objects("divrem");
    add_panic_stubs(&mut modules);
    let run = linked_scalar_runner(&modules);
    let check = |name: &str, lanes, rows: &[(Vec<u64>, Vec<u64>)]| {
        let deps = modules
            .keys()
            .map(String::as_str)
            .filter(|&n| n != name)
            .collect::<Vec<_>>();
        run(name, &deps, lanes, rows);
    };
    // A self branch must not add a second symbol or require a callee
    // frame. The longest pair below takes 92 remainder steps.
    for name in ["gcd_words", "countdown"] {
        let m = AomModule::parse(&modules[name]).unwrap();
        assert!(!m.symbols.iter().any(|s| s.is_import() && s.name == name));
    }
    check(
        "countdown",
        1,
        &[(vec![5], vec![42]), (vec![128], vec![42])],
    );
    check(
        "gcd_words",
        2,
        &[
            (vec![0, 0], vec![0]),
            (vec![42, 0], vec![42]),
            (vec![0, 42], vec![42]),
            (vec![48, 18], vec![6]),
            (vec![18, 48], vec![6]),
            (vec![u64::MAX, u64::MAX], vec![u64::MAX]),
            (vec![u64::MAX, 1 << 63], vec![1]),
            (
                vec![12_200_160_415_121_876_738, 7_540_113_804_746_346_429],
                vec![1],
            ),
        ],
    );
    for (name, values) in [
        ("lookup", vec![1, 11, 13, 7, 9, 3, 5, 15]),
        ("lookup16", vec![1, 0x1234, 0xfeff, 7]),
        ("lookup64", vec![1, 0xff123456789abcde]),
    ] {
        check(
            name,
            1,
            &values
                .into_iter()
                .enumerate()
                .map(|(i, v)| (vec![i as u64], vec![v]))
                .collect::<Vec<_>>(),
        );
    }
    let row = |x: u128, y: u128, z: u128| {
        (
            vec![x as u64, (x >> 64) as u64, y as u64, (y >> 64) as u64],
            vec![z as u64, (z >> 64) as u64],
        )
    };
    let d = (1u128 << 80) + 13;
    let unsigned = [(0, d), (d, d), (5 * d - 1, d), (u128::MAX, 1 << 126)];
    check("__ankaW_udiv", 4, &unsigned.map(|(x, y)| row(x, y, x / y)));
    check("__ankaW_urem", 4, &unsigned.map(|(x, y)| row(x, y, x % y)));
    let d = d as i128;
    let signed = [
        (-3 * d - 7, d),
        (3 * d + 7, -d),
        (-3 * d - 7, -d),
        (d - 1, d),
    ];
    check(
        "__ankaW_sdiv",
        4,
        &signed.map(|(x, y)| row(x as u128, y as u128, (x / y) as u128)),
    );
    check(
        "__ankaW_srem",
        4,
        &signed.map(|(x, y)| row(x as u128, y as u128, (x % y) as u128)),
    );
}

fn bounds_trap(module: &[u8]) -> Vec<u8> {
    let bounds = AomModule::parse(module)
        .unwrap()
        .symbols
        .into_iter()
        .find(|s| s.name.ends_with("panic_bounds_check"))
        .unwrap();
    let mut stub = Asm64::new();
    stub.pframe(0);
    // Force a control-flow fault without invoking a host service.
    stub.movi(8, 0);
    stub.pread(8, 8, 1);
    stub.punframe();
    stub.ret();
    super::rs02::tc144(
        super::typed_calls(
            &stub.to_bytes(),
            &Frame::independent(),
            &bounds.name,
            &[],
            &bounds.parameter_types,
            |_| &[],
            |_| 3,
        )
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn link_rs031_table_bytes() {
    let m = named_objects("headtail");
    let mut a = Asm64::new();
    a.pframe(0);
    a.mov(0, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[("table_read", site)],
        &[],
        &[1],
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &m, "table_read");
    assert_eq!(parts.len(), 3);
    let panic = bounds_trap(&m["table_read"]);
    parts.push(&panic);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for n in 0..16 {
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, n, 0, stop),
            Ok(97 + (n & 7))
        );
    }
}

#[test]
fn link_rs031_headtail() {
    let modules = named_objects("headtail");
    let linker = ankald_bridge::bootstrap().unwrap();
    let panic = bounds_trap(&modules["edit"]);
    for (name, count, expected) in [
        ("send", 0, 7),
        ("last", 2, 0x1234),
        ("__ankaSlice_chunks", 4, 4),
        ("__ankaMutTail2x2_empty", 0, 0),
        ("__ankaSharedTail4x1_prefix", 124, 124),
        ("edit", 7, 7),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(4, 2);
        a.padd(6, 0, 4);
        a.movi(4, 0x1234);
        a.pwrite(4, 6, 2);
        a.mov(2, 8);
        let site = a.here() as u64 * 4;
        a.call(0);
        let pair = name.starts_with("__anka");
        if pair {
            a.mov(4, 2);
            a.pread(6, 0, 1);
            if name == "__ankaSlice_chunks" {
                a.movi(6, 2);
                a.padd(0, 0, 6);
                a.pread(6, 0, 1);
                a.subi(6, 6, 0x34);
                a.add(4, 4, 6);
            }
            a.mov(0, 4);
        }
        if name == "send" || name == "edit" {
            // Compare both writes through the original caller-owned storage.
            a.plocal(2, 2);
            a.pread(4, 2, 8);
            a.movi(6, 8);
            a.sub(4, 4, 6);
            a.movi(6, 3);
            a.shl(4, 4, 6);
            a.or(0, 0, 4);
            a.movi(6, 120);
            a.padd(2, 2, 6);
            a.pread(4, 2, 8);
            a.movi(6, 1);
            a.movi(8, 62);
            a.shl(6, 6, 8);
            a.sub(4, 4, 6);
            a.or(0, 0, 4);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let tags: &[u64] = if name == "send" || name.ends_with("empty") {
            &[1001]
        } else {
            &[1001, 1]
        };
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[128]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |s| if s != "main" && pair { 1001 } else { 1 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), panic.as_slice()];
        parts.extend(modules.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |n| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                n,
                0,
                stop,
                FaultReason::ControlFlowViolation,
                4096,
            )
        };
        assert_eq!(run(count), Ok(expected), "{name}");
        if name == "__ankaSharedTail4x1_prefix" {
            assert_eq!(run(0), Ok(0));
            // Four header bytes leave room for exactly 124 bytes.
            for n in [125, i64::MAX as u64, u64::MAX] {
                assert!(run(n).is_err(), "{n}");
            }
        }
        if name == "edit" {
            // Eight elements fit only if the header is incorrectly omitted.
            for n in [8, 1 << 60, u64::MAX] {
                assert!(run(n).is_err(), "{n}");
            }
        }
    }
}

#[test]
fn link_rs031_chunkstep() {
    let mut modules = named_objects("chunkstep");
    // The pinned next implementation lives in core. The forwarding
    // probe checks its signature, and the local step tests both sides.
    let real = modules.remove("__ankaRecord32optional1s16x1_real").unwrap();
    let parsed = AomModule::parse(&real).unwrap();
    let next = parsed.symbols.iter().find(|s| s.is_import()).unwrap();
    assert_eq!(next.parameter_types, [1001, 1001]);
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut stub = Asm64::new();
    stub.pframe(0);
    stub.trap(0);
    stub.punframe();
    stub.ret();
    for obj in modules.values().cloned().collect::<Vec<_>>() {
        let m = AomModule::parse(&obj).unwrap();
        for s in m.symbols.iter().filter(|s| s.is_import()) {
            if s.return_type == 3 && !modules.contains_key(&s.name) {
                let p = super::typed_calls(
                    &stub.to_bytes(),
                    &Frame::independent(),
                    &s.name,
                    &[],
                    &s.parameter_types,
                    |_| &[],
                    |_| 3,
                )
                .unwrap();
                modules.insert(s.name.clone(), super::rs02::tc144(p).unwrap());
            }
        }
    }
    for name in ["walk", "folded", "range"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        if name != "range" {
            for (i, val) in [65, 255, 0, 128].into_iter().enumerate() {
                a.movi(4, i as i32);
                a.padd(6, 0, 4);
                a.movi(4, val);
                a.pwrite(4, 6, 1);
            }
            a.mov(2, 8);
        } else {
            a.pwrite(8, 0, 8);
            a.movi(4, 8);
            a.padd(6, 0, 4);
            a.pwrite(9, 6, 8);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let tags: &[u64] = if name != "range" { &[1001, 1] } else { &[1001] };
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend(modules.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                y,
                stop,
                FaultReason::ControlFlowViolation,
                16384,
            )
        };
        if name != "range" {
            for (n, expected) in [0, 65, 576, 576, 960].into_iter().enumerate() {
                assert_eq!(run(n as u64, 0), Ok(expected), "length {n}");
            }
        } else {
            assert_eq!(run(7, 7), Ok(0));
            assert_eq!(run(3, 42), Ok(39));
        }
    }
}

#[test]
fn link_rs031_fmtplace() {
    for (case, rows) in [
        (
            "assertion",
            &[
                ("bare", 7, 12),
                ("message", 7, 14),
                ("dynamic_assert", 7, 13),
                ("build_packet", 7, 66),
            ][..],
        ),
        (
            "fmtplace",
            &[
                ("caller", 7, 21),
                ("double", 11, 16),
                ("dynamic", 4, 21),
                ("optional", 7, 7),
            ][..],
        ),
        (
            "capture",
            &[
                ("cap", 0, 19),
                ("cap", 2, 29),
                ("fixed", 1, 20),
                ("update", 1, 30),
                ("update", 2, 5),
            ][..],
        ),
    ] {
        let mut modules = named_objects(case);
        // These calls transport the formatter without invoking it.
        // Trap on accidental dispatch or a failed bounds check.
        let mut stub = Asm64::new();
        stub.pframe(0);
        stub.trap(0);
        stub.punframe();
        stub.ret();
        for obj in modules.values().cloned().collect::<Vec<_>>() {
            for s in AomModule::parse(&obj)
                .unwrap()
                .symbols
                .into_iter()
                .filter(|s| s.is_import())
            {
                if !modules.contains_key(&s.name)
                    && (s.name.ends_with("panic_bounds_check") || s.name.ends_with("Display3fmt"))
                {
                    let p = super::typed_calls(
                        &stub.to_bytes(),
                        &Frame::independent(),
                        &s.name,
                        &[],
                        &s.parameter_types,
                        |_| &[],
                        |_| s.return_type,
                    )
                    .unwrap();
                    modules.insert(s.name, super::rs02::tc144(p).unwrap());
                }
            }
        }
        let run = linked_scalar_runner(&modules);
        for &(name, input, output) in rows {
            let deps = modules
                .keys()
                .map(String::as_str)
                .filter(|&n| n != name)
                .collect::<Vec<_>>();
            run(name, &deps, 1, &[(vec![input], vec![output])]);
        }
    }
}

#[test]
fn link_rs031_frameuse() {
    let m = named_objects("frameuse");
    let mut a = Asm64::new();
    a.pframe(0);
    a.mov(0, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[("pressure", site)],
            &[],
            |_| &[1],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut parts = vec![main.as_slice()];
    parts.extend(m.values().map(Vec::as_slice));
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for x in [0, 7] {
        assert_eq!(
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                0,
                stop,
                FaultReason::ControlFlowViolation,
                20000
            ),
            Ok(42 * (x + 3) + 2 * x)
        );
    }
}

#[test]
fn link_rs031_dynfmt() {
    let m = named_objects("dynfmt");
    let debug = AomModule::parse(&m["debug"]).unwrap();
    let sig = |name: &str| {
        debug
            .symbols
            .iter()
            .find(|s| s.name == name)
            .unwrap()
            .parameter_types
            .clone()
    };
    assert_eq!(sig("debug"), [1001, 1001, 1001]);
    assert!(
        debug
            .symbols
            .iter()
            .any(|s| s.is_import() && s.parameter_types == [1001, 1001, 1001, 1])
    );
    assert!(
        debug
            .symbols
            .iter()
            .any(|s| s.is_import() && s.parameter_types == [1001])
    );
    // Mark the data and vtable with different bytes. Neither may be treated as a length.
    let name = "__ankaDyn0_relay";
    let mut a = Asm64::new();
    a.pframe(0);
    for (r, slot, value) in [(0, 2, 7), (2, 3, 11)] {
        a.plocal(r, slot);
        a.movi(4, value);
        a.pwrite(4, r, 1);
    }
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.pread(4, 0, 1);
    a.pread(6, 2, 1);
    a.sub(0, 6, 4);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1001],
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap(),
    )
    .unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &m[name], &m["__ankaDyn0_identity"]])
        .unwrap();
    assert_eq!(
        run_image_limit(
            &image.bytes,
            image.code_size as usize,
            0,
            0,
            stop,
            FaultReason::ControlFlowViolation,
            1024
        ),
        Ok(4)
    );
}

#[test]
fn link_rs031_zstref() {
    let m = named_objects("zstref");
    let run = linked_scalar_runner(&m);
    for (name, out) in [
        ("check", 8),
        ("promoted", 8),
        ("after", 8),
        ("several", 7),
        ("shared_spill", 8),
        ("closure_spill", 7),
        ("combined", 18),
    ] {
        let deps = m
            .keys()
            .map(String::as_str)
            .filter(|&n| n != name)
            .collect::<Vec<_>>();
        run(name, &deps, 1, &[(vec![7], vec![out])]);
    }
    // The static token outlives its creator but has no readable byte.
    let mut a = Asm64::new();
    a.pframe(0);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.pread(4, 0, 1);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[("constant", site)],
            &[],
            |_| &[],
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap(),
    )
    .unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &m["constant"]]).unwrap();
    assert_eq!(
        run_image_limit(
            &image.bytes,
            image.code_size as usize,
            0,
            0,
            stop,
            FaultReason::ControlFlowViolation,
            512
        ),
        Err(0x2a)
    ); // PREAD
}

#[test]
fn link_rs031_dropabi() {
    let modules = named_objects("dropabi");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, x, result, expected) in [
        ("run", 7, 8, vec![10, 99, 7]),
        ("early", 0, 42, vec![0]),
        ("early", 5, 5, vec![99, 5]),
        ("nested", 13, 13, vec![13]),
        ("choose_word", 0, 17 * 256 + 42, vec![]),
        ("choose_word", 1, 42 * 256 + 23, vec![]),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.mov(0, 8);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend(modules.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, x, 0);
        let mut seen = vec![];
        for _ in 0..4096 {
            let pc = c.pc as usize;
            // main -> fixture -> drop_in_place -> Drop::drop -> observe
            let ins = anka::anka64::isa::decode(u32::from_le_bytes(
                image.bytes[pc..pc + 4].try_into().unwrap(),
            ));
            // The nested path includes release::<Outer> and the outer glue.
            let depth = if name == "nested" { 6 } else { 4 };
            if c.return_stack.len() == depth && ins.desc.name == "pframe" {
                seen.push(c.r[0]);
            }
            let step = c.step(&mut f);
            assert!(matches!(step, StepResult::Continue), "{name} {pc} {step:?}");
            ankald_bridge::service_literal(&mut c, &f);
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        assert!(c.return_stack.is_empty());
        assert_eq!(c.r[0], result);
        assert_eq!(seen, expected, "{name}");
    }
}

#[test]
fn link_rs031_fmtrecord() {
    let modules = named_objects("fmtrecord");
    let escaped = AomModule::parse(&modules["escaped"]).unwrap();
    assert_eq!(escaped.symbols[0].parameter_types, [1001]);
    assert!(
        escaped
            .symbols
            .iter()
            .any(|s| s.parameter_types == [1001, 1001] && modules.contains_key(&s.name))
    );
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, text) in [
        ("__ankaFmt_empty", b"".as_slice()),
        ("__ankaFmt_sample", "a\0é".as_bytes()),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        let site = a.here() as u64 * 4;
        a.call(0);
        for &byte in text {
            a.pread(8, 0, 1);
            a.cmpi(8, byte as i32);
            a.bcc(anka::anka64::isa::Cond::Eq, 2);
            a.trap(0);
            a.movi(12, 1);
            a.padd(0, 0, 12);
        }
        a.mov(0, 4);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                "main",
                &[(name, site)],
                &[],
                |_| &[],
                |s| if s == "main" { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        let mut pending = vec![name.to_owned()];
        let mut seen = std::collections::BTreeSet::new();
        while let Some(n) = pending.pop() {
            if !seen.insert(n.clone()) {
                continue;
            }
            let data = &modules[&n];
            parts.push(data.as_slice());
            for sym in AomModule::parse(data).unwrap().symbols {
                if modules.contains_key(&sym.name) {
                    pending.push(sym.name.clone());
                }
            }
        }
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok((text.len() as u64) << 1 | 1)
        );
    }
}

#[test]
fn link_rs031_fmtaccess() {
    let m = named_objects("fmtaccess");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, pointer) in [("reborrow", false), ("__ankaStrSlot_relay", true)] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.mov(4, 8);
        a.plocal(0, 2);
        a.movi(12, 16);
        a.padd(6, 0, 12);
        a.plocal(8, 3);
        if pointer {
            // An interior slot with its own tagged payload. Losing either
            // the cursor or the payload tag makes the PLOAD fail.
            a.pwrite(4, 8, 1);
            a.pstore(8, 6, 0);
            a.padd(0, 0, 12);
        } else {
            // A protected writer precedes the scalar options. Vary both
            // alignment bits with other option bits set.
            a.pstore(8, 0, 0);
            a.movi(12, 29);
            a.shl(4, 4, 12);
            a.movi(12, 123);
            a.or(4, 4, 12);
            a.pwrite(4, 6, 4);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        if pointer {
            a.pload(8, 0, 0);
            a.pread(0, 8, 1);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001],
                |s| if pointer && s != "main" { 1001 } else { 1 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend(m.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        for input in if pointer {
            [7, 31, 93, 255]
        } else {
            [0, 1, 2, 3]
        } {
            assert_eq!(
                execute_words(&image.bytes, image.code_size as usize, input, 0, stop),
                Ok(input),
                "{name} {input}"
            );
        }
    }
}

#[test]
fn link_rs031_mapview() {
    let modules = named_objects("mapview");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in [
        "__ankaSlice_mapped",
        "__ankaStrSlots_relay",
        "__ankaStrSlots_retag",
    ] {
        let table = name != "__ankaSlice_mapped";
        let retag = name == "__ankaStrSlots_retag";
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(12, 16);
        a.padd(0, 0, 12);
        a.mov(2, 8);
        a.mov(3, 9);
        a.movi(4, 65);
        if table {
            a.plocal(6, 3);
            a.pwrite(4, 6, 1);
            a.pstore(6, 0, 0);
        } else {
            a.pwrite(4, 0, 1);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        // Check the original interior address independently of the count.
        if table {
            a.pload(6, 0, 0);
            a.pread(4, 6, 1);
        } else {
            a.pread(4, 0, 1);
        }
        a.add(0, 4, 2);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let tags: &[u64] = if retag { &[1001, 1, 1] } else { &[1001, 1] };
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[64, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |s| if s == "main" { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend(modules.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |n, k| execute_words(&image.bytes, image.code_size as usize, n, k, stop);
        if retag {
            for k in [0, 1, 2] {
                assert_eq!(run(2, k), Ok(65 + k));
            }
            // A third descriptor would fit in the physical allocation.
            for k in [3, 1 << 60, u64::MAX] {
                assert!(run(2, k).is_err());
            }
        } else {
            let max = if table { 3 } else { 48 };
            for n in [0, 1, max] {
                assert_eq!(run(n, 0), Ok(65 + n), "{name} {n}");
            }
            for n in [max + 1, 1 << 60, u64::MAX] {
                assert!(run(n, 0).is_err());
            }
        }
    }
}

#[test]
fn link_rs031_memread() {
    let m = named_objects("memread");
    let provider = named_objects("compare");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in [
        "equal32",
        "compare24",
        "compare16",
        "compare128",
        "__ankaPf64_f64_read_init",
        "read_word",
        "both",
        "equal",
        "compare",
        "large_equal",
        "__ankaPf64_f64_read_pair",
        "second",
        "packed",
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        let tags: &[u64] = match name {
            "both" => {
                a.plocal(2, 3);
                a.pwrite(8, 0, 1);
                a.pwrite(9, 2, 1);
                a.movi(4, 1);
                &[1001, 1001, 1]
            }
            "equal32" | "compare16" | "compare24" | "compare128" | "equal" | "compare"
            | "large_equal" => {
                let fixed = name == "large_equal";
                let right = if fixed { 2 } else { 4 };
                a.plocal(right, 3);
                for offset in [0, 8, 16, 24] {
                    a.movi(12, offset);
                    a.padd(10, 0, 12);
                    a.movi(6, 0);
                    a.pwrite(6, 10, 8);
                    a.padd(10, right, 12);
                    a.pwrite(6, 10, 8);
                }
                if fixed {
                    a.movi(12, 23);
                    a.padd(10, 0, 12);
                    a.pwrite(8, 10, 1);
                    a.padd(10, right, 12);
                    a.pwrite(9, 10, 1);
                    &[1001, 1001]
                } else {
                    a.mov(2, 8);
                    a.mov(6, 9);
                    let count = match name {
                        "equal32" => 8,
                        "compare16" => 4,
                        "compare24" => 6,
                        "compare128" => 32,
                        _ => 2,
                    };
                    a.movi(12, count - 1);
                    a.padd(10, 0, 12);
                    a.movi(12, 255);
                    a.pwrite(12, 10, 1);
                    if name.starts_with("compare") {
                        a.movi(7, count);
                        &[1001, 1, 1001, 1, 1]
                    } else {
                        &[1001, 1, 1001, 1]
                    }
                }
            }
            _ => {
                a.pwrite(8, 0, 8);
                a.movi(12, 8);
                a.padd(10, 0, 12);
                a.pwrite(9, 10, 8);
                &[1001]
            }
        };
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), provider["memcmp"].as_slice()];
        parts.extend(m.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                y,
                stop,
                FaultReason::ControlFlowViolation,
                16384,
            )
        };
        match name {
            "both" => assert_eq!(run(0, 255), Ok(0)),
            "equal" | "equal32" => {
                for (x, y, z) in [(0, 0, 1), (1, 1, 1), (2, 2, 0), (1, 2, 0)] {
                    assert_eq!(run(x, y), Ok(z));
                }
            }
            "read_word" => assert_eq!(run(0xfeedface, 0), Ok(0xfeedface)),
            "compare" | "compare16" | "compare24" | "compare128" => {
                assert_eq!(run(2, 2), Ok(255));
                for (x, y) in [(1, 2), (2, 1), (0, 0), (1 << 63, 2), (2, u64::MAX)] {
                    assert!(run(x, y).is_err());
                }
            }
            "large_equal" => {
                assert_eq!(run(1, 1), Ok(1));
                assert_eq!(run(1, 2), Ok(0));
            }
            "second" => assert_eq!(run(0x12345678_ffffffff, 0), Ok(0x12345678)),
            "packed" => assert_eq!(run(0x12345678_ff, 0), Ok(0x12345678)),
            _ => {
                let pair = [0x7ff8_0000_0000_0042, 0x8000_0000_0000_0000];
                let (mut c, mut f) =
                    machine(&image.bytes, image.code_size as usize, pair[0], pair[1]);
                for _ in 0..1024 {
                    if c.pc == stop {
                        break;
                    }
                    assert!(matches!(c.step(&mut f), StepResult::Continue));
                    ankald_bridge::service_literal(&mut c, &f);
                }
                assert_eq!(c.pc, stop);
                assert_eq!(&c.r[..2], &pair);
            }
        }
    }
}

#[test]
fn link_rs031_output_copy() {
    use super::rs02::{Returns, Scalar, emit_rs02};
    use cranelift_codegen::{
        cursor::{Cursor, FuncCursor},
        ir::{
            AbiParam, ArgumentPurpose, ExtFuncData, ExternalName, Function, InstBuilder, LibCall,
            Signature, types::I64,
        },
    };
    let emit = |offset: Option<i64>| {
        let mut f = Function::new();
        f.signature
            .params
            .push(AbiParam::special(I64, ArgumentPurpose::StructReturn));
        f.signature.params.extend([AbiParam::new(I64); 3]);
        let mut sig = Signature::new(f.signature.call_conv);
        sig.params.extend([AbiParam::new(I64); 3]);
        sig.returns.push(AbiParam::new(I64));
        let signature = f.import_signature(sig);
        let copy = f.import_function(ExtFuncData {
            name: ExternalName::LibCall(LibCall::Memcpy),
            signature,
            colocated: false,
        });
        let b = f.dfg.make_block();
        f.layout.append_block(b);
        let [out, src, index, count] = std::array::from_fn(|_| f.dfg.append_block_param(b, I64));
        let mut c = FuncCursor::new(&mut f);
        c.goto_bottom(b);
        let dst = match offset {
            Some(n) => c.ins().iadd_imm(out, n),
            None => c.ins().iadd(out, index),
        };
        c.ins().call(copy, &[dst, src, count]);
        c.ins().return_(&[]);
        let word = Some(Scalar::Int(64, false));
        emit_rs02(
            &f,
            "copy_tail",
            &[Some(Scalar::Aggregate(32)), word, word],
            &Returns::Aggregate(24),
            false,
            false,
            false,
            false,
            &Default::default(),
            &Default::default(),
        )
    };
    for n in [-1, 25, i64::MAX] {
        assert!(emit(Some(n)).is_err());
    }
    let linker = ankald_bridge::bootstrap().unwrap();
    for offset in [Some(16), None] {
        let obj = emit(offset).unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.mov(4, 8);
        a.mov(5, 9);
        a.movi(6, 42);
        a.pwrite(6, 2, 8);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 2);
        a.movi(6, 16);
        a.padd(2, 2, 6);
        a.pread(0, 2, 8);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[32, 32]).unwrap(),
            "main",
            &[("copy_tail", site)],
            &[],
            |_| &[1001, 1001, 1, 1],
            |s| if s == "main" { 1 } else { 3 },
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &obj]).unwrap();
        let run = |at, n| {
            let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, at, n);
            let mut writes = 0;
            for _ in 0..1024 {
                if c.pc == stop {
                    return Ok((c.r[0], writes));
                }
                let pc = c.pc as usize;
                let word = u32::from_le_bytes(image.bytes[pc..pc + 4].try_into().unwrap());
                // Only the copy loop uses byte stores in this image.
                let byte_store =
                    anka::anka64::isa::decode(word).desc.name == "pwrite" && word & 3 == 0;
                match c.step(&mut f) {
                    StepResult::Continue => writes += usize::from(byte_store),
                    StepResult::Fault(fault) => {
                        assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                        return Err(writes);
                    }
                    other => panic!("unexpected copy step {other:?}"),
                }
            }
            panic!("copy did not finish")
        };
        assert_eq!(run(16, 8), Ok((42, 8)));
        // Nine bytes would fit in the physical 32-byte allocation.
        for n in [9, u64::MAX] {
            assert_eq!(run(16, n), Err(0));
        }
        if offset.is_none() {
            for at in [17, 24, u64::MAX] {
                assert_eq!(run(at, 8), Err(0));
            }
        }
    }
}

#[test]
fn link_rs031_record_projection() {
    use anka::anka64::isa::Cond;
    let modules = named_objects("project");
    let linker = ankald_bridge::bootstrap().unwrap();
    for duo in [false, true] {
        let name = if duo { "advance" } else { "__ankaIndex1_step" };
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        let put = |a: &mut Asm64, at: i32, r: u8| {
            a.movi(12, at);
            a.padd(10, 0, 12);
            a.pwrite(r, 10, 8);
        };
        // Each iterator has its own authority and logical byte count.
        for (base, object, tag, first, count) in if duo {
            vec![(0, 3, 64, 11, 2), (32, 4, 80, 71, 6)]
        } else {
            vec![(0, 3, 32, 11, 2)]
        } {
            a.plocal(2, object);
            a.movi(4, first);
            a.pwrite(4, 2, 1);
            a.movi(12, 1);
            a.padd(6, 2, 12);
            a.movi(4, first + 1);
            a.pwrite(4, 6, 1);
            a.pstore(2, 0, tag);
            a.movi(4, 0);
            put(&mut a, base, 4);
            put(&mut a, base + 8, if base == 0 { 8 } else { 9 });
            a.movi(4, count);
            put(&mut a, base + 16, 4);
        }
        a.movi(4, 97);
        put(&mut a, 24, if duo { 4 } else { 9 });
        let mut calls = vec![];
        for k in 0..2 {
            a.plocal(0, 2);
            a.movi(10, 0);
            a.movi(11, 0);
            calls.push((name, a.here() as u64 * 4));
            a.call(0);
            if duo {
                // Both independently advanced cursors must survive the call.
                a.plocal(4, 2);
                a.movi(12, 24);
                a.padd(10, 4, 12);
                a.pread(4, 10, 8);
                a.cmpi(4, 97);
                a.bcc(Cond::Eq, 2);
                a.trap(0);
            } else if k == 1 {
                a.cmpi(2, 0);
                a.bcc(Cond::Ne, 3);
                a.movi(0, -1);
                a.bcc(Cond::Al, 5);
                a.pread(0, 0, 1);
                a.movi(4, 8);
                a.shl(3, 3, 4);
                a.or(0, 0, 3);
            }
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[if duo { 96 } else { 48 }, 16, 16]).unwrap(),
                "main",
                &calls,
                &[],
                |_| &[1001],
                |s| if s == "main" || duo { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend(modules.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                y,
                stop,
                FaultReason::ControlFlowViolation,
                32768,
            )
        };
        for x in 0..=2 {
            for y in 0..=2 {
                let expected = if duo {
                    let left = if x == 2 { 3 * 256 + 12 } else { 0 };
                    let right = if y == 2 { 7 * 256 + 72 } else { 0 };
                    left * 65536 + right
                } else if x == 2 && y == 2 {
                    3 * 256 + 12
                } else {
                    u64::MAX
                };
                assert_eq!(run(x, y), Ok(expected), "duo={duo}, {x}, {y}");
            }
        }
        assert!(run(17, 2).is_err());
        if duo {
            assert!(run(2, 17).is_err());
        }
    }
}
#[test]
fn link_rs031_tagged() {
    let m = named_objects("tag");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, active, output) in [
        ("__ankaOptRaw_opt", 1, 1),
        ("__ankaOptRaw_packet", 1, 1),
        ("__ankaTag0x0x0_branch", 1, 0),
        ("__ankaTag0x0x0_res", 0, 0),
        ("__ankaTag0x0x0_flow", 0, 0),
        ("__ankaOptRaw_error", 1, 1),
        ("__ankaTag1x4x1_typed", 1, 1),
        ("__ankaOptRaw_null_case", 2, 1),
        ("__ankaOptRaw_empty_case", 2, 0),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        if active != 2 {
            a.mov(0, 8);
            a.plocal(2, 2);
            a.movi(4, 77);
            a.pwrite(4, 2, 1);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        if active != 2 {
            a.cmpi(2, output);
            a.bcc(anka::anka64::isa::Cond::Ne, 2);
            a.pread(0, 0, 1);
        }
        a.movi(4, 8);
        a.shl(2, 2, 4);
        a.or(0, 0, 2);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| if active != 2 { &[1, 1001] } else { &[] },
                |s| if s == "main" { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend(m.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                0,
                stop,
                FaultReason::ControlFlowViolation,
                16384,
            )
        };
        let tag = output as u64;
        if active == 2 {
            assert_eq!(run(0), Ok(tag << 8), "{name}");
        } else {
            assert_eq!(run(active), Ok(77 + (tag << 8)), "{name}");
            assert_eq!(run(1 - active), Ok((1 - tag) << 8), "{name}");
            assert!(run(2).is_err());
            assert!(run(u64::MAX).is_err());
        }
    }
}
#[test]
fn link_rs031_slice_records() {
    let m = named_objects("emptyview");
    linked_scalar_runner(&m)(
        "text_record",
        &["__ankaNullableView_maybe_text", "text_bytes"],
        1,
        &[(vec![0], vec![77]), (vec![1], vec![6])],
    );

    let name = "__ankaRecord48s0x1s16x16s32x1_pieces";
    let linker = ankald_bridge::bootstrap().unwrap();
    // The first field retains the caller's bytes. Both empty roots must
    // survive the callee, permit zero displacement and deny byte access.
    for probe in [0, 64, 80] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.movi(4, 42);
        a.pwrite(4, 2, 1);
        a.movi(4, 1);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 2);
        a.pload(4, 2, 48);
        a.pread(0, 4, 1);
        for offset in [8, 16, 24, 32, 40] {
            a.movi(12, offset);
            a.padd(10, 2, 12);
            a.pread(4, 10, 8);
            a.add(0, 0, 4);
        }
        a.movi(12, 0);
        for tag in [64, 80] {
            a.pload(4, 2, tag);
            a.padd(4, 4, 12);
        }
        if probe != 0 {
            a.pload(4, 2, probe);
            a.pread(6, 4, 1);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[96, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1001, 1],
                |s| if s == name { 3 } else { 1 },
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &m[name]]).unwrap();
        assert_eq!(
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                0,
                0,
                stop,
                FaultReason::ControlFlowViolation,
                4096
            ),
            if probe == 0 { Ok(43) } else { Err(0x2a) },
            "probe {probe}"
        );
    }
}

#[test]
fn link_rs031_emptyview() {
    let m = named_objects("emptyview");
    linked_scalar_runner(&m)("mixed", &["mix"], 1, &[(vec![42], vec![41])]);
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in [
        "__ankaSlice_s1",
        "__ankaMutSlice1_m1",
        "__ankaSlice_s2",
        "__ankaMutSlice2_m2",
        "__ankaSlice_s4",
        "__ankaMutSlice4_m4",
        "__ankaSlice_s8",
        "__ankaMutSlice8_m8",
        "__ankaSlice_s16",
        "__ankaMutSlice16_m16",
        "__ankaSlice_bytes",
        "__ankaMutSlice8_bytesmut",
        "__ankaSlice_direct",
        "__ankaMutSlice8_directmut",
    ] {
        // After the creating frame retires, the pair must remain usable
        // for a zero displacement, with no readable or writable byte.
        for operation in 0..3 {
            let mut a = Asm64::new();
            a.pframe(0);
            a.movi(10, 0);
            a.movi(11, 0);
            let site = a.here() as u64 * 4;
            a.call(0);
            a.movi(4, 0);
            a.padd(0, 0, 4);
            let access = a.here() as usize * 4;
            match operation {
                0 => a.mov(0, 2),
                1 => a.pread(4, 0, 1),
                _ => a.pwrite(4, 0, 1),
            }
            a.punframe();
            let stop = a.here() as u64 * 4;
            a.ret();
            let code = a.to_bytes();
            let opcode = u32::from_le_bytes(code[access..access + 4].try_into().unwrap()) >> 26;
            let main = super::rs02::tc144(
                super::typed_calls(
                    &code,
                    &Frame::independent(),
                    "main",
                    &[(name, site)],
                    &[],
                    |_| &[],
                    |s| if s == "main" { 1 } else { 1001 },
                )
                .unwrap(),
            )
            .unwrap();
            let mut parts = vec![main.as_slice()];
            add_reachable(&mut parts, &m, name);
            let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
            assert_eq!(
                run_image_limit(
                    &image.bytes,
                    image.code_size as usize,
                    0,
                    0,
                    stop,
                    FaultReason::ControlFlowViolation,
                    2048
                ),
                if operation == 0 { Ok(0) } else { Err(opcode) },
                "{name} operation {operation}"
            );
        }
    }
}
#[test]
fn link_rs031_fmtborrow() {
    for dir in ["fmtborrow", "fmtborrow_inline"] {
        let m = named_objects(dir);
        let linker = ankald_bridge::bootstrap().unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.mov(0, 4);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let name = "__ankaFmt_local";
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                "main",
                &[(name, site)],
                &[],
                |_| &[],
                |s| if s == "main" { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &m, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(11)
        );

        // Exercise both protected formatter calls. Supply a test sink and
        // the outer Display entry, leaving the two constructors, borrowed
        // descriptor reload and inner formatter in the compiled Rust image.
        let display = m
            .values()
            .find_map(|bytes| {
                AomModule::parse(bytes)
                    .unwrap()
                    .symbols
                    .iter()
                    .find(|s| s.parameter_types == [1001, 1001] && !m.contains_key(&s.name))
                    .map(|s| s.name.clone())
            })
            .unwrap();
        let dispatch = super::rs02::formatter_dispatch().unwrap();
        let mut m = m;
        for (name, args) in [
            ("consume", &[1001, 1001, 1][..]),
            (display.as_str(), &[1001, 1001][..]),
        ] {
            let mut a = Asm64::new();
            a.pframe(0);
            let mut calls = vec![];
            if name != "consume" {
                calls.push(("__ankaFmt_relay", a.here() as u64 * 4));
                a.call(0);
            }
            a.cmpi(4, 0);
            a.bcc(anka::anka64::isa::Cond::Eq, 2);
            a.trap(0);
            a.movi(12, 1);
            a.padd(0, 0, 12);
            a.pread(8, 0, 1);
            a.cmpi(8, i32::from(if name == "consume" { b'o' } else { b'i' }));
            a.bcc(anka::anka64::isa::Cond::Eq, 2);
            a.trap(0);
            a.pmov(0, 2);
            a.plocal(2, 0);
            a.movi(10, 0);
            a.movi(11, 0);
            calls.push(("__anka_fmt_dispatch", a.here() as u64 * 4));
            a.call(0);
            a.punframe();
            a.ret();
            let bytes = super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                name,
                &calls,
                args,
                |s| {
                    if s == "__ankaFmt_relay" {
                        &[1001]
                    } else {
                        &[1001, 1001]
                    }
                },
                |s| if s == "__ankaFmt_relay" { 1001 } else { 1 },
            )
            .unwrap();
            m.insert(name.into(), super::rs02::tc144(bytes).unwrap());
        }
        m.insert("__anka_fmt_dispatch".into(), dispatch);
        let deps = m
            .keys()
            .map(String::as_str)
            .filter(|&s| s != "nested")
            .collect::<Vec<_>>();
        linked_scalar_runner(&m)(
            "nested",
            &deps,
            1,
            &[(vec![73], vec![0]), (vec![74], vec![1])],
        );
    }
}

#[test]
fn link_rs031_nonnull() {
    let m = named_objects("nonnull");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in [
        "read",
        "change",
        "window",
        "node_window",
        "oversized",
        "writable",
        "shared",
        "field",
        "count",
        "count_mut",
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.pwrite(8, 0, 8);
        a.movi(12, 8);
        a.padd(2, 0, 12);
        a.pwrite(9, 2, 8);
        let tags: &[u64] = if matches!(name, "window" | "node_window") || name.starts_with("count")
        {
            a.mov(2, 9);
            &[1001, 1]
        } else {
            &[1001]
        };
        let site = a.here() as u64 * 4;
        a.call(0);
        if matches!(name, "window" | "node_window") {
            a.plocal(2, 2);
            a.pread(0, 2, 8);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend(m.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                y,
                stop,
                FaultReason::ControlFlowViolation,
                16384,
            )
        };
        match name {
            "window" | "node_window" => {
                let original = 0x0807060504030201;
                assert_eq!(run(original, 5), Ok(0x0807510504030201));
                assert!(run(original, 6).is_err());
                assert!(run(original, u64::MAX).is_err());
            }
            "count" | "count_mut" => {
                assert_eq!(run(42, 0), Ok(0));
                assert_eq!(run(42, 3), Ok(3));
                assert!(run(42, u64::MAX).is_err());
            }
            "field" => assert_eq!(run(42, 72), Ok(72)),
            "writable" => assert_eq!(run(42, 0), Ok(99)),
            "shared" | "oversized" => assert!(run(42, 0).is_err()),
            _ => assert_eq!(
                run(42, 0),
                Ok(if name == "read" { 42 } else { 73 }),
                "{name}"
            ),
        }
    }
}

#[test]
fn link_rs031_nnpacket() {
    let m = named_objects("nnpacket");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, expected) in [
        ("split", Some(42 ^ 11)),
        ("partial", Some(42 ^ 7)),
        ("packet", Some(42 ^ 255)),
        ("short", None),
        ("denied", None),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.pwrite(8, 0, 8);
        a.pwrite(9, 2, 8);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 3);
        a.pread(0, 2, 8);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1001],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend(m.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = run_image_limit(
            &image.bytes,
            image.code_size as usize,
            42,
            11,
            stop,
            FaultReason::ControlFlowViolation,
            16384,
        );
        assert_eq!(run.ok(), expected, "{name}");
    }
}

#[test]
fn link_rs031_nnopaque() {
    let m = named_objects("nnopaque");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["relay", "__ankaOpaque1x0_nested", "__ankaOpaque1x0_record"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.pwrite(8, 0, 8);
        let erased = name != "relay";
        if erased {
            // A tagged cell is not a Rust u64. Recovering it with PLOAD
            // after the Rust calls checks the tag and the referent.
            a.plocal(2, 3);
            a.pstore(0, 2, 0);
            a.plocal(0, 3);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        if erased {
            a.pload(2, 0, 0);
            a.pread(0, 2, 8);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001],
                |sym| if sym == name && erased { 1001 } else { 1 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend(m.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = run_image_limit(
            &image.bytes,
            image.code_size as usize,
            42,
            11,
            stop,
            FaultReason::ControlFlowViolation,
            16384,
        );
        assert_eq!(run, Ok(42), "{name}");
    }
}

#[test]
fn link_rs031_nnforward() {
    let modules = named_objects("nnforward");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, w) in [("__ankaPu64_u64_first", 1), ("__ankaPu64_u64_last", 4)] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        for (i, x) in [7, 3, 7, 7, 7].into_iter().enumerate() {
            a.movi(4, i as i32 * w);
            a.padd(6, 2, 4);
            a.movi(4, x);
            a.pwrite(4, 6, w as _);
        }
        a.pstore(2, 0, 16);
        for (off, reg) in [(0, 8), (8, 9), (32, 4)] {
            a.movi(4, off);
            a.padd(6, 0, 4);
            a.movi(4, 5 * w);
            a.pwrite(reg, 6, 8);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[64, 32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        for (start, end, expected) in [
            (1, 4, Some(if w == 1 { 1 } else { 2 })),
            (1, 2, None),
            (3, 3, None),
            (0, 1, Some(0)),
        ] {
            let (mut c, mut f) = machine(
                &image.bytes,
                image.code_size as usize,
                start * w as u64,
                end * w as u64,
            );
            for _ in 0..8192 {
                if c.pc == stop {
                    break;
                }
                let pc = c.pc;
                let step = c.step(&mut f);
                ankald_bridge::service_literal(&mut c, &f);
                assert!(
                    matches!(step, StepResult::Continue),
                    "{name} {start} {end} {pc} {step:?}"
                );
            }
            assert_eq!(c.pc, stop);
            assert_eq!(
                c.r[0],
                u64::from(expected.is_some()),
                "{name} {start} {end}"
            );
            if let Some(i) = expected {
                assert_eq!(c.r[1], i, "{name}");
            }
        }
    }
}
#[test]
fn link_rs031_nndistance() {
    let m = named_objects("nnforward");
    let linker = ankald_bridge::bootstrap().unwrap();
    // Exercise the monomorphized method as well as its descriptor caller.
    let wrapper = AomModule::parse(&m["same"]).unwrap();
    let method = wrapper.symbols[1].name.as_str();
    for name in ["same", method] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        if name == "same" {
            a.mov(2, 8);
            a.movi(3, 12);
            a.movi(4, 0);
        } else {
            a.movi(2, 3);
            a.mov(3, 8);
            a.mov(4, 9);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1, 1, 1],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &m, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| execute_words(&image.bytes, image.code_size as usize, x, y, stop);
        assert_eq!(run(12, 4), Ok(if name == "same" { 0 } else { 2 }));
        assert_eq!(run(0, 0), Ok(0));
        assert!(run(3, 0).is_err());
        assert!(run(16, 0).is_err());
        if name == method {
            assert!(run(4, 8).is_err());
        }
    }
}

#[test]
fn link_rs031_branchabi() {
    let m = named_objects("branchabi");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["choice", "select", "octets", "read_packet", "raw_field"] {
        let mut a = Asm64::new();
        a.pframe(0);
        let packet = matches!(name, "read_packet" | "raw_field");
        if packet {
            a.plocal(0, 2);
            a.plocal(2, 3);
            a.pwrite(8, 2, 8);
            a.pstore(2, 0, 16);
            a.movi(4, 8);
            a.padd(6, 0, 4);
            a.pwrite(9, 6, 4);
        } else {
            a.mov(0, 8);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| if packet { &[1001] } else { &[1] },
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &m, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        for x in [0, 1, 0xffff] {
            let expected = match name {
                "choice" if x == 0 => 1 | (42 << 8),
                "choice" => x << 32,
                "select" if x == 0 => 99,
                "select" => x + 24,
                "octets" if x == 0 => 0,
                "octets" => 0x11_0d_0b_00_01 | ((x & 255) << 8),
                "read_packet" => x + 37,
                _ => 37,
            };
            assert_eq!(
                run_image_limit(
                    &image.bytes,
                    image.code_size as usize,
                    x,
                    37,
                    stop,
                    FaultReason::ControlFlowViolation,
                    8192
                )
                .map(|v| match (name, x) {
                    // Ignore inactive payload bytes and ABI padding.
                    ("octets", 0) => v & 255,
                    ("octets", _) => v & 0xff_ffff_ffff,
                    _ => v,
                }),
                Ok(expected),
                "{name} {x}"
            );
        }
    }
}

#[test]
fn link_rs031_closureabi() {
    let modules = named_objects("closureabi");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["owned", "change", "view", "plain", "local", "slice"] {
        let mut a = Asm64::new();
        a.pframe(0);
        let tags: &[u64] = if name == "plain" {
            a.movi(0, 7);
            a.mov(1, 8);
            a.movi(2, 11);
            a.mov(3, 9);
            &[1, 1, 1, 1]
        } else if name == "local" {
            a.mov(0, 8);
            a.mov(1, 9);
            &[1, 1]
        } else if name == "slice" {
            a.plocal(0, 2);
            a.mov(2, 8);
            a.plocal(4, 3);
            a.movi(6, 5);
            &[1001, 1, 1001, 1]
        } else {
            a.plocal(0, 2);
            a.plocal(2, 3);
            a.pwrite(8, 0, 8);
            a.pwrite(9, 2, 8);
            a.movi(4, 5);
            &[1001, 1001, 1]
        };
        let site = a.here() as u64 * 4;
        a.call(0);
        if matches!(name, "owned" | "change" | "slice") {
            // Check observable mutation independently of the returned scalar.
            a.plocal(2, 3);
            a.pread(4, 2, 8);
            a.movi(6, 32);
            a.shl(4, 4, 6);
            a.or(0, 0, 4);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                y,
                stop,
                FaultReason::ControlFlowViolation,
                8192,
            )
        };
        if name == "plain" {
            assert_eq!(run(0, 1), Ok(12));
            assert_eq!(run(1, 1), Ok(18));
            assert_eq!(run(1, 0), Ok(17));
        } else {
            if name == "slice" {
                assert!(run(33, 0).is_err());
            }
            for (x, y) in [(2, 31), (22, 4)] {
                let result = match name {
                    "slice" => x + 5,
                    "local" => x + 2 * y,
                    "owned" => x ^ 5,
                    "change" => y + 2 * x + 13,
                    _ => x ^ y ^ 5,
                };
                let expected = if matches!(name, "view" | "local") {
                    result
                } else {
                    result | result << 32
                };
                assert_eq!(run(x, y), Ok(expected), "{name}");
            }
        }
    }
}

#[test]
fn link_rs031_directenv() {
    let modules = named_objects("directenv");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in [
        "direct",
        "pair",
        "nested",
        "borrowed",
        "mutable",
        "indirect",
        "shared_zst",
        "fat",
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        let tags: &[u64] = match name {
            "direct" | "pair" => {
                a.mov(0, 8);
                &[1]
            }
            "nested" => {
                a.mov(0, 8);
                a.mov(1, 9);
                &[1, 1]
            }
            "indirect" => {
                a.plocal(0, 2);
                a.pwrite(8, 0, 8);
                a.plocal(2, 3);
                a.mov(4, 9);
                &[1001, 1001, 1]
            }
            "shared_zst" => {
                a.plocal(0, 2);
                a.pwrite(8, 0, 8);
                &[1001]
            }
            "fat" => {
                a.plocal(0, 2);
                a.mov(2, 8);
                &[1001, 1]
            }
            _ => {
                a.plocal(0, 2);
                a.pwrite(8, 0, 8);
                a.mov(2, 9);
                &[1001, 1]
            }
        };
        let site = a.here() as u64 * 4;
        a.call(0);
        if matches!(name, "mutable" | "indirect") {
            a.plocal(2, if name == "indirect" { 3 } else { 2 });
            a.pread(4, 2, 8);
            a.movi(6, 32);
            a.shl(4, 4, 6);
            a.or(0, 0, 4);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                y,
                stop,
                FaultReason::ControlFlowViolation,
                8192,
            )
        };
        for (x, y) in [(0, 31), (22, 4)] {
            let expected = match name {
                "direct" => x ^ 31,
                "pair" => x ^ 9 ^ 'λ' as u64,
                "mutable" => ((x + 3) ^ y) | ((x + 3) << 32),
                "indirect" => (x ^ y) | ((x ^ y) << 32),
                "shared_zst" => x ^ 19,
                "fat" => x + 4,
                _ => x ^ y,
            };
            assert_eq!(run(x, y), Ok(expected), "{name}");
        }
        if name == "fat" {
            assert!(run(33, 0).is_err());
        }
    }
}

#[test]
fn link_rs031_reborrow() {
    let modules = named_objects("reborrow");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, present) in [
        ("recursive", 0),
        ("receiver", 0),
        ("receiver", 1),
        ("receiver", 2),
        ("pair_reborrow", 0),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        let tags: &[u64] = if name != "receiver" {
            a.pwrite(8, 0, 8);
            a.mov(2, 9);
            &[1001, 1]
        } else {
            a.movi(4, present);
            a.pwrite(4, 0, 8);
            if present == 1 {
                a.movi(12, 8);
                a.padd(2, 0, 12);
                a.pwrite(4, 2, 8);
                a.movi(12, 64);
                a.padd(2, 0, 12);
                a.plocal(4, 3);
                a.pstore(4, 2, 0);
            }
            a.movi(12, 32);
            a.padd(2, 0, 12);
            a.pwrite(8, 2, 4);
            a.movi(12, 36);
            a.padd(2, 0, 12);
            a.pwrite(9, 2, 4);
            &[1001]
        };
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 2);
        if name == "receiver" {
            a.pread(6, 2, 8);
            a.add(0, 0, 6);
            a.movi(12, 32);
            a.padd(2, 2, 12);
        }
        a.pread(4, 2, 4);
        a.movi(6, 32);
        a.shl(4, 4, 6);
        a.or(0, 0, 4);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[80, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        for (x, y) in [(0, 31), (22, 4)] {
            let actual = run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                y,
                stop,
                FaultReason::ControlFlowViolation,
                8192,
            );
            if present == 2 {
                assert!(actual.is_err());
                continue;
            }
            let expected = if name == "pair_reborrow" {
                (x + 2 * y) | ((x + y) << 32)
            } else if name == "recursive" {
                (2 * x + 3 * y + 10) | ((x + 2 * y) << 32)
            } else {
                (x + 1 + y) | ((x + 1) << 32)
            };
            assert_eq!(actual, Ok(expected), "{name} present={present}");
        }
    }
}

#[test]
fn link_rs031_payload() {
    let modules = named_objects("payload");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["advance", "read", "tagged", "field", "require", "single"] {
        let direct = matches!(name, "field" | "require");
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        // The second word of Pair starts after the padded enum tag.
        let offset = if direct || name == "single" {
            8
        } else if name == "tagged" {
            3
        } else {
            16
        };
        let width = if name == "tagged" { 1 } else { 8 };
        if direct {
            a.mov(2, 8);
            a.movi(4, 6);
            a.pwrite(4, 0, 8);
        } else {
            if name == "single" {
                a.movi(4, 6);
                a.pwrite(4, 0, 8);
            } else {
                a.pwrite(8, 0, 1);
            }
            if name != "tagged" {
                a.movi(12, 8);
                a.padd(2, 0, 12);
                a.movi(4, 6);
                a.pwrite(4, 2, 8);
            }
        }
        a.movi(12, offset);
        a.padd(4, 0, 12);
        a.pwrite(9, 4, width);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 2);
        a.movi(12, offset);
        a.padd(4, 2, 12);
        a.pread(4, 4, width);
        a.movi(6, 32);
        a.shl(4, 4, 6);
        a.or(0, 0, 4);
        // Check that the discriminant or preceding word is unchanged too.
        a.pread(4, 2, 1);
        a.movi(6, 48);
        a.shl(4, 4, 6);
        a.or(0, 0, 4);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let tags: &[u64] = if direct { &[1001, 1] } else { &[1001] };
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        for (tag, y) in [(0, 3), (1, 17), (2, 41)] {
            let actual = run_image_limit(
                &image.bytes,
                image.code_size as usize,
                tag,
                y,
                stop,
                FaultReason::ControlFlowViolation,
                8192,
            );
            if (direct && tag == 2) || (name == "require" && tag == 0) {
                assert!(actual.is_err(), "{name} {tag}");
                continue;
            }
            let (result, stored) = match name {
                "single" => (y + 6, y + 6),
                "advance" | "require" if tag == 1 => (y + 6, y + 6),
                "advance" => (77, y),
                "read" => (if tag == 1 { y } else { 88 }, y),
                "field" if tag == 0 => (99, y),
                "tagged" if tag == 2 => (55, y),
                _ => (y + 1, y + 1),
            };
            let first = if direct || name == "single" { 6 } else { tag };
            assert_eq!(
                actual,
                Ok(result | (stored << 32) | (first << 48)),
                "{name} {tag}"
            );
        }
    }
}

#[test]
fn link_rs031_clret() {
    let modules = named_objects("clret");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in [
        "direct", "pair", "indirect", "deep", "mix", "view", "shared",
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.pwrite(8, 0, 8);
        let tags: &[u64] = if name == "view" {
            a.movi(2, 7);
            &[1001, 1]
        } else if matches!(name, "direct" | "deep" | "mix" | "shared") {
            &[1001]
        } else {
            a.plocal(2, 3);
            a.pwrite(9, 2, 8);
            &[1001, 1001]
        };
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 2);
        a.pread(4, 2, 8);
        a.movi(6, 32);
        a.shl(4, 4, 6);
        a.or(0, 0, 4);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        for (x, y) in [(0, 31), (22, 4)] {
            let actual = run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                y,
                stop,
                FaultReason::ControlFlowViolation,
                8192,
            );
            let (result, stored) = match name {
                "shared" => (x + 3, x),
                "view" => (7, x),
                "deep" => (x + 13, x + 13),
                "mix" => (x + 7, x + 7),
                "direct" => (x + 5, x + 2),
                "pair" => (x + y, x + y),
                _ => (x + y + 11, x + y + 11),
            };
            assert_eq!(actual, Ok(result | (stored << 32)), "{name}");
        }
    }
}

#[test]
fn link_rs031_readchar() {
    let modules = named_objects("readchar");
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.pwrite(8, 0, 8);
    a.mov(2, 9);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let link = |name: &str| {
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        ankald_bridge::link_modules(&linker, &parts).unwrap()
    };
    let image = link("consume");
    for (x, n, first, second, left) in [
        (255, 0, 256, 256, 0),
        (0, 1, 0, 256, 0),
        (255, 1, 255, 256, 0),
        (0x1234, 2, 52, 18, 0),
        (0x303100, 3, 0, 49, 1),
    ] {
        let want = first + second * 512 + left * 262144;
        assert_eq!(
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                n,
                stop,
                FaultReason::ControlFlowViolation,
                16384
            ),
            Ok(want),
            "{x} {n}"
        );
    }
    let image = link("first_word");
    for (x, n, want) in [
        (0x1234, 0, 65536),
        (0xffff, 1, 65535),
        (0x56781234, 2, 131072 + 0x1234),
    ] {
        assert_eq!(
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                n,
                stop,
                FaultReason::ControlFlowViolation,
                16384
            ),
            Ok(want),
            "{x} {n}"
        );
    }
}

#[test]
fn link_rs031_slicejoin() {
    let modules = named_objects("slicejoin");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["scan", "swap", "which", "stacked", "edit_bytes"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.pwrite(8, 0, 8);
        let tags: &[u64] = if matches!(name, "swap" | "stacked") {
            a.movi(2, 3);
            a.plocal(4, 3);
            a.movi(6, 91);
            a.pwrite(6, 4, 8);
            a.movi(6, 1);
            a.mov(7, 9);
            &[1001, 1, 1001, 1, 1]
        } else {
            a.mov(2, 9);
            &[1001, 1]
        };
        let site = a.here() as u64 * 4;
        a.call(0);
        if name == "edit_bytes" {
            a.plocal(2, 2);
            a.pread(4, 2, 1);
            a.movi(6, 16);
            a.shl(4, 4, 6);
            a.or(0, 0, 4);
        }
        if name == "stacked" {
            // Observe both caller buffers as well as the returned value.
            for (slot, shift) in [(2, 16), (3, 24)] {
                a.plocal(2, slot);
                a.pread(4, 2, 1);
                a.movi(6, shift);
                a.shl(4, 4, 6);
                a.or(0, 0, 4);
            }
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, n| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                n,
                stop,
                FaultReason::ControlFlowViolation,
                32768,
            )
        };
        if name == "swap" {
            // Cycles must move both tags and their different logical lengths.
            for n in 0..5 {
                assert_eq!(
                    run(42, n),
                    Ok(if n % 2 == 0 { 0x03012a5b } else { 0x01035b2a }),
                    "swap {n}"
                );
            }
        } else if name == "stacked" {
            assert_eq!(run(42, 0), Ok(0x5b2b032b));
            assert_eq!(run(42, 1), Ok(0x5c2a015c));
        } else if name == "edit_bytes" {
            // Some(empty), Some(nonempty), None and a wider mutable borrow.
            assert_eq!(run(42, 0), Ok(0x2a0000));
            assert_eq!(run(42, 1), Ok(0x2b012b));
            assert_eq!(run(42, 2), Ok(0x2a00ff));
            assert_eq!(run(42, 3), Ok(0x2b032b));
        } else if name == "which" {
            assert_eq!(run(0, 0), Ok(256 + u64::from(b'!')));
            assert_eq!(run(0, 1), Ok(256 + u64::from(b'?')));
            assert_eq!(run(0x7861, 2), Ok(512 + u64::from(b'a')));
        } else {
            // The backing storage contains bytes beyond the logical end.
            let bytes = *b"019x123!";
            for n in 0..=bytes.len() {
                let rest = &bytes[..n];
                let rest = &rest[rest.iter().take_while(|b| b.is_ascii_digit()).count()..];
                let expected = rest.len() * 256 + usize::from(rest.first().copied().unwrap_or(0));
                assert_eq!(
                    run(u64::from_le_bytes(bytes), n as u64),
                    Ok(expected as u64),
                    "scan {n}"
                );
            }
        }
    }
}

#[test]
fn link_rs031_format_count() {
    use super::rs02::{Returns, Scalar, emit_rs02};
    use cranelift_codegen::{
        cursor::{Cursor, FuncCursor},
        ir::{
            AbiParam, ArgumentPurpose, Function, InstBuilder, MemFlags, StackSlotData,
            StackSlotKind,
            types::{I16, I32, I64},
        },
    };
    // Mirror the pinned core's private ArgumentType::Count constructor.
    let emit = |tag, ty, at: i32| {
        let mut f = Function::new();
        f.signature
            .params
            .push(AbiParam::special(I64, ArgumentPurpose::StructReturn));
        f.signature.params.push(AbiParam::new(I64));
        let slot =
            f.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 3));
        let b = f.dfg.make_block();
        f.layout.append_block(b);
        let out = f.dfg.append_block_param(b, I64);
        let x = f.dfg.append_block_param(b, I64);
        let mut c = FuncCursor::new(&mut f);
        c.goto_bottom(b);
        let count = c.ins().ireduce(ty, x);
        c.ins().stack_store(count, slot, at);
        let zero = c.ins().iconst(I64, tag);
        c.ins().stack_store(zero, slot, 0);
        let a = c.ins().stack_load(I64, slot, 0);
        let b = c.ins().stack_load(I64, slot, 8);
        c.ins().store(MemFlags::trusted(), a, out, 0);
        c.ins().store(MemFlags::trusted(), b, out, 8);
        c.ins().return_(&[]);
        emit_rs02(
            &f,
            "make_count",
            &[Some(Scalar::Int(64, false))],
            &Returns::Argument,
            false,
            false,
            false,
            false,
            &Default::default(),
            &Default::default(),
        )
    };
    assert!(emit(1, I16, 8).is_err());
    assert!(emit(0, I32, 8).is_err());
    assert!(emit(0, I16, 10).is_err());
    let obj = emit(0, I16, 8).unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    // Start with two real protected fields to test replacement.
    a.plocal(4, 3);
    a.pstore(4, 0, 0);
    a.pstore(4, 0, 16);
    a.mov(2, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(2, 2);
    a.pload(4, 2, 0);
    a.movi(6, 16);
    a.padd(2, 2, 6);
    a.pread(0, 2, 8);
    a.or(0, 0, 4);
    a.or(0, 0, 5);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[32, 16]).unwrap(),
        "main",
        &[("make_count", site)],
        &[],
        |_| &[1001, 1],
        |s| if s == "main" { 1 } else { 3 },
    )
    .unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &obj]).unwrap();
    for n in [0, 1, 42, 32768, 65535] {
        assert_eq!(
            execute(&image.bytes, image.code_size as usize, n, 0, stop),
            Ok(n)
        );
    }
}

#[test]
fn link_rs031_writer_char() {
    use super::rs02::{Data, Returns, Scalar, emit_rs02, tc144};
    use cranelift_codegen::{
        cursor::{Cursor, FuncCursor},
        ir::{
            AbiParam, Function, InstBuilder, MemFlags,
            types::{I8, I32, I64},
        },
    };
    let emit = |offset: i32| {
        let mut f = Function::new();
        f.signature
            .params
            .extend([AbiParam::new(I64), AbiParam::new(I32)]);
        f.signature.returns.push(AbiParam::new(I8).uext());
        let sig = f.signature.clone();
        let sig = f.import_signature(sig);
        let entry = f.dfg.make_block();
        f.layout.append_block(entry);
        let fmt = f.dfg.append_block_param(entry, I64);
        let ch = f.dfg.append_block_param(entry, I32);
        let mut c = FuncCursor::new(&mut f);
        c.goto_bottom(entry);
        let data = c.ins().load(I64, MemFlags::trusted(), fmt, 0);
        let table = c.ins().load(I64, MemFlags::trusted(), fmt, 8);
        let target = c
            .ins()
            .load(I64, MemFlags::trusted().with_readonly(), table, offset);
        let call = c.ins().call_indirect(sig, target, &[data, ch]);
        let result = c.func.dfg.first_result(call);
        c.ins().return_(&[result]);
        emit_rs02(
            &f,
            "pad_char",
            &[Some(Scalar::Formatter), Some(Scalar::Int(32, false))],
            &Returns::Scalars(vec![Scalar::Int(8, false)]),
            false,
            false,
            false,
            false,
            &Default::default(),
            &Data::default(),
        )
    };
    assert!(emit(24).is_err());
    let dispatch = emit(32).unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.pwrite(8, 2, 4);
    a.pstore(2, 0, 32);
    a.plocal(2, 4);
    let target = a.here() as u64 * 4;
    a.pfunc(0);
    a.pstore(4, 2, 48);
    a.pstore(2, 0, 48);
    a.mov(2, 9);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[64, 16, 64]).unwrap(),
            "main",
            &[("write_char", target), ("pad_char", site)],
            &[],
            |_| &[1001, 1],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.pread(4, 0, 4);
    a.xor(0, 4, 2);
    a.punframe();
    a.ret();
    let method = tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "write_char",
            &[],
            &[1001, 1],
            |_| &[],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &dispatch, &method]).unwrap();
    for ch in [32, 0x3bb, 0x1f642] {
        for status in [0, 1] {
            assert_eq!(
                execute_words(
                    &image.bytes,
                    image.code_size as usize,
                    ch,
                    ch ^ status,
                    stop
                ),
                Ok(status)
            );
        }
    }
}

#[test]
fn link_rs031_argument_consumers() {
    use super::rs02::{Data, Returns, Scalar, emit_rs02, tc144};
    use cranelift_codegen::{
        cursor::{Cursor, FuncCursor},
        ir::{
            AbiParam, Function, InstBuilder, MemFlags, StackSlotData, StackSlotKind,
            condcodes::IntCC,
            types::{I8, I16, I64},
        },
    };
    // Exercise the CLIF operations used by the private core::fmt::rt methods.
    let emit = |dispatch: bool, authorized: bool, reverse: bool| {
        let mut f = Function::new();
        f.signature.params.push(AbiParam::new(I64));
        let [entry, count, placeholder] = std::array::from_fn(|_| {
            let b = f.dfg.make_block();
            f.layout.append_block(b);
            b
        });
        let arg = f.dfg.append_block_param(entry, I64);
        let mut params = vec![Some(Scalar::Vector(16))];
        let (name, result) = if dispatch {
            f.signature.params.push(AbiParam::new(I64));
            f.signature.returns.push(AbiParam::new(I8).uext());
            params.push(Some(Scalar::Formatter));
            ("render_arg", vec![Scalar::Int(8, false)])
        } else {
            f.signature.returns.extend([AbiParam::new(I16); 2]);
            ("read_count", vec![Scalar::Int(16, false); 2])
        };
        let mut c = FuncCursor::new(&mut f);
        c.goto_bottom(entry);
        let value = c.ins().load(I64, MemFlags::trusted(), arg, 0);
        let null = c.ins().icmp_imm(IntCC::Equal, value, 0);
        c.ins().brif(null, count, &[], placeholder, &[]);
        c.goto_bottom(count);
        if dispatch {
            let err = c.ins().iconst(I8, 1);
            c.ins().return_(&[err]);
        } else {
            let n = c.ins().load(I16, MemFlags::trusted(), arg, 8);
            let some = c.ins().iconst(I16, 1);
            c.ins().return_(&[some, n]);
        }
        c.goto_bottom(placeholder);
        if dispatch {
            let fmt = c.func.dfg.append_block_param(entry, I64);
            let sig = c.func.signature.clone();
            let sig = c.func.import_signature(sig);
            let slot = c.func.create_sized_stack_slot(StackSlotData::new(
                StackSlotKind::ExplicitSlot,
                8,
                3,
            ));
            let code = c.ins().load(I64, MemFlags::trusted(), arg, 8);
            c.ins().stack_store(value, slot, 0);
            let receiver = c.ins().stack_load(I64, slot, 0);
            let (code, receiver) = if reverse {
                (receiver, code)
            } else {
                (code, receiver)
            };
            let call = c.ins().call_indirect(sig, code, &[receiver, fmt]);
            let result = c.func.dfg.first_result(call);
            c.ins().return_(&[result]);
        } else {
            let none = c.ins().iconst(I16, 0);
            c.ins().return_(&[none, none]);
        }
        let data = Data {
            formatter_call: authorized,
            ..Default::default()
        };
        emit_rs02(
            &f,
            name,
            &params,
            &Returns::Scalars(result),
            false,
            !dispatch,
            false,
            false,
            &Default::default(),
            &data,
        )
    };
    assert!(emit(true, false, false).is_err());
    assert!(emit(true, true, true).is_err());
    let dispatch = emit(true, true, false).unwrap();
    let read = tc144(emit(false, false, false).unwrap()).unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    for count in [true, false] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        let mut calls = vec![];
        if count {
            a.movi(2, 0);
            a.movi(3, 0);
            a.pstore(2, 0, 0);
            a.movi(12, 16);
            a.padd(2, 0, 12);
            a.pwrite(8, 2, 8);
        } else {
            a.plocal(2, 3);
            a.pwrite(8, 2, 8);
            a.pstore(2, 0, 0);
            calls.push(("display", a.here() as u64 * 4));
            a.pfunc(0);
            a.pstore(4, 0, 16);
            a.plocal(2, 4);
            a.pwrite(9, 2, 8);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        calls.push(("read_count", a.here() as u64 * 4));
        a.call(0);
        if count {
            a.movi(2, 16);
            a.shl(0, 0, 2);
            a.or(0, 0, 1);
        } else {
            a.cmpi(0, 0);
            a.bcc(anka::anka64::isa::Cond::Eq, 2);
            a.trap(0);
            a.plocal(0, 2);
            a.plocal(2, 4);
            a.movi(10, 0);
            a.movi(11, 0);
            calls.push(("render_arg", a.here() as u64 * 4));
            a.call(0);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 16, 64]).unwrap(),
                "main",
                &calls,
                &[],
                |s| {
                    if s == "read_count" {
                        &[1001]
                    } else {
                        &[1001, 1001]
                    }
                },
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        a.pread(4, 0, 8);
        a.pread(6, 2, 8);
        a.xor(0, 4, 6);
        a.punframe();
        a.ret();
        let callback = tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                "display",
                &[],
                &[1001, 1001],
                |_| &[],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), read.as_slice()];
        if !count {
            parts.extend([dispatch.as_slice(), callback.as_slice()]);
        }
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| execute_words(&image.bytes, image.code_size as usize, x, y, stop);
        if count {
            for n in [0, 1, 32768, 65535] {
                assert_eq!(run(n, 0), Ok(65536 + n));
            }
        } else {
            assert_eq!(run(42, 42), Ok(0));
            assert_eq!(run(42, 43), Ok(1));
        }
    }
}

#[test]
fn link_rs031_adapters() {
    let m = named_objects("adapters");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["mapped", "inspect", "nested", "optional_map", "mutable"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.mov(2, 8);
        a.mov(3, 9);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let tags: &[u64] = if name == "mapped" {
            &[1001, 1]
        } else {
            &[1001, 1, 1]
        };
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &m, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                y,
                stop,
                FaultReason::ControlFlowViolation,
                8192,
            )
        };
        for n in [0, 1, 7, 16] {
            if name == "mapped" {
                assert_eq!(run(n, 0), Ok(n));
            } else {
                assert_eq!(run(n, 0), Ok(0));
                assert_eq!(run(n, 1), Ok(n + 1));
            }
        }
        assert!(run(17, 1).is_err());
    }
}

#[test]
fn link_rs031_escape_states() {
    let m = named_objects("adapters");
    let name = "__ankaRecord56m0_states";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.mov(4, 8);
    a.movi(5, 42);
    a.pwrite(5, 2, 1);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(2, 2);
    // Verify the cursor presence and every word of both subrecords.
    for (at, expected) in [
        (0, 1),
        (16, 42),
        (20, 2),
        (24, 3),
        (28, 4),
        (32, 5),
        (36, 6),
        (40, 7),
        (44, 8),
        (48, 9),
        (52, 42),
    ] {
        a.movi(12, at);
        a.padd(6, 2, 12);
        a.pread(0, 6, if at == 0 { 8 } else { 4 });
        a.cmpi(0, expected);
        a.bcc(anka::anka64::isa::Cond::Eq, 2);
        a.trap(0);
    }
    a.movi(12, 8);
    a.padd(6, 2, 12);
    a.pread(0, 6, 8);
    a.pload(4, 2, 64);
    a.pread(6, 4, 1);
    a.add(0, 0, 6);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[80, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1001, 1, 1],
            |s| if s == "main" { 1 } else { 3 },
        )
        .unwrap(),
    )
    .unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &m, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for n in [1, 7, 16] {
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, n, 0, stop),
            Ok(42 + n)
        );
    }
}

#[test]
fn link_rs031_concrete_vtable() {
    use super::rs02::{Data, attach, tc144};
    let m = named_objects("dynfmt");
    let mut parts = vec![];
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.pwrite(8, 0, 4);
    a.plocal(2, 3);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16, 64]).unwrap(),
            "main",
            &[("erase_debug", site)],
            &[],
            |_| &[1001, 1001],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();

    // Consume a &dyn Debug and Formatter. Check the descriptor before
    // dispatching to the actual implementation emitted for Flag.
    let mut a = Asm64::new();
    a.pframe(0);
    for at in [16, 24] {
        a.movi(12, at);
        a.padd(6, 2, 12);
        a.pread(6, 6, 8);
        a.cmpi(6, 4);
        a.bcc(anka::anka64::isa::Cond::Eq, 2);
        a.trap(0);
    }
    a.pload(8, 2, 32);
    a.plocal(10, 2);
    a.pstore(4, 10, 0);
    a.pload(2, 10, 0);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.pcall();
    a.punframe();
    a.ret();
    let consumer = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[16]).unwrap(),
        "inspect_debug",
        &[],
        &[1001, 1001, 1001],
        |_| &[],
        |_| 1,
    )
    .unwrap();
    let consumer = attach(
        consumer,
        &Data::default(),
        &[],
        Some(&std::collections::BTreeMap::new()),
        Some((site, 1001)),
    )
    .unwrap();
    let mut m = m;
    m.insert("inspect_debug".to_string(), consumer);
    parts.push(main.as_slice());
    add_reachable(&mut parts, &m, "erase_debug");
    assert_eq!(parts.len(), 4);
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for (x, expected) in [(42, 0), (43, 1)] {
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, x, 0, stop),
            Ok(expected)
        );
    }
}

#[test]
fn link_rs031_table_methods() {
    let m = named_objects("dynfmt");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["__ankaDyn0_empty_any", "erase_write"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        let any = name.starts_with("__ankaDyn");
        if any {
            a.plocal(8, 2);
            a.pstore(2, 8, 0);
            a.pload(4, 8, 0);
            a.or(0, 4, 5);
            a.cmpi(0, 0);
            a.bcc(anka::anka64::isa::Cond::Ne, 2);
            a.trap(0);
        }
        a.movi(0, 1);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| if any { &[] } else { &[1001] },
                |s| {
                    if s == "main" {
                        1
                    } else if any {
                        1001
                    } else {
                        3
                    }
                },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &m, name);
        // The TypeId method also takes an indirect output pair.
        // The writer imports its consumer and all three methods.
        assert_eq!(parts.len(), if any { 3 } else { 6 });
        if any {
            let export = AomModule::parse(&m[name]).unwrap();
            let method = export.symbols.iter().find(|s| s.is_import()).unwrap();
            assert_eq!(method.parameter_types, [1001, 1001]);
        }
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(1)
        );
    }
}

#[test]
fn link_rs031_projection() {
    let modules = named_objects("projection");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, indexed) in [("selected", true), ("initialized", false)] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        if indexed {
            a.mov(2, 8);
            a.mov(3, 9);
        } else {
            a.pwrite(8, 0, 1);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        let width = if indexed { 4 } else { 1 };
        a.movi(4, 91);
        a.pwrite(4, 0, width);
        a.plocal(2, 2);
        if indexed {
            a.movi(4, 4);
            a.padd(2, 2, 4);
        }
        a.pread(0, 2, width);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let tags: &[u64] = if indexed { &[1001, 1, 1] } else { &[1001] };
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |s| if s == "main" { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let panic;
        if indexed {
            panic = bounds_trap(parts.last().unwrap());
            parts.push(&panic);
        }
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |n, i| execute_words(&image.bytes, image.code_size as usize, n, i, stop);
        assert_eq!(run(2, 1), Ok(91));
        if indexed {
            assert!(run(1, 1).is_err());
            assert!(run(2, 1 << 62).is_err());
        }
    }
}

#[test]
fn link_rs031_debug_field() {
    let mut m = named_objects("debugfield");
    let linker = ankald_bridge::bootstrap().unwrap();
    // Core is metadata-only here. Forward the writer through wrap and
    // count bytes in write_str. Both callbacks add their captured markers.
    let mut helpers = vec![];
    for bytes in m.values() {
        for s in AomModule::parse(bytes)
            .unwrap()
            .symbols
            .iter()
            .filter(|s| s.is_import() && !m.contains_key(&s.name))
        {
            let mut a = Asm64::new();
            a.pframe(0);
            if s.name.contains("write_str") {
                a.pload(6, 0, 32);
                a.pread(8, 6, 8);
                a.add(8, 8, 4);
                a.pwrite(8, 6, 8);
            } else if s.parameter_types == [1001; 4] && s.return_type == 3 {
                a.pload(8, 2, 32);
                a.pstore(8, 0, 32);
            } else if matches!(s.name.as_str(), "emit_debug" | "emit_pointer") {
                let dynamic = s.name == "emit_debug";
                a.pload(6, if dynamic { 4 } else { 2 }, 32);
                a.pread(8, 6, 8);
                a.pread(0, 0, 1);
                a.add(8, 8, 0);
                if dynamic {
                    a.pread(2, 2, 1);
                    a.add(8, 8, 2);
                }
                a.pwrite(8, 6, 8);
            } else {
                continue;
            }
            a.movi(0, 0);
            a.punframe();
            a.ret();
            let helper = super::rs02::tc144(
                super::typed_calls(
                    &a.to_bytes(),
                    &Frame::independent(),
                    &s.name,
                    &[],
                    &s.parameter_types,
                    |_| &[],
                    |_| s.return_type,
                )
                .unwrap(),
            )
            .unwrap();
            helpers.push((s.name.clone(), helper));
        }
    }
    m.extend(helpers);
    for name in ["field_debug", "field_pointer"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.pstore(2, 0, 16);
        a.plocal(4, 4);
        a.pstore(4, 2, 32);
        a.movi(6, 0);
        a.pwrite(6, 4, 8);
        a.movi(12, 16);
        a.padd(6, 2, 12);
        a.pwrite(8, 6, 4);
        a.movi(12, 8);
        a.padd(6, 0, 12);
        a.pwrite(9, 6, 2);
        a.plocal(2, 5);
        a.plocal(4, 6);
        a.movi(6, 20);
        a.pwrite(6, 2, 1);
        a.movi(6, 40);
        a.pwrite(6, 4, 1);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 2);
        a.movi(12, 8);
        a.padd(6, 2, 12);
        a.pread(0, 6, 2);
        a.plocal(2, 4);
        a.pread(4, 2, 8);
        a.add(0, 0, 4);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let dynamic = name == "field_debug";
        let tags: &[u64] = if dynamic { &[1001; 3] } else { &[1001; 2] };
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 64, 16, 16, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |s| if s == name { 3 } else { 1 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &m, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let marker = if dynamic { 60 } else { 20 };
        // Result at +8 and has_fields at +9. Err suppresses the callback.
        for (flags, state, expected) in [
            (0, 0, 256 + 9 + marker),
            (0, 256, 256 + 8 + marker),
            (1 << 23, 0, 256 + 11 + marker),
            (0, 1, 257),
        ] {
            assert_eq!(
                execute_words(&image.bytes, image.code_size as usize, flags, state, stop),
                Ok(expected),
                "{name} {flags} {state}"
            );
        }
    }
}

#[test]
fn link_rs031_nn_steps() {
    let m = named_objects("nnstep");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in [
        "nn_equal",
        "nn_add",
        "nn_back",
        "nn_offset",
        "nn_next",
        "nn_last",
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        for i in 0..8 {
            a.movi(12, i * 4);
            a.padd(6, 0, 12);
            a.movi(4, 41 + i);
            a.pwrite(4, 6, 4);
        }
        a.mov(2, 8);
        a.mov(3, 9);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let tags: &[u64] = if matches!(name, "nn_next" | "nn_last") {
            &[1001, 1]
        } else {
            &[1001, 1, 1]
        };
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &m, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |len, n| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                len,
                n,
                stop,
                FaultReason::ControlFlowViolation,
                16384,
            )
        };
        if name == "nn_equal" {
            assert_eq!(run(4, 0), Ok(0));
            assert_eq!(run(4, 4), Ok(1));
            assert_eq!(run(0, 0), Ok(1));
            assert!(run(4, 5).is_err());
            continue;
        }
        if matches!(name, "nn_next" | "nn_last") {
            assert_eq!(run(0, 0), Ok(99));
            assert_eq!(run(4, 0), Ok(if name == "nn_last" { 44 } else { 41 }));
            continue;
        }
        // Logical length four in an eight-element backing allocation.
        for i in 0u64..4 {
            let (n, expected) = match name {
                "nn_add" => (i, 41 + i),
                "nn_back" => (4 - i, 41 + i),
                _ => (i.wrapping_sub(1), 77),
            };
            assert_eq!(run(4, n), Ok(expected), "{name} {n}");
        }
        let bad = match name {
            "nn_add" => 4,
            "nn_back" => 5,
            _ => 3,
        };
        for n in [bad, 1 << 62, 1 << 63, u64::MAX - 1] {
            assert!(run(4, n).is_err(), "{name} {n}");
        }
    }
}

#[test]
fn link_rs031_wide_units() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "wide_units";
    let m = named_objects("wideiter");
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.pwrite(8, 2, 8);
    a.pstore(2, 0, 32);
    a.movi(4, 0);
    a.pwrite(4, 0, 8);
    a.movi(12, 8);
    a.padd(6, 0, 12);
    a.pwrite(9, 6, 8);
    a.movi(12, 16);
    a.padd(6, 0, 12);
    a.pwrite(4, 6, 2);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &m, name);
    // The valid-input path must never call either diverging panic helper.
    let mut traps = std::collections::BTreeMap::new();
    for bytes in &parts {
        for s in AomModule::parse(bytes)
            .unwrap()
            .symbols
            .into_iter()
            .filter(|s| s.is_import() && !m.contains_key(&s.name))
        {
            assert_eq!(s.return_type, 3);
            assert!(matches!(
                s.parameter_types.as_slice(),
                [1, 1, 1, 1001] | [1001, 1001, 1, 1, 1001]
            ));
            let mut a = Asm64::new();
            a.pframe(0);
            a.movi(8, 0);
            a.pread(8, 8, 1);
            a.punframe();
            a.ret();
            let trap = super::rs02::tc144(
                super::typed_calls(
                    &a.to_bytes(),
                    &Frame::independent(),
                    &s.name,
                    &[],
                    &s.parameter_types,
                    |_| &[],
                    |_| 3,
                )
                .unwrap(),
            )
            .unwrap();
            traps.insert(s.name, trap);
        }
    }
    parts.extend(traps.values().map(Vec::as_slice));
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    let run = |x, y| {
        run_image_limit(
            &image.bytes,
            image.code_size as usize,
            x,
            y,
            stop,
            FaultReason::ControlFlowViolation,
            100000,
        )
    };
    for s in ["", "A", "Aé", "水", "😀", "A😀x", "😀😀"] {
        let mut bytes = [b'x'; 8];
        bytes[..s.len()].copy_from_slice(s.as_bytes());
        let expected = s
            .encode_utf16()
            .fold(0u64, |acc, u| acc << 16 | u64::from(u));
        assert_eq!(
            run(u64::from_le_bytes(bytes), s.len() as u64),
            Ok(expected),
            "{s}"
        );
    }
    // WTF-8 permits a lone surrogate.
    assert_eq!(run(0x80a0ed, 3), Ok(0xd800));
    assert!(run(0, 17).is_err());
}

#[test]
fn link_rs031_debug_map() {
    let mut m = named_objects("debugmap");
    let linker = ankald_bridge::bootstrap().unwrap();
    // Core is metadata-only here. Forward the writer through wrap and
    // count bytes in write_str. The dynamic method adds the receiver byte.
    let mut helpers = vec![];
    for bytes in m.values() {
        for s in AomModule::parse(bytes)
            .unwrap()
            .symbols
            .iter()
            .filter(|s| s.is_import() && !m.contains_key(&s.name))
        {
            let mut a = Asm64::new();
            a.pframe(0);
            if s.name.contains("write_str") {
                a.pload(6, 0, 32);
                a.pread(8, 6, 8);
                a.add(8, 8, 4);
                a.pwrite(8, 6, 8);
            } else if s.parameter_types == [1001; 4] && s.return_type == 3 {
                a.pload(8, 2, 32);
                a.pstore(8, 0, 32);
            } else if s.name.ends_with("panic_fmt") {
                a.movi(8, 0);
                a.pread(8, 8, 1);
            } else {
                continue;
            }
            a.movi(0, 0);
            a.punframe();
            a.ret();
            let helper = super::rs02::tc144(
                super::typed_calls(
                    &a.to_bytes(),
                    &Frame::independent(),
                    &s.name,
                    &[],
                    &s.parameter_types,
                    |_| &[],
                    |_| s.return_type,
                )
                .unwrap(),
            )
            .unwrap();
            helpers.push((s.name.clone(), helper));
        }
    }
    m.extend(helpers);
    let mut a = Asm64::new();
    a.pframe(0);
    a.pload(6, 2, 32);
    a.pread(8, 6, 8);
    a.pread(0, 0, 1);
    a.add(8, 8, 0);
    a.pwrite(8, 6, 8);
    a.movi(0, 0);
    a.punframe();
    a.ret();
    let callback = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "debug_fmt",
            &[],
            &[1001, 1001],
            |_| &[],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    for name in ["map_key", "map_value"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.pstore(2, 0, 16);
        a.plocal(4, 4);
        a.pstore(4, 2, 32);
        a.movi(6, 0);
        a.pwrite(6, 4, 8);
        a.movi(12, 16);
        a.padd(6, 2, 12);
        a.pwrite(8, 6, 4);
        a.movi(12, 8);
        a.padd(6, 0, 12);
        a.pwrite(9, 6, 4);
        a.plocal(2, 5);
        a.plocal(4, 6);
        a.movi(6, 20);
        a.pwrite(6, 2, 1);
        let method = a.here() as u64 * 4;
        a.pfunc(0);
        a.plocal(6, 6);
        a.pstore(4, 6, 32);
        a.plocal(4, 6);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 2);
        a.movi(12, 8);
        a.padd(6, 2, 12);
        a.pread(0, 6, 4);
        a.plocal(2, 4);
        a.pread(4, 2, 8);
        a.add(0, 0, 4);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 64, 16, 16, 48]).unwrap(),
                "main",
                &[("debug_fmt", method), (name, site)],
                &[],
                |s| if s == name { &[1001; 3] } else { &[1001; 2] },
                |s| if s == name { 3 } else { 1 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), callback.as_slice()];
        add_reachable(&mut parts, &m, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        // Result, has_fields, has_key and the padding state occupy bytes 8..12.
        const KEY: u64 = 1 << 16;
        const FIELDS: u64 = 1 << 8;
        const PRETTY: u64 = 1 << 23;
        let cases = if name == "map_key" {
            [
                (0, 0, KEY + 22),
                (0, FIELDS, KEY + FIELDS + 24),
                (PRETTY, 0, KEY + (1 << 24) + 23),
                (0, 1, 1),
            ]
        } else {
            [
                (0, KEY, FIELDS + 20),
                (0, KEY + FIELDS, FIELDS + 20),
                (PRETTY, KEY, FIELDS + 22),
                (0, 1, FIELDS + 1),
            ]
        };
        let run = |flags, state| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                flags,
                state,
                stop,
                FaultReason::ControlFlowViolation,
                30000,
            )
        };
        for (flags, state, expected) in cases {
            assert_eq!(run(flags, state), Ok(expected), "{name} {flags} {state}");
        }
        // Reject a second key or a value without a preceding key.
        assert!(run(0, if name == "map_key" { KEY } else { 0 }).is_err());
    }
}

#[test]
fn link_rs031_debug_map_digits() {
    let mut m = named_objects("debugmap");
    m.insert("bounds".into(), bounds_trap(&m["hex_digit"]));
    let mut rows: Vec<_> = b"0123456789abcdef"
        .iter()
        .enumerate()
        .map(|(i, &b)| (vec![i as u64], vec![u64::from(b)]))
        .collect();
    rows.extend([(vec![16], vec![0]), (vec![u64::MAX], vec![0])]);
    linked_scalar_runner(&m)("hex_digit", &["bounds"], 1, &rows);
}

#[test]
fn link_rs031_uninit_byte() {
    let m = named_objects("debugmap");
    // Exercise the direct byte constructor without observing uninitialized data.
    let module = AomModule::parse(&m["digit_byte"]).unwrap();
    let deps: Vec<_> = module
        .symbols
        .iter()
        .filter(|s| s.is_import())
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(deps.len(), 1);
    linked_scalar_runner(&m)("digit_byte", &deps, 1, &[(vec![171], vec![171])]);
}

#[test]
fn link_rs031_pad_adapter() {
    use super::rs02::{Data, Returns, Scalar, attach_writer, pad_adapter};
    use Scalar::*;
    let mut data = Data::default();
    data.layouts.push((
        24,
        vec![(0, DynData(true)), (8, VTable), (16, MutAggregate(1))],
    ));
    data.local.insert(0, (b"    ".to_vec(), None, false));
    let receiver = Some(Closure(0, Some(true)));
    let status = Returns::Scalars(vec![Int(8, false)]);
    let mut m = std::collections::BTreeMap::new();
    let mut methods = Vec::new();
    for (name, args) in [
        ("pad_str", vec![receiver, None]),
        ("pad_char", vec![receiver, Some(Int(32, false))]),
        ("pad_fmt", vec![receiver, Some(Template(false)), Some(Tail)]),
    ] {
        let obj = if name == "pad_fmt" {
            // The third slot must have the real signature but should never run here.
            let mut a = Asm64::new();
            a.pframe(0);
            a.movi(8, 0);
            a.pread(8, 8, 1);
            a.punframe();
            a.ret();
            super::rs02::tc144(
                super::typed_calls(
                    &a.to_bytes(),
                    &Frame::independent(),
                    name,
                    &[],
                    &[1001, 1001, 1001, 1],
                    |_| &[],
                    |_| 1,
                )
                .unwrap(),
            )
            .unwrap()
        } else {
            pad_adapter(name, &args, &status, false, &data)
                .unwrap()
                .unwrap()
        };
        methods.push((
            name.to_string(),
            args,
            Returns::Scalars(vec![Int(8, false)]),
        ));
        m.insert(name.to_string(), obj);
    }
    data.add_table(1, receiver.unwrap(), true, false, 24, 8, methods);
    let wrap = "pad_wrap";
    let formatter = Returns::Record(
        24,
        vec![(0, DynData(true)), (8, VTable), (16, Int(64, false))],
    );
    let obj = pad_adapter(
        wrap,
        &[Some(Formatter), receiver, Some(MutAggregate(1))],
        &formatter,
        false,
        &data,
    )
    .unwrap()
    .unwrap();
    m.insert(wrap.to_string(), obj);
    // The sink shifts each byte into a word. Read the table only after
    // wrap has returned, then dispatch through both protected method slots.
    let linker = ankald_bridge::bootstrap().unwrap();
    let writer = |name: &str, string: bool| {
        let mut a = Asm64::new();
        a.pframe(0);
        a.pread(6, 0, 8);
        if string {
            a.movi(12, 0);
            let again = a.here();
            a.padd(8, 2, 12);
            a.pread(8, 8, 1);
            a.movi(10, 8);
            a.shl(6, 6, 10);
            a.or(6, 6, 8);
            a.addi(12, 12, 1);
            a.cmp(12, 4);
            a.bcc(anka::anka64::isa::Cond::Ne, again - a.here());
        } else {
            a.movi(10, 8);
            a.shl(6, 6, 10);
            a.or(6, 6, 2);
        }
        a.pwrite(6, 0, 8);
        a.movi(12, 8);
        a.padd(8, 0, 12);
        a.pread(0, 8, 8);
        a.punframe();
        a.ret();
        super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                name,
                &[],
                if string { &[1001, 1001, 1] } else { &[1001, 1] },
                |_| &[],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap()
    };
    let w = writer("sink", true);
    let c = writer("put", false);
    for string in [true, false] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.plocal(4, 4);
        a.plocal(6, 5);
        a.pwrite(9, 6, 1);
        a.plocal(10, 6);
        a.pwrite(8, 10, 8);
        a.plocal(10, 7);
        a.pstore(10, 2, 32);
        a.movi(12, 0);
        a.pwrite(12, 10, 8);
        a.movi(12, 8);
        a.padd(10, 10, 12);
        a.movi(12, 8);
        a.shr(12, 9, 12);
        a.pwrite(12, 10, 8);
        a.plocal(10, 8);
        a.pstore(10, 2, 48);
        a.movi(12, 16);
        a.padd(10, 2, 12);
        a.movi(12, 37);
        a.pwrite(12, 10, 8);
        let sink = a.here() as u64 * 4;
        a.pfunc(0);
        a.plocal(10, 8);
        a.pstore(4, 10, 32);
        let put = a.here() as u64 * 4;
        a.pfunc(0);
        a.plocal(10, 8);
        a.pstore(4, 10, 48);
        a.plocal(4, 4);
        a.movi(10, 0);
        a.movi(11, 0);
        let init = a.here() as u64 * 4;
        a.call(0);
        a.plocal(10, 2);
        a.pload(0, 10, 32);
        a.pload(8, 10, 48);
        a.pload(8, 8, if string { 32 } else { 48 });
        a.plocal(2, 6);
        if string {
            a.movi(4, 3);
        } else {
            a.pread(2, 2, 1);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let call = a.here() as u64 * 4;
        a.pcall();
        a.movi(12, 60);
        a.shl(6, 0, 12);
        a.plocal(2, 7);
        a.pread(0, 2, 8);
        a.or(0, 0, 6);
        a.plocal(2, 5);
        a.pread(4, 2, 1);
        a.movi(12, 56);
        a.shl(4, 4, 12);
        a.or(0, 0, 4);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[64, 64, 160, 16, 16, 16, 64]).unwrap(),
            "main",
            &[("sink", sink), ("put", put), (wrap, init)],
            &[],
            |s| match s {
                "sink" => &[1001, 1001, 1],
                "put" => &[1001, 1],
                _ => &[1001; 4],
            },
            |s| if s == wrap { 3 } else { 1 },
        )
        .unwrap();
        let main = attach_writer(
            main,
            &Data::default(),
            &[],
            Some(&Default::default()),
            (!string).then_some((call, 1)),
            if string {
                std::slice::from_ref(&call)
            } else {
                &[]
            },
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), w.as_slice(), c.as_slice()];
        add_reachable(&mut parts, &m, wrap);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                y,
                stop,
                FaultReason::ControlFlowViolation,
                30000,
            )
        };
        if string {
            assert_eq!(run(0x620a61, 0), Ok(0x610a2020202062));
            assert_eq!(run(0x0a6261, 0), Ok(0x010000000061620a));
        } else {
            assert_eq!(run(10, 0), Ok(0x010000000000000a));
            assert_eq!(run(97, 0), Ok(97));
        }
        // A failed indent leaves the flag set and suppresses the payload.
        assert_eq!(run(97, 0x101), Ok(0x1100000020202020));
        if string {
            assert_eq!(run(0x636261, 1), Ok(0x20202020616263));
            assert_eq!(run(0x620a61, 0x100), Ok(0x110000000000610a));
        } else {
            assert_eq!(run(97, 1), Ok(0x2020202061));
        }
    }
}

#[test]
fn link_rs031_part_cells() {
    use super::rs02::{Data, PartOp, Returns, Scalar::*, attach, emit_parts};
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut data = Data::default();
    for (i, s) in [".", "0.", "e", "E", "e-", "E-"].iter().enumerate() {
        data.local
            .insert(i as u32, (s.as_bytes().to_vec(), None, false));
    }
    let span = Returns::Slice(24, false, None);
    let cell = Returns::Record(
        24,
        vec![(0, Int(16, false)), (8, RawSlice(1)), (16, Int(64, false))],
    );
    let emit = |op, name, args: &[Option<super::rs02::Scalar>], result| {
        emit_parts(op, name, args, result, false, &Default::default(), &data).unwrap()
    };
    let assume = emit(PartOp::Assume, "assume", &[Some(PtrSlots)], &span);
    for op in [
        PartOp::New,
        PartOp::Uninit,
        PartOp::Digits { exp: false },
        PartOp::Digits { exp: true },
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(6, 2);
        a.pwrite(8, 6, 8);
        a.plocal(6, 3);
        for i in 0..6 {
            a.plocal(0, 4 + i);
            a.pstore(0, 6, i as i32 * 16);
        }
        let mut packets = std::collections::BTreeMap::new();
        let mut args = vec![];
        let mut tags = vec![1001];
        let digits = matches!(op, PartOp::Digits { .. });
        if let PartOp::Digits { exp } = op {
            a.plocal(0, 2);
            a.movi(2, 3);
            a.mov(3, 9);
            a.movi(4, 5);
            args.extend([None, Some(Int(16, true)), Some(Int(64, false))]);
            tags.extend([1, 1, 1]);
            if exp {
                a.movi(5, 1);
                args.push(Some(Int(8, false)));
                tags.push(1)
            }
            args.push(Some(PtrSlots));
            tags.extend([1001, 1]);
            a.plocal(10, 10);
            a.movi(8, 6);
            a.pwrite(8, 10, 8);
            packets.insert(a.here() as u64 * 4, 10);
        } else {
            a.plocal(0, 4);
            if op == PartOp::New {
                a.plocal(2, 5);
                a.movi(4, 2);
                a.pwrite(4, 2, 2);
                a.plocal(4, 2);
                a.pstore(4, 2, 32);
                a.movi(4, 16);
                a.padd(2, 2, 4);
                a.movi(4, 3);
                a.pwrite(4, 2, 8);
                a.plocal(2, 5);
                args.push(Some(Part));
                tags.push(1001);
            }
            a.movi(10, 0);
            a.movi(11, 0);
        }
        let produce = emit(op, "produce", &args, if digits { &span } else { &cell });
        let first = a.here() as u64 * 4;
        a.call(0);
        if !digits {
            a.plocal(0, 3);
            a.movi(2, 1);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let second = a.here() as u64 * 4;
        a.call(0);
        // Pack the count, first byte of Copy and last payload.
        a.pload(4, 0, 0);
        a.pload(4, 4, 32);
        a.pread(4, 4, 1);
        a.movi(8, 8);
        a.shl(4, 4, 8);
        a.add(4, 4, 2);
        if let PartOp::Digits { exp } = op {
            a.addi(2, 2, -1);
            a.movi(8, 16);
            a.mul(2, 2, 8);
            a.padd(0, 0, 2);
            a.pload(0, 0, 0);
            a.movi(6, if exp { 2 } else { 8 });
            a.padd(0, 0, 6);
            a.pread(6, 0, if exp { 2 } else { 8 });
            a.shl(6, 6, 8);
            a.add(4, 4, 6);
        }
        a.mov(0, 4);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16, 96, 48, 48, 48, 48, 48, 48, 16]).unwrap(),
            "main",
            &[("produce", first), ("assume", second)],
            &[],
            |s| if s == "produce" { &tags } else { &[1001, 1] },
            |s| match s {
                "produce" if !digits => 3,
                "main" => 1,
                _ => 1001,
            },
        )
        .unwrap();
        let main = attach(main, &Data::default(), &[], Some(&packets), None).unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &produce, &assume]).unwrap();
        let run = |exp| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                0x333231,
                exp,
                stop,
                FaultReason::ControlFlowViolation,
                3000,
            )
        };
        match op {
            PartOp::New => assert_eq!(run(0), Ok(0x3101)),
            PartOp::Uninit => assert!(run(0).is_err()),
            PartOp::Digits { exp: false } => {
                assert_eq!(run(1), Ok(0x33104));
                assert_eq!(run(0xffff), Ok(0x13004));
                assert_eq!(run(4), Ok(0x53104));
            }
            PartOp::Digits { exp: true } => {
                assert_eq!(run(0x8000), Ok(0x80013106));
                assert_eq!(run(4), Ok(0x33106));
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn link_rs031_opaque_debug_receiver() {
    use super::rs02::{Data, Returns, Scalar, emit_rs02, tc144};
    use cranelift_codegen::{
        cursor::{Cursor, FuncCursor},
        ir::{
            AbiParam, Function, InstBuilder, MemFlags,
            types::{I8, I64},
        },
    };
    let emit = |offset: i32, method: i32, verified: bool| {
        let mut f = Function::new();
        f.signature.params.extend([AbiParam::new(I64); 2]);
        f.signature.returns.push(AbiParam::new(I8).uext());
        let sig = f.signature.clone();
        let sig = f.import_signature(sig);
        let entry = f.dfg.make_block();
        f.layout.append_block(entry);
        let arg = f.dfg.append_block_param(entry, I64);
        let fmt = f.dfg.append_block_param(entry, I64);
        let mut c = FuncCursor::new(&mut f);
        c.goto_bottom(entry);
        let receiver = c.ins().load(I64, MemFlags::trusted(), arg, 0);
        let table = c.ins().load(I64, MemFlags::trusted(), arg, offset);
        let target = c
            .ins()
            .load(I64, MemFlags::trusted().with_readonly(), table, method);
        let call = c.ins().call_indirect(sig, target, &[receiver, fmt]);
        let result = c.func.dfg.first_result(call);
        c.ins().return_(&[result]);
        let mut data = Data::default();
        if verified {
            data.opaque_fields
                .insert((0, 0), (0, Scalar::DynData(false)));
            data.opaque_fields.insert((0, 8), (16, Scalar::VTable));
        }
        emit_rs02(
            &f,
            "relay",
            &[Some(Scalar::Opaque), Some(Scalar::Formatter)],
            &Returns::Scalars(vec![Scalar::Int(8, false)]),
            false,
            false,
            false,
            false,
            &Default::default(),
            &data,
        )
    };
    assert!(emit(8, 24, false).is_err());
    assert!(emit(16, 24, true).is_err());
    assert!(emit(8, 32, true).is_err());
    let relay = emit(8, 24, true).unwrap();
    // The Rust vtable field is at +8, but the protected pair occupies
    // 16 bytes. The method reads independent bytes through both arguments.
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.pwrite(8, 2, 1);
    a.pstore(2, 0, 0);
    a.plocal(2, 4);
    let target = a.here() as u64 * 4;
    a.pfunc(0);
    a.pstore(4, 2, 32);
    a.pstore(2, 0, 16);
    a.plocal(2, 5);
    a.pwrite(9, 2, 1);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[32, 16, 48, 64]).unwrap(),
            "main",
            &[("method", target), ("relay", site)],
            &[],
            |_| &[1001, 1001],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.pread(4, 0, 1);
    a.pread(6, 2, 1);
    a.xor(0, 4, 6);
    a.punframe();
    a.ret();
    let method = tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "method",
            &[],
            &[1001, 1001],
            |_| &[],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &relay, &method]).unwrap();
    for status in [0, 1] {
        assert_eq!(
            execute_words(
                &image.bytes,
                image.code_size as usize,
                42,
                42 ^ status,
                stop
            ),
            Ok(status)
        );
    }
}

#[test]
fn link_rs031_opaque_scalar_fields() {
    use super::rs02::{Data, Returns, Scalar, emit_rs02, tc144};
    use cranelift_codegen::{
        cursor::{Cursor, FuncCursor},
        ir::{
            AbiParam, Function, InstBuilder, MemFlags,
            types::{I8, I32, I64},
        },
    };
    let linker = ankald_bridge::bootstrap().unwrap();
    // Put a different value at the Rust offset. A PREAD there would
    // address the length word or a protected cell.
    for (arg, logical, physical, ty) in [(0, 16, 32, I8), (0, 16, 24, I32), (1, 20, 28, I32)] {
        let emit = |at, read_ty| {
            let mut f = Function::new();
            f.signature.params.extend([AbiParam::new(I64); 2]);
            f.signature.returns.push(AbiParam::new(read_ty).uext());
            let entry = f.dfg.make_block();
            f.layout.append_block(entry);
            let args = [
                f.dfg.append_block_param(entry, I64),
                f.dfg.append_block_param(entry, I64),
            ];
            let mut c = FuncCursor::new(&mut f);
            c.goto_bottom(entry);
            let x = c.ins().load(read_ty, MemFlags::trusted(), args[arg], at);
            c.ins().return_(&[x]);
            let mut data = Data::default();
            data.opaque_fields
                .insert((arg, logical), (physical, Scalar::Int(ty.bits(), false)));
            emit_rs02(
                &f,
                "read_field",
                &[Some(Scalar::Opaque); 2],
                &Returns::Scalars(vec![Scalar::Int(read_ty.bits(), false)]),
                false,
                false,
                false,
                false,
                &Default::default(),
                &data,
            )
        };
        assert!(emit(0, ty).is_err());
        assert!(emit(logical, if ty == I8 { I32 } else { I8 }).is_err());
        let leaf = emit(logical, ty).unwrap();
        let leaf = if std::env::var("ANKA_TC144").as_deref() == Ok("1") {
            leaf
        } else {
            tc144(leaf).unwrap()
        };
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.movi(6, physical);
        a.padd(4, (arg * 2) as u8, 6);
        a.pwrite(8, 4, u64::from(ty.bytes()));
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 48]).unwrap(),
                "main",
                &[("read_field", site)],
                &[],
                |_| &[1001; 2],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &leaf]).unwrap();
        let value = if ty == I8 { 1 } else { 0x8000_1234 };
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, value, 0, stop),
            Ok(value)
        );
    }
}

#[test]
fn link_rs031_grisu_views() {
    let m = named_objects("grisu");
    let table = AomModule::parse(&m["POWERS"]).unwrap();
    let mut expected = Vec::new();
    for (mantissa, exp, decimal) in [(1u64, -2i16, 3i16), (4, 5, -6)] {
        expected.extend(mantissa.to_le_bytes());
        expected.extend(exp.to_le_bytes());
        expected.extend(decimal.to_le_bytes());
        expected.extend([0; 4]);
    }
    assert_eq!(table.symbols[0].size, 32);
    assert!(table.rodata.ends_with(&expected));
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["format_digits", "append", "same_exp", "same_first"] {
        let mut a = Asm64::new();
        a.pframe(0);
        let tags: &[u64] = if matches!(name, "same_exp" | "same_first") {
            a.mov(0, 8);
            a.mov(1, 9);
            &[1, 1]
        } else {
            a.plocal(0, 2);
            a.pwrite(8, 0, 8);
            a.mov(2, 9);
            &[1001, 1]
        };
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        if name == "append" {
            // Check all the neighbouring bytes as well as the returned length.
            a.plocal(2, 2);
            a.pread(4, 2, 4);
            a.movi(6, 8);
            a.shl(4, 4, 6);
            a.or(0, 4, 0);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut objects = vec![main.as_slice()];
        add_reachable(&mut objects, &m, name);
        let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
        let run = |x, y| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                y,
                stop,
                FaultReason::ControlFlowViolation,
                5000,
            )
        };
        match name {
            "format_digits" => {
                // Some(empty) keeps its signed exponent. None takes the fallback.
                assert_eq!(run(42, 0), Ok(0xffef0000));
                assert_eq!(run(42, 1), Ok(0xffef012a));
                assert_eq!(run(42, 2), Ok(0x5022a));
            }
            "append" => {
                assert_eq!(run(0x44332211, 2), Ok(0x4433221100));
                assert_eq!(run(0x44332211, 3), Ok(0x442a221102));
                assert_eq!(run(0x44332211, 4), Ok(0x442a221102));
            }
            "same_first" => {
                assert_eq!(run(0x12340001, 0x12340001), Ok(1));
                assert_eq!(run(0x12340001, 0x12340002), Ok(0));
            }
            _ => {
                assert_eq!(run(0x12340001, 0x12340002), Ok(1));
                assert_eq!(run(0x12340001, 0x12350001), Ok(0));
            }
        }
    }
}

#[test]
fn link_rs031_caller_site() {
    let mut modules = named_objects("callersite");
    let name = "__ankaCallerLocation_site";
    let site = AomModule::parse(&modules[name]).unwrap();
    assert_eq!(site.symbols[0].parameter_types, [1001]);
    assert_eq!(site.symbols[0].return_type, 1001);
    // Read the original caller's line after the tracked relay and site
    // have returned. The filename must still be a tagged pointer.
    let mut a = Asm64::new();
    a.pframe(0);
    a.pload(2, 0, 0);
    a.pread(4, 2, 1);
    a.movi(6, 24);
    a.padd(2, 0, 6);
    a.pread(0, 2, 4);
    a.punframe();
    a.ret();
    let reader = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "observe",
            &[],
            &[1001],
            |_| &[],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    modules.insert("observe".into(), reader);
    linked_scalar_runner(&modules)(
        "caller_site",
        &["relay_location", name, "observe"],
        0,
        &[(vec![], vec![0])],
    );
}

#[test]
fn link_rs031_escape_union() {
    let modules = named_objects("escapeunion");
    let run = linked_scalar_runner(&modules);
    for (name, lanes, cases) in [
        ("literal", 0, vec![(vec![], vec!['λ' as u64])]),
        (
            "escaped",
            1,
            (0..=255).map(|x| (vec![x], vec![0x5c01 + x])).collect(),
        ),
    ] {
        let deps = modules
            .keys()
            .map(String::as_str)
            .filter(|&s| s != name)
            .collect::<Vec<_>>();
        run(name, &deps, lanes, &cases);
    }
}

#[test]
fn link_rs031_request() {
    let m = named_objects("request");
    let relay = &m["relay_request"];
    let obj = AomModule::parse(relay).unwrap();
    let method = obj.symbols.iter().find(|s| s.is_import()).unwrap();
    for s in [&obj.symbols[0], method] {
        assert_eq!(s.parameter_types, [1001; 3]);
        assert_eq!(s.return_type, 1);
    }
    // Provide three distinct protected pairs. A test callee checks the
    // order of the receiver and metadata and returns the formatter's flag.
    let mut a = Asm64::new();
    a.pframe(0);
    for (r, slot, marker) in [(0, 2, 17), (2, 3, 29)] {
        a.plocal(r, slot);
        a.movi(6, marker);
        a.pwrite(6, r, 1);
    }
    a.plocal(4, 4);
    a.movi(6, 16);
    a.padd(6, 4, 6);
    a.pwrite(8, 6, 1);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[32, 32, 64]).unwrap(),
            "main",
            &[("relay_request", site)],
            &[],
            |_| &[1001; 3],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    for (r, marker) in [(0, 17), (2, 29)] {
        a.pread(6, r, 1);
        a.cmpi(6, marker);
        a.bcc(anka::anka64::isa::Cond::Eq, 2);
        a.trap(0);
    }
    a.movi(6, 16);
    a.padd(6, 4, 6);
    a.pread(0, 6, 1);
    a.punframe();
    a.ret();
    let reader = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            &method.name,
            &[],
            &[1001; 3],
            |_| &[],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, relay, &reader]).unwrap();
    for flag in [0, 1] {
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, flag, 0, stop),
            Ok(flag)
        );
    }
}

#[test]
fn link_rs031_error_source() {
    use super::rs02::tc144;
    use super::rs02::{Returns, Scalar, SourceOp::*, source};
    use anka::anka64::isa::Cond;
    let ptr = Some(Scalar::Opaque);
    let pair = || Returns::OptionalError;
    let boolean = || Returns::Scalars(vec![Scalar::Int(8, false)]);
    let emit = |op, name: &str, arity, ret, target: Option<(&str, usize, Returns)>| {
        let mut imports = std::collections::BTreeMap::new();
        if let Some((symbol, n, result)) = target {
            imports.insert(0, (symbol.to_owned(), vec![ptr; n], result, false));
        }
        source(
            op,
            name,
            &vec![ptr; arity],
            &ret,
            &imports,
            &Default::default(),
        )
        .unwrap()
    };
    let next = "next";
    let hint = "hint";
    let present = "present";
    let objects = [
        emit(Next, next, 1, pair(), Some(("then", 2, pair()))),
        emit(AndThen, "then", 2, pair(), Some(("dispatch", 2, pair()))),
        emit(Dispatch, "dispatch", 2, pair(), None),
        emit(
            SizeHint,
            hint,
            1,
            Returns::Aggregate(24),
            Some((present, 1, boolean())),
        ),
        emit(IsSome, present, 1, boolean(), None),
    ];
    let mut a = Asm64::new();
    a.pframe(0);
    a.pmov(4, 0);
    a.pload(0, 4, 0);
    // The last callback leaves a non-pointer in the inactive lane.
    a.movi(2, 37);
    a.or(6, 0, 1);
    a.cmpi(6, 0);
    a.bcc(Cond::Eq, 2);
    a.pload(2, 4, 16);
    a.punframe();
    a.ret();
    let method = tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "source",
            &[],
            &[1001],
            |_| &[],
            |_| 1001,
        )
        .unwrap(),
    )
    .unwrap();
    let mut a = Asm64::new();
    let mut calls = vec![];
    let check = |a: &mut Asm64, r, v| {
        a.cmpi(r, v);
        a.bcc(Cond::Eq, 2);
        a.trap(0);
    };
    a.pframe(0);
    // An empty Source with no initialized vtable cell.
    a.plocal(6, 2);
    a.movi(0, 0);
    a.movi(1, 0);
    a.pstore(0, 6, 0);
    // and_then(None, Error::source) must skip the callback independently.
    a.plocal(2, 2);
    a.movi(10, 0);
    a.movi(11, 0);
    calls.push(("then", a.here() as u64 * 4));
    a.call(0);
    for r in 0..4 {
        check(&mut a, r, 0);
    }
    for expected in [0, 17, 29, 0, 0] {
        if expected == 17 {
            // Node A points at B. Each has its own marked vtable.
            for (node, table, marker) in [(3, 5, 17), (4, 6, 29)] {
                a.plocal(0, node);
                a.plocal(2, table);
                a.movi(6, marker);
                a.pwrite(6, 2, 1);
                a.movi(8, 32);
                a.padd(8, 0, 8);
                a.pwrite(6, 8, 1);
                calls.push(("source", a.here() as u64 * 4));
                a.pfunc(0);
                a.pstore(4, 2, 80);
                a.plocal(6, node - 1);
                a.pstore(0, 6, 0);
                a.pstore(2, 6, 16);
            }
            a.plocal(6, 4);
            a.movi(0, 0);
            a.movi(1, 0);
            a.pstore(0, 6, 0);
        }
        let live = i32::from(expected != 0);
        a.plocal(0, 2);
        a.movi(10, 0);
        a.movi(11, 0);
        calls.push((present, a.here() as u64 * 4));
        a.call(0);
        check(&mut a, 0, live);
        a.plocal(0, 7);
        a.plocal(2, 2);
        a.movi(10, 0);
        a.movi(11, 0);
        calls.push((hint, a.here() as u64 * 4));
        a.call(0);
        for (off, value) in [(0, live), (8, 1 - live), (16, 0)] {
            if live == 1 && off == 16 {
                continue;
            }
            a.plocal(4, 7);
            a.movi(6, off);
            a.padd(6, 4, 6);
            a.pread(6, 6, 8);
            check(&mut a, 6, value);
        }
        a.plocal(0, 2);
        a.movi(10, 0);
        a.movi(11, 0);
        calls.push((next, a.here() as u64 * 4));
        a.call(0);
        if live == 1 {
            a.movi(4, 32);
            a.padd(4, 0, 4);
            a.pread(4, 4, 1);
            check(&mut a, 4, expected);
            a.pread(6, 2, 1);
            check(&mut a, 6, expected);
        } else {
            for r in 0..4 {
                check(&mut a, r, 0);
            }
        }
    }
    a.movi(0, 1);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[32, 48, 48, 96, 96, 32]).unwrap(),
            "main",
            &calls,
            &[],
            |s| {
                if s == hint || s == "then" {
                    &[1001, 1001]
                } else {
                    &[1001]
                }
            },
            |s| {
                if s == "source" || s == next || s == "then" {
                    1001
                } else if s == hint {
                    3
                } else {
                    1
                }
            },
        )
        .unwrap(),
    )
    .unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut parts = vec![main.as_slice(), method.as_slice()];
    parts.extend(objects.iter().map(Vec::as_slice));
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    assert_eq!(
        run_image_limit(
            &image.bytes,
            image.code_size as usize,
            0,
            0,
            stop,
            FaultReason::ControlFlowViolation,
            5000
        ),
        Ok(1)
    );
}

#[test]
fn link_rs031_waker() {
    use super::rs02::{Data, Returns, Scalar, WakeOp::*, emit_waker_static, tc144, waker};
    let pair = || Returns::RawWaker;
    let unit = || Returns::Scalars(vec![]);
    let mut modules = vec![];
    let methods = ["clone_shim", "wake_shim", "borrow_shim", "drop_shim"].map(str::to_string);
    let clone_name = methods[0].clone();
    modules.push(emit_waker_static("table", &methods).unwrap());
    for (i, (op, body)) in [
        (Clone, "clone_body"),
        (Wake, "wake_body"),
        (Wake, "borrow_body"),
        (Drop, "drop_body"),
    ]
    .into_iter()
    .enumerate()
    {
        let ret = || if i == 0 { pair() } else { unit() };
        let mut data = Data::default();
        let mut imports = std::collections::BTreeMap::new();
        if i == 0 {
            data.named.insert(0, ("table".to_owned(), 32));
            imports.insert(
                0,
                (
                    "new".to_owned(),
                    vec![Some(Scalar::Opaque); 2],
                    pair(),
                    false,
                ),
            );
        }
        modules.push(waker(op, body, &ret(), &imports, &data).unwrap());
        imports.insert(
            0,
            (body.to_owned(), vec![Some(Scalar::Opaque); 2], ret(), false),
        );
        modules.push(waker(Shim, &methods[i], &ret(), &imports, &Data::default()).unwrap());
    }
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.movi(6, 73);
    a.punframe();
    a.ret();
    // The last case passes fn() -> usize where the shim requires fn().
    for (slot, result) in [(1, 3), (2, 3), (3, 3), (1, 1)] {
        let target = tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                "notify",
                &[],
                &[],
                |_| &[],
                |_| result,
            )
            .unwrap(),
        )
        .unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        let callback = a.here() as u64 * 4;
        a.pfunc(0);
        a.pmov(0, 4);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.pload(8, 0, slot * 16);
        a.pmov(0, 2);
        a.movi(6, 0);
        a.movi(10, 0);
        a.movi(11, 0);
        let indirect = a.here() as u64 * 4;
        a.pcall();
        a.mov(0, 6);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let mut meta = Data::default();
        meta.callable_args.insert((clone_name.clone(), 0));
        let obj = super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[("notify", callback), (clone_name.as_str(), site)],
            &[],
            |s| if s == "notify" { &[] } else { &[1001] },
            |s| {
                if s == "notify" {
                    result
                } else if s == "main" {
                    1
                } else {
                    1001
                }
            },
        )
        .unwrap();
        let main = super::rs02::attach_method(
            obj,
            &meta,
            &[],
            Some(&Default::default()),
            Some((indirect, &[3, 1004])),
            &[],
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), target.as_slice()];
        parts.extend(modules.iter().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let actual = execute_words(&image.bytes, image.code_size as usize, 0, 0, stop);
        if result == 1 {
            let pc = site as usize;
            let call = u32::from_le_bytes(image.bytes[pc..pc + 4].try_into().unwrap());
            assert_eq!(actual, Err(call >> 26));
        } else {
            assert_eq!(actual, Ok(if slot == 3 { 0 } else { 73 }));
        }
    }
}

#[test]
fn link_rs031_waker_constructors() {
    use super::rs02::{Data, Returns, WakeOp::*, attach, tc144, waker};
    use anka::anka64::isa::Cond;
    let table = waker(
        Table,
        "table_new",
        &Returns::WakerTable,
        &Default::default(),
        &Data::default(),
    )
    .unwrap();
    let new = waker(
        New,
        "raw_new",
        &Returns::RawWaker,
        &Default::default(),
        &Data::default(),
    )
    .unwrap();
    let names = ["copy", "owned", "shared", "release"];
    let mut a = Asm64::new();
    a.pframe(0);
    let mut calls = vec![];
    a.plocal(0, 2);
    a.plocal(10, 3);
    for (i, name) in names.iter().enumerate() {
        calls.push((*name, a.here() as u64 * 4));
        a.pfunc(0);
        match i {
            0 => a.pmov(2, 4),
            1 => a.pmov(8, 4),
            2 => a.pmov(6, 4),
            _ => a.pstore(4, 10, 0),
        }
    }
    a.pmov(4, 8);
    let site = a.here() as u64 * 4;
    calls.push(("table_new", site));
    a.call(0);
    a.plocal(2, 2);
    a.movi(0, 0);
    a.movi(1, 0);
    a.movi(10, 0);
    a.movi(11, 0);
    calls.push(("raw_new", a.here() as u64 * 4));
    a.call(0);
    a.or(6, 2, 3);
    a.cmpi(6, 0);
    a.bcc(Cond::Eq, 2);
    a.trap(0);
    // Compare both words of every stored function against the original
    // PFUNC token. The final callback came from the overflow packet.
    for (i, name) in names.iter().enumerate() {
        a.pload(2, 0, 16 * i as i32);
        calls.push((*name, a.here() as u64 * 4));
        a.pfunc(0);
        for j in 0..2 {
            a.cmp(2 + j, 4 + j);
            a.bcc(Cond::Eq, 2);
            a.trap(0);
        }
    }
    a.movi(0, 1);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let result = |s: &str| match s {
        "main" => 1,
        "copy" | "raw_new" => 1001,
        _ => 3,
    };
    let obj = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[64, 16]).unwrap(),
        "main",
        &calls,
        &[],
        |s| match s {
            "table_new" => &[1001; 5],
            "raw_new" => &[1001; 2],
            _ => &[1001],
        },
        result,
    )
    .unwrap();
    let mut meta = Data::default();
    meta.wake_op = Some(Table);
    for i in 1..5 {
        meta.callable_args.insert(("table_new".to_owned(), i));
    }
    let main = attach(
        obj,
        &meta,
        &[],
        Some(&[(site, 3)].into_iter().collect()),
        None,
    )
    .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.trap(0);
    a.punframe();
    a.ret();
    let methods = names.map(|s| {
        tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                s,
                &[],
                &[1001],
                |_| &[],
                result,
            )
            .unwrap(),
        )
        .unwrap()
    });
    let mut parts = vec![main.as_slice(), table.as_slice(), new.as_slice()];
    parts.extend(methods.iter().map(Vec::as_slice));
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(1)
    );
}

#[test]
fn link_rs031_case_table() {
    let m = named_objects("case_table");
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.mov(2, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(4, 2);
    // Pack three 21-bit character values into the observed result.
    a.pread(0, 4, 4);
    a.movi(6, 4);
    a.movi(8, 21);
    for _ in 0..2 {
        a.padd(4, 4, 6);
        a.pread(2, 4, 4);
        a.shl(0, 0, 8);
        a.or(0, 0, 2);
    }
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16]).unwrap(),
            "main",
            &[("__ankaAggregate12_case_mapping", site)],
            &[],
            |_| &[1001, 1],
            |s| if s == "main" { 1 } else { 3 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &m, "__ankaAggregate12_case_mapping");
    let trigger = m
        .values()
        .find(|b| {
            AomModule::parse(b)
                .unwrap()
                .symbols
                .iter()
                .any(|s| s.name.ends_with("panic_bounds_check"))
        })
        .unwrap();
    let panic = bounds_trap(trigger);
    parts.push(&panic);
    let image = ankald_bridge::link_modules(&ankald_bridge::bootstrap().unwrap(), &parts).unwrap();
    let run = |i| execute_words(&image.bytes, image.code_size as usize, i, 0, stop);
    let pack = |x: char, y: char, z: char| Ok((x as u64) << 42 | (y as u64) << 21 | z as u64);
    assert_eq!(run(0), pack('S', 'S', '\0'));
    assert_eq!(run(512), pack('i', '\u{307}', '\0'));
    assert_eq!(run(1553), pack('F', 'F', 'I'));
    assert_eq!(run(1554), Err(42));
    assert_eq!(run(1 << 61), Err(42));
}

#[test]
fn link_rs031_partwrite() {
    let m = named_objects("partwrite");
    let linker = ankald_bridge::bootstrap().unwrap();
    let panic = bounds_trap(&m["inspect_bytes"]);
    for name in ["inspect_part", "empty_bytes"] {
        let mut a = Asm64::new();
        a.pframe(0);
        if name == "inspect_part" {
            a.plocal(0, 2);
            a.pwrite(9, 0, 2);
            for (off, width) in [(2, 2), (8, 8), (16, 8)] {
                a.movi(12, off);
                a.padd(10, 0, 12);
                a.pwrite(8, 10, width);
            }
            a.plocal(2, 3);
            a.movi(4, 65);
            a.pwrite(4, 2, 1);
            a.pstore(2, 0, 32);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| if name == "inspect_part" { &[1001] } else { &[] },
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), panic.as_slice()];
        add_reachable(&mut parts, &m, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |n, tag| execute_words(&image.bytes, image.code_size as usize, n, tag, stop);
        if name == "empty_bytes" {
            assert_eq!(run(0, 0), Ok(0));
            continue;
        }
        assert_eq!(run(42, 0), Ok(42));
        assert_eq!(run(1234, 1), Ok(1234));
        assert_eq!(run(0, 2), Ok(0));
        assert_eq!(run(3, 2), Ok(68));
        assert_eq!(run(16, 2), Ok(81));
        assert!(run(17, 2).is_err());
        assert!(run(u64::MAX, 2).is_err());
        assert_eq!(run(0, 3), Err(42));
    }
}

#[test]
fn link_rs031_part_raw() {
    use super::rs02::{Data, IterKind, PartOp, Returns, Scalar::*, emit_parts};
    let linker = ankald_bridge::bootstrap().unwrap();
    for (op, kind) in [
        (PartOp::Distance, IterKind::Parts),
        (PartOp::Advance, IterKind::Parts),
        (PartOp::CastConst, IterKind::Parts),
        (PartOp::Advance, IterKind::Pointers),
    ] {
        let distance = op == PartOp::Distance;
        let add = op == PartOp::Advance;
        let mut args = if distance {
            vec![Some(PartPosition); 2]
        } else {
            vec![Some(NonNull)]
        };
        if add {
            args.push(Some(Int(64, false)));
        }
        let ret = if distance {
            Returns::Scalars(vec![Int(64, false)])
        } else {
            Returns::NonNullStep(kind)
        };
        let name = "operation";
        let target = emit_parts(
            op,
            name,
            &args,
            &ret,
            distance || add,
            &Default::default(),
            &Data::default(),
        )
        .unwrap();
        let tags: &[u64] = if distance {
            &[1001, 1, 1, 1, 1001]
        } else if add {
            &[1001, 1, 1, 1, 1, 1001]
        } else {
            &[1001, 1, 1, 1]
        };
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        // Four physical cells, but only three visible. Mark the logical
        // one-past address too, so that a 24-byte physical stride fails.
        for i in 0..4 {
            a.movi(12, i * 16);
            a.padd(6, 0, 12);
            a.movi(4, 100 + i);
            a.pwrite(4, 6, 8);
        }
        if distance {
            a.movi(2, 3);
            a.mov(3, 8);
            a.mov(4, 9);
        } else {
            a.mov(2, 8);
            a.movi(3, 3 * kind.stride() as i32);
            a.movi(4, 0);
            if add {
                a.mov(5, 9);
            } else {
                a.mov(3, 9);
            }
        }
        if distance || add {
            a.plocal(6, 3);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        if !distance {
            a.pread(4, 0, 8);
            a.add(0, 4, 2);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[64, 32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |s| if s == "main" || distance { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &target]).unwrap();
        let run = |x, y| execute_words(&image.bytes, image.code_size as usize, x, y, stop);
        if distance {
            assert_eq!(run(3, 1), Ok(2));
            assert_eq!(run(3, 3), Ok(0));
            assert!(run(0, 1).is_err());
            assert!(run(4, 1).is_err());
            assert!(run(u64::MAX, 0).is_err());
        } else if kind == IterKind::Pointers {
            assert_eq!(run(8, 1), Ok(118));
            assert_eq!(run(0, 3), Ok(127));
            assert_eq!(run(24, 0), Ok(127));
            for (x, y) in [(8, 3), (1, 1), (32, 0), (0, 1 << 61), (0, u64::MAX)] {
                assert!(run(x, y).is_err());
            }
        } else if add {
            assert_eq!(run(24, 1), Ok(150));
            assert_eq!(run(0, 3), Ok(175));
            assert_eq!(run(72, 0), Ok(175));
            for (x, y) in [(24, 3), (1, 1), (96, 0), (0, 1 << 61), (0, u64::MAX)] {
                assert!(run(x, y).is_err());
            }
        } else {
            assert_eq!(run(24, 72), Ok(125));
            assert_eq!(run(72, 72), Ok(175));
            for (x, y) in [(48, 24), (1, 72), (0, 71), (0, 120), (0, u64::MAX)] {
                assert!(run(x, y).is_err());
            }
        }
    }
}

#[test]
fn link_rs031_optionalstr() {
    let m = named_objects("optionalstr");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["relay", "present"] {
        let mut a = Asm64::new();
        a.pframe(0);
        let r = if name == "relay" {
            a.plocal(0, 2);
            2
        } else {
            0
        };
        a.mov(r, 8);
        a.plocal(r + 2, 3);
        a.mov(r + 4, 9);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[64, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| {
                    if name == "relay" {
                        &[1001, 1, 1001, 1]
                    } else {
                        &[1, 1001, 1]
                    }
                },
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &m, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |n, tag| execute_words(&image.bytes, image.code_size as usize, n, tag, stop);
        assert_eq!(run(0, 3), Ok(0));
        assert_eq!(run(1, 0), Ok(1));
        assert_eq!(run(1, 16), Ok(if name == "relay" { 17 } else { 1 }));
        assert!(run(1, 17).is_err());
    }
}

#[test]
fn link_rs031_optionalstr_formatter() {
    let m = named_objects("optionalstr");
    let linker = ankald_bridge::bootstrap().unwrap();
    for create in [false, true] {
        let name = if create {
            "__ankaRecord24writer0_create"
        } else {
            "__ankaRecord24writer0_with_options"
        };
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(4, 4);
        a.plocal(6, 5);
        a.movi(12, 2);
        a.pwrite(12, 4, 8);
        a.movi(12, 5);
        a.pwrite(12, 6, 8);
        if create {
            a.mov(2, 8);
        } else {
            a.plocal(2, 3);
            a.pstore(4, 2, 32);
            a.pstore(6, 2, 48);
            a.mov(4, 8);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(10, 2);
        a.movi(12, 16);
        a.padd(2, 10, 12);
        a.pread(0, 2, 8);
        // Read through both returned writer tags and distinguish their order.
        for off in [32, 48] {
            a.pload(2, 10, off);
            a.pread(4, 2, 8);
            a.movi(6, 3);
            a.shl(0, 0, 6);
            a.or(0, 0, 4);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[64, 64, 16, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| {
                    if create {
                        &[1001, 1, 1001, 1001]
                    } else {
                        &[1001, 1001, 1]
                    }
                },
                |s| if s == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &m, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let options = 0x1234_5678_9abc;
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, options, 0, stop),
            Ok((options << 6) | 21),
            "{name}"
        );
    }
}

#[test]
fn link_rs031_fmtcells_parts() {
    let modules = named_objects("fmtcells");
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    // Leave one slot unused at the beginning. The next four tagged
    // entries point to Zero(7), Num(42), Copy of length 3 and Num(65535).
    a.plocal(0, 2);
    a.movi(12, 16);
    a.padd(0, 0, 12);
    for (i, (tag, offset, n, width)) in
        [(0, 8, 7, 8), (1, 2, 42, 2), (2, 16, 3, 8), (1, 2, 65535, 2)]
            .into_iter()
            .enumerate()
    {
        a.plocal(2, 3 + i as u32);
        a.pstore(2, 0, 16 * i as i32);
        a.movi(4, tag);
        a.pwrite(if i == 0 { 9 } else { 4 }, 2, 2);
        a.movi(12, offset);
        a.padd(10, 2, 12);
        a.movi(4, n);
        a.pwrite(4, 10, width);
    }
    a.plocal(2, 5);
    a.plocal(4, 7);
    a.pstore(4, 2, 32);
    a.mov(2, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    let stop = a.here() as u64 * 4;
    a.punframe();
    a.ret();
    let name = "parts";
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[80, 32, 32, 48, 32, 16]).unwrap(),
        "main",
        &[(name, site)],
        &[],
        |_| &[1001, 1],
        |_| 1,
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    let run = |n, tag| {
        run_image_limit(
            &image.bytes,
            image.code_size as usize,
            n,
            tag,
            stop,
            FaultReason::ControlFlowViolation,
            20000,
        )
    };
    assert_eq!(run(0, 0), Ok(0));
    assert_eq!(run(1, 0), Ok(7));
    assert_eq!(run(2, 0), Ok(49));
    assert_eq!(run(3, 0), Ok(52));
    assert_eq!(run(4, 0), Ok(65587));
    assert!(run(1, 3).is_err());
    assert!(run(5, 0).is_err());
}

#[test]
fn link_rs031_fmtcells_fields() {
    let modules = named_objects("fmtcells");
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    for i in 0..2 {
        a.plocal(2, 4 + i);
        a.pstore(2, 0, 16 * i as i32);
        a.movi(4, if i == 0 { 5 } else { 3 });
        a.pwrite(4, 2, 8);
        a.movi(12, 8);
        a.padd(10, 2, 12);
        a.movi(4, 3);
        a.pwrite(if i == 0 { 8 } else { 4 }, 10, 8);
        a.plocal(4, 6);
        a.pstore(4, 2, 16);
    }
    a.movi(2, 2);
    a.plocal(4, 3);
    a.mov(6, 9);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let name = "fields";
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[32, 32, 32, 32, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1, 1001, 1],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    let run = |len, n| {
        run_image_limit(
            &image.bytes,
            image.code_size as usize,
            len,
            n,
            stop,
            FaultReason::ControlFlowViolation,
            20000,
        )
    };
    assert_eq!(run(9, 0), Ok(0));
    assert_eq!(run(0, 2), Ok(3));
    assert_eq!(run(5, 1), Ok(5));
    assert_eq!(run(5, 2), Ok(8));
    assert!(run(6, 1).is_err());
}

#[test]
fn link_rs031_iterborrow_debug() {
    let modules = named_objects("iterborrow");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaOptRef0_advance";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.movi(12, 16);
    a.padd(2, 2, 12);
    a.pstore(2, 0, 16);
    a.movi(12, 8);
    a.padd(4, 0, 12);
    a.pwrite(8, 4, 8);
    let mut calls = vec![];
    for _ in 0..4 {
        a.plocal(0, 2);
        a.movi(10, 0);
        a.movi(11, 0);
        calls.push((name, a.here() as u64 * 4));
        a.call(0);
    }
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[32, 48]).unwrap(),
            "main",
            &calls,
            &[],
            |_| &[1001],
            |s| if s == name { 1001 } else { 1 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    for n in [0, 1, 2, 3, 1u64 << 60] {
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, n, 0);
        let mut i = 0;
        let mut base = 0;
        let mut faulted = false;
        for _ in 0..20000 {
            let step = c.step(&mut f);
            if let StepResult::Fault(_) = step {
                faulted = true;
                assert!(n > 2, "{n} {} {step:?}", c.pc);
                break;
            }
            assert!(matches!(step, StepResult::Continue));
            if c.pc == calls[0].1 {
                base = c.r[2];
            }
            if i < calls.len() && c.pc == calls[i].1 + 4 {
                assert!(n <= 2);
                assert_eq!(
                    [c.r[0], c.r[1], c.r[2]],
                    if (i as u64) < n {
                        [base, 16 * (i as u64 + 1), 1]
                    } else {
                        [0; 3]
                    }
                );
                i += 1;
            }
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(faulted, n > 2);
        assert!(faulted || c.pc == stop);
        assert_eq!(i, if n <= 2 { 4 } else { 0 });
    }
}

#[test]
fn link_rs031_iterborrow_capture() {
    let modules = named_objects("iterborrow");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "captured";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.pstore(2, 0, 16);
    for (offset, n) in [(0, 3), (4, 7)] {
        a.movi(12, offset);
        a.padd(4, 2, 12);
        a.movi(6, n);
        a.pwrite(6, 4, 4);
    }
    for (offset, reg) in [(8, 8), (32, 9)] {
        a.movi(12, offset);
        a.padd(4, 0, 12);
        a.pwrite(reg, 4, 8);
    }
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    let run = |end, bound| {
        run_image_limit(
            &image.bytes,
            image.code_size as usize,
            end,
            bound,
            stop,
            FaultReason::ControlFlowViolation,
            20000,
        )
    };
    assert_eq!(run(8, 8), Ok(73));
    assert_eq!(run(4, 8), Ok(30));
    assert_eq!(run(0, 8), Ok(0));
    assert!(run(8, 4).is_err());
}

#[test]
fn link_rs031_fmtjoin() {
    let modules = named_objects("fmtjoin");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["joined", "leading", "fused", "exhausted"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(6, 0x4241);
        a.pwrite(6, 0, 8);
        a.mov(2, 8);
        a.mov(3, 9);
        let tags: &[u64] = if matches!(name, "joined" | "leading") {
            &[1001, 1, 1]
        } else {
            &[1001, 1]
        };
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, n| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                n,
                stop,
                FaultReason::ControlFlowViolation,
                32768,
            )
        };

        if name == "exhausted" {
            assert_eq!(run(0, 0), Ok(7));
            assert_eq!(run(1, 0), Ok(0x1e9));
            assert_eq!(run(2, 0), Ok(0x2e9));
            continue;
        }
        if name == "fused" {
            assert_eq!(run(2, 0), Ok(0x4142));
            assert_eq!(run(1, 0), Ok(0x4100));
            assert_eq!(run(0, 0), Ok(0));
            continue;
        }
        assert_eq!(run(2, 0), Ok(0x10241));
        assert_eq!(run(2, 1), Ok(0x20142));
        assert_eq!(run(1, 1), Ok(0x20000));
        assert_eq!(run(0, 1), Ok(0x20000));
    }
}

#[test]
fn link_rs031_strdebug() {
    let mut modules = named_objects("strdebug");
    // A panic in the char decoder must fail the probe.
    let panic = modules
        .values()
        .flat_map(|b| AomModule::parse(b).unwrap().symbols)
        .find(|s| s.name.ends_with("panic_nounwind_fmt"))
        .unwrap();
    let mut trap = Asm64::new();
    trap.pframe(0);
    trap.trap(0);
    trap.punframe();
    trap.ret();
    let stub = super::typed_calls(
        &trap.to_bytes(),
        &Frame::independent(),
        &panic.name,
        &[],
        &panic.parameter_types,
        |_| &[],
        |_| panic.return_type,
    )
    .unwrap();
    modules.insert(panic.name, super::rs02::tc144(stub).unwrap());
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "remainder";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.mov(6, 9);
    a.pwrite(6, 0, 8);
    a.mov(2, 8);
    let tags = &[1001, 1];
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| tags,
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    let run = |x, n| {
        run_image_limit(
            &image.bytes,
            image.code_size as usize,
            x,
            n,
            stop,
            FaultReason::ControlFlowViolation,
            32768,
        )
    };

    assert_eq!(run(0, 0), Ok(0));
    assert_eq!(run(1, b'A' as u64), Ok(0));
    assert_eq!(run(3, 0x434241), Ok(0x242));
    assert_eq!(run(3, 0x42a9c3), Ok(0x142));
    assert_eq!(run(2, 0xa9c3), Ok(0));

    let name = "__ankaRecord120m0x16x2_duplicate";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    // Left iterator absent. Right iterator can be absent, fused, or live.
    for (off, r) in [(56, 6), (16, 8), (8, 6), (0, 9)] {
        a.movi(6, 2);
        a.movi(12, off);
        a.padd(4, 2, 12);
        a.pwrite(r, 4, if off < 16 { 8 } else { 4 });
    }
    a.cmpi(9, 1);
    a.bcc(anka::anka64::isa::Cond::Ne, 5);
    a.plocal(4, 4);
    a.movi(6, 65);
    a.pwrite(6, 4, 8);
    a.pstore(4, 2, 128);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(4, 2);
    a.movi(12, 16);
    a.padd(6, 4, 12);
    a.pread(0, 6, 4);
    a.cmpi(0, 2);
    a.bcc(anka::anka64::isa::Cond::Eq, 10);
    a.pread(0, 4, 8);
    a.cmpi(0, 0);
    a.bcc(anka::anka64::isa::Cond::Eq, 7);
    a.pload(6, 4, 128);
    a.pread(0, 6, 1);
    a.movi(12, 8);
    a.padd(4, 4, 12);
    a.pread(2, 4, 8);
    a.add(0, 0, 2);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[144, 144, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1001],
            |s| if s == "main" { 1 } else { 3 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for (outer, inner, expected) in [(2, 7, 2), (0, 0, 0), (0, 1, 67)] {
        assert_eq!(
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                outer,
                inner,
                stop,
                FaultReason::ControlFlowViolation,
                32768
            ),
            Ok(expected)
        );
    }
}

#[test]
fn link_rs031_decimal() {
    let modules = named_objects("decimal");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["decimal_parts", "coordinates"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        let tags: &[u64] = if name == "decimal_parts" {
            a.mov(2, 8);
            a.plocal(4, 3);
            a.movi(6, 2);
            a.mov(7, 9);
            &[1001, 1, 1001, 1, 1]
        } else {
            a.plocal(2, 3);
            // The tagged filename occupies 16 bytes, followed by length and coordinates.
            for (base, r) in [(0, 8), (2, 9)] {
                a.movi(12, 24);
                a.padd(4, base, 12);
                a.pwrite(r, 4, 8);
            }
            a.movi(4, 0);
            &[1001, 1001, 1]
        };
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                x,
                y,
                stop,
                FaultReason::ControlFlowViolation,
                32768,
            )
            .unwrap()
        };
        if name == "decimal_parts" {
            for (prefix, n) in [(0, 0), (1, 42), (3, 1)] {
                let integer = if n == 0 { 3 } else { n };
                assert_eq!(
                    run(prefix, n),
                    2 * (integer + 100 * prefix + 2000 + 3) + 55 + 56
                );
            }
        } else {
            let coord = |line: u64, col: u64| line | (col << 32);
            for (x, y, result) in [
                (coord(1, 8), coord(2, 1), 255),
                (coord(3, 2), coord(3, 1), 1),
                (coord(4, 6), coord(4, 6), 0),
                (coord(5, 1), coord(5, 9), 255),
            ] {
                assert_eq!(run(x, y) & 255, result);
            }
        }
    }
}
#[test]
fn link_rs031_decimal_width() {
    let mut modules = named_objects("decimal");
    // The second Argument starts at byte 32. Its count follows a tagged null.

    let mut a = Asm64::new();
    a.pframe(0);
    a.movi(12, 48);
    a.padd(2, 2, 12);
    a.pread(0, 2, 8);
    a.punframe();
    a.ret();
    let inspect = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "inspect_width",
            &[],
            &[1001, 1001, 1],
            |_| &[],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    modules.insert("inspect_width".into(), inspect);
    let mut a = Asm64::new();
    a.pframe(0);
    a.mov(0, 8);
    a.mov(1, 9);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[("with_width", site)],
            &[],
            |_| &[1, 1],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &modules, "with_width");

    // Neither formatting nor panic should run while building the arguments.
    let mut traps = std::collections::BTreeMap::new();
    for p in &parts {
        for s in AomModule::parse(p)
            .unwrap()
            .symbols
            .iter()
            .filter(|s| s.is_import())
        {
            if !modules.contains_key(&s.name) {
                assert!(s.name.ends_with("panic_fmt") || s.name.ends_with("Display3fmt"));
                let mut a = Asm64::new();
                a.pframe(0);
                a.trap(0);
                a.punframe();
                a.ret();
                traps.insert(
                    s.name.clone(),
                    super::rs02::tc144(
                        super::typed_calls(
                            &a.to_bytes(),
                            &Frame::independent(),
                            &s.name,
                            &[],
                            &s.parameter_types,
                            |_| &[],
                            |_| s.return_type,
                        )
                        .unwrap(),
                    )
                    .unwrap(),
                );
            }
        }
    }
    parts.extend(traps.values().map(Vec::as_slice));
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for width in [0, 9, 513] {
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 42, width, stop),
            Ok(width)
        );
    }
}

#[test]
fn link_rs031_optjoin() {
    let modules = named_objects("optjoin");
    let run = linked_scalar_runner(&modules);
    let unwrap = modules
        .keys()
        .find(|name| name.starts_with("__ankaR_"))
        .unwrap();
    let deps = ["choose", unwrap.as_str()];
    run(
        "some",
        &deps,
        2,
        &[(vec![0, 9], vec![0]), (vec![255, 1], vec![255])],
    );
    run(
        "none",
        &deps,
        1,
        &[(vec![0], vec![0]), (vec![73], vec![73])],
    );

    let linker = ankald_bridge::bootstrap().unwrap();
    for absent in [true, false] {
        let mut a = Asm64::new();
        a.pframe(0);
        if absent {
            a.movi(0, 0);
            a.movi(1, 0);
        } else {
            a.plocal(0, 0);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                "main",
                &[("null", site)],
                &[],
                |_| &[1001],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &modules["null"]]).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(u64::from(absent))
        );
    }
}

#[test]
fn link_rs031_recursive_packet() {
    let modules = named_objects("recurse");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "folded";
    let mut a = Asm64::new();
    a.pframe(0);
    a.mov(0, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        typed_module(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[(name, site)],
            &[],
            &[1],
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    // Each return appends a digit from the parent’s saved inputs.
    // The child swaps both pairs and replaces the packet pivot.
    for (depth, expected) in [(0, 5), (1, 17), (2, 357), (3, 1557), (4, 35557)] {
        assert_eq!(
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                depth,
                0,
                stop,
                FaultReason::ControlFlowViolation,
                10000
            ),
            Ok(expected),
            "depth={depth}"
        );
    }
}

#[test]
fn link_rs031_range_join() {
    let modules = named_objects("return_join");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaPu64_u64_bounds";
    // The pinned layout puts the range at offsets 8 and 16. The
    // error pointer has a separate protected slot at offset 32.
    for (niche, expected) in [(3, 18), (2, 55)] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(2, 1);
        a.movi(4, 63);
        a.shl(2, 2, 4);
        a.movi(6, niche);
        a.or(2, 2, 6);
        a.pwrite(2, 0, 8);
        for (offset, word) in [(8, 5), (16, 13)] {
            a.movi(12, offset);
            a.padd(8, 0, 12);
            a.movi(2, word);
            a.pwrite(2, 8, 8);
        }
        a.movi(2, 0);
        a.movi(3, 0);
        a.pstore(2, 0, 32);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.add(0, 0, 1);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(expected),
            "niche={niche}"
        );
    }
}

#[test]
fn link_rs031_return_join() {
    let modules = named_objects("return_join");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, tags, expected) in [
        ("__ankaTagged_convert", &[1001, 1][..], 41),
        ("__ankaTags_pair", &[1001, 1001, 1][..], 64),
        ("__ankaPopaque_u64_counted", &[1001, 1, 1][..], 58),
    ] {
        for present in [false, true] {
            let mut a = Asm64::new();
            a.pframe(0);
            a.plocal(0, 2);
            a.movi(6, 41);
            a.pwrite(6, 0, 4);
            if tags[1] == 1001 {
                a.plocal(2, 3);
                a.movi(6, 23);
                a.pwrite(6, 2, 1);
            } else if tags.len() == 3 {
                a.movi(2, 17);
            }
            a.movi(
                if tags.len() == 2 {
                    2
                } else if tags[1] == 1001 {
                    4
                } else {
                    3
                },
                i32::from(present),
            );
            a.movi(10, 0);
            a.movi(11, 0);
            let site = a.here() as u64 * 4;
            a.call(0);
            if present {
                a.pread(0, 0, 1);
                if tags[1] == 1001 {
                    a.pread(2, 2, 1);
                }
                if tags.len() == 3 {
                    a.add(0, 0, 2);
                }
            } else {
                a.or(0, 0, 1);
                if tags.len() == 3 {
                    a.or(0, 0, 2);
                    if tags[1] == 1001 {
                        a.or(0, 0, 3);
                    }
                }
            }
            a.punframe();
            let stop = a.here() as u64 * 4;
            a.ret();
            let main = super::rs02::tc144(
                super::typed_calls(
                    &a.to_bytes(),
                    &Frame::with_storage(1, 1, &[16, 16]).unwrap(),
                    "main",
                    &[(name, site)],
                    &[],
                    |_| tags,
                    |sym| if sym == name { 1001 } else { 1 },
                )
                .unwrap(),
            )
            .unwrap();
            let mut parts = vec![main.as_slice()];
            add_reachable(&mut parts, &modules, name);
            let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
            assert_eq!(
                execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
                Ok(if present { expected } else { 0 }),
                "{name} present={present}"
            );
        }
    }
}

#[test]
fn link_rs031_bucket() {
    let modules = named_objects("bucket");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaTagged_lookup";
    for found in [false, true] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(2, 73);
        a.pwrite(2, 0, 1);
        a.movi(2, i32::from(found));
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        if found {
            a.pread(0, 0, 1);
        } else {
            a.or(0, 0, 1);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1],
                |sym| if sym == name { 1001 } else { 1 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(if found { 73 } else { 0 }),
            "found={found}"
        );
    }
}

#[test]
fn link_rs031_nested_capture() {
    let modules = named_objects("fn_tables");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, answer) in [("capture_pair", 19), ("capture_array", 25)] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(2, 13);
        a.pwrite(2, 0, 8);
        a.movi(12, 8);
        a.padd(4, 0, 12);
        a.movi(2, 17);
        a.pwrite(2, 4, 8);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(answer),
            "{name}"
        );
    }
}

#[test]
fn link_rs031_borrow_fn() {
    let modules = named_objects("fn_tables");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, tags, answer) in [
        ("measure", &[1001, 1][..], 13),
        ("capture", &[1001, 1][..], 13),
        ("packet", &[1001, 1][..], 13),
        ("update", &[1][..], 20),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        if tags[0] == 1001 {
            a.plocal(0, 2);
            a.movi(2, 13);
        } else {
            a.movi(0, 13);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(answer),
            "{name}"
        );
    }
}

#[test]
fn link_rs031_returned_fn() {
    let modules = named_objects("fn_tables");
    let linker = ankald_bridge::bootstrap().unwrap();
    for slot in [32, 48, 64] {
        let mut a = Asm64::new();
        a.pframe(0);
        for r in 0..4 {
            a.movi(r, 0);
        }
        let mut calls = vec![];
        // The first call builds the default pair. The second moves
        // that pair through the custom arm after the first frame exits.
        for _ in 0..2 {
            a.movi(10, 0);
            a.movi(11, 0);
            calls.push(("__ankaTags_choose", a.here() as u64 * 4));
            a.call(0);
        }
        a.pload(8, 2, slot);
        a.movi(2, 33);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.pcall();
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let obj = super::typed_calls(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &calls,
            &[],
            |_| &[1001, 1001],
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap();
        let main = super::rs02::attach_method(
            obj,
            &Default::default(),
            &[],
            Some(&Default::default()),
            Some((site, &[1, 1001, 1])),
            &[],
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, "__ankaTags_choose");
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(42),
            "slot {slot}"
        );
    }
}

#[test]
fn link_rs031_boxed_once() {
    let modules = named_objects("boxed_once");
    let linker = ankald_bridge::bootstrap().unwrap();
    for size in [0, 8] {
        let mut a = Asm64::new();
        a.pframe(0);
        if size == 0 {
            a.plocal(0, 3);
        } else {
            a.movi(0, anka::anka64::os::SYS_ALLOC_LAYOUT as i32);
            a.movi(1, size);
            for r in 2..5 {
                a.movi(r, 0);
            }
            a.movi(5, 8);
            a.trap(0);
            a.movi(6, 37);
            a.pwrite(6, 0, 8);
        }
        let saved = a.here() as u64 * 4;
        a.plocal(2, 2);
        // A non-null drop entry makes accidental full drop glue observable.
        let method = a.here() as u64 * 4;
        a.pfunc(0);
        a.pstore(4, 2, 0);
        a.pstore(4, 2, 32);
        for (off, n) in [(16, size), (24, 8)] {
            a.movi(12, off);
            a.padd(6, 2, 12);
            a.movi(8, n);
            a.pwrite(8, 6, 8);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let invoke = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
                "main",
                &[("consume", method), ("invoke", invoke)],
                &[],
                |s| {
                    if s == "consume" {
                        &[1001]
                    } else {
                        &[1001, 1001]
                    }
                },
                |s| if s == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut b = Asm64::new();
        b.pframe(0);
        if size != 0 {
            b.pread(6, 0, 8);
        }
        // Caller-saved registers cannot be used as cleanup storage.
        for r in [0, 1, 2, 3, 8, 9] {
            b.movi(r, 0);
        }
        b.punframe();
        b.ret();
        let callback = super::rs02::tc144(
            super::typed_calls(
                &b.to_bytes(),
                &Frame::with_storage(1, 1, &[]).unwrap(),
                "consume",
                &[],
                &[1001],
                |_| &[],
                |_| 3,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), callback.as_slice()];
        add_reachable(&mut parts, &modules, "invoke");
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let stack = stack_range(&image.bytes);
        let fabric = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
        let (mut c, mut f) =
            machine_with_fabric(&image.bytes, image.code_size as usize, 0, 0, fabric);
        let mut original = [0; 2];
        let mut calls = 0;
        let mut frees = 0;
        let mut allocs = vec![];
        for _ in 0..1024 {
            let pc = c.pc as usize;
            if c.pc == saved {
                original = [c.r[0], c.r[1]];
            }
            let word = u32::from_le_bytes(image.bytes[pc..pc + 4].try_into().unwrap());
            if word >> 26 == 0x31 {
                assert_eq!([c.r[0], c.r[1]], original);
                calls += 1;
            }
            let step = c.step(&mut f);
            assert!(
                matches!(step, StepResult::Continue),
                "{step:?} at {pc:#x}, size={size}, calls={calls}"
            );
            if let Some(req) = ankald_bridge::service_collection(&mut c, &mut f, false) {
                allocs.push(req);
            }
            if ankald_bridge::service_collection_free(&mut c, &mut f) {
                assert_eq!(calls, 1);
                frees += 1;
            }
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        assert!(c.return_stack.is_empty());
        assert_eq!(calls, 1);
        assert_eq!(frees, usize::from(size != 0));
        assert_eq!(allocs, if size == 0 { vec![] } else { vec![(8, 8)] });
    }
}

#[test]
fn link_rs031_boxed_move() {
    let modules = named_objects("boxed_move");
    let linker = ankald_bridge::bootstrap().unwrap();
    for large in [false, true] {
        for tag in 0..4 {
            for probe in [false, true] {
                let (name, target, slot, field, sidecar) = if large {
                    (
                        "__ankaAggregate24_large",
                        "__ankaAggregate24_large_target",
                        48,
                        0,
                        48,
                    )
                } else {
                    ("small", "small_target", 32, 8, 16)
                };
                let mut a = Asm64::new();
                a.pframe(0);
                a.plocal(0, 2);
                a.plocal(2, 3);
                a.movi(8, 13);
                a.pwrite(8, 2, 8);
                a.plocal(6, 4);
                a.pstore(2, 0, 16);
                a.pstore(6, 0, 32);
                let method = a.here() as u64 * 4;
                a.pfunc(0);
                a.pstore(4, 6, slot);
                a.plocal(4, 5);
                let put = |a: &mut Asm64, at, n, width| {
                    a.movi(12, at);
                    a.padd(6, 4, 12);
                    a.movi(8, n);
                    a.pwrite(8, 6, width);
                };
                put(&mut a, field, tag, 1);
                if large {
                    put(&mut a, 24, 41, 8);
                    put(&mut a, 32, 52, 8);
                    put(&mut a, 40, 4, 1);
                }
                if large && tag == 2 {
                    // No active pointer. A sidecar load would fault.
                    for i in 1..24 {
                        put(&mut a, i, i, 1);
                    }
                } else {
                    a.plocal(6, 6);
                    a.movi(8, 37);
                    a.pwrite(8, 6, 8);
                    a.pstore(6, 4, sidecar);
                    if large {
                        put(&mut a, 16, 8, 8);
                    }
                }
                if large {
                    a.plocal(0, 7);
                    a.plocal(2, 2);
                } else {
                    a.plocal(2, 5);
                }
                a.movi(10, 0);
                a.movi(11, 0);
                let site = a.here() as u64 * 4;
                a.call(0);
                a.plocal(2, if large { 7 } else { 3 });
                a.pread(0, 2, 8);
                // The source tag survives even when the probe changes its copy.
                a.plocal(2, 5);
                a.movi(12, field);
                a.padd(2, 2, 12);
                a.pread(4, 2, 1);
                a.add(0, 0, 4);
                a.punframe();
                let stop = a.here() as u64 * 4;
                a.ret();
                let tags: &[u64] = if large { &[1001; 3] } else { &[1001; 2] };
                let main = super::rs02::tc144(
                    super::typed_calls(
                        &a.to_bytes(),
                        &Frame::with_storage(
                            1,
                            1,
                            &[48, 16, 64, if large { 64 } else { 32 }, 16, 32],
                        )
                        .unwrap(),
                        "main",
                        &[(target, method), (name, site)],
                        &[],
                        |_| tags,
                        |s| if s == "main" { 1 } else { 3 },
                    )
                    .unwrap(),
                )
                .unwrap();
                let mut parts = vec![main.as_slice()];
                add_reachable(&mut parts, &modules, name);
                let callback;
                let expected = if probe {
                    // Inspect the protected argument before the normal callee prologue.
                    let mut b = Asm64::new();
                    b.pframe(0);
                    let arg = if large { 4 } else { 2 };
                    if large && tag == 2 {
                        b.movi(12, 8);
                        b.padd(6, arg, 12);
                        b.pread(8, 6, 1);
                    } else {
                        b.pload(6, arg, sidecar);
                        b.pread(8, 6, 8);
                    }
                    b.pwrite(8, 0, 8);
                    b.movi(12, field);
                    b.padd(6, arg, 12);
                    b.movi(8, 99);
                    b.pwrite(8, 6, 1);
                    b.punframe();
                    b.ret();
                    callback = super::rs02::tc144(
                        super::typed_calls(
                            &b.to_bytes(),
                            &Frame::with_storage(1, 1, &[]).unwrap(),
                            target,
                            &[],
                            tags,
                            |_| &[],
                            |_| 3,
                        )
                        .unwrap(),
                    )
                    .unwrap();
                    parts.push(callback.as_slice());
                    if large && tag == 2 { 8 } else { 37 }
                } else {
                    add_reachable(&mut parts, &modules, target);
                    if large {
                        41
                    } else if tag == 2 {
                        31
                    } else {
                        17
                    }
                };
                let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
                assert_eq!(
                    execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
                    if tag == 3 {
                        Err(42)
                    } else {
                        Ok(expected + tag as u64)
                    },
                    "{name} {tag} probe={probe}"
                );
            }
        }
    }
}

#[test]
fn link_rs031_boxed_call() {
    let modules = named_objects("boxed_call");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, target, offset, expected) in [
        ("ready", "is_ready", 32, 1),
        ("read", "plus", 48, 42),
        ("__ankaAggregate24_fill", "__ankaAggregate24_triple", 64, 42),
        ("__ankaTags_relay", "__ankaTags_echo", 80, 20),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.plocal(6, 4);
        a.movi(8, 17);
        a.pwrite(8, 2, 8);
        a.pstore(2, 0, 16);
        a.pstore(6, 0, 32);
        let method = a.here() as u64 * 4;
        a.pfunc(0);
        a.pstore(4, 6, offset);
        if name == "__ankaAggregate24_fill" {
            a.plocal(0, 5);
            a.plocal(2, 2);
            a.movi(4, 25);
        } else if name == "__ankaTags_relay" {
            a.plocal(0, 2);
            a.plocal(2, 6);
            a.plocal(4, 7);
            a.movi(8, 31);
            a.pwrite(8, 2, 8);
            a.movi(8, 11);
            a.pwrite(8, 4, 8);
        } else {
            a.plocal(0, 2);
            a.movi(2, 25);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        if name == "__ankaAggregate24_fill" {
            a.plocal(2, 5);
            a.movi(12, 16);
            a.padd(2, 2, 12);
            a.pread(0, 2, 8);
        }
        if name == "__ankaTags_relay" {
            a.pread(4, 0, 8);
            a.pread(0, 2, 8);
            a.sub(0, 4, 0);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 16, 96, 32, 16, 16]).unwrap(),
                "main",
                &[(target, method), (name, site)],
                &[],
                |_| match name {
                    "ready" => &[1001],
                    "read" => &[1001, 1],
                    "__ankaTags_relay" => &[1001; 3],
                    _ => &[1001, 1001, 1],
                },
                |s| {
                    if name == "__ankaAggregate24_fill" && s != "main" {
                        3
                    } else if name == "__ankaTags_relay" && s != "main" {
                        1001
                    } else {
                        1
                    }
                },
            )
            .unwrap(),
        )
        .unwrap();
        let mut objects = vec![main.as_slice()];
        for sym in [target, name] {
            add_reachable(&mut objects, &modules, sym);
        }
        let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(expected),
            "{name}"
        );
    }
}

#[test]
fn link_rs031_method_pair() {
    let modules = named_objects("method_pair");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, n, expected) in [
        ("length", 0, 17),
        ("pad", 5, 17),
        ("pad", 23, 23),
        ("append", 7, 7),
        ("append_literal", 0, 5),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.plocal(6, 4);
        a.movi(8, 17);
        a.pwrite(8, 2, 8);
        a.pstore(2, 0, 32);
        a.pstore(6, 0, 48);
        let mut calls = vec![];
        for (method, offset) in [("getter", 32), ("setter", 64), ("count", 80)] {
            calls.push((method, a.here() as u64 * 4));
            a.pfunc(0);
            a.pstore(4, 6, offset);
        }
        a.plocal(0, 2);
        if name == "append" {
            a.plocal(2, 5);
            a.movi(4, n);
        } else {
            a.movi(2, n);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        calls.push((name, a.here() as u64 * 4));
        a.call(0);
        if name != "length" {
            a.plocal(2, 3);
            a.pread(0, 2, 8);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[64, 16, 96, 16]).unwrap(),
                "main",
                &calls,
                &[],
                |s| match s {
                    "length" | "getter" | "append_literal" => &[1001],
                    "append" | "count" => &[1001, 1001, 1],
                    _ => &[1001, 1],
                },
                |s| {
                    if matches!(s, "main" | "length" | "getter") {
                        1
                    } else {
                        3
                    }
                },
            )
            .unwrap(),
        )
        .unwrap();
        let mut objects = vec![main.as_slice()];
        for (target, _) in calls {
            add_reachable(&mut objects, &modules, target);
        }
        let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(expected),
            "{name} {n}"
        );
    }
}

#[test]
fn link_rs031_field_copy() {
    let modules = named_objects("field_copy");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "copy_bytes";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.pstore(2, 0, 16);
    // The four data bytes begin at an unaligned offset after the flag.
    for (at, byte) in [(8, 0xff), (9, 0x78), (10, 0x56), (11, 0x34), (12, 0x12)] {
        a.movi(12, at);
        a.padd(4, 0, 12);
        a.movi(6, byte);
        a.pwrite(6, 4, 1);
    }
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[32, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(0x12345678)
    );
}

#[test]
fn link_rs031_opaque_read() {
    let modules = named_objects("opaque_read");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, expected) in [
        ("dyn_size", 12),
        ("dyn_align", 4),
        ("tail_size", 32),
        ("tail_align", 8),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        // Null drop pair followed by the concrete size and alignment.
        a.movi(4, 0);
        a.movi(5, 0);
        a.pstore(4, 2, 0);
        for (at, word) in [(16, 12), (24, 4)] {
            a.movi(12, at);
            a.padd(4, 2, 12);
            a.movi(6, word);
            a.pwrite(6, 4, 8);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1001],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut objects = vec![main.as_slice()];
        add_reachable(&mut objects, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(expected),
            "{name}"
        );
    }
}

#[test]
fn link_rs031_guard_reload() {
    let modules = named_objects("guard_reload");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, value, expected) in [
        ("guard", 1, 42),
        ("guard", 0, 7),
        ("direct", 53, 11),
        ("direct", 52, 13),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        if value != 0 {
            a.plocal(0, 2);
            a.movi(12, 8);
            a.padd(4, 0, 12);
            a.movi(6, value);
            a.pwrite(6, 4, 8);
        } else {
            a.movi(0, 0);
            a.movi(1, 0);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut objects = vec![main.as_slice()];
        add_reachable(&mut objects, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(expected),
            "{name} {value}"
        );
    }
}

#[test]
fn link_rs031_ref_cell() {
    let modules = named_objects("ref_cell");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, expected) in [("relay", 37), ("relay_mut", 53)] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.pstore(2, 0, 32);
        for (at, value) in [(8, 37), (16, 53)] {
            a.movi(12, at);
            a.padd(4, 0, 12);
            a.movi(6, value);
            a.pwrite(6, 4, 8);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut objects = vec![main.as_slice()];
        add_reachable(&mut objects, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(expected),
            "{name}"
        );
    }
}

#[test]
fn link_rs031_box_field() {
    let modules = named_objects("box_field");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaTagged_inspect";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.plocal(4, 4);
    a.movi(6, 37);
    a.pwrite(6, 4, 1);
    a.pstore(4, 0, 32);
    a.plocal(4, 5);
    a.movi(6, 9);
    a.pwrite(6, 4, 1);
    a.pstore(4, 0, 48);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    // Read the reported length and the committed field, then both tags.
    a.plocal(2, 3);
    a.pread(6, 2, 2);
    a.movi(12, 10);
    a.padd(8, 0, 12);
    a.pread(2, 8, 2);
    a.add(6, 6, 2);
    for offset in [32, 48] {
        a.pload(4, 0, offset);
        a.pread(2, 4, 1);
        a.add(6, 6, 2);
    }
    a.mov(0, 6);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[64, 16, 16, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1001],
            |n| if n == name { 1001 } else { 1 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(513 + 513 + 37 + 9)
    );
}

#[test]
fn link_rs031_box_borrow() {
    let modules = named_objects("box_borrow");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaTagged_reborrow";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.plocal(4, 4);
    a.movi(6, 37);
    a.pwrite(6, 2, 1);
    a.movi(6, 9);
    a.pwrite(6, 4, 1);
    a.pstore(4, 0, 32);
    a.pstore(4, 0, 48);
    // NonNull byte position, length and write permission.
    a.movi(4, 0);
    a.movi(5, 1);
    a.movi(6, 0);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.movi(12, 8);
    a.padd(8, 0, 12);
    a.pread(6, 8, 8);
    // Count plus twice the replaced tag and once the untouched neighbor.
    for offset in [32, 32, 48] {
        a.pload(4, 0, offset);
        a.pread(2, 4, 1);
        a.add(6, 6, 2);
    }
    a.mov(0, 6);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[64, 16, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1001, 1, 1, 1],
            |n| if n == name { 1001 } else { 1 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(92)
    );
}

#[test]
fn link_rs031_joined() {
    let modules = named_objects("joined");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, twins, scalar) in [
        ("__ankaRecord24_paired", false, false),
        ("__ankaRecord24_twins", true, false),
        ("__ankaRecord24_scalar", false, true),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        // Indirect result, split and handle. The tags in the joined
        // temporary must follow the entire payload.
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.plocal(4, 4);
        let offset = if twins { 48 } else { 32 };
        for (slot, base, at, byte) in [(5, 2, 48, 7), (6, 2, 64, 9), (7, 4, offset, 37)] {
            a.plocal(6, slot);
            a.movi(8, byte);
            a.pwrite(8, 6, 1);
            a.pstore(6, base, at);
        }
        if twins {
            a.plocal(6, 5);
            a.pstore(6, 4, 64);
        }
        for (base, at, value) in [
            (2, 8, 11),
            (2, 24, 12),
            (2, 32, 17),
            (4, 8, 3),
            (4, if twins { 32 } else { 16 }, 2),
        ] {
            a.movi(12, at);
            a.padd(6, base, 12);
            a.movi(8, value);
            a.pwrite(8, 6, 8);
        }
        if twins {
            a.movi(12, 24);
            a.padd(6, 4, 12);
            a.movi(8, 22);
            a.pwrite(8, 6, 8);
        }
        if scalar {
            a.movi(4, 3);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(0, 2);
        a.pload(2, 0, 32);
        a.pread(6, 2, 1);
        for at in [8, 16] {
            a.movi(12, at);
            a.padd(2, 0, 12);
            a.pread(4, 2, 8);
            a.movi(12, 8);
            a.shl(6, 6, 12);
            a.add(6, 6, 4);
        }
        a.mov(0, 6);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 80, 80, 16, 16, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| {
                    if scalar {
                        &[1001, 1001, 1]
                    } else {
                        &[1001, 1001, 1001]
                    }
                },
                |n| if n == name { 3 } else { 1 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut objects = vec![main.as_slice()];
        add_reachable(&mut objects, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(if scalar { 0x070811 } else { 0x250813 })
        );
    }
}

#[test]
fn link_rs031_numeric_local() {
    let modules = named_objects("numeric_local");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "numeric";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    // The tag is at +64. The numeric subrecord starts at +8.
    a.plocal(2, 3);
    a.pstore(2, 0, 64);
    for i in 1..=6 {
        a.movi(12, 8 * i);
        a.padd(4, 0, 12);
        a.movi(6, i * 11);
        a.pwrite(6, 4, 8);
    }
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[80, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(11 ^ 66)
    );
}

#[test]
fn link_rs031_box_record() {
    let modules = named_objects("box_record");
    let name = "__ankaTagged_boxed";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    // The 40-byte payload is followed by two aligned protected cells.
    for (slot, at, byte) in [(3, 48, 37), (4, 64, 93)] {
        a.plocal(2, slot);
        a.movi(6, byte);
        a.pwrite(6, 2, 1);
        a.pstore(2, 0, at);
    }
    for (at, value) in [(8, 11), (24, 22), (32, 33)] {
        a.movi(12, at);
        a.padd(2, 0, 12);
        a.movi(6, value);
        a.pwrite(6, 2, 8);
    }
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.pload(2, 0, 48);
    a.pread(6, 2, 1);
    a.pload(2, 0, 64);
    a.pread(7, 2, 1);
    for (at, reg) in [(8, 8), (24, 9), (32, 10)] {
        a.movi(12, at);
        a.padd(2, 0, 12);
        a.pread(reg, 2, 8);
    }
    let stop = a.here() as u64 * 4;
    a.punframe();
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[80, 16, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |n| if n == name { 1001 } else { 1 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &modules, name);
    let image =
        ankald_bridge::link_modules(&ankald_bridge::bootstrap().unwrap(), &objects).unwrap();
    let stack = stack_range(&image.bytes);
    let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
    let (mut c, mut f) = machine_with_fabric(&image.bytes, image.code_size as usize, 0, 0, f);
    let mut requests = vec![];
    for _ in 0..50000 {
        let step = c.step(&mut f);
        assert!(
            matches!(step, StepResult::Continue),
            "{step:?} at {}, {requests:?}",
            c.pc
        );
        if let Some(req) = ankald_bridge::service_collection(&mut c, &mut f, false) {
            requests.push(req);
        }
        if c.pc == stop {
            break;
        }
    }
    assert_eq!(requests, [(80, 16)]);
    assert_eq!(c.pc, stop);
    assert_eq!(c.r[6..11], [37, 93, 11, 22, 33]);
}

#[test]
fn link_rs031_edge_write() {
    let modules = named_objects("edge_write");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaTagged_initialize";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.plocal(4, 4);
    a.movi(6, 37);
    a.pwrite(6, 2, 1);
    a.movi(6, 9);
    a.pwrite(6, 4, 1);
    // Leave the first edge at +64 uninitialized between two live tags.
    a.pstore(4, 0, 48);
    a.pstore(4, 0, 80);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.movi(6, 0);
    for offset in [48, 64, 80] {
        a.pload(4, 0, offset);
        a.pread(2, 4, 1);
        a.movi(8, 8);
        a.shl(6, 6, 8);
        a.add(6, 6, 2);
    }
    a.mov(0, 6);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[112, 16, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1001],
            |n| if n == name { 1001 } else { 1 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(0x092509)
    );
}

#[test]
fn link_rs031_embedded_pointer_slots() {
    use super::rs02::{Data, Scalar};
    // A parent pointer, a number, then three MaybeUninit<NonNull<T>>.
    // The logical array starts at 16. Its first physical tag is at 64.
    let mut data = Data::default();
    let fields = [
        (0, Scalar::Opaque),
        (8, Scalar::Int(64, false)),
        (16, Scalar::Opaque),
        (24, Scalar::Opaque),
        (32, Scalar::Opaque),
    ];
    data.pointer_array(1, 40, &fields, 16, 3, 0);
    data.pointer_array(2, 40, &fields, 8, 3, 0);
    data.pointer_array(3, 40, &fields, 16, 4, 0);
    assert_eq!(data.pointer_arrays.len(), 1);
    let parent = data.pointer_arrays[&1];
    assert!(parent.project(17).is_none());
    let table = parent.project(16).unwrap();
    assert_eq!((table.offset, table.tags), (0, 48));
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(4, 2);
    // Provide a fourth tag to distinguish the logical bound from backing space.
    for k in 0..4 {
        a.plocal(6, 3 + k);
        a.movi(10, 37 + k as i32);
        a.pwrite(10, 6, 1);
        a.pstore(6, 4, 64 + 16 * k as i32);
    }
    a.movi(12, 16);
    a.padd(4, 4, 12);
    a.plocal(6, 1);
    a.pstore(4, 6, 0);
    a.mov(0, 8);
    a.mov(1, 9);
    table.select(&mut a, 1);
    a.pload(4, 8, 0);
    a.pread(0, 4, 1);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let object = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[128, 16, 16, 16, 16]).unwrap(),
            "main",
            &[],
            &[],
            |_| &[],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&object]).unwrap();
    let run = |idx, n| execute_words(&image.bytes, image.code_size as usize, idx, n, stop);
    for i in 0..3 {
        assert_eq!(run(i, 3), Ok(37 + i));
    }
    for (idx, n) in [(3, 3), (3, 4), (0, 0), (0, 2), (1 << 60, 3), (u64::MAX, 3)] {
        assert!(run(idx, n).is_err());
    }
}

#[test]
fn link_rs031_pointer_slots() {
    use anka::anka64::isa::Cond;
    let m = named_objects("ptrslot");
    let name = "__ankaOptRaw_take";
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    // Cursor displacement in Rust bytes, count in elements, then table tag.
    a.plocal(0, 2);
    a.pwrite(8, 0, 8);
    a.movi(12, 8);
    a.padd(4, 0, 12);
    a.pwrite(9, 4, 8);
    a.plocal(4, 3);
    a.pstore(4, 0, 16);
    a.plocal(6, 4);
    a.movi(12, 73);
    a.pwrite(12, 6, 1);
    a.pstore(6, 4, 0);
    a.movi(6, 0);
    a.movi(7, 0);
    a.pstore(6, 4, 16);
    let site = a.here() as u64 * 4;
    a.call(0);
    // Only a present, non-null payload may be dereferenced.
    a.movi(4, 0);
    a.cmpi(2, 0);
    a.bcc(Cond::Eq, 5);
    a.or(6, 0, 1);
    a.cmpi(6, 0);
    a.bcc(Cond::Eq, 2);
    a.pread(4, 0, 1);
    a.plocal(0, 2);
    a.pread(0, 0, 8);
    a.movi(12, 8);
    a.shl(0, 0, 12);
    a.add(0, 0, 2);
    a.shl(0, 0, 12);
    a.add(0, 0, 4);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[32, 32, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &m, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    let run = |pos, n| {
        run_image_limit(
            &image.bytes,
            image.code_size as usize,
            pos,
            n,
            stop,
            FaultReason::ControlFlowViolation,
            16384,
        )
    };
    assert_eq!(run(0, 2), Ok((8 << 16) + 256 + 73));
    assert_eq!(run(8, 2), Ok((16 << 16) + 256));
    assert_eq!(run(16, 2), Ok(16 << 16));
    assert_eq!(run(0, 0), Ok(0));
    for (pos, n) in [(1, 2), (16, 1), (0, 3), (0, u64::MAX)] {
        assert!(run(pos, n).is_err());
    }
}

#[test]
fn link_rs031_exponent() {
    let modules = named_objects("exponent");
    let run = linked_scalar_runner(&modules);
    let deps = modules
        .keys()
        .map(String::as_str)
        .filter(|&name| name != "exercise")
        .collect::<Vec<_>>();
    run(
        "exercise",
        &deps,
        2,
        &[
            (vec![0, 0], vec![40003]),
            (vec![5, 1], vec![1040503]),
            (vec![17, 2], vec![1041703]),
        ],
    );
}

#[test]
fn link_rs031_arraycast() {
    let modules = named_objects("arraycast");
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.movi(4, 65);
    a.pwrite(4, 0, 1);
    a.movi(4, 0);
    a.pwrite(4, 2, 2);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(4, 3);
    a.pread(2, 4, 2);
    a.add(0, 0, 2);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[16, 16]).unwrap(),
        "main",
        &[("exercise", site)],
        &[],
        |_| &[1001, 1001],
        |_| 1,
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let mut parts = vec![main.as_slice(), modules["exercise"].as_slice()];
    parts.extend(
        modules
            .iter()
            .filter(|(n, _)| n.as_str() != "exercise")
            .map(|(_, m)| m.as_slice()),
    );
    let image = ankald_bridge::link_modules(&ankald_bridge::bootstrap().unwrap(), &parts).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(130)
    );
}

#[test]
fn link_rs031_trim_case() {
    let mut modules = named_objects("trim_case");
    add_panic_stubs(&mut modules);
    let run = linked_scalar_runner(&modules);
    let deps = modules
        .keys()
        .map(String::as_str)
        .filter(|&name| name != "exercise")
        .collect::<Vec<_>>();
    run(
        "exercise",
        &deps,
        1,
        &[
            (vec![0], vec![0]),
            (vec![1], vec![0]),
            (vec![2], vec![0x36162]),
            (vec![3], vec![0x17878]),
            (vec![4], vec![0x17979]),
            (vec![5], vec![0x2c3a9]),
            (vec![6], vec![0x6c380]),
        ],
    );
}

#[test]
fn link_rs031_searchstate() {
    let modules = named_objects("searchstate");
    let run = linked_scalar_runner(&modules);
    let deps = modules
        .keys()
        .map(String::as_str)
        .filter(|&name| name != "exercise")
        .collect::<Vec<_>>();
    run(
        "exercise",
        &deps,
        1,
        &[
            (vec![0], vec![110]),
            (vec![1], vec![116]),
            (vec![2], vec![19]),
        ],
    );
}

#[test]
fn link_rs031_wordchunks() {
    let mut modules = named_objects("wordchunks");
    let panic = modules
        .values()
        .find_map(|bytes| {
            AomModule::parse(bytes)
                .unwrap()
                .symbols
                .into_iter()
                .find(|s| s.is_import() && s.name.ends_with("panic_fmt"))
        })
        .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.movi(8, 0);
    a.pread(8, 8, 1);
    a.punframe();
    a.ret();
    let stub = super::typed_calls(
        &a.to_bytes(),
        &Frame::independent(),
        &panic.name,
        &[],
        &panic.parameter_types,
        |_| &[],
        |_| panic.return_type,
    )
    .unwrap();
    modules.insert(panic.name, super::rs02::tc144(stub).unwrap());
    let run = linked_scalar_runner(&modules);
    let deps = modules
        .keys()
        .map(String::as_str)
        .filter(|&k| k != "exercise")
        .collect::<Vec<_>>();
    run(
        "exercise",
        &deps,
        1,
        &[
            (vec![0], vec![0]),
            (vec![1], vec![1112131415]),
            (vec![2], vec![212315]),
            (vec![3], vec![3124]),
            (vec![5], vec![51]),
            (vec![192], vec![51]),
            (vec![u64::MAX], vec![51]),
        ],
    );
}

#[test]
fn link_rs031_pairtable() {
    let modules = named_objects("pairtable");
    let run = linked_scalar_runner(&modules);
    let deps = modules
        .keys()
        .map(String::as_str)
        .filter(|&k| k != "exercise")
        .collect::<Vec<_>>();
    run(
        "exercise",
        &deps,
        1,
        &[
            (vec![0], vec![319273]),
            (vec![1], vec![337286]),
            (vec![2], vec![352002]),
            (vec![3], vec![3002]),
            (vec![u64::MAX], vec![3002]),
        ],
    );
}

#[test]
fn link_rs031_panicfields() {
    let modules = named_objects("panicfields");
    let wrapper = AomModule::parse(&modules["message"]).unwrap();
    let message = wrapper.symbols[1].name.as_str();
    for (name, result, expected) in [(message, 1001, 77), ("line", 1, 42)] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.plocal(4, 4);
        a.pstore(2, 0, 0);
        a.pstore(4, 0, 16);
        a.movi(6, 77);
        a.pwrite(6, 2, 8);
        a.movi(6, 24);
        a.padd(8, 4, 6);
        a.movi(6, 42);
        a.pwrite(6, 8, 4);
        let site = a.here() as u64 * 4;
        a.call(0);
        if name == message {
            a.pread(0, 0, 8);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 48, 32]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |s| if s == "main" { 1 } else { result },
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let mut parts = vec![main.as_slice(), modules[name].as_slice()];
        parts.extend(
            modules
                .iter()
                .filter(|(n, _)| n.as_str() != name)
                .map(|(_, m)| m.as_slice()),
        );
        let image =
            ankald_bridge::link_modules(&ankald_bridge::bootstrap().unwrap(), &parts).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(expected)
        );
    }
}

#[test]
fn link_rs031_polyhint() {
    let modules = named_objects("polyhint");
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    // Only the range header is initialized. The tail must never be read.
    a.pwrite(8, 0, 8);
    a.movi(4, 8);
    a.padd(6, 0, 4);
    a.pwrite(9, 6, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &[32]).unwrap(),
        "main",
        &[("exercise", site)],
        &[],
        |_| &[1001],
        |_| 1,
    )
    .unwrap();
    let main = super::rs02::tc144(main).unwrap();
    let mut parts = vec![main.as_slice()];
    parts.extend(modules.values().map(Vec::as_slice));
    let image = ankald_bridge::link_modules(&ankald_bridge::bootstrap().unwrap(), &parts).unwrap();
    for (start, end, expected) in [(0, 3, 333), (1, 3, 322), (1, 2, 311), (3, 3, 300)] {
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, start, end, stop),
            Ok(expected)
        );
    }
}

#[test]
fn link_rs031_sharedindex() {
    let modules = named_objects("sharedindex");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, w) in [("byte", 1), ("word", 4)] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.pstore(2, 0, 16);
        // Start one element in. The logical end can precede the backing end.
        a.movi(4, w);
        a.pwrite(4, 0, 8);
        a.movi(4, 8);
        a.padd(6, 0, 4);
        a.pwrite(9, 6, 8);
        a.movi(4, 32);
        a.padd(6, 0, 4);
        a.movi(4, 4 * w);
        a.pwrite(4, 6, 8);
        for j in 0..4 {
            a.movi(4, j * w);
            a.padd(6, 2, 4);
            a.movi(4, 42 + j);
            a.pwrite(4, 6, w as u64);
        }
        a.mov(2, 8);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend(modules.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run =
            |index, end| execute_words(&image.bytes, image.code_size as usize, index, end, stop);
        let w = w as u64;
        assert_eq!(run(0, 3 * w), Ok(43));
        assert_eq!(run(1, 3 * w), Ok(44));
        for (index, end) in [(1, 2 * w), (2, 3 * w), (u64::MAX, 3 * w), (1 << 62, 3 * w)] {
            assert!(run(index, end).is_err(), "{name} {index} {end}");
        }
    }
}

#[test]
fn link_rs031_boxvec() {
    let modules = named_objects("boxvec");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, limit) in [
        ("__ankaRecord24vec_bytes", 16),
        ("__ankaRecord24vec_words", 4),
        ("__ankaRecord24vec_ptrs", 2),
        ("__ankaRecord24vec_empty", 0),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        // Preserve a tagged payload for the pointer-element case.
        if limit == 2 {
            a.plocal(6, 4);
            a.pstore(6, 2, 0);
        }
        a.mov(4, 8);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(6, 2);
        a.pload(2, 6, 32);
        // Encode stored capacity and length independently.
        a.pread(0, 6, 8);
        a.movi(4, 16);
        a.padd(6, 6, 4);
        a.pread(4, 6, 8);
        a.movi(8, 100);
        a.mul(0, 0, 8);
        a.add(0, 0, 4);
        if limit != 0 {
            // Write through the transferred base and observe through
            // the original object. A copy or a stale tag fails here.
            if limit == 2 {
                a.pload(2, 2, 0);
            }
            a.movi(4, 37);
            a.pwrite(4, 2, 1);
            a.plocal(6, if limit == 2 { 4 } else { 3 });
            a.pread(4, 6, 1);
            a.add(0, 0, 4);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 16, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1001, 1],
                |s| if s == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend(modules.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |len| execute_words(&image.bytes, image.code_size as usize, len, 0, stop);
        if limit == 0 {
            assert_eq!(run(u64::MAX), Ok(u64::MAX));
        } else {
            assert_eq!(run(limit), Ok(limit * 101 + 37));
            assert_eq!(run(0), Ok(37));
            assert!(run(limit + 1).is_err());
            assert!(run(u64::MAX).is_err());
        }
    }
}

#[test]
fn link_rs031_collection() {
    use super::rs02::{Data, Returns, Scalar, VecLayout};
    use anka::anka64::isa::Cond;
    let linker = ankald_bridge::bootstrap().unwrap();
    // Back the borrow with a separate heap object. In the word case
    // the last copied byte is past the first page of that object.
    for (width, bytes) in [(1, 16), (4, 4100)] {
        let name = "copy_vec";
        let leaf = Data::allocate_vec(
            name,
            &[Some(Scalar::SliceArg(width, width, false))],
            &Returns::Record(24, Scalar::VEC_FIELDS.to_vec()),
            VecLayout::Fixed {
                width,
                align: width,
            },
            true,
        )
        .unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        a.movi(0, anka::anka64::os::SYS_ALLOC_LAYOUT as i32);
        a.movi(1, bytes);
        for r in 2..5 {
            a.movi(r, 0);
        }
        a.movi(5, width as i32);
        a.trap(0);
        a.pmov(2, 0);
        a.plocal(0, 2);
        a.mov(4, 8);
        a.movi(6, bytes - 1);
        a.padd(6, 2, 6);
        a.movi(8, 37);
        a.pwrite(8, 6, 1);
        a.plocal(8, 3);
        a.pstore(6, 8, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(6, 2);
        a.pload(2, 6, 32);
        a.pread(0, 6, 8);
        a.movi(4, 16);
        a.padd(6, 6, 4);
        a.pread(4, 6, 8);
        a.movi(8, 100);
        a.mul(0, 0, 8);
        a.add(0, 0, 4);
        a.cmpi(4, 0);
        a.bcc(Cond::Eq, 9);
        // Mutating the original must leave the last copied byte intact.
        a.plocal(6, 3);
        a.pload(6, 6, 0);
        a.movi(8, 63);
        a.pwrite(8, 6, 1);
        a.movi(4, bytes - 1);
        a.padd(2, 2, 4);
        a.pread(4, 2, 1);
        a.add(0, 0, 4);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1001, 1],
                |s| if s == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &leaf]).unwrap();
        let run = |len, deny| {
            let stack = stack_range(&image.bytes);
            let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
            let (mut c, mut f) =
                machine_with_fabric(&image.bytes, image.code_size as usize, len, 0, f);
            let mut calls = vec![];
            for _ in 0..100000 {
                let pc = c.pc;
                let step = c.step(&mut f);
                if let StepResult::Fault(fault) = step {
                    assert_eq!(fault.reason, FaultReason::ControlFlowViolation, "pc {pc}");
                    return (None, calls);
                }
                assert!(matches!(step, StepResult::Continue));
                if let Some(request) =
                    ankald_bridge::service_collection(&mut c, &mut f, deny && !calls.is_empty())
                {
                    calls.push(request)
                } else {
                    ankald_bridge::service_literal(&mut c, &f)
                }
                if c.pc == stop {
                    assert!(c.return_stack.is_empty());
                    return (Some(c.r[0]), calls);
                }
            }
            panic!("collection copy did not return")
        };
        let request = (bytes as u64, width as u64);
        let n = request.0 / request.1;
        assert_eq!(run(n, false), (Some(n * 101 + 37), vec![request; 2]));
        assert_eq!(run(0, false), (Some(0), vec![request]));
        assert_eq!(run(n + 1, false), (None, vec![request]));
        assert_eq!(run(u64::MAX, false), (None, vec![request]));
        assert_eq!(run(n, true), (None, vec![request; 2]));
    }
}

#[test]
fn link_rs031_fallible() {
    use super::rs02::{AllocOp, Returns, Scalar};
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "reserve_exact";
    let word = Scalar::Int(64, false);
    let leaf = AllocOp::Reserve {
        vec: true,
        erased: false,
        exact: true,
    }
    .emit(
        name,
        &[Some(Scalar::Closure(0, Some(true))), Some(word)],
        &Returns::Scalars(vec![word, word]),
        false,
        true,
    )
    .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.movi(0, anka::anka64::os::SYS_ALLOC_LAYOUT as i32);
    a.movi(1, 16);
    for r in 2..5 {
        a.movi(r, 0)
    }
    a.movi(5, 1);
    a.trap(0);
    a.movi(4, 37);
    a.pwrite(4, 0, 1);
    a.plocal(6, 2);
    a.pstore(0, 6, 32);
    a.movi(4, 16);
    a.pwrite(4, 6, 8);
    a.padd(6, 6, 4);
    a.pwrite(4, 6, 8);
    a.plocal(0, 2);
    a.mov(2, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    let reply = a.here() as u64 * 4;
    a.plocal(6, 2);
    a.pload(2, 6, 32);
    a.pread(0, 6, 8);
    a.pread(1, 2, 1);
    a.movi(4, 16);
    a.padd(6, 6, 4);
    a.pread(4, 6, 8);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &leaf]).unwrap();
    let run = |extra, deny| {
        let stack = stack_range(&image.bytes);
        let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
        let (mut c, mut f) =
            machine_with_fabric(&image.bytes, image.code_size as usize, extra, 0, f);
        let mut calls = vec![];
        let mut result = None;
        for _ in 0..1000 {
            let pc = c.pc;
            let step = c.step(&mut f);
            assert!(matches!(step, StepResult::Continue), "pc {pc} {step:?}");
            if let Some(request) =
                ankald_bridge::service_collection(&mut c, &mut f, deny && !calls.is_empty())
            {
                calls.push(request)
            }
            if c.pc == reply {
                result = Some((c.r[0], c.r[1]))
            }
            if c.pc == stop {
                assert!(c.return_stack.is_empty());
                assert_eq!((c.r[1], c.r[4]), (37, 16));
                return (result.unwrap(), c.r[0], calls);
            }
        }
        panic!("reserve did not return")
    };
    let ok = (1 << 63 | 1, 0);
    let old = (16, 1);
    for n in [17, 4097] {
        assert_eq!(run(n - 16, false), (ok, n, vec![old, (n, 1)]));
        assert_eq!(run(n - 16, true), ((1, n), 16, vec![old, (n, 1)]));
    }
    assert_eq!(
        run(65536 - 16, false),
        ((1, 65536), 16, vec![old, (65536, 1)])
    );
    assert_eq!(run(0, false), (ok, 16, vec![old]));
    assert_eq!(run(u64::MAX, false), ((0, 0), 16, vec![old]));
}

#[test]
fn link_rs031_fallible_map_err() {
    use super::rs02::{AllocOp, Returns, Scalar};
    use anka::anka64::isa::Cond;
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "map_err";
    let word = Scalar::Int(64, false);
    let leaf = AllocOp::MapError
        .emit(
            name,
            &[Some(Scalar::NullableMutView), Some(Scalar::Aggregate(16))],
            &Returns::Record(
                24,
                vec![(0, word), (8, Scalar::ResultView(true)), (16, word)],
            ),
            false,
            true,
        )
        .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.movi(4, 37);
    a.pwrite(4, 2, 1);
    a.mov(4, 8);
    a.mov(5, 9);
    a.cmpi(5, 0);
    a.bcc(Cond::Ne, 3);
    a.movi(2, 0);
    a.movi(3, 0);
    a.plocal(6, 4);
    a.movi(8, 8);
    a.pwrite(8, 6, 8);
    a.padd(10, 6, 8);
    a.movi(8, 4097);
    a.pwrite(8, 10, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(6, 2);
    a.pread(0, 6, 8);
    a.movi(1, 0);
    a.cmpi(0, 0);
    a.bcc(Cond::Ne, 3);
    a.pload(2, 6, 32);
    a.pread(1, 2, 1);
    a.movi(4, 8);
    a.padd(6, 6, 4);
    a.pread(2, 6, 8);
    a.padd(6, 6, 4);
    a.pread(3, 6, 8);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 16, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1001, 1, 1, 1001],
            |s| if s == "main" { 1 } else { 3 },
        )
        .unwrap(),
    )
    .unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &leaf]).unwrap();
    let run = |len, flag| {
        let stack = stack_range(&image.bytes);
        let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
        let (mut c, mut f) =
            machine_with_fabric(&image.bytes, image.code_size as usize, len, flag, f);
        for _ in 0..1000 {
            let pc = c.pc;
            let step = c.step(&mut f);
            if let StepResult::Fault(fault) = step {
                assert_eq!(fault.reason, FaultReason::ControlFlowViolation, "pc {pc}");
                return None;
            }
            assert!(matches!(step, StepResult::Continue));
            if c.pc == stop {
                return Some((c.r[0], c.r[1], c.r[2], c.r[3]));
            }
        }
        panic!("map_err did not return")
    };
    assert_eq!(run(16, 1), Some((0, 37, 16, 16)));
    assert_eq!(run(u64::MAX, 0), Some((1, 0, 8, 4097)));
    assert_eq!(run(17, 1), None);
    assert_eq!(run(0, 2), None);
}

#[test]
fn link_rs031_fallible_replacement() {
    use super::rs02::{AllocOp, Returns, Scalar};
    let linker = ankald_bridge::bootstrap().unwrap();
    for (before, after) in [(16, 16), (16, 4097), (4097, 16)] {
        let name = "replace";
        let w = Some(Scalar::Int(64, false));
        let leaf = AllocOp::Replace {
            shrink: after < before,
        }
        .emit(
            name,
            &[
                Some(Scalar::Zst(1, false)),
                Some(Scalar::Opaque),
                w,
                w,
                w,
                w,
            ],
            &Returns::NullableView(true, 1),
            false,
            true,
        )
        .unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        // Put a complete tagged reference to a separate heap object in the
        // retained prefix. Reloading it after replacement requires its tag.
        for bytes in [1, before] {
            a.movi(0, anka::anka64::os::SYS_ALLOC_LAYOUT as i32);
            a.movi(1, bytes);
            for r in 2..5 {
                a.movi(r, 0)
            }
            a.movi(5, 16);
            a.trap(0);
            if bytes == 1 {
                a.movi(4, 37);
                a.pwrite(4, 0, 1);
                a.pmov(6, 0)
            }
        }
        a.pstore(6, 0, 0);
        a.pmov(2, 0);
        a.plocal(0, 2);
        a.movi(4, 16);
        a.movi(5, before);
        a.movi(6, 16);
        a.movi(7, after);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.pload(4, 0, 0);
        a.pread(6, 4, 1);
        if after > before {
            a.movi(8, after - 1);
            a.padd(0, 0, 8);
            a.pread(8, 0, 1);
            a.add(6, 6, 8)
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1001, 1, 1, 1, 1],
                |s| if s == "main" { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &leaf]).unwrap();
        let stack = stack_range(&image.bytes);
        let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
        let (mut c, mut f) = machine_with_fabric(&image.bytes, image.code_size as usize, 0, 0, f);
        let mut calls = vec![];
        for _ in 0..1000 {
            let pc = c.pc;
            let step = c.step(&mut f);
            assert!(matches!(step, StepResult::Continue), "pc {pc} {step:?}");
            if let Some(request) = ankald_bridge::service_collection(&mut c, &mut f, false) {
                calls.push(request)
            }
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        assert_eq!((c.r[2], c.r[3], c.r[6]), (after as u64, 1, 37));
        assert_eq!(calls, [(1, 16), (before as u64, 16), (after as u64, 16)]);
    }
}

#[test]
fn link_rs031_utf16() {
    use super::rs02::{Returns, Scalar, Utf16Op};
    let linker = ankald_bridge::bootstrap().unwrap();
    let word = Scalar::Int(64, false);
    let units: [u16; 10] = [
        65, 0x7ff, 0x800, 0xd83d, 0xde00, 0xd800, 66, 0xdc00, 0xd800, 0xdbff,
    ];
    for big in [true, false] {
        let it = Some(Scalar::Closure(0, Some(true)));
        let next = Utf16Op::Next { big }
            .emit("next", &[it], &Returns::Scalars(vec![word]), false, true)
            .unwrap();
        let hint = Utf16Op::Hint { shunt: false }
            .emit("hint", &[it], &Returns::Aggregate(24), false, true)
            .unwrap();
        let collect = Utf16Op::Collect {
            big,
            shunt: false,
            strict: false,
            factory: false,
        }
        .emit(
            "collect",
            &[Some(Scalar::OwnedRecord(0))],
            &Returns::Record(24, Scalar::VEC_FIELDS.to_vec()),
            false,
            true,
        )
        .unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(2, 3);
        for u in units {
            a.movi(4, if big { u.swap_bytes() } else { u } as i32);
            a.pwrite(4, 2, 2);
            a.movi(4, 2);
            a.padd(2, 2, 4)
        }
        let setup = |a: &mut Asm64| {
            a.plocal(0, 2);
            a.plocal(2, 3);
            a.pstore(2, 0, 32);
            a.movi(4, 8);
            a.padd(0, 0, 4);
            a.pwrite(8, 0, 8);
            a.padd(0, 0, 4);
            a.movi(4, 0);
            a.pwrite(4, 0, 4)
        };
        setup(&mut a);
        let mut sites = vec![];
        let mut steps = vec![];
        let mut call = |a: &mut Asm64, name| {
            a.movi(10, 0);
            a.movi(11, 0);
            sites.push((name, a.here() as u64 * 4));
            a.call(0);
        };
        for _ in 0..=units.len() {
            a.plocal(0, 4);
            a.plocal(2, 2);
            call(&mut a, "hint");
            a.plocal(2, 4);
            a.pread(4, 2, 8);
            a.movi(6, 16);
            a.padd(2, 2, 6);
            a.pread(6, 2, 8);
            let before = a.here() as u64 * 4;
            a.plocal(0, 2);
            call(&mut a, "next");
            steps.push((before, a.here() as u64 * 4))
        }
        a.movi(8, units.len() as i32);
        setup(&mut a);
        a.plocal(0, 4);
        a.plocal(2, 2);
        call(&mut a, "collect");
        a.plocal(0, 4);
        a.pload(2, 0, 32);
        a.movi(4, 16);
        a.padd(0, 0, 4);
        a.pread(4, 0, 8);
        let expected = String::from_utf16_lossy(&units);
        let mut reads = vec![];
        for _ in expected.as_bytes() {
            a.pread(0, 2, 1);
            reads.push(a.here() as u64 * 4);
            a.movi(6, 1);
            a.padd(2, 2, 6);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 32, 48]).unwrap(),
                "main",
                &sites,
                &[],
                |s| if s == "next" { &[1001] } else { &[1001, 1001] },
                |s| if s == "main" || s == "next" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &next, &hint, &collect]).unwrap();
        let run = |n: u64| {
            let stack = stack_range(&image.bytes);
            let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
            let (mut c, mut f) =
                machine_with_fabric(&image.bytes, image.code_size as usize, n, 0, f);
            let mut reference = char::decode_utf16(units.into_iter().take(n as usize));
            let mut bytes = vec![];
            for _ in 0..20000 {
                let pc = c.pc;
                let step = c.step(&mut f);
                if let StepResult::Fault(fault) = step {
                    assert_eq!(fault.reason, FaultReason::ControlFlowViolation, "pc {pc}");
                    assert!(n > 10, "fault pc {pc}");
                    return;
                }
                assert!(matches!(step, StepResult::Continue));
                if ankald_bridge::service_collection(&mut c, &mut f, false).is_none() {
                    ankald_bridge::service_literal(&mut c, &f)
                }
                for &(before, after) in &steps {
                    if c.pc == before {
                        assert_eq!(
                            (c.r[4] as usize, Some(c.r[6] as usize)),
                            reference.size_hint()
                        )
                    }
                    if c.pc == after {
                        let packed = match reference.next() {
                            None => 2,
                            Some(Ok(ch)) => (ch as u64) << 32,
                            Some(Err(e)) => ((e.unpaired_surrogate() as u64) << 16) | 1,
                        };
                        assert_eq!(c.r[0], packed, "big {big} n {n} pc {pc}");
                    }
                }
                if reads.contains(&c.pc) {
                    bytes.push(c.r[0] as u8)
                }
                if c.pc == stop {
                    assert!(n <= 10);
                    assert_eq!(c.r[4] as usize, expected.len());
                    assert_eq!(bytes, expected.as_bytes());
                    return;
                }
            }
            panic!("utf16 did not return")
        };
        for n in [0, 10, 17, u64::MAX] {
            run(n)
        }
    }
}

#[test]
fn link_rs031_utf16_strict() {
    use super::rs02::{Returns, Scalar, Utf16Op};
    let linker = ankald_bridge::bootstrap().unwrap();
    for shunt in [false, true] {
        let op = Utf16Op::Collect {
            big: false,
            shunt,
            strict: !shunt,
            factory: false,
        };
        let output = Returns::Record(24, Scalar::VEC_FIELDS.to_vec());
        let leaf = op
            .emit(
                "strict",
                &[Some(Scalar::OwnedRecord(0))],
                &output,
                false,
                true,
            )
            .unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(2, 2);
        a.plocal(4, 3);
        a.pstore(4, 2, if shunt { 48 } else { 32 });
        for unit in [65, 0xd811, 66, 0xdc00] {
            a.movi(6, unit);
            a.pwrite(6, 4, 2);
            a.movi(6, 2);
            a.padd(4, 4, 6)
        }
        if shunt {
            a.plocal(4, 5);
            a.pstore(4, 2, 32);
            a.movi(6, 0);
            a.pwrite(6, 4, 4)
        }
        a.movi(6, if shunt { 16 } else { 8 });
        a.padd(4, 2, 6);
        a.pwrite(8, 4, 8);
        a.movi(6, 8);
        a.padd(4, 4, 6);
        a.movi(6, 0);
        a.pwrite(6, 4, 4);
        a.plocal(0, 4);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(0, 4);
        a.pread(8, 0, 8);
        a.movi(4, 16);
        a.padd(2, 0, 4);
        a.pread(9, 2, 8);
        if shunt {
            a.plocal(2, 5);
            a.pread(4, 2, 4);
            a.plocal(2, 2);
            a.movi(6, 16);
            a.padd(2, 2, 6);
            a.pread(6, 2, 8);
        } else {
            a.movi(4, 8);
            a.padd(2, 0, 4);
            a.pread(4, 2, 2)
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[64, 16, 48, 16]).unwrap(),
                "main",
                &[("strict", site)],
                &[],
                |_| &[1001, 1001],
                |s| if s == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &leaf]).unwrap();
        for n in [0, 1, 4] {
            let stack = stack_range(&image.bytes);
            let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
            let (mut c, mut f) =
                machine_with_fabric(&image.bytes, image.code_size as usize, n, 0, f);
            let mut freed = 0;
            for _ in 0..1000 {
                let pc = c.pc;
                let step = c.step(&mut f);
                assert!(matches!(step, StepResult::Continue), "pc {pc} {step:?}");
                if ankald_bridge::service_collection_free(&mut c, &mut f) {
                    freed += 1
                } else if ankald_bridge::service_collection(&mut c, &mut f, false).is_none() {
                    ankald_bridge::service_literal(&mut c, &f)
                }
                if c.pc == stop {
                    break;
                }
            }
            assert_eq!(c.pc, stop);
            if n == 4 && !shunt {
                assert_eq!((c.r[8], c.r[4], freed), (1 << 63, 0xd811, 1))
            } else {
                assert_eq!(freed, 0);
                assert_eq!(c.r[9], n.min(1));
                if shunt && n == 4 {
                    assert_eq!((c.r[4], c.r[6]), (0xd8110001, 1))
                }
            }
        }
    }
}

#[test]
fn link_rs031_utf16_page() {
    use super::rs02::{Returns, Scalar, Utf16Op};
    use anka::anka64::isa::Cond;
    let linker = ankald_bridge::bootstrap().unwrap();
    // 1,366 three-byte scalars put the last character across the page.
    let leaf = Utf16Op::Collect {
        big: false,
        shunt: false,
        strict: false,
        factory: false,
    }
    .emit(
        "collect",
        &[Some(Scalar::OwnedRecord(0))],
        &Returns::Record(24, Scalar::VEC_FIELDS.to_vec()),
        false,
        true,
    )
    .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(2, 2);
    a.plocal(4, 3);
    a.pstore(4, 2, 32);
    a.movi(6, 1366);
    a.movi(8, 8);
    a.padd(0, 2, 8);
    a.pwrite(6, 0, 8);
    a.padd(0, 0, 8);
    a.movi(8, 0);
    a.pwrite(8, 0, 4);
    a.movi(8, 0x800);
    a.movi(9, 2);
    a.movi(12, 1);
    let again = a.here();
    a.pwrite(8, 4, 2);
    a.padd(4, 4, 9);
    a.sub(6, 6, 12);
    a.cmpi(6, 0);
    a.bcc(Cond::Ne, again - a.here());
    a.plocal(0, 4);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(0, 4);
    a.pload(2, 0, 32);
    a.movi(4, 16);
    a.padd(0, 0, 4);
    a.pread(4, 0, 8);
    for (reg, pos) in [(6, 4095), (7, 4096), (8, 4097)] {
        a.movi(12, pos);
        a.padd(0, 2, 12);
        a.pread(reg, 0, 1)
    }
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 2736, 48]).unwrap(),
            "main",
            &[("collect", site)],
            &[],
            |_| &[1001, 1001],
            |s| if s == "main" { 1 } else { 3 },
        )
        .unwrap(),
    )
    .unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &leaf]).unwrap();
    let stack = stack_range(&image.bytes);
    let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
    let (mut c, mut f) = machine_with_fabric(&image.bytes, image.code_size as usize, 0, 0, f);
    let mut calls = vec![];
    for _ in 0..500000 {
        let pc = c.pc;
        let step = c.step(&mut f);
        assert!(matches!(step, StepResult::Continue), "pc {pc} {step:?}");
        if let Some(request) = ankald_bridge::service_collection(&mut c, &mut f, false) {
            calls.push(request)
        } else {
            ankald_bridge::service_literal(&mut c, &f)
        }
        if c.pc == stop {
            break;
        }
    }
    assert_eq!(c.pc, stop);
    assert_eq!(c.r[4], 4098);
    assert_eq!(c.r[6..9], [0xe0, 0xa0, 0x80]);
    // Reserve ceil(1366 / 2) first, then double the capacity on demand.
    assert_eq!(calls, [(683, 1), (1366, 1), (2732, 1), (5464, 1)]);
}

#[test]
fn link_rs031_cstring_map_error() {
    use super::rs02::{CStringOp, Returns, Scalar};
    use anka::anka64::isa::Cond;
    let linker = ankald_bridge::bootstrap().unwrap();
    let emit = |name, op: CStringOp, n| {
        op.emit(
            name,
            &[Some(Scalar::OwnedRecord(0))],
            &Returns::Record(n, vec![]),
            false,
            true,
        )
        .unwrap()
    };
    let validate = emit("validate", CStringOp::Validate, 40);
    let map = emit("map_err", CStringOp::MapError, 32);
    let mut a = Asm64::new();
    a.pframe(0);
    // Allocate exactly input.len() bytes. On Err a new object is
    // required to restore the NUL, even for a one-byte input.
    a.movi(0, anka::anka64::os::SYS_ALLOC_LAYOUT as i32);
    a.mov(1, 8);
    for r in 2..5 {
        a.movi(r, 0)
    }
    a.movi(5, 1);
    a.trap(0);
    a.pmov(4, 0);
    a.mov(6, 8);
    a.movi(12, 8);
    let again = a.here();
    a.pwrite(9, 4, 1);
    a.shr(9, 9, 12);
    a.movi(2, 1);
    a.padd(4, 4, 2);
    a.sub(6, 6, 2);
    a.cmpi(6, 0);
    a.bcc(Cond::Ne, again - a.here());
    a.plocal(2, 2);
    a.pstore(0, 2, 32);
    a.pwrite(8, 2, 8);
    a.movi(4, 16);
    a.padd(4, 2, 4);
    a.pwrite(8, 4, 8);
    a.plocal(0, 3);
    let first = a.here() as u64 * 4;
    a.call(0);
    a.plocal(0, 4);
    a.plocal(2, 3);
    a.movi(10, 0);
    a.movi(11, 0);
    let second = a.here() as u64 * 4;
    a.call(0);
    a.plocal(0, 4);
    a.pload(2, 0, 32);
    a.pread(8, 0, 8);
    a.movi(4, 8);
    a.padd(0, 0, 4);
    a.pread(6, 0, 8);
    a.padd(0, 0, 4);
    a.pread(7, 0, 8);
    a.padd(0, 0, 4);
    a.pread(9, 0, 8);
    a.cmpi(9, 2);
    a.bcc(Cond::Ne, 2);
    a.mov(6, 7);
    a.padd(4, 2, 6);
    a.movi(0, 0);
    a.movi(1, 8);
    a.movi(12, -1);
    let gather = a.here();
    a.padd(4, 4, 12);
    a.pread(10, 4, 1);
    a.shl(0, 0, 1);
    a.or(0, 0, 10);
    a.add(6, 6, 12);
    a.cmpi(6, 0);
    a.bcc(Cond::Ne, gather - a.here());
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 64, 48]).unwrap(),
            "main",
            &[("validate", first), ("map_err", second)],
            &[],
            |_| &[1001, 1001],
            |s| if s == "main" { 1 } else { 3 },
        )
        .unwrap(),
    )
    .unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &validate, &map]).unwrap();
    let run = |bytes: &[u8]| {
        let mut buf = [0u8; 8];
        buf[..bytes.len()].copy_from_slice(bytes);
        let bits = u64::from_le_bytes(buf);
        let len = bytes.len() as u64;
        let stack = stack_range(&image.bytes);
        let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
        let (mut c, mut f) =
            machine_with_fabric(&image.bytes, image.code_size as usize, len, bits, f);
        let mut requests = vec![];
        for _ in 0..5000 {
            let pc = c.pc;
            let step = c.step(&mut f);
            assert!(
                matches!(step, StepResult::Continue),
                "pc {pc} {bytes:?} {step:?}"
            );
            if let Some(req) = ankald_bridge::service_collection(&mut c, &mut f, false) {
                requests.push(req)
            }
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        assert_eq!(c.r[0], bits, "{bytes:?}");
        match std::str::from_utf8(bytes) {
            Ok(_) => {
                assert_eq!((c.r[8], c.r[7], c.r[9]), (len, len, 2));
                assert_eq!(requests, [(len, 1)])
            }
            Err(e) => {
                let tag = e.error_len().map_or(0, |n| 1 | (n as u64) << 8);
                assert_eq!((c.r[7], c.r[9]), (e.valid_up_to() as u64, tag), "{bytes:?}");
                assert_eq!(requests, [(len, 1), (len + 1, 1)])
            }
        }
    };
    for lead in 1..=255 {
        run(&[lead])
    }
    for bytes in [
        b"abc".as_slice(),
        "é中".as_bytes(),
        "🦀".as_bytes(),
        &[0xc0, 0x80],
        &[0xe0, 0x9f, 0x80],
        &[0xed, 0xa0, 0x80],
        &[0xf4, 0x90, 0x80, 0x80],
        &[0xf4, 0x8f, 0xbf, 0xbf],
        &[65, 0xf0, 0x90, 0x80, 66],
        &[65, 0xf0, 0x90, 0x80],
        &[0xdf, 0x80, 0xf0, 0x80],
    ] {
        run(bytes)
    }
}

#[test]
fn link_rs031_cstring_sentinel_and_lossy() {
    use super::rs02::{CStringOp, Returns, Scalar};
    use anka::anka64::isa::Cond;
    let linker = ankald_bridge::bootstrap().unwrap();
    for checked in [false, true] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(2, 2);
        a.mov(6, 8);
        a.movi(12, 1);
        let again = a.here();
        a.pwrite(9, 2, 1);
        a.padd(2, 2, 12);
        a.sub(6, 6, 12);
        if checked {
            a.movi(4, 8);
            a.shr(9, 9, 4)
        }
        a.cmpi(6, 0);
        a.bcc(Cond::Ne, again - a.here());
        a.plocal(0, 4);
        let (op, arg, n, params) = if checked {
            a.plocal(4, 2);
            a.plocal(2, 3);
            a.pstore(4, 2, 32);
            a.pwrite(8, 2, 8);
            a.movi(4, 16);
            a.padd(4, 2, 4);
            a.pwrite(8, 4, 8);
            (
                CStringOp::Checked,
                Scalar::OwnedRecord(0),
                40,
                &[1001, 1001][..],
            )
        } else {
            a.pwrite(6, 2, 1);
            a.plocal(2, 2);
            a.add(4, 8, 12);
            (
                CStringOp::LossyBorrow,
                Scalar::SliceArg(1, 1, false),
                24,
                &[1001, 1001, 1][..],
            )
        };
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(0, 4);
        a.pread(8, 0, 8);
        a.pload(2, 0, if checked { 48 } else { 32 });
        a.movi(4, if checked { 8 } else { 16 });
        a.padd(4, 0, 4);
        a.pread(9, 4, 8);
        if !checked {
            a.padd(2, 2, 9);
            a.movi(12, -1);
            for r in 5..8 {
                a.padd(2, 2, 12);
                a.pread(r, 2, 1)
            }
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[1376, 48, 64]).unwrap(),
                "main",
                &[("convert", site)],
                &[],
                |_| params,
                |s| if s == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let leaf = op
            .emit(
                "convert",
                &[Some(arg)],
                &Returns::Record(n, vec![]),
                false,
                true,
            )
            .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &leaf]).unwrap();
        let run = |len, bits| {
            let stack = stack_range(&image.bytes);
            let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
            let (mut c, mut f) =
                machine_with_fabric(&image.bytes, image.code_size as usize, len, bits, f);
            let mut requests = vec![];
            for _ in 0..500000 {
                let pc = c.pc;
                let step = c.step(&mut f);
                assert!(matches!(step, StepResult::Continue), "pc {pc} {step:?}");
                if let Some(req) = ankald_bridge::service_collection(&mut c, &mut f, false) {
                    requests.push(req)
                }
                if c.pc == stop {
                    break;
                }
            }
            assert_eq!(c.pc, stop);
            if !checked && bits == 255 {
                assert_eq!(requests, [(1366, 1), (2732, 1), (5464, 1)]);
                assert_eq!(&c.r[5..8], &[0xbd, 0xbf, 0xef]);
            } else {
                assert!(requests.is_empty())
            }
            (c.r[8], c.r[9])
        };
        if checked {
            assert_eq!(run(3, 0x6261), (2, 0));
            assert_eq!(run(3, 0x620061), (0, 1));
            assert_eq!(run(2, 0x6261), (1, 0));
        } else {
            assert_eq!(run(3, 65), (1 << 63, 3));
            assert_eq!(run(1366, 255), (5464, 4098));
        }
    }
}
#[test]
fn link_rs031_cstring_table() {
    use super::rs02::{Returns, Scalar, emit_error_source};
    let p = Some(Scalar::OwnedRecord(0));
    let methods = (0..7)
        .map(|i| (format!("method{i}"), vec![p], Returns::OptionalError))
        .collect::<Vec<_>>();
    let source = emit_error_source("source", &methods).unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.movi(2, 16);
    a.padd(2, 0, 2);
    a.movi(4, 77);
    a.pwrite(4, 2, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.pread(8, 0, 8);
    a.pload(4, 2, 64);
    a.pload(6, 4, 32);
    a.pload(2, 2, 80);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48]).unwrap(),
            "main",
            &[("source", site)],
            &[],
            |_| &[1001],
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut modules = vec![main, source];
    for (name, args, r) in &methods {
        modules.push(
            super::rs02::CStringOp::NoSource
                .emit(name, args, r, false, true)
                .unwrap(),
        )
    }
    let image = ankald_bridge::link_modules(
        &linker,
        &modules.iter().map(Vec::as_slice).collect::<Vec<_>>(),
    )
    .unwrap();
    let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
    for _ in 0..200 {
        assert!(matches!(c.step(&mut f), StepResult::Continue));
        ankald_bridge::service_literal(&mut c, &f);
        if c.pc == stop {
            break;
        }
    }
    assert_eq!(c.pc, stop);
    assert_eq!(c.r[8], 77);
}

#[test]
fn link_rs031_cstring_error_bytes() {
    use super::rs02::{CStringOp, Returns, Scalar};
    let linker = ankald_bridge::bootstrap().unwrap();
    let arg = [Some(Scalar::OwnedRecord(0))];
    let borrow = CStringOp::NulBytes
        .emit(
            "borrow",
            &arg,
            &Returns::Slice(1, false, Some(1)),
            false,
            true,
        )
        .unwrap();
    let recover = CStringOp::RecoverNul
        .emit(
            "recover",
            &arg,
            &Returns::Record(24, Scalar::VEC_FIELDS.to_vec()),
            false,
            true,
        )
        .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    // Missing terminator. The error kind occupies two words before the Vec.
    a.plocal(0, 2);
    a.movi(4, 1);
    a.pwrite(4, 0, 8);
    a.plocal(2, 3);
    a.movi(4, 0x4241);
    a.pwrite(4, 2, 2);
    a.pstore(2, 0, 48);
    for off in [16, 32] {
        a.movi(4, off);
        a.padd(4, 0, 4);
        a.movi(6, 2);
        a.pwrite(6, 4, 8)
    }
    let first = a.here() as u64 * 4;
    a.call(0);
    a.pread(8, 0, 2);
    a.plocal(4, 3);
    a.movi(6, 8);
    a.padd(4, 4, 6);
    a.pwrite(8, 4, 2);
    a.movi(6, 2);
    a.padd(4, 4, 6);
    a.pwrite(2, 4, 2);
    a.plocal(0, 4);
    a.plocal(2, 2);
    a.movi(10, 0);
    a.movi(11, 0);
    let second = a.here() as u64 * 4;
    a.call(0);
    a.plocal(0, 4);
    a.pload(2, 0, 32);
    a.pread(8, 2, 2);
    a.pread(9, 0, 8);
    a.movi(6, 16);
    a.padd(4, 0, 6);
    a.pread(7, 4, 8);
    a.plocal(4, 3);
    a.movi(6, 8);
    a.padd(4, 4, 6);
    a.pread(6, 4, 4);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[64, 16, 48]).unwrap(),
            "main",
            &[("borrow", first), ("recover", second)],
            &[],
            |s| {
                if s == "borrow" {
                    &[1001]
                } else {
                    &[1001, 1001]
                }
            },
            |s| match s {
                "main" => 1,
                "borrow" => 1001,
                _ => 3,
            },
        )
        .unwrap(),
    )
    .unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &borrow, &recover]).unwrap();
    let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
    for _ in 0..300 {
        assert!(matches!(c.step(&mut f), StepResult::Continue));
        if c.pc == stop {
            break;
        }
    }
    assert_eq!(c.pc, stop);
    assert_eq!(&c.r[6..10], &[0x00024241, 2, 0x4241, 2]);
}

#[test]
fn link_rs031_never_short_circuit() {
    use super::rs02::{Returns, Scalar, Utf16Op};
    let linker = ankald_bridge::bootstrap().unwrap();
    let p = Some(Scalar::Closure(0, Some(true)));
    let capture = |name| {
        Utf16Op::Capture
            .emit(name, &[p], &Returns::Thin(0), false, true)
            .unwrap()
    };
    let push = |name, captured| {
        Utf16Op::PushChar { captured }
            .emit(
                name,
                &[p, Some(Scalar::Int(32, false))],
                &Returns::Scalars(vec![]),
                false,
                true,
            )
            .unwrap()
    };
    let modules = [
        capture("each"),
        capture("wrap"),
        push("wrapped", true),
        push("each_body", true),
        push("extend", true),
        push("push_char", false),
    ];
    let mut a = Asm64::new();
    a.pframe(0);
    // Save the test scalar before any calls. Start one byte below a page.
    a.plocal(2, 4);
    a.pwrite(8, 2, 4);
    a.movi(0, anka::anka64::os::SYS_ALLOC_LAYOUT as i32);
    a.movi(1, 4096);
    for r in 2..5 {
        a.movi(r, 0)
    }
    a.movi(5, 1);
    a.trap(0);
    a.plocal(2, 2);
    a.pstore(0, 2, 32);
    a.movi(4, 4096);
    a.pwrite(4, 2, 8);
    a.movi(4, 16);
    a.padd(2, 2, 4);
    a.movi(4, 4095);
    a.pwrite(4, 2, 8);
    a.movi(4, 4094);
    a.padd(0, 0, 4);
    a.movi(4, 65);
    a.pwrite(4, 0, 1);
    let mut calls = vec![];
    let mut call = |a: &mut Asm64, name| {
        a.movi(10, 0);
        a.movi(11, 0);
        calls.push((name, a.here() as u64 * 4));
        a.call(0)
    };
    a.plocal(0, 2);
    call(&mut a, "each");
    call(&mut a, "wrap");
    // Only materializing the receiver for FnMut adds a tagged cell.
    a.plocal(2, 3);
    a.pstore(0, 2, 16);
    for (name, ch) in [
        ("wrapped", None),
        ("each_body", Some(0x80)),
        ("extend", Some(0x800)),
        ("push_char", Some(90)),
    ] {
        a.plocal(0, if name == "push_char" { 2 } else { 3 });
        if let Some(ch) = ch {
            a.movi(2, ch)
        } else {
            a.plocal(4, 4);
            a.pread(2, 4, 4)
        }
        call(&mut a, name);
    }
    a.plocal(0, 2);
    a.pload(2, 0, 32);
    a.pread(8, 0, 8);
    a.movi(4, 16);
    a.padd(0, 0, 4);
    a.pread(9, 0, 8);
    for (r, at, n) in [(4, 4094, 1), (5, 4095, 1), (6, 4096, 8), (7, 4104, 1)] {
        a.movi(12, at);
        a.padd(0, 2, 12);
        a.pread(r, 0, n)
    }
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 32, 16]).unwrap(),
            "main",
            &calls,
            &[],
            |s| {
                if matches!(s, "each" | "wrap") {
                    &[1001]
                } else {
                    &[1001, 1]
                }
            },
            |s| match s {
                "main" => 1,
                "each" | "wrap" => 1001,
                _ => 3,
            },
        )
        .unwrap(),
    )
    .unwrap();
    let mut objects = vec![main.as_slice()];
    objects.extend(modules.iter().map(Vec::as_slice));
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    for ch in [0x1f980, 0x10ffff, 0xd800, 0xdfff, 0x110000] {
        let stack = stack_range(&image.bytes);
        let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
        let (mut c, mut f) = machine_with_fabric(&image.bytes, image.code_size as usize, ch, 0, f);
        let mut requests = vec![];
        let mut faulted = false;
        for _ in 0..3000 {
            let step = c.step(&mut f);
            if let StepResult::Fault(fault) = step {
                assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                faulted = true;
                break;
            }
            assert!(matches!(step, StepResult::Continue));
            if let Some(req) = ankald_bridge::service_collection(&mut c, &mut f, false) {
                requests.push(req)
            }
            if c.pc == stop {
                break;
            }
        }
        if let Some(scalar) = char::from_u32(ch as u32) {
            let expected = format!("{scalar}\u{80}\u{800}Z");
            let bytes = expected.as_bytes();
            assert_eq!(c.pc, stop);
            assert_eq!(requests, [(4096, 1), (8192, 1)]);
            assert_eq!(
                &c.r[4..10],
                &[
                    65,
                    bytes[0] as u64,
                    u64::from_le_bytes(bytes[1..9].try_into().unwrap()),
                    90,
                    8192,
                    4105
                ]
            );
        } else {
            assert!(faulted);
            assert_ne!(c.pc, stop);
            assert_eq!(requests, [(4096, 1)]);
        }
    }
}

#[test]
fn link_rs031_unique_bytes() {
    use super::rs02::{AllocOp, Returns, Scalar};
    use anka::anka64::isa::Cond;
    let linker = ankald_bridge::bootstrap().unwrap();
    // Thin, wide, metadata-dropping cast, track_caller conversion and ZST.
    for (wide, keep, hidden, empty) in [
        (true, false, false, false),
        (true, true, false, false),
        (false, false, false, false),
        (false, false, true, false),
        (false, false, false, true),
    ] {
        let mut params = vec![Some(Scalar::Opaque)];
        if wide {
            params.push(Some(Scalar::Int(64, false)))
        }
        if empty {
            params.clear()
        }
        let ret = if keep {
            Returns::Scalars(vec![Scalar::Opaque, Scalar::Int(64, false)])
        } else {
            Returns::Thin(0)
        };
        let op = if empty {
            AllocOp::DanglingBytes
        } else {
            AllocOp::UniqueBytes
        };
        let leaf = op.emit("convert", &params, &ret, hidden, true).unwrap();
        let name = "convert";
        let mut a = Asm64::new();
        a.pframe(0);
        // R8 selects an interior pointer, one-past, null or an untagged word.
        // Save the requested read flag across the call.
        a.plocal(4, 3);
        a.pwrite(9, 4, 8);
        if !empty {
            a.plocal(0, 2);
            a.movi(4, 15);
            a.padd(4, 0, 4);
            a.movi(6, 0x5a);
            a.pwrite(6, 4, 1);
            a.cmpi(8, 0);
            a.bcc(Cond::Ge, 4);
            a.movi(0, 0);
            a.movi(1, 0);
            a.bcc(Cond::Al, 2);
            a.padd(0, 0, 8);
            a.cmpi(8, -2);
            a.bcc(Cond::Ne, 2);
            a.movi(0, 1);
            if wide {
                a.movi(2, 4097)
            }
            if hidden {
                a.plocal(2, 4)
            }
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        // A zero displacement authenticates a live non-null result, including
        // a one-past token. Metadata must not widen the original local.
        a.movi(12, 0);
        a.padd(0, 0, 12);
        if keep {
            a.mov(6, 2)
        }
        a.plocal(4, 3);
        a.pread(8, 4, 8);
        a.cmpi(8, 0);
        a.bcc(Cond::Eq, 2);
        let access = a.here() as u64 * 4;
        a.pread(9, 0, 1);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let tags: &[u64] = if empty {
            &[]
        } else if hidden {
            &[1001, 1001]
        } else if wide {
            &[1001, 1]
        } else {
            &[1001]
        };
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16, 16, 32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |s| if s == "main" { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &leaf]).unwrap();
        let run = |offset, read| {
            let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, offset, read);
            for _ in 0..200 {
                let pc = c.pc;
                match c.step(&mut f) {
                    StepResult::Continue => ankald_bridge::service_literal(&mut c, &f),
                    StepResult::Fault(_) => return Some(pc),
                    step => panic!("{step:?}"),
                }
                if c.pc == stop {
                    if read == 1 {
                        assert_eq!(c.r[9], 0x5a)
                    }
                    if keep {
                        assert_eq!(c.r[6], 4097)
                    }
                    return None;
                }
            }
            panic!("Unique operation did not return")
        };
        if !empty {
            assert_eq!(run(15, 1), None);
            for bad in [u64::MAX, u64::MAX - 1] {
                assert!(run(bad, 0).is_some_and(|pc| pc == site || pc > stop))
            }
        }
        assert_eq!(run(16, 0), None);
        assert_eq!(run(16, 1), Some(access));
    }
}

#[test]
fn link_rs031_byte_buffer_lifecycle() {
    use super::rs02::{AllocOp, ByteOp, Returns, Scalar};
    let linker = ankald_bridge::bootstrap().unwrap();
    let r = Some(Scalar::Closure(0, Some(true)));
    let unit = Returns::Scalars(vec![]);
    let byte = Scalar::Int(8, false);
    let emit = |name, op, args: &[Option<Scalar>], ret: &Returns| {
        AllocOp::Bytes(op)
            .emit(name, args, ret, false, true)
            .unwrap()
    };
    let leaves = [
        emit(
            "append",
            ByteOp::Append,
            &[r, Some(Scalar::SliceArg(1, 1, false))],
            &unit,
        ),
        emit("push", ByteOp::PushMut, &[r, Some(byte)], &Returns::Thin(1)),
        emit(
            "pop",
            ByteOp::Pop,
            &[r],
            &Returns::Scalars(vec![byte, byte]),
        ),
        emit(
            "shrink",
            ByteOp::Shrink {
                vec: true,
                erased: false,
            },
            &[r],
            &unit,
        ),
        emit(
            "box_bytes",
            ByteOp::Boxed,
            &[Some(Scalar::OwnedRecord(0))],
            &Returns::Scalars(vec![Scalar::Opaque, Scalar::Int(64, false)]),
        ),
        emit("release", ByteOp::DropBox, &[r], &unit),
    ];
    let mut a = Asm64::new();
    a.pframe(0);
    // One byte free. Three more bytes force a replacement across 4 KiB.
    a.movi(0, anka::anka64::os::SYS_ALLOC_LAYOUT as i32);
    a.movi(1, 4096);
    for r in 2..5 {
        a.movi(r, 0)
    }
    a.movi(5, 1);
    a.trap(0);
    a.plocal(2, 2);
    a.pstore(0, 2, 32);
    a.movi(4, 4096);
    a.pwrite(4, 2, 8);
    a.movi(4, 16);
    a.padd(2, 2, 4);
    a.movi(4, 4095);
    a.pwrite(4, 2, 8);
    a.movi(4, 4094);
    a.padd(0, 0, 4);
    a.movi(4, 65);
    a.pwrite(4, 0, 1);
    a.plocal(2, 3);
    a.movi(4, 0x4342);
    a.pwrite(4, 2, 2);
    a.movi(4, 2);
    a.padd(4, 2, 4);
    a.movi(6, 68);
    a.pwrite(6, 4, 1);
    let mut calls = vec![];
    let mut call = |a: &mut Asm64, name| {
        a.movi(10, 0);
        a.movi(11, 0);
        calls.push((name, a.here() as u64 * 4));
        a.call(0)
    };
    a.plocal(0, 2);
    a.movi(4, 3);
    call(&mut a, "append");
    a.plocal(0, 2);
    a.movi(2, 69);
    call(&mut a, "push");
    // Mutate the byte through the reference returned by push_mut.
    a.movi(4, 70);
    a.pwrite(4, 0, 1);
    a.plocal(0, 2);
    call(&mut a, "pop");
    a.plocal(4, 3);
    a.pwrite(0, 4, 1);
    a.movi(6, 1);
    a.padd(4, 4, 6);
    a.pwrite(1, 4, 1);
    a.plocal(0, 2);
    call(&mut a, "shrink");
    a.plocal(0, 2);
    call(&mut a, "box_bytes");
    a.plocal(4, 4);
    a.pstore(0, 4, 16);
    a.movi(6, 8);
    a.padd(4, 4, 6);
    a.pwrite(2, 4, 8);
    // Save the returned length and the four bytes spanning the boundary.
    a.plocal(4, 3);
    a.movi(6, 8);
    a.padd(4, 4, 6);
    a.pwrite(2, 4, 8);
    for i in 0..4 {
        a.movi(6, 4094 + i);
        a.padd(2, 0, 6);
        a.pread(8, 2, 1);
        a.plocal(4, 3);
        a.movi(6, 4 + i);
        a.padd(4, 4, 6);
        a.pwrite(8, 4, 1)
    }
    a.plocal(0, 4);
    call(&mut a, "release");
    a.plocal(4, 3);
    a.pread(6, 4, 2);
    a.movi(8, 4);
    a.padd(4, 4, 8);
    a.pread(7, 4, 4);
    a.padd(4, 4, 8);
    a.pread(9, 4, 8);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 16, 32]).unwrap(),
            "main",
            &calls,
            &[],
            |s| match s {
                "append" => &[1001, 1001, 1],
                "push" => &[1001, 1],
                _ => &[1001],
            },
            |s| match s {
                "main" | "pop" => 1,
                "push" | "box_bytes" => 1001,
                _ => 3,
            },
        )
        .unwrap(),
    )
    .unwrap();
    let mut modules = vec![main.as_slice()];
    modules.extend(leaves.iter().map(Vec::as_slice));
    let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
    for deny in [false, true] {
        let stack = stack_range(&image.bytes);
        let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
        let (mut c, mut f) = machine_with_fabric(&image.bytes, image.code_size as usize, 0, 0, f);
        let mut req = vec![];
        let mut frees = 0;
        let mut faulted = false;
        for _ in 0..3000 {
            let step = c.step(&mut f);
            if let StepResult::Fault(fault) = step {
                assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                faulted = true;
                break;
            }
            assert!(matches!(step, StepResult::Continue));
            if let Some(r) =
                ankald_bridge::service_collection(&mut c, &mut f, deny && !req.is_empty())
            {
                req.push(r)
            }
            if ankald_bridge::service_collection_free(&mut c, &mut f) {
                frees += 1
            }
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(faulted, deny);
        if deny {
            // The service checks that the original heap token is still live.
            assert_eq!(req, [(4096, 1), (8192, 1)]);
            assert_eq!(frees, 0);
        } else {
            assert_eq!(c.pc, stop);
            assert_eq!(req, [(4096, 1), (8192, 1), (4098, 1)]);
            assert_eq!(frees, 1);
            assert_eq!(
                (c.r[6], c.r[7], c.r[9]),
                (0x4601, u32::from_le_bytes(*b"ABCD") as u64, 4098)
            );
        }
    }
}
#[test]
fn link_rs031_rc_tail() {
    use super::rs02::{AllocOp, Returns, Scalar};
    use anka::anka64::isa::Cond;
    let linker = ankald_bridge::bootstrap().unwrap();
    let w = Scalar::Int(64, false);
    let p = Some(Scalar::Opaque);
    let wide = Returns::Scalars(vec![Scalar::Opaque, w]);
    let emit = |op: AllocOp, name, args: &[Option<Scalar>]| {
        op.emit(name, args, &wide, false, true).unwrap()
    };
    let leaves = [
        emit(
            AllocOp::RcCopy,
            "copy",
            &[Some(Scalar::SliceArg(1, 1, false))],
        ),
        emit(
            AllocOp::RcBorrow,
            "borrow",
            &[Some(Scalar::Closure(0, Some(false)))],
        ),
        emit(AllocOp::RcTail, "into_raw", &[p, Some(w)]),
        emit(AllocOp::RcRecover, "from_raw", &[p, Some(w)]),
    ];
    let mut a = Asm64::new();
    a.pframe(0);
    a.movi(0, anka::anka64::os::SYS_ALLOC_LAYOUT as i32);
    a.movi(1, 4096);
    for r in 2..5 {
        a.movi(r, 0)
    }
    a.movi(5, 8);
    a.trap(0);
    a.plocal(4, 2);
    a.pstore(0, 4, 0);
    // Payload offsets 4079 and 4080 land on different heap pages.
    for (pos, b) in [(0, 65), (4079, 66), (4080, 67)] {
        a.movi(4, pos);
        a.padd(4, 0, 4);
        a.movi(6, b);
        a.pwrite(6, 4, 1)
    }
    a.mov(2, 8);
    let mut calls = vec![];
    let mut call = |a: &mut Asm64, name| {
        a.movi(10, 0);
        a.movi(11, 0);
        calls.push((name, a.here() as u64 * 4));
        a.call(0)
    };
    call(&mut a, "copy");
    a.plocal(4, 3);
    a.pstore(0, 4, 16);
    a.movi(6, 8);
    a.padd(4, 4, 6);
    a.pwrite(2, 4, 8);
    // Change the source to verify that the payload is independent.
    a.plocal(4, 2);
    a.pload(0, 4, 0);
    a.movi(4, 90);
    a.pwrite(4, 0, 1);
    a.plocal(0, 3);
    call(&mut a, "borrow");
    a.plocal(4, 4);
    a.pstore(0, 4, 0);
    a.plocal(4, 3);
    a.pload(0, 4, 16);
    a.movi(6, 8);
    a.padd(4, 4, 6);
    a.pread(2, 4, 8);
    call(&mut a, "into_raw");
    // The pinned Wtf8 conversion casts the raw byte tail before recovery.
    call(&mut a, "from_raw");
    a.pread(6, 0, 8);
    a.movi(4, 8);
    a.padd(4, 0, 4);
    a.pread(7, 4, 8);
    a.plocal(4, 4);
    a.pload(4, 4, 0);
    a.cmpi(2, 0);
    let empty = a.here();
    a.bcc(Cond::Eq, 0);
    a.pread(8, 4, 1);
    a.cmpi(2, 4081);
    let short = a.here();
    a.bcc(Cond::Ult, 0);
    a.movi(12, 4079);
    a.padd(4, 4, 12);
    a.pread(9, 4, 1);
    a.movi(12, 4096);
    a.padd(0, 0, 12);
    a.pread(10, 0, 1);
    let end = a.here();
    for (site, cond) in [(empty, Cond::Eq), (short, Cond::Ult)] {
        let mut branch = Asm64::new();
        branch.bcc(cond, end - site);
        a.words_mut()[site as usize] = branch.words_mut()[0];
    }
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16, 32, 16]).unwrap(),
            "main",
            &calls,
            &[],
            |s| if s == "borrow" { &[1001] } else { &[1001, 1] },
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut modules = vec![main.as_slice()];
    modules.extend(leaves.iter().map(Vec::as_slice));
    let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
    for (len, deny) in [
        (0, false),
        (1, false),
        (8, false),
        (4081, false),
        (4097, false),
        (4081, true),
    ] {
        let stack = stack_range(&image.bytes);
        let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
        let (mut c, mut f) = machine_with_fabric(&image.bytes, image.code_size as usize, len, 0, f);
        let mut requests = vec![];
        let mut fault = false;
        for _ in 0..100000 {
            let step = c.step(&mut f);
            if matches!(step, StepResult::Fault(_)) {
                fault = true;
                break;
            }
            assert!(matches!(step, StepResult::Continue));
            if let Some(req) =
                ankald_bridge::service_collection(&mut c, &mut f, deny && !requests.is_empty())
            {
                requests.push(req)
            }
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(fault, deny || len > 4096);
        if len > 4096 {
            assert_eq!(requests, [(4096, 8)]);
            continue;
        }
        assert_eq!(requests, [(4096, 8), ((16 + len).next_multiple_of(8), 8)]);
        if deny {
            continue;
        }
        assert_eq!(c.pc, stop);
        assert_eq!((c.r[2], c.r[6], c.r[7]), (len, 1, 1));
        if len > 0 {
            assert_eq!(c.r[8], 65)
        }
        if len == 4081 {
            assert_eq!((c.r[9], c.r[10]), (66, 67))
        }
    }
}

#[test]
fn link_rs031_drain() {
    use super::rs02::{AllocOp, ByteOp, IterKind, Returns, Scalar};
    let linker = ankald_bridge::bootstrap().unwrap();
    let r = Some(Scalar::Closure(0, Some(true)));
    let w = Scalar::Int(64, false);
    let ret = Returns::Record(
        40,
        vec![
            (0, Scalar::Iter(IterKind::Plain(1))),
            (16, Scalar::Opaque),
            (24, w),
            (32, w),
        ],
    );
    let make = AllocOp::Bytes(ByteOp::Drain)
        .emit("drain", &[r, Some(w), Some(w)], &ret, false, true)
        .unwrap();
    for guard in [false, true] {
        let op = if guard {
            ByteOp::GuardDrop
        } else {
            ByteOp::DrainDrop
        };
        let drop = AllocOp::Bytes(op)
            .emit("finish", &[r], &Returns::Scalars(vec![]), false, true)
            .unwrap();
        let byte = Scalar::Int(8, false);
        let step = AllocOp::Bytes(if guard {
            ByteOp::DrainNext
        } else {
            ByteOp::DrainBack
        })
        .emit(
            "advance",
            &[r],
            &Returns::Scalars(vec![byte, byte]),
            false,
            true,
        )
        .unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        a.movi(0, anka::anka64::os::SYS_ALLOC_LAYOUT as i32);
        a.movi(1, 4112);
        for r in 2..5 {
            a.movi(r, 0)
        }
        a.movi(5, 1);
        a.trap(0);
        // Distinct bytes on both sides of the page boundary.
        for i in 0..16 {
            a.movi(4, 4092 + i);
            a.padd(4, 0, 4);
            a.movi(6, 65 + i);
            a.pwrite(6, 4, 1);
        }
        a.plocal(2, 2);
        a.pstore(0, 2, 32);
        a.movi(4, 4112);
        a.pwrite(4, 2, 8);
        a.movi(4, 16);
        a.padd(4, 2, 4);
        a.movi(6, 4108);
        a.pwrite(6, 4, 8);
        a.plocal(0, 3);
        a.mov(4, 8);
        a.mov(5, 9);
        a.movi(10, 0);
        a.movi(11, 0);
        let make_site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(0, 3);
        a.plocal(2, 2);
        a.movi(4, 16);
        a.padd(4, 2, 4);
        a.pread(6, 4, 8);
        a.movi(4, 8);
        a.padd(4, 0, 4);
        a.pread(7, 4, 8);
        a.pload(2, 0, 48);
        let observe = a.here() as u64 * 4;
        // Consume from opposite ends before direct and guarded drop.
        a.movi(10, 0);
        a.movi(11, 0);
        let advance = a.here() as u64 * 4;
        a.call(0);
        let advanced = a.here() as u64 * 4;
        a.plocal(0, 3);
        if guard {
            a.plocal(2, 4);
            a.pstore(0, 2, 16);
            a.pmov(0, 2);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let drop_site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 2);
        a.pload(0, 2, 32);
        a.pread(7, 2, 8);
        a.movi(4, 16);
        a.padd(4, 2, 4);
        a.pread(6, 4, 8);
        for i in 0..5 {
            a.movi(4, 4092 + i);
            a.padd(4, 0, 4);
            a.pread(8 + i as u8, 4, 1)
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 80, 32]).unwrap(),
                "main",
                &[
                    ("drain", make_site),
                    ("advance", advance),
                    ("finish", drop_site),
                ],
                &[],
                |s| {
                    if s == "drain" {
                        &[1001, 1001, 1, 1]
                    } else {
                        &[1001]
                    }
                },
                |s| {
                    if matches!(s, "main" | "advance") {
                        1
                    } else {
                        3
                    }
                },
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &make, &step, &drop]).unwrap();
        for (start, end) in [
            (4093, 4096),
            (4094, 4094),
            (4108, 4108),
            (4094, 4108),
            (0, 4108),
            (5, 4),
            (0, 4109),
        ] {
            let stack = stack_range(&image.bytes);
            let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
            let (mut c, mut f) =
                machine_with_fabric(&image.bytes, image.code_size as usize, start, end, f);
            let mut requests = vec![];
            let mut fault = false;
            let mut seen = false;
            for _ in 0..2000 {
                let step = c.step(&mut f);
                if matches!(step, StepResult::Fault(_)) {
                    fault = true;
                    break;
                }
                assert!(matches!(step, StepResult::Continue));
                if let Some(req) = ankald_bridge::service_collection(&mut c, &mut f, false) {
                    requests.push(req)
                }
                if c.pc == advanced {
                    assert_eq!(c.r[0], u64::from(start < end));
                    if start < end {
                        let pos = if guard { start } else { end - 1 };
                        if pos >= 4092 {
                            assert_eq!(c.r[1], 65 + pos - 4092)
                        }
                    }
                }
                if c.pc == observe {
                    seen = true;
                    assert_eq!((c.r[6], c.r[7]), (start, end - start))
                }
                if c.pc == stop {
                    break;
                }
            }
            assert_eq!(requests, [(4112, 1)]);
            let invalid = start > end || end > 4108;
            assert_eq!(fault, invalid, "{start}..{end}, guard {guard}, pc {}", c.pc);
            assert_eq!(seen, !invalid);
            if invalid {
                continue;
            }
            assert_eq!(c.pc, stop);
            let len = 4108 - (end - start);
            assert_eq!((c.r[6], c.r[7]), (len, 4112));
            for i in 4092..4097.min(len) {
                let src = if i < start { i } else { i + (end - start) };
                assert_eq!(c.r[8 + (i - 4092) as usize], 65 + src - 4092)
            }
        }
    }
}

#[test]
fn link_rs031_unicode_case_and_ascii_callback() {
    let linker = ankald_bridge::bootstrap().unwrap();
    use super::rs02::{CStringOp::*, Returns, Scalar};
    for (i, op) in [Lower, Upper, AsciiPrefix].into_iter().enumerate() {
        let mut args = vec![Some(Scalar::SliceArg(1, 1, false))];
        if i == 2 {
            args.push(Some(Scalar::Opaque))
        }
        let mut fields = Scalar::VEC_FIELDS.to_vec();
        if op == AsciiPrefix {
            fields.extend([(24, Scalar::Opaque), (32, Scalar::Int(64, false))]);
        }
        let ret = Returns::Record(if op == AsciiPrefix { 40 } else { 24 }, fields);
        // Only these properties affect the test strings' final sigma context.
        let leaf = op
            .emit_case("case", &args, &ret, |c| {
                (
                    c.is_uppercase() || c.is_lowercase(),
                    matches!(c, '’' | '.' | '\u{301}'),
                )
            })
            .unwrap();
        let obj = AomModule::parse(&leaf).unwrap();
        let s = &obj.symbols[0];
        let name = s.name.as_str();
        let mut a = Asm64::new();
        a.pframe(0);
        let input = ["ΟΣ’Α ΣΣ Σ. ΑΣ\u{301}İİİİ𐐀", "abcßﬃᾀ𐐨", "ABCé"][i];
        let expected = if i == 0 {
            input.to_lowercase()
        } else if i == 1 {
            input.to_uppercase()
        } else {
            "abc".to_owned()
        };
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.plocal(6, 4);
        for (j, b) in input.bytes().enumerate() {
            a.movi(8, j as i32);
            a.padd(8, 2, 8);
            a.movi(12, b as i32);
            a.pwrite(12, 8, 1)
        }
        let target = a.here() as u64 * 4;
        a.pfunc(0);
        a.pmov(6, 4);
        a.movi(4, input.len() as i32);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(0, 2);
        a.pload(2, 0, if i == 2 { 48 } else { 32 });
        a.movi(4, 16);
        a.padd(4, 0, 4);
        a.pread(6, 4, 8);
        a.movi(7, 0);
        for (j, b) in expected.bytes().enumerate() {
            a.movi(8, j as i32);
            a.padd(8, 2, 8);
            a.pread(8, 8, 1);
            a.cmpi(8, b as i32);
            a.bcc(anka::anka64::isa::Cond::Eq, 2);
            a.movi(7, j as i32 + 1)
        }
        if op == AsciiPrefix {
            a.pload(8, 0, 64);
            a.pread(8, 8, 2);
            a.movi(10, 32);
            a.padd(10, 0, 10);
            a.pread(10, 10, 8);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let obj = super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[96, 96, 96, 96, 96]).unwrap(),
            "main",
            &[("callback", target), (name, site)],
            &[],
            |v| {
                if v == "callback" {
                    &[1001]
                } else if i == 2 {
                    &[1001, 1001, 1, 1001]
                } else {
                    &s.parameter_types
                }
            },
            |v| if v != name { 1 } else { s.return_type },
        )
        .unwrap();
        let main = if i == 2 {
            super::rs02::ascii_caller(obj, name)
        } else {
            super::rs02::tc144(obj)
        }
        .unwrap();
        let mut b = Asm64::new();
        b.pframe(0);
        b.pread(2, 0, 1);
        b.movi(3, 32);
        b.add(0, 2, 3);
        b.punframe();
        b.ret();
        let cb = super::rs02::tc144(
            super::typed_calls(
                &b.to_bytes(),
                &Frame::independent(),
                "callback",
                &[],
                &[1001],
                |_| &[],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &leaf, &cb]).unwrap();
        let stack = stack_range(&image.bytes);
        let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
        let (mut c, mut f) = machine_with_fabric(&image.bytes, image.code_size as usize, 0, 0, f);
        let mut req = vec![];
        for _ in 0..30000 {
            let pc = c.pc;
            let step = c.step(&mut f);
            assert!(matches!(step, StepResult::Continue), "pc {pc} {step:?}");
            if ankald_bridge::service_collection_free(&mut c, &mut f) {
            } else if let Some(r) = ankald_bridge::service_collection(&mut c, &mut f, false) {
                req.push(r)
            } else {
                ankald_bridge::service_literal(&mut c, &f);
            }
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        assert_eq!(c.r[6], expected.len() as u64);
        assert_eq!(c.r[7], 0);
        if op == AsciiPrefix {
            assert_eq!(c.r[10], 2);
            assert_eq!(c.r[8], u16::from_le_bytes([0xc3, 0xa9]) as u64);
        }
    }
}

#[test]
fn link_rs031_inlined_write() {
    use super::rs02::{Data, Returns, Scalar, attach_test, inlined_write, tc144};
    let linker = ankald_bridge::bootstrap().unwrap();
    let leaf = inlined_write(
        "write",
        &[
            Some(Scalar::DynData(true)),
            Some(Scalar::VTable),
            Some(Scalar::Template(false)),
            Some(Scalar::Tail),
        ],
        &Returns::Scalars(vec![Scalar::Int(8, false)]),
    )
    .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.plocal(6, 5);
    let w = a.here() as u64 * 4;
    a.pfunc(0);
    a.pstore(4, 2, 32);
    let m = a.here() as u64 * 4;
    a.pfunc(0);
    a.pstore(4, 6, 16);
    a.pstore(0, 6, 0);
    // Count arguments store u16 in the second cell of a null-niche row.
    for (offset, n) in [(32, 42), (64, 9)] {
        a.movi(8, 0);
        a.movi(9, 0);
        a.pstore(8, 6, offset);
        a.movi(8, offset + 16);
        a.padd(8, 6, 8);
        a.movi(12, n);
        a.pwrite(12, 8, 2)
    }
    a.plocal(4, 4);
    for (j, b) in [1, 65, 128, 1, 0, 66, 255, 32, 0, 0, 96, 1, 0, 2, 0, 0, 0, 0]
        .iter()
        .enumerate()
    {
        a.movi(8, j as i32);
        a.padd(8, 4, 8);
        a.movi(12, *b);
        a.pwrite(12, 8, 1)
    }
    a.plocal(10, 6);
    a.movi(8, 0);
    a.pwrite(8, 10, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(2, 2);
    a.pread(6, 2, 8);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let sig = |v: &str| -> &'static [u64] {
        match v {
            "write" => &[1001, 1001, 1001, 1001, 1],
            "str" => &[1001, 1001, 1],
            _ => &[1001, 1001],
        }
    };
    let main = attach_test(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16, 48, 32, 96, 16]).unwrap(),
            "main",
            &[("str", w), ("fmt", m), ("write", site)],
            &[],
            sig,
            |_| 1,
        )
        .unwrap(),
        &Data::default(),
        &[],
        Some(&std::collections::BTreeMap::from([(site, 6)])),
        None,
    )
    .unwrap();
    let callback = |name: &str| {
        let mut b = Asm64::new();
        b.pframe(0);
        b.pread(6, 0, 8);
        if name == "str" {
            b.pread(8, 2, 1)
        } else {
            b.movi(8, 16);
            b.padd(8, 2, 8);
            b.pread(8, 8, 8)
        }
        b.add(6, 6, 8);
        b.pwrite(6, 0, 8);
        b.movi(0, 0);
        b.punframe();
        b.ret();
        tc144(
            super::typed_calls(
                &b.to_bytes(),
                &Frame::independent(),
                name,
                &[],
                sig(name),
                |_| &[],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap()
    };
    let image =
        ankald_bridge::link_modules(&linker, &[&main, &leaf, &callback("str"), &callback("fmt")])
            .unwrap();
    let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
    for _ in 0..2000 {
        let pc = c.pc;
        let r = c.step(&mut f);
        assert!(matches!(r, StepResult::Continue), "pc {pc} {r:?}");
        if c.pc == stop {
            break;
        }
    }
    assert_eq!(c.pc, stop);
    assert_eq!(c.r[0], 0);
    assert_eq!(c.r[6], 65 + 66 + 0x60000020 + (42 << 32) + (9 << 48));
}

#[test]
fn link_rs031_box_str_empty_anchor() {
    use super::rs02::{CStringOp, Returns, Scalar, tc144};
    let p = Some(Scalar::Opaque);
    let methods = (0..8)
        .map(|i| (format!("method{i}"), vec![p], Returns::Scalars(vec![])))
        .collect::<Vec<_>>();
    let leaf = CStringOp::BoxStr
        .emit_error_table("box_str", &methods, &[Some(Scalar::SliceArg(1, 1, false))])
        .unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.movi(2, 0);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    // Authenticate both drop slots and the Display upcast before
    // deliberately reading one byte beyond the empty allocation.
    a.pload(4, 2, 0);
    a.pload(6, 2, 64);
    a.pload(4, 6, 0);
    a.pload(4, 0, 32);
    let bad = a.here() as u64 * 4;
    a.pread(8, 4, 1);
    a.punframe();
    a.ret();
    let main = tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16]).unwrap(),
            "main",
            &[("box_str", site)],
            &[],
            |_| &[1001, 1],
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut modules = vec![main, leaf];
    for (name, args, r) in methods {
        modules.push(
            CStringOp::Provide
                .emit(&name, &args, &r, false, true)
                .unwrap(),
        )
    }
    let image = ankald_bridge::link_modules(
        &linker,
        &modules.iter().map(Vec::as_slice).collect::<Vec<_>>(),
    )
    .unwrap();
    let stack = stack_range(&image.bytes);
    let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
    let (mut c, mut f) = machine_with_fabric(&image.bytes, image.code_size as usize, 0, 0, f);
    for _ in 0..1000 {
        let pc = c.pc;
        let step = c.step(&mut f);
        if matches!(step, StepResult::Fault(_)) {
            assert_eq!(pc, bad);
            return;
        }
        assert!(matches!(step, StepResult::Continue));
        if ankald_bridge::service_collection(&mut c, &mut f, false).is_none() {
            ankald_bridge::service_literal(&mut c, &f)
        }
    }
    panic!("empty buffer allowed a byte read")
}

#[test]
fn link_rs031_string_decoders() {
    let linker = ankald_bridge::bootstrap().unwrap();
    use super::rs02::{CStringOp, Returns, Scalar, Utf16Op};
    let ret = Returns::Record(24, Scalar::VEC_FIELDS.to_vec());
    // Native, big-endian and little-endian UTF-16, then malformed
    // UTF-8 in borrowed and owned storage. End with an odd byte count
    // and an unpaired surrogate on both strict and lossy paths.
    for i in 0..12 {
        let be = matches!(i, 1 | 5);
        let native = matches!(i, 0 | 4);
        let width = if native { 2 } else { 1 };
        let arg = Some(Scalar::SliceArg(width, width, false));
        let name = "decode";
        let leaf = match i {
            3 => CStringOp::LossyBytes.emit(name, &[arg], &ret, false, true),
            7 => CStringOp::LossyVec.emit(name, &[Some(Scalar::OwnedRecord(0))], &ret, false, true),
            _ => Utf16Op::DecodeSlice {
                big: be,
                strict: i < 3 || matches!(i, 8 | 10),
                bytes: !native,
            }
            .emit(name, &[arg], &ret, false, true),
        }
        .unwrap();
        let obj = AomModule::parse(&leaf).unwrap();
        let s = &obj.symbols[0];
        let mut a = Asm64::new();
        a.pframe(0);
        // Byte-oriented entry points must work at odd addresses.
        let bytes = if matches!(i, 8 | 9) {
            vec![65, 0, 66, 0, 0xff]
        } else if matches!(i, 10 | 11) {
            vec![65, 0, 66, 0, 0, 0xd8]
        } else if i == 3 || i == 7 {
            vec![65u8, 0xff, 0]
        } else {
            [65u16, 0xd83d, 0xde00]
                .iter()
                .flat_map(|u| if be { u.to_be_bytes() } else { u.to_le_bytes() })
                .collect()
        };
        if i == 7 {
            a.movi(0, anka::anka64::os::SYS_ALLOC_LAYOUT as i32);
            a.movi(1, 3);
            for r in 2..5 {
                a.movi(r, 0)
            }
            a.movi(5, 1);
            a.trap(0);
            a.pmov(2, 0)
        } else {
            a.plocal(2, 3)
        }
        a.plocal(0, 2);
        if !native && i != 7 {
            a.movi(4, 1);
            a.padd(2, 2, 4)
        }
        for (j, b) in bytes.iter().enumerate() {
            a.movi(4, j as i32);
            a.padd(4, 2, 4);
            a.movi(6, *b as i32);
            a.pwrite(6, 4, 1)
        }
        a.movi(4, if native { 3 } else { bytes.len() as i32 });
        a.movi(10, 0);
        a.movi(11, 0);
        if i == 7 {
            a.plocal(6, 3);
            a.pstore(2, 6, 32);
            a.pwrite(4, 6, 8);
            a.movi(12, 16);
            a.padd(2, 6, 12);
            a.pwrite(4, 2, 8);
            a.pmov(2, 6)
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(0, 2);
        a.movi(4, 16);
        a.padd(4, 0, 4);
        a.pread(6, 4, 8);
        if matches!(i, 8 | 10) {
            a.pread(7, 0, 8)
        } else {
            a.pload(2, 0, 32);
            a.pread(7, 2, 4);
            a.movi(4, 4);
            a.padd(4, 2, 4);
            a.pread(8, 4, 1);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 48]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &s.parameter_types,
                |v| if v == "main" { 1 } else { s.return_type },
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &leaf]).unwrap();
        let stack = stack_range(&image.bytes);
        let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
        let (mut c, mut f) = machine_with_fabric(&image.bytes, image.code_size as usize, 0, 0, f);

        for _ in 0..30000 {
            let pc = c.pc;
            let step = c.step(&mut f);
            assert!(matches!(step, StepResult::Continue), "pc {pc} {step:?}");
            if !ankald_bridge::service_collection_free(&mut c, &mut f)
                && ankald_bridge::service_collection(&mut c, &mut f, false).is_none()
            {
                ankald_bridge::service_literal(&mut c, &f);
            }
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        if matches!(i, 8 | 10) {
            assert_eq!(c.r[7], 1 << 63);
            continue;
        }
        assert_eq!(
            c.r[6..9],
            if matches!(i, 9 | 11) {
                [5, 0xbfef4241, 0xbd]
            } else if i == 3 || i == 7 {
                [5, 0xbdbfef41, 0]
            } else {
                [5, 0x989ff041, 128]
            }
        );
    }
}

#[test]
fn link_rs031_arraycopy() {
    let modules = named_objects("arraycopy");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, n) in [("copy2", 2u64), ("copy4", 4)] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.pwrite(9, 0, 4);
        a.mov(2, 8);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let word = 0xabcd_1234u64;
        for len in [0, n - 1, n, n + 1] {
            let result =
                execute_words(&image.bytes, image.code_size as usize, len, word, stop).unwrap();
            // Only the discriminant is initialized on Err.
            assert_eq!(result & 255, u64::from(len != n));
            if len == n {
                let mask = (1u64 << (8 * n)) - 1;
                assert_eq!((result >> 8) & mask, word & mask);
            }
        }
    }
}

#[test]
fn link_rs031_endpoints() {
    let modules = named_objects("endpoints");
    let linker = ankald_bridge::bootstrap().unwrap();
    for separate in [false, true] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, if separate { 3 } else { 2 });
        a.padd(0, 0, 8);
        a.padd(2, 2, 9);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let name = "signed_delta";
        let main = super::rs02::tc144(
            typed_module(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                &[1001, 1001],
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| execute_words(&image.bytes, image.code_size as usize, x, y, stop);
        if separate {
            let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 1, 3);
            for _ in 0..2048 {
                if let StepResult::Fault(fault) = c.step(&mut f) {
                    assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                    return;
                }
                ankald_bridge::service_literal(&mut c, &f);
                assert_ne!(c.pc, stop, "unrelated positions were accepted");
            }
            panic!("unrelated positions did not fault");
        }
        for (x, y) in [(16u64, 0u64), (2, 13), (16, 16), (0, 16)] {
            assert_eq!(run(x, y), Ok(x.wrapping_sub(y)));
        }
    }
}

#[test]
fn link_rs031_skip_zip() {
    let modules = named_objects("endpoints");
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 4);
    a.plocal(2, 2);
    a.plocal(4, 3);
    a.movi(8, 2);
    a.padd(6, 2, 8);
    a.movi(8, 0xcafe);
    a.pwrite(8, 6, 2);
    a.movi(8, 11);
    a.pwrite(8, 4, 4);
    a.pstore(2, 0, 64);
    a.pstore(4, 0, 80);
    for (off, n) in [(0, 0), (8, 3), (16, 0), (24, 2), (32, 0), (40, 2), (48, 1)] {
        a.movi(12, off);
        a.padd(10, 0, 12);
        a.movi(6, n);
        a.pwrite(6, 10, 8);
    }
    let mut sites = vec![];
    for _ in 0..2 {
        a.plocal(0, 4);
        a.movi(10, 0);
        a.movi(11, 0);
        sites.push(("consume", a.here() as u64 * 4));
        a.call(0);
    }
    a.plocal(2, 3);
    a.pread(4, 2, 4);
    a.movi(12, 4);
    a.padd(6, 2, 12);
    a.pread(5, 6, 4);
    a.plocal(2, 4);
    for (off, r) in [(32, 8), (48, 9)] {
        a.movi(12, off);
        a.padd(6, 2, 12);
        a.pread(r, 6, 8);
    }
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        typed_module(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16, 16, 96]).unwrap(),
            "main",
            &sites,
            &[],
            &[1001],
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &modules, "consume");
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
    for _ in 0..30000 {
        let step = c.step(&mut f);
        assert!(matches!(step, StepResult::Continue), "{step:?} {}", c.pc);
        ankald_bridge::service_literal(&mut c, &f);
        if c.pc == stop {
            assert_eq!(
                (c.r[0], c.r[4], c.r[5], c.r[8], c.r[9]),
                (0, 11, 0xcafe, 2, 0)
            );
            return;
        }
    }
    panic!("Skip<Zip> did not return");
}

#[test]
fn link_rs031_at09() {
    use super::rs02::tc144;
    use anka::anka64::atomic::Limits;
    let dir = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap()).join("at09");
    let objects: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(Result::unwrap)
        .filter(|p| p.path().extension().is_some_and(|x| x == "aom"))
        .map(|p| fs::read(p.path()).unwrap())
        .collect();
    let modules: Vec<_> = objects
        .iter()
        .map(|b| AomModule::parse(b).unwrap())
        .collect();
    let symbol = |s: &str| {
        modules
            .iter()
            .map(|m| &m.symbols[0])
            .find(|x| x.name == s)
            .unwrap()
    };
    let mut a = Asm64::new();
    a.pframe(0);
    let mut calls = vec![];
    let mut grants = vec![];
    let mut checks = vec![];
    // Grant only the five declared caller cells, after initialization.
    for (slot, width, initial) in [(3, 8, 1), (4, 1, 1), (5, 2, 65535), (6, 4, 4), (1, 16, 0)] {
        a.plocal(0, slot);
        if width != 16 {
            a.movi(2, initial);
            a.pwrite(2, 0, width);
        }
        grants.push((a.here() as u64 * 4, width));
    }
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.pstore(2, 0, 0);
    macro_rules! invoke {
        ($name:literal,$cell:expr,$expected:expr) => {{
            a.plocal(0, $cell);
            a.movi(10, 0);
            a.movi(11, 0);
            calls.push(($name, a.here() as u64 * 4));
            a.call(0);
            if let Some(x) = $expected {
                checks.push((a.here() as u64 * 4, x));
            }
        }};
    }
    invoke!("__ankaThin8_clone_arc", 2, None);
    let cloned = a.here() as u64 * 4;
    invoke!("load", 3, Some(2));
    invoke!("sub", 3, Some(2));
    a.movi(2, 7);
    invoke!("add", 3, Some(1));
    for (from, to, ok) in [(9, 22, 0), (8, 11, 1)] {
        a.movi(2, from);
        a.movi(3, to);
        invoke!("cas", 3, Some(ok));
    }
    invoke!("load", 3, Some(11));
    a.movi(2, 42);
    invoke!("store", 3, None);
    invoke!("load", 3, Some(42));
    a.movi(2, 1);
    invoke!("flag", 4, Some(1));
    a.movi(2, 1);
    invoke!("flag", 4, Some(0));
    invoke!("half", 5, Some(65535));
    invoke!("half", 5, Some(1));
    invoke!("word", 6, Some(4));
    invoke!("word", 6, Some(u64::MAX - 8));
    a.plocal(2, 7);
    invoke!("ptr_set", 1, None);
    a.plocal(2, 8);
    invoke!("__ankaThin1_ptr", 1, None);
    let swapped = a.here() as u64 * 4;
    for (slot, ok) in [(7, 0), (8, 1)] {
        a.plocal(2, slot);
        a.plocal(4, 7);
        invoke!("ptr_cas", 1, Some(ok));
    }
    let mut observed = vec![];
    for (slot, tag) in [(8, 1), (7, 0)] {
        a.plocal(2, slot);
        a.plocal(4, slot);
        invoke!("__ankaPu64_ptr1x1_observed", 1, None);
        observed.push((a.here() as u64 * 4, tag));
        // A pointer result must still be admissible to PSTORE.
        a.plocal(4, 2);
        a.pstore(0, 4, 0);
    }
    a.movi(2, 3);
    invoke!("__ankaThin1_shift", 1, None);
    let shifted = a.here() as u64 * 4;
    invoke!("__ankaThin1_clear", 1, None);
    let cleared = a.here() as u64 * 4;
    invoke!("__ankaThin1_clear", 1, None);
    let null = a.here() as u64 * 4;
    invoke!("barrier", 3, None);
    let barrier = calls.last().unwrap().1;
    let stop = a.here() as u64 * 4;
    a.punframe();
    a.ret();
    let main = tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 2, &[32, 16, 16, 16, 16, 16]).unwrap(),
            "main",
            &calls,
            &[],
            |s| &symbol(s).parameter_types,
            |s| {
                if s == "main" {
                    1
                } else {
                    symbol(s).return_type
                }
            },
        )
        .unwrap(),
    )
    .unwrap();
    let mut all = vec![main.as_slice()];
    all.extend(objects.iter().map(Vec::as_slice));
    let image = ankald_bridge::link_modules(&ankald_bridge::bootstrap().unwrap(), &all).unwrap();
    let stack = stack_range(&image.bytes);
    let mut f = Fabric::new(PAGE + stack.end as usize);
    f.configure_protected_atomics(Limits {
        cells: 6,
        ranks: 64,
        storage_bytes: Fabric::protected_atomic_bytes(6).unwrap(),
    })
    .unwrap();
    let (mut c, mut f) = machine_with_fabric(&image.bytes, image.code_size as usize, 0, 0, f);
    let (object, offset) = c
        .address_map
        .resolve_range_single_entry(stack.start, 16)
        .unwrap();
    f.grant(
        c.domain,
        object,
        offset,
        stack.end - stack.start,
        Permissions(11),
    )
    .unwrap();
    let mut in_barrier = false;
    let mut strong = None;
    let mut first = None;
    for _ in 0..50000 {
        let pc = c.pc;
        // The trusted fixture reserves a scratch cell only for the single
        // known fence wrapper, never for arbitrary guest PAT instructions.
        if pc == barrier {
            in_barrier = true;
        }
        if in_barrier {
            if let Some(ins) = anka::anka64::atomic::Instruction::decode(u32::from_le_bytes(
                image.bytes[pc as usize..pc as usize + 4]
                    .try_into()
                    .unwrap(),
            )) {
                assert_eq!((ins.op, ins.bytes), (anka::anka64::atomic::Op::Store, 1));
                c.reserve_protected_atomic(&mut f, ins.address, 1, Permissions(11), false)
                    .unwrap();
                in_barrier = false;
            }
        }
        let step = c.step(&mut f);
        assert!(
            matches!(step, StepResult::Continue),
            "{step:?} at {pc} {:?}",
            f.atomic_progress()
        );
        for &(at, width) in &grants {
            if at == c.pc {
                c.reserve_protected_atomic(&mut f, 0, width as u8, Permissions(11), width != 16)
                    .unwrap();
                if width == 8 {
                    strong = Some([c.r[0], c.r[1]]);
                }
            }
        }
        if c.pc == cloned {
            assert!(strong.is_some());
            assert_eq!(Some([c.r[0], c.r[1]]), strong);
        }
        if c.pc == calls.iter().find(|x| x.0 == "ptr_set").unwrap().1 {
            first = Some([c.r[2], c.r[3]]);
        }
        for &(at, tag) in &observed {
            if c.pc == at {
                assert_eq!(Some([c.r[0], c.r[1]]), first);
                assert_eq!(c.r[2], tag);
            }
        }
        if c.pc == swapped || c.pc == shifted {
            assert!(first.is_some());
            assert_eq!(Some([c.r[0], c.r[1]]), first);
        }
        if c.pc == cleared {
            let [id, off] = first.unwrap();
            assert_eq!([c.r[0], c.r[1]], [id, off + 3]);
        }
        if c.pc == null {
            assert_eq!([c.r[0], c.r[1]], [0, 0]);
        }
        for &(at, x) in &checks {
            if at == c.pc {
                assert_eq!(c.r[0], x, "at {at} {:?}", f.last_atomic_event());
            }
        }
        if c.pc == stop {
            break;
        }
    }
    assert_eq!(stop, c.pc);
    assert_eq!(f.atomic_progress().unwrap().cells, 5);
    assert_eq!(f.atomic_progress().unwrap().rank, 25);
}

#[test]
fn link_rs031_at09_arc() {
    use super::rs02::tc144;
    use anka::anka64::atomic::Limits;
    let dir = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap()).join("atlife");
    let objects: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(Result::unwrap)
        .filter(|p| p.path().extension().is_some_and(|x| x == "aom"))
        .map(|p| fs::read(p.path()).unwrap())
        .collect();
    let modules: Vec<_> = objects
        .iter()
        .map(|b| AomModule::parse(b).unwrap())
        .collect();
    let symbol = |s: &str| {
        modules
            .iter()
            .map(|m| &m.symbols[0])
            .find(|x| x.name == s)
            .unwrap()
    };
    let mut a = Asm64::new();
    a.pframe(0);
    let mut calls = vec![];
    // The Rust constructor returns the protected ArcInner allocation.
    a.movi(0, 73);
    calls.push(("__ankaThin8_make", a.here() as u64 * 4));
    a.call(0);
    a.plocal(2, 1);
    a.pstore(0, 2, 0);
    a.movi(6, 8);
    a.padd(2, 0, 6);
    let publish = a.here() as u64 * 4;
    macro_rules! call {
        ($name:literal,$slot:literal) => {{
            a.plocal(0, $slot);
            a.movi(10, 0);
            a.movi(11, 0);
            calls.push(($name, a.here() as u64 * 4));
            a.call(0);
        }};
    }
    call!("__ankaThin8_down", 1);
    a.plocal(2, 2);
    a.pstore(0, 2, 0);
    call!("__ankaThin8_up", 2);
    a.plocal(2, 3);
    a.pstore(0, 2, 0);
    a.movi(4, 16);
    a.padd(2, 0, 4);
    a.pread(6, 2, 8);
    let read = a.here() as u64 * 4;
    call!("release", 1);
    call!("release", 3);
    call!("__ankaThin8_up", 2);
    let expired = a.here() as u64 * 4;
    call!("release_weak", 2);
    let stop = a.here() as u64 * 4;
    a.punframe();
    a.ret();
    let main = tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 3, &[]).unwrap(),
            "main",
            &calls,
            &[],
            |s| &symbol(s).parameter_types,
            |s| {
                if s == "main" {
                    1
                } else {
                    symbol(s).return_type
                }
            },
        )
        .unwrap(),
    )
    .unwrap();
    let mut all = vec![main.as_slice()];
    // Resolve just the transitive imports of the Rust entries.
    let mut pending: Vec<_> = calls.iter().map(|x| x.0).collect();
    let mut linked = std::collections::BTreeSet::new();
    while let Some(name) = pending.pop() {
        if linked.insert(name) {
            let i = modules
                .iter()
                .position(|m| m.symbols[0].name == name)
                .unwrap_or_else(|| panic!("missing {name}"));
            all.push(&objects[i]);
            pending.extend(modules[i].symbols.iter().skip(1).map(|s| s.name.as_str()));
        }
    }
    let image = ankald_bridge::link_modules(&ankald_bridge::bootstrap().unwrap(), &all).unwrap();
    let stack = stack_range(&image.bytes);
    let mut f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
    f.configure_protected_atomics(Limits {
        cells: 2,
        ranks: 64,
        storage_bytes: Fabric::protected_atomic_bytes(2).unwrap(),
    })
    .unwrap();
    let (mut c, mut f) = machine_with_fabric(&image.bytes, image.code_size as usize, 0, 0, f);
    let mut frees = 0;
    for _ in 0..50000 {
        let pc = c.pc;
        if pc == publish {
            for r in [0, 2] {
                c.reserve_protected_atomic(&mut f, r, 8, Permissions(11), true)
                    .unwrap();
            }
        }
        if pc == read {
            assert_eq!(c.r[6], 73);
        }
        if pc == expired {
            assert_eq!([c.r[0], c.r[1]], [0, 0]);
            assert_eq!(frees, 0);
        }
        let step = c.step(&mut f);
        assert!(
            matches!(step, StepResult::Continue),
            "{step:?} at {pc} {:?}",
            f.atomic_progress()
        );
        ankald_bridge::service_collection(&mut c, &mut f, false);
        if ankald_bridge::service_collection_free(&mut c, &mut f) {
            frees += 1;
        }
        if c.pc == stop {
            break;
        }
    }
    assert_eq!(stop, c.pc);
    assert_eq!(frees, 1);
    let progress = f.atomic_progress().unwrap();
    assert_eq!((progress.rank, progress.writes), (9, 6));
    // The free bridge closes the heap token and checks it is stale.
    // PAT rows remain charged until the kernel drains and retires it.
    assert_eq!(progress.cells, 2);
}
#[test]
fn link_rs031_system_heap() {
    use super::rs02::tc144;
    let dir = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap()).join("atsystem");
    let mut objects: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(Result::unwrap)
        .filter(|p| p.path().extension().is_some_and(|x| x == "aom"))
        .map(|p| fs::read(p.path()).unwrap())
        .collect();
    objects.extend(named_objects("nodevec").into_values());
    let modules: Vec<_> = objects
        .iter()
        .map(|b| AomModule::parse(b).unwrap())
        .collect();
    let symbol = |s: &str| {
        modules
            .iter()
            .map(|m| &m.symbols[0])
            .find(|x| x.name == s)
            .unwrap()
    };
    let mut a = Asm64::new();
    a.pframe(0);
    let mut calls = vec![];
    macro_rules! call {
        ($name:literal) => {{
            a.plocal(0, 1); // &System
            a.movi(10, 0);
            a.movi(11, 0);
            calls.push(($name, a.here() as u64 * 4));
            a.call(0);
        }};
    }
    a.movi(2, 64);
    a.movi(3, 32);
    call!("__ankaThin1_alloc_zeroed");
    a.pread(6, 0, 8);
    let fresh = a.here() as u64 * 4;
    a.movi(6, 73);
    a.pwrite(6, 0, 8);
    a.plocal(2, 2);
    a.pstore(0, 2, 0);
    let mut replies = vec![];
    for _ in 0..2 {
        a.plocal(0, 2);
        a.pload(2, 0, 0);
        a.movi(4, 64);
        a.movi(5, 32);
        a.movi(6, 8192);
        call!("__ankaThin1_realloc");
        replies.push(a.here() as u64 * 4);
    }
    a.pread(6, 0, 8);
    a.pmov(2, 0);
    let copied = a.here() as u64 * 4;
    a.movi(4, 64);
    a.movi(5, 8192);
    call!("dealloc");
    // Reuse a descriptor for two empty vectors with different
    // capacities. Only the first owns an allocation.
    a.movi(2, 64);
    a.movi(3, 32);
    call!("__ankaThin1_alloc_zeroed");
    a.plocal(2, 4);
    a.pstore(0, 2, 32);
    for capacity in [4, 0] {
        a.plocal(0, 4);
        a.movi(6, capacity);
        a.pwrite(6, 0, 8);
        a.movi(12, 16);
        a.padd(2, 0, 12);
        a.movi(6, 0);
        a.pwrite(6, 2, 8);
        a.movi(10, 0);
        a.movi(11, 0);
        calls.push(("dispose", a.here() as u64 * 4));
        a.call(0);
    }
    let stop = a.here() as u64 * 4;
    a.punframe();
    a.ret();
    let main = tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 3, &[48]).unwrap(),
            "main",
            &calls,
            &[],
            |s| &symbol(s).parameter_types,
            |s| {
                if s == "main" {
                    1
                } else {
                    symbol(s).return_type
                }
            },
        )
        .unwrap(),
    )
    .unwrap();
    let mut all = vec![main.as_slice()];
    // Resolve just the transitive imports of the Rust entries.
    let mut pending: Vec<_> = calls.iter().map(|x| x.0).collect();
    let mut linked = std::collections::BTreeSet::new();
    while let Some(name) = pending.pop() {
        if linked.insert(name) {
            let i = modules
                .iter()
                .position(|m| m.symbols[0].name == name)
                .unwrap_or_else(|| panic!("missing {name}"));
            all.push(&objects[i]);
            pending.extend(modules[i].symbols.iter().skip(1).map(|s| s.name.as_str()));
        }
    }
    let image = ankald_bridge::link_modules(&ankald_bridge::bootstrap().unwrap(), &all).unwrap();
    let stack = stack_range(&image.bytes);
    let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
    let (mut c, mut f) = machine_with_fabric(&image.bytes, image.code_size as usize, 0, 0, f);
    let mut frees = 0;
    let mut requests = vec![];
    let mut original = [0; 2];
    for _ in 0..50000 {
        let pc = c.pc;
        if pc == fresh {
            assert_eq!(c.r[6], 0);
            original = [c.r[0], c.r[1]];
        }
        if pc == replies[0] {
            assert_eq!([c.r[0], c.r[1]], [0, 0]);
        }
        if pc == replies[1] {
            assert_ne!([c.r[0], c.r[1]], original);
        }
        if pc == copied {
            assert_eq!(c.r[6], 73);
        }
        let step = c.step(&mut f);
        assert!(
            matches!(step, StepResult::Continue),
            "{step:?} at {pc}, {requests:?}"
        );
        if let Some(req) = ankald_bridge::service_collection(&mut c, &mut f, requests.len() == 1) {
            requests.push(req);
        }
        if ankald_bridge::service_collection_free(&mut c, &mut f) {
            frees += 1;
        }
        if c.pc == stop {
            break;
        }
    }
    assert_eq!(stop, c.pc);
    assert_eq!(requests, [(32, 64), (8192, 64), (8192, 64), (32, 64)]);
    assert_eq!(frees, 2);
}

#[test]
fn link_rs031_vec_pointer() {
    let objects = named_objects("nodevec");
    let mut a = Asm64::new();
    a.pframe(0);
    // Vec<usize> stores the allocation pair after its three logical words.
    a.plocal(0, 2);
    a.movi(6, 1);
    a.pwrite(6, 0, 8);
    a.movi(12, 16);
    a.padd(2, 0, 12);
    a.pwrite(6, 2, 8);
    a.plocal(2, 3);
    a.pwrite(8, 2, 8);
    a.pstore(2, 0, 32);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.pread(6, 0, 8);
    a.mov(0, 6);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
            "main",
            &[("__ankaThin8_get_ptr", site)],
            &[],
            |_| &[1001],
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    parts.extend(objects.values().map(Vec::as_slice));
    let image = ankald_bridge::link_modules(&ankald_bridge::bootstrap().unwrap(), &parts).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 73, 0, stop),
        Ok(73)
    );
}

#[test]
fn link_rs031_drop_pair() {
    for dynamic in [false, true] {
        let objects = named_objects("nodevec");
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(6, 0);
        a.pwrite(6, 0, 8);
        a.movi(12, 8);
        a.padd(2, 0, 12);
        a.pwrite(6, 2, 8);
        let mut calls = vec![];
        if dynamic {
            a.plocal(2, 3);
            let method = a.here() as u64 * 4;
            a.pfunc(0);
            a.pstore(4, 2, 0);
            calls.push(("destroy", method));
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        calls.push((if dynamic { "destroy_dyn" } else { "destroy" }, site));
        a.call(0);
        // Pair::drop sets 40 and 70 before both Guard destructors
        // independently increment their own field.
        a.plocal(2, 2);
        a.pread(6, 2, 8);
        a.movi(12, 8);
        a.padd(2, 2, 12);
        a.pread(4, 2, 8);
        a.add(0, 4, 6);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16, 32]).unwrap(),
                "main",
                &calls,
                &[],
                |s| {
                    if s == "destroy_dyn" {
                        &[1001, 1001]
                    } else {
                        &[1001]
                    }
                },
                |s| if s == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend(objects.values().map(Vec::as_slice));
        let image =
            ankald_bridge::link_modules(&ankald_bridge::bootstrap().unwrap(), &parts).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 73, 0, stop),
            Ok(112)
        );
    }
}

#[test]
fn link_rs031_try() {
    let objects = named_objects("tcase");
    for (name, failure) in [("probe_branch", 71), ("probe_option", 91), ("probe_ref", 0)] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.mov(0, 8);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend(objects.values().map(Vec::as_slice));
        let image =
            ankald_bridge::link_modules(&ankald_bridge::bootstrap().unwrap(), &parts).unwrap();
        for (x, y) in [(0, failure), (73, 73), (u64::MAX, u64::MAX)] {
            assert_eq!(
                execute_words(&image.bytes, image.code_size as usize, x, 0, stop),
                Ok(y),
                "{name}({x})"
            );
        }
    }
}

#[test]
fn link_rs031_try_large() {
    use super::rs02::{Returns, Scalar, TryPlan, tc144};
    // The logical data fits in one page. Its last protected cell does not.
    let plan = TryPlan {
        input: 4096,
        output: 4096,
        payload: 0,
        cells: vec![Some(0)],
        tag: Some((16, 16, (5u128 << 64) | 3)),
        invert: false,
    };
    let leaf = plan
        .emit(
            "try_large",
            &[Some(Scalar::OwnedRecord(0))],
            &Returns::Record(4096, vec![(0, Scalar::Opaque)]),
            false,
            true,
        )
        .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    for slot in [1, 2] {
        a.movi(0, anka::anka64::os::SYS_ALLOC_LAYOUT as i32);
        a.movi(1, 4112);
        for r in 2..5 {
            a.movi(r, 0);
        }
        a.movi(5, 16);
        a.trap(0);
        a.plocal(10, slot);
        a.pstore(0, 10, 0);
    }
    a.plocal(10, 1);
    a.pload(2, 10, 0);
    a.movi(12, 4088);
    a.padd(4, 2, 12);
    a.movi(8, 73);
    a.pwrite(8, 4, 8);
    a.pstore(4, 2, 4096);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(10, 2);
    a.pload(2, 10, 0);
    a.pload(4, 2, 4096);
    a.pread(8, 4, 8);
    a.movi(12, 4088);
    a.padd(4, 2, 12);
    a.pread(9, 4, 8);
    a.movi(12, 16);
    a.padd(4, 2, 12);
    a.pread(6, 4, 8);
    a.movi(12, 24);
    a.padd(4, 2, 12);
    a.pread(7, 4, 8);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 2, &[]).unwrap(),
            "main",
            &[("try_large", site)],
            &[],
            |_| &[1001, 1001],
            |s| if s == "main" { 1 } else { 3 },
        )
        .unwrap(),
    )
    .unwrap();
    let image =
        ankald_bridge::link_modules(&ankald_bridge::bootstrap().unwrap(), &[&main, &leaf]).unwrap();
    let stack = stack_range(&image.bytes);
    let f = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
    let (mut c, mut f) = machine_with_fabric(&image.bytes, image.code_size as usize, 0, 0, f);
    for _ in 0..40000 {
        let step = c.step(&mut f);
        assert!(matches!(step, StepResult::Continue), "{step:?} at {}", c.pc);
        ankald_bridge::service_collection(&mut c, &mut f, false);
        if c.pc == stop {
            break;
        }
    }
    assert_eq!(c.pc, stop);
    assert_eq!([c.r[8], c.r[9]], [73, 73]);
    assert_eq!([c.r[6], c.r[7]], [3, 5]);
}

#[test]
fn link_rs031_parts() {
    let objects = named_objects("parts");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["raw_shared", "raw_mut", "__ankaPopaque_u64_raw_pair"] {
        let pair = name.ends_with("raw_pair");
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(6, 73);
        a.pwrite(6, 0, 8);
        a.mov(2, 8);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        if pair {
            // Only the raw data address is dereferenced. The metadata
            // may exceed the backing object and must never be scaled here.
            a.pread(6, 0, 8);
            a.xor(0, 6, 2);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1],
                |s| if pair && s == name { 1001 } else { 1 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut modules = vec![main.as_slice()];
        modules.extend(objects.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
        for count in [0, 1, 4097, u64::MAX] {
            let expected = if pair { count ^ 73 } else { count };
            assert_eq!(
                execute_words(&image.bytes, image.code_size as usize, count, 0, stop),
                Ok(expected),
                "{name}({count})"
            );
        }
    }
}

#[test]
fn link_rs031_variant() {
    let objects = named_objects("variant");
    let linker = ankald_bridge::bootstrap().unwrap();
    for case in [
        "root",
        "number",
        "links",
        "choose_number",
        "choose_link",
        "niche",
        "tuple",
        "projected_link",
    ] {
        let root = case == "root";
        let links = case == "links";
        let niche = case == "niche";
        let link = matches!(case, "choose_link" | "projected_link");
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.plocal(6, 4);
        // Seed the result cells. The constructor must invalidate old
        // authority even when the selected variant only writes a number.
        if root || niche {
            a.pstore(6, 0, 32);
        }
        if !root {
            a.pstore(6, 0, 48);
            if !niche {
                a.pstore(6, 0, 64);
            }
        }
        a.movi(4, 73);
        a.pwrite(4, 6, 8);
        let (name, tags): (_, &[u64]) = if root {
            ("__ankaRecord24_empty_root", &[1001])
        } else if niche {
            a.pmov(2, 6);
            a.movi(4, 3);
            ("__ankaRecord24_niche", &[1001, 1001, 1])
        } else if matches!(case, "tuple" | "projected_link") {
            a.movi(2, if link { 0 } else { 41 });
            a.pmov(4, 6);
            ("__ankaRecord40_projected", &[1001, 1, 1001])
        } else if link || case == "choose_number" {
            a.movi(2, if link { 0 } else { 41 });
            a.pmov(4, 6);
            ("__ankaRecord40_choose", &[1001, 1, 1001])
        } else if links {
            a.pwrite(8, 2, 8);
            a.pstore(6, 2, 32);
            ("__ankaRecord40_links", &[1001, 1001])
        } else {
            a.pstore(6, 2, 16);
            a.plocal(6, 5);
            a.pstore(6, 2, 32);
            a.mov(4, 8);
            ("__ankaRecord40_forward", &[1001, 1001, 1])
        };
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(0, 2);
        if !niche && !root {
            a.pread(8, 0, 1);
        }
        a.movi(12, if root { 16 } else { 8 });
        a.padd(2, 0, 12);
        if !link {
            a.pread(9, 2, 8);
        }
        a.pload(4, 0, if niche || root { 32 } else { 48 });
        if !root {
            a.pload(6, 0, if niche { 48 } else { 64 });
        }
        if link || niche {
            a.pread(12, 4, 1);
        }
        if links {
            a.pread(12, 6, 8);
        }
        if case == "tuple" {
            a.movi(12, 16);
            a.padd(2, 0, 12);
            a.pread(10, 2, 8);
            a.movi(12, 24);
            a.padd(2, 0, 12);
            a.pread(11, 2, 8);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[80, 48, 16, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |s| if s == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut modules = vec![main.as_slice()];
        modules.extend(objects.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, u64::MAX, 0);
        for _ in 0..4096 {
            let step = c.step(&mut f);
            assert!(
                matches!(step, StepResult::Continue),
                "{name} {step:?} at {}",
                c.pc
            );
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        if case == "tuple" {
            assert_eq!([c.r[10], c.r[11]], [13, 27]);
        }
        if !niche && !root {
            assert_eq!(
                c.r[8],
                if links {
                    3
                } else if case == "tuple" {
                    5
                } else if link {
                    2
                } else {
                    1
                }
            );
        }
        if !link {
            assert_eq!(
                c.r[9],
                match case {
                    "root" => 31,
                    "niche" => 3,
                    "choose_number" | "tuple" => 41,
                    _ => u64::MAX,
                }
            );
        }
        if link || niche {
            assert_eq!(c.r[12], 73);
        } else {
            assert_eq!([c.r[4], c.r[5]], [0, 0]);
        }
        if links {
            assert_eq!(c.r[12], 73);
        } else if !root {
            assert_eq!([c.r[6], c.r[7]], [0, 0]);
        }
    }
}

#[test]
fn link_rs031_ownerlane() {
    let objects = named_objects("ownerlane");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, tags) in [
        ("__ankaTagged_forward_error", &[1001u64][..]),
        ("__ankaTagged_carry_wrapper", &[1001u64][..]),
        ("__ankaTagged_empty_error", &[]),
        ("__ankaPu64_opaque_carry_result", &[1, 1001]),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        // Use a live tagged cell as a stand-in for the allocation. These
        // functions only move the owner and never inspect its contents.
        let ptr = if tags.len() == 2 { 2 } else { 0 };
        a.plocal(ptr, 2);
        a.movi(6, 73);
        a.pwrite(6, ptr, 8);
        if ptr == 2 {
            a.movi(0, 1);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        if !tags.is_empty() {
            a.pread(8, 0, 8);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |s| if s == "main" { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut modules = vec![main.as_slice()];
        modules.extend(objects.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
        for _ in 0..4096 {
            let step = c.step(&mut f);
            assert!(
                matches!(step, StepResult::Continue),
                "{name} {step:?} at {}",
                c.pc
            );
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        if tags.is_empty() {
            assert_eq!([c.r[0], c.r[1]], [0, 0]);
        } else {
            assert_eq!(c.r[8], 73);
        }
        if ptr == 2 {
            assert_eq!(c.r[2], 1);
        }
    }
}

#[test]
fn link_rs031_sharedmap() {
    let objects = named_objects("sharedmap");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, tag) in [
        ("read_len", 1),
        ("__ankaTagged_read_next", 1001),
        ("raw_len", 1),
        ("__ankaTagged_raw_next", 1001),
        ("item_count", 1),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.movi(6, 73);
        a.pwrite(6, 2, 1);
        // Logical offset 8 contains len. The second tag follows the
        // first at physical offset 48, not the logical field at 16.
        a.pstore(2, 0, 48);
        a.movi(12, 8);
        a.padd(4, 0, 12);
        a.movi(6, 37);
        a.pwrite(6, 4, 8);
        let signature: &[u64] = if name == "item_count" {
            a.movi(2, 1);
            &[1001, 1]
        } else {
            &[1001]
        };
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        if tag == 1001 {
            a.pread(8, 0, 1);
        } else {
            a.mov(8, 0);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[64, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| signature,
                |s| if s == "main" { 1 } else { tag },
            )
            .unwrap(),
        )
        .unwrap();
        let mut modules = vec![main.as_slice()];
        modules.extend(objects.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
        for _ in 0..4096 {
            let step = c.step(&mut f);
            assert!(
                matches!(step, StepResult::Continue),
                "{name} {step:?} at {}",
                c.pc
            );
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        assert_eq!(
            c.r[8],
            if tag == 1001 {
                73
            } else if name == "item_count" {
                1
            } else {
                37
            }
        );
    }
}

#[test]
fn link_rs031_variant_iterator_hint() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.pstore(0, 2, 0);
    a.pwrite(8, 0, 8);
    a.plocal(4, 5);
    a.movi(12, 4);
    a.padd(6, 4, 12);
    a.movi(12, 73);
    a.pwrite(12, 6, 1);
    a.pstore(6, 0, 96);
    a.padd(6, 4, 9);
    a.pstore(6, 0, 112);
    a.pstore(4, 0, 128);
    super::rs02::iterator_hint_probe(&mut a);
    // Check the original front alias, the element count and the
    // adjacent names tag. No other payload field is initialized.
    a.plocal(2, 4);
    a.pload(4, 2, 16);
    a.pread(0, 4, 1);
    a.movi(12, 8);
    a.padd(2, 2, 12);
    a.pread(6, 2, 8);
    a.add(0, 0, 6);
    a.plocal(2, 2);
    a.pload(4, 2, 128);
    a.movi(12, 4);
    a.padd(4, 4, 12);
    a.pread(6, 4, 1);
    a.add(0, 0, 6);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let frame = Frame::with_storage(1, 1, &[144, 16, 32, 16]).unwrap();
    let object = typed_module(&a.to_bytes(), &frame, "main", &[], &[], &[]).unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&object]).unwrap();
    let run = |tag, end| execute_words(&image.bytes, image.code_size as usize, tag, end, stop);
    assert_eq!(run(5, 4), Ok(146));
    assert_eq!(run(5, 16), Ok(152));
    assert!(run(4, 16).is_err());
    assert!(run(5, 3).is_err());
    assert!(run(5, 7).is_err());
    assert!(run(5, 17).is_err());
}

#[test]
fn link_rs031_pivot_bounds() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    super::rs02::pivot_probe(&mut a);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let frame = Frame::with_storage(1, 1, &[640, 16, 16, 16, 16]).unwrap();
    let object = typed_module(&a.to_bytes(), &frame, "main", &[], &[], &[]).unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&object]).unwrap();
    let run = |n, last| execute_words(&image.bytes, image.code_size as usize, n, last, stop);
    assert_eq!(run(8, 336), Ok(7));
    for (n, last) in [(7, 336), (9, 336), (8, 335), (8, 384), (u64::MAX, 336)] {
        assert!(run(n, last).is_err());
    }
}

#[test]
fn link_rs031_mutable_continuation() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    super::rs02::prefix_probe(&mut a);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let frame = Frame::with_storage(1, 1, &[48, 16, 16, 16, 16, 16]).unwrap();
    let object = typed_module(&a.to_bytes(), &frame, "main", &[], &[], &[]).unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&object]).unwrap();
    let run = |tag, n| execute_words(&image.bytes, image.code_size as usize, tag, n, stop);
    assert_eq!(run(1 << 63, 4), Ok(73));
    assert!(run(1 << 63, 5).is_err());
    assert!(run(0, 4).is_err());
}
#[test]
fn link_rs031_recordargs() {
    let objects = named_objects("recordargs");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["set_count", "consume"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.movi(6, 73);
        a.pwrite(6, 2, 1);
        a.pstore(2, 0, 32);
        a.movi(2, 95);
        a.movi(12, 8);
        a.padd(4, 0, 12);
        a.movi(6, 37);
        a.pwrite(6, 4, 8);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 2);
        a.pload(4, 2, 32);
        a.pread(8, 4, 1);
        a.movi(12, 8);
        a.padd(4, 2, 12);
        a.pread(9, 4, 8);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut modules = vec![main.as_slice()];
        modules.extend(objects.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
        for _ in 0..4096 {
            let step = c.step(&mut f);
            assert!(
                matches!(step, StepResult::Continue),
                "{name} {step:?} at {}",
                c.pc
            );
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        assert_eq!(c.r[8], 73);
        // The exclusive borrow mutates caller storage. By-value
        // mutation must only affect the callee's private copy.
        assert_eq!(
            [c.r[0], c.r[9]],
            if name == "set_count" {
                [37, 95]
            } else {
                [95, 37]
            }
        );
    }
}

#[test]
fn link_rs031_record_transport() {
    let objects = named_objects("forwarding");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in [
        "__ankaTagged_spill",
        "__ankaTagged_transport",
        "__ankaTagged_projected",
        "__ankaTagged_identity_state",
        "__ankaTagged_manual_token",
        "manual_count",
        "__ankaTags_absent_links",
        "split_header",
        "pass_after_slice",
        "optional_present",
        "optional_absent",
        "optional_over",
        "packet_byte",
        "packet_empty",
        "nested_leaf",
        "follow_cycle",
        "row_result",
        "row_left",
        "row_right",
        "second_byte",
        "__ankaTagged_wrap_handle",
        "row_count",
        "__ankaTagged_outer_borrow",
        "pair_borrow",
        "dual_borrow",
        "prefix_good",
        "prefix_over",
        "literal_tag_short",
        "literal_tag_long",
        "literal_tag_none",
        "choose_tag_first",
        "choose_tag_second",
        "__ankaTagged_copy_tag",
        "__ankaTagged_relay_tag",
        "reverse_word_ok",
        "reverse_word_err",
        "stale_word",
        "invalid_word",
        "null_word",
        "forged_word",
        "round_word_ok",
        "round_word_err",
        "two_refs",
        "captured_text",
        "step_reader",
        "step_reader_over",
        "byte_count",
        "read_mixed",
        "read_pointer",
        "__ankaTagged_wrap_tag",
        "field_span",
        "field_span_over",
        "nested_reader",
        "nested_over",
        "same_cells",
        "other_cells",
        "different_raw",
        "both_null",
        "update_held",
        "counters",
        "held_count",
        "spilled_count",
        "get_next",
        "null_argument",
        "__ankaTagged_maybe_state",
        "absent_state",
        "literal_count",
        "__ankaRecord24_invoke_payload",
        "__ankaRecord24_save_state",
        "__ankaTagged_project_mutable",
        "__ankaTagged_first_state",
    ] {
        let absent = name == "absent_state";
        let name = if absent {
            "__ankaTagged_maybe_state"
        } else {
            name
        };
        let oversized = name == "prefix_over"
            || matches!(
                name,
                "optional_over" | "step_reader_over" | "nested_over" | "field_span_over"
            );
        let case = name;
        let name = match name {
            "literal_tag_short" | "literal_tag_long" | "literal_tag_none" => {
                "__ankaNullableView_literal_tag"
            }
            "prefix_good" | "prefix_over" => "__ankaMutArray4_prefix_probe",
            "choose_tag_first" | "choose_tag_second" => "__ankaTagged_choose_tag",
            "reverse_word_ok" | "reverse_word_err" => "__ankaWordResult0_reverse_word",
            "null_word" | "forged_word" => "__ankaWordResult1_nullable_word",
            "stale_word" | "invalid_word" => "__ankaWordResult1_forward_word",
            "round_word_ok" | "round_word_err" => "__ankaWordResult1_round_word",
            "step_reader_over" => "step_reader",
            "field_span_over" => "field_span",
            "nested_over" => "nested_reader",
            "row_left" | "row_right" => "choose_row",
            "optional_present" | "optional_absent" | "optional_over" => "optional_len",
            "packet_byte" | "packet_empty" => "pass_packet",
            "read_pointer" => "read_mixed",
            "other_cells" => "same_cells",
            "both_null" => "different_raw",
            _ => name,
        };
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.movi(6, 73);
        a.pwrite(6, 2, 1);
        let args: &[u64] = match name {
            "__ankaNullableView_literal_tag" => {
                a.movi(
                    0,
                    match case {
                        "literal_tag_short" => 0,
                        "literal_tag_long" => 1,
                        _ => 2,
                    },
                );
                &[1]
            }
            "__ankaMutArray4_prefix_probe" => {
                a.pmov(0, 2);
                a.movi(2, if oversized { 3 } else { 4 });
                &[1001, 1]
            }
            "__ankaTagged_choose_tag" => {
                a.movi(6, 51);
                a.pwrite(6, 0, 1);
                a.movi(4, i32::from(case == "choose_tag_second"));
                &[1001, 1001, 1]
            }
            "__ankaTagged_copy_tag" | "__ankaTagged_relay_tag" => {
                a.pstore(2, 0, 48);
                for (off, n) in [(8, 11), (16, 23), (24, 17), (32, 39)] {
                    a.movi(12, off);
                    a.padd(4, 0, 12);
                    a.movi(6, n);
                    a.pwrite(6, 4, 8);
                }
                &[1001]
            }
            "__ankaWordResult1_nullable_word" => {
                a.movi(0, i32::from(case == "forged_word"));
                &[1]
            }
            "__ankaWordResult1_forward_word" => {
                // Pass a stale protected cell alongside the numeric arm.
                a.movi(0, if case == "invalid_word" { 2 } else { 0 });
                a.movi(4, 37);
                &[1, 1001, 1]
            }
            "__ankaWordResult1_round_word" | "__ankaWordResult0_reverse_word" => {
                a.pmov(0, 2);
                a.movi(
                    2,
                    if matches!(case, "round_word_ok" | "reverse_word_err") {
                        37
                    } else {
                        0
                    },
                );
                &[1001, 1]
            }
            "pair_borrow" | "dual_borrow" | "__ankaTagged_spill" | "__ankaTagged_transport" => {
                a.pmov(0, 2);
                a.movi(2, 37);
                &[1001, 1]
            }
            "captured_text" | "__ankaTagged_first_state" => {
                a.pmov(0, 2);
                a.movi(2, if name == "captured_text" { 3 } else { 1 });
                &[1001, 1]
            }
            "__ankaTagged_manual_token" => {
                a.pmov(0, 2);
                a.movi(2, 37);
                &[1001, 1]
            }
            "manual_count" => {
                a.pstore(2, 0, 16);
                a.movi(12, 8);
                a.padd(4, 0, 12);
                a.movi(6, 37);
                a.pwrite(6, 4, 8);
                &[1001]
            }
            "read_mixed" => {
                // Keep a stale tag on the number arm. It cannot supply
                // the integer payload even though the logical offsets match.
                a.pstore(2, 0, 32);
                a.movi(6, i32::from(case == "read_pointer"));
                a.pwrite(6, 0, 4);
                for (off, value) in [(8, 31), (16, 11)] {
                    a.movi(12, off);
                    a.padd(4, 0, 12);
                    a.movi(6, value);
                    a.pwrite(6, 4, 8);
                }
                &[1001]
            }
            "__ankaTagged_wrap_tag" => {
                a.pmov(0, 2);
                &[1001]
            }
            "literal_count" => &[],
            "counters" => {
                a.pstore(2, 0, 32);
                for (off, value) in [(8, 19), (16, 34), (24, 71)] {
                    a.movi(12, off);
                    a.padd(4, 0, 12);
                    a.movi(6, value);
                    a.pwrite(6, 4, 8);
                }
                &[1001]
            }
            "__ankaRecord24_invoke_payload" => {
                a.plocal(4, 5);
                a.pstore(2, 4, 32);
                for (off, n) in [(8, 37), (16, 5)] {
                    a.movi(12, off);
                    a.padd(8, 4, 12);
                    a.movi(6, n);
                    a.pwrite(6, 8, 8);
                }
                a.pmov(2, 4);
                &[1001, 1001]
            }
            "__ankaRecord24_save_state" => {
                a.plocal(4, 5);
                a.pstore(2, 4, 16);
                a.pmov(2, 4);
                &[1001, 1001]
            }
            "null_argument" => {
                a.movi(0, 42);
                &[1]
            }
            "__ankaTagged_maybe_state" | "get_next" => {
                a.pstore(2, 0, 16);
                a.movi(12, 8);
                a.padd(4, 0, 12);
                a.movi(6, 37);
                a.pwrite(6, 4, 8);
                if name == "get_next" {
                    &[1001]
                } else {
                    a.movi(2, if absent { 0 } else { 1 });
                    &[1001, 1]
                }
            }
            "spilled_count" | "held_count" | "update_held" => {
                a.plocal(4, 5);
                a.pstore(4, 0, 16);
                a.pstore(2, 4, 16);
                a.movi(12, 8);
                a.padd(6, 4, 12);
                a.movi(8, 37);
                a.pwrite(8, 6, 8);
                &[1001]
            }
            "same_cells" | "different_raw" => {
                // Distinct reference cells can hold aliases of the same address.
                a.plocal(2, 4);
                a.plocal(4, 5);
                if case == "both_null" {
                    a.movi(4, 0);
                    a.movi(5, 0);
                }
                a.pstore(4, 0, 0);
                if case == "other_cells" {
                    a.plocal(4, 3);
                }
                if case == "different_raw" {
                    a.movi(4, 0);
                    a.movi(5, 0);
                }
                a.pstore(4, 2, 0);
                &[1001, 1001]
            }
            "nested_reader" | "field_span" => {
                // The inner descriptor begins at 8, its tag at 32.
                a.pstore(2, 0, 32);
                for (off, value) in [(16, if oversized { 17 } else { 3 }), (24, 9)] {
                    a.movi(12, off);
                    a.padd(4, 0, 12);
                    a.movi(6, value);
                    a.pwrite(6, 4, 8);
                }
                &[1001]
            }
            "optional_len" => {
                if case == "optional_absent" {
                    a.movi(2, 0);
                    a.movi(3, 0);
                }
                a.pstore(2, 0, 16);
                a.movi(12, 8);
                a.padd(4, 0, 12);
                // An absent slice must never use its inactive count.
                a.movi(6, if case == "optional_present" { 3 } else { 17 });
                a.pwrite(6, 4, 8);
                &[1001]
            }
            "step_reader" | "byte_count" => {
                // Physical span, logical count and position are independent.
                a.pstore(2, 0, 32);
                for (off, value) in [(0, 16), (8, if oversized { 17 } else { 3 }), (16, 9)] {
                    a.movi(12, off);
                    a.padd(4, 0, 12);
                    a.movi(6, value);
                    a.pwrite(6, 4, 8);
                }
                &[1001]
            }
            "__ankaTagged_projected" | "__ankaTagged_project_mutable" => {
                // The second tag is at 48 in Envelope and 16 in State.
                a.pstore(2, 0, 48);
                &[1001]
            }
            "__ankaTags_absent_links" => &[],
            "second_byte" => {
                a.movi(12, 1);
                a.padd(8, 2, 12);
                a.movi(6, 52);
                a.pwrite(6, 8, 1);
                a.pmov(0, 2);
                a.movi(2, 2);
                &[1001, 1]
            }
            "__ankaTagged_wrap_handle" => {
                a.pmov(0, 2);
                a.movi(2, 0);
                a.movi(3, 16);
                a.movi(4, 0);
                &[1001, 1, 1, 1]
            }
            "row_result" | "choose_row" => {
                // Each row has its own tagged leaf. Distinct values catch
                // a join that always forwards the same predecessor.
                a.plocal(2, 5);
                for (row, leaf, value) in [(0, 3, 31), (2, 4, 67)] {
                    a.plocal(8, leaf);
                    a.pstore(8, row, 16);
                    a.movi(12, 8);
                    a.padd(8, 8, 12);
                    a.movi(6, value);
                    a.pwrite(6, 8, 8);
                }
                if name == "row_result" {
                    &[1001]
                } else {
                    a.movi(4, i32::from(case == "row_left"));
                    &[1001, 1001, 1]
                }
            }
            "follow_cycle" => {
                // Two distinct nodes share the same recursive descriptor.
                a.plocal(4, 5);
                a.pstore(4, 0, 16);
                a.pstore(0, 4, 16);
                a.movi(6, 57);
                a.pwrite(6, 0, 8);
                a.movi(6, 23);
                a.pwrite(6, 4, 8);
                &[1001]
            }
            "nested_leaf" => {
                // Tree's reference at logical +8 and Branch's nested
                // reference at +16 occupy different physical tag slots.
                a.plocal(4, 5);
                a.plocal(6, 4);
                a.pstore(4, 0, 16);
                a.pstore(6, 4, 32);
                a.movi(12, 8);
                a.padd(8, 6, 12);
                a.movi(6, 39);
                a.pwrite(6, 8, 8);
                a.pmov(4, 0);
                a.pmov(0, 2);
                a.movi(2, 3);
                &[1001, 1, 1001]
            }
            "pass_packet" => {
                // The same protected root supplies "I" and its empty prefix.
                a.pmov(0, 2);
                a.movi(2, i32::from(case == "packet_byte"));
                &[1001, 1]
            }
            "pass_after_slice" => {
                // The slice takes two inputs. The ignored unit in the
                // nested call leaves the record address at input two.
                a.pmov(4, 2);
                a.movi(2, 3);
                &[1001, 1, 1001]
            }
            "split_header" => {
                // The first slice takes two CLIF inputs. The next
                // record contains an independent three-byte string.
                a.pstore(2, 0, 32);
                for (off, n) in [(8, 3), (16, 17)] {
                    a.movi(12, off);
                    a.padd(8, 0, 12);
                    a.movi(6, n);
                    a.pwrite(6, 8, 8);
                }
                a.pmov(4, 0);
                a.pmov(0, 2);
                a.movi(2, 1);
                &[1001, 1, 1001]
            }
            "row_count" => {
                a.pstore(2, 0, 16);
                a.movi(12, 8);
                a.padd(4, 0, 12);
                a.movi(6, 1);
                a.pwrite(6, 4, 8);
                a.movi(2, 1);
                &[1001, 1]
            }
            "__ankaTagged_outer_borrow" => {
                a.pstore(2, 0, 16);
                a.plocal(4, 4);
                a.pstore(0, 4, 0);
                a.pmov(0, 4);
                &[1001]
            }
            "__ankaTagged_identity_state" => {
                a.pstore(2, 0, 16);
                &[1001]
            }
            _ => {
                for (slot, cell, count) in [(2, 4, 37), (5, 6, 5)] {
                    a.plocal(4, slot);
                    a.movi(12, 8);
                    a.padd(8, 4, 12);
                    a.movi(6, count);
                    a.pwrite(6, 8, 8);
                    a.plocal(8, cell);
                    a.pstore(4, 8, 0);
                }
                a.plocal(0, 4);
                a.plocal(2, 6);
                &[1001, 1001]
            }
        };
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        if matches!(
            name,
            "two_refs"
                | "captured_text"
                | "step_reader"
                | "optional_len"
                | "byte_count"
                | "read_mixed"
                | "field_span"
                | "nested_reader"
                | "same_cells"
                | "different_raw"
                | "update_held"
                | "counters"
                | "held_count"
                | "literal_count"
                | "null_argument"
                | "get_next"
                | "manual_count"
                | "spilled_count"
                | "dual_borrow"
                | "pair_borrow"
                | "row_count"
                | "split_header"
                | "pass_packet"
                | "pass_after_slice"
                | "nested_leaf"
                | "follow_cycle"
                | "row_result"
                | "choose_row"
                | "second_byte"
        ) {
            a.mov(8, 0);
        } else if name == "__ankaTags_absent_links" {
            a.or(8, 0, 1);
            a.or(9, 2, 3);
            a.or(8, 8, 9);
        } else if name == "__ankaNullableView_literal_tag" {
            a.mov(6, 3);
            a.mov(9, 2);
            if case == "literal_tag_none" {
                a.or(8, 0, 1);
            } else {
                a.pread(8, 0, 1);
            }
        } else if name.starts_with("__ankaWordResult") {
            a.mov(9, 2);
            if case == "null_word" {
                a.or(8, 0, 1);
                a.mov(6, 3);
            } else if matches!(case, "round_word_ok" | "reverse_word_err" | "stale_word") {
                a.mov(8, 3);
                a.or(6, 0, 1);
            } else {
                a.pread(8, 0, 1);
                a.mov(6, 3);
            }
        } else if name == "__ankaTagged_maybe_state" {
            if absent {
                a.or(8, 0, 1);
            } else {
                a.pload(4, 0, 16);
                a.pread(8, 4, 1);
            }
        } else if name == "__ankaRecord24_invoke_payload" {
            a.plocal(2, 2);
            a.pload(4, 2, 32);
            a.pread(8, 4, 1);
            for off in [8, 16] {
                a.movi(12, off);
                a.padd(4, 2, 12);
                a.pread(6, 4, 8);
                a.add(8, 8, 6);
            }
        } else if name == "__ankaRecord24_save_state" {
            // Follow the returned reference, then the tag inside State.
            a.plocal(2, 2);
            a.pload(4, 2, 32);
            a.pload(6, 4, 16);
            a.pread(8, 6, 1);
        } else if name == "__ankaTagged_outer_borrow" {
            a.pload(4, 0, 0);
            a.pload(6, 4, 16);
            a.pread(8, 6, 1);
        } else if name == "__ankaTagged_identity_state" {
            a.pload(4, 0, 16);
            a.pread(8, 4, 1);
            a.plocal(2, 2);
            a.movi(12, 8);
            a.padd(4, 2, 12);
            a.pread(9, 4, 8);
        } else {
            a.pread(8, 0, 1);
        }
        if matches!(name, "step_reader" | "__ankaTagged_project_mutable") {
            a.plocal(2, 2);
            a.movi(12, 16);
            a.padd(4, 2, 12);
            a.pread(9, 4, 8);
        }
        if name == "update_held" {
            a.plocal(2, 5);
            a.movi(12, 8);
            a.padd(4, 2, 12);
            a.pread(9, 4, 8);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[64, 16, 16, 48, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| args,
                |s| {
                    if s.starts_with("__ankaRecord") {
                        3
                    } else if s.starts_with("__ankaTagged_")
                        || s.starts_with("__ankaWordResult")
                        || s == "__ankaTags_absent_links"
                        || s == "__ankaNullableView_literal_tag"
                        || s == "__ankaMutArray4_prefix_probe"
                    {
                        1001
                    } else {
                        1
                    }
                },
            )
            .unwrap(),
        )
        .unwrap();
        let mut modules = vec![main.as_slice()];
        add_reachable(&mut modules, &objects, name);
        let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
        let mut fault = None;
        for _ in 0..4096 {
            let step = c.step(&mut f);
            if let StepResult::Fault(record) = step {
                fault = Some(record.reason);
                break;
            }
            assert!(
                matches!(step, StepResult::Continue),
                "{name} {step:?} at {}",
                c.pc
            );
            ankald_bridge::service_literal(&mut c, &f);
            if c.pc == stop {
                break;
            }
        }
        if oversized || matches!(case, "invalid_word" | "forged_word") {
            assert_eq!(fault, Some(FaultReason::ControlFlowViolation));
            continue;
        }
        assert_eq!(fault, None, "{name}");
        assert_eq!(c.pc, stop);
        let expected = match name {
            "__ankaWordResult1_nullable_word" => {
                assert_eq!(c.r[9], 1);
                assert_eq!(c.r[6], 0);
                0
            }
            n if n.starts_with("__ankaWordResult") => {
                assert_eq!(c.r[9], u64::from(case.ends_with("_err")), "{case}");
                assert_eq!(c.r[6], 0, "inactive payload in {case}");
                if matches!(case, "round_word_ok" | "reverse_word_err" | "stale_word") {
                    37
                } else {
                    73
                }
            }
            "pair_borrow" | "dual_borrow" | "two_refs" | "null_argument" => 42,
            "__ankaRecord24_invoke_payload" => 115,
            "split_header" => 4,
            "pass_after_slice" | "nested_leaf" => 42,
            "follow_cycle" => 57,
            "pass_packet" if case == "packet_byte" => 113,
            "pass_packet" => 39,
            "row_result" => 31,
            "choose_row" if case == "row_left" => 31,
            "choose_row" => 67,
            "__ankaTags_absent_links" => 0,
            "second_byte" => 52,
            "row_count" => 1,
            "get_next" => 38,
            "manual_count" | "spilled_count" => 37,
            "__ankaTagged_maybe_state" if absent => 0,
            "captured_text" => 3,
            "step_reader" => 12,
            "optional_len" if case == "optional_absent" => 37,
            "optional_len" | "byte_count" | "field_span" => 3,
            "read_mixed" => {
                if case == "read_pointer" {
                    11
                } else {
                    42
                }
            }
            "__ankaNullableView_literal_tag" => {
                let (present, len, first) = match case {
                    "literal_tag_short" => (1, 2, 97),
                    "literal_tag_long" => (1, 5, 98),
                    _ => (0, 0, 0),
                };
                assert_eq!((c.r[6], c.r[9]), (present, len), "{case}");
                first
            }
            "__ankaTagged_choose_tag" if case == "choose_tag_first" => 51,
            "__ankaTagged_wrap_tag" => 73,
            "nested_reader" => 12,
            "same_cells" | "different_raw" => {
                u64::from(matches!(case, "same_cells" | "different_raw"))
            }
            "update_held" | "held_count" => 37,
            "counters" => 53,
            "literal_count" => 6,
            _ => 73,
        };
        assert_eq!(c.r[8], expected, "{name}");
        if name == "update_held" {
            assert_eq!(c.r[9], 95);
        }
        if name == "step_reader" {
            assert_eq!(c.r[9], 10);
        }
        if name == "__ankaTagged_project_mutable" {
            assert_eq!(c.r[9], 42);
        }
        if name == "__ankaTagged_identity_state" {
            assert_eq!(c.r[9], 99);
        }
    }
}

#[test]
fn link_rs031_forwarding() {
    let objects = named_objects("forwarding");
    let linker = ankald_bridge::bootstrap().unwrap();
    for case in [
        "update",
        "update_returned",
        "through_spill",
        "mixed_update",
        "pair_update",
        "array_len",
        "through_cell",
        "forwarded_link",
        "wrapped_update",
        "optional_update",
        "optional_null",
        "returned_update",
        "returned_null",
        "nested",
        "captured",
        "cut",
        "vector_len",
        "vector_capacity",
    ] {
        let name = match case {
            "forwarded_link" => "__ankaPopaque_u64_forwarded_link",
            "optional_null" => "optional_update",
            "returned_null" => "returned_update",
            _ => case,
        };
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.movi(6, 73);
        a.pwrite(6, 2, 1);
        let vector = matches!(name, "cut" | "vector_len" | "vector_capacity");
        let tag = if vector {
            32
        } else if name == "array_len" {
            48
        } else {
            16
        };
        let offset = if vector || name == "array_len" { 16 } else { 8 };
        if vector {
            a.movi(4, 2);
            a.pwrite(4, 0, 8);
        }
        a.pstore(2, 0, tag);
        a.movi(12, offset);
        a.padd(4, 0, 12);
        a.movi(6, if vector { 1 } else { 37 });
        a.pwrite(6, 4, 8);
        if matches!(name, "nested" | "through_cell") {
            a.plocal(2, 4);
            a.pstore(0, 2, if name == "through_cell" { 16 } else { 0 });
            a.pmov(0, 2);
        }
        let args: &[u64] = if case == "optional_null" {
            a.movi(0, 0);
            a.movi(1, 0);
            &[1001]
        } else if name == "returned_update" {
            a.movi(2, i32::from(case == "returned_update"));
            &[1001, 1]
        } else if matches!(name, "update" | "cut" | "update_returned") {
            a.movi(2, if vector { 0 } else { 95 });
            &[1001, 1]
        } else {
            &[1001]
        };
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        if case == "forwarded_link" {
            // Authenticate the returned pointer, then check the sibling word.
            a.pread(6, 0, 1);
            a.mov(0, 2);
        }
        a.plocal(2, 2);
        a.pload(4, 2, tag);
        a.pread(8, 4, 1);
        a.movi(12, offset);
        a.padd(4, 2, 12);
        a.pread(9, 4, 8);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let storage = match name {
            "array_len" => [80, 16, 16],
            "through_cell" => [48, 16, 32],
            _ => [48, 16, 16],
        };
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &storage).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| args,
                |s| {
                    if case == "forwarded_link" && s == name {
                        1001
                    } else {
                        1
                    }
                },
            )
            .unwrap(),
        )
        .unwrap();
        let mut modules = vec![main.as_slice()];
        add_reachable(&mut modules, &objects, name);
        let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
        for _ in 0..4096 {
            let step = c.step(&mut f);
            assert!(
                matches!(step, StepResult::Continue),
                "{name} {step:?} at {}",
                c.pc
            );
            ankald_bridge::service_literal(&mut c, &f);
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        if case == "forwarded_link" {
            assert_eq!(c.r[6], 73);
        }
        assert_eq!(c.r[8], 73);
        assert_eq!(
            [c.r[0], c.r[9]],
            match case {
                "optional_null" | "returned_null" => [71, 37],
                "mixed_update" | "pair_update" => [37, 95],
                "wrapped_update" | "optional_update" | "returned_update" => [37, 95],
                "update" | "through_spill" => [37, 95],
                "update_returned" => [99, 95],
                "array_len" => [2, 37],
                "cut" => [1, 0],
                "vector_len" => [1, 1],
                "vector_capacity" => [2, 1],
                _ => [37, 37],
            },
            "{name}"
        );
    }
}

#[test]
fn link_rs031_tagpair() {
    let objects = named_objects("tagpair");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaTags_forward_links";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    for (reg, value) in [(0, 37), (2, 73)] {
        a.movi(6, value);
        a.pwrite(6, reg, 1);
    }
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.pread(8, 0, 1);
    a.pread(9, 2, 1);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1001],
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut modules = vec![main.as_slice()];
    modules.extend(objects.values().map(Vec::as_slice));
    let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
    let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
    for _ in 0..4096 {
        let step = c.step(&mut f);
        assert!(
            matches!(step, StepResult::Continue),
            "{name} {step:?} at {}",
            c.pc
        );
        if c.pc == stop {
            break;
        }
    }
    assert_eq!(c.pc, stop);
    assert_eq!([c.r[8], c.r[9]], [73, 37]);
}

#[test]
fn link_rs031_displace() {
    let objects = named_objects("displace");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, offset, count) in [
        ("__ankaTagged_field", 8, 1),
        ("__ankaTagged_step", 24, 1),
        ("__ankaTagged_step", 24, 2),
        ("__ankaTagged_step", 24, 3),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(12, offset);
        a.padd(4, 0, 12);
        a.movi(6, 73);
        a.pwrite(6, 4, 8);
        a.movi(2, count);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        if count == 1 {
            a.pread(8, 0, 8);
        }

        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| if offset == 8 { &[1001] } else { &[1001, 1] },
                |s| if s == "main" { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut modules = vec![main.as_slice()];
        modules.extend(objects.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
        let mut fault = None;
        for _ in 0..4096 {
            let step = c.step(&mut f);
            ankald_bridge::service_literal(&mut c, &f);
            if let StepResult::Fault(f) = step {
                fault = Some(f.reason);
                break;
            }
            assert!(
                matches!(step, StepResult::Continue),
                "{name} {step:?} at {}",
                c.pc
            );
            if c.pc == stop {
                break;
            }
        }
        if count == 3 {
            assert_eq!(fault, Some(FaultReason::ControlFlowViolation));
            continue;
        }
        assert_eq!(fault, None);
        assert_eq!(c.pc, stop);
        if count == 1 {
            assert_eq!(c.r[8], 73);
        } else {
            assert_eq!(c.r[1], 48);
        }
    }
}

#[test]
fn link_rs031_dropabi_slice() {
    let modules = named_objects("dropabi");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (array, count, expected) in [
        (true, 2, vec![7, 19]),
        (false, 0, vec![]),
        (false, 1, vec![7]),
        (false, 2, vec![7, 19]),
        (false, 3, vec![]),
        (false, -1, vec![]),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        // The logical stride is 16. Each record also owns a tagged cell.
        for (index, value) in [(0, 7), (1, 19)] {
            let offset = index * if array { 16 } else { 32 };
            let tag = if array { 32 + index * 16 } else { offset + 16 };
            a.movi(12, offset);
            a.padd(4, 0, 12);
            a.movi(6, value);
            a.pwrite(6, 4, 8);
            a.pstore(0, 0, tag);
        }
        a.movi(2, count);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let name = if array {
            "release_array"
        } else {
            "release_slice"
        };
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[64]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| if array { &[1001] } else { &[1001, 1] },
                |s| if s == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend(modules.values().map(Vec::as_slice));
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
        let mut seen = vec![];
        let mut fault = None;
        for _ in 0..4096 {
            let pc = c.pc as usize;
            let ins = anka::anka64::isa::decode(u32::from_le_bytes(
                image.bytes[pc..pc + 4].try_into().unwrap(),
            ));
            if c.return_stack.len() == 5 && ins.desc.name == "pframe" {
                seen.push(c.r[0]);
            }
            if let StepResult::Fault(record) = c.step(&mut f) {
                fault = Some(record.reason);
                break;
            }
            ankald_bridge::service_literal(&mut c, &f);
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(seen, expected, "count {count}");
        if (0..=2).contains(&count) {
            assert_eq!(fault, None);
            assert_eq!(c.pc, stop);
        } else {
            assert_eq!(fault, Some(FaultReason::ControlFlowViolation));
        }
    }
}

#[test]
fn link_rs031_guarded_read() {
    let objects = named_objects("guarded_read");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaPopaque_u64_read_entry";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.movi(6, 73);
    a.pwrite(6, 2, 1);
    // Even the integer arm has a stale, readable tag.
    a.pstore(2, 0, 32);
    a.pwrite(8, 0, 8);
    a.movi(12, 16);
    a.padd(4, 0, 12);
    a.movi(6, 37);
    a.pwrite(6, 4, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.pread(6, 0, 1);
    a.add(0, 6, 2);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |s| if s == name { 1001 } else { 1 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut modules = vec![main.as_slice()];
    add_reachable(&mut modules, &objects, name);
    let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
    let run = |tag| execute_words(&image.bytes, image.code_size as usize, tag, 0, stop);
    assert_eq!(run(1), Ok(110));
    assert!(run(0).is_err());
    assert!(run(2).is_err());
}

#[test]
fn link_rs031_local_capture() {
    let objects = named_objects("local_capture");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, factor) in [("capture_pair", 1u64), ("capture_prefix", 2)] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.mov(0, 8);
        a.plocal(2, 2);
        a.plocal(4, 3);
        a.pstore(4, 2, 0);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            typed_module(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                &[1, 1001],
            )
            .unwrap(),
        )
        .unwrap();
        let mut modules = vec![main.as_slice()];
        add_reachable(&mut modules, &objects, name);
        let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
        for x in [0u64, 37, u64::MAX] {
            assert_eq!(
                execute_words(&image.bytes, image.code_size as usize, x, 0, stop),
                Ok(x.wrapping_mul(factor).wrapping_add(5))
            );
        }
    }
}

#[test]
fn link_rs031_byte_result() {
    let objects = named_objects("byte_result");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["owned", "borrowed", "inspect"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        let signature: &[u64] = if name == "inspect" {
            a.movi(6, 13);
            a.pwrite(6, 0, 1);
            a.mov(2, 8);
            a.mov(3, 9);
            &[1001, 1, 1]
        } else {
            // Keep a stale tag in Err. The same two words are the span
            // and length in Ok, but ordinary integers in Err.
            a.plocal(2, 3);
            a.movi(6, 13);
            a.pwrite(6, 2, 1);
            a.pstore(2, 0, 32);
            a.pwrite(8, 0, 8);
            a.movi(12, 8);
            a.padd(4, 0, 12);
            a.movi(6, 4);
            a.pwrite(6, 4, 8);
            a.movi(12, 16);
            a.padd(4, 0, 12);
            a.pwrite(9, 4, 8);
            &[1001]
        };
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            typed_module(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                signature,
            )
            .unwrap(),
        )
        .unwrap();
        let mut modules = vec![main.as_slice()];
        add_reachable(&mut modules, &objects, name);
        let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
        let run = |x, y| execute_words(&image.bytes, image.code_size as usize, x, y, stop);
        if name == "inspect" {
            assert_eq!(run(0, 0), Ok(0));
            assert_eq!(run(3, 0), Ok(32));
            assert_eq!(run(3, 37), Ok(88));
        } else {
            assert_eq!(run(0, 4), Ok(17));
            assert_eq!(run(1, 37), Ok(41));
            assert!(run(0, 5).is_err());
            if name == "owned" {
                assert!(run(2, 3).is_err());
            } else {
                // The borrowed match reaches rustc's invalid-tag trap.
                let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 2, 3);
                for _ in 0..1024 {
                    assert!(matches!(c.step(&mut f), StepResult::Continue));
                    if ankald_bridge::exit_status(&c).is_some() {
                        break;
                    }
                }
                assert_eq!(ankald_bridge::exit_status(&c), Some(101));
            }
        }
    }
}

#[test]
fn link_rs031_nested_slice() {
    let objects = named_objects("nested_slice");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, null) in [
        ("advance", false),
        ("inspect_choice", false),
        ("optional_state", false),
        ("optional_state", true),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.movi(6, 13);
        a.pwrite(6, 2, 1);
        // Only the tag and count are initialized in the erased record.
        let wrapper = name == "optional_state";
        a.pstore(2, 0, if wrapper { 16 } else { 32 });
        if !wrapper {
            a.pwrite(8, 0, 8);
        }
        a.movi(12, if wrapper { 8 } else { 16 });
        a.padd(4, 0, 12);
        a.pwrite(9, 4, 8);
        if null {
            a.movi(0, 0);
            a.movi(1, 0);
        }
        let signature: &[u64] = if name == "advance" {
            a.plocal(2, 4);
            a.movi(6, 29);
            a.pwrite(6, 2, 1);
            a.movi(4, 5);
            &[1001, 1001, 1]
        } else {
            &[1001]
        };
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            typed_module(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 16, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                signature,
            )
            .unwrap(),
        )
        .unwrap();
        let mut modules = vec![main.as_slice()];
        add_reachable(&mut modules, &objects, name);
        let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
        let run = |x, y| execute_words(&image.bytes, image.code_size as usize, x, y, stop);
        if name == "advance" {
            assert_eq!(run(7, 3), Ok(44));
            assert_eq!(run(7, 0), Ok(41));
            assert!(run(7, 17).is_err());
        } else if null {
            assert_eq!(run(0, 17), Ok(77));
        } else {
            assert_eq!(run(0, 3), Ok(16));
            assert_eq!(run(0, 0), Ok(0));
            assert!(run(0, 17).is_err());
            if !wrapper {
                assert_eq!(run(1, 17), Ok(9));
            }
        }
    }
}

#[test]
fn link_rs031_niche_result() {
    let objects = named_objects("niche_result");
    let linker = ankald_bridge::bootstrap().unwrap();
    for error in [true, false] {
        let name = "__ankaRecord16_pass";
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.plocal(4, 4);
        a.movi(6, 13);
        a.pwrite(6, 4, 1);
        a.movi(6, 0);
        a.movi(7, 0);
        a.pstore(if error { 4 } else { 6 }, 2, 16);
        // Leave a stale protected pointer alongside the Err length.
        a.pstore(4, 2, 32);
        a.movi(12, 8);
        a.padd(10, 2, 12);
        a.pwrite(8, 10, 8);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 2);
        a.pload(4, 2, if error { 16 } else { 32 });
        a.pread(0, 4, 1);
        if error {
            a.movi(12, 8);
            a.padd(10, 2, 12);
            a.pread(6, 10, 8);
            a.add(0, 0, 6);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 48, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1001],
                |s| if s == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut modules = vec![main.as_slice()];
        add_reachable(&mut modules, &objects, name);
        let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
        let run = |x| execute_words(&image.bytes, image.code_size as usize, x, 0, stop);
        assert_eq!(run(7), Ok(if error { 20 } else { 13 }));
        assert_eq!(run(0), Ok(13));
    }
}

#[test]
fn link_rs031_handle() {
    let objects = named_objects("handle");
    let linker = ankald_bridge::bootstrap().unwrap();
    for error in [true, false] {
        let name = "__ankaRecord24_take_handle";
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.plocal(4, 4);
        a.movi(6, 13);
        a.pwrite(6, 4, 1);
        a.movi(6, 0);
        a.movi(7, 0);
        a.pstore(if error { 6 } else { 4 }, 2, 32);
        // The second tag is stale on Ok. Its logical word is the height.
        a.pstore(4, 2, 48);
        for (offset, reg) in [(8, 8), (16, 9)] {
            a.movi(12, offset);
            a.padd(10, 2, 12);
            a.pwrite(reg, 10, 8);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 2);
        a.pload(4, 2, 32);
        if error {
            a.or(0, 4, 5);
        } else {
            a.pread(0, 4, 1);
            for offset in [8, 16] {
                a.movi(12, offset);
                a.padd(10, 2, 12);
                a.pread(6, 10, 8);
                a.add(0, 0, 0);
                a.add(0, 0, 6);
            }
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 64, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1001],
                |s| if s == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut modules = vec![main.as_slice()];
        add_reachable(&mut modules, &objects, name);
        let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
        let run = |height, index| {
            execute_words(&image.bytes, image.code_size as usize, height, index, stop)
        };
        assert_eq!(run(7, 19), Ok(if error { 0 } else { 85 }));
        assert_eq!(run(0, 0), Ok(if error { 0 } else { 52 }));
    }
}

#[test]
fn link_rs031_rawmap() {
    let objects = named_objects("rawmap");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "install";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.plocal(4, 4);
    a.movi(6, 13);
    a.pwrite(6, 2, 1);
    a.movi(6, 37);
    a.pwrite(6, 4, 1);
    // The receiver's sidecar is at 64, the temporary's at 48.
    a.pstore(4, 0, 64);
    a.pwrite(8, 0, 8);
    a.movi(12, 40);
    a.padd(10, 0, 12);
    a.pwrite(9, 10, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.mov(7, 0);
    a.plocal(2, 2);
    a.pload(4, 2, 64);
    a.pread(0, 4, 1);
    a.add(0, 0, 7);
    a.pread(6, 2, 8);
    a.add(0, 0, 6);
    a.movi(12, 40);
    a.padd(10, 2, 12);
    a.pread(6, 10, 8);
    a.add(0, 0, 6);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[80, 16, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1001],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let mut modules = vec![main.as_slice()];
    add_reachable(&mut modules, &objects, name);
    let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
    let run = |tag| execute_words(&image.bytes, image.code_size as usize, tag, 5, stop);
    assert_eq!(run(0), Ok(26));
    assert_eq!(run(1), Ok(43));
}

#[test]
fn link_rs031_uninit_write() {
    let objects = named_objects("uninit_write");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaTagged_advance";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.movi(6, 13);
    a.pwrite(6, 0, 1);
    a.movi(12, 16);
    a.padd(4, 0, 12);
    a.movi(6, 37);
    a.pwrite(6, 4, 1);
    a.mov(2, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.pread(0, 0, 1);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[64]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1],
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut modules = vec![main.as_slice()];
    add_reachable(&mut modules, &objects, name);
    let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
    let run = |n| execute_words(&image.bytes, image.code_size as usize, n, 0, stop);
    assert_eq!(run(1), Ok(13));
    assert_eq!(run(2), Ok(37));
}

#[test]
fn link_rs031_char_record() {
    let modules = named_objects("char_record");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "owned";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.pstore(2, 0, 32);
    a.movi(6, 0);
    for (at, width) in [(16, 8), (24, 4), (28, 1)] {
        a.movi(12, at);
        a.padd(4, 0, 12);
        a.pwrite(6, 4, width);
    }
    a.movi(12, 8);
    a.padd(4, 0, 12);
    a.pwrite(8, 4, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    let run = |n| execute_words(&image.bytes, image.code_size as usize, n, 0, stop);
    assert_eq!(run(0), Ok(0));
    assert_eq!(run(7), Ok(7));
    assert_eq!(run(16), Ok(16));
}

#[test]
fn link_rs031_recursive_pointer() {
    let modules = named_objects("median");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["__ankaThin8_select", "__ankaTagged_erased"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.mov(6, 8);
        a.mov(7, 9);
        for (reg, slot, word) in [(0, 2, 17), (2, 3, 31), (4, 4, 53)] {
            a.plocal(reg, slot);
            a.movi(12, word);
            a.pwrite(12, reg, 8);
            if name == "__ankaTagged_erased" {
                a.pstore(reg, reg, 16);
            }
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.pread(0, 0, 8);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 32, 32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1001, 1001, 1, 1],
                |s| if s == name { 1001 } else { 1 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        for depth in 0..=2 {
            for choice in 0..3 {
                // Each level rotates the choices once per selected index.
                let expected = [17, 31, 53][((depth + 1) * choice % 3) as usize];
                assert_eq!(
                    run_image_limit(
                        &image.bytes,
                        image.code_size as usize,
                        depth,
                        choice,
                        stop,
                        FaultReason::ControlFlowViolation,
                        20000
                    ),
                    Ok(expected),
                    "{name} depth={depth} choice={choice}"
                );
            }
        }
    }
}

#[test]
fn link_rs031_authority() {
    let modules = named_objects("authority");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, tags, expected) in [
        ("both", &[1001, 1001][..], 1),
        ("singleton", &[1001, 1], 1),
        ("residue", &[1001], 8),
        ("indirect", &[1001], 8),
        ("aligned", &[], 47),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(12, 8);
        a.padd(0, 0, 12);
        if name == "both" {
            a.plocal(2, 3);
            for reg in [0, 2] {
                a.padd(4, reg, 12);
                a.pwrite(8, 4, 8);
            }
        } else if name == "singleton" {
            a.movi(2, 3);
            a.movi(6, 0x4142);
            a.pwrite(6, 0, 8);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 32]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| tags,
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut objects = vec![main.as_slice()];
        add_reachable(&mut objects, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
        assert_eq!(
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                41,
                0,
                stop,
                FaultReason::ControlFlowViolation,
                10000
            ),
            Ok(expected),
            "{name}"
        );
    }
}

#[test]
fn link_rs031_cells() {
    let modules = named_objects("cells");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, expected) in [
        ("relay", 37),
        ("relay_text", 5),
        ("relay_slot", 10),
        ("relay_slice", 7),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        if matches!(name, "relay_text" | "relay_slot") {
            a.plocal(2, 3);
            a.pstore(2, 0, 16);
            a.movi(4, 5);
            a.pwrite(4, 0, 8);
            a.movi(12, 8);
            a.padd(6, 0, 12);
            a.pwrite(4, 6, 8);
        }
        if name == "relay_slice" {
            a.movi(2, 7);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| {
                    if name == "relay_slice" {
                        &[1001, 1]
                    } else {
                        &[1001]
                    }
                },
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut objects = vec![main.as_slice()];
        add_reachable(&mut objects, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(expected),
            "{name}"
        );
    }
}

#[test]
fn link_rs031_compact() {
    let modules = named_objects("compact");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, tag, same) in [
        ("compare_input", None, true),
        ("compare_input", None, false),
        ("compare", None, true),
        ("compare", None, false),
        ("compare_choice", Some(0), true),
        ("compare_choice", Some(1), false),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(4, 4);
        for slot in [2, 3] {
            a.plocal(0, slot);
            a.pstore(4, 0, 32);
            if let Some(value) = tag {
                a.movi(8, value);
                a.pwrite(8, 0, 8);
            }
            a.movi(12, if tag.is_some() { 16 } else { 8 });
            a.padd(6, 0, 12);
            a.movi(8, slot as i32);
            a.pwrite(8, 6, 8);
        }
        a.plocal(0, 2);
        a.plocal(2, if same { 2 } else { 3 });
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 48, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1001],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut objects = vec![main.as_slice()];
        add_reachable(&mut objects, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
        let depth = if tag.is_some() { 5 } else { 3 };
        let mut observed = None;
        for _ in 0..1024 {
            let pc = c.pc as usize;
            // Choice adds a reference comparison and a derived comparison before <&Field>::eq calls Field::eq.
            if c.return_stack.len() == depth && observed.is_none() {
                observed = Some(c.r[0..2] == c.r[2..4]);
            }
            let step = c.step(&mut f);
            assert!(matches!(step, StepResult::Continue), "{pc} {step:?}");
            ankald_bridge::service_literal(&mut c, &f);
            if c.pc == stop {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        assert!(c.return_stack.is_empty());
        assert_eq!(observed, Some(same));
        assert_eq!(c.r[0], u64::from(same));
    }

    for (present, key, expected) in [(true, 7, 41), (true, 8, 0), (false, 7, 0)] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(4, key);
        a.pwrite(4, 0, 4);
        a.movi(12, 4);
        a.padd(6, 0, 12);
        a.movi(4, 41);
        a.pwrite(4, 6, 4);
        if !present {
            a.movi(0, 0);
            a.movi(1, 0);
        }
        a.movi(2, i32::from(present));
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[("select", site)],
                &[],
                |_| &[1001, 1],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut objects = vec![main.as_slice()];
        add_reachable(&mut objects, &modules, "select");
        let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(expected)
        );
    }
}

#[test]
fn link_rs031_edge_copy() {
    let modules = named_objects("edge_copy");
    let linker = ankald_bridge::bootstrap().unwrap();
    // A single backing allocation exercises disjoint, adjacent and overlapping ranges.
    for (offset, src_len, dst_len, count, expected) in [
        (32, 2, 2, 2, Some(12125)),
        (32, 2, 2, 1, Some(12145)),
        (32, 2, 2, 0, Some(12345)),
        (16, 2, 2, 2, None),
        (0, 2, 2, 2, None),
        (32, 1, 2, 2, None),
        (32, 2, 1, 2, None),
        (32, 2, 2, 1 << 61, None),
    ] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        for k in 0..5 {
            a.plocal(4, 3 + k);
            a.movi(6, k as i32 + 1);
            a.pwrite(6, 4, 1);
            a.pstore(4, 0, 16 * k as i32);
        }
        a.movi(2, src_len);
        a.movi(12, offset);
        a.padd(4, 0, 12);
        a.movi(6, dst_len);
        a.mov(7, 8);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 2);
        a.movi(0, 0);
        a.movi(12, 10);
        for k in 0..5 {
            a.pload(4, 2, k * 16);
            a.pread(6, 4, 1);
            a.mul(0, 0, 12);
            a.add(0, 0, 6);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[80, 16, 16, 16, 16, 16]).unwrap(),
                "main",
                &[("move_edges", site)],
                &[],
                |_| &[1001, 1, 1001, 1, 1],
                |name| if name == "move_edges" { 3 } else { 1 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut objects = vec![main.as_slice()];
        add_reachable(&mut objects, &modules, "move_edges");
        let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
        let result = execute_words(&image.bytes, image.code_size as usize, count, 0, stop);
        assert_eq!(
            result.ok(),
            expected,
            "{offset} {src_len} {dst_len} {count}"
        );
    }
}

#[test]
fn link_rs031_branch_copy() {
    let modules = named_objects("edge_copy");
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    for slot in [2, 3] {
        a.plocal(0, slot);
        for k in 0..5 {
            a.plocal(4, 4 + k + 5 * (slot - 2));
            a.movi(6, (k + 5 * (slot - 2)) as i32);
            a.pwrite(6, 4, 1);
            a.pstore(4, 0, 48 + 16 * k as i32);
        }
    }
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(2, 3);
    a.movi(0, 0);
    a.movi(12, 10);
    for k in 0..5 {
        a.pload(4, 2, 48 + k * 16);
        a.pread(6, 4, 1);
        a.mul(0, 0, 12);
        a.add(0, 0, 6);
    }
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[128, 128, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16])
                .unwrap(),
            "main",
            &[("move_branch", site)],
            &[],
            |_| &[1001, 1001],
            |name| if name == "move_branch" { 3 } else { 1 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &modules, "move_branch");
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(52389)
    );
}

#[test]
fn link_rs031_string_copy() {
    use anka::anka64::isa::Cond;
    let modules = named_objects("string_copy");
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    // The 152-byte payload has seven sidecars, starting with the parent.
    // Make every scalar and tag distinguishable. Value 1 in the source
    // is None with a stale tag, and overwrites a live destination.
    for slot in [2, 3] {
        a.plocal(0, slot);
        for i in 0..7 {
            let id = (slot - 2) * 7 + i;
            a.plocal(4, 4 + id);
            a.movi(6, id as i32 + 1);
            a.pwrite(6, 4, 1);
            a.pstore(4, 0, 160 + i as i32 * 16);
            if i != 0 {
                for offset in [0, 16] {
                    a.movi(12, 8 + (i as i32 - 1) * 24 + offset);
                    a.padd(4, 0, 12);
                    a.movi(6, 40 + id as i32 - offset);
                    if id == 5 && offset == 0 {
                        a.movi(6, 1);
                        a.movi(12, 63);
                        a.shl(6, 6, 12);
                    }
                    a.pwrite(6, 4, 8);
                }
            }
        }
    }
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.cmpi(9, 0);
    a.bcc(Cond::Eq, 2);
    a.pmov(2, 0);
    a.mov(4, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    let check = |a: &mut Asm64| {
        a.bcc(Cond::Eq, 3);
        a.movi(8, 0);
        a.pread(8, 8, 1);
    };
    for (slot, ids) in [(2, [0, 1, 2, 3, 4, 5, 6]), (3, [7, 2, 3, 10, 11, 4, 5])] {
        a.plocal(2, slot);
        for (i, id) in ids.into_iter().enumerate() {
            a.pload(4, 2, 160 + i as i32 * 16);
            if slot == 3 && id == 5 {
                a.or(6, 4, 5);
                a.cmpi(6, 0);
            } else {
                a.pread(6, 4, 1);
                a.cmpi(6, id + 1);
            }
            check(&mut a);
            if i == 0 {
                continue;
            }
            for offset in [0, 16] {
                a.movi(12, 8 + (i as i32 - 1) * 24 + offset);
                a.padd(4, 2, 12);
                a.pread(6, 4, 8);
                if id == 5 && offset == 0 {
                    a.movi(10, 1);
                    a.movi(12, 63);
                    a.shl(10, 10, 12);
                    a.cmp(6, 10);
                } else {
                    a.cmpi(6, 40 + if slot == 3 && id == 5 { 13 } else { id } - offset);
                }
                check(&mut a);
            }
        }
    }
    a.movi(0, 1);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let mut sizes = [16; 16];
    sizes[..2].fill(272);
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &sizes).unwrap(),
            "main",
            &[("move_strings", site)],
            &[],
            |_| &[1001, 1001, 1],
            |name| if name == "move_strings" { 3 } else { 1 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut objects = vec![main.as_slice()];
    add_reachable(&mut objects, &modules, "move_strings");
    let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
    assert_eq!(
        run_image_limit(
            &image.bytes,
            image.code_size as usize,
            2,
            0,
            stop,
            FaultReason::ControlFlowViolation,
            8192
        ),
        Ok(1)
    );
    // Check faults inside the callee, before any caller verification.
    for (n, alias, depth) in [
        (0, 0, 0),
        (2, 1, 3),
        (3, 0, 2),
        (1 << 61, 0, 2),
        (u64::MAX, 0, 2),
    ] {
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, n, alias);
        let mut seen = None;
        for _ in 0..8192 {
            match c.step(&mut f) {
                StepResult::Continue => ankald_bridge::service_literal(&mut c, &f),
                StepResult::Fault(fault) => {
                    assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                    seen = Some(c.return_stack.len());
                    break;
                }
                step => panic!("{step:?}"),
            }
            if c.pc == site + 4 && c.return_stack.is_empty() {
                seen = Some(0);
                break;
            }
        }
        assert_eq!(seen, Some(depth), "count {n}, alias {alias}");
    }
}

#[test]
fn link_rs031_move_copy() {
    let modules = named_objects("move_copy");
    let linker = ankald_bridge::bootstrap().unwrap();
    use anka::anka64::isa::Cond;
    // Tag table, separately tagged records, and the two leaf projections.
    for (target, size, first, width) in [
        ("shift_edges", 80, 0, 16),
        ("shift_parent", 160, 80, 16),
        ("shift_keys", 208, 128, 16),
        ("shift_values", 208, 128, 16),
    ] {
        let optional = target == "shift_values";
        let strings = first == 128;
        // One exclusive slice, including a live neighbor outside its logical extent.
        for (from, to, count, expected) in [
            (0, 1, 3, Some(11235)),
            (1, 0, 3, Some(23445)),
            (1, 1, 3, Some(12345)),
            (0, 2, 2, Some(12125)),
            (4, 4, 0, Some(12345)),
            (0, 2, 3, None),
            (2, 0, 3, None),
            (5, 0, 0, None),
            (0, 0, 1 << 61, None),
        ] {
            let mut a = Asm64::new();
            a.pframe(0);
            a.plocal(0, 2);
            for k in 0..5 {
                a.plocal(4, 3 + k);
                a.movi(6, k as i32 + 1);
                a.pwrite(6, 4, 1);
                let k = k as i32;
                a.pstore(4, 0, first + width * k);
                if first != 0 {
                    a.movi(12, if strings { k * 24 + 16 } else { k * 16 + 8 });
                    a.padd(2, 0, 12);
                    a.movi(6, 20 + k);
                    a.pwrite(6, 2, 8);
                }
                if strings {
                    a.movi(12, k * 24);
                    a.padd(2, 0, 12);
                    a.movi(6, 40 + k);
                    if optional && k == 1 {
                        a.movi(6, 1);
                        a.movi(12, 63);
                        a.shl(6, 6, 12);
                    }
                    a.pwrite(6, 2, 8);
                    a.movi(12, 8);
                    a.padd(2, 2, 12);
                    a.movi(6, 5 - k);
                    a.movi(12, 16);
                    a.shl(6, 6, 12);
                    a.movi(12, first - 8 * k + i32::from(optional));
                    a.or(6, 6, 12);
                    a.pwrite(6, 2, 8);
                }
            }
            if first == 80 {
                a.movi(2, from);
                a.movi(3, to);
                a.mov(4, 8);
            } else {
                a.movi(2, 4);
                a.movi(3, from);
                a.movi(4, to);
                a.mov(5, 8);
            }
            a.movi(10, 0);
            a.movi(11, 0);
            let site = a.here() as u64 * 4;
            a.call(0);
            a.plocal(2, 2);
            let check = |a: &mut Asm64| {
                a.bcc(Cond::Eq, 3);
                a.movi(8, 0);
                a.pread(8, 8, 1);
            };
            for k in 0..5 {
                let id = expected.unwrap_or(12345) / 10i32.pow((4 - k) as u32) % 10 - 1;
                a.pload(4, 2, first + k * width);
                if optional && id == 1 && id != k {
                    // A stale tag behind None must never become live.
                    a.or(6, 4, 5);
                    a.cmpi(6, 0);
                } else {
                    a.pread(6, 4, 1);
                    a.cmpi(6, id + 1);
                }
                check(&mut a);
                if first != 0 {
                    a.movi(12, if strings { k * 24 + 16 } else { k * 16 + 8 });
                    a.padd(4, 2, 12);
                    a.pread(6, 4, 8);
                    a.cmpi(6, 20 + if optional && id == 1 { k } else { id });
                    check(&mut a);
                }
                if strings {
                    a.movi(12, k * 24);
                    a.padd(4, 2, 12);
                    a.pread(6, 4, 8);
                    if optional && id == 1 {
                        a.movi(10, 1);
                        a.movi(12, 63);
                        a.shl(10, 10, 12);
                        a.cmp(6, 10);
                    } else {
                        a.cmpi(6, 40 + id);
                    }
                    check(&mut a);
                }
            }
            a.movi(0, 1);
            a.punframe();
            let stop = a.here() as u64 * 4;
            a.ret();
            let main = super::rs02::tc144(
                super::typed_calls(
                    &a.to_bytes(),
                    &Frame::with_storage(1, 1, &[size, 16, 16, 16, 16, 16]).unwrap(),
                    "main",
                    &[(target, site)],
                    &[],
                    |_| {
                        if first == 80 {
                            &[1001, 1, 1, 1]
                        } else {
                            &[1001, 1, 1, 1, 1]
                        }
                    },
                    |name| if name == target { 3 } else { 1 },
                )
                .unwrap(),
            )
            .unwrap();
            let mut objects = vec![main.as_slice()];
            add_reachable(&mut objects, &modules, target);
            let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
            let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, count, 0);
            let mut observed = None;
            for _ in 0..8192 {
                match c.step(&mut f) {
                    StepResult::Continue => ankald_bridge::service_literal(&mut c, &f),
                    StepResult::Fault(fault) => {
                        assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                        observed = Some(c.return_stack.len());
                        break;
                    }
                    step => panic!("{step:?}"),
                }
                if c.pc == stop {
                    assert!(c.return_stack.is_empty());
                    observed = Some(0);
                    break;
                }
            }
            assert_eq!(
                observed,
                Some(if expected.is_some() {
                    0
                } else if first == 80 {
                    2
                } else {
                    1
                }),
                "{target} {from} {to} {count}"
            );
        }
    }
}

#[test]
fn link_rs031_insert_remove() {
    use anka::anka64::isa::Cond;
    let modules = named_objects("insert_remove");
    let linker = ankald_bridge::bootstrap().unwrap();
    for (target, remove, edge) in [
        ("insert_entry", false, false),
        ("insert_edge", false, true),
        ("__ankaRecord24vec_remove_entry", true, false),
    ] {
        let tag = if edge { 0 } else { 128 };
        let args: &[u64] = if remove {
            &[1001, 1001, 1, 1]
        } else {
            &[1001, 1, 1, 1001]
        };
        for index in [1, 3] {
            let mut a = Asm64::new();
            a.pframe(0);
            // One extra live neighbor beyond the four-element logical slice.
            a.plocal(0, 2);
            for k in 0..5 {
                a.plocal(4, 4 + k as u32);
                a.movi(6, 1 + k);
                a.pwrite(6, 4, 1);
                a.pstore(4, 0, tag + 16 * k);
                if !edge {
                    for j in [0, 8, 16] {
                        a.movi(12, 24 * k + j);
                        a.padd(4, 0, 12);
                        a.movi(6, 40 + k + j);
                        if j == 8 {
                            a.movi(6, 5 - k);
                            a.movi(12, 16);
                            a.shl(6, 6, 12);
                            a.movi(12, tag - 8 * k);
                            a.or(6, 6, 12);
                        }
                        a.pwrite(6, 4, 8);
                    }
                }
            }
            if remove {
                a.plocal(0, 3);
                a.plocal(2, 2);

                a.movi(4, 4);
                a.mov(5, 8);
            } else {
                a.plocal(4, 9);
                a.movi(6, 6);
                a.pwrite(6, 4, 1);
                if !edge {
                    a.plocal(2, 3);
                    a.pstore(4, 2, 32);
                    a.movi(6, 45);
                    a.pwrite(6, 2, 8);
                    a.movi(12, 16);
                    a.padd(4, 2, 12);
                    a.movi(6, 61);
                    a.pwrite(6, 4, 8);
                    a.pmov(4, 2);
                }

                a.movi(2, 4);
                a.mov(3, 8);
            }
            a.movi(10, 0);
            a.movi(11, 0);
            let site = a.here() as u64 * 4;
            a.call(0);
            let check = |a: &mut Asm64| {
                a.bcc(Cond::Eq, 3);
                a.movi(8, 0);
                a.pread(8, 8, 1);
            };
            a.plocal(2, 2);
            for k in 0..5 {
                let id = match (remove, k) {
                    (_, 4) => 4,
                    (false, k) if k == index => 5,
                    (false, k) if k > index => k - 1,
                    (true, k) if k >= index && k < 3 => k + 1,
                    _ => k,
                };
                a.pload(4, 2, tag + k * 16);
                a.pread(6, 4, 1);
                a.cmpi(6, id + 1);
                check(&mut a);
                if !edge {
                    for j in [0, 16] {
                        a.movi(12, k * 24 + j);
                        a.padd(4, 2, 12);
                        a.pread(6, 4, 8);
                        a.cmpi(6, 40 + id + j);
                        check(&mut a);
                    }
                }
            }
            if remove {
                a.plocal(2, 3);
                a.pload(4, 2, 32);
                a.pread(6, 4, 1);
                a.cmpi(6, 1 + index);
                check(&mut a);
                a.pread(6, 2, 8);
                a.cmpi(6, 40 + index);
                check(&mut a);
                a.movi(12, 16);
                a.padd(4, 2, 12);
                a.pread(6, 4, 8);
                a.cmpi(6, 56 + index);
                check(&mut a);
            }
            a.movi(0, 1);
            a.punframe();
            let stop = a.here() as u64 * 4;
            a.ret();
            let main = super::rs02::tc144(
                super::typed_calls(
                    &a.to_bytes(),
                    &Frame::with_storage(1, 1, &[208, 48, 16, 16, 16, 16, 16, 16]).unwrap(),
                    "main",
                    &[(target, site)],
                    &[],
                    |_| args,
                    |n| if n == "main" { 1 } else { 3 },
                )
                .unwrap(),
            )
            .unwrap();
            let mut objects = vec![main.as_slice()];
            add_reachable(&mut objects, &modules, target);
            let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
            for (idx, depth) in [(index as u64, 0), (4, 1), (5, 1), (u64::MAX, 1)] {
                let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, idx, 0);
                let mut observed = None;
                for _ in 0..8192 {
                    match c.step(&mut f) {
                        StepResult::Continue => ankald_bridge::service_literal(&mut c, &f),
                        StepResult::Fault(fault) => {
                            assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                            // The failure must precede the receiver call and caller checks.
                            assert!(!c.return_stack.is_empty(), "{target} index {idx}");
                            observed = Some(c.return_stack.len());
                            break;
                        }
                        step => panic!("{step:?}"),
                    }
                    if c.pc == stop {
                        assert!(c.return_stack.is_empty());
                        observed = Some(0);
                        break;
                    }
                }
                assert_eq!(observed, Some(depth), "{target} index {idx}");
            }
        }
    }
}

#[test]
fn link_rs031_insert_remove_mixed() {
    use anka::anka64::isa::Cond;
    let modules = named_objects("insert_remove");
    let linker = ankald_bridge::bootstrap().unwrap();
    let target = "insert_mixed";
    for arm in [0, 1] {
        let scalar = 8 + 8 * arm;
        let tag = 48 - 16 * arm;
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        // One element with the tag table immediately after the payload.
        a.movi(12, 4);
        a.padd(2, 0, 12);
        a.movi(6, (1 << 16) + 32);
        a.pwrite(6, 2, 4);
        a.plocal(4, 3);
        a.movi(6, arm);
        a.pwrite(6, 4, 1);
        a.movi(12, scalar);
        a.padd(2, 4, 12);
        a.movi(6, 37);
        a.pwrite(6, 2, 8);
        a.plocal(2, 4);
        a.movi(6, 91);
        a.pwrite(6, 2, 1);
        a.pstore(2, 4, tag);
        a.movi(2, 1);
        a.movi(3, 0);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 2);
        a.pload(4, 2, tag);
        a.pread(6, 4, 1);
        a.cmpi(6, 91);
        a.bcc(Cond::Eq, 3);
        a.movi(8, 0);
        a.pread(8, 8, 1);
        a.movi(12, scalar);
        a.padd(4, 2, 12);
        a.pread(0, 4, 8);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[64, 64, 16]).unwrap(),
                "main",
                &[(target, site)],
                &[],
                |_| &[1001, 1, 1, 1001],
                |n| if n == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut objects = vec![main.as_slice()];
        add_reachable(&mut objects, &modules, target);
        let image = ankald_bridge::link_modules(&linker, &objects).unwrap();
        assert_eq!(
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                0,
                0,
                stop,
                FaultReason::ControlFlowViolation,
                8192
            ),
            Ok(37),
            "arm {arm}"
        );
    }
}

// A leaf and an internal node share a logical prefix. Only the selected
// parent tag is initialized. Check both the direct and captured heights.
#[test]
fn link_rs031_parent_height() {
    let linker = ankald_bridge::bootstrap().unwrap();
    for (height, size, offset) in [(0, 48, 32), (3, 144, 128)] {
        let frame = Frame::with_storage(1, 1, &[size, 16, 16, 16, 16]).unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(2, 2);
        a.plocal(4, 3);
        a.pstore(2, 4, 0);
        a.plocal(4, 4);
        a.movi(6, height);
        a.pwrite(6, 4, 8);
        a.plocal(6, 5);
        a.pstore(4, 6, 0);
        a.plocal(4, 6);
        a.movi(6, 37);
        a.pwrite(6, 4, 1);
        a.pstore(4, 2, offset);
        super::rs02::parent_probe(&mut a, false);
        a.pread(2, 0, 1);
        super::rs02::parent_probe(&mut a, true);
        a.pread(4, 0, 1);
        a.add(0, 2, 4);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let object = typed_module(&a.to_bytes(), &frame, "main", &[], &[], &[]).unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&object]).unwrap();
        assert_eq!(execute(&image.bytes, image.code_size as usize, 0, 0, stop), Ok(74));
    }
}

/// The protected pointer pair is also the Result niche. Denial must clear
/// both halves, and success must include writable space for the last tag.
#[test]
fn link_rs031_uninit_box() {
    use super::rs02::{AllocOp, Returns};
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "try_new_uninit_in";
    for bytes in [912, 1200] {
        let leaf = AllocOp::TryBox { bytes, align: 16 }
            .emit(name, &[], &Returns::TaggedPointer, false, true)
            .unwrap();
        for deny in [false, true] {
            let mut a = Asm64::new();
            a.pframe(0);
            let site = a.here() as u64 * 4;
            a.call(0);
            a.or(6, 0, 1);
            if !deny {
                a.movi(12, bytes as i32 - 16);
                a.padd(8, 0, 12);
                a.pstore(0, 8, 0);
                a.pload(4, 8, 0);
                a.movi(12, 73);
                a.pwrite(12, 4, 2);
                a.pread(6, 0, 2);
            }
            a.punframe();
            let stop = a.here() as u64 * 4;
            a.ret();
            let main = super::rs02::tc144(
                super::typed_calls(
                    &a.to_bytes(),
                    &Frame::independent(),
                    "main",
                    &[(name, site)],
                    &[],
                    |_| &[],
                    |n| if n == "main" { 1 } else { 1001 },
                )
                .unwrap(),
            )
            .unwrap();
            let image = ankald_bridge::link_modules(&linker, &[&main, &leaf]).unwrap();
            let f = ankald_bridge::collection_fabric(PAGE + stack_range(&image.bytes).end as usize);
            let (mut c, mut f) =
                machine_with_fabric(&image.bytes, image.code_size as usize, 0, 0, f);
            let mut requests = vec![];
            for _ in 0..1000 {
                assert!(matches!(c.step(&mut f), StepResult::Continue));
                if let Some(req) = ankald_bridge::service_collection(&mut c, &mut f, deny) {
                    requests.push(req);
                }
                if c.pc == stop {
                    break;
                }
            }
            assert_eq!(c.pc, stop);
            assert!(c.return_stack.is_empty());
            assert_eq!(requests, [(u64::from(bytes), 16)]);
            assert_eq!(c.r[6], if deny { 0 } else { 73 });
        }
    }
}

/// Replacing a thin raw pointer moves only the protected pair. Both
/// pointers can be null. A second tag in the same allocation must survive.
#[test]
fn link_rs031_replace_pointer() {
    use super::rs02::{AllocOp, Returns, Scalar};
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "replace_pointer";
    let leaf = AllocOp::ReplacePointer
        .emit(
            name,
            &[Some(Scalar::Opaque); 2],
            &Returns::TaggedPointer,
            false,
            true,
        )
        .unwrap();
    for clear in [false, true] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(4, 3);
        a.movi(6, 39);
        a.pwrite(6, 4, 1);
        a.pstore(4, 0, 32);
        a.movi(2, 0);
        a.movi(3, 0);
        a.pstore(if clear { 4 } else { 2 }, 0, 16);
        if !clear {
            a.pmov(2, 4);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(8, 2);
        a.pload(2, 8, 16);
        a.pload(4, 8, 32);
        let (live, null) = if clear { (0, 2) } else { (2, 0) };
        a.movi(6, 44);
        a.pwrite(6, live, 1);
        a.pread(6, 4, 1);
        a.or(0, null, null + 1);
        a.add(0, 0, 6);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1001],
                |n| if n == "main" { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &leaf]).unwrap();
        assert_eq!(
            execute(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(44)
        );
    }
}

/// The two addresses alias independent arrays. Reject one-past indices
/// and corrupt lengths before computing either array displacement.
#[test]
fn link_rs031_key_value_borrow() {
    use super::rs02::{AllocOp, Returns, Scalar};
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "key_value_borrow";
    let leaf = AllocOp::KeyValue {
        len: 40,
        count: 3,
        arrays: [(0, 4, [0, 0]), (16, 8, [0, 0])],
    }
    .emit(
        name,
        &[Some(Scalar::Closure(0, Some(true)))],
        &Returns::TaggedPair,
        false,
        true,
    )
    .unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.pstore(2, 0, 32);
    a.movi(12, 16);
    a.padd(4, 0, 12);
    a.pwrite(8, 4, 8);
    a.movi(12, 40);
    a.padd(4, 2, 12);
    a.pwrite(9, 4, 2);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.movi(6, 37);
    a.pwrite(6, 0, 4);
    a.movi(6, 54);
    a.pwrite(6, 2, 8);
    a.plocal(4, 3);
    a.movi(12, 8);
    a.padd(6, 4, 12);
    a.pread(0, 6, 4);
    a.movi(12, 32);
    a.padd(6, 4, 12);
    a.pread(2, 6, 8);
    a.add(0, 0, 2);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 48]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap(),
    )
    .unwrap();
    let image = ankald_bridge::link_modules(&linker, &[&main, &leaf]).unwrap();
    let run = |idx, len| execute_words(&image.bytes, image.code_size as usize, idx, len, stop);
    assert_eq!(run(2, 3), Ok(91));
    assert!(run(2, 2).is_err());
    assert!(run(0, 4).is_err());
    assert!(run(u64::MAX, 3).is_err());
}

#[test]
fn link_rs031_borrowed_writer() {
    let modules = named_objects("method_pair");
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(2, 3);
    let method = a.here() as u64 * 4;
    a.pfunc(0);
    // Slot six follows the protected drop pair and two scalar words.
    a.pstore(4, 2, 80);
    a.plocal(0, 2);
    a.plocal(4, 4);
    a.mov(6, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let call = a.here() as u64 * 4;
    a.call(0);
    a.plocal(4, 2);
    a.pread(0, 4, 8);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16, 96, 16]).unwrap(),
            "main",
            &[("count", method), ("append_direct", call)],
            &[],
            |name| {
                if name == "count" {
                    &[1001, 1001, 1]
                } else {
                    &[1001, 1001, 1001, 1]
                }
            },
            |name| if name == "main" { 1 } else { 3 },
        )
        .unwrap(),
    )
    .unwrap();
    let image = ankald_bridge::link_modules(
        &linker,
        &[&main, &modules["count"], &modules["append_direct"]],
    )
    .unwrap();
    let run = |n| execute_words(&image.bytes, image.code_size as usize, n, 0, stop);
    assert_eq!(run(0), Ok(0));
    assert_eq!(run(11), Ok(11));
    assert_eq!(run(16), Ok(16));
    assert!(run(17).is_err());
}

#[test]
fn link_rs031_set_parent_link() {
    use super::rs02::{AllocOp, Returns, Scalar};
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "set_parent_link";
    let tags = [64, 160];
    let at = 52;
    let raw = AllocOp::SetParent {
        tags,
        at: at as u32,
    }
    .emit(
        name,
        &[
            Some(Scalar::Opaque),
            Some(Scalar::Opaque),
            Some(Scalar::Int(64, false)),
        ],
        &Returns::Scalars(vec![]),
        false,
        true,
    )
    .unwrap();
    for height in [0, 1, 3] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.plocal(6, 4);
        a.pstore(6, 0, 16);
        a.movi(12, 8);
        a.padd(8, 0, 12);
        a.movi(4, height);
        a.pwrite(4, 8, 8);
        a.movi(4, 47);
        a.pwrite(4, 2, 8);
        a.movi(4, 23);
        a.plocal(8, 5);
        a.pwrite(4, 8, 8);
        for tag in tags {
            a.pstore(8, 6, tag);
        }
        a.movi(12, at + 2);
        a.padd(8, 6, 12);
        a.movi(4, 71);
        a.pwrite(4, 8, 2);
        a.movi(4, 65543);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(6, 4);
        a.pload(8, 6, tags[usize::from(height != 0)]);
        a.pread(0, 8, 8);
        a.pload(8, 6, tags[usize::from(height == 0)]);
        a.pread(1, 8, 8);
        a.movi(12, at);
        a.padd(8, 6, 12);
        a.pread(2, 8, 2);
        a.movi(12, at + 2);
        a.padd(8, 6, 12);
        a.pread(3, 8, 2);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 16, tags[1] as usize + 16, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1001, 1],
                |q| if q == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &raw]).unwrap();
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
        for _ in 0..256 {
            assert!(
                matches!(c.step(&mut f), StepResult::Continue),
                "{name} {} {height}",
                c.pc
            );
            if c.pc == stop && c.return_stack.is_empty() {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        assert_eq!(&c.r[..4], &[47, 23, 7, 71]);
    }
}

#[test]
fn link_rs031_clear_parent_link() {
    use super::rs02::{AllocOp, Returns, Scalar};
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "clear_parent_link";
    let tags = [64, 160];
    let at = 52;
    let raw = AllocOp::ClearParent { tags }
        .emit(
            name,
            &[Some(Scalar::Opaque)],
            &Returns::Scalars(vec![]),
            false,
            true,
        )
        .unwrap();
    for height in [0, 1, 3] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(6, 3);
        a.pstore(6, 0, 16);
        a.movi(12, 8);
        a.padd(8, 0, 12);
        a.movi(4, height);
        a.pwrite(4, 8, 8);
        a.movi(4, 23);
        a.plocal(8, 4);
        a.pwrite(4, 8, 8);
        for tag in tags {
            a.pstore(8, 6, tag);
        }
        a.movi(12, at);
        a.padd(8, 6, 12);
        a.movi(4, 65543);
        a.pwrite(4, 8, 4);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(6, 3);
        a.pload(8, 6, tags[usize::from(height != 0)]);
        a.or(0, 8, 9);
        a.pload(8, 6, tags[usize::from(height == 0)]);
        a.pread(1, 8, 8);
        a.movi(12, at);
        a.padd(8, 6, 12);
        a.pread(2, 8, 2);
        a.movi(12, at + 2);
        a.padd(8, 6, 12);
        a.pread(3, 8, 2);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, tags[1] as usize + 16, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001],
                |q| if q == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &raw]).unwrap();
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
        for _ in 0..256 {
            assert!(
                matches!(c.step(&mut f), StepResult::Continue),
                "{name} {} {height}",
                c.pc
            );
            if c.pc == stop && c.return_stack.is_empty() {
                break;
            }
        }
        assert_eq!(c.pc, stop);
        assert_eq!(&c.r[..4], &[0, 23, 7, 1]);
    }
}

#[test]
fn link_rs031_scalar_borrow_aliases() {
    use super::rs02::{AllocOp, Returns, Scalar};
    let linker = ankald_bridge::bootstrap().unwrap();
    for (cursor, variant) in [(true, 2), (true, 5), (false, 0), (false, 1)] {
        let op = if cursor {
            AllocOp::EnsureInit
        } else {
            AllocOp::CowChar
        };
        let name = "borrow";
        let raw = op
            .emit(
                name,
                &[Some(Scalar::Opaque)],
                &Returns::Thin(0),
                false,
                true,
            )
            .unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.plocal(4, 4);
        a.pstore(2, 0, 16);
        if cursor {
            a.pstore(4, 2, 32);
            for (at, value) in [(8, 5), (16, 1), (24, variant)] {
                a.movi(12, at);
                a.padd(8, 2, 12);
                a.movi(6, value);
                a.pwrite(6, 8, 8);
            }
            for i in 0..6 {
                a.movi(12, i);
                a.padd(8, 4, 12);
                a.movi(6, 77);
                a.pwrite(6, 8, 1);
            }
        } else {
            a.movi(6, variant);
            a.pwrite(6, 0, 4);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        if cursor {
            a.pload(2, 0, 16);
            a.pload(4, 2, 32);
            a.movi(0, 0);
            for (at, value) in [(16, 1), (24, 5)] {
                a.movi(12, at);
                a.padd(8, 2, 12);
                a.pread(6, 8, 8);
                a.movi(7, value);
                a.sub(6, 6, 7);
                a.or(0, 0, 6);
            }
            for i in 0..6 {
                a.movi(12, i);
                a.padd(8, 4, 12);
                a.pread(6, 8, 1);
                a.movi(7, if i < variant || i == 5 { 77 } else { 0 });
                a.sub(6, 6, 7);
                a.or(0, 0, 6);
            }
        } else {
            // Observe a change through the original storage after the call.
            if variant == 0 {
                a.plocal(2, 3);
            } else {
                a.plocal(2, 2);
                a.movi(12, 4);
                a.padd(2, 2, 12);
            }
            a.movi(4, 90);
            a.pwrite(4, 2, 4);
            a.pread(6, 0, 4);
            a.sub(0, 6, 4);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 48, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001],
                |q| if q == "main" { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, &raw]).unwrap();
        assert_eq!(
            execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
            Ok(0),
            "{cursor} {variant}"
        );
    }
}

#[test]
fn link_rs031_variant_name() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let objects = named_objects("variant");
    let name = "__ankaNullableView_entry_name";
    let raw = &objects[name];
    for valid in [false, true] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        // Both variants use offset 8 and the same tag cell.
        a.pwrite(8, 0, 1);
        a.movi(12, 16);
        a.padd(2, 0, 12);
        a.pwrite(9, 2, 8);
        if valid {
            a.plocal(4, 3);
            a.movi(12, 8);
            a.padd(4, 4, 12);
            a.pstore(4, 0, 32);
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        // Observe a change to the original storage after the call.
        // Neither an absent nor an empty view may be dereferenced.
        a.cmpi(3, 0);
        a.bcc(anka::anka64::isa::Cond::Eq, 10);
        a.cmpi(2, 0);
        a.bcc(anka::anka64::isa::Cond::Eq, 8);
        a.plocal(4, 3);
        a.movi(12, 8);
        a.padd(4, 4, 12);
        a.movi(12, 73);
        a.pwrite(12, 4, 1);
        a.pread(12, 0, 1);
        a.add(2, 2, 12);
        a.add(0, 2, 3);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001],
                |q| if q == "main" { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let image = ankald_bridge::link_modules(&linker, &[&main, raw]).unwrap();
        let run = |tag, n| execute_words(&image.bytes, image.code_size as usize, tag, n, stop);
        for tag in [0, 2] {
            assert_eq!(run(tag, u64::MAX), Ok(0));
        }
        if valid {
            assert_eq!(run(1, 0), Ok(1));
            assert_eq!(run(1, 4), Ok(78));
            assert_eq!(run(1, 8), Ok(82));
            assert!(run(1, 9).is_err());
            assert!(run(1, u64::MAX).is_err());
        } else {
            assert!(run(1, 0).is_err());
        }
    }
}

#[test]
fn link_rs031_shared_enum_queries() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let objects = named_objects("parts");
    let name = "prefix_size";
    let mut parts = Vec::new();
    add_reachable(&mut parts, &objects, name);
    for count in [0, 1, 2] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.pwrite(8, 0, 1);
        // Both names share the last eight bytes of one allocation. Keep
        // their logical lengths independent, even across the first call.
        a.plocal(4, 3);
        a.movi(12, 8);
        a.padd(4, 4, 12);
        for i in 0..2 {
            a.movi(12, 16 + i * 16);
            a.padd(2, 0, 12);
            a.movi(6, 3);
            a.pwrite(if i == 0 { 6 } else { 9 }, 2, 8);
            if i < count {
                a.pstore(4, 0, 48 + i * 16);
            }
        }
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[80, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut all = vec![main.as_slice()];
        all.extend_from_slice(&parts);
        let image = ankald_bridge::link_modules(&linker, &all).unwrap();
        let run = |tag, n| {
            run_image_limit(
                &image.bytes,
                image.code_size as usize,
                tag,
                n,
                stop,
                FaultReason::ControlFlowViolation,
                8192,
            )
        };
        for tag in [0, 3] {
            assert_eq!(run(tag, u64::MAX), Ok(0));
        }
        if count == 0 {
            assert!(run(1, 0).is_err());
        } else {
            assert_eq!(run(1, u64::MAX), Ok(3));
        }
        if count == 2 {
            assert_eq!(run(2, 0), Ok(3));
            assert_eq!(run(2, 4), Ok(7));
            assert_eq!(run(2, 8), Ok(11));
            assert!(run(2, 9).is_err());
            assert!(run(2, u64::MAX).is_err());
        } else {
            assert!(run(2, 0).is_err());
        }
    }
}

#[test]
fn link_rs031_enum_distance() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let objects = named_objects("parts");
    let name = "distance_demo";
    // Two 56-byte payloads. No active enum field or tag is needed
    // to form the one-past pointer or measure a distance.
    for separate in [false, true] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, if separate { 3 } else { 2 });
        a.padd(0, 0, 8);
        a.padd(2, 2, 9);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            typed_module(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[112, 112]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                &[1001, 1001],
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &objects, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |x, y| execute_words(&image.bytes, image.code_size as usize, x, y, stop);
        if separate {
            // Adjacent locals can have the same address at the boundary.
            assert!(run(112, 0).is_err());
            assert!(run(0, 0).is_err());
            continue;
        }
        for (x, y, n) in [
            (0, 0, 0),
            (56, 0, 1),
            (112, 0, 2),
            (112, 56, 1),
            (112, 112, 0),
        ] {
            assert_eq!(run(x, y), Ok(n));
        }
        for (x, y) in [(0, 56), (55, 0), (112, 1), (113, 0), (0, u64::MAX)] {
            assert!(run(x, y).is_err());
        }
    }
}

#[test]
fn link_rs031_guarded_enum_tag() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let objects = named_objects("guarded_enum");
    let name = "select_segment";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.pwrite(8, 0, 1);
    a.mov(2, 9);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        typed_module(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            &[1001, 1],
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &objects, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for (tag, expected) in [(0, 41), (1, 42), (2, 7)] {
        for present in [0, 1] {
            let result = execute_words(&image.bytes, image.code_size as usize, tag, present, stop);
            assert_eq!(result, Ok(if present == 0 { 9 } else { expected }));
        }
    }
}

#[test]
fn link_rs031_os_choice() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let objects = named_objects("os_choice");
    for (name, size, count, cell) in [
        ("__ankaSlice_os_choice", 48, 16, 32),
        ("__ankaSlice_os_raw", 80, 32, 64),
    ] {
        for tagged in [false, true] {
            let mut a = Asm64::new();
            a.pframe(0);
            a.plocal(0, 2);
            a.pwrite(8, 0, 1);
            a.movi(12, count);
            a.padd(2, 0, 12);
            a.pwrite(9, 2, 8);
            // Only eight bytes remain at this interior pointer.
            a.plocal(4, 3);
            a.movi(12, 8);
            a.padd(4, 4, 12);
            if tagged {
                a.pstore(4, 0, cell);
            }
            let site = a.here() as u64 * 4;
            a.call(0);
            let stop = a.here() as u64 * 4;
            a.punframe();
            a.ret();
            let main = super::rs02::tc144(
                super::typed_calls(
                    &a.to_bytes(),
                    &Frame::with_storage(1, 1, &[size, 16]).unwrap(),
                    "main",
                    &[(name, site)],
                    &[],
                    |_| &[1001],
                    |s| if s == "main" { 1 } else { 1001 },
                )
                .unwrap(),
            )
            .unwrap();
            let mut parts = vec![main.as_slice()];
            add_reachable(&mut parts, &objects, name);
            let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
            for (tag, len) in [(0, 0), (0, 1), (0, 8), (0, 9), (0, u64::MAX), (2, u64::MAX)] {
                if tag == 2 && name == "__ankaSlice_os_raw" {
                    continue;
                }
                let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, tag, len);
                let mut original = None;
                let reject = tag == 0 && (!tagged || len > 8);
                let mut done = false;
                for _ in 0..4096 {
                    if c.pc == site {
                        original = Some([c.r[4], c.r[5]]);
                    }
                    let step = c.step(&mut f);
                    if let StepResult::Fault(fault) = step {
                        assert!(reject && original.is_some());
                        assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                        done = true;
                        break;
                    }
                    assert!(matches!(step, StepResult::Continue));
                    ankald_bridge::service_literal(&mut c, &f);
                    if c.pc == stop {
                        assert!(!reject, "tag {tag}, len {len}, tagged {tagged}");
                        if tag == 0 {
                            assert_eq!(Some([c.r[0], c.r[1]]), original);
                            assert_eq!(c.r[2], len);
                        } else {
                            assert_eq!(c.r[2], 2);
                        }
                        done = true;
                        break;
                    }
                }
                assert!(done);
            }
        }
    }
}

#[test]
fn link_rs031_parse_join() {
    let objects = named_objects("parse_join");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaRecord24s8x1_parse_join";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    // Both alternatives borrow the same storage at different offsets.
    a.plocal(4, 4);
    for (cell, at) in [(64, 8), (80, 12)] {
        a.movi(12, at);
        a.padd(6, 4, 12);
        a.pstore(6, 2, cell);
    }
    a.movi(6, 3);
    for (offset, reg) in [(8, 9), (24, 6), (32, 8)] {
        a.movi(12, offset);
        a.padd(10, 2, 12);
        a.pwrite(reg, 10, 8);
    }
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(2, 2);
    a.pload(4, 2, 32);
    a.pread(6, 2, 8);
    a.movi(12, 16);
    a.padd(10, 2, 12);
    a.pread(7, 10, 8);
    let stop = a.here() as u64 * 4;
    a.punframe();
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 112, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1001],
            |s| if s == "main" { 1 } else { 3 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &objects, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for flag in [0, 1] {
        for len in [0, 1, 8, 9, u64::MAX] {
            let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, flag, len);
            let mut root = None;
            let reject = flag == 0 && len > 8;
            let mut faulted = false;
            for _ in 0..4096 {
                if c.pc == site {
                    root = Some(c.r[4]);
                }
                let step = c.step(&mut f);
                if let StepResult::Fault(fault) = step {
                    faulted = true;
                    assert!(reject && root.is_some());
                    assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                    break;
                }
                assert!(matches!(step, StepResult::Continue));
                if c.pc == stop {
                    break;
                }
            }
            assert_eq!(faulted, reject);
            assert_eq!(c.pc == stop, !reject);
            if !reject {
                let (offset, count) = if flag == 0 { (8, len) } else { (12, 3) };
                assert_eq!(&c.r[4..8], &[root.unwrap(), offset, count + flag, count]);
            }
        }
    }
}

#[test]
fn link_rs031_path_join() {
    let objects = named_objects("path_join");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaSlice_path_join";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(4, 3);
    // Two overlapping slices of the same caller allocation.
    for (cell, at) in [(64, 8), (80, 12)] {
        a.movi(12, at);
        a.padd(6, 4, 12);
        a.pstore(6, 0, cell);
    }
    a.movi(12, 32);
    a.padd(10, 0, 12);
    a.movi(6, 1);
    a.pwrite(6, 10, 1);
    a.movi(6, 3);
    for (at, reg, size) in [(8, 9, 8), (24, 6, 8), (56, 8, 1)] {
        a.movi(12, at);
        a.padd(10, 0, 12);
        a.pwrite(reg, 10, size);
    }
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    // Reload the caller's original path after the callee frame retires.
    a.plocal(10, 2);
    a.pload(4, 10, 64);
    a.movi(12, 8);
    a.padd(10, 10, 12);
    a.pread(6, 10, 8);
    let stop = a.here() as u64 * 4;
    a.punframe();
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[112, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &objects, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for (trim, len) in [(0, 0), (0, 1), (0, 8), (1, 8), (0, 9), (0, u64::MAX)] {
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, trim, len);
        let mut root = None;
        let mut done = false;
        for _ in 0..8192 {
            if c.pc == site {
                root = Some(c.r[4]);
            }
            let step = c.step(&mut f);
            if let StepResult::Fault(fault) = step {
                assert!(len > 8 && root.is_some(), "{trim} {len} {fault:?}");
                assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                done = true;
                break;
            }
            assert!(matches!(step, StepResult::Continue));
            if c.pc == stop {
                assert!(len <= 8);
                let root = root.unwrap();
                let (at, count) = if trim == 0 { (8, len) } else { (12, 3) };
                assert_eq!(&c.r[..3], &[root, at, count]);
                assert_eq!(&c.r[4..7], &[root, 8, len]);
                done = true;
                break;
            }
        }
        assert!(done);
    }
}

#[test]
fn link_rs031_tag_const() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let objects = named_objects("tag_const");
    let name = "tag_const";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.pwrite(8, 0, 1);
    a.plocal(4, 3);
    a.movi(6, 3);
    for off in [8, 24, 40] {
        a.movi(12, off + 8);
        a.padd(2, 0, 12);
        a.pwrite(6, 2, 8);
        a.pstore(4, 0, 56 + off);
    }
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        typed_module(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[112, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            &[1001],
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &objects, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for (tag, expected) in [(6, 0), (8, 1), (9, 1)] {
        let result = execute_words(&image.bytes, image.code_size as usize, tag, 0, stop);
        assert_eq!(result, Ok(expected));
    }
}

#[test]
fn link_rs031_dot_array() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let objects = named_objects("dot_array");
    let name = "dot_array";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.movi(12, 14);
    a.padd(0, 0, 12);
    a.pwrite(8, 0, 2);
    a.mov(2, 9);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        typed_module(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            &[1001, 1],
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &objects, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for (bytes, len, expected) in [
        (0x2e2e, 2, 1),
        (0x2e61, 2, 0),
        (0x612e, 2, 0),
        (0x2e2e, 1, 0),
        (0x2e2e, 0, 0),
    ] {
        let result = execute_words(&image.bytes, image.code_size as usize, bytes, len, stop);
        assert_eq!(result, Ok(expected));
    }
    for len in [3, u64::MAX] {
        assert!(execute_words(&image.bytes, image.code_size as usize, 0x2e2e, len, stop).is_err());
    }
}

#[test]
fn link_rs031_dot_array_pair() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let objects = named_objects("dot_array");
    let name = "__ankaRecord32_dot_pair";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.movi(12, 14);
    a.padd(2, 2, 12);
    a.pwrite(8, 2, 2);
    a.mov(4, 9);
    // Seed a live tail so that None must clear its protected sidecar.
    a.pstore(2, 0, 48);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(0, 2);
    a.pload(2, 0, 32);
    a.pload(4, 0, 48);
    for (reg, off) in [(6, 8), (7, 24)] {
        a.movi(12, off);
        a.padd(10, 0, 12);
        a.pread(reg, 10, 8);
    }
    let stop = a.here() as u64 * 4;
    a.punframe();
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[64, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1001, 1],
            |s| if s == "main" { 1 } else { 3 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &objects, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for (word, len, present) in [(0x2e2e, 2, false), (0x612e, 2, true), (0x2e2e, 1, true)] {
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, word, len);
        let mut base = None;
        for _ in 0..4096 {
            if c.pc == site {
                base = Some([c.r[2], c.r[3]]);
            }
            if c.pc == stop {
                break;
            }
            assert!(matches!(c.step(&mut f), StepResult::Continue));
            ankald_bridge::service_literal(&mut c, &f);
        }
        assert_eq!(c.pc, stop);
        let input = base.unwrap();
        assert_eq!(c.r[2..4], input);
        assert_eq!(c.r[4..6], if present { input } else { [0, 0] });
        assert_eq!(c.r[6..8], [len, if present { len } else { 0 }]);
    }
}

#[test]
fn link_rs031_reverse_dot() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let objects = named_objects("reverse_dot");
    let name = "reverse_dot";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.movi(12, 14);
    a.padd(0, 0, 12);
    a.movi(4, 42);
    a.pwrite(4, 0, 2);
    a.mov(3, 8);
    a.mov(2, 9);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        typed_module(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            &[1001, 1, 1],
        )
        .unwrap(),
    )
    .unwrap();
    let provider = named_objects("compare");
    let mut parts = vec![main.as_slice(), provider["memcmp"].as_slice()];
    add_reachable(&mut parts, &objects, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for (present, len, expected) in [(0, 2, 0), (1, 0, 1), (1, 1, 2), (1, 2, 2)] {
        let actual = run_image_limit(
            &image.bytes,
            image.code_size as usize,
            present,
            len,
            stop,
            FaultReason::ControlFlowViolation,
            16384,
        );
        assert_eq!(actual, Ok(expected));
    }
    for len in [3, u64::MAX] {
        assert!(execute_words(&image.bytes, image.code_size as usize, 1, len, stop).is_err());
    }
}

#[test]
fn link_rs031_reverse_pair() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let objects = named_objects("reverse_dot");
    let name = "__ankaRecord32_reverse_pair";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.movi(12, 14);
    a.padd(2, 2, 12);
    a.pwrite(8, 2, 2);
    a.mov(4, 9);
    // Seed a live pointer so that None must clear its protected sidecar.
    a.pstore(2, 0, 32);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(0, 2);
    a.pload(2, 0, 32);
    a.pload(4, 0, 48);
    for (reg, off) in [(6, 8), (7, 24)] {
        a.movi(12, off);
        a.padd(10, 0, 12);
        a.pread(reg, 10, 8);
    }
    let stop = a.here() as u64 * 4;
    a.punframe();
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[64, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1001, 1],
            |s| if s == "main" { 1 } else { 3 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &objects, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for (word, len, present) in [(0x2e2e, 2, true), (0x612e, 1, false), (0x2e2e, 0, false)] {
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, word, len);
        let mut base = None;
        for _ in 0..4096 {
            if c.pc == site {
                base = Some([c.r[2], c.r[3]]);
            }
            if c.pc == stop {
                break;
            }
            assert!(matches!(c.step(&mut f), StepResult::Continue));
            ankald_bridge::service_literal(&mut c, &f);
        }
        assert_eq!(c.pc, stop);
        let input = base.unwrap();
        assert_eq!(c.r[4..6], input);
        assert_eq!(c.r[2..4], if present { input } else { [0, 0] });
        assert_eq!(c.r[6..8], [if present { len } else { 0 }, len]);
    }
}

#[test]
fn link_rs031_variant_byte() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let objects = named_objects("variant_byte");
    let name = "variant_byte";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.pwrite(8, 0, 1);
    a.movi(12, 1);
    a.padd(2, 0, 12);
    a.pwrite(9, 2, 1);
    let site = a.here() as u64 * 4;
    a.call(0);
    let stop = a.here() as u64 * 4;
    a.punframe();
    a.ret();
    let main = super::rs02::tc144(
        typed_module(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[80]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            &[1001],
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &objects, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for (tag, byte, expected) in [
        (1, 0, 0),
        (1, 67, 67),
        (3, 255, 255),
        (0, 67, 0),
        (2, 255, 0),
    ] {
        let actual = execute_words(&image.bytes, image.code_size as usize, tag, byte, stop);
        assert_eq!(actual, Ok(expected));
    }
}

#[test]
fn link_rs031_enum_eq() {
    let linker = ankald_bridge::bootstrap().unwrap();
    let modules = named_objects("enum_eq");
    let compare = named_objects("compare");
    let name = "enum_eq";
    for (same, tag, other) in [(false, 1, 1), (true, 1, 1), (false, 0, 1), (false, 0, 0)] {
        let mut a = Asm64::new();
        a.pframe(0);
        for (slot, t) in [(2, tag), (3, other)] {
            a.plocal(0, slot);
            a.movi(6, t);
            a.pwrite(6, 0, 1);
            a.plocal(4, slot + 2);
            a.movi(12, 8);
            a.padd(4, 4, 12);
            a.movi(6, 257);
            a.pwrite(if slot == 2 { 6 } else { 9 }, 4, 8);
            for (off, side) in [(16, 48), (32, 64)] {
                a.pstore(4, 0, side);
                a.movi(12, off);
                a.padd(2, 0, 12);
                if off == 16 {
                    a.movi(6, 1);
                } else {
                    a.mov(6, 8);
                }
                a.pwrite(6, 2, 8);
            }
        }
        a.plocal(0, 2);
        a.plocal(2, if same { 2 } else { 3 });
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        let stop = a.here() as u64 * 4;
        a.punframe();
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[80, 80, 16, 16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1001],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), compare["memcmp"].as_slice()];
        add_reachable(&mut parts, &modules, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        // The first field compares one byte. A mismatch must skip the second,
        // even when that field has an invalid count.
        for (word, len) in [
            (1, 0),
            (1, 1),
            (1, 2),
            (1, 8),
            (257, 8),
            (2, 9),
            (1, 9),
            (1, u64::MAX),
        ] {
            let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, len, word);
            let mut denied = false;
            // At the first call to the shared slice comparator, aliased
            // inputs must still address one descriptor.
            let mut aliased = None;
            for _ in 0..16384 {
                if c.pc == stop {
                    break;
                }
                if c.return_stack.len() == 5 && aliased.is_none() {
                    aliased = Some(c.r[0..2] == c.r[2..4]);
                }
                let step = c.step(&mut f);
                if let StepResult::Fault(ref fault) = step {
                    assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                    denied = true;
                    break;
                }
                assert!(matches!(step, StepResult::Continue));
                ankald_bridge::service_literal(&mut c, &f);
            }
            assert_eq!(aliased, (tag == other).then_some(same));
            let first = same || word & 255 == 1;
            assert_eq!(
                denied,
                tag == 1 && first && len > 8,
                "{same} {tag} {other} {word} {len} {}",
                c.pc
            );
            if !denied {
                assert_eq!(c.pc, stop);
                assert_eq!(
                    c.r[0],
                    u64::from(
                        tag == other && first && (tag == 0 || len < 2 || same || word == 257)
                    )
                );
            }
        }
    }
}

#[test]
fn link_rs031_local_key() {
    let modules = named_objects("local_key");
    let linker = ankald_bridge::bootstrap().unwrap();
    // Substitute a data pointer for the accessor, then supply a
    // four-byte allocation for an eight-byte Cell.
    for (token, size, expected_fault) in [(4, 16, None), (0, 16, Some(0)), (4, 4, Some(1))] {
        let mut a = Asm64::new();
        a.pframe(0);
        let target = a.here() as u64 * 4;
        a.pfunc(0);
        a.plocal(0, 2);
        a.pstore(token, 0, 16);
        a.plocal(2, 3);
        a.movi(6, 11);
        a.pwrite(6, 2, 8);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 3);
        a.pread(2, 2, 8);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[32, 16]).unwrap(),
                "main",
                &[("access", target), ("lookup", site)],
                &[],
                |s| {
                    if s == "lookup" {
                        &[1001, 1001]
                    } else {
                        &[1001]
                    }
                },
                |s| if s == "access" { 1001 } else { 1 },
            )
            .unwrap(),
        )
        .unwrap();
        // A mock accessor supplies a live cell or null for a destroyed key.
        let mut b = Asm64::new();
        b.pframe(0);
        b.or(6, 0, 1);
        b.cmpi(6, 0);
        b.bcc(anka::anka64::isa::Cond::Eq, 2);
        b.trap(0);
        b.movi(0, anka::anka64::os::SYS_ALLOC_LAYOUT as i32);
        b.movi(1, size);
        for r in 2..5 {
            b.movi(r, 0);
        }
        b.movi(5, 8);
        b.trap(0);
        b.punframe();
        b.ret();
        let access = super::rs02::tc144(
            super::typed_calls(
                &b.to_bytes(),
                &Frame::independent(),
                "access",
                &[],
                &[1001],
                |_| &[],
                |_| 1001,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice(), access.as_slice()];
        add_reachable(&mut parts, &modules, "lookup");
        // std owns FromResidual for Result<(), AccessError>. Supply the
        // unavailable arm only, checking its track_caller argument.
        let residual = modules
            .values()
            .flat_map(|obj| AomModule::parse(obj).unwrap().symbols)
            .find(|s| {
                s.is_import()
                    && !modules.contains_key(&s.name)
                    && s.parameter_types == [1001]
                    && s.return_type == 1
            })
            .unwrap();
        let mut b = Asm64::new();
        b.pframe(0);
        b.movi(0, 1);
        b.punframe();
        b.ret();
        let err = super::rs02::tc144(
            super::typed_calls(
                &b.to_bytes(),
                &Frame::independent(),
                &residual.name,
                &[],
                &[1001],
                |_| &[],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        parts.push(&err);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        'case: for unavailable in [false, true] {
            let stack = stack_range(&image.bytes);
            let fabric = ankald_bridge::collection_fabric(PAGE + stack.end as usize);
            let (mut c, mut f) =
                machine_with_fabric(&image.bytes, image.code_size as usize, 0, 0, fabric);
            let mut calls = 0;
            for _ in 0..4096 {
                let pc = c.pc;
                let step = c.step(&mut f);
                if let StepResult::Fault(fault) = &step {
                    assert_eq!(fault.reason, FaultReason::ControlFlowViolation);
                    assert_eq!(expected_fault, Some(calls));
                    break 'case;
                }
                assert!(
                    matches!(step, StepResult::Continue),
                    "{step:?} {pc:#x} {calls} {unavailable}"
                );
                if ankald_bridge::service_collection(&mut c, &mut f, unavailable).is_some() {
                    calls += 1;
                }
                ankald_bridge::service_literal(&mut c, &f);
                if c.pc == stop {
                    break;
                }
            }
            assert_eq!(expected_fault, None);
            assert_eq!(c.pc, stop);
            assert_eq!(calls, 1);
            assert_eq!(c.r[0], u64::from(unavailable));
            assert_eq!(c.r[2], if unavailable { 11 } else { 42 });
        }
    }
}

#[test]
fn link_rs031_optstr() {
    let modules = named_objects("optstr");
    let linker = ankald_bridge::bootstrap().unwrap();
    for name in ["opt_len", "opt_record", "opt_char"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        // The view starts twelve bytes into a sixteen-byte cell.
        // Only four bytes remain, even if the supplied length is larger.
        a.movi(12, 12);
        a.padd(0, 0, 12);
        a.mov(2, 8);
        a.mov(3, 9);
        a.movi(4, 97);
        a.pwrite(4, 0, 4);
        a.movi(4, 37);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1, 1, 1],
                |_| 1,
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, name);
        let bounds;
        if name == "opt_char" {
            let reader = parts
                .iter()
                .find(|m| {
                    AomModule::parse(m)
                        .unwrap()
                        .symbols
                        .iter()
                        .any(|s| s.name.ends_with("panic_bounds_check"))
                })
                .unwrap();
            bounds = bounds_trap(reader);
            parts.push(&bounds);
        }
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run =
            |n, present| execute_words(&image.bytes, image.code_size as usize, n, present, stop);
        assert_eq!(run(u64::MAX, 0), Ok(37));
        if name == "opt_char" {
            assert_eq!(run(0, 1), Ok(37));
            assert_eq!(run(2, 1), Ok(97));
            assert_eq!(run(4, 1), Ok(97));
        } else {
            assert_eq!(run(0, 1), Ok(0));
            assert_eq!(run(2, 1), Ok(2));
            assert_eq!(run(4, 1), Ok(4));
        }
        assert!(run(5, 1).is_err());
        assert!(run(u64::MAX, 1).is_err());
        assert!(run(0, 2).is_err());
    }
}

#[test]
fn link_rs031_dropcb() {
    use super::rs02::{Data, attach_method, tc144};
    let modules = named_objects("dropcb");
    let linker = ankald_bridge::bootstrap().unwrap();
    for sender in ["send_byte", "send_none"] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(2, 11);
        a.pwrite(2, 0, 1);
        a.movi(10, 0);
        a.movi(11, 0);
        let site = a.here() as u64 * 4;
        a.call(0);
        a.plocal(2, 2);
        a.pread(0, 2, 1);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[(sender, site)],
                &[],
                |_| &[1001],
                |s| if s == "main" { 1 } else { 3 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut b = Asm64::new();
        b.pframe(0);
        // The eighth argument is an optional callable in the overflow
        // packet. Unlike the compiled no-op receiver, this one invokes it.
        b.parg(8, 7);
        b.movi(10, 0);
        b.movi(11, 0);
        b.or(6, 8, 9);
        b.cmpi(6, 0);
        b.bcc(anka::anka64::isa::Cond::Eq, 2);
        let dispatch = b.here() as u64 * 4;
        b.pcall();
        b.punframe();
        b.ret();
        let mut data = Data::default();
        data.drop_consumers.insert("receive".into());
        let stub = attach_method(
            super::typed_calls(
                &b.to_bytes(),
                &Frame::independent(),
                "receive",
                &[],
                &[1001, 1, 1, 1, 1, 1, 1, 1001],
                |_| &[],
                |_| 3,
            )
            .unwrap(),
            &data,
            &[],
            Some(&Default::default()),
            Some((dispatch, &[3, 1001])),
            &[],
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &modules, sender);
        for (recv, expected) in [
            (modules["receive"].as_slice(), 11),
            (stub.as_slice(), if sender == "send_byte" { 42 } else { 11 }),
        ] {
            let mut all = parts.clone();
            *all.iter_mut()
                .find(|m| **m == modules["receive"].as_slice())
                .unwrap() = recv;
            let image = ankald_bridge::link_modules(&linker, &all).unwrap();
            assert_eq!(
                execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
                Ok(expected)
            );
        }
    }
}

#[test]
fn link_rs031_saved_capture() {
    let modules = named_objects("dropcb");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaThin0_restore";
    let mut a = Asm64::new();
    a.pframe(0);
    // The key and saved pointer occupy distinct protected sidecars.
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.movi(4, 11);
    a.pwrite(4, 2, 8);
    a.pstore(2, 0, 16);
    a.plocal(2, 4);
    a.movi(4, 42);
    a.pwrite(4, 2, 1);
    a.pstore(2, 0, 32);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.pread(0, 0, 1);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 16, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(42)
    );
}

#[test]
fn link_rs031_ctrl_window() {
    let modules = named_objects("ctlwindow");
    let name = "__ankaMutSlice1_bytes";
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    // The sole protected field follows the 32-byte logical record.
    a.pstore(2, 0, 32);
    a.movi(12, 8);
    a.padd(4, 0, 12);
    a.pwrite(8, 4, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    // Never address beyond byte zero here. Oversized requests must
    // fault in the constructor path, independently of the test write.
    a.cmpi(2, 0);
    a.bcc(anka::anka64::isa::Cond::Eq, 5);
    a.movi(8, 42);
    a.pwrite(8, 0, 1);
    a.plocal(4, 3);
    a.pread(2, 4, 1);
    a.mov(0, 2);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |s| if s == "main" { 1 } else { 1001 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    let run = |n| execute_words(&image.bytes, image.code_size as usize, n, 0, stop);
    assert_eq!(run(0), Ok(0));
    assert_eq!(run(1), Ok(42));
    assert_eq!(run(16), Ok(42));
    assert!(run(17).is_err());
    assert!(run(u64::MAX).is_err());
}

#[test]
fn link_rs031_group_probe() {
    let modules = named_objects("group_probe");
    let name = "__ankaPu64_u64_probe";
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    // A 48-byte iterator record followed by its protected ctrl field.
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.pstore(2, 0, 48);
    for (r, offset) in [(8, 8), (9, 16)] {
        a.movi(12, offset);
        a.padd(4, 0, 12);
        a.pwrite(r, 4, 8);
    }
    a.movi(6, 0x3344);
    a.pwrite(6, 2, 8);
    a.movi(12, 8);
    a.padd(4, 2, 12);
    a.movi(6, 0x0304);
    a.pwrite(6, 4, 8);
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    // Observe the updated iterator through the original record.
    a.plocal(2, 2);
    a.movi(12, 32);
    a.padd(2, 2, 12);
    a.pread(0, 2, 8);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[64, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |_| 1,
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &modules, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    let run = |mask, pos| {
        run_image_limit(
            &image.bytes,
            image.code_size as usize,
            mask,
            pos,
            stop,
            FaultReason::ControlFlowViolation,
            16384,
        )
    };
    assert_eq!(run(7, 0), Ok(0x3344));
    assert_eq!(run(7, 7), Ok(0x030400));
    // The padding would permit this read, but the index exceeds the mask.
    assert!(run(7, 8).is_err());
    assert!(run(15, 0).is_err());
    assert!(run(u64::MAX, 0).is_err());
}

#[test]
fn link_rs031_uninit_word() {
    // The debug implementation of read_unaligned::<u64> calls uninit
    // before the copy. Returning the wrapper must not read a stack slot.
    let modules = named_objects("group_probe");
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    let site = a.here() as u64 * 4;
    a.call(0);
    // Discard the uninitialized payload without interpreting its bits.
    a.movi(0, 42);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        typed_module(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[("reserve_word", site)],
            &[],
            &[],
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &modules, "reserve_word");
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    assert_eq!(
        execute_words(&image.bytes, image.code_size as usize, 0, 0, stop),
        Ok(42)
    );
}

#[derive(Clone, Copy)]
enum ControlCase {
    Cursor,
    Scan(u64),
    Empty(u64),
    EmptyHash,
}

fn check_control_table(
    linker: &[u8],
    modules: &std::collections::BTreeMap<String, Vec<u8>>,
    name: &str,
    case: ControlCase,
    shifted: bool,
    write: bool,
) {
    use ControlCase::*;
    let (params, result): (&'static [u64], u64) = match case {
        Cursor => (&[1001, 1], 1001),
        Scan(_) => (&[1001, 1001], 3),
        Empty(_) | EmptyHash => (&[1001], 3),
    };
    let cursor = result == 1001;
    let tag_offset = if matches!(case, EmptyHash) { 64 } else { 32 };
    let empty = params.len() == 1;
    let mut a = Asm64::new();
    a.pframe(0);
    if !empty {
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.movi(6, 42);
        a.pwrite(6, 2, 8);
        a.movi(12, 15);
        a.padd(4, 2, 12);
        a.movi(6, 71);
        a.pwrite(6, 4, 1);
        if shifted && !cursor {
            a.movi(12, 1);
            a.padd(2, 2, 12);
        }
        a.pstore(2, 0, 32);
        a.movi(12, 8);
        a.padd(4, 0, 12);
        a.pwrite(8, 4, 8);
        a.movi(12, 24);
        a.padd(4, 0, 12);
        a.movi(6, 3);
        a.pwrite(6, 4, 8);
    }
    if cursor {
        a.mov(2, 9);
    } else {
        a.plocal(0, 4);
        if !empty {
            a.plocal(2, 2);
        }
    }
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    if cursor {
        if shifted {
            // Stepping from the final byte to one-past is valid.
            // The following load must fault even with spare backing.
            a.movi(12, 1);
            a.padd(0, 0, 12);
        }
        // Change the backing after return and observe the same byte.
        a.plocal(2, 3);
        a.movi(6, 53);
        a.pwrite(6, 2, 1);
        if write {
            a.movi(6, 79);
            a.pwrite(6, 0, 1);
            a.pread(2, 2, 1);
        } else {
            a.pread(2, 0, 1);
        }
        a.mov(0, 2);
    } else {
        // Read both the returned group and the surviving control tag.
        a.plocal(0, 4);
        // The tag slot follows the rounded record (56 or 32 bytes).
        a.pload(2, 0, tag_offset);
        if write {
            a.movi(6, 79);
            a.pwrite(6, 2, 1);
        }
        a.pread(4, 2, 1);
        a.movi(12, 8);
        a.padd(2, 0, 12);
        a.pread(6, 2, 8);
        a.add(0, 4, 6);
    }
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 32, tag_offset as usize + 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| params,
            |s| if s == "main" { 1 } else { result },
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, modules, name);
    let image = ankald_bridge::link_modules(linker, &parts).unwrap();
    let run = |mask, index| {
        run_image_limit(
            &image.bytes,
            image.code_size as usize,
            mask,
            index,
            stop,
            FaultReason::ControlFlowViolation,
            32768,
        )
    };
    if write && empty {
        assert_eq!(run(0, 0), Err(43)); // PWRITE to read-only static storage.
    } else if write {
        assert_eq!(run(7, 0), Ok(79));
    } else if cursor && shifted {
        assert_eq!(run(7, 15), Err(42));
    } else if cursor {
        assert_eq!(run(7, 0), Ok(53));
        assert_eq!(run(7, 15), Ok(71));
        assert!(run(7, 16).is_err());
        assert!(run(7, u64::MAX).is_err());
        assert!(run(31, 0).is_err());
        assert!(run(u64::MAX, 0).is_err());
    } else if empty {
        // EmptyHash has a zero bucket mask at offset 8.
        let want = if let Empty(value) = case { value } else { 255 };
        assert_eq!(run(0, 0), Ok(want));
    } else if shifted {
        assert!(run(7, 0).is_err());
    } else if let Scan(value) = case {
        assert_eq!(run(7, 0), Ok(value));
    }
}

#[test]
fn link_rs031_control_table() {
    use ControlCase::*;
    let modules = named_objects("control_table");
    let linker = ankald_bridge::bootstrap().unwrap();
    for shifted in [false, true] {
        check_control_table(
            &linker,
            &modules,
            "__ankaThin1_ctrl",
            Cursor,
            shifted,
            false,
        );
        check_control_table(
            &linker,
            &modules,
            "__ankaRecord32_scan",
            Scan(84),
            shifted,
            false,
        );
    }
    check_control_table(&linker, &modules, "__ankaThin1_ctrl", Cursor, false, true);
    for write in [false, true] {
        check_control_table(
            &linker,
            &modules,
            "__ankaRecord32_empty_scan",
            Empty(254),
            false,
            write,
        );
    }
}

#[test]
fn link_rs031_empty_location() {
    let objects = named_objects("niche_result");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaRecord32_missing";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    // Reuse a result with a live file tag and a distinct neighboring word.
    a.pstore(2, 0, 32);
    a.movi(12, 4);
    a.padd(10, 0, 12);
    a.pwrite(8, 10, 4);
    for r in [2, 3, 10, 11] {
        a.movi(r, 0);
    }
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(2, 2);
    a.pload(4, 2, 32);
    a.pread(0, 2, 8);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[48, 16]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001],
            |s| if s == "main" { 1 } else { 3 },
        )
        .unwrap(),
    )
    .unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &objects, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for word in [0, 0x12345678] {
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, word, 0);
        for _ in 0..1024 {
            if c.pc == stop {
                break;
            }
            assert!(matches!(c.step(&mut f), StepResult::Continue));
        }
        assert_eq!(c.pc, stop);
        assert!(c.return_stack.is_empty());
        assert_eq!(c.r[0], (word << 32) | 2);
        assert_eq!(c.r[4..6], [0, 0]);
    }
}

#[test]
fn link_rs031_nested_string() {
    let objects = named_objects("niche_result");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaRecord32_bad_length";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.mov(2, 8);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.plocal(0, 2);
    a.pload(2, 0, 32);
    a.pread(4, 2, 4);
    for (reg, off) in [(5, 0), (6, 8), (7, 16), (8, 24)] {
        a.movi(12, off);
        a.padd(10, 0, 12);
        a.pread(reg, 10, 8);
    }
    let stop = a.here() as u64 * 4;
    a.punframe();
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[64]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1],
            |s| if s == "main" { 1 } else { 3 },
        ).unwrap(),
    ).unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &objects, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    for n in [0, 17] {
        let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, n, 0);
        for _ in 0..1024 {
            if c.pc == stop {
                break;
            }
            assert!(matches!(c.step(&mut f), StepResult::Continue));
            ankald_bridge::service_literal(&mut c, &f);
        }
        assert_eq!(c.pc, stop);
        assert!(c.return_stack.is_empty());
        assert_eq!(c.r[4..9], [u32::from_le_bytes(*b"word") as u64, 1, 4, 4, n]);
    }
}

#[test]
fn link_rs031_boxed_rows() {
    let objects = named_objects("rows");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "read_row";
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.pstore(2, 0, 16);
    a.movi(12, 8);
    a.padd(10, 0, 12);
    a.movi(6, 2);
    a.pwrite(6, 10, 8);
    // Rust uses 32 bytes per entry. Its row reference needs a further
    // 16 bytes in protected storage. Leave spare capacity on both axes.
    for (base, slot, value) in [(0, 4, 23), (48, 5, 41)] {
        a.plocal(4, slot);
        a.pstore(4, 2, base + 32);
        a.movi(12, base + 8);
        a.padd(10, 2, 12);
        a.movi(6, 1);
        a.pwrite(6, 10, 8);
        a.movi(6, value);
        a.pwrite(6, 4, 8);
    }
    for r in [4, 5, 10, 11] {
        a.movi(r, 0);
    }
    a.mov(2, 8);
    a.mov(3, 9);
    let site = a.here() as u64 * 4;
    a.call(0);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[32, 144, 48, 48]).unwrap(),
            "main",
            &[(name, site)],
            &[],
            |_| &[1001, 1, 1],
            |_| 1,
        ).unwrap(),
    ).unwrap();
    let mut parts = vec![main.as_slice()];
    add_reachable(&mut parts, &objects, name);
    let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
    let run = |i, j| execute_words(&image.bytes, image.code_size as usize, i, j, stop);
    assert_eq!(run(0, 0), Ok(23));
    assert_eq!(run(1, 0), Ok(41));
    assert!(run(2, 0).is_err());
    assert!(run(1 << 59, 0).is_err());
    assert!(run(1, 1).is_err());
}

#[test]
fn link_rs031_optional_rows() {
    let objects = named_objects("rows");
    let linker = ankald_bridge::bootstrap().unwrap();
    // Model a lookup that either returns the original shared entry or None.
    for present in [true, false] {
        let mut lookup = Asm64::new();
        lookup.pframe(0);
        if !present {
            lookup.movi(0, 0);
            lookup.movi(1, 0);
        }
        lookup.punframe();
        lookup.ret();
        let provider = super::rs02::tc144(
            super::typed_calls(
                &lookup.to_bytes(),
                &Frame::independent(),
                "__ankaTagged_choose_entry",
                &[],
                &[1001, 1],
                |_| &[],
                |_| 1001,
            )
            .unwrap(),
        )
        .unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.plocal(2, 3);
        a.pstore(2, 0, 32);
        a.movi(12, 8);
        a.padd(10, 0, 12);
        a.pwrite(8, 10, 8);
        for r in [2, 3, 10, 11] {
            a.movi(r, 0);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            typed_module(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[48, 48]).unwrap(),
                "main",
                &[("row_count", site)],
                &[],
                &[1001, 1],
            )
            .unwrap(),
        )
        .unwrap();
        let image =
            ankald_bridge::link_modules(&linker, &[&main, &objects["row_count"], &provider])
                .unwrap();
        let run = |n| execute_words(&image.bytes, image.code_size as usize, n, 0, stop);
        assert_eq!(run(0), Ok(0));
        assert_eq!(run(2), Ok(if present { 2 } else { 0 }));
        if present {
            assert!(run(3).is_err());
            assert!(run(u64::MAX).is_err());
        } else {
            assert_eq!(run(3), Ok(0));
        }
    }
}

#[test]
fn link_rs031_shared_bytes() {
    let objects = named_objects("borrowed_bytes");
    let linker = ankald_bridge::bootstrap().unwrap();
    let name = "__ankaSlice_as_bytes";
    for read in [false, true] {
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(0, 2);
        a.movi(2, 73);
        a.pwrite(2, 0, 1);
        a.mov(2, 8);
        let site = a.here() as u64 * 4;
        a.call(0);
        if read {
            a.pread(4, 0, 1);
            a.mov(0, 4);
        } else {
            a.mov(0, 2);
        }
        a.punframe();
        let stop = a.here() as u64 * 4;
        a.ret();
        let main = super::rs02::tc144(
            super::typed_calls(
                &a.to_bytes(),
                &Frame::with_storage(1, 1, &[16]).unwrap(),
                "main",
                &[(name, site)],
                &[],
                |_| &[1001, 1],
                |s| if s == "main" { 1 } else { 1001 },
            )
            .unwrap(),
        )
        .unwrap();
        let mut parts = vec![main.as_slice()];
        add_reachable(&mut parts, &objects, name);
        let image = ankald_bridge::link_modules(&linker, &parts).unwrap();
        let run = |n| execute_words(&image.bytes, image.code_size as usize, n, 0, stop);
        if !read {
            assert_eq!(run(0), Ok(0));
        }
        assert_eq!(run(1), Ok(if read { 73 } else { 1 }));
        assert_eq!(run(16), Ok(if read { 73 } else { 16 }));
        assert!(run(17).is_err());
        assert!(run(u64::MAX).is_err());
    }
}
