// Anka64 object path. Only reuse cg_clif for typed MIR -> CLIF. The module
// provides 64-bit little-endian CLIF declarations using the same scaffolding
// as C03. Never compile, finalize or serialize a RISC-V object.
#[path = "anka_fold.rs"]
mod anka_fold;
#[cfg(anka_survey)]
#[path = "survey.rs"]
mod survey;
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
    let fail = |why: &str| -> ! {
        #[cfg(anka_survey)]
        survey::event(&["error", why]);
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
            "direct object output requires one function or static, got {count} items in {} units",
            cgus.len()
        ))
    }
    // rustc's normal link_rlib owns archive construction and lib.rmeta.
    // Keep one typed AOM per member, including when a unit has several items.
    #[cfg(anka_survey)]
    survey::event(&["count", &count.to_string()]);
    let mut pending = Vec::<(String, Vec<u8>)>::with_capacity(count);
    for cgu in cgus {
        let items = cgu.items_in_deterministic_order(tcx);
        if items.is_empty() {
            continue;
        }
        for (item, _) in &items {
            match item {
                MonoItem::Static(_) => (),
                MonoItem::GlobalAsm(_) => fail("global assembly unsupported"),
                MonoItem::Fn(_) => (),
            }
        }
        let flags = cranelift_codegen::settings::Flags::new(cranelift_codegen::settings::builder());
        let isa = cranelift_codegen::isa::lookup("riscv64-unknown-linux-gnu".parse().unwrap())
            .unwrap()
            .finish(flags)
            .unwrap();
        let module = || {
            ObjectModule::new(
                ObjectBuilder::new(
                    isa.clone(),
                    "anka-clif",
                    cranelift_module::default_libcall_names(),
                )
                .unwrap(),
            )
        };
        #[cfg(not(anka_survey))]
        let mut declarations = module();
        #[cfg(not(anka_survey))]
        super::predefine_mono_items(tcx, &mut declarations, &items);

        for (index, (item, _)) in items.iter().enumerate() {
            let lower = |declarations: &mut ObjectModule| match *item {
                MonoItem::Fn(instance) => {
                    anka_function(tcx, cgu, instance, declarations, library, cgus.len())
                }
                MonoItem::Static(id) => {
                    // The empty Arc sentinel contains interior-mutable counters.
                    // Emit its initialization image separately from ordinary
                    // rodata. Keep references fail-closed in static_layout until
                    // a loader supplies writable, reserved static storage.
                    if tcx.crate_name(id.krate).as_str() == "alloc"
                        && tcx
                            .opt_item_name(id)
                            .is_some_and(|n| n.as_str() == "STATIC_INNER_SLICE")
                        && !tcx.is_mutable_static(id)
                        && let ty::Adt(def, _) = *tcx.type_of(id).instantiate_identity().kind()
                        && tcx.item_name(def.did()).as_str() == "SliceArcInnerForStatic"
                    {
                        use rustc_middle::mir::interpret::alloc_range;
                        let mem = tcx
                            .eval_static_initializer(id)
                            .unwrap_or_else(|_| fail("Arc initializer"));
                        let a = mem.inner();
                        if a.len() != 32
                            || a.align.bytes() != 16
                            || !a.provenance().ptrs().is_empty()
                            || a.init_mask()
                                .is_range_initialized(alloc_range(Size::ZERO, Size::from_bytes(17)))
                                .is_err()
                        {
                            fail("unexpected Arc static layout")
                        }
                        let mut bytes = [0; 32];
                        bytes[..17].copy_from_slice(
                            a.inspect_with_uninit_and_ptr_outside_interpreter(0..17),
                        );
                        if bytes[0] != 1
                            || bytes[8] != 1
                            || bytes.iter().filter(|&&x| x != 0).count() != 2
                        {
                            fail("unexpected Arc static counts")
                        }
                        return anka_vcode_probe::emit_static("__anka_init_empty_arc", &bytes)
                            .unwrap_or_else(|e| fail(&e));
                    }
                    let (name, size) = static_layout(tcx, id);
                    let mem = tcx
                        .eval_static_initializer(id)
                        .unwrap_or_else(|_| fail("static evaluation failed"));
                    let a = mem.inner();
                    if let Some(methods) = wake_methods(tcx, id) {
                        let symbols = std::array::from_fn(|i| {
                            let s = tcx.symbol_name(methods[i]).name;
                            if i == 0 {
                                rust_link_symbol(&format!("__ankaRawWaker_{s}"))
                            } else {
                                rust_link_symbol(s)
                            }
                        });
                        return anka_vcode_probe::emit_waker_static(&name, &symbols)
                            .unwrap_or_else(|e| fail(&e));
                    }
                    if let Some((n, align)) = array_table(tcx, id) {
                        use rustc_abi::Size;
                        use rustc_middle::mir::interpret::{GlobalAlloc, alloc_range};
                        let mut ptrs = a.provenance().ptrs().iter();
                        if size == 8
                            && a.len() == 8
                            && !a.mutability.is_mut()
                            && a.init_mask()
                                .is_range_initialized(alloc_range(Size::ZERO, Size::from_bytes(8)))
                                .is_ok()
                            && a.inspect_with_uninit_and_ptr_outside_interpreter(0..8) == [0; 8]
                            && let (Some((off, prov)), None) = (ptrs.next(), ptrs.next())
                            && *off == Size::ZERO
                            && let GlobalAlloc::Memory(child) = tcx.global_alloc(prov.alloc_id())
                        {
                            let bytes = child.inner();
                            if !bytes.mutability.is_mut()
                                && bytes.len() == n as usize
                                && bytes.align.bytes() >= align
                                && bytes.provenance().ptrs().is_empty()
                                && bytes
                                    .init_mask()
                                    .is_range_initialized(alloc_range(
                                        Size::ZERO,
                                        Size::from_bytes(n),
                                    ))
                                    .is_ok()
                            {
                                return anka_vcode_probe::emit_static(
                                    &name,
                                    bytes.inspect_with_uninit_and_ptr_outside_interpreter(
                                        0..n as usize,
                                    ),
                                )
                                .unwrap_or_else(|e| fail(&e));
                            }
                        }
                        fail("unsupported static array table");
                    }
                    let range = rustc_middle::mir::interpret::alloc_range(
                        rustc_abi::Size::ZERO,
                        rustc_abi::Size::from_bytes(size),
                    );
                    // Integer tuples may have uninitialized padding, e.g.
                    // Grisu's cached powers. Copy only initialized fields
                    // at rustc offsets into a zero-filled static image.
                    if !a.mutability.is_mut()
                        && a.len() == size as usize
                        && a.provenance().ptrs().is_empty()
                        && a.init_mask().is_range_initialized(range).is_err()
                        && let ty::Array(elem, _) = *tcx.type_of(id).instantiate_identity().kind()
                        && let ty::Tuple(fields) = *elem.kind()
                        && !fields.is_empty()
                        && fields
                            .iter()
                            .all(|t| matches!(t.kind(), ty::Int(_) | ty::Uint(_)))
                    {
                        use rustc_abi::Size;
                        use rustc_middle::mir::interpret::alloc_range;
                        let layout = |t| {
                            tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                                .unwrap_or_else(|_| fail("unknown integer tuple layout"))
                        };
                        let l = layout(elem);
                        let stride = l.size.bytes() as usize;
                        let mut bytes = vec![0; a.len()];
                        for (i, t) in fields.iter().enumerate() {
                            let off = l.fields.offset(i).bytes() as usize;
                            let width = layout(t).size;
                            for start in (off..a.len()).step_by(stride) {
                                let range = alloc_range(Size::from_bytes(start), width);
                                if a.init_mask().is_range_initialized(range).is_err() {
                                    fail("uninitialized integer tuple field")
                                }
                                let field = start..start + width.bytes() as usize;
                                bytes[field.clone()].copy_from_slice(
                                    a.inspect_with_uninit_and_ptr_outside_interpreter(field),
                                );
                            }
                        }
                        return anka_vcode_probe::emit_static(&name, &bytes)
                            .unwrap_or_else(|e| fail(&e));
                    }
                    if a.mutability.is_mut()
                        || a.len() != size as usize
                        || !a.provenance().ptrs().is_empty()
                        || a.init_mask().is_range_initialized(range).is_err()
                    {
                        fail(&format!(
                            "unsupported static {} (mutable, uninitialized or relocated storage)",
                            tcx.def_path_str(id)
                        ));
                    }
                    anka_vcode_probe::emit_static(
                        &name,
                        a.inspect_with_uninit_and_ptr_outside_interpreter(0..a.len()),
                    )
                    .unwrap_or_else(|e| fail(&e))
                }
                MonoItem::GlobalAsm(_) => unreachable!(),
            };
            #[cfg(anka_survey)]
            {
                // A rejected item may leave its declarations partially populated.
                let name = match *item {
                    MonoItem::Fn(instance) => instance.to_string(),
                    MonoItem::Static(id) => tcx.def_path_str(id),
                    MonoItem::GlobalAsm(_) => unreachable!(),
                };
                survey::event(&["begin", cgu.name().as_str(), &index.to_string(), &name]);
                let outcome = rustc_driver::catch_fatal_errors(|| {
                    let mut isolated = module();
                    super::predefine_mono_items(tcx, &mut isolated, &items[index..=index]);
                    drop(lower(&mut isolated));
                });
                survey::event(&["end", if outcome.is_ok() { "ok" } else { "failed" }]);
            }
            #[cfg(not(anka_survey))]
            {
                let bytes = lower(&mut declarations);
                let name = if library {
                    format!("{}-fn{index}", cgu.name())
                } else {
                    cgu.name().to_string()
                };
                pending.push((name, bytes));
            }
        }
    }
    #[cfg(anka_survey)]
    tcx.dcx()
        .fatal("Anka64 diagnostic survey complete, no output");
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

// Use the same name and layout for a definition and every importing CGU.
// The linker owns identity. Do not evaluate another crate's initializer.
// A Rust-internal static of type &[T; N] has one immutable child.
// Publish the child under the Rust symbol and require a typed pointer
// load before any access. No address of the reference cell may escape.
fn array_table(tcx: TyCtxt<'_>, id: rustc_span::def_id::DefId) -> Option<(u32, u64)> {
    use rustc_middle::middle::codegen_fn_attrs::CodegenFnAttrFlags as Flags;
    let attrs = tcx.codegen_fn_attrs(id);
    if tcx.is_foreign_item(id)
        || attrs.symbol_name.is_some()
        || attrs.flags.contains(Flags::NO_MANGLE)
    {
        return None;
    }
    let ty::Ref(_, t, rustc_ast::Mutability::Not) = *tcx.type_of(id).instantiate_identity().kind()
    else {
        return None;
    };
    let ty::Array(elem, _) = *t.kind() else {
        return None;
    };
    // Only pointer-free, padding-free rows. Both Unicode key/value
    // pairs and multi-character mappings use four-byte scalar fields.
    match *elem.kind() {
        _ if elem == tcx.types.u8 => (),
        ty::Tuple(fields)
            if fields.len() == 2 && fields[0] == tcx.types.char && fields[1] == tcx.types.u32 =>
        {
            ()
        }
        ty::Array(c, n) if c == tcx.types.char && n.try_to_target_usize(tcx) == Some(3) => (),
        _ => return None,
    };
    let layout = tcx
        .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
        .ok()?;
    let size = layout.size.bytes();
    let align = layout.align.abi.bytes();
    // The table lives in static storage. Only its protected pointer
    // needs a frame slot. Constant byte offsets and bounds must still
    // fit Anka64's signed 18-bit immediate.
    (1..=(1 << 17) - 1)
        .contains(&size)
        .then_some((size as u32, align))
}

fn static_layout<'tcx>(tcx: TyCtxt<'tcx>, id: rustc_span::def_id::DefId) -> (String, u32) {
    use rustc_data_structures::{fingerprint::Fingerprint, stable_hasher::StableHasher};
    use rustc_middle::middle::codegen_fn_attrs::CodegenFnAttrFlags as Flags;
    use std::hash::Hasher;
    let attrs = tcx.codegen_fn_attrs(id);
    let fail = |why: &str| -> ! {
        #[cfg(anka_survey)]
        survey::event(&["error", why]);
        tcx.dcx().fatal(format!(
            "Anka64: unsupported static {} ({why})",
            tcx.def_path_str(id)
        ))
    };
    // Synthetic nested allocations have no HIR type for type_of.
    if matches!(
        tcx.def_kind(id),
        rustc_hir::def::DefKind::Static { nested: true, .. }
    ) {
        fail("nested static allocation");
    }
    let t = tcx.type_of(id).instantiate_identity();
    let env = ty::TypingEnv::fully_monomorphized();
    let layout = tcx
        .layout_of(env.as_query_input(t))
        .unwrap_or_else(|_| fail("unknown layout"));
    let size = layout.size.bytes();
    if tcx.is_mutable_static(id)
        || !t.is_freeze(tcx, env)
        || attrs.flags.contains(Flags::THREAD_LOCAL)
        || attrs.link_section.is_some()
        || attrs.linkage.is_some()
        || !layout.is_sized()
        || !(1..=u32::MAX as u64).contains(&size)
        || layout.align.abi.bytes() > 16
    {
        fail("requires fixed immutable storage");
    }
    let symbol = tcx.symbol_name(ty::Instance::mono(tcx, id)).name;
    let name = if symbol.len() <= 63 {
        symbol.to_owned()
    } else {
        if tcx.is_foreign_item(id)
            || attrs.symbol_name.is_some()
            || attrs.flags.contains(Flags::NO_MANGLE)
        {
            fail("external name exceeds 63 bytes");
        }
        let mut h = StableHasher::new();
        h.write(symbol.as_bytes());
        let hash: Fingerprint = h.finish();
        format!("__ankaD_{}", hash.to_hex())
    };
    (name, size as u32)
}

// Pin the fn() adapters to their actual immutable static and four
// ClosureOnceShim relocations, rather than guessing from closure names.
fn wake_methods<'tcx>(
    tcx: TyCtxt<'tcx>,
    id: rustc_span::def_id::DefId,
) -> Option<[ty::Instance<'tcx>; 4]> {
    use rustc_middle::mir::interpret::GlobalAlloc;
    // Diagnostic paths can be shortened or renamed. Match the defining
    // impl directly, without requesting rustc's diagnostic-only path query.
    if tcx.crate_name(id.krate).as_str() != "core"
        || !matches!(tcx.def_kind(id), rustc_hir::def::DefKind::Static { .. })
        || tcx.item_name(id).as_str() != "VTABLE"
    {
        return None;
    }
    let method = tcx.parent(id);
    if tcx.def_kind(method) != rustc_hir::def::DefKind::AssocFn
        || tcx.item_name(method).as_str() != "from_fn_ptr"
    {
        return None;
    }
    let owner = tcx.parent(method);
    if !matches!(tcx.def_kind(owner), rustc_hir::def::DefKind::Impl { .. }) {
        return None;
    }
    let ty::Adt(def, _) = *tcx.type_of(owner).instantiate_identity().kind() else {
        return None;
    };
    if !matches!(tcx.item_name(def.did()).as_str(), "Waker" | "LocalWaker")
        || tcx.item_name(tcx.parent(def.did())).as_str() != "wake"
    {
        return None;
    }
    let mem = tcx.eval_static_initializer(id).ok()?;
    let a = mem.inner();
    if a.len() != 32
        || a.init_mask()
            .is_range_initialized(rustc_middle::mir::interpret::alloc_range(
                rustc_abi::Size::ZERO,
                rustc_abi::Size::from_bytes(32),
            ))
            .is_err()
        || a.mutability.is_mut()
        || a.inspect_with_uninit_and_ptr_outside_interpreter(0..32) != [0; 32]
    {
        return None;
    }
    let mut methods = vec![];
    for (off, p) in a.provenance().ptrs().iter() {
        let GlobalAlloc::Function { instance: m } = tcx.global_alloc(p.alloc_id()) else {
            return None;
        };
        if off.bytes() != methods.len() as u64 * 8
            || !matches!(
                m.def,
                ty::InstanceKind::ClosureOnceShim {
                    track_caller: false,
                    ..
                }
            )
        {
            return None;
        }
        let ty::Closure(def, _) = *m.args.type_at(0).kind() else {
            return None;
        };
        if tcx.parent(def) != id {
            return None;
        }
        methods.push(m);
    }
    methods.try_into().ok()
}

fn rust_link_symbol(s: &str) -> String {
    use rustc_data_structures::{fingerprint::Fingerprint, stable_hasher::StableHasher};
    use std::hash::Hasher;
    if s.len() <= 63 {
        return s.to_owned();
    }
    let mut h = StableHasher::new();
    h.write(s.as_bytes());
    let id: Fingerprint = h.finish();
    format!("__ankaR_{}", id.to_hex())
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
    let fail = |why: &str| -> ! {
        #[cfg(anka_survey)]
        survey::event(&["error", why]);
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
    use anka_vcode_probe::{IterKind, PartOp, Scalar};
    let scalar = |t: ty::Ty<'tcx>| match t.kind() {
        ty::Bool | ty::Char => true,
        ty::Int(_) | ty::Uint(_) => true,
        _ => false,
    };
    // Only transparent, offset-zero unsized tails inherit slice metadata.
    // Sized lookalikes and trait-object metadata must not become byte counts.
    fn slice_tail<'tcx>(tcx: ty::TyCtxt<'tcx>, mut t: ty::Ty<'tcx>) -> Option<ty::Ty<'tcx>> {
        let env = ty::TypingEnv::fully_monomorphized();
        for _ in 0..32 {
            let ty::Adt(def, args) = *t.kind() else {
                return matches!(t.kind(), ty::Str | ty::Slice(_)).then_some(t);
            };
            if !def.is_struct() || !def.repr().transparent() {
                return None;
            }
            let layout = tcx.layout_of(env.as_query_input(t)).ok()?;
            if layout.is_sized() {
                return None;
            }
            let mut tail = None;
            for (i, field) in def.non_enum_variant().fields.iter().enumerate() {
                let field = tcx
                    .try_normalize_erasing_regions(env, field.ty(tcx, args))
                    .ok()?;
                let l = tcx.layout_of(env.as_query_input(field)).ok()?;
                if l.is_sized() {
                    if !l.is_zst() || l.align.abi.bytes() != 1 {
                        return None;
                    }
                } else if layout.fields.offset(i).bytes() != 0 || tail.replace(field).is_some() {
                    return None;
                }
            }
            t = tail?;
        }
        None
    }
    let slice = |t: ty::Ty<'tcx>| {
        matches!(*t.kind(),ty::Ref(_, inner,rustc_ast::Mutability::Not)
            if !matches!(*inner.kind(),ty::Adt(def,_) if tcx.crate_name(def.did().krate).as_str()=="core" && tcx.item_name(def.did()).as_str()=="Cell") && slice_tail(tcx,inner).is_some_and(|t| t==tcx.types.str_ || matches!(*t.kind(),ty::Slice(elem) if elem==tcx.types.u8)))
    };
    use rustc_target::callconv::{ArgAbi, PassMode};
    type Arg<'a> = ArgAbi<'a, ty::Ty<'a>>;
    // Keep hidden sret and caller-location inputs outside Rust metadata.
    fn argument_plan<'a, 'tcx>(
        args: &'a [Arg<'tcx>],
        params: &[Option<Scalar>],
    ) -> Vec<(usize, &'a Arg<'tcx>, Option<Scalar>)> {
        let widths = args.iter().map_while(|arg| match arg.mode {
            PassMode::Ignore => Some(0),
            PassMode::Direct(_)
            | PassMode::Indirect {
                meta_attrs: None, ..
            } => Some(1),
            PassMode::Pair(..) => Some(2),
            // A single integer cast still consumes one CLIF parameter.
            PassMode::Cast {
                pad_i32: false,
                ref cast,
            } if cast.prefix.iter().all(Option::is_none)
                && cast.rest_offset.is_none()
                && cast.rest.unit.kind == rustc_abi::RegKind::Integer
                && cast.rest.total == cast.rest.unit.size
                && cast.rest.total == arg.layout.size
                && (1..=8).contains(&arg.layout.size.bytes()) =>
            {
                Some(1)
            }
            _ => None,
        });
        Scalar::rust_inputs(params, widths)
            .map(|(arg, start, lane)| (start, &args[arg], lane))
            .collect()
    }
    // Select physical register lanes from rustc, including niche encodings,
    // discriminants and transparent wrappers. Pointer primitives always take
    // the protected path. A pointer-bearing union cannot be retyped as bits.
    let numeric = |v: rustc_abi::Scalar| {
        use rustc_abi::Primitive;
        match v.primitive() {
            Primitive::Int(width, signed) => Some(Scalar::Int(width.size().bits() as u32, signed)),
            Primitive::Float(width) => Some(Scalar::Float(width.size().bits() as u32)),
            Primitive::Pointer(_) => None,
        }
    };
    let lane = |a: &Arg<'tcx>| {
        let (PassMode::Direct(_), rustc_abi::BackendRepr::Scalar(v)) =
            (&a.mode, a.layout.backend_repr)
        else {
            return None;
        };
        let word = numeric(v)?;
        let bits = match word {
            Scalar::Int(n, _) | Scalar::Float(n) => n,
            _ => return None,
        };
        (u64::from(bits) == a.layout.size.bits() && plain(tcx, a.layout.ty, 32)).then_some(word)
    };
    // A cast describes transport, not provenance. Check every union
    // arm and enum variant before treating a return as integer bits.
    fn plain<'tcx>(tcx: ty::TyCtxt<'tcx>, t: ty::Ty<'tcx>, depth: u32) -> bool {
        if depth == 0 {
            return false;
        }
        let child = |t| plain(tcx, t, depth - 1);
        match t.kind() {
            ty::Int(_) | ty::Uint(_) | ty::Bool | ty::Char | ty::Float(_) | ty::Never => true,
            ty::Array(elem, _) => child(*elem),
            ty::Tuple(fields) => fields.iter().all(child),
            // Only the TypeId lang item represents a runtime hash in
            // pointer-shaped storage. Ordinary pointer arrays stay protected.
            ty::Adt(def, _) if tcx.is_lang_item(def.did(), rustc_hir::LangItem::TypeId) => tcx
                .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                .is_ok_and(|l| l.size.bytes() == 16 && l.align.abi.bytes() == 8),
            ty::Adt(def, args) => def.all_fields().all(|field| {
                tcx.try_normalize_erasing_regions(
                    ty::TypingEnv::fully_monomorphized(),
                    field.ty(tcx, args),
                )
                .is_ok_and(child)
            }),
            _ => false,
        }
    }
    let cast_word = |a: &Arg<'tcx>| {
        let PassMode::Cast {
            pad_i32: false,
            cast,
        } = &a.mode
        else {
            return None;
        };
        let unit = cast.rest.unit;
        (cast.prefix.iter().all(Option::is_none)
            && cast.rest_offset.is_none()
            && unit.kind == rustc_abi::RegKind::Integer
            && (1..=8).contains(&unit.size.bytes())
            && cast.rest.total == unit.size
            && a.layout.size == unit.size
            && plain(tcx, a.layout.ty, 32))
        .then(|| {
            let bits = unit.size.bits() as u32;
            if bits.is_power_of_two() {
                Scalar::Int(bits, false)
            } else {
                Scalar::Packed(bits)
            }
        })
    };
    // CLIF represents borrowed scalars as i64. Recover the pointee
    // layout and write permission from the monomorphized Rust ABI only.
    // Cell<u8> is transparent over UnsafeCell<u8>. Shared access to
    // this exact type permits byte replacement, unlike an ordinary &u8.
    let byte_cell = |t: ty::Ty<'tcx>| matches!(*t.kind(),ty::Adt(def,g) if tcx.crate_name(def.did().krate).as_str()=="core" && matches!(tcx.item_name(def.did()).as_str(),"Cell"|"UnsafeCell") && tcx.item_name(tcx.parent(def.did())).as_str()=="cell" && g.type_at(0)==tcx.types.u8);
    let scalar_ref = |t: ty::Ty<'tcx>| {
        let ty::Ref(_, inner, mutability) = *t.kind() else {
            return None;
        };
        let layout = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
            .ok()?;
        if byte_cell(inner) && layout.size.bytes() == 1 {
            return Some(Scalar::Ref {
                bits: 8,
                mutable: true,
            });
        }
        // A borrowed newtype must cover exactly one numeric scalar.
        // A pointer or niche may also occupy one machine word.
        if !(scalar(inner) || matches!(inner.kind(), ty::Float(_))) {
            let ty::Adt(def, args) = inner.kind() else {
                return None;
            };
            if !def.is_struct()
                || def.non_enum_variant().fields.len() != 1
                || layout.fields.offset(0).bytes() != 0
                || !matches!(layout.backend_repr, rustc_abi::BackendRepr::Scalar(_))
            {
                return None;
            }
            let env = ty::TypingEnv::fully_monomorphized();
            let field = tcx
                .try_normalize_erasing_regions(
                    env,
                    def.non_enum_variant().fields.iter().next()?.ty(tcx, args),
                )
                .ok()?;
            if !(scalar(field) || matches!(field.kind(), ty::Float(_))) {
                return None;
            }
            let leaf = tcx.layout_of(env.as_query_input(field)).ok()?;
            if leaf.size != layout.size || leaf.align.abi != layout.align.abi {
                return None;
            }
        }
        let bits = layout.size.bits() as u32;
        matches!(bits, 8 | 16 | 32 | 64 | 128).then_some(Scalar::Ref {
            bits,
            mutable: mutability == rustc_ast::Mutability::Mut,
        })
    };
    let reference = |a: &Arg<'tcx>| {
        matches!(a.mode, PassMode::Direct(_))
            .then(|| scalar_ref(a.layout.ty))
            .flatten()
    };
    // MaybeEscapedCharacter overlays a char and a sequence of ASCII bytes.
    // Transport the storage without interpreting the inactive member. Both
    // alternatives must also pass the recursive plain-data check below.
    let escape_union = |t: ty::Ty<'tcx>| {
        let ty::Adt(def, args) = *t.kind() else {
            return false;
        };
        if !def.is_union() || def.non_enum_variant().fields.len() != 2 {
            return false;
        }
        let mut fields = def
            .non_enum_variant()
            .fields
            .iter()
            .map(|f| f.ty(tcx, args));
        let (Some(a), Some(b)) = (fields.next(), fields.next()) else {
            return false;
        };
        let bytes = if a == tcx.types.char {
            b
        } else if b == tcx.types.char {
            a
        } else {
            return false;
        };
        let ty::Array(elem, _) = *bytes.kind() else {
            return false;
        };
        elem == tcx.types.u8
            || (matches!(elem.kind(),ty::Adt(d,_) if d.is_enum() && d.is_payloadfree())
                && tcx
                    .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(elem))
                    .is_ok_and(|l| l.size.bytes() == 1))
    };
    // Use rustc's actual transport and object extent, including padding.
    // Only plain data can be copied by scalar CLIF loads/stores.
    // Only borrowed and caller-provided return storage may exceed a
    // local frame cell. Never allocate this state as one PLOCAL.
    let inflate_state = |t: ty::Ty<'tcx>| -> bool {
        let ty::Adt(def, g) = *t.kind() else {
            return false;
        };
        if !def.is_struct()
            || tcx.crate_name(def.did().krate).as_str() != "miniz_oxide"
            || tcx.item_name(def.did()).as_str() != "DecompressorOxide"
            || !plain(tcx, t, 32)
        {
            return false;
        }
        let layout = |ty| tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(ty));
        let Ok(l) = layout(t) else { return false };
        l.size.bytes() == 10504
            && l.align.abi.bytes() == 8
            && [
                ("tables", 512, 9600),
                ("code_size_dist", 0x28a0, 32),
                ("code_size_huffman", 0x28f1, 19),
            ]
            .into_iter()
            .all(|(name, at, n)| {
                def.non_enum_variant()
                    .fields
                    .iter()
                    .enumerate()
                    .any(|(i, f)| {
                        f.name.as_str() == name
                            && l.fields.offset(i).bytes() == at
                            && layout(f.ty(tcx, g)).is_ok_and(|v| v.size.bytes() == n)
                    })
            })
    };
    let aggregate = |a: &Arg<'tcx>| {
        let size = a.layout.size.bytes();
        (matches!(
            a.mode,
            PassMode::Indirect {
                meta_attrs: None,
                on_stack: false,
                ..
            }
        ) && (1..=4080).contains(&size)
            && (matches!(a.layout.ty.kind(), ty::Tuple(_) | ty::Array(..))
                || escape_union(a.layout.ty) || matches!(a.layout.ty.kind(), ty::Adt(def, _) if def.is_struct() || def.is_enum()))
            && plain(tcx, a.layout.ty, 32))
        .then_some(size as u32)
    };
    // Shared numeric input and output classification. Indirect arguments
    // own a private copy. Indirect results use the caller's destination.
    enum Transport {
        Registers(Vec<Scalar>),
        Memory(u32),
    }
    let transport = |a: &Arg<'tcx>| -> Option<Transport> {
        use rustc_abi::BackendRepr;
        let regs = match (&a.mode, a.layout.backend_repr) {
            (PassMode::Ignore, _) if a.layout.is_zst() => vec![],
            (PassMode::Direct(_), _) => vec![lane(a)?],
            (PassMode::Cast { .. }, _) => vec![cast_word(a)?],
            // A pointer-shaped primitive alone cannot establish authority.
            // Match the two physical lanes to their normalized Rust fields.
            (PassMode::Pair(..), BackendRepr::ScalarPair(x, y))
                if numeric(x).is_some() != numeric(y).is_some() =>
            {
                let env = ty::TypingEnv::fully_monomorphized();
                let fields = match a.layout.ty.kind() {
                    ty::Tuple(ts) => ts.iter().collect::<Vec<_>>(),
                    ty::Adt(def, args) if def.is_struct() => def
                        .non_enum_variant()
                        .fields
                        .iter()
                        .map(|field| {
                            tcx.try_normalize_erasing_regions(env, field.ty(tcx, args))
                                .ok()
                        })
                        .collect::<Option<Vec<_>>>()?,
                    _ => return None,
                };
                if fields.len() != 2 {
                    return None;
                }
                let mut order = [0, 1];
                order.sort_by_key(|&i| a.layout.fields.offset(i));
                let mut lanes = Vec::new();
                let mut end = 0;
                for (i, repr) in order.into_iter().zip([x, y]) {
                    let t = fields[i];
                    let field = tcx.layout_of(env.as_query_input(t)).ok()?;
                    let at = a.layout.fields.offset(i).bytes();
                    if at < end
                        || (end == 0 && at != 0)
                        || field.size != repr.size(&tcx)
                        || field.size.bytes() > 8
                    {
                        return None;
                    }
                    end = at + field.size.bytes();
                    lanes.push(if let Some(word) = numeric(repr) {
                        if !plain(tcx, t, 32) {
                            return None;
                        }
                        word
                    } else if let Some(reference) = scalar_ref(t) {
                        reference
                    } else {
                        let ty::Ref(_, inner, permission) = *t.kind() else {
                            return None;
                        };
                        let layout = tcx.layout_of(env.as_query_input(inner)).ok()?;
                        let n = layout.size.bytes();
                        if !layout.is_sized()
                            || !(1..=4080).contains(&n)
                            || layout.align.abi.bytes() > 16
                            || !plain(tcx, inner, 32)
                        {
                            return None;
                        }
                        if permission == rustc_ast::Mutability::Mut {
                            Scalar::MutAggregate(n as u32)
                        } else {
                            Scalar::Aggregate(n as u32)
                        }
                    });
                }
                lanes
            }
            (PassMode::Pair(..), BackendRepr::ScalarPair(x, y)) if plain(tcx, a.layout.ty, 32) => {
                let lanes = vec![numeric(x)?, numeric(y)?];
                if lanes.iter().any(|v| matches!(v, Scalar::Float(128))) {
                    return None;
                }
                lanes
            }
            (PassMode::Indirect { .. }, _) => return aggregate(a).map(Transport::Memory),
            _ => return None,
        };
        Some(Transport::Registers(regs))
    };
    // Only the pinned language item may use the protected template ABI.
    let formatted = |a: &Arg<'tcx>| {
        matches!(a.layout.ty.kind(),ty::Adt(def,_) if tcx.is_lang_item(def.did(),rustc_hir::LangItem::FormatArguments))
            && matches!(a.mode, PassMode::Pair(..))
            && a.layout.size.bytes() == 16
            && a.layout.fields.offset(0).bytes() == 0
            && a.layout.fields.offset(1).bytes() == 8
    };
    let argument = |ty: ty::Ty<'tcx>| matches!(ty.kind(),ty::Adt(def,_) if tcx.is_lang_item(def.did(), rustc_hir::LangItem::FormatArgument));
    // Use the pinned layout, including nested DebugInner and padding.
    fn builder_layout<'tcx>(tcx: TyCtxt<'tcx>, t: ty::Ty<'tcx>) -> Option<Scalar> {
        let ty::Adt(def, _) = *t.kind() else {
            return None;
        };
        if !def.is_struct()
            || tcx.crate_name(def.did().krate).as_str() != "core"
            || !matches!(
                tcx.item_name(def.did()).as_str(),
                "DebugStruct" | "DebugList" | "DebugTuple" | "DebugSet" | "DebugMap" | "DebugInner"
            )
        {
            return None;
        }
        let size = u32::try_from(
            tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                .ok()?
                .size
                .bytes(),
        )
        .ok()?;
        if size > 32 {
            return None;
        }
        let mut fields = vec![];
        record_fields(tcx, t, 0, 32, &mut fields)?;
        let (mut fmt, mut bytes, mut word) = (None, 0, None);
        for (at, field) in fields {
            match field {
                Scalar::Formatter if fmt.is_none() => fmt = Some(at),
                Scalar::Int(8, _) => bytes |= 1u32 << at,
                Scalar::Int(64, _) if word.is_none() => word = Some(at),
                _ => return None,
            }
        }
        Some(Scalar::Builder(size, fmt?, bytes, word))
    }
    let builder = |t| builder_layout(tcx, t);
    let aggregate_borrow = |t: ty::Ty<'tcx>| {
        let ty::Ref(_, inner, permission) = *t.kind() else {
            return None;
        };
        if !(escape_union(inner)
            || matches!(inner.kind(), ty::Array(..) | ty::Tuple(_))
            || matches!(inner.kind(),ty::Adt(def,_) if def.is_struct()||def.is_enum()||tcx.is_lang_item(def.did(),rustc_hir::LangItem::MaybeUninit)))
        {
            return None;
        }
        let layout = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
            .ok()?;
        let n = layout.size.bytes();
        // &Argument and &[Argument; 1] have identical protected storage.
        if !permission.is_mut() && argument(inner) && n == 16 {
            return Some(Scalar::Vector(16));
        }
        if permission == rustc_ast::Mutability::Not
            && let ty::Array(t, _) = *inner.kind()
            && argument(t)
            && n > 0
            && n <= 2040
            && n % 16 == 0
            && tcx
                .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                .ok()?
                .size
                .bytes()
                == 16
        {
            return Some(Scalar::Vector(n as u32));
        }
        if let ty::Adt(def, args) = *inner.kind()
            && tcx.is_diagnostic_item(rustc_span::sym::Formatter, def.did())
        {
            if permission.is_mut() {
                // Logical bytes 0 and 8 are the writer data and vtable.
                // Keep options at their Rust offset and both tagged cells
                // beyond the plain 24-byte record.
                let fields = &def.non_enum_variant().fields;
                let (idx, buf) = fields
                    .iter()
                    .enumerate()
                    .find(|(_, f)| f.name.as_str() == "buf")?;
                let writer = buf.ty(tcx, args);
                if n != 24
                    || fields.len() != 2
                    || layout.fields.offset(idx).bytes() != 0
                    || layout.fields.offset(1 - idx).bytes() != 16
                    || !matches!(*writer.kind(),ty::Ref(_,t,rustc_ast::Mutability::Mut) if matches!(t.kind(),ty::Dynamic(..)))
                {
                    return None;
                }
                let options = fields.iter().nth(1 - idx)?.ty(tcx, args);
                if !plain(tcx, options, 32)
                    || tcx
                        .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(options))
                        .ok()?
                        .size
                        .bytes()
                        != 8
                {
                    return None;
                }
                return Some(Scalar::Formatter);
            }
            // Only the plain options field can be projected. The other
            // field is a protected trait object, including its vtable.
            let (index, field) = def
                .non_enum_variant()
                .fields
                .iter()
                .enumerate()
                .find(|(_, field)| field.name.as_str() == "options")?;
            let ty = field.ty(tcx, args);
            if !plain(tcx, ty, 32) {
                return None;
            }
            let bytes = u32::try_from(
                tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(ty))
                    .ok()?
                    .size
                    .bytes(),
            )
            .ok()?;
            let at = u32::try_from(layout.fields.offset(index).bytes()).ok()?;
            return (u64::from(at) + u64::from(bytes) <= n)
                .then_some(Scalar::SharedFormatter(at, bytes));
        }
        if permission.is_mut()
            && let Some(b) = builder(inner)
        {
            return Some(b);
        }
        // Borrowing the cursor mutably does not make shared elements writable.
        if permission.is_mut()
            && let Some(Scalar::Iter(
                kind @ (IterKind::Plain(_) | IterKind::Mutable(_) | IterKind::Descriptors),
            )) = iter_type(tcx, inner)
        {
            return Some(Scalar::Iterator(kind));
        }
        if !plain(tcx, inner, 32) {
            return None;
        }
        (((1..=4080).contains(&n) || inflate_state(inner)) && layout.align.abi.bytes() <= 16)
            .then_some(if permission == rustc_ast::Mutability::Mut {
                Scalar::MutAggregate(n as u32)
            } else {
                Scalar::Aggregate(n as u32)
            })
    };
    let aggregate_ref = |a: &Arg<'tcx>| {
        if !matches!(a.mode, PassMode::Direct(_)) {
            return None;
        }
        aggregate_borrow(a.layout.ty)
    };
    // Mutable raw slices follow the same writable-root contract as &mut [T].
    // A cast alone never satisfies that contract in the call lowerer.
    let cell_view = |t: ty::Ty<'tcx>| matches!(*t.kind(),ty::Ref(_,s,_)|ty::RawPtr(s,_) if matches!(*s.kind(),ty::Slice(e) if byte_cell(e)) || matches!(*s.kind(),ty::Adt(def,g) if tcx.crate_name(def.did().krate).as_str()=="core" && tcx.item_name(def.did()).as_str()=="Cell" && matches!(*g.type_at(0).kind(),ty::Slice(e) if e==tcx.types.u8)));
    let mutable_slice = |t: ty::Ty<'tcx>| {
        cell_view(t)
            || matches!(*t.kind(),ty::Ref(_,inner,rustc_ast::Mutability::Mut) | ty::RawPtr(inner,rustc_ast::Mutability::Mut) if slice_tail(tcx,inner).is_some())
    };
    // Only a real protected root may supply their data component. Keep
    // the element size so the ABI count never becomes a byte bound.
    let slice_layout = |a: &Arg<'tcx>| {
        let inner = match *a.layout.ty.kind() {
            ty::RawPtr(t, _) | ty::Ref(_, t, rustc_ast::Mutability::Not) => t,
            ty::Ref(_, t, _) if mutable_slice(a.layout.ty) => t,
            _ => return None,
        };
        if !matches!(a.mode, PassMode::Pair(..)) || a.layout.size.bytes() != 16 {
            return None;
        }
        element_layout(tcx, inner)
    };
    fn element_layout<'tcx>(tcx: ty::TyCtxt<'tcx>, inner: ty::Ty<'tcx>) -> Option<(u32, u32)> {
        let inner = slice_tail(tcx, inner)?;
        if inner == tcx.types.str_ {
            return Some((1, 1));
        }
        let ty::Slice(elem) = *inner.kind() else {
            return None;
        };
        if !plain(tcx, elem, 32) {
            return None;
        }
        let layout = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(elem))
            .ok()?;
        let n = layout.size.bytes();
        (1..=u32::MAX as u64)
            .contains(&n)
            .then_some((n as u32, layout.align.abi.bytes() as u32))
    }
    // A sized wrapper may forward a slice pair only when every layer
    // has exactly the representation of its only storage-bearing field. A
    // zero-sized map closure adds no lanes. Never discard a capture.
    let wrapped_slice = |a: &Arg<'tcx>| {
        if !matches!(a.mode, PassMode::Pair(..)) || a.layout.size.bytes() != 16 {
            return None;
        }
        let env = ty::TypingEnv::fully_monomorphized();
        let mut t = a.layout.ty;
        for _ in 0..32 {
            let ty::Adt(def, args) = *t.kind() else {
                return None;
            };
            if !def.is_struct() || def.repr().packed() {
                return None;
            }
            let layout = tcx.layout_of(env.as_query_input(t)).ok()?;
            let mut payload = None;
            for (i, f) in def.non_enum_variant().fields.iter().enumerate() {
                let child = tcx
                    .try_normalize_erasing_regions(env, f.ty(tcx, args))
                    .ok()?;
                let child_layout = tcx.layout_of(env.as_query_input(child)).ok()?;
                if child_layout.is_zst() && child_layout.align.abi.bytes() == 1 {
                    continue;
                }
                if layout.fields.offset(i).bytes() != 0 || payload.replace(child).is_some() {
                    return None;
                }
            }
            t = payload?;
            let field = tcx.layout_of(env.as_query_input(t)).ok()?;
            if field.size != layout.size || field.align.abi != layout.align.abi {
                return None;
            }
            if let ty::Ref(_, inner, m) = *t.kind() {
                return Some((element_layout(tcx, inner)?, m.is_mut()));
            }
        }
        None
    };
    // The unsized last field contributes element metadata. Its byte
    // offset includes all fixed fields and any alignment padding.
    let header_layout = |inner: ty::Ty<'tcx>| {
        let ty::Adt(def, args) = *inner.kind() else {
            return None;
        };
        if !def.is_struct() || def.repr().packed() {
            return None;
        }
        let env = ty::TypingEnv::fully_monomorphized();
        let layout = tcx.layout_of(env.as_query_input(inner)).ok()?;
        if layout.is_sized() || layout.align.abi.bytes() > 16 {
            return None;
        }
        let fields = &def.non_enum_variant().fields;
        let last = fields.len().checked_sub(1)?;
        let header = layout.fields.offset(last).bytes();
        if !(1..=4080).contains(&header) {
            return None;
        }
        for (i, f) in fields.iter().enumerate() {
            let t = tcx
                .try_normalize_erasing_regions(env, f.ty(tcx, args))
                .ok()?;
            if i == last {
                let ty::Slice(elem) = *t.kind() else {
                    return None;
                };
                if !plain(tcx, elem, 32) {
                    return None;
                }
                let e = tcx.layout_of(env.as_query_input(elem)).ok()?;
                let width = e.size.bytes();
                return (header % e.align.abi.bytes() == 0 && (1..=4080).contains(&width))
                    .then_some((header as u32, width as u32));
            }
            let l = tcx.layout_of(env.as_query_input(t)).ok()?;
            if !l.is_sized()
                || !plain(tcx, t, 32)
                || layout.fields.offset(i).bytes() + l.size.bytes() > header
            {
                return None;
            }
        }
        None
    };
    let header_tail = |a: &Arg<'tcx>| {
        if !matches!(a.mode, PassMode::Pair(..)) || a.layout.size.bytes() != 16 {
            return None;
        }
        let ty::Ref(_, inner, permission) = *a.layout.ty.kind() else {
            return None;
        };
        let (header, width) = header_layout(inner)?;
        Some((header, width, permission.is_mut()))
    };
    let pointee_size = |inner: ty::Ty<'tcx>| {
        if !plain(tcx, inner, 32) {
            return None;
        }
        let n = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
            .ok()?
            .size
            .bytes();
        (1..=4080).contains(&n).then_some(n as u32)
    };
    let wake_type = |t: ty::Ty<'tcx>, name: &str| {
        let ty::Adt(d, _) = *t.kind() else {
            return false;
        };
        d.is_struct()
            && tcx.crate_name(d.did().krate).as_str() == "core"
            && tcx.item_name(d.did()).as_str() == name
            && tcx.item_name(tcx.parent(d.did())).as_str() == "wake"
    };
    let layouts = std::cell::RefCell::new(Vec::new());
    let intern_record = |size, fields| {
        let layout = (size, fields);
        let mut table = layouts.borrow_mut();
        let id = table.iter().position(|l| l == &layout).unwrap_or_else(|| {
            table.push(layout);
            table.len() - 1
        });
        id as u32
    };
    enum Transfer {
        Allocate(anka_vcode_probe::VecLayout),
        Forward,
        Identity,
        RawParts(u64),
        BoxToVec(u64),
        Borrow,
    }
    // Keep ownership opaque. Even a pointer-bearing or uninitialized T can
    // move through these ABIs without granting byte access to its storage.
    let ownership = |item: ty::Instance<'tcx>,
                     hidden: bool,
                     args: &[Arg<'tcx>],
                     ret: &Arg<'tcx>| {
        if hidden || tcx.lang_items().owned_box().is_none() {
            return None;
        }
        let env = ty::TypingEnv::fully_monomorphized();
        let layout = |t| tcx.layout_of(env.as_query_input(t)).ok();
        let global = |t: ty::Ty<'tcx>| matches!(*t.kind(), ty::Adt(d,_) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::GlobalAlloc));
        let pair = |a: &Arg<'tcx>| {
            matches!(a.mode, PassMode::Pair(..))
                && a.layout.size.bytes() == 16
                && a.layout.align.abi.bytes() == 8
        };
        let boxed = |a: ty::Ty<'tcx>| {
            if let ty::Adt(d, g) = *a.kind()
                && tcx.is_lang_item(d.did(), rustc_hir::LangItem::OwnedBox)
                && global(g.type_at(1))
            {
                match *g.type_at(0).kind() {
                    ty::Slice(t) => Some(t),
                    ty::Str => Some(tcx.types.str_),
                    _ => None,
                }
            } else {
                None
            }
        };
        let word = Scalar::Int(64, false);
        let ptr = Scalar::Opaque;
        let wide = || vec![Some(ptr), Some(word)];
        let id = item.def_id();
        let alloc = tcx
            .lang_items()
            .owned_box()
            .is_some_and(|d| d.krate == id.krate);
        let method = tcx.opt_item_name(id)?;
        let method = method.as_str();
        let ignored = |a: &Arg<'tcx>| global(a.layout.ty) && matches!(a.mode, PassMode::Ignore);
        let direct =
            |a: &Arg<'tcx>| matches!(a.mode, PassMode::Direct(_)) && a.layout.size.bytes() == 8;
        let raw = |a: &Arg<'tcx>, t| matches!(*a.layout.ty.kind(),ty::RawPtr(v,rustc_ast::Mutability::Mut) if v==t);
        let raw_slice = |v: ty::Ty<'tcx>, t| matches!(*v.kind(),ty::RawPtr(s,rustc_ast::Mutability::Mut) if (s==tcx.types.str_ && s==t) || matches!(*s.kind(),ty::Slice(e) if e==t));
        let manual = |v: ty::Ty<'tcx>, b| matches!(*v.kind(),ty::Adt(d,g) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::ManuallyDrop) && g.type_at(0)==b);
        if let [a] = args
            && tcx.crate_name(id.krate).as_str() == "core"
        {
            if method == "new"
                && pair(a)
                && pair(ret)
                && boxed(a.layout.ty).is_some()
                && manual(ret.layout.ty, a.layout.ty)
            {
                return Some((
                    wide(),
                    Returns::Scalars(vec![ptr, word]),
                    Transfer::Identity,
                ));
            }
            if direct(a)
                && direct(ret)
                && matches!(method, "deref" | "deref_mut")
                && let ty::Ref(_, v, m) = *a.layout.ty.kind()
                && let ty::Ref(_, b, n) = *ret.layout.ty.kind()
                && m == n
                && boxed(b).is_some()
                && manual(v, b)
            {
                return Some((
                    vec![Some(ptr)],
                    Returns::Reborrow(vec![0]),
                    Transfer::Borrow,
                ));
            }
        }
        if alloc && pair(ret) {
            if let [a] = args
                && pair(a)
                && ((method == "from"
                    && boxed(a.layout.ty) == Some(tcx.types.str_)
                    && boxed(ret.layout.ty) == Some(tcx.types.u8))
                    || (method == "from_boxed_utf8_unchecked"
                        && boxed(a.layout.ty) == Some(tcx.types.u8)
                        && boxed(ret.layout.ty) == Some(tcx.types.str_)))
            {
                return Some((
                    wide(),
                    Returns::Scalars(vec![ptr, word]),
                    Transfer::Identity,
                ));
            }
            if method == "assume_init"
                && let [a] = args
                && pair(a)
                && let ty::Adt(d, g) = *boxed(a.layout.ty)?.kind()
                && tcx.is_lang_item(d.did(), rustc_hir::LangItem::MaybeUninit)
                && boxed(ret.layout.ty) == Some(g.type_at(0))
            {
                return Some((
                    wide(),
                    Returns::Scalars(vec![ptr, word]),
                    Transfer::Identity,
                ));
            }
            let result = Returns::Scalars(vec![ptr, word]);
            if let [a] = args
                && pair(a)
                && let Some(t) = boxed(a.layout.ty)
                && (method == "into_raw" && raw_slice(ret.layout.ty, t)
                    || method == "into_raw_with_allocator"
                        && matches!(*ret.layout.ty.kind(),ty::Tuple(f) if f.len()==2 && raw_slice(f[0],t) && global(f[1])))
            {
                return Some((wide(), result, Transfer::Identity));
            }
            if let Some(t) = boxed(ret.layout.ty)
                && (method == "from_raw" && args.len() == 1
                    || method == "from_raw_in" && args.len() == 2 && ignored(&args[1]))
                && pair(&args[0])
                && raw_slice(args[0].layout.ty, t)
            {
                return Some((wide(), result, Transfer::Identity));
            }
        }
        let ty::Adt(d, _) = *ret.layout.ty.kind() else {
            return None;
        };
        let field = |ty: ty::Ty<'tcx>, index: usize| {
            let ty::Adt(def, sub) = *ty.kind() else {
                return None;
            };
            Some(
                def.non_enum_variant()
                    .fields
                    .iter()
                    .nth(index)?
                    .ty(tcx, sub),
            )
        };
        // String is the same protected record only after verifying its
        // sole Vec<u8> field and the nested RawVec offsets.
        let string = tcx.is_lang_item(d.did(), rustc_hir::LangItem::String);
        let owner = if string {
            if ret.layout.fields.offset(0).bytes() != 0 {
                return None;
            }
            field(ret.layout.ty, 0)?
        } else {
            ret.layout.ty
        };
        let ty::Adt(def, g) = *owner.kind() else {
            return None;
        };
        let vec = tcx.is_diagnostic_item(rustc_span::sym::Vec, def.did());
        let owner_layout = layout(owner)?;
        let buf = if vec {
            if !matches!(
                ret.mode,
                PassMode::Indirect {
                    meta_attrs: None,
                    on_stack: false,
                    ..
                }
            ) || ret.layout.size.bytes() != 24
                || ret.layout.align.abi.bytes() != 8
                || owner_layout.size.bytes() != 24
                || owner_layout.fields.offset(0).bytes() != 0
                || owner_layout.fields.offset(1).bytes() != 16
                || (string && g.type_at(0) != tcx.types.u8)
                || !global(g.type_at(1))
            {
                return None;
            }
            field(owner, 0)?
        } else if alloc
            && matches!(
                method,
                "from_raw_parts_in" | "new" | "new_in" | "with_capacity_in"
            )
            && pair(ret)
        {
            ret.layout.ty
        } else {
            return None;
        };
        let raw_type = |v: ty::Ty<'tcx>, name: &str| {
            v.ty_adt_def().is_some_and(|d| {
                tcx.lang_items()
                    .owned_box()
                    .is_some_and(|b| b.krate == d.did().krate)
                    && tcx.item_name(d.did()).as_str() == name
                    && tcx.item_name(tcx.parent(d.did())).as_str() == "raw_vec"
            })
        };
        // Check the pinned nested layout before using the logical offsets.
        let inner = if raw_type(buf, "RawVec") {
            if layout(buf)?.fields.offset(0).bytes() != 0 {
                return None;
            }
            field(buf, 0)?
        } else {
            buf
        };
        if !raw_type(inner, "RawVecInner")
            || !global(field(inner, 2)?)
            || layout(inner)?.size.bytes() != 16
            || layout(buf)?.size.bytes() != 16
            || layout(inner)?.fields.offset(0).bytes() != 8
            || layout(inner)?.fields.offset(1).bytes() != 0
        {
            return None;
        }
        // RawVecInner receives an erased u8 base and a normalized Cap.
        // Only the outer constructors know the actual element size.
        let t = if inner == buf {
            tcx.types.u8
        } else {
            g.type_at(0)
        };
        let elem = layout(t)?;
        let width = elem.size.bytes();
        let result = if vec {
            Returns::Record(24, Scalar::VEC_FIELDS.to_vec())
        } else {
            Returns::Scalars(vec![word, ptr])
        };
        use anka_vcode_probe::VecLayout;
        let allocate = || {
            Some(Transfer::Allocate(VecLayout::Fixed {
                width: u32::try_from(width).ok()?,
                align: u32::try_from(elem.align.abi.bytes()).ok()?,
            }))
        };
        if alloc && inner == buf {
            if method == "with_capacity_in"
                && let [n, a, l] = args
                && direct(n)
                && n.layout.ty == tcx.types.usize
                && ignored(a)
                && pair(l)
                && l.layout
                    .ty
                    .ty_adt_def()
                    .is_some_and(|d| tcx.is_lang_item(d.did(), rustc_hir::LangItem::AllocLayout))
                && field(l.layout.ty, 0)? == tcx.types.usize
            {
                let size_first = l.layout.fields.offset(0).bytes() == 0;
                return Some((
                    vec![Some(word); 3],
                    result,
                    Transfer::Allocate(VecLayout::Erased { size_first }),
                ));
            }
            if method == "new_in"
                && let [a, align] = args
                && ignored(a)
                && direct(align)
                && let Some(d) = align.layout.ty.ty_adt_def()
                && tcx.crate_name(d.did().krate).as_str() == "core"
                && tcx.item_name(d.did()).as_str() == "Alignment"
            {
                return Some((
                    vec![Some(word)],
                    result,
                    Transfer::Allocate(VecLayout::Empty),
                ));
            }
        }
        if alloc
            && inner != buf
            && (width == 0 || plain(tcx, t, 32))
            && width <= u32::MAX as u64
            && elem.align.abi.bytes() <= 4096
        {
            if (method == "new" && args.is_empty())
                || (method == "new_in" && matches!(args,[a] if ignored(a)))
            {
                return Some((vec![], result, allocate()?));
            }
            if let [n, rest @ ..] = args
                && direct(n)
                && n.layout.ty == tcx.types.usize
                && (method == "with_capacity" && rest.is_empty()
                    || method == "with_capacity_in" && matches!(rest,[a] if ignored(a)))
            {
                return Some((vec![Some(word)], result, allocate()?));
            }
        }
        if vec {
            let record = || intern_record(24, Scalar::VEC_FIELDS.to_vec());
            if let [a] = args
                && matches!(
                    a.mode,
                    PassMode::Indirect {
                        meta_attrs: None,
                        on_stack: false,
                        ..
                    }
                )
                && a.layout.size.bytes() == 24
                && (a.layout.ty == owner
                    || (t == tcx.types.u8
                        && a.layout.ty.ty_adt_def().is_some_and(|d| {
                            tcx.is_lang_item(d.did(), rustc_hir::LangItem::String)
                        })))
            {
                return Some((
                    vec![Some(Scalar::OwnedRecord(record()))],
                    result,
                    Transfer::Forward,
                ));
            }
            // Only primitive elements have both a trivial Clone and a
            // fully initialized, pointer-free byte representation here.
            if matches!(
                *t.kind(),
                ty::Int(_) | ty::Uint(_) | ty::Float(_) | ty::Char | ty::Bool
            ) && let [a, rest @ ..] = args
                && (rest.is_empty() || matches!(rest,[z] if ignored(z)))
                && let ty::Ref(_, v, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
            {
                if direct(a) && v == ret.layout.ty && rest.is_empty() {
                    let op = if alloc && method == "clone" {
                        allocate()?
                    } else {
                        Transfer::Forward
                    };
                    return Some((
                        vec![Some(Scalar::Closure(record(), Some(false)))],
                        result,
                        op,
                    ));
                }
                if pair(a)
                    && ((v == tcx.types.str_ && t == tcx.types.u8)
                        || (!string && matches!(*v.kind(),ty::Slice(e) if e==t)))
                {
                    let (stride, align) = element_layout(tcx, v)?;
                    let op = if alloc
                        && matches!(method, "to_vec" | "to_vec_in" | "to_owned" | "from")
                    {
                        allocate()?
                    } else {
                        Transfer::Forward
                    };
                    return Some((
                        vec![Some(Scalar::SliceArg(stride, align, false))],
                        result,
                        op,
                    ));
                }
            }
            if string {
                if let [a] = args
                    && pair(a)
                    && boxed(a.layout.ty) == Some(tcx.types.str_)
                {
                    return Some((wide(), result, Transfer::BoxToVec(1)));
                }
                return None;
            }
            if let [a] = args
                && pair(a)
                && boxed(a.layout.ty) == Some(t)
            {
                return Some((wide(), result, Transfer::BoxToVec(width)));
            }
            if alloc
                && matches!(method, "from_raw_parts_in" | "from_raw_parts")
                && let [p, len, cap, rest @ ..] = args
                && direct(p)
                && raw(p, t)
                && [len, cap]
                    .iter()
                    .all(|a| direct(a) && a.layout.ty == tcx.types.usize)
                && (rest.is_empty() || matches!(rest,[a] if ignored(a)))
            {
                return Some((
                    vec![Some(ptr), Some(word), Some(word)],
                    result,
                    Transfer::RawParts(width),
                ));
            }
        } else if let [p, cap, a] = args
            && direct(p)
            && raw(p, t)
            && direct(cap)
            && ignored(a)
            && cap.layout.ty
                == (if inner == buf {
                    field(inner, 1)?
                } else {
                    tcx.types.usize
                })
        {
            return Some((
                wide(),
                Returns::Scalars(vec![word, ptr]),
                Transfer::RawParts(width),
            ));
        }
        None
    };
    let wake_abi = |item: ty::Instance<'tcx>, hidden: bool, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        use anka_vcode_probe::WakeOp::*;
        let id = item.def_id();
        if hidden || tcx.crate_name(id.krate).as_str() != "core" {
            return None;
        }
        let ptr = Some(Scalar::Opaque);
        let direct =
            |a: &Arg<'tcx>| matches!(a.mode, PassMode::Direct(_)) && a.layout.size.bytes() == 8;
        let raw = |t: ty::Ty<'tcx>| matches!(*t.kind(),ty::RawPtr(v,rustc_ast::Mutability::Not) if v.is_unit());
        let shared = |a: &Arg<'tcx>, name: &str| {
            direct(a)
                && matches!(*a.layout.ty.kind(),ty::Ref(_,v,rustc_ast::Mutability::Not) if wake_type(v,name))
        };
        let is_pair = matches!(ret.mode, PassMode::Pair(..))
            && ret.layout.size.bytes() == 16
            && wake_type(ret.layout.ty, "RawWaker")
            && ret.layout.fields.offset(0).bytes() == 8
            && ret.layout.fields.offset(1).bytes() == 0;
        if let [a] = args
            && shared(a, "Waker")
            && shared(ret, "LocalWaker")
            && tcx
                .opt_item_name(id)
                .is_some_and(|s| s.as_str() == "as_ref")
        {
            return Some((AsRef, vec![ptr], Returns::Reborrow(vec![0])));
        }
        if tcx.opt_item_name(id).is_some_and(|s| s.as_str() == "new") {
            if let [a, b] = args
                && is_pair
                && direct(a)
                && raw(a.layout.ty)
                && shared(b, "RawWakerVTable")
            {
                return Some((New, vec![ptr, ptr], Returns::RawWaker));
            }
            if args.len() == 4
                && wake_type(ret.layout.ty, "RawWakerVTable")
                && matches!(
                    ret.mode,
                    PassMode::Indirect {
                        meta_attrs: None,
                        on_stack: false,
                        ..
                    }
                )
                && ret.layout.size.bytes() == 32
            {
                for (i, a) in args.iter().enumerate() {
                    if !direct(a)
                        || !matches!(a.layout.ty.kind(), ty::FnPtr(..))
                        || ret.layout.fields.offset(i).bytes() != i as u64 * 8
                    {
                        return None;
                    }
                    let sig = a.layout.ty.fn_sig(tcx).skip_binder();
                    if sig.c_variadic
                        || sig.abi != rustc_abi::ExternAbi::Rust
                        || !sig.safety.is_unsafe()
                        || !matches!(sig.inputs(),[x] if raw(*x))
                        || !(if i == 0 {
                            wake_type(sig.output(), "RawWaker")
                        } else {
                            sig.output().is_unit()
                        })
                    {
                        return None;
                    }
                }
                return Some((Table, vec![ptr; 4], Returns::WakerTable));
            }
        }
        let [env, data] = args else { return None };
        if !direct(data) || !raw(data.layout.ty) {
            return None;
        }
        let (closure, shim) = match *env.layout.ty.kind() {
            ty::Closure(d, _) if matches!(env.mode, PassMode::Ignore) => (d, true),
            ty::Ref(_, v, rustc_ast::Mutability::Not)
                if direct(env) && matches!(*v.kind(),ty::Closure(d,_) if d==id) =>
            {
                (id, false)
            }
            _ => return None,
        };
        let methods = wake_methods(tcx, tcx.parent(closure))?;
        let i = methods
            .iter()
            .position(|m| matches!(*m.args.type_at(0).kind(),ty::Closure(d,_) if d==closure))?;
        if shim && item != methods[i] {
            return None;
        }
        let op = if shim {
            Shim
        } else {
            match i {
                0 => Clone,
                1 | 2 => Wake,
                _ => Drop,
            }
        };
        let result = if i == 0 && is_pair {
            Returns::RawWaker
        } else if i != 0 && ret.layout.ty.is_unit() {
            Returns::Scalars(vec![])
        } else {
            return None;
        };
        Some((op, vec![ptr; if shim { 1 } else { 2 }], result))
    };
    // from_raw_parts erases the data pointee to (). This transports
    // authority only. Zero is not a load width or a slice stride.
    let thin_size = |t: ty::Ty<'tcx>| {
        if t.is_unit() {
            Some(0)
        } else {
            pointee_size(t)
        }
    };
    // Rust's Option and ControlFlow need not put their reference in
    // the same variant. Only transport the zero niche, never a numeric
    // discriminant or an enum with a second data-bearing payload.
    let nullable_target = |a: &Arg<'tcx>| {
        use rustc_abi::{BackendRepr, Primitive, TagEncoding, Variants};
        let ty::Adt(def, args) = *a.layout.ty.kind() else {
            return None;
        };
        // Result<&[u8; N], TryFromSliceError> uses a null Err niche.
        // Keep the same protected reference and separate presence flag as Option.
        let array_result = tcx.is_diagnostic_item(rustc_span::sym::Result, def.did())
            && matches!(*args.type_at(1).kind(), ty::Adt(err, _)
                if tcx.crate_name(err.did().krate).as_str() == "core"
                && tcx.item_name(err.did()).as_str() == "TryFromSliceError"
                && tcx.item_name(tcx.parent(err.did())).as_str() == "array");
        if !(array_result
            || tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option)
            || tcx.is_diagnostic_item(rustc_span::sym::ControlFlow, def.did()))
            || !matches!(a.mode, PassMode::Direct(_))
            || a.layout.size.bytes() != 8
            || !matches!(a.layout.backend_repr, BackendRepr::Scalar(v) if matches!(v.primitive(),Primitive::Pointer(_)))
        {
            return None;
        }
        let Variants::Multiple {
            tag_encoding:
                TagEncoding::Niche {
                    untagged_variant,
                    niche_start: 0,
                    ..
                },
            variants,
            ..
        } = &a.layout.variants
        else {
            return None;
        };
        if variants.len() != 2
            || variants
                .iter_enumerated()
                .any(|(i, l)| i != *untagged_variant && l.size.bytes() != 0)
        {
            return None;
        }
        let fields = &def.variant(*untagged_variant).fields;
        if fields.len() != 1 {
            return None;
        }
        let payload = fields.iter().next()?.ty(tcx, args);
        let ty::Ref(_, inner, mode) = *payload.kind() else {
            return None;
        };
        if array_result
            && (untagged_variant.as_usize() != 0
                || mode.is_mut()
                || !matches!(*inner.kind(),ty::Array(elem, _) if elem == tcx.types.u8))
        {
            return None;
        }
        Some((inner, mode.is_mut() || byte_cell(inner)))
    };
    let nullable = |a: &Arg<'tcx>| {
        let (inner, write) = nullable_target(a)?;
        Some((pointee_size(inner)?, write))
    };
    // Chars is a transparent Rust wrapper around slice::Iter<u8>.
    // Require the diagnostic item and physical offsets, not just two words.
    // A formatting part contains either an integer or a protected slice.
    // Its shared table holds one tagged reference per element. Never give
    // raw pointer arithmetic or byte loads the Rust enum's physical layout.
    fn part_enum<'tcx>(tcx: ty::TyCtxt<'tcx>, t: ty::Ty<'tcx>) -> bool {
        let ty::Adt(d, args) = *t.kind() else {
            return false;
        };
        if !d.is_enum()
            || tcx.crate_name(d.did().krate).as_str() != "core"
            || d.variants().len() != 3
            || tcx.item_name(d.did()).as_str() != "Part"
            || !tcx
                .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                .is_ok_and(|l| {
                    let rustc_abi::Variants::Multiple {
                        tag,
                        tag_field,
                        tag_encoding: rustc_abi::TagEncoding::Direct,
                        variants,
                    } = &l.variants
                    else {
                        return false;
                    };
                    l.size.bytes() == 24
                        && matches!(
                            tag.primitive(),
                            rustc_abi::Primitive::Int(rustc_abi::Integer::I16, false)
                        )
                        && l.fields.offset((*tag_field).into()).bytes() == 0
                        && variants.iter().zip([8, 2, 8]).all(|(v, off)| {
                            v.fields.count() == 1 && v.fields.offset(0).bytes() == off
                        })
                        && d.discriminants(tcx)
                            .enumerate()
                            .all(|(i, (_, v))| v.val == i as u128)
                })
        {
            return false;
        }
        let mut fields = d.variants().iter().filter_map(|v| {
            (v.fields.len() == 1).then(|| v.fields.iter().next().unwrap().ty(tcx, args))
        });
        fields.next() == Some(tcx.types.usize)
            && fields.next() == Some(tcx.types.u16)
            && matches!(fields.next(),Some(f) if matches!(*f.kind(),ty::Ref(_,t,rustc_ast::Mutability::Not) if matches!(*t.kind(),ty::Slice(e) if e==tcx.types.u8)))
    }
    // Both shared fat references occupy opaque 16-byte slots. Iterator
    // operations can address a slot but cannot read its protected contents.
    fn descriptor(t: ty::Ty<'_>) -> bool {
        matches!(*t.kind(),ty::Ref(_,s,m) if !m.is_mut() && (s.is_str() || matches!(s.kind(),ty::Dynamic(..))))
    }
    fn iter_type<'tcx>(tcx: ty::TyCtxt<'tcx>, mut t: ty::Ty<'tcx>) -> Option<Scalar> {
        let outer = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
            .ok()?;
        if outer.size.bytes() != 16 {
            return None;
        }
        let env = ty::TypingEnv::fully_monomorphized();
        let mut optional = false;
        // Peel only offset-zero wrappers with the same complete representation.
        for _ in 0..32 {
            let ty::Adt(def, args) = *t.kind() else {
                return None;
            };
            let layout = tcx.layout_of(env.as_query_input(t)).ok()?;
            if layout.size != outer.size || layout.align.abi != outer.align.abi {
                return None;
            }
            // Fuse<I> stores Option<I>. Only the first pointer may
            // carry the null niche, with the complete iterator at zero.
            if tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option) {
                use rustc_abi::{Primitive, TagEncoding, Variants};
                let Variants::Multiple {
                    tag,
                    tag_field,
                    tag_encoding:
                        TagEncoding::Niche {
                            untagged_variant,
                            niche_start: 0,
                            niche_variants,
                        },
                    variants,
                    ..
                } = &layout.variants
                else {
                    return None;
                };
                if optional
                    || !matches!(tag.primitive(), Primitive::Pointer(_))
                    || layout.fields.offset((*tag_field).into()).bytes() != 0
                    || untagged_variant.as_u32() != 1
                    || niche_variants.start().as_u32() != 0
                    || niche_variants.end().as_u32() != 0
                    || variants.iter().nth(1)?.fields.offset(0).bytes() != 0
                {
                    return None;
                }
                optional = true;
                t = args.type_at(0);
                continue;
            }
            if !def.is_struct() || def.repr().packed() {
                break;
            }
            // An adapter may add a zero-sized mapper. It
            // occupies no register, but the iterator must still cover both.
            let mut live = None;
            for (i, f) in def.non_enum_variant().fields.iter().enumerate() {
                let field = tcx
                    .try_normalize_erasing_regions(env, f.ty(tcx, args))
                    .ok()?;
                let l = tcx.layout_of(env.as_query_input(field)).ok()?;
                if l.is_zst() && !l.is_uninhabited() {
                    continue;
                }
                if l.size != outer.size
                    || layout.fields.offset(i).bytes() != 0
                    || live.replace(field).is_some()
                {
                    live = None;
                    break;
                }
            }
            let Some(inner) = live else {
                break;
            };
            t = inner;
        }
        let ty::Adt(def, args) = *t.kind() else {
            return None;
        };
        // The pinned core marks Iter, but not its sibling IterMut.
        // Require the same defining module, even through a re-export.
        let shared = tcx.get_diagnostic_item(rustc_span::sym::SliceIter)?;
        let mutable = def.did() != shared;
        if mutable
            && (tcx.parent(def.did()) != tcx.parent(shared)
                || tcx.item_name(def.did()).as_str() != "IterMut")
        {
            return None;
        }
        let layout = tcx.layout_of(env.as_query_input(t)).ok()?;
        let elem = args.type_at(1);
        let width = tcx.layout_of(env.as_query_input(elem)).ok()?.size.bytes();
        let kind = if plain(tcx, elem, 32) && (1..=4080).contains(&width) {
            if mutable {
                IterKind::Mutable(width as u32)
            } else {
                IterKind::Plain(width as u32)
            }
        } else if !mutable
            && matches!(*elem.kind(),ty::RawPtr(inner,_) if inner.is_unit() || plain(tcx,inner,32))
            && width == 8
        {
            IterKind::Pointers
        } else if !mutable && !optional && part_enum(tcx, elem) {
            IterKind::Parts
        } else if !mutable && !optional && width == 16 && descriptor(elem) {
            IterKind::Descriptors
        } else {
            return None;
        };
        (layout.size.bytes() == 16
            && layout.align.abi == outer.align.abi
            && layout.fields.offset(0).bytes() == 0
            && layout.fields.offset(1).bytes() == 8)
            .then_some(if optional {
                Scalar::MaybeIter(kind, None)
            } else {
                Scalar::Iter(kind)
            })
    }
    let direct_iter = |a: &Arg<'tcx>| {
        matches!(a.mode, PassMode::Pair(..)).then_some(())?;
        iter_type(tcx, a.layout.ty)
    };
    let zst = |inner: ty::Ty<'tcx>, write| {
        let l = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
            .ok()?;
        (l.is_sized() && l.is_zst() && l.align.abi.bytes() <= 16)
            .then_some(Scalar::Zst(l.align.abi.bytes() as u32, write))
    };
    let zst_ref = |a: &Arg<'tcx>| {
        let ty::Ref(_, inner, m) = *a.layout.ty.kind() else {
            return None;
        };
        if !matches!(a.mode, PassMode::Direct(_)) || a.layout.size.bytes() != 8 {
            return None;
        }
        zst(inner, m.is_mut())
    };
    let dynamic_ref = |a: &Arg<'tcx>| {
        let ty::Ref(_, inner, m) = *a.layout.ty.kind() else {
            return None;
        };
        (matches!(inner.kind(), ty::Dynamic(..))
            && matches!(a.mode, PassMode::Pair(..))
            && a.layout.size.bytes() == 16)
            .then_some(m.is_mut())
    };
    // A thin pointer to a string descriptor is distinct from the
    // protected bytes owned by that descriptor. Keep it opaque.
    let str_slot = |a: &Arg<'tcx>| {
        if !matches!(a.mode, PassMode::Direct(_))
            || a.layout.size.bytes() != 8
            || !matches!(a.layout.backend_repr,rustc_abi::BackendRepr::Scalar(s) if matches!(s.primitive(), rustc_abi::Primitive::Pointer(_)))
        {
            return false;
        }
        let inner = match *a.layout.ty.kind() {
            ty::Adt(def, args) if tcx.is_diagnostic_item(rustc_span::sym::NonNull, def.did()) => {
                args.type_at(0)
            }
            ty::RawPtr(inner, _) => inner,
            _ => return false,
        };
        matches!(*inner.kind(),ty::Ref(_,s,m) if !m.is_mut() && s.is_str())
    };
    // NonNull<[&str]> and its raw projection share the logical
    // 16-byte descriptor stride. They are never ordinary byte slices.
    let str_table = |a: &Arg<'tcx>| {
        if !matches!(a.mode, PassMode::Pair(..)) || a.layout.size.bytes() != 16 {
            return false;
        }
        let inner = match *a.layout.ty.kind() {
            ty::Ref(_, inner, rustc_ast::Mutability::Not) => inner,
            ty::Adt(d, args) if tcx.is_diagnostic_item(rustc_span::sym::NonNull, d.did()) => {
                args.type_at(0)
            }
            ty::RawPtr(inner, _) => inner,
            _ => return false,
        };
        let ty::Slice(leaf) = *inner.kind() else {
            return false;
        };
        descriptor(leaf)
            && tcx
                .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(leaf))
                .is_ok_and(|l| l.size.bytes() == 16)
    };
    // The variant index is independent of generic parameter order (notably
    // ControlFlow<B, C>). Only accept a direct tag and a single raw pointer
    // opposite a storage-free alternative, including Try's residual enums.
    let tagged_raw = |a: &Arg<'tcx>| {
        use rustc_abi::{BackendRepr, Primitive, TagEncoding, Variants};
        let ty::Adt(def, args) = *a.layout.ty.kind() else {
            return None;
        };
        if !(tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option)
            || tcx.is_diagnostic_item(rustc_span::sym::Result, def.did())
            || tcx.is_diagnostic_item(rustc_span::sym::ControlFlow, def.did()))
        {
            return None;
        }
        let Variants::Multiple {
            tag_encoding: TagEncoding::Direct,
            tag_field,
            variants,
            ..
        } = &a.layout.variants
        else {
            return None;
        };
        let BackendRepr::ScalarPair(tag, payload) = a.layout.backend_repr else {
            return None;
        };
        if variants.len() != 2
            || !matches!(a.mode, PassMode::Pair(..))
            || a.layout.size.bytes() != 16
            || a.layout.fields.offset((*tag_field).into()).bytes() != 0
            || !matches!(tag.primitive(),Primitive::Int(i,false) if i.size().bytes()==8)
            || !matches!(payload.primitive(), Primitive::Pointer(_))
        {
            return None;
        }
        let mut raw = None;
        for (id, v) in def.variants().iter_enumerated() {
            if def.discriminant_for_variant(tcx, id).val != u128::from(id.as_u32()) {
                return None;
            }
            for (field, f) in v.fields.iter_enumerated() {
                let t = f.ty(tcx, args);
                let l = tcx
                    .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                    .ok()?;
                if l.is_zst() {
                    continue;
                }
                let ty::RawPtr(inner, permission) = *t.kind() else {
                    return None;
                };
                if raw.is_some()
                    || l.size.bytes() != 8
                    || variants[id].fields.offset(field.into()).bytes() != 8
                {
                    return None;
                }
                raw = Some((id.as_u32() as u8, thin_size(inner)?, permission.is_mut()));
            }
        }
        raw
    };
    // NonNull::from_ref, as_ptr and cast::<()> preserve the receiver
    // pair. Erasure is one-way and confers no byte or write access.
    let non_null = |t: ty::Ty<'tcx>| match *t.kind() {
        ty::Adt(d, args) if tcx.is_diagnostic_item(rustc_span::sym::NonNull, d.did()) => {
            Some(args.type_at(0))
        }
        _ => None,
    };
    let format_ref = |a: &Arg<'tcx>| {
        if !matches!(a.mode, PassMode::Direct(_)) || a.layout.size.bytes() != 8 {
            return false;
        }
        let inner = match *a.layout.ty.kind() {
            ty::Ref(_, t, rustc_ast::Mutability::Not) | ty::RawPtr(t, _) => t,
            _ => match non_null(a.layout.ty) {
                Some(t) => t,
                None => return false,
            },
        };
        matches!(inner.kind(),ty::Adt(def,_) if tcx.is_lang_item(def.did(),rustc_hir::LangItem::FormatArguments))
            && tcx
                .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
                .is_ok_and(|l| {
                    l.size.bytes() == 16
                        && l.fields.offset(0).bytes() == 0
                        && l.fields.offset(1).bytes() == 8
                })
    };
    // An outer reference can be transported without exposing its tagged
    // fields as ordinary Rust bytes. Use typed record layouts first.
    let opaque_object = |t: ty::Ty<'tcx>| {
        if plain(tcx, t, 32) {
            return false;
        }
        let Ok(layout) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
        else {
            return false;
        };
        if !layout.is_sized()
            || !(1..=4080).contains(&layout.size.bytes())
            || layout.align.abi.bytes() > 16
        {
            return false;
        }
        match *t.kind() {
            ty::Ref(..) | ty::RawPtr(..) => true,
            ty::Adt(d, _) if d.is_struct() && !d.repr().packed() => true,
            ty::Tuple(..) | ty::Array(..) => true,
            _ => false,
        }
    };
    // Intern only complete rustc field maps. The keys are private to this
    // lowering unit and never become symbol names or runtime addresses.
    let typed_record = |t: ty::Ty<'tcx>| {
        if let ty::Adt(def, args) = *t.kind()
            && def.is_struct()
            && def.non_enum_variant().fields.len() == 2
            && let mut fields = def
                .non_enum_variant()
                .fields
                .iter()
                .map(|f| f.ty(tcx, args))
            && matches!(*fields.next()?.kind(),ty::Ref(_,t,rustc_ast::Mutability::Not) if t==tcx.types.str_)
            && matches!(*fields.next()?.kind(),ty::Ref(_,t,rustc_ast::Mutability::Not) if matches!(*t.kind(),ty::Slice(e) if part_enum(tcx,e)))
            && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
            && l.size.bytes() == 32
            && l.fields.offset(0).bytes() == 0
            && l.fields.offset(1).bytes() == 16
        {
            return Some(Scalar::Typed(intern_record(
                32,
                vec![
                    (0, Scalar::RawSlice(1)),
                    (8, Scalar::Int(64, false)),
                    (16, Scalar::PtrSlots),
                    (24, Scalar::Int(64, false)),
                ],
            )));
        }
        if !matches!(t.kind(), ty::Adt(..) | ty::Tuple(..) | ty::Array(..)) {
            return None;
        }
        let size = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
            .ok()?
            .size
            .bytes() as u32;
        let mut fields = vec![];
        record_fields(tcx, t, 0, 32, &mut fields)?;
        fields.sort_by_key(|f| f.0);
        let mut count = 0;
        for &(_, kind) in &fields {
            match kind {
                Scalar::Int(..) => {}
                Scalar::Ref { mutable: false, .. }
                | Scalar::RawSlice(_)
                | Scalar::MutSlice(_)
                | Scalar::Iter(_)
                | Scalar::MaybeIter(_, None) => count += 1,
                Scalar::Formatter if builder(t).is_some() => count += 1,
                _ => return None,
            }
        }
        if count == 0 || anka_vcode_probe::Data::tag_offset(size, count)? > 4080 {
            return None;
        }
        Some(Scalar::Typed(intern_record(size, fields)))
    };
    // Walk only owned closure fields. A reference to another environment
    // is still a reference. A ZST can affect alignment but consumes no lane.
    fn capture_fields<'tcx>(
        tcx: TyCtxt<'tcx>,
        t: ty::Ty<'tcx>,
        base: u64,
        depth: u32,
        out: &mut Vec<(u64, ty::Ty<'tcx>)>,
    ) -> Option<()> {
        if depth == 0 {
            return None;
        }
        let env = ty::TypingEnv::fully_monomorphized();
        let t = tcx.try_normalize_erasing_regions(env, t).ok()?;
        let l = tcx.layout_of(env.as_query_input(t)).ok()?;
        if !l.is_sized() {
            return None;
        }
        if l.is_zst() {
            return Some(());
        }
        if let ty::Closure(_, args) = *t.kind() {
            let fields = args.as_closure().upvar_tys();
            if l.fields.count() != fields.len() {
                return None;
            }
            for (index, field) in fields.iter().enumerate() {
                capture_fields(
                    tcx,
                    field,
                    base.checked_add(l.fields.offset(index).bytes())?,
                    depth - 1,
                    out,
                )?;
            }
        } else {
            out.push((base, t));
        }
        Some(())
    }
    let captures_of = |t| {
        let mut fields = Vec::new();
        capture_fields(tcx, t, 0, 32, &mut fields)?;
        fields.sort_by_key(|x| x.0);
        Some(fields)
    };
    // FnOnce owns an indirect environment. Fn and FnMut borrow one.
    // Rust may reorder upvars, so recover offsets from the closure layout.
    fn closure_layout<'tcx>(
        tcx: TyCtxt<'tcx>,
        t: ty::Ty<'tcx>,
        borrow: Option<bool>,
        depth: u32,
        scalar_ref: &impl Fn(ty::Ty<'tcx>) -> Option<Scalar>,
        layouts: &std::cell::RefCell<Vec<(u32, Vec<(u32, Scalar)>)>>,
    ) -> Option<Scalar> {
        if depth == 0 {
            return None;
        }
        let ty::Closure(..) = *t.kind() else {
            return None;
        };
        let env = ty::TypingEnv::fully_monomorphized();
        let layout = tcx.layout_of(env.as_query_input(t)).ok()?;
        let size = u32::try_from(layout.size.bytes()).ok()?;
        let mut captures = vec![];
        capture_fields(tcx, t, 0, depth, &mut captures)?;
        if !(1..=4080).contains(&size) || layout.align.abi.bytes() > 16 || captures.is_empty() {
            return None;
        }
        if captures.iter().all(|&(_, t)| plain(tcx, t, 32)) {
            return Some(match borrow {
                None => Scalar::Owned(size),
                Some(true) => Scalar::MutAggregate(size),
                Some(false) => Scalar::Aggregate(size),
            });
        }
        let mut fields = vec![];
        for (offset, capture) in captures {
            let at = u32::try_from(offset).ok()?;
            if let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *capture.kind()
                && let Some(lane) = builder_layout(tcx, inner)
            {
                fields.push((at, lane));
            } else if let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *capture.kind()
                && matches!(inner.kind(), ty::RawPtr(..))
                && tcx.layout_of(env.as_query_input(inner)).ok()?.size.bytes() == 8
            {
                fields.push((at, Scalar::Opaque));
            } else if let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *capture.kind()
                && matches!(inner.kind(), ty::Dynamic(..))
                && tcx
                    .layout_of(env.as_query_input(capture))
                    .ok()?
                    .size
                    .bytes()
                    == 16
            {
                fields.extend([(at, Scalar::DynData(false)), (at + 8, Scalar::VTable)]);
            } else if let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *capture.kind()
                && let Some(Scalar::Iter(kind @ IterKind::Plain(1 | 4))) = iter_type(tcx, inner)
            {
                // A captured iterator borrow aliases the caller's cursor.
                // Its underlying elements remain shared.
                fields.push((at, Scalar::Iterator(kind)));
            } else if let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *capture.kind()
                && borrow == Some(false)
                && matches!(*inner.kind(),ty::Ref(_,t,rustc_ast::Mutability::Not) if t.is_str())
            {
                fields.push((at, Scalar::SliceRef(1)));
            } else if let Some(lane) = scalar_ref(capture) {
                fields.push((at, lane));
            } else if let ty::Ref(_, inner, m) = *capture.kind()
                && let Ok(l) = tcx.layout_of(env.as_query_input(inner))
                && l.is_sized()
                && l.is_zst()
                && l.align.abi.bytes() <= 16
            {
                fields.push((at, Scalar::Zst(l.align.abi.bytes() as u32, m.is_mut())));
            } else if let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *capture.kind()
                && matches!(inner.kind(), ty::Closure(..))
            {
                fields.push((
                    at,
                    closure_layout(tcx, inner, Some(true), depth - 1, scalar_ref, layouts)?,
                ));
            } else if let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *capture.kind()
                && plain(tcx, inner, depth)
            {
                let n = tcx.layout_of(env.as_query_input(inner)).ok()?.size.bytes();
                if !(1..=4080).contains(&n) {
                    return None;
                }
                fields.push((at, Scalar::MutAggregate(n as u32)));
            } else if let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *capture.kind()
                && borrow == Some(false)
                && plain(tcx, inner, depth)
                && let Ok(l) = tcx.layout_of(env.as_query_input(inner))
                && (1..=4080).contains(&l.size.bytes())
            {
                fields.push((at, Scalar::Aggregate(l.size.bytes() as u32)));
            } else {
                record_fields(tcx, capture, at, 32, &mut fields)?;
            }
        }
        fields.sort_by_key(|x| x.0);
        let mut tags = 0;
        for &(_, kind) in &fields {
            match kind {
                Scalar::Int(..) => {}
                Scalar::Aggregate(_)
                | Scalar::SliceRef(1)
                | Scalar::Ref { .. }
                | Scalar::RawSlice(_)
                | Scalar::MutSlice(_) => tags += 1,
                Scalar::Zst(..)
                | Scalar::Iterator(_)
                | Scalar::Closure(_, Some(true))
                | Scalar::MutAggregate(_)
                | Scalar::Formatter
                | Scalar::Builder(..)
                | Scalar::Opaque
                | Scalar::DynData(false)
                | Scalar::VTable
                    if borrow != Some(false) =>
                {
                    tags += 1
                }
                _ => return None,
            }
        }
        if tags == 0 || anka_vcode_probe::Data::tag_offset(size, tags)? > 4080 {
            return None;
        }
        let mut table = layouts.borrow_mut();
        let layout = (size, fields);
        let id = table.iter().position(|l| l == &layout).unwrap_or_else(|| {
            table.push(layout);
            table.len() - 1
        });
        Some(Scalar::Closure(id as u32, borrow))
    }
    let environment = |t, borrow| closure_layout(tcx, t, borrow, 32, &scalar_ref, &layouts);
    // Only a nested exclusive borrow permits writing the elements as
    // well as replacing the descriptor. Shared slices retain RawSlice.
    let slice_receiver = |inner: ty::Ty<'tcx>| {
        if matches!(*inner.kind(),ty::Ref(_, slice, rustc_ast::Mutability::Mut)
            if matches!(*slice.kind(),ty::Slice(u) if u==tcx.types.u8))
        {
            let id = intern_record(
                16,
                vec![(0, Scalar::MutSlice(1)), (8, Scalar::Int(64, false))],
            );
            return Some(Scalar::Closure(id, Some(true)));
        }
        if !(matches!(inner.kind(),ty::Adt(d,_) if d.is_struct() && !d.repr().packed())
            || matches!(inner.kind(), ty::Ref(_, _, rustc_ast::Mutability::Not)))
            || !tcx
                .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
                .is_ok_and(|l| l.is_sized() && l.size.bytes() == 16)
        {
            return None;
        }
        let mut fields = vec![];
        record_fields(tcx, inner, 0, 32, &mut fields)?;
        if let [(0, Scalar::RawSlice(width)), (8, Scalar::Int(64, false))] = fields[..] {
            Some(Scalar::SliceReceiver(width))
        } else {
            None
        }
    };
    // Option<&mut [u8]> and the Continue arm of Try::branch
    // share a null pointer niche. Check both Rust layouts independently.
    let byte_option = |a: &Arg<'tcx>, write: bool| {
        let ty::Adt(def, args) = *a.layout.ty.kind() else {
            return false;
        };
        let option = tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option);
        if !(option || tcx.is_diagnostic_item(rustc_span::sym::ControlFlow, def.did()))
            || !matches!(a.mode, PassMode::Pair(..))
            || a.layout.size.bytes() != 16
        {
            return false;
        }
        let rustc_abi::Variants::Multiple {
            tag_field,
            tag_encoding:
                rustc_abi::TagEncoding::Niche {
                    niche_start: 0,
                    untagged_variant,
                    ..
                },
            variants,
            ..
        } = &a.layout.variants
        else {
            return false;
        };
        let payload = args.type_at(if option { 0 } else { 1 });
        a.layout.fields.offset((*tag_field).into()).bytes() == 0
            && variants.len() == 2
            && untagged_variant.as_u32() == u32::from(option)
            && (option
                || tcx
                    .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(args.type_at(0)))
                    .is_ok_and(|l| l.is_zst()))
            && matches!(*payload.kind(),ty::Ref(_,t,m) if m.is_mut()==write && matches!(*t.kind(),ty::Slice(e) if e==tcx.types.u8 ||
                matches!(*e.kind(),ty::Adt(d,g) if write && tcx.is_lang_item(d.did(),rustc_hir::LangItem::MaybeUninit)
                    && g.type_at(0)==tcx.types.u8)))
    };
    // Only the pinned core method on these opaque const pointers may
    // request a scalar address. The call requires no readable byte,
    // including for c_void whose Rust layout has size one.
    let exposes_address = |item: ty::Instance<'tcx>, args: &[Arg<'tcx>], result: &Arg<'tcx>| {
        let [a] = args else { return false };
        let ty::RawPtr(t, rustc_ast::Mutability::Not) = *a.layout.ty.kind() else {
            return false;
        };
        let id = item.def_id();
        result.layout.ty == tcx.types.usize
            && matches!(a.mode, PassMode::Direct(_))
            && a.layout.size.bytes() == 8
            && ((t == tcx.types.u8
                && tcx.crate_name(id.krate).as_str() == "memchr"
                && tcx
                    .opt_item_name(id)
                    .is_some_and(|n| n.as_str() == "as_usize"))
                || (tcx.crate_name(id.krate).as_str() == "core"
                    && tcx
                        .opt_item_name(id)
                        .is_some_and(|n| n.as_str() == "expose_provenance")
                    && (t.is_unit()
                        || wake_type(t, "RawWakerVTable")
                        || t.ty_adt_def().is_some_and(|d| {
                            tcx.is_lang_item(d.did(), rustc_hir::LangItem::CVoid)
                        }))))
    };
    // Preserve both discriminants of Option<FlatMap>. The outer niche
    // lives in a scalar field, independently of the inner Fuse cursor.
    let optional_group = |t: ty::Ty<'tcx>| {
        if !matches!(*t.kind(),ty::Adt(d,_) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::Option))
        {
            return None;
        }
        let size = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
            .ok()?
            .size
            .bytes();
        if size > 4048 {
            return None;
        }
        let mut fields = vec![];
        record_fields(tcx, t, 0, 32, &mut fields)?;
        matches!(
            fields.first(),
            Some((0, Scalar::MaybeIter(IterKind::Plain(1), Some(_))))
        )
        .then_some((size as u32, fields))
    };
    // Independent endpoint pairs stay tagged until the actual subtraction.
    // Passing positions on a fabricated shared capability would widen authority.
    let byte_distance = |callee: ty::Instance<'tcx>, args: &[Arg<'tcx>], result: &Arg<'tcx>| {
        let id = callee.def_id();
        let [a, b] = args else {
            return false;
        };
        if !matches!(a.mode, PassMode::Direct(_))
            || !matches!(b.mode, PassMode::Direct(_))
            || a.layout.ty != b.layout.ty
            || !matches!(*a.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Not) if t==tcx.types.u8)
        {
            return false;
        }
        let Some(name) = tcx.opt_item_name(id) else {
            return false;
        };
        match (tcx.crate_name(id.krate).as_str(), name.as_str()) {
            ("core", "offset_from") => result.layout.ty == tcx.types.isize,
            ("memchr", "distance") => result.layout.ty == tcx.types.usize,
            _ => false,
        }
    };
    // Pinned scalar memchr target. Keep the dispatch token outside the
    // union bytes. Only the selected implementation interprets the payload.
    let search_layout = |t: ty::Ty<'tcx>| {
        let ty::Adt(d, g) = *t.kind() else {
            return None;
        };
        if !d.is_struct() || tcx.crate_name(d.did().krate).as_str() != "memchr" {
            return None;
        }
        let env = ty::TypingEnv::fully_monomorphized();
        let l = tcx.layout_of(env.as_query_input(t)).ok()?;
        let fields = &d.non_enum_variant().fields;
        let at = |i| l.fields.offset(i).bytes();
        let field = |i: usize| fields.iter().nth(i).map(|f| f.ty(tcx, g));
        if fields.len() < 2
            || at(0) != 0
            || at(1) != 8
            || !matches!(field(0)?.kind(), ty::FnPtr(..))
            || !matches!(field(1)?.kind(),ty::Adt(k,_) if k.is_union())
        {
            return None;
        }
        match tcx.item_name(d.did()).as_str() {
            "Searcher"
                if fields.len() == 3
                    && l.size.bytes() == 64
                    && at(2) == 56
                    && plain(tcx, field(2)?, 32) =>
            {
                Some(64u32)
            }
            "Prefilter"
                if fields.len() == 4
                    && l.size.bytes() == 16
                    && at(2) == 12
                    && at(3) == 13
                    && field(2)? == tcx.types.u8
                    && field(3)? == tcx.types.u8 =>
            {
                Some(16)
            }
            _ => None,
        }
    };
    let pre = |t: ty::Ty<'tcx>| -> Option<()> {
        let ty::Adt(d, g) = *t.kind() else {
            return None;
        };
        if !d.is_struct()
            || tcx.crate_name(d.did().krate).as_str() != "memchr"
            || tcx.item_name(d.did()).as_str() != "Pre"
        {
            return None;
        }
        let fields = &d.non_enum_variant().fields;
        let size = |t| {
            tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                .ok()
        };
        let l = size(t)?;
        if fields.len() != 2
            || l.size.bytes() != 16
            || l.fields.offset(0).bytes() != 0
            || l.fields.offset(1).bytes() != 8
        {
            return None;
        }
        let mut fs = fields.iter();
        let ty::Ref(_, state, rustc_ast::Mutability::Mut) = *fs.next()?.ty(tcx, g).kind() else {
            return None;
        };
        let ty::Ref(_, strategy, rustc_ast::Mutability::Not) = *fs.next()?.ty(tcx, g).kind() else {
            return None;
        };
        (plain(tcx, state, 32)
            && size(state)?.size.bytes() == 8
            && search_layout(strategy) == Some(16))
        .then_some(())
    };
    let opt_inner = |t: ty::Ty<'tcx>| match *t.kind() {
        ty::Adt(d, g) if tcx.is_lang_item(d.did(), rustc_hir::LangItem::Option) => {
            Some(g.type_at(0))
        }
        _ => None,
    };
    let counted_word = |t: ty::Ty<'tcx>, name: &str| {
        let ty::Adt(def, g) = *t.kind() else {
            return false;
        };
        tcx.crate_name(def.did().krate).as_str() == "alloc"
            && tcx.item_name(def.did()).as_str() == name
            && tcx
                .opt_item_name(tcx.parent(def.did()))
                .is_some_and(|m| m.as_str() == "sync")
            && g.len() == 2
            && g.type_at(0) == tcx.types.usize
            && matches!(*g.type_at(1).kind(),ty::Adt(a,_) if tcx.crate_name(a.did().krate).as_str()=="alloc" && tcx.item_name(a.did()).as_str()=="Global")
    };
    let word_arc = |t| counted_word(t, "Arc");
    let word_weak = |t| counted_word(t, "Weak");
    // Atomic wrappers are transparent over UnsafeCell. The type allows
    // interior mutation, but only the loader can grant atomic access.
    let atomic_cell = |t: ty::Ty<'tcx>| {
        let ty::Ref(_, inner, _) = *t.kind() else {
            return None;
        };
        let ty::Adt(def, g) = *inner.kind() else {
            return None;
        };
        if tcx.crate_name(def.did().krate).as_str() != "core"
            || tcx.item_name(tcx.parent(def.did())).as_str() != "atomic"
        {
            return None;
        }
        let bytes = match tcx.item_name(def.did()).as_str() {
            "AtomicBool" | "AtomicU8" | "AtomicI8" => 1,
            "AtomicU16" | "AtomicI16" => 2,
            "AtomicU32" | "AtomicI32" => 4,
            "AtomicU64" | "AtomicI64" | "AtomicUsize" | "AtomicIsize" => 8,
            "AtomicPtr" => return Some((16, Some(g.type_at(0)))),
            _ => return None,
        };
        let l = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
            .ok()?;
        (l.size.bytes() == u64::from(bytes) && l.align.abi.bytes() == u64::from(bytes))
            .then_some((bytes, None))
    };
    // Unoptimized core calls a generic helper with *mut *mut T.
    // Only atomic module helpers may treat that address as a PAT slot.
    let pointer_helper = |item: ty::Instance<'tcx>, a: &Arg<'tcx>| {
        let id = item.def_id();
        if tcx.crate_name(id.krate).as_str() != "core"
            || !tcx.opt_item_name(id)?.as_str().starts_with("atomic_")
            || tcx.opt_item_name(tcx.parent(id))?.as_str() != "atomic"
        {
            return None;
        }
        let ty::RawPtr(p, m) = *a.layout.ty.kind() else {
            return None;
        };
        let ty::RawPtr(t, rustc_ast::Mutability::Mut) = *p.kind() else {
            return None;
        };
        Some((t, m.is_mut()))
    };
    let inputs = |callee: ty::Instance<'tcx>, args: &[Arg<'tcx>], result: &Arg<'tcx>| {
        if byte_distance(callee, args, result) {
            return Some(vec![Some(Scalar::Thin(0, false)); 2]);
        }
        if exposes_address(callee, args, result) {
            return Some(vec![Some(Scalar::Thin(0, false))]);
        }
        // A pair of same-element cursors (or its erased comparison
        // arguments) shares one base. No integer address crosses the ABI.
        // Only this operation requires two NonNull values to share one
        // allocation. Ordinary two-NonNull calls keep independent permissions.
        if let [a, b] = args
            && matches!(a.mode, PassMode::Direct(_))
            && matches!(b.mode, PassMode::Direct(_))
            && a.layout.ty == b.layout.ty
            && result.layout.ty == tcx.types.usize
            && let Some(inner) = non_null(a.layout.ty)
            && let Some(width) = if descriptor(inner) {
                Some(16)
            } else {
                pointee_size(inner)
            }
            && tcx.crate_name(callee.def_id().krate).as_str() == "core"
            && tcx
                .opt_item_name(callee.def_id())
                .is_some_and(|n| n.as_str() == "offset_from_unsigned")
        {
            return Some(vec![Some(Scalar::Cursor(width)); 2]);
        }
        let slot_width = |a: &Arg<'tcx>| {
            let ty::RawPtr(inner, mode) = *a.layout.ty.kind() else {
                return None;
            };
            if !matches!(a.mode, PassMode::Direct(_)) {
                return None;
            }
            if result.layout.ty == tcx.types.usize
                && let Some(width) = pointee_size(inner)
            {
                return Some(width);
            }
            if inner.is_unit()
                && !mode.is_mut()
                // The tracked precondition and the untracked comparison
                // both transport byte positions within one protected root.
                && (result.layout.ty == tcx.types.bool
                    || (callee.def.requires_caller_location(tcx) && result.layout.ty.is_unit()))
            {
                return Some(1);
            }
            if descriptor(inner)
                && tcx
                    .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
                    .is_ok_and(|l| l.size.bytes() == 16)
            {
                return Some(16);
            }
            None
        };
        if let [a, b] = args
            && let (ty::RawPtr(x, _), ty::RawPtr(y, _)) = (*a.layout.ty.kind(), *b.layout.ty.kind())
            && x == y
            && let Some(width) = slot_width(a)
            && slot_width(b) == Some(width)
        {
            return Some(vec![Some(Scalar::Cursor(width)); 2]);
        }
        let mut params = vec![];
        for (index, a) in args.iter().enumerate() {
            if matches!(a.mode, PassMode::Direct(_))
                && (word_arc(a.layout.ty) || word_weak(a.layout.ty))
            {
                params.push(Some(Scalar::Thin(8, false)));
                continue;
            }
            if matches!(a.mode, PassMode::Direct(_))
                && matches!(*a.layout.ty.kind(),ty::RawPtr(t,_)|ty::Ref(_,t,_) if word_arc(t)||word_weak(t))
            {
                params.push(Some(Scalar::Opaque));
                continue;
            }
            // rustc's FnOnce vtable shim takes a raw environment pointer.
            if params.is_empty()
                && matches!(callee.def, ty::InstanceKind::VTableShim(_))
                && tcx.trait_of_assoc(callee.def_id()) == tcx.lang_items().fn_once_trait()
                && matches!(a.mode, PassMode::Direct(_))
                && let ty::RawPtr(t, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
                && matches!(t.kind(), ty::Closure(..) | ty::FnDef(..))
                && let Some(env) = zst(t, true).or_else(|| {
                    // A captured slice must retain both protected lanes
                    // when the consuming adapter reads the environment.
                    let lane = environment(t, Some(true))?;
                    let Scalar::Closure(id, _) = lane else {
                        return None;
                    };
                    layouts.borrow()[id as usize]
                        .1
                        .iter()
                        .any(|(_, f)| matches!(f, Scalar::RawSlice(_) | Scalar::MutSlice(_)))
                        .then_some(lane)
                })
            {
                params.push(Some(env));
                continue;
            }
            if params.is_empty()
                && let Some((_, write)) = pointer_helper(callee, a)
                && matches!(a.mode, PassMode::Direct(_))
            {
                params.push(Some(Scalar::Thin(16, write)));
                continue;
            }
            if let Some((n, _)) = atomic_cell(a.layout.ty)
                && matches!(a.mode, PassMode::Direct(_))
            {
                params.push(Some(Scalar::Thin(n, true)));
                continue;
            }
            if let ty::Ref(_, t, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
                && let ty::Adt(def, g) = *t.kind()
                && tcx.crate_name(def.did().krate).as_str() == "miniz_oxide"
                && tcx.item_name(def.did()).as_str() == "OutputBuffer"
                && def.is_struct()
                && let fields = &def.non_enum_variant().fields
                && fields.len() == 2
                && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                && l.size.bytes() == 24
                && l.fields.offset(0).bytes() == 0
                && l.fields.offset(1).bytes() == 16
                && matches!(*fields.iter().next()?.ty(tcx,g).kind(),ty::Ref(_,s,rustc_ast::Mutability::Mut) if matches!(*s.kind(),ty::Slice(b) if b==tcx.types.u8))
                && fields.iter().nth(1)?.ty(tcx, g) == tcx.types.usize
            {
                let word = Scalar::Int(64, false);
                params.push(Some(Scalar::IterGroup(
                    intern_record(24, vec![(0, Scalar::MutSlice(1)), (8, word), (16, word)]),
                    true,
                )));
                continue;
            }
            if matches!(a.mode, PassMode::Pair(..))
                && opt_inner(a.layout.ty).and_then(pre).is_some()
            {
                params.extend([
                    Some(Scalar::Optional(8, true)),
                    Some(Scalar::Optional(32, false)),
                ]);
                continue;
            }
            if let ty::Ref(_, t, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
                && pre(t).is_some()
            {
                params.push(Some(Scalar::IterGroup(
                    intern_record(16, vec![(0, Scalar::MutAggregate(8)), (8, Scalar::Opaque)]),
                    true,
                )));
                continue;
            }
            if index == 0
                && matches!(a.mode, PassMode::Direct(_))
                && let ty::Ref(_, t, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                && let Some(n) = search_layout(t)
                && let Some(label) = tcx.opt_item_name(callee.def_id())
                && matches!(
                    label.as_str(),
                    "searcher_kind_one_byte"
                        | "searcher_kind_two_way"
                        | "searcher_kind_two_way_with_prefilter"
                        | "prefilter_kind_fallback"
                        | "fmt"
                )
            {
                let mut fs = vec![(0, Scalar::Opaque)];
                for at in 8..n {
                    if n == 64 && (40..56).contains(&at) {
                        if at == 40 {
                            fs.push((at, Scalar::OpaqueField(16)));
                        }
                    } else {
                        fs.push((at, Scalar::Int(8, false)));
                    }
                }
                params.push(Some(Scalar::Typed(intern_record(n, fs))));
                continue;
            }
            if let ty::Ref(_, v, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
                && matches!(a.mode, PassMode::Direct(_))
                && let ty::Adt(d, g) = *v.kind()
                && tcx
                    .lang_items()
                    .owned_box()
                    .is_some_and(|b| b.krate == d.did().krate)
                && tcx.item_name(d.did()).as_str() == "Vec"
                && tcx
                    .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(v))
                    .is_ok_and(|l| {
                        l.size.bytes() == 24
                            && l.fields.offset(0).bytes() == 0
                            && l.fields.offset(1).bytes() == 16
                    })
                && g.type_at(1)
                    .ty_adt_def()
                    .is_some_and(|d| tcx.is_lang_item(d.did(), rustc_hir::LangItem::GlobalAlloc))
            {
                params.push(Some(Scalar::Closure(
                    intern_record(24, Scalar::VEC_FIELDS.to_vec()),
                    Some(true),
                )));
                continue;
            }
            if format_ref(a) {
                params.push(Some(Scalar::FormatRef));
                continue;
            }
            if let Some((tag, n, write)) = tagged_raw(a) {
                params.extend([
                    Some(Scalar::Int(64, false)),
                    Some(Scalar::TaggedRaw(tag, n, write)),
                ]);
                continue;
            }
            if str_slot(a) {
                params.push(Some(Scalar::StrSlot));
                continue;
            }
            // A struct ending in a trait object (Request wraps Tagged<dyn
            // Erased>) has pointer metadata, but its data pointer still
            // addresses the whole struct. Neither lane grants dispatch.
            if let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                && matches!(inner.kind(), ty::Adt(d, _) if d.is_struct())
                && matches!(a.mode, PassMode::Pair(..))
                && a.layout.size.bytes() == 16
                && let rustc_abi::BackendRepr::ScalarPair(data, meta) = a.layout.backend_repr
                && matches!(data.primitive(), rustc_abi::Primitive::Pointer(_))
                && matches!(meta.primitive(), rustc_abi::Primitive::Pointer(_))
                && matches!(
                    tcx.struct_tail_for_codegen(inner, ty::TypingEnv::fully_monomorphized())
                        .kind(),
                    ty::Dynamic(..)
                )
            {
                params.extend([Some(Scalar::Opaque); 2]);
                continue;
            }
            if let Some(write) = dynamic_ref(a) {
                params.extend([Some(Scalar::DynData(write)), Some(Scalar::VTable)]);
                continue;
            }
            // An outer shared reference points at a tagged cell, not a Rust-sized integer.
            if let ty::Ref(_, inner, m) = *a.layout.ty.kind()
                && !m.is_mut()
                && matches!(a.mode, PassMode::Direct(_))
                && let Some(Scalar::Ref {
                    bits,
                    mutable: false,
                }) = scalar_ref(inner)
            {
                params.push(Some(Scalar::Nested(bits)));
                continue;
            }
            // A shared borrow of an exclusive aggregate reference may
            // only load a shared reborrow of the underlying object.
            if let ty::Ref(_, cell, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                && matches!(a.mode, PassMode::Direct(_))
                && let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *cell.kind()
                && matches!(inner.kind(), ty::Adt(..) | ty::Tuple(..) | ty::Array(..))
                && let Some(n) = pointee_size(inner)
                && tcx
                    .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
                    .ok()?
                    .is_sized()
            {
                params.push(Some(Scalar::NestedAggregate(n)));
                continue;
            }
            // Preserve the access mode of the inner slice.
            if let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
                && matches!(a.mode, PassMode::Direct(_))
                && let Some(lane) = slice_receiver(inner)
            {
                params.push(Some(lane));
                continue;
            }
            // A formatter for &T receives &&T. Preserve the inner count
            // and element stride when T is a dynamically sized view.
            if let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                && matches!(a.mode, PassMode::Direct(_))
                && matches!(inner.kind(), ty::Ref(_, _, rustc_ast::Mutability::Not))
            {
                let mut fields = vec![];
                if record_fields(tcx, inner, 0, 32, &mut fields).is_some()
                    && let [(0, Scalar::RawSlice(width)), (8, Scalar::Int(64, false))] = fields[..]
                {
                    params.push(Some(Scalar::SliceRef(width)));
                    continue;
                }
            }
            if let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                && matches!(a.mode, PassMode::Direct(_))
                && matches!(iter_type(tcx, inner), Some(Scalar::MaybeIter(_, None)))
            {
                params.push(Some(typed_record(inner)?));
                continue;
            }
            if let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                && matches!(a.mode, PassMode::Direct(_))
                && let Some((size, fields)) = optional_group(inner)
            {
                params.push(Some(Scalar::Typed(intern_record(size, fields))));
                continue;
            }
            if let Some(kind) = direct_iter(a) {
                params.push(Some(kind));
                continue;
            }
            // Utf8Chunk and structurally identical pairs of shared slices.
            // Follow rustc's field offsets, including for a borrowed receiver.
            let record_ty = match (&a.mode, *a.layout.ty.kind()) {
                (
                    PassMode::Indirect {
                        meta_attrs: None,
                        on_stack: false,
                        ..
                    },
                    _,
                ) => Some(a.layout.ty),
                (PassMode::Direct(_), ty::Ref(_, inner, _)) => Some(inner),
                _ => None,
            };
            if let (PassMode::Direct(_), ty::Ref(_, t, rustc_ast::Mutability::Mut)) =
                (&a.mode, *a.layout.ty.kind())
                && iter_type(tcx, t) == Some(Scalar::Iter(IterKind::Pointers))
            {
                params.push(Some(Scalar::CountedIter(16, 0, IterKind::Pointers, true)));
                continue;
            }
            // The by-value tuple and its niche-encoded Option each need
            // a private record. Preserve both tags and the slice count.
            if let Some(t) = record_ty
                && matches!(a.mode, PassMode::Indirect { .. })
                && a.layout.size.bytes() == 24
                && (matches!(t.kind(), ty::Tuple(ts) if ts.len() == 2)
                    || matches!(t.kind(), ty::Adt(d, _) if tcx.is_lang_item(d.did(), rustc_hir::LangItem::Option)))
            {
                let mut fields = vec![];
                if record_fields(tcx, t, 0, 32, &mut fields).is_some() {
                    fields.sort_by_key(|x| x.0);
                    if matches!(
                        fields.as_slice(),
                        [(0, Scalar::IterTag), (8, Scalar::MaybeIter(_, None))]
                    ) {
                        params.push(Some(Scalar::OwnedRecord(intern_record(24, fields))));
                        continue;
                    }
                    if matches!(
                        fields.as_slice(),
                        [
                            (
                                0,
                                Scalar::Ref { mutable: false, .. } | Scalar::Optional(_, false)
                            ),
                            (8, Scalar::RawSlice(_)),
                            (16, Scalar::Int(64, false)),
                        ]
                    ) {
                        params.push(Some(Scalar::OwnedRecord(intern_record(24, fields))));
                        continue;
                    }
                }
            }
            let mut_receiver = matches!((&a.mode,*a.layout.ty.kind()),(PassMode::Direct(_),ty::Ref(_,_,m)) if m.is_mut());
            if let Some(t) = record_ty
                && (matches!(t.kind(),ty::Adt(def,_) if def.is_struct())
                    || matches!(t.kind(), ty::Tuple(_)))
                && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                && (l.size.bytes() == 32
                    || (mut_receiver && l.size.bytes() == 16)
                    || ((24..=4064).contains(&l.size.bytes()) && !plain(tcx, t, 32)))
                && l.size.bytes() % 8 == 0
            {
                let mut fields = vec![];
                if record_fields(tcx, t, 0, 32, &mut fields).is_some() {
                    fields.sort_by_key(|x| x.0);
                    if let ty::Adt(def, _) = *t.kind()
                        && tcx.crate_name(def.did().krate).as_str() == "memchr"
                        && matches!(
                            tcx.item_name(def.did()).as_str(),
                            "FindIter" | "FindRevIter" | "Finder" | "FinderRev"
                        )
                        && matches!(a.mode, PassMode::Direct(_))
                        && fields.iter().any(|(_, s)| matches!(s, Scalar::RawSlice(1)))
                        && fields.iter().all(|(_, s)| {
                            matches!(
                                s,
                                Scalar::Int(..) | Scalar::RawSlice(1) | Scalar::OpaqueField(_)
                            )
                        })
                        && l.size.bytes().next_multiple_of(16)
                            + 16 * fields
                                .iter()
                                .filter(|(_, s)| !matches!(s, Scalar::Int(..)))
                                .count() as u64
                            <= 4080
                    {
                        let idx = intern_record(l.size.bytes() as u32, fields);
                        params.push(Some(if mut_receiver {
                            Scalar::IterGroup(idx, true)
                        } else {
                            Scalar::Typed(idx)
                        }));
                        continue;
                    }
                    // EncodeWide stores a pending UTF-16 unit after the byte
                    // iterator. Map with a zero-sized constructor has the same
                    // fields. A by-value call must advance only its own copy.
                    if l.size.bytes() == 24
                        && fields == Scalar::WIDE_FIELDS
                        && (matches!(a.mode, PassMode::Indirect { .. }) || mut_receiver)
                    {
                        params.push(Some(if mut_receiver {
                            Scalar::WideIter
                        } else {
                            Scalar::OwnedRecord(intern_record(24, fields))
                        }));
                        continue;
                    }
                    // TakeWhile's predicate occupies no storage. Verify its
                    // address separately because record_fields omits ZSTs.
                    if l.size.bytes() == 24
                        && (matches!(a.mode, PassMode::Indirect { .. }) || mut_receiver)
                        && fields == Scalar::FLAGGED_FIELDS
                        && let ty::Adt(def, types) = *t.kind()
                        && let [_, flag, predicate] = def.non_enum_variant().fields.raw.as_slice()
                        && l.fields.offset(1).bytes() == 16
                        && flag.ty(tcx, types) == tcx.types.bool
                        && l.fields.offset(2).bytes() == 17
                        && let p = predicate.ty(tcx, types)
                        && matches!(p.kind(), ty::Closure(..))
                        && zst(p, true) == Some(Scalar::Zst(1, true))
                    {
                        params.push(Some(if mut_receiver {
                            Scalar::FlaggedIter
                        } else {
                            Scalar::OwnedRecord(intern_record(24, fields))
                        }));
                        continue;
                    }
                    // Accept nested adapters only if every byte belongs to
                    // one protected iterator or a full scalar word.
                    let size = l.size.bytes() as u32;
                    if size > 16
                        && (matches!(a.mode, PassMode::Indirect { .. }) || mut_receiver)
                        && let Some(&(at, Scalar::Iter(kind))) = fields
                            .iter()
                            .find(|(_, kind)| matches!(kind, Scalar::Iter(_)))
                        && at % 8 == 0
                        && at + 16 <= size
                        && fields == Scalar::counted_fields(size, at, Scalar::Iter(kind))
                    {
                        params.push(Some(Scalar::CountedIter(size, at, kind, mut_receiver)));
                        continue;
                    }
                    // Two independent iterators plus word-sized adapter state.
                    // Match offsets and kinds, not the source adapter name.
                    if (mut_receiver || matches!(a.mode, PassMode::Indirect { .. })) && size <= 4048
                    {
                        let mut iters = fields.iter().filter_map(|&(at, s)| {
                            if let Scalar::Iter(k) = s {
                                Some((at, k))
                            } else {
                                None
                            }
                        });
                        if let (Some(x), Some(y), None) = (iters.next(), iters.next(), iters.next())
                            && x.0 % 8 == 0
                            && y.0 % 8 == 0
                            && x.0 + 16 <= y.0
                            && y.0 + 16 <= size
                            && fields == Scalar::paired_fields(size, [x, y])
                        {
                            params.push(Some(Scalar::IterPair(size, [x, y], mut_receiver)));
                            continue;
                        }
                    }
                    // Exclusive receivers update adapter state in place. The
                    // nullable cursor still points to shared bytes.
                    // Retain the outer niche and exact scalar offsets, including
                    // trailing padding in Chain, when staging a nested adapter.
                    let nested = matches!(
                        fields.first(),
                        Some((0, Scalar::MaybeIter(IterKind::Plain(1), Some(_))))
                    ) && fields[1..]
                        .iter()
                        .all(|(_, s)| matches!(s, Scalar::Int(..)));
                    if size <= 4048 && (nested || fields == Scalar::iter_group_fields(size)) {
                        params.push(Some(Scalar::IterGroup(
                            intern_record(size, fields),
                            mut_receiver,
                        )));
                        continue;
                    }
                    if !mut_receiver
                        && l.size.bytes() == 32
                        && l.fields.count() == 2
                        && let [
                            (0, Scalar::RawSlice(x)),
                            (8, Scalar::Int(64, false)),
                            (16, Scalar::RawSlice(y)),
                            (24, Scalar::Int(64, false)),
                        ] = fields[..]
                    {
                        params.push(Some(Scalar::SlicePair(x, y)));
                        continue;
                    }
                }
            }
            // PassMode selects the carrier. Match its exact primitive
            // offsets to the live captures, including nested environments.
            if matches!(a.layout.ty.kind(), ty::Closure(..))
                && matches!(a.mode, PassMode::Direct(_) | PassMode::Pair(..))
            {
                use rustc_abi::{BackendRepr, Primitive};
                let captures = captures_of(a.layout.ty)?;
                let repr = match (&a.mode, a.layout.backend_repr) {
                    (PassMode::Direct(_), BackendRepr::Scalar(x)) => vec![(0, x)],
                    (PassMode::Pair(..), BackendRepr::ScalarPair(x, y)) => vec![
                        (0, x),
                        (x.size(&tcx).align_to(y.align(&tcx).abi).bytes(), y),
                    ],
                    _ => return None,
                };
                if let [(0, capture)] = captures.as_slice()
                    && let [(0, x), (8, y)] = repr.as_slice()
                    && matches!(x.primitive(), Primitive::Pointer(_))
                    && matches!(y.primitive(), Primitive::Pointer(_))
                    && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *capture.kind()
                    && matches!(inner.kind(), ty::Dynamic(..))
                    && a.layout.size.bytes() == 16
                {
                    params.extend([Some(Scalar::DynData(false)), Some(Scalar::VTable)]);
                    continue;
                }
                // A single DST reference occupies both physical lanes.
                if let [(0, capture)] = captures.as_slice()
                    && let [(0, x), (8, y)] = repr.as_slice()
                    && matches!(x.primitive(), Primitive::Pointer(_))
                    && matches!(y.primitive(),Primitive::Int(w,false) if w.size().bytes()==8)
                    && let ty::Ref(_, inner, m) = *capture.kind()
                {
                    let l = tcx
                        .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(*capture))
                        .ok()?;
                    if l.size.bytes() != 16 || a.layout.size != l.size {
                        return None;
                    }
                    let lane = if let Some((width, align)) = element_layout(tcx, inner) {
                        Scalar::SliceArg(width, align, m.is_mut())
                    } else {
                        let (header, width) = header_layout(inner)?;
                        if m.is_mut() {
                            Scalar::MutTail(header, width)
                        } else {
                            Scalar::SharedTail(header, width)
                        }
                    };
                    params.push(Some(lane));
                    continue;
                }
                let mut lanes = repr.into_iter();
                for (at, t) in captures {
                    let field = tcx
                        .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                        .ok()?;
                    let parts = match field.backend_repr {
                        BackendRepr::Scalar(x) => vec![(at, x)],
                        BackendRepr::ScalarPair(x, y) if plain(tcx, t, 32) => vec![
                            (at, x),
                            (at + x.size(&tcx).align_to(y.align(&tcx).abi).bytes(), y),
                        ],
                        _ => return None,
                    };
                    for (offset, part) in parts {
                        let (pos, abi) = lanes.next()?;
                        if pos != offset
                            || part.primitive() != abi.primitive()
                            || pos + abi.size(&tcx).bytes() > a.layout.size.bytes()
                        {
                            return None;
                        }
                        let lane = if let Some(word) = numeric(abi) {
                            if !plain(tcx, t, 32) {
                                return None;
                            }
                            word
                        } else if matches!(*t.kind(),ty::Ref(_,inner,rustc_ast::Mutability::Not) if matches!(inner.kind(),ty::RawPtr(..)) && tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner)).ok()?.size.bytes()==8)
                        {
                            Scalar::Opaque
                        } else if matches!(*t.kind(),ty::Ref(_,inner,rustc_ast::Mutability::Not)
                            if matches!(inner.kind(),ty::Adt(d,_) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::PanicLocation)))
                        {
                            Scalar::Opaque
                        } else if let Some(borrow) = scalar_ref(t) {
                            borrow
                        } else if let ty::Ref(_, inner, m) = *t.kind() {
                            if let Some(b) = zst(inner, true)
                                .or_else(|| environment(inner, Some(true)))
                                .or_else(|| {
                                    aggregate_borrow(t).filter(|k| {
                                        matches!(
                                            k,
                                            Scalar::Formatter
                                                | Scalar::Builder(..)
                                                | Scalar::Iterator(_)
                                        )
                                    })
                                })
                                .or_else(|| slice_receiver(inner))
                                .filter(|_| m.is_mut())
                            {
                                b
                            } else {
                                let n = if inflate_state(inner) {
                                    10504
                                } else {
                                    pointee_size(inner)?
                                };
                                if m.is_mut() {
                                    Scalar::MutAggregate(n)
                                } else {
                                    Scalar::Aggregate(n)
                                }
                            }
                        } else {
                            return None;
                        };
                        params.push(Some(lane));
                    }
                }
                if lanes.next().is_some() {
                    return None;
                }
                continue;
            }
            // Each extra &mut layer is a separate cell containing the
            // tagged reference to the next environment, never its bytes.
            if matches!(a.mode, PassMode::Direct(_)) {
                let mut t = a.layout.ty;
                let mut depth = 0;
                while let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *t.kind() {
                    depth += 1;
                    if depth > 32 {
                        return None;
                    }
                    t = inner;
                }
                if depth >= 2 && matches!(t.kind(), ty::Closure(..)) {
                    let mut lane = zst(t, true).or_else(|| environment(t, Some(true)))?;
                    for _ in 1..depth {
                        let layout = (8, vec![(0, lane)]);
                        let mut table = layouts.borrow_mut();
                        let id = table.iter().position(|l| l == &layout).unwrap_or_else(|| {
                            table.push(layout);
                            table.len() - 1
                        });
                        lane = Scalar::Closure(id as u32, Some(true));
                    }
                    params.push(Some(lane));
                    continue;
                }
            }
            // A borrowed environment holding one shared scalar reference
            // points to a cell containing the protected capture.
            if let ty::Ref(_, env, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                && let ty::Closure(_, args) = *env.kind()
                && matches!(a.mode, PassMode::Direct(_))
                && let [capture] = args.as_closure().upvar_tys().as_slice()
                && let Some(Scalar::Ref {
                    bits,
                    mutable: false,
                }) = scalar_ref(*capture)
                && let Ok(layout) =
                    tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(env))
                && layout.size.bytes() == 8
                && layout.fields.offset(0).bytes() == 0
            {
                params.push(Some(Scalar::Nested(bits)));
                continue;
            }
            let capture = match (*a.layout.ty.kind(), &a.mode) {
                (
                    ty::Closure(..),
                    PassMode::Indirect {
                        meta_attrs: None,
                        on_stack: false,
                        ..
                    },
                ) => environment(a.layout.ty, None),
                (ty::Ref(_, t, m), PassMode::Direct(_)) if matches!(t.kind(), ty::Closure(..)) => {
                    environment(t, Some(m.is_mut()))
                }
                _ => None,
            };
            if let Some(lane) = capture {
                params.push(Some(lane));
                continue;
            }
            if let Some(lane) = zst_ref(a) {
                params.push(Some(lane));
                continue;
            }
            // The implicit *mut T in drop glue has the same exclusive
            // access as Drop::drop(&mut self). Classify from the instance,
            // never by the spelling of a symbol or an erased CLIF i64.
            if let ty::InstanceKind::DropGlue(_, Some(t)) = callee.def
                && index == 0
                && args.len() == 1
                && matches!(*a.layout.ty.kind(),ty::RawPtr(inner,m) if m.is_mut() && inner==t)
                && matches!(a.mode, PassMode::Direct(_))
            {
                let borrow = ty::Ty::new_mut_ref(tcx, tcx.lifetimes.re_erased, t);
                let lane = if let Some(z) = zst(t, true) {
                    z
                } else if let Some(s) = scalar_ref(borrow) {
                    s
                } else {
                    Scalar::MutAggregate(pointee_size(t)?)
                };
                params.push(Some(lane));
                continue;
            }
            if let Some((size, mutable)) = nullable(a) {
                params.push(Some(Scalar::Optional(size, mutable)));
                continue;
            }
            if matches!(a.mode, PassMode::Direct(_))
                && matches!(*a.layout.ty.kind(),ty::Ref(_,t,rustc_ast::Mutability::Not) if part_enum(tcx,t))
            {
                params.push(Some(Scalar::Part));
                continue;
            }
            if args.len() == 1 && byte_option(a, true) {
                params.push(Some(Scalar::NullableMutView));
                continue;
            }
            if str_table(a) {
                params.push(Some(Scalar::StrSlots));
                continue;
            }
            // Shared tables use tagged cells, never a plain eight-byte slice.
            if matches!(a.mode, PassMode::Pair(..))
                && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                && let ty::Slice(elem) = *inner.kind()
                && matches!(*elem.kind(), ty::RawPtr(inner,_) if inner.is_unit() || plain(tcx,inner,32))
                && tcx
                    .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(elem))
                    .is_ok_and(|l| l.size.bytes() == 8)
            {
                params.push(Some(Scalar::PtrSlots));
                continue;
            }
            // A by-value NonNull has no static mutability bit. Forward
            // the caller's authority separately from the rustc pointer lane.
            if matches!(a.mode, PassMode::Direct(_))
                && let Some(p) = non_null(a.layout.ty)
                && (thin_size(p).is_some() || zst(p, false).is_some())
            {
                params.push(Some(Scalar::NonNull));
                continue;
            }
            if let Some((header, width, write)) = header_tail(a) {
                params.push(Some(if write {
                    Scalar::MutTail(header, width)
                } else {
                    Scalar::SharedTail(header, width)
                }));
                continue;
            }
            if let Some(((width, align), write)) = wrapped_slice(a) {
                params.push(Some(Scalar::SliceArg(width, align, write)));
                continue;
            }
            if !slice(a.layout.ty)
                && let Some((stride, align)) = slice_layout(a)
            {
                // NonNull::as_ptr spells even shared views *mut. Reading
                // the slice metadata does not require write permission.
                let metadata_only = matches!(a.layout.ty.kind(), ty::RawPtr(..))
                    && args.len() == 1
                    && result.layout.ty == tcx.types.usize
                    && tcx.crate_name(callee.def_id().krate).as_str() == "core"
                    && tcx
                        .opt_item_name(callee.def_id())
                        .is_some_and(|n| n.as_str() == "len");
                let write = mutable_slice(a.layout.ty) && !metadata_only;
                params.push(Some(if matches!(a.layout.ty.kind(), ty::Ref(..)) {
                    Scalar::SliceArg(stride, align, write)
                } else if write {
                    Scalar::MutSlice(stride)
                } else {
                    Scalar::RawSlice(stride)
                }));
                continue;
            }
            // Volatile intrinsics retain their checked width and permission
            // rules. Other raw inputs only transport a protected pair.
            if let ty::RawPtr(inner, mode) = *a.layout.ty.kind() {
                use rustc_span::sym;
                let write = mode == rustc_ast::Mutability::Mut;
                let item = if write {
                    sym::ptr_write_volatile
                } else {
                    sym::ptr_read_volatile
                };
                if !tcx.is_diagnostic_item(item, callee.def_id()) {
                    if !matches!(a.mode, PassMode::Direct(_)) || a.layout.size.bytes() != 8 {
                        return None;
                    }
                    // core::ptr::align_offset observes only the address residue.
                    // An empty slice may supply a one-past pointer here.
                    let id = callee.def_id();
                    if index == 0
                        && !write
                        && inner == tcx.types.u8
                        && matches!(args,[_,a] if a.layout.ty == tcx.types.usize)
                        && result.layout.ty == tcx.types.usize
                        && tcx.crate_name(id.krate).as_str() == "core"
                        && tcx
                            .opt_item_name(id)
                            .is_some_and(|n| n.as_str() == "align_offset")
                        && tcx
                            .opt_item_name(tcx.parent(id))
                            .is_some_and(|n| n.as_str() == "ptr")
                    {
                        params.push(Some(Scalar::Thin(0, false)));
                        continue;
                    }
                    if !write
                        && wake_type(inner, "RawWakerVTable")
                        && tcx.is_diagnostic_item(rustc_span::sym::const_ptr_cast, callee.def_id())
                        && matches!(*result.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Not) if t.is_unit())
                    {
                        params.push(Some(Scalar::Thin(0, false)));
                        continue;
                    }
                    // Erasing a data pointer to () does not erase the
                    // permission needed to rebuild a mutable thin pointer.
                    let rebuild = matches!(*result.layout.ty.kind(),ty::RawPtr(_,m) if m.is_mut())
                        && matches!(args,[_,z] if z.layout.ty.is_unit() && matches!(z.mode,PassMode::Ignore));
                    params.push(Some(Scalar::Thin(
                        thin_size(inner).or_else(|| {
                            (args.len() == 1
                                && !write
                                && tcx.crate_name(callee.def_id().krate).as_str() == "core"
                                && tcx
                                    .opt_item_name(callee.def_id())
                                    .is_some_and(|n| n.as_str() == "metadata")
                                && result.layout.ty.is_unit())
                            .then_some(0)
                        })?,
                        write && (!inner.is_unit() || mutable_slice(result.layout.ty) || rebuild),
                    )));
                    continue;
                }
                if index != 0
                    || !matches!(a.mode, PassMode::Direct(_))
                    || !matches!(inner.kind(), ty::Int(_) | ty::Uint(_) | ty::Float(_))
                {
                    return None;
                }
                let bits = tcx
                    .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
                    .ok()?
                    .size
                    .bits() as u32;
                if !matches!(bits, 8 | 16 | 32 | 64) {
                    return None;
                }
                params.push(Some(Scalar::Ref {
                    bits,
                    mutable: write,
                }));
                continue;
            }
            if matches!(a.mode, PassMode::Ignore) && a.layout.is_zst() {
                continue;
            }
            if let ty::Adt(def, types) = *a.layout.ty.kind()
                && tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option)
                && matches!(types.type_at(0).kind(),ty::Adt(inner,_) if tcx.is_lang_item(inner.did(),rustc_hir::LangItem::FormatArguments))
            {
                // Only the null-template niche leaves the vector word inactive.
                use rustc_abi::{
                    BackendRepr, Primitive, Scalar as AbiScalar, TagEncoding, Variants,
                };
                let Variants::Multiple {
                    tag_field,
                    tag_encoding:
                        TagEncoding::Niche {
                            niche_start: 0,
                            untagged_variant,
                            niche_variants,
                        },
                    variants,
                    ..
                } = &a.layout.variants
                else {
                    return None;
                };
                if tag_field.as_u32() != 0
                    || !matches!(a.mode, PassMode::Pair(..))
                    || a.layout.size.bytes() != 16
                    || a.layout.fields.offset(0).bytes() != 0
                    || variants.len() != 2
                    || untagged_variant.as_u32() != 1
                    || niche_variants.start().as_u32() != 0
                    || niche_variants.end().as_u32() != 0
                    || !matches!(a.layout.backend_repr, BackendRepr::ScalarPair(tag, AbiScalar::Union {value:Primitive::Pointer(_)}) if matches!(tag.primitive(),Primitive::Pointer(_)))
                {
                    return None;
                }
                params.extend([Some(Scalar::Template(true)), Some(Scalar::Tail)]);
            } else if formatted(a) {
                params.extend([Some(Scalar::Template(false)), Some(Scalar::Tail)]);
            } else if slice(a.layout.ty) {
                params.push(None);
            } else if let Some(word) = reference(a).or_else(|| aggregate_ref(a)) {
                params.push(Some(word));
            } else if matches!(a.mode, PassMode::Direct(_))
                && (matches!(*a.layout.ty.kind(),ty::Ref(_,t,rustc_ast::Mutability::Not) if opaque_object(t) && !matches!(t.kind(),ty::Ref(_,_,rustc_ast::Mutability::Mut)))
                    || non_null(a.layout.ty).is_some_and(opaque_object))
            {
                let t = match *a.layout.ty.kind() {
                    ty::Ref(_, t, _) => t,
                    _ => non_null(a.layout.ty)?,
                };
                params.push(Some(typed_record(t).unwrap_or(Scalar::Opaque)));
            } else if let Some(Scalar::Int(bits, false)) = cast_word(a) {
                // Keep the pointer-free cast proof even for power-of-two
                // carriers. A plain integer of this width has no such proof.
                params.push(Some(Scalar::Packed(bits)));
            } else {
                match transport(a)? {
                    Transport::Registers(lanes) => params.extend(lanes.into_iter().map(Some)),
                    Transport::Memory(size) => params.push(Some(Scalar::Owned(size))),
                }
            }
        }
        Some(params)
    };
    use anka_vcode_probe::Returns;
    // Rust offsets describe the logical object. Record shared references
    // separately so a copy can move their tagged pairs without reading
    // padding or treating a capability as an integer.
    fn record_fields<'tcx>(
        tcx: ty::TyCtxt<'tcx>,
        t: ty::Ty<'tcx>,
        base: u32,
        depth: u32,
        out: &mut Vec<(u32, Scalar)>,
    ) -> Option<()> {
        if depth == 0 {
            return None;
        }
        let env = ty::TypingEnv::fully_monomorphized();
        let t = tcx.try_normalize_erasing_regions(env, t).ok()?;
        let layout = tcx.layout_of(env.as_query_input(t)).ok()?;
        let n = layout.size.bytes() as u32;
        if n == 0 {
            return Some(());
        }
        if base > 0
            && let ty::Adt(def, _) = *t.kind()
            && def.is_struct()
            && tcx.crate_name(def.did().krate).as_str() == "memchr"
            && tcx.item_name(def.did()).as_str() == "Searcher"
            && n >= 8
            && n <= 4080
        {
            out.push((base, Scalar::OpaqueField(n)));
            return Some(());
        }
        // memchr stores the original, front and exclusive end pointers.
        // Match the complete layout, including the zero-sized lifetime marker.
        if n == 24
            && let ty::Adt(def, args) = *t.kind()
            && def.is_struct()
            && tcx.crate_name(def.did().krate).as_str() == "memchr"
            && tcx.item_name(def.did()).as_str() == "Iter"
        {
            let mut offsets = vec![];
            for (i, field) in def.non_enum_variant().fields.iter().enumerate() {
                let ty = field.ty(tcx, args);
                if tcx.layout_of(env.as_query_input(ty)).ok()?.size.bytes() == 0 {
                    continue;
                }
                if !matches!(*ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Not) if t==tcx.types.u8)
                {
                    return None;
                }
                offsets.push(layout.fields.offset(i).bytes() as u32);
            }
            offsets.sort_unstable();
            if offsets == [0, 8, 16] {
                out.extend(
                    offsets
                        .into_iter()
                        .map(|off| (base + off, Scalar::Thin(1, false))),
                );
                return Some(());
            }
        }
        if n == 16
            && let Some(kind) = iter_type(tcx, t)
        {
            out.push((base, kind));
            return Some(());
        }
        if let ty::Adt(def, args) = *t.kind()
            && def.is_enum()
        {
            if plain(tcx, t, 32) {
                // Pointer-free enum state is opaque, including inactive payload bytes.
                let unit = if n % 4 == 0 && base % 4 == 0 { 4 } else { 1 };
                for i in (0..n).step_by(unit as usize) {
                    out.push((base + i, Scalar::Int(unit * 8, false)));
                }
                return Some(());
            }
            if !tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option) {
                return None;
            }
            // Option<Fuse<I>> cannot reuse the inner null niche.
            if n == 24
                && base == 0
                && let rustc_abi::Variants::Multiple {
                    tag,
                    tag_field,
                    tag_encoding: rustc_abi::TagEncoding::Direct,
                    variants,
                } = &layout.variants
                && matches!(
                    tag.primitive(),
                    rustc_abi::Primitive::Int(rustc_abi::Integer::I64, false)
                )
                && layout.fields.offset((*tag_field).into()).bytes() == 0
                && variants.iter().nth(1)?.fields.offset(0).bytes() == 8
                && let Some(inner @ Scalar::MaybeIter(_, None)) = iter_type(tcx, args.type_at(0))
            {
                out.extend([(0, Scalar::IterTag), (8, inner)]);
                return Some(());
            }
            let rustc_abi::Variants::Multiple {
                tag,
                tag_field,
                tag_encoding:
                    rustc_abi::TagEncoding::Niche {
                        untagged_variant,
                        niche_start,
                        ..
                    },
                variants,
                ..
            } = &layout.variants
            else {
                return None;
            };
            if untagged_variant.as_u32() != 1
                || variants.iter().nth(1)?.fields.offset(0).bytes() != 0
            {
                return None;
            }
            let offset = layout.fields.offset((*tag_field).into()).bytes() as u32;
            let start = out.len();
            record_fields(tcx, args.type_at(0), base, depth - 1, out)?;
            let fields = &mut out[start..];
            fields.sort_by_key(|f| f.0);
            // An inner null niche and an outer integer niche are independent.
            // Never treat an inactive payload as a live cursor.
            match tag.primitive() {
                rustc_abi::Primitive::Pointer(_)
                    if n == 24
                        && base == 0
                        && offset == 0
                        && *niche_start == 0
                        && matches!(args.type_at(0).kind(), ty::Tuple(ts) if ts.len()==2) =>
                {
                    // Option<(&[u8], i16)> shares the first slice's null
                    // niche. The exponent is inactive when the pointer is null.
                    if let ty::Tuple(ts) = *args.type_at(0).kind()
                        && ts[1] == tcx.types.i16
                        && matches!(*ts[0].kind(),ty::Ref(_,t,rustc_ast::Mutability::Not) if matches!(*t.kind(),ty::Slice(e) if e==tcx.types.u8))
                        && fields
                            == [
                                (0, Scalar::RawSlice(1)),
                                (8, Scalar::Int(64, false)),
                                (16, Scalar::Int(16, false)),
                            ]
                    {
                        fields[0].1 = Scalar::MaybeSlice(1);
                        return Some(());
                    }
                    let [
                        (
                            0,
                            Scalar::Ref {
                                bits,
                                mutable: false,
                            },
                        ),
                        (8, Scalar::RawSlice(_)),
                        (16, Scalar::Int(64, false)),
                    ] = fields[..]
                    else {
                        return None;
                    };
                    fields[0].1 = Scalar::Optional(bits / 8, false);
                }
                rustc_abi::Primitive::Pointer(_)
                    if n == 32 && base == 0 && offset == 0 && *niche_start == 0 =>
                {
                    let [
                        (0, Scalar::RawSlice(x)),
                        (8, Scalar::Int(64, false)),
                        (16, Scalar::RawSlice(_)),
                        (24, Scalar::Int(64, false)),
                    ] = fields[..]
                    else {
                        return None;
                    };
                    fields[0].1 = Scalar::MaybeSlice(x);
                }
                rustc_abi::Primitive::Pointer(_)
                    if n == 16
                        && offset == 0
                        && *niche_start == 0
                        && fields == [(base, Scalar::Iter(IterKind::Plain(1)))] =>
                {
                    fields[0].1 = Scalar::MaybeIter(IterKind::Plain(1), None);
                }
                rustc_abi::Primitive::Int(rustc_abi::Integer::I32, false)
                    if fields.first()
                        == Some(&(base, Scalar::MaybeIter(IterKind::Plain(1), None)))
                        && offset >= 16
                        && fields[1..]
                            .iter()
                            .all(|(_, s)| matches!(s, Scalar::Int(..)))
                        && fields.contains(&(base + offset, Scalar::Int(32, false))) =>
                {
                    fields[0].1 = Scalar::MaybeIter(
                        IterKind::Plain(1),
                        Some((offset, i16::try_from(*niche_start).ok()?)),
                    );
                }
                _ => return None,
            }
            return Some(());
        }
        let mut child = |i, ty| {
            record_fields(
                tcx,
                ty,
                base + layout.fields.offset(i).bytes() as u32,
                depth - 1,
                out,
            )
        };
        match *t.kind() {
            ty::Adt(def, args) if def.is_struct() => {
                for (i, field) in def.non_enum_variant().fields.iter().enumerate() {
                    child(i, field.ty(tcx, args))?;
                }
            }
            ty::Tuple(fields) => {
                for (i, field) in fields.iter().enumerate() {
                    child(i, field)?;
                }
            }
            ty::Array(elem, _) => {
                for i in 0..layout.fields.count() {
                    child(i, elem)?;
                }
            }
            ty::Ref(_, inner, m) => {
                let bytes = |t| {
                    u32::try_from(tcx.layout_of(env.as_query_input(t)).ok()?.size.bytes())
                        .ok()
                        .filter(|&n| n > 0 && n <= 4080)
                };
                if n == 16 {
                    let stride = match *slice_tail(tcx, inner)?.kind() {
                        ty::Str => 1,
                        ty::Slice(elem) if plain(tcx, elem, 32) => bytes(elem)?,
                        _ => return None,
                    };
                    out.push((
                        base,
                        if m.is_mut() {
                            Scalar::MutSlice(stride)
                        } else {
                            Scalar::RawSlice(stride)
                        },
                    ));
                    out.push((base + 8, Scalar::Int(64, false)));
                } else if m.is_mut()
                    && n == 8
                    && matches!(inner.kind(),ty::Adt(def,_) if tcx.is_diagnostic_item(rustc_span::sym::Formatter,def.did()))
                {
                    out.push((base, Scalar::Formatter));
                } else if !m.is_mut() && n == 8 && plain(tcx, inner, 32) {
                    out.push((
                        base,
                        Scalar::Ref {
                            bits: bytes(inner)? * 8,
                            mutable: false,
                        },
                    ));
                } else {
                    return None;
                }
            }
            _ if matches!(n, 1 | 2 | 4 | 8 | 16)
                && plain(tcx, t, 32)
                && matches!(layout.backend_repr, rustc_abi::BackendRepr::Scalar(_)) =>
            {
                out.push((base, Scalar::Int(n * 8, false)))
            }
            _ => return None,
        }
        Some(())
    }
    // Bound<&T> has no diagnostic item. Recognize its ABI structurally:
    // two shared-reference variants followed by a fieldless variant.
    let bound = |a: &Arg<'tcx>| {
        use rustc_abi::{BackendRepr, Primitive, TagEncoding, Variants};
        let ty::Adt(def, args) = *a.layout.ty.kind() else {
            return None;
        };
        let BackendRepr::ScalarPair(tag, payload) = a.layout.backend_repr else {
            return None;
        };
        let Variants::Multiple {
            tag_encoding: TagEncoding::Direct,
            variants,
            ..
        } = &a.layout.variants
        else {
            return None;
        };
        if !matches!(a.mode, PassMode::Pair(..))
            || !def.is_enum()
            || variants.len() != 3
            || a.layout.size.bytes() != 16
            || !matches!(tag.primitive(),Primitive::Int(i,false) if i.size().bytes()==8)
            || !matches!(payload.primitive(), Primitive::Pointer(_))
        {
            return None;
        }
        let mut reference = None;
        for (i, var) in def.variants().iter_enumerated() {
            if def.discriminant_for_variant(tcx, i).val != i.as_u32() as u128 {
                return None;
            }
            if i.as_u32() == 2 {
                if !var.fields.is_empty() {
                    return None;
                }
            } else {
                if var.fields.len() != 1 || variants[i].fields.offset(0).bytes() != 8 {
                    return None;
                }
                let t = var.fields.iter().next()?.ty(tcx, args);
                if reference.replace(t).is_some_and(|old| old != t) {
                    return None;
                }
            }
        }
        let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *reference?.kind() else {
            return None;
        };
        pointee_size(inner)
    };
    let panic_location = |t: ty::Ty<'tcx>| {
        matches!(t.kind(),ty::Ref(_,inner,rustc_ast::Mutability::Not)
        if matches!(inner.kind(),ty::Adt(d,_) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::PanicLocation)))
    };
    let panic_info = |t: ty::Ty<'tcx>| {
        use rustc_hir::LangItem;
        let ty::Adt(d, g) = *t.kind() else {
            return None;
        };
        if !tcx.is_lang_item(d.did(), LangItem::PanicInfo) {
            return None;
        }
        let l = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
            .ok()?;
        let types = d
            .non_enum_variant()
            .fields
            .iter()
            .map(|f| f.ty(tcx, g))
            .collect::<Vec<_>>();
        let [msg, loc, can, back] = types.as_slice() else {
            return None;
        };
        (l.size.bytes()==24 && l.fields.count()==4
            && matches!(msg.kind(),ty::Ref(_,m,rustc_ast::Mutability::Not) if matches!(m.kind(),ty::Adt(def,_) if tcx.is_lang_item(def.did(),LangItem::FormatArguments)))
            && panic_location(*loc) && *can==tcx.types.bool && *back==tcx.types.bool
            && (0..4).map(|i|l.fields.offset(i).bytes()).eq([0,8,16,17])).then_some(())
    };
    // Use the same field contract for indirect results, owned arguments
    // and borrowed inputs. Flattening both arms loses the active tag.
    let byte_result = |layout: rustc_middle::ty::layout::TyAndLayout<'tcx>| {
        // Direct-tag Result with a byte view in Ok and pointer-free Err.
        // Both payloads overlay the same two logical words.
        if let ty::Adt(def, args) = *layout.ty.kind()
            && tcx.is_diagnostic_item(rustc_span::sym::Result, def.did())
            && layout.size.bytes() == 24
            && let rustc_abi::Variants::Multiple {
                tag,
                tag_field,
                tag_encoding: rustc_abi::TagEncoding::Direct,
                variants,
            } = &layout.variants
            && matches!(
                tag.primitive(),
                rustc_abi::Primitive::Int(rustc_abi::Integer::I64, false)
            )
            && layout.fields.offset((*tag_field).into()).bytes() == 0
            && variants.iter().all(|v| v.fields.offset(0).bytes() == 8)
            && let ty::Ref(_, inner, m) = *args.type_at(0).kind()
            // Transparent byte DSTs, including CStr's [c_char], retain the
            // original byte count (including the terminating nul).
            && slice_tail(tcx,inner).is_some_and(|tail| tail==tcx.types.str_
                 || matches!(*tail.kind(),ty::Slice(e) if e==tcx.types.u8 || e==tcx.types.i8))
            && plain(tcx, args.type_at(1), 32)
            && tcx
                .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(args.type_at(1)))
                .ok()?
                .size
                .bytes()
                == 16
        {
            Some((
                24,
                vec![
                    (0, Scalar::Int(64, false)),
                    (8, Scalar::ResultView(m.is_mut())),
                    (16, Scalar::Int(64, false)),
                ],
            ))
        } else {
            None
        }
    };
    let results = |item: ty::Instance<'tcx>, args: &[Arg<'tcx>], a: &Arg<'tcx>| {
        // A Result with the same raw pointer in both variants has an
        // always-live pointer lane. Carry its tag separately in R2.
        if matches!(a.mode, PassMode::Pair(..))
            && a.layout.size.bytes() == 16
            && let ty::Adt(def, g) = *a.layout.ty.kind()
            && tcx.is_diagnostic_item(rustc_span::sym::Result, def.did())
            && g.type_at(0) == g.type_at(1)
            && let ty::RawPtr(t, rustc_ast::Mutability::Mut) = *g.type_at(0).kind()
            && args.first().is_some_and(|arg| {
                pointer_helper(item, arg).is_some()
                    || atomic_cell(arg.layout.ty).is_some_and(|(_, p)| p == Some(t))
            })
        {
            return Some(Returns::Scalars(vec![
                Scalar::Int(64, false),
                Scalar::Thin(thin_size(t).unwrap_or(0), true),
            ]));
        }
        if (word_arc(a.layout.ty)
            || word_weak(a.layout.ty)
            || opt_inner(a.layout.ty).is_some_and(word_arc))
            && matches!(a.mode, PassMode::Direct(_))
            && a.layout.size.bytes() == 8
        {
            return Some(Returns::Thin(8));
        }
        if let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
            && builder(inner).is_some()
            && args.first().is_some_and(|arg| arg.layout.ty == a.layout.ty)
            && matches!(a.mode, PassMode::Direct(_))
        {
            return Some(Returns::Reborrow(vec![0]));
        }
        if args.is_empty()
            && item.def.requires_caller_location(tcx)
            && panic_location(a.layout.ty)
            && matches!(a.mode, PassMode::Direct(_))
            && a.layout.size.bytes() == 8
        {
            return Some(Returns::CallerLocation);
        }
        if matches!(args,[source] if format_ref(source)) {
            if format_ref(a) {
                return Some(Returns::FormatRef(false));
            }
            if non_null(a.layout.ty).is_some_and(|t| t.is_unit())
                && matches!(a.mode, PassMode::Direct(_))
                && a.layout.size.bytes() == 8
            {
                return Some(Returns::FormatRef(true));
            }
        }
        if let Some((tag, n, write)) = tagged_raw(a) {
            return Some(Returns::TaggedRaw(tag, n, write));
        }
        if str_table(a) {
            return Some(Returns::StrSlots);
        }
        if str_slot(a) {
            return Some(Returns::StrSlot);
        }
        if let Some(z) = zst_ref(a) {
            return Some(Returns::Scalars(vec![z]));
        }
        if let Some(write) = dynamic_ref(a) {
            return Some(Returns::TraitObject(write));
        }
        if matches!(
            a.mode,
            PassMode::Indirect {
                meta_attrs: None,
                on_stack: false,
                ..
            }
        ) && builder(a.layout.ty).is_some()
        {
            let mut fields = vec![];
            record_fields(tcx, a.layout.ty, 0, 32, &mut fields)?;
            fields.sort_by_key(|f| f.0);
            return Some(Returns::Record(a.layout.size.bytes() as u32, fields));
        }
        if let Some(adapter) = direct_iter(a) {
            return match adapter {
                Scalar::Iter(kind) => Some(Returns::Iter(kind)),
                Scalar::MaybeIter(kind, None) => Some(Returns::MaybeIter(kind)),
                _ => None,
            };
        }
        if matches!(
            a.mode,
            PassMode::Indirect {
                meta_attrs: None,
                on_stack: false,
                ..
            }
        ) && matches!(a.layout.size.bytes(), 24 | 32)
            && matches!(a.layout.ty.kind(),ty::Adt(d,_) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::Option))
        {
            let mut fields = vec![];
            if record_fields(tcx, a.layout.ty, 0, 32, &mut fields).is_some()
                && matches!(
                    fields.first(),
                    Some((
                        0,
                        Scalar::IterTag | Scalar::MaybeSlice(_) | Scalar::Optional(_, false)
                    ))
                )
            {
                return Some(Returns::Record(a.layout.size.bytes() as u32, fields));
            }
        }
        if let Some((header, width, write)) = header_tail(a) {
            return Some(Returns::Tail(header, width, write));
        }
        if let Some(((width, align), write)) = wrapped_slice(a) {
            return Some(Returns::Slice(width, write, Some(align)));
        }
        let t = a.layout.ty;
        if let ty::Adt(def, args) = *t.kind()
            && tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option)
        {
            let erased = |p: ty::Ty<'tcx>| matches!(*p.kind(),ty::RawPtr(z,rustc_ast::Mutability::Not) if z.is_unit());
            match *args.type_at(0).kind() {
                ty::Ref(_, p, rustc_ast::Mutability::Not)
                    if erased(p)
                        && matches!(a.mode, PassMode::Direct(_))
                        && a.layout.size.bytes() == 8 =>
                {
                    // Width zero denotes an opaque tagged cell, never scalar bytes.
                    return Some(Returns::Optional(0, false));
                }
                _ => {}
            }
        }
        // An erased raw pointer has no null niche. The explicit option
        // tag controls access to both payload words and the separate tag cell.
        if let ty::Adt(def, args) = *t.kind()
            && tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option)
            && matches!(
                a.mode,
                PassMode::Indirect {
                    meta_attrs: None,
                    on_stack: false,
                    ..
                }
            )
            && a.layout.size.bytes() == 24
            && let rustc_abi::Variants::Multiple {
                tag,
                tag_field,
                tag_encoding: rustc_abi::TagEncoding::Direct,
                variants,
            } = &a.layout.variants
            && matches!(
                tag.primitive(),
                rustc_abi::Primitive::Int(rustc_abi::Integer::I64, false)
            )
            && a.layout.fields.offset((*tag_field).into()).bytes() == 0
            && variants.iter().nth(1)?.fields.offset(0).bytes() == 8
            && let ty::Tuple(ts) = *args.type_at(0).kind()
            && ts.len() == 2
            && ts[0] == tcx.types.usize
            && matches!(*ts[1].kind(),ty::RawPtr(p,rustc_ast::Mutability::Not) if p.is_unit())
            && let Ok(pair) =
                tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(args.type_at(0)))
            && pair.fields.offset(0).bytes() == 0
            && pair.fields.offset(1).bytes() == 8
        {
            return Some(Returns::Record(
                24,
                vec![
                    (0, Scalar::Int(64, false)),
                    (8, Scalar::Int(64, false)),
                    (16, Scalar::OptionPtr),
                ],
            ));
        }
        // Both shared and mutable indexed borrows use the reference word as its null niche.
        // Its index is inactive on None, and zero is a valid Some index.
        if let ty::Adt(def, args) = *t.kind()
            && tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option)
            && matches!(a.mode, PassMode::Pair(..))
            && a.layout.size.bytes() == 16
            && let rustc_abi::Variants::Multiple {
                tag_field,
                tag_encoding: rustc_abi::TagEncoding::Niche { niche_start: 0, .. },
                ..
            } = &a.layout.variants
            && a.layout.fields.offset((*tag_field).into()).bytes() == 8
            && let ty::Tuple(ts) = *args.type_at(0).kind()
            && ts.len() == 2
            && ts[0] == tcx.types.usize
            && let ty::Ref(_, inner, permission) = *ts[1].kind()
            && let Ok(pair) =
                tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(args.type_at(0)))
            && pair.fields.offset(0).bytes() == 0
            && pair.fields.offset(1).bytes() == 8
        {
            return Some(Returns::IndexedRef(
                pointee_size(inner)?,
                permission.is_mut(),
            ));
        }
        // A nullable borrow pair uses the first pointer as the only niche.
        if let ty::Adt(def, args) = *t.kind()
            && tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option)
            && matches!(a.mode, PassMode::Pair(..))
            && a.layout.size.bytes() == 16
            && let rustc_abi::Variants::Multiple {
                tag_field,
                tag_encoding: rustc_abi::TagEncoding::Niche { niche_start: 0, .. },
                ..
            } = &a.layout.variants
            && a.layout.fields.offset((*tag_field).into()).bytes() == 0
            && let ty::Tuple(ts) = *args.type_at(0).kind()
            && ts.len() == 2
        {
            if ts
                .iter()
                .all(|t| matches!(*t.kind(),ty::Ref(_,e,m) if !m.is_mut() && descriptor(e)))
            {
                let first_str = matches!(*ts[0].kind(), ty::Ref(_, inner, _) if matches!(*inner.kind(), ty::Ref(_, s, _) if s.is_str()));
                return Some(Returns::BorrowPair {
                    first: 0,
                    second: 0,
                    write: false,
                    second_write: false,
                    first_str,
                });
            }
            if let Some(Scalar::Ref {
                bits: x,
                mutable: write,
            }) = scalar_ref(ts[0])
                && let Some(Scalar::Ref {
                    bits: y,
                    mutable: second_write,
                }) = scalar_ref(ts[1])
            {
                return Some(Returns::BorrowPair {
                    first: x / 8,
                    second: y / 8,
                    write,
                    second_write,
                    first_str: false,
                });
            }
        }
        if byte_option(a, true) {
            return Some(Returns::NullableView(true, 1));
        }
        // None and a zero-sized error use the null data pointer niche of a
        // shared view. Keep the element stride separate from the byte bound.
        if let ty::Adt(def, args) = *t.kind()
            && (tcx.is_diagnostic_item(rustc_span::sym::Result, def.did())
                || tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option))
            && matches!(a.mode, PassMode::Pair(..))
            && a.layout.size.bytes() == 16
            && let rustc_abi::Variants::Multiple {
                tag_field,
                tag_encoding:
                    rustc_abi::TagEncoding::Niche {
                        niche_start: 0,
                        untagged_variant,
                        ..
                    },
                ..
            } = &a.layout.variants
            && untagged_variant.as_u32()
                == u32::from(tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option))
            && a.layout.fields.offset((*tag_field).into()).bytes() == 0
            && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *args.type_at(0).kind()
            && let Some(tail) = slice_tail(tcx, inner)
            && (tail == tcx.types.str_
                || matches!(*tail.kind(),ty::Slice(e) if byte_cell(e) || e == tcx.types.u8 || e == tcx.types.i8 || (e == tcx.types.usize && tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option))))
            && (tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option)
                || tcx
                    .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(args.type_at(1)))
                    .ok()?
                    .is_zst())
        {
            let (width, _) = element_layout(tcx, tail)?;
            return Some(Returns::NullableView(cell_view(args.type_at(0)), width));
        }
        if matches!(
            a.mode,
            PassMode::Indirect {
                meta_attrs: None,
                on_stack: false,
                ..
            }
        ) && let Some((size, fields)) = byte_result(a.layout)
        {
            return Some(Returns::Record(size, fields));
        }
        if argument(t)
            && a.layout.size.bytes() == 16
            && matches!(
                a.mode,
                PassMode::Indirect {
                    meta_attrs: None,
                    on_stack: false,
                    ..
                }
            )
        {
            return Some(Returns::Argument);
        }
        if let Some(n) = bound(a) {
            return Some(Returns::Bound(n));
        }
        if formatted(a) {
            return Some(Returns::Format);
        }
        if matches!(a.mode, PassMode::Direct(_)) && a.layout.size.bytes() == 8 {
            if let ty::Ref(_, inner, permission) = *t.kind()
                && matches!(inner.kind(), ty::Array(..))
            {
                return Some(Returns::ArrayRef(pointee_size(inner)?, permission.is_mut()));
            }
            if reference(a).is_none()
                && let Some(kind) = aggregate_ref(a)
            {
                match kind {
                    Scalar::Aggregate(bytes) => return Some(Returns::ArrayRef(bytes, false)),
                    Scalar::MutAggregate(bytes) => return Some(Returns::ArrayRef(bytes, true)),
                    _ => {}
                }
            }
            if let ty::RawPtr(inner, mode) = *t.kind() {
                // Keep a byte view's logical extent even though CLIF returns
                // only one pointer. A zero-length view can still yield a cursor.
                if mode.is_mut()
                    && inner == tcx.types.u8
                    && args.iter().any(|arg| {
                        mutable_slice(arg.layout.ty) && matches!(slice_layout(arg), Some((1, _)))
                    })
                {
                    return Some(Returns::ByteCursor(true));
                }
                // Slice entry already checked count * stride. Preserve
                // that byte limit across the otherwise thin projection.
                if let [source] = args
                    && let ty::Ref(_, text, permission) = *source.layout.ty.kind()
                    && mode == permission
                    && ((text.is_str() && inner == tcx.types.u8)
                        || matches!(*text.kind(),ty::Slice(elem) if elem == inner))
                    && slice_layout(source).is_some()
                    && matches!(source.mode, PassMode::Pair(..))
                    && rustc_hir::find_attr!(
                        tcx.get_all_attrs(item.def_id()),
                        rustc_hir::attrs::AttributeKind::AsPtr(_)
                    )
                {
                    return Some(Returns::ByteCursor(mode.is_mut()));
                }
                let width = thin_size(inner)?;
                if let [source, count] = args
                    && source.layout.ty == t
                    && width != 0
                    && (count.layout.ty == tcx.types.usize || count.layout.ty == tcx.types.isize)
                    && matches!(source.mode, PassMode::Direct(_))
                    && matches!(count.mode, PassMode::Direct(_))
                {
                    return Some(Returns::RawStep(width, mode.is_mut()));
                }
                // Thin with_metadata_of: the second pointer supplies the
                // result type. Only the first can supply data authority.
                if let [source, meta] = args
                    && matches!(source.mode, PassMode::Direct(_))
                    && matches!(meta.mode, PassMode::Direct(_))
                    && let ty::RawPtr(from, permission) = *source.layout.ty.kind()
                    && let ty::RawPtr(to, other) = *meta.layout.ty.kind()
                    && !other.is_mut()
                    && to == inner
                    && permission == mode
                    && thin_size(from).is_some_and(|n| n != 0 || !mode.is_mut())
                {
                    return Some(Returns::WithMetadata(width, mode.is_mut()));
                }
                // from_raw_parts for a sized pointee has unit metadata.
                // The only CLIF operand is the erased data pointer.
                if let [source, meta] = args
                    && meta.layout.ty.is_unit()
                    && matches!(meta.mode, PassMode::Ignore)
                    && matches!(source.mode, PassMode::Direct(_))
                    && let ty::RawPtr(from, permission) = *source.layout.ty.kind()
                    && mode == permission
                    && thin_size(from).is_some()
                {
                    return Some(Returns::ThinCast(width, mode.is_mut()));
                }
                // A typed raw cast transports an unchanged cursor. It is
                // not a load of an element of either type.
                if let [source] = args
                    && let ty::RawPtr(from, permission) = *source.layout.ty.kind()
                    && matches!(source.mode, PassMode::Direct(_))
                    && let Some(old) = thin_size(from)
                    && old != 0
                    && width != 0
                    && (old != width
                        || tcx.is_diagnostic_item(rustc_span::sym::ptr_cast, item.def_id())
                        || tcx.is_diagnostic_item(rustc_span::sym::const_ptr_cast, item.def_id()))
                {
                    return Some(Returns::ThinCast(
                        width,
                        mode.is_mut() && permission.is_mut(),
                    ));
                }
                // These shapes carry one borrow source. The definition must
                // also prove that the returned pair comes from that input.
                if width != 0 {
                    match args {
                        [index, slice]
                            if index.layout.ty == tcx.types.usize
                                && matches!(*slice.layout.ty.kind(), ty::RawPtr(t,m)
                                if mode == m && matches!(*t.kind(),ty::Slice(e) if e == inner))
                                && slice_layout(slice).is_some_and(|(n, _)| n == width) =>
                        {
                            return Some(Returns::Projection(width, mode.is_mut(), 1));
                        }
                        [arg]
                            if matches!(*arg.layout.ty.kind(),ty::Ref(_, t,m)
                            if mode == m && matches!(*t.kind(),ty::Adt(def,g)
                                if tcx.is_lang_item(def.did(),rustc_hir::LangItem::MaybeUninit)
                                && g.type_at(0)==inner)) =>
                        {
                            return Some(Returns::Projection(width, mode.is_mut(), 0));
                        }
                        _ => {}
                    }
                }
                return Some(Returns::Thin(width));
            }
            if let Some((size, mutable)) = nullable(a) {
                return Some(Returns::Optional(size, mutable));
            }
        }
        if matches!(
            a.mode,
            PassMode::Indirect {
                meta_attrs: None,
                on_stack: false,
                ..
            }
        ) && let Some((size, fields)) = optional_group(t)
        {
            return Some(Returns::Record(size, fields));
        }
        if matches!(
            a.mode,
            PassMode::Indirect {
                meta_attrs: None,
                on_stack: false,
                ..
            }
        ) && (1..=4080).contains(&a.layout.size.bytes())
            && !plain(tcx, t, 32)
            && (matches!(t.kind(), ty::Tuple(_))
                || matches!(t.kind(),ty::Adt(def,_) if def.is_struct()))
        {
            let mut fields = Vec::new();
            record_fields(tcx, t, 0, 32, &mut fields)?;
            fields.sort_by_key(|f| f.0);
            if fields.iter().any(|(_, s)| {
                matches!(
                    s,
                    Scalar::Thin(1, false)
                        | Scalar::Ref { .. }
                        | Scalar::RawSlice(_)
                        | Scalar::SharedTail(..)
                        | Scalar::MutTail(..)
                        | Scalar::MutSlice(_)
                        | Scalar::Iter(_)
                        | Scalar::MaybeIter(..)
                )
            }) {
                return Some(Returns::Record(a.layout.size.bytes() as u32, fields));
            }
            return None;
        }
        let wide = |ty: ty::Ty<'tcx>| {
            matches!(
                ty.kind(),
                ty::Int(ty::IntTy::I128) | ty::Uint(ty::UintTy::U128)
            )
        };
        if matches!(
            a.layout.backend_repr,
            rustc_abi::BackendRepr::ScalarPair(..)
        ) && matches!(
            a.mode,
            PassMode::Indirect {
                meta_attrs: None,
                on_stack: false,
                ..
            }
        ) && a.layout.size.bytes() == 32
            && a.layout.align.abi.bytes() == 16
            && a.layout.fields.offset(0).bytes() == 0
        {
            // A two-field struct or tuple with a binary128 value and
            // a byte status. Match the initialized layout, never padding,
            // union payloads or pointer-bearing representations.
            if matches!(t.kind(),ty::Adt(def,_) if def.is_struct())
                || matches!(t.kind(), ty::Tuple(_))
            {
                use rustc_abi::{BackendRepr, Float, Integer, Primitive, Scalar as AbiScalar};
                if a.layout.fields.count() == 2
                    && a.layout.fields.offset(1).bytes() == 16
                    && matches!(
                        a.layout.backend_repr,
                        BackendRepr::ScalarPair(
                            AbiScalar::Initialized {
                                value: Primitive::Float(Float::F128),
                                ..
                            },
                            AbiScalar::Initialized {
                                value: Primitive::Int(Integer::I8, false),
                                ..
                            }
                        )
                    )
                {
                    return Some(Returns::FloatStatus128);
                }
            }
            if matches!(t.kind(),ty::Adt(opt,args) if tcx.is_lang_item(opt.did(),rustc_hir::LangItem::Option) && wide(args.type_at(0)))
                && matches!(a.layout.backend_repr, rustc_abi::BackendRepr::ScalarPair(x,y)
                    if [x,y].iter().all(|v| matches!(v.primitive(), rustc_abi::Primitive::Int(rustc_abi::Integer::I128,_))))
            {
                Some(Returns::Option128)
            } else if matches!(t.kind(),ty::Tuple(fields) if fields.len()==2 && wide(fields[0]) && fields[1]==tcx.types.bool)
                && a.layout.fields.offset(1).bytes() == 16
            {
                Some(Returns::Overflow128)
            } else {
                aggregate(a).map(Returns::Aggregate)
            }
        } else if let Some(word) = reference(a) {
            Some(Returns::Scalars(vec![word]))
        } else if let Some((stride, align)) = slice_layout(a) {
            Some(Returns::Slice(
                stride,
                mutable_slice(t),
                matches!(t.kind(), ty::Ref(..)).then_some(align),
            ))
        } else if slice(t) {
            Some(Returns::Slice(1, false, Some(1)))
        } else {
            match transport(a)? {
                Transport::Memory(n) => Some(Returns::Aggregate(n)),
                Transport::Registers(v)
                    if v.len() == 2 && v.iter().any(|x| matches!(x, Scalar::Int(128, _))) =>
                {
                    None
                }
                Transport::Registers(v) => Some(Returns::Scalars(v)),
            }
        }
    };
    // Only admit fixed C prototypes with exact numeric type evidence.
    let foreign = |args: &[Arg<'tcx>], result: &Arg<'tcx>| {
        // Fixed byte-range prototypes. Preserve both protected arguments
        // and distinguish a destination alias from an integer result.
        let byte_ptr = |a: &Arg<'tcx>, write: bool| matches!(*a.layout.ty.kind(),ty::RawPtr(t,m) if t==tcx.types.u8 && m.is_mut()==write);
        // c_char is signed on the pinned target. The C interface has
        // one read-only tagged pair and a single unsigned result word.
        if let [p] = args
            && matches!(p.mode, PassMode::Direct(_))
            && matches!(result.mode, PassMode::Direct(_))
            && matches!(*p.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Not) if t==tcx.types.i8)
            && result.layout.ty == tcx.types.usize
        {
            return Some((
                vec![Some(Scalar::Thin(1, false))],
                Returns::CInteger(vec![Scalar::Int(64, false)]),
            ));
        }
        if let [a, b, n] = args
            && [a, b, n, result]
                .iter()
                .all(|v| matches!(v.mode, PassMode::Direct(_)))
            && n.layout.ty == tcx.types.usize
            && (byte_ptr(b, false)
                || (byte_ptr(a, true) && byte_ptr(result, true) && b.layout.ty == tcx.types.i32))
        {
            let write = byte_ptr(a, true);
            // A byte fill returns the same protected destination as a copy.
            if b.layout.ty == tcx.types.i32 {
                return Some((
                    vec![
                        Some(Scalar::Thin(1, true)),
                        Some(Scalar::Int(32, true)),
                        Some(Scalar::Int(64, false)),
                    ],
                    Returns::CCopy,
                ));
            }
            let ret = if write && byte_ptr(result, true) {
                Returns::CCopy
            } else if byte_ptr(a, false) && result.layout.ty == tcx.types.i32 {
                Returns::CInteger(vec![Scalar::Int(32, true)])
            } else {
                return None;
            };
            return Some((
                vec![
                    Some(Scalar::Thin(1, write)),
                    Some(Scalar::Thin(1, false)),
                    Some(Scalar::Int(64, false)),
                ],
                ret,
            ));
        }
        // The pinned C ABI passes i128/u128 by address in both
        // directions. Keep integer helper signatures separate from FP01.
        let wide = |a: &Arg<'tcx>| {
            matches!(
                a.layout.ty.kind(),
                ty::Int(ty::IntTy::I128) | ty::Uint(ty::UintTy::U128)
            ) && matches!(
                a.mode,
                PassMode::Indirect {
                    meta_attrs: None,
                    on_stack: false,
                    ..
                }
            ) && a.layout.size.bytes() == 16
                && a.layout.align.abi.bytes() == 16
        };
        // AOM integer calls use word lanes. Keep signedness and
        // width for extension at the boundary. Tags 20/21 belong
        // exclusively to the floating-point signature profile.
        let integer = |a: &Arg<'tcx>| {
            if wide(a) {
                Some(Scalar::Aggregate(16))
            } else if matches!(a.layout.ty.kind(), ty::Int(_) | ty::Uint(_))
                && a.layout.size.bits() <= 64
                && matches!(a.mode, PassMode::Direct(_))
            {
                lane(a)
            } else {
                None
            }
        };
        // A pointer-sized enum alone does not establish a nullable borrow.
        let mutable_arg = |a: &Arg<'tcx>| {
            if let Some(arg @ Scalar::Ref { mutable: true, .. }) = reference(a) {
                return Some(arg);
            }
            let ty::Adt(def, args) = *a.layout.ty.kind() else {
                return None;
            };
            if !tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option) {
                return None;
            }
            let (size, true) = nullable(a)? else {
                return None;
            };
            scalar_ref(args.type_at(0))?;
            Some(Scalar::Optional(size, true))
        };
        if let Some(params) = args
            .iter()
            .map(|a| integer(a).or_else(|| mutable_arg(a)).map(Some))
            .collect::<Option<Vec<_>>>()
        {
            if wide(result) {
                return Some((params, Returns::CWideResult));
            }
            if result.layout.ty.is_unit() && matches!(result.mode, PassMode::Ignore) {
                return Some((params, Returns::CInteger(vec![])));
            }
            if let Some(word) = integer(result) {
                return Some((params, Returns::CInteger(vec![word])));
            }
        }
        let numeric = |a: &Arg<'tcx>| {
            if !matches!(a.mode, PassMode::Direct(_)) {
                return None;
            }
            match a.layout.ty.kind() {
                ty::Int(_) | ty::Uint(_) if a.layout.size.bits() <= 64 => lane(a),
                ty::Float(_) => lane(a),
                _ => None,
            }
        };
        // The C wide result uses an implicit writable destination.
        // Preserve the direct FP tags on the explicit numeric operands.
        if wide(result) {
            let params = args
                .iter()
                .map(|a| numeric(a).map(Some))
                .collect::<Option<Vec<_>>>()?;
            return params
                .iter()
                .any(|p| matches!(p, Some(Scalar::Float(_))))
                .then_some((params, Returns::CWideResult));
        }
        let mut params = Vec::new();
        for a in args {
            let word = if wide(a)
                && matches!(result.layout.ty.kind(), ty::Float(_))
                && matches!(result.mode, PassMode::Direct(_))
            {
                Scalar::Aggregate(16)
            } else if matches!(a.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Mut) if *t==tcx.types.u8)
                && matches!(a.mode, PassMode::Direct(_))
            {
                Scalar::BytePointer
            } else if matches!(*a.layout.ty.kind(),ty::Ref(_,inner,rustc_ast::Mutability::Mut) if inner==tcx.types.i32)
            {
                reference(a)?
            } else {
                numeric(a)?
            };
            params.push(Some(word));
        }
        let ret = if result.layout.ty.is_unit() {
            vec![]
        } else {
            vec![numeric(result)?]
        };
        if !params
            .iter()
            .flatten()
            .chain(&ret)
            .any(|v| matches!(v, Scalar::Float(_)))
        {
            return None;
        }
        Some((params, Returns::Foreign(ret)))
    };
    let incoming = instance.def.requires_caller_location(tcx);
    let explicit = &abi.args[..abi.args.len() - usize::from(incoming)];
    // One signature decision for definitions, MIR calls and formatter
    // references. The caller-location lane is separate from explicit args.
    #[cfg(anka_survey)]
    let rejected = std::cell::RefCell::new(std::collections::HashMap::new());
    #[cfg(anka_survey)]
    survey::signature(
        "definition",
        "",
        instance,
        abi.conv,
        incoming,
        explicit,
        &abi.ret,
    );
    // Only identity transforms qualify. The emitter also proves the
    // returned cursor aliases the original parameter, including its offset.
    let nonnull_transport = |item: ty::Instance<'tcx>, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        let [arg] = args else { return None };
        // A slice has an element count in addition to the tagged pair.
        // Use the existing checked slice ABI and retain the count verbatim.
        if matches!(arg.mode, PassMode::Pair(..)) && matches!(ret.mode, PassMode::Pair(..)) {
            if let ty::Ref(_, inner, m) = *arg.layout.ty.kind()
                && non_null(ret.layout.ty) == Some(inner)
            {
                let (n, align) = element_layout(tcx, inner)?;
                return Some((
                    vec![Some(Scalar::SliceArg(n, align, m.is_mut()))],
                    Returns::Slice(n, m.is_mut(), Some(align)),
                ));
            }
            if let Some(inner) = non_null(arg.layout.ty)
                && (non_null(ret.layout.ty) == Some(inner)
                    || matches!(*ret.layout.ty.kind(),ty::RawPtr(t,_) if t==inner))
            {
                let (n, _) = element_layout(tcx, inner)?;
                return Some((vec![Some(Scalar::RawSlice(n))], Returns::NonNullSlice(n)));
            }
            return None;
        }
        let direct = |a: &Arg<'tcx>| {
            matches!(a.mode, PassMode::Direct(_))
                && a.layout.size.bytes() == 8
                && matches!(a.layout.backend_repr, rustc_abi::BackendRepr::Scalar(s) if matches!(s.primitive(),rustc_abi::Primitive::Pointer(_)))
        };
        if !direct(arg)
            || !direct(ret)
            || format_ref(arg)
            || (str_slot(arg) && !non_null(ret.layout.ty).is_some_and(|t| t.is_unit()))
        {
            return None;
        }
        let src = arg.layout.ty;
        let dst = ret.layout.ty;
        // cast_const accepts the *mut spelling produced by as_ptr even
        // when it came from a shared reference. It only drops permission.
        if let (ty::RawPtr(x, m), ty::RawPtr(y, n)) = (*src.kind(), *dst.kind())
            && x == y
            && m.is_mut()
            && !n.is_mut()
            && tcx.crate_name(item.def_id().krate).as_str() == "core"
            && tcx.opt_item_name(item.def_id())?.as_str() == "cast_const"
        {
            if opaque_object(x) {
                return Some((
                    vec![Some(Scalar::Opaque)],
                    Returns::Opaque {
                        erased: false,
                        borrow: None,
                    },
                ));
            }
            let width = thin_size(x).or_else(|| zst(x, false).map(|_| 0))?;
            return Some((
                vec![Some(Scalar::Thin(width, false))],
                Returns::ThinCast(width, false),
            ));
        }
        let (inner, from, borrow) = if let Some(t) = non_null(src) {
            match *dst.kind() {
                ty::RawPtr(to, _) if to == t => (t, None, None),
                _ => (non_null(dst)?, None, None),
            }
        } else if let ty::Ref(_, p, m) = *src.kind() {
            if opaque_object(p) && non_null(dst).is_some_and(|t| t.is_unit()) {
                (p, Some(m.is_mut()), None)
            } else if non_null(dst) == Some(p) {
                (p, Some(m.is_mut()), None)
            } else {
                let ty::Ref(_, to, w) = *dst.kind() else {
                    return None;
                };
                // Only the pinned inherent receivers can flatten &NonNull<T>.
                // A user function could read or replace the pointer cell.
                let id = item.def_id();
                if non_null(p) != Some(to)
                    || m != w
                    || tcx.crate_name(id.krate).as_str() != "core"
                    || tcx.opt_item_name(id)?.as_str()
                        != if w.is_mut() { "as_mut" } else { "as_ref" }
                {
                    return None;
                }
                (to, None, Some(w.is_mut()))
            }
        } else {
            return None;
        };
        let source = non_null(src).unwrap_or(inner);
        if opaque_object(source) {
            // Retyping an object containing protected fields cannot create a
            // readable byte window. Only exact identity or erasure is safe.
            if inner != source && !inner.is_unit() {
                return None;
            }
            let lane = if from.is_some() {
                let lanes = inputs(item, args, ret)?;
                let [Some(lane)] = lanes.as_slice() else {
                    return None;
                };
                if !matches!(
                    lane,
                    Scalar::Opaque
                        | Scalar::Typed(_)
                        | Scalar::Nested(_)
                        | Scalar::NestedAggregate(_)
                        | Scalar::SliceRef(_)
                        | Scalar::SliceReceiver(_)
                        | Scalar::SlicePair(..)
                        | Scalar::IterGroup(..)
                        | Scalar::FlaggedIter
                        | Scalar::WideIter
                        | Scalar::IterPair(..)
                        | Scalar::CountedIter(..)
                ) {
                    return None;
                }
                *lane
            } else if str_slot(arg) {
                Scalar::StrSlot
            } else {
                Scalar::Opaque
            };
            return Some((
                vec![Some(lane)],
                Returns::Opaque {
                    erased: non_null(dst).is_some_and(|t| t.is_unit()),
                    borrow,
                },
            ));
        }
        let layout = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
            .ok()?;
        if !layout.is_sized()
            || layout.size.bytes() > 4080
            || layout.align.abi.bytes() > 16
            || !plain(tcx, inner, 32)
        {
            return None;
        }
        let bytes = layout.size.bytes() as u32;
        let align = layout.align.abi.bytes() as u32;
        let write = from.or(borrow).unwrap_or(false);
        Some((
            vec![Some(Scalar::Thin(bytes, write))],
            Returns::NonNull {
                bytes,
                align,
                from,
                borrow,
                aggregate: borrow.is_some() && reference(ret).is_none() && bytes != 0,
            },
        ))
    };
    fn register_closure(
        incoming: &[Option<Scalar>],
        lanes: Vec<Scalar>,
        pair: bool,
    ) -> Option<Returns> {
        if let [Scalar::SliceArg(width, align, write)] = lanes.as_slice() {
            return pair.then_some(Returns::Slice(*width, *write, Some(*align)));
        }
        if lanes.len() != 1 + usize::from(pair) {
            return None;
        }
        let mixed = |p| {
            matches!(
                p,
                Scalar::Ref { .. } | Scalar::MutAggregate(_) | Scalar::Aggregate(_)
            )
        };
        if lanes
            .iter()
            .all(|s| matches!(s, Scalar::Int(..) | Scalar::Float(_)))
            || matches!(lanes.as_slice(),[p,Scalar::Int(..)]|[Scalar::Int(..),p] if mixed(*p))
        {
            return Some(Returns::Scalars(lanes));
        }
        // Source indices refer to CLIF operands. Do not count a fat
        // argument or an owned copy as one incoming borrow.
        let borrow = |s| {
            mixed(s)
                || matches!(
                    s,
                    Scalar::Iterator(_)
                        | Scalar::Formatter
                        | Scalar::Closure(_, Some(_))
                        | Scalar::Zst(..)
                )
        };
        if !incoming.iter().all(|p| {
            p.is_some_and(|s| borrow(s) || matches!(s, Scalar::Int(..) | Scalar::Float(_)))
        }) {
            return None;
        }
        let mut sources = vec![];
        for lane in lanes {
            if !borrow(lane) {
                return None;
            }
            let index = incoming
                .iter()
                .enumerate()
                .position(|(i, p)| *p == Some(lane) && !sources.contains(&i))?;
            sources.push(index);
        }
        Some(Returns::Reborrow(sources))
    }
    // Tables of Part and fat references hold tagged cells. A Part
    // cursor follows the tag, a descriptor cursor names the cell.
    let cell_table = |args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        let [arg] = args else { return None };
        let ty::Ref(_, inner, mode) = *arg.layout.ty.kind() else {
            return None;
        };
        let iter_element = |t: ty::Ty<'tcx>| {
            let ty::Adt(def, args) = *t.kind() else {
                return None;
            };
            if !tcx.is_diagnostic_item(rustc_span::sym::SliceIter, def.did()) {
                return None;
            }
            let l = tcx
                .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                .ok()?;
            (l.size.bytes() == 16
                && l.fields.offset(0).bytes() == 0
                && l.fields.offset(1).bytes() == 8)
                .then(|| args.type_at(1))
        };
        if !mode.is_mut()
            && matches!(arg.mode, PassMode::Pair(..))
            && matches!(ret.mode, PassMode::Pair(..))
            && let ty::Slice(elem) = *inner.kind()
            && part_enum(tcx, elem)
            && iter_element(ret.layout.ty) == Some(elem)
        {
            return Some((vec![Some(Scalar::PtrSlots)], Returns::Iter(IterKind::Parts)));
        }
        if mode.is_mut()
            && matches!(arg.mode, PassMode::Direct(_))
            && matches!(ret.mode, PassMode::Direct(_))
            && ret.layout.size.bytes() == 8
            && let ty::Adt(def, types) = *ret.layout.ty.kind()
            && tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option)
            && let ty::Ref(_, elem, rustc_ast::Mutability::Not) = *types.type_at(0).kind()
            && iter_element(inner) == Some(elem)
            && let Some(Scalar::Iter(kind @ (IterKind::Parts | IterKind::Descriptors))) =
                iter_type(tcx, inner)
        {
            return Some((
                vec![Some(Scalar::CountedIter(16, 0, kind, true))],
                Returns::Optional(0, false),
            ));
        }
        None
    };
    // Resolve core methods before CLIF loses the distinction between
    // an ordinary slice and a table of protected cells.
    let nn_kind = |t: ty::Ty<'tcx>| {
        if part_enum(tcx, t) {
            Some(IterKind::Parts)
        } else if argument(t) {
            // The format vector uses two protected cells per argument.
            Some(IterKind::Plain(32))
        } else if descriptor(t) {
            Some(IterKind::Descriptors)
        } else if matches!(t.kind(), ty::RawPtr(..))
            && tcx
                .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                .ok()?
                .size
                .bytes()
                == 8
        {
            Some(IterKind::Pointers)
        } else {
            thin_size(t).filter(|&n| n > 0).map(IterKind::Plain)
        }
    };
    let nn_method = |item: ty::Instance<'tcx>, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        let id = item.def_id();
        if tcx.crate_name(id.krate).as_str() != "core" {
            return None;
        }
        let method = tcx.opt_item_name(id)?;
        let direct =
            |a: &Arg<'tcx>| matches!(a.mode, PassMode::Direct(_)) && a.layout.size.bytes() == 8;
        if let [a, b] = args
            && direct(a)
            && direct(b)
            && a.layout.ty == b.layout.ty
            && method == rustc_span::sym::eq
            && ret.layout.ty == tcx.types.bool
            && tcx
                .opt_associated_item(id)
                .and_then(|a| a.trait_item_def_id())
                .and_then(|id| tcx.trait_of_assoc(id))
                == tcx.lang_items().eq_trait()
            && let ty::Ref(_, t, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
            && nn_kind(non_null(t)?).is_some()
        {
            return Some((
                vec![Some(Scalar::Cursor(1)); 2],
                Returns::Scalars(vec![Scalar::Int(8, false)]),
            ));
        }
        // Retyping a raw pointer slot does not read its contents or
        // establish that the stored pointer is non-null.
        if method.as_str() == "cast"
            && matches!(
                tcx.def_kind(tcx.parent(id)),
                rustc_hir::def::DefKind::Impl { .. }
            )
            && let [a] = args
            && direct(a)
            && direct(ret)
            && let ty::RawPtr(slot, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
            && let ty::RawPtr(pointee, _) = *slot.kind()
            && nn_kind(slot) == Some(IterKind::Pointers)
            && let ty::RawPtr(target, rustc_ast::Mutability::Mut) = *ret.layout.ty.kind()
            && non_null(target) == Some(pointee)
        {
            return Some((
                vec![Some(Scalar::Opaque)],
                Returns::Opaque {
                    erased: false,
                    borrow: None,
                },
            ));
        }
        if matches!(method.as_str(), "pre_dec_end" | "post_inc_start")
            && let [a, n] = args
            && direct(a)
            && direct(n)
            && direct(ret)
            && n.layout.ty == tcx.types.usize
            && let ty::Ref(_, it, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
            && let Some(Scalar::Iter(kind @ (IterKind::Plain(_) | IterKind::Mutable(_)))) =
                iter_type(tcx, it)
            && let ty::Adt(_, generics) = *it.kind()
            && non_null(ret.layout.ty) == Some(generics.type_at(1))
        {
            return Some((
                vec![Some(Scalar::Iterator(kind)), Some(Scalar::Int(64, false))],
                Returns::ByteCursor(matches!(kind, IterKind::Mutable(_))),
            ));
        }
        if !matches!(
            tcx.def_kind(tcx.parent(id)),
            rustc_hir::def::DefKind::Impl { .. }
        ) || non_null(tcx.type_of(tcx.parent(id)).instantiate_identity()).is_none()
        {
            return None;
        }
        if let [a, n] = args
            && direct(a)
            && direct(n)
            && direct(ret)
            && a.layout.ty == ret.layout.ty
            && matches!(method.as_str(), "add" | "sub" | "offset")
        {
            let signed = method.as_str() == "offset";
            if n.layout.ty
                != if signed {
                    tcx.types.isize
                } else {
                    tcx.types.usize
                }
            {
                return None;
            }
            let kind = nn_kind(non_null(a.layout.ty)?)?;
            return Some((
                vec![Some(Scalar::NonNull), Some(Scalar::Int(64, signed))],
                Returns::NonNullStep(kind),
            ));
        }
        if method.as_str() == "offset_from_unsigned"
            && let [a, b] = args
            && direct(a)
            && direct(b)
            && a.layout.ty == b.layout.ty
            && part_enum(tcx, non_null(a.layout.ty)?)
            && ret.layout.ty == tcx.types.usize
        {
            return Some((
                vec![Some(Scalar::Cursor(1)); 2],
                Returns::Scalars(vec![Scalar::Int(64, false)]),
            ));
        }
        let [a] = args else { return None };
        if direct(a) && direct(ret) {
            let borrow = match (*a.layout.ty.kind(), *ret.layout.ty.kind(), method.as_str()) {
                (_, ty::RawPtr(t, _), "as_ptr")
                    if non_null(a.layout.ty) == Some(t) && part_enum(tcx, t) =>
                {
                    return Some((vec![Some(Scalar::Part)], Returns::DescriptorCast));
                }
                (
                    ty::Ref(_, p, rustc_ast::Mutability::Not),
                    ty::Ref(_, t, rustc_ast::Mutability::Not),
                    "as_ref",
                ) if non_null(p) == Some(t) && part_enum(tcx, t) => Some(false),
                _ => return None,
            };
            return Some((
                vec![Some(Scalar::Opaque)],
                Returns::Opaque {
                    erased: false,
                    borrow,
                },
            ));
        }
        // The shared receiver points to a wide descriptor. Only a byte
        // slice or str can reuse the one-byte shared view ABI here.
        if method.as_str() == "as_ref"
            && direct(a)
            && let ty::Ref(_, p, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
            && let Some(inner) = non_null(p)
            && (inner.is_str() || matches!(inner.kind(), ty::Slice(e) if *e == tcx.types.u8))
            && matches!(*ret.layout.ty.kind(),ty::Ref(_,t,rustc_ast::Mutability::Not) if t == inner)
            && matches!(ret.mode, PassMode::Pair(..))
            && ret.layout.size.bytes() == 16
            && tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(p))
                .is_ok_and(|layout| layout.size.bytes() == 16)
        {
            return Some((
                vec![Some(Scalar::SliceRef(1))],
                Returns::Slice(1, false, Some(1)),
            ));
        }
        if !matches!(a.mode, PassMode::Pair(..)) {
            return None;
        }
        let src = non_null(a.layout.ty).or_else(|| match *a.layout.ty.kind() {
            ty::Ref(_, t, rustc_ast::Mutability::Not) => Some(t),
            _ => None,
        })?;
        let ty::Slice(e) = *src.kind() else {
            return None;
        };
        let kind = nn_kind(e)?;
        if method.as_str() == "cast"
            && direct(ret)
            && non_null(ret.layout.ty) == Some(e)
            && non_null(a.layout.ty) == Some(src)
        {
            let lane = match kind {
                IterKind::Plain(n) => Scalar::RawSlice(n),
                IterKind::Parts | IterKind::Pointers => Scalar::PtrSlots,
                _ => return None,
            };
            return Some((vec![Some(lane)], Returns::DescriptorCast));
        }
        if matches!(kind, IterKind::Parts | IterKind::Pointers)
            && matches!(ret.mode, PassMode::Pair(..))
            && ((method.as_str() == "from_ref" && non_null(ret.layout.ty) == Some(src))
                || (method.as_str() == "as_ptr"
                    && matches!(*ret.layout.ty.kind(),ty::RawPtr(t,_) if t==src)))
        {
            return Some((vec![Some(Scalar::PtrSlots)], Returns::NonNullSlice(8)));
        }
        None
    };
    // Accept only core's concrete adapter. A similarly sized record
    // cannot stand in for the Write receiver, table and state borrow.
    let pad = |t: ty::Ty<'tcx>| {
        let ty::Adt(p, sub) = *t.kind() else {
            return false;
        };
        if tcx.crate_name(p.did().krate).as_str() != "core"
            || tcx.item_name(p.did()).as_str() != "PadAdapter"
            || !p.is_struct()
        {
            return false;
        }
        let fields = &p.non_enum_variant().fields;
        let env = ty::TypingEnv::fully_monomorphized();
        fields.len() == 2
            && fields.iter().enumerate().all(|(i, f)| {
                let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *f.ty(tcx, sub).kind() else {
                    return false;
                };
                match (i, f.name.as_str()) {
                    (0, "buf") => matches!(inner.kind(), ty::Dynamic(pred, ..)
                        if pred.principal().is_some_and(|p| tcx.is_diagnostic_item(rustc_span::sym::FmtWrite, p.def_id()))),
                    (1, "state") => matches!(inner.kind(), ty::Adt(d, _)
                        if tcx.item_name(d.did()).as_str() == "PadAdapterState")
                        && tcx.layout_of(env.as_query_input(inner)).is_ok_and(|l| l.size.bytes() == 1),
                    _ => false,
                }
            })
            && tcx.layout_of(env.as_query_input(t)).is_ok_and(|l| {
                l.size.bytes() == 24 && l.align.abi.bytes() == 8
                    && l.fields.offset(0).bytes() == 0 && l.fields.offset(1).bytes() == 16
            })
    };
    let exclusive = |t: ty::Ty<'tcx>| match *t.kind() {
        ty::Ref(_, inner, rustc_ast::Mutability::Mut) => Some(inner),
        _ => None,
    };
    let option_of = |t: ty::Ty<'tcx>| match *t.kind() {
        ty::Adt(d, s) if tcx.is_lang_item(d.did(), rustc_hir::LangItem::Option) => {
            Some(s.type_at(0))
        }
        _ => None,
    };
    let pad_slot = |t| {
        exclusive(t).is_some_and(|opt| {
            option_of(opt).is_some_and(pad)
                && tcx
                    .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(opt))
                    .is_ok_and(|l| l.size.bytes() == 24)
        })
    };
    let pad_capture = |t: ty::Ty<'tcx>| {
        let ty::Closure(id, args) = *t.kind() else {
            return false;
        };
        let up = args.as_closure().upvar_tys();
        tcx.crate_name(id.krate).as_str() == "core"
            && tcx.opt_item_name(tcx.parent(id)).is_some_and(|n| n.as_str() == "wrap")
            && up.len() == 2
            && tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                .is_ok_and(|l| l.fields.offset(0).bytes() == 0 && l.fields.offset(1).bytes() == 8)
            && pad_slot(up[0])
            && exclusive(up[1]).is_some_and(|t| {
                matches!(t.kind(), ty::Adt(d, _) if tcx.item_name(d.did()).as_str() == "PadAdapterState")
            })
    };
    let pad_lane = || {
        Scalar::Closure(
            intern_record(
                24,
                vec![
                    (0, Scalar::DynData(true)),
                    (8, Scalar::VTable),
                    (16, Scalar::MutAggregate(1)),
                ],
            ),
            Some(true),
        )
    };
    let formatter_result = || {
        Returns::Record(
            24,
            vec![
                (0, Scalar::DynData(true)),
                (8, Scalar::VTable),
                (16, Scalar::Int(64, false)),
            ],
        )
    };
    // A Part is a tagged union. Its 24 logical bytes cannot be treated
    // as three words because Copy carries a protected byte slice.
    // The data pointer is the sole niche. Rust leaves the metadata of
    // None uninitialized. Only accept the shared Error trait and its
    // pinned Source iterator, never a mutable or unrelated trait object.
    let error_ref = |t: ty::Ty<'tcx>| {
        let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *t.kind() else {
            return false;
        };
        let ty::Dynamic(pred, ..) = *inner.kind() else {
            return false;
        };
        pred.len() == 1
            && pred
                .principal()
                .is_some_and(|p| tcx.is_diagnostic_item(rustc_span::sym::Error, p.def_id()))
    };
    let error_option = |t: ty::Ty<'tcx>| {
        if !option_of(t).is_some_and(error_ref) {
            return false;
        }
        let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t)) else {
            return false;
        };
        let rustc_abi::BackendRepr::ScalarPair(x, y) = l.backend_repr else {
            return false;
        };
        let rustc_abi::Variants::Multiple {
            tag_field,
            tag_encoding: rustc_abi::TagEncoding::Niche { niche_start: 0, .. },
            ..
        } = &l.variants
        else {
            return false;
        };
        l.size.bytes() == 16
            && l.fields.offset((*tag_field).into()).bytes() == 0
            && [x, y]
                .iter()
                .all(|s| matches!(s.primitive(), rustc_abi::Primitive::Pointer(_)))
    };
    let source_abi =
        |item: ty::Instance<'tcx>, hidden: bool, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
            use anka_vcode_probe::SourceOp::*;
            let def = item.def_id();
            if hidden || tcx.crate_name(def.krate).as_str() != "core" {
                return None;
            }
            let method = tcx.opt_item_name(def)?;
            let ptr = Some(Scalar::Opaque);
            if let [a] = args
                && matches!(a.mode, PassMode::Direct(_))
                && let ty::Ref(_, t, m) = *a.layout.ty.kind()
            {
                if method.as_str() == "is_some"
                    && !m.is_mut()
                    && error_option(t)
                    && ret.layout.ty == tcx.types.bool
                    && matches!(ret.mode, PassMode::Direct(_))
                {
                    return Some((
                        IsSome,
                        vec![ptr],
                        Returns::Scalars(vec![Scalar::Int(8, false)]),
                    ));
                }
                if matches!(method.as_str(), "next" | "size_hint")
                    && let ty::Adt(d, g) = *t.kind()
                    && d.is_struct()
                    && tcx.crate_name(d.did().krate).as_str() == "core"
                    && tcx.item_name(d.did()).as_str() == "Source"
                    && tcx.item_name(tcx.parent(d.did())).as_str() == "error"
                    && d.non_enum_variant().fields.len() == 1
                {
                    let field = tcx.erase_and_anonymize_regions(
                        d.non_enum_variant().fields.iter().next()?.ty(tcx, g),
                    );
                    if !error_option(field) {
                        return None;
                    }
                    if method.as_str() == "size_hint"
                        && !m.is_mut()
                        && matches!(
                            ret.mode,
                            PassMode::Indirect {
                                meta_attrs: None,
                                on_stack: false,
                                ..
                            }
                        )
                        && ret.layout.size.bytes() == 24
                        && let ty::Tuple(ts) = *ret.layout.ty.kind()
                        && ts.len() == 2
                        && ts[0] == tcx.types.usize
                        && option_of(ts[1]) == Some(tcx.types.usize)
                        && ret.layout.fields.offset(0).bytes() == 0
                        && ret.layout.fields.offset(1).bytes() == 8
                    {
                        return Some((SizeHint, vec![ptr], Returns::Aggregate(24)));
                    }
                    if method.as_str() == "next"
                        && m.is_mut()
                        && matches!(ret.mode, PassMode::Pair(..))
                        && field == ret.layout.ty
                    {
                        return Some((Next, vec![ptr], Returns::OptionalError));
                    }
                }
            }
            let source_fn = |a: &Arg<'tcx>| {
                let ty::FnDef(id, _) = *a.layout.ty.kind() else {
                    return false;
                };
                matches!(a.mode, PassMode::Ignore)
                    && tcx
                        .opt_item_name(id)
                        .is_some_and(|n| n.as_str() == "source")
                    && tcx
                        .trait_of_assoc(id)
                        .is_some_and(|tr| tcx.is_diagnostic_item(rustc_span::sym::Error, tr))
            };
            if !matches!(ret.mode, PassMode::Pair(..)) || !error_option(ret.layout.ty) {
                return None;
            }
            let op = match args {
                [a, b]
                    if method.as_str() == "and_then"
                        && a.layout.ty == ret.layout.ty
                        && matches!(a.mode, PassMode::Pair(..))
                        && source_fn(b) =>
                {
                    AndThen
                }
                [a, b]
                    if method.as_str() == "call_once"
                        && source_fn(a)
                        && error_ref(b.layout.ty)
                        && matches!(b.mode, PassMode::Pair(..)) =>
                {
                    Dispatch
                }
                _ => return None,
            };
            Some((op, vec![ptr, ptr], Returns::OptionalError))
        };
    let part_abi = |item: ty::Instance<'tcx>, hidden: bool, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        use PartOp::*;
        let def = item.def_id();
        if tcx.crate_name(def.krate).as_str() != "core" {
            return None;
        }
        let method = tcx.opt_item_name(def)?;
        let wrapper = |t: ty::Ty<'tcx>| {
            matches!(*t.kind(),ty::Adt(d,g)
            if tcx.is_lang_item(d.did(),rustc_hir::LangItem::MaybeUninit) && part_enum(tcx,g.type_at(0)))
        };
        let slice_of = |a: &Arg<'tcx>| {
            if !matches!(a.mode, PassMode::Pair(..)) {
                return None;
            }
            let (ty::Ref(_, inner, m) | ty::RawPtr(inner, m)) = *a.layout.ty.kind() else {
                return None;
            };
            let ty::Slice(e) = *inner.kind() else {
                return None;
            };
            Some((e, m.is_mut()))
        };
        let table = |a: &Arg<'tcx>| slice_of(a).is_some_and(|(e, _)| wrapper(e));
        let indirect = matches!(
            ret.mode,
            PassMode::Indirect {
                meta_attrs: None,
                on_stack: false,
                ..
            }
        );
        let word = Some(Scalar::Int(64, false));
        let slots = Some(Scalar::PtrSlots);
        let span = || Returns::Slice(24, false, None);
        let cell = || {
            Returns::Record(
                24,
                vec![
                    (0, Scalar::Int(16, false)),
                    (8, Scalar::RawSlice(1)),
                    (16, Scalar::Int(64, false)),
                ],
            )
        };
        let formatted_result = || {
            Returns::Record(
                32,
                vec![
                    (0, Scalar::RawSlice(1)),
                    (8, Scalar::Int(64, false)),
                    (16, Scalar::PtrSlots),
                    (24, Scalar::Int(64, false)),
                ],
            )
        };
        let formatted = || {
            matches!(ret.layout.ty.kind(),ty::Adt(d,_) if tcx.item_name(d.did()).as_str()=="Formatted")
                && matches!(typed_record(ret.layout.ty), Some(Scalar::Typed(_)))
        };
        // A pointer table uses the same bounded step as the Part table
        // with a different logical stride. Neither path loads an element.
        if hidden
            && method.as_str() == "add"
            && matches!(
                tcx.def_kind(tcx.parent(def)),
                rustc_hir::def::DefKind::Impl { .. }
            )
            && let [a, count] = args
            && matches!(a.mode, PassMode::Direct(_))
            && matches!(ret.mode, PassMode::Direct(_))
            && a.layout.ty == ret.layout.ty
            && let ty::RawPtr(slot, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
            && nn_kind(slot) == Some(IterKind::Pointers)
            && matches!(count.mode, PassMode::Direct(_))
            && count.layout.ty == tcx.types.usize
        {
            return Some((
                Advance,
                vec![Some(Scalar::NonNull), word],
                Returns::NonNullStep(IterKind::Pointers),
            ));
        }
        // A Part pointer denotes a position in a table of tagged cells.
        // Restrict this ABI to the inherent raw methods and pinned Part layout.
        let raw_part = |a: &Arg<'tcx>| {
            let ty::RawPtr(t, m) = *a.layout.ty.kind() else {
                return None;
            };
            (matches!(a.mode, PassMode::Direct(_))
                && a.layout.size.bytes() == 8
                && part_enum(tcx, t))
            .then_some((t, m.is_mut()))
        };
        if matches!(
            tcx.def_kind(tcx.parent(def)),
            rustc_hir::def::DefKind::Impl { .. }
        ) && let Some((t, mutable)) = args.first().and_then(raw_part)
        {
            let cursor = Some(Scalar::NonNull);
            let step = Returns::NonNullStep(IterKind::Parts);
            match (method.as_str(), args) {
                ("offset_from_unsigned", [_, origin])
                    if hidden
                        && raw_part(origin) == Some((t, false))
                        && matches!(ret.mode, PassMode::Direct(_))
                        && ret.layout.ty == tcx.types.usize =>
                {
                    return Some((
                        Distance,
                        vec![Some(Scalar::PartPosition); 2],
                        Returns::Scalars(vec![Scalar::Int(64, false)]),
                    ));
                }
                ("add", [_, count])
                    if hidden
                        && mutable
                        && raw_part(ret) == Some((t, true))
                        && matches!(count.mode, PassMode::Direct(_))
                        && count.layout.ty == tcx.types.usize =>
                {
                    return Some((Advance, vec![cursor, word], step));
                }
                ("cast_const", [_]) if !hidden && mutable && raw_part(ret) == Some((t, false)) => {
                    return Some((CastConst, vec![cursor], step));
                }
                _ => {}
            }
        }
        let output_parts = || slice_of(ret).is_some_and(|(e, m)| !m && part_enum(tcx, e));
        let buffer = |a: &Arg<'tcx>| {
            slice_of(a).is_some_and(|(t, m)| {
                m && matches!(*t.kind(),ty::Adt(d,g)
                if tcx.is_lang_item(d.did(),rustc_hir::LangItem::MaybeUninit)
                && g.type_at(0)==tcx.types.u8)
            })
        };
        let manual = |a: &Arg<'tcx>| {
            matches!(*ret.layout.ty.kind(),ty::Adt(d,g)
            if tcx.is_lang_item(d.did(),rustc_hir::LangItem::ManuallyDrop)
            && g.type_at(0)==a.layout.ty)
        };
        match (method.as_str(), args) {
            ("uninit", []) if !hidden && indirect && wrapper(ret.layout.ty) => {
                Some((Uninit, vec![], cell()))
            }
            ("new", [a])
                if !hidden
                    && indirect
                    && part_enum(tcx, a.layout.ty)
                    && matches!(a.mode, PassMode::Indirect { .. })
                    && ret.layout.size.bytes() == 24
                    && (wrapper(ret.layout.ty) || manual(a)) =>
            {
                Some((New, vec![Some(Scalar::Part)], cell()))
            }
            ("assume_init_ref", [a]) if !hidden && table(a) && output_parts() => {
                Some((Assume, vec![slots], span()))
            }
            ("get_offset_len_noubcheck", [a, b, c])
                if !hidden
                    && table(a)
                    && a.layout.ty == ret.layout.ty
                    && b.layout.ty == tcx.types.usize
                    && c.layout.ty == tcx.types.usize =>
            {
                Some((Offset, vec![slots, word, word], span()))
            }
            ("index", [a, b]) if hidden && table(ret) => {
                if table(a) && a.layout.ty == ret.layout.ty && lane(b) == word {
                    Some((Prefix, vec![slots, word], span()))
                } else if table(b) && b.layout.ty == ret.layout.ty && lane(a) == word {
                    Some((RangeTo, vec![word, slots], span()))
                } else if table(b)
                    && b.layout.ty == ret.layout.ty
                    && matches!(a.mode, PassMode::Pair(..))
                    && a.layout.size.bytes() == 16
                    && plain(tcx, a.layout.ty, 32)
                {
                    Some((Range, vec![word, word, slots], span()))
                } else {
                    None
                }
            }
            ("digits_to_dec_str" | "digits_to_exp_str", [bytes, exp, n, rest @ .., out])
                if !hidden
                    && slice_of(bytes) == Some((tcx.types.u8, false))
                    && exp.layout.ty == tcx.types.i16
                    && n.layout.ty == tcx.types.usize
                    && table(out)
                    && mutable_slice(out.layout.ty)
                    && output_parts() =>
            {
                let mut p = vec![None, Some(Scalar::Int(16, true)), word];
                match rest {
                    [] if method.as_str() == "digits_to_dec_str" => {}
                    [upper]
                        if method.as_str() == "digits_to_exp_str"
                            && upper.layout.ty == tcx.types.bool =>
                    {
                        p.push(Some(Scalar::Int(8, false)))
                    }
                    _ => return None,
                }
                p.push(slots);
                Some((
                    Digits {
                        exp: !rest.is_empty(),
                    },
                    p,
                    span(),
                ))
            }
            ("clone", [arg])
                if !hidden
                    && indirect
                    && matches!(*arg.layout.ty.kind(),ty::Ref(_,t,_) if t==ret.layout.ty)
                    && formatted() =>
            {
                Some((
                    CloneFormatted,
                    vec![typed_record(ret.layout.ty)],
                    formatted_result(),
                ))
            }
            (
                "to_shortest_str"
                | "to_shortest_exp_str"
                | "to_exact_fixed_str"
                | "to_exact_exp_str",
                [strategy, value, sign, n, rest @ .., buf, out],
            ) if !hidden
                && indirect
                && matches!(strategy.mode, PassMode::Ignore)
                && matches!(strategy.layout.ty.kind(), ty::FnDef(..))
                && matches!(lane(value), Some(Scalar::Float(16 | 32 | 64)))
                && lane(sign) == Some(Scalar::Int(8, false))
                && table(out)
                && mutable_slice(out.layout.ty)
                && buffer(buf)
                && formatted() =>
            {
                let exp = method.as_str().contains("_exp_");
                let exact = method.as_str().starts_with("to_exact");
                let mut p = vec![lane(value), lane(sign)];
                if exp && !exact {
                    if !matches!(n.mode, PassMode::Pair(..))
                        || !matches!(*n.layout.ty.kind(),ty::Tuple(fields) if fields.len()==2 && fields.iter().all(|t|t==tcx.types.i16))
                    {
                        return None;
                    }
                    p.extend([Some(Scalar::Int(16, true)); 2]);
                } else if n.layout.ty == tcx.types.usize {
                    p.push(word)
                } else {
                    return None;
                }
                match rest {
                    [] if !exp => {}
                    [upper] if exp && upper.layout.ty == tcx.types.bool => {
                        p.push(Some(Scalar::Int(8, false)))
                    }
                    _ => return None,
                }
                p.extend([Some(Scalar::MutSlice(1)), slots]);
                Some((Float { exp, exact }, p, formatted_result()))
            }
            (
                "float_to_decimal_common_exact"
                | "float_to_decimal_common_shortest"
                | "float_to_exponential_common_exact"
                | "float_to_exponential_common_shortest",
                _,
            ) if !hidden => {
                let p = inputs(item, args, ret)?;
                let exp = method.as_str().contains("exponential");
                let exact = method.as_str().ends_with("exact");
                let [
                    Some(Scalar::Formatter),
                    Some(Scalar::Ref {
                        bits: 16 | 32 | 64,
                        mutable: false,
                    }),
                    Some(Scalar::Int(8, false)),
                    tail @ ..,
                ] = p.as_slice()
                else {
                    return None;
                };
                let precision = Some(Scalar::Int(16, false));
                let upper = Some(Scalar::Int(8, false));
                let expected: &[_] = match (exp, exact) {
                    (false, _) => &[precision],
                    (true, false) => &[upper],
                    (true, true) => &[precision, upper],
                };
                if tail != expected {
                    return None;
                }
                Some((Common { exp, exact }, p, results(item, args, ret)?))
            }
            _ => None,
        }
    };
    // CStr carries a byte count including its sentinel. An owned
    // CString has a Global Box<[u8]> and no independently spare capacity.
    let cstring = |item: ty::Instance<'tcx>, hidden: bool, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        use anka_vcode_probe::CStringOp::*;
        let id = item.def_id();
        let alloc = tcx.lang_items().owned_box()?.krate;
        let core = tcx.get_diagnostic_item(rustc_span::sym::SliceIter)?.krate;
        if id.krate != alloc && id.krate != core {
            return None;
        }
        let name = tcx.opt_item_name(id);
        let method = name.as_ref().map_or("", |v| v.as_str());
        let adt = |t: ty::Ty<'tcx>, krate, n: &str| {
            if let ty::Adt(d, g) = *t.kind()
                && d.did().krate == krate
                && tcx.item_name(d.did()).as_str() == n
            {
                Some(g)
            } else {
                None
            }
        };
        let is = |t, n| adt(t, alloc, n).is_some();
        let cstr = |t| adt(t, core, "CStr").is_some();
        let c = |t| is(t, "CString");
        let bytes = |t: ty::Ty<'tcx>| matches!(*t.kind(),ty::Slice(v) if v==tcx.types.u8);
        let global = |t: ty::Ty<'tcx>| {
            t.ty_adt_def()
                .is_some_and(|d| tcx.is_lang_item(d.did(), rustc_hir::LangItem::GlobalAlloc))
        };
        let boxed = |t| {
            adt(t, alloc, "Box")
                .filter(|g| global(g.type_at(1)))
                .map(|g| g.type_at(0))
        };
        let bc = |t| boxed(t).is_some_and(cstr);
        let vector = |t| {
            adt(t, alloc, "Vec")
                .is_some_and(|g| g.type_at(0) == tcx.types.u8 && global(g.type_at(1)))
        };
        let string = |t| is(t, "String");
        let raw = |t: ty::Ty<'tcx>| matches!(*t.kind(),ty::RawPtr(p,rustc_ast::Mutability::Mut) if cstr(p));
        let manual = |t| adt(t, core, "ManuallyDrop").map(|g| g.type_at(0));
        let result = |t| {
            let g = adt(t, core, "Result")?;
            Some((g.type_at(0), g.type_at(1)))
        };
        let utf = |t| is(t, "FromUtf8Error");
        let into = |t| is(t, "IntoStringError");
        let fr = |t| result(t).is_some_and(|(s, e)| string(s) && utf(e));
        let mapped = |t| result(t).is_some_and(|(s, e)| string(s) && into(e));
        let mapper = |t: ty::Ty<'tcx>| matches!(*t.kind(),ty::Closure(d,g) if d.krate==alloc&&g.as_closure().upvar_tys().is_empty()&&tcx.opt_item_name(tcx.parent(d)).is_some_and(|v|v.as_str()=="into_string"));
        let pair =
            |a: &Arg<'tcx>| matches!(a.mode, PassMode::Pair(..)) && a.layout.size.bytes() == 16;
        let direct =
            |a: &Arg<'tcx>| matches!(a.mode, PassMode::Direct(_)) && a.layout.size.bytes() == 8;
        let indirect = |a: &Arg<'tcx>, n| {
            matches!(
                a.mode,
                PassMode::Indirect {
                    meta_attrs: None,
                    on_stack: false,
                    ..
                }
            ) && a.layout.size.bytes() == n
                && a.layout.align.abi.bytes() == 8
        };
        let reference = |t: ty::Ty<'tcx>| {
            if let ty::Ref(_, v, m) = *t.kind() {
                Some((v, m.is_mut()))
            } else {
                None
            }
        };
        let w = Scalar::Int(64, false);
        let p = Some(Scalar::Opaque);
        let wide = || Returns::Scalars(vec![Scalar::Opaque, w]);
        let unit = || Returns::Scalars(vec![]);
        let fields = |n: u32, at, union| {
            (0..n)
                .step_by(8)
                .map(|k| {
                    (
                        k,
                        if k != at {
                            w
                        } else if union {
                            Scalar::UnionData
                        } else {
                            Scalar::Opaque
                        },
                    )
                })
                .collect::<Vec<_>>()
        };
        let record = |n| Returns::Record(n, fields(n, 8, true));
        let vec = || Returns::Record(24, Scalar::VEC_FIELDS.to_vec());
        let owned =
            |n, at, union| Some(Scalar::OwnedRecord(intern_record(n, fields(n, at, union))));
        let borrow = |n, at, write| {
            Some(Scalar::Closure(
                intern_record(n, fields(n, at, false)),
                Some(write),
            ))
        };
        let out = ret.layout.ty;
        if hidden && method != "new_unchecked" {
            return None;
        }
        if id.krate == alloc
            && let [a, rest @ ..] = args
            && pair(a)
            && reference(a.layout.ty).is_some_and(|(v, m)| !m && v.is_str())
        {
            let text = Some(Scalar::SliceArg(1, 1, false));
            if rest.is_empty()
                && indirect(ret, 24)
                && string(out)
                && matches!(method, "to_lowercase" | "to_uppercase")
            {
                return Some((
                    if method == "to_lowercase" {
                        Lower
                    } else {
                        Upper
                    },
                    vec![text],
                    vec(),
                ));
            }
            if method == "convert_while_ascii"
                && let [b] = rest
                && direct(b)
                && matches!(b.layout.ty.kind(), ty::FnPtr(..))
                && indirect(ret, 40)
                && let ty::Tuple(ts) = out.kind()
                && ts.len() == 2
                && string(ts[0])
                && ts[1] == a.layout.ty
            {
                let sig = b.layout.ty.fn_sig(tcx).skip_binder();
                if !sig.c_variadic
                    && sig.abi == rustc_abi::ExternAbi::Rust
                    && !sig.safety.is_unsafe()
                    && sig.output() == tcx.types.u8
                    && matches!(sig.inputs(),[arg] if reference(*arg)==Some((tcx.types.u8,false)))
                {
                    return Some((
                        AsciiPrefix,
                        vec![text, p],
                        Returns::Record(
                            40,
                            vec![
                                (0, w),
                                (8, Scalar::Opaque),
                                (16, w),
                                (24, Scalar::Opaque),
                                (32, w),
                            ],
                        ),
                    ));
                }
            }
        }
        if let [a] = args {
            if method == "estimated_capacity"
                && direct(a)
                && reference(a.layout.ty).is_some_and(|(v,m)|!m&&matches!(v.kind(),ty::Adt(def,_) if tcx.is_lang_item(def.did(),rustc_hir::LangItem::FormatArguments)))
                && out == tcx.types.usize
            {
                return Some((
                    Estimate,
                    vec![Some(Scalar::FormatRef)],
                    Returns::Scalars(vec![w]),
                ));
            }
            if method == "format_inner" && formatted(a) && indirect(ret, 24) && string(out) {
                return Some((
                    FormatString,
                    vec![Some(Scalar::Template(false)), Some(Scalar::Tail)],
                    vec(),
                ));
            }
        }
        if let [a, b] = args
            && direct(a)
            && reference(a.layout.ty).is_some_and(|(v, m)| m && string(v))
            && formatted(b)
            && matches!(method, "spec_write_fmt" | "write_fmt")
            && ret.layout.size.bytes() == 1
        {
            return Some((
                if method == "write_fmt" {
                    Generic
                } else {
                    WriteString
                },
                vec![
                    borrow(24, 8, true),
                    Some(Scalar::Template(false)),
                    Some(Scalar::Tail),
                ],
                Returns::Scalars(vec![Scalar::Int(8, false)]),
            ));
        }
        if method == "map_err"
            && let [a, f] = args
            && indirect(a, 40)
            && fr(a.layout.ty)
            && matches!(f.mode, PassMode::Ignore)
            && mapper(f.layout.ty)
            && indirect(ret, 32)
            && mapped(out)
        {
            return Some((MapError, vec![owned(40, 8, true)], record(32)));
        }
        if let [f, a] = args
            && matches!(f.mode, PassMode::Ignore)
            && mapper(f.layout.ty)
            && matches!(*f.layout.ty.kind(),ty::Closure(d,_) if d==id)
            && indirect(a, 40)
            && utf(a.layout.ty)
            && indirect(ret, 32)
            && into(out)
        {
            return Some((
                Rebuild,
                vec![owned(40, 8, false)],
                Returns::Record(32, fields(32, 0, false)),
            ));
        }
        if method == "default" && args.is_empty() && pair(ret) && (c(out) || bc(out)) {
            return Some((DefaultC, vec![], wide()));
        }
        let [a, rest @ ..] = args else { return None };
        let t = a.layout.ty;
        if rest.is_empty()
            && method == "new"
            && indirect(a, 24)
            && is(t, "StringError")
            && direct(ret)
            && boxed(out) == Some(t)
        {
            return Some((NewStringError, vec![owned(24, 8, false)], Returns::Thin(0)));
        }
        if rest.is_empty() && method=="from" && id.krate==alloc && id.is_local() && pair(ret) && boxed(out).is_some_and(|v|matches!(*v.kind(),ty::Dynamic(pred,..) if pred.principal().is_some_and(|p|tcx.is_diagnostic_item(rustc_span::sym::Error,p.def_id())))){
let (op,args)=if pair(a)&&reference(t).is_some_and(|(v,m)|!m&&v.is_str()){
(BoxStr,vec![Some(Scalar::SliceArg(1,1,false))])
}else if indirect(a,24)&&string(t){(BoxString,vec![owned(24,8,false)])}
else if indirect(a,24)&&adt(t,alloc,"Cow").is_some_and(|g|g.type_at(1).is_str()){(BoxCow,vec![owned(24,8,true)])}
else{return None};
return Some((op,args,Returns::OptionalError))
}
        if direct(a)
            && let Some((v, false)) = reference(t)
            && id.krate == core
            && (adt(v, core, "Utf8Error").is_some() || is(v, "StringError"))
        {
            let receiver = if is(v, "StringError") {
                borrow(24, 8, false)
            } else {
                Some(Scalar::Aggregate(16))
            };
            if matches!(method, "source" | "cause")
                && rest.is_empty()
                && pair(ret)
                && error_option(out)
            {
                return Some((NoSource, vec![receiver], Returns::OptionalError));
            }
            if method == "provide"
                && out.is_unit()
                && matches!(rest,[r] if pair(r)&&reference(r.layout.ty).is_some_and(|(v,m)|m&&adt(v,core,"Request").is_some()))
            {
                return Some((
                    Provide,
                    vec![receiver, Some(Scalar::DynData(true)), Some(Scalar::VTable)],
                    unit(),
                ));
            }
        }
        if method == "fmt"
            && let [f] = rest
            && direct(a)
            && direct(f)
            && reference(f.layout.ty).is_some_and(|(v, m)| m && adt(v, core, "Formatter").is_some())
            && ret.layout.size.bytes() == 1
        {
            let (v, false) = reference(t)? else {
                return None;
            };
            if c(v) {
                return Some((
                    Generic,
                    vec![borrow(16, 0, false), Some(Scalar::Formatter)],
                    Returns::Scalars(vec![Scalar::Int(8, false)]),
                ));
            }
            if is(v, "FromVecWithNulError") {
                return Some((
                    Generic,
                    vec![borrow(40, 24, false), Some(Scalar::Formatter)],
                    Returns::Scalars(vec![Scalar::Int(8, false)]),
                ));
            }
            let n = if utf(v) {
                40
            } else if is(v, "NulError") {
                32
            } else {
                return None;
            };
            return Some((
                Generic,
                vec![borrow(n, 8, false), Some(Scalar::Formatter)],
                Returns::Scalars(vec![Scalar::Int(8, false)]),
            ));
        }
        if pair(a)
            && let Some((v, write)) = reference(t)
        {
            let arg = Some(Scalar::SliceArg(1, 1, write));
            if method == "from_utf8_lossy"
                && id.krate == alloc
                && rest.is_empty()
                && !write
                && matches!(*v.kind(),ty::Slice(e) if e==tcx.types.u8)
                && indirect(ret, 24)
                && adt(out, alloc, "Cow").is_some_and(|g| g.type_at(1) == tcx.types.str_)
            {
                return Some((LossyBytes, vec![arg], record(24)));
            }
            if cstr(v) {
                if method == "clone_into"
                    && out.is_unit()
                    && matches!(rest,[b] if direct(b)&&reference(b.layout.ty).is_some_and(|(v,m)|m&&c(v)))
                {
                    return Some((CloneInto, vec![arg, borrow(16, 0, true)], unit()));
                }
                if method == "to_string_lossy"
                    && rest.is_empty()
                    && indirect(ret, 24)
                    && adt(out, alloc, "Cow").is_some_and(|g| g.type_at(1) == tcx.types.str_)
                {
                    return Some((LossyBorrow, vec![arg], record(24)));
                }
                if (bc(out) || c(out))
                    && pair(ret)
                    && (matches!(method, "from" | "to_owned" | "clone_from_ref") && rest.is_empty()
                        || method == "clone_from_ref_in"
                            && matches!(rest,[z] if global(z.layout.ty)&&matches!(z.mode,PassMode::Ignore)))
                {
                    return Some((CloneC, vec![arg], wide()));
                }
            }
            if (bytes(v) || v == tcx.types.str_)
                && matches!(method, "spec_new_impl" | "spec_new_impl_bytes")
                && rest.is_empty()
                && indirect(ret, 32)
                && result(out).is_some_and(|(s, e)| c(s) && is(e, "NulError"))
            {
                return Some((New, vec![arg], record(32)));
            }
        }
        if method == "from_raw_in"
            && raw(t)
            && pair(a)
            && pair(ret)
            && bc(out)
            && matches!(rest,[z] if global(z.layout.ty)&&matches!(z.mode,PassMode::Ignore))
        {
            return Some((Identity, vec![p, Some(w)], wide()));
        }
        if !rest.is_empty() {
            return None;
        }
        if pair(a) {
            let input = || vec![p, Some(w)];
            if pair(ret)
                && match method {
                    "new" => (c(t) || bc(t)) && manual(out) == Some(t),
                    "from_raw" => raw(t) && bc(out),
                    "into_raw" => bc(t) && raw(out),
                    "new_unchecked" => {
                        raw(t)
                            && (non_null(out).is_some_and(cstr)
                                || adt(out, core, "Unique").is_some_and(|g| cstr(g.type_at(0))))
                    }
                    "into_inner" => c(t) && boxed(out).is_some_and(bytes),
                    "into_c_string" | "from" => bc(t) && c(out),
                    "into_boxed_c_str" => c(t) && bc(out),
                    _ => false,
                }
            {
                return Some((Identity, input(), wide()));
            }
            if c(t)
                && indirect(ret, 24)
                && vector(out)
                && matches!(method, "into_bytes" | "into_bytes_with_nul")
            {
                return Some((
                    IntoVec {
                        strip: method == "into_bytes",
                    },
                    input(),
                    vec(),
                ));
            }
            if c(t) && method == "into_string" && indirect(ret, 32) && mapped(out) {
                return Some((IntoString, input(), record(32)));
            }
        }
        if direct(a) {
            if method == "drop_in_place"
                && matches!(*t.kind(),ty::RawPtr(v,rustc_ast::Mutability::Mut) if utf(v))
                && out.is_unit()
            {
                return Some((DropUtf, vec![borrow(40, 8, true)], unit()));
            }
            if method == "from_raw"
                && matches!(*t.kind(),ty::RawPtr(v,rustc_ast::Mutability::Mut) if v==tcx.types.i8)
                && pair(ret)
                && c(out)
            {
                return Some((FromRaw, vec![p], wide()));
            }
            let (v, write) = reference(t)?;
            if matches!(method, "deref" | "deref_mut")
                && direct(ret)
                && manual(v).is_some_and(|m| (c(m) || bc(m)) && reference(out) == Some((m, write)))
            {
                return Some((Deref, vec![borrow(16, 0, write)], Returns::Thin(0)));
            }
            if write {
                return None;
            }
            if c(v)
                && pair(ret)
                && reference(out).is_some_and(|(v, w)| {
                    !w && (method == "as_bytes_with_nul" && bytes(v)
                        || method == "as_c_str" && cstr(v))
                })
            {
                return Some((
                    AsBytes,
                    vec![borrow(16, 0, false)],
                    Returns::Slice(1, false, Some(1)),
                ));
            }
            if method == "as_bytes"
                && is(v, "FromVecWithNulError")
                && pair(ret)
                && reference(out).is_some_and(|(b, m)| bytes(b) && !m)
            {
                return Some((
                    NulBytes,
                    vec![borrow(40, 24, false)],
                    Returns::Slice(1, false, Some(1)),
                ));
            }
            if method == "nul_position"
                && is(v, "NulError")
                && out == tcx.types.usize
                && direct(ret)
            {
                return Some((
                    Position,
                    vec![borrow(32, 8, false)],
                    Returns::Scalars(vec![w]),
                ));
            }
            if method == "utf8_error"
                && (utf(v) || into(v))
                && indirect(ret, 16)
                && adt(out, core, "Utf8Error").is_some()
            {
                let (n, at) = if utf(v) { (40, 8) } else { (32, 0) };
                return Some((
                    Error {
                        offset: n as i32 - 16,
                    },
                    vec![borrow(n, at, false)],
                    Returns::Aggregate(16),
                ));
            }
            if method == "source" && into(v) && pair(ret) && error_option(out) {
                return Some((Source, vec![borrow(32, 0, false)], Returns::OptionalError));
            }
        }
        if indirect(a, 24) && vector(t) {
            let arg = vec![owned(24, 8, false)];
            if matches!(method, "from_utf8" | "try_from") && indirect(ret, 40) && fr(out) {
                return Some((Validate, arg, record(40)));
            }
            if method == "from_vec_with_nul"
                && indirect(ret, 40)
                && result(out).is_some_and(|(s, e)| c(s) && is(e, "FromVecWithNulError"))
            {
                return Some((Checked, arg, record(40)));
            }
            if pair(ret)
                && c(out)
                && matches!(
                    method,
                    "from_vec_unchecked"
                        | "_from_vec_unchecked"
                        | "from_vec_with_nul_unchecked"
                        | "_from_vec_with_nul_unchecked"
                )
            {
                return Some((
                    BoxVec {
                        append: !method.contains("with_nul"),
                    },
                    arg,
                    wide(),
                ));
            }
        }
        if indirect(a, 40)
            && is(t, "FromVecWithNulError")
            && method == "into_bytes"
            && indirect(ret, 24)
            && vector(out)
        {
            return Some((RecoverNul, vec![owned(40, 24, false)], vec()));
        }
        if id.krate == alloc
            && method == "from_utf8_lossy_owned"
            && rest.is_empty()
            && indirect(a, 24)
            && vector(t)
            && indirect(ret, 24)
            && string(out)
        {
            return Some((LossyVec, vec![owned(24, 8, false)], vec()));
        }
        if indirect(a, 40) && utf(t) && indirect(ret, 24) {
            let arg = vec![owned(40, 8, false)];
            if method == "into_bytes" && vector(out) {
                return Some((Recover { tag: 48 }, arg, vec()));
            }
            if method == "into_utf8_lossy" && string(out) {
                return Some((LossyOwned, arg, vec()));
            }
        }
        if indirect(a, 32) {
            if is(t, "NulError") && method == "into_vec" && indirect(ret, 24) && vector(out) {
                return Some((Recover { tag: 32 }, vec![owned(32, 8, false)], vec()));
            }
            if into(t) && method == "into_cstring" && pair(ret) && c(out) {
                return Some((RecoverC, vec![owned(32, 0, false)], wide()));
            }
        }
        None
    };
    // Recognize only the pinned standard-library decoder pipelines. In
    // particular a same-sized user callback cannot be replaced by push.
    let utf16 = |item: ty::Instance<'tcx>, hidden: bool, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        use anka_vcode_probe::Utf16Op::*;
        let id = item.def_id();
        let alloc = tcx.lang_items().owned_box()?.krate;
        let core = tcx.get_diagnostic_item(rustc_span::sym::SliceIter)?.krate;
        if id.krate != core && id.krate != alloc {
            return None;
        }
        let name = tcx.opt_item_name(id);
        let method = name.as_ref().map_or("", |v| v.as_str());
        let adt = |t: ty::Ty<'tcx>, n: &str| {
            if let ty::Adt(d, g) = *t.kind()
                && d.did().krate == core
                && tcx.item_name(d.did()).as_str() == n
            {
                Some(g)
            } else {
                None
            }
        };
        let layout = |t| {
            tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                .ok()
        };
        let string = |t: ty::Ty<'tcx>| {
            t.ty_adt_def()
                .is_some_and(|d| tcx.is_lang_item(d.did(), rustc_hir::LangItem::String))
        };
        let err = |t| adt(t, "DecodeUtf16Error").is_some();
        let result = |t| {
            let g = adt(t, "Result")?;
            Some((g.type_at(0), g.type_at(1)))
        };
        let text = |t| result(t).is_some_and(|(o, e)| string(o) && err(e));
        let character = |t| result(t).is_some_and(|(o, e)| o == tcx.types.char && err(e));
        let residual = |t| result(t).is_some_and(|(o, e)| adt(o, "Infallible").is_some() && err(e));
        let reference = |t: ty::Ty<'tcx>, write: bool| {
            if let ty::Ref(_, v, m) = *t.kind()
                && m.is_mut() == write
            {
                Some(v)
            } else {
                None
            }
        };
        let closure = |t: ty::Ty<'tcx>, krate, parent: &str| {
            let ty::Closure(d, g) = *t.kind() else {
                return None;
            };
            if d.krate == krate && tcx.opt_item_name(tcx.parent(d))?.as_str() == parent {
                Some(g.as_closure().upvar_tys())
            } else {
                None
            }
        };
        let lossy = |t| {
            [
                "from_utf16_lossy",
                "from_utf16be_lossy",
                "from_utf16le_lossy",
            ]
            .iter()
            .any(|n| closure(t, alloc, n).is_some_and(|v| v.is_empty()))
        };
        let pushes = |t| matches!(closure(t,alloc,"extend").map(|v|v.as_slice()),Some([p]) if reference(*p,true).is_some_and(string));
        let each =
            |t| matches!(closure(t,core,"call").map(|v|v.as_slice()),Some([c]) if pushes(*c));
        let mapped = |t| matches!(closure(t,core,"map_fold").map(|v|v.as_slice()),Some([f,m]) if each(*f)&&lossy(*m));
        let wrapped =
            |t| matches!(closure(t,core,"wrap_mut_2").map(|v|v.as_slice()),Some([c]) if each(*c));
        let shunt_fold = |t| {
            matches!(closure(t,core,"try_fold").map(|v|v.as_slice()),Some([f,r]) if reference(*f,true).is_some_and(wrapped)&&reference(*r,true).and_then(|v|adt(v,"Option")).is_some_and(|g|residual(g.type_at(0))))
                && captures_of(t).is_some_and(|v| matches!(v.as_slice(), [(0, _), (8, _)]))
        };
        let direct =
            |a: &Arg<'tcx>| matches!(a.mode, PassMode::Direct(_)) && a.layout.size.bytes() == 8;
        let indirect = |a: &Arg<'tcx>, n| {
            matches!(
                a.mode,
                PassMode::Indirect {
                    meta_attrs: None,
                    on_stack: false,
                    ..
                }
            ) && a.layout.size.bytes() == n
                && a.layout.align.abi.bytes() == 8
        };
        let ignore = |a: &Arg<'tcx>| matches!(a.mode, PassMode::Ignore);
        let cast = |a: &Arg<'tcx>| {
            matches!(&a.mode,PassMode::Cast{pad_i32:false,cast} if cast.rest.unit.kind==rustc_abi::RegKind::Integer && cast.rest.total.bytes()==8 && cast.rest.unit.size==cast.rest.total && cast.prefix.iter().all(Option::is_none))
                && a.layout.size.bytes() == 8
        };
        let word = Scalar::Int(64, false);
        let unit = || Returns::Scalars(vec![]);
        let byte = || Returns::Scalars(vec![Scalar::Int(8, false)]);
        let vec = || Returns::Record(24, Scalar::VEC_FIELDS.to_vec());
        let desc = || intern_record(24, Scalar::VEC_FIELDS.to_vec());
        let string_ref = || Scalar::Closure(desc(), Some(true));
        let target = || Some(string_ref());
        // A by-reference fold closure contains tagged cells after its
        // logical fields. The wrapped push itself captures &mut String.
        let push_ref = || Scalar::Closure(intern_record(8, vec![(0, string_ref())]), Some(true));
        let pair_ref = || {
            Scalar::Closure(
                intern_record(16, vec![(0, push_ref()), (8, Scalar::MutAggregate(4))]),
                Some(true),
            )
        };

        let out = ret.layout.ty;
        if hidden {
            if method == "from_residual"
                && text(out)
                && indirect(ret, 24)
                && matches!(args,[a] if residual(a.layout.ty)&&a.layout.size.bytes()==2&&matches!(a.mode,PassMode::Direct(_)))
            {
                return Some((Residual, vec![Some(Scalar::Int(16, false))], vec()));
            }
            return None;
        }
        if method == "from_output"
            && text(out)
            && indirect(ret, 24)
            && matches!(args,[a] if indirect(a,24)&&string(a.layout.ty))
        {
            return Some((Output, vec![Some(Scalar::OwnedRecord(desc()))], vec()));
        }
        if method == "map_err"
            && let [a, f] = args
            && indirect(a, 24)
            && text(a.layout.ty)
            && ignore(f)
            && indirect(ret, 24)
            && let (o, e) = result(out)?
            && string(o)
            && e.ty_adt_def().is_some_and(|d| {
                d.did().krate == alloc && tcx.item_name(d.did()).as_str() == "FromUtf16Error"
            })
            && ["from_utf16be", "from_utf16le"]
                .iter()
                .any(|n| closure(f.layout.ty, alloc, n).is_some_and(|v| v.is_empty()))
        {
            return Some((MapError, vec![Some(Scalar::OwnedRecord(desc()))], vec()));
        }
        if id.krate == alloc
            && method == "from_wide"
            && indirect(ret, 32)
            && matches!(*out.kind(),ty::Adt(d,_) if d.did().krate==alloc&&tcx.item_name(d.did()).as_str()=="Wtf8Buf")
            && ret.layout.fields.offset(1).bytes() == 24
            && matches!(args,[a] if matches!(a.mode,PassMode::Pair(..))&&reference(a.layout.ty,false).is_some_and(|u|matches!(*u.kind(),ty::Slice(e) if e==tcx.types.u16)))
        {
            let mut fs = Scalar::VEC_FIELDS.to_vec();
            fs.push((24, Scalar::Int(8, false)));
            return Some((
                Wide,
                vec![Some(Scalar::SliceArg(2, 2, false))],
                Returns::Record(32, fs),
            ));
        }
        if id.krate == alloc
            && let [a] = args
            && matches!(a.mode, PassMode::Pair(..))
            && indirect(ret, 24)
            && let Some(slice) = reference(a.layout.ty, false)
            && let ty::Slice(e) = *slice.kind()
        {
            let strict = !method.ends_with("_lossy");
            let (width, big) = match method.strip_suffix("_lossy").unwrap_or(method) {
                "from_utf16" if e == tcx.types.u16 => (2, false),
                "from_utf16le" if e == tcx.types.u8 => (1, false),
                "from_utf16be" if e == tcx.types.u8 => (1, true),
                _ => return None,
            };
            if !strict && string(out)
                || strict
                    && result(out).is_some_and(|(o, e)| {
                        string(o)
                            && e.ty_adt_def().is_some_and(|d| {
                                d.did().krate == alloc
                                    && tcx.item_name(d.did()).as_str() == "FromUtf16Error"
                            })
                    })
            {
                return Some((
                    DecodeSlice {
                        big,
                        strict,
                        bytes: width == 1,
                    },
                    vec![Some(Scalar::SliceArg(width, width, false))],
                    vec(),
                ));
            }
        }
        // for_each::call and NeverShortCircuit::wrap_mut_2 each move
        // their sole capture by value. Neither adds indirection. Verify
        // both sides of the move, including the specific captured closure.
        if let [f] = args
            && direct(f)
            && direct(ret)
            && matches!(*out.kind(),ty::Closure(d,g) if tcx.parent(d)==id
                && g.as_closure().upvar_tys().as_slice()==[f.layout.ty])
            && ((method == "wrap_mut_2" && wrapped(out)) || (method == "call" && each(out)))
        {
            return Some((Capture, vec![target()], Returns::Thin(0)));
        }
        // The unit accumulator and NeverShortCircuit<()> occupy no
        // registers. A mutable closure receiver holds one tagged String
        // reference, whereas String::push receives the descriptor itself.
        if let [f, middle @ .., c] = args
            && direct(f)
            && ignore(ret)
            && c.layout.ty == tcx.types.char
            && c.layout.size.bytes() == 4
            && matches!(c.mode, PassMode::Direct(_))
            && let Some(t) = reference(f.layout.ty, true)
        {
            let ch = Some(Scalar::Int(32, false));
            if middle.is_empty() && method == "push" && string(t) && out.is_unit() {
                return Some((PushChar { captured: false }, vec![target(), ch], unit()));
            }
            if matches!(*t.kind(),ty::Closure(d,_) if d==id)
                && match middle {
                    [] => pushes(t) && out.is_unit(),
                    [z] if ignore(z) && z.layout.ty.is_unit() => {
                        each(t) && out.is_unit()
                            || wrapped(t)
                                && adt(out, "NeverShortCircuit")
                                    .is_some_and(|g| g.type_at(0).is_unit())
                    }
                    _ => false,
                }
            {
                return Some((
                    PushChar { captured: true },
                    vec![Some(push_ref()), ch],
                    unit(),
                ));
            }
        }
        if method == "map_fold"
            && let [m, f] = args
            && ignore(m)
            && lossy(m.layout.ty)
            && direct(f)
            && each(f.layout.ty)
            && direct(ret)
            && mapped(out)
        {
            return Some((Capture, vec![target()], Returns::Thin(0)));
        }
        if let [f, z, c] = args
            && direct(f)
            && ignore(z)
            && cast(c)
            && character(c.layout.ty)
            && let Some(t) = reference(f.layout.ty, true)
            && matches!(*t.kind(),ty::Closure(d,_) if d==id)
        {
            if mapped(t) && ignore(ret) {
                return Some((
                    Push { strict: false },
                    vec![Some(push_ref()), Some(word)],
                    unit(),
                ));
            }
            if shunt_fold(t) && adt(out, "ControlFlow").is_some() {
                return Some((
                    Push { strict: true },
                    vec![Some(pair_ref()), Some(word)],
                    byte(),
                ));
            }
        }
        // State is a protected slice Iter, followed by Option<u16>.
        // GenericShunt prefixes it with a separate residual reference.
        let decoder = |t| {
            let base = adt(t, "DecodeUtf16")?.type_at(0);
            let mut fields = Vec::new();
            record_fields(tcx, t, 0, 32, &mut fields)?;
            if fields
                != [
                    (0, Scalar::Iter(IterKind::Plain(2))),
                    (16, Scalar::Int(32, false)),
                ]
            {
                return None;
            }
            let l = layout(t)?;
            if l.size.bytes() != 24
                || l.fields.offset(0).bytes() != 0
                || l.fields.offset(1).bytes() != 16
            {
                return None;
            }
            let (it, big, bytes) = if let Some(g) = adt(base, "Cloned") {
                (g.type_at(0), false, false)
            } else {
                let g = adt(base, "Map")?;
                let ty::FnDef(d, _) = *g.type_at(1).kind() else {
                    return None;
                };
                if d.krate != core {
                    return None;
                }
                let big = match tcx.item_name(d).as_str() {
                    "from_be_bytes" => true,
                    "from_le_bytes" => false,
                    _ => return None,
                };
                (adt(g.type_at(0), "Copied")?.type_at(0), big, true)
            };
            if iter_type(tcx, it) != Some(Scalar::Iter(IterKind::Plain(2))) {
                return None;
            }
            let elem = adt(it, "Iter")?.type_at(1);
            if bytes {
                if !matches!(*elem.kind(),ty::Array(b,_) if b==tcx.types.u8) {
                    return None;
                }
            } else if elem != tcx.types.u16 {
                return None;
            }
            Some(big)
        };
        let [a, rest @ ..] = args else { return None };
        let extend =
            method == "extend" && direct(a) && reference(a.layout.ty, true).is_some_and(string);
        let factory = direct(a)
            && reference(a.layout.ty, true).is_some_and(|t| {
                matches!(*t.kind(),ty::Closure(d,_) if d==id)
                    && closure(t, core, "from_iter").is_some_and(|v| v.is_empty())
            });
        let arg = if extend || factory { rest.first()? } else { a };
        let by_ref = direct(arg);
        let t = if by_ref {
            reference(arg.layout.ty, method != "size_hint")?
        } else {
            arg.layout.ty
        };
        let (dec, shunt, map) = if let Some(g) = adt(t, "GenericShunt") {
            if !residual(g.type_at(2))
                || layout(t)?.fields.offset(0).bytes() != 8
                || layout(t)?.fields.offset(1).bytes() != 0
            {
                return None;
            }
            (g.type_at(1), true, false)
        } else if let Some(g) = adt(t, "Map") {
            if !lossy(g.type_at(1)) {
                return None;
            }
            (g.type_at(0), false, true)
        } else {
            (t, false, false)
        };
        let big = decoder(dec)?;
        let n = if shunt { 32 } else { 24 };
        if layout(t)?.size.bytes() != n || !by_ref && !indirect(arg, n) {
            return None;
        }
        let fields = || {
            let mut v = vec![];
            let base = if shunt {
                v.push((0, Scalar::MutAggregate(4)));
                8
            } else {
                0
            };
            v.push((base, Scalar::Iter(IterKind::Plain(2))));
            v.push((base + 16, Scalar::Int(32, false)));
            v
        };
        let key = intern_record(n as u32, fields());
        let it = Some(if by_ref {
            Scalar::Closure(key, Some(method != "size_hint"))
        } else {
            Scalar::OwnedRecord(key)
        });
        if (extend || factory) && rest.len() == 1 && !by_ref {
            if extend && ignore(ret) && (map || shunt) {
                return Some((
                    Append {
                        big,
                        shunt,
                        reverse: true,
                    },
                    vec![target(), it],
                    unit(),
                ));
            }
            if factory && shunt && indirect(ret, 24) && string(out) {
                return Some((
                    Collect {
                        big,
                        shunt,
                        strict: false,
                        factory: true,
                    },
                    vec![Some(Scalar::Zst(1, true)), it],
                    vec(),
                ));
            }
        }
        if by_ref && rest.is_empty() {
            if method == "next"
                && !shunt
                && !map
                && cast(ret)
                && character(adt(out, "Option")?.type_at(0))
            {
                return Some((Next { big }, vec![it], Returns::Scalars(vec![word])));
            }
            if method == "size_hint"
                && !map
                && indirect(ret, 24)
                && matches!(*out.kind(),ty::Tuple(g) if g.len()==2&&g[0]==tcx.types.usize&&adt(g[1],"Option")?.type_at(0)==tcx.types.usize)
            {
                return Some((Hint { shunt }, vec![it], Returns::Aggregate(24)));
            }
        }
        if !by_ref
            && indirect(ret, n)
            && (method == "into_iter" && rest.is_empty() && out == t
                || matches!(method, "map" | "new")
                    && matches!(rest,[f] if ignore(f)&&lossy(f.layout.ty)&&adt(out,"Map").is_some_and(|g|g.type_at(0)==t&&g.type_at(1)==f.layout.ty)))
        {
            return Some((
                Move { shunt },
                vec![it],
                Returns::Record(n as u32, fields()),
            ));
        }
        if !by_ref && indirect(ret, 24) {
            let strict = text(out) && !map && !shunt;
            if (strict || string(out) && (map || shunt))
                && (matches!(method, "collect" | "from_iter") && rest.is_empty()
                    || strict
                        && method == "try_process"
                        && matches!(rest,[f] if ignore(f)&&closure(f.layout.ty,core,"from_iter").is_some_and(|v|v.is_empty())))
            {
                return Some((
                    Collect {
                        big,
                        shunt,
                        strict,
                        factory: false,
                    },
                    vec![it],
                    vec(),
                ));
            }
        }
        if method == "try_fold"
            && by_ref
            && let [z, f] = rest
            && ignore(z)
        {
            if shunt && direct(f) && wrapped(f.layout.ty) && ignore(ret) {
                return Some((
                    Append {
                        big,
                        shunt,
                        reverse: false,
                    },
                    vec![it, target()],
                    unit(),
                ));
            }
            if !shunt
                && !map
                && matches!(f.mode, PassMode::Pair(..))
                && shunt_fold(f.layout.ty)
                && adt(out, "ControlFlow").is_some()
            {
                return Some((
                    TryFold { big },
                    vec![it, Some(push_ref()), Some(Scalar::MutAggregate(4))],
                    byte(),
                ));
            }
        }
        if !by_ref
            && ignore(ret)
            && match (method, rest) {
                ("for_each", [f]) => direct(f) && pushes(f.layout.ty) && (map || shunt),
                ("fold", [z, f]) => {
                    ignore(z)
                        && direct(f)
                        && if map || shunt {
                            each(f.layout.ty)
                        } else {
                            mapped(f.layout.ty)
                        }
                }
                _ => false,
            }
        {
            return Some((
                Append {
                    big,
                    shunt,
                    reverse: false,
                },
                vec![it, target()],
                unit(),
            ));
        }
        None
    };
    // Use the union of rustc's field offsets for the physical ABI.
    // Each distinct pointer position gets one sidecar cell, even if
    // several variants use it. Count the sidecar against local storage.
    let normalize_fields = |fields: &mut Vec<(u32, Scalar)>| {
        fields.sort_by_key(|&(pos, s)| {
            (
                pos,
                match s {
                    Scalar::Int(n, _) => n,
                    _ => 0,
                },
            )
        });
        fields.dedup();
    };
    // Rust's allocator results occupy different ABIs even when their
    // success payload is identical. Match both types and passing modes.
    let fallible = |item: ty::Instance<'tcx>, hidden: bool, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        use anka_vcode_probe::AllocOp::*;
        let id = item.def_id();
        let alloc_crate = tcx.lang_items().owned_box()?.krate;
        let alloc = id.krate == alloc_crate;
        let core = tcx.crate_name(id.krate).as_str() == "core";
        if !alloc && !core {
            return None;
        }
        let name = tcx.opt_item_name(id);
        let method = name.as_ref().map_or("", |n| n.as_str());
        let named = |t: ty::Ty<'tcx>, name: &str, is_alloc: bool| {
            t.ty_adt_def().is_some_and(|d| {
                let k = d.did().krate;
                (if is_alloc {
                    k == alloc_crate
                } else {
                    tcx.crate_name(k).as_str() == "core"
                }) && tcx.item_name(d.did()).as_str() == name
            })
        };
        let is_layout = |t: ty::Ty<'tcx>| {
            t.ty_adt_def()
                .is_some_and(|d| tcx.is_lang_item(d.did(), rustc_hir::LangItem::AllocLayout))
        };
        let layout = |t| {
            tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                .ok()
        };
        let global = |t: ty::Ty<'tcx>| {
            t.ty_adt_def()
                .is_some_and(|d| tcx.is_lang_item(d.did(), rustc_hir::LangItem::GlobalAlloc))
        };
        let result = |t: ty::Ty<'tcx>| {
            if let ty::Adt(d, g) = *t.kind()
                && tcx.is_diagnostic_item(rustc_span::sym::Result, d.did())
            {
                Some((g.type_at(0), g.type_at(1)))
            } else {
                None
            }
        };
        let bytes = |t: ty::Ty<'tcx>| matches!(*t.kind(),ty::Slice(e) if e==tcx.types.u8);
        let wide = |t| non_null(t).is_some_and(bytes);
        let thin = |t| non_null(t) == Some(tcx.types.u8);
        let error = |t| named(t, "AllocError", false);
        let reserve =
            |t| named(t, "TryReserveError", true) || named(t, "TryReserveErrorKind", true);
        let boxed = |t: ty::Ty<'tcx>| {
            if let ty::Adt(d, g) = *t.kind()
                && tcx.is_lang_item(d.did(), rustc_hir::LangItem::OwnedBox)
                && global(g.type_at(1))
            {
                Some(g.type_at(0))
            } else {
                None
            }
        };
        // The pinned Global implementation allocates once and returns
        // the nullable Box niche. No raw cast grants writable authority.
        if alloc
            && !hidden
            && method == "try_new_uninit_in"
            && let [a] = args
            && global(a.layout.ty)
            && matches!(a.mode, PassMode::Ignore)
            && let Some(imp) = tcx.inherent_impl_of_assoc(id)
            && let Some((ok, err)) = result(ret.layout.ty)
            && error(err)
            && tcx.type_of(imp).instantiate_identity().ty_adt_def() == ok.ty_adt_def()
            && let Some(cell) = boxed(ok)
            && let ty::Adt(def, g) = *cell.kind()
            && tcx.is_lang_item(def.did(), rustc_hir::LangItem::MaybeUninit)
            && g.type_at(0) == item.args.type_at(0)
            && matches!(ret.mode, PassMode::Direct(_))
            && ret.layout.size.bytes() == 8
            && matches!(
                ret.layout.variants,
                rustc_abi::Variants::Multiple {
                    tag_encoding: rustc_abi::TagEncoding::Niche { niche_start: 0, .. },
                    ..
                }
            )
        {
            let l = layout(cell)?;
            let size = u32::try_from(l.size.bytes()).ok()?;
            if size == 0 || !l.is_sized() {
                return None;
            }
            let mut fields = vec![];
            slots(&FullyMonomorphizedLayoutCx(tcx), l, 0, 48, &mut fields)?;
            normalize_fields(&mut fields);
            let count = fields.iter().filter(|(_, k)| *k == Scalar::Opaque).count() as u32;
            let mut align = u32::try_from(l.align.abi.bytes()).ok()?;
            let bytes = if count == 0 {
                size
            } else {
                align = align.max(16);
                anka_vcode_probe::Data::tag_offset(size, count)?
            };
            return Some((TryBox { bytes, align }, vec![], Returns::TaggedPointer));
        }
        let byte_box = |t| boxed(t).is_some_and(|b| bytes(b) || named(b, "CStr", false));
        let rc = |t: ty::Ty<'tcx>| matches!(*t.kind(),ty::RawPtr(p,rustc_ast::Mutability::Mut) if (named(p,"RcInner",true)||named(p,"ArcInner",true)) && matches!(*p.kind(),ty::Adt(_,g) if bytes(g.type_at(0))));
        let direct =
            |a: &Arg<'tcx>| matches!(a.mode, PassMode::Direct(_)) && a.layout.size.bytes() == 8;
        let word = |a: &Arg<'tcx>| direct(a) && a.layout.ty == tcx.types.usize;
        let pair =
            |a: &Arg<'tcx>| matches!(a.mode, PassMode::Pair(..)) && a.layout.size.bytes() == 16;
        let indirect = |a: &Arg<'tcx>| {
            matches!(
                a.mode,
                PassMode::Indirect {
                    meta_attrs: None,
                    on_stack: false,
                    ..
                }
            ) && a.layout.size.bytes() == 24
                && a.layout.align.abi.bytes() == 8
        };
        let ignored = |a: &Arg<'tcx>| matches!(a.mode, PassMode::Ignore);
        let layout_arg = |a: &Arg<'tcx>| {
            pair(a)
                && is_layout(a.layout.ty)
                && a.layout.fields.offset(0).bytes() == 8
                && a.layout.fields.offset(1).bytes() == 0
        };
        // Only fuse the pinned closures. In particular a user map_err
        // with the same return type must still run its own Rust body.
        let capture = |a: &Arg<'tcx>, parent: &str| {
            let ty::Closure(d, g) = *a.layout.ty.kind() else {
                return None;
            };
            if d.krate != alloc_crate || tcx.opt_item_name(tcx.parent(d))?.as_str() != parent {
                return None;
            }
            let fields = g.as_closure().upvar_tys();
            if fields.is_empty() && ignored(a) {
                return Some(tcx.types.unit);
            }
            if fields.len() == 1
                && direct(a)
                && let ty::Ref(_, v, rustc_ast::Mutability::Not) = *fields.iter().next()?.kind()
            {
                Some(v)
            } else {
                None
            }
        };
        let int = Scalar::Int(64, false);
        let w = Some(int);
        let p = Some(Scalar::Opaque);
        let s = Some(Scalar::NullableMutView);
        let base = || Returns::Scalars(vec![Scalar::Opaque, int]);
        let nullable = || Returns::NullableView(true, 1);
        let words = || Returns::Scalars(vec![int, int]);
        let fields = || vec![(0, int), (8, Scalar::ResultView(true)), (16, int)];
        let tagged = || Returns::Record(24, fields());
        let owned = || Some(Scalar::OwnedRecord(intern_record(24, fields())));
        let out = ret.layout.ty;
        // The pinned ArcInner<usize> is repr(C), two AtomicUsize
        // counters followed by a word with no drop glue.
        if !hidden
            && let [a] = args
            && direct(a)
        {
            if alloc && method == "new" && word(a) && direct(ret) && word_arc(out) {
                return Some((NewArc, vec![w], Returns::Thin(8)));
            }
            let unit = || Returns::Scalars(vec![]);
            if alloc
                && let ty::Ref(_, t, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                && direct(ret)
            {
                if method == "downgrade" && word_arc(t) && word_weak(out) {
                    return Some((Downgrade, vec![p], Returns::Thin(8)));
                }
                if method == "upgrade" && word_weak(t) && opt_inner(out).is_some_and(word_arc) {
                    return Some((Upgrade, vec![p], Returns::Thin(8)));
                }
            }
            if ignored(ret) && out == tcx.types.unit {
                let t = match *a.layout.ty.kind() {
                    ty::Ref(_, t, rustc_ast::Mutability::Mut)
                        if alloc && matches!(method, "drop" | "drop_slow") =>
                    {
                        Some(t)
                    }
                    ty::RawPtr(t, rustc_ast::Mutability::Mut)
                        if core && method == "drop_in_place" =>
                    {
                        Some(t)
                    }
                    _ => None,
                };
                if let Some(t) = t {
                    if word_arc(t) {
                        return Some((
                            if method == "drop_slow" {
                                WeakRelease
                            } else {
                                StrongRelease
                            },
                            vec![p],
                            unit(),
                        ));
                    }
                    if word_weak(t)
                        || (named(t, "Weak", true)
                            && matches!(*t.kind(),ty::Adt(def,g) if tcx.opt_item_name(tcx.parent(def.did())).is_some_and(|m|m.as_str()=="sync") && g.type_at(0)==tcx.types.usize && matches!(*g.type_at(1).kind(),ty::Ref(_,v,_) if global(v))))
                    {
                        return Some((WeakRelease, vec![p], unit()));
                    }
                }
            }
            if alloc
                && method == "checked_increment"
                && word(a)
                && pair(ret)
                && opt_inner(out) == Some(tcx.types.usize)
                && tcx
                    .opt_item_name(tcx.parent(id))
                    .is_some_and(|n| n.as_str() == "upgrade")
            {
                return Some((CheckedIncrement, vec![w], words()));
            }
        }
        if (core || alloc)
            && method == "deallocate"
            && !hidden
            && ignored(ret)
            && let [a, b, l] = args
            && direct(a)
            && direct(b)
            && thin(b.layout.ty)
            && layout_arg(l)
            && matches!(*a.layout.ty.kind(),ty::Ref(_,r,_) if matches!(*r.kind(),ty::Ref(_,t,_) if global(t)))
        {
            return Some((
                Bytes(anka_vcode_probe::ByteOp::GlobalFree),
                vec![p, p, w, w],
                Returns::Scalars(vec![]),
            ));
        }
        // RcInner<[u8]> and RcInner<Wtf8> have the same byte tail.
        // Keep the tail type exact until Rust explicitly casts a raw pointer.
        let rc_ops = || {
            let core_id = tcx.get_diagnostic_item(rustc_span::sym::NonNull)?.krate;
            if id.krate != core_id && id.krate != alloc_crate {
                return None;
            }
            let tail = |t: ty::Ty<'tcx>| {
                bytes(t)
                    || matches!(*t.kind(),ty::Adt(d,_) if d.did().krate==core_id && tcx.item_name(d.did()).as_str()=="Wtf8")
            };
            let inner = |t: ty::Ty<'tcx>| {
                let ty::Adt(d, g) = *t.kind() else {
                    return None;
                };
                if !(named(t, "RcInner", true) || named(t, "ArcInner", true))
                    || !d.repr().c()
                    || !tail(g.type_at(0))
                {
                    return None;
                }
                let l = layout(t)?;
                if l.align.abi.bytes() != 8
                    || l.fields.count() != 3
                    || (0..3).any(|i| l.fields.offset(i).bytes() != 8 * i as u64)
                {
                    return None;
                }
                Some(g.type_at(0))
            };
            let owner = |t: ty::Ty<'tcx>| match *t.kind() {
                ty::Adt(_, g)
                    if (named(t, "Rc", true) || named(t, "Arc", true))
                        && global(g.type_at(1))
                        && tail(g.type_at(0)) =>
                {
                    Some(g.type_at(0))
                }
                _ => None,
            };
            let raw = |t: ty::Ty<'tcx>, write| match *t.kind() {
                ty::RawPtr(v, m) if m.is_mut() == write => Some(v),
                _ => None,
            };
            let [a, rest @ ..] = args else { return None };
            let t = a.layout.ty;
            let wide_args = || vec![p, w];
            if method == "new_unchecked"
                && pair(a)
                && pair(ret)
                && rest.is_empty()
                && let Some(v) = raw(t, true)
                && inner(v).is_some()
                && non_null(out) == Some(v)
            {
                return Some((UniqueBytes, wide_args(), base()));
            }
            if hidden {
                return None;
            }
            if pair(a) && rest.is_empty() && raw(t, false).and_then(inner).is_some() {
                return match method {
                    "for_value_raw" if layout_arg(ret) => Some((RcLayout, wide_args(), words())),
                    "size_of_val_raw" if word(ret) => {
                        Some((RcSize, wide_args(), Returns::Scalars(vec![int])))
                    }
                    "align_of_val_raw" if word(ret) => {
                        Some((RcAlign, wide_args(), Returns::Scalars(vec![int])))
                    }
                    _ => None,
                };
            }
            if method == "deref"
                && rest.is_empty()
                && direct(a)
                && direct(ret)
                && let ty::Ref(_, m, rustc_ast::Mutability::Not) = *t.kind()
                && let ty::Adt(d, g) = *m.kind()
                && tcx.is_lang_item(d.did(), rustc_hir::LangItem::ManuallyDrop)
                && owner(g.type_at(0)).is_some()
                && matches!(*out.kind(),ty::Ref(_,v,rustc_ast::Mutability::Not) if v==g.type_at(0))
            {
                return Some((UniqueBytes, vec![p], Returns::Thin(0)));
            }
            if !pair(ret) {
                return None;
            }
            if raw(out, true).and_then(inner).is_some_and(bytes) {
                if method == "initialize_arcinner"
                    && alloc
                    && wide(t)
                    && pair(a)
                    && let [l, f] = rest
                    && layout_arg(l)
                    && capture(f, "allocate_for_slice") == Some(tcx.types.usize)
                {
                    return Some((
                        InitArc,
                        vec![p, w, w, w, Some(Scalar::Aggregate(8))],
                        base(),
                    ));
                }
                if method == "allocate_for_slice" && rest.is_empty() && word(a) {
                    return Some((RcAllocate, vec![w], base()));
                }
                if direct(a)
                    && capture(a, "allocate_for_slice") == Some(tcx.types.usize)
                    && matches!(*t.kind(),ty::Closure(d,_) if d==id)
                    && matches!(rest,[b] if direct(b)&&raw(b.layout.ty,true)==Some(tcx.types.u8))
                {
                    return Some((RcAttach, vec![Some(Scalar::Aggregate(8)), p], base()));
                }
            }
            if rest.is_empty() {
                if method == "as_ptr"
                    && pair(a)
                    && let Some(v) = non_null(t)
                    && inner(v).is_some()
                    && raw(out, true) == Some(v)
                {
                    return Some((UniqueBytes, wide_args(), base()));
                }
                if method == "new"
                    && pair(a)
                    && owner(t).is_some()
                    && matches!(*out.kind(),ty::Adt(d,g) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::ManuallyDrop)&&g.type_at(0)==t)
                {
                    return Some((UniqueBytes, wide_args(), base()));
                }
                if let Some(v) = raw(out, false)
                    && tail(v)
                {
                    if method == "into_raw" && pair(a) && owner(t) == Some(v) {
                        return Some((RcTail, wide_args(), base()));
                    }
                    if method == "as_ptr"
                        && direct(a)
                        && matches!(*t.kind(),ty::Ref(_,e,rustc_ast::Mutability::Not) if owner(e)==Some(v))
                    {
                        let fields = vec![(0, Scalar::Opaque), (8, int)];
                        return Some((
                            RcBorrow,
                            vec![Some(Scalar::Closure(
                                intern_record(16, fields),
                                Some(false),
                            ))],
                            base(),
                        ));
                    }
                }
            }
            let v = owner(out)?;
            if !pair(a) {
                return None;
            }
            if rest.is_empty()
                && matches!(*t.kind(),ty::Ref(_,e,rustc_ast::Mutability::Not) if e==v)
                && (bytes(v) && matches!(method, "from" | "from_slice" | "copy_from_slice")
                    || !bytes(v) && matches!(method, "into_rc" | "into_arc"))
            {
                return Some((RcCopy, vec![Some(Scalar::SliceArg(1, 1, false))], base()));
            }
            let in_global = matches!(rest,[z] if ignored(z)&&global(z.layout.ty));
            let constructor = match method.strip_suffix("_in") {
                Some(name) if in_global => name,
                None if rest.is_empty() => method,
                _ => return None,
            };
            match constructor {
                "from_ptr" if raw(t, true).and_then(inner) == Some(v) => {
                    Some((RcInner, wide_args(), base()))
                }
                "from_inner" if non_null(t).and_then(inner) == Some(v) => {
                    Some((RcInner, wide_args(), base()))
                }
                "from_raw" if raw(t, false) == Some(v) => Some((RcRecover, wide_args(), base())),
                _ => None,
            }
        };
        if let Some(class) = rc_ops() {
            return Some(class);
        }
        // Unique is transparent over NonNull. Its ownership marker has
        // no ABI lane. Raw construction does not read or validate bytes.
        if tcx
            .get_diagnostic_item(rustc_span::sym::NonNull)
            .is_some_and(|nn| nn.krate == id.krate)
        {
            let unique = |t: ty::Ty<'tcx>| match *t.kind() {
                ty::Adt(d, g)
                    if d.did().krate == id.krate
                        && tcx.item_name(d.did()).as_str() == "Unique"
                        && d.repr().transparent() =>
                {
                    Some(g.type_at(0))
                }
                _ => None,
            };
            let raw = |t: ty::Ty<'tcx>| match *t.kind() {
                ty::RawPtr(v, rustc_ast::Mutability::Mut) => Some(v),
                _ => None,
            };
            let byte = tcx.types.u8;
            let byte_view = |v: ty::Ty<'tcx>| {
                if bytes(v) || v.is_str() {
                    return true;
                }
                let ty::Slice(e) = *v.kind() else {
                    return false;
                };
                matches!(*e.kind(), ty::Adt(d, g)
                    if tcx.is_lang_item(d.did(), rustc_hir::LangItem::MaybeUninit)
                        && g.type_at(0) == byte)
            };
            let dst = unique(out);
            if method == "dangling"
                && args.is_empty()
                && !hidden
                && direct(ret)
                && let Some(v) = dst
                && let ty::Array(e, n) = *v.kind()
                && e == byte
                && n.try_to_target_usize(tcx) == Some(0)
            {
                return Some((DanglingBytes, vec![], Returns::Thin(0)));
            }
            if let [a] = args {
                let t = a.layout.ty;
                let src = unique(t);
                // A cast discards metadata only. The protected base
                // retains its original bounds and rights.
                if method == "cast"
                    && !hidden
                    && direct(ret)
                    && dst == Some(byte)
                    && pair(a)
                    && src.is_some_and(bytes)
                {
                    return Some((UniqueBytes, vec![p, w], Returns::Thin(0)));
                }
                if direct(a)
                    && direct(ret)
                    && match method {
                        "cast" => src == Some(byte) && dst == src,
                        "new_unchecked" => dst == Some(byte) && raw(t) == dst,
                        "from_non_null" => thin(t) && dst == Some(byte),
                        "as_non_null_ptr" | "into" => src == Some(byte) && thin(out),
                        "from" => thin(t) && dst == Some(byte) || src == Some(byte) && thin(out),
                        _ => false,
                    }
                {
                    return Some((UniqueBytes, vec![p], Returns::Thin(0)));
                }
                if pair(a)
                    && pair(ret)
                    && match method {
                        "new_unchecked" => dst.is_some_and(byte_view) && raw(t) == dst,
                        "as_ptr" => src.is_some_and(bytes) && raw(out) == src,
                        _ => false,
                    }
                {
                    return Some((UniqueBytes, vec![p, w], base()));
                }
            }
        }
        // The pinned Global byte owners share the Vec descriptor. Check
        // both the owner and the Rust argument modes before selecting a leaf.
        let byte_op = || {
            use anka_vcode_probe::ByteOp as B;
            let is = |t, n| named(t, n, true);
            let byte_owner = |t: ty::Ty<'tcx>, n| {
                is(t, n)
                    && matches!(*t.kind(),ty::Adt(_,g) if g.type_at(0)==tcx.types.u8&&global(g.type_at(1)))
            };
            let uninit_bytes = |v: ty::Ty<'tcx>| {
                let ty::Slice(e) = *v.kind() else {
                    return false;
                };
                matches!(*e.kind(), ty::Adt(d, g)
                    if tcx.is_lang_item(d.did(), rustc_hir::LangItem::MaybeUninit)
                        && g.type_at(0) == tcx.types.u8)
            };
            let vector = |t| byte_owner(t, "Vec");
            let raw = |t| byte_owner(t, "RawVec");
            let string = |t: ty::Ty<'tcx>| {
                t.ty_adt_def()
                    .is_some_and(|d| tcx.is_lang_item(d.did(), rustc_hir::LangItem::String))
            };
            let owner = |t| vector(t) || string(t);
            let bytebox = |t| boxed(t).is_some_and(bytes);
            let manual = |t: ty::Ty<'tcx>| match *t.kind() {
                ty::Adt(d, g) if tcx.is_lang_item(d.did(), rustc_hir::LangItem::ManuallyDrop) => {
                    Some(g.type_at(0))
                }
                _ => None,
            };
            let reference = |t: ty::Ty<'tcx>| match *t.kind() {
                ty::Ref(_, v, m) => Some((v, m.is_mut())),
                _ => None,
            };
            let unit = || Returns::Scalars(vec![]);
            let scalar = || Returns::Scalars(vec![int]);
            let flag = Scalar::Int(8, false);
            let status = || Returns::Scalars(vec![flag]);
            let void = out.is_unit() && ignored(ret);
            if !hidden
                && void
                && let [a] = args
                && pair(a)
                && let ty::RawPtr(t, m) = *a.layout.ty.kind()
                && m.is_mut()
                && matches!(item.def,ty::InstanceKind::DropGlue(_,Some(v)) if v==t)
                && matches!(t.kind(), ty::Dynamic(..))
            {
                return Some((
                    B::DropDyn,
                    vec![Some(Scalar::DynData(true)), Some(Scalar::VTable)],
                    unit(),
                ));
            }
            let vector_ret = || Returns::Record(24, Scalar::VEC_FIELDS.to_vec());
            let raw_ret = || Returns::Scalars(vec![int, Scalar::Opaque]);
            let borrow = |size, write| {
                Some(Scalar::Closure(
                    intern_record(
                        size,
                        if size == 24 {
                            Scalar::VEC_FIELDS.to_vec()
                        } else {
                            vec![(0, int), (8, Scalar::Opaque)]
                        },
                    ),
                    Some(write),
                ))
            };
            let box_ref = |write| {
                Some(Scalar::Closure(
                    intern_record(16, vec![(0, Scalar::Opaque), (8, int)]),
                    Some(write),
                ))
            };
            let owned = || {
                Some(Scalar::OwnedRecord(intern_record(
                    24,
                    Scalar::VEC_FIELDS.to_vec(),
                )))
            };
            let slice = Some(Scalar::SliceArg(1, 1, false));
            if !hidden
                && method == "default"
                && args.is_empty()
                && is(out, "ByteString")
                && indirect(ret)
            {
                return Some((B::EmptyVec, vec![], vector_ret()));
            }
            let cow = |v: ty::Ty<'tcx>| {
                is(v, "Cow")
                    && matches!(*v.kind(),ty::Adt(_,g) if g.type_at(1).is_str())
                    && layout(v).is_some_and(|l| l.size.bytes() == 24)
            };
            if !hidden && let [arg, tail @ ..] = args {
                let t = arg.layout.ty;
                if indirect(arg)
                    && cow(t)
                    && tail.is_empty()
                    && indirect(ret)
                    && string(out)
                    && matches!(method, "into_owned" | "from")
                {
                    return Some((B::CowOwn, vec![owned()], vector_ret()));
                }
                if direct(arg)
                    && let Some((v, m)) = reference(t)
                {
                    if tail.is_empty()
                        && m
                        && method == "to_mut"
                        && direct(ret)
                        && is(v, "Cow")
                        && matches!(*v.kind(),ty::Adt(_,g) if matches!(*g.type_at(1).kind(),ty::Slice(u) if u==tcx.types.u8))
                        && layout(v).is_some_and(|l| l.size.bytes() == 24)
                        && reference(out).is_some_and(|(e, m)| m && vector(e))
                    {
                        return Some((B::CowMut, vec![borrow(24, true)], Returns::Thin(0)));
                    }
                    if cow(v) {
                        let r = borrow(24, m);
                        if tail.is_empty()
                            && !m
                            && method == "deref"
                            && pair(ret)
                            && reference(out) == Some((tcx.types.str_, false))
                        {
                            return Some((B::CowView, vec![r], Returns::Slice(1, false, Some(1))));
                        }
                        if tail.is_empty()
                            && m
                            && method == "to_mut"
                            && direct(ret)
                            && reference(out).is_some_and(|(e, m)| m && string(e))
                        {
                            return Some((B::CowMut, vec![r], Returns::Thin(0)));
                        }
                        if m && method == "add_assign"
                            && void
                            && let [b] = tail
                        {
                            if pair(b) && reference(b.layout.ty) == Some((tcx.types.str_, false)) {
                                return Some((B::CowAppend, vec![r, slice], unit()));
                            }
                            if indirect(b) && cow(b.layout.ty) {
                                return Some((B::CowAdd, vec![r, owned()], unit()));
                            }
                        }
                    }
                    if m && method == "drop"
                        && void
                        && tail.is_empty()
                        && is(v, "SetLenOnDrop")
                        && let ty::Adt(d, g) = *v.kind()
                        && let l = layout(v)?
                        && l.size.bytes() == 24
                        && l.fields.count() == 3
                        && (0..3).all(|i| l.fields.offset(i).bytes() == 8 * i as u64)
                        && reference(d.non_enum_variant().fields.iter().next()?.ty(tcx, g))
                            .is_some_and(|(s, m)| m && string(s))
                    {
                        let fields = vec![(0, Scalar::Opaque), (8, int), (16, int)];
                        return Some((
                            B::RetainLen,
                            vec![Some(Scalar::Closure(intern_record(24, fields), Some(true)))],
                            unit(),
                        ));
                    }
                }
            }

            let wt = |t| {
                is(t, "Wtf8Buf")
                    && layout(t).is_some_and(|l| {
                        l.size.bytes() == 32
                            && l.fields.offset(0).bytes() == 0
                            && l.fields.offset(1).bytes() == 24
                    })
            };
            let wt_fields = || {
                let mut fs = Scalar::VEC_FIELDS.to_vec();
                fs.push((24, flag));
                fs
            };
            let wt_ret = || Returns::Record(32, wt_fields());
            let wt_box = |t| boxed(t).is_some_and(|b| named(b, "Wtf8", false));
            let by_mem = |a: &Arg<'tcx>| {
                matches!(
                    a.mode,
                    PassMode::Indirect {
                        meta_attrs: None,
                        on_stack: false,
                        ..
                    }
                ) && a.layout.size.bytes() == 32
            };
            if !hidden && alloc {
                if args.is_empty() && method == "empty_box" && pair(ret) && wt_box(out) {
                    return Some((B::EmptyBox, vec![], base()));
                }
                if let [a, rest @ ..] = args {
                    let t = a.layout.ty;
                    if rest.is_empty() && by_mem(ret) && wt(out) {
                        if word(a) && method == "with_capacity" {
                            return Some((B::WtfCapacity, vec![w], wt_ret()));
                        }
                        if pair(a) && method == "from_box" && wt_box(t) {
                            return Some((B::WtfBox, vec![p, w], wt_ret()));
                        }
                    }
                    if rest.is_empty() && by_mem(a) && wt(t) {
                        let src = vec![Some(Scalar::OwnedRecord(intern_record(32, wt_fields())))];
                        if method == "into_string_lossy" && indirect(ret) && string(out) {
                            return Some((B::WtfLossy, src, vector_ret()));
                        }
                        if method == "into_string"
                            && by_mem(ret)
                            && result(out).is_some_and(|(o, e)| string(o) && e == t)
                            && let rustc_abi::Variants::Multiple {
                                tag_encoding:
                                    rustc_abi::TagEncoding::Niche {
                                        niche_start: 9223372036854775808,
                                        untagged_variant,
                                        ..
                                    },
                                variants,
                                ..
                            } = &ret.layout.variants
                            && untagged_variant.as_u32() == 1
                            && variants.iter().next()?.fields.offset(0).bytes() == 8
                        {
                            return Some((
                                B::WtfResult,
                                src,
                                Returns::Record(
                                    32,
                                    vec![(0, int), (8, Scalar::UnionData), (16, int), (24, int)],
                                ),
                            ));
                        }
                    }
                    if let Some((v, m)) = reference(t) {
                        if direct(a) && wt(v) {
                            if !m
                                && rest.is_empty()
                                && method == "as_known_utf8"
                                && pair(ret)
                                && named(out, "Option", false)
                                && matches!(*out.kind(),ty::Adt(_,g) if reference(g.type_at(0))==Some((tcx.types.str_,false)))
                            {
                                return Some((
                                    B::WtfKnown,
                                    vec![p],
                                    Returns::NullableView(false, 1),
                                ));
                            }
                            if m && void
                                && method == "push_code_point_unchecked"
                                && matches!(rest,[c] if matches!(c.mode,PassMode::Direct(_))&&c.layout.size.bytes()==4&&named(c.layout.ty,"CodePoint",false))
                            {
                                let dst = Some(Scalar::Closure(
                                    intern_record(32, wt_fields()),
                                    Some(true),
                                ));
                                return Some((
                                    B::WtfPush,
                                    vec![dst, Some(Scalar::Int(32, false))],
                                    unit(),
                                ));
                            }
                        }
                        if pair(a) && !m && named(v, "Wtf8", false) {
                            if rest.is_empty() {
                                if method == "to_owned" && wt(out) && by_mem(ret) {
                                    return Some((B::WtfOwned, vec![slice], wt_ret()));
                                }
                                if method == "to_string_lossy"
                                    && indirect(ret)
                                    && is(out, "Cow")
                                    && matches!(*out.kind(),ty::Adt(_,g) if g.type_at(1).is_str())
                                {
                                    return Some((
                                        B::WtfBorrow,
                                        vec![slice],
                                        Returns::Record(
                                            24,
                                            vec![(0, int), (8, Scalar::UnionData), (16, int)],
                                        ),
                                    ));
                                }
                                if method == "into_box" && pair(ret) && wt_box(out) {
                                    return Some((B::CloneBox, vec![slice], base()));
                                }
                            }
                            if method == "clone_into"
                                && void
                                && matches!(rest,[dst] if direct(dst)&&reference(dst.layout.ty).is_some_and(|(u,m)|m&&wt(u)))
                            {
                                let dst = Some(Scalar::Closure(
                                    intern_record(32, wt_fields()),
                                    Some(true),
                                ));
                                return Some((B::WtfClone, vec![slice, dst], unit()));
                            }
                        }
                    }
                }
            }

            let byte_or_empty = |v: ty::Ty<'tcx>| {
                v == tcx.types.u8
                    || matches!(*v.kind(),ty::Array(e,n) if e==tcx.types.u8&&n.try_to_target_usize(tcx)==Some(0))
            };
            if core && direct(ret) && !hidden {
                if let Some(v) = non_null(out)
                    && byte_or_empty(v)
                {
                    if method == "dangling" && args.is_empty() {
                        return Some((B::Sentinel, vec![], Returns::Thin(0)));
                    }
                    if let [a] = args {
                        if method == "dangling"
                            && direct(a)
                            && reference(a.layout.ty).is_some_and(|(t, m)| !m && is_layout(t))
                            && v == tcx.types.u8
                        {
                            return Some((
                                B::LayoutSentinel,
                                vec![Some(Scalar::Ref {
                                    bits: 128,
                                    mutable: false,
                                })],
                                Returns::ThinCast(1, true),
                            ));
                        }
                        if method == "without_provenance"
                            && direct(a)
                            && named(a.layout.ty, "NonZero", false)
                            && matches!(*a.layout.ty.kind(),ty::Adt(_,g) if g.type_at(0)==tcx.types.usize)
                        {
                            return Some((
                                B::AddressOnly(true),
                                vec![w],
                                Returns::ThinCast(1, true),
                            ));
                        }
                    }
                }
                if let [a] = args
                    && word(a)
                    && let ty::RawPtr(e, m) = *out.kind()
                    && byte_or_empty(e)
                    && method
                        == if m.is_mut() {
                            "without_provenance_mut"
                        } else {
                            "without_provenance"
                        }
                {
                    return Some((
                        B::AddressOnly(false),
                        vec![w],
                        Returns::ThinCast(1, m.is_mut()),
                    ));
                }
            }
            if let [a] = args
                && let ty::RawPtr(v, m) = *a.layout.ty.kind()
            {
                if core
                    && method == "read"
                    && global(v)
                    && out == v
                    && direct(a)
                    && ignored(ret)
                    && !m.is_mut()
                {
                    return Some((B::ReadGlobal, vec![p], unit()));
                }
                if core && m.is_mut() && method == "new_unchecked" && non_null(out) == Some(v) {
                    if v == tcx.types.u8 && direct(a) && direct(ret) {
                        return Some((B::CheckedPointer, vec![p], Returns::Thin(0)));
                    }
                    if pair(a) && pair(ret) && (v.is_str() || uninit_bytes(v)) {
                        return Some((B::CheckedPointer, vec![p, w], base()));
                    }
                }
                if core
                    && m.is_mut()
                    && method == "new"
                    && v == tcx.types.u8
                    && direct(a)
                    && direct(ret)
                    && named(out, "Option", false)
                    && matches!(*out.kind(),ty::Adt(_,g) if non_null(g.type_at(0))==Some(v))
                {
                    return Some((B::Identity, vec![p], Returns::Thin(0)));
                }
            }
            if !hidden && void {
                if core
                    && method == "write_bytes"
                    && let [a, c, n] = args
                    && direct(a)
                    && matches!(*a.layout.ty.kind(),ty::RawPtr(v,rustc_ast::Mutability::Mut) if v==tcx.types.u8)
                    && c.layout.ty == tcx.types.u8
                    && word(n)
                {
                    return Some((
                        B::Fill,
                        vec![Some(Scalar::Thin(1, true)), Some(flag), w],
                        unit(),
                    ));
                }
                if alloc
                    && method == "deallocate"
                    && let [a, b, l] = args
                    && direct(a)
                    && reference(a.layout.ty).is_some_and(|(e, m)| !m && global(e))
                    && direct(b)
                    && non_null(b.layout.ty) == Some(tcx.types.u8)
                    && layout_arg(l)
                {
                    return Some((
                        B::GlobalFree,
                        vec![Some(Scalar::Zst(1, false)), p, w, w],
                        unit(),
                    ));
                }
                if alloc
                    && method == "do_reserve_and_handle"
                    && let [a, n, m, l] = args
                    && direct(a)
                    && word(n)
                    && word(m)
                    && layout_arg(l)
                    && let Some((v, true)) = reference(a.layout.ty)
                    && is(v, "RawVecInner")
                    && matches!(*v.kind(),ty::Adt(_,g) if global(g.type_at(0)))
                    && layout(v)?.size.bytes() == 16
                {
                    return Some((
                        B::Reserve {
                            vec: false,
                            erased: true,
                            exact: false,
                        },
                        vec![borrow(16, true), w, w, w, w],
                        unit(),
                    ));
                }
            }

            if method == "default" && args.is_empty() && pair(ret) && bytebox(out) {
                return Some((B::EmptyBox, vec![], base()));
            }
            let [a, rest @ ..] = args else { return None };
            let t = a.layout.ty;
            // Box cloning disarms this guard once the payload is initialized.
            // None is encoded by zero layout alignment, with no live pointers.
            if !hidden
                && rest.is_empty()
                && named(t, "Option", false)
                && matches!(
                    a.mode,
                    PassMode::Indirect {
                        meta_attrs: None,
                        on_stack: false,
                        ..
                    }
                )
                && a.layout.size.bytes() == 32
                && let ty::Adt(_, args) = *t.kind()
                && let guard = args.type_at(0)
                && is(guard, "DeallocDropGuard")
                && let ty::Adt(def, g) = *guard.kind()
                && g.len() == 2
                && global(g.type_at(1))
                && let rustc_abi::Variants::Multiple {
                    tag,
                    tag_field,
                    tag_encoding:
                        rustc_abi::TagEncoding::Niche {
                            untagged_variant,
                            niche_start: 0,
                            ..
                        },
                    ..
                } = &a.layout.variants
                && untagged_variant.as_u32() == 1
                && matches!(
                    tag.primitive(),
                    rustc_abi::Primitive::Int(rustc_abi::Integer::I64, false)
                )
                && a.layout.fields.offset((*tag_field).into()).bytes() == 0
            {
                let l = layout(guard)?;
                let mut members = def.non_enum_variant().fields.iter().map(|f| f.ty(tcx, g));
                let alloc_layout = members.next()?;
                if l.fields.count() != 3
                    || l.fields.offset(0).bytes() != 0
                    || l.fields.offset(1).bytes() != 16
                    || l.fields.offset(2).bytes() != 24
                    || !is_layout(alloc_layout)
                    || layout(alloc_layout)?.fields.offset(1).bytes() != 0
                    || reference(members.next()?) != Some((g.type_at(1), false))
                    || non_null(members.next()?) != Some(tcx.types.u8)
                {
                    return None;
                }
                let fs = vec![
                    (0, int),
                    (8, int),
                    (16, Scalar::Zst(1, false)),
                    (24, Scalar::Opaque),
                ];
                let src = vec![Some(Scalar::OwnedRecord(intern_record(32, fs.clone())))];
                if method == "forget" && void {
                    return Some((B::DropElements, src, unit()));
                }
                if method == "new"
                    && manual(out) == Some(t)
                    && ret.layout.size.bytes() == 32
                    && matches!(
                        ret.mode,
                        PassMode::Indirect {
                            meta_attrs: None,
                            on_stack: false,
                            ..
                        }
                    )
                {
                    return Some((B::GuardMove, src, Returns::Record(32, fs)));
                }
            }
            // Drain and String::Drain share a leading byte iterator but
            // store different tail metadata. Check the pinned field order.
            let offsets = |v, n, expected: &[u64]| {
                layout(v).is_some_and(|l| {
                    l.size.bytes() == n
                        && l.align.abi.bytes() == 8
                        && l.fields.count() == expected.len()
                        && expected
                            .iter()
                            .enumerate()
                            .all(|(i, &x)| l.fields.offset(i).bytes() == x)
                })
            };
            let drain = |v: ty::Ty<'tcx>| {
                is(v, "Drain")
                    && matches!(*v.kind(),ty::Adt(_,g) if g.len()==3&&g.type_at(1)==tcx.types.u8&&global(g.type_at(2)))
                    && offsets(v, 40, &[24, 32, 0, 16])
            };
            let chars = |v: ty::Ty<'tcx>| {
                is(v, "Drain")
                    && matches!(*v.kind(),ty::Adt(_,g) if g.len()==1)
                    && offsets(v, 40, &[16, 24, 32, 0])
            };
            let k = IterKind::Plain(1);
            let fields = || {
                vec![
                    (0, Scalar::Iter(k)),
                    (16, Scalar::Opaque),
                    (24, int),
                    (32, int),
                ]
            };
            let receiver = |n, fs, m| Some(Scalar::Closure(intern_record(n, fs), Some(m)));
            let hint = || {
                method == "size_hint"
                    && indirect(ret)
                    && matches!(*out.kind(),ty::Tuple(g) if g.len()==2 && g[0]==tcx.types.usize
                    && named(g[1],"Option",false)
                    && matches!(*g[1].kind(),ty::Adt(_,u) if u.type_at(0)==tcx.types.usize))
            };
            let wide_record = |arg: &Arg<'tcx>| {
                matches!(
                    arg.mode,
                    PassMode::Indirect {
                        meta_attrs: None,
                        on_stack: false,
                        ..
                    }
                ) && arg.layout.size.bytes() == 40
            };
            if !hidden && wide_record(a) && drain(t) {
                let owned = Some(Scalar::OwnedRecord(intern_record(40, fields())));
                if rest.is_empty() {
                    if method == "forget" && void {
                        return Some((B::DropElements, vec![owned], unit()));
                    }
                    if method == "new" && wide_record(ret) && manual(out) == Some(t) {
                        return Some((B::DrainMove, vec![owned], Returns::Record(40, fields())));
                    }
                    if method == "count" && word(ret) {
                        return Some((B::DrainCount, vec![owned], scalar()));
                    }
                }
                // Only the zero-capture counter from core's Iterator::count
                // can be reduced to the length plus the initial accumulator.
                if method == "fold"
                    && word(ret)
                    && let [init, f] = rest
                    && word(init)
                    && ignored(f)
                    && let ty::Closure(d, g) = *f.layout.ty.kind()
                    && tcx.crate_name(d.krate).as_str() == "core"
                    && tcx.opt_item_name(tcx.parent(d))?.as_str() == "count"
                    && tcx.is_diagnostic_item(rustc_span::sym::Iterator, tcx.parent(tcx.parent(d)))
                    && g.as_closure().upvar_tys().is_empty()
                {
                    return Some((B::DrainFold, vec![owned, w], scalar()));
                }
            }
            if !hidden
                && direct(a)
                && rest.is_empty()
                && let Some((v, m)) = reference(t)
                && drain(v)
            {
                let recv = vec![receiver(40, fields(), m)];
                if m && matches!(method, "next" | "next_back")
                    && matches!(ret.mode, PassMode::Pair(..))
                    && ret.layout.size.bytes() == 2
                    && named(out, "Option", false)
                    && matches!(*out.kind(),ty::Adt(_,g) if g.type_at(0)==tcx.types.u8)
                {
                    return Some((
                        if method == "next" {
                            B::DrainNext
                        } else {
                            B::DrainBack
                        },
                        recv,
                        Returns::Scalars(vec![flag, flag]),
                    ));
                }
                if !m {
                    if method == "as_slice"
                        && pair(ret)
                        && reference(out).is_some_and(|(e, m)| !m && bytes(e))
                    {
                        return Some((B::DrainView, recv, Returns::Slice(1, false, Some(1))));
                    }
                    if method == "len" && word(ret) {
                        return Some((B::DrainLen, recv, scalar()));
                    }
                    if hint() {
                        return Some((B::DrainHint, recv, Returns::Aggregate(24)));
                    }
                }
            }
            if !hidden && direct(a) {
                if method == "drain"
                    && reference(t).is_some_and(|(e, m)| m && vector(e))
                    && matches!(rest,[b] if pair(b)&&named(b.layout.ty,"Range",false)&&matches!(*b.layout.ty.kind(),ty::Adt(_,g) if g.type_at(0)==tcx.types.usize))
                    && matches!(
                        ret.mode,
                        PassMode::Indirect {
                            meta_attrs: None,
                            on_stack: false,
                            ..
                        }
                    )
                    && drain(out)
                {
                    return Some((
                        B::Drain,
                        vec![borrow(24, true), w, w],
                        Returns::Record(40, fields()),
                    ));
                }
                if method == "replace"
                    && pair(ret)
                    && reference(t) == Some((out, true))
                    && matches!(rest,[b] if pair(b)&&b.layout.ty==out)
                    && matches!(*out.kind(),ty::Adt(d,g) if tcx.is_diagnostic_item(rustc_span::sym::SliceIter,d.did())&&g.type_at(1)==tcx.types.u8)
                {
                    return Some((
                        B::ReplaceIter,
                        vec![Some(Scalar::Iterator(k)), Some(Scalar::Iter(k))],
                        Returns::Iter(k),
                    ));
                }
                if void
                    && rest.is_empty()
                    && let Some(v) = match *t.kind() {
                        ty::RawPtr(v, rustc_ast::Mutability::Mut) if method == "drop_in_place" => {
                            Some(v)
                        }
                        ty::Ref(_, v, rustc_ast::Mutability::Mut) if method == "drop" => Some(v),
                        _ => None,
                    }
                {
                    if drain(v) || chars(v) {
                        return Some((
                            if drain(v) {
                                B::DrainDrop
                            } else {
                                B::StringDrop
                            },
                            vec![receiver(40, fields(), true)],
                            unit(),
                        ));
                    }
                    if is(v, "DropGuard")
                        && offsets(v, 8, &[0])
                        && let ty::Adt(d, g) = *v.kind()
                        && let Some((e, true)) =
                            reference(d.non_enum_variant().fields.iter().next()?.ty(tcx, g))
                        && drain(e)
                    {
                        return Some((
                            B::GuardDrop,
                            vec![receiver(8, vec![(0, Scalar::Opaque)], true)],
                            unit(),
                        ));
                    }
                }
                if rest.is_empty()
                    && let Some((v, false)) = reference(t)
                {
                    let text = chars(v);
                    let into = byte_owner(v, "IntoIter") && offsets(v, 32, &[0, 32, 16, 32, 8, 24]);
                    if text || into {
                        // IntoIter uses two byte offsets in its own buffer.
                        let r = p;
                        if pair(ret)
                            && reference(out).is_some_and(|(e, m)| {
                                !m && (text
                                    && matches!(method, "as_str" | "as_ref")
                                    && (e.is_str() || bytes(e))
                                    || into && method == "as_slice" && bytes(e))
                            })
                        {
                            return Some((
                                if text { B::DrainView } else { B::IntoView },
                                vec![r],
                                Returns::Slice(1, false, Some(1)),
                            ));
                        }
                        if into && method == "len" && word(ret) {
                            return Some((B::IntoLen, vec![r], scalar()));
                        }
                        if hint() {
                            return Some((
                                if text { B::StringHint } else { B::IntoHint },
                                vec![r],
                                Returns::Aggregate(24),
                            ));
                        }
                    }
                }
            }
            if indirect(a) && owner(t) {
                if rest.is_empty() {
                    if pair(ret)
                        && boxed(out)
                            .is_some_and(|v| string(t) && v.is_str() || vector(t) && bytes(v))
                        && matches!(method, "from" | "into_boxed_str" | "into_boxed_slice")
                    {
                        return Some((B::Boxed, vec![owned()], base()));
                    }
                    if method == "new" && indirect(ret) && manual(out) == Some(t) {
                        return Some((B::Move, vec![owned()], vector_ret()));
                    }
                    if method == "into_raw_parts"
                        && indirect(ret)
                        && matches!(*out.kind(), ty::Tuple(l) if l.len() == 3
                            && matches!(*l[0].kind(), ty::RawPtr(e, rustc_ast::Mutability::Mut) if e == tcx.types.u8)
                            && l[1] == tcx.types.usize && l[2] == tcx.types.usize)
                    {
                        return Some((
                            B::Parts,
                            vec![owned()],
                            Returns::Record(24, vec![(0, Scalar::Opaque), (8, int), (16, int)]),
                        ));
                    }
                }
                if method == "add"
                    && string(t)
                    && out == t
                    && indirect(ret)
                    && matches!(rest,[b] if pair(b)&&reference(b.layout.ty)==Some((tcx.types.str_,false)))
                {
                    return Some((B::Add, vec![owned(), slice], vector_ret()));
                }
            }
            if pair(a) && raw(t) {
                if method == "new" && rest.is_empty() && pair(ret) && manual(out) == Some(t) {
                    return Some((B::RawMove, vec![w, p], raw_ret()));
                }
                if method == "into_box"
                    && matches!(rest, [b] if word(b))
                    && pair(ret)
                    && boxed(out).is_some_and(uninit_bytes)
                {
                    return Some((B::RawBox, vec![w, p, w], base()));
                }
            }
            // Only rustc's concrete glue for the pinned Global owners.
            // RawVec never owns initialized elements. Vec must run
            // element glue first if any element needs destruction.
            let env = ty::TypingEnv::fully_monomorphized();
            let receiver = match *t.kind() {
                ty::RawPtr(v, m)
                    if m.is_mut()
                        && matches!(item.def,ty::InstanceKind::DropGlue(_,Some(target)) if target == v) =>
                {
                    Some((v, true))
                }
                ty::Ref(_, v, m)
                    if m.is_mut()
                        && v.ty_adt_def()
                            .and_then(|d| d.destructor(tcx))
                            .is_some_and(|d| d.did == id) =>
                {
                    Some((v, false))
                }
                _ => None,
            };
            if direct(a)
                && rest.is_empty()
                && void
                && let Some((v, glue)) = receiver
                && let ty::Adt(_, g) = *v.kind()
            {
                let storage = |buf: ty::Ty<'tcx>| {
                    let ty::Adt(d, args) = *buf.kind() else {
                        return None;
                    };
                    if !is(buf, "RawVec")
                        || !global(args.type_at(1))
                        || layout(buf)?.size.bytes() != 16
                        || layout(buf)?.fields.offset(0).bytes() != 0
                    {
                        return None;
                    }
                    let inner = layout(d.non_enum_variant().fields.iter().next()?.ty(tcx, args))?;
                    (inner.size.bytes() == 16
                        && inner.fields.offset(0).bytes() == 8
                        && inner.fields.offset(1).bytes() == 0)
                        .then_some(())
                };
                if is(v, "RawVec") && storage(v).is_some() {
                    return Some((B::DropRaw, vec![borrow(16, true)], unit()));
                }
                if is(v, "Vec")
                    && global(g.type_at(1))
                    && !g.type_at(0).needs_drop(tcx, env)
                    && layout(v)?.size.bytes() == 24
                    && layout(v)?.fields.offset(0).bytes() == 0
                    && layout(v)?.fields.offset(1).bytes() == 16
                    && storage(
                        v.ty_adt_def()?
                            .non_enum_variant()
                            .fields
                            .iter()
                            .next()?
                            .ty(tcx, g),
                    )
                    .is_some()
                {
                    return Some((
                        if glue { B::DropVec } else { B::DropElements },
                        vec![borrow(24, true)],
                        unit(),
                    ));
                }
                if let Some(p) = boxed(v)
                    && layout(v)?.size.bytes() == 16
                {
                    if matches!(p.kind(), ty::Dynamic(..)) {
                        let slot = Scalar::Closure(
                            intern_record(16, vec![(0, Scalar::Opaque), (8, Scalar::Opaque)]),
                            Some(true),
                        );
                        return Some((B::DropDynBox(glue), vec![Some(slot)], unit()));
                    }
                    if glue
                        && let ty::Slice(e) = *p.kind()
                        && string(e)
                        && layout(e)?.size.bytes() == 24
                    {
                        return Some((B::DropStringBox, vec![box_ref(true)], unit()));
                    }
                }
                if let Some(p) = boxed(v)
                    && (!glue || !p.needs_drop(tcx, env))
                {
                    let l = layout(p)?;
                    if l.is_sized() && layout(v)?.size.bytes() == 8 {
                        let slot = Scalar::Closure(
                            intern_record(8, vec![(0, Scalar::Opaque)]),
                            Some(true),
                        );
                        let op = if l.size.bytes() == 0 {
                            B::DropElements
                        } else {
                            B::DropSizedBox
                        };
                        return Some((op, vec![Some(slot)], unit()));
                    }
                    // A zero-prefix DST owns storage iff both the
                    // element size and the metadata length are nonzero.
                    if !l.is_sized() && l.size.bytes() == 0 && layout(v)?.size.bytes() == 16 {
                        let op = match *tcx.struct_tail_for_codegen(p, env).kind() {
                            ty::Str => B::DropBox,
                            ty::Slice(e) if layout(e)?.size.bytes() == 0 => B::DropElements,
                            ty::Slice(_) => B::DropBox,
                            _ => return None,
                        };
                        return Some((op, vec![box_ref(true)], unit()));
                    }
                }
            }
            if direct(a)
                && let ty::RawPtr(v, m) = *t.kind()
                && rest.is_empty()
            {
                if method == "drop_in_place" && m.is_mut() && void {
                    if is(v, "Cow")
                        && matches!(*v.kind(),ty::Adt(_,g) if g.type_at(1).is_str())
                        && layout(v)?.size.bytes() == 24
                    {
                        return Some((B::DropCow, vec![borrow(24, true)], unit()));
                    }
                    if owner(v) || is(v, "StringError") {
                        return Some((B::DropVec, vec![borrow(24, true)], unit()));
                    }
                    if raw(v) {
                        return Some((B::DropRaw, vec![borrow(16, true)], unit()));
                    }
                    if bytebox(v) {
                        return Some((B::DropBox, vec![box_ref(true)], unit()));
                    }
                }
                if method == "read" && v == out && pair(ret) && !m.is_mut() {
                    if raw(v) {
                        return Some((B::RawRead, vec![borrow(16, false)], raw_ret()));
                    }
                    if bytebox(v) {
                        return Some((B::ReadBox, vec![box_ref(false)], base()));
                    }
                }
            }
            let (v, write) = reference(t)?;
            if pair(a) && bytes(v) && !write {
                if matches!(
                    method,
                    "clone_from_ref" | "clone_from_ref_in" | "from" | "into"
                ) && pair(ret)
                    && bytebox(out)
                    && (rest.is_empty() || matches!(rest,[z] if ignored(z)&&global(z.layout.ty)))
                {
                    return Some((B::CloneBox, vec![slice], base()));
                }
                if method == "clone_into"
                    && void
                    && matches!(rest,[b] if direct(b)&&reference(b.layout.ty).is_some_and(|(u,m)|m&&vector(u)))
                {
                    return Some((B::CloneInto, vec![slice, borrow(24, true)], unit()));
                }
            }
            if !direct(a) {
                return None;
            }
            if let Some(u) = manual(v)
                && rest.is_empty()
                && direct(ret)
                && matches!(method, "deref" | "deref_mut")
                && reference(out) == Some((u, write))
                && (raw(u) || vector(u))
            {
                return Some((
                    B::Identity,
                    vec![borrow(if raw(u) { 16 } else { 24 }, write)],
                    Returns::Thin(0),
                ));
            }
            if bytebox(v) && write {
                if method == "drop" && void && rest.is_empty() {
                    return Some((B::DropBox, vec![box_ref(true)], unit()));
                }
                if pair(ret) && out == v {
                    if method == "take" && rest.is_empty() {
                        return Some((B::TakeBox, vec![box_ref(true)], base()));
                    }
                    if method == "replace" && matches!(rest,[b] if pair(b)&&b.layout.ty==v) {
                        return Some((B::ReplaceBox, vec![box_ref(true), p, w], base()));
                    }
                }
            }
            if method == "clone"
                && rest.is_empty()
                && !write
                && boxed(v) == Some(tcx.types.str_)
                && out == v
                && pair(ret)
            {
                return Some((B::CloneStr, vec![box_ref(false)], base()));
            }
            if is(v, "Wtf8Buf")
                && layout(v).is_some_and(|l| {
                    l.size.bytes() == 32
                        && l.fields.offset(0).bytes() == 0
                        && l.fields.offset(1).bytes() == 24
                })
            {
                let mut fields = Scalar::VEC_FIELDS.to_vec();
                fields.push((24, flag));
                let wt = Some(Scalar::Closure(intern_record(32, fields), Some(write)));
                if rest.is_empty()
                    && pair(ret)
                    && matches!(method, "as_slice" | "as_mut_slice" | "deref_mut")
                    && reference(out).is_some_and(|(e, m)| m == write && named(e, "Wtf8", false))
                {
                    return Some((
                        B::View,
                        vec![if write { wt } else { p }],
                        Returns::Slice(1, write, Some(1)),
                    ));
                }
                if write && void && method == "clear" && rest.is_empty() {
                    return Some((B::ClearWtf, vec![wt], unit()));
                }
                if write
                    && void
                    && method == "push_char"
                    && matches!(rest,[b] if b.layout.ty==tcx.types.char&&matches!(b.mode,PassMode::Direct(_)))
                {
                    return Some((B::WriteChar, vec![wt, Some(Scalar::Int(32, false))], unit()));
                }
            }
            let erased = is(v, "RawVecInner")
                && matches!(*v.kind(),ty::Adt(_,g) if global(g.type_at(0)))
                && layout(v).is_some_and(|l| {
                    l.size.bytes() == 16
                        && l.fields.offset(0).bytes() == 8
                        && l.fields.offset(1).bytes() == 0
                });
            let vec = owner(v);
            if !vec && !raw(v) && !erased {
                return None;
            }
            let size = if vec { 24 } else { 16 };
            if layout(v)?.size.bytes() != size as u64 {
                return None;
            }
            // Shared callers forward an opaque handle. Only this typed
            // leaf reads its fields. Mutable calls need the complete
            // record for projection and writeback.
            let r = if write { borrow(size, true) } else { p };
            if !write && (erased || raw(v)) {
                if method == "current_memory"
                    && erased
                    && matches!(rest,[l] if layout_arg(l))
                    && indirect(ret)
                    && named(out, "Option", false)
                    && ret.layout.fields.offset(0).bytes() == 8
                    && matches!(*out.kind(),ty::Adt(_,g) if matches!(*g.type_at(0).kind(),ty::Tuple(l) if l.len()==2&&thin(l[0])&&is_layout(l[1])))
                {
                    return Some((
                        B::Current,
                        vec![r, w, w],
                        Returns::Record(24, vec![(0, Scalar::Opaque), (8, int), (16, int)]),
                    ));
                }
                if method == "needs_to_grow"
                    && matches!(rest,[n,m,l] if word(n)&&word(m)&&layout_arg(l))
                    && out == tcx.types.bool
                {
                    return Some((B::Needs, vec![r, w, w, w, w], status()));
                }
                if method == "allocator"
                    && rest.is_empty()
                    && direct(ret)
                    && reference(out).is_some_and(|(e, m)| !m && global(e))
                {
                    return Some((
                        B::Allocator,
                        vec![r],
                        Returns::Scalars(vec![Scalar::Zst(1, false)]),
                    ));
                }
                if method == "capacity" && matches!(rest,[b] if word(b)) && word(ret) {
                    return Some((B::Capacity, vec![r, w], scalar()));
                }
                if rest.is_empty()
                    && direct(ret)
                    && (method == "non_null" && thin(out)
                        || method == "ptr"
                            && matches!(*out.kind(),ty::RawPtr(e,rustc_ast::Mutability::Mut) if e==tcx.types.u8))
                {
                    return Some((B::RawPtr, vec![r], Returns::Thin(0)));
                }
            }
            if write && void {
                if method == "drop" && rest.is_empty() && (vector(v) || raw(v)) {
                    return Some((
                        if vec { B::DropElements } else { B::DropRaw },
                        vec![r],
                        unit(),
                    ));
                }
                if method == "deallocate" && erased && matches!(rest,[l] if layout_arg(l)) {
                    return Some((B::Deallocate, vec![r, w, w], unit()));
                }
                if matches!(method, "reserve" | "reserve_exact") {
                    let params = match rest {
                        [n] if vec && word(n) => vec![r, w],
                        [n, m] if raw(v) && word(n) && word(m) => vec![r, w, w],
                        [n, m, l] if erased && word(n) && word(m) && layout_arg(l) => {
                            vec![r, w, w, w, w]
                        }
                        _ => return None,
                    };
                    return Some((
                        B::Reserve {
                            vec,
                            erased,
                            exact: method == "reserve_exact",
                        },
                        params,
                        unit(),
                    ));
                }
                if method == "grow_one" && !vec {
                    if erased && matches!(rest,[l] if layout_arg(l)) {
                        return Some((B::Grow(true), vec![r, w, w], unit()));
                    }
                    if raw(v) && rest.is_empty() {
                        return Some((B::Grow(false), vec![r], unit()));
                    }
                }
                if method == "shrink_to_fit" {
                    let params = match rest {
                        [] if vec => vec![r],
                        [n] if raw(v) && word(n) => vec![r, w],
                        [n, l] if erased && word(n) && layout_arg(l) => vec![r, w, w, w],
                        _ => return None,
                    };
                    return Some((B::Shrink { vec, erased }, params, unit()));
                }
            }
            if (raw(v) || vector(v))
                && method == "capacity"
                && !write
                && rest.is_empty()
                && word(ret)
            {
                return Some((B::RawCapacity, vec![r], scalar()));
            }
            if !vec {
                return None;
            }
            if method == "clone_from"
                && write
                && void
                && matches!(rest,[b] if direct(b)&&reference(b.layout.ty)==Some((v,false)))
            {
                return Some((B::CloneFrom, vec![r, borrow(24, false)], unit()));
            }
            let fmt = || {
                matches!(ret.mode, PassMode::Direct(_))
                    && ret.layout.size.bytes() == 1
                    && result(out).is_some_and(|(o, e)| o.is_unit() && named(e, "Error", false))
            };
            if write && let [b] = rest {
                if method == "write_char"
                    && string(v)
                    && b.layout.ty == tcx.types.char
                    && matches!(b.mode, PassMode::Direct(_))
                    && fmt()
                {
                    return Some((
                        B::WriteChar,
                        vec![r, Some(Scalar::Int(32, false))],
                        status(),
                    ));
                }
                if pair(b)
                    && vector(v)
                    && method == "spec_extend"
                    && void
                    && iter_type(tcx, b.layout.ty) == Some(Scalar::Iter(IterKind::Plain(1)))
                    && matches!(*b.layout.ty.kind(),ty::Adt(d,g) if tcx.is_diagnostic_item(rustc_span::sym::SliceIter,d.did())&&g.type_at(1)==tcx.types.u8)
                {
                    return Some((
                        B::Append,
                        vec![r, Some(Scalar::Iter(IterKind::Plain(1)))],
                        unit(),
                    ));
                }
                if pair(b) {
                    let ty = b.layout.ty;
                    if string(v)
                        && reference(ty) == Some((tcx.types.str_, false))
                        && (method == "push_str" && void || method == "write_str" && fmt())
                    {
                        return Some((
                            B::Append,
                            vec![r, slice],
                            if void { unit() } else { status() },
                        ));
                    }
                    if vector(v) && void {
                        if matches!(method, "extend" | "extend_from_slice")
                            && reference(ty).is_some_and(|(e, m)| !m && bytes(e))
                        {
                            return Some((B::Append, vec![r, slice], unit()));
                        }
                        if method == "append_elements"
                            && matches!(*ty.kind(),ty::RawPtr(e,rustc_ast::Mutability::Not) if bytes(e))
                        {
                            return Some((B::Append, vec![r, p, w], unit()));
                        }
                    }
                    if method == "index_mut"
                        && vector(v)
                        && named(ty, "Range", false)
                        && matches!(*ty.kind(),ty::Adt(_,g) if g.type_at(0)==tcx.types.usize)
                        && pair(ret)
                        && reference(out).is_some_and(|(e, m)| m && bytes(e))
                    {
                        return Some((B::Range, vec![r, w, w], Returns::Slice(1, true, Some(1))));
                    }
                }
                if vector(v) && b.layout.ty == tcx.types.u8 && matches!(b.mode, PassMode::Direct(_))
                {
                    if method == "push" && void {
                        return Some((B::Push, vec![r, Some(flag)], unit()));
                    }
                    if method == "push_mut"
                        && direct(ret)
                        && reference(out) == Some((tcx.types.u8, true))
                    {
                        return Some((B::PushMut, vec![r, Some(flag)], Returns::Thin(1)));
                    }
                }
                if method == "set_len" && vector(v) && word(b) && void {
                    return Some((B::SetLen, vec![r, w], unit()));
                }
            }
            if !write
                && method == "index"
                && let [b] = rest
                && pair(ret)
                && reference(out)
                    .is_some_and(|(e, m)| !m && (string(v) && e.is_str() || vector(v) && bytes(e)))
            {
                let t = b.layout.ty;
                if named(t, "RangeFull", false) && ignored(b) {
                    return Some((B::View, vec![r], Returns::Slice(1, false, Some(1))));
                }
                if vector(v)
                    && direct(b)
                    && matches!(*t.kind(),ty::Adt(_,g) if (named(t,"RangeTo",false)||named(t,"RangeFrom",false))&&g.type_at(0)==tcx.types.usize)
                {
                    return Some((
                        if named(t, "RangeTo", false) {
                            B::Prefix
                        } else {
                            B::Suffix
                        },
                        vec![r, w],
                        Returns::Slice(1, false, Some(1)),
                    ));
                }
            }
            if !rest.is_empty() {
                return None;
            }
            if write
                && direct(ret)
                && ((method == "as_mut_vec"
                    && string(v)
                    && reference(out).is_some_and(|(e, m)| m && vector(e)))
                    || (matches!(method, "from" | "from_mut")
                        && vector(v)
                        && non_null(out) == Some(v)))
            {
                return Some((B::Identity, vec![r], Returns::Thin(0)));
            }
            if string(v)
                && !write
                && matches!(method, "as_str" | "deref")
                && pair(ret)
                && reference(out) == Some((tcx.types.str_, false))
            {
                return Some((B::View, vec![r], Returns::Slice(1, false, Some(1))));
            }
            if method == "len" && !write && word(ret) {
                return Some((B::Len, vec![r], scalar()));
            }
            if method == "as_mut_ptr"
                && write
                && direct(ret)
                && matches!(*out.kind(),ty::RawPtr(e,rustc_ast::Mutability::Mut) if e==tcx.types.u8)
            {
                return Some((B::Pointer, vec![r], Returns::Thin(0)));
            }
            if pair(ret)
                && let Some((e, m)) = reference(out)
                && m == write
            {
                if matches!(method, "as_mut_slice" | "as_slice" | "deref" | "deref_mut") && bytes(e)
                {
                    return Some((B::View, vec![r], Returns::Slice(1, m, Some(1))));
                }
                if method == "spare_capacity_mut" && m && uninit_bytes(e) {
                    return Some((B::Spare, vec![r], Returns::Slice(1, true, Some(1))));
                }
            }
            if method == "clear" && write && void {
                return Some((B::Clear, vec![r], unit()));
            }
            if method == "pop"
                && write
                && matches!(ret.mode, PassMode::Pair(..))
                && matches!(*out.kind(),ty::Adt(d,g) if named(out,"Option",false)&&g.type_at(0)==tcx.types.u8)
            {
                return Some((B::Pop, vec![r], Returns::Scalars(vec![flag, flag])));
            }
            None
        };
        if let Some((op, args, ret)) = byte_op() {
            return Some((Bytes(op), args, ret));
        }
        let res = result(out);
        if core
            && method == "map_err"
            && !hidden
            && let [v, f] = args
            && pair(v)
            && indirect(ret)
            && let (ok, e) = result(v.layout.ty)?
            && wide(ok)
            && error(e)
            && let (o, r) = res?
            && o == ok
            && reserve(r)
            && capture(
                f,
                if named(r, "TryReserveErrorKind", true) {
                    "shrink_unchecked"
                } else {
                    "finish_grow"
                },
            )
            .is_some_and(is_layout)
        {
            return Some((MapError, vec![s, Some(Scalar::Aggregate(16))], tagged()));
        }
        if core
            && method == "branch"
            && !hidden
            && let [a] = args
            && let (ok, e) = result(a.layout.ty)?
            && let ty::Adt(_, g) = *out.kind()
            && named(out, "ControlFlow", false)
            && g.type_at(1) == ok
            && result(g.type_at(0))?.1 == e
        {
            if error(e) && wide(ok) && pair(a) && pair(ret) {
                return Some((PassSlice, vec![s], nullable()));
            }
            if error(e) && thin(ok) && direct(a) && direct(ret) {
                return Some((
                    PassThin,
                    vec![Some(Scalar::Optional(0, false))],
                    Returns::Optional(0, false),
                ));
            }
            if reserve(e) && wide(ok) && indirect(a) && indirect(ret) {
                return Some((PassRecord, vec![owned()], tagged()));
            }
        }
        if core
            && method == "from_residual"
            && let [a] = args
            && let (ok, e) = res?
            && let (never, input) = result(a.layout.ty)?
            && named(never, "Infallible", false)
        {
            if ignored(a) && error(input) && input == e {
                if (wide(ok) || byte_box(ok)) && pair(ret) {
                    return Some((FailSlice, vec![], nullable()));
                }
                if rc(ok) && indirect(ret) {
                    return Some((FailRc, vec![], tagged()));
                }
            }
            if pair(a) && reserve(input) && reserve(e) && wide(ok) && indirect(ret) {
                return Some((FailRecord, vec![w, w], tagged()));
            }
        }
        if core
            && method == "ok_or"
            && let [a, z] = args
            && direct(a)
            && ignored(z)
            && error(z.layout.ty)
            && let ty::Adt(d, g) = *a.layout.ty.kind()
            && tcx.is_lang_item(d.did(), rustc_hir::LangItem::Option)
            && thin(g.type_at(0))
            && res? == (g.type_at(0), z.layout.ty)
            && direct(ret)
        {
            return Some((
                PassThin,
                vec![Some(Scalar::Optional(0, false))],
                Returns::Optional(0, false),
            ));
        }
        if core
            && let [a] = args
            && pair(a)
        {
            if wide(a.layout.ty)
                && direct(ret)
                && (method == "as_non_null_ptr" && thin(out)
                    || method == "as_mut_ptr"
                        && matches!(*out.kind(),ty::RawPtr(v,rustc_ast::Mutability::Mut) if v==tcx.types.u8))
            {
                return Some((Project, vec![p, w], Returns::Thin(0)));
            }
            if method == "new_unchecked"
                && pair(ret)
                && wide(out)
                && matches!(*a.layout.ty.kind(),ty::RawPtr(v,rustc_ast::Mutability::Mut) if bytes(v))
            {
                return Some((MakeSlice, vec![p, w], base()));
            }
        }
        if core
            && method == "slice_from_raw_parts"
            && let [a, n] = args
            && thin(a.layout.ty)
            && direct(a)
            && word(n)
            && wide(out)
            && pair(ret)
        {
            return Some((MakeSlice, vec![p, w], base()));
        }
        if core
            && method == "unwrap_or_else"
            && let [a, f] = args
            && pair(a)
            && pair(ret)
            && wide(out)
            && let (o, e) = result(a.layout.ty)?
            && o == out
            && error(e)
            && capture(f, "allocate_for_layout").is_some_and(is_layout)
        {
            return Some((UnwrapArc, vec![s, Some(Scalar::Aggregate(16))], base()));
        }
        if core
            && method == "unwrap_or_else"
            && let [a, f] = args
            && indirect(a)
            && pair(ret)
            && rc(out)
            && let (o, e) = result(a.layout.ty)?
            && o == out
            && error(e)
            && capture(f, "allocate_for_layout").is_some_and(is_layout)
        {
            return Some((UnwrapRc, vec![owned(), Some(Scalar::Aggregate(16))], base()));
        }
        if alloc
            && !hidden
            && pair(ret)
            && wide(out)
            && let [f, e] = args
            && ignored(e)
            && error(e.layout.ty)
            && matches!(*f.layout.ty.kind(),ty::Closure(d,_) if d==id)
            && capture(f, "allocate_for_layout").is_some_and(is_layout)
        {
            return Some((AbortRc, vec![Some(Scalar::Aggregate(16))], base()));
        }
        // The error handler in Rc::allocate_for_layout diverges.
        if alloc
            && !hidden
            && pair(ret)
            && rc(out)
            && let [f, e] = args
            && ignored(e)
            && error(e.layout.ty)
            && matches!(*f.layout.ty.kind(),ty::Closure(d,_) if d==id)
            && capture(f, "allocate_for_layout").is_some_and(is_layout)
        {
            return Some((AbortRc, vec![Some(Scalar::Aggregate(16))], base()));
        }
        if !alloc || hidden {
            return None;
        }
        if tcx.is_lang_item(id, rustc_hir::LangItem::ExchangeMalloc)
            && matches!(args,[n,a] if word(n)&&word(a))
            && direct(ret)
        {
            return Some((Exchange, vec![w, w], Returns::Thin(0)));
        }
        let ref_ty = |a: &Arg<'tcx>| {
            if direct(a)
                && let ty::Ref(_, v, m) = *a.layout.ty.kind()
            {
                Some((v, m.is_mut()))
            } else {
                None
            }
        };
        if let Some((ok, e)) = res
            && error(e)
            && pair(ret)
        {
            if byte_box(ok)
                && method == "try_clone_from_ref_in"
                && let [a, z] = args
                && pair(a)
                && ignored(z)
                && global(z.layout.ty)
                && matches!(*a.layout.ty.kind(),ty::Ref(_,v,rustc_ast::Mutability::Not) if Some(v)==boxed(ok))
            {
                return Some((
                    CloneBytes,
                    vec![Some(Scalar::SliceArg(1, 1, false))],
                    nullable(),
                ));
            }
            if wide(ok) {
                if let [z, l] = args
                    && layout_arg(l)
                    && capture(z, "allocate_for_slice") == Some(tcx.types.unit)
                {
                    return Some((Allocate, vec![w, w], nullable()));
                }
                if let [a, rest @ ..] = args
                    && global(ref_ty(a)?.0)
                {
                    let flag = Some(Scalar::Int(8, false));
                    let z = Some(Scalar::Zst(1, false));
                    if let [l, extra @ ..] = rest
                        && layout_arg(l)
                    {
                        if matches!(method, "allocate" | "allocate_zeroed") && extra.is_empty() {
                            return Some((Allocate, vec![z, w, w], nullable()));
                        }
                        if method == "alloc_impl"
                            && matches!(extra,[b] if b.layout.ty==tcx.types.bool)
                        {
                            return Some((Allocate, vec![z, w, w, flag], nullable()));
                        }
                    }
                    if let [ptr, old, new, extra @ ..] = rest
                        && thin(ptr.layout.ty)
                        && direct(ptr)
                        && layout_arg(old)
                        && layout_arg(new)
                        && (matches!(method, "grow" | "shrink") && extra.is_empty()
                            || method == "grow_impl"
                                && matches!(extra,[b] if b.layout.ty==tcx.types.bool))
                    {
                        let mut params = vec![z, p, w, w, w, w];
                        if !extra.is_empty() {
                            params.push(flag)
                        }
                        return Some((
                            Replace {
                                shrink: method == "shrink",
                            },
                            params,
                            nullable(),
                        ));
                    }
                }
            }
        }
        if method == "allocate_for_layout"
            && pair(ret)
            && rc(out)
            && let [l, z, f] = args
            && layout_arg(l)
            && capture(z, "allocate_for_slice") == Some(tcx.types.unit)
            && capture(f, "allocate_for_slice") == Some(tcx.types.usize)
        {
            return Some((
                RcAlloc { fallible: false },
                vec![w, w, Some(Scalar::Aggregate(8))],
                base(),
            ));
        }
        if method == "try_allocate_for_layout"
            && indirect(ret)
            && let (ok, e) = res?
            && rc(ok)
            && error(e)
            && let [l, z, f] = args
            && layout_arg(l)
            && capture(z, "allocate_for_slice") == Some(tcx.types.unit)
            && capture(f, "allocate_for_slice") == Some(tcx.types.usize)
        {
            return Some((
                RcAlloc { fallible: true },
                vec![w, w, Some(Scalar::Aggregate(8))],
                tagged(),
            ));
        }
        let inner = |t: ty::Ty<'tcx>| {
            named(t, "RawVecInner", true)
                && matches!(*t.kind(),ty::Adt(_,g) if global(g.type_at(0)))
                && layout(t).is_some_and(|l| {
                    l.size.bytes() == 16
                        && l.fields.offset(0).bytes() == 8
                        && l.fields.offset(1).bytes() == 0
                })
        };
        if method == "try_allocate_in"
            && indirect(ret)
            && let (ok, e) = res?
            && inner(ok)
            && reserve(e)
            && let [n, init, z, l] = args
            && word(n)
            && named(init.layout.ty, "AllocInit", true)
            && init.layout.size.bytes() == 1
            && global(z.layout.ty)
            && ignored(z)
            && layout_arg(l)
        {
            return Some((
                TryAllocate,
                vec![w, Some(Scalar::Int(8, false)), w, w],
                Returns::Record(24, vec![(0, int), (8, int), (16, Scalar::ResultView(true))]),
            ));
        }
        let [receiver, rest @ ..] = args else {
            return None;
        };
        let (t, write) = ref_ty(receiver)?;
        let byte_owner = |name| {
            named(t, name, true)
                && matches!(*t.kind(),ty::Adt(_,g) if g.type_at(0)==tcx.types.u8&&global(g.type_at(1)))
        };
        let vec = byte_owner("Vec")
            || tcx.is_lang_item(t.ty_adt_def()?.did(), rustc_hir::LangItem::String);
        let erased = inner(t);
        if !vec && !erased && !byte_owner("RawVec") {
            return None;
        }
        let (size, record) = if vec {
            (24, Scalar::VEC_FIELDS.to_vec())
        } else {
            (16, vec![(0, int), (8, Scalar::Opaque)])
        };
        if layout(t)?.size.bytes() != size as u64 {
            return None;
        }
        let recv = Some(Scalar::Closure(intern_record(size, record), Some(write)));
        if erased
            && method == "set_ptr_and_cap"
            && write
            && out.is_unit()
            && matches!(rest,[a,n] if wide(a.layout.ty)&&pair(a)&&word(n))
        {
            return Some((Set, vec![recv, p, w, w], Returns::Scalars(vec![])));
        }
        let (ok, e) = res?;
        if !reserve(e) {
            return None;
        }
        if erased
            && !write
            && method == "finish_grow"
            && wide(ok)
            && indirect(ret)
            && matches!(rest,[n,l] if word(n)&&layout_arg(l))
        {
            return Some((Finish, vec![recv, w, w, w], tagged()));
        }
        if !write || !ok.is_unit() || !pair(ret) {
            return None;
        }
        if erased
            && matches!(method, "shrink" | "shrink_unchecked")
            && matches!(rest,[n,l] if word(n)&&layout_arg(l))
        {
            return Some((Shrink, vec![recv, w, w, w], words()));
        }
        if matches!(method, "try_reserve" | "try_reserve_exact")
            || erased && matches!(method, "grow_amortized" | "grow_exact")
        {
            let params = if vec && matches!(rest,[n] if word(n)) {
                vec![recv, w]
            } else if erased && matches!(rest,[n,m,l] if word(n)&&word(m)&&layout_arg(l)) {
                vec![recv, w, w, w, w]
            } else if !erased && !vec && matches!(rest,[n,m] if word(n)&&word(m)) {
                vec![recv, w, w]
            } else {
                return None;
            };
            return Some((
                Reserve {
                    vec,
                    erased,
                    exact: method.ends_with("exact"),
                },
                params,
                words(),
            ));
        }
        None
    };
    // A panic payload keeps both halves of the trait object protected
    // through transparent ownership wrappers and raw-pointer transfers.
    let any_payload = |mut t: ty::Ty<'tcx>| {
        for _ in 0..4 {
            match *t.kind() {
                ty::Dynamic(pred, ..) => {
                    return pred
                        .principal()
                        .is_some_and(|p| tcx.is_diagnostic_item(rustc_span::sym::Any, p.def_id()));
                }
                ty::RawPtr(p, rustc_ast::Mutability::Mut) => t = p,
                ty::Adt(def, g)
                    if tcx.lang_items().owned_box() == Some(def.did())
                        || (tcx.crate_name(def.did().krate).as_str() == "core"
                            && matches!(
                                tcx.item_name(def.did()).as_str(),
                                "ManuallyDrop" | "Unique" | "NonNull"
                            )) =>
                {
                    t = g.type_at(0)
                }
                _ => return false,
            }
        }
        false
    };
    let payload_abi = |item: ty::Instance<'tcx>, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        let id = item.def_id();
        let krate = tcx.crate_name(id.krate);
        let method = tcx.opt_item_name(id)?;
        let (a, tail) = args.split_first()?;
        let obj = || vec![Some(Scalar::DynData(true)), Some(Scalar::VTable)];
        let pair = |a: &Arg<'tcx>| {
            matches!(a.mode, PassMode::Pair(..))
                && a.layout.size.bytes() == 16
                && any_payload(a.layout.ty)
        };
        if matches!(krate.as_str(), "panic_unwind" | "panic_abort") && tail.is_empty() {
            if method.as_str() == "panic" && pair(a) && ret.layout.ty == tcx.types.u32 {
                return Some((obj(), Returns::Scalars(vec![Scalar::Int(32, false)])));
            }
            if matches!(*a.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Mut) if t==tcx.types.u8)
            {
                if method.as_str() == "cleanup" && pair(ret) {
                    return Some((vec![Some(Scalar::Opaque)], Returns::TraitObject(true)));
                }
                if method.as_str() == "__rust_panic_cleanup"
                    && matches!(ret.mode, PassMode::Indirect { .. })
                    && any_payload(ret.layout.ty)
                {
                    return Some((
                        vec![Some(Scalar::Opaque)],
                        Returns::Record(16, vec![(0, Scalar::DynData(true)), (8, Scalar::VTable)]),
                    ));
                }
            }
        }
        if matches!(krate.as_str(), "core" | "alloc")
            && matches!(
                method.as_str(),
                "new" | "new_unchecked" | "from_raw" | "from_raw_in" | "into_raw"
            )
            && pair(a)
            && pair(ret)
            && tail.iter().all(|b| matches!(b.mode, PassMode::Ignore))
        {
            return Some((obj(), Returns::TraitObject(true)));
        }
        if krate.as_str() == "core"
            && method.as_str() == "deref_mut"
            && tail.is_empty()
            && let ty::Ref(_, t, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
            && let ty::Ref(_, p, rustc_ast::Mutability::Mut) = *ret.layout.ty.kind()
            && any_payload(t)
            && any_payload(p)
        {
            return Some((
                vec![Some(Scalar::IterGroup(
                    intern_record(16, vec![(0, Scalar::DynData(true)), (8, Scalar::VTable)]),
                    true,
                ))],
                Returns::Reborrow(vec![0]),
            ));
        }
        None
    };
    let classify = |item: ty::Instance<'tcx>,
                    conv: rustc_abi::CanonAbi,
                    variadic: bool,
                    hidden: bool,
                    args: &[Arg<'tcx>],
                    ret: &Arg<'tcx>| {
        if variadic {
            return Err("conv");
        }
        if matches!(conv, rustc_abi::CanonAbi::Rust | rustc_abi::CanonAbi::C)
            && let Some(abi) = payload_abi(item, args, ret)
        {
            return Ok(abi);
        }
        match conv {
            rustc_abi::CanonAbi::C if !hidden => foreign(args, ret).ok_or("C"),
            rustc_abi::CanonAbi::Rust => {
                if let Some((_, params, ret)) = cstring(item, hidden, args, ret) {
                    return Ok((params, ret));
                }
                if let Some((_, params, ret)) = utf16(item, hidden, args, ret) {
                    return Ok((params, ret));
                }
                if let Some((_, params, ret)) = fallible(item, hidden, args, ret) {
                    return Ok((params, ret));
                }
                if let Some((params, ret, _)) = ownership(item, hidden, args, ret) {
                    return Ok((params, ret));
                }
                if tcx.crate_name(item.def_id().krate).as_str() == "core" {
                    let name = tcx.opt_item_name(item.def_id());
                    if !hidden
                        && let [msg, loc, can, back] = args
                        && format_ref(msg)
                        && panic_location(loc.layout.ty)
                        && can.layout.ty == tcx.types.bool
                        && back.layout.ty == tcx.types.bool
                        && args.iter().all(|a| matches!(a.mode, PassMode::Direct(_)))
                        && matches!(
                            ret.mode,
                            PassMode::Indirect {
                                meta_attrs: None,
                                on_stack: false,
                                ..
                            }
                        )
                        && panic_info(ret.layout.ty).is_some()
                    {
                        return Ok((
                            vec![
                                Some(Scalar::FormatRef),
                                Some(Scalar::Opaque),
                                Some(Scalar::Int(8, false)),
                                Some(Scalar::Int(8, false)),
                            ],
                            Returns::Record(24, Scalar::PANIC_FIELDS.to_vec()),
                        ));
                    }
                    match args {
                        [a, b]
                            if !hidden
                                && matches!(a.mode, PassMode::Direct(_))
                                && exclusive(a.layout.ty).is_some_and(pad)
                                && matches!(ret.mode, PassMode::Direct(_))
                                && ret.layout.size.bytes() == 1 =>
                        {
                            let mut p = vec![Some(pad_lane())];
                            let Some(method) = name else {
                                return Err("adapter method");
                            };
                            match method.as_str() {
                                "write_str" if slice(b.layout.ty) => p.push(None),
                                "write_char" if b.layout.ty == tcx.types.char => {
                                    p.push(Some(Scalar::Int(32, false)))
                                }
                                "write_fmt" | "spec_write_fmt" if formatted(b) => {
                                    p.extend([Some(Scalar::Template(false)), Some(Scalar::Tail)])
                                }
                                _ => return Err("adapter writer"),
                            }
                            return Ok((p, results(item, args, ret).ok_or("result")?));
                        }
                        [a, b]
                            if !hidden
                                && matches!(a.mode, PassMode::Pair(..))
                                && pad_capture(a.layout.ty)
                                && dynamic_ref(b) == Some(true)
                                && dynamic_ref(ret) == Some(true) =>
                        {
                            return Ok((
                                vec![
                                    Some(pad_lane()),
                                    Some(Scalar::MutAggregate(1)),
                                    Some(Scalar::DynData(true)),
                                    Some(Scalar::VTable),
                                ],
                                Returns::TraitObject(true),
                            ));
                        }
                        [a, b]
                            if !hidden
                                && matches!(b.mode, PassMode::Pair(..))
                                && pad_capture(b.layout.ty)
                                && aggregate_ref(a) == Some(Scalar::Formatter)
                                && exclusive(a.layout.ty) == Some(ret.layout.ty)
                                && matches!(ret.mode, PassMode::Indirect { .. }) =>
                        {
                            return Ok((
                                vec![
                                    Some(Scalar::Formatter),
                                    Some(pad_lane()),
                                    Some(Scalar::MutAggregate(1)),
                                ],
                                formatter_result(),
                            ));
                        }
                        [a] if !hidden
                            && matches!(a.mode, PassMode::Direct(_))
                            && matches!(ret.mode, PassMode::Direct(_))
                            && pad_slot(a.layout.ty)
                            && option_of(ret.layout.ty)
                                .and_then(exclusive)
                                .is_some_and(pad)
                            && name.is_some_and(|n| n.as_str() == "as_mut") =>
                        {
                            return Ok((vec![Some(pad_lane())], Returns::Thin(24)));
                        }
                        [a, b]
                            if !hidden
                                && matches!(a.mode, PassMode::Direct(_))
                                && matches!(
                                    b.mode,
                                    PassMode::Indirect {
                                        meta_attrs: None,
                                        on_stack: false,
                                        ..
                                    }
                                )
                                && matches!(ret.mode, PassMode::Direct(_))
                                && pad_slot(a.layout.ty)
                                && pad(b.layout.ty)
                                && exclusive(ret.layout.ty) == Some(b.layout.ty)
                                && name.is_some_and(|n| n.as_str() == "insert") =>
                        {
                            return Ok((
                                vec![Some(pad_lane()), Some(pad_lane())],
                                Returns::Thin(24),
                            ));
                        }
                        [a] if hidden
                            && matches!(a.mode, PassMode::Direct(_))
                            && matches!(ret.mode, PassMode::Direct(_))
                            && option_of(a.layout.ty) == Some(ret.layout.ty)
                            && exclusive(ret.layout.ty).is_some_and(pad)
                            && name.is_some_and(|n| n.as_str() == "unwrap_unchecked") =>
                        {
                            return Ok((vec![Some(pad_lane())], Returns::Thin(24)));
                        }
                        _ => {}
                    }
                }
                let name = tcx.opt_item_name(item.def_id());
                let core_method = |names: &[&str]| {
                    tcx.crate_name(item.def_id().krate).as_str() == "core"
                        && name.is_some_and(|n| names.contains(&n.as_str()))
                };
                if !hidden
                    && core_method(&["message", "location"])
                    && let [receiver] = args
                    && matches!(receiver.mode, PassMode::Direct(_))
                    && let ty::Ref(_, info, rustc_ast::Mutability::Not) = *receiver.layout.ty.kind()
                    && panic_info(info).is_some()
                    && matches!(ret.mode, PassMode::Direct(_))
                    && ret.layout.size.bytes() == 8
                    && matches!(ret.layout.backend_repr, rustc_abi::BackendRepr::Scalar(v)
                        if matches!(v.primitive(), rustc_abi::Primitive::Pointer(_)))
                {
                    if core_method(&["location"])
                        && option_of(ret.layout.ty).is_some_and(panic_location)
                        && matches!(nullable_target(ret), Some((_, false)))
                    {
                        return Ok((vec![Some(Scalar::Opaque)], Returns::PanicLocation));
                    }
                    if core_method(&["message"])
                        && let ty::Adt(d, g) = *ret.layout.ty.kind()
                        && d.is_struct()
                        && d.non_enum_variant().fields.len() == 1
                        && ret.layout.fields.offset(0).bytes() == 0
                        && let Some(field) = d.non_enum_variant().fields.iter().next()
                        && matches!(*field.ty(tcx,g).kind(),ty::Ref(_, t,rustc_ast::Mutability::Not)
                            if matches!(*t.kind(),ty::Adt(def,_) if tcx.is_lang_item(def.did(), rustc_hir::LangItem::FormatArguments)))
                    {
                        return Ok((vec![Some(Scalar::Opaque)], Returns::FormatRef(false)));
                    }
                }
                // The pinned VaList destructor is empty. Pass the receiver
                // as a tagged pair without exposing the variadic cursor.
                if !hidden
                    && core_method(&["drop"])
                    && tcx
                        .opt_associated_item(item.def_id())
                        .and_then(|a| a.trait_item_def_id())
                        .and_then(|id| tcx.trait_of_assoc(id))
                        .is_some_and(|id| tcx.is_lang_item(id, rustc_hir::LangItem::Drop))
                    && let [a] = args
                    && matches!(a.mode, PassMode::Direct(_))
                    && let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
                    && matches!(*inner.kind(), ty::Adt(d,_) if tcx.is_lang_item(d.did(), rustc_hir::LangItem::VaList))
                    && ret.layout.ty.is_unit()
                    && matches!(ret.mode, PassMode::Ignore)
                {
                    return Ok((vec![Some(Scalar::Opaque)], Returns::Scalars(vec![])));
                }
                // Option<&*const ()> borrows a protected cell. Its
                // presence is independent of the raw pointer stored there.
                if !hidden
                    && core_method(&["copied"])
                    && let [arg] = args
                    && let Some((ptr, false)) = nullable_target(arg)
                    && matches!(*ptr.kind(), ty::RawPtr(t, rustc_ast::Mutability::Not) if t.is_unit())
                    && option_of(ret.layout.ty) == Some(ptr)
                    && let Some((tag, 0, false)) = tagged_raw(ret)
                {
                    return Ok((
                        vec![Some(Scalar::Optional(0, false))],
                        Returns::TaggedRaw(tag, 0, false),
                    ));
                }
                // A borrowed Map in Fuse points at the optional cursor record.
                // Zero payload bytes grant no ordinary byte access.
                if !hidden
                    && let [a] = args
                    && a.layout.size.bytes() == 8
                    && ret.layout.size.bytes() == 8
                {
                    let map = |t: ty::Ty<'tcx>| {
                        matches!(*t.kind(), ty::Adt(d, _) if tcx.crate_name(d.did().krate).as_str() == "core"
                            && tcx.item_name(d.did()).as_str() == "Map")
                            && iter_type(tcx, t) == Some(Scalar::Iter(IterKind::Plain(1)))
                    };
                    if core_method(&["as_mut"])
                        && let Some(inner) = exclusive(a.layout.ty)
                        && let Some(t) = option_of(inner)
                        && iter_type(tcx, inner)
                            == Some(Scalar::MaybeIter(IterKind::Plain(1), None))
                        && map(t)
                        && option_of(ret.layout.ty).and_then(exclusive) == Some(t)
                    {
                        return Ok((
                            vec![Some(Scalar::IterGroup(
                                intern_record(16, Scalar::iter_group_fields(16)),
                                true,
                            ))],
                            Returns::Optional(0, true),
                        ));
                    }
                    if core_method(&["branch"])
                        && let Some(b) = option_of(a.layout.ty)
                        && exclusive(b).is_some_and(map)
                        && let ty::Adt(d, g) = *ret.layout.ty.kind()
                        && tcx.is_diagnostic_item(rustc_span::sym::ControlFlow, d.did())
                        && g.type_at(1) == b
                    {
                        return Ok((
                            vec![Some(Scalar::Optional(0, true))],
                            Returns::Optional(0, true),
                        ));
                    }
                }
                // split_at_checked returns a niche-tagged pair. The next closure
                // captures only the mutable slice descriptor at the front of
                // ChunksExact. Record projection writes the remainder back.
                if !hidden
                    && core_method(&["and_then"])
                    && let [a, b] = args
                    && matches!(a.mode, PassMode::Indirect { .. })
                    && matches!(b.mode, PassMode::Direct(_))
                    && a.layout.size.bytes() == 32
                    && byte_option(ret, false)
                    && let Some(pair) = option_of(a.layout.ty)
                    && matches!(*pair.kind(),ty::Tuple(v) if v.len()==2&&v[0]==v[1]&&option_of(ret.layout.ty)==Some(v[0]))
                    && let ty::Closure(d, g) = *b.layout.ty.kind()
                    && tcx.crate_name(d.krate).as_str() == "core"
                    && let [capture] = g.as_closure().upvar_tys().as_slice()
                    && exclusive(*capture) == option_of(ret.layout.ty)
                {
                    let id = intern_record(
                        16,
                        vec![(0, Scalar::RawSlice(1)), (8, Scalar::Int(64, false))],
                    );
                    let mut f = vec![];
                    record_fields(tcx, a.layout.ty, 0, 32, &mut f).ok_or("split pair")?;
                    let pair_id = intern_record(32, f);
                    return Ok((
                        vec![
                            Some(Scalar::OwnedRecord(pair_id)),
                            Some(Scalar::Closure(id, Some(true))),
                        ],
                        Returns::NullableView(false, 1),
                    ));
                }
                // Stage the iterator as a typed record. Its slice stays tagged
                // while cursor updates are written back through the mutable borrow.
                let is_slice_adapter = |t: ty::Ty<'tcx>| {
                    let ty::Adt(d, g) = *t.kind() else {
                        return false;
                    };
                    d.is_struct()
                        && tcx.crate_name(d.did().krate).as_str() == "core"
                        && match tcx.item_name(d.did()).as_str() {
                            "CharSearcher" => true,
                            "ChunksExact" | "RSplitN" => g.types().next() == Some(tcx.types.u8),
                            "Chunks" => g.types().next() == Some(tcx.types.usize),
                            "SplitInternal" | "SplitInclusive" => {
                                g.types().next() == Some(tcx.types.char)
                            }
                            _ => false,
                        }
                };
                if !hidden
                    && core_method(&["next_match", "next_inclusive", "get_end", "next"])
                    && let [a] = args
                    && matches!(a.mode, PassMode::Direct(_))
                    && let ty::Ref(_, t, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
                    && is_slice_adapter(t)
                    && let Some(Scalar::Typed(id)) = typed_record(t)
                    && let Some(out) = results(item, args, ret)
                {
                    return Ok((vec![Some(Scalar::Closure(id, Some(true)))], out));
                }
                if !hidden
                    && core_method(&["into_iter"])
                    && let [a] = args
                    && a.layout.ty == ret.layout.ty
                    && is_slice_adapter(a.layout.ty)
                    && matches!(a.mode, PassMode::Indirect { .. })
                    && matches!(ret.mode, PassMode::Indirect { .. })
                    && let Some(Scalar::Typed(id)) = typed_record(a.layout.ty)
                {
                    let mut fields = vec![];
                    if record_fields(tcx, a.layout.ty, 0, 32, &mut fields).is_some() {
                        fields.sort_by_key(|f| f.0);
                        return Ok((
                            vec![Some(Scalar::OwnedRecord(id))],
                            Returns::Record(a.layout.size.bytes() as u32, fields),
                        ));
                    }
                }
                if !hidden
                    && let [a] = args
                    && byte_option(a, false)
                    && byte_option(ret, false)
                    && core_method(&["branch"])
                    && option_of(a.layout.ty).is_some()
                    && option_of(ret.layout.ty).is_none()
                {
                    return Ok((
                        vec![Some(Scalar::NullableSharedView)],
                        Returns::NullableView(false, 1),
                    ));
                }
                // A zero-sized mapper takes no argument lane. Preserve
                // presence separately from length on both sides of map.
                if !hidden
                    && core_method(&["map"])
                    && let [a, b] = args
                    && byte_option(a, false)
                    && option_of(a.layout.ty).is_some()
                    && matches!(b.mode, PassMode::Ignore)
                    && matches!(b.layout.ty.kind(), ty::Closure(..))
                    && let Some(t) = option_of(ret.layout.ty)
                    && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *t.kind()
                    && inner.is_freeze(tcx, ty::TypingEnv::fully_monomorphized())
                    && let Some(tail) = slice_tail(tcx, inner)
                    && matches!(*tail.kind(), ty::Slice(e) if e == tcx.types.u8)
                    && matches!(results(item, args, ret), Some(Returns::NullableView(false, 1)))
                {
                    return Ok((
                        vec![Some(Scalar::NullableSharedView)],
                        Returns::NullableView(false, 1),
                    ));
                }
                let optional_str = |t| {
                    option_of(t).is_some_and(|p| {
                        matches!(*p.kind(), ty::Ref(_, s, rustc_ast::Mutability::Not) if s == tcx.types.str_)
                    })
                };
                if !hidden
                    && core_method(&["is_some"])
                    && let [a] = args
                    && matches!(a.mode, PassMode::Direct(_))
                    && let ty::Ref(_, t, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                    && optional_str(t)
                    && ret.layout.ty == tcx.types.bool
                {
                    return Ok((
                        vec![Some(Scalar::StrPresence)],
                        Returns::Scalars(vec![Scalar::Int(8, false)]),
                    ));
                }
                if !hidden
                    && let [f, c, s] = args
                    && aggregate_ref(f) == Some(Scalar::Formatter)
                    && option_of(c.layout.ty) == Some(tcx.types.char)
                    && matches!(c.mode, PassMode::Direct(_))
                    && c.layout.size.bytes() == 4
                    && optional_str(s.layout.ty)
                    && matches!(s.mode, PassMode::Pair(..))
                    && s.layout.size.bytes() == 16
                    && let Some(out) = results(item, args, ret)
                {
                    return Ok((
                        vec![
                            Some(Scalar::Formatter),
                            Some(Scalar::Int(32, false)),
                            Some(Scalar::NullableSharedView),
                        ],
                        out,
                    ));
                }
                if let Some((_, inputs, output)) = wake_abi(item, hidden, args, ret) {
                    return Ok((inputs, output));
                }
                if let Some((_, inputs, output)) = source_abi(item, hidden, args, ret) {
                    return Ok((inputs, output));
                }
                if let Some((_, inputs, output)) = part_abi(item, hidden, args, ret) {
                    return Ok((inputs, output));
                }
                if !hidden && let Some(abi) = nn_method(item, args, ret) {
                    return Ok(abi);
                }
                if !hidden
                    && let [first, second] = args
                    && let reversed = dynamic_ref(second) == Some(true)
                    && let (writer, options) = if reversed {
                        (second, first)
                    } else {
                        (first, second)
                    }
                    && let reborrow = aggregate_ref(writer) == Some(Scalar::Formatter)
                    && (dynamic_ref(writer) == Some(true) || reborrow)
                    && matches!(
                        ret.mode,
                        PassMode::Indirect {
                            meta_attrs: None,
                            on_stack: false,
                            ..
                        }
                    )
                    && let ty::Adt(d, sub) = *ret.layout.ty.kind()
                    && tcx.is_diagnostic_item(rustc_span::sym::Formatter, d.did())
                    && ret.layout.size.bytes() == 24
                    && d.non_enum_variant().fields.len() == 2
                    && d.non_enum_variant()
                        .fields
                        .iter()
                        .enumerate()
                        .all(|(i, f)| match f.name.as_str() {
                            "buf" => {
                                (f.ty(tcx, sub) == writer.layout.ty
                                    || (reborrow
                                        && exclusive(writer.layout.ty) == Some(ret.layout.ty)))
                                    && ret.layout.fields.offset(i).bytes() == 0
                            }
                            "options" => {
                                f.ty(tcx, sub) == options.layout.ty
                                    && ret.layout.fields.offset(i).bytes() == 16
                            }
                            _ => false,
                        })
                    && options.layout.size.bytes() == 8
                    && plain(tcx, options.layout.ty, 32)
                    && matches!(options.mode, PassMode::Cast { .. })
                {
                    return Ok((
                        if reborrow {
                            vec![Some(Scalar::Formatter), Some(Scalar::Packed(64))]
                        } else {
                            let mut lanes = vec![
                                Some(Scalar::DynData(true)),
                                Some(Scalar::VTable),
                                Some(Scalar::Packed(64)),
                            ];
                            if reversed {
                                lanes.rotate_right(1);
                            }
                            lanes
                        },
                        Returns::Record(
                            24,
                            vec![
                                (0, Scalar::DynData(true)),
                                (8, Scalar::VTable),
                                (16, Scalar::Int(64, false)),
                            ],
                        ),
                    ));
                }
                // PadAdapter::wrap borrows a caller-owned optional writer and state.
                // Its indirect result has the same tagged writer layout as &mut Formatter.
                if !hidden
                    && let [fmt, slot, state] = args
                    && matches!(
                        ret.mode,
                        PassMode::Indirect {
                            meta_attrs: None,
                            on_stack: false,
                            ..
                        }
                    )
                    && ret.layout.size.bytes() == 24
                    && let ty::Ref(_, f, _) = *fmt.layout.ty.kind()
                    && f == ret.layout.ty
                    && aggregate_ref(fmt) == Some(Scalar::Formatter)
                    && matches!(slot.mode, PassMode::Direct(_))
                    && pad_slot(slot.layout.ty)
                    && let Some(opt) = exclusive(slot.layout.ty)
                    && let Some(inner) = option_of(opt)
                    && let ty::Adt(p, sub) = *inner.kind()
                    && p.non_enum_variant()
                        .fields
                        .iter()
                        .nth(1)
                        .unwrap()
                        .ty(tcx, sub)
                        == state.layout.ty
                    && aggregate_ref(state) == Some(Scalar::MutAggregate(1))
                {
                    return Ok((
                        vec![
                            Some(Scalar::Formatter),
                            Some(pad_lane()),
                            Some(Scalar::MutAggregate(1)),
                        ],
                        formatter_result(),
                    ));
                }
                // The intrinsic forwards one of its two pointer inputs intact.
                if !hidden
                    && tcx.is_intrinsic(item.def_id(), rustc_span::sym::select_unpredictable)
                    && let [cond, x, y] = args
                    && cond.layout.ty == tcx.types.bool
                    && x.layout.ty == y.layout.ty
                    && x.layout.ty == ret.layout.ty
                    && let ty::RawPtr(inner, mode) = *ret.layout.ty.kind()
                    && let Some(n) = thin_size(inner)
                    && n != 0
                    && [cond, x, y, ret]
                        .iter()
                        .all(|a| matches!(a.mode, PassMode::Direct(_)))
                {
                    let ptr = Some(Scalar::Thin(n, mode.is_mut()));
                    return Ok((
                        vec![Some(Scalar::Int(8, false)), ptr, ptr],
                        Returns::SelectedPointer(n, mode.is_mut()),
                    ));
                }
                // A single raw-pointer field can pass through forget and
                // ManuallyDrop::new without granting any byte access.
                if !hidden
                    && let [arg] = args
                    && matches!(arg.mode, PassMode::Direct(_))
                    && arg.layout.size.bytes() == 8
                    && let ty::Adt(def, types) = *arg.layout.ty.kind()
                    && def.is_struct()
                    && let [field] = def.non_enum_variant().fields.raw.as_slice()
                    && arg.layout.fields.offset(0).bytes() == 0
                    && matches!(field.ty(tcx, types).kind(), ty::RawPtr(..))
                {
                    if tcx.is_diagnostic_item(rustc_span::sym::mem_forget, item.def_id())
                        && ret.layout.ty.is_unit()
                    {
                        return Ok((vec![Some(Scalar::Thin(0, false))], Returns::Scalars(vec![])));
                    }
                    if let ty::Adt(wrapper, wargs) = *ret.layout.ty.kind()
                        && tcx.is_lang_item(wrapper.did(), rustc_hir::LangItem::ManuallyDrop)
                        && wargs.type_at(0) == arg.layout.ty
                        && matches!(ret.mode, PassMode::Direct(_))
                        && ret.layout.fields.offset(0).bytes() == 0
                        && let Some(owner) = tcx.inherent_impl_of_assoc(item.def_id())
                        && tcx.type_of(owner).instantiate_identity().ty_adt_def() == Some(wrapper)
                        && tcx.opt_item_name(item.def_id()) == Some(rustc_span::sym::new)
                        && ret.layout.size.bytes() == 8
                    {
                        return Ok((vec![Some(Scalar::Thin(0, false))], Returns::Thin(0)));
                    }
                }
                // Preserve the descriptor table's allocation and position through
                // slice-to-element casts, as_ptr, and indexed pointer arithmetic.
                if !hidden
                    && let [a] = args
                    && str_table(a)
                    && str_table(ret)
                    && let Some(inner) = non_null(a.layout.ty)
                    && matches!(*ret.layout.ty.kind(),ty::RawPtr(t,_) if t==inner)
                    && tcx
                        .opt_item_name(item.def_id())
                        .is_some_and(|n| n.as_str() == "as_ptr")
                {
                    return Ok((vec![Some(Scalar::StrSlots)], Returns::NonNullSlice(16)));
                }
                if tcx.crate_name(item.def_id().krate).as_str() == "core"
                    && matches!(ret.mode, PassMode::Direct(_))
                    && ret.layout.size.bytes() == 8
                {
                    if let [a, index] = args
                        && let ty::RawPtr(e, _) = *ret.layout.ty.kind()
                        && descriptor(e)
                        && a.layout.ty == ret.layout.ty
                        && index.layout.ty == tcx.types.usize
                        && matches!(a.mode, PassMode::Direct(_))
                        && matches!(index.mode, PassMode::Direct(_))
                    {
                        return Ok((
                            vec![Some(Scalar::NonNull), Some(Scalar::Int(64, false))],
                            Returns::DescriptorStep,
                        ));
                    }
                    if !hidden && let [a] = args {
                        if let ty::RawPtr(e, _) = *ret.layout.ty.kind()
                            && descriptor(e)
                            && non_null(a.layout.ty) == Some(e)
                            && matches!(a.mode, PassMode::Direct(_))
                        {
                            return Ok((
                                vec![Some(if str_slot(a) {
                                    Scalar::StrSlot
                                } else {
                                    Scalar::Opaque
                                })],
                                Returns::DescriptorCast,
                            ));
                        }
                        if str_table(a)
                            && let Some(e) = non_null(ret.layout.ty)
                            && descriptor(e)
                            && non_null(a.layout.ty)
                                .is_some_and(|s| matches!(*s.kind(),ty::Slice(t) if t==e))
                        {
                            return Ok((vec![Some(Scalar::StrSlots)], Returns::DescriptorCast));
                        }
                    }
                    if let [a, index] = args
                        && let ty::Ref(_, e, rustc_ast::Mutability::Not) = *ret.layout.ty.kind()
                        && descriptor(e)
                        && let ty::Ref(_, it, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
                        && iter_type(tcx, it) == Some(Scalar::Iter(IterKind::Descriptors))
                        && index.layout.ty == tcx.types.usize
                    {
                        return Ok((
                            vec![
                                Some(Scalar::Iterator(IterKind::Descriptors)),
                                Some(Scalar::Int(64, false)),
                            ],
                            Returns::StrSlot,
                        ));
                    }
                }
                if !hidden
                    && let [arg] = args
                    && let ty::Ref(_, t, rustc_ast::Mutability::Mut) = *arg.layout.ty.kind()
                    && let Some(inner) = opt_inner(t)
                    && pre(inner).is_some()
                    && let Some(out) = opt_inner(ret.layout.ty)
                    && matches!(*out.kind(),ty::Ref(_,p,rustc_ast::Mutability::Mut) if p==inner)
                    && tcx
                        .opt_item_name(item.def_id())
                        .is_some_and(|s| s.as_str() == "as_mut")
                {
                    return Ok((
                        vec![Some(Scalar::MutAggregate(48))],
                        Returns::Optional(48, true),
                    ));
                }
                if !hidden
                    && let [arg] = args
                    && let ty::Ref(_, t, _) = *arg.layout.ty.kind()
                    && let ty::Adt(def, g) = *t.kind()
                    && tcx.is_lang_item(def.did(), rustc_hir::LangItem::UnsafeCell)
                    && tcx.crate_name(item.def_id().krate).as_str() == "core"
                    && tcx
                        .opt_item_name(item.def_id())
                        .is_some_and(|m| m.as_str() == "get")
                    && matches!(*ret.layout.ty.kind(),ty::RawPtr(e,rustc_ast::Mutability::Mut) if e==g.type_at(0))
                    && let Some(n) = match *g.type_at(0).kind() {
                        ty::RawPtr(_, rustc_ast::Mutability::Mut) => Some(16),
                        ty::Uint(_) | ty::Int(_) if !byte_cell(t) => {
                            thin_size(g.type_at(0)).filter(|n| matches!(n, 1 | 2 | 4 | 8))
                        }
                        _ => None,
                    }
                {
                    return Ok((
                        vec![Some(Scalar::Thin(n, true))],
                        Returns::Reborrow(vec![0]),
                    ));
                }
                if !hidden
                    && let [arg] = args
                    && let ty::Ref(_, t, _) = *arg.layout.ty.kind()
                    && byte_cell(t)
                    && matches!(*ret.layout.ty.kind(),ty::RawPtr(e,rustc_ast::Mutability::Mut) if e==tcx.types.u8)
                    && tcx.crate_name(item.def_id().krate).as_str() == "core"
                    && tcx.item_name(item.def_id()).as_str() == "get"
                {
                    return Ok((
                        vec![Some(Scalar::Ref {
                            bits: 8,
                            mutable: true,
                        })],
                        Returns::Reborrow(vec![0]),
                    ));
                }
                if !hidden
                    && let [arg, other] = args
                    && matches!(arg.mode, PassMode::Pair(..))
                    && matches!(ret.mode, PassMode::Indirect { .. })
                    && ret.layout.size.bytes() == 24
                    && let Some(pair) = opt_inner(arg.layout.ty)
                    && let ty::Tuple(ts) = *pair.kind()
                    && ts.len() == 2
                    && ts[0] == ts[1]
                    && matches!(*ts[0].kind(),ty::Ref(_,e,_) if byte_cell(e))
                    && opt_inner(other.layout.ty) == Some(ts[0])
                    && let Some(triple) = opt_inner(ret.layout.ty)
                    && matches!(*triple.kind(),ty::Tuple(xs) if xs.len()==2 && xs[0]==pair && xs[1]==ts[0])
                    && tcx.crate_name(item.def_id().krate).as_str() == "core"
                    && tcx.item_name(item.def_id()).as_str() == "zip"
                {
                    return Ok((
                        vec![Some(Scalar::Optional(1, true)); 3],
                        Returns::Record(
                            24,
                            vec![
                                (0, Scalar::Optional(1, true)),
                                (
                                    8,
                                    Scalar::Ref {
                                        bits: 8,
                                        mutable: true,
                                    },
                                ),
                                (
                                    16,
                                    Scalar::Ref {
                                        bits: 8,
                                        mutable: true,
                                    },
                                ),
                            ],
                        ),
                    ));
                }
                if !hidden
                    && args.is_empty()
                    && matches!(ret.mode, PassMode::Indirect { .. })
                    && inflate_state(ret.layout.ty)
                    && tcx.crate_name(item.def_id().krate).as_str() == "miniz_oxide"
                    && matches!(tcx.item_name(item.def_id()).as_str(), "default" | "new")
                {
                    return Ok((vec![], Returns::Aggregate(10504)));
                }
                if !hidden && let Some(transport) = cell_table(args, ret) {
                    return Ok(transport);
                }
                if let Some(transport) = nonnull_transport(item, args, ret) {
                    return Ok(transport);
                }
                if !hidden && matches!(ret.layout.ty.kind(), ty::Closure(..)) {
                    // Classify both ends with the same physical capture map.
                    // Reborrows retain the original argument homes at the call site.
                    let incoming = inputs(item, args, ret).ok_or("inputs")?;
                    let out = match ret.mode {
                        PassMode::Direct(_) | PassMode::Pair(..) => {
                            let outgoing =
                                inputs(item, std::slice::from_ref(ret), ret).ok_or("result")?;
                            let lanes = outgoing
                                .into_iter()
                                .collect::<Option<Vec<_>>>()
                                .ok_or("result")?;
                            register_closure(
                                &incoming,
                                lanes,
                                matches!(ret.mode, PassMode::Pair(..)),
                            )
                            .ok_or("result")?
                        }
                        PassMode::Indirect {
                            meta_attrs: None,
                            on_stack: false,
                            ..
                        } => match environment(ret.layout.ty, None).ok_or("result")? {
                            Scalar::Closure(id, None) => {
                                let (size, fields) = layouts.borrow()[id as usize].clone();
                                Returns::Record(size, fields)
                            }
                            Scalar::Owned(n) => Returns::Aggregate(n),
                            _ => return Err("result"),
                        },
                        _ => return Ok((incoming, results(item, args, ret).ok_or("result")?)),
                    };
                    return Ok((incoming, out));
                }
                let result = results(item, args, ret).ok_or("result")?;
                let params = inputs(item, args, ret).ok_or("inputs")?;
                // Only core::ptr::metadata on thin pointers has this
                // contract. A normal raw pointer consumer may access data.
                let id = item.def_id();
                if !hidden
                    && ret.layout.ty.is_unit()
                    && matches!(params.as_slice(), [Some(Scalar::Thin(_, false))])
                    && tcx.crate_name(id.krate).as_str() == "core"
                    && tcx
                        .opt_item_name(id)
                        .is_some_and(|name| name.as_str() == "metadata")
                    && tcx
                        .opt_item_name(tcx.parent(id))
                        .is_some_and(|name| name.as_str() == "metadata")
                {
                    return Ok((params, Returns::UnitMetadata));
                }
                Ok((params, result))
            }
            _ => Err("conv"),
        }
    };
    let core_crate = tcx
        .get_diagnostic_item(rustc_span::sym::NonNull)
        .map(|d| d.krate);
    let unique = |t: ty::Ty<'tcx>| match *t.kind() {
        ty::Adt(d, g)
            if Some(d.did().krate) == core_crate && tcx.item_name(d.did()).as_str() == "Unique" =>
        {
            Some(g.type_at(0))
        }
        _ => None,
    };

    // A slice with protected elements can still transport its data pair
    // and count. Neither lane grants byte access to the elements.
    let slice_transport = |item: ty::Instance<'tcx>,
                           hidden: bool,
                           args: &[Arg<'tcx>],
                           ret: &Arg<'tcx>| {
        use anka_vcode_probe::AllocOp;
        let id = item.def_id();
        let core = Some(id.krate) == core_crate;
        let name = tcx.opt_item_name(id)?;
        let method = name.as_str();
        let pair =
            |a: &Arg<'tcx>| matches!(a.mode, PassMode::Pair(..)) && a.layout.size.bytes() == 16;
        let direct =
            |a: &Arg<'tcx>| matches!(a.mode, PassMode::Direct(_)) && a.layout.size.bytes() == 8;
        let dst = ret.layout.ty;
        let p = Scalar::Opaque;
        let n = Scalar::Int(64, false);
        let lanes = vec![Some(p), Some(n)];
        let wide = Returns::Scalars(vec![p, n]);
        let length = Returns::Scalars(vec![n]);
        if let [ptr, len] = args
            && direct(ptr)
            && let ty::RawPtr(elem, access) = *ptr.layout.ty.kind()
        {
            let constructor = core
                && matches!(
                    method,
                    "slice_from_raw_parts"
                        | "slice_from_raw_parts_mut"
                        | "from_raw_parts"
                        | "from_raw_parts_mut"
                );
            // Sized ptr::from_raw_parts has no physical metadata lane.
            if constructor
                && !hidden
                && len.layout.ty.is_unit()
                && matches!(len.mode, PassMode::Ignore)
                && direct(ret)
                && matches!(*dst.kind(),ty::RawPtr(_,m) if m==access)
            {
                return Some((vec![Some(p)], Returns::Thin(0), Some(AllocOp::Project)));
            }
            if !direct(len) || len.layout.ty != tcx.types.usize {
                return None;
            }
            // Ordinary wrappers still lower their complete CLIF body.
            if !hidden && direct(ret) && dst == tcx.types.usize && !plain(tcx, elem, 32) {
                return Some((lanes, length, None));
            }
            if pair(ret)
                && let ty::RawPtr(slice, out) | ty::Ref(_, slice, out) = *dst.kind()
                && access == out
                && matches!(*slice.kind(),ty::Slice(t) if t==elem)
                && (constructor || (!hidden && dst.is_raw_ptr()))
            {
                // Keep reference validity checks and caller locations.
                let op = (constructor && !hidden && dst.is_raw_ptr()).then_some(AllocOp::MakeSlice);
                return Some((lanes, wide, op));
            }
            return None;
        }
        let [a] = args else { return None };
        if !core || hidden || !pair(a) {
            return None;
        }
        let src = a.layout.ty;
        let target = match *src.kind() {
            ty::RawPtr(t, _) | ty::Ref(_, t, _) => t,
            _ => non_null(src).or_else(|| unique(src))?,
        };
        // Wide casts can discard the metadata of a string or unsized
        // struct as well. Require a count, never a trait-object vtable.
        if !matches!(a.layout.backend_repr,rustc_abi::BackendRepr::ScalarPair(x,y)
            if matches!(x.primitive(),rustc_abi::Primitive::Pointer(_)) && numeric(y)==Some(n))
        {
            return None;
        }
        if direct(ret)
            && method == "cast"
            && ((non_null(src).is_some() && non_null(dst).is_some())
                || (unique(src).is_some() && unique(dst).is_some())
                || matches!((*src.kind(),*dst.kind()),(ty::RawPtr(_,m),ty::RawPtr(_,r)) if m==r))
        {
            return Some((lanes, Returns::Thin(0), Some(AllocOp::Project)));
        }
        let ty::Slice(elem) = *target.kind() else {
            return None;
        };
        if direct(ret) {
            if dst == tcx.types.usize && matches!(method, "len" | "metadata") {
                return Some((lanes, length, Some(AllocOp::SliceLength)));
            }
            let data = match (*src.kind(), *dst.kind()) {
                (ty::Ref(_, _, m), ty::RawPtr(t, r)) if t == elem => match method {
                    "as_ptr" => !r.is_mut(),
                    "as_mut_ptr" => m.is_mut() && r.is_mut(),
                    _ => false,
                },
                _ => false,
            };
            if data {
                return Some((lanes, Returns::Thin(0), Some(AllocOp::Project)));
            }
        }
        if pair(ret) {
            let raw = method == "as_ptr"
                && (non_null(src).is_some() || unique(src).is_some())
                && matches!(*dst.kind(),ty::RawPtr(t,_) if t==target);
            let from = non_null(dst) == Some(target)
                && matches!(*src.kind(),ty::Ref(_,_,m) if (method=="from_ref" && !m.is_mut()) || (method=="from_mut" && m.is_mut()));
            if raw || from {
                return Some((lanes, wide, Some(AllocOp::MakeSlice)));
            }
        }
        None
    };
    // Keep the specialized ABIs above (including slice cursors) first.
    // This last resort transports a single protected pair without granting
    // any byte access. Ordinary wrappers still lower their entire CLIF body.
    let pointer_transport = |item: ty::Instance<'tcx>,
                             hidden: bool,
                             args: &[Arg<'tcx>],
                             ret: &Arg<'tcx>,
                             fallback: bool| {
        use anka_vcode_probe::{AllocOp, ByteOp};
        let id = item.def_id();
        let [a] = args else { return None };
        let core = tcx.get_diagnostic_item(rustc_span::sym::NonNull)?.krate;
        let alloc = tcx
            .lang_items()
            .owned_box()
            .is_some_and(|b| b.krate == id.krate);
        if !(id.krate == core || alloc) || tcx.is_foreign_item(id) {
            return None;
        }
        let pointer = |a: &Arg<'tcx>| {
            matches!(a.mode, PassMode::Direct(_))
                && a.layout.size.bytes() == 8
                && matches!(a.layout.backend_repr, rustc_abi::BackendRepr::Scalar(v)
                    if matches!(v.primitive(), rustc_abi::Primitive::Pointer(_)))
                && match *a.layout.ty.kind() {
                    ty::RawPtr(..) | ty::Ref(..) => true,
                    ty::Adt(d, _) => d.is_struct() && d.repr().transparent(),
                    _ => false,
                }
        };
        if !pointer(a) || !pointer(ret) {
            return None;
        }
        let src = a.layout.ty;
        let dst = ret.layout.ty;
        let name = tcx.opt_item_name(id)?;
        let method = name.as_str();
        let thin = Some(Scalar::Thin(0, false));
        let result = |input, op: Option<ByteOp>| {
            Some((vec![input], Returns::Thin(0), op.map(AllocOp::Bytes)))
        };
        if id.krate == core
            && !hidden
            && method == "cast"
            && non_null(src).is_some()
            && non_null(dst).is_some()
            && (fallback || (str_slot(ret) && !str_slot(a)))
        {
            // Retain the root, displacement and logical limit even for
            // pointees that cannot be represented as inline records.
            return Some((
                vec![thin],
                Returns::NonNull {
                    bytes: 0,
                    align: 1,
                    from: None,
                    borrow: None,
                    aggregate: false,
                },
                Some(AllocOp::Bytes(ByteOp::Identity)),
            ));
        }
        if !fallback {
            // Some earlier classifiers recognize the output alone. A
            // RawVecInner projection must use its actual record, even when
            // the result looks like a scalar reference or a string slot.
            if id.krate == core && !hidden {
                if method == "assume_init_mut"
                    && let ty::Ref(_, wrapper, rustc_ast::Mutability::Mut) = *src.kind()
                    && let ty::Adt(d, g) = *wrapper.kind()
                    && tcx.is_lang_item(d.did(), rustc_hir::LangItem::MaybeUninit)
                    && let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *dst.kind()
                    && inner == g.type_at(0)
                    && let Some(z) = zst(inner, true)
                {
                    return Some((
                        vec![Some(z)],
                        Returns::Scalars(vec![z]),
                        Some(AllocOp::Bytes(ByteOp::Identity)),
                    ));
                }
            }
            if !alloc || !matches!(method, "ptr" | "non_null" | "as_ptr" | "as_mut_ptr") {
                return None;
            }
        }
        // These by-value operations only change the type of the pointer.
        // Neither a cast nor Unique::as_ptr may unpack the pointed-to data.
        if id.krate == core
            && !hidden
            && match method {
                "cast" => unique(src).is_some() && unique(dst).is_some(),
                "as_ptr" => matches!(*dst.kind(), ty::RawPtr(t, rustc_ast::Mutability::Mut)
                if unique(src) == Some(t) || non_null(src) == Some(t)),
                _ => false,
            }
        {
            return result(thin, Some(ByteOp::Identity));
        }
        if alloc
            && !hidden
            && let ty::Ref(_, owner, m) = *src.kind()
            && let ty::Adt(d, g) = *owner.kind()
            && d.did().krate == id.krate
            && d.is_struct()
        {
            let layout = |t| {
                tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                    .ok()
            };
            let field = |t: ty::Ty<'tcx>, i: usize| {
                let ty::Adt(d, g) = *t.kind() else {
                    return None;
                };
                Some(d.non_enum_variant().fields.iter().nth(i)?.ty(tcx, g))
            };
            let kind = tcx.item_name(d.did());
            let size = layout(owner)?.size.bytes();
            let int = Scalar::Int(64, false);
            let project = |n, fields, op| {
                let record = intern_record(n, fields);
                result(Some(Scalar::Closure(record, Some(m.is_mut()))), Some(op))
            };
            // One pointer in a two-word record has its tag at byte 16,
            // independent of Rust's logical field order.
            if kind.as_str() == "NodeRef"
                && !m.is_mut()
                && size == 16
                && matches!(method, "as_leaf_ptr" | "as_internal_ptr")
                && field(owner, 0)? == tcx.types.usize
                && let Some(leaf) = non_null(field(owner, 1)?)
                && let ty::RawPtr(node, rustc_ast::Mutability::Mut) = *dst.kind()
                && (if method == "as_leaf_ptr" {
                    node == leaf
                } else {
                    node.ty_adt_def().is_some_and(|n| {
                        n.did().krate == id.krate
                            && tcx.item_name(n.did()).as_str() == "InternalNode"
                    }) && field(node, 0)? == leaf
                })
            {
                let fields = match (
                    layout(owner)?.fields.offset(0).bytes(),
                    layout(owner)?.fields.offset(1).bytes(),
                ) {
                    (0, 8) => vec![(0, int), (8, Scalar::Opaque)],
                    (8, 0) => vec![(0, Scalar::Opaque), (8, int)],
                    _ => return None,
                };
                return project(16, fields, ByteOp::RawPtr);
            }
            let vec = kind.as_str() == "Vec";
            let raw = kind.as_str() == "RawVec";
            let inner = kind.as_str() == "RawVecInner";
            let deque = kind.as_str() == "VecDeque";
            if (vec
                && matches!(method, "as_ptr" | "as_mut_ptr")
                && m.is_mut() == (method == "as_mut_ptr"))
                || ((inner || raw || (deque && method == "ptr"))
                    && !m.is_mut()
                    && matches!(method, "ptr" | "non_null"))
            {
                let elem = if method == "non_null" {
                    non_null(dst)?
                } else {
                    let ty::RawPtr(e, mode) = *dst.kind() else {
                        return None;
                    };
                    if mode.is_mut() != (method != "as_ptr") {
                        return None;
                    }
                    e
                };
                if !fallback && elem == tcx.types.u8 {
                    return None;
                }
                if !inner && g.type_at(0) != elem {
                    return None;
                }
                let buf = if deque {
                    if size != 32
                        || field(owner, 0)? != tcx.types.usize
                        || field(owner, 1)? != tcx.types.usize
                    {
                        return None;
                    }
                    field(owner, 2)?
                } else if vec {
                    if size != 24
                        || layout(owner)?.fields.offset(0).bytes() != 0
                        || layout(owner)?.fields.offset(1).bytes() != 16
                    {
                        return None;
                    }
                    field(owner, 0)?
                } else {
                    owner
                };
                let storage = if inner {
                    buf
                } else {
                    if layout(buf)?.size.bytes() != 16 || layout(buf)?.fields.offset(0).bytes() != 0
                    {
                        return None;
                    }
                    field(buf, 0)?
                };
                let l = layout(storage)?;
                if l.size.bytes() != 16
                    || l.fields.offset(0).bytes() != 8
                    || l.fields.offset(1).bytes() != 0
                    || unique(field(storage, 0)?) != Some(tcx.types.u8)
                    || !tcx.is_lang_item(
                        field(storage, 2)?.ty_adt_def()?.did(),
                        rustc_hir::LangItem::GlobalAlloc,
                    )
                {
                    return None;
                }
                return if deque {
                    let l = layout(owner)?;
                    let off = l.fields.offset(2).bytes() as u32;
                    let mut fields = vec![
                        (off, int),
                        (off + 8, Scalar::Opaque),
                        (l.fields.offset(0).bytes() as u32, int),
                        (l.fields.offset(1).bytes() as u32, int),
                    ];
                    fields.sort_by_key(|x| x.0);
                    project(32, fields, ByteOp::Pointer)
                } else if vec && !m.is_mut() {
                    // Match the shared Vec handle used by inputs. Only the typed
                    // projection reads its protected allocation cell.
                    result(Some(Scalar::Opaque), Some(ByteOp::Pointer))
                } else if vec {
                    project(24, Scalar::VEC_FIELDS.to_vec(), ByteOp::Pointer)
                } else {
                    project(16, vec![(0, int), (8, Scalar::Opaque)], ByteOp::RawPtr)
                };
            }
        }
        if fallback { result(thin, None) } else { None }
    };
    // One word, one pointer payload and an empty alternative encoded by null.
    fn niche_payload<'tcx>(
        cx: &FullyMonomorphizedLayoutCx<'tcx>,
        l: rustc_middle::ty::layout::TyAndLayout<'tcx>,
    ) -> Option<ty::Ty<'tcx>> {
        let rustc_abi::Variants::Multiple {
            tag_encoding:
                rustc_abi::TagEncoding::Niche {
                    niche_start: 0,
                    untagged_variant,
                    ..
                },
            tag,
            tag_field,
            variants,
            ..
        } = &l.variants
        else {
            return None;
        };
        if l.size.bytes() != 8
            || !matches!(tag.primitive(), rustc_abi::Primitive::Pointer(_))
            || l.fields.offset((*tag_field).into()).bytes() != 0
            || variants.len() != 2
            || variants
                .iter_enumerated()
                .any(|(i, v)| i != *untagged_variant && v.size.bytes() != 0)
        {
            return None;
        }
        let payload = l.for_variant(cx, *untagged_variant);
        (payload.fields.count() == 1 && payload.fields.offset(0).bytes() == 0)
            .then(|| payload.field(cx, 0).ty)
    }

    // A storage map includes MaybeUninit slots and overlapping variant
    // payloads. Only descend through ordinary structs for direct reads.
    fn boxed_integers<'tcx>(
        cx: &FullyMonomorphizedLayoutCx<'tcx>,
        l: rustc_middle::ty::layout::TyAndLayout<'tcx>,
        at: u32,
        depth: u32,
        producer: u32,
        data: &mut anka_vcode_probe::Data,
    ) {
        if depth == 0 || l.size.bytes() == 0 {
            return;
        }
        if l.ty.is_integral() {
            data.boxed_integers
                .insert((producer, at, l.size.bits() as u32));
        } else if matches!(*l.ty.kind(), ty::Adt(d, _) if d.is_struct() && !d.repr().packed()) {
            for i in 0..l.fields.count() {
                boxed_integers(
                    cx,
                    l.field(cx, i),
                    at + l.fields.offset(i).bytes() as u32,
                    depth - 1,
                    producer,
                    data,
                );
            }
        }
    }
    fn slots<'tcx>(
        cx: &FullyMonomorphizedLayoutCx<'tcx>,
        l: rustc_middle::ty::layout::TyAndLayout<'tcx>,
        at: u32,
        depth: u32,
        out: &mut Vec<(u32, Scalar)>,
    ) -> Option<()> {
        if depth == 0 || l.size.bytes() > 1048576 {
            return None;
        }
        let n = l.size.bytes() as u32;
        if n == 0 {
            return Some(());
        }
        if matches!(l.ty.kind(), ty::RawPtr(..) | ty::Ref(..) | ty::FnPtr(..)) {
            out.push((at, Scalar::Opaque));
            if n == 16 {
                let meta = match l.backend_repr {
                    rustc_abi::BackendRepr::ScalarPair(_, v)
                        if matches!(v.primitive(), rustc_abi::Primitive::Pointer(_)) =>
                    {
                        Scalar::Opaque
                    }
                    _ => Scalar::Int(64, false),
                };
                out.push((at + 8, meta));
            }
            return Some(());
        }
        if let rustc_abi::Variants::Multiple {
            variants,
            tag_field,
            tag,
            ..
        } = &l.variants
        {
            if let rustc_abi::Primitive::Int(i, _) = tag.primitive() {
                out.push((
                    at + l.fields.offset((*tag_field).into()).bytes() as u32,
                    Scalar::Int(i.size().bits() as u32, false),
                ));
            }
            for (i, _) in variants.iter_enumerated() {
                slots(cx, l.for_variant(cx, i), at, depth - 1, out)?;
            }
            return Some(());
        }
        match l.fields {
            rustc_abi::FieldsShape::Primitive => out.push((at, Scalar::Int(n * 8, false))),

            _ => {
                if l.fields.count() > 4080 {
                    if matches!(l.ty.kind(),ty::Array(e,_) if e.is_integral()) {
                        // Avoid recursing once per byte. The transfer loop
                        // handles full words followed by a scalar tail.
                        let mut cursor = n & !7;
                        out.push((at, Scalar::Int(cursor * 8, false)));
                        for width in [4, 2, 1] {
                            if n & width != 0 {
                                out.push((at + cursor, Scalar::Int(width * 8, false)));
                                cursor += width;
                            }
                        }
                        return Some(());
                    }
                    return None;
                }
                for i in 0..l.fields.count() {
                    slots(
                        cx,
                        l.field(cx, i),
                        at + l.fields.offset(i).bytes() as u32,
                        depth - 1,
                        out,
                    )?;
                }
            }
        }
        Some(())
    }
    let checked_fields = |layout: rustc_middle::ty::layout::TyAndLayout<'tcx>| {
        if !layout.is_sized()
            || !(1..=4080).contains(&layout.size.bytes())
            || layout.align.abi.bytes() > 16
        {
            return None;
        }
        let mut fields = vec![];
        slots(&FullyMonomorphizedLayoutCx(tcx), layout, 0, 48, &mut fields)?;
        normalize_fields(&mut fields);
        let size = layout.size.bytes() as u32;
        let count = fields.iter().filter(|(_, s)| *s == Scalar::Opaque).count() as u32;
        if anka_vcode_probe::Data::tag_offset(size, count)? > 4080
            || !fields.iter().all(|&(at, s)| match s {
                Scalar::Opaque => at % 8 == 0 && at + 8 <= size,
                Scalar::Int(bits, _) => {
                    matches!(bits, 8 | 16 | 32 | 64 | 128) && at + bits / 8 <= size
                }
                _ => false,
            })
        {
            return None;
        }
        Some((size, fields))
    };
    // A shared Chars cursor uses one tagged root and a count. Preserve
    // that ABI through owned records, reborrows and drop glue, including
    // captures nested in adapters. Never infer a cursor from two tags.
    let refine_cursors = |layout: rustc_middle::ty::layout::TyAndLayout<'tcx>,
                          fields: &mut Vec<(u32, Scalar)>| {
        let Some(slice_iter) = tcx.get_diagnostic_item(rustc_span::sym::SliceIter) else {
            return;
        };
        let cx = FullyMonomorphizedLayoutCx(tcx);
        let mut pending = vec![(layout, 0u32, false)];
        while let Some((owner, base, nested)) = pending.pop() {
            if base % 8 != 0 {
                continue;
            }
            if owner.size.bytes() == 16
                && let ty::Adt(def, _) = *owner.ty.kind()
                && (nested
                    || matches!(layout.ty.kind(), ty::Closure(..) | ty::Tuple(..))
                    || matches!(layout.ty.kind(),ty::Adt(v,_) if v.did().krate==slice_iter.krate && v.is_struct()))
                && (def.did() == slice_iter
                    || (tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option)
                        && layout.size.bytes() > 16)
                    || (def.did().krate == slice_iter.krate
                        && matches!(
                            tcx.item_name(def.did()).as_str(),
                            "Rev" | "Chars" | "Fuse" | "Enumerate" | "Map"
                        )))
                && let Some(
                    cursor @ (Scalar::Iter(IterKind::Plain(_) | IterKind::Descriptors)
                    | Scalar::MaybeIter(IterKind::Plain(_), None)),
                ) = iter_type(tcx, owner.ty)
                && let Ok(j) = fields.binary_search_by_key(&base, |f| f.0)
                && fields[j].1 == Scalar::Opaque
                && fields.get(j + 1) == Some(&(base + 8, Scalar::Opaque))
            {
                fields[j].1 = cursor;
                fields.remove(j + 1);
                continue;
            }
            if owner.size.bytes() <= 16 {
                continue;
            }
            match *owner.ty.kind() {
                ty::Tuple(..) | ty::Closure(..) => {}
                ty::Adt(d, _) if d.is_struct() && !d.repr().packed() && !d.is_unsafe_cell() => {}
                _ => continue,
            }
            for i in 0..owner.fields.count() {
                let field = owner.field(&cx, i);
                let at = base + owner.fields.offset(i).bytes() as u32;
                // Option<Chain<..>> uses a real discriminant before its
                // two optional cursors. Descend only into the Some payload.
                if let Some(t) = option_of(field.ty)
                    && matches!(t.kind(),ty::Adt(v,_) if v.did().krate==slice_iter.krate && tcx.item_name(v.did()).as_str()=="Chain")
                    && let rustc_abi::Variants::Multiple { variants, .. } = &field.variants
                    && let Some((id, _)) = variants
                        .iter_enumerated()
                        .find(|(_, v)| v.fields.count() == 1)
                {
                    let arm = field.for_variant(&cx, id);
                    pending.push((
                        arm.field(&cx, 0),
                        at + arm.fields.offset(0).bytes() as u32,
                        false,
                    ));
                    continue;
                }
                let adapter = owner.size < layout.size
                    && matches!(owner.size.bytes(), 24 | 32)
                    && matches!(field.ty.kind(),ty::Adt(v,_) if v.did()==slice_iter)
                    && fields
                        .iter()
                        .any(|&(p, k)| p == at + 16 && matches!(k, Scalar::Int(64, _)));
                if field.size.bytes() > 16
                    || (field.size.bytes() == 16
                        && (adapter
                            || matches!(owner.ty.kind(),ty::Adt(v,_) if v.did().krate==slice_iter.krate)))
                {
                    pending.push((field, at, adapter));
                    continue;
                }
                if let ty::Adt(chars, _) = *field.ty.kind()
                    && chars.did().krate == slice_iter.krate
                    && tcx.item_name(chars.did()).as_str() == "Chars"
                    && let Some(iter @ Scalar::Iter(IterKind::Plain(1))) = iter_type(tcx, field.ty)
                    && let Ok(j) = fields.binary_search_by_key(&at, |f| f.0)
                    && fields[j].1 == Scalar::Opaque
                    && fields.get(j + 1) == Some(&(at + 8, Scalar::Opaque))
                    && let Some(Scalar::Typed(id)) = typed_record(owner.ty)
                {
                    // The shared layout must match every other field at
                    // its exact relative offset before removing a tag.
                    let start = fields.partition_point(|f| f.0 < base);
                    let end = fields.partition_point(|f| f.0 < base + owner.size.bytes() as u32);
                    let mut expected = fields[start..end].to_vec();
                    expected[j - start].1 = iter;
                    expected.remove(j + 1 - start);
                    for (off, _) in &mut expected {
                        *off -= base;
                    }
                    if layouts.borrow()[id as usize].1 == expected {
                        fields[j].1 = iter;
                        fields.remove(j + 1);
                    }
                }
            }
        }
    };
    let record_map = |layout| {
        let (size, mut fields) = checked_fields(layout)?;
        // Use the same typed slice layout for RSplitN construction
        // and its mutable next receiver. Preserve the remaining bound.
        if let ty::Adt(def, g) = *layout.ty.kind()
            && tcx.crate_name(def.did().krate).as_str() == "core"
            && tcx.item_name(def.did()).as_str() == "RSplitN"
            && g.types().next() == Some(tcx.types.u8)
            && let Some(Scalar::Typed(id)) = typed_record(layout.ty)
        {
            fields = layouts.borrow()[id as usize].1.clone();
        }
        refine_cursors(layout, &mut fields);
        // Pattern::into_searcher returns a shared str and an independent
        // CharIndices cursor. Keep that same slice tag through both mutable
        // search directions, including the inner searcher reborrow.
        if size == 40
            && let ty::Adt(def, args) = *layout.ty.kind()
            && def.is_struct()
            && tcx.crate_name(def.did().krate).as_str() == "core"
            && matches!(
                tcx.item_name(def.did()).as_str(),
                "CharPredicateSearcher" | "MultiCharEqSearcher"
            )
            && args.types().next().is_some_and(|t| matches!(t.kind(), ty::FnDef(..)))
            && matches!(
                fields.as_slice(),
                [
                    (0, Scalar::Opaque),
                    (8, Scalar::Int(64, false)),
                    (16, Scalar::Iter(IterKind::Plain(1))),
                    (32, Scalar::Int(64, false))
                ]
            )
            && let Some(Scalar::Typed(id)) = typed_record(layout.ty)
        {
            let mut expected = fields.clone();
            expected[0].1 = Scalar::RawSlice(1);
            if layouts.borrow()[id as usize].1 == expected {
                fields = expected;
            }
        }
        Some((size, fields))
    };
    let indirect_fields = |a: &Arg<'tcx>| {
        // Tuples and closure environments use the same checked field
        // table as named records. Leave arrays and unions to their own ABIs.
        if !matches!(*a.layout.ty.kind(),ty::Adt(d,_) if d.is_struct() || d.is_enum() || tcx.is_lang_item(d.did(),rustc_hir::LangItem::MaybeUninit))
            && !matches!(a.layout.ty.kind(), ty::Tuple(_) | ty::Closure(..))
        {
            return None;
        }
        if !matches!(
            a.mode,
            PassMode::Indirect {
                meta_attrs: None,
                on_stack: false,
                ..
            }
        ) {
            return None;
        }
        byte_result(a.layout).or_else(|| record_map(a.layout))
    };
    // The stack owner is borrowed in place. Its Vec allocation is a
    // tagged cell, even when the element type is a one-byte enum.
    let vector_owner = |t: ty::Ty<'tcx>| {
        let ty::Adt(d, _) = *t.kind() else {
            return None;
        };
        if !d.is_struct() || d.repr().packed() {
            return None;
        }
        let cx = FullyMonomorphizedLayoutCx(tcx);
        let l = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
            .ok()?;
        if !l.is_sized()
            || l.fields.count() != 2
            || l.size.bytes() > 4080
            || l.align.abi.bytes() > 16
        {
            return None;
        }
        let mut fields = vec![];
        let mut vector = false;
        for i in 0..2 {
            let field = l.field(&cx, i);
            let pos = l.fields.offset(i).bytes() as u32;
            if field
                .ty
                .ty_adt_def()
                .is_some_and(|def| tcx.is_diagnostic_item(rustc_span::sym::Vec, def.did()))
            {
                let mut v = vec![];
                slots(&cx, field, 0, 48, &mut v)?;
                v.sort_by_key(|p| p.0);
                if field.size.bytes() != 24 || v != Scalar::VEC_FIELDS || vector {
                    return None;
                }
                fields.extend(v.into_iter().map(|(off, k)| (pos + off, k)));
                vector = true;
            } else if plain(tcx, field.ty, 32) && matches!(field.size.bytes(), 1 | 2 | 4 | 8) {
                fields.push((pos, Scalar::Int(field.size.bits() as u32, false)));
            } else {
                return None;
            }
        }
        fields.sort_by_key(|p| p.0);
        vector.then(|| Scalar::Closure(intern_record(l.size.bytes() as u32, fields), Some(true)))
    };
    // A direct Result with a word in one arm and a protected pair in the other
    // needs three physical payload registers for its one CLIF payload.
    // Check each variant separately. A union field map cannot tell which
    // value is live, and the backend scalar pair alone cannot prove it.
    let word_result = |a: &Arg<'tcx>| -> Option<u8> {
        use rustc_abi::{Primitive, TagEncoding, Variants};
        let ty::Adt(def, _) = *a.layout.ty.kind() else {
            return None;
        };
        let Variants::Multiple {
            tag,
            tag_encoding: TagEncoding::Direct,
            tag_field,
            variants,
        } = &a.layout.variants
        else {
            return None;
        };
        if !(tcx.is_diagnostic_item(rustc_span::sym::Result, def.did())
            || tcx.is_diagnostic_item(rustc_span::sym::ControlFlow, def.did()))
            || !matches!(a.mode, PassMode::Pair(..))
            || !matches!(tag.primitive(), Primitive::Int(n, _) if n.size().bytes() == 8)
            || !matches!(a.layout.backend_repr, rustc_abi::BackendRepr::ScalarPair(_, payload)
                if matches!(payload.primitive(), Primitive::Pointer(_)))
            || a.layout.fields.offset((*tag_field).into()).bytes() != 0
            || a.layout.size.bytes() != 16
            || a.layout.align.abi.bytes() != 8
            || variants.len() != 2
        {
            return None;
        }
        let cx = FullyMonomorphizedLayoutCx(tcx);
        let mut pointer = None;
        for (idx, _) in variants.iter_enumerated() {
            let mut fields = vec![];
            slots(&cx, a.layout.for_variant(&cx, idx), 0, 48, &mut fields)?;
            if def.discriminant_for_variant(tcx, idx).val != idx.as_usize() as u128 {
                return None;
            }
            match fields.as_slice() {
                [(8, Scalar::Opaque)] if pointer.is_none() => pointer = Some(idx.as_usize() as u8),
                [(8, Scalar::Int(64, false))] => (),
                _ => return None,
            }
        }
        pointer
    };
    // Scalar ABI shape alone cannot prove a tag survives every variant.
    // Check the physical fields at each lane, rejecting overlapping
    // integer/pointer payloads and unsupported scalar widths.
    let pointer_lanes = |a: &Arg<'tcx>, input: bool| {
        use rustc_abi::{BackendRepr, Primitive};
        // A lone &&str capture points to the complete string descriptor.
        if input
            && matches!(a.layout.ty.kind(), ty::Closure(..))
            && matches!(a.mode, PassMode::Direct(_))
            && let Some(fields) = captures_of(a.layout.ty)
            && let [(0, capture)] = fields.as_slice()
            && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *capture.kind()
            && matches!(*inner.kind(),ty::Ref(_,t,rustc_ast::Mutability::Not) if t.is_str())
        {
            return Some(vec![Scalar::SliceRef(1)]);
        }
        let supported = match *a.layout.ty.kind() {
            ty::Adt(d, _) => {
                d.is_struct()
                    || d.is_enum()
                    || tcx.is_lang_item(d.did(), rustc_hir::LangItem::MaybeUninit)
            }
            ty::Closure(..) | ty::Tuple(_) => true,
            ty::RawPtr(t, _) => {
                (!input && !plain(tcx, t, 32))
                    || matches!(
                        t.kind(),
                        ty::Adt(..)
                            | ty::Tuple(_)
                            | ty::Closure(..)
                            | ty::Slice(_)
                            | ty::Dynamic(..)
                    )
            }
            ty::Ref(_, t, outer) => {
                // Aggregate slices carry an opaque data pair and a separate
                // count in both directions. Do not grant a plain byte view.
                match *t.kind() {
                    ty::Slice(e) => {
                        matches!(e.kind(), ty::Adt(..) | ty::Tuple(_) | ty::Ref(..))
                            && (!input
                                || tcx
                                    .layout_of(
                                        ty::TypingEnv::fully_monomorphized().as_query_input(e),
                                    )
                                    .is_ok_and(|l| !l.is_zst()))
                    }
                    // Keep the outer cell opaque. An exclusive inner reference
                    // cannot be forwarded through a shared outer borrow.
                    ty::Ref(_, _, inner) => !input || outer.is_mut() == inner.is_mut(),
                    // A borrowed uninitialized array carries its base only.
                    // Projecting a slice preserves the count and permissions.
                    ty::Array(e, _)
                        if input
                            && matches!(*e.kind(), ty::Adt(def, _)
                        if tcx.is_lang_item(def.did(), rustc_hir::LangItem::MaybeUninit)) =>
                    {
                        true
                    }
                    ty::Adt(..) | ty::Tuple(_) => {
                        !input && matches!(a.mode, PassMode::Direct(_)) && !plain(tcx, t, 32)
                    }
                    _ => false,
                }
            }
            _ => false,
        };
        if !supported || a.layout.align.abi.bytes() != 8 {
            return None;
        }
        let lane = |v: rustc_abi::Scalar| match v.primitive() {
            Primitive::Pointer(_) => Some(Scalar::Opaque),
            Primitive::Int(b, s) if b.size().bits() <= 64 => {
                Some(Scalar::Int(b.size().bits() as u32, s))
            }
            _ => None,
        };
        let lanes = match (&a.mode, a.layout.backend_repr, a.layout.size.bytes()) {
            (PassMode::Direct(_), BackendRepr::Scalar(v), 8) => vec![lane(v)?],
            (PassMode::Pair(..), BackendRepr::ScalarPair(x, y), 16) => vec![lane(x)?, lane(y)?],
            _ => return None,
        };
        if !lanes.contains(&Scalar::Opaque) {
            return None;
        }
        let (_, fields) = checked_fields(a.layout)?;
        if fields.len() != lanes.len()
            || !fields
                .iter()
                .zip(&lanes)
                .enumerate()
                .all(|(i, (&(off, s), &l))| {
                    off == 8 * i as u32
                        && (s == l || matches!((s,l),(Scalar::Int(n,_),Scalar::Int(m,_)) if n==m))
                })
        {
            return None;
        }
        Some(lanes)
    };
    // Classify each remaining input independently. Owned indirect
    // values require a local copy. Borrowed records retain the reference
    // permission and never acquire ownership of their pointer fields.
    let record_inputs = |item: ty::Instance<'tcx>,
                         args: &[Arg<'tcx>],
                         ret: &Arg<'tcx>,
                         tagged_result: bool| {
        let mut params = Vec::new();
        let mut extended = tagged_result;
        for a in args {
            if let Some(active) = word_result(a) {
                params.extend([
                    Some(Scalar::Int(64, false)),
                    Some(Scalar::VariantWord(active)),
                ]);
                extended = true;
                continue;
            }
            if let Some(v) = inputs(item, std::slice::from_ref(a), ret) {
                params.extend(v);
                continue;
            }
            if let Some(v) = pointer_lanes(a, true) {
                // Keep the receiver's protected byte view across Option
                // dispatch and scalar forwarding functions. A pointer and
                // an integer alone do not prove a shared string niche.
                if params.is_empty()
                    && v == [Scalar::Opaque, Scalar::Int(64, false)]
                    && option_of(a.layout.ty).is_some_and(|t| {
                        matches!(*t.kind(), ty::Ref(_, s, rustc_ast::Mutability::Not) if s == tcx.types.str_)
                    })
                    && matches!(results(item, args, a), Some(Returns::NullableView(false, 1)))
                {
                    let id = item.def_id();
                    let combinator = tcx.inherent_impl_of_assoc(id).is_some_and(|imp| {
                        option_of(tcx.type_of(imp).instantiate_identity()).is_some()
                    }) && tcx.opt_item_name(id).is_some_and(|name| match name.as_str() {
                        "and_then" | "map_or" | "map_or_else" => true,
                        // Keep string and length projections distinct
                        // from owned results such as Option<Arc<str>>.
                        "map" => ret.layout.ty == a.layout.ty
                            || option_of(ret.layout.ty) == Some(tcx.types.usize),
                        _ => false,
                    });
                    let forward = tcx.def_kind(id) == rustc_hir::def::DefKind::Fn
                        && matches!(ret.mode, PassMode::Direct(_))
                        && args[1..].iter().all(|arg| arg.layout.ty.is_integral());
                    if combinator || forward {
                        params.push(Some(Scalar::NullableSharedView));
                        extended = true;
                        continue;
                    }
                }
                params.extend(v.into_iter().map(Some));
                extended = true;
                continue;
            }
            if let Some((size, fs)) = indirect_fields(a) {
                params.push(Some(Scalar::OwnedRecord(intern_record(size, fs))));
                extended = true;
                continue;
            }
            let ty::Ref(_, inner, m) = *a.layout.ty.kind() else {
                return None;
            };
            if !matches!(a.mode, PassMode::Direct(_)) {
                return None;
            }
            let env = ty::TypingEnv::fully_monomorphized();
            let mut needs_record = false;
            match *inner.kind() {
                ty::Array(t, _)
                    if m.is_mut()
                        && matches!(*t.kind(), ty::Adt(d, _)
                    if d.is_struct() && !d.repr().packed() && d.destructor(tcx).is_some()) =>
                {
                    ()
                }
                ty::Closure(..) | ty::Tuple(..) => (),
                ty::Array(..) if tagged_result => (),
                ty::Adt(d, _) if tcx.is_lang_item(d.did(), rustc_hir::LangItem::MaybeUninit) => (),
                ty::Adt(d, g) if !d.is_union() && !d.repr().packed() => {
                    // A slice iterator over zero-sized elements stores
                    // a count in its end field. It cannot use the tag
                    // layout of an ordinary pair of endpoints.
                    let zero_iter = |t: ty::Ty<'tcx>| {
                        matches!(*t.kind(),ty::Adt(def,sub)
                            if tcx.is_diagnostic_item(rustc_span::sym::SliceIter,def.did())
                            && tcx.layout_of(env.as_query_input(sub.type_at(1))).is_ok_and(|l|l.is_zst()))
                    };
                    // IterMut carries exclusive cursor state. Its endpoint
                    // must never be treated as an ordinary mutable pointer cell.
                    let iter_mut = tcx
                        .get_diagnostic_item(rustc_span::sym::SliceIter)
                        .is_some_and(|iter| {
                            tcx.parent(d.did()) == tcx.parent(iter)
                                && tcx.item_name(d.did()).as_str() == "IterMut"
                        });
                    if (iter_mut && m.is_mut() && !tagged_result)
                        || zero_iter(inner)
                        || g.types().any(zero_iter)
                    {
                        return None;
                    }
                    if m.is_mut() && !tagged_result {
                        if d.is_enum() {
                            return None;
                        }
                        needs_record =
                            d.non_enum_variant().fields.iter().any(|f| {
                                matches!(f.ty(tcx, g).kind(), ty::RawPtr(..) | ty::Array(..))
                            });
                    }
                }
                _ => return None,
            }
            let layout = tcx.layout_of(env.as_query_input(inner)).ok()?;
            if let Some((size, fields)) = byte_result(layout) {
                params.push(Some(Scalar::Closure(
                    intern_record(size, fields),
                    Some(m.is_mut()),
                )));
                extended = true;
                continue;
            }
            let (size, fs) = record_map(layout)?;
            // A single raw cell may use the compact wrapper ABI. Preserve
            // that boundary unless the layout requires a multi-cell record.
            if needs_record && fs.iter().filter(|(_, s)| *s == Scalar::Opaque).count() < 2 {
                return None;
            }
            if fs.iter().all(|(_, s)| matches!(s, Scalar::Int(..))) {
                if !plain(tcx, inner, 32) || fs.is_empty() {
                    return None;
                }
                let mut end = 0;
                for &(at, kind) in &fs {
                    let Scalar::Int(bits, _) = kind else {
                        return None;
                    };
                    if at != end {
                        return None;
                    }
                    end += bits / 8;
                }
                if end != size {
                    return None;
                }
                params.push(Some(if m.is_mut() {
                    Scalar::MutAggregate(size)
                } else {
                    Scalar::Aggregate(size)
                }));
                extended = true;
                continue;
            }
            params.push(Some(Scalar::Closure(
                intern_record(size, fs),
                Some(m.is_mut()),
            )));
            extended = true;
        }
        extended.then_some(params)
    };
    let tagged_abi = |item: ty::Instance<'tcx>, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        // Neither a shared pointer cell nor an opaque shared slice
        // establishes the write permission needed for a mutable result.
        if matches!(*ret.layout.ty.kind(), ty::Ref(_, _, m) | ty::RawPtr(_, m) if m.is_mut())
            && args.iter().any(|a| {
                matches!(*a.layout.ty.kind(), ty::Ref(_, t, rustc_ast::Mutability::Not)
                    if matches!(t.kind(), ty::Ref(..))
                        || matches!(*t.kind(), ty::Slice(e) if matches!(e.kind(),
                            ty::Adt(..) | ty::Tuple(_) | ty::Ref(..))))
            })
        {
            return None;
        }
        // A tag alone cannot represent an out-of-bounds wrapping
        // cursor. Keep those operations on the deferred raw-step ABI.
        if matches!(ret.layout.ty.kind(), ty::RawPtr(..))
            && tcx.opt_item_name(item.def_id()).is_some_and(|m| {
                matches!(
                    m.as_str(),
                    "wrapping_add"
                        | "wrapping_sub"
                        | "wrapping_offset"
                        | "wrapping_byte_add"
                        | "wrapping_byte_sub"
                        | "wrapping_byte_offset"
                )
            })
        {
            return None;
        }
        let existing = results(item, args, ret);
        let tagged_result = existing.is_none();
        let r = if let Some(r) = existing {
            r
        } else if let Some(active) = word_result(ret) {
            Returns::WordResult(active)
        } else {
            let v = pointer_lanes(ret, false)?;
            if v.len() == 1 {
                Returns::TaggedPointer
            } else if v == [Scalar::Opaque; 2] {
                Returns::TaggedPair
            } else {
                Returns::Scalars(v)
            }
        };
        let params = if let Some(v) = inputs(item, args, ret) {
            tagged_result.then_some(v)?
        } else {
            record_inputs(item, args, ret, tagged_result)?
        };
        Some((params, r))
    };
    let record_output = |item: ty::Instance<'tcx>, ret: &Arg<'tcx>| {
        let (size, fields) = indirect_fields(ret)?;
        // A locally defined closure has the same monomorphized capture
        // layout on both sides of the call. Other hidden types still
        // require a convention at the declaration boundary.
        if matches!(
            tcx.def_kind(item.def_id()),
            rustc_hir::def::DefKind::Fn | rustc_hir::def::DefKind::AssocFn
        ) && matches!(
            tcx.fn_sig(item.def_id())
                .instantiate_identity()
                .skip_binder()
                .output()
                .kind(),
            ty::Alias(ty::Opaque, _)
        ) && !matches!(*ret.layout.ty.kind(), ty::Closure(def, _) if tcx.parent(def) == item.def_id())
        {
            return None;
        }
        Some(Returns::Record(size, fields))
    };
    let indirect_record = |item: ty::Instance<'tcx>, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        let output = record_output(item, ret)?;
        let params = inputs(item, args, ret).or_else(|| {
            let mut params = Vec::new();
            for a in args {
                if let Some(v) = inputs(item, std::slice::from_ref(a), ret) {
                    params.extend(v);
                    continue;
                }
                if let Some((n, fs)) = indirect_fields(a) {
                    params.push(Some(Scalar::OwnedRecord(intern_record(n, fs))));
                    continue;
                }
                // An adapter can hold an exclusive state borrow next to a
                // zero-sized visitor. Preserve both tagged references.
                let ty::Ref(_, inner, m) = *a.layout.ty.kind() else {
                    return None;
                };
                if !m.is_mut() || !matches!(a.mode, PassMode::Direct(_)) {
                    return None;
                }
                let ty::Adt(d, _) = *inner.kind() else {
                    return None;
                };
                if !d.is_struct() || d.repr().packed() || d.non_enum_variant().fields.len() != 2 {
                    return None;
                }
                let env = ty::TypingEnv::fully_monomorphized();
                let l = tcx.layout_of(env.as_query_input(inner)).ok()?;
                if l.size.bytes() != 16 {
                    return None;
                }
                let mut fs = vec![];
                for i in 0..2 {
                    let field = l.field(&FullyMonomorphizedLayoutCx(tcx), i);
                    let ty::Ref(_, t, m) = *field.ty.kind() else {
                        return None;
                    };
                    if !m.is_mut() || field.size.bytes() != 8 {
                        return None;
                    }
                    fs.push((
                        l.fields.offset(i).bytes() as u32,
                        zst(t, true)
                            .or_else(|| vector_owner(t))
                            .unwrap_or(Scalar::Opaque),
                    ));
                }
                fs.sort_by_key(|p| p.0);
                if !fs.iter().any(|(_, s)| matches!(s, Scalar::Zst(..))) {
                    return None;
                }
                params.push(Some(Scalar::Closure(intern_record(16, fs), Some(true))));
            }
            Some(params)
        })?;
        Some((params, output))
    };
    enum Leaf {
        Record,
        Alloc(anka_vcode_probe::AllocOp),
        Try(anka_vcode_probe::TryPlan),
    }
    let try_abi = |item: ty::Instance<'tcx>, hidden: bool, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        use rustc_abi::{BackendRepr, Primitive, TagEncoding, Variants};
        let [a] = args else { return None };
        let id = item.def_id();
        let method = tcx.trait_item_of(id)?;
        let branch = tcx.is_lang_item(method, rustc_hir::LangItem::TryTraitBranch);
        if id.krate != method.krate
            || (!branch && !tcx.is_lang_item(method, rustc_hir::LangItem::TryTraitFromResidual))
        {
            return None;
        }
        let ty::Adt(src, sg) = *a.layout.ty.kind() else {
            return None;
        };
        let ty::Adt(dst, dg) = *ret.layout.ty.kind() else {
            return None;
        };
        let option = tcx.is_lang_item(src.did(), rustc_hir::LangItem::Option);
        let result = tcx.is_diagnostic_item(rustc_span::sym::Result, src.did());
        let flow = tcx.parent(tcx.lang_items().cf_continue_variant()?);
        if !option && !result && src.did() != flow {
            return None;
        }
        let input = a.layout;
        let output = ret.layout;
        // Both indirect operands are caller-owned. The move uses
        // registers and a constant-size frame. Bound physical offsets
        // by the signed 18-bit PLOAD/PSTORE displacement instead.
        const TRY_SPAN: u64 = (1 << 17) - 1;
        let size = |l: rustc_middle::ty::layout::TyAndLayout<'tcx>| {
            u32::try_from(l.size.bytes())
                .ok()
                .filter(|n| u64::from(*n) <= TRY_SPAN)
        };
        let n = size(input)?;
        let m = size(output)?;
        let indirect = |arg: &Arg<'tcx>| {
            matches!(
                arg.mode,
                PassMode::Indirect {
                    meta_attrs: None,
                    on_stack: false,
                    ..
                }
            )
        };
        let tag = |l: rustc_middle::ty::layout::TyAndLayout<'tcx>,
                   i: usize|
         -> Option<Option<(u32, u32, u128)>> {
            let Variants::Multiple {
                tag,
                tag_encoding,
                tag_field,
                ..
            } = &l.variants
            else {
                return matches!(l.variants,Variants::Single{index} if index.as_usize()==i)
                    .then_some(None);
            };
            let value = match tag_encoding {
                TagEncoding::Direct => i as u128,
                TagEncoding::Niche {
                    untagged_variant,
                    niche_variants,
                    niche_start,
                } => {
                    if untagged_variant.as_usize() == i {
                        return Some(None);
                    }
                    if !(niche_variants.start().as_usize()..=niche_variants.end().as_usize())
                        .contains(&i)
                    {
                        return None;
                    }
                    niche_start.wrapping_add((i - niche_variants.start().as_usize()) as u128)
                }
            };
            let width = match tag.primitive() {
                Primitive::Pointer(_) if value == 0 => 0,
                Primitive::Int(b, _) if b.size().bytes() <= 16 => b.size().bytes() as u32,
                _ => return None,
            };
            Some(Some((
                l.fields.offset((*tag_field).into()).bytes() as u32,
                width,
                value,
            )))
        };
        let field = |l: rustc_middle::ty::layout::TyAndLayout<'tcx>, i: usize| {
            let f = match &l.variants {
                Variants::Multiple { variants, .. } => &variants.iter().nth(i)?.fields,
                Variants::Single { index } if index.as_usize() == i => &l.fields,
                _ => return None,
            };
            Some(if f.count() == 0 {
                0
            } else {
                f.offset(0).bytes() as u32
            })
        };
        let impossible = input.is_uninhabited() && matches!(a.mode, PassMode::Ignore);
        let mut invert = false;
        let mut write = None;
        let mut at = 0;
        if branch {
            if hidden || dst.did() != flow || n != m || indirect(a) != indirect(ret) {
                return None;
            }
            // Continue is variant 0, Break is 1. Option stores Some
            // second. A direct Option tag therefore has to flip.
            for i in 0..2 {
                let j = if option { 1 - i } else { i };
                if let Variants::Single { index } = &input.variants
                    && index.as_usize() != i
                {
                    if !matches!(&output.variants,Variants::Single{index} if index.as_usize()!=j) {
                        return None;
                    }
                    continue;
                }
                if !(option && i == 0) && field(input, i)? != field(output, j)? {
                    return None;
                }
                let x = tag(input, i)?;
                let y = tag(output, j)?;
                if x != y {
                    let (pos, width, value) = x?;
                    if !option
                        || width == 0
                        || value != i as u128
                        || y != Some((pos, width, j as u128))
                    {
                        return None;
                    }
                    write = x;
                    invert = true;
                }
            }
        } else if !impossible {
            if src != dst {
                return None;
            }
            let i = if option { 0 } else { 1 };
            // Only the reflexive From<E> for E conversion can be elided.
            if (result && sg.type_at(1) != dg.type_at(1))
                || (src.did() == flow && sg.type_at(0) != dg.type_at(0))
            {
                return None;
            }
            if !matches!(input.variants,Variants::Single{index} if index.as_usize()==i)
                || field(input, i)? != 0
            {
                return None;
            }
            at = field(output, i)?;
            if at.checked_add(n)? > m {
                return None;
            }
            write = tag(output, i)?;
        }
        let describe = |arg: &Arg<'tcx>| {
            let mut fields = vec![];
            let mut lanes = vec![];
            let lane = |v: rustc_abi::Scalar| match v.primitive() {
                Primitive::Pointer(_) => Some(Scalar::Opaque),
                Primitive::Int(b, s) if b.size().bits() <= 64 => {
                    Some(Scalar::Int(b.size().bits() as u32, s))
                }
                _ => None,
            };
            if indirect(arg) {
                slots(
                    &FullyMonomorphizedLayoutCx(tcx),
                    arg.layout,
                    0,
                    48,
                    &mut fields,
                )?;
                fields.sort_by_key(|&(pos, s)| {
                    (
                        pos,
                        match s {
                            Scalar::Int(b, _) => b,
                            _ => 0,
                        },
                    )
                });
                fields.dedup();
            } else {
                match (&arg.mode, arg.layout.backend_repr) {
                    (PassMode::Ignore, _) if arg.layout.size.bytes() == 0 => (),
                    (
                        PassMode::Cast {
                            pad_i32: false,
                            cast,
                        },
                        _,
                    ) if arg.layout.size.bytes() == 8
                        && cast.rest_offset.is_none()
                        && cast.prefix.iter().all(Option::is_none)
                        && cast.rest.total.bytes() == 8
                        && cast.rest.unit.size == cast.rest.total
                        && cast.rest.unit.kind == rustc_abi::RegKind::Integer =>
                    {
                        let mut fs = vec![];
                        slots(&FullyMonomorphizedLayoutCx(tcx), arg.layout, 0, 48, &mut fs)?;
                        if fs.iter().any(|(_, s)| *s == Scalar::Opaque) {
                            return None;
                        }
                        lanes.push(Scalar::Int(64, false));
                    }
                    (PassMode::Direct(_), BackendRepr::Scalar(v)) => lanes.push(lane(v)?),
                    (PassMode::Pair(..), BackendRepr::ScalarPair(x, y))
                        if arg.layout.size.bytes() == 16 =>
                    {
                        lanes.extend([lane(x)?, lane(y)?])
                    }
                    _ => return None,
                }
                fields.extend(lanes.iter().enumerate().map(|(i, &s)| (i as u32 * 8, s)));
            }
            let cells = fields
                .iter()
                .filter_map(|&(pos, k)| (k == Scalar::Opaque).then_some(pos))
                .collect::<Vec<_>>();
            if arg.layout.size.bytes().next_multiple_of(16) + 16 * cells.len() as u64 > TRY_SPAN {
                return None;
            }
            Some((fields, lanes, cells))
        };
        let (inf, mut ins, ip) = describe(a)?;
        let (mut outf, outs, op) = describe(ret)?;
        if branch && ip != op {
            return None;
        }
        if !ip.iter().all(|&p| op.contains(&(at + p))) {
            return None;
        }
        if let Some((pos, 0, _)) = write {
            if !op.contains(&pos) || ip.iter().any(|&p| at + p == pos) {
                return None;
            }
            write = None;
        }
        let cells = op
            .iter()
            .map(|&p| {
                if indirect(a) {
                    ip.iter().position(|&q| at + q == p)
                } else {
                    ins.iter()
                        .enumerate()
                        .position(|(j, &k)| k == Scalar::Opaque && at + 8 * j as u32 == p)
                }
            })
            .collect();
        // A residual has only the Err variant. Preserve a proven
        // scalar borrow across its move when Ok cannot supply a
        // competing cell at this offset.
        if result
            && !branch
            && indirect(ret)
            && ins == [Scalar::Opaque]
            && plain(tcx, dg.type_at(0), 32)
            && let Some(lane @ Scalar::Ref { .. }) = scalar_ref(sg.type_at(1))
            && let Some((_, field)) = outf
                .iter_mut()
                .find(|(pos, s)| *pos == at && *s == Scalar::Opaque)
        {
            ins[0] = lane;
            *field = lane;
        }
        let params = if indirect(a) {
            vec![Some(Scalar::OwnedRecord(intern_record(n, inf)))]
        } else {
            ins.into_iter().map(Some).collect()
        };
        let r = if indirect(ret) {
            Returns::Record(m, outf)
        } else {
            match outs.as_slice() {
                [Scalar::Opaque] => Returns::Thin(0),
                [Scalar::Opaque, Scalar::Opaque] => Returns::TraitObject(false),
                [Scalar::Int(8 | 16 | 32 | 64, _), Scalar::Opaque]
                | [Scalar::Opaque, Scalar::Int(8 | 16 | 32 | 64, _)] => Returns::Scalars(outs),
                _ if !outs.contains(&Scalar::Opaque) => Returns::Scalars(outs),
                _ => return None,
            }
        };
        // Keep rustc's unreachable terminator for a residual with no inhabitants.
        let plan = (!impossible).then_some(anka_vcode_probe::TryPlan {
            input: n,
            output: m,
            payload: at,
            cells,
            tag: write,
            invert,
        });
        Some((params, r, plan))
    };
    let classify_transport = |item: ty::Instance<'tcx>,
                              conv: rustc_abi::CanonAbi,
                              variadic: bool,
                              hidden: bool,
                              args: &[Arg<'tcx>],
                              ret: &Arg<'tcx>| {
        let decision = classify(item, conv, variadic, hidden, args, ret);
        if !variadic
            && conv == rustc_abi::CanonAbi::Rust
            && let Some(active) = word_result(ret)
            && let Some(p) = record_inputs(item, args, ret, true)
        {
            return Ok((p, Returns::WordResult(active), Some(Leaf::Record)));
        }
        if decision.is_err()
            && !variadic
            && !hidden
            && conv == rustc_abi::CanonAbi::Rust
            && tcx
                .lang_items()
                .sized_trait()
                .is_some_and(|d| d.krate == item.def_id().krate)
            && tcx
                .opt_item_name(item.def_id())
                .is_some_and(|n| n.as_str() == "replace")
            && tcx
                .opt_item_name(tcx.parent(item.def_id()))
                .is_some_and(|n| n.as_str() == "mem")
            && let [dst, src] = args
            && let ty::Ref(_, t, rustc_ast::Mutability::Mut) = *dst.layout.ty.kind()
            && matches!(dst.mode, PassMode::Direct(_))
            && t == src.layout.ty
            && t == ret.layout.ty
        {
            if let Some((size, fs)) = indirect_fields(ret)
                && matches!(
                    src.mode,
                    PassMode::Indirect {
                        meta_attrs: None,
                        on_stack: false,
                        ..
                    }
                )
            {
                let idx = intern_record(size, fs.clone());
                return Ok((
                    vec![
                        Some(Scalar::Closure(idx, Some(true))),
                        Some(Scalar::OwnedRecord(idx)),
                    ],
                    Returns::Record(size, fs),
                    Some(Leaf::Record),
                ));
            }
            if matches!(t.kind(), ty::RawPtr(..))
                && ret.layout.size.bytes() == 8
                && matches!(ret.mode, PassMode::Direct(_))
            {
                let idx = intern_record(8, vec![(0, Scalar::Opaque)]);
                return Ok((
                    vec![Some(Scalar::Closure(idx, Some(true))), Some(Scalar::Opaque)],
                    Returns::TaggedPointer,
                    Some(Leaf::Alloc(anka_vcode_probe::AllocOp::ReplacePointer)),
                ));
            }
        }
        if decision.is_err()
            && !variadic
            && conv == rustc_abi::CanonAbi::Rust
            && let Some((p, r, plan)) = try_abi(item, hidden, args, ret)
        {
            return Ok((p, r, plan.map(Leaf::Try)));
        }
        if decision.is_err()
            && !variadic
            && conv == rustc_abi::CanonAbi::Rust
            && let Some((p, r, op)) = slice_transport(item, hidden, args, ret)
        {
            return Ok((p, r, op.map(Leaf::Alloc)));
        }
        if decision.is_err()
            && !variadic
            && conv == rustc_abi::CanonAbi::Rust
            && matches!(ret.layout.ty.kind(), ty::Adt(..))
            && let Some((params, ret)) = indirect_record(item, args, ret)
        {
            return Ok((params, ret, Some(Leaf::Record)));
        }
        if matches!(decision, Err("inputs"))
            && !variadic
            && !hidden
            && conv == rustc_abi::CanonAbi::Rust
            && let [a, rest @ ..] = args
            && matches!(a.mode, PassMode::Direct(_))
            && let ty::Ref(_, t, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
            && let Some(receiver) = vector_owner(t)
            && let Some(r @ Returns::Scalars(_)) = results(item, args, ret)
            && let Some(mut p) = inputs(item, rest, ret)
        {
            p.insert(0, Some(receiver));
            return Ok((p, r, None));
        }
        // Preserve rustc's generated control flow and its real destructor
        // imports. Restrict this ABI to the actual Drop impl and glue.
        // A plain method named drop cannot acquire a mutable record.
        if decision.is_err()
            && !variadic
            && !hidden
            && conv == rustc_abi::CanonAbi::Rust
            && ret.layout.ty.is_unit()
            && matches!(ret.mode, PassMode::Ignore)
            && let [a] = args
            && matches!(a.mode, PassMode::Direct(_))
            && a.layout.size.bytes() == 8
        {
            let owner = match *a.layout.ty.kind() {
                ty::RawPtr(t, m)
                    if m.is_mut()
                        && matches!(item.def, ty::InstanceKind::DropGlue(_,Some(v)) if v == t) =>
                {
                    Some(t)
                }
                ty::Ref(_, t, m)
                    if m.is_mut()
                        && t.ty_adt_def()
                            .and_then(|d| d.destructor(tcx))
                            .is_some_and(|d| d.did == item.def_id()) =>
                {
                    Some(t)
                }
                _ => None,
            };
            if let Some(t) = owner {
                let env = ty::TypingEnv::fully_monomorphized();
                if let Ok(l) = tcx.layout_of(env.as_query_input(t))
                    && l.is_sized()
                {
                    let mut fields = vec![];
                    let lane = if l.size.bytes() != 0
                        && slots(&FullyMonomorphizedLayoutCx(tcx), l, 0, 48, &mut fields).is_some()
                    {
                        normalize_fields(&mut fields);
                        refine_cursors(l, &mut fields);
                        Scalar::Closure(intern_record(l.size.bytes() as u32, fields), Some(true))
                    } else {
                        Scalar::Opaque
                    };
                    return Ok((vec![Some(lane)], Returns::Scalars(vec![]), None));
                }
            }
        }
        let decision = if !variadic
            && conv == rustc_abi::CanonAbi::Rust
            && let Some(transport) = pointer_transport(item, hidden, args, ret, decision.is_err())
        {
            Ok((transport.0, transport.1, transport.2.map(Leaf::Alloc)))
        } else {
            decision.map(|(p, r)| {
                // A direct NonNull cast with an existing cursor ABI keeps
                // both metadata registers as well as the tagged root.
                let op = if !hidden
                    && matches!(
                        r,
                        Returns::NonNull {
                            from: None,
                            borrow: None,
                            ..
                        }
                    )
                    && matches!(args, [a] if non_null(a.layout.ty).is_some())
                    && non_null(ret.layout.ty).is_some()
                    && tcx
                        .get_diagnostic_item(rustc_span::sym::NonNull)
                        .is_some_and(|nn| nn.krate == item.def_id().krate)
                    && tcx
                        .opt_item_name(item.def_id())
                        .is_some_and(|n| n.as_str() == "cast")
                {
                    Some(anka_vcode_probe::AllocOp::Bytes(
                        anka_vcode_probe::ByteOp::Identity,
                    ))
                } else {
                    None
                };
                (p, r, op.map(Leaf::Alloc))
            })
        };
        // Keep specialized casts, projections and allocation operations
        // ahead of the opaque transport fallback.
        if decision.is_err()
            && !variadic
            && conv == rustc_abi::CanonAbi::Rust
            && let Some((p, r)) = tagged_abi(item, args, ret)
        {
            return Ok((p, r, None));
        }
        // Preserve specialized tuple conventions (including borrowed
        // slices) before falling back to an indirect field table.
        if decision.is_err()
            && !variadic
            && conv == rustc_abi::CanonAbi::Rust
            && matches!(ret.layout.ty.kind(), ty::Closure(..) | ty::Tuple(_))
            && let Some((params, ret)) = indirect_record(item, args, ret)
        {
            return Ok((params, ret, Some(Leaf::Record)));
        }
        // Existing transports have priority, including direct scalar
        // wrappers whose rustc storage is passed indirectly.
        if decision.is_err()
            && !variadic
            && conv == rustc_abi::CanonAbi::Rust
            && let Some(r) = record_output(item, ret)
            && let Some(p) = record_inputs(item, args, ret, false)
        {
            return Ok((p, r, Some(Leaf::Record)));
        }
        #[cfg(anka_survey)]
        if let Err(kind) = &decision {
            if item == instance {
                survey::event(&["rejected", kind]);
            } else {
                rejected
                    .borrow_mut()
                    .insert(tcx.symbol_name(item).name, (item, *kind));
            }
        }
        decision
    };
    let classify = |item, conv, variadic, hidden, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        classify_transport(item, conv, variadic, hidden, args, ret).map(|(p, r, _)| (p, r))
    };
    let (params, result, transport) = classify_transport(
        instance,
        abi.conv,
        abi.c_variadic,
        incoming,
        explicit,
        &abi.ret,
    )
    .unwrap_or_else(|_kind| fail("unsupported scalar ABI"));
    // AOM v6 has 63 usable name bytes. Use the same stable identity
    // on both sides of a library boundary, independent of codegen unit.
    let link_name = |item: ty::Instance<'tcx>, s: &str, ret: &Returns| {
        // AOM v6 exposes one scalar return tag. Distinguish the Rust
        // two-register return convention in the link identity.
        let qualified;
        let s = match ret {
            Returns::CCopy | Returns::Foreign(_) | Returns::CInteger(_) | Returns::CWideResult => {
                // A C calling convention does not imply an external name.
                // Mirror rustc's explicit symbol and no_mangle decisions.
                use rustc_middle::middle::codegen_fn_attrs::CodegenFnAttrFlags as Flags;
                let attrs = tcx.codegen_instance_attrs(item.def);
                if tcx.is_foreign_item(item.def_id())
                    || attrs.symbol_name.is_some()
                    || attrs
                        .flags
                        .intersects(Flags::NO_MANGLE | Flags::RUSTC_STD_INTERNAL_SYMBOL)
                {
                    if s.len() > 63 {
                        fail("external C symbol exceeds 63 AOM name bytes");
                    }
                    return s.to_owned();
                }
                s
            }
            Returns::FloatStatus128 => {
                qualified = format!("__ankaF128Status_{s}");
                &qualified
            }
            Returns::Aggregate(size) => {
                qualified = format!("__ankaAggregate{size}_{s}");
                &qualified
            }
            Returns::Overflow128 => {
                qualified = format!("__ankaOverflow128_{s}");
                &qualified
            }
            Returns::Option128 => {
                qualified = format!("__ankaOpt128_{s}");
                &qualified
            }
            Returns::Argument => {
                qualified = format!("__ankaArg_{s}");
                &qualified
            }
            Returns::RawWaker => {
                qualified = format!("__ankaRawWaker_{s}");
                &qualified
            }
            Returns::WakerTable => {
                qualified = format!("__ankaWakeTable_{s}");
                &qualified
            }
            Returns::OptionalError => {
                qualified = format!("__ankaOptError_{s}");
                &qualified
            }
            Returns::TraitObject(write) => {
                qualified = format!("__ankaDyn{}_{s}", u8::from(*write));
                &qualified
            }
            Returns::Format => {
                qualified = format!("__ankaFmt_{s}");
                &qualified
            }
            Returns::Reborrow(sources) => {
                let key = sources
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join("x");
                qualified = format!("__ankaReborrow{key}_{s}");
                &qualified
            }
            Returns::BorrowPair {
                first: x,
                second: y,
                ..
            } => {
                qualified = format!("__ankaOptPair{x}x{y}_{s}");
                &qualified
            }
            Returns::NullableView(true, 1) => {
                qualified = format!("__ankaNullableMutView_{s}");
                &qualified
            }
            Returns::NullableView(false, 1) => {
                qualified = format!("__ankaNullableView_{s}");
                &qualified
            }
            Returns::NullableView(write, n) => {
                let mode = if *write { "Mut" } else { "" };
                qualified = format!("__ankaNullable{mode}View{n}_{s}");
                &qualified
            }
            Returns::TaggedRaw(1, 0, false) => {
                qualified = format!("__ankaOptRaw_{s}");
                &qualified
            }
            Returns::TaggedRaw(tag, n, write) => {
                qualified = format!("__ankaTag{tag}x{n}x{}_{s}", u8::from(*write));
                &qualified
            }
            Returns::IndexedRef(n, true) => {
                qualified = format!("__ankaIndexMut{n}_{s}");
                &qualified
            }
            Returns::IndexedRef(n, false) => {
                qualified = format!("__ankaIndex{n}_{s}");
                &qualified
            }
            Returns::Bound(n) => {
                qualified = format!("__ankaBound{n}_{s}");
                &qualified
            }
            Returns::Optional(n, true) => {
                qualified = format!("__ankaOptMut{n}_{s}");
                &qualified
            }
            Returns::Optional(n, false) => {
                qualified = format!("__ankaOptRef{n}_{s}");
                &qualified
            }
            Returns::ArrayRef(bytes, mutable) => {
                let kind = if *mutable { "MutArray" } else { "Array" };
                qualified = format!("__anka{kind}{bytes}_{s}");
                &qualified
            }
            Returns::StrSlots => {
                qualified = format!("__ankaStrSlots_{s}");
                &qualified
            }
            Returns::FormatRef(erased) => {
                qualified = format!("__ankaFmtRef{}_{s}", u8::from(*erased));
                &qualified
            }
            Returns::DescriptorCast => {
                qualified = format!("__ankaDescriptorCast_{s}");
                &qualified
            }
            Returns::NonNullStep(_) => {
                qualified = format!("__ankaNonNullStep_{s}");
                &qualified
            }
            Returns::DescriptorStep => {
                qualified = format!("__ankaDescriptorStep_{s}");
                &qualified
            }
            Returns::PanicLocation => {
                qualified = format!("__ankaPanicLocation_{s}");
                &qualified
            }
            Returns::CallerLocation => {
                qualified = format!("__ankaCallerLocation_{s}");
                &qualified
            }
            Returns::StrSlot => {
                qualified = format!("__ankaStrSlot_{s}");
                &qualified
            }
            Returns::ByteCursor(false) => {
                qualified = format!("__ankaSharedBytes_{s}");
                &qualified
            }
            Returns::ByteCursor(true) => {
                qualified = format!("__ankaMutBytes_{s}");
                &qualified
            }
            Returns::RawStep(n, write) => {
                qualified = format!("__ankaStep{}x{n}_{s}", u8::from(*write));
                &qualified
            }
            Returns::UnitMetadata => {
                qualified = format!("__ankaUnitMeta_{s}");
                &qualified
            }
            Returns::WithMetadata(n, write) => {
                qualified = format!("__ankaMeta{}x{n}_{s}", u8::from(*write));
                &qualified
            }
            Returns::Opaque { erased, borrow } => {
                qualified = format!(
                    "__ankaOpaque{}x{}_{s}",
                    u8::from(*erased),
                    borrow.map_or(0, |w| 1 + u8::from(w))
                );
                &qualified
            }
            Returns::NonNull {
                bytes,
                align,
                from,
                borrow,
                ..
            } => {
                qualified = format!(
                    "__ankaNN{bytes}x{align}x{}x{}_{s}",
                    from.map_or(0, |w| 1 + u8::from(w)),
                    borrow.map_or(0, |w| 1 + u8::from(w))
                );
                &qualified
            }
            Returns::ThinCast(n, write) => {
                qualified = format!("__ankaRawCast{}x{n}_{s}", u8::from(*write));
                &qualified
            }
            Returns::Projection(n, w, lane) => {
                qualified = format!("__ankaProject{lane}x{}x{n}_{s}", u8::from(*w));
                &qualified
            }
            Returns::SelectedPointer(n, write) => {
                qualified = format!("__ankaSelectPtr{}x{n}_{s}", u8::from(*write));
                &qualified
            }
            Returns::WordResult(active) => {
                qualified = format!("__ankaWordResult{active}_{s}");
                &qualified
            }
            Returns::TaggedPair => {
                qualified = format!("__ankaTags_{s}");
                &qualified
            }
            Returns::TaggedPointer => {
                qualified = format!("__ankaTagged_{s}");
                &qualified
            }
            Returns::Thin(n) => {
                qualified = format!("__ankaThin{n}_{s}");
                &qualified
            }
            Returns::Record(n, fields) => {
                let mut key = format!("__ankaRecord{n}");
                if *n == 24 && fields.as_slice() == Scalar::VEC_FIELDS {
                    key.push_str("vec");
                }
                for (offset, kind) in fields {
                    match kind {
                        Scalar::Ref { bits, .. } => key.push_str(&format!("r{offset}x{bits}")),
                        Scalar::UnionData => key.push_str("union"),
                        Scalar::IterTag => key.push_str("outer"),
                        Scalar::MaybeIter(IterKind::Plain(1), None) => {
                            key.push_str(&format!("m{offset}"))
                        }
                        Scalar::MaybeIter(IterKind::Plain(n), None) => {
                            key.push_str(&format!("mi{offset}x{n}"))
                        }
                        Scalar::MaybeIter(IterKind::Mutable(n), None) => {
                            key.push_str(&format!("mm{offset}x{n}"))
                        }
                        Scalar::MaybeIter(IterKind::Pointers, None) => {
                            key.push_str(&format!("mp{offset}"))
                        }
                        Scalar::MaybeIter(_, Some((d, v))) => {
                            key.push_str(&format!("m{offset}x{d}x{v}"))
                        }
                        Scalar::Optional(n, false) => key.push_str(&format!("head{n}")),
                        Scalar::MaybeSlice(n) => key.push_str(&format!("optional{n}")),
                        Scalar::OptionPtr => key.push_str("optptr"),
                        Scalar::ResultView(write) => {
                            key.push_str(if *write { "resultmut" } else { "result" })
                        }
                        Scalar::Iter(IterKind::Mutable(n)) => {
                            key.push_str(&format!("m{offset}x{n}"))
                        }
                        Scalar::Iter(IterKind::Plain(n)) if *n != 1 => {
                            key.push_str(&format!("i{offset}x{n}"))
                        }
                        Scalar::Zst(n, w) => {
                            key.push_str(&format!("z{offset}x{n}x{}", u8::from(*w)))
                        }
                        Scalar::MutAggregate(n) => key.push_str(&format!("a{offset}x{n}")),
                        Scalar::Closure(_, Some(true)) => key.push_str(&format!("c{offset}")),
                        Scalar::DynData(true) => key.push_str(&format!("writer{offset}")),
                        Scalar::FormatRef => key.push_str(&format!("fmtref{offset}")),
                        Scalar::Formatter => key.push_str(&format!("f{offset}")),
                        Scalar::Iter(IterKind::Descriptors) => {
                            key.push_str(&format!("dsc{offset}"))
                        }
                        Scalar::Iter(IterKind::Parts) => key.push_str(&format!("part{offset}")),
                        Scalar::Iter(IterKind::Pointers) => key.push_str(&format!("p{offset}")),
                        Scalar::Iter(IterKind::Plain(_)) => key.push_str(&format!("i{offset}")),
                        Scalar::MutSlice(stride) => key.push_str(&format!("w{offset}x{stride}")),
                        Scalar::RawSlice(stride) => key.push_str(&format!("s{offset}x{stride}")),
                        _ => {}
                    }
                }
                qualified = format!("{key}_{s}");
                &qualified
            }
            Returns::MaybeIter(k) => {
                let kind = match k {
                    IterKind::Plain(n) => format!("{n}"),
                    IterKind::Mutable(n) => format!("Mut{n}"),
                    IterKind::Parts => "Part".to_owned(),
                    IterKind::Descriptors => "Desc".to_owned(),
                    IterKind::Pointers => "Ptr".to_owned(),
                };
                qualified = format!("__ankaMaybeIter{kind}_{s}");
                &qualified
            }
            Returns::Iter(IterKind::Parts) => {
                qualified = format!("__ankaPartIter_{s}");
                &qualified
            }
            Returns::Iter(IterKind::Descriptors) => {
                qualified = format!("__ankaDescIter_{s}");
                &qualified
            }
            Returns::Iter(IterKind::Pointers) => {
                qualified = format!("__ankaPtrIter_{s}");
                &qualified
            }
            Returns::Iter(IterKind::Plain(1)) => {
                qualified = format!("__ankaByteIter_{s}");
                &qualified
            }
            Returns::Iter(IterKind::Mutable(n)) => {
                qualified = format!("__ankaIterMut{n}_{s}");
                &qualified
            }
            Returns::Iter(IterKind::Plain(n)) => {
                qualified = format!("__ankaIter{n}_{s}");
                &qualified
            }
            Returns::Tail(header, width, write) => {
                let access = if *write { "Mut" } else { "Shared" };
                qualified = format!("__anka{access}Tail{header}x{width}_{s}");
                &qualified
            }
            Returns::NonNullSlice(n) => {
                qualified = format!("__ankaNNSlice{n}_{s}");
                &qualified
            }
            Returns::Slice(n, true, _) => {
                qualified = format!("__ankaMutSlice{n}_{s}");
                &qualified
            }
            Returns::Slice(_, false, _) => {
                qualified = format!("__ankaSlice_{s}");
                &qualified
            }
            Returns::Scalars(v) => match v.as_slice() {
                [Scalar::Int(128, _) | Scalar::Float(128)] => {
                    qualified = format!("__ankaW_{s}");
                    &qualified
                }
                [x, y] => {
                    let label = |lane: &Scalar| match lane {
                        Scalar::OpaqueField(_) => {
                            unreachable!("record field cannot be an argument")
                        }
                        Scalar::Opaque
                        | Scalar::Part
                        | Scalar::Typed(_)
                        | Scalar::Closure(..)
                        | Scalar::OwnedRecord(_) => "opaque".into(),
                        Scalar::NonNull => "nn".into(),
                        Scalar::Thin(n, w) => format!("ptr{}x{n}", u8::from(*w)),
                        Scalar::Int(bits, true) => format!("i{bits}"),
                        Scalar::Int(bits, false) => format!("u{bits}"),
                        Scalar::Packed(_)
                        | Scalar::Owned(_)
                        | Scalar::Iter(_)
                        | Scalar::UnionData
                        | Scalar::IterTag
                        | Scalar::MaybeIter(..)
                        | Scalar::FormatRef
                        | Scalar::SliceRef(_)
                        | Scalar::SliceReceiver(_)
                        | Scalar::NestedAggregate(_)
                        | Scalar::MaybeSlice(_)
                        | Scalar::SlicePair(..)
                        | Scalar::Nested(_)
                        | Scalar::ResultView(_)
                        | Scalar::OptionPtr
                        | Scalar::CountedIter(..)
                        | Scalar::IterPair(..)
                        | Scalar::IterGroup(..)
                        | Scalar::FlaggedIter
                        | Scalar::WideIter
                        | Scalar::Zst(..)
                        | Scalar::NullableMutView
                        | Scalar::NullableSharedView
                        | Scalar::StrPresence
                        | Scalar::PtrSlots
                        | Scalar::StrSlots
                        | Scalar::Cursor(_)
                        | Scalar::PartPosition
                        | Scalar::VariantWord(_)
                        | Scalar::TaggedRaw(..)
                        | Scalar::Optional(..)
                        | Scalar::SharedTail(..)
                        | Scalar::MutTail(..)
                        | Scalar::SliceArg(..)
                        | Scalar::MutSlice(_)
                        | Scalar::RawSlice(_)
                        | Scalar::Template(_)
                        | Scalar::Vector(_)
                        | Scalar::Tail
                        | Scalar::DynData(_)
                        | Scalar::VTable
                        | Scalar::Builder(..)
                        | Scalar::SharedFormatter(..)
                        | Scalar::StrSlot
                        | Scalar::Formatter
                        | Scalar::Iterator(_)
                        | Scalar::BytePointer => unreachable!(),
                        Scalar::Ref { bits, mutable } => format!("r{}x{bits}", u8::from(*mutable)),
                        Scalar::MutAggregate(n) => format!("m{n}"),
                        Scalar::Aggregate(n) => format!("a{n}"),

                        Scalar::Float(bits) => format!("f{bits}"),
                    };
                    qualified = format!("__ankaP{}_{}_{s}", label(x), label(y));
                    &qualified
                }
                _ => s,
            },
        };
        rust_link_symbol(s)
    };
    let name = if library || result.is_foreign() {
        link_name(instance, tcx.symbol_name(instance).name, &result)
    } else {
        link_name(instance, tcx.item_name(instance.def_id()).as_str(), &result)
    };
    let record_result = matches!(transport, Some(Leaf::Record));
    let transport = match transport {
        Some(Leaf::Record) => None,
        Some(Leaf::Try(plan)) => {
            return plan
                .emit(
                    &name,
                    &params,
                    &result,
                    incoming,
                    std::env::var("ANKA_TC144").as_deref() == Ok("1"),
                )
                .unwrap_or_else(|e| fail(&e));
        }
        Some(Leaf::Alloc(op)) => Some(op),
        None => None,
    };
    if abi.conv == rustc_abi::CanonAbi::Rust
        && let Some(op) =
            transport.or_else(|| fallible(instance, incoming, explicit, &abi.ret).map(|x| x.0))
    {
        return op
            .emit(
                &name,
                &params,
                &result,
                incoming,
                std::env::var("ANKA_TC144").as_deref() == Ok("1"),
            )
            .unwrap_or_else(|e| fail(&e));
    }
    if abi.conv == rustc_abi::CanonAbi::Rust
        && let Some((op, _, _)) = cstring(instance, incoming, explicit, &abi.ret)
        && op != anka_vcode_probe::CStringOp::Generic
    {
        use anka_vcode_probe::CStringOp::{AsciiPrefix, Lower, Upper};
        if matches!(op, Lower | Upper | AsciiPrefix) {
            return op
                .emit_case(&name, &params, &result, |c| {
                    (c.is_cased(), c.is_case_ignorable())
                })
                .unwrap_or_else(|e| fail(&e));
        }
        if matches!(
            op,
            anka_vcode_probe::CStringOp::WriteString | anka_vcode_probe::CStringOp::FormatString
        ) {
            let concrete = if op == anka_vcode_probe::CStringOp::WriteString {
                exclusive(explicit[0].layout.ty).unwrap()
            } else {
                abi.ret.layout.ty
            };
            let write = tcx.get_diagnostic_item(rustc_span::sym::FmtWrite).unwrap();
            let entry = tcx
                .module_children(tcx.parent(write))
                .iter()
                .find(|c| c.ident.name.as_str() == "write")
                .and_then(|c| c.res.opt_def_id())
                .unwrap_or_else(|| fail("missing fmt::write"));
            let mut methods = vec![];
            for m in std::iter::once(ty::Instance::mono(tcx, entry)).chain(
                tcx.vtable_entries(ty::TraitRef::new(tcx, write, [concrete]))
                    .iter()
                    .filter_map(|v| {
                        if let ty::VtblEntry::Method(m) = *v {
                            Some(m)
                        } else {
                            None
                        }
                    }),
            ) {
                let a = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(m, ty::List::empty());
                let (args, r) = classify(m, a.conv, false, false, &a.args, &a.ret)
                    .unwrap_or_else(|_| fail(&format!("unsupported Write method {m}")));
                methods.push((link_name(m, tcx.symbol_name(m).name, &r), args, r))
            }
            return op
                .emit_writer(&name, &methods, &params, &result)
                .unwrap_or_else(|e| fail(&e));
        }
        use anka_vcode_probe::CStringOp::{BoxCow, BoxStr, BoxString, Source};
        if matches!(op, Source | BoxStr | BoxString | BoxCow) {
            let concrete = if op != Source {
                let def = tcx
                    .iter_local_def_id()
                    .map(|id| id.to_def_id())
                    .find(|&d| {
                        matches!(tcx.def_kind(d), rustc_hir::def::DefKind::Struct)
                            && tcx
                                .opt_item_name(d)
                                .is_some_and(|n| n.as_str() == "StringError")
                    })
                    .unwrap_or_else(|| fail("missing StringError"));
                tcx.type_of(def).instantiate_identity()
            } else {
                // Use rustc's actual Error impl, including the Display upcast.
                let ty::Ref(_, e, _) = *explicit[0].layout.ty.kind() else {
                    fail("error receiver")
                };
                let ty::Adt(d, g) = *e.kind() else {
                    fail("error record")
                };
                d.non_enum_variant()
                    .fields
                    .iter()
                    .nth(1)
                    .unwrap()
                    .ty(tcx, g)
            };
            let error = tcx.get_diagnostic_item(rustc_span::sym::Error).unwrap();
            let slots = tcx.vtable_entries(ty::TraitRef::new(tcx, error, [concrete]));
            use ty::VtblEntry::*;
            if !matches!(slots,[MetadataDropInPlace,MetadataSize,MetadataAlign,Method(_),Method(_),TraitVPtr(tr),Method(_),Method(_),Method(_),Method(_),Method(_)] if tcx.item_name(tr.def_id).as_str()=="Display")
            {
                fail("unsupported Error table")
            }
            let mut methods = vec![];
            let drop = (op != Source).then(|| ty::Instance::resolve_drop_in_place(tcx, concrete));
            for m in slots
                .iter()
                .filter_map(|entry| {
                    if let Method(m) = *entry {
                        Some(m)
                    } else {
                        None
                    }
                })
                .chain(drop)
            {
                let a = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(m, ty::List::empty());
                let (args, r) = classify(m, a.conv, false, false, &a.args, &a.ret)
                    .unwrap_or_else(|_| fail(&format!("unsupported concrete Error method {m}")));
                methods.push((link_name(m, tcx.symbol_name(m).name, &r), args, r));
            }
            return op
                .emit_error_table(&name, &methods, &params)
                .unwrap_or_else(|e| fail(&e));
        }
        return op
            .emit(
                &name,
                &params,
                &result,
                incoming,
                std::env::var("ANKA_TC144").as_deref() == Ok("1"),
            )
            .unwrap_or_else(|e| fail(&e));
    }
    if abi.conv == rustc_abi::CanonAbi::Rust
        && let Some((op, _, _)) = utf16(instance, incoming, explicit, &abi.ret)
    {
        return op
            .emit(
                &name,
                &params,
                &result,
                incoming,
                std::env::var("ANKA_TC144").as_deref() == Ok("1"),
            )
            .unwrap_or_else(|e| fail(&e));
    }
    let transfer = ownership(instance, incoming, explicit, &abi.ret).map(|v| v.2);
    let boxed_width = match transfer {
        Some(Transfer::Allocate(elem)) => {
            return anka_vcode_probe::Data::allocate_vec(
                &name,
                &params,
                &result,
                elem,
                std::env::var("ANKA_TC144").as_deref() == Ok("1"),
            )
            .unwrap_or_else(|e| fail(&e));
        }
        Some(Transfer::BoxToVec(width)) => Some(width),
        Some(Transfer::RawParts(width)) => {
            return anka_vcode_probe::Data::raw_parts(&name, &params, &result, Some(width))
                .unwrap_or_else(|e| fail(&e));
        }
        Some(Transfer::Identity) => {
            return anka_vcode_probe::Data::raw_parts(&name, &params, &result, None)
                .unwrap_or_else(|e| fail(&e));
        }
        _ => None,
    };
    // CLIF erases the distinction between a reference and integer. Accept
    // the direct borrow call only with the matching Rust declaration in MIR.
    let mir = tcx.instance_mir(instance.def);
    let mut tables = std::collections::BTreeMap::new();
    // CLIF erases slice element types. Bind the stride to the exact
    // descriptor allocation before lowering its pointer and count.
    // Never infer a wider element from the ratio of two byte lengths.
    let mut promoted_widths = std::collections::HashMap::new();
    // A promoted &&[u8; N] points to a single reference cell.
    let byte_array_len = |t: ty::Ty<'tcx>| {
        let ty::Ref(_, array, rustc_ast::Mutability::Not) = *t.kind() else { return None };
        let ty::Array(elem, n) = *array.kind() else { return None };
        let len = n.try_to_target_usize(tcx)?;
        (elem == tcx.types.u8 && (1..=4080).contains(&len)).then_some(len as usize)
    };
    let optional_bytes = |t| {
        option_of(t).is_some_and(|p| matches!(*p.kind(),
            ty::Ref(_, v, rustc_ast::Mutability::Not)
                if matches!(*v.kind(), ty::Slice(e) if e == tcx.types.u8)))
    };
    // A control table has one tagged byte address and three scalar words.
    // Check offsets as well as types before using the mask or staging a constant.
    let control_table = |t: ty::Ty<'tcx>| -> Option<()> {
        let ty::Adt(def, _) = *t.kind() else {
            return None;
        };
        if !def.is_struct() || def.repr().packed() || def.non_enum_variant().fields.len() != 4 {
            return None;
        }
        let l = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
            .ok()?;
        let cx = FullyMonomorphizedLayoutCx(tcx);
        if l.size.bytes() != 32 || l.align.abi.bytes() != 8 {
            return None;
        }
        for (j, name) in ["ctrl", "bucket_mask", "growth_left", "items"]
            .iter()
            .enumerate()
        {
            let i = def
                .non_enum_variant()
                .fields
                .iter()
                .position(|f| f.name.as_str() == *name)?;
            let v = l.field(&cx, i).ty;
            if l.fields.offset(i).bytes() != 8 * j as u64
                || !(if j == 0 {
                    non_null(v) == Some(tcx.types.u8)
                } else {
                    v == tcx.types.usize
                })
            {
                return None;
            }
        }
        Some(())
    };
    let mut empty_controls = std::collections::HashMap::new();
    let mut promoted_options = std::collections::HashSet::new();
    let mut promoted_arrays = std::collections::HashMap::new();
    let mut promoted_enums = std::collections::HashMap::new();
    let mut remember_constant = |op: &rustc_middle::mir::Operand<'tcx>| {
        use rustc_middle::mir::{ConstValue, Operand};
        let Operand::Constant(c) = op else { return };
        let ty::Ref(_, slice, rustc_ast::Mutability::Not) = *c.const_.ty().kind() else {
            return;
        };
        if !matches!(slice.kind(), ty::Slice(..))
            && !matches!(*slice.kind(), ty::Adt(def, _) if def.is_enum()
                || (def.is_struct() && def.non_enum_variant().fields.len() == 4
                    && def.non_enum_variant().fields.iter().any(|f| f.name.as_str() == "bucket_mask")))
            && !matches!(*slice.kind(), ty::Ref(_, t, rustc_ast::Mutability::Not) if matches!(t.kind(), ty::Array(..)))
        {
            return;
        }
        let env = ty::TypingEnv::fully_monomorphized();
        let cv = instance.instantiate_mir_and_normalize_erasing_regions(
            tcx,
            env,
            ty::EarlyBinder::bind(c.const_),
        );
        let ty::Ref(_, inner, _) = *cv.ty().kind() else {
            return;
        };
        if control_table(inner).is_some()
            && let Ok(ConstValue::Scalar(rustc_middle::mir::interpret::Scalar::Ptr(ptr, _))) =
                cv.eval(tcx, env, c.span)
            && let (prov, offset) = ptr.prov_and_relative_offset()
            && offset == Size::ZERO
        {
            empty_controls.insert(prov.alloc_id(), inner);
            return;
        }
        if optional_bytes(inner)
            && let Ok(ConstValue::Scalar(rustc_middle::mir::interpret::Scalar::Ptr(ptr, _))) =
                cv.eval(tcx, env, c.span)
            && let (prov, offset) = ptr.prov_and_relative_offset()
            && offset == Size::ZERO
        {
            promoted_options.insert(prov.alloc_id());
            return;
        }
        if let Some(len) = byte_array_len(inner)
            && let Ok(ConstValue::Scalar(rustc_middle::mir::interpret::Scalar::Ptr(ptr, _))) =
                cv.eval(tcx, env, c.span)
            && let (prov, offset) = ptr.prov_and_relative_offset()
            && offset == Size::ZERO
        {
            promoted_arrays.insert(prov.alloc_id(), len);
            return;
        }
        if matches!(*inner.kind(), ty::Adt(def, _) if def.is_enum()) {
            if inner.is_structural_eq_shallow(tcx)
                && let Ok(ConstValue::Scalar(rustc_middle::mir::interpret::Scalar::Ptr(ptr, _))) =
                    cv.eval(tcx, env, c.span)
                && let (prov, offset) = ptr.prov_and_relative_offset()
                && offset == Size::ZERO
            {
                promoted_enums.entry(prov.alloc_id())
                    .and_modify(|old| {
                        if *old != Some(inner) {
                            *old = None;
                        }
                    })
                    .or_insert(Some(inner));
            }
            return;
        }
        if let Some((stride, 1)) = element_layout(tcx, inner)
            && stride > 1
            && let Ok(ConstValue::Indirect { alloc_id, offset }) = cv.eval(tcx, env, c.span)
            && offset == Size::ZERO
        {
            promoted_widths.insert(alloc_id, stride);
        }
    };
    let mut returned_tables = std::collections::BTreeSet::new();
    let mut fn_forward = None;
    let mut once_owner = None;
    let mut boxed_methods = Vec::new();
    let mut borrowed_methods = Vec::new();
    let mut byte_methods = Vec::new();
    let mut virtual_fields = Vec::new();
    let mut take_box = false;
    let mut local_key = None;
    let mut search_dispatch = None;
    let mut formatter_call = false;
    // CLIF erases both Transmute (strict addr) and PointerExposeProvenance
    // (as usize). Only authorize a direct, unambiguous MIR return cast.
    let mut address_return = false;
    let mut address_calls = Vec::new();
    #[derive(Clone, Copy, PartialEq)]
    enum BorrowSource {
        DirectField,
        Existing,
        UniqueField,
        StringWrapper,
    }
    let mut comparison_sources = Vec::new();
    let mut record_sources = Vec::new();
    let mut array_sources = Vec::new();
    let mut inlined_addresses = 0;
    let mut return_writes = 0;
    let wake_op = wake_abi(instance, incoming, explicit, &abi.ret).map(|v| v.0);
    let source_op = source_abi(instance, incoming, explicit, &abi.ret).map(|v| v.0);
    let mut source_target = None;
    // A null niche or an authenticated Rust drop callback, never a data
    // pointer. Match the function signature before CLIF erases it.
    let byte_drop = |t: ty::Ty<'tcx>| {
        if !matches!(t.kind(), ty::FnPtr(..)) {
            return false;
        }
        let sig = t.fn_sig(tcx).skip_binder();
        sig.safety.is_unsafe()
            && !sig.c_variadic
            && sig.abi == rustc_abi::ExternAbi::Rust
            && sig.output().is_unit()
            && matches!(sig.inputs(), [p] if matches!(*p.kind(), ty::RawPtr(t, rustc_ast::Mutability::Mut) if t == tcx.types.u8))
    };
    let drop_tail = |args: &[Arg<'tcx>], lanes: &[Option<Scalar>]| {
        matches!(lanes.last(), Some(Some(Scalar::Opaque)))
            && args.last().is_some_and(|a| {
                matches!(a.mode, PassMode::Direct(_))
                    && option_of(a.layout.ty).is_some_and(byte_drop)
            })
    };
    let mut drop_shims = Vec::new();
    let mut targets = Vec::new();
    let mut import = None;
    let mut alloc_symbols = [None; 4];
    for bb in mir.basic_blocks.iter() {
        // Bind a reified formatter to its Rust instance before CLIF erases
        // the distinction between an ordinary integer and a callable.
        for stmt in &bb.statements {
            use rustc_middle::mir::{Rvalue, StatementKind};
            let StatementKind::Assign(pair) = &stmt.kind else {
                continue;
            };
            if let Rvalue::Use(op) = &pair.1 {
                remember_constant(op);
            }
            // Debug dependency MIR calls ptr::addr and needs the pointer
            // intact at the call. Only optimized MIR exposes it here.
            if matches!(&pair.1,Rvalue::Cast(rustc_middle::mir::CastKind::Transmute, operand, dest)
                    if *dest == tcx.types.usize && operand.ty(&mir.local_decls,tcx).is_raw_ptr())
            {
                inlined_addresses += 1;
            }
            if pair.0.as_local() == Some(rustc_middle::mir::RETURN_PLACE) {
                return_writes += 1;
                address_return = matches!(&pair.1,
                    Rvalue::Cast(rustc_middle::mir::CastKind::Transmute, operand, dest)
                    if *dest == tcx.types.usize && operand.ty(&mir.local_decls,tcx).is_raw_ptr());
                // The method erases its pointee to () before the MIR cast.
                if matches!(&pair.1,Rvalue::Cast(rustc_middle::mir::CastKind::PointerExposeProvenance,_,dest) if *dest==tcx.types.usize)
                    && (exposes_address(instance, explicit, &abi.ret)
                        || {
                            let id = instance.def_id();
                            let krate = tcx.crate_name(id.krate);
                            let method = tcx.opt_item_name(id);
                            abi.ret.layout.ty == tcx.types.usize
                                && match (krate.as_str(), method.as_ref().map(|n| n.as_str())) {
                                    ("core", Some("expose_provenance")) => {
                                        matches!(explicit,[arg] if matches!(*arg.layout.ty.kind(),ty::RawPtr(_,rustc_ast::Mutability::Not)))
                                    }
                                    ("aho_corasick" | "regex_automata", Some("as_usize")) => {
                                        matches!(explicit,[arg] if matches!(*arg.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Not) if t == tcx.types.u8))
                                    }
                                    ("stacker", Some("current_stack_ptr")) => explicit.is_empty(),
                                    ("once_cell", Some("addr")) => {
                                        matches!(explicit,[arg] if arg.layout.ty.is_raw_ptr())
                                    }
                                    (_, Some("init")) => tcx
                                        .opt_associated_item(id)
                                        .and_then(|a| a.trait_item_def_id())
                                        .and_then(|method| tcx.trait_of_assoc(method))
                                        .is_some_and(|tr| {
                                            tcx.crate_name(tr.krate).as_str() == "crossbeam_epoch"
                                                && tcx.item_name(tr).as_str() == "Pointable"
                                                && explicit.len() == 1
                                        }),
                                    _ => false,
                                }
                        })
                {
                    address_return = true;
                }
            }
            if let Rvalue::Cast(
                rustc_middle::mir::CastKind::PointerCoercion(
                    rustc_middle::ty::adjustment::PointerCoercion::Unsize,
                    _,
                ),
                operand,
                dest,
            ) = &pair.1
            {
                let env = ty::TypingEnv::fully_monomorphized();
                let mono = |t| {
                    instance.instantiate_mir_and_normalize_erasing_regions(
                        tcx,
                        env,
                        ty::EarlyBinder::bind(t),
                    )
                };
                // A boxed function item can escape in a returned pair. Its
                // table must be an immutable static, never a frame address.
                if let (ty::Adt(src, args), ty::Adt(dst, out)) = (
                    *mono(operand.ty(&mir.local_decls, tcx)).kind(),
                    *mono(*dest).kind(),
                ) && src == dst
                    && Some(src.did()) == tcx.lang_items().owned_box()
                    && matches!(result, Returns::TaggedPair)
                    && mono(*dest) == abi.ret.layout.ty
                    && let concrete = args.type_at(0)
                    && matches!(concrete.kind(), ty::FnDef(..))
                    && let ty::Dynamic(predicates, ..) = *out.type_at(0).kind()
                    && let Some(principal) = predicates.principal()
                    && Some(principal.def_id()) == tcx.lang_items().fn_trait()
                {
                    let principal = tcx.instantiate_bound_regions_with_erased(principal);
                    let id = tcx.vtable_allocation((concrete, Some(principal)));
                    tables.insert(id, (concrete, false, false, Some(3)));
                    returned_tables.insert(id);
                }
                if let (ty::Ref(_, concrete, before), ty::Ref(_, erased, after)) = (
                    *mono(operand.ty(&mir.local_decls, tcx)).kind(),
                    *mono(*dest).kind(),
                ) && let ty::Dynamic(predicates, ..) = *erased.kind()
                    && let Some(principal) = predicates.principal()
                    && concrete.is_sized(tcx, env)
                    && (!after.is_mut() || before.is_mut())
                {
                    let principal = tcx.instantiate_bound_regions_with_erased(principal);
                    let id = tcx.vtable_allocation((concrete, Some(principal)));
                    use rustc_span::sym;
                    let is_any = tcx.is_diagnostic_item(sym::Any, principal.def_id);
                    let callable = if Some(principal.def_id) == tcx.lang_items().fn_trait() {
                        Some(3)
                    } else if Some(principal.def_id) == tcx.lang_items().fn_mut_trait() {
                        Some(2)
                    } else {
                        None
                    };
                    if is_any
                        || (callable.is_some() && !concrete.needs_drop(tcx, env))
                        || tcx.is_diagnostic_item(sym::Debug, principal.def_id)
                        || tcx.is_diagnostic_item(sym::FmtWrite, principal.def_id)
                    {
                        tables.insert(id, (concrete, after.is_mut(), is_any, callable));
                    }
                }
            }
            // Mirror cg_clif's closure-to-function-pointer coercion.
            // Only the monomorphized FnOnce shim has the erased ZST receiver.
            if let Rvalue::Cast(
                rustc_middle::mir::CastKind::PointerCoercion(
                    rustc_middle::ty::adjustment::PointerCoercion::ClosureFnPointer(_),
                    _,
                ),
                operand,
                dest,
            ) = &pair.1
            {
                let env = ty::TypingEnv::fully_monomorphized();
                let mono = |t| {
                    instance.instantiate_mir_and_normalize_erasing_regions(
                        tcx,
                        env,
                        ty::EarlyBinder::bind(t),
                    )
                };
                if byte_drop(mono(*dest))
                    && let ty::Closure(id, g) = *mono(operand.ty(&mir.local_decls, tcx)).kind()
                    && g.as_closure().upvar_tys().is_empty()
                {
                    let callee = ty::Instance::resolve_closure(tcx, id, g, ty::ClosureKind::FnOnce);
                    let target = FullyMonomorphizedLayoutCx(tcx)
                        .fn_abi_of_instance(callee, ty::List::empty());
                    if !callee.def.requires_caller_location(tcx)
                        && !target.c_variadic
                        && target.conv == rustc_abi::CanonAbi::Rust
                        && let Ok((args, ret)) =
                            classify(callee, target.conv, false, false, &target.args, &target.ret)
                        && matches!(args.as_slice(), [Some(Scalar::Thin(1, true))])
                        && matches!(&ret, Returns::Scalars(v) if v.is_empty())
                    {
                        drop_shims.push(callee);
                        targets.push((callee, args, ret, false));
                    }
                }
            }
            let Rvalue::Cast(_, operand, _) = &pair.1 else {
                continue;
            };
            let ty::FnDef(id, args) = *operand.ty(&mir.local_decls, tcx).kind() else {
                continue;
            };
            let env = ty::TypingEnv::fully_monomorphized();
            let args = instance.instantiate_mir_and_normalize_erasing_regions(
                tcx,
                env,
                ty::EarlyBinder::bind(args),
            );
            let Some(callee) = ty::Instance::resolve_for_fn_ptr(tcx, env, id, args) else {
                continue;
            };
            let target =
                FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty());
            if target.conv == rustc_abi::CanonAbi::Rust
                && !target.c_variadic
                && !callee.def.requires_caller_location(tcx)
                && let Ok((args, ret)) = classify(
                    callee,
                    target.conv,
                    target.c_variadic,
                    false,
                    &target.args,
                    &target.ret,
                )
                && matches!(&ret,Returns::Scalars(lanes) if matches!(lanes.as_slice(),[Scalar::Int(8,false)]))
                && matches!(
                    &args[..],
                    [
                        Some(receiver),
                        Some(Scalar::Formatter)
                    ] if receiver.format_receiver()
                )
            {
                targets.push((callee, args, ret, false));
            }
        }
        // Mirror cg_clif codegen_drop. Drop terminators do not have a
        // function operand, so recover their monomorphized place first.
        if let rustc_middle::mir::TerminatorKind::Drop { place, .. } = &bb.terminator().kind {
            let t = instance.instantiate_mir_and_normalize_erasing_regions(
                tcx,
                ty::TypingEnv::fully_monomorphized(),
                ty::EarlyBinder::bind(place.ty(&mir.local_decls, tcx).ty),
            );
            let callee = ty::Instance::resolve_drop_in_place(tcx, t);
            if matches!(callee.def, ty::InstanceKind::DropGlue(_, None))
                || matches!(t.kind(), ty::Dynamic(..))
            {
                continue;
            }
            let abi = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty());
            let hidden = callee.def.requires_caller_location(tcx);
            let explicit = &abi.args[..abi.args.len() - usize::from(hidden)];
            if let Ok((args, ret)) =
                classify(callee, abi.conv, abi.c_variadic, hidden, explicit, &abi.ret)
            {
                targets.push((callee, args, ret, hidden));
            }
            continue;
        }
        if let rustc_middle::mir::TerminatorKind::Call {
            func,
            args: operands,
            ..
        } = &bb.terminator().kind
        {
            for arg in operands {
                remember_constant(&arg.node);
            }
            let callee = func.ty(&mir.local_decls, tcx);
            let ty::FnDef(id, args) = *callee.kind() else {
                if !incoming
                    && search_dispatch.is_none()
                    && matches!(callee.kind(), ty::FnPtr(..))
                    && tcx
                        .opt_item_name(instance.def_id())
                        .is_some_and(|n| n.as_str() == "find")
                    && let Some(first) = explicit.first()
                    && let ty::Ref(_, t, rustc_ast::Mutability::Not) = *first.layout.ty.kind()
                    && let Some(size) = search_layout(t)
                {
                    let sig = tcx.instantiate_bound_regions_with_erased(callee.fn_sig(tcx));
                    if sig.abi == rustc_abi::ExternAbi::Rust
                        && !sig.c_variadic
                        && sig.safety.is_unsafe()
                        && sig.inputs().len() == explicit.len()
                        && explicit.len() == if size == 64 { 4 } else { 2 }
                        && sig.inputs().iter().zip(explicit).all(|(t, a)| {
                            tcx.erase_and_anonymize_regions(*t)
                                == tcx.erase_and_anonymize_regions(a.layout.ty)
                        })
                        && sig.output() == abi.ret.layout.ty
                    {
                        search_dispatch = Some(size);
                        continue;
                    }
                }
                if wake_op == Some(anka_vcode_probe::WakeOp::Wake)
                    && matches!(callee.kind(), ty::FnPtr(..))
                {
                    let sig = callee.fn_sig(tcx).skip_binder();
                    if sig.abi == rustc_abi::ExternAbi::Rust
                        && !sig.c_variadic
                        && sig.inputs().is_empty()
                        && sig.output().is_unit()
                    {
                        continue;
                    }
                }
                // Only the erased Rust formatter contract may survive as
                // an indirect call. Check the source types before erasure.
                // Optimized MIR inlines Argument::fmt at both placeholder sites.
                let in_write = tcx.crate_name(instance.def_id().krate).as_str() == "core"
                    && tcx
                        .opt_item_name(instance.def_id())
                        .is_some_and(|v| v.as_str() == "write")
                    && tcx
                        .opt_item_name(tcx.parent(instance.def_id()))
                        .is_some_and(|v| v.as_str() == "fmt")
                    && matches!(
                        params.as_slice(),
                        [
                            Some(Scalar::DynData(true)),
                            Some(Scalar::VTable),
                            Some(Scalar::Template(false)),
                            Some(Scalar::Tail)
                        ]
                    );
                if !incoming
                    && matches!(callee.kind(), ty::FnPtr(..))
                    && (in_write
                        || (!formatter_call
                            && matches!(
                                params.as_slice(),
                                [Some(Scalar::Vector(16)), Some(Scalar::Formatter)]
                            )
                            && matches!(*explicit[0].layout.ty.kind(),ty::Ref(_,t,_) if argument(t))))
                    && matches!(&result, Returns::Scalars(v) if v.as_slice()==[Scalar::Int(8,false)])
                {
                    let sig = callee.fn_sig(tcx).skip_binder();
                    if sig.abi == rustc_abi::ExternAbi::Rust
                        && !sig.c_variadic
                        && sig.safety.is_unsafe()
                        && let [value, formatter] = sig.inputs()
                        && non_null(*value).is_some_and(|t| t.is_unit())
                        && let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *formatter.kind()
                        && let ty::Adt(def, _) = *inner.kind()
                        && tcx.is_diagnostic_item(rustc_span::sym::Formatter, def.did())
                        && sig.output() == abi.ret.layout.ty
                    {
                        formatter_call = true;
                        continue;
                    }
                }
                // LocalKey::try_with calls the sole function field with None.
                // Do not admit initialize_with, arbitrary fn pointers, or a
                // user-defined key with an identical machine representation.
                use rustc_middle::mir::{
                    AggregateKind, Operand, ProjectionElem, Rvalue, StatementKind,
                };
                if !incoming
                    && local_key.is_none()
                    && matches!(callee.kind(), ty::FnPtr(..))
                    && tcx
                        .opt_item_name(instance.def_id())
                        .is_some_and(|n| n.as_str() == "try_with")
                    && let [key, callback] = explicit
                    && let ty::Ref(_, owner, rustc_ast::Mutability::Not) = *key.layout.ty.kind()
                    && let ty::Adt(def, g) = *owner.kind()
                    && tcx.is_diagnostic_item(rustc_span::sym::LocalKey, def.did())
                    && tcx
                        .inherent_impl_of_assoc(instance.def_id())
                        .is_some_and(|imp| {
                            tcx.type_of(imp).instantiate_identity().ty_adt_def() == Some(def)
                        })
                    && matches!(callback.layout.ty.kind(), ty::Closure(..))
                    && params.first() == Some(&Some(Scalar::Opaque))
                    && let [load, init] = bb.statements.as_slice()
                    && let StatementKind::Assign(read) = &load.kind
                    && let Operand::Move(code) = func
                    && read.0 == *code
                    && code.as_local().is_some()
                    && let Rvalue::Use(Operand::Copy(place)) = &read.1
                    && place.local.as_usize() == 1
                    && matches!(place.projection.as_ref(), [ProjectionElem::Deref, ProjectionElem::Field(i, _)] if i.as_usize()==0)
                    && let [arg] = operands.as_ref()
                    && let Operand::Move(none) = &arg.node
                    && let StatementKind::Assign(set) = &init.kind
                    && set.0 == *none
                    && none.as_local().is_some()
                    && let Rvalue::Aggregate(kind, values) = &set.1
                    && values.is_empty()
                    && matches!(**kind, AggregateKind::Adt(id, v, ..) if tcx.is_lang_item(id,rustc_hir::LangItem::Option) && v.as_usize()==0)
                {
                    let env = ty::TypingEnv::fully_monomorphized();
                    let ptr = instance.instantiate_mir_and_normalize_erasing_regions(
                        tcx,
                        env,
                        ty::EarlyBinder::bind(callee),
                    );
                    let sig = ptr.fn_sig(tcx);
                    let target =
                        FullyMonomorphizedLayoutCx(tcx).fn_abi_of_fn_ptr(sig, ty::List::empty());
                    let t = g.type_at(0);
                    if target.conv == rustc_abi::CanonAbi::Rust
                        && !target.c_variadic
                        && !sig.skip_binder().safety.is_unsafe()
                        && let [slot] = &target.args[..]
                        && let Some(inner) = option_of(slot.layout.ty)
                        && matches!(*inner.kind(),ty::Ref(_, opt, rustc_ast::Mutability::Mut) if option_of(opt)==Some(t))
                        && matches!(*target.ret.layout.ty.kind(),ty::RawPtr(u,rustc_ast::Mutability::Not) if u==t)
                        && matches!(slot.mode, PassMode::Direct(_))
                        && matches!(target.ret.mode, PassMode::Direct(_))
                        && let Ok(l) = tcx.layout_of(env.as_query_input(t))
                        && (1..=4080).contains(&l.size.bytes())
                    {
                        local_key = Some((
                            t,
                            callback.layout.ty,
                            l.size.bytes() as u32,
                            nullable(slot).is_some(),
                        ));
                        continue;
                    }
                }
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
            // cg_clif calls an intrinsic fallback as an Item. Resolve
            // that item's ABI, including the hidden track_caller lane.
            let callee = if matches!(callee.def, ty::InstanceKind::Intrinsic(_))
                && tcx
                    .intrinsic(callee.def_id())
                    .is_some_and(|i| !i.must_be_overridden)
            {
                ty::Instance::new_raw(callee.def_id(), callee.args)
            } else {
                callee
            };
            let target =
                FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty());
            let hidden = callee.def.requires_caller_location(tcx);
            let explicit = &target.args[..target.args.len() - usize::from(hidden)];
            // Check each MIR use before consulting the erased CLIF representation.
            for (pos, arg) in explicit.iter().enumerate() {
                use rustc_middle::mir::{Rvalue, StatementKind};
                let proof = || {
                    // RustCall flattens the tuple of arguments after its receiver.
                    if let Some(
                        rustc_middle::mir::Operand::Move(p) | rustc_middle::mir::Operand::Copy(p),
                    ) = operands.get(1).map(|v| &v.node)
                        && let ty::Tuple(fields) = *instance
                            .instantiate_mir_and_normalize_erasing_regions(
                                tcx,
                                env,
                                ty::EarlyBinder::bind(p.ty(&mir.local_decls, tcx).ty),
                            )
                            .kind()
                        && fields.len() + 1 == explicit.len()
                        && operands.len() == 2
                        && matches!(
                            callee.def,
                            ty::InstanceKind::Item(_) | ty::InstanceKind::ClosureOnceShim { .. }
                        )
                        && (matches!(
                            tcx.def_kind(callee.def_id()),
                            rustc_hir::def::DefKind::Closure
                        ) || tcx.opt_item_name(callee.def_id()).is_some_and(|n| {
                            matches!(n.as_str(), "call" | "call_once" | "call_mut")
                        }))
                        && (pos == 0 || fields[pos - 1] == arg.layout.ty)
                    {
                        return Some(());
                    }
                    let op = operands.get(pos)?.node.place()?;
                    let norm = |t| {
                        instance.instantiate_mir_and_normalize_erasing_regions(
                            tcx,
                            env,
                            ty::EarlyBinder::bind(t),
                        )
                    };
                    if norm(op.ty(&mir.local_decls, tcx).ty) != arg.layout.ty {
                        return None;
                    }
                    let mut local = op.local;
                    for _ in 0..16 {
                        if (1..=mir.arg_count).contains(&local.as_usize()) {
                            return Some(());
                        }
                        let mut defs = mir
                            .basic_blocks
                            .iter()
                            .flat_map(|b| &b.statements)
                            .filter_map(|stmt| {
                                let StatementKind::Assign(pair) = &stmt.kind else {
                                    return None;
                                };
                                (pair.0.as_local() == Some(local)).then_some(&pair.1)
                            });
                        let Some(rhs) = defs.next() else {
                            return (!mir.local_decls[local].ty.is_raw_ptr()).then_some(());
                        };
                        if defs.next().is_some() {
                            return None;
                        }
                        local = match rhs {
                            Rvalue::Ref(_, _, p) if !mir.local_decls[p.local].ty.is_raw_ptr() => {
                                p.local
                            }
                            Rvalue::Cast(rustc_middle::mir::CastKind::PtrToPtr, _, _)
                                if tcx.crate_name(instance.def_id().krate).as_str() == "std"
                                    && tcx
                                        .opt_item_name(instance.def_id())
                                        .is_some_and(|n| n.as_str() == "do_call") =>
                            {
                                return Some(());
                            }
                            Rvalue::Use(v) => v.place()?.local,
                            Rvalue::Aggregate(..) => return Some(()),
                            _ => return None,
                        };
                    }
                    None
                };
                if matches!(arg.layout.ty.kind(), ty::Ref(..) | ty::Closure(..)) {
                    record_sources.push((callee, pos, proof().is_some()));
                }
            }
            for (pos, arg) in explicit.iter().take(2).enumerate() {
                if arg.layout.ty != tcx.types.usize
                    || !matches!(arg.mode, PassMode::Direct(_))
                    || explicit[..pos]
                        .iter()
                        .any(|a| !matches!(a.mode, PassMode::Direct(_)))
                {
                    continue;
                }
                use rustc_middle::mir::{CastKind, Rvalue, StatementKind};
                let cast=operands.get(pos).and_then(|a|a.node.place()).and_then(|p|p.as_local()).is_some_and(|key| {
                    let mut defs=mir.basic_blocks.iter().flat_map(|b|&b.statements).filter_map(|stmt|{
                        let StatementKind::Assign(pair)=&stmt.kind else{return None};
                        (pair.0.as_local()==Some(key)).then_some(&pair.1)
                    });
                    matches!(defs.next(),Some(Rvalue::Cast(CastKind::PointerExposeProvenance,operand,dest))
                        if *dest==tcx.types.usize && operand.ty(&mir.local_decls,tcx).is_raw_ptr()) && defs.next().is_none()
                        && !mir.basic_blocks.iter().any(|b|matches!(&b.terminator().kind,rustc_middle::mir::TerminatorKind::Call{destination,..} if destination.as_local()==Some(key)))
                });
                address_calls.push((callee, pos, cast));
            }
            // Different element types may share a storage map. Require a
            // typed field borrow at every projection site before CLIF erases it.
            if let Some(first) = explicit.first()
                && let ty::Ref(_, array, rustc_ast::Mutability::Mut) = *first.layout.ty.kind()
                && matches!(array.kind(), ty::Array(..))
                && tcx
                    .opt_item_name(callee.def_id())
                    .is_some_and(|n| matches!(n.as_str(), "as_mut_slice" | "index_mut"))
            {
                use rustc_middle::mir::{BorrowKind, Rvalue, StatementKind};
                let source = || {
                    let local = operands.first()?.node.place()?.as_local()?;
                    let rhs = bb.statements.iter().rev().find_map(|stmt| {
                        let StatementKind::Assign(pair) = &stmt.kind else {
                            return None;
                        };
                        (pair.0.as_local() == Some(local)).then_some(&pair.1)
                    })?;
                    let Rvalue::Ref(_, BorrowKind::Mut { .. }, place) = rhs else {
                        return None;
                    };
                    let field = instance.instantiate_mir_and_normalize_erasing_regions(
                        tcx,
                        env,
                        ty::EarlyBinder::bind(place.ty(&mir.local_decls, tcx).ty),
                    );
                    (field == array
                        && (place.as_local().is_some()
                            || matches!(
                                place.projection.last(),
                                Some(rustc_middle::mir::ProjectionElem::Field(..))
                            )))
                    .then_some(())
                };
                array_sources.push((callee, source().is_some()));
            }
            // Match &&field in MIR before the two borrows become identical
            // i64 values. A cast or a forwarded local cannot prove the field.
            for (pos, a) in explicit.iter().enumerate() {
                use rustc_middle::mir::{BorrowKind, Rvalue, StatementKind};
                let ty::Ref(_, cell, rustc_ast::Mutability::Not) = *a.layout.ty.kind() else {
                    continue;
                };
                let ty::Ref(_, target, rustc_ast::Mutability::Not) = *cell.kind() else {
                    continue;
                };
                let proof = || {
                    let mut local = operands.get(pos)?.node.place()?.as_local()?;
                    let mut assignments = bb.statements.iter().rev();
                    for outer in [true, false] {
                        let rhs = assignments.find_map(|stmt| {
                            let StatementKind::Assign(pair) = &stmt.kind else {
                                return None;
                            };
                            (pair.0.as_local() == Some(local)).then_some(&pair.1)
                        })?;
                        let Rvalue::Ref(_, BorrowKind::Shared, place) = rhs else {
                            return None;
                        };
                        if outer {
                            local = place.as_local()?;
                        } else {
                            if !matches!(
                                place.projection.last(),
                                Some(rustc_middle::mir::ProjectionElem::Field(..))
                            ) {
                                return None;
                            }
                            let field = instance.instantiate_mir_and_normalize_erasing_regions(
                                tcx,
                                env,
                                ty::EarlyBinder::bind(place.ty(&mir.local_decls, tcx).ty),
                            );
                            return (field == target).then_some(());
                        }
                    }
                    None
                };
                let field = proof().is_some();
                // A comparison can pair a field with an existing &&T, or
                // construct its other operand in a predecessor block. Trace
                // unique definitions only. Never follow pointer casts.
                let source = || {
                    if field {
                        return Some(BorrowSource::DirectField);
                    }
                    if explicit.len() != 2
                        || tcx.opt_item_name(callee.def_id()) != Some(rustc_span::sym::eq)
                        || tcx.crate_name(callee.def_id().krate).as_str() != "core"
                    {
                        return None;
                    }
                    let assignments = |local| {
                        mir.basic_blocks
                            .iter()
                            .flat_map(|b| b.statements.iter())
                            .filter_map(move |stmt| {
                                let StatementKind::Assign(pair) = &stmt.kind else {
                                    return None;
                                };
                                (pair.0.as_local() == Some(local)).then_some(&pair.1)
                            })
                    };
                    let definition = |local| {
                        let mut assignments = assignments(local);
                        let rhs = assignments.next()?;
                        assignments.next().is_none().then_some(rhs)
                    };
                    let local = operands.get(pos)?.node.place()?.as_local()?;
                    let ty_of = |p: rustc_middle::mir::Place<'tcx>| {
                        instance.instantiate_mir_and_normalize_erasing_regions(
                            tcx,
                            env,
                            ty::EarlyBinder::bind(p.ty(&mir.local_decls, tcx).ty),
                        )
                    };
                    let rhs = definition(local)?;
                    if let Rvalue::Use(op) = rhs {
                        let p = op.place()?;
                        return (matches!(
                            p.projection.last(),
                            Some(rustc_middle::mir::ProjectionElem::Field(..))
                        ) && ty_of(p) == a.layout.ty)
                            .then_some(BorrowSource::Existing);
                    }
                    let Rvalue::Ref(_, BorrowKind::Shared, p) = rhs else {
                        return None;
                    };
                    let input = p.as_local()?;
                    if ty_of(*p) != cell {
                        return None;
                    }
                    if (1..=mir.arg_count).contains(&input.as_usize())
                        && assignments(input).next().is_none()
                    {
                        return Some(BorrowSource::Existing);
                    }
                    let Rvalue::Ref(_, BorrowKind::Shared, inner) = definition(input)? else {
                        return None;
                    };
                    if ty_of(*inner) != target {
                        return None;
                    }
                    if matches!(
                        inner.projection.last(),
                        Some(rustc_middle::mir::ProjectionElem::Field(..))
                    ) {
                        return Some(BorrowSource::UniqueField);
                    }
                    let Rvalue::Aggregate(_, values) = definition(inner.as_local()?)? else {
                        return None;
                    };
                    let ty::Adt(def, args) = *target.kind() else {
                        return None;
                    };
                    if !def.is_struct()
                        || def.repr().packed()
                        || values.len() != 1
                        || def.non_enum_variant().fields.len() != 1
                    {
                        return None;
                    }
                    let ty::Ref(_, text, rustc_ast::Mutability::Not) = *def
                        .non_enum_variant()
                        .fields
                        .iter()
                        .next()?
                        .ty(tcx, args)
                        .kind()
                    else {
                        return None;
                    };
                    text.is_str().then_some(BorrowSource::StringWrapper)
                };
                comparison_sources.push((callee, pos, source()));
            }
            // Box<F>::call_once moves F into its virtual receiver. The
            // remaining Box destructor owns only the allocation.
            if let ty::InstanceKind::Virtual(method, 3) = callee.def
                && tcx.trait_of_assoc(method) == tcx.lang_items().fn_once_trait()
                && tcx
                    .opt_associated_item(instance.def_id())
                    .and_then(|a| a.trait_item_def_id())
                    == Some(method)
                && !incoming
                && !hidden
                && !target.c_variadic
                && !abi.c_variadic
                && target.conv == rustc_abi::CanonAbi::Rust
                && abi.conv == target.conv
                && abi.ret.layout.ty.is_unit()
                && target.ret.layout.ty.is_unit()
                && let [owner] = &abi.args[..]
                && matches!(owner.mode, PassMode::Pair(..))
                && let ty::Adt(def, g) = *owner.layout.ty.kind()
                && tcx.lang_items().owned_box() == Some(def.did())
                && let [receiver] = explicit
                && matches!(receiver.mode, PassMode::Direct(_))
                && let ty::RawPtr(object, rustc_ast::Mutability::Mut) = *receiver.layout.ty.kind()
                && matches!(object.kind(), ty::Dynamic(..))
                && g.type_at(0) == object
                && let Some(drop) = def.destructor(tcx)
            {
                once_owner = Some((owner.layout.ty, drop.did));
            }
            // A borrowed Fn or FnMut may follow its argument in the
            // wrapper. Only reorder a verified receiver and unchanged input.
            if let ty::InstanceKind::Virtual(method, slot @ (4 | 5)) = callee.def
                && !incoming
                && !hidden
                && !target.c_variadic
                && !abi.c_variadic
                && abi.conv == rustc_abi::CanonAbi::Rust
                && target.conv == abi.conv
                && target.ret.layout.ty == abi.ret.layout.ty
                && let [receiver, arg] = explicit
                && let [first, last] = &abi.args[..]
                && let ty::Ref(_, object, access) = *receiver.layout.ty.kind()
                && let ty::Dynamic(pred, ..) = *object.kind()
                && let Some(principal) = pred.principal()
                && Some(principal.def_id()) == tcx.trait_of_assoc(method)
                && Some(principal.def_id())
                    == if slot == 5 {
                        tcx.lang_items().fn_trait()
                    } else {
                        tcx.lang_items().fn_mut_trait()
                    }
                && access.is_mut() == (slot == 4)
                && matches!(receiver.mode, PassMode::Direct(_))
                && matches!(arg.mode, PassMode::Direct(_) | PassMode::Pair(..))
            {
                let trailing = last.layout.ty == receiver.layout.ty;
                let (outer, other) = if trailing {
                    (last, first)
                } else {
                    (first, last)
                };
                if matches!(outer.mode, PassMode::Pair(..))
                    && outer.layout.ty == receiver.layout.ty
                    && other.layout.ty == arg.layout.ty
                {
                    fn_forward = Some((slot as i32 * 8, trailing));
                }
            }
            // A borrowed Box can forward its non-receiver lanes unchanged.
            // Check Rust types before CLIF erases the box and borrow kinds.
            if let ty::InstanceKind::Virtual(_, slot) = callee.def
                && (3..=8192).contains(&slot)
                && !incoming
                && !hidden
                && !target.c_variadic
                && !abi.c_variadic
                && abi.conv == rustc_abi::CanonAbi::Rust
                && target.conv == abi.conv
                && let [outer, tail @ ..] = &abi.args[..]
                && let [receiver, args @ ..] = explicit
                && let ty::Ref(_, boxed, borrow) = *outer.layout.ty.kind()
                && let ty::Adt(def, g) = *boxed.kind()
                && tcx.lang_items().owned_box() == Some(def.did())
                && let ty::Ref(_, object, access) = *receiver.layout.ty.kind()
                && access == borrow
                && matches!(object.kind(), ty::Dynamic(..))
                && g.type_at(0) == object
                && let Ok(l) = tcx.layout_of(env.as_query_input(boxed))
                && l.size.bytes() == 16
                && l.fields.offset(0).bytes() == 0
                && l.field(&FullyMonomorphizedLayoutCx(tcx), 0).size.bytes() == 16
                && matches!(outer.mode, PassMode::Direct(_))
                && matches!(receiver.mode, PassMode::Direct(_))
                && target.ret.layout.ty == abi.ret.layout.ty
                && tail.len() == args.len()
                && tail.iter().zip(args).all(|(a, b)| {
                    a.layout.ty == b.layout.ty
                        && matches!(
                            (&a.mode, &b.mode),
                            (PassMode::Direct(_), PassMode::Direct(_))
                                | (PassMode::Pair(..), PassMode::Pair(..))
                                | (
                                    PassMode::Indirect {
                                        meta_attrs: None,
                                        on_stack: false,
                                        ..
                                    },
                                    PassMode::Indirect {
                                        meta_attrs: None,
                                        on_stack: false,
                                        ..
                                    }
                                )
                        )
                })
            {
                let indirect = tail
                    .iter()
                    .any(|a| matches!(a.mode, PassMode::Indirect { .. }));
                if !indirect || tail.len() == 1 {
                    boxed_methods.push((slot as i32 * 8, indirect));
                }
            }
            // Retain the actual virtual method and receiver before CLIF
            // erases the shared and exclusive references to identical words.
            if let ty::InstanceKind::Virtual(_, slot) = callee.def
                && slot >= 3
                && !hidden
                && !target.c_variadic
                && target.conv == rustc_abi::CanonAbi::Rust
                && let [receiver, rest @ ..] = explicit
                && let ty::Ref(_, object, access) = *receiver.layout.ty.kind()
                && matches!(object.kind(), ty::Dynamic(..))
            {
                // The virtual receiver loses its metadata argument in CLIF.
                // Preserve the erased method ABI here, before all pointers become i64.
                let borrowed = || {
                    // Direct Fn slice adapters have a separate forwarding contract.
                    // Only optional callbacks use the general method path here.
                    if let ty::Dynamic(predicates, ..) = *object.kind()
                        && let Some(principal) = predicates.principal()
                        && Some(principal.def_id()) == tcx.lang_items().fn_trait()
                        && rest.iter().any(|a| matches!(a.mode, PassMode::Pair(..)))
                        && !abi
                            .args
                            .iter()
                            .any(|arg| opt_inner(arg.layout.ty) == Some(receiver.layout.ty))
                    {
                        return None;
                    }
                    if !(3..=8192).contains(&slot) {
                        return None;
                    }
                    let mut plan = vec![Some(Scalar::DynData(access.is_mut()))];
                    for a in rest {
                        let lane = match a.mode {
                            PassMode::Direct(_) => match *a.layout.ty.kind() {
                                ty::Ref(_, t, m) => {
                                    let l = tcx.layout_of(env.as_query_input(t)).ok()?;
                                    if !l.is_sized() {
                                        return None;
                                    }
                                    Scalar::Thin(u32::try_from(l.size.bytes()).ok()?, m.is_mut())
                                }
                                _ if matches!(a.layout.backend_repr,rustc_abi::BackendRepr::Scalar(s) if matches!(s.primitive(),rustc_abi::Primitive::Int(..))) => {
                                    Scalar::Int(a.layout.size.bits() as u32, false)
                                }
                                _ => return None,
                            },
                            PassMode::Cast { .. }
                                if a.layout.size.bytes() == 8 && plain(tcx, a.layout.ty, 32) =>
                            {
                                Scalar::Int(64, false)
                            }
                            PassMode::Pair(..) if formatted(a) => {
                                plan.push(Some(Scalar::Template(false)));
                                Scalar::Tail
                            }
                            PassMode::Pair(..) => match *a.layout.ty.kind() {
                                ty::Ref(_, t, rustc_ast::Mutability::Not)
                                    if t.is_str()
                                        || matches!(*t.kind(),ty::Slice(e) if e==tcx.types.u8) =>
                                {
                                    Scalar::RawSlice(1)
                                }
                                ty::Ref(_, t, rustc_ast::Mutability::Not)
                                    if matches!(t.kind(), ty::Dynamic(..)) =>
                                {
                                    plan.push(Some(Scalar::DynData(false)));
                                    Scalar::VTable
                                }
                                _ => return None,
                            },
                            _ => return None,
                        };
                        plan.push(Some(lane));
                    }
                    let out = &target.ret;
                    let mut size = 0;
                    let n = match out.mode {
                        PassMode::Direct(_)
                            if matches!(out.layout.backend_repr,rustc_abi::BackendRepr::Scalar(s) if matches!(s.primitive(),rustc_abi::Primitive::Pointer(_)))
                                && (opt_inner(out.layout.ty)
                                    .is_some_and(|t| matches!(t.kind(), ty::Ref(..)))
                                    || matches!(*out.layout.ty.kind(),ty::Adt(def,g) if tcx.is_diagnostic_item(rustc_span::sym::Result,def.did()) && g.type_at(0).is_unit())) =>
                        {
                            None
                        }
                        PassMode::Ignore => Some(0),
                        PassMode::Indirect {
                            meta_attrs: None,
                            on_stack: false,
                            ..
                        } => {
                            if out.layout.ty != abi.ret.layout.ty && !plain(tcx, out.layout.ty, 32)
                            {
                                return None;
                            }
                            size = u32::try_from(out.layout.size.bytes()).ok()?;
                            Some(0)
                        }
                        PassMode::Direct(_) if matches!(out.layout.backend_repr,rustc_abi::BackendRepr::Scalar(s) if matches!(s.primitive(),rustc_abi::Primitive::Int(..))) => {
                            Some(1)
                        }
                        PassMode::Pair(..) if matches!(out.layout.backend_repr,rustc_abi::BackendRepr::ScalarPair(a,b) if [a,b].iter().all(|s|matches!(s.primitive(),rustc_abi::Primitive::Int(..)))) => {
                            Some(2)
                        }
                        _ => return None,
                    };
                    Some((slot as i32 * 8, object, (plan, size, n)))
                };
                if let Some(v) = borrowed() {
                    // Earlier slots also occur on formatting tables. Keep the
                    // exact receiver and all three signatures before erasure.
                    let out = target.ret.layout.ty;
                    let name = tcx.opt_item_name(callee.def_id());
                    let matched = match (slot, access.is_mut(), rest) {
                        (3, false, []) => name.is_some_and(|s| s.as_str() == "len")
                            && out == tcx.types.usize,
                        (4, true, [a]) => name.is_some_and(|s| s.as_str() == "reserve")
                            && a.layout.ty == tcx.types.usize
                            && matches!(*out.kind(), ty::Adt(d, g)
                                if tcx.is_diagnostic_item(rustc_span::sym::Result, d.did())
                                    && g.type_at(0).is_unit() && g.type_at(1).is_unit()),
                        (6, true, [a]) => name.is_some_and(|s| s.as_str() == "write_bytes")
                            && out.is_unit()
                            && matches!(*a.layout.ty.kind(), ty::Ref(_, t, rustc_ast::Mutability::Not)
                                if matches!(*t.kind(), ty::Slice(e) if e == tcx.types.u8)),
                        _ => false,
                    };
                    byte_methods.push((object, slot, matched));
                    borrowed_methods.push(v);
                }
                let result_ty = target.ret.layout.ty;
                let method = match rest {
                    [] if !access.is_mut()
                        && matches!(target.ret.mode, PassMode::Direct(_))
                        && result_ty == tcx.types.usize =>
                    {
                        Some(None)
                    }
                    [a] if access.is_mut()
                        && matches!(target.ret.mode, PassMode::Ignore)
                        && matches!(a.mode, PassMode::Direct(_))
                        && result_ty.is_unit()
                        && a.layout.ty == tcx.types.usize =>
                    {
                        Some(Some(Scalar::Int(64, false)))
                    }
                    [a] if access.is_mut()
                        && matches!(target.ret.mode, PassMode::Ignore)
                        && matches!(a.mode, PassMode::Pair(..))
                        && result_ty.is_unit()
                        && matches!(*a.layout.ty.kind(), ty::Ref(_, slice, rustc_ast::Mutability::Not)
                            if matches!(*slice.kind(), ty::Slice(e) if e == tcx.types.u8)) =>
                    {
                        Some(Some(Scalar::RawSlice(1)))
                    }
                    _ => None,
                };
                if let Some(extra) = method {
                    virtual_fields.push((object, slot, extra));
                }
            }
            if let ty::InstanceKind::Virtual(id, 4) = callee.def
                && tcx.item_name(id).as_str() == "take_box"
                && tcx.trait_of_assoc(id).is_some_and(|tr| {
                    tcx.crate_name(tr.krate).as_str() == "core"
                        && tcx.item_name(tr).as_str() == "PanicPayload"
                })
                && !hidden
                && matches!(target.ret.mode, PassMode::Pair(..))
                && any_payload(target.ret.layout.ty)
                && tcx.crate_name(instance.def_id().krate).as_str() == "panic_unwind"
                && tcx.item_name(instance.def_id()).as_str() == "__rust_start_panic"
                && !take_box
            {
                take_box = true;
                continue;
            }
            if let Some(op) = source_op {
                use anka_vcode_probe::SourceOp::*;
                // Check the pinned helper chain before erasing Rust types.
                // In particular, never interpret an arbitrary vtable slot
                // with the protected Error::source calling convention.
                if source_target.replace(callee).is_some() {
                    fail("extra Error source call")
                }
                if op == Dispatch
                    && let ty::InstanceKind::Virtual(id, 6) = callee.def
                    && tcx.item_name(id).as_str() == "source"
                    && tcx
                        .trait_of_assoc(id)
                        .is_some_and(|tr| tcx.is_diagnostic_item(rustc_span::sym::Error, tr))
                    && matches!(target.ret.mode, PassMode::Pair(..))
                    && error_option(target.ret.layout.ty)
                    && !hidden
                    && explicit.len() == 1
                {
                    continue;
                }
                let helper = source_abi(callee, hidden, explicit, &target.ret).map(|v| v.0);
                if !matches!(
                    (op, helper),
                    (Next, Some(AndThen)) | (AndThen, Some(Dispatch)) | (SizeHint, Some(IsSome))
                ) {
                    fail("unexpected Error source call")
                }
            }
            // Keep the RS02 board entry calling convention isolated
            // from ordinary Rust calls, which start in R0.
            let board_entry = name == "main"
                && matches!(&abi.args[..],[a] if a.layout.ty==tcx.types.u64)
                && ty == tcx.types.u64;
            let board_borrow = board_entry
                && !hidden
                && matches!(explicit,[a] if shared(a.layout.ty))
                && target.ret.layout.ty == tcx.types.u64;
            // The fixed RS02 board entry only admits the shared u64
            // borrow. Its hand-written caller cannot supply raw arguments.
            if board_entry
                && target.ret.layout.ty == tcx.types.u64
                && matches!(explicit,[a] if matches!(a.layout.ty.kind(),ty::RawPtr(..)))
            {
                fail("unsupported borrow call")
            }
            if !board_borrow
                && let Ok((args, ret)) = classify(
                    callee,
                    target.conv,
                    target.c_variadic,
                    hidden,
                    explicit,
                    &target.ret,
                )
            {
                targets.push((callee, args, ret, hidden));
                continue;
            }
            // Reject untyped imports if cg_clif leaves a call in the CLIF.
            if !board_entry {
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
    let compiled = crate::base::codegen_fn(
        tcx,
        cgu.name(),
        None,
        &mut TypeDebugContext::default(),
        Function::new(),
        declarations,
        instance,
    );
    // These calls originate in cg_clif (e.g. overflow Assert), outside
    // the MIR Call walk. Admit a static format pair or scalar prefix followed
    // by the compiler's protected caller location and no result.
    for id in compiled.anka_panics {
        let callee = ty::Instance::mono(tcx, id);
        let target = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty());
        if !callee.def.requires_caller_location(tcx)
            || !target.ret.layout.ty.is_never()
            || target.conv != rustc_abi::CanonAbi::Rust
            || target.c_variadic
        {
            fail("unsupported panic ABI");
        }
        let Some((_, explicit)) = target.args.split_last() else {
            fail("missing panic location")
        };
        if !explicit.iter().all(|a| scalar(a.layout.ty) || formatted(a)) {
            fail("unsupported panic arguments")
        }
        targets.push((
            callee,
            inputs(callee, explicit, &target.ret)
                .unwrap_or_else(|| fail("unsupported panic argument layout")),
            Returns::Scalars(vec![]),
            true,
        ));
    }
    // Bind the two runtime contracts using the Rust types that CLIF erases.
    // Never infer either one from a pointer-shaped integer.
    let id = instance.def_id();
    let hash = matches!(explicit, [arg] if
        matches!(*arg.layout.ty.kind(),ty::Adt(def,_)
            if tcx.is_lang_item(def.did(),rustc_hir::LangItem::TypeId)
            && id.krate == def.did().krate
            && tcx.inherent_impls(def.did()).contains(&tcx.parent(id)))
        && arg.layout.size.bytes()==16 && arg.layout.align.abi.bytes()==8)
        && abi.ret.layout.ty == tcx.types.u128
        && matches!(params.as_slice(), [Some(Scalar::Owned(16))])
        && tcx
            .opt_item_name(id)
            .is_some_and(|s| s.as_str() == "as_u128");
    // Only the compiler-builtins implementation owns this contract.
    // Preserve its public forwarding wrapper and user C definitions.
    let moving = matches!(result, Returns::CCopy)
        && matches!(
            params.as_slice(),
            [
                Some(Scalar::Thin(1, true)),
                Some(Scalar::Thin(1, false)),
                Some(Scalar::Int(64, false))
            ]
        )
        && tcx.is_compiler_builtins(id.krate)
        && tcx
            .opt_item_name(id)
            .is_some_and(|n| n.as_str() == "memmove")
        && tcx
            .opt_item_name(tcx.parent(id))
            .is_some_and(|n| n.as_str() == "mem")
        && tcx.parent(tcx.parent(id)).is_crate_root();
    let nn_builtin = !incoming && nn_method(instance, explicit, &abi.ret).is_some();
    let nn_eq = nn_builtin && abi.ret.layout.ty == tcx.types.bool;
    let nn_distance = nn_builtin && abi.ret.layout.ty == tcx.types.usize;
    let nn_step_iter = nn_builtin && matches!(result, Returns::ByteCursor(_));
    let nn_ref = nn_builtin
        && matches!(
            result,
            Returns::Opaque {
                borrow: Some(false),
                ..
            }
        );
    let nn_str = nn_builtin && matches!(result, Returns::Slice(..));
    let slice_new = if tcx.crate_name(id.krate).as_str() == "core"
        && tcx.opt_item_name(id).is_some_and(|n| n.as_str() == "new")
        && matches!(result, Returns::Iter(_))
        && let [a] = explicit
        && matches!(a.mode, PassMode::Pair(..))
        && let ty::Ref(_, slice, m) = *a.layout.ty.kind()
        && let ty::Slice(elem) = *slice.kind()
        && let ty::Adt(def, types) = *abi.ret.layout.ty.kind()
        && let Some(shared) = tcx.get_diagnostic_item(rustc_span::sym::SliceIter)
        && (if m.is_mut() {
            tcx.parent(def.did()) == tcx.parent(shared)
                && tcx.item_name(def.did()).as_str() == "IterMut"
        } else {
            def.did() == shared
        }) {
        types.type_at(1) == elem && iter_type(tcx, abi.ret.layout.ty).is_some()
    } else {
        false
    };
    // A direct MaybeUninit<u8> or MaybeUninit<u64> needs a register. Pick
    // zero without reading an uninitialized stack slot. This does not
    // authorize reads of uninitialized storage or pointer payloads.
    let uninit_scalar = !incoming
        && explicit.is_empty()
        && matches!(abi.ret.mode, PassMode::Direct(_))
        && tcx.crate_name(id.krate).as_str() == "core"
        && tcx
            .opt_item_name(id)
            .is_some_and(|n| n.as_str() == "uninit")
        && matches!(*abi.ret.layout.ty.kind(),ty::Adt(def,types) if tcx.is_lang_item(def.did(),rustc_hir::LangItem::MaybeUninit) && (types.type_at(0)==tcx.types.u8 || types.type_at(0)==tcx.types.u64))
        && matches!(
            tcx.def_kind(tcx.parent(id)),
            rustc_hir::def::DefKind::Impl { .. }
        )
        && matches!(*tcx.type_of(tcx.parent(id)).instantiate_identity().kind(),ty::Adt(def,_) if tcx.is_lang_item(def.did(),rustc_hir::LangItem::MaybeUninit));
    // SpecWriteFmt's fast path duplicates fmt::write's as_str check.
    // Forward the intact Arguments pair and the original Write table. This
    // avoids treating the inlined template as an unrestricted thin pointer.
    let pad_spec = tcx.crate_name(id.krate).as_str() == "core"
        && tcx
            .opt_item_name(id)
            .is_some_and(|n| n.as_str() == "spec_write_fmt")
        && matches!(explicit,[a,b] if exclusive(a.layout.ty).is_some_and(pad) && formatted(b));
    let mut normalized = if pad_spec {
        use cranelift_codegen::ir::{ExternalName, InstBuilder, InstructionData, types};
        use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
        let old = &compiled.func;
        let mut forward = None;
        for block in old.layout.blocks() {
            for inst in old.layout.block_insts(block) {
                let InstructionData::Call { func_ref, .. } = old.dfg.insts[inst] else {
                    continue;
                };
                let ext = &old.dfg.ext_funcs[func_ref];
                let ExternalName::User(key) = ext.name else {
                    continue;
                };
                let sym = &old.params.user_named_funcs()[key];
                if !targets.iter().any(|(callee, args, _, hidden)| {
                    let def = callee.def_id();
                    !hidden
                        && matches!(args.as_slice(), [
                            Some(Scalar::DynData(true)), Some(Scalar::VTable),
                            Some(Scalar::Template(false)), Some(Scalar::Tail)
                        ])
                        && tcx.opt_item_name(def).is_some_and(|n| n.as_str() == "write")
                        && tcx.opt_item_name(tcx.parent(def)).is_some_and(|n| n.as_str() == "fmt")
                        && matches!(declarations.get_name(tcx.symbol_name(*callee).name),
                            Some(cranelift_module::FuncOrDataId::Func(fid)) if fid.as_u32() == sym.index)
                }) {
                    continue;
                }
                let [_, vt, _, _] = old.dfg.inst_args(inst) else {
                    fail("adapter write arguments")
                };
                let Some(ins) = old.dfg.value_def(old.dfg.resolve_aliases(*vt)).inst() else {
                    fail("adapter write table")
                };
                let InstructionData::UnaryGlobalValue { global_value, .. } = old.dfg.insts[ins]
                else {
                    fail("adapter write symbol")
                };
                forward = Some((ext.clone(), old.global_values[global_value].clone()));
            }
        }
        let (mut ext, table) = forward.unwrap_or_else(|| fail("missing adapter write"));
        let mut f = Function::with_name_signature(old.name.clone(), old.signature.clone());
        f.params = old.params.clone();
        ext.signature = f.import_signature(old.dfg.signatures[ext.signature].clone());
        let write = f.import_function(ext);
        let table = f.create_global_value(table);
        let mut context = FunctionBuilderContext::new();
        let mut b = FunctionBuilder::new(&mut f, &mut context);
        let block = b.create_block();
        b.append_block_params_for_function_params(block);
        b.switch_to_block(block);
        b.seal_block(block);
        let args = b.block_params(block).to_vec();
        let vt = b.ins().symbol_value(types::I64, table);
        let call = b.ins().call(write, &[args[0], vt, args[1], args[2]]);
        let result = b.inst_results(call)[0];
        b.ins().return_(&[result]);
        b.finalize();
        f
    } else if hash
        || uninit_scalar
        || moving
        || nn_eq
        || nn_distance
        || nn_step_iter
        || nn_ref
        || nn_str
        || slice_new
        || (nn_builtin && matches!(result, Returns::NonNullStep(_)))
    {
        use cranelift_codegen::ir::{InstBuilder, MemFlags, types};
        use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
        let mut f = Function::with_name_signature(
            compiled.func.name.clone(),
            compiled.func.signature.clone(),
        );
        let mut context = FunctionBuilderContext::new();
        let mut b = FunctionBuilder::new(&mut f, &mut context);
        let block = b.create_block();
        b.append_block_params_for_function_params(block);
        b.switch_to_block(block);
        b.seal_block(block);
        let args = b.block_params(block).to_vec();
        if nn_str {
            let ptr = b.ins().load(types::I64, MemFlags::trusted(), args[0], 0);
            let n = b.ins().load(types::I64, MemFlags::trusted(), args[0], 8);
            b.ins().return_(&[ptr, n]);
        } else if slice_new {
            let Returns::Iter(kind) = result else {
                unreachable!()
            };
            let width = kind.stride();
            let delta = b.ins().imul_imm(args[1], i64::from(width));
            let end = b.ins().iadd(args[0], delta);
            b.ins().return_(&[args[0], end]);
        } else {
            let value = match args.as_slice() {
                [] if uninit_scalar => {
                    let width = match abi.ret.layout.size.bytes() {
                        1 => types::I8,
                        8 => types::I64,
                        _ => fail("unexpected MaybeUninit register width"),
                    };
                    b.ins().iconst(width, 0)
                }
                [x, y] if nn_distance => b.ins().isub(*x, *y),
                [x] if nn_ref => *x,
                [x, n] if nn_step_iter => {
                    let Some(Scalar::Iterator(IterKind::Plain(w) | IterKind::Mutable(w))) =
                        params[0]
                    else {
                        unreachable!()
                    };
                    // Both operations advance one endpoint. The front step
                    // returns its old position, the back step its new one.
                    let front = tcx.item_name(id).as_str() == "post_inc_start";
                    let at = if front { 0 } else { 8 };
                    let old = b.ins().load(types::I64, MemFlags::trusted(), *x, at);
                    let delta = b.ins().imul_imm(*n, i64::from(w));
                    let pos = if front {
                        b.ins().iadd(old, delta)
                    } else {
                        b.ins().isub(old, delta)
                    };
                    b.ins().store(MemFlags::trusted(), pos, *x, at);
                    if front { old } else { pos }
                }
                [x, y] if nn_eq => {
                    b.ins()
                        .icmp(cranelift_codegen::ir::condcodes::IntCC::Equal, *x, *y)
                }
                [base, n] if matches!(result, Returns::NonNullStep(_)) => {
                    let Returns::NonNullStep(kind) = result else {
                        unreachable!()
                    };
                    let width = kind.stride();
                    let delta = b.ins().imul_imm(*n, i64::from(width));
                    if tcx.item_name(id).as_str() == "sub" {
                        b.ins().isub(*base, delta)
                    } else {
                        b.ins().iadd(*base, delta)
                    }
                }
                [base] if hash => {
                    // At runtime the two little-endian words are numeric. No
                    // integer-to-pointer cast, pointer table or tag load is valid.
                    let lo = b.ins().load(types::I64, MemFlags::trusted(), *base, 0);
                    let hi = b.ins().load(types::I64, MemFlags::trusted(), *base, 8);
                    b.ins().iconcat(lo, hi)
                }
                [dst, src, n] if moving => {
                    b.call_memmove(declarations.target_config(), *dst, *src, *n);
                    *dst
                }
                _ => fail("unexpected runtime conversion ABI"),
            };
            b.ins().return_(&[value]);
        }
        b.finalize();
        f
    } else {
        compiled.func
    };
    // Debug MIR may leave wrapping arithmetic out of line. Resolve
    // core's inherent methods before CLIF loses the receiver type.
    // A read-only cursor cast to *mut for arithmetic stays read-only.
    let mut wrapping = std::collections::BTreeMap::new();
    for (callee, _, ret, hidden) in &targets {
        let id = callee.def_id();
        let Some(method) = tcx.opt_item_name(id) else {
            continue;
        };
        if *hidden
            || !matches!(
                method.as_str(),
                "wrapping_neg" | "wrapping_add" | "wrapping_sub"
            )
            || !tcx
                .lang_items()
                .sized_trait()
                .is_some_and(|core| core.krate == id.krate)
            || !matches!(
                tcx.def_kind(tcx.parent(id)),
                rustc_hir::def::DefKind::Impl { .. }
            )
        {
            continue;
        }
        let receiver = tcx.type_of(tcx.parent(id)).instantiate_identity();
        let op = match (method.as_str(), ret) {
            ("wrapping_neg", _) if receiver == tcx.types.usize => None,
            ("wrapping_add" | "wrapping_sub", Returns::RawStep(width, _))
                if matches!(receiver.kind(), ty::RawPtr(..)) =>
            {
                Some((*width, method.as_str() == "wrapping_sub"))
            }
            _ => continue,
        };
        if let Some(cranelift_module::FuncOrDataId::Func(fid)) =
            declarations.get_name(tcx.symbol_name(*callee).name)
        {
            wrapping.insert(fid.as_u32(), op);
        }
    }
    if !wrapping.is_empty() {
        use cranelift_codegen::{
            cursor::{Cursor, FuncCursor},
            ir::{ExternalName, InstBuilder, InstructionData, types},
        };
        let order: Vec<_> = normalized
            .layout
            .blocks()
            .flat_map(|b| normalized.layout.block_insts(b))
            .collect();
        for inst in order {
            let d = &normalized.dfg;
            if let InstructionData::Call { func_ref, .. } = d.insts[inst]
                && let ExternalName::User(key) = d.ext_funcs[func_ref].name
                && let sym = &normalized.params.user_named_funcs()[key]
                && sym.namespace == 0
                && let Some(op) = wrapping.get(&sym.index)
            {
                match (*op, d.inst_args(inst)) {
                    (None, &[arg]) => {
                        normalized.dfg.replace(inst).ineg(arg);
                    }
                    (Some((width, sub)), &[ptr, n]) => {
                        let mut cur = FuncCursor::new(&mut normalized).at_inst(inst);
                        let bytes = if width == 1 {
                            n
                        } else {
                            let scale = cur.ins().iconst(types::I64, i64::from(width));
                            cur.ins().imul(n, scale)
                        };
                        if sub {
                            cur.func.dfg.replace(inst).isub(ptr, bytes);
                        } else {
                            cur.func.dfg.replace(inst).iadd(ptr, bytes);
                        }
                    }
                    _ => fail("invalid wrapping operation signature"),
                }
            }
        }
    }
    // Use the same simplification for object and archive output. The
    // board borrow and heap recognizers consume their original CLIF.
    let func = if import.is_none() && !alloc_symbols.iter().any(Option::is_some) {
        anka_fold::simplify(normalized).unwrap_or_else(|e| fail(&e))
    } else {
        normalized
    };
    let mut live_data = std::collections::BTreeSet::new();
    for block in func.layout.blocks() {
        for inst in func.layout.block_insts(block) {
            use cranelift_codegen::ir::{ExternalName, GlobalValueData, InstructionData};
            if let InstructionData::UnaryGlobalValue { global_value, .. } = func.dfg.insts[inst]
                && let GlobalValueData::Symbol {
                    name: ExternalName::User(key),
                    ..
                } = func.global_values[global_value]
            {
                live_data.insert(func.params.user_named_funcs()[key].index);
            }
        }
    }
    // Carry allocation provenance across the cg_clif boundary. Never
    // turn an uninitialized byte or a relocation into a scalar constant.
    use rustc_abi::Size;
    use rustc_middle::mir::interpret::{GlobalAlloc, alloc_range};
    let read = |id| {
        let GlobalAlloc::Memory(mem) = tcx.global_alloc(id) else {
            fail("non-memory constant")
        };
        let a = mem.inner();
        let range = alloc_range(Size::ZERO, Size::from_bytes(a.len()));
        if a.mutability != rustc_ast::Mutability::Not
            || a.len() == 0
            || a.init_mask().is_range_initialized(range).is_err()
        {
            fail("unsupported constant storage")
        }
        (
            a,
            a.inspect_with_uninit_and_ptr_outside_interpreter(0..a.len())
                .to_vec(),
        )
    };
    let mut data = anka_vcode_probe::Data::default();
    if !incoming && drop_tail(explicit, &params) {
        data.drop_consumers.insert(name.clone());
    }
    let mut cell_getters = Vec::new();
    let mut cell_writers = Vec::new();
    // A logical word alone is insufficient if MIR also reconstructs
    // pointers from integers. CLIF loses the difference at a join.
    data.integer_pointer_cast=mir.basic_blocks.iter().flat_map(|b|&b.statements).any(|s|
        matches!(&s.kind,rustc_middle::mir::StatementKind::Assign(pair) if matches!(&pair.1,
            Rvalue::Cast(rustc_middle::mir::CastKind::PointerWithExposedProvenance,_,_)
            | Rvalue::Cast(rustc_middle::mir::CastKind::Transmute,_,_) if match &pair.1 {Rvalue::Cast(_,_,t)=>t.is_raw_ptr(),_=>false})));
    // Only a complete move into core's exact *mut T may be split into
    // independent scalar stores. Keep pointer-bearing T on the record path.
    if tcx.is_diagnostic_item(rustc_span::sym::ptr_write, id)
        && let [dst, value] = explicit
        && matches!(*dst.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Mut) if t==value.layout.ty)
        && plain(tcx, value.layout.ty, 32)
        && value.layout.size.bytes() <= 4080
    {
        data.plain_store = Some(value.layout.size.bytes() as u32);
    }
    let pair_word = |t| {
        tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t)).is_ok_and(|l|l.size.bytes()==8 && matches!(l.backend_repr,rustc_abi::BackendRepr::Scalar(s) if matches!(s.primitive(),rustc_abi::Primitive::Pointer(_))))
    };
    if let [arg] = explicit
        && let (ty::Ref(_, t, _) | ty::RawPtr(t, _)) = *arg.layout.ty.kind()
        && pair_word(t)
        && !plain(tcx, t, 32)
    {
        data.pair_load = true;
    }
    if let [a] = explicit
        && let ty::Ref(_, t, _) = *a.layout.ty.kind()
        && let Some(p) = non_null(t)
        && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(p))
        && l.is_sized()
        && l.size.bytes() <= 4080
    {
        data.nn_load = Some(l.size.bytes() as u32);
    }
    if let [a] = explicit
        && let ty::Ref(_, t, _) = *a.layout.ty.kind()
        && let ty::Ref(_, out, rustc_ast::Mutability::Not) = *abi.ret.layout.ty.kind()
        && let ty::Adt(def, _) = *t.kind()
        && def.is_struct()
        && tcx
            .opt_item_name(id)
            .is_some_and(|n| n.as_str() == "guard_lock")
        && tcx.crate_name(id.krate).as_str() == "std"
        && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
        && let cx = FullyMonomorphizedLayoutCx(tcx)
        && l.fields.count() > 0
        && l.fields.offset(0).bytes() == 0
        && let ty::Ref(_, lock, _) = *l.field(&cx, 0).ty.kind()
        && let Ok(m) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(lock))
        && m.fields.count() > 0
        && m.fields.offset(0).bytes() == 0
        && m.field(&cx, 0).ty == out
    {
        data.scalar_prefix = true;
    }
    data.in_place_collect = tcx
        .lang_items()
        .owned_box()
        .is_some_and(|b| b.krate == id.krate)
        && tcx
            .opt_item_name(id)
            .is_some_and(|s| s.as_str() == "from_iter_in_place")
        && matches!(*abi.ret.layout.ty.kind(),ty::Adt(def,_) if tcx.is_diagnostic_item(rustc_span::sym::Vec,def.did()));
    data.insertion = tcx.crate_name(id.krate).as_str() == "core"
        && tcx
            .opt_item_name(id)
            .is_some_and(|s| s.as_str() == "insert_tail")
        && matches!(explicit,[base,tail,_] if matches!(*base.layout.ty.kind(),ty::RawPtr(t,_) if t==tcx.types.usize) && matches!(*tail.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Mut) if t==tcx.types.usize));
    data.unit_success = matches!(*abi.ret.layout.ty.kind(),ty::Adt(def,args)
        if tcx.is_diagnostic_item(rustc_span::sym::Result,def.did()) && args.type_at(0).is_unit());
    data.address_or=mir.basic_blocks.len()==1 && mir.basic_blocks.iter().any(|bb|{
        use rustc_middle::mir::{StatementKind,Rvalue,BinOp,CastKind};
        let [..,cast,op]=bb.statements.as_slice() else{return false};
        matches!((&cast.kind,&op.kind),(StatementKind::Assign(src),StatementKind::Assign(dst))
            if matches!(&src.1,Rvalue::Cast(CastKind::PointerExposeProvenance,_,t) if *t==tcx.types.usize)
            && dst.0.as_local()==Some(rustc_middle::mir::RETURN_PLACE)
            && matches!(&dst.1,Rvalue::BinaryOp(BinOp::BitOr,args) if args.1.place()==Some(src.0)))
    });
    // The physical map is the union of all arms. Preserve a separate
    // proof for a scalar sharing a logical word with a tagged pointer.
    let integer_arm = |l: rustc_middle::ty::layout::TyAndLayout<'tcx>| {
        use rustc_abi::{Primitive, TagEncoding, Variants};
        let ty::Adt(def, _) = *l.ty.kind() else {
            return None;
        };
        let Variants::Multiple {
            tag,
            tag_encoding,
            tag_field,
            variants,
        } = &l.variants
        else {
            return None;
        };
        if !def.is_enum() || variants.len() != 2 {
            return None;
        }
        let cx = FullyMonomorphizedLayoutCx(tcx);
        let mut arms = [vec![], vec![]];
        for (idx, _) in variants.iter_enumerated() {
            slots(
                &cx,
                l.for_variant(&cx, idx),
                0,
                48,
                &mut arms[idx.as_usize()],
            )?;
        }
        // A null niche in the leading pointer can select a second
        // pointer instead of the non-null variant's count.
        if let Primitive::Pointer(_) = tag.primitive() {
            let TagEncoding::Niche {
                untagged_variant,
                niche_variants,
                niche_start: 0,
            } = tag_encoding
            else {
                return None;
            };
            let i = untagged_variant.as_usize();
            let j = 1 - i;
            let tag = l.fields.offset((*tag_field).into()).bytes() as u32;
            if niche_variants.start().as_usize() != j
                || niche_variants.end().as_usize() != j
                || !arms[i].contains(&(tag, Scalar::Opaque))
            {
                return None;
            }
            let shared = |index: usize| {
                arms[index].iter().find_map(|&(pos, k)| {
                    (pos != tag
                        && matches!(k, Scalar::Int(64, _))
                        && arms[1 - index].contains(&(pos, Scalar::Opaque))
                        && !arms[index].contains(&(pos, Scalar::Opaque)))
                    .then_some(pos)
                })
            };
            let mut arm = if let Some(word) = shared(i) {
                let mut arm = anka_vcode_probe::Data::integer_arm(word, tag, 8, 0, false);
                arm.reverse = shared(j);
                arm.extra = arms[i].iter().find_map(|&(p, t)| match t {
                    Scalar::Int(bits @ (8 | 16 | 32 | 64), _)
                        if p != word
                            && p != tag
                            && arms[j].contains(&(p, Scalar::Opaque))
                            && !arms[i].contains(&(p, Scalar::Opaque)) =>
                    {
                        Some((p, bits))
                    }
                    _ => None,
                });
                arm
            } else {
                anka_vcode_probe::Data::integer_arm(shared(j)?, tag, 8, 0, true)
            };
            let active = l.for_variant(&cx, *untagged_variant);
            arm.byte_pair = tag == 0
                && arm.word == 8
                && arm.reverse == Some(16)
                && active.fields.count() == 1
                && active.fields.offset(0).bytes() == 0
                && matches!(*active.field(&cx,0).ty.kind(),ty::Tuple(ts) if ts.len()==2 && ts.iter().all(|t|
                    matches!(*t.kind(),ty::Ref(_,inner,rustc_ast::Mutability::Not) if matches!(*inner.kind(),ty::Slice(u) if u==tcx.types.u8))));
            arm.pointer_tag = true;
            return Some(arm);
        }
        let Primitive::Int(width, _) = tag.primitive() else {
            return None;
        };
        if width.size().bytes() > 8 {
            return None;
        }
        for (idx, _) in variants.iter_enumerated() {
            let i = idx.as_usize();
            let Some(&(word, _)) = arms[i].iter().find(|&&(o, k)| {
                matches!(k, Scalar::Int(..))
                    && arms[1 - i].contains(&(o, Scalar::Opaque))
                    && arms[i]
                        .iter()
                        .all(|&(pos, v)| pos < o || pos >= o + 8 || matches!(v, Scalar::Int(..)))
            }) else {
                continue;
            };
            let (value, equal) = match tag_encoding {
                TagEncoding::Direct => (def.discriminant_for_variant(tcx, idx).val, true),
                TagEncoding::Niche {
                    untagged_variant,
                    niche_start,
                    ..
                } => (*niche_start, *untagged_variant != idx),
            };
            let tag = l.fields.offset((*tag_field).into()).bytes() as u32;
            let bytes = width.size().bytes() as u32;
            if (value < (1u128 << (8 * bytes))) && (tag + bytes <= word || tag >= word + 8) {
                let mut arm =
                    anka_vcode_probe::Data::integer_arm(word, tag, bytes, value as i64, equal);
                arm.extra = arms[i].iter().find_map(|&(p, t)| match t {
                    Scalar::Int(64, _)
                        if p != word
                            && (tag + bytes <= p || tag >= p + 8)
                            && arms[1 - i].contains(&(p, Scalar::Opaque))
                            && !arms[i].contains(&(p, Scalar::Opaque)) =>
                    {
                        Some((p, 64))
                    }
                    _ => None,
                });
                if let Some(start) = arms[i].iter().map(|f| f.0).min()
                    && start >= tag + bytes
                    && l.size.bytes() <= 4080
                    && arms[i].iter().all(|&(_, k)| matches!(k, Scalar::Int(..)))
                    && let Some(end) = arms[i]
                        .iter()
                        .filter_map(|&(p, t)| {
                            if let Scalar::Int(bits, _) = t {
                                Some(p + bits / 8)
                            } else {
                                None
                            }
                        })
                        .max()
                    && (end % 8 == 0 || end == start + 8)
                    && (start..end).all(|at| {
                        arms[i]
                            .iter()
                            .any(|&(p, t)| matches!(t,Scalar::Int(bits,_) if at>=p && at<p+bits/8))
                    })
                {
                    arm.plain_tail = Some((start, end - start));
                }
                // Only a contiguous run of live u8 fields may supply
                // low bytes. Never fetch padding to fill out a CLIF word.
                let count = (0..8)
                    .take_while(|&b| arms[i].contains(&(word + b, Scalar::Int(8, false))))
                    .count() as u32;
                if matches!(count, 2 | 3)
                    && arms[i].iter().all(|&(p, t)| {
                        p < word
                            || p >= word + 8
                            || (p < word + count && t == Scalar::Int(8, false))
                    })
                {
                    arm.packed_bytes = count;
                }
                arm.narrow = !(0..8).all(|byte| {
                    arms[i].iter().any(|&(p,t)|
                    matches!(t,Scalar::Int(bits,_) if p<=word+byte && word+byte<p+bits/8))
                });
                return Some(arm);
            }
        }
        None
    };
    // Only direct trait-object fields of the original borrowed record
    // can supply a method pair. Never infer a trait from adjacent pointers.
    if !virtual_fields.is_empty()
        && !incoming
        && let Some(first) = explicit.first()
        && let ty::Ref(_, owner, outer) = *first.layout.ty.kind()
        && matches!(*owner.kind(), ty::Adt(def, _) if def.is_struct() && !def.repr().packed())
        && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(owner))
        && l.is_sized()
    {
        let cx = FullyMonomorphizedLayoutCx(tcx);
        for i in 0..l.fields.count() {
            let field = l.field(&cx, i);
            if let ty::Ref(_, inner, access) = *field.ty.kind()
                && field.size.bytes() == 16
                && let Ok(at) = i32::try_from(l.fields.offset(i).bytes())
            {
                for &(object, slot, extra) in &virtual_fields {
                    if inner == object
                        && (extra.is_none() || (outer.is_mut() && access.is_mut()))
                        && let Ok(index) = i32::try_from(slot)
                        && let Some(off) = index.checked_mul(8)
                        && off <= 65536
                    {
                        data.field_methods.insert((at, off), extra);
                    }
                }
            }
        }
    }
    // For an owned enum, the union field map locates sidecars but cannot
    // say which ones exist. Recover a byte-tagged enum at the root or
    // inside a struct, with disjoint common fields outside the enum.
    let owned_arms = |a: &Arg<'tcx>, id: u32| {
        use rustc_abi::{Primitive, TagEncoding, Variants};
        let cx = FullyMonomorphizedLayoutCx(tcx);
        let (size, full) = checked_fields(a.layout)?;
        let table = layouts.borrow();
        let (extent, fields) = table.get(id as usize)?;
        if *extent != size || fields != &full {
            return None;
        }
        let mut selected = None;
        let mut pending = vec![(a.layout, 0u32)];
        while let Some((l, base)) = pending.pop() {
            let ty::Adt(def, _) = *l.ty.kind() else {
                if matches!(l.ty.kind(), ty::Array(..) | ty::Tuple(..)) {
                    return None;
                }
                continue;
            };
            if def.is_union() || def.repr().packed() {
                return None;
            }
            if def.is_struct() {
                for i in 0..l.fields.count() {
                    let child = l.field(&cx, i);
                    if child.size.bytes() != 0 {
                        pending.push((child, base + l.fields.offset(i).bytes() as u32));
                    }
                }
                continue;
            }
            let Variants::Multiple {
                tag,
                tag_field,
                tag_encoding,
                variants,
            } = &l.variants
            else {
                return None;
            };
            if variants.iter().all(|v| v.fields.count() == 0) {
                continue;
            }
            if selected.is_some()
                || variants.len() > 8
                || !matches!(
                    tag.primitive(),
                    Primitive::Int(rustc_abi::Integer::I8, false)
                )
            {
                return None;
            }
            let at = base + l.fields.offset((*tag_field).into()).bytes() as u32;
            let mut arms = vec![];
            for (idx, _) in variants.iter_enumerated() {
                let mut fields: Vec<_> = full
                    .iter()
                    .copied()
                    .filter(|&(p, _)| p < base || p >= base + l.size.bytes() as u32)
                    .collect();
                fields.push((at, Scalar::Int(8, false)));
                slots(&cx, l.for_variant(&cx, idx), base, 48, &mut fields)?;
                normalize_fields(&mut fields);
                if fields.iter().any(|f| !full.contains(f))
                    || fields.windows(2).any(|p| {
                        p[0].0
                            + match p[0].1 {
                                Scalar::Int(bits, _) => bits / 8,
                                _ => 8,
                            }
                            > p[1].0
                    })
                {
                    return None;
                }
                if def.discriminant_for_variant(tcx, idx).val != idx.as_usize() as u128 {
                    return None;
                }
                arms.push(fields);
            }
            match tag_encoding {
                TagEncoding::Direct => {}
                // A bool niche can add a third tag without changing the
                // initialized fields. Never infer a pointer from that byte.
                TagEncoding::Niche { niche_start: 2, .. }
                    if arms.len() == 2
                        && arms[0] == arms[1]
                        && matches!(tag,rustc_abi::Scalar::Initialized{valid_range,..} if valid_range.start==0 && valid_range.end==2) =>
                {
                    arms.push(arms[0].clone())
                }
                _ => return None,
            }
            selected = Some((at, arms));
        }
        selected
    };
    // A local holding a reference is one protected cell. The referenced
    // object itself may be a descriptor, or even zero-sized.
    let cell_input = |a: &Arg<'tcx>, lane: Option<Scalar>, inner| {
        a.layout.ty == inner
            && a.layout.size.bytes() == 8
            && matches!(a.mode, PassMode::Direct(_))
            && matches!(
                lane,
                Some(
                    Scalar::Aggregate(_)
                        | Scalar::MutAggregate(_)
                        | Scalar::Typed(_)
                        | Scalar::Ref { mutable: false, .. }
                        | Scalar::Closure(_, Some(_))
                        | Scalar::Formatter
                        | Scalar::Zst(..)
                        | Scalar::SliceRef(_)
                        | Scalar::SliceReceiver(_)
                        | Scalar::SlicePair(..)
                )
            )
    };
    for decl in mir.local_decls.iter() {
        let t = instance.instantiate_mir_and_normalize_erasing_regions(
            tcx,
            ty::TypingEnv::fully_monomorphized(),
            ty::EarlyBinder::bind(decl.ty),
        );
        if let Some(_) = option_of(t)
            && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
            && let rustc_abi::Variants::Multiple {
                tag,
                tag_field,
                tag_encoding: rustc_abi::TagEncoding::Niche { niche_start, .. },
                ..
            } = &l.variants
            && matches!(
                tag.primitive(),
                rustc_abi::Primitive::Int(rustc_abi::Integer::I8, _)
            )
            && l.size.bytes() <= 4080
            && l.size.bytes() == l.fields.offset((*tag_field).into()).bytes() + 8
        {
            data.byte_niches.insert((
                l.size.bytes() as u32,
                l.size.bytes() as u32 - 8,
                *niche_start as i64,
            ));
        }
    }
    data.result_word = integer_arm(abi.ret.layout);
    // A slice of records has one tag table after the array. A scalar key
    // may borrow the original element, but a comparator reading sidecars
    // would need the table's dynamic displacement at every nested call.
    let scalar_key = (|| {
        use rustc_middle::mir::{Location, Place, ProjectionElem};
        use rustc_middle::mir::visit::{NonMutatingUseContext as Read, PlaceContext, Visitor};
        struct KeyReads { valid: bool, fields: u8 }
        impl<'tcx> Visitor<'tcx> for KeyReads {
            fn visit_place(&mut self, p: &Place<'tcx>, context: PlaceContext, _: Location) {
                if p.local.as_usize() != 2 || matches!(context, PlaceContext::NonUse(_)) {
                    return;
                }
                match (&p.projection[..], context) {
                    ([ProjectionElem::Deref, ProjectionElem::Field(i, t)],
                     PlaceContext::NonMutatingUse(Read::SharedBorrow | Read::Copy))
                        if i.as_usize() < 2 && t.is_usize() => self.fields |= 1 << i.as_usize(),
                    _ => self.valid = false,
                }
            }
        }
        let core = tcx.lang_items().sized_trait()?.krate;
        if id.krate != core || tcx.opt_item_name(id)?.as_str() != "choose_pivot"
            || tcx.opt_item_name(tcx.parent(id))?.as_str() != "pivot"
        {
            return None;
        }
        let [slice, cmp] = explicit else { return None };
        let ty::Ref(_, s, rustc_ast::Mutability::Not) = *slice.layout.ty.kind() else { return None };
        let ty::Slice(t) = *s.kind() else { return None };
        let ty::Tuple(fields) = *t.kind() else { return None };
        if fields.len() != 3 || fields[0] != tcx.types.usize || fields[1] != tcx.types.usize {
            return None;
        }
        let ty::Ref(_, c, rustc_ast::Mutability::Mut) = *cmp.layout.ty.kind() else { return None };
        let ty::Closure(adapter, g) = *c.kind() else { return None };
        if adapter.krate != core || tcx.opt_item_name(tcx.parent(adapter))?.as_str() != "sort_unstable_by_key"
            || g.type_at(0) != t { return None; }
        let [capture] = g.as_closure().upvar_tys().as_slice() else { return None };
        let ty::Ref(_, key, rustc_ast::Mutability::Mut) = *capture.kind() else { return None };
        let ty::Closure(def, _) = *key.kind() else { return None };
        if !def.is_local() || g.type_at(2) != key { return None; }
        let body = tcx.instance_mir(ty::InstanceKind::Item(def));
        if body.arg_count != 2 || !matches!(*body.local_decls[rustc_middle::mir::Local::from_usize(2)].ty.kind(),
            ty::Ref(_, u, rustc_ast::Mutability::Not) if u == t)
        { return None; }
        let mut reads = KeyReads { valid: true, fields: 0 };
        reads.visit_body(body);
        if !reads.valid || reads.fields != 3 { return None; }
        let layout = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t)).ok()?;
        let (size, map) = checked_fields(layout)?;
        let word = Scalar::Int(64, false);
        (size == 48 && map == [(0, word), (8, word), (16, Scalar::Opaque),
            (24, word), (32, Scalar::Opaque), (40, word)]).then_some(t)
    })();
    let input_plan = argument_plan(explicit, &params);
    for &(k, a, p) in &input_plan {
        if matches!(a.mode,PassMode::Pair(..)) && a.layout.size.bytes()==16 && a.layout.fields.count()==2
            && matches!(*a.layout.ty.kind(),ty::Adt(def,_) if def.is_struct() && !def.repr().packed())
            && (0..2).all(|i|a.layout.fields.offset(i).bytes()==(i*8) as u64 &&
                matches!(*a.layout.field(&FullyMonomorphizedLayoutCx(tcx),i).ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Mut) if t==tcx.types.usize)) {
            data.pair_writers.insert(k+1);
        }
        if p == Some(Scalar::Opaque)
            && option_of(a.layout.ty).is_some()
            && nullable_target(a).is_some()
        {
            data.nullable_inputs.insert(k);
        }
        if let Some(Scalar::OwnedRecord(id)) = p
            && let Some(arms) = owned_arms(a, id)
        {
            data.owned_arms.insert(k, arms);
        }
        if matches!(p, Some(Scalar::OwnedRecord(_)))
            && let Some(arm) = integer_arm(a.layout)
        {
            data.input_words.insert(k, arm);
        }
    }
    data.fn_forward = fn_forward;
    // Earlier slots have dedicated formatting and ownership conventions.
    // A pointer return uses a tagged pair even when CLIF reports one word.
    for (off, owner, plan) in &borrowed_methods {
        let byte_writer = matches!(*off, 24 | 32)
            && [3, 4, 6].iter().all(|&slot| byte_methods.contains(&(*owner, slot, true)))
            && byte_methods.iter().all(|&(t, slot, ok)| {
                !matches!(slot, 3 | 4 | 6) || (t == *owner && ok)
            })
            && explicit.iter().filter(|a| matches!(*a.layout.ty.kind(),
                ty::Ref(_, t, rustc_ast::Mutability::Mut) if t == *owner)).count() == 1;
        if (*off > 32 || plan.2.is_none() || byte_writer)
            && borrowed_methods
                .iter()
                .all(|(o, t, p)| o != off || (owner == t && p == plan))
        {
            let output = match *plan {
                (_, 0, None) => Returns::TaggedPointer,
                (_, 0, Some(n)) => Returns::Scalars(vec![Scalar::Int(64, false); n]),
                (_, size, _) => Returns::Aggregate(size),
            };
            data.borrowed_methods.insert(*off, (plan.0.clone(), output));
        }
    }
    if let &[(offset, snapshot)] = boxed_methods.as_slice()
        && (!snapshot
            || matches!(params.as_slice(), [_, Some(Scalar::OwnedRecord(_))])
                && data.owned_arms.contains_key(&1))
    {
        data.boxed_method = Some(offset);
    }
    // Only a single direct aggregate assignment proves which variant
    // is live. Forwarders and branching bodies retain the full layout.
    if record_result {
        use rustc_middle::mir::{
            AggregateKind, RETURN_PLACE, Rvalue, StatementKind, TerminatorKind,
        };
        if mir.basic_blocks.len() == 1
            && let Some(bb) = mir.basic_blocks.iter().next()
            && matches!(bb.terminator().kind, TerminatorKind::Return)
            && let [stmt] = bb.statements.as_slice()
            && let StatementKind::Assign(pair) = &stmt.kind
            && pair.0.as_local() == Some(RETURN_PLACE)
            && let Rvalue::Aggregate(kind, _) = &pair.1
            && let AggregateKind::Adt(id, index, ..) = **kind
            && matches!(*abi.ret.layout.ty.kind(),ty::Adt(d,_) if d.did()==id && d.is_enum())
            && matches!(
                abi.ret.layout.variants,
                rustc_abi::Variants::Multiple {
                    tag_encoding: rustc_abi::TagEncoding::Direct,
                    ..
                }
            )
        {
            let cx = FullyMonomorphizedLayoutCx(tcx);
            let mut active = vec![];
            if slots(
                &cx,
                abi.ret.layout.for_variant(&cx, index),
                0,
                48,
                &mut active,
            )
            .is_some()
            {
                normalize_fields(&mut active);
                data.output_variant = Some(active);
            }
        }
    }

    // A nested enum can be moved as two words even when only its
    // null niche is initialized. Require a fieldless null variant and
    // exactly one pointer followed by a numeric word in the union.
    if record_result
        && (matches!(*abi.ret.layout.ty.kind(), ty::Tuple(_))
            || matches!(*abi.ret.layout.ty.kind(), ty::Adt(def, _) if def.is_struct() && !def.repr().packed()))
    {
        let cx = FullyMonomorphizedLayoutCx(tcx);
        let l = abi.ret.layout;
        for i in 0..l.fields.count() {
            let field = l.field(&cx, i);
            if field.size.bytes() == 16
                && let ty::Adt(inner, _) = *field.ty.kind()
                && inner.is_enum()
                && let rustc_abi::Variants::Multiple {
                    tag,
                    tag_field,
                    tag_encoding:
                        rustc_abi::TagEncoding::Niche {
                            niche_start: 0,
                            niche_variants,
                            ..
                        },
                    ..
                } = &field.variants
                && matches!(tag.primitive(), rustc_abi::Primitive::Pointer(_))
                && field.fields.offset((*tag_field).into()).bytes() == 0
                && niche_variants.start() == niche_variants.end()
                && inner.variant(*niche_variants.start()).fields.is_empty()
                && let Some((_, fields)) = checked_fields(field)
                && matches!(
                    fields.as_slice(),
                    [(0, Scalar::Opaque), (8, Scalar::Int(64, _))]
                )
            {
                let at = l.fields.offset(i).bytes() as i32;
                data.null_pairs.insert(at);
                if let Some(t) = option_of(field.ty)
                    && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *t.kind()
                    && inner.is_freeze(tcx, ty::TypingEnv::fully_monomorphized())
                    && let Some(tail) = slice_tail(tcx, inner)
                    && matches!(*tail.kind(), ty::Slice(e) if e == tcx.types.u8)
                {
                    data.nullable_byte_results.insert(at);
                }
            }
        }
    }

    // A size hint may return (0, None) without initializing the
    // upper bound. Check the direct tag and both result offsets.
    let hint = abi.ret.layout;
    if let ty::Tuple(fields) = *hint.ty.kind()
        && fields.len() == 2
        && fields[0] == tcx.types.usize
        && option_of(fields[1]) == Some(tcx.types.usize)
        && hint.size.bytes() == 24
        && hint.fields.offset(0).bytes() == 0
        && hint.fields.offset(1).bytes() == 8
    {
        let upper = hint.field(&FullyMonomorphizedLayoutCx(tcx), 1);
        if let rustc_abi::Variants::Multiple {
            tag, tag_field, tag_encoding: rustc_abi::TagEncoding::Direct, ..
        } = &upper.variants
            && matches!(tag.primitive(), rustc_abi::Primitive::Int(rustc_abi::Integer::I64, false))
            && upper.fields.offset((*tag_field).into()).bytes() == 0
        {
            data.size_hint_result = true;
        }
    }

    // Keep the full tag table for copies. A direct store can also be
    // checked against the active fields of a particular return variant.
    if record_result
        && data.output_variant.is_none()
        && let ty::Adt(def, _) = *abi.ret.layout.ty.kind()
        && def.is_enum()
        && let rustc_abi::Variants::Multiple {
            tag,
            tag_field,
            tag_encoding,
            variants,
        } = &abi.ret.layout.variants
        && let Some(width) = match tag.primitive() {
            rustc_abi::Primitive::Int(i, _) if i.size().bits() <= 64 => {
                Some(i.size().bits() as u32)
            }
            rustc_abi::Primitive::Pointer(_)
                if matches!(
                    tag_encoding,
                    rustc_abi::TagEncoding::Niche { niche_start: 0, .. }
                ) =>
            {
                Some(64)
            }
            _ => None,
        }
    {
        let cx = FullyMonomorphizedLayoutCx(tcx);
        // An outer enum can use the next niche of an Option payload.
        // Prove that the inner None alone initializes the entire result.
        if let rustc_abi::TagEncoding::Niche { untagged_variant, .. } = tag_encoding
            && matches!(tag.primitive(), rustc_abi::Primitive::Int(rustc_abi::Integer::I32, false))
            && abi.ret.layout.fields.offset((*tag_field).into()).bytes() == 0
            && let arm = abi.ret.layout.for_variant(&cx, *untagged_variant)
            && arm.fields.count() == 1
            && arm.fields.offset(0).bytes() == 0
            && let inner = arm.field(&cx, 0)
            && inner.size == abi.ret.layout.size
            && option_of(inner.ty).is_some()
            && let rustc_abi::Variants::Multiple {
                tag: nested, tag_field: field,
                tag_encoding: rustc_abi::TagEncoding::Niche { niche_start, niche_variants, .. },
                ..
            } = &inner.variants
            && nested.primitive() == tag.primitive()
            && inner.fields.offset((*field).into()).bytes() == 0
            && niche_variants.start().as_u32() == 0
            && niche_variants.end().as_u32() == 0
        {
            data.empty_result_niche = i32::try_from(*niche_start).ok();
        }
        let at = abi.ret.layout.fields.offset((*tag_field).into()).bytes() as i32;
        for (idx, _) in variants.iter_enumerated() {
            let mut active = vec![];
            if slots(
                &cx,
                abi.ret.layout.for_variant(&cx, idx),
                0,
                48,
                &mut active,
            )
            .is_some()
            {
                normalize_fields(&mut active);
                let discr = match tag_encoding {
                    rustc_abi::TagEncoding::Direct => {
                        def.discriminant_for_variant(tcx, idx).val as i64
                    }
                    rustc_abi::TagEncoding::Niche {
                        niche_variants,
                        niche_start,
                        untagged_variant,
                    } => {
                        if idx == *untagged_variant
                            && matches!(tag.primitive(), rustc_abi::Primitive::Pointer(_))
                            && *niche_start == 0
                            && niche_variants.start() == niche_variants.end()
                        {
                            data.nonnull_arm = Some(active);
                            continue;
                        }
                        if idx == *untagged_variant || !niche_variants.contains(&idx) {
                            continue;
                        }
                        niche_start
                            .wrapping_add((idx.as_u32() - niche_variants.start().as_u32()) as u128)
                            as i64
                    }
                };
                // Preserve the shared string type erased by slots(). A nested
                // enum may use the string pointer itself as its niche.
                let arm = abi.ret.layout.for_variant(&cx, idx);
                if matches!(tag_encoding, rustc_abi::TagEncoding::Direct)
                    && arm.fields.count() == 1
                    && let payload = arm.field(&cx, 0)
                    && let rustc_abi::Variants::Multiple {
                        tag: nested, tag_field: field,
                        tag_encoding: rustc_abi::TagEncoding::Niche {
                            untagged_variant, niche_start: 0, niche_variants,
                        }, ..
                    } = &payload.variants
                    && matches!(nested.primitive(), rustc_abi::Primitive::Pointer(_))
                    && niche_variants.start() == niche_variants.end()
                    && payload.fields.offset((*field).into()).bytes() == 0
                    && let branch = payload.for_variant(&cx, *untagged_variant)
                    && branch.fields.count() > 0 && branch.fields.offset(0).bytes() == 0
                    && matches!(*branch.field(&cx, 0).ty.kind(),
                        ty::Ref(_, t, rustc_ast::Mutability::Not) if t.is_str())
                {
                    data.result_strings.insert((discr, arm.fields.offset(0).bytes() as u32));
                }
                data.result_arms.insert((at, width, discr), active);
            }
        }
    }
    if let ty::InstanceKind::DropGlue(_, Some(t)) = instance.def {
        data.drop_glue = true;
        data.drop_box = matches!(*t.kind(),ty::Adt(d,g)
            if tcx.is_lang_item(d.did(),rustc_hir::LangItem::OwnedBox)
            && g.type_at(0).is_sized(tcx,ty::TypingEnv::fully_monomorphized()));
    }
    // Location::file takes a single opaque receiver, unlike Debug::fmt.
    let filename = matches!(params.as_slice(), [Some(Scalar::Opaque)])
        && tcx.crate_name(id.krate).as_str() == "core"
        && tcx.opt_item_name(id).is_some_and(|n| n.as_str() == "file")
        && matches!(*abi.ret.layout.ty.kind(),ty::Ref(_,t,rustc_ast::Mutability::Not) if t.is_str());
    // For *const dyn Trait and structs with a dynamic tail, the second
    // word is a vtable pointer. A slice count is never a vtable.
    if !incoming
        && params == [Some(Scalar::Opaque); 2]
        && let [arg] = explicit
        && matches!(arg.mode, PassMode::Pair(..))
        && arg.layout.size.bytes() == 16
        && let ty::RawPtr(pointee, rustc_ast::Mutability::Not) = *arg.layout.ty.kind()
        && let rustc_abi::BackendRepr::ScalarPair(base, meta) = arg.layout.backend_repr
        && matches!(base.primitive(), rustc_abi::Primitive::Pointer(_))
        && matches!(meta.primitive(), rustc_abi::Primitive::Pointer(_))
        && matches!(
            tcx.struct_tail_for_codegen(pointee, ty::TypingEnv::fully_monomorphized())
                .kind(),
            ty::Dynamic(..)
        )
    {
        data.vtable_header = true;
    }
    // Opaque receivers can expose only the fields
    // verified by rustc. Pointer cells occupy 16 physical bytes each.
    // Location::eq takes two identical immutable receivers. Reuse
    // the non-ZST field proof (Location also contains PhantomData).
    let location_pair = !incoming
        && params == [Some(Scalar::Opaque); 2]
        && explicit.len() == 2
        && explicit[0].layout.ty == explicit[1].layout.ty
        && matches!(*explicit[0].layout.ty.kind(),ty::Ref(_,t,rustc_ast::Mutability::Not)
            if matches!(t.kind(),ty::Adt(d,_) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::PanicLocation)));
    // A by-value comparison closure splits its two shared Location
    // captures into the same lanes as a direct pair of receivers.
    let captured_pair = if !incoming
        && params == [Some(Scalar::Opaque); 2]
        && explicit.len() == 1
        && matches!(explicit[0].layout.ty.kind(), ty::Closure(..))
    {
        captures_of(explicit[0].layout.ty).and_then(|c| match c.as_slice() {
            [(0, x), (8, y)] if x == y && panic_location(*x) => Some(*x),
            _ => None,
        })
    } else {
        None
    };
    let coordinate = matches!(params.as_slice(), [Some(Scalar::Opaque)])
        && panic_location(explicit[0].layout.ty)
        && abi.ret.layout.ty == tcx.types.u32
        && tcx
            .opt_item_name(id)
            .is_some_and(|n| matches!(n.as_str(), "line" | "column"));
    if (filename
        || coordinate
        || captured_pair.is_some()
        || location_pair
        || matches!(
            params.as_slice(),
            [Some(Scalar::Opaque), Some(Scalar::Formatter)]
        ))
        && let ty::Ref(_, inner, rustc_ast::Mutability::Not) =
            *captured_pair.unwrap_or(explicit[0].layout.ty).kind()
    {
        let env = ty::TypingEnv::fully_monomorphized();
        let layout = |t| tcx.layout_of(env.as_query_input(t)).ok();
        let fields = |t: ty::Ty<'tcx>| {
            let ty::Adt(d, args) = *t.kind() else {
                return None;
            };
            if !d.is_struct() || d.repr().packed() {
                return None;
            }
            let l = layout(t)?;
            let mut parts = Vec::new();
            for (i, f) in d.non_enum_variant().fields.iter().enumerate() {
                let ty = tcx
                    .try_normalize_erasing_regions(env, f.ty(tcx, args))
                    .ok()?;
                if !layout(ty)?.is_zst() {
                    parts.push((l.fields.offset(i).bytes(), ty));
                }
            }
            parts.sort_by_key(|p| p.0);
            Some(parts)
        };
        if matches!(inner.kind(), ty::RawPtr(_, rustc_ast::Mutability::Not))
            && layout(inner).is_some_and(|l| l.size.bytes() == 8)
        {
            data.pointer_cells = 1;
        } else if let Some(parts) = fields(inner) {
            if let [(0, file), (16, line), (20, col)] = parts.as_slice()
                && non_null(*file) == Some(tcx.types.str_)
                && *line == tcx.types.u32
                && *col == tcx.types.u32
            {
                if location_pair || coordinate || captured_pair.is_some() {
                    // data::attach_writer widens the file pointer by eight bytes.
                    for arg in 0..params.len() {
                        for at in [16, 20] {
                            data.opaque_fields
                                .insert((arg, at), (at + 8, Scalar::Int(32, false)));
                        }
                    }
                } else {
                    data.location_fields = true;
                }
            }
            if let [(0, raw)] = parts.as_slice()
                && let Some(pair) = fields(*raw)
                && let [(0, table), (8, ptr)] = pair.as_slice()
                && matches!(table.kind(), ty::Ref(_, _, rustc_ast::Mutability::Not))
                && matches!(ptr.kind(),ty::RawPtr(t,rustc_ast::Mutability::Not) if t.is_unit())
                && layout(*raw).is_some_and(|l| l.size.bytes() == 16)
            {
                data.pointer_cells = 2;
            }
        }
    }
    // Opaque is an ABI carrier, not permission to reinterpret a word.
    // Only describe immutable fields whose physical layout is known.
    if !incoming
        && params.first() == Some(&Some(Scalar::Opaque))
        && tcx.crate_name(id.krate).as_str() == "core"
    {
        use rustc_ast::Mutability::Not;
        use rustc_hir::LangItem;
        let env = ty::TypingEnv::fully_monomorphized();
        let layout = |t| tcx.layout_of(env.as_query_input(t)).ok();
        let shared = |t: ty::Ty<'tcx>| match *t.kind() {
            ty::Ref(_, t, Not) => Some(t),
            _ => None,
        };
        let receiver = explicit[0].layout.ty;
        let field = &mut data.opaque_fields;
        if params == [Some(Scalar::Opaque), Some(Scalar::Formatter)] {
            if let Some(inner) = shared(receiver)
                && let Some(target) = shared(inner)
                && let Some(l) = layout(inner)
            {
                if l.size.bytes() == 16
                    && matches!(target.kind(), ty::Dynamic(pred,..)
                    if pred.principal().is_some_and(|p|tcx.is_diagnostic_item(rustc_span::sym::Debug,p.def_id())))
                {
                    field.insert((0, 0), (0, Scalar::DynData(false)));
                    field.insert((0, 8), (16, Scalar::VTable));
                } else if l.size.bytes() == 8 {
                    let lane = zst(target, false)
                        .or_else(|| aggregate_borrow(inner))
                        .or_else(|| {
                            (opaque_object(target) && typed_record(target).is_none())
                                .then_some(Scalar::Opaque)
                        });
                    if let Some(
                        s @ (Scalar::Zst(_, false) | Scalar::Aggregate(_) | Scalar::Opaque),
                    ) = lane
                    {
                        field.insert((0, 0), (0, s));
                    }
                }
            } else if matches!(receiver.kind(), ty::Closure(..))
                && let Some(captures) = captures_of(receiver)
                && let [(0, capture)] = captures.as_slice()
                && let Some(raw) = shared(*capture)
                && let ty::RawPtr(t, Not) = *raw.kind()
                && layout(raw).is_some_and(|l| l.size.bytes() == 8)
            {
                field.insert((0, 0), (0, Scalar::Thin(thin_size(t).unwrap_or(0), false)));
            }
        }
        if shared(receiver).and_then(panic_info).is_some() {
            field.insert((0, 0), (0, Scalar::FormatRef));
            field.insert((0, 8), (16, Scalar::Opaque));
            field.insert((0, 16), (32, Scalar::Int(8, false)));
            field.insert((0, 17), (33, Scalar::Int(8, false)));
        }
    }
    data.formatter_call = formatter_call;
    if source_op.is_some_and(|op| op != anka_vcode_probe::SourceOp::IsSome)
        && source_target.is_none()
    {
        fail("missing Error source call")
    }
    data.boxed_width = boxed_width;
    data.wake_op = wake_op;
    data.source_op = source_op;
    data.part_op = part_abi(instance, incoming, explicit, &abi.ret).map(|v| v.0);
    // These core predicates immediately expose raw addresses for arithmetic.
    // Keep the incoming ABI protected and discard authority only inside
    // the predicate. In particular, abs_diff merges numbers across roots.
    if !id.is_local() && tcx.crate_name(id.krate).as_str() == "core" && !incoming {
        let raw = |a: &Arg<'tcx>, p| matches!(*a.layout.ty.kind(),ty::RawPtr(v,rustc_ast::Mutability::Not) if v==p);
        let method = tcx.opt_item_name(id);
        let name = method.as_ref().map_or("", |m| m.as_str());
        data.address_inputs = match explicit {
            [a, b]
                if inlined_addresses == 1
                    && b.layout.ty == tcx.types.usize
                    && ((name == "align_offset"
                        && tcx
                            .opt_item_name(tcx.parent(id))
                            .is_some_and(|n| n.as_str() == "ptr")
                        && raw(a, tcx.types.u8)
                        && abi.ret.layout.ty == tcx.types.usize)
                        || (name == "is_aligned_to"
                            && raw(a, tcx.types.unit)
                            && abi.ret.layout.ty == tcx.types.bool)) =>
            {
                1
            }
            [a, b, c, d]
                if inlined_addresses == 2
                    && name == "runtime"
                    && tcx
                        .opt_item_name(tcx.parent(id))
                        .is_some_and(|n| n.as_str() == "maybe_is_nonoverlapping")
                    && raw(a, tcx.types.unit)
                    && raw(b, tcx.types.unit)
                    && c.layout.ty == tcx.types.usize
                    && d.layout.ty == tcx.types.usize
                    && abi.ret.layout.ty == tcx.types.bool =>
            {
                2
            }
            _ => 0,
        };
    }
    data.pad_adapter = tcx.crate_name(id.krate).as_str() == "core"
        && explicit.first().is_some_and(|a| {
            let t = a.layout.ty;
            pad_capture(t)
                || pad_slot(t)
                || exclusive(t).is_some_and(pad)
                || option_of(t).and_then(exclusive).is_some_and(pad)
                || (explicit.len() == 3
                    && pad_slot(explicit[1].layout.ty)
                    && aggregate_ref(a) == Some(Scalar::Formatter))
        });
    data.part_constructor = slice_new && matches!(result, Returns::Iter(IterKind::Parts));
    // The helper takes a direct writer, unlike methods that first
    // load the writer pair from a Formatter.
    data.write_bytes = tcx.crate_name(id.krate).as_str() == "core"
        && tcx
            .opt_item_name(id)
            .is_some_and(|n| n.as_str() == "write_bytes")
        && tcx
            .opt_item_name(tcx.parent(id))
            .is_some_and(|n| n.as_str() == "write_formatted_parts")
        && matches!(
            params.as_slice(),
            [Some(Scalar::DynData(true)), Some(Scalar::VTable), None]
        );
    data.format_write = tcx.crate_name(instance.def_id().krate).as_str() == "core"
        && tcx
            .opt_item_name(instance.def_id())
            .is_some_and(|n| n.as_str() == "write")
        && tcx
            .opt_item_name(tcx.parent(instance.def_id()))
            .is_some_and(|n| n.as_str() == "fmt")
        && matches!(
            params.as_slice(),
            [
                Some(Scalar::DynData(true)),
                Some(Scalar::VTable),
                Some(Scalar::Template(false)),
                Some(Scalar::Tail)
            ]
        );
    // A null-niche Result at offset zero may carry a one-byte error.
    // Keep evidence for the active payload separate from the union layout.
    if let Some(arg) = explicit.first()
        && let ty::Ref(_, owner, rustc_ast::Mutability::Mut) = *arg.layout.ty.kind()
        && matches!(params.first(), Some(Some(Scalar::Closure(_, Some(true)))))
        && matches!(*owner.kind(),ty::Adt(d,_) if d.is_struct() && !d.repr().packed())
        && let Ok(root) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(owner))
    {
        let cx = FullyMonomorphizedLayoutCx(tcx);
        for i in 0..root.fields.count() {
            if root.fields.offset(i).bytes() != 0 {
                continue;
            }
            let l = root.field(&cx, i);
            let rustc_abi::Variants::Multiple {
                tag_encoding:
                    rustc_abi::TagEncoding::Niche {
                        niche_start: 0,
                        untagged_variant,
                        ..
                    },
                tag,
                tag_field,
                variants,
                ..
            } = &l.variants
            else {
                continue;
            };
            if !matches!(tag.primitive(), rustc_abi::Primitive::Pointer(_))
                || variants.len() != 2
                || l.fields.offset((*tag_field).into()).bytes() != 0
                || l.size.bytes() != 32
            {
                continue;
            }
            for (v, _) in variants.iter_enumerated() {
                if v == *untagged_variant {
                    continue;
                }
                let arm = l.for_variant(&cx, v);
                if arm.fields.count() == 1
                    && arm.fields.offset(0).bytes() == 8
                    && arm.field(&cx, 0).size.bytes() == 1
                {
                    data.null_byte_prefix = true;
                }
            }
        }
    }
    // A pointer-free enum at the start of a record may be assembled
    // from a padded struct before the final memcpy. Keep the actual
    // field end separate from both the struct and enum allocation sizes.
    if matches!(result, Returns::Record(..))
        && let ty::Adt(outer, args) = *abi.ret.layout.ty.kind()
        && outer.is_struct()
    {
        let env = ty::TypingEnv::fully_monomorphized();
        for (i, field) in outer.non_enum_variant().fields.iter_enumerated() {
            if abi.ret.layout.fields.offset(i.into()).bytes() != 0 {
                continue;
            }
            let t = field.ty(tcx, args);
            let ty::Adt(def, g) = *t.kind() else { continue };
            if !def.is_enum() || !plain(tcx, t, 32) {
                continue;
            }
            let Ok(l) = tcx.layout_of(env.as_query_input(t)) else {
                continue;
            };
            let rustc_abi::Variants::Multiple {
                tag,
                tag_field,
                tag_encoding: rustc_abi::TagEncoding::Direct,
                variants,
            } = &l.variants
            else {
                continue;
            };
            if !matches!(
                tag.primitive(),
                rustc_abi::Primitive::Int(rustc_abi::Integer::I64, _)
            ) || l.fields.offset((*tag_field).into()).bytes() != 0
                || l.size.bytes() > 4080
            {
                continue;
            }
            for (id, v) in def.variants().iter_enumerated() {
                if v.fields.len() != 1 || variants[id].fields.offset(0).bytes() != 8 {
                    continue;
                }
                let payload = v.fields.iter().next().unwrap().ty(tcx, g);
                let ty::Adt(p, sub) = *payload.kind() else {
                    continue;
                };
                if !p.is_struct() {
                    continue;
                }
                let Ok(pl) = tcx.layout_of(env.as_query_input(payload)) else {
                    continue;
                };
                let end = p.non_enum_variant().fields.iter_enumerated().try_fold(
                    0,
                    |end: u64, (j, f)| {
                        let item = tcx.layout_of(env.as_query_input(f.ty(tcx, sub))).ok()?;
                        Some(end.max(pl.fields.offset(j.into()).bytes() + item.size.bytes()))
                    },
                );
                if let Some(end) = end
                    && end % 8 != 0
                    && end.next_multiple_of(8) == pl.size.bytes()
                    && 8 + pl.size.bytes() <= l.size.bytes()
                {
                    let tag = def.discriminant_for_variant(tcx, id).val as u64;
                    data.enum_prefixes
                        .insert((l.size.bytes() as u32, tag), end as u32);
                }
            }
        }
    }
    if let Some(arg) = explicit.first()
        && let Some((t, _)) = pointer_helper(instance, arg)
    {
        data.atomic_pointer = Some(thin_size(t).unwrap_or(0));
    }
    if let Some(arg) = explicit.first()
        && let Some((_, Some(t))) = atomic_cell(arg.layout.ty)
    {
        data.atomic_pointer = Some(thin_size(t).unwrap_or(0));
    }
    if matches!(explicit.first().map(|p|*p.layout.ty.kind()), Some(ty::Ref(_, inner,_)) if word_arc(inner))
    {
        // ArcInner is repr(C). Expose only its first AtomicUsize.
        data.pointer_cells = 1;
        data.arc_strong = true;
    }
    // A direct pointer or a single capture can identify the pointee
    // layout for reads. This grants no write permission.
    let receiver_target = |a: &Arg<'tcx>| {
        if !matches!(a.mode, PassMode::Direct(_)) {
            return None;
        }
        let t = if matches!(a.layout.ty.kind(), ty::Closure(..)) {
            let captures = captures_of(a.layout.ty)?;
            let [(0, t)] = captures.as_slice() else {
                return None;
            };
            *t
        } else {
            a.layout.ty
        };
        match *t.kind() {
            ty::Ref(_, inner, m) => Some((inner, !m.is_mut(), true)),
            ty::RawPtr(inner, m) => Some((inner, !m.is_mut(), false)),
            _ => None,
        }
    };
    // Only a single thin pointer fits the compact cell ABI.
    let compact_cell = |t: ty::Ty<'tcx>| {
        (matches!(
            *t.kind(),
            ty::Ref(_, _, rustc_ast::Mutability::Not) | ty::RawPtr(..)
        ) || non_null(t).is_some())
            && tcx
                .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                .is_ok_and(|l| l.size.bytes() == 8)
    };
    let shared_layout = |t: ty::Ty<'tcx>| {
        if non_null(t).is_some()
            || word_arc(t)
            || !(matches!(*t.kind(),ty::Adt(d,_) if d.is_struct()&&!d.repr().packed())
                || matches!(t.kind(), ty::Tuple(..) | ty::Closure(..)))
        {
            return None;
        }
        let l = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
            .ok()?;
        let (size, fields) = record_map(l)?;
        Some(Scalar::Typed(intern_record(size, fields)))
    };
    // A single-field Box wrapper can supply the layout of the allocation,
    // including tags after the last field of its owner.
    if let [first, ..] = explicit
        && let ty::Ref(_, outer, m) = *first.layout.ty.kind()
        && let ty::Adt(def, g) = *outer.kind()
        && def.is_struct()
        && def.non_enum_variant().fields.len() == 1
        && let Some(field) = def.non_enum_variant().fields.iter().next()
        && let ty::Adt(b, bg) = *field.ty(tcx, g).kind()
        && tcx.is_lang_item(b.did(), rustc_hir::LangItem::OwnedBox)
        && let Some(layout) = shared_layout(bg.type_at(0))
    {
        data.boxed_owner = Some((layout, m.is_mut()));
    }
    // A by-value enum arm can consist entirely of numbers even though
    // the union of field maps includes tags at those same offsets.
    if let [first] = explicit
        && let ty::Ref(_, t, rustc_ast::Mutability::Not) = *first.layout.ty.kind()
        && let ty::Adt(def, g) = *t.kind()
        && def.is_enum()
        && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
        && let rustc_abi::Variants::Multiple {
            tag,
            tag_field,
            tag_encoding,
            variants,
        } = &l.variants
        && tag.size(&FullyMonomorphizedLayoutCx(tcx)).bytes() == 8
        && l.fields.offset((*tag_field).into()).bytes() == 0
        && l.size.bytes() <= 4080
    {
        for (id, v) in def.variants().iter_enumerated() {
            if v.fields.len() != 1 {
                continue;
            }
            let payload = v.fields.iter().next().unwrap().ty(tcx, g);
            if plain(tcx, payload, 32)
                && let Ok(p) =
                    tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(payload))
                && p.size.bytes() > 0
                && p.size.bytes() % 8 == 0
            {
                let value = match tag_encoding {
                    rustc_abi::TagEncoding::Direct => {
                        def.discriminant_for_variant(tcx, id).val as i64
                    }
                    rustc_abi::TagEncoding::Niche {
                        niche_variants,
                        niche_start,
                        ..
                    } if niche_variants.start() == &id && niche_variants.end() == &id => {
                        *niche_start as i64
                    }
                    _ => continue,
                };
                data.numeric_arms.push((
                    l.size.bytes() as u32,
                    variants[id].fields.offset(0).bytes() as u32,
                    p.size.bytes() as u32,
                    value,
                ));
            }
        }
    }
    // Resolve only real Rust references. The callee's expected layout
    // alone is insufficient evidence for the contents of a pointer.
    let referenced_layout = |t: ty::Ty<'tcx>| {
        if matches!(*t.kind(),ty::Adt(d,_) if d.is_enum())
            || matches!(t.kind(), ty::Array(..) | ty::Uint(..) | ty::Int(..))
        {
            let l = tcx
                .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                .ok()?;
            let (size, fields) = byte_result(l).or_else(|| checked_fields(l))?;
            return Some(Scalar::Typed(intern_record(size, fields)));
        }
        if let ty::Ref(_, e, _) = *t.kind()
            && (e.is_str() || matches!(e.kind(),ty::Slice(u) if *u==tcx.types.u8))
        {
            return Some(Scalar::SliceRef(1));
        }
        shared_layout(t)
    };
    // A reference to MaybeUninit<T> describes its storage, not a live T.
    // Retain this layout for call forwarding only, never for field loads.
    let storage_layout = |t: ty::Ty<'tcx>| {
        if matches!(*t.kind(),ty::Adt(d,_) if tcx.is_lang_item(d.did(), rustc_hir::LangItem::MaybeUninit))
        {
            let l = tcx
                .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                .ok()?;
            let (size, fields) = checked_fields(l)?;
            Some(Scalar::Typed(intern_record(size, fields)))
        } else {
            referenced_layout(t)
        }
    };
    let byte_descriptor = |t: ty::Ty<'tcx>| {
        if matches!(*t.kind(),ty::Adt(d,_) if d.is_struct()&&!d.repr().packed())
            && let Some(Scalar::Typed(id)) = typed_record(t)
            && layouts.borrow()[id as usize]
                .1
                .iter()
                .all(|(_, s)| matches!(s, Scalar::Int(..) | Scalar::RawSlice(1)))
        {
            Some(Scalar::Typed(id))
        } else {
            None
        }
    };
    // Direct indexing and Option<&T> must agree on T's leading Box<[U]>.
    fn leading_box_width<'tcx>(tcx: ty::TyCtxt<'tcx>, elem: ty::Ty<'tcx>) -> Option<u32> {
        let env = ty::TypingEnv::fully_monomorphized();
        if !matches!(*elem.kind(), ty::Adt(d, _) if d.is_struct() && !d.repr().packed())
            || !elem.is_freeze(tcx, env)
        {
            return None;
        }
        let item = tcx.layout_of(env.as_query_input(elem)).ok()?;
        let cx = FullyMonomorphizedLayoutCx(tcx);
        let idx = (0..item.fields.count()).find(|&i|
            item.fields.offset(i).bytes() == 0 && item.field(&cx, i).size.bytes() == 16)?;
        let ty::Adt(def, args) = *item.field(&cx, idx).ty.kind() else { return None };
        if !tcx.is_lang_item(def.did(), rustc_hir::LangItem::OwnedBox) {
            return None;
        }
        let ty::Slice(row) = *args.type_at(0).kind() else { return None };
        if !plain(tcx, row, 16) {
            return None;
        }
        let size = tcx.layout_of(env.as_query_input(row)).ok()?.size.bytes();
        (1..=1048576).contains(&size).then_some(size as u32)
    }
    // Intern by Rust type before descending, so recursive references
    // point back to the same node. Exhausting either budget loses evidence.
    type FieldPaths<'tcx> = std::collections::HashMap<
        (usize, ty::Ty<'tcx>),
        Vec<(u32, Vec<(u32, u8, i64, bool)>)>,
    >;
    fn describe<'tcx>(
        tcx: ty::TyCtxt<'tcx>,
        t: ty::Ty<'tcx>,
        data: &mut anka_vcode_probe::Data,
        seen: &mut std::collections::HashMap<ty::Ty<'tcx>, usize>,
        field_paths: &mut FieldPaths<'tcx>,
        resolve: &impl Fn(ty::Ty<'tcx>) -> Option<Scalar>,
        view: &impl Fn(ty::Ty<'tcx>) -> Option<Scalar>,
        depth: u32,
    ) -> Option<usize> {
        if let Some(&id) = seen.get(&t) {
            return Some(id);
        }
        if depth == 0 || seen.len() >= 128 {
            return None;
        }
        let id = data.descriptors.len();
        seen.insert(t, id);
        data.descriptors.push(Default::default());
        let aggregate = |ty: ty::Ty<'tcx>| {
            matches!(ty.kind(), ty::Closure(..) | ty::Tuple(..) | ty::Array(..))
                || matches!(*ty.kind(),ty::Adt(d,_) if d.is_struct()&&!d.repr().packed()&&!d.is_unsafe_cell())
        };
        if aggregate(t) {
            data.descriptors[id].view = view(t);
        }
        // Transparent byte DSTs preserve the shared slice contract only
        // when the wrapper cannot introduce interior mutability.
        let shared_bytes = |inner: ty::Ty<'tcx>| {
            slice_tail(tcx, inner).is_some_and(|v| {
                (v.is_str() || matches!(v.kind(), ty::Slice(u) if *u == tcx.types.u8))
                    && (inner == v || inner.is_freeze(tcx, ty::TypingEnv::fully_monomorphized()))
            })
        };
        let mut pending = vec![(t, 0u32, 0u32)];
        while let Some((ty, at, level)) = pending.pop() {
            if level == 24 {
                continue;
            }
            if let ty::Ref(_, inner, m) = *ty.kind() {
                if !m.is_mut() && shared_bytes(inner) {
                    data.descriptors[id].bytes.insert(at);
                } else if let Some(layout) = resolve(inner)
                    && let Some(child) = describe(tcx, inner, data, seen, field_paths, resolve, view, depth - 1)
                {
                    data.descriptors[id].refs.insert(at, (layout, child));
                    if level == 1 && m.is_mut() {
                        data.descriptors[id].direct_mut.insert(at);
                    }
                }
                continue;
            }
            // Only a shared, unpacked record with a boxed slice can
            // supply the element layout for an indexed shared read.
            if level == 1 && matches!(*t.kind(), ty::Adt(d, _) if d.is_struct() && !d.repr().packed())
                && let ty::Adt(def, args) = *ty.kind()
                && tcx.is_lang_item(def.did(), rustc_hir::LangItem::OwnedBox)
                && let ty::Slice(elem) = *args.type_at(0).kind()
                && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(ty))
                && l.size.bytes() == 16
                && let Some(width) = leading_box_width(tcx, elem)
                && let Some(layout) = resolve(elem)
            {
                data.descriptors[id].boxed_slices.insert(at, (layout, width));
            }
            // Only Option of an immutable byte view has this refinement.
            // A raw pointer/count pair with identical storage is insufficient.
            if let ty::Adt(def, args) = *ty.kind()
                && tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option)
                && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *args.type_at(0).kind()
                && (inner.is_str() || matches!(inner.kind(),ty::Slice(u) if *u==tcx.types.u8))
                && let Ok(l) =
                    tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(ty))
                && l.size.bytes() == 16
                && let rustc_abi::Variants::Multiple {
                    tag,
                    tag_field,
                    tag_encoding: rustc_abi::TagEncoding::Niche { niche_start: 0, .. },
                    ..
                } = &l.variants
                && matches!(tag.primitive(), rustc_abi::Primitive::Pointer(_))
                && l.fields.offset((*tag_field).into()).bytes() == 0
            {
                data.descriptors[id].optional_bytes.insert(at);
            }
            // A shared slice in an enum is valid only on the paths where
            // rustc places a live reference at exactly this offset.
            if matches!(*ty.kind(), ty::Adt(d, _) if d.is_enum())
                && let Ok(root) =
                    tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(ty))
                && root.is_sized()
                && root.size.bytes() <= 4080
            {
                let cx = FullyMonomorphizedLayoutCx(tcx);
                let mut paths = vec![(root, at, Vec::new(), 0)];
                // Bound work on large arrays and deep variant trees. Omitted
                // paths confer no authority.
                let mut budget = 256;
                while let Some((l, base, guards, depth)) = paths.pop() {
                    if budget == 0 {
                        break;
                    }
                    budget -= 1;
                    if depth >= 12 || l.size.bytes() < 16 {
                        continue;
                    }
                    // Retain the monomorphized type. Equal strides do not
                    // distinguish different elements in overlapping arms.
                    // Niche-encoded Option<Iter> already uses a counted
                    // cursor. Only a separate integer tag selects endpoints.
                    if !guards.is_empty()
                        && guards.iter().all(|&(_, width, _, equal)| width != 0 && equal)
                        && matches!(*l.ty.kind(), ty::Adt(d, _) if tcx.is_diagnostic_item(rustc_span::sym::SliceIter, d.did()))
                        && matches!(iter_type(tcx, l.ty), Some(Scalar::Iter(IterKind::Plain(_))))
                    {
                        field_paths.entry((id, l.ty)).or_default().push((base, guards));
                        continue;
                    }
                    if let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *l.ty.kind()
                        && l.size.bytes() == 16
                        && !guards.is_empty()
                        && shared_bytes(inner)
                    {
                        // Preserve the exact reference type across ABI erasure.
                        field_paths.entry((id, l.ty)).or_default().push((base, guards.clone()));
                        data.descriptors[id]
                            .variant_bytes
                            .entry(base)
                            .or_default()
                            .push(guards);
                        continue;
                    }
                    if let rustc_abi::Variants::Multiple {
                        tag,
                        tag_field,
                        variants,
                        tag_encoding,
                    } = &l.variants
                    {
                        let ty::Adt(def, _) = *l.ty.kind() else {
                            continue;
                        };
                        // Zero width denotes a null test on the protected pair.
                        let width = match tag.primitive() {
                            rustc_abi::Primitive::Int(i, _) => i.size().bytes() as u8,
                            rustc_abi::Primitive::Pointer(_)
                                if variants.len() == 2
                                    && matches!(
                                        tag_encoding,
                                        rustc_abi::TagEncoding::Niche { niche_start: 0, .. }
                                    ) =>
                            {
                                0
                            }
                            _ => continue,
                        };
                        if width > 8 || variants.len() > 32 {
                            continue;
                        }
                        let pos = base + l.fields.offset((*tag_field).into()).bytes() as u32;
                        for (v, _) in variants.iter_enumerated() {
                            let (value, equal) = match tag_encoding {
                                rustc_abi::TagEncoding::Direct => {
                                    (def.discriminant_for_variant(tcx, v).val, true)
                                }
                                rustc_abi::TagEncoding::Niche {
                                    untagged_variant,
                                    niche_start,
                                    niche_variants,
                                } if niche_variants.start() == niche_variants.end() => {
                                    (*niche_start, *untagged_variant != v)
                                }
                                rustc_abi::TagEncoding::Niche {
                                    niche_variants,
                                    niche_start,
                                    ..
                                } if niche_variants.contains(&v) => (
                                    niche_start.wrapping_add(
                                        (v.as_usize() - niche_variants.start().as_usize()) as u128,
                                    ),
                                    true,
                                ),
                                _ => continue,
                            };
                            let mut path = guards.clone();
                            path.push((
                                pos,
                                width,
                                (value & ((1u128 << (width * 8)) - 1)) as i64,
                                equal,
                            ));
                            paths.push((l.for_variant(&cx, v), base, path, depth + 1));
                        }
                    } else if aggregate(l.ty)
                        || matches!(*l.ty.kind(), ty::Adt(d, _) if d.is_enum())
                    {
                        for i in 0..l.fields.count().min(256) {
                            let child = l.field(&cx, i);
                            if child.size.bytes() < 16 {
                                continue;
                            }
                            paths.push((
                                child,
                                base + l.fields.offset(i).bytes() as u32,
                                guards.clone(),
                                depth + 1,
                            ));
                        }
                    }
                }
            }
            if !aggregate(ty) {
                continue;
            }
            let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(ty))
            else {
                continue;
            };
            if !l.is_sized() || !(1..=4080).contains(&l.size.bytes()) {
                continue;
            }
            for i in 0..l.fields.count() {
                let field = l.field(&FullyMonomorphizedLayoutCx(tcx), i);
                if field.size.bytes() != 0 {
                    pending.push((field.ty, at + l.fields.offset(i).bytes() as u32, level + 1));
                }
            }
        }
        Some(id)
    }
    if matches!(
        params.first(),
        Some(Some(
            Scalar::Closure(..) | Scalar::Typed(_) | Scalar::OwnedRecord(_)
        ))
    ) && let Some(a) = explicit.first()
    {
        match *a.layout.ty.kind() {
            ty::Ref(_, t, m) => {
                // A borrowed descriptor has a typed shared form even when
                // its exclusive ABI carries only opaque pointers and counts.
                if m.is_mut()
                    && matches!(params.first(), Some(Some(Scalar::Closure(_, Some(true)))))
                {
                    data.shared_descriptor = byte_descriptor(t);
                }
            }
            _ => {
                data.shared_descriptor = byte_descriptor(a.layout.ty);
            }
        }
    }
    let ordinary_receiver = data.atomic_pointer.is_none()
        && data.opaque_fields.is_empty()
        && !data.location_fields
        && data.pointer_cells == 0;
    // A by-value wrapper can transport one or two independent references.
    // Use rustc field offsets, never the order of the source declaration.
    let mut embedded = std::collections::BTreeMap::new();
    if ordinary_receiver {
        let cx = FullyMonomorphizedLayoutCx(tcx);
        for &(start, arg, _) in &input_plan {
            let l = arg.layout;
            let n = match arg.mode {
                PassMode::Direct(_) if l.size.bytes() == 8 => 1,
                PassMode::Pair(..) if l.size.bytes() == 16 => 2,
                _ => continue,
            };
            let mut pending = vec![(l, 0usize)];
            while let Some((field, off)) = pending.pop() {
                if field.size.bytes() == 0 {
                    continue;
                }
                if matches!(field.ty.kind(), ty::Tuple(..) | ty::Closure(..))
                    || matches!(*field.ty.kind(), ty::Adt(d, _) if d.is_struct()
                        && !d.repr().packed() && !d.is_unsafe_cell())
                {
                    for i in 0..field.fields.count() {
                        pending.push((
                            field.field(&cx, i),
                            off + field.fields.offset(i).bytes() as usize,
                        ));
                    }
                    continue;
                }
                if field.ty == l.ty || off % 8 != 0 || off / 8 >= n || field.size.bytes() != 8 {
                    continue;
                }
                let idx = start + off / 8;
                if let ty::Ref(_, inner, m) = *field.ty.kind()
                    && Scalar::clif_inputs(&params, 0).any(|(k, p)| {
                        k == idx && matches!(p, Some(Scalar::Opaque | Scalar::Thin(0, false)))
                    })
                    && let Some(layout) = referenced_layout(inner)
                {
                    data.borrowed_inputs.insert(idx, layout);
                    embedded.insert(idx, inner);
                    if m.is_mut() {
                        data.exclusive_inputs.insert(idx);
                    }
                }
            }
        }
    }
    // Keep a direct optional pointer nullable until a record call
    // actually consumes its payload.
    if ordinary_receiver {
        for &(idx, arg, lane) in &input_plan {
            if matches!(lane, Some(Scalar::Opaque))
                && let Some((inner, write)) = nullable_target(arg)
                && let Some(layout) = referenced_layout(inner)
            {
                data.guarded_record_inputs.insert(idx, (layout, write));
                if !write && byte_descriptor(inner).is_some() {
                    embedded.insert(idx, inner);
                }
            }
        }
    }
    // Keep specialized receiver encodings such as Location intact.
    for &(i, a, p) in &input_plan {
        if (matches!(p, Some(Scalar::Thin(0, false)))
            || (ordinary_receiver && matches!(p, Some(Scalar::Opaque))))
            && let Some((t, read, true)) = receiver_target(a)
            && let Some(layout) = referenced_layout(t)
        {
            data.borrowed_inputs.insert(i, layout);
            if !read {
                data.exclusive_inputs.insert(i);
            }
        }
    }
    if ordinary_receiver
        && !matches!(result, Returns::Opaque { .. } | Returns::NonNull { .. })
        && params.first() == Some(&Some(Scalar::Opaque))
        && let Some((t, ..)) = explicit.first().and_then(receiver_target)
    {
        data.shared_receiver = shared_layout(t);
        if data.shared_receiver.is_some() {
            data.shared_descriptor = byte_descriptor(t);
        }
    }
    let mut seen = std::collections::HashMap::new();
    let field_paths = std::cell::RefCell::new(std::collections::HashMap::new());
    let mut descriptor = |data: &mut anka_vcode_probe::Data, t| {
        describe(
            tcx,
            t,
            data,
            &mut seen,
            &mut field_paths.borrow_mut(),
            &referenced_layout,
            &|ty| environment(ty, Some(false)).or_else(|| typed_record(ty)),
            12,
        )
    };
    for (idx, inner) in embedded {
        if let Some(id) = descriptor(&mut data, inner) {
            data.input_descriptors.insert(idx, id);
        }
    }
    for &(idx, arg, param) in &input_plan {
        if matches!(arg.mode, PassMode::Pair(..)) {
            continue;
        }
        let t = match *arg.layout.ty.kind() {
            _ if matches!(param, Some(Scalar::Opaque | Scalar::Thin(0, false)))
                && data.borrowed_inputs.contains_key(&idx) =>
            {
                let Some((t, _, true)) = receiver_target(arg) else {
                    continue;
                };
                t
            }
            ty::Ref(_, t, _) => t,
            _ if matches!(
                param,
                Some(Scalar::Closure(..) | Scalar::Typed(_) | Scalar::OwnedRecord(_))
            ) =>
            {
                arg.layout.ty
            }
            _ => continue,
        };
        if let ty::Ref(_, _, _) = *arg.layout.ty.kind()
            && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
            && let Some(arm) = integer_arm(l).or_else(|| {
                if !matches!(*l.ty.kind(),ty::Adt(def,_) if def.is_struct() && !def.repr().packed())
                {
                    return None;
                }
                (0..l.fields.count()).find_map(|i| {
                    if l.fields.offset(i).bytes() != 0 {
                        return None;
                    }
                    integer_arm(l.field(&FullyMonomorphizedLayoutCx(tcx), i))
                })
            })
        {
            data.input_words.insert(idx, arm);
        } else if let ty::Ref(_, _, rustc_ast::Mutability::Not) = *arg.layout.ty.kind()
            && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
            && let ty::Adt(def, _) = *t.kind()
            && let rustc_abi::Variants::Multiple {
                tag,
                tag_encoding,
                tag_field,
                variants,
            } = &l.variants
            && let rustc_abi::Primitive::Int(width, _) = tag.primitive()
            && width.size().bytes() <= 8
            && l.fields.offset((*tag_field).into()).bytes() == 0
            && variants.len() > 2
            && variants.len() <= 64
        {
            let cx = FullyMonomorphizedLayoutCx(tcx);
            let mut pairs = variants.iter_enumerated().filter_map(|(v, _)| {
                let a = l.for_variant(&cx, v);
                if a.fields.count() != 1 || a.fields.offset(0).bytes() != 8 {
                    return None;
                }
                let field = a.field(&cx, 0);
                let inner = option_of(field.ty)?;
                if field.size.bytes() != 16 || !matches!(inner.kind(), ty::Adt(..)) {
                    return None;
                }
                let mut fields = vec![];
                slots(&cx, a, 0, 48, &mut fields)?;
                for f in &mut fields {
                    f.0 = f.0.checked_sub(8)?;
                }
                fields.sort_by_key(|f| f.0);
                if fields != [(0, Scalar::Int(64, false)), (8, Scalar::Int(64, false))] {
                    return None;
                }
                let value = match tag_encoding {
                    rustc_abi::TagEncoding::Direct => def.discriminant_for_variant(tcx, v).val,
                    rustc_abi::TagEncoding::Niche {
                        untagged_variant,
                        niche_start,
                        niche_variants,
                    } if *untagged_variant != v && niche_variants.contains(&v) => niche_start
                        .wrapping_add((v.as_usize() - niche_variants.start().as_usize()) as u128),
                    _ => return None,
                };
                Some((value & ((1u128 << (width.size().bytes() * 8)) - 1)) as i64)
            });
            if let Some(value) = pairs.next()
                && pairs.next().is_none()
            {
                data.input_words.insert(
                    idx,
                    anka_vcode_probe::Data::integer_arm(
                        16,
                        0,
                        width.size().bytes() as u32,
                        value,
                        true,
                    ),
                );
            }
        }
        if let Some(id) = descriptor(&mut data, t) {
            data.input_descriptors.insert(idx, id);
            // A nested shared borrow of an enum payload needs the exact
            // field type and the live tag, even for a single byte.
            if matches!(*arg.layout.ty.kind(), ty::Ref(_, _, rustc_ast::Mutability::Not))
                && let ty::Adt(def, _) = *t.kind()
                && def.is_enum() && !def.repr().packed()
                && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                && l.size.bytes() <= 4080
                && let rustc_abi::Variants::Multiple {
                    tag, tag_field, variants, tag_encoding: rustc_abi::TagEncoding::Direct,
                } = &l.variants
                && matches!(tag.primitive(), rustc_abi::Primitive::Int(rustc_abi::Integer::I8, false))
                && variants.len() <= 32
            {
                let cx = FullyMonomorphizedLayoutCx(tcx);
                let pos = l.fields.offset((*tag_field).into()).bytes() as u32;
                // Nested references retain width but lose signedness.
                // Exclude offsets shared with any other payload type.
                let mut limit = l.size.bytes();
                let mut bytes = Vec::new();
                for (v, _) in variants.iter_enumerated() {
                    let arm = l.for_variant(&cx, v);
                    if arm.fields.count() == 1 && arm.field(&cx, 0).ty == tcx.types.u8 {
                        let at = arm.fields.offset(0).bytes() as u32;
                        let tag = def.discriminant_for_variant(tcx, v).val as u8;
                        bytes.push((at, tag));
                    } else {
                        for i in 0..arm.fields.count() {
                            limit = limit.min(arm.fields.offset(i).bytes());
                        }
                    }
                }
                for (at, tag) in bytes {
                    if u64::from(at) < limit {
                        data.descriptors[id].variant_u8.entry(at).or_default()
                            .push(vec![(pos, 1, i64::from(tag), true)]);
                    }
                }
            }
            // A direct field of a shared struct has no variant guard.
            // Match its exact Rust type before transparent DST erasure.
            if idx == 0 && params.len() == 1
                && matches!(result, Returns::Slice(1, false, _))
                && matches!(*arg.layout.ty.kind(), ty::Ref(_, _, rustc_ast::Mutability::Not))
                && matches!(*t.kind(), ty::Adt(def, _) if def.is_struct() && !def.repr().packed())
                && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
            {
                for field in 0..l.fields.count() {
                    let at = l.fields.offset(field).bytes() as u32;
                    if data.descriptors[id].bytes.contains(&at)
                        && l.field(&FullyMonomorphizedLayoutCx(tcx), field).ty == abi.ret.layout.ty
                    {
                        data.shared_byte_returns.insert(at);
                    }
                }
            }
            // A typed slice already has its own transport. Recover only
            // erased pairs whose exact shared type matches the returned view.
            if idx == 0
                && let [Some(Scalar::OwnedRecord(layout))] = params.as_slice()
                && let Some((_, lanes)) = layouts.borrow().get(*layout as usize)
                && let Some(target) = (match result {
                    Returns::NullableView(false, 1) => option_of(abi.ret.layout.ty),
                    Returns::Slice(1, false, _) => Some(abi.ret.layout.ty),
                    _ => None,
                })
                && let Some(fields) = field_paths.borrow().get(&(id, target))
            {
                for (at, path) in fields {
                    if lanes.contains(&(*at, Scalar::Opaque))
                        && lanes.contains(&(*at + 8, Scalar::Int(64, false)))
                    {
                        data.projected_bytes.entry(*at).or_default().push(path.clone());
                    }
                }
            }
        }
    }
    if let [arg] = explicit
        && matches!(result, Returns::TaggedPointer)
        && let ty::Ref(_, opt, rustc_ast::Mutability::Not) = *arg.layout.ty.kind()
        && let Some(link) = option_of(opt)
        && non_null(link).is_some()
        && let Some(dst) = option_of(abi.ret.layout.ty)
        && matches!(*dst.kind(), ty::Ref(_, t, rustc_ast::Mutability::Not) if t == link)
        && tcx
            .opt_item_name(instance.def_id())
            .is_some_and(|n| n.as_str() == "as_ref")
        && tcx
            .inherent_impl_of_assoc(instance.def_id())
            .is_some_and(|imp| {
                tcx.type_of(imp).instantiate_identity().ty_adt_def() == opt.ty_adt_def()
            })
    {
        data.option_cell_ref = true;
    }
    // A node has a nullable parent at a layout-dependent offset. Only the
    // index field depends on this niche. Never expose the keys or values.
    let node_receiver = match explicit {
        [recv] => Some(recv.layout.ty),
        _ => None,
    };
    let parent_link = |t: ty::Ty<'tcx>| {
        let ty::Adt(def, _) = *t.kind() else {
            return None;
        };
        if !tcx
            .lang_items()
            .owned_box()
            .is_some_and(|b| b.krate == def.did().krate)
            || tcx.item_name(def.did()).as_str() != "LeafNode"
            || !def.is_struct()
            || def.repr().packed()
            || def.non_enum_variant().fields.len() != 5
        {
            return None;
        }
        let cx = FullyMonomorphizedLayoutCx(tcx);
        let l = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
            .ok()?;
        let parent = l.field(&cx, 0);
        let link = option_of(parent.ty)?;
        let internal = non_null(link)?;
        let idx = l.field(&cx, 1);
        let ty::Adt(cell, g) = *idx.ty.kind() else {
            return None;
        };
        if !tcx.is_lang_item(cell.did(), rustc_hir::LangItem::MaybeUninit)
            || g.type_at(0) != tcx.types.u16
            || l.field(&cx, 2).ty != tcx.types.u16
            || !l.is_sized()
            || parent.size.bytes() != 8
            || !matches!(
                parent.variants,
                rustc_abi::Variants::Multiple {
                    tag_encoding: rustc_abi::TagEncoding::Niche { niche_start: 0, .. },
                    ..
                }
            )
        {
            return None;
        }
        let ty::Adt(owner, _) = *internal.kind() else {
            return None;
        };
        if owner.did().krate != def.did().krate
            || tcx.item_name(owner.did()).as_str() != "InternalNode"
            || !owner.is_struct()
            || owner.non_enum_variant().fields.is_empty()
        {
            return None;
        }
        let outer = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(internal))
            .ok()?;
        if outer.field(&cx, 0).ty != t || outer.fields.offset(0).bytes() != 0 {
            return None;
        }
        // Only the parent is read. Large nodes need no frame temporary.
        // Reuse the storage map, including pointer positions shared by variants.
        let mut fields = vec![];
        slots(&cx, l, 0, 48, &mut fields)?;
        normalize_fields(&mut fields);
        let at = l.fields.offset(0).bytes() as u32;
        if !fields.contains(&(at, Scalar::Opaque)) {
            return None;
        }
        let preceding = fields
            .iter()
            .filter(|&&(pos, kind)| pos < at && kind == Scalar::Opaque)
            .count();
        // InternalNode has the same logical prefix, but its tags follow
        // the complete edge array. Height selects the actual allocation.
        let tag = |size: u64| {
            let off = anka_vcode_probe::Data::tag_offset(size.try_into().ok()?, preceding as u32)?;
            (off < 1 << 17).then_some(off as i32)
        };
        let tags = [tag(l.size.bytes())?, tag(outer.size.bytes())?];
        Some((link, (at as i32, tags), l.fields.offset(1).bytes() as u32))
    };
    if tcx
        .lang_items()
        .sized_trait()
        .is_some_and(|d| d.krate == id.krate)
        && let Some(name_op) = tcx.opt_item_name(id)
        && let Some(first) = explicit.first()
    {
        let method = name_op.as_str();
        let op = if method == "assume_init_ref"
            && explicit.len() == 1
            && let ty::Ref(_, cell, rustc_ast::Mutability::Not) = *first.layout.ty.kind()
            && let ty::Adt(d, g) = *cell.kind()
            && tcx.is_lang_item(d.did(), rustc_hir::LangItem::MaybeUninit)
            && matches!(*abi.ret.layout.ty.kind(),ty::Ref(_,inner,rustc_ast::Mutability::Not) if inner==g.type_at(0))
            && zst_ref(first).is_some()
        {
            Some(anka_vcode_probe::AllocOp::Project)
        } else if method == "assume_init"
            && explicit.len() == 1
            && let ty::Adt(d, g) = *first.layout.ty.kind()
            && tcx.is_lang_item(d.did(), rustc_hir::LangItem::MaybeUninit)
            && g.type_at(0).is_unit()
            && abi.ret.layout.ty.is_unit()
            && matches!(first.mode, PassMode::Ignore)
        {
            Some(anka_vcode_probe::AllocOp::EmptyUnit)
        } else if str_slot(first)
            && let ty::RawPtr(t, m) = *first.layout.ty.kind()
            && tcx
                .opt_item_name(tcx.parent(id))
                .is_some_and(|n| n.as_str() == "ptr")
            && ((method == "read" && !m.is_mut() && explicit.len() == 1 && abi.ret.layout.ty == t)
                || (method == "write"
                    && m.is_mut()
                    && explicit.len() == 2
                    && explicit[1].layout.ty == t
                    && abi.ret.layout.ty.is_unit()))
        {
            Some(anka_vcode_probe::AllocOp::StringSlot(m.is_mut()))
        } else {
            None
        };
        if let Some(op) = op {
            return op
                .emit(
                    &name,
                    &params,
                    &result,
                    incoming,
                    std::env::var("ANKA_TC144").as_deref() == Ok("1"),
                )
                .unwrap_or_else(|e| fail(&e));
        }
    }
    // Handle::kv_mut returns two aliases into the same live node. Resolve
    // the prefix and both arrays from their concrete Rust layouts.
    let kv_layout = |item: ty::Instance<'tcx>, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        let id = item.def_id();
        let [a] = args else { return None };
        let method = tcx.opt_item_name(id)?;
        let dying = matches!(method.as_str(), "drop_key_val" | "into_key_val");
        let handle = if dying {
            a.layout.ty
        } else if method.as_str() == "kv_mut"
            && let ty::Ref(_, t, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
        {
            t
        } else {
            return None;
        };
        let ty::Adt(def, _) = *handle.kind() else {
            return None;
        };
        if tcx.lang_items().owned_box()?.krate != id.krate
            || def.did().krate != id.krate
            || !def.is_struct()
            || tcx.item_name(def.did()).as_str() != "Handle"
            || tcx
                .type_of(tcx.inherent_impl_of_assoc(id)?)
                .instantiate_identity()
                .ty_adt_def()
                != Some(def)
            || (!dying
                && (!matches!(a.mode, PassMode::Direct(_))
                    || !matches!(ret.mode, PassMode::Pair(..))
                    || !matches!(ret.layout.ty.kind(),ty::Tuple(ts) if ts.len()==2)))
        {
            return None;
        }
        let cx = FullyMonomorphizedLayoutCx(tcx);
        let layout = |t| {
            tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                .ok()
        };
        let h = layout(handle)?;
        let node = h.field(&cx, 0);
        if h.size.bytes() != 24
            || h.fields.offset(0).bytes() != 0
            || h.fields.offset(1).bytes() != 16
            || h.field(&cx, 1).ty != tcx.types.usize
            || node.size.bytes() != 16
            || node.fields.offset(0).bytes() != 8
            || node.fields.offset(1).bytes() != 0
            || node.field(&cx, 0).ty != tcx.types.usize
        {
            return None;
        }
        let leaf = non_null(node.field(&cx, 1).ty)?;
        let (link, _, _) = parent_link(leaf)?;
        let l = layout(leaf)?;
        let outer = layout(non_null(link)?)?;
        let mut fields = Vec::new();
        slots(&cx, l, 0, 48, &mut fields)?;
        normalize_fields(&mut fields);
        let mut count = None;
        let mut elements = [leaf; 2];
        let mut arrays = [(0u32, 0u32, [0u32; 2]); 2];
        for (i, info) in arrays.iter_mut().enumerate() {
            let array = l.field(&cx, 3 + i);
            let ty::Array(elem, n) = *array.ty.kind() else {
                return None;
            };
            let ty::Adt(wrapper, g) = *elem.kind() else {
                return None;
            };
            let n = u32::try_from(n.try_to_target_usize(tcx)?).ok()?;
            let width = u32::try_from(layout(elem)?.size.bytes()).ok()?;
            if !tcx.is_lang_item(wrapper.did(), rustc_hir::LangItem::MaybeUninit)
                || (!dying
                    && (!matches!(*ret.layout.field(&cx,i).ty.kind(),ty::Ref(_,t,rustc_ast::Mutability::Mut) if t==g.type_at(0))
                        || ret.layout.fields.offset(i).bytes() != i as u64 * 8))
                || count.replace(n).is_some_and(|m| m != n)
                || n == 0
                || width == 0
                || l.size.bytes() >= 1 << 17
            {
                return None;
            }
            let off = l.fields.offset(3 + i).bytes() as u32;
            let before = fields
                .iter()
                .filter(|&&(at, k)| at < off && k == Scalar::Opaque)
                .count() as u32;
            let tag = |size| anka_vcode_probe::Data::tag_offset(size, before);
            elements[i] = elem;
            *info = (
                off,
                width,
                [tag(l.size.bytes() as u32)?, tag(outer.size.bytes() as u32)?],
            );
        }
        Some((
            l.fields.offset(2).bytes() as u32,
            count?,
            arrays,
            elements,
            dying,
        ))
    };
    // A NodeRef borrows either a leaf or the prefix of an internal node.
    // The parent tag follows the entire allocation in either case.
    if let [first, ..] = explicit
        && let ty::Ref(_, t, rustc_ast::Mutability::Mut) = *first.layout.ty.kind()
        && matches!(t.kind(), ty::Closure(..))
        && let Some(fields) = captures_of(t)
    {
        for (at, ty) in fields {
            if let ty::Ref(_, target, rustc_ast::Mutability::Not) = *ty.kind() {
                if target == tcx.types.bool {
                    data.capture_refs.insert(
                        at as u32,
                        Scalar::Ref {
                            bits: 8,
                            mutable: false,
                        },
                    );
                } else if target.is_raw_ptr()
                    && tcx
                        .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(target))
                        .is_ok_and(|l| l.size.bytes() == 8)
                {
                    data.capture_refs.insert(at as u32, Scalar::Opaque);
                }
            }
            if let ty::Ref(_, target, rustc_ast::Mutability::Mut) = *ty.kind() {
                if target == tcx.types.bool {
                    data.capture_refs.insert(
                        at as u32,
                        Scalar::Ref {
                            bits: 8,
                            mutable: true,
                        },
                    );
                } else if let Some(kind) = iter_type(tcx, target) {
                    data.capture_refs.insert(at as u32, kind);
                } else if matches!(*target.kind(),ty::Adt(v,_) if tcx.is_diagnostic_item(rustc_span::sym::Vec,v.did()))
                    && let Some(layout) = shared_layout(target)
                {
                    data.capture_refs.insert(at as u32, layout);
                }
            }
        }
    }
    // Only rustc's actual None encoding can discharge an uninitialized tail.
    let none_word = |l: rustc_middle::ty::layout::TyAndLayout<'tcx>| -> Option<i64> {
        option_of(l.ty)?;
        if let rustc_abi::Variants::Multiple {
            tag,
            tag_encoding: rustc_abi::TagEncoding::Direct,
            tag_field,
            ..
        } = &l.variants
            && l.size.bytes() == 24
            && tag.size(&FullyMonomorphizedLayoutCx(tcx)).bytes() == 8
            && l.fields.offset((*tag_field).into()).bytes() == 0
        {
            return Some(0);
        }
        let rustc_abi::Variants::Multiple {
            tag,
            tag_encoding:
                rustc_abi::TagEncoding::Niche {
                    niche_start,
                    untagged_variant,
                    niche_variants,
                },
            tag_field,
            ..
        } = &l.variants
        else {
            return None;
        };
        if l.size.bytes() != 24
            || l.fields.offset((*tag_field).into()).bytes() != 0
            || tag.size(&FullyMonomorphizedLayoutCx(tcx)).bytes() != 8
            || untagged_variant.as_usize() != 1
            || niche_variants.start().as_usize() != 0
            || niche_variants.end().as_usize() != 0
        {
            return None;
        }
        Some(*niche_start as i64)
    };
    if matches!(result, Returns::Record(..))
        && matches!(*abi.ret.layout.ty.kind(),ty::Adt(def,_) if def.is_struct())
    {
        let l = abi.ret.layout;
        for i in 0..l.fields.count() {
            if let Some(value) = none_word(l.field(&FullyMonomorphizedLayoutCx(tcx), i)) {
                data.none_outputs
                    .insert(l.fields.offset(i).bytes() as u32, value);
            }
        }
    }
    // A nested format argument borrows a real Rust reference. Keep the
    // referent width from the monomorphized MIR rather than guessing from i64.
    for local in mir.local_decls.iter() {
        if !matches!(local.ty.kind(), ty::Ref(..)) {
            continue;
        }
        let t = instance.instantiate_mir_and_normalize_erasing_regions(
            tcx,
            ty::TypingEnv::fully_monomorphized(),
            ty::EarlyBinder::bind(local.ty),
        );
        if let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *t.kind()
            && let Some(Scalar::Ref {
                bits,
                mutable: false,
            }) = scalar_ref(inner)
        {
            data.nested_refs.insert(bits);
        }
    }
    let update_parent = || {
        let id = instance.def_id();
        let (recv, parent) = match (tcx.opt_item_name(id)?.as_str(), explicit) {
            ("set_parent_link", [recv, parent, index]) if index.layout.ty == tcx.types.usize => {
                (recv, Some(parent.layout.ty))
            }
            ("clear_parent_link", [recv]) => (recv, None),
            _ => return None,
        };
        if tcx.lang_items().owned_box()?.krate != id.krate || !abi.ret.layout.ty.is_unit() {
            return None;
        }
        let ty::Ref(_, node, rustc_ast::Mutability::Mut) = *recv.layout.ty.kind() else {
            return None;
        };
        let def = node.ty_adt_def()?;
        if def.did().krate != id.krate
            || tcx.item_name(def.did()).as_str() != "NodeRef"
            || tcx
                .type_of(tcx.inherent_impl_of_assoc(id)?)
                .instantiate_identity()
                .ty_adt_def()
                != Some(def)
        {
            return None;
        }
        let cx = FullyMonomorphizedLayoutCx(tcx);
        let l = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(node))
            .ok()?;
        if l.size.bytes() != 16
            || l.fields.offset(0).bytes() != 8
            || l.fields.offset(1).bytes() != 0
            || l.field(&cx, 0).ty != tcx.types.usize
        {
            return None;
        }
        let (expected, (_, tags), at) = parent_link(non_null(l.field(&cx, 1).ty)?)?;
        match parent {
            Some(ty) if ty == expected => Some(anka_vcode_probe::AllocOp::SetParent { tags, at }),
            None => Some(anka_vcode_probe::AllocOp::ClearParent { tags }),
            _ => None,
        }
    };
    let ensure_init = || {
        let [arg] = explicit else { return None };
        let ty::Ref(_, cursor, rustc_ast::Mutability::Mut) = *arg.layout.ty.kind() else {
            return None;
        };
        let def = cursor.ty_adt_def()?;
        if tcx.opt_item_name(id)?.as_str() != "ensure_init"
            || tcx.crate_name(id.krate).as_str() != "core"
            || def.did().krate != id.krate
            || tcx.item_name(def.did()).as_str() != "BorrowedCursor"
            || tcx
                .type_of(tcx.inherent_impl_of_assoc(id)?)
                .instantiate_identity()
                .ty_adt_def()
                != Some(def)
            || abi.ret.layout.ty != arg.layout.ty
        {
            return None;
        }
        let env = ty::TypingEnv::fully_monomorphized();
        let cx = FullyMonomorphizedLayoutCx(tcx);
        let c = tcx.layout_of(env.as_query_input(cursor)).ok()?;
        if c.fields.count() != 1 || c.fields.offset(0).bytes() != 0 || c.size.bytes() != 8 {
            return None;
        }
        let ty::Ref(_, buf, rustc_ast::Mutability::Mut) = *c.field(&cx, 0).ty.kind() else {
            return None;
        };
        let b = tcx.layout_of(env.as_query_input(buf)).ok()?;
        if b.size.bytes() != 32
            || b.fields.count() != 3
            || b.fields.offset(0).bytes() != 0
            || b.fields.offset(1).bytes() != 16
            || b.fields.offset(2).bytes() != 24
            || b.field(&cx, 1).ty != tcx.types.usize
            || b.field(&cx, 2).ty != tcx.types.usize
        {
            return None;
        }
        let ty::Ref(_, s, rustc_ast::Mutability::Mut) = *b.field(&cx, 0).ty.kind() else {
            return None;
        };
        let ty::Slice(t) = *s.kind() else { return None };
        matches!(*t.kind(),ty::Adt(d,g) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::MaybeUninit) && g.type_at(0)==tcx.types.u8).then_some(anka_vcode_probe::AllocOp::EnsureInit)
    };
    let cow_char = || {
        let [arg] = explicit else { return None };
        let ty::Ref(_, t, rustc_ast::Mutability::Not) = *arg.layout.ty.kind() else {
            return None;
        };
        let ty::Adt(def, g) = *t.kind() else {
            return None;
        };
        if tcx.lang_items().owned_box()?.krate != id.krate
            || def.did().krate != id.krate
            || tcx.item_name(def.did()).as_str() != "Cow"
            || g.type_at(1) != tcx.types.char
            || tcx.opt_item_name(id)?.as_str() != "deref"
            || !matches!(*abi.ret.layout.ty.kind(),ty::Ref(_,v,rustc_ast::Mutability::Not) if v==tcx.types.char)
        {
            return None;
        }
        let l = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
            .ok()?;
        let (size, fields) = checked_fields(l)?;
        (size == 16
            && fields
                == [
                    (0, Scalar::Int(32, false)),
                    (4, Scalar::Int(32, false)),
                    (8, Scalar::Opaque),
                ])
        .then_some(anka_vcode_probe::AllocOp::CowChar)
    };
    if !incoming && let Some(op) = update_parent().or_else(cow_char).or_else(ensure_init) {
        return op
            .emit(
                &name,
                &params,
                &result,
                false,
                std::env::var("ANKA_TC144").as_deref() == Ok("1"),
            )
            .unwrap_or_else(|e| fail(&e));
    }
    let kv_owner = kv_layout(instance, explicit, &abi.ret);
    if !incoming && let Some((len, count, arrays, _, false)) = kv_owner {
        return anka_vcode_probe::AllocOp::KeyValue { len, count, arrays }
            .emit(
                &name,
                &params,
                &result,
                false,
                std::env::var("ANKA_TC144").as_deref() == Ok("1"),
            )
            .unwrap_or_else(|e| fail(&e));
    }
    let node_init = |item: ty::Instance<'tcx>, args: &[Arg<'tcx>]| {
        let [receiver] = args else { return None };
        let ty::RawPtr(node, rustc_ast::Mutability::Mut) = *receiver.layout.ty.kind() else {
            return None;
        };
        let id = item.def_id();
        if tcx.opt_item_name(id)?.as_str() != "init"
            || tcx
                .type_of(tcx.inherent_impl_of_assoc(id)?)
                .instantiate_identity()
                .ty_adt_def()
                != node.ty_adt_def()
            || id.krate != node.ty_adt_def()?.did().krate
        {
            return None;
        }
        let (link, (at, tags), _) = parent_link(node)?;
        let l = tcx
            .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(node))
            .ok()?;
        let field = l.field(&FullyMonomorphizedLayoutCx(tcx), 0).ty;
        Some((
            node,
            non_null(link)?,
            field,
            tags,
            [at, l.fields.offset(2).bytes() as i32],
        ))
    };
    let initializer = node_init(instance, explicit);
    data.node_init_fields = initializer.map(|x| x.4);
    // The compact destination of core::ptr::write is a protected cell,
    // not a byte address. Require the exact recursive parent type.
    if let [dst, value] = explicit
        && let ty::RawPtr(t, rustc_ast::Mutability::Mut) = *dst.layout.ty.kind()
        && value.layout.ty == t
        && value.layout.size.bytes() == 8
        && let Some(link) = option_of(t)
        && let Some(owner) = non_null(link)
        && let ty::Adt(def, _) = *owner.kind()
        && def.is_struct()
        && !def.non_enum_variant().fields.is_empty()
        && tcx
            .lang_items()
            .owned_box()
            .is_some_and(|b| b.krate == def.did().krate)
        && tcx.item_name(def.did()).as_str() == "InternalNode"
        && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(owner))
        && parent_link(l.field(&FullyMonomorphizedLayoutCx(tcx), 0).ty).is_some_and(|p| p.0 == link)
        && tcx
            .lang_items()
            .sized_trait()
            .is_some_and(|core| core.krate == instance.def_id().krate)
        && tcx
            .opt_item_name(instance.def_id())
            .is_some_and(|n| n.as_str() == "write")
        && tcx.inherent_impl_of_assoc(instance.def_id()).is_none()
        && matches!(
            params.as_slice(),
            [Some(Scalar::Opaque), Some(Scalar::Opaque)]
        )
    {
        data.parent_store = true;
    }
    if ordinary_receiver
        && let [env, parent] = explicit
        && let ty::Closure(def, _) = *env.layout.ty.kind()
        && def == instance.def_id()
        && tcx
            .lang_items()
            .owned_box()
            .is_some_and(|b| def.krate == b.krate)
        && tcx
            .opt_item_name(tcx.parent(def))
            .is_some_and(|n| n.as_str() == "ascend")
        && let ty::Ref(_, link, rustc_ast::Mutability::Not) = *parent.layout.ty.kind()
        && let Some(captures) = captures_of(env.layout.ty)
        && let [(0, height), (8, capture)] = captures.as_slice()
        && matches!(*height.kind(), ty::Ref(_, t, rustc_ast::Mutability::Not) if t == tcx.types.usize)
        && let ty::Ref(_, raw, rustc_ast::Mutability::Not) = *capture.kind()
        && let ty::RawPtr(node, rustc_ast::Mutability::Not) = *raw.kind()
        && let Some((expected, (_, tag), at)) = parent_link(node)
        && link == expected
        && matches!(
            params.as_slice(),
            [_, Some(Scalar::Opaque), Some(Scalar::Opaque)]
        )
    {
        data.shared_slots.insert(1);
        data.parent_index = Some((tag, at));
    }
    // Match compact argument storage only where the entry lane is unambiguous.
    if ordinary_receiver && !matches!(result, Returns::Opaque { .. } | Returns::NonNull { .. }) {
        for &(idx, arg, param) in &input_plan {
            let Some((target, read, true)) = receiver_target(arg) else {
                continue;
            };
            // The compact cell for &mut &mut T also holds one tagged pair.
            // Loading it exposes only a shared view of the inner record.
            let compact = if read {
                // A closure borrowing an &mut record through a shared
                // capture may read its fields via the compact tag cell.
                // The inner descriptor is bound as a shared input only.
                compact_cell(target)
                    || (matches!(arg.layout.ty.kind(), ty::Closure(..))
                        && matches!(*target.kind(), ty::Ref(_, inner, rustc_ast::Mutability::Mut)
                            if shared_layout(inner).is_some()))
            } else {
                matches!(*target.kind(), ty::Ref(_, inner, rustc_ast::Mutability::Mut)
                    if referenced_layout(inner).is_some())
            };
            if param != Some(Scalar::Opaque) || !compact {
                continue;
            }
            if !data.input_descriptors.contains_key(&idx)
                && let Some(id) = descriptor(&mut data, target)
            {
                data.input_descriptors.insert(idx, id);
            }
            data.shared_slots.insert(idx);
        }
    }
    // Only an empty variant can use the first pointer's zero niche.
    // For two pointers this also proves that the second tag is inactive.
    data.null_first_pointer = (matches!(result, Returns::TaggedPointer | Returns::TaggedPair)
        || matches!(&result, Returns::Scalars(v) if matches!(v.as_slice(), [Scalar::Opaque, Scalar::Int(64, _)])))
        && matches!(&abi.ret.layout.variants, rustc_abi::Variants::Multiple {
            tag_field,
            tag_encoding: rustc_abi::TagEncoding::Niche { niche_start: 0, untagged_variant, .. },
            variants, ..
        } if variants.len() == 2
            && variants.iter_enumerated().all(|(i, l)| i == *untagged_variant || l.size.bytes() == 0)
            && abi.ret.layout.fields.offset((*tag_field).into()).bytes() == 0);
    // A one-word wrapper can carry the original NonNull unchanged.
    // Require an exact field type and offset, ignoring only ZSTs.
    if matches!(result, Returns::TaggedPointer)
        && let Some(source) = explicit.first()
        && matches!(source.mode, PassMode::Direct(_))
        && non_null(source.layout.ty).is_some()
        && source.layout.size.bytes() == 8
        && matches!(abi.ret.mode, PassMode::Direct(_))
        && abi.ret.layout.size.bytes() == 8
        && let ty::Adt(def, _) = *abi.ret.layout.ty.kind()
        && def.is_struct()
        && !def.repr().packed()
    {
        let l = abi.ret.layout;
        let mut fields = (0..l.fields.count()).filter_map(|i| {
            let f = l.field(&FullyMonomorphizedLayoutCx(tcx), i);
            (f.size.bytes() != 0).then_some((l.fields.offset(i).bytes(), f.ty))
        });
        data.wrapped_nonnull =
            fields.next() == Some((0, source.layout.ty)) && fields.next().is_none();
    }
    data.nonnull_return =
        matches!(result, Returns::TaggedPointer) && non_null(abi.ret.layout.ty).is_some();
    // Core initializes the cell and reborrows that same storage as &mut NonNull<T>.
    // Check both sides of the call against the identical monomorphization.
    let cell_write = |item: ty::Instance<'tcx>, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        let [receiver, value] = args else { return None };
        let ty::Ref(_, cell, rustc_ast::Mutability::Mut) = *receiver.layout.ty.kind() else {
            return None;
        };
        let ty::Adt(d, g) = *cell.kind() else {
            return None;
        };
        (tcx.lang_items().sized_trait().is_some_and(|tr| tr.krate == item.def_id().krate)
            && tcx.opt_item_name(item.def_id()).is_some_and(|n| n.as_str() == "write")
            && tcx.is_lang_item(d.did(), rustc_hir::LangItem::MaybeUninit)
            && tcx.inherent_impl_of_assoc(item.def_id()).is_some_and(|imp| tcx.type_of(imp).instantiate_identity().ty_adt_def() == Some(d))
            && g.type_at(0) == value.layout.ty
            && matches!(*ret.layout.ty.kind(), ty::Ref(_, inner, rustc_ast::Mutability::Mut) if inner == value.layout.ty))
            .then_some(cell)
    };
    let pointer_write = |item, args: &[Arg<'tcx>], ret: &Arg<'tcx>| {
        let cell = cell_write(item, args, ret)?;
        (non_null(args[1].layout.ty).is_some() && args[1].layout.size.bytes() == 8).then_some(cell)
    };
    // A shared reference can be returned as a raw const pointer to the
    // same T. Do not infer this from layout equality or a temporary.
    if matches!(result, Returns::TaggedPointer)
        && let ty::RawPtr(t, rustc_ast::Mutability::Not) = *abi.ret.layout.ty.kind()
    {
        for &(index, arg, lane) in &input_plan {
            if matches!(*arg.layout.ty.kind(), ty::Ref(_, u, rustc_ast::Mutability::Not) if t == u)
                && matches!(lane, Some(Scalar::Typed(_)))
                && matches!(arg.mode, PassMode::Direct(_))
            {
                data.raw_aliases.insert(index);
            }
        }
    }
    // Returning a receiver also requires the same SSA home.
    data.return_receiver = matches!(result, Returns::TaggedPointer)
        && matches!(*abi.ret.layout.ty.kind(), ty::Ref(..))
        && explicit
            .first()
            .is_some_and(|a| a.layout.ty == abi.ret.layout.ty);
    if matches!(result, Returns::TaggedPointer | Returns::Thin(0)) {
        let target = match *abi.ret.layout.ty.kind() {
            ty::Ref(_, t, m) => Some((t, m.is_mut())),
            _ => nullable_target(&abi.ret),
        };
        if let Some((t, write)) = target
            && let Some(layout) = referenced_layout(t)
        {
            // as_mut reborrows the active payload in its existing
            // niche storage. Keep the enclosing slot's field encoding.
            let layout=if write && explicit.first().is_some_and(|a|matches!(*a.layout.ty.kind(),ty::Ref(_,u,rustc_ast::Mutability::Mut) if option_of(u)==Some(t)))
                && matches!(iter_type(tcx,t),Some(Scalar::Iter(_)))
                && let Ok(l)=tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                && let Some((n,f))=checked_fields(l){Scalar::Typed(intern_record(n,f))}else{layout};
            data.record_borrow = Some((layout, write));
        } else if let Some(cell) = pointer_write(instance, explicit, &abi.ret) {
            data.record_borrow = storage_layout(cell).map(|layout| (layout, true));
        }
    }
    data.take_box = take_box;
    if let Some((t, closure, bytes, optional)) = local_key {
        // In the pinned body as_ref, ok_or(AccessError) and Try::branch
        // transport the same nullable reference. AccessError is an empty
        // value. Require the reference niche in all three results.
        let mut helpers = [None; 3];
        let mut callback = None;
        let shared =
            |p: ty::Ty<'tcx>| matches!(*p.kind(),ty::Ref(_, u,rustc_ast::Mutability::Not) if u==t);
        for (item, lanes, _, hidden) in &targets {
            let Some(cranelift_module::FuncOrDataId::Func(id)) =
                declarations.get_name(tcx.symbol_name(*item).name)
            else {
                continue;
            };
            let sig = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(*item, ty::List::empty());
            if !hidden
                && let [env, value] = &sig.args[..]
                && env.layout.ty == closure
                && shared(value.layout.ty)
                && matches!(
                    lanes.last(),
                    Some(Some(
                        Scalar::Opaque | Scalar::Aggregate(_) | Scalar::Thin(..)
                    ))
                )
            {
                callback = Some(id.as_u32());
                continue;
            }
            let did = item.def_id();
            if *hidden
                || !tcx
                    .lang_items()
                    .sized_trait()
                    .is_some_and(|tr| tr.krate == did.krate)
                || !matches!(sig.ret.mode, PassMode::Direct(_))
                || sig.ret.layout.size.bytes() != 8
                || !matches!(
                    &sig.ret.layout.variants,
                    rustc_abi::Variants::Multiple {
                        tag_encoding: rustc_abi::TagEncoding::Niche { niche_start: 0, .. },
                        ..
                    }
                )
            {
                continue;
            }
            let Some(name) = tcx.opt_item_name(did) else {
                continue;
            };
            let step = match (name.as_str(), &sig.args[..]) {
                ("as_ref", [p])
                    if matches!(*p.layout.ty.kind(),ty::RawPtr(u,rustc_ast::Mutability::Not) if u==t)
                        && option_of(sig.ret.layout.ty).is_some_and(shared) =>
                {
                    0
                }
                ("ok_or", [p, e])
                    if option_of(p.layout.ty).is_some_and(shared)
                        && e.layout.is_zst()
                        && matches!(e.mode, PassMode::Ignore)
                        && matches!(*sig.ret.layout.ty.kind(),ty::Adt(d,g) if tcx.is_diagnostic_item(rustc_span::sym::Result,d.did()) && shared(g.type_at(0)) && g.type_at(1)==e.layout.ty) =>
                {
                    1
                }
                ("branch", [p])
                    if matches!(*p.layout.ty.kind(),ty::Adt(d,g) if tcx.is_diagnostic_item(rustc_span::sym::Result,d.did()) && shared(g.type_at(0)))
                        && matches!(*sig.ret.layout.ty.kind(),ty::Adt(d,g) if tcx.is_diagnostic_item(rustc_span::sym::ControlFlow,d.did()) && shared(g.type_at(1))) =>
                {
                    2
                }
                _ => continue,
            };
            helpers[step] = Some(id.as_u32());
        }
        let ([Some(a), Some(b), Some(c)], Some(callback)) = (helpers, callback) else {
            fail("unsupported LocalKey conversion or callback")
        };
        data.local_key = Some(anka_vcode_probe::LocalKeyCall {
            optional,
            bytes,
            helpers: [a, b, c],
            callback,
        });
    }
    data.search_dispatch = search_dispatch;
    data.byte_distance = byte_distance(instance, explicit, &abi.ret);
    if params.as_slice() == [Some(Scalar::Opaque); 2]
        && let [left, right] = explicit
        && left.layout.ty == right.layout.ty
        && let ty::RawPtr(t, rustc_ast::Mutability::Not) = *left.layout.ty.kind()
        && abi.ret.layout.ty == tcx.types.usize
        && tcx.lang_items().sized_trait().is_some_and(|core| core.krate == id.krate)
        && tcx.opt_item_name(id).is_some_and(|n| n.as_str() == "offset_from_unsigned")
        && let Some(owner) = tcx.inherent_impl_of_assoc(id)
        && matches!(tcx.type_of(owner).instantiate_identity().kind(), ty::RawPtr(..))
    {
        // Subtraction needs the Rust element stride, never the size of
        // the physical tag table. A checked enum layout proves the stride
        // without admitting its overlapping fields as a shared record.
        data.record_distance = if matches!(t.kind(), ty::Adt(def, _) if def.is_enum()) {
            tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                .ok()
                .and_then(checked_fields)
                .map(|(size, _)| size)
        } else if let Some(Scalar::Typed(layout)) = shared_layout(t) {
            Some(layouts.borrow()[layout as usize].0)
        } else {
            None
        };
    }
    data.search_endpoints = tcx.crate_name(id.krate).as_str() == "memchr"
        && tcx.opt_item_name(id).is_some_and(|name| matches!(name.as_str(),
            "forward"|"reverse"|"find_raw"|"rfind_raw"|"fwd_byte_by_byte"|"rev_byte_by_byte"))
        && explicit.iter().filter(|a| {
            matches!(*a.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Not) if t==tcx.types.u8)
        }).count() >= 2;
    data.slice_as_array = tcx.crate_name(instance.def_id().krate).as_str() == "core"
        && tcx
            .opt_item_name(instance.def_id())
            .is_some_and(|name| name.as_str() == "as_array")
        && matches!(explicit, [arg] if matches!(*arg.layout.ty.kind(), ty::Ref(_, t, m)
            if !m.is_mut() && matches!(*t.kind(), ty::Slice(e) if e == tcx.types.u8)))
        && matches!(nullable_target(&abi.ret), Some((t,false))
            if matches!(*t.kind(), ty::Array(e, _) if e == tcx.types.u8));
    data.closure_output = matches!(abi.ret.layout.ty.kind(), ty::Closure(..))
        && matches!(result, Returns::Record(..));
    if data.closure_output {
        use rustc_middle::mir::{
            AggregateKind, Operand, RETURN_PLACE, Rvalue, StatementKind, TerminatorKind,
        };
        // Only a direct construction from arguments proves the owned
        // inputs were not overwritten with references to this frame.
        if mir.basic_blocks.len() == 1
            && let Some(bb) = mir.basic_blocks.iter().next()
            && matches!(bb.terminator().kind, TerminatorKind::Return)
            && let [stmt] = bb.statements.as_slice()
            && let StatementKind::Assign(pair) = &stmt.kind
            && pair.0.as_local() == Some(RETURN_PLACE)
            && let Rvalue::Aggregate(kind, operands) = &pair.1
            && matches!(**kind, AggregateKind::Closure(..))
        {
            data.direct_captures = operands.iter().all(|op| {
                matches!(op, Operand::Move(place) | Operand::Copy(place)
                    if place.as_local().is_some_and(|local| mir.args_iter().any(|arg| arg == local)))
            });
        }
    }
    // MIR selects the active variant. Recover the legal payload windows
    // from rustc, including zero-offset niches and explicit padded tags.
    if let Returns::Optional(bytes, write) = &result
        && let [arg] = explicit
        && matches!(
            params.as_slice(),
            [Some(Scalar::Aggregate(_) | Scalar::MutAggregate(_))]
        )
        && let ty::Ref(_, source, permission) = *arg.layout.ty.kind()
        && let ty::Adt(def, args) = *source.kind()
        && def.is_enum()
        && let Some((target, _)) = nullable_target(&abi.ret)
    {
        let env = ty::TypingEnv::fully_monomorphized();
        let layout = tcx
            .layout_of(env.as_query_input(source))
            .unwrap_or_else(|_| fail("missing enum receiver layout"));
        let mut offsets = vec![];
        if !*write || permission.is_mut() {
            for (id, variant) in def.variants().iter_enumerated() {
                let fields = match &layout.variants {
                    rustc_abi::Variants::Multiple { variants, .. }
                        if !variants[id].is_uninhabited() =>
                    {
                        &variants[id].fields
                    }
                    rustc_abi::Variants::Single { index } if *index == id => &layout.fields,
                    _ => continue,
                };
                for (index, field) in variant.fields.iter_enumerated() {
                    let Ok(t) = tcx.try_normalize_erasing_regions(env, field.ty(tcx, args)) else {
                        continue;
                    };
                    if t != target {
                        continue;
                    }
                    let at = fields.offset(index.into()).bytes();
                    if at
                        .checked_add(u64::from(*bytes))
                        .is_some_and(|end| end <= layout.size.bytes())
                    {
                        offsets.push(at as u32);
                    }
                }
            }
        }
        data.payload_offsets = Some(offsets);
    }
    let mut files = std::collections::HashMap::new();
    let mut enum_literals = Vec::new();
    for (key, id) in compiled.anka_allocs {
        if !live_data.contains(&key) {
            continue;
        }
        if let GlobalAlloc::Static(def) = tcx.global_alloc(id) {
            let (name, size) = static_layout(tcx, def);
            let size = if let Some((n, _)) = array_table(tcx, def) {
                data.array_tables.insert(key);
                n
            } else {
                size
            };
            data.named.insert(key, (name, size));
            continue;
        }
        // A scalar-pair constant can contain padding or an inactive
        // enum payload. Only permit fixed-offset field reads on these
        // pointer-free constants. Choose zero for unspecified bytes.
        if let GlobalAlloc::Memory(mem) = tcx.global_alloc(id) {
            let a = mem.inner();
            // Only the discriminant of a promoted fieldless variant is live.
            // Do not expose the rest of the allocation as literal bytes.
            if (17..=4080).contains(&a.len()) && a.mutability == rustc_ast::Mutability::Not
                && a.provenance().ptrs().is_empty()
                && let Some(&Some(t)) = promoted_enums.get(&id)
                && let ty::Adt(def, _) = *t.kind()
                && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                && l.size.bytes() == a.len() as u64 && l.align.abi == a.align
                && let rustc_abi::Variants::Multiple { tag, tag_field, tag_encoding, .. } = &l.variants
                && matches!(tag.primitive(), rustc_abi::Primitive::Int(rustc_abi::Integer::I8, _))
                && l.fields.offset((*tag_field).into()) == Size::ZERO
                && a.init_mask().get(Size::ZERO)
                && (1..a.len()).all(|i| !a.init_mask().get(Size::from_bytes(i)))
            {
                let value = a.inspect_with_uninit_and_ptr_outside_interpreter(0..1)[0];
                let unit = def.variants().iter_enumerated().any(|(v, variant)| {
                    if !variant.fields.is_empty() { return false; }
                    let encoded = match tag_encoding {
                        rustc_abi::TagEncoding::Direct => def.discriminant_for_variant(tcx, v).val,
                        rustc_abi::TagEncoding::Niche { niche_start, niche_variants, untagged_variant }
                            if v != *untagged_variant && niche_variants.contains(&v) =>
                            niche_start.wrapping_add((v.as_usize() - niche_variants.start().as_usize()) as u128),
                        _ => return false,
                    };
                    encoded as u8 == value
                });
                if unit {
                    enum_literals.push((key, t, a.len() as u32, value));
                    continue;
                }
            }
            // CTFE marks both words of a TypeId with the same type.
            // Strip only those two proven markers after checking all
            // sixteen initialized bytes against the pinned compiler.
            if a.len() == 16 && a.align.bytes() == 8 && a.mutability == rustc_ast::Mutability::Not {
                let mut ptrs = a.provenance().ptrs().iter();
                if let (Some((lo, p)), Some((hi, q)), None) =
                    (ptrs.next(), ptrs.next(), ptrs.next())
                    && *lo == Size::ZERO
                    && hi.bytes() == 8
                    && p.alloc_id() == q.alloc_id()
                    && let GlobalAlloc::TypeId { ty } = tcx.global_alloc(p.alloc_id())
                {
                    let hash = tcx.type_id_hash(ty).as_u128().to_le_bytes();
                    if a.init_mask()
                        .is_range_initialized(alloc_range(Size::ZERO, Size::from_bytes(16)))
                        .is_err()
                        || a.inspect_with_uninit_and_ptr_outside_interpreter(0..16) != hash
                    {
                        fail("invalid TypeId constant");
                    }
                    data.local.insert(key, (hash.to_vec(), None, true));
                    continue;
                }
            }
            // Inlined usize formatting initializes a 20-byte MaybeUninit
            // scratch array by memcpy. No byte of that source is read.
            if a.mutability == rustc_ast::Mutability::Not
                && ((1..=16).contains(&a.len())
                    || (a.len() == 20
                        && a.align.bytes() == 1
                        && (0..20usize).all(|i| !a.init_mask().get(Size::from_bytes(i))))
                    || (a.len() == 32 && a.align.bytes() == 16))
                && a.provenance().ptrs().is_empty()
                && (a.align.bytes() != 1
                    || a.init_mask()
                        .is_range_initialized(alloc_range(Size::ZERO, Size::from_bytes(a.len())))
                        .is_err())
            {
                if a.init_mask()
                    .is_range_initialized(alloc_range(Size::ZERO, Size::from_bytes(a.len())))
                    .is_ok()
                {
                    data.indexable.insert(key);
                }
                let bytes = (0..a.len())
                    .map(|i| {
                        if a.init_mask().get(Size::from_bytes(i)) {
                            a.inspect_with_uninit_and_ptr_outside_interpreter(i..i + 1)[0]
                        } else {
                            0
                        }
                    })
                    .collect();
                data.local.insert(key, (bytes, None, true));
                continue;
            }
        }
        // Keep the logical size of an empty string or byte array. Only
        // relocation-free, immutable byte storage can use the empty anchor.
        if let GlobalAlloc::Memory(mem) = tcx.global_alloc(id) {
            let a = mem.inner();
            if a.len() == 0
                && a.align.bytes() == 1
                && a.mutability == rustc_ast::Mutability::Not
                && a.provenance().ptrs().is_empty()
            {
                data.local.insert(key, (Vec::new(), None, false));
                continue;
            }
        }
        if let Some(&(concrete, write, is_any, callable)) = tables.get(&id) {
            // Only use rustc's canonical table for a concrete MIR unsize.
            // The common header must be drop-free and all following slots
            // must be direct methods with a supported Rust register ABI.
            let (a, bytes) = read(id);
            let l = tcx
                .layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(concrete))
                .unwrap();
            let mut methods = Vec::new();
            if a.align.bytes() != 8
                || !callable.map_or(matches!(bytes.len(), 32 | 48), |n| {
                    bytes.len() == 24 + 8 * n
                })
                || bytes[..8] != [0; 8]
                || bytes[8..16] != l.size.bytes().to_le_bytes()
                || bytes[16..24] != l.align.abi.bytes().to_le_bytes()
                || bytes[24..].iter().any(|&b| b != 0)
            {
                fail("unsupported vtable header")
            }
            for (off, p) in a.provenance().ptrs().iter() {
                let GlobalAlloc::Function { instance: method } = tcx.global_alloc(p.alloc_id())
                else {
                    fail("unsupported vtable relocation")
                };
                let abi =
                    FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(method, ty::List::empty());
                let valid_receiver = match (callable, off.bytes(), abi.args.first()) {
                    (Some(_), 24, Some(a)) => {
                        matches!(method.def, ty::InstanceKind::VTableShim(_))
                            && tcx.trait_of_assoc(method.def_id())
                                == tcx.lang_items().fn_once_trait()
                            && matches!(*a.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Mut) if t==concrete)
                    }
                    (Some(n), 32, Some(a)) => {
                        matches!(*a.layout.ty.kind(),ty::Ref(_,t,m) if t==concrete && (!m.is_mut() || write || n == 3))
                    }
                    (_, _, Some(a)) => {
                        matches!(*a.layout.ty.kind(),ty::Ref(_,t,m) if t==concrete && (!m.is_mut()||write))
                    }
                    _ => false,
                };
                if off.bytes() != 24 + 8 * methods.len() as u64
                    || abi.conv != rustc_abi::CanonAbi::Rust
                    || abi.c_variadic
                    || method.def.requires_caller_location(tcx)
                    || !valid_receiver
                    || (callable.is_none()
                        && !(matches!(abi.ret.mode, PassMode::Direct(_))
                            || matches!(abi.ret.layout.ty.kind(),ty::Adt(def,_) if tcx.is_lang_item(def.did(),rustc_hir::LangItem::TypeId))))
                {
                    fail("unsupported vtable method")
                }
                let (args, ret) = classify(method, abi.conv, false, false, &abi.args, &abi.ret)
                    .unwrap_or_else(|_| fail("unsupported vtable ABI"));
                if args.is_empty()
                    || args[0].is_none()
                    || callable.is_none()
                        && methods.first().is_some_and(
                            |m: &(String, Vec<Option<Scalar>>, Returns)| m.1[0] != args[0],
                        )
                {
                    fail("inconsistent vtable receiver")
                }
                methods.push((
                    link_name(method, tcx.symbol_name(method).name, &ret),
                    args,
                    ret,
                ));
            }
            if methods.len() * 8 + 24 != bytes.len() {
                fail("incomplete vtable")
            }
            // Use the borrowed entry to describe the caller's temporary.
            // A shared ZST capture has the same protected slot as the
            // opaque reference expected by the adapter, but its alignment
            // is still known here. Do not change the adapter's own ABI.
            let mut receiver = methods
                .last()
                .and_then(|m| m.1[0])
                .unwrap_or_else(|| fail("missing vtable receiver"));
            if callable.is_some()
                && let Scalar::Closure(old, Some(false)) = receiver
                && let Some(Scalar::Closure(new, _)) = environment(concrete, Some(true))
            {
                let maps = layouts.borrow();
                if maps[old as usize].1 == [(0, Scalar::Opaque)]
                    && matches!(
                        maps[new as usize].1.as_slice(),
                        [(0, Scalar::Zst(_, false))]
                    )
                {
                    receiver = Scalar::Closure(new, Some(false));
                }
            }
            if returned_tables.contains(&id) {
                if !l.is_zst() || l.align.abi.bytes() != 1 || methods.len() != 3 {
                    fail("invalid static function table")
                }
                data.local.insert(key, (vec![0], None, false));
                data.fn_statics.insert(key, methods);
                continue;
            }
            data.add_table(
                key,
                receiver,
                write,
                is_any,
                l.size.bytes(),
                l.align.abi.bytes(),
                methods,
            );
            continue;
        }
        let (a, bytes) = read(id);
        let mut pointers = a.provenance().ptrs().iter();
        let file = if let Some((offset, prov)) = pointers.next() {
            // Some(&[]) has a live reference despite its zero count. Only
            // the child may be empty. Preserve the checked parent relocation.
            if promoted_options.contains(&id)
                && bytes == [0; 16]
                && a.align.bytes() == 8
                && *offset == Size::ZERO
                && let GlobalAlloc::Memory(mem) = tcx.global_alloc(prov.alloc_id())
                && let child = mem.inner()
                && child.len() == 0
                && child.align.bytes() == 1
                && child.mutability == rustc_ast::Mutability::Not
                && child.provenance().ptrs().is_empty()
                && pointers.next().is_none()
            {
                data.promoted_slices.insert(key, 1);
                data.local.insert(key, (Vec::new(), None, false));
                continue;
            }
            // Rust's Location { file: &str, line: u32, col: u32 }.
            let (child, mut file) = read(prov.alloc_id());
            // The empty singleton has just one aligned group, without a trailing byte.
            if empty_controls.contains_key(&id)
                && bytes == [0; 32]
                && a.align.bytes() == 8
                && *offset == Size::ZERO
                && file == [255; 8]
                && child.align.bytes() == 8
                && child.provenance().ptrs().is_empty()
                && pointers.next().is_none()
            {
                data.empty_controls.insert(key);
                data.local.insert(key, (file, None, false));
                continue;
            }
            // Both allocations were checked by read. Require one zero-addend
            // relocation to the entire array, with no nested pointers.
            if promoted_arrays.get(&id) == Some(&file.len())
                && bytes == [0; 8]
                && a.align.bytes() == 8
                && *offset == Size::ZERO
                && child.align.bytes() == 1
                && child.provenance().ptrs().is_empty()
                && pointers.next().is_none()
            {
                data.promoted_arrays.insert(key);
                data.local.insert(key, (file, None, false));
                continue;
            }
            // An immutable promoted slice is a descriptor, not a byte
            // array. Keep the child as a literal and reconstruct its two
            // lanes only on exact word loads from the parent.
            let width = promoted_widths.get(&id).copied().unwrap_or(1);
            if bytes.len() == 16
                && a.align.bytes() == 8
                && *offset == Size::ZERO
                && bytes[..8] == [0; 8]
                && u64::from_le_bytes(bytes[8..].try_into().unwrap()).checked_mul(u64::from(width))
                    == Some(file.len() as u64)
                && child.align.bytes() == 1
                && !file.is_empty()
                && file.len() <= 4080
                && child.provenance().ptrs().is_empty()
                && pointers.next().is_none()
            {
                data.promoted_slices.insert(key, width);
                data.local.insert(key, (file, None, false));
                continue;
            }
            if file.last() == Some(&0)
                && bytes.get(8..16) == Some(&(file.len() as u64 - 1).to_le_bytes()[..])
            {
                file.pop();
            }
            if a.align.bytes() != 8
                || bytes.len() != 24
                || *offset != Size::ZERO
                || bytes[..8] != [0; 8]
                || bytes[8..16] != (file.len() as u64).to_le_bytes()
                || pointers.next().is_some()
                || child.align.bytes() != 1
                || !child.provenance().ptrs().is_empty()
                || std::str::from_utf8(&file).is_err()
            {
                fail("unsupported constant relocation")
            }
            // Location pointers have zero addend. Only reuse the identical
            // immutable allocation with the same validated string extent.
            let owner = *files.entry((prov.alloc_id(), file.len())).or_insert(key);
            data.location_files.insert(key, owner);
            Some(file)
        } else {
            // Fully initialized, relocation-free promoted arrays can
            // use the same immutable literal service as byte strings.
            if a.align.bytes() != 1 && (a.align.bytes() > 16 || a.len() > 4080) {
                fail("unsupported constant alignment")
            }
            data.indexable.insert(key);
            None
        };
        data.local.insert(key, (bytes, file, false));
    }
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
    } else if reader && let Ok(bytes) = anka_vcode_probe::emit_borrow(&func, &name, None) {
        Ok(bytes)
    } else if import.is_some() {
        let target = import.as_deref().map(|symbol| {
            let Some(cranelift_module::FuncOrDataId::Func(id)) = declarations.get_name(symbol)
            else {
                fail("borrow import name mismatch")
            };
            (symbol, id.as_u32())
        });
        anka_vcode_probe::emit_borrow(&func, &name, target)
    } else {
        // Cell::replace exclusively reborrows the contents for mem::replace.
        // An arbitrary UnsafeCell::get does not establish an exclusive borrow.
        let replaced = if let [cell, value] = explicit
            && let ty::Ref(_, wrapper, rustc_ast::Mutability::Not) = *cell.layout.ty.kind()
            && let ty::Adt(def, types) = *wrapper.kind()
            && id.krate == def.did().krate
            && tcx.crate_name(id.krate).as_str() == "core"
            && tcx.item_name(def.did()).as_str() == "Cell"
            && tcx.item_name(tcx.parent(def.did())).as_str() == "cell"
            && tcx
                .opt_item_name(id)
                .is_some_and(|m| m.as_str() == "replace")
            && tcx
                .inherent_impl_of_assoc(id)
                .is_some_and(|imp| tcx.type_of(imp).instantiate_identity().ty_adt_def() == Some(def))
            && types.type_at(0) == value.layout.ty
        {
            Some(value.layout.ty)
        } else {
            None
        };
        if let Some(t) = replaced
            && matches!(t.kind(), ty::RawPtr(..))
            && abi.ret.layout.ty == t
            && abi.ret.layout.size.bytes() == 8
            && !incoming
        {
            return anka_vcode_probe::AllocOp::ReplacePointer
                .emit(
                    &name,
                    &params,
                    &result,
                    false,
                    std::env::var("ANKA_TC144").as_deref() == Ok("1"),
                )
                .unwrap_or_else(|e| fail(&e));
        }
        // Only core's assume_init_drop establishes that this MaybeUninit
        // contains a live T. A normal as_mut_ptr call promises no such thing.
        let initialized = if let [arg] = explicit
            && let ty::Ref(_, wrapper, rustc_ast::Mutability::Mut) = *arg.layout.ty.kind()
            && let ty::Adt(def, types) = *wrapper.kind()
            && tcx.is_lang_item(def.did(), rustc_hir::LangItem::MaybeUninit)
            && id.krate == def.did().krate
            && tcx
                .opt_item_name(id)
                .is_some_and(|m| m.as_str() == "assume_init_drop")
            && tcx
                .inherent_impl_of_assoc(id)
                .is_some_and(|imp| tcx.type_of(imp).instantiate_identity().ty_adt_def() == Some(def))
        {
            Some((arg.layout.ty, types.type_at(0)))
        } else {
            None
        };
        // Match the exact monomorphized element across producer, index and read.
        let mut elements = Vec::new();
        let mut element_id = |t: ty::Ty<'tcx>| {
            if let Some(i) = elements.iter().position(|&e| e == t) {
                return i;
            }
            elements.push(t);
            elements.len() - 1
        };
        for (key, ty, size, value) in enum_literals {
            data.promoted_tags.insert(key, (element_id(ty), size, value));
        }
        let protected_element = |t: ty::Ty<'tcx>| {
            matches!(*t.kind(), ty::Adt(d,g) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::MaybeUninit)
                    && non_null(g.type_at(0)).is_some())
        };
        // Identity comes from rustc, independently of the storage proof.
        // In particular, String and OsString may have the same field map.
        let string_element = |inner: ty::Ty<'tcx>, t: ty::Ty<'tcx>| {
            use anka_vcode_probe::CopyElement;
            let layout = |ty| tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(ty)).ok();
            let value = option_of(inner).unwrap_or(inner);
            if !tcx.is_diagnostic_item(rustc_span::sym::OsString, value.ty_adt_def()?.did()) {
                return None;
            }
            let (size, fields) = checked_fields(layout(t)?)?;
            let word = Scalar::Int(64, false);
            if size != 24 || fields != [(0, word), (8, Scalar::Opaque), (16, word)] {
                return None;
            }
            if inner != value {
                let l = layout(inner)?;
                let rustc_abi::Variants::Multiple {
                    tag_encoding: rustc_abi::TagEncoding::Niche { niche_start, untagged_variant, .. },
                    tag, tag_field, variants,
                } = &l.variants else { return None };
                if variants.len() != 2 || untagged_variant.as_u32() != 1
                    || l.fields.offset((*tag_field).into()).bytes() != 0
                    || !matches!(tag.primitive(), rustc_abi::Primitive::Int(i, _) if i.size().bytes() == 8)
                {
                    return None;
                }
                if *niche_start != 1 << 63 {
                    return None;
                }
            }
            Some(CopyElement::OsString { optional: inner != value })
        };
        // assume_init_read forwards a standalone cell to core's ptr::read.
        // A niche enum is not an ordinary struct receiver. Verify both
        // the exact return type and its representation before field loads.
        if ordinary_receiver && tcx.is_diagnostic_item(rustc_span::sym::ptr_read, id)
            && let [arg] = explicit
            && let ty::RawPtr(t, rustc_ast::Mutability::Not) = *arg.layout.ty.kind()
            && t == abi.ret.layout.ty && option_of(t).is_some()
            && string_element(t, t).is_some()
            && params.as_slice() == [Some(Scalar::Opaque)]
        {
            data.shared_receiver = referenced_layout(t);
        }
        let copy_element = |t: ty::Ty<'tcx>| {
            use anka_vcode_probe::CopyElement;
            let ty::Adt(d, args) = *t.kind() else { return None };
            if !tcx.is_lang_item(d.did(), rustc_hir::LangItem::MaybeUninit) {
                return None;
            }
            let layout = |ty| tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(ty)).ok();
            if protected_element(t) && layout(t)?.size.bytes() == 8 {
                return Some(CopyElement::Pointer);
            }
            string_element(args.type_at(0), t)
        };
        let move_element = |t: ty::Ty<'tcx>| {
            if let Some(e) = copy_element(t) {
                return Some(e);
            }
            let ty::Adt(d, _) = *t.kind() else { return None };
            if !tcx.is_lang_item(d.did(), rustc_hir::LangItem::MaybeUninit) {
                return None;
            }
            let l = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t)).ok()?;
            use anka_vcode_probe::CopyElement;
            if l.size.bytes() == 0 && l.align.abi.bytes() == 1 {
                return Some(CopyElement::Empty);
            }
            // Reserve a compiler-only displacement in storage that no
            // scalar alternative uses. Actual pointers occupy sidecars.
            let (size, fields) = checked_fields(l)?;
            let tags = fields.iter().filter(|(_, k)| *k == Scalar::Opaque).count() as u32 * 16;
            if tags == 0 || size % 8 != 0 || l.align.abi.bytes() < 8 { return None; }
            let marker = (0..size).step_by(4).find(|&pos| fields.iter().all(|&(at, kind)| {
                !matches!(kind, Scalar::Int(bits, _) if at < pos + 4 && pos < at + bits / 8)
            }))?;
            Some(CopyElement::Record { layout: intern_record(size, fields), size, marker, tags })
        };
        let table_copy = |item: ty::Instance<'tcx>, args: &[Arg<'tcx>]| {
            let [src, dst, count] = args else { return None };
            let ty::RawPtr(t, rustc_ast::Mutability::Not) = *src.layout.ty.kind() else { return None };
            let overlap = tcx.is_diagnostic_item(rustc_span::sym::ptr_copy, item.def_id());
            ((overlap || tcx.is_diagnostic_item(rustc_span::sym::ptr_copy_nonoverlapping, item.def_id()))
                && matches!(*dst.layout.ty.kind(), ty::RawPtr(u, rustc_ast::Mutability::Mut) if u == t)
                && count.layout.ty == tcx.types.usize)
                .then_some((t, overlap))
        };
        // The pinned library can inline the raw subslice operation into
        // SliceIndex. Both forms have a mutable slice and two usize lanes.
        if tcx.lang_items().sized_trait().is_some_and(|core| core.krate == id.krate)
            && let ty::RawPtr(slice, rustc_ast::Mutability::Mut) = *abi.ret.layout.ty.kind()
            && let ty::Slice(elem) = *slice.kind()
            && let Some(element) = move_element(elem).filter(|e| e.size() != 0)
            && let Some(method) = tcx.opt_item_name(id)
        {
            data.pointer_table_range = match (method.as_str(), explicit) {
                ("get_offset_len_mut_noubcheck", [ptr, start, len])
                    if ptr.layout.ty == abi.ret.layout.ty && start.layout.ty == tcx.types.usize
                        && len.layout.ty == tcx.types.usize => Some(0),
                ("get_unchecked_mut", [range, ptr])
                    if ptr.layout.ty == abi.ret.layout.ty
                        && matches!(*range.layout.ty.kind(), ty::Adt(d, g)
                            if tcx.is_lang_item(d.did(), rustc_hir::LangItem::Range)
                                && g.type_at(0) == tcx.types.usize) => Some(2),
                _ => None,
            }.map(|k| (k, element));
        }
        data.pointer_table_copy = table_copy(instance, explicit).and_then(|(t, overlap)| {
            let kind = if overlap { move_element(t) } else { copy_element(t) }?;
            Some((kind, overlap))
        });
        // A helper returning a single element must keep its existing record
        // ABI. A packed slice base cannot stand in for a standalone cell.
        let single_result = match *abi.ret.layout.ty.kind() {
            ty::Ref(_, t, _) | ty::RawPtr(t, _) => Some(t),
            _ => None,
        };
        // Reads and writes use the same complete parent map to count preceding tags.
        let pointer_table = |owner: ty::Ty<'tcx>| {
            let cx = FullyMonomorphizedLayoutCx(tcx);
            let l = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(owner)).ok()?;
            if !l.is_sized() || l.fields.count() != 2 { return None; }
            let array = l.field(&cx, 1);
            let ty::Array(elem, _) = *array.ty.kind() else { return None };
            if !protected_element(elem) || array.fields.count() == 0 || array.field(&cx, 0).size.bytes() != 8 {
                return None;
            }
            let mut fields = vec![];
            slots(&cx, l, 0, 48, &mut fields)?;
            normalize_fields(&mut fields);
            Some((l.size.bytes() as u32, fields, l.fields.offset(1).bytes() as u32, array.fields.count() as u32, elem))
        };
        let uninit = |t: ty::Ty<'tcx>| match *t.kind() {
            ty::Adt(d, g) if tcx.is_lang_item(d.did(), rustc_hir::LangItem::MaybeUninit) => Some(g.type_at(0)),
            _ => None,
        };
        for &(k, a, lane) in &input_plan {
            if lane == Some(Scalar::Opaque)
                && let ty::Ref(_, t, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
                && let ty::Slice(e) = *t.kind()
                && uninit(e).is_some()
            {
                data.exclusive_slices.insert(k, element_id(t));
            }
        }
        for &(k, arg, lane) in &input_plan {
            if matches!(lane, Some(Scalar::Optional(_, false))) && let Some(t) = option_of(arg.layout.ty) {
                data.optional_cell_inputs.insert(k, element_id(t));
            }
        }
        // Recursive enum destructors may replace boxed children while
        // draining a different arm into a one-element work stack.
        let mut drop_vectors = Vec::new();
        let mut drop_owner = None;
        let uses_work_stack = |owner| {
            mir.local_decls.iter().any(|local| {
                let t = instance.instantiate_mir_and_normalize_erasing_regions(
                    tcx,
                    ty::TypingEnv::fully_monomorphized(),
                    ty::EarlyBinder::bind(local.ty),
                );
                let ty::Adt(d, g) = *t.kind() else {
                    return false;
                };
                tcx.is_lang_item(d.did(), rustc_hir::LangItem::OwnedBox)
                    && matches!(*g.type_at(0).kind(), ty::Array(e, n)
                        if e == owner && n.try_to_target_usize(tcx) == Some(1))
            })
        };
        if let [arg] = explicit
            && let ty::Ref(_, owner, rustc_ast::Mutability::Mut) = *arg.layout.ty.kind()
            && let ty::Adt(def, _) = *owner.kind()
            && (def.is_enum() || (def.is_struct() && !def.repr().packed()))
            && def
                .destructor(tcx)
                .is_some_and(|d| d.did == instance.def_id())
            && let [Some(lane @ Scalar::Closure(_, Some(true)))] = params.as_slice()
            && uses_work_stack(owner)
            && let Ok(root) =
                tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(owner))
        {
            let cx = FullyMonomorphizedLayoutCx(tcx);
            let mut work = vec![(root, 0u32, Vec::new(), 0)];
            while let Some((l, base, guards, depth)) = work.pop() {
                let ty::Adt(d, g) = *l.ty.kind() else {
                    continue;
                };
                if depth > 8 || d.repr().packed() || d.is_union() {
                    continue;
                }
                if tcx.is_diagnostic_item(rustc_span::sym::Vec, d.did()) {
                    if (base == 0 || (def.is_struct() && base==8 && g.type_at(0)==owner)) && !guards.is_empty() {
                        drop_vectors.push((l.ty, guards));
                    }
                    continue;
                }
                if tcx.is_lang_item(d.did(), rustc_hir::LangItem::OwnedBox) {
                    let inner = g.type_at(0);
                    let Ok(b) =
                        tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
                    else {
                        continue;
                    };
                    let Some((size, fields)) = record_map(b) else {
                        continue;
                    };
                    let layout = Scalar::Typed(intern_record(size, fields));
                    let delta = if inner == owner {
                        0
                    } else if matches!(*inner.kind(),ty::Adt(k,_) if k.is_struct() && !k.repr().packed())
                    {
                        let Some(i) = (0..b.fields.count()).find(|&i| b.field(&cx, i).ty == owner)
                        else {
                            continue;
                        };
                        b.fields.offset(i).bytes() as u32
                    } else {
                        continue;
                    };
                    if !guards.is_empty()
                        && data
                            .drop_boxes
                            .insert((base, delta), (layout, guards))
                            .is_some()
                    {
                        fail("ambiguous boxed child");
                    }
                    continue;
                }
                if let rustc_abi::Variants::Multiple {
                    tag,
                    tag_field,
                    tag_encoding:
                        rustc_abi::TagEncoding::Niche {
                            untagged_variant,
                            niche_start,
                            niche_variants,
                        },
                    variants,
                } = &l.variants
                {
                    let rustc_abi::Primitive::Int(int, _) = tag.primitive() else {
                        continue;
                    };
                    if int.size().bytes()>4 && !def.is_struct(){continue;}
                    for (v, _) in variants.iter_enumerated() {
                        let equal = v != *untagged_variant;
                        if !equal && niche_variants.start() != niche_variants.end() {
                            continue;
                        }
                        let n = if equal {
                            if !niche_variants.contains(&v) {
                                continue;
                            }
                            *niche_start + u128::from(v.as_u32() - niche_variants.start().as_u32())
                        } else {
                            *niche_start
                        };
                        let Ok(n) = i32::try_from(n) else { continue };
                        let mut path = guards.clone();
                        path.push((
                            base + l.fields.offset((*tag_field).into()).bytes() as u32,
                            int.size().bytes() as u8,
                            n,
                            equal,
                        ));
                        work.push((l.for_variant(&cx, v), base, path, depth + 1));
                    }
                } else if matches!(l.variants, rustc_abi::Variants::Single { .. }) {
                    for i in 0..l.fields.count() {
                        work.push((
                            l.field(&cx, i),
                            base + l.fields.offset(i).bytes() as u32,
                            guards.clone(),
                            depth + 1,
                        ));
                    }
                }
            }
            if def.is_struct() && !data.drop_boxes.is_empty() && !drop_vectors.is_empty()
                && drop_vectors.iter().all(|(t,path)|*t==drop_vectors[0].0 && path.len()==1 && path[0].3 && path[0].0==0 && path[0].1==8 && path[0].2<=2047)
                && root.fields.count()>0 && root.fields.offset(0).bytes()==0
                && matches!(*root.field(&cx,0).ty.kind(),ty::Adt(d,_) if d.is_enum()) {
                data.drop_root=Some(*lane);
                drop_owner=Some((owner,root.align.abi.bytes() as u32));
            }else if !data.drop_boxes.is_empty() && drop_vectors.len() == 1 {
                data.drop_root = Some(*lane);
                drop_owner = Some((owner, root.align.abi.bytes() as u32));
            }
        }
        // A mutable slice may be built from an owned control-byte range.
        // Retain the exact field and element types before CLIF erases them.
        let window = (|| {
            let [receiver] = explicit else { return None };
            let ty::Ref(_, owner, rustc_ast::Mutability::Mut) = *receiver.layout.ty.kind() else {
                return None;
            };
            let ty::Ref(_, slice, rustc_ast::Mutability::Mut) = *abi.ret.layout.ty.kind() else {
                return None;
            };
            let ty::Slice(elem) = *slice.kind() else {
                return None;
            };
            let ty::Adt(wrapper, _) = *elem.kind() else {
                return None;
            };
            let ty::Adt(def, _) = *owner.kind() else {
                return None;
            };
            let cx = FullyMonomorphizedLayoutCx(tcx);
            let layout = |t: ty::Ty<'tcx>| {
                tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                    .ok()
            };
            let tag = layout(elem)?;
            let record = layout(owner)?;
            if !def.is_struct()
                || def.repr().packed()
                || !wrapper.is_struct()
                || !wrapper.repr().transparent()
                || tag.fields.count() != 1
                || tag.field(&cx, 0).ty != tcx.types.u8
                || tag.size.bytes() != 1
                || tag.align.abi.bytes() != 1
            {
                return None;
            }
            let mut fields = (0..record.fields.count())
                .filter(|&i| non_null(record.field(&cx, i).ty) == Some(tcx.types.u8));
            let at = i32::try_from(record.fields.offset(fields.next()?).bytes()).ok()?;
            fields.next().is_none().then_some((owner, elem, at))
        })();
        // Keep the iterator's byte base, mask and position distinct. The
        // load consumes one unaligned group and never writes through ctrl.
        let probe = (|| {
            let [receiver] = explicit else { return None };
            let ty::Ref(_, owner, rustc_ast::Mutability::Mut) = *receiver.layout.ty.kind() else {
                return None;
            };
            if option_of(abi.ret.layout.ty) != Some(tcx.types.usize) {
                return None;
            }
            let cx = FullyMonomorphizedLayoutCx(tcx);
            let layout = |t: ty::Ty<'tcx>| {
                tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                    .ok()
            };
            let field = |t: ty::Ty<'tcx>, name: &str| {
                let ty::Adt(def, _) = *t.kind() else {
                    return None;
                };
                if !def.is_struct() || def.repr().packed() {
                    return None;
                }
                let i = def
                    .non_enum_variant()
                    .fields
                    .iter()
                    .position(|f| f.name.as_str() == name)?;
                let l = layout(t)?;
                Some((
                    l.field(&cx, i).ty,
                    i32::try_from(l.fields.offset(i).bytes()).ok()?,
                ))
            };
            let (ptr, ctrl) = field(owner, "ctrl")?;
            let (word, mask) = field(owner, "bucket_mask")?;
            let (seq, base) = field(owner, "probe_seq")?;
            let (index, pos) = field(seq, "pos")?;
            let (group, _) = field(owner, "group")?;
            let (tag, _) = field(owner, "tag_hash")?;
            let ty::Adt(wrapper, _) = *tag.kind() else {
                return None;
            };
            let ty::Adt(g, _) = *group.kind() else {
                return None;
            };
            let byte = layout(tag)?;
            let block = layout(group)?;
            if non_null(ptr) != Some(tcx.types.u8)
                || word != tcx.types.usize
                || index != word
                || !wrapper.is_struct()
                || !wrapper.repr().transparent()
                || byte.fields.count() != 1
                || byte.field(&cx, 0).ty != tcx.types.u8
                || byte.size.bytes() != 1
                || !g.is_struct()
                || block.fields.count() != 1
                || block.size.bytes() != 8
                || block.field(&cx, 0).ty != tcx.types.u64
            {
                return None;
            }
            Some(([ctrl, mask, base.checked_add(pos)?], tag, group))
        })();
        let controls = (|| {
            let [recv, rest @ ..] = explicit else {
                return None;
            };
            let ty::Ref(_, owner, rustc_ast::Mutability::Not) = *recv.layout.ty.kind() else {
                return None;
            };
            control_table(owner)?;
            let tag = match rest {
                [index] if index.layout.ty == tcx.types.usize => {
                    let ty::RawPtr(t, rustc_ast::Mutability::Mut) = *abi.ret.layout.ty.kind()
                    else {
                        return None;
                    };
                    Some(t)
                }
                [] if abi.ret.layout.size.bytes() == 32 => None,
                _ => return None,
            };
            Some((owner, tag))
        })();
        let mut cell_sources = Vec::new();
        let mut cell_receivers = Vec::new();
        let mut imports: std::collections::BTreeMap<_, _> = targets
            .into_iter()
            .filter_map(|(callee, mut args, ret, hidden)| {
                let symbol = tcx.symbol_name(callee).name;
                let cranelift_module::FuncOrDataId::Func(id) = declarations.get_name(symbol)?
                else {
                    return None;
                };
                if !data.empty_controls.is_empty() {
                    let sig = FullyMonomorphizedLayoutCx(tcx)
                        .fn_abi_of_instance(callee, ty::List::empty());
                    if let [r, ..] = sig.args.as_ref()
                        && let ty::Ref(_, table, rustc_ast::Mutability::Not) = *r.layout.ty.kind()
                        && empty_controls.values().all(|&t| t == table)
                        && matches!(sig.ret.mode, PassMode::Indirect { .. })
                        && sig.ret.layout.ty == abi.ret.layout.ty
                        && matches!(*sig.ret.layout.ty.kind(),ty::Adt(d,_) if d.is_struct() && !d.repr().packed())
                        && sig.ret.layout.fields.count() > 0
                        && (0..sig.ret.layout.fields.count()).any(|i| {
                            sig.ret.layout.fields.offset(i) == Size::ZERO
                                && non_null(
                                    sig.ret.layout.field(&FullyMonomorphizedLayoutCx(tcx), i).ty,
                                ) == Some(tcx.types.u8)
                        })
                    {
                        data.control_consumers.insert(id.as_u32());
                    }
                }
                if let Some((owner, tag)) = controls {
                    let cx = FullyMonomorphizedLayoutCx(tcx);
                    let sig = cx.fn_abi_of_instance(callee, ty::List::empty());
                    let formal = &sig.args[..sig.args.len() - usize::from(hidden)];
                    let dst = sig.ret.layout.ty;
                    let raw = |v: ty::Ty<'tcx>, t| matches!(*v.kind(),ty::RawPtr(u,rustc_ast::Mutability::Mut) if u==t);
                    let byte_tag = |t: ty::Ty<'tcx>| {
                        matches!(*t.kind(),ty::Adt(d,_) if d.is_struct() && d.repr().transparent() &&
                        tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t)).is_ok_and(|l|l.fields.count()==1 && l.size.bytes()==1 && l.align.abi.bytes()==1 && l.field(&cx,0).ty==tcx.types.u8))
                    };
                    let core = tcx
                        .lang_items()
                        .sized_trait()
                        .is_some_and(|d| d.krate == callee.def_id().krate);
                    let named = |name: &str| {
                        tcx.opt_item_name(callee.def_id())
                            .is_some_and(|n| n.as_str() == name)
                    };
                    let byte = tcx.types.u8;
                    let ptr = matches!(formal,[a] if core && named("as_ptr") && non_null(a.layout.ty)==Some(byte) && raw(dst,byte));
                    if let Some(tag) = tag.filter(|&t| byte_tag(t)) {
                        let op = match formal {
                            _ if ptr => Some(0),
                            [a, n]
                                if hidden
                                    && core
                                    && named("add")
                                    && raw(a.layout.ty, byte)
                                    && n.layout.ty == tcx.types.usize
                                    && dst == a.layout.ty
                                    && matches!(ret, Returns::RawStep(1, true)) =>
                            {
                                Some(1)
                            }
                            [a] if core
                                && named("cast")
                                && raw(a.layout.ty, byte)
                                && raw(dst, tag)
                                && matches!(ret, Returns::ThinCast(1, true)) =>
                            {
                                Some(2)
                            }
                            _ => None,
                        };
                        if let Some(op) = op {
                            data.control_cursor.get_or_insert(([0, 8], [None; 3])).1[op] =
                                Some(id.as_u32());
                        }
                    } else if tag.is_none() {
                        let op = match formal {
                            [r, n]
                                if named("ctrl")
                                    && r.layout.ty == explicit[0].layout.ty
                                    && n.layout.ty == tcx.types.usize
                                    && matches!(*dst.kind(),ty::RawPtr(t,rustc_ast::Mutability::Mut) if byte_tag(t))
                                    && matches!(ret, Returns::Thin(1))
                                    && tcx.inherent_impl_of_assoc(callee.def_id()).is_some_and(
                                        |imp| tcx.type_of(imp).instantiate_identity() == owner,
                                    ) =>
                            {
                                Some(0)
                            }
                            [a] if core
                                && named("cast")
                                && matches!(*a.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Mut) if byte_tag(t))
                                && raw(dst, byte) =>
                            {
                                Some(1)
                            }
                            [a] if core
                                && named("new_unchecked")
                                && raw(a.layout.ty, byte)
                                && non_null(dst) == Some(byte) =>
                            {
                                Some(2)
                            }
                            _ if ptr => Some(3),
                            [a] if core
                                && named("cast")
                                && raw(a.layout.ty, byte)
                                && matches!(*dst.kind(),ty::RawPtr(t,rustc_ast::Mutability::Mut) if byte_tag(t)) =>
                            {
                                Some(4)
                            }
                            [a] if named("load_aligned")
                                && matches!(*a.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Not) if byte_tag(t))
                                && matches!(*dst.kind(),ty::Adt(g,_) if g.is_struct())
                                && sig.ret.layout.size.bytes() == 8
                                && sig.ret.layout.fields.count() == 1
                                && sig.ret.layout.field(&cx, 0).ty == tcx.types.u64
                                && tcx.inherent_impl_of_assoc(callee.def_id()).is_some_and(
                                    |imp| tcx.type_of(imp).instantiate_identity() == dst,
                                ) =>
                            {
                                Some(5)
                            }
                            _ => None,
                        };
                        if let Some(op) = op {
                            data.control_scan[op] = Some(id.as_u32());
                        }
                    }
                }
                if let Some((offsets, tag, group)) = probe {
                    let sig = FullyMonomorphizedLayoutCx(tcx)
                        .fn_abi_of_instance(callee, ty::List::empty());
                    let formal = &sig.args[..sig.args.len() - usize::from(hidden)];
                    let dst = sig.ret.layout.ty;
                    let raw = |v: ty::Ty<'tcx>, t| matches!(*v.kind(),ty::RawPtr(u,rustc_ast::Mutability::Mut) if u==t);
                    let core = tcx
                        .lang_items()
                        .sized_trait()
                        .is_some_and(|d| d.krate == callee.def_id().krate);
                    let method = tcx.opt_item_name(callee.def_id());
                    let op = match formal {
                        [a] if core
                            && method.is_some_and(|n| n.as_str() == "as_ptr")
                            && non_null(a.layout.ty) == Some(tcx.types.u8)
                            && raw(dst, tcx.types.u8) =>
                        {
                            Some(0)
                        }
                        [a, n]
                            if core
                                && method.is_some_and(|m| m.as_str() == "add")
                                && raw(a.layout.ty, tcx.types.u8)
                                && n.layout.ty == tcx.types.usize
                                && dst == a.layout.ty
                                && matches!(ret, Returns::RawStep(1, true)) =>
                        {
                            Some(1)
                        }
                        [a] if core
                            && method.is_some_and(|n| n.as_str() == "cast")
                            && raw(a.layout.ty, tcx.types.u8)
                            && raw(dst, tag)
                            && matches!(ret, Returns::ThinCast(1, true)) =>
                        {
                            Some(2)
                        }
                        [a] if method.is_some_and(|m| m.as_str() == "load")
                            && matches!(*a.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Not) if t==tag)
                            && dst == group
                            && tcx
                                .inherent_impl_of_assoc(callee.def_id())
                                .is_some_and(|imp| {
                                    tcx.type_of(imp).instantiate_identity() == group
                                }) =>
                        {
                            Some(3)
                        }
                        _ => None,
                    };
                    if let Some(op) = op {
                        data.group_probe.get_or_insert((offsets, [None; 4])).1[op] =
                            Some(id.as_u32());
                    }
                }
                if let Some((owner, elem, at)) = window {
                    let sig = FullyMonomorphizedLayoutCx(tcx)
                        .fn_abi_of_instance(callee, ty::List::empty());
                    let formal = &sig.args[..sig.args.len() - usize::from(hidden)];
                    let dst = sig.ret.layout.ty;
                    let raw = |v: ty::Ty<'tcx>, t| matches!(*v.kind(),ty::RawPtr(u,rustc_ast::Mutability::Mut) if u==t);
                    let core = tcx
                        .lang_items()
                        .sized_trait()
                        .is_some_and(|d| d.krate == callee.def_id().krate);
                    let method = tcx.opt_item_name(callee.def_id());
                    let op = match formal {
                        [a] if core
                            && method.is_some_and(|n| n.as_str() == "as_ptr")
                            && non_null(a.layout.ty) == Some(tcx.types.u8)
                            && raw(dst, tcx.types.u8) =>
                        {
                            Some(0)
                        }
                        [a] if core
                            && method.is_some_and(|n| n.as_str() == "cast")
                            && raw(a.layout.ty, tcx.types.u8)
                            && raw(dst, elem)
                            && matches!(ret, Returns::ThinCast(1, true)) =>
                        {
                            Some(1)
                        }
                        [a] if matches!(*a.layout.ty.kind(),ty::Ref(_,t,rustc_ast::Mutability::Not) if t==owner)
                            && dst == tcx.types.usize =>
                        {
                            Some(2)
                        }
                        [p, n]
                            if core
                                && method.is_some_and(|m| m.as_str() == "from_raw_parts_mut")
                                && raw(p.layout.ty, elem)
                                && n.layout.ty == tcx.types.usize
                                && dst == abi.ret.layout.ty =>
                        {
                            Some(3)
                        }
                        _ => None,
                    };
                    if let Some(op) = op {
                        data.byte_window.get_or_insert((at, [None; 4])).1[op] = Some(id.as_u32());
                    }
                }
                if drop_shims.contains(&callee) {
                    data.drop_shims.insert(id.as_u32());
                }
                if let Some((owner, align)) = drop_owner {
                    let sig = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty());
                    // The borrowed predicate captures a reference to an empty closure.
                    // Preserve its address lane while materializing the aligned ZST.
                    if let [Some(Scalar::Closure(k, Some(false)))] = args.as_slice()
                        && let [first] = &sig.args[..]
                        && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *first.layout.ty.kind()
                        && let Some(fields) = captures_of(inner)
                        && let [(0, cap)] = fields.as_slice()
                        && let ty::Ref(_, zero, rustc_ast::Mutability::Not) = *cap.kind()
                        && let Some(z @ Scalar::Zst(_, false)) = zst(zero, false)
                        && layouts.borrow()[*k as usize] == (8, vec![(0, Scalar::Opaque)])
                    {
                        args[0] = Some(Scalar::Closure(intern_record(8, vec![(0, z)]), Some(false)));
                    }
                    let did = callee.def_id();
                    let name = tcx
                        .opt_item_name(did)
                        .map(|n| n.to_string())
                        .unwrap_or_default();
                    if tcx.is_lang_item(did, rustc_hir::LangItem::ExchangeMalloc) {
                        data.drop_stack_alloc = Some((id.as_u32(), align));
                    }
                    if let Some(first) = sig.args.first() {
                        if let ty::Ref(_, target, m) = *first.layout.ty.kind() {
                            if target == owner
                                && ((!m.is_mut() && sig.ret.layout.ty == tcx.types.bool)
                                    || (m.is_mut()
                                        && name == "replace"
                                        && sig.ret.layout.ty == owner
                                        && sig.args.len() == 2
                                        && sig.args[1].layout.ty == owner))
                            {
                                data.drop_children.insert(id.as_u32());
                            }
                            if target == drop_vectors[0].0
                                && target
                                    .ty_adt_def()
                                    .is_some_and(|d| d.did().krate == did.krate)
                                && ((!m.is_mut() && name == "is_empty")
                                    || (m.is_mut()
                                        && name == "drain"
                                        && sig.args.len() == 2
                                        && sig.args[1].layout.ty.ty_adt_def().is_some_and(|d| {
                                            tcx.is_lang_item(d.did(), rustc_hir::LangItem::RangeFull)
                                        })))
                            {
                                data.drop_vec.insert(id.as_u32(), drop_vectors.iter().flat_map(|(_,path)|path.iter().copied()).collect());
                            }
                        }
                        if name == "into_vec"
                            && matches!(*first.layout.ty.kind(),ty::Adt(d,g) if d.did().krate==did.krate && tcx.is_lang_item(d.did(),rustc_hir::LangItem::OwnedBox) && matches!(*g.type_at(0).kind(),ty::Slice(e) if e==owner))
                            && matches!(*sig.ret.layout.ty.kind(),ty::Adt(d,g) if tcx.is_diagnostic_item(rustc_span::sym::Vec,d.did()) && g.type_at(0)==owner)
                        {
                            data.drop_stack_vec = Some(id.as_u32());
                        }
                    }
                }
                if matches!(args.as_slice(),[Some(Scalar::Ref{bits:32,mutable:false})]){
                    let sig=FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee,ty::List::empty());
                    if let [arg]=&sig.args[..] && let ty::Ref(_,t,rustc_ast::Mutability::Not)=*arg.layout.ty.kind(){
                        data.tuple_readers.insert(id.as_u32(),element_id(t));
                    }
                }
                if let Some(t) = scalar_key
                    && callee.args == instance.args
                    && tcx.parent(callee.def_id()) == tcx.parent(instance.def_id())
                    && let Some(name) = tcx.opt_item_name(callee.def_id())
                    && matches!(name.as_str(), "median3" | "median3_rec")
                    && let sig = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && matches!(*sig.ret.layout.ty.kind(), ty::RawPtr(u, rustc_ast::Mutability::Not) if u == t)
                    && sig.args.len() >= 4
                {
                    let recursive = name.as_str() == "median3_rec";
                    if sig.args[..3].iter().all(|p| match *p.layout.ty.kind() {
                        ty::Ref(_, u, rustc_ast::Mutability::Not) => !recursive && u == t,
                        ty::RawPtr(u, rustc_ast::Mutability::Not) => recursive && u == t,
                        _ => false,
                    }) {
                        data.pivot_calls.insert(id.as_u32(), recursive);
                    }
                }
                if args.contains(&Some(Scalar::Aggregate(8))) || matches!(ret, Returns::Record(..)) {
                    let sig = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty());
                    for (j, a, lane) in argument_plan(&sig.args, &args) {
                        if lane == Some(Scalar::Aggregate(8))
                            && let ty::Ref(_, t, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                        {
                            data.plain_borrows.insert((id.as_u32(), j), element_id(t));
                        }
                    }
                    if !hidden && sig.args.len() == 2
                        && tcx.opt_item_name(callee.def_id()).is_some_and(|s| s.as_str() == "ok_or_else")
                        && let ty::Closure(_, g) = *sig.args[1].layout.ty.kind()
                        && let [capture] = g.as_closure().upvar_tys().as_slice()
                        && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *capture.kind()
                        && let ty::Ref(_, t, rustc_ast::Mutability::Not) = *inner.kind()
                    {
                        data.pair_captures.insert(id.as_u32(), element_id(t));
                    }
                }
                if matches!(ret, Returns::Optional(_, false)) {
                    let sig = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty());
                    if let Some(t) = option_of(sig.ret.layout.ty) {
                        if let ty::Ref(_,pair,rustc_ast::Mutability::Not)=*t.kind()
                            && let ty::Tuple(ts)=*pair.kind() && ts.len()==2 && ts[0]==ts[1]
                            && let Ok(l)=tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(pair))
                            && l.fields.offset(0).bytes()==0 && l.fields.offset(1).bytes()==4 && l.size.bytes()==8 {
                            data.tuple_first.insert(id.as_u32(),element_id(ts[0]));
                        }
                        data.optional_cell_results
                            .insert(id.as_u32(), element_id(t));
                    }
                }
                if args.contains(&Some(Scalar::Opaque)) {
                    let cx=FullyMonomorphizedLayoutCx(tcx);
                    let sig=cx.fn_abi_of_instance(callee,ty::List::empty());
                    for (k,formal) in sig.args.iter().enumerate() {
                        if args.get(k)!=Some(&Some(Scalar::Opaque)) {continue;}
                        let ty::Ref(_,inner,rustc_ast::Mutability::Not)=*formal.layout.ty.kind() else{continue};
                        if let ty::Slice(element)=*inner.kind()
                            && matches!(*element.kind(),ty::Ref(_,_,rustc_ast::Mutability::Not))
                            && args.get(k+1)==Some(&Some(Scalar::Int(64,false)))
                            && explicit.get(k).is_some_and(|p|p.layout.ty==element && p.layout.size.bytes()==8)
                        {data.single_refs.insert((id.as_u32(),k));}
                        if matches!(ret,Returns::Argument) && let Ok(l)=tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
                            && l.is_sized() && matches!(l.size.bytes(),1|2|4|8)
                            && { let mut fields=vec![]; slots(&cx,l,0,48,&mut fields).is_some()
                                && fields.iter().all(|&(_,kind)|matches!(kind,Scalar::Int(..))) } {
                            data.format_cells.insert((id.as_u32(),k),l.size.bytes() as u32);
                        }
                    }
                }
                if matches!(args.as_slice(),[Some(Scalar::DynData(true)),Some(Scalar::VTable),..])
                    && !incoming
                    && let Some(first)=explicit.first()
                    && let ty::Ref(_,owner,rustc_ast::Mutability::Mut)=*first.layout.ty.kind()
                    && matches!(*owner.kind(),ty::Adt(def,_) if def.is_struct() && !def.repr().packed())
                    && let Ok(layout)=tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(owner))
                {
                    let cx=FullyMonomorphizedLayoutCx(tcx);
                    let sig=cx.fn_abi_of_instance(callee,ty::List::empty());
                    for k in 0..layout.fields.count() {
                        let field=layout.field(&cx,k);
                        if field.size.bytes()==16 && field.ty==sig.args[0].layout.ty && matches!(*field.ty.kind(),ty::Ref(_,_,rustc_ast::Mutability::Mut)) {
                            data.dynamic_arguments.entry(id.as_u32()).or_default().insert(layout.fields.offset(k).bytes() as i32);
                        }
                    }
                }
                for pos in 0..2 {
                    if address_calls.iter().any(|&(c,k,cast)| c==callee && k==pos && cast)
                        && !address_calls.iter().any(|&(c,k,cast)| c==callee && k==pos && !cast)
                    { data.address_keys.insert((id.as_u32(),pos)); }
                }
                if callee == instance
                    && let ty::RawPtr(t, rustc_ast::Mutability::Not) = *abi.ret.layout.ty.kind()
                    && matches!(abi.ret.mode, PassMode::Direct(_))
                {
                    for &(k, a, _) in &input_plan {
                        if matches!(a.mode, PassMode::Direct(_)) && a.layout.ty == abi.ret.layout.ty {
                            data.recursive_inputs.insert(k);
                        }
                    }
                    if matches!(ret, Returns::TaggedPointer) && !data.recursive_inputs.is_empty() {
                        data.recursive_record = typed_record(t);
                    }
                }
                if let Some((owner, drop)) = once_owner
                    && callee.def_id() == drop && !hidden
                    && let [Some(Scalar::Closure(layout, Some(true)))] = args.as_slice()
                    && layouts.borrow()[*layout as usize].1 == [(0, Scalar::Opaque), (8, Scalar::Opaque)]
                    && let cleanup = FullyMonomorphizedLayoutCx(tcx)
                        .fn_abi_of_instance(callee, ty::List::empty())
                    && let [arg] = &cleanup.args[..]
                    && matches!(*arg.layout.ty.kind(), ty::Ref(_, t, rustc_ast::Mutability::Mut) if t == owner)
                    && cleanup.ret.layout.ty.is_unit()
                {
                    data.once_cleanup = Some(id.as_u32());
                }
                if tcx.is_lang_item(callee.def_id(),rustc_hir::LangItem::ExchangeMalloc) {
                    for local in mir.local_decls.iter() {
                        let t=instance.instantiate_mir_and_normalize_erasing_regions(tcx,ty::TypingEnv::fully_monomorphized(),ty::EarlyBinder::bind(local.ty));
                        let ty::Adt(def,g)=*t.kind() else{continue};
                        if !tcx.is_lang_item(def.did(),rustc_hir::LangItem::OwnedBox){continue;}
                        let constructor=tcx.is_diagnostic_item(rustc_span::sym::box_new,instance.def_id())
                            && t==abi.ret.layout.ty && matches!(explicit,[input] if g.type_at(0)==input.layout.ty);
                        let array=matches!(*g.type_at(0).kind(),ty::Array(_,n) if matches!(n.try_to_target_usize(tcx),Some(1|2)));
                        if !constructor && !array{continue;}
                        if array
                            && let Ok(l)=tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(g.type_at(0)))
                            && let Some((size,fields))=checked_fields(l)
                            && fields.iter().any(|(_,s)|*s==Scalar::Opaque) {
                            let lane=Scalar::OwnedRecord(intern_record(size,fields));
                            data.box_allocation=Some((id.as_u32(),l.align.abi.bytes() as u32,lane));
                        }
                        if let ty::Adt(def,g)=*t.kind() && tcx.is_lang_item(def.did(),rustc_hir::LangItem::OwnedBox)
                            && (plain(tcx,g.type_at(0),32) || (tcx.is_diagnostic_item(rustc_span::sym::box_new,instance.def_id()) && matches!(params.as_slice(),[Some(Scalar::Int(..))])))
                            && let Ok(l)=tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(g.type_at(0)))
                            && (1..=4080).contains(&l.size.bytes()) {
                            data.plain_alloc.insert(id.as_u32(),(l.size.bytes() as u32,l.align.abi.bytes() as u32));
                        }
                    }
                }
                // Only the standard Box constructor couples an untyped allocation
                // to the complete, by-value T passed in by its caller.
                if tcx.is_lang_item(callee.def_id(), rustc_hir::LangItem::ExchangeMalloc)
                    && tcx.is_diagnostic_item(rustc_span::sym::box_new, instance.def_id())
                    && let [input] = explicit
                    && let ty::Adt(def, g) = *abi.ret.layout.ty.kind()
                    && tcx.is_lang_item(def.did(), rustc_hir::LangItem::OwnedBox)
                    && g.type_at(0) == input.layout.ty
                    && let Some((size, fields)) = checked_fields(input.layout)
                    && fields.iter().any(|(_, s)| *s == Scalar::Opaque)
                    && matches!(params.as_slice(), [Some(Scalar::OwnedRecord(_))] | [Some(Scalar::Opaque)] | [Some(Scalar::Opaque), Some(Scalar::Opaque | Scalar::Int(64,_))] | [Some(Scalar::Int(64,_)),Some(Scalar::Opaque)])
                {
                    let layout = Scalar::OwnedRecord(intern_record(size, fields));
                    data.box_allocation = Some((id.as_u32(), input.layout.align.abi.bytes() as u32, layout));
                }
                if matches!(ret, Returns::Record(..)) {
                    let output = FullyMonomorphizedLayoutCx(tcx)
                        .fn_abi_of_instance(callee, ty::List::empty());
                    if matches!(*output.ret.layout.ty.kind(),ty::Adt(def,_) if def.is_enum())
                        && let Some(node)=descriptor(&mut data,output.ret.layout.ty)
                        && !data.descriptors[node].variant_bytes.is_empty()
                    {data.returned_bytes.insert(id.as_u32(),data.descriptors[node].variant_bytes.clone());}
                    // Try::branch can forward a unique byte slice in Continue.
                    // Only the actual single niche and the live field authorize
                    // the writable view. Break owns the overlapping error.
                    let l = output.ret.layout;
                    if let ty::Adt(def, g) = *l.ty.kind()
                        && tcx.is_diagnostic_item(rustc_span::sym::ControlFlow, def.did())
                        && let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *g.type_at(1).kind()
                        && matches!(*inner.kind(), ty::Slice(t) if t == tcx.types.u8)
                        && l.size.bytes() == 24
                        && let rustc_abi::Variants::Multiple {
                            tag, tag_field, tag_encoding: rustc_abi::TagEncoding::Niche {
                                niche_start, niche_variants, ..
                            }, ..
                        } = &l.variants
                        && matches!(tag.primitive(), rustc_abi::Primitive::Int(rustc_abi::Integer::I64, _))
                        && l.fields.offset((*tag_field).into()).bytes() == 0
                        && niche_variants.start() == niche_variants.end()
                        && let v = *niche_variants.start()
                        && def.variant(v).name.as_str() == "Continue"
                        && l.for_variant(&FullyMonomorphizedLayoutCx(tcx), v).fields.offset(0).bytes() == 8
                        && matches!(&ret, Returns::Record(24, fields) if fields.as_slice() ==
                            [(0, Scalar::Int(64, false)), (8, Scalar::Opaque), (16, Scalar::Int(64, false))])
                    {
                        data.mutable_continuations.insert(id.as_u32(), *niche_start as i64);
                    }
                    if let Some(t)=option_of(output.ret.layout.ty)
                        && let ty::Tuple(ts)=*t.kind() && ts.len()==2 && ts[0]==tcx.types.usize
                        && let ty::Tuple(pair)=*ts[1].kind() && pair.len()==2
                        && pair.iter().all(|p|matches!(*p.kind(),ty::Ref(_,u,rustc_ast::Mutability::Not) if u==tcx.types.u8))
                        && matches!(&ret,Returns::Record(24,f) if f.as_slice()==[(0,Scalar::Int(64,false)),(8,Scalar::Opaque),(16,Scalar::Opaque)])
                    {data.zipped_bytes.insert(id.as_u32());}
                    if let Some(arm) = integer_arm(output.ret.layout) {
                        data.returned_words.insert(id.as_u32(), arm);
                    }
                }
                if tcx.is_diagnostic_item(rustc_span::sym::mem_align_of, callee.def_id())
                    && args.is_empty()
                    && !hidden
                    && let Ok(layout) = tcx.layout_of(
                        ty::TypingEnv::fully_monomorphized().as_query_input(callee.args.type_at(0)))
                    && let Ok(align) = u32::try_from(layout.align.abi.bytes())
                    && align.is_power_of_two()
                {
                    data.alignments.insert(id.as_u32(), align);
                }
                if tcx.is_lang_item(
                    callee.def_id(),
                    rustc_hir::LangItem::PanicMisalignedPointerDereference,
                ) {
                    data.misaligned_panic = Some(id.as_u32());
                }
                if let ty::InstanceKind::DropGlue(_, Some(slice)) = instance.def
                    && let (ty::Slice(element) | ty::Array(element, _)) = *slice.kind()
                    && matches!(callee.def, ty::InstanceKind::DropGlue(_, Some(t)) if t == element)
                    && let [Some(lane @ Scalar::Closure(_, Some(true)))] = args.as_slice()
                {
                    match *slice.kind() {
                        ty::Slice(_)
                            if params == [Some(Scalar::Opaque), Some(Scalar::Int(64, false))] =>
                        {
                            data.drop_element = Some(*lane)
                        }
                        ty::Array(_, _)
                            if matches!(
                                params.as_slice(),
                                [Some(Scalar::Closure(_, Some(true)))]
                            ) =>
                        {
                            data.drop_array = Some(*lane)
                        }
                        _ => {}
                    }
                }
                if matches!(args.as_slice(),[Some(Scalar::Thin(0,false))])
                    && let sig = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee,ty::List::empty())
                    && let [a]=&sig.args[..]
                    && a.layout.ty==sig.ret.layout.ty && matches!(a.mode,PassMode::Direct(_))
                    && let ty::Ref(_,target,rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                    && matches!(*target.kind(),ty::Ref(_,text,rustc_ast::Mutability::Not) if text.is_str())
                {
                    data.record_args.insert((id.as_u32(),0),(Scalar::SliceRef(1),false));
                }
                if let Some((_, count, tables, elements, true)) = kv_owner
                    && tcx
                        .lang_items()
                        .sized_trait()
                        .is_some_and(|d| d.krate == callee.def_id().krate)
                    && tcx
                        .opt_item_name(callee.def_id())
                        .is_some_and(|n| n.as_str() == "get_unchecked_mut")
                    && let sig = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let [array, index] = &sig.args[..sig.args.len() - usize::from(hidden)]
                    && index.layout.ty == tcx.types.usize
                    && let ty::Ref(_, slice, rustc_ast::Mutability::Mut) = *array.layout.ty.kind()
                    && let ty::Slice(elem) = *slice.kind()
                    && matches!(*sig.ret.layout.ty.kind(),ty::Ref(_,r,rustc_ast::Mutability::Mut) if r==elem)
                    && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(elem))
                    && let Some((n, fs)) = checked_fields(l)
                {
                    for side in 0..2 {
                        if elements[side] == elem {
                            data.dying_cells.insert(
                                (id.as_u32(), tables[side].0),
                                (
                                    count,
                                    tables[side],
                                    Scalar::Typed(intern_record(n, fs.clone())),
                                ),
                            );
                        }
                    }
                }
                if let Some(name) = tcx.opt_item_name(callee.def_id()) {
                    let did = callee.def_id();
                    let key = id.as_u32();
                    let cx = FullyMonomorphizedLayoutCx(tcx);
                    let alloc = tcx
                        .lang_items()
                        .owned_box()
                        .is_some_and(|d| d.krate == did.krate);
                    let core = tcx
                        .lang_items()
                        .sized_trait()
                        .is_some_and(|d| d.krate == did.krate);
                    // Only the bucket in the new, guarded table is a write destination.
                    if tcx
                        .opt_item_name(instance.def_id())
                        .is_some_and(|n| n.as_str() == "resize_inner")
                        && tcx.crate_name(did.krate).as_str() == "hashbrown"
                        && let Some(receiver) = explicit.first()
                        && let ty::Ref(_, table, rustc_ast::Mutability::Mut) = *receiver.layout.ty.kind()
                        && let ty::Adt(def, _) = *table.kind()
                        && def.did().krate == did.krate
                        && instance.def_id().krate == did.krate
                        && tcx.item_name(def.did()).as_str() == "RawTableInner"
                        && let sig = cx.fn_abi_of_instance(callee, ty::List::empty())
                    {
                        if name.as_str() == "bucket_ptr"
                            && let [recv, index, width] = &sig.args[..]
                            && matches!(*recv.layout.ty.kind(),ty::Ref(_,t,rustc_ast::Mutability::Not) if t==table)
                            && index.layout.ty == tcx.types.usize
                            && width.layout.ty == tcx.types.usize
                            && matches!(*sig.ret.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Mut) if t==tcx.types.u8)
                        {
                            data.resize_buckets.insert(key);
                        }
                        if name.as_str() == "deref"
                            && let [guard] = &sig.args[..]
                            && let ty::Ref(_, t, rustc_ast::Mutability::Not) = *guard.layout.ty.kind()
                            && let ty::Adt(g, args) = *t.kind()
                            && g.did().krate == did.krate
                            && tcx.item_name(g.did()).as_str() == "ScopeGuard"
                            && args.type_at(0) == table
                            && matches!(*sig.ret.layout.ty.kind(),ty::Ref(_,t,rustc_ast::Mutability::Not) if t==table)
                        {
                            data.resize_guard.insert(key);
                        }
                    }
                    if data.in_place_collect && name.as_str()=="from_parts" && alloc
                        && let sig=cx.fn_abi_of_instance(callee,ty::List::empty())
                        && sig.ret.layout.ty==abi.ret.layout.ty && let [p,len,cap]=&sig.args[..]
                        && let Some(t)=non_null(p.layout.ty)
                        && matches!(*sig.ret.layout.ty.kind(),ty::Adt(v,g) if tcx.is_diagnostic_item(rustc_span::sym::Vec,v.did()) && g.type_at(0)==t)
                        && len.layout.ty==tcx.types.usize && cap.layout.ty==tcx.types.usize
                        && let Ok(l)=tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                        && (1..=4080).contains(&l.size.bytes()){
                        data.owned_parts.insert(key,l.size.bytes() as u32);
                    }
                    if name.as_str() == "from_parts"
                        && alloc
                        && let [recv] = explicit
                        && let ty::Adt(d, g) = *recv.layout.ty.kind()
                        && d.did().krate == did.krate
                        && instance.def_id().krate == did.krate
                        && tcx.item_name(d.did()).as_str() == "IntoIter"
                        && matches!(*abi.ret.layout.ty.kind(),ty::Adt(v,t) if tcx.is_diagnostic_item(rustc_span::sym::Vec,v.did()) && t.type_at(0)==g.type_at(0))
                        && let sig = cx.fn_abi_of_instance(callee, ty::List::empty())
                        && sig.ret.layout.ty == abi.ret.layout.ty
                        && let [p, len, cap] = &sig.args[..]
                        && non_null(p.layout.ty) == Some(g.type_at(0))
                        && len.layout.ty == tcx.types.usize
                        && cap.layout.ty == tcx.types.usize
                        && let Ok(l) =
                            tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(g.type_at(0)))
                        && (1..=4080).contains(&l.size.bytes())
                    {
                        data.owned_parts.insert(key, l.size.bytes() as u32);
                    }
                    if name.as_str()=="get" && core && matches!(ret,Returns::Thin(_))
                        && let sig=cx.fn_abi_of_instance(callee,ty::List::empty())
                        && let [r]=&sig.args[..]
                        && let ty::Ref(_,cell,rustc_ast::Mutability::Not)=*r.layout.ty.kind()
                        && let ty::Adt(def,g)=*cell.kind()
                        && tcx.is_lang_item(def.did(),rustc_hir::LangItem::UnsafeCell)
                        && matches!(*sig.ret.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Mut) if t==g.type_at(0)) {
                        cell_getters.push((key,g.type_at(0)));
                        if let ty::Adt(u,ug)=*g.type_at(0).kind() && u.is_union()
                            && let Some(field)=u.non_enum_variant().fields.iter().next()
                            && let ty::Adt(md,mg)=*field.ty(tcx,ug).kind()
                            && tcx.is_lang_item(md.did(),rustc_hir::LangItem::ManuallyDrop)
                            && let Some(view)=shared_layout(mg.type_at(0))
                            && tcx.crate_name(instance.def_id().krate).as_str()=="std"
                            && tcx.item_name(u.did()).as_str()=="Data" && u.did().krate==instance.def_id().krate {
                            data.cell_payloads.insert(key,view);
                        }
                        if pair_word(g.type_at(0)){data.cell_pointers.insert(key);}
                        else if matches!(ret,Returns::Thin(0)) && let Some(l)=shared_layout(g.type_at(0)){data.guarded_record_results.insert(key,(l,false));data.cell_pointers.insert(key);}
                        else if plain(tcx,g.type_at(0),32){data.writable_vectors.insert(key);}
                    }
                    if name.as_str() == "get"
                        && core
                        && matches!(ret, Returns::Thin(0))
                        && let sig = cx.fn_abi_of_instance(callee, ty::List::empty())
                        && let [r] = &sig.args[..]
                        && let ty::Ref(_, cell, rustc_ast::Mutability::Not) = *r.layout.ty.kind()
                        && let ty::Adt(d, g) = *cell.kind()
                        && tcx.is_lang_item(d.did(), rustc_hir::LangItem::UnsafeCell)
                        && matches!(*sig.ret.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Mut) if t==g.type_at(0))
                        && let Some(kind) = storage_layout(g.type_at(0))
                    {
                        data.cell_get.insert(key, kind);
                    }
                    if name.as_str() == "catch_unwind"
                        && args.as_slice() == [Some(Scalar::Opaque)]
                        && tcx.crate_name(did.krate).as_str() == "std"
                        && instance.def_id().krate == did.krate
                        && let sig = cx.fn_abi_of_instance(callee, ty::List::empty())
                        && let [r] = &sig.args[..]
                        && let ty::Adt(d, g) = *r.layout.ty.kind()
                        && tcx.item_name(d.did()).as_str() == "AssertUnwindSafe"
                        && let Some(fs) = captures_of(g.type_at(0))
                        && let [(0, t)] = fs.as_slice()
                        && let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *t.kind()
                        && let Some(Scalar::Typed(k)) = storage_layout(inner)
                    {
                        args[0] = Some(Scalar::Closure(k, Some(true)));
                    }
                    if name.as_str() == "to_mut"
                        && alloc
                        && matches!(ret, Returns::Thin(0))
                        && let sig = cx.fn_abi_of_instance(callee, ty::List::empty())
                        && let [r] = &sig.args[..]
                        && let ty::Ref(_, cow, rustc_ast::Mutability::Mut) = *r.layout.ty.kind()
                        && matches!(*cow.kind(),ty::Adt(d,_) if d.did().krate==did.krate && tcx.item_name(d.did()).as_str()=="Cow")
                        && let ty::Ref(_, vec, rustc_ast::Mutability::Mut) = *sig.ret.layout.ty.kind()
                        && matches!(*vec.kind(),ty::Adt(d,g) if tcx.is_diagnostic_item(rustc_span::sym::Vec,d.did()) && g.type_at(0)==tcx.types.u8)
                        && let Some(Scalar::Typed(k)) = storage_layout(vec)
                        && storage_layout(cow) == Some(Scalar::Typed(k))
                    {
                        args[0] = Some(Scalar::Closure(k, Some(true)));
                        data.cow_borrows.insert(key);
                    }
                    if name.as_str() == "next"
                        && core
                        && let sig = cx.fn_abi_of_instance(callee, ty::List::empty())
                        && let Some(s) = option_of(sig.ret.layout.ty)
                        && matches!(*s.kind(),ty::Ref(_,inner,rustc_ast::Mutability::Not) if matches!(*inner.kind(),ty::Slice(t) if t==tcx.types.char))
                    {
                        data.char_chunks.insert(key);
                    }
                }
                // Thin lanes carry neither a byte count nor the Rust pointee type.
                // Preserve the operation that justifies each conversion.
                if args.iter().any(|p| matches!(p, Some(Scalar::Thin(..)))) {
                    let did = callee.def_id();
                    let key = id.as_u32();
                    let core = tcx
                        .lang_items()
                        .sized_trait()
                        .is_some_and(|d| d.krate == did.krate);
                    let alloc = tcx
                        .lang_items()
                        .owned_box()
                        .is_some_and(|d| d.krate == did.krate);
                    let sig = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty());
                    let formal = &sig.args[..sig.args.len() - usize::from(hidden)];
                    let method = tcx
                        .opt_item_name(did)
                        .map(|n| n.to_string())
                        .unwrap_or_default();
                    if core && let Some((element, overlap)) = table_copy(callee, formal) {
                        if let [receiver] = explicit {
                            let cx = FullyMonomorphizedLayoutCx(tcx);
                            if !overlap
                                && let ty::Ref(_, owner, rustc_ast::Mutability::Mut) =
                                    *receiver.layout.ty.kind()
                                && let ty::Adt(d, _) = *owner.kind()
                                && d.did().krate == did.krate
                                && tcx.item_name(d.did()).as_str() == "CopyOnDrop"
                                && d.destructor(tcx)
                                    .is_some_and(|dt| dt.did == instance.def_id())
                                && let Ok(l) =
                                    tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(owner))
                                && l.fields.count() == 3
                                && matches!(*l.field(&cx,0).ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Not) if t==element)
                                && matches!(*l.field(&cx,1).ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Mut) if t==element)
                                && l.field(&cx, 2).ty == tcx.types.usize
                            {
                                data.copy_fields
                                    .insert(key, [0, 1, 2].map(|i| l.fields.offset(i).bytes() as i32));
                            }
                            if overlap
                                && let ty::Adt(d, g) = *receiver.layout.ty.kind()
                                && d.did().krate == instance.def_id().krate
                                && tcx
                                    .lang_items()
                                    .owned_box()
                                    .is_some_and(|b| b.krate == d.did().krate)
                                && tcx.item_name(d.did()).as_str() == "IntoIter"
                                && g.type_at(0) == element
                                && matches!(*abi.ret.layout.ty.kind(),ty::Adt(v,t) if tcx.is_diagnostic_item(rustc_span::sym::Vec,v.did()) && t.type_at(0)==element)
                            {
                                data.owned_copy.insert(key);
                            }
                        }

                        data.thin_copies.insert(key);
                    }
                    for (pos, arg, lane) in argument_plan(formal, &args) {
                        let Some(Scalar::Thin(n, write)) = lane else {
                            continue;
                        };
                        let ty = arg.layout.ty;
                        let name = method.as_str();
                        if !write
                            && ((matches!(*ty.kind(), ty::RawPtr(_, rustc_ast::Mutability::Not))
                                && (n == 1 || core || alloc))
                                || (core && non_null(ty).is_some() && name == "as_ptr"))
                        {
                            data.thin_raw.insert((key, pos));
                        }
                        if !core && !alloc {
                            continue;
                        }
                        if core
                            && name == "runtime"
                            && tcx
                                .opt_item_name(instance.def_id())
                                .is_some_and(|n| n.as_str() == "is_null")
                            && n == 1
                        {
                            data.thin_address.insert(key);
                        }
                        if core
                            && name == "add"
                            && matches!(*ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Not) if t==tcx.types.u8)
                        {
                            data.thin_step.insert(key);
                        }
                        if let ty::Ref(_, target, m) = *ty.kind() {
                            if let Some(Scalar::Zst(align, _)) = zst(target, m.is_mut()) {
                                data.empty_pointees.insert((key, pos), align);
                                if !m.is_mut() {
                                    data.thin_raw.insert((key, pos));
                                }
                            }
                            if n == 0
                                && name == "get_mut"
                                && m.is_mut()
                                && let ty::Adt(d, _) = *target.kind()
                                && d.did().krate == did.krate
                                && matches!(tcx.item_name(d.did()).as_str(), "UnsafeCell" | "AtomicPtr")
                                && matches!(
                                    *sig.ret.layout.ty.kind(),
                                    ty::Ref(_, _, rustc_ast::Mutability::Mut)
                                )
                            {
                                data.thin_identity.insert(key);
                            }
                            if n == 0 && matches!(name, "into_iter" | "by_ref" | "borrow") {
                                data.thin_address.insert(key);
                            }
                            if name == "deref"
                                && !m.is_mut()
                                && let ty::Adt(d, _) = *target.kind()
                                && d.did().krate == did.krate
                                && tcx.item_name(d.did()).as_str() == "Arc"
                                && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *sig.ret.layout.ty.kind()
                                && let Ok(l) =
                                    tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
                            {
                                let cx = FullyMonomorphizedLayoutCx(tcx);
                                if matches!(*inner.kind(),ty::Adt(d,_) if d.is_struct() && !d.repr().packed()) {
                                    for i in 0..l.fields.count() {
                                        let field = l.field(&cx, i);
                                        let off = l.fields.offset(i).bytes() as u32;
                                        if matches!(field.backend_repr, rustc_abi::BackendRepr::Scalar(s)
                                        if matches!(s.primitive(),rustc_abi::Primitive::Int(..)))
                                            && matches!(field.size.bytes(), 4 | 8)
                                        {
                                            data.scalar_fields
                                                .insert((key, off, field.size.bytes() as u32));
                                        }
                                        if matches!(*abi.ret.layout.ty.kind(),ty::Ref(_,t,rustc_ast::Mutability::Not) if t==field.ty)
                                        {
                                            data.shared_fields
                                                .insert((key, off), field.size.bytes() as u32);
                                        }
                                        if matches!(*field.ty.kind(),ty::Adt(d,_) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::UnsafeCell))
                                            && let Some(parent) = storage_layout(inner)
                                            && let Some(child) = storage_layout(field.ty)
                                        {
                                            data.shared_cells_at.insert((key, off), (parent, child));
                                        }
                                    }
                                }
                                data.thin_shared.insert(key);
                            }
                        }
                        if n == 0
                            && matches!(
                                name,
                                "cast" | "new_unchecked" | "precondition_check" | "get" | "deref"
                            )
                        {
                            data.thin_address.insert(key);
                        }
                        if n > 0
                            && matches!(
                                name,
                                "read" | "read_unaligned" | "from_raw_parts" | "offset_from"
                            )
                        {
                            data.thin_address.insert(key);
                        }
                    }
                }
                if args.as_slice() == [Some(Scalar::Opaque)]
                    && tcx
                        .opt_item_name(callee.def_id())
                        .is_some_and(|n| n.as_str() == "next")
                    && tcx
                        .lang_items()
                        .sized_trait()
                        .is_some_and(|d| d.krate == callee.def_id().krate)
                    && let sig = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let [arg] = &sig.args[..]
                    && let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *arg.layout.ty.kind()
                    && matches!(*inner.kind(), ty::Ref(_, _, rustc_ast::Mutability::Mut))
                {
                    data.thin_next.insert(id.as_u32());
                }
                // A zero-width transport can still originate in a direct Rust
                // borrow. Keep its pointee and exclusivity for record callers.
                if matches!(args.as_slice(), [Some(Scalar::Thin(0, false))])
                    && let abi = FullyMonomorphizedLayoutCx(tcx)
                        .fn_abi_of_instance(callee, ty::List::empty())
                    && let [a] = &abi.args[..]
                    && matches!(a.mode, PassMode::Direct(_))
                    && let ty::Ref(_, target, m) = *a.layout.ty.kind()
                    && let Ok(layout) = tcx.layout_of(
                        ty::TypingEnv::fully_monomorphized().as_query_input(target))
                    && let Some((size, fields)) = checked_fields(layout)
                {
                    let lane = Scalar::Typed(intern_record(size, fields));
                    data.record_args.entry((id.as_u32(), 0)).or_insert((lane, m.is_mut()));
                    if kv_owner.is_some_and(|v| v.4)
                        && m.is_mut()
                        && tcx
                            .lang_items()
                            .owned_box()
                            .is_some_and(|b| b.krate == callee.def_id().krate)
                        && tcx
                            .opt_item_name(callee.def_id())
                            .is_some_and(|s| s.as_str() == "as_leaf_dying")
                        && let ty::Adt(def, g) = *target.kind()
                        && def.did().krate == callee.def_id().krate
                        && def.is_struct()
                        && tcx.item_name(def.did()).as_str() == "NodeRef"
                        && size == 16
                        && let Some(ptr) = def.non_enum_variant().fields.iter().nth(1)
                        && let Some(leaf) = non_null(ptr.ty(tcx, g))
                        && matches!(*abi.ret.layout.ty.kind(),ty::Ref(_,t,rustc_ast::Mutability::Mut) if t==leaf)
                        && let Scalar::Typed(record) = lane
                    {
                        args[0] = Some(Scalar::Closure(record, Some(true)));
                    }
                    // NodeRef::len_mut returns a field of the separately
                    // allocated leaf. The receiver itself may be nested in
                    // Handle, with its pointer tag at a different offset.
                    if m.is_mut()
                        && matches!(ret, Returns::Thin(_))
                        && matches!(*abi.ret.layout.ty.kind(),ty::Ref(_,t,rustc_ast::Mutability::Mut) if t==tcx.types.u16)
                        && tcx
                            .lang_items()
                            .owned_box()
                            .is_some_and(|b| b.krate == callee.def_id().krate)
                        && tcx
                            .opt_item_name(callee.def_id())
                            .is_some_and(|s| s.as_str() == "len_mut")
                        && let ty::Adt(def, g) = *target.kind()
                        && def.did().krate == callee.def_id().krate
                        && def.is_struct()
                        && tcx.item_name(def.did()).as_str() == "NodeRef"
                        && tcx
                            .inherent_impl_of_assoc(callee.def_id())
                            .is_some_and(|imp| tcx.type_of(imp).instantiate_identity().ty_adt_def() == Some(def))
                        && size == 16
                        && let Some(ptr) = def.non_enum_variant().fields.iter().nth(1)
                        && let Some(leaf) = non_null(ptr.ty(tcx, g))
                        && let Some(node) = leaf.ty_adt_def()
                        && node.did().krate == def.did().krate
                        && tcx.item_name(node.did()).as_str() == "LeafNode"
                        && let Scalar::Typed(record) = lane
                    {
                        args[0] = Some(Scalar::Closure(record, Some(true)));
                        data.scalar_reborrows.insert(id.as_u32(), 16);
                    }
                }
                // Only core's pointer arithmetic is pure. A user function
                // with the same ABI could dereference its *mut argument.
                if matches!(ret, Returns::RawStep(..))
                    && tcx.lang_items().sized_trait()
                        .is_some_and(|core| core.krate == callee.def_id().krate)
                    && tcx.opt_item_name(callee.def_id())
                        .is_some_and(|m| matches!(m.as_str(), "add" | "sub" | "offset"))
                    && let owner = tcx.parent(callee.def_id())
                    && matches!(tcx.def_kind(owner), rustc_hir::def::DefKind::Impl { .. })
                    && matches!(tcx.type_of(owner).instantiate_identity().kind(), ty::RawPtr(..))
                {
                    data.pointer_steps.insert(id.as_u32());
                }
                if args.iter().any(|p| matches!(p, Some(Scalar::Typed(_) | Scalar::Closure(_, Some(_))))) {
                    let abi = FullyMonomorphizedLayoutCx(tcx)
                        .fn_abi_of_instance(callee, ty::List::empty());
                    let explicit = &abi.args[..abi.args.len() - usize::from(hidden)];
                    for (index, a, lane) in argument_plan(explicit, &args) {
                        if matches!(lane, Some(Scalar::Closure(_, Some(true))))
                            && let ty::Ref(_, t, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
                        {
                            data.mutable_records.insert((id.as_u32(), index), element_id(t));
                        } else if matches!(lane, Some(Scalar::Typed(_) | Scalar::Closure(_, Some(false))))
                            && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                            && matches!(*inner.kind(), ty::Adt(def, _) if def.is_enum())
                        {
                            let kind = element_id(inner);
                            data.shared_enum_args.insert((id.as_u32(), index), kind);
                            if index == 1 && !hidden && optional_bytes(inner)
                                && matches!(explicit, [a, b] if a.layout.ty == b.layout.ty)
                                && abi.ret.layout.ty == tcx.types.bool
                                && tcx.crate_name(callee.def_id().krate).as_str() == "core"
                                && tcx.opt_item_name(callee.def_id()) == Some(rustc_span::sym::eq)
                                && tcx.opt_associated_item(callee.def_id())
                                    .and_then(|a| a.trait_item_def_id())
                                    .and_then(|id| tcx.trait_of_assoc(id)) == tcx.lang_items().eq_trait()
                            {
                                data.optional_byte_eq.insert(id.as_u32());
                            }
                            if index == 1
                                && let Some(lane) = lane
                                && data.promoted_tags.values().any(|&(ty, _, _)| ty == kind)
                                && matches!(explicit, [a, b] if a.layout.ty == b.layout.ty)
                                && abi.ret.layout.ty == tcx.types.bool
                                && tcx.opt_associated_item(callee.def_id())
                                    .and_then(|a| a.trait_item_def_id())
                                    .and_then(|id| tcx.trait_of_assoc(id))
                                    .or_else(|| tcx.trait_of_assoc(callee.def_id()))
                                    == tcx.lang_items().eq_trait()
                            {
                                data.tag_comparisons.insert(id.as_u32(), lane);
                            }
                        }
                    }
                }
                if args.contains(&Some(Scalar::Opaque))
                    && !matches!(ret, Returns::Opaque { .. } | Returns::NonNull { .. })
                {
                    let abi = FullyMonomorphizedLayoutCx(tcx)
                        .fn_abi_of_instance(callee, ty::List::empty());
                    let explicit = &abi.args[..abi.args.len() - usize::from(hidden)];
                    if !hidden && drop_tail(explicit, &args) {
                        data.drop_consumers.insert(link_name(callee, symbol, &ret));
                    }
                    let all_sources = |pos, kind| {
                        let mut sites = comparison_sources
                            .iter()
                            .filter(|&&(c, k, _)| c == callee && k == pos)
                            .peekable();
                        sites.peek().is_some() && sites.all(|&(_, _, s)| s == Some(kind))
                    };
                    let proven_field = |k| all_sources(k, BorrowSource::DirectField);
                    // Only core's reference comparison can use temporary
                    // projections. An existing peer keeps its original cell.
                    let def = callee.def_id();
                    let core_eq = !data.drop_glue
                        && !hidden
                        && explicit.len() == 2
                        && abi.ret.layout.ty == tcx.types.bool
                        && tcx.crate_name(def.krate).as_str() == "core"
                        && tcx.opt_item_name(def) == Some(rustc_span::sym::eq)
                        && tcx
                            .opt_associated_item(def)
                            .and_then(|a| a.trait_item_def_id())
                            .and_then(|id| tcx.trait_of_assoc(id))
                            == tcx.lang_items().eq_trait();
                    if core_eq && !data.promoted_arrays.is_empty()
                        && let [left, right] = explicit
                        && let ty::Ref(_, first, rustc_ast::Mutability::Not) = *left.layout.ty.kind()
                        && let ty::Ref(_, slice, rustc_ast::Mutability::Not) = *first.kind()
                        && matches!(*slice.kind(), ty::Slice(e) if e == tcx.types.u8)
                        && let ty::Ref(_, second, rustc_ast::Mutability::Not) = *right.layout.ty.kind()
                        && let Some(len) = byte_array_len(second)
                    {
                        data.array_comparisons.insert(id.as_u32(), len);
                    }
                    let reference_eq = core_eq && args.as_slice() == [Some(Scalar::Opaque); 2];
                    let comparison = if reference_eq
                        && let [left, right] = explicit
                        && left.layout.ty == right.layout.ty
                        && let ty::Ref(_, cell, rustc_ast::Mutability::Not) = *left.layout.ty.kind()
                        && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *cell.kind()
                        && inner.is_freeze(tcx, ty::TypingEnv::fully_monomorphized())
                        && (0..2).all(|k| proven_field(k) || all_sources(k, BorrowSource::Existing))
                    {
                        Some(inner)
                    } else {
                        None
                    };
                    for (index, a, lane) in argument_plan(explicit, &args) {
                        // NonNull is passed by value regardless of its position
                        // after an indirect receiver or a pair of CLIF words.
                        if lane == Some(Scalar::Opaque)
                            && non_null(a.layout.ty).is_some()
                            && pointer_lanes(a, true).is_some_and(|p| p.as_slice() == [Scalar::Opaque])
                        {
                            data.tagged_values.insert((id.as_u32(), index));
                        }
                        if matches!(a.layout.ty.kind(), ty::Closure(..))
                            && matches!(a.mode, PassMode::Pair(..) | PassMode::Direct(_))
                            && let Some(fields) = captures_of(a.layout.ty)
                        {
                            for (off, t) in fields {
                                let ty::Ref(_, inner, access) = *t.kind() else {
                                    continue;
                                };
                                if !matches!(off, 0 | 8) || off + 8 > a.layout.size.bytes() {
                                    continue;
                                }
                                if !access.is_mut()
                                    && let ty::RawPtr(node, access) = *inner.kind()
                                    && ((!access.is_mut() && parent_link(node).is_some() && compact_cell(inner))
                                        || input_plan.iter().any(|&(_,src,p)|src.layout.ty==inner && matches!(p,Some(Scalar::Thin(..)))))
                                {
                                    data.compact_args.insert((id.as_u32(), index + (off/8) as usize));
                                }
                                // A captured reference may itself point at a reference input.
                                if matches!(inner.kind(), ty::Ref(..)) {
                                    for &(input, src, lane) in &input_plan {
                                        if cell_input(src, lane, inner) {
                                            data.cell_inputs.insert((id.as_u32(), index + (off/8) as usize, input));
                                        }
                                    }
                                }
                                if access.is_mut() { continue; }
                                let capture = if matches!(*inner.kind(), ty::Ref(_, s, rustc_ast::Mutability::Not) if s.is_str()) {
                                    Scalar::SliceRef(1)
                                } else if let Some(lane @ Scalar::Ref { mutable: false, .. }) = scalar_ref(t) {
                                    lane
                                } else if plain(tcx, inner, 32)
                                    && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
                                    && l.is_sized() && (1..=4080).contains(&l.size.bytes())
                                {
                                    Scalar::Aggregate(l.size.bytes() as u32)
                                } else {
                                    continue;
                                };
                                data.capture_args.insert((id.as_u32(), index + (off / 8) as usize), capture);
                            }
                        }
                        // Only a pointer niche at offset zero can consume a scalar zero.
                        if matches!(a.mode, PassMode::Direct(_) | PassMode::Pair(..))
                            && (matches!(*a.layout.ty.kind(), ty::RawPtr(..))
                                || matches!(
                                 a.layout.variants,
                                 rustc_abi::Variants::Multiple {
                                     tag_encoding: rustc_abi::TagEncoding::Niche { niche_start: 0, .. },
                                     tag, tag_field, ..
                                 } if matches!(tag.primitive(), rustc_abi::Primitive::Pointer(_))
                                     && a.layout.fields.offset(tag_field.into()).bytes() == 0
                                ))
                        {
                            data.nullable_args.insert((id.as_u32(), index));
                        }
                        // Ignored arguments consume no CLIF lane. Use the same
                        // physical index for pointer permission and ZST alignment.
                        if matches!(a.mode, PassMode::Direct(_))
                            && let ty::RawPtr(inner, m) = *a.layout.ty.kind()
                        {
                            let key = (id.as_u32(), index);
                            data.pointer_args.insert(key, m.is_mut());
                            if let Some(Scalar::Zst(align, _)) = zst(inner, m.is_mut()) {
                                data.empty_pointees.insert(key, align);
                            }
                        }
                        if lane != Some(Scalar::Opaque) {
                            continue;
                        }
                        if matches!(a.layout.ty.kind(),ty::Closure(..)) && let Some(fields)=captures_of(a.layout.ty) {
                            for (at,t) in fields {
                                if matches!(t.kind(),ty::Ref(..)) && at%8==0 {
                                    data.record_captures.insert((id.as_u32(),index+(at/8) as usize));
                                }
                            }
                        }
                        let key = (id.as_u32(), index);
                        if let Some((t, read, reference)) = receiver_target(a) {
                            if reference
                                && read
                                && matches!(a.layout.ty.kind(), ty::Closure(..))
                                && matches!(*t.kind(),ty::Adt(d,_) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::FormatArguments))
                            {
                                data.format_captures.insert(key);
                            }
                            if reference
                                && !read
                                && let ty::Ref(_, inner, rustc_ast::Mutability::Mut) = *t.kind()
                                && referenced_layout(inner).is_some()
                                && let Some(child) = descriptor(&mut data, inner)
                            {
                                data.mutable_cells.insert(key, child);
                            } else if reference && read && compact_cell(t) {
                                data.compact_args.insert(key);
                                // At each reference comparison require a pair of
                                // shared borrows of the exact MIR field type.
                                // A transmute cannot supply this proof.
                                if !matches!(t.kind(),ty::Ref(..))
                                    || (reference_eq && explicit.iter().position(|src|std::ptr::eq(src,a)).is_some_and(proven_field))
                                {
                                    data.transport_cells.insert(key);
                                }
                                // A shared field with sidecars may travel in place only if
                                // the caller has the same relative tag locations.
                                if let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *t.kind()
                                    && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
                                    && l.is_sized() && l.size.bytes() <= 4080
                                {
                                    let pos = explicit.iter().position(|src| std::ptr::eq(src, a));
                                    let wrapped = reference_eq && pos.is_some_and(|k| all_sources(k, BorrowSource::StringWrapper));
                                    let proven = pos.is_some_and(proven_field)
                                        || wrapped
                                        || (reference_eq && pos.is_some_and(|k| all_sources(k, BorrowSource::UniqueField)));
                                    if wrapped {
                                        data.compact_strings.insert(key);
                                    }
                                    // An integer-only arm may overlap a protected arm.
                                    // Preserve its field map for a checked variant read.
                                    if comparison == Some(inner) && plain(tcx, inner, 32) && l.size.bytes() > 0
                                        && let Some((size, fields)) = checked_fields(l)
                                        && fields.iter().all(|(_, k)| matches!(k, Scalar::Int(..)))
                                    {
                                        let lane = Scalar::Typed(intern_record(size, fields));
                                        data.shared_cells.insert(key, (size, Some(lane)));
                                    } else if l.size.bytes() > 0 && plain(tcx, inner, 32) {
                                        data.optional_cell_args.insert(key, element_id(t));
                                        data.shared_cells.insert(key, (l.size.bytes() as u32, None));
                                    } else if proven {
                                        if l.size.bytes() == 0 {
                                            data.shared_cells.insert(key, (0, None));
                                        } else if let Some(layout) = referenced_layout(inner) {
                                            data.shared_cells.insert(key, (l.size.bytes() as u32, Some(layout)));
                                        }
                                    }
                                }
                            } else if let Some(layout) = referenced_layout(t) {
                                data.record_args.insert(key, (layout, !read));
                            }
                            // A guard borrows the live payload, not the enclosing enum.
                            if let ty::Ref(_, target, rustc_ast::Mutability::Not) = *a.layout.ty.kind() {
                                for &(input, src, _) in &input_plan {
                                    if matches!(src.mode, PassMode::Direct(_))
                                        && niche_payload(&FullyMonomorphizedLayoutCx(tcx), src.layout) == Some(target)
                                    {
                                        data.payload_borrows.insert((id.as_u32(), index, input));
                                    }
                                }
                            }
                            // A reference argument can be reborrowed through a local
                            // cell only for the same monomorphized inner reference.
                            if reference && matches!(t.kind(), ty::Ref(..))
                                && (read || data.mutable_cells.contains_key(&key)
                                    || matches!(*t.kind(), ty::Ref(_,_,rustc_ast::Mutability::Mut)))
                            {
                                for &(input, src, lane) in &input_plan {
                                    if cell_input(src, lane, t) {
                                        data.cell_inputs.insert((id.as_u32(), index, input));
                                    }
                                }
                            }
                        }
                    }
                    // Derived equality can borrow a shared DST field twice.
                    // Keep only offsets whose every live byte-view path has
                    // this exact field type, before CLIF erases the wrapper.
                    if reference_eq
                        && let [a, b] = explicit
                        && a.layout.ty == b.layout.ty
                        && let ty::Ref(_, cell, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                        && let ty::Ref(_, field, rustc_ast::Mutability::Not) = *cell.kind()
                        && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *field.kind()
                        && inner.is_freeze(tcx, ty::TypingEnv::fully_monomorphized())
                        && let Some(tail) = slice_tail(tcx, inner)
                        && matches!(*tail.kind(), ty::Slice(e) if e == tcx.types.u8)
                        && (0..2).all(|k| {
                            let mut sites = comparison_sources.iter()
                                .filter(|&&(c, p, _)| c == callee && p == k).peekable();
                            sites.peek().is_some() && sites.all(|&(_, _, source)|
                                matches!(source, Some(BorrowSource::DirectField | BorrowSource::UniqueField)))
                        })
                    {
                        for &node in data.input_descriptors.values() {
                            if let Some(fields) = field_paths.borrow().get(&(node, field)) {
                                for (&at, paths) in &data.descriptors[node].variant_bytes {
                                    if paths.iter().all(|path| {
                                        fields.iter().any(|(off, p)| *off == at && p == path)
                                    }) {
                                        data.comparison_slices.insert((id.as_u32(), node, at));
                                    }
                                }
                            }
                        }
                        if data.comparison_slices.iter().any(|&(key, _, _)| key == id.as_u32()) {
                            let lane = Scalar::SliceRef(1);
                            for k in 0..2 {
                                data.shared_cells.insert((id.as_u32(), k), (16, Some(lane)));
                            }
                            data.compact_eq.insert(id.as_u32(), lane);
                        }
                    }
                    // Only the field needs staging when the peer is an
                    // existing cell or a fresh wrapper around &str. In mixed
                    // comparisons the two layouts are independently typed.
                    if reference_eq {
                        for peer in 0..2 {
                            let k = 1 - peer;
                            let existing = comparison.is_some() && all_sources(peer, BorrowSource::Existing);
                            let fresh = data.compact_strings.contains(&(id.as_u32(), peer));
                            if (existing || fresh)
                                && (proven_field(k) || all_sources(k, BorrowSource::UniqueField))
                                && let ty::Ref(_, cell, rustc_ast::Mutability::Not) = *explicit[k].layout.ty.kind()
                                && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *cell.kind()
                                && inner.is_freeze(tcx, ty::TypingEnv::fully_monomorphized())
                                && let Some(&(_, Some(lane @ Scalar::Typed(_)))) =
                                    data.shared_cells.get(&(id.as_u32(), k))
                            {
                                data.comparison_peer.insert(id.as_u32(), peer);
                                data.compact_eq.insert(id.as_u32(), lane);
                            }
                        }
                    }
                    if let Some(inner) = comparison
                        && !data.compact_eq.contains_key(&id.as_u32())
                        && let Some(&(size, Some(lane @ Scalar::Typed(_)))) = data.shared_cells.get(&(id.as_u32(), 0))
                        && data.shared_cells.get(&(id.as_u32(), 1)) == Some(&(size, Some(lane)))
                    {
                        // A direct enum may carry the same T in several arms.
                        // Retain every matching discriminant at the exact offset.
                        let cx = FullyMonomorphizedLayoutCx(tcx);
                        for &(idx, src, _) in &input_plan {
                            let ty::Ref(_, owner, _) = *src.layout.ty.kind() else {
                                continue;
                            };
                            let ty::Adt(def, _) = *owner.kind() else { continue };
                            let Ok(root) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(owner))
                            else {
                                continue;
                            };
                            if !def.is_enum() || def.repr().packed() || !root.is_sized() || root.size.bytes() > 4080 {
                                continue;
                            }
                            let rustc_abi::Variants::Multiple {
                                tag,
                                tag_field,
                                variants,
                                tag_encoding,
                            } = &root.variants
                            else {
                                continue;
                            };
                            let rustc_abi::Primitive::Int(i, _) = tag.primitive() else {
                                continue;
                            };
                            let at = root.fields.offset((*tag_field).into()).bytes() as u32;
                            for (v, _) in variants.iter_enumerated() {
                                let (values, equal) = match tag_encoding {
                                    rustc_abi::TagEncoding::Direct => {
                                        (vec![def.discriminant_for_variant(tcx, v).val], true)
                                    }
                                    rustc_abi::TagEncoding::Niche {
                                        niche_start,
                                        niche_variants,
                                        untagged_variant,
                                    } if v == *untagged_variant => {
                                        let count = niche_variants.end().as_u32() - niche_variants.start().as_u32();
                                        if count > 31 {
                                            continue;
                                        }
                                        (
                                            (0..=count)
                                                .map(|n| {
                                                    niche_start.wrapping_add(n as u128) & i.size().unsigned_int_max()
                                                })
                                                .collect(),
                                            false,
                                        )
                                    }
                                    rustc_abi::TagEncoding::Niche {
                                        niche_start,
                                        niche_variants,
                                        untagged_variant,
                                    } if niche_variants.contains(&v) && v != *untagged_variant => (
                                        vec![
                                            niche_start
                                                .wrapping_add((v.as_u32() - niche_variants.start().as_u32()) as u128)
                                                & i.size().unsigned_int_max(),
                                        ],
                                        true,
                                    ),
                                    _ => continue,
                                };
                                if values.iter().any(|&v| v > 2047) || i.size().bytes() > 8 {
                                    continue;
                                }
                                let arm = root.for_variant(&cx, v);
                                for j in 0..arm.fields.count() {
                                    if arm.field(&cx, j).ty == inner {
                                        let off = arm.fields.offset(j).bytes() as u32;
                                        data.compact_variants
                                            .entry((id.as_u32(), idx, off))
                                            .or_default()
                                            .extend(
                                                values
                                                    .iter()
                                                    .map(|&v| (at, i.size().bytes() as u8, v as i32, equal)),
                                            );
                                    }
                                }
                            }
                        }
                        data.compact_eq.insert(id.as_u32(), lane);
                    }
                }
                if !hidden && matches!(args.as_slice(), [Some(Scalar::Opaque)]|[Some(Scalar::Opaque),Some(Scalar::Int(64,false))])
                    && matches!(&ret, Returns::Scalars(v) if v.is_empty())
                    && tcx.is_diagnostic_item(rustc_span::sym::mem_forget, callee.def_id())
                {
                    data.forget_values.insert(id.as_u32());
                }
                if let Some(name) = tcx.opt_item_name(callee.def_id())
                    && matches!(
                        name.as_str(),
                        "get_unchecked" | "assume_init_read" | "as_internal_ptr" | "as_leaf_ptr"
                    )
                {
                    let cx = FullyMonomorphizedLayoutCx(tcx);
                    let abi = cx.fn_abi_of_instance(callee, ty::List::empty());
                    let explicit = &abi.args[..abi.args.len() - usize::from(hidden)];
                    let core = tcx
                        .lang_items()
                        .sized_trait()
                        .is_some_and(|tr| tr.krate == callee.def_id().krate);
                    if core
                        && name.as_str() == "get_unchecked"
                        && let [a, index] = explicit
                        && index.layout.ty == tcx.types.usize
                        && let ty::Ref(_, slice, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                        && let ty::Slice(elem) = *slice.kind()
                        && protected_element(elem)
                        && matches!(*abi.ret.layout.ty.kind(),ty::Ref(_,e,rustc_ast::Mutability::Not) if e==elem)
                    {
                        data.pointer_indices.insert(id.as_u32(), element_id(elem));
                    }
                    if core
                        && name.as_str() == "assume_init_read"
                        && let [a] = explicit
                        && let ty::Ref(_, elem, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                        && protected_element(elem)
                        && matches!(*elem.kind(),ty::Adt(_,g) if g.type_at(0)==abi.ret.layout.ty)
                        && abi.ret.layout.size.bytes() == 8
                    {
                        data.pointer_reads.insert(id.as_u32(), element_id(elem));
                    }
                    // parent_link checks the concrete LeafNode and its u16 length.
                    if name.as_str() == "as_leaf_ptr"
                        && tcx
                            .opt_item_name(instance.def_id())
                            .is_some_and(|n| n.as_str() == "len")
                        && instance.def_id().krate == callee.def_id().krate
                        && let [recv] = explicit
                        && node_receiver == Some(recv.layout.ty)
                        && matches!(
                            *recv.layout.ty.kind(),
                            ty::Ref(_, _, rustc_ast::Mutability::Not)
                        )
                        && let Some((_, _, Some(anka_vcode_probe::AllocOp::Bytes(anka_vcode_probe::ByteOp::RawPtr)))) =
                            pointer_transport(callee, hidden, explicit, &abi.ret, true)
                        && let ty::RawPtr(node, _) = *abi.ret.layout.ty.kind()
                        && parent_link(node).is_some()
                        && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(node))
                        && let Ok(at) = i32::try_from(l.fields.offset(2).bytes())
                    {
                        data.leaf_lengths.insert(id.as_u32(), at);
                    }
                    // Reuse the existing alloc projection proof. A user function
                    // returning the same raw pointer type confers no such view.
                    if name.as_str() == "as_leaf_ptr"
                        && tcx.opt_item_name(instance.def_id()).is_some_and(|n| n.as_str() == "ascend")
                        && instance.def_id().krate == callee.def_id().krate
                        && matches!(params.as_slice(), [Some(Scalar::Opaque), Some(Scalar::Int(64, false))])
                        && let [recv] = explicit
                        && matches!(*recv.layout.ty.kind(), ty::Ref(_, t, rustc_ast::Mutability::Not)
                            if node_receiver == Some(t))
                        && let Some((_, _, Some(anka_vcode_probe::AllocOp::Bytes(anka_vcode_probe::ByteOp::RawPtr)))) =
                            pointer_transport(callee, hidden, explicit, &abi.ret, true)
                        && let ty::RawPtr(node, _) = *abi.ret.layout.ty.kind()
                        && let Some((_, tag, _)) = parent_link(node)
                    {
                        data.parent_links.insert(id.as_u32(), tag);
                    }
                    if name.as_str() == "as_internal_ptr"
                        && let Some((
                            _,
                            _,
                            Some(anka_vcode_probe::AllocOp::Bytes(anka_vcode_probe::ByteOp::RawPtr)),
                        )) = pointer_transport(callee, hidden, explicit, &abi.ret, true)
                        && let ty::RawPtr(owner, _) = *abi.ret.layout.ty.kind()
                        && let Some((size, fields, offset, count, elem)) = pointer_table(owner)
                    {
                        data.pointer_array(id.as_u32(), size, &fields, offset, count, element_id(elem));
                    }
                }
                // A direct &mut owner establishes the same embedded table as
                // the checked raw projection and permits a mutable reborrow.
                if matches!(ret, Returns::Thin(0) | Returns::TaggedPointer)
                    && let result = &FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty()).ret
                    && matches!(result.mode, PassMode::Direct(_))
                    && let ty::Ref(_, owner, rustc_ast::Mutability::Mut) = *result.layout.ty.kind()
                    && let Some((size, fields, offset, count, elem)) = pointer_table(owner)
                {
                    data.pointer_array(id.as_u32(), size, &fields, offset, count, element_id(elem));
                    if let Some(array) = data.pointer_arrays.get_mut(&id.as_u32()) {
                        array.mutable = true;
                    }
                }
                // A core array-to-slice reborrow returns the original base
                // and count. It never loads an element or its sidecar.
                if data.record_args.contains_key(&(id.as_u32(), 0))
                    && tcx.lang_items().sized_trait().is_some_and(|tr| tr.krate == callee.def_id().krate)
                    && tcx.opt_item_name(callee.def_id()).is_some_and(|n| matches!(n.as_str(), "as_mut_slice" | "index_mut"))
                    && let abi = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let Some(first) = abi.args.first()
                    && let ty::Ref(_, array, rustc_ast::Mutability::Mut) = *first.layout.ty.kind()
                    && let ty::Array(elem, _) = *array.kind()
                    && matches!(*elem.kind(), ty::Adt(d, _) if tcx.is_lang_item(d.did(), rustc_hir::LangItem::MaybeUninit))
                    && let ty::Ref(_, slice, rustc_ast::Mutability::Mut) = *abi.ret.layout.ty.kind()
                    && matches!(*slice.kind(), ty::Slice(t) if t == elem)
                    && abi.args[..abi.args.len()-usize::from(hidden)].iter().skip(1).all(|a| matches!(*a.layout.ty.kind(), ty::Adt(d, _) if d.did().krate == callee.def_id().krate))
                {
                    if protected_element(elem) && single_result != Some(elem)
                        && let Ok(layout) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(array))
                        && layout.size.bytes() == layout.fields.count() as u64 * 8
                    {
                        data.pointer_table_arrays.insert(id.as_u32(), (element_id(elem), layout.fields.count() as u32));
                    }
                    if single_result != Some(elem)
                        && let Some(kind) = move_element(elem).filter(|e| e.projection().is_some())
                        && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(array))
                        && l.size.bytes() > 0 && l.size.bytes() <= 4080
                    {
                        if !array_sources.contains(&(callee, true)) || array_sources.contains(&(callee, false)) {
                            fail("unverified protected array borrow");
                        }
                        data.record_arrays.insert(id.as_u32(), (l.fields.count() as u32, kind));
                    }
                    data.array_reborrows.insert(id.as_u32());
                }
                // NonNull::as_ptr forwards a tag without granting byte access.
                if matches!(args.as_slice(),[Some(Scalar::Opaque)]) && matches!(ret,Returns::Opaque{borrow:None,..})
                    && tcx.opt_item_name(callee.def_id()).is_some_and(|m|m.as_str()=="as_ptr")
                    && tcx.get_diagnostic_item(rustc_span::sym::NonNull).is_some_and(|nn|nn.krate==callee.def_id().krate)
                    && let abi=FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee,ty::List::empty())
                    && let [a]=&abi.args[..] && non_null(a.layout.ty).is_some()
                {data.tagged_values.insert((id.as_u32(), 0));}
                if matches!(ret, Returns::Thin(0) | Returns::TaggedPointer)
                    && let abi = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let ty::Ref(_, target, mode) = *abi.ret.layout.ty.kind()
                    && (mode.is_mut()
                        || matches!(*target.kind(),ty::Adt(d,_) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::MaybeUninit)))
                    && let Some(layout) = storage_layout(target)
                {
                    data.guarded_record_results
                        .insert(id.as_u32(), (layout, mode.is_mut()));
                }
                if matches!(ret, Returns::TaggedPair)
                    && tcx
                        .opt_item_name(callee.def_id())
                        .is_some_and(|n| n.as_str() == "kv_mut")
                    && tcx
                        .opt_item_name(instance.def_id())
                        .is_some_and(|n| n.as_str() == "replace_kv")
                    && callee.def_id().krate == instance.def_id().krate
                    && let sig = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let Some((_, _, tables, _, false)) = kv_layout(callee, &sig.args, &sig.ret)
                    && explicit.first().map(|a| a.layout.ty) == Some(sig.args[0].layout.ty)
                {
                    data.kv_tables.insert(id.as_u32(), tables);
                }
                // A tagged pair may carry references in either register. For
                // Option<(A,B)> only the niche lane proves its own presence.
                if matches!(ret, Returns::TaggedPair | Returns::Scalars(_))
                    && let cx = FullyMonomorphizedLayoutCx(tcx)
                    && let abi = cx.fn_abi_of_instance(callee, ty::List::empty())
                    && matches!(abi.ret.mode, PassMode::Pair(..))
                    && abi.ret.layout.size.bytes() == 16
                {
                    use rustc_abi::{TagEncoding, Variants};
                    let l = abi.ret.layout;
                    let pair = match &l.variants {
                        Variants::Single { .. } => Some((l, None)),
                        Variants::Multiple {
                            tag_encoding:
                                TagEncoding::Niche {
                                    untagged_variant,
                                    niche_start: 0,
                                    ..
                                },
                            tag_field,
                            tag,
                            ..
                        } if matches!(*l.ty.kind(),ty::Adt(d,_) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::Option))
                            && matches!(tag.primitive(), rustc_abi::Primitive::Pointer(_)) =>
                        {
                            let inner = l.for_variant(&cx, *untagged_variant);
                            Some((
                                inner.field(&cx, 0),
                                Some(l.fields.offset((*tag_field).into()).bytes()),
                            ))
                        }
                        _ => None,
                    };
                    if let Some((pair, niche)) = pair
                        && matches!(pair.ty.kind(), ty::Tuple(..))
                        && pair.size.bytes() == 16
                    {
                        for i in 0..pair.fields.count() {
                            let off = pair.fields.offset(i).bytes();
                            let field = pair.field(&cx, i);
                            if matches!(off, 0 | 8)
                                && niche.is_none_or(|n| n == off)
                                && field.size.bytes() == 8
                                && let ty::Ref(_, target, m) = *field.ty.kind()
                                && let Some(layout) = storage_layout(target).or_else(||{
                                    let ty::Tuple(ts)=*target.kind() else{return None};
                                    if !m.is_mut() || ts.len()!=2 || ts[0]!=ts[1] || !plain(tcx,target,32){return None;}
                                    let l=tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(target)).ok()?;
                                    let (size,fields)=checked_fields(l)?;
                                    Some(Scalar::Typed(intern_record(size,fields)))
                                })
                            {
                                if !m.is_mut() && let ty::Adt(def, _) = *target.kind()
                                    && def.is_struct() && !def.repr().packed()
                                    && let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(target))
                                {
                                    let owner = element_id(target);
                                    data.pair_types.insert((id.as_u32(), (off / 8) as usize), owner);
                                    for i in 0..l.fields.count() {
                                        let member = l.field(&cx, i);
                                        if member.size.bytes() == 8 && plain(tcx, member.ty, 8) {
                                            let at = l.fields.offset(i).bytes() as u32;
                                            data.pair_fields.insert((owner, at), element_id(member.ty));
                                        }
                                    }
                                }
                                data.pair_record_results
                                    .insert((id.as_u32(), (off / 8) as usize), (layout, m.is_mut()));
                            }
                        }
                    }
                }
                if matches!(ret, Returns::TaggedPointer)
                    && let abi = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let ty::Adt(d, g) = *abi.ret.layout.ty.kind()
                    && tcx.is_lang_item(d.did(), rustc_hir::LangItem::OwnedBox)
                    && abi.ret.layout.size.bytes() == 8
                {
                    let owner = g.type_at(0);
                    if let Some(layout) = referenced_layout(owner) {
                        data.boxed_records.insert(id.as_u32(), element_id(owner));
                        if let Ok(l) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(owner)) {
                            boxed_integers(&FullyMonomorphizedLayoutCx(tcx), l, 0, 48, id.as_u32(), &mut data);
                        }
                        data.guarded_record_results.insert(id.as_u32(), (layout, true));
                    }
                    // A boxed struct owns the complete tag table, including
                    // the uninitialized slots of a trailing pointer array.
                    if matches!(*owner.kind(), ty::Adt(d, _) if d.is_struct() && !d.repr().packed())
                        && let Some((size, fields, offset, count, elem)) = pointer_table(owner)
                    {
                        data.pointer_array(id.as_u32(), size, &fields, offset, count, element_id(elem));
                        data.owned_arrays.insert(id.as_u32());
                    }
                }
                // UnsafeCell::get alone grants no borrow. Retain the exact
                // storage type for a direct handoff to a core method only.
                if tcx
                    .lang_items()
                    .sized_trait()
                    .is_some_and(|tr| tr.krate == callee.def_id().krate)
                    && let Some(name) = tcx.opt_item_name(callee.def_id())
                    && matches!(
                        name.as_str(),
                        "get" | "as_ref" | "as_mut" | "write" | "assume_init_drop" | "assume_init_read"
                    )
                    && let abi = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let Some(first) = abi.args.first()
                    && let ty::Ref(_, t, m) = *first.layout.ty.kind()
                    && let ty::Adt(def, types) = *t.kind()
                    && tcx
                        .inherent_impl_of_assoc(callee.def_id())
                        .is_some_and(|imp| tcx.type_of(imp).instantiate_identity().ty_adt_def() == Some(def))
                {
                    // An indexed receiver is projected only for these two
                    // inherent operations, with exactly T on the value side.
                    if let Some(inner) = uninit(t)
                        && (cell_write(callee, &abi.args, &abi.ret) == Some(t)
                            || (name.as_str() == "assume_init_read" && !m.is_mut()
                                && abi.args.len() == 1 + usize::from(hidden)
                                && abi.ret.layout.ty == inner))
                        && let Some(kind) = move_element(t)
                        && let Ok(layout) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                        && let Some((size, fields)) = checked_fields(layout)
                        && matches!(args.first(), Some(Some(Scalar::Closure(_, Some(write)))) if *write == m.is_mut())
                    {
                        data.table_cells.insert(id.as_u32(), (
                            element_id(t), kind, intern_record(size, fields), m.is_mut(),
                        ));
                    }
                    if name.as_str() == "get"
                        && def.is_unsafe_cell()
                        && let ty::RawPtr(inner, rustc_ast::Mutability::Mut) = *abi.ret.layout.ty.kind()
                        && types.type_at(0) == inner
                        && matches!(ret, Returns::Thin(0))
                        && let Some(layout) = storage_layout(inner)
                    {
                        cell_sources.push((id.as_u32(), inner, layout));
                    } else if (((name.as_str() == "as_ref" && !m.is_mut()) || (name.as_str()=="as_mut" && m.is_mut()))
                        && tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option))
                        || (matches!(name.as_str(), "write" | "assume_init_drop")
                            && m.is_mut()
                            && tcx.is_lang_item(def.did(), rustc_hir::LangItem::MaybeUninit))
                    {
                        if pointer_write(callee, &abi.args, &abi.ret).is_some() {
                            data.pointer_writes.insert(id.as_u32(), element_id(t));
                        }
                        cell_receivers.push((id.as_u32(), t, m.is_mut()));
                    }
                }
                if let Some(t) = replaced
                    && callee.def_id().krate == instance.def_id().krate
                    && tcx
                        .opt_item_name(callee.def_id())
                        .is_some_and(|n| n.as_str() == "get")
                    && let abi = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let [arg] = &abi.args[..]
                    && let ty::Ref(_, inner, _) = *arg.layout.ty.kind()
                    && matches!(*inner.kind(),ty::Adt(d,a) if d.is_unsafe_cell() && a.type_at(0)==t)
                    && matches!(*abi.ret.layout.ty.kind(),ty::RawPtr(u,rustc_ast::Mutability::Mut) if u==t)
                    && let Some(layout) = storage_layout(t)
                {
                    data.guarded_record_results
                        .insert(id.as_u32(), (layout, true));
                }
                if let Some((receiver, t)) = initialized
                    && callee.def_id().krate == instance.def_id().krate
                    && tcx
                        .opt_item_name(callee.def_id())
                        .is_some_and(|n| n.as_str() == "as_mut_ptr")
                    && let abi = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let [arg] = &abi.args[..]
                    && arg.layout.ty == receiver
                    && matches!(*abi.ret.layout.ty.kind(),ty::RawPtr(u,rustc_ast::Mutability::Mut) if u==t)
                    && let Some(layout) = storage_layout(t)
                {
                    data.guarded_record_results
                        .insert(id.as_u32(), (layout, true));
                }
                if matches!(ret, Returns::Thin(0) | Returns::TaggedPointer)
                    && let abi = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let Some((inner, write)) = nullable_target(&abi.ret)
                    && let Some(layout) = referenced_layout(inner)
                {
                    data.guarded_record_results
                        .insert(id.as_u32(), (layout, write));
                    if !write
                        && matches!(*inner.kind(), ty::Adt(def, _) if def.is_enum())
                        && let Ok(item) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner))
                        && let rustc_abi::Variants::Multiple { tag, tag_field, .. } = &item.variants
                        && matches!(tag.primitive(), rustc_abi::Primitive::Int(rustc_abi::Integer::I8, _))
                        && let Ok(at) = u32::try_from(item.fields.offset((*tag_field).into()).bytes())
                        && u64::from(at) < item.size.bytes()
                    {
                        data.guarded_enum_tags.insert(id.as_u32(), (at, element_id(inner)));
                    }
                    if write && let Some(Scalar::Typed(view))=typed_record(inner)
                        && layouts.borrow()[view as usize].1==[(0,Scalar::MutSlice(1)),(8,Scalar::Int(64,false))] {
                        data.mutable_slice_views.insert(id.as_u32(),view);
                    }
                    if !write && let Some(width) = leading_box_width(tcx, inner) {
                        data.guarded_box_widths.insert(id.as_u32(), width);
                    }
                    if !write && byte_descriptor(inner).is_some()
                        && let Some(desc) = descriptor(&mut data, inner)
                    {
                        data.result_descriptors.insert(id.as_u32(), desc);
                    }
                }
                if matches!(ret, Returns::Thin(0) | Returns::TaggedPointer)
                    && let abi = FullyMonomorphizedLayoutCx(tcx)
                        .fn_abi_of_instance(callee, ty::List::empty())
                    && let ty::Ref(_, target, m) = *abi.ret.layout.ty.kind()
                    && let Some(layout) = referenced_layout(target)
                    && (!m.is_mut() || matches!(ret, Returns::TaggedPointer)
                        || data.record_args.get(&(id.as_u32(), 0)).is_some_and(|&(_, write)| write))
                {
                    data.borrowed_results
                        .insert(id.as_u32(), (layout, m.is_mut()));
                    // An enum accessor can return a shared prefix of a tree
                    // node. Follow only a Box of that same node type.
                    if !m.is_mut() && let [receiver]=&abi.args[..]
                        && let ty::Ref(_,owner,rustc_ast::Mutability::Not)=*receiver.layout.ty.kind()
                        && matches!(*owner.kind(),ty::Adt(def,_) if def.is_struct() && !def.repr().packed())
                        && let ty::Adt(def,_)=*target.kind() && def.is_enum()
                        && let cx=FullyMonomorphizedLayoutCx(tcx)
                        && let Ok(parent)=tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(owner))
                        && parent.fields.count()>0 && parent.fields.offset(0).bytes()==0 && parent.field(&cx,0).ty==target
                        && let Some(root)=referenced_layout(owner)
                        && let item=parent.field(&cx,0)
                        && let rustc_abi::Variants::Multiple{tag,tag_encoding,tag_field,variants}=&item.variants
                        && matches!(tag.primitive(),rustc_abi::Primitive::Int(rustc_abi::Integer::I64,_))
                        && item.fields.offset((*tag_field).into()).bytes()==0 {
                        let mut active=vec![];
                        for (v,_) in variants.iter_enumerated(){
                            let value=match tag_encoding{
                                rustc_abi::TagEncoding::Direct=>def.discriminant_for_variant(tcx,v).val,
                                rustc_abi::TagEncoding::Niche{untagged_variant,niche_variants,niche_start} if *untagged_variant!=v && niche_variants.contains(&v)=>niche_start.wrapping_add((v.as_usize()-niche_variants.start().as_usize()) as u128),
                                _=>continue,
                            };
                            let variant=item.for_variant(&cx,v);
                            if variant.fields.count()!=1 {continue;}
                            let payload=variant.field(&cx,0);
                            if !matches!(*payload.ty.kind(),ty::Adt(d,_) if d.is_struct() && !d.repr().packed()){continue;}
                            for k in 0..payload.fields.count(){
                                let field=payload.field(&cx,k);
                                if matches!(*field.ty.kind(),ty::Adt(d,g) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::OwnedBox) && g.type_at(0)==owner)
                                    && field.size.bytes()==8 && let Ok(value)=i32::try_from(value) && value<=2047{
                                    active.push(((variant.fields.offset(0)+payload.fields.offset(k)).bytes() as u32,value));
                                }
                            }
                        }
                        if !active.is_empty(){data.recursive_boxes.insert(id.as_u32(),(root,layout,active));}
                    }
                    if m.is_mut()
                        && matches!(ret, Returns::Thin(0))
                        && let [receiver] = &abi.args[..]
                        && matches!(*receiver.layout.ty.kind(),ty::Ref(_,_,rustc_ast::Mutability::Mut))
                        && let Some(tr) = tcx.opt_associated_item(callee.def_id())
                            .and_then(|a| a.trait_item_def_id())
                            .and_then(|id| tcx.trait_of_assoc(id))
                        && tcx.is_lang_item(tr, rustc_hir::LangItem::DerefMut)
                    {
                        data.mutable_derefs.insert(id.as_u32());
                    }
                    if let Some(desc) = descriptor(&mut data, target) {
                        data.result_descriptors.insert(id.as_u32(), desc);
                    }
                }
                if args.first() == Some(&Some(Scalar::Opaque))
                    && !matches!(ret, Returns::Opaque { .. } | Returns::NonNull { .. })
                    && let abi = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let Some(first) = abi.args.first()
                {
                    if let Some((target, true, _)) = receiver_target(first)
                        && let Some(layout) = shared_layout(target)
                    {
                        // ptr::read copies the descriptor. Vec::deref returns a
                        // slice of its allocation, never a borrow of our scratch slot.
                        let read = tcx.is_diagnostic_item(rustc_span::sym::ptr_read, callee.def_id())
                            && target == abi.ret.layout.ty;
                        let deref = matches!(first.layout.ty.kind(), ty::Ref(..))
                            && target
                                .ty_adt_def()
                                .is_some_and(|def| tcx.is_diagnostic_item(rustc_span::sym::Vec, def.did()))
                            && tcx
                                .opt_associated_item(callee.def_id())
                                .and_then(|a| a.trait_item_def_id())
                                .and_then(|id| tcx.trait_of_assoc(id))
                                .is_some_and(|tr| tcx.is_lang_item(tr, rustc_hir::LangItem::Deref));
                        let length=abi.ret.layout.ty==tcx.types.usize && matches!(*first.layout.ty.kind(),ty::Ref(_,_,rustc_ast::Mutability::Not));
                        if (read || deref || length)
                            && let Ok(child) =
                                tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(target))
                            && let Some((_, fields)) = checked_fields(child)
                            && fields.iter().any(|&(_, s)| s == Scalar::Opaque)
                        {
                            let cx = FullyMonomorphizedLayoutCx(tcx);
                            for &(idx, arg, _) in &input_plan {
                                let ty::Ref(_, owner, _) = *arg.layout.ty.kind() else {
                                    continue;
                                };
                                let Ok(root) =
                                    tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(owner))
                                else {
                                    continue;
                                };
                                if !root.is_sized() || root.size.bytes() > 4080 {
                                    continue;
                                }
                                // Walk only by-value fields. Reject ambiguous paths at the same offset.
                                let mut pending = vec![(root, 0u32, Vec::new(), 0)];
                                let mut ambiguous = std::collections::BTreeSet::new();
                                while let Some((l, base, guards, depth)) = pending.pop() {
                                    if depth >= 12 || l.size.bytes() < child.size.bytes() {
                                        continue;
                                    }
                                    if l.ty == target && guards.iter().any(|&(_, _, _, eq)| eq) {
                                        let key = (id.as_u32(), idx, base);
                                        if let Some(old)=data.variant_reads.get_mut(&key){
                                            if length && guards.len()==1 && guards[0].3 && old.iter().all(|g|g.3 && (g.0,g.1)==(guards[0].0,guards[0].1)){
                                                old.extend(guards);
                                            }else{ambiguous.insert(key);}
                                        }else{data.variant_reads.insert(key,guards);}
                                        continue;
                                    }
                                    let ty::Adt(def, _) = *l.ty.kind() else {
                                        continue;
                                    };
                                    if def.is_union() || def.repr().packed() {
                                        continue;
                                    }
                                    if let rustc_abi::Variants::Multiple {
                                        tag,
                                        tag_field,
                                        variants,
                                        tag_encoding,
                                    } = &l.variants
                                    {
                                        let rustc_abi::Primitive::Int(i, _) = tag.primitive() else {
                                            continue;
                                        };
                                        let width = i.size().bytes() as u8;
                                        if width > 8 {
                                            continue;
                                        }
                                        let at = base + l.fields.offset((*tag_field).into()).bytes() as u32;
                                        for (v, _) in variants.iter_enumerated() {
                                            let (value, equal) = match tag_encoding {
                                                rustc_abi::TagEncoding::Direct => {
                                                    (def.discriminant_for_variant(tcx, v).val, true)
                                                }
                                                rustc_abi::TagEncoding::Niche {
                                                    untagged_variant,
                                                    niche_start,
                                                    niche_variants,
                                                } if *untagged_variant == v
                                                    && niche_variants.start() == niche_variants.end() =>
                                                {
                                                    (*niche_start, false)
                                                }
                                                rustc_abi::TagEncoding::Niche{untagged_variant,niche_start,niche_variants}
                                                    if length && *untagged_variant!=v && niche_variants.contains(&v)=>
                                                    (niche_start.wrapping_add((v.as_usize()-niche_variants.start().as_usize()) as u128)&((1u128<<(8*width))-1),true),
                                                _ => continue,
                                            };
                                            // CMP immediate is signed 12-bit.
                                            if value > 2047 {
                                                continue;
                                            }
                                            let mut path = guards.clone();
                                            path.push((at, width, value as i32, equal));
                                            pending.push((l.for_variant(&cx, v), base, path, depth + 1));
                                        }
                                    } else {
                                        for i in 0..l.fields.count() {
                                            pending.push((
                                                l.field(&cx, i),
                                                base + l.fields.offset(i).bytes() as u32,
                                                guards.clone(),
                                                depth + 1,
                                            ));
                                        }
                                    }
                                }
                                for key in ambiguous {
                                    data.variant_reads.remove(&key);
                                }
                            }
                        }
                        data.shared_arguments.insert(id.as_u32(), layout);
                        // RawVec::capacity only reads its descriptor. Rebase the
                        // embedded buffer when the Vec's tag follows its length.
                        if let ty::Ref(_, owner, rustc_ast::Mutability::Not) = *first.layout.ty.kind()
                            && let ty::Adt(def, _) = *owner.kind()
                            && tcx
                                .lang_items()
                                .owned_box()
                                .is_some_and(|b| b.krate == def.did().krate)
                            && callee.def_id().krate == def.did().krate
                            && tcx.item_name(def.did()).as_str() == "RawVec"
                            && tcx
                                .opt_item_name(callee.def_id())
                                .is_some_and(|m| m.as_str() == "capacity")
                            && abi.args.len() == 1
                            && abi.ret.layout.ty == tcx.types.usize
                        {
                            data.capacity_receivers.insert(id.as_u32(), layout);
                        }
                    }
                    // A by-value pointer lane is already the protected
                    // address. A reference to its wrapper would need a cell.
                    if (non_null(first.layout.ty).is_some()
                        || unique(first.layout.ty).is_some()
                        || matches!(*first.layout.ty.kind(),ty::Adt(d,_) if d.is_enum()))
                        && pointer_lanes(first, true).is_some_and(|p| p.first() == Some(&Scalar::Opaque))
                    {
                        data.tagged_values.insert((id.as_u32(), 0));
                    }
                }
                if tcx
                    .opt_item_name(callee.def_id())
                    .is_some_and(|n| n.as_str() == "init")
                    && let [Some(Scalar::Opaque)] = args.as_slice()
                    && let sig = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let Some((leaf, internal, _, tags, fields)) = node_init(callee, &sig.args)
                {
                    let ty::Adt(d, g) = *abi.ret.layout.ty.kind() else {
                        fail("invalid node constructor")
                    };
                    if !tcx.is_lang_item(d.did(), rustc_hir::LangItem::OwnedBox)
                        || instance.def_id().krate != callee.def_id().krate
                        || !tcx
                            .opt_item_name(instance.def_id())
                            .is_some_and(|n| n.as_str() == "new")
                    {
                        fail("invalid node constructor");
                    }
                    let owner = g.type_at(0);
                    if owner != leaf && owner != internal {
                        fail("mismatched node constructor");
                    }
                    data.node_init_calls.insert(
                        id.as_u32(),
                        (
                            element_id(owner),
                            tags[usize::from(owner == internal)],
                            fields[1],
                        ),
                    );
                }
                if let Some((_, _, parent, _, _)) = initializer
                    && tcx
                        .opt_item_name(callee.def_id())
                        .is_some_and(|n| n.as_str() == "write")
                    && tcx
                        .lang_items()
                        .sized_trait()
                        .is_some_and(|core| core.krate == callee.def_id().krate)
                    && let Some(imp) = tcx.inherent_impl_of_assoc(callee.def_id())
                    && matches!(
                        tcx.type_of(imp).instantiate_identity().kind(),
                        ty::RawPtr(..)
                    )
                    && let sig = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let [dst, value] = &sig.args[..sig.args.len() - usize::from(hidden)]
                    && let ty::RawPtr(t, rustc_ast::Mutability::Mut) = *dst.layout.ty.kind()
                    && t == value.layout.ty
                    && (t == parent || t == tcx.types.u16)
                {
                    data.node_writes
                        .insert(id.as_u32(), usize::from(t != parent));
                }
                // Only an owned Box allocation or an exclusive slice supplies
                // the receiver. A raw return type alone proves no permission.
                if tcx.opt_item_name(callee.def_id()).is_some_and(|m| m.as_str() == "new_uninit_in")
                    && let Some(def) = tcx.lang_items().owned_box()
                    && callee.def_id().krate == def.krate
                    && tcx.inherent_impl_of_assoc(callee.def_id())
                        .is_some_and(|imp| tcx.type_of(imp).instantiate_identity().ty_adt_def().is_some_and(|d| d.did() == def))
                    && let abi = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let ty::Adt(d, g) = *abi.ret.layout.ty.kind()
                    && d.did() == def && uninit(g.type_at(0)).is_some()
                {
                    data.uninit_boxes.insert(id.as_u32(), element_id(g.type_at(0)));
                }
                if (matches!(ret, Returns::Thin(0))
                    || (matches!(ret, Returns::Opaque { .. } | Returns::TaggedPointer)
                        && tcx.opt_item_name(callee.def_id()).is_some_and(|m| m.as_str() == "add")))
                    && tcx.lang_items().sized_trait().is_some_and(|core| core.krate == callee.def_id().krate)
                    && let Some(method) = tcx.opt_item_name(callee.def_id())
                    && matches!(method.as_str(), "as_mut_ptr" | "as_ptr" | "add")
                    && let Some(owner) = tcx.inherent_impl_of_assoc(callee.def_id())
                    && let abi = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let ty::RawPtr(to, access) = *abi.ret.layout.ty.kind()
                {
                    let implementation = tcx.type_of(owner).instantiate_identity();
                    let explicit = &abi.args[..abi.args.len() - usize::from(hidden)];
                    if matches!(method.as_str(), "as_ptr" | "as_mut_ptr")
                        && matches!(implementation.kind(), ty::Slice(_))
                        && let [a] = explicit
                        && let ty::Ref(_, slice, mode) = *a.layout.ty.kind()
                        && mode == access
                        && matches!(*slice.kind(), ty::Slice(e) if e == to && move_element(e).is_some())
                    {
                        data.pointer_table_bases.insert(id.as_u32(), (element_id(slice), element_id(to), access.is_mut()));
                    }
                    if access.is_mut() && method.as_str() == "as_mut_ptr" && let [a] = explicit
                        && let ty::Ref(_, t, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
                        && match *t.kind() {
                            ty::Slice(e) => matches!(implementation.kind(), ty::Slice(_)) && e == to && uninit(e).is_some(),
                            ty::Adt(d, _) => implementation.ty_adt_def() == Some(d) && uninit(t) == Some(to),
                            _ => false,
                        }
                    {
                        data.write_projections.insert(id.as_u32(), (element_id(t), element_id(to)));
                    }
                    if access.is_mut() && method.as_str() == "add" && matches!(implementation.kind(), ty::RawPtr(..))
                        && let [ptr, count] = explicit && ptr.layout.ty == abi.ret.layout.ty
                        && count.layout.ty == tcx.types.usize && uninit(to).is_some()
                    {
                        data.write_steps.insert(id.as_u32(), element_id(to));
                        if let Some(kind) = move_element(to) {
                            data.pointer_table_steps.insert(id.as_u32(), (element_id(to), kind.stride()));
                        }
                    }
                }
                if matches!(ret,Returns::Thin(1))
                    && tcx.opt_item_name(instance.def_id()).is_some_and(|s|s.as_str()=="set_ctrl")
                    && tcx.opt_item_name(callee.def_id()).is_some_and(|s|s.as_str()=="ctrl")
                    && let [owner,index,tag]=explicit
                    && let ty::Ref(_,t,rustc_ast::Mutability::Mut)=*owner.layout.ty.kind()
                    && let ty::Adt(def,_)=*t.kind()
                    && tcx.item_name(def.did()).as_str()=="RawTableInner"
                    && def.did().krate==callee.def_id().krate && def.did().krate==instance.def_id().krate
                    && index.layout.ty==tcx.types.usize && tag.layout.size.bytes()==1
                    && let sig=FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee,ty::List::empty())
                    && let [recv,i]=sig.args.as_ref()
                    && i.layout.ty==index.layout.ty
                    && matches!(*recv.layout.ty.kind(),ty::Ref(_,r,rustc_ast::Mutability::Not) if r==t)
                    && matches!(*sig.ret.layout.ty.kind(),ty::RawPtr(r,rustc_ast::Mutability::Mut) if r==tag.layout.ty) {
                    data.control_bytes.insert(id.as_u32());
                }
                if matches!(ret,Returns::Thin(0))
                    && let sig=FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee,ty::List::empty())
                    && let Some(Scalar::Ref{bits,mutable:false})=scalar_ref(sig.ret.layout.ty).or_else(||{
                        let (t,false)=nullable_target(&sig.ret)? else{return None};scalar_ref(ty::Ty::new_imm_ref(tcx,tcx.lifetimes.re_erased,t))
                    }) {data.ref_results.insert(id.as_u32(),bits);}
                if matches!(ret,Returns::Thin(0)) && tcx.opt_item_name(callee.def_id()).is_some_and(|s|s.as_str()=="get_mut")
                    && let sig=FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee,ty::List::empty())
                    && let [arg]=&sig.args[..] && let ty::Ref(_,cell,rustc_ast::Mutability::Mut)=*arg.layout.ty.kind()
                    && let ty::Adt(def,g)=*cell.kind() && def.is_unsafe_cell() && def.did().krate==callee.def_id().krate
                    && matches!(*sig.ret.layout.ty.kind(),ty::Ref(_,inner,rustc_ast::Mutability::Mut) if inner==g.type_at(0))
                    && let Ok(l)=tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(g.type_at(0)))
                    && let Some(word)=none_word(l) {data.none_cells.insert(id.as_u32(),word);}
                if tcx.opt_item_name(callee.def_id()).is_some_and(|n|n.as_str()=="write") && tcx.crate_name(callee.def_id().krate).as_str()=="core"
                    && let sig=FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee,ty::List::empty())
                    && let [dst,val,..]=&sig.args[..] && matches!(*dst.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Mut) if t==val.layout.ty)
                    && matches!(val.layout.ty.kind(),ty::Adt(def,_) if tcx.is_lang_item(def.did(),rustc_hir::LangItem::MaybeUninit)){
                    cell_writers.push((id.as_u32(),val.layout.ty));
                }
                if tcx.opt_item_name(callee.def_id()).is_some_and(|n|n.as_str()=="new") && let ty::Adt(def,_)=*FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee,ty::List::empty()).ret.layout.ty.kind()
                    && tcx.item_name(def.did()).as_str()=="SetLenOnDrop" && tcx.is_diagnostic_item(rustc_span::sym::Vec,explicit.first().and_then(|v|match *v.layout.ty.kind(){ty::Ref(_,t,_)=>t.ty_adt_def().map(|v|v.did()),_=>None}).unwrap_or(def.did()))
                    && def.did().krate==instance.def_id().krate && matches!(args.as_slice(),[Some(Scalar::Ref{bits:64,mutable:true})]){data.length_borrows.insert(id.as_u32());}
                if tcx.opt_item_name(callee.def_id()).is_some_and(|n|n.as_str()=="take")
                    && let sig=FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee,ty::List::empty())
                    && let [arg]=&sig.args[..] && matches!(*arg.layout.ty.kind(),ty::Ref(_,t,rustc_ast::Mutability::Mut) if option_of(t).is_some() && t==sig.ret.layout.ty && plain(tcx,t,32)){
                    data.option_takes.insert(id.as_u32());
                }
                if tcx.opt_item_name(callee.def_id()).is_some_and(|n|n.as_str()=="insert")
                    && let sig=FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee,ty::List::empty())
                    && let [dst,val]=&sig.args[..] && matches!(*dst.layout.ty.kind(),ty::Ref(_,t,rustc_ast::Mutability::Mut) if option_of(t)==Some(val.layout.ty))
                    && matches!(*sig.ret.layout.ty.kind(),ty::Ref(_,t,rustc_ast::Mutability::Mut) if t==val.layout.ty)
                    && let Some(Scalar::Iter(k))=iter_type(tcx,val.layout.ty){data.inserted_iters.insert(id.as_u32(),k);}
                for &(getter,t) in &cell_getters {
                    for &(writer,u) in &cell_writers {
                        if t==u{data.cell_writes.insert((getter,writer));}
                    }
                }
                if tcx.crate_name(instance.def_id().krate).as_str()=="std" && tcx.opt_item_name(instance.def_id()).is_some_and(|n|n.as_str()=="do_call")
                    && let [dst]=explicit && matches!(*dst.layout.ty.kind(),ty::RawPtr(t,rustc_ast::Mutability::Mut) if t==tcx.types.u8)
                    && let Some(t)=instance.args.types().nth(1)
                    && let sig=FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee,ty::List::empty())
                    && let [value]=&sig.args[..] && value.layout.ty==t && t.is_integral()
                    && matches!(*sig.ret.layout.ty.kind(),ty::Adt(def,g) if tcx.is_lang_item(def.did(),rustc_hir::LangItem::ManuallyDrop) && g.type_at(0)==t) {
                    data.catch_result=Some(value.layout.size.bytes() as u32);
                }
                if args.iter().any(|p|matches!(p,Some(Scalar::Closure(..)|Scalar::Typed(_)))){
                    let sig=FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee,ty::List::empty());
                    for (index,a,_) in argument_plan(&sig.args[..sig.args.len()-usize::from(hidden)],&args){
                        if index==0 && tcx.crate_name(callee.def_id().krate).as_str()=="core"
                            && let ty::Ref(_,t,rustc_ast::Mutability::Mut)=*a.layout.ty.kind()
                            && let ty::Adt(def,g)=*t.kind()
                            && ((tcx.is_lang_item(def.did(),rustc_hir::LangItem::ManuallyDrop) && tcx.opt_item_name(callee.def_id()).is_some_and(|n|n.as_str()=="take") && sig.ret.layout.ty==g.type_at(0))
                            || (tcx.is_lang_item(def.did(),rustc_hir::LangItem::MaybeUninit) && tcx.opt_item_name(callee.def_id()).is_some_and(|n|n.as_str()=="write") && tcx.opt_item_name(instance.def_id()).is_some_and(|n|n.as_str()=="write") && matches!(explicit,[b,..] if matches!(*b.layout.ty.kind(),ty::Adt(d,_) if tcx.is_lang_item(d.did(),rustc_hir::LangItem::OwnedBox) && d.did().krate==instance.def_id().krate)))) {
                            data.raw_records.insert((id.as_u32(),index));
                        }
                        if let ty::RawPtr(t,_)=*a.layout.ty.kind()
                            && (matches!(callee.def,ty::InstanceKind::DropGlue(_,Some(u)) if u==t)
                            || (tcx.crate_name(callee.def_id().krate).as_str()=="core" && tcx.opt_item_name(callee.def_id()).is_some_and(|n|matches!(n.as_str(),"read"|"write")))) {
                            if matches!(callee.def,ty::InstanceKind::DropGlue(_,Some(_))){data.drop_arguments.insert((id.as_u32(),index));}
                            data.raw_records.insert((id.as_u32(),index));
                        }
                    }
                }
                // A returned record may be trimmed through &mut T before
                // forwarding a shared field. Match types before DST erasure.
                if let [receiver] = explicit
                    && let ty::Ref(_, owner, rustc_ast::Mutability::Not) = *receiver.layout.ty.kind()
                    && matches!(*owner.kind(), ty::Adt(def, _) if def.is_struct() && !def.repr().packed())
                    && let Some(&node) = data.input_descriptors.get(&0)
                    && !data.descriptors[node].bytes.is_empty()
                    && matches!(result, Returns::Slice(1, false, _))
                {
                    let cx = FullyMonomorphizedLayoutCx(tcx);
                    let sig = cx.fn_abi_of_instance(callee, ty::List::empty());
                    let key = id.as_u32();
                    if matches!(ret, Returns::Record(..)) && sig.ret.layout.ty == owner
                        && matches!(&sig.args[..], [arg] if arg.layout.ty == receiver.layout.ty)
                    {
                        data.receiver_copies.insert(key);
                    }
                    if let Some(first) = sig.args.first()
                        && let ty::Ref(_, target, access) = *first.layout.ty.kind()
                        && let Ok(layout) = tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(owner))
                    {
                        let borrow = sig.ret.layout.ty.is_unit() || sig.ret.layout.ty == tcx.types.bool;
                        if borrow && target == owner {
                            data.copy_borrows.insert((key, 0));
                        }
                        for field in 0..layout.fields.count() {
                            let at = layout.fields.offset(field).bytes() as u32;
                            let ty = layout.field(&cx, field).ty;
                            if borrow && !access.is_mut() && target == ty {
                                data.copy_borrows.insert((key, at));
                            }
                            if !access.is_mut() && first.layout.ty == ty
                                && data.descriptors[node].bytes.contains(&at)
                                && sig.args.len() == 1 && matches!(first.mode, PassMode::Pair(..))
                                && sig.ret.layout.ty == abi.ret.layout.ty
                            {
                                data.copy_queries.insert((key, at));
                            }
                        }
                    }
                }
                // Match the shared field and the helper argument before CLIF
                // erases transparent DSTs to a pointer and a byte count.
                if !data.query_bytes.contains_key(&id.as_u32())
                    && matches!(args.as_slice(), [None])
                    && let [receiver] = explicit
                    && let ty::Ref(_, owner, rustc_ast::Mutability::Not) = *receiver.layout.ty.kind()
                    && matches!(owner.kind(), ty::Adt(def, _) if def.is_enum())
                    && let Some(&node) = data.input_descriptors.get(&0)
                    && let sig = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && sig.ret.layout.ty == tcx.types.usize
                    && let [arg] = &sig.args[..]
                    && matches!(arg.mode, PassMode::Pair(..))
                    && matches!(arg.layout.ty.kind(), ty::Ref(_, _, rustc_ast::Mutability::Not))
                    && let Some(fields) = field_paths.borrow().get(&(node, arg.layout.ty))
                {
                    let paths = data.query_bytes.entry(id.as_u32()).or_default();
                    for (at, path) in fields {
                        paths.entry(*at).or_default().push(path.clone());
                    }
                }
                if record_sources.iter().any(|(c,_,_)| *c==callee){
                    let sig=FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee,ty::List::empty());
                    for (index,a,_) in argument_plan(&sig.args[..sig.args.len()-usize::from(hidden)],&args) {
                        let pos=sig.args.iter().position(|b|std::ptr::eq(a,b)).unwrap();
                        let mut uses=record_sources.iter().filter(|&&(c,p,_)|c==callee && p==pos).peekable();
                        if uses.peek().is_some() && uses.all(|&(_,_,ok)|ok){
                            if let ty::Ref(_,inner,rustc_ast::Mutability::Mut)=*a.layout.ty.kind()
                                && matches!(inner.kind(),ty::Ref(_,_,rustc_ast::Mutability::Mut))
                                && tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(inner)).is_ok_and(|l|l.size.bytes()==8){
                                data.pointer_cells_mut.insert((id.as_u32(),index));
                            }
                            // Only this read-only query can use a temporary
                            // counted cursor. Never replace an escaping borrow.
                            if index == 0 && sig.args.len() == 1
                                && tcx.crate_name(callee.def_id().krate).as_str() == "core"
                                && tcx.opt_item_name(callee.def_id()).is_some_and(|n| n.as_str() == "size_hint")
                                && let ty::Ref(_, t, rustc_ast::Mutability::Not) = *a.layout.ty.kind()
                            {
                                for &node in data.input_descriptors.values() {
                                    if let Some(fields) = field_paths.borrow().get(&(node, t)) {
                                        let paths = data.iterator_hints.entry((id.as_u32(), node)).or_default();
                                        for (at, path) in fields {
                                            paths.entry(*at).or_default().push(path.clone());
                                        }
                                    }
                                }
                            }
                            data.direct_records.insert((id.as_u32(),index));
                            if matches!(a.mode,PassMode::Pair(..)) && matches!(a.layout.ty.kind(),ty::Closure(..)) && matches!(args.get(index+1),Some(Some(Scalar::Closure(..)))){data.direct_records.insert((id.as_u32(),index+1));}}
                    }
                }
                if let [Some(Scalar::Closure(_,Some(true))),..]=args.as_slice()
                    && let [recv,..]=explicit
                    && let ty::Ref(_,owner,rustc_ast::Mutability::Mut)=*recv.layout.ty.kind()
                    && let ty::Adt(def,_)=*owner.kind() && def.is_struct()
                    && let Ok(l)=tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(owner))
                    && let Some(arg)=FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee,ty::List::empty()).args.first()
                    && matches!(*arg.layout.ty.kind(),ty::Ref(_,_,rustc_ast::Mutability::Mut)) {
                    for i in 0..l.fields.count(){
                        if l.field(&FullyMonomorphizedLayoutCx(tcx),i).ty==arg.layout.ty {
                            data.record_borrows.insert((id.as_u32(),l.fields.offset(i).bytes() as u32));
                        }
                    }
                }
                if let [Some(Scalar::Ref{bits,mutable}),..]=args.as_slice(){
                    let sig=FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee,ty::List::empty());
                    if let Some(a)=sig.args.first() {
                        let t=a.layout.ty;
                        let capture=matches!(t.kind(),ty::Closure(..)) && captures_of(t).is_some_and(|v|matches!(v.as_slice(),[(0,ty)] if scalar_ref(*ty)==args[0]));
                        if capture || (!*mutable && scalar_ref(t)==args[0] && (matches!(params.as_slice(),[Some(Scalar::Opaque),Some(Scalar::Formatter)]|[Some(Scalar::Opaque)]) || data.tuple_readers.contains_key(&id.as_u32()) || (tcx.crate_name(callee.def_id().krate).as_str()=="core" && tcx.opt_item_name(callee.def_id()).is_some_and(|s|s.as_str()=="from_ref")))){
                            data.forwarded_refs.insert((id.as_u32(),*bits,*mutable));
                        }
                    }
                }
                // The checked Vec projection gets its write permission
                // from the exclusive receiver, never from a raw cast.
                if matches!(ret, Returns::Thin(0))
                    && matches!(args.as_slice(), [Some(Scalar::Closure(_, Some(true)))])
                    && tcx
                        .opt_item_name(callee.def_id())
                        .is_some_and(|m| m.as_str() == "as_mut_ptr")
                    && let abi = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let [a] = abi.args.as_ref()
                    && let ty::Ref(_, owner, rustc_ast::Mutability::Mut) = *a.layout.ty.kind()
                    && let ty::Adt(def, g) = *owner.kind()
                    && tcx.is_diagnostic_item(rustc_span::sym::Vec, def.did())
                    && callee.def_id().krate == def.did().krate
                    && matches!(*abi.ret.layout.ty.kind(),ty::RawPtr(e,rustc_ast::Mutability::Mut) if e==g.type_at(0))
                {
                    data.writable_vectors.insert(id.as_u32());
                }
                // Only the private std platform declarations can request
                // direct heap service. Validate their ABI in the emitter.
                let def = callee.def_id();
                if !hidden
                    && tcx.is_foreign_item(def)
                    && tcx.crate_name(def.krate).as_str() == "std"
                    && matches!(
                        symbol,
                        "__anka_system_alloc" | "__anka_system_free" | "__anka_system_realloc"
                    )
                    && tcx.item_name(def).as_str() == symbol
                {
                    data.system_heap.insert(id.as_u32());
                }
                if data.part_op.is_some()
                    && let Some(label) = tcx.opt_item_name(callee.def_id())
                {
                    data.part_calls.insert(label.to_string(), id.as_u32());
                }
                // Only the core PartialEq implementation for thin NonNull
                // pointers can compare protected iterator offsets directly.
                if matches!(
                    args.as_slice(),
                    [Some(Scalar::Cursor(1)), Some(Scalar::Cursor(1))]
                ) && tcx.crate_name(def.krate).as_str() == "core"
                    && tcx.opt_item_name(def) == Some(rustc_span::sym::eq)
                    && tcx
                        .opt_associated_item(def)
                        .and_then(|a| a.trait_item_def_id())
                        .and_then(|id| tcx.trait_of_assoc(id))
                        == tcx.lang_items().eq_trait()
                {
                    let abi = FullyMonomorphizedLayoutCx(tcx)
                        .fn_abi_of_instance(callee, ty::List::empty());
                    if abi.args.len() == 2
                        && abi.args[0].layout.ty == abi.args[1].layout.ty
                        && abi.ret.layout.ty == tcx.types.bool
                        && let ty::Ref(_, t, rustc_ast::Mutability::Not) =
                            *abi.args[0].layout.ty.kind()
                        && non_null(t).and_then(nn_kind).is_some()
                    {
                        data.nonnull_eq.insert(id.as_u32());
                    }
                }
                // An Argument constructor can borrow a reference stored in
                // a local. Distinguish one tagged pointer from a trait pair.
                if matches!(args.as_slice(), [Some(Scalar::Opaque)])
                    && matches!(ret, Returns::Argument)
                {
                    let abi = FullyMonomorphizedLayoutCx(tcx)
                        .fn_abi_of_instance(callee, ty::List::empty());
                    if let ty::Ref(_, t, rustc_ast::Mutability::Not) = *abi.args[0].layout.ty.kind()
                        && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *t.kind()
                        && let Ok(layout) =
                            tcx.layout_of(ty::TypingEnv::fully_monomorphized().as_query_input(t))
                    {
                        let width = layout.size.bytes();
                        if width == 8 || (width == 16 && matches!(inner.kind(), ty::Dynamic(..))) {
                            data.borrowed_objects.insert(id.as_u32(), width as u32);
                        }
                    }
                }
                // A weak extern declaration is not the defining lang item.
                if !hidden
                    && matches!(args.as_slice(), [Some(Scalar::Opaque)])
                    && tcx.codegen_fn_attrs(def).symbol_name
                        == rustc_hir::LangItem::PanicImpl.link_name()
                    && let abi = FullyMonomorphizedLayoutCx(tcx)
                        .fn_abi_of_instance(callee, ty::List::empty())
                    && abi.ret.layout.ty.is_never()
                    && let [arg] = &abi.args[..]
                    && let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *arg.layout.ty.kind()
                    && panic_info(inner).is_some()
                {
                    data.panic_handlers.insert(id.as_u32());
                }
                if (tcx.is_diagnostic_item(rustc_span::sym::ptr_copy_nonoverlapping, callee.def_id())
                    || tcx.is_diagnostic_item(rustc_span::sym::ptr_copy, callee.def_id()))
                    && let sig = FullyMonomorphizedLayoutCx(tcx).fn_abi_of_instance(callee, ty::List::empty())
                    && let Some((t, overlap)) = table_copy(callee, &sig.args[..sig.args.len() - usize::from(hidden)])
                    && (if overlap { move_element(t) } else { copy_element(t) }).is_some()
                {
                    data.pointer_table_copies.insert(id.as_u32(), (element_id(t), overlap));
                }
                if tcx.is_diagnostic_item(rustc_span::sym::ptr_copy_nonoverlapping, callee.def_id())
                    && matches!(
                        args.as_slice(),
                        [
                            Some(Scalar::Thin(1, false)),
                            Some(Scalar::Thin(1, true)),
                            Some(Scalar::Int(64, false))
                        ]
                    )
                {
                    data.byte_copies.insert(id.as_u32());
                }
                // Rust's slice validity check takes an erased address, size,
                // alignment and length. Only that nested check may receive
                // the opaque data lane as a zero-width raw pointer.
                if tcx
                    .opt_item_name(def)
                    .is_some_and(|n| n.as_str() == "precondition_check")
                    && tcx.parent(def) == instance.def_id()
                    && tcx
                        .lang_items()
                        .sized_trait()
                        .is_some_and(|s| def.krate == s.krate)
                    && tcx.opt_item_name(instance.def_id()).is_some_and(|n| {
                        matches!(n.as_str(), "from_raw_parts" | "from_raw_parts_mut")
                    })
                    && matches!(
                        args.as_slice(),
                        [
                            Some(Scalar::Thin(0, _)),
                            Some(Scalar::Int(64, false)),
                            Some(Scalar::Int(64, false)),
                            Some(Scalar::Int(64, false))
                        ]
                    )
                {
                    data.slice_checks.insert(id.as_u32());
                }
                if tcx.is_diagnostic_item(rustc_span::sym::slice_from_raw_parts, callee.def_id()) {
                    data.slice_constructors.insert(id.as_u32());
                }
                Some((
                    id.as_u32(),
                    (link_name(callee, symbol, &ret), args, ret, hidden),
                ))
            })
            .collect();
        for (source, storage, layout) in cell_sources {
            for &(target, receiver, write) in &cell_receivers {
                if storage == receiver {
                    data.cell_transfers
                        .insert((source, target), (layout, write));
                }
            }
        }
        // Only compiler-generated calls recorded by the staged frontend
        // may bypass the MIR declaration walk.
        for symbol in compiled.anka_divrem {
            let Some(cranelift_module::FuncOrDataId::Func(id)) = declarations.get_name(symbol)
            else {
                fail("missing wide division runtime declaration")
            };
            let args = vec![Some(Scalar::Aggregate(16)); 2];
            let expected = (symbol.to_owned(), args.clone(), Returns::CWideResult, false);
            if let Some(previous) = imports.insert(id.as_u32(), expected) {
                if previous.0 != symbol
                    || previous.1 != args
                    || !matches!(previous.2, Returns::CWideResult)
                    || previous.3
                {
                    fail("conflicting wide division runtime declaration");
                }
            }
        }
        for (symbol, bits, arity) in compiled.anka_fp {
            let Some(cranelift_module::FuncOrDataId::Func(id)) = declarations.get_name(symbol)
            else {
                fail("missing floating runtime declaration")
            };
            let lane = Scalar::Float(bits);
            let expected = (
                symbol.to_owned(),
                vec![Some(lane); arity],
                Returns::Foreign(vec![lane]),
                false,
            );
            if let Some(previous) = imports.insert(id.as_u32(), expected) {
                if previous.1 != vec![Some(lane); arity]
                    || !matches!(previous.2,Returns::Foreign(v) if v==[lane])
                    || previous.3
                {
                    fail("conflicting floating runtime declaration");
                }
            }
        }
        // compare_bytes and the large raw_eq fallback bypass MIR's
        // Call terminators. Check every surviving site before adding the
        // import, so another call cannot borrow its type by symbol ID.
        let mut generated_compare = None;
        // Diagnose the real target before reducing calls to numeric IDs.
        for block in func.layout.blocks() {
            for inst in func.layout.block_insts(block) {
                let cranelift_codegen::ir::InstructionData::Call { func_ref, .. } =
                    func.dfg.insts[inst]
                else {
                    continue;
                };
                let reference = &func.dfg.ext_funcs[func_ref];
                let cranelift_codegen::ir::ExternalName::User(key) = reference.name else {
                    continue;
                };
                let symbol = &func.params.user_named_funcs()[key];
                if compiled.anka_memcmp.contains(&inst) {
                    use cranelift_codegen::ir::{AbiParam, types};
                    let sig = &func.dfg.signatures[reference.signature];
                    if symbol.namespace != 0
                        || sig.params != vec![AbiParam::new(types::I64); 3]
                        || sig.returns != [AbiParam::new(types::I32).sext()]
                        || sig.call_conv != cranelift_codegen::isa::CallConv::SystemV
                    {
                        fail("invalid generated memcmp signature");
                    }
                    let id = cranelift_module::FuncId::from_u32(symbol.index);
                    if declarations
                        .declarations()
                        .get_function_decl(id)
                        .name
                        .as_deref()
                        != Some("memcmp")
                    {
                        fail("invalid generated memcmp target");
                    }
                    generated_compare = Some(symbol.index);
                    continue;
                }
                // The adapter string loop is emitted directly from its checked
                // core signature. No split iterator calls survive that lowering.
                if data.pad_adapter
                    && matches!(params.as_slice(), [Some(Scalar::Closure(..)), None])
                {
                    continue;
                }
                if symbol.namespace == 0 && !imports.contains_key(&symbol.index) {
                    let id = cranelift_module::FuncId::from_u32(symbol.index);
                    let decl = declarations.declarations().get_function_decl(id);
                    #[cfg(anka_survey)]
                    {
                        let name = decl.name.as_deref().unwrap_or("<unnamed>");
                        if let Some(&(callee, kind)) = rejected.borrow().get(name) {
                            let target = FullyMonomorphizedLayoutCx(tcx)
                                .fn_abi_of_instance(callee, ty::List::empty());
                            let hidden = callee.def.requires_caller_location(tcx);
                            let args = &target.args[..target.args.len() - usize::from(hidden)];
                            survey::signature(
                                "call",
                                kind,
                                callee,
                                target.conv,
                                hidden,
                                args,
                                &target.ret,
                            );
                        } else {
                            survey::event(&[
                                "import",
                                name,
                                &func.dfg.signatures[reference.signature].to_string(),
                            ]);
                        }
                    }
                    fail(&format!(
                        "unsupported direct call ABI for {} {}",
                        decl.name.as_deref().unwrap_or("<unnamed>"),
                        func.dfg.signatures[reference.signature]
                    ));
                }
            }
        }
        if let Some(id) = generated_compare {
            let args = vec![
                Some(Scalar::Thin(1, false)),
                Some(Scalar::Thin(1, false)),
                Some(Scalar::Int(64, false)),
            ];
            let ret = vec![Scalar::Int(32, true)];
            if let Some((name, params, result, hidden)) = imports.get(&id) {
                if name != "memcmp"
                    || params != &args
                    || !matches!(result,Returns::CInteger(v) if v==&ret)
                    || *hidden
                {
                    fail("conflicting generated memcmp declaration");
                }
            } else {
                imports.insert(
                    id,
                    ("memcmp".to_owned(), args, Returns::CInteger(ret), false),
                );
            }
        }
        data.inactive_index = matches!(
            abi.ret.layout.backend_repr,
            rustc_abi::BackendRepr::ScalarPair(rustc_abi::Scalar::Union { .. }, _)
        ) && matches!(*abi.ret.layout.ty.kind(), ty::Adt(def, g)
                if tcx.is_lang_item(def.did(), rustc_hir::LangItem::Option)
                && matches!(*g.type_at(0).kind(), ty::Tuple(fields)
                    if fields.len()==2 && fields[0]==tcx.types.usize && fields[1]==tcx.types.char));
        let partial = data.inactive_index
            || matches!(
                abi.ret.layout.backend_repr,
                rustc_abi::BackendRepr::ScalarPair(_, rustc_abi::Scalar::Union { .. })
            );
        // A tuple can contain slices with different element alignments.
        // The stride alone does not determine the dangling pointer constant.
        if matches!(&result, Returns::Record(..))
            && let ty::Tuple(fields) = *abi.ret.layout.ty.kind()
        {
            for (index, field) in fields.iter().enumerate() {
                if let ty::Ref(_, inner, rustc_ast::Mutability::Not) = *field.kind()
                    && let Some((_, align)) = element_layout(tcx, inner)
                {
                    let at = abi.ret.layout.fields.offset(index).bytes() as u32;
                    data.result_slice_align.insert(at, align);
                }
            }
        }
        data.layouts = layouts.take();
        if !data.result_slice_align.is_empty()
            || data.needs_empty_receiver()
            || matches!(&result, Returns::Scalars(v) if matches!(v.as_slice(),[Scalar::Zst(..)]))
            || matches!(&result, Returns::Slice(_, _, Some(_)))
            || imports.values().any(|(_, _, r, _)| {
                matches!(
                    r,
                    Returns::NonNull {
                        bytes: 0,
                        from: Some(_),
                        ..
                    }
                )
            })
            || imports.values().any(|(_, args, _, _)| {
                args.iter()
                    .any(|p| matches!(p, None | Some(Scalar::Zst(..) | Scalar::SliceArg(..))))
            })
        {
            let id = (0..=u32::MAX)
                .rev()
                .find(|id| !data.local.contains_key(id) && !data.named.contains_key(id))
                .unwrap();
            data.zst_anchor = Some(id);
            data.local.insert(id, (vec![0; 16], None, false));
        }
        anka_vcode_probe::emit_rs02(
            &func,
            &name,
            &params,
            &result,
            incoming,
            partial,
            cast_word(&abi.ret).is_some(),
            address_return && return_writes == 1,
            &imports,
            &data,
        )
    }
    .unwrap_or_else(|e| fail(&e))
}
