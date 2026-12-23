//! Build-only publication oracle and the supervisor's native admission routine.
use super::*;
use anka::anka64::isa::{R10, R11, R12, R3, R6, R7, R8, R9};
use storage::{require_eq, sector, transfer};

fn get(bytes: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap())
}
fn put(bytes: &mut [u8], i: usize, v: u64) {
    bytes[i..i + 8].copy_from_slice(&v.to_le_bytes())
}

fn framed(mut module: Vec<u8>, root: bool) -> Vec<u8> {
    let size = get(&module, 40);
    let mut meta = vec![];
    words(
        &mut meta,
        &[
            1345400887,
            7,
            size,
            1,
            0,
            size,
            if root { 32 } else { 16 },
            if root { 2 } else { 1 },
            0,
            16,
            16,
            1,
        ],
    );
    if root {
        words(&mut meta, &[16, 16, 16, 3]);
    }
    words(&mut meta, &[0, 0, 0]);
    let at = get(&module, 56) as usize;
    for i in [24, 64, 80, 96] {
        let n = get(&module, i) + meta.len() as u64;
        put(&mut module, i, n);
    }
    module.splice(at..at, meta);
    AomModule::parse(&module).unwrap();
    module
}

// The Anka bootstrap and reference link above validate both complete profiles.
// Snapshot the selected fields once for reset on a standalone board.
fn config(key: &str, default: &str) -> impl Fn(&str) -> u64 {
    let text = std::env::var_os(key).map(|p| std::fs::read_to_string(p).unwrap());
    let selected = text.unwrap_or_else(|| default.to_owned());
    move |name| {
        let mut values = selected
            .lines()
            .filter_map(|line| line.trim().split_once('='))
            .filter(|(k, _)| k.trim() == name);
        let value = values.next().unwrap().1.trim().parse().unwrap();
        assert!(values.next().is_none());
        value
    }
}
pub fn build(linker: &[u8], dir: Option<std::path::PathBuf>) {
    for byte in [false, true] {
        build_profile(linker, dir.as_deref(), byte);
    }
}
fn build_profile(linker: &[u8], dir: Option<&std::path::Path>, byte: bool) {
    let baseline = handoff(linker, true, Some(false), true, None);
    let end = 176 + get(&baseline, 8) as usize;
    let (root, leaf) = if byte {
        // Read the external fixture only when rebuilding admission evidence.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../anka/scripts/fixtures/ba155-byte-sites.aom");
        (
            std::fs::read(path).expect("BA155 requires Anka's compiler-produced byte-site AOM"),
            Vec::new(),
        )
    } else {
        let mut leaf = Asm64::new();
        leaf.pframe(0);
        leaf.movi(R0, 1);
        leaf.punframe();
        leaf.ret();
        let leaf = framed(object("spawn_code", leaf), false);
        // Reuse the exact integrated init, replacing its immediate spawn request
        // with a typed import. The guard and child are outside the root function.
        let mut body = Asm64::new();
        for w in baseline[end + 4..end + 156].chunks_exact(4) {
            body.words_mut()
                .push(u32::from_le_bytes(w.try_into().unwrap()));
        }
        assert_eq!(body.words_mut()[17], 0x58000001);
        body.words_mut()[17] = 0xc8000000;
        let root = framed(output::caller(object("main", body), &leaf, 17), true);
        (root, leaf)
    };
    let inputs = if byte {
        vec![root.as_slice()]
    } else {
        vec![root.as_slice(), leaf.as_slice()]
    };
    let image = run_ankald(linker, &inputs, "main").unwrap();
    println!(
        "root {} leaf {} linked {} code {} entry {} lit {}",
        root.len(),
        leaf.len(),
        image.bytes.len(),
        image.code_size,
        image.entry,
        image.lit_start
    );
    assert_eq!(
        (image.code_size, image.entry),
        (if byte { 156 } else { 168 }, 0)
    );
    let mut disk = vec![0; if byte { 7168 } else { 3072 }];
    if byte {
        assert!(image.bytes.len() <= 2560 && root.len() <= 4096);
        disk[..image.bytes.len()].copy_from_slice(&image.bytes);
        disk[3072..3072 + root.len()].copy_from_slice(&root);
        disk[2560..2568].copy_from_slice(b"ANKABA01");
    } else {
        for (base, data, cap) in [
            (0, &root, 1024),
            (1024, &leaf, 1024),
            (2048, &image.bytes, 512),
        ] {
            assert!(data.len() <= cap);
            disk[base..base + data.len()].copy_from_slice(data);
        }
        disk[2560..2568].copy_from_slice(b"ANKALD01");
    }
    for (i, v) in [
        1,
        root.len() as u64,
        leaf.len() as u64,
        image.code_size,
        image.lit_start,
        image.entry,
        image.bytes.len() as u64,
    ]
    .into_iter()
    .enumerate()
    {
        put(&mut disk, 2568 + i * 8, v);
    }
    disk[2624..2628].copy_from_slice(b"main");
    disk[3071] = 0xa5;
    let memory = config(
        "ANKA_LINKER_MEMORY_CONFIG",
        include_str!("../../../anka/config/linker-memory.conf"),
    );
    let policy = config(
        "ANKA_COMPILER_RUN_CONFIG",
        include_str!("../../../anka/config/compiler-run.conf"),
    );
    let scratch = 3 * (root.len() + leaf.len()) as u64;
    assert!(scratch <= if byte { 12288 } else { 4096 });
    let limits = [
        policy("application_output_bytes"),
        policy("control_work"),
        scratch,
        memory("application_stack_bytes"),
        policy("link_dispatches"),
        memory("application_ram_bytes"),
        memory("application_virtual_bytes"),
        memory("application_placement_base"),
        memory("application_placement_bytes"),
        linker.len() as u64,
    ];
    for (i, v) in limits.into_iter().enumerate() {
        put(&mut disk, 2640 + i * 8, v);
    }
    let mut rom = baseline[..end].to_vec();
    let klen = end - 176;
    let patch = 176 + 328 + 4;
    assert_eq!(get(&rom, patch) as u32, 0x54080004);
    rom[patch..patch + 4]
        .copy_from_slice(&(if byte { 0x54080007u32 } else { 0x54080006u32 }).to_le_bytes());
    // Detour at the first grant request. Return past the displaced MOVI
    // only after the guest has published a sealed source for that grant.
    let start = (176 + 328..end)
        .step_by(4)
        .find(|&i| get(&rom, i) as u32 == 0x58800101)
        .unwrap();
    let jump = 0xc3c00000 | ((end - start) / 4) as u32;
    rom[start..start + 4].copy_from_slice(&jump.to_le_bytes());
    let main = get(linker, 0) as u32;
    assert_eq!(main >> 26, 0x32);
    let mut a = Asm64::new();
    startup(&mut a, byte);
    let call = a.here();
    a.call(0);
    finish(&mut a, byte);
    a.movi(R2, 257);
    a.bcc(Cond::Al, -(((end - start) / 4) as i32) + 1 - a.here());
    let disp = a.here() - call + (main & 0x3fffff) as i32;
    a.words_mut()[call as usize] = 0xc8000000 | disp as u32;
    rom.extend(a.to_bytes());
    rom.extend(linker);
    let n = rom.len() - 176;
    for (at, v) in [
        (8, n as u64),
        (32, 16),
        (40, if byte { 7 } else { 6 }),
        (56, if byte { 1023 } else { 511 }),
        (136, 0),
    ] {
        put(&mut rom, at, v);
    }
    rom.extend(&baseline[end + 156..]);
    rom.extend(&disk);
    println!("kernel {klen} + loader and linker = {n}");
    for (name, data) in [
        (if byte { "ba155.rom" } else { "admit.rom" }, rom),
        (if byte { "ba155.disk" } else { "admit.disk" }, disk),
    ] {
        if let Some(d) = &dir {
            std::fs::write(d.join(name), data).unwrap()
        } else {
            assert_eq!(
                data,
                std::fs::read(format!("mcpur2/evidence/{name}")).unwrap()
            )
        }
    }
}

fn base(a: &mut Asm64) {
    a.movi(R8, 65536);
    a.add(R8, R8, R8);
}
fn startup(a: &mut Asm64, byte: bool) {
    a.movi(R12, 0x9dd0);
    base(a);
    // Check the committed directory before using any sizes or entry bytes.
    transfer(a, 5, false);
    sector(a, 5, false);
    for (offset, src) in [(152, 16), (168, 24), (176, 64)] {
        a.ld(R2, R12, 48 + src);
        a.st(R2, R8, offset);
    }
    // The extra eight sectors hold the complete compiler-produced AOM.
    // In both layouts sector five remains the publication directory.
    for lba in (0..5).chain(6..if byte { 14 } else { 6 }) {
        transfer(a, lba, false);
        sector(a, lba, false);
        a.movi(R9, 512);
        a.movi(R10, 0x9e00);
        a.addi(R11, R8, 512 + (if lba >= 6 { lba - 1 } else { lba }) * 512);
        copy(a, false);
    }
    for (off, value) in [(0, if byte { 1 } else { 2 }), (40, 4), (48, -1), (112, 143)] {
        a.movi(R2, value);
        a.st(R2, R8, off);
    }
    for (off, delta) in [
        (8, 144),
        (16, if byte { 8192 } else { 4096 }),
        (32, 176),
        (144, if byte { 3072 } else { 512 }),
        (160, 1536),
    ] {
        a.addi(R2, R8, delta);
        a.st(R2, R8, off);
    }
    a.movi(R7, 0x91b0 + 2640);
    for (off, src) in [(96, 0), (104, 0), (120, 8), (24, 16)] {
        a.ld(R2, R7, src);
        a.st(R2, R8, off);
    }
    a.ld(R2, R7, 24);
    a.addi(SP, R8, if byte { 20480 } else { 8192 });
    a.add(SP, SP, R2);
}
fn copy(a: &mut Asm64, compare: bool) {
    let again = a.here();
    a.ld(R2, R10, 0);
    if compare {
        a.ld(R3, R11, 0);
        a.cmp(R2, R3);
        require_eq(a)
    } else {
        a.st(R2, R11, 0)
    }
    a.addi(R10, R10, 8);
    a.addi(R11, R11, 8);
    a.subi(R9, R9, 8);
    a.bcc(Cond::Ne, again - a.here());
}
fn finish(a: &mut Asm64, byte: bool) {
    base(a);
    a.ld(R2, R8, 48);
    a.cmpi(R2, 0);
    require_eq(a);
    a.movi(R7, 0x91b0 + 2560);
    for off in [56, 64, 72, 80] {
        a.ld(R2, R8, off);
        a.ld(R3, R7, off - 24);
        a.cmp(R2, R3);
        require_eq(a);
    }
    a.ld(R9, R8, 80);
    a.addi(R10, R8, if byte { 8192 } else { 4096 });
    a.addi(R11, R8, if byte { 512 } else { 2560 });
    copy(a, true);
    a.movi(R6, 0x9100);
    a.ld(SP, R6, 144);
    a.ld(R1, R6, 96);
    a.ld(R2, R8, 56);
    a.st(R2, R1, 0xde8);
}
