// Included immediately after verify_func in the private K2 cg_clif build.
if let Some(out) = std::env::var_os("ANKA_XOUS_DIR") {
    let id = instance.def_id();
    if id.is_local() && tcx.crate_name(id.krate).as_str() == "xous_pal"
        && symbol_name == "abort_internal"
    {
        let emit = || -> Result<(), String> {
            if !fn_abi.args.is_empty() || fn_abi.ret.layout.ty != tcx.types.never
                || tcx.item_name(id).as_str() != "abort_internal"
            {
                return Err("expected abort_internal() -> !".into());
            }
            let mut calls = mir.basic_blocks.iter().filter_map(|bb| {
                if let rustc_middle::mir::TerminatorKind::Call { func, .. } = &bb.terminator().kind {
                    Some(func.const_fn_def())
                } else {
                    None
                }
            });
            let Some(Some((callee, _))) = calls.next() else {
                return Err("missing direct exit call".into());
            };
            let sig = tcx.fn_sig(callee).skip_binder().skip_binder();
            if calls.next().is_some() || !callee.is_local() || !tcx.is_foreign_item(callee)
                || tcx.item_name(callee).as_str() != "exit"
                || sig.inputs() != [tcx.types.u32] || sig.output() != tcx.types.never
            {
                return Err("expected a single foreign exit(u32) -> !".into());
            }
            let Some(cranelift_module::FuncOrDataId::Func(exit_id)) =
                module.get_name("anka_sys_exit")
            else {
                return Err("wrong exit binding".into());
            };
            let bytes = anka_vcode_probe::emit_abort(&func, exit_id.as_u32())?;
            let dir = std::path::PathBuf::from(out);
            std::fs::write(dir.join("abort_internal.clif"), func.display().to_string())
                .map_err(|e| e.to_string())?;
            use std::io::Write;
            std::fs::File::create_new(dir.join("abort_internal.aom"))
                .and_then(|mut file| file.write_all(&bytes))
                .map_err(|e| e.to_string())
        };
        if let Err(e) = emit() {
            tcx.dcx().fatal(format!("Anka64 abort_internal failed: {e}"));
        }
    }
}
