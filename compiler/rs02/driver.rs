// Anka64 object path. Only reuse cg_clif for typed MIR -> CLIF. The module
// provides 64-bit little-endian CLIF declarations using the same scaffolding
// as C03. Never compile, finalize or serialize a RISC-V object.
fn run_anka<'tcx>(tcx: TyCtxt<'tcx>, cpu: String) -> Box<OngoingCodegen> {
    use rustc_session::config::CrateType;
    let sess = tcx.sess;
    let outputs = tcx.output_filenames(());
    let kinds = &outputs.outputs;
    let krate = tcx.crate_name(LOCAL_CRATE);
    let library = kinds.contains_key(&OutputType::Exe);
    let object = kinds.contains_key(&OutputType::Object);
    let requested = kinds
        .keys()
        .map(|k| k.shorthand())
        .collect::<Vec<_>>()
        .join(",");
    let fail = |why: &str| {
        tcx.dcx()
            .fatal(format!("Anka64: {krate} (--emit={requested}): {why}"))
    };
    if sess.target.llvm_target.as_ref() != "anka64-unknown-none" {
        fail("unexpected target triple")
    }
    if sess.target.pointer_width != 64 {
        fail("expected 64-bit pointers")
    }
    if tcx.dep_graph.is_fully_enabled() {
        fail("incremental codegen unsupported, set CARGO_INCREMENTAL=0")
    }
    if library && tcx.crate_types() != [CrateType::Rlib] {
        fail("only rlib linking is supported")
    }
    if !(object || library)
        || kinds.keys().any(|k| {
            !matches!(
                k,
                OutputType::Object
                    | OutputType::Exe
                    | OutputType::Metadata
                    | OutputType::DepInfo
                    | OutputType::Mir
            )
        })
    {
        fail("unsupported output combination")
    }
    let cgus = tcx.collect_and_partition_mono_items(()).codegen_units;
    let count: usize = cgus.iter().map(|cgu| cgu.items().len()).sum();
    if object && (cgus.len() != 1 || count != 1) {
        fail(&format!(
            "direct object output requires one function, got {count} items in {} units",
            cgus.len()
        ))
    }
    // rustc's normal link_rlib owns archive construction and lib.rmeta.
    // Keep one typed AOM per member, including when a unit has several items.
    let mut pending = Vec::with_capacity(count);
    for cgu in cgus {
        let items = cgu.items_in_deterministic_order(tcx);
        if items.is_empty() {
            continue;
        }
        for (item, _) in &items {
            match item {
                MonoItem::Static(id) => fail(&format!(
                    "unsupported static {} ({} codegen units)",
                    tcx.def_path_str(*id),
                    cgus.len()
                )),
                MonoItem::GlobalAsm(_) => fail("global assembly unsupported"),
                MonoItem::Fn(_) => (),
            }
        }
        let flags = cranelift_codegen::settings::Flags::new(cranelift_codegen::settings::builder());
        let isa = cranelift_codegen::isa::lookup("riscv64-unknown-linux-gnu".parse().unwrap())
            .unwrap()
            .finish(flags)
            .unwrap();
        let mut declarations = ObjectModule::new(
            ObjectBuilder::new(isa, "anka-clif", cranelift_module::default_libcall_names())
                .unwrap(),
        );
        super::predefine_mono_items(tcx, &mut declarations, &items);

        for (index, (item, _)) in items.iter().enumerate() {
            let MonoItem::Fn(instance) = *item else {
                unreachable!()
            };
            let bytes = anka_function(tcx, cgu, instance, &mut declarations, library, cgus.len());
            let name = if library {
                format!("{}-fn{index}", cgu.name())
            } else {
                cgu.name().to_string()
            };
            pending.push((name, bytes));
        }
    }
    // Publish only after every item passed validation.
    let mut modules = Vec::with_capacity(pending.len());
    for (name, bytes) in pending {
        let tmp =
            outputs.temp_path_for_cgu(OutputType::Object, &name, sess.invocation_temp.as_deref());
        fs::write(&tmp, bytes).unwrap_or_else(|e| fail(&e.to_string()));
        let module_regular = CompiledModule {
            name,
            kind: ModuleKind::Regular,
            object: Some(tmp),
            dwarf_object: None,
            bytecode: None,
            assembly: None,
            llvm_ir: None,
            links_from_incr_cache: vec![],
        };

        modules.push(OngoingModuleCodegen::Sync(Ok(ModuleCodegenResult {
            module_regular,
            module_global_asm: None,
            existing_work_product: None,
        })));
    }
    Box::new(OngoingCodegen {
        modules,
        allocator_module: None,
        crate_info: CrateInfo::new(tcx, cpu),
        concurrency_limiter: ConcurrencyLimiter::new(0),
    })
}

fn anka_function<'tcx>(
    tcx: TyCtxt<'tcx>,
    cgu: &CodegenUnit<'tcx>,
    instance: ty::Instance<'tcx>,
    declarations: &mut ObjectModule,
    library: bool,
    unit_count: usize,
) -> Vec<u8> {
    use rustc_middle::ty::layout::FnAbiOf;
    let fail = |why: &str| {
        tcx.dcx().fatal(format!(
            "Anka64: {why} in {}::{} ({} codegen units)",
            tcx.crate_name(LOCAL_CRATE),
            instance,
            unit_count
        ))
    };
    let abi = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(instance, ty::List::empty());
    let shared = |t: ty::Ty<'tcx>| {
        matches!(*t.kind(),
        ty::Ref(_, inner, rustc_ast::Mutability::Not) if inner == tcx.types.u64)
    };
    let reader = matches!(&abi.args[..], [arg] if shared(arg.layout.ty))
        && abi.ret.layout.ty == tcx.types.u64;
    let ty = abi.ret.layout.ty;
    let niche = matches!(ty.kind(), ty::Adt(opt, args)
        if tcx.is_lang_item(opt.did(), rustc_hir::LangItem::Option)
        && matches!(args.type_at(0).kind(), ty::Adt(nz, inner)
            if tcx.is_diagnostic_item(rustc_span::sym::NonZero, nz.did())
            && inner.type_at(0)==tcx.types.u64));
    let scalar = |t: ty::Ty<'tcx>| match t.kind() {
        ty::Bool | ty::Char => true,
        ty::Int(k) => *k != ty::IntTy::I128,
        ty::Uint(k) => *k != ty::UintTy::U128,
        _ => false,
    };
    let slice = |t: ty::Ty<'tcx>| {
        matches!(*t.kind(),
        ty::Ref(_, inner, rustc_ast::Mutability::Not)
            if matches!(*inner.kind(), ty::Slice(elem) if elem == tcx.types.u8))
    };
    let lane = |t: ty::Ty<'tcx>, bits: u64| (bits as u32, matches!(t.kind(), ty::Int(_)));
    // None expands to a protected byte pair and a separate usize length.
    let param = |t, bits| (!slice(t)).then(|| lane(t, bits));
    // FnAbi has already substituted the instance's generic arguments.
    // Never infer scalar status from the machine width of a pointer.
    if abi.conv != rustc_abi::CanonAbi::Rust
        || abi.c_variadic
        || abi.args.len() > 8
        || !reader
            && abi
                .args
                .iter()
                .any(|arg| !scalar(arg.layout.ty) && !slice(arg.layout.ty))
        || !(scalar(ty) || niche)
    {
        fail("unsupported scalar ABI");
    }
    let name = if library {
        tcx.symbol_name(instance).name.to_owned()
    } else {
        tcx.item_name(instance.def_id()).to_string()
    };
    // CLIF erases the distinction between a reference and integer. Accept
    // the direct borrow call only with the matching Rust declaration in MIR.
    let mir = tcx.instance_mir(instance.def);
    let mut targets = Vec::new();
    let mut import = None;
    let mut alloc_symbols = [None; 4];
    for bb in mir.basic_blocks.iter() {
        if let rustc_middle::mir::TerminatorKind::Call { func, .. } = &bb.terminator().kind {
            let ty::FnDef(id, args) = *func.ty(&mir.local_decls, tcx).kind() else {
                fail("expected direct borrow call")
            };
            // Bind the pinned alloc crate's foreign shims before CLIF erases pointer types.
            if !id.is_local()
                && tcx.crate_name(id.krate).as_str() == "alloc"
                && tcx.is_foreign_item(id)
                && matches!(&abi.args[..], [arg] if arg.layout.ty == tcx.types.u64)
                && ty == tcx.types.u64
            {
                let shim = match tcx.item_name(id).as_str() {
                    "__rust_no_alloc_shim_is_unstable_v2" => 0,
                    "__rust_alloc" => 1,
                    "__rust_alloc_zeroed" => 2,
                    "__rust_dealloc" => 3,
                    _ => fail("unsupported allocator shim"),
                };
                alloc_symbols[shim] = Some(tcx.symbol_name(ty::Instance::mono(tcx, id)).name);
                continue;
            }
            let env = ty::TypingEnv::fully_monomorphized();
            let args = instance.instantiate_mir_and_normalize_erasing_regions(
                tcx,
                env,
                ty::EarlyBinder::bind(args),
            );
            let Some(callee) = ty::Instance::try_resolve(tcx, env, id, args).ok().flatten() else {
                fail("unresolved direct call")
            };
            let target =
                FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty());
            if target.conv == rustc_abi::CanonAbi::Rust
                && !target.c_variadic
                && scalar(target.ret.layout.ty)
                && target
                    .args
                    .iter()
                    .all(|a| scalar(a.layout.ty) || slice(a.layout.ty))
            {
                let params: Vec<_> = target
                    .args
                    .iter()
                    .map(|a| param(a.layout.ty, a.layout.size.bits()))
                    .collect();
                targets.push((
                    callee,
                    params,
                    lane(target.ret.layout.ty, target.ret.layout.size.bits()),
                ));
                continue;
            }
            // Reject untyped imports if cg_clif leaves a call in the CLIF.
            if name != "main" {
                continue;
            }
            let sig = tcx.fn_sig(id).instantiate_identity().skip_binder();
            if import.is_some()
                || reader
                || !args.is_empty()
                || !matches!(&abi.args[..], [arg] if arg.layout.ty == tcx.types.u64)
                || ty != tcx.types.u64
                || sig.abi != rustc_abi::ExternAbi::Rust
                || !matches!(sig.inputs(), [arg] if shared(*arg))
                || sig.output() != tcx.types.u64
            {
                fail("unsupported borrow call");
            }
            import = Some(tcx.symbol_name(ty::Instance::mono(tcx, id)).name.to_owned());
        }
    }
    let func = crate::base::codegen_fn(
        tcx,
        cgu.name(),
        None,
        &mut TypeDebugContext::default(),
        Function::new(),
        declarations,
        instance,
    )
    .func;
    if let Some(path) = std::env::var_os("ANKA_RS02_CLIF") {
        fs::write(path, func.display().to_string()).unwrap_or_else(|e| fail(&e.to_string()));
    }
    if alloc_symbols.iter().any(Option::is_some) {
        if import.is_some() {
            fail("mixed heap and borrow imports");
        }
        let ids = alloc_symbols.map(|symbol| {
            let Some(cranelift_module::FuncOrDataId::Func(id)) =
                symbol.and_then(|s| declarations.get_name(s))
            else {
                fail("incomplete allocator shim set")
            };
            id.as_u32()
        });
        anka_vcode_probe::emit_heap(&func, &name, ids)
    } else if reader || import.is_some() {
        let target = import.as_deref().map(|symbol| {
            let Some(cranelift_module::FuncOrDataId::Func(id)) = declarations.get_name(symbol)
            else {
                fail("borrow import name mismatch")
            };
            (symbol, id.as_u32())
        });
        anka_vcode_probe::emit_borrow(&func, &name, target)
    } else {
        let params: Vec<_> = abi
            .args
            .iter()
            .map(|a| param(a.layout.ty, a.layout.size.bits()))
            .collect();
        let imports = targets
            .into_iter()
            .filter_map(|(callee, args, ret)| {
                let symbol = tcx.symbol_name(callee).name;
                let cranelift_module::FuncOrDataId::Func(id) = declarations.get_name(symbol)?
                else {
                    return None;
                };
                Some((id.as_u32(), (symbol.to_owned(), args, ret)))
            })
            .collect();
        anka_vcode_probe::emit_rs02(
            &func,
            &name,
            &params,
            lane(ty, abi.ret.layout.size.bits()),
            &imports,
        )
    }
    .unwrap_or_else(|e| fail(&e))
}
