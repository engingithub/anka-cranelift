// The included rust-src stubs are handled by fallback_hook.rs.
if let Some(out) = std::env::var_os("ANKA_PAL_DIR") {
    let id = instance.def_id();
    if id.is_local() && tcx.crate_name(id.krate).as_str() == "anka_pal"
        && let Some(name) = symbol_name.as_str().strip_prefix("anka_")
    {
        let emit = || -> Result<(), String> {
            let file = tcx.sess.source_map().lookup_source_file(tcx.def_span(id).lo());
            if file.src.as_ref().map(|s| s.as_str()) != Some(include_str!("pal_input.rs")) {
                return Err("unreviewed Anka PAL source".into());
            }
            let binding = |key| match module.get_name(key) {
                Some(cranelift_module::FuncOrDataId::Func(fid)) => Ok(fid.as_u32()),
                _ => Err("missing Anka syscall binding"),
            };
            let item = tcx.item_name(id);
            let bytes = match name {
                "stdout_write" => {
                    let [receiver, buf] = &fn_abi.args[..] else { return Err("wrong arity".into()) };
                    let ty::Ref(_, stdout, rustc_ast::Mutability::Mut) = *receiver.layout.ty.kind()
                        else { return Err("expected mutable receiver".into()) };
                    let ty::Adt(def, _) = *stdout.kind() else { return Err("expected Stdout".into()) };
                    let ty::Ref(_, slice, rustc_ast::Mutability::Not) = *buf.layout.ty.kind()
                        else { return Err("expected shared slice".into()) };
                    if item.as_str() != "write" || !def.did().is_local()
                        || tcx.item_name(def.did()).as_str() != "Stdout"
                        || !matches!(slice.kind(), ty::Slice(t) if *t == tcx.types.u8) {
                        return Err("expected Stdout::write(&mut self, &[u8])".into());
                    }
                    anka_vcode_probe::emit_write(&func, binding("anka_sys_write")?)
                }
                "exit" if item.as_str() == "exit" && fn_abi.args.len() == 1
                    && fn_abi.args[0].layout.ty == tcx.types.i32 && fn_abi.ret.layout.ty == tcx.types.never =>
                    anka_vcode_probe::emit_motor(&func, name, Some(binding("anka_sys_exit")?)),
                "abort_internal" if item.as_str() == name && fn_abi.args.is_empty()
                    && fn_abi.ret.layout.ty == tcx.types.never =>
                    anka_vcode_probe::emit_abort(&func, binding("anka_sys_exit")?),
                "stdout_flush" if item.as_str() == "flush" =>
                    anka_vcode_probe::emit_fallback(&func, name),
                _ => Err("unexpected Anka PAL signature".into()),
            }?;
            let dir = std::path::PathBuf::from(&out);
            std::fs::write(dir.join(format!("{name}.clif")), func.display().to_string()).map_err(|e|e.to_string())?;
            use std::io::Write;
            std::fs::File::create_new(dir.join(format!("{name}.aom")))
                .and_then(|mut file| file.write_all(&bytes)).map_err(|e|e.to_string())
        };
        if let Err(e) = emit() {
            tcx.dcx().fatal(format!("Anka64 {name} failed: {e}"));
        }
    }
}
