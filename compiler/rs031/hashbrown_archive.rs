// Appended only by check-hashbrown-archives.py. Cargo can repartition
// codegen units, so select roots by their ABI and direct call edges.
fn archive_root(
    modules: &std::collections::BTreeMap<String, Vec<u8>>,
    params: &[u64],
    result: u64,
    callee: &[u64],
    callee_result: u64,
) -> String {
    let mut roots = modules.iter().filter(|(_, bytes)| {
        let m = AomModule::parse(bytes).unwrap();
        let s = &m.symbols[0];
        s.parameter_types == params
            && s.return_type == result
            && m.symbols.iter().any(|t| {
                t.is_import() && t.parameter_types == callee && t.return_type == callee_result
            })
    });
    let root = roots.next().expect("missing hashbrown entry").0.clone();
    assert!(roots.next().is_none(), "ambiguous hashbrown entry");
    root
}

#[test]
fn guest_hashbrown_archives() {
    use ControlCase::*;
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut deps = std::collections::BTreeMap::new();
    let mut ambiguous = std::collections::BTreeSet::new();
    // full_buckets_indices imports a pointer-returning helper from alloc.
    // Only admit a cross-crate provider if its definition is unambiguous.
    for folder in ["core", "alloc"] {
        let dir = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap()).join(folder);
        for entry in fs::read_dir(dir).unwrap() {
            let bytes = fs::read(entry.unwrap().path()).unwrap();
            let m = AomModule::parse(&bytes).unwrap();
            let name = m.symbols[0].name.clone();
            if deps.get(&name).is_some_and(|old| old != &bytes) {
                ambiguous.insert(name);
            } else {
                deps.insert(name, bytes);
            }
        }
    }
    let resolve = |modules: &mut std::collections::BTreeMap<String, Vec<u8>>,
                   mut todo: Vec<String>| {
        let mut seen = std::collections::BTreeSet::new();
        while let Some(name) = todo.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            let m = AomModule::parse(&modules[&name]).unwrap();
            for s in m.symbols.iter().filter(|s| s.is_import()) {
                if !modules.contains_key(&s.name) {
                    if s.return_type == 3 && s.name.contains("9panicking") {
                        // ctrl's debug assertion reaches panic at index 16. Like
                        // bounds_trap, fault locally instead of issuing a syscall
                        // with the Rust panic arguments as service registers.
                        let mut trap = Asm64::new();
                        trap.pframe(0);
                        trap.movi(8, 0);
                        trap.pread(8, 8, 1);
                        trap.punframe();
                        trap.ret();
                        let stub = super::typed_calls(
                            &trap.to_bytes(),
                            &Frame::independent(),
                            &s.name,
                            &[],
                            &s.parameter_types,
                            |_| &[],
                            |_| 3,
                        )
                        .unwrap();
                        modules.insert(s.name.clone(), super::rs02::tc144(stub).unwrap());
                        seen.insert(s.name.clone());
                        continue;
                    }
                    assert!(
                        !ambiguous.contains(&s.name),
                        "conflicting providers for {}",
                        s.name
                    );
                    let obj = deps
                        .get(&s.name)
                        .unwrap_or_else(|| panic!("no provider for {}", s.name));
                    modules.insert(s.name.clone(), obj.clone());
                }
                todo.push(s.name.clone());
            }
        }
        modules.retain(|k, _| seen.contains(k));
    };
    let mut old = named_objects("0.15.5");
    let next = archive_root(&old, &[1001], 1, &[1001, 1, 1, 1, 1001], 1001);
    resolve(&mut old, vec![next.clone()]);
    check_hash_iterator(&linker, &old, &next);
    for version in ["0.16.0", "0.16.1"] {
        let mut modules = named_objects(version);
        let ctrl = archive_root(&modules, &[1001, 1], 1001, &[1001, 1, 1], 1001);
        let mut cases = vec![(ctrl, Cursor)];
        if version == "0.16.1" {
            cases.push((
                archive_root(&modules, &[1001, 1001], 3, &[1001, 1], 1001),
                Scan(42 + 0x8080808080808080),
            ));
            cases.push((
                archive_root(&modules, &[1001], 3, &[1001, 1001], 3),
                Empty(255),
            ));
            cases.push((
                archive_root(&modules, &[1001], 3, &[1001, 1001, 1], 3),
                EmptyHash,
            ));
        }
        resolve(
            &mut modules,
            cases.iter().map(|(name, _)| name.clone()).collect(),
        );
        for (name, case) in cases {
            eprintln!("hashbrown {version} {name}");
            check_control_table(&linker, &modules, &name, case, false, false);
            if matches!(case, Cursor | Scan(_)) {
                check_control_table(&linker, &modules, &name, case, true, false);
            }
            if matches!(case, Cursor | Empty(_)) {
                check_control_table(&linker, &modules, &name, case, false, true);
            }
        }
    }
}

// Exercise RawIterHashInner::next on the previously working guest version.
fn check_hash_iterator(
    linker: &[u8],
    modules: &std::collections::BTreeMap<String, Vec<u8>>,
    name: &str,
) {
    // The protected ctrl slot follows a rounded 56-byte iterator.
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(0, 2);
    a.plocal(2, 3);
    a.pstore(2, 0, 64);
    a.movi(6, 0);
    for offset in [8, 16, 24, 32, 40, 48] {
        a.movi(12, offset);
        a.padd(4, 0, 12);
        if offset == 8 {
            a.pwrite(8, 4, 8);
        } else if offset == 16 {
            a.pwrite(9, 4, 8);
        } else if offset == 48 {
            a.movi(6, 42);
            a.pwrite(6, 4, 1);
        } else {
            a.pwrite(6, 4, 8);
        }
    }
    a.movi(6, -1);
    for offset in [0, 8, 16, 24] {
        a.movi(12, offset);
        a.padd(4, 2, 12);
        a.pwrite(6, 4, 8);
    }
    a.movi(6, 42);
    for offset in [0, 10, 16] {
        a.movi(12, offset);
        a.padd(4, 2, 12);
        a.pwrite(6, 4, 1);
    }
    a.movi(10, 0);
    a.movi(11, 0);
    let site = a.here() as u64 * 4;
    a.call(0);
    // Return zero for None and index + 1 for Some(index).
    a.cmpi(0, 0);
    a.bcc(anka::anka64::isa::Cond::Eq, 3);
    a.mov(0, 1);
    a.addi(0, 0, 1);
    a.punframe();
    let stop = a.here() as u64 * 4;
    a.ret();
    let main = super::rs02::tc144(
        super::typed_calls(
            &a.to_bytes(),
            &Frame::with_storage(1, 1, &[80, 32]).unwrap(),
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
    add_reachable(&mut parts, modules, name);
    let image = ankald_bridge::link_modules(linker, &parts).unwrap();
    let run = |mask, n| {
        run_image_limit(
            &image.bytes,
            image.code_size as usize,
            mask,
            n,
            stop,
            FaultReason::ControlFlowViolation,
            32768,
        )
    };
    assert_eq!(run(15, 0), Ok(11));
    assert_eq!(run(15, 3), Ok(1));
    assert_eq!(run(15, 7), Ok(1));
    assert_eq!(run(31, 0), Err(39));
}
