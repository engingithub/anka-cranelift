// Included after CLIF construction. Recover Rust field identities and
// validate the calls whose semantics disappear in the guest projection.
if let Some(dir) = std::env::var_os("ANKA_SCHEDULE_DIR") {
    let id = instance.def_id();
    if id.is_local()
        && tcx.crate_name(id.krate).as_str() == "anka"
        && tcx
            .def_key(id)
            .get_opt_name()
            .is_some_and(|n| n.as_str() == "is_schedulable")
    {
        use rustc_middle::ty::layout::LayoutOf;
        let check = || -> Result<(), String> {
            let [arg] = &fn_abi.args[..] else {
                return Err("expected one receiver".into());
            };
            let ty::Ref(_, pointee, rustc_ast::Mutability::Not) = *arg.layout.ty.kind() else {
                return Err("expected shared reference".into());
            };
            let ty::Adt(def, _) = *pointee.kind() else {
                return Err("expected Process".into());
            };
            let local = |def: rustc_hir::def_id::DefId, name: &str| {
                def.is_local()
                    && tcx
                        .def_path(def)
                        .data
                        .iter()
                        .map(|p| p.data.get_opt_name())
                        .eq(["anka64", "os", name].map(|s| Some(Symbol::intern(s))))
            };
            if !local(def.did(), "Process")
                || !def.is_struct()
                || fn_abi.ret.layout.ty != tcx.types.bool
            {
                return Err("wrong Process ABI".into());
            }
            let cx = FullyMonomorphizedLayoutCx(tcx);
            let layout = cx.layout_of(pointee);
            let mut offsets = [0; 8];
            let mut running = None;
            for (slot, name) in [
                "state",
                "waiting_on",
                "io_wait",
                "recv_wait",
                "event_wait",
                "heap_free_wait",
                "native_paused",
                "native_wait",
            ]
            .iter()
            .enumerate()
            {
                let (i, _) = def
                    .non_enum_variant()
                    .fields
                    .iter_enumerated()
                    .find(|(_, f)| f.name.as_str() == *name)
                    .ok_or("missing process field")?;
                offsets[slot] = layout.fields.offset(i.index()).bytes();
                let field = layout.field(&cx, i.index()).ty;
                match (slot, field.kind()) {
                    (0, ty::Adt(state, _))
                        if local(state.did(), "ProcessState")
                            && state.is_enum()
                            && state.variants().len() == 4 =>
                    {
                        for (v, variant) in state.variants().iter_enumerated() {
                            if variant.name.as_str()
                                != ["Running", "Zombie", "Free", "Retired"][v.index()]
                                || !variant.fields.is_empty()
                                || state.discriminant_for_variant(tcx, v).val
                                    != v.index() as u128
                            {
                                return Err("lifecycle ABI changed".into());
                            }
                            if variant.name.as_str() == "Running" {
                                running = Some(v.index() as u8);
                            }
                        }
                    }
                    (6, ty::Bool) => {}
                    (1..=5 | 7, ty::Adt(opt, _))
                        if tcx.is_lang_item(opt.did(), rustc_hir::LangItem::Option) => {}
                    _ => return Err("unexpected scheduler field type".into()),
                }
            }
            let mut calls = 0;
            for bb in tcx.optimized_mir(id).basic_blocks.iter() {
                let t = bb.terminator();
                if let rustc_middle::mir::TerminatorKind::Call { func, .. } = &t.kind {
                    let (callee, _) = func.const_fn_def().ok_or("indirect scheduler call")?;
                    let name = tcx.item_name(callee);
                    if calls == 0 {
                        let expr = tcx
                            .sess
                            .source_map()
                            .span_to_snippet(t.source_info.span)
                            .map_err(|_| "unavailable state expression")?;
                        if name.as_str() != "eq"
                            || expr.split_whitespace().collect::<String>()
                                != "self.state==ProcessState::Running"
                        {
                            return Err("unsupported state test".into());
                        }
                    } else if name.as_str() != "is_none"
                        || tcx.crate_name(callee.krate).as_str() != "core"
                    {
                        return Err("unsupported wait query".into());
                    }
                    calls += 1;
                }
            }
            if calls != 7 {
                return Err("unexpected scheduler calls".into());
            }
            let bytes = anka_vcode_probe::emit_schedule(
                &func,
                offsets,
                running.ok_or("missing Running")?,
            )?;
            let dir = std::path::PathBuf::from(dir);
            std::fs::write(dir.join("is_schedulable.clif"), func.display().to_string())
                .map_err(|e| e.to_string())?;
            use std::io::Write;
            std::fs::File::create_new(dir.join("is_schedulable.aom"))
                .and_then(|mut f| f.write_all(&bytes))
                .map_err(|e| e.to_string())
        };
        if let Err(e) = check() {
            tcx.dcx().fatal(format!("Anka64 scheduler: {e}"));
        }
    }
}
