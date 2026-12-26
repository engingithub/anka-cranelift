#[test]
fn link_rs031_fp06() {
    let root = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap());
    let rust = named_objects("fp06");
    assert_eq!(rust.len(), 13);
    let dir = root.join("fp06");
    let c_dir = dir.join("ankacc");
    fs::create_dir_all(&c_dir).unwrap();
    let stage = anka::anka64::dev_compiler::fp06_stage();
    let c = |name: &str| {
        let source = fs::read(dir.join(format!("{name}.c"))).unwrap();
        let bytes = anka::anka64::dev_compiler::fp06_compile(&stage, &source);
        ankald_bridge::validate_data(&bytes).unwrap();
        fs::write(c_dir.join(format!("{name}.aom")), &bytes).unwrap();
        bytes
    };
    let defs = c("defs");
    let calls = c("calls");
    let live = c("live");
    let ptr = c("ptr");
    let add = c("add");
    let sum = super::rs02::tc144(fs::read(root.join("fp04/__addtf3.aom")).unwrap()).unwrap();
    fs::create_dir_all(dir.join("runtime")).unwrap();
    fs::write(dir.join("runtime/__addtf3.aom"), &sum).unwrap();
    // Negative controls use valid, independently compiled objects.
    // Keep them out of the positive link sets.
    let bad_def = c("bad_def");
    let bad_call = c("bad_call");
    let linker = ankald_bridge::bootstrap().unwrap();
    let execute = |name: &str,
                   params: &[u64],
                   result: u64,
                   modules: &[&[u8]],
                   rows: &[([u64; 8], [u64; 2])],
                   depth: usize| {
        let pointer = params.contains(&1007);
        let mut a = Asm64::new();
        a.pframe(0);
        if pointer {
            a.plocal(4, 0);
            a.movi(10, 0);
            a.pwrite(10, 4, 1);
            a.movi(10, 0);
            a.movi(11, 0);
        }
        let site = a.here() as u64 * 4;
        a.call(0);
        if pointer {
            a.plocal(4, 0);
            a.pread(2, 4, 1);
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
            |_| params,
            |s| if s == "main" { 1 } else { result },
        )
        .unwrap();
        let main = super::rs02::tc144(main).unwrap();
        let mut parts = vec![main.as_slice()];
        parts.extend_from_slice(modules);
        if name == "via_s" {
            assert!(
                ankald_bridge::link_modules(&linker, &[&main, &rust["via_s"], &bad_def]).is_err()
            );
        }
        if name == "call_d" {
            // Match the entry to the bad C caller so only the C -> Rust
            // edge is inconsistent.
            let wrong = super::typed_calls(
                &a.to_bytes(),
                &Frame::independent(),
                "main",
                &[("wrong", site)],
                &[],
                |_| &[17, 12, 17],
                |s| if s == "main" { 1 } else { 17 },
            )
            .unwrap();
            let wrong = super::rs02::tc144(wrong).unwrap();
            assert!(
                ankald_bridge::link_modules(&linker, &[&wrong, &bad_call, &rust["rust_d"]])
                    .is_err()
            );
        }
        let image =
            ankald_bridge::link_modules(&linker, &parts).unwrap_or_else(|e| panic!("{name}: {e}"));
        let capture = Replay::new(name, &image);
        fs::write(dir.join(format!("{name}.bin")), &image.bytes).unwrap();
        for &(input, want) in rows {
            let (mut cpu, mut fabric) = machine(&image.bytes, image.code_size as usize, 0, 0);
            cpu.r[..8].copy_from_slice(&input);
            let mut peak = 0;
            let initial = cpu.r[..10].try_into().unwrap();
            let mut path = 0u64;
            for step_count in 1..10000 {
                path = path.rotate_left(7) ^ cpu.pc;
                let pc = cpu.pc;
                let step = cpu.step(&mut fabric);
                assert!(
                    matches!(step, StepResult::Continue),
                    "{name} at {pc} {step:?} {:x?} input={input:x?}",
                    cpu.r
                );
                if cpu.return_stack.len() > peak {
                    peak = cpu.return_stack.len();
                    if pointer {
                        // Check lanes on every hop. Successful *p = 93
                        // independently checks the authority in R4:R5.
                        assert_eq!(&cpu.r[..3], &input[..3]);
                        assert_eq!(cpu.r[6], input[6]);
                    }
                }
                if cpu.pc == stop {
                    capture.record(
                        &initial,
                        &cpu,
                        step_count,
                        path,
                        if pointer {
                            3
                        } else if result == 19 {
                            2
                        } else {
                            1
                        },
                    );
                    break;
                }
            }
            assert_eq!(cpu.pc, stop, "{name}");
            assert_eq!(peak, depth, "{name}");
            assert!(cpu.return_stack.is_empty());
            let n = if result == 19 { 2 } else { 1 };
            assert_eq!(&cpu.r[..n], &want[..n], "{name} {input:x?}");
            if pointer {
                assert_eq!(cpu.r[2], 93);
            }
        }
    };
    let from_c: [&[u8]; 5] = [
        &calls,
        &rust["rust_h"],
        &rust["rust_s"],
        &rust["rust_d"],
        &rust["rust_q"],
    ];
    for (suffix, tag, frac, bits) in [
        ("h", 16u64, 10, 16),
        ("s", 17, 23, 32),
        ("d", 18, 52, 64),
        ("q", 19, 112, 128),
    ] {
        let sign = 1u128 << (bits - 1);
        let inf = sign - (1 << frac);
        let values = [
            0,
            sign,
            1,
            inf - 1,
            inf,
            inf | sign,
            inf | 1,
            sign | inf | (1 << (frac - 1)) | 0x15,
        ];
        let mut rows = Vec::new();
        for (i, &x) in values.iter().enumerate() {
            let y = values[(i + 3) % values.len()];
            for flag in [0, u64::MAX] {
                let mut input = [0; 8];
                if bits == 128 {
                    input[..5].copy_from_slice(&[
                        x as u64,
                        (x >> 64) as u64,
                        flag,
                        y as u64,
                        (y >> 64) as u64,
                    ]);
                } else {
                    input[..3].copy_from_slice(&[x as u64, flag, y as u64]);
                }
                let pick = if flag == 0 { x } else { y };
                rows.push((input, [pick as u64, (pick >> 64) as u64]));
            }
        }
        let via = format!("via_{suffix}");
        execute(&via, &[tag, 12, tag], tag, &[&rust[&via], &defs], &rows, 2);
        execute(
            &format!("call_{suffix}"),
            &[tag, 12, tag],
            tag,
            &from_c,
            &rows,
            2,
        );
    }
    let x = [0x123456789abcdef0, 0xffff800000000001];
    let y = [0x7654321012345678, 0x3fff000000000000];
    let rows = [0, 1].map(|flag| {
        (
            [0x80000000, x[0], x[1], flag, y[0], y[1], 0, 0],
            if flag == 0 { x } else { y },
        )
    });
    execute(
        "rust_live",
        &[17, 19, 12, 19],
        19,
        &[&rust["rust_live"], &defs],
        &rows,
        2,
    );
    execute(
        "c_live",
        &[17, 19, 12, 19],
        19,
        &[&live, &rust["rust_pick"]],
        &rows,
        2,
    );
    execute(
        "c_forward",
        &[17, 19, 1007, 16],
        19,
        &[&ptr, &rust["rust_forward"], &defs],
        &[([0x80000000, x[0], x[1], 0, 0, 0, 0x7e15, 0], x)],
        3,
    );
    // Rust -> AnkaCC -> Rust -> native FP04 provider. Include all
    // binary128 addition vectors, including NaN normalization.
    let reference = fs::read_to_string(root.join("fp04/vectors.txt")).unwrap();
    let mut sums = Vec::new();
    for line in reference.lines().filter_map(|s| s.strip_prefix("add128 ")) {
        let mut fields = line
            .split_whitespace()
            .map(|s| u128::from_str_radix(s, 16).unwrap());
        let (x, y, want) = (
            fields.next().unwrap(),
            fields.next().unwrap(),
            fields.next().unwrap(),
        );
        sums.push((
            [
                x as u64,
                (x >> 64) as u64,
                y as u64,
                (y >> 64) as u64,
                0,
                0,
                0,
                0,
            ],
            [want as u64, (want >> 64) as u64],
        ));
    }
    assert_eq!(sums.len(), 400);
    execute(
        "rust_chain",
        &[19, 19],
        19,
        &[&rust["rust_chain"], &add, &rust["rust_add"], &sum],
        &sums,
        4,
    );
}
