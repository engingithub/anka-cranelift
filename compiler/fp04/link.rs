#[test]
fn link_rs031_fp04() {
    let callers = named_objects("fp03");
    let defs = named_objects("fp04");
    assert_eq!(defs.len(), 16);
    let vectors = fs::read_to_string(
        PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap()).join("fp04/vectors.txt"),
    )
    .unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    for (width, mode) in [(16, "hf"), (32, "sf"), (64, "df"), (128, "tf")] {
        for op in ["add", "sub", "mul", "div"] {
            let key = format!("{op}{width}");
            let name = if width == 128 {
                format!("__ankaW_{key}")
            } else {
                key.clone()
            };
            let helper = &defs[&format!("__{op}{mode}3")];
            let module = AomModule::parse(helper).unwrap();
            let sub = op == "sub";
            assert_eq!(module.symbols.len(), 1 + sub as usize, "{key}");
            assert_eq!(module.relocations.len(), sub as usize, "{key}");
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
                &vec![1; if width == 128 { 4 } else { 2 }],
            )
            .unwrap();
            let mut modules: Vec<&[u8]> = vec![&main, &callers[&name], helper];
            if sub {
                let add = format!("__add{mode}3");
                assert_eq!(module.symbols[1].name, add);
                modules.push(&defs[&add]);
            }
            let image = ankald_bridge::link_modules(&linker, &modules).unwrap();
            let capture = Replay::new(&key, &image);
            let mut count = 0;
            for line in vectors
                .lines()
                .filter(|l| l.starts_with(&format!("{key} ")))
            {
                let mut fields = line
                    .split_whitespace()
                    .skip(1)
                    .map(|v| u128::from_str_radix(v, 16).unwrap());
                let (x, y, want) = (
                    fields.next().unwrap(),
                    fields.next().unwrap(),
                    fields.next().unwrap(),
                );
                let (mut c, mut f) = machine(&image.bytes, image.code_size as usize, 0, 0);
                if width == 128 {
                    c.r[..4].copy_from_slice(&[
                        x as u64,
                        (x >> 64) as u64,
                        y as u64,
                        (y >> 64) as u64,
                    ]);
                } else {
                    c.r[0] = x as u64;
                    c.r[1] = y as u64;
                }
                let initial = c.r[..10].try_into().unwrap();
                let mut path = 0u64;
                for step_count in 1..20000 {
                    path = path.rotate_left(7) ^ c.pc;
                    let step = c.step(&mut f);
                    assert!(
                        matches!(step, StepResult::Continue),
                        "{line} at {} {step:?}",
                        c.pc
                    );
                    if c.pc == stop {
                        capture.record(
                            &initial,
                            &c,
                            step_count,
                            path,
                            if width == 128 { 2 } else { 1 },
                        );
                        break;
                    }
                }
                assert_eq!(c.pc, stop, "{line}");
                assert!(c.return_stack.is_empty());
                let got = c.r[0] as u128
                    | if width == 128 {
                        (c.r[1] as u128) << 64
                    } else {
                        0
                    };
                assert_eq!(got, want, "{line} got {got:x}");
                count += 1;
            }
            assert_eq!(count, if key == "div16" { 65936 } else { 400 });
        }
    }
}
