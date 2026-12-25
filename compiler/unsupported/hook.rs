// Included after cg_clif verifies the local function.
if let Some(out) = std::env::var_os("ANKA_FALLBACK_DIR") {
    let id = instance.def_id();
    if id.is_local() && matches!(tcx.crate_name(id.krate).as_str(), "fallback" | "anka_pal")
        && let Some(name) = symbol_name.as_str().strip_prefix("pal_")
    {
        let emit = || -> Result<(), String> {
            let file = tcx.sess.source_map().lookup_source_file(tcx.def_span(id).lo());
            if file.src.as_ref().map(|s| s.as_str()) != Some(include_str!("fallback_input.rs")) {
                return Err("unreviewed fallback source".into());
            }
            if matches!(name, "stdout_write" | "stdin_read") {
                let [_, buf] = &fn_abi.args[..] else { return Err("wrong arity".into()) };
                let ty::Ref(_, slice, mutability) = *buf.layout.ty.kind()
                    else { return Err("expected slice reference".into()) };
                if !matches!(slice.kind(), ty::Slice(t) if *t == tcx.types.u8)
                    || (mutability == rustc_ast::Mutability::Mut) != (name == "stdin_read") {
                    return Err("wrong slice type".into());
                }
            }
            if matches!(name, "sleep" | "instant_now") {
                let mut names = Vec::new();
                for bb in mir.basic_blocks.iter() {
                    if let rustc_middle::mir::TerminatorKind::Call { func, .. } = &bb.terminator().kind {
                        let (callee, _) = func.const_fn_def().ok_or("indirect panic")?;
                        names.push(tcx.item_name(callee).to_string());
                    }
                }
                if names != ["panic_fmt"] { return Err(format!("unexpected calls {names:?}")); }
            }
            let bytes = anka_vcode_probe::emit_fallback(&func, name)?;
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
