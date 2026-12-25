// Anka64 object path. Only reuse cg_clif for typed MIR -> CLIF. The module
// provides 64-bit little-endian CLIF declarations using the same scaffolding
// as C03. Never compile, finalize or serialize a RISC-V object.
fn run_anka<'tcx>(tcx: TyCtxt<'tcx>, cpu: String) -> Box<OngoingCodegen> {
    use rustc_middle::ty::layout::FnAbiOf;
    let sess = tcx.sess;
    let outputs = tcx.output_filenames(());
    let fail = |why: &str| tcx.dcx().fatal(format!("Anka64: {why}"));
    if sess.target.llvm_target.as_ref() != "anka64-unknown-none"
        || sess.target.pointer_width != 64
        || outputs.outputs.len() != 1
        || !outputs.outputs.contains_key(&OutputType::Object)
        || tcx.dep_graph.is_fully_enabled()
    {
        fail("expected non-incremental anka64-unknown-none --emit=obj");
    }
    let [cgu] = tcx.collect_and_partition_mono_items(()).codegen_units else {
        fail("expected one codegen unit")
    };
    let items = cgu.items_in_deterministic_order(tcx);
    let [(MonoItem::Fn(instance), _)] = items.as_slice() else {
        fail("expected one function per AOM")
    };
    let instance = *instance;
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
    if !instance.def_id().is_local()
        || !instance.args.is_empty()
        || abi.conv != rustc_abi::CanonAbi::Rust
        || abi.c_variadic
        || abi.args.len() > 8
        || !reader
            && abi.args.iter().any(|arg| {
                !matches!(arg.layout.ty.kind(), ty::Bool) && arg.layout.ty != tcx.types.u64
            })
        || (ty != tcx.types.u64 && !niche)
        || abi.ret.layout.size.bytes() != 8
    {
        fail("unsupported scalar ABI");
    }
    let name = tcx.item_name(instance.def_id()).to_string();
    // CLIF erases the distinction between a reference and integer. Accept
    // the direct borrow call only with the matching Rust declaration in MIR.
    let mir = tcx.instance_mir(instance.def);
    let mut import = None;
    let mut alloc_symbols = [None; 4];
    for bb in mir.basic_blocks.iter() {
        if let rustc_middle::mir::TerminatorKind::Call { func, .. } = &bb.terminator().kind {
            let ty::FnDef(id, _) = *func.ty(&mir.local_decls, tcx).kind() else {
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
            let sig = tcx.fn_sig(id).instantiate_identity().skip_binder();
            if import.is_some()
                || name != "main"
                || reader
                || !tcx.is_foreign_item(id)
                || !matches!(&abi.args[..], [arg] if arg.layout.ty == tcx.types.u64)
                || ty != tcx.types.u64
                || sig.abi != rustc_abi::ExternAbi::Rust
                || !matches!(sig.inputs(), [arg] if shared(*arg))
                || sig.output() != tcx.types.u64
            {
                fail("unsupported borrow call");
            }
            import = Some(tcx.item_name(id).to_string());
        }
    }
    let flags = cranelift_codegen::settings::Flags::new(cranelift_codegen::settings::builder());
    let isa = cranelift_codegen::isa::lookup("riscv64-unknown-linux-gnu".parse().unwrap())
        .unwrap()
        .finish(flags)
        .unwrap();
    let mut declarations = ObjectModule::new(
        ObjectBuilder::new(isa, "anka-clif", cranelift_module::default_libcall_names()).unwrap(),
    );
    super::predefine_mono_items(tcx, &mut declarations, &items);
    let func = crate::base::codegen_fn(
        tcx,
        cgu.name(),
        None,
        &mut TypeDebugContext::default(),
        Function::new(),
        &mut declarations,
        instance,
    )
    .func;
    if let Some(path) = std::env::var_os("ANKA_RS02_CLIF") {
        fs::write(path, func.display().to_string()).unwrap_or_else(|e| fail(&e.to_string()));
    }
    let bytes = if alloc_symbols.iter().any(Option::is_some) {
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
        anka_vcode_probe::emit_rs02(&func, &name)
    }
    .unwrap_or_else(|e| fail(&e));
    let name = cgu.name().to_string();
    let tmp = outputs.temp_path_for_cgu(OutputType::Object, &name, sess.invocation_temp.as_deref());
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
    Box::new(OngoingCodegen {
        modules: vec![OngoingModuleCodegen::Sync(Ok(ModuleCodegenResult {
            module_regular,
            module_global_asm: None,
            existing_work_product: None,
        }))],
        allocator_module: None,
        crate_info: CrateInfo::new(tcx, cpu),
        concurrency_limiter: ConcurrencyLimiter::new(0),
    })
}
