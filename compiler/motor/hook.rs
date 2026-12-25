// Included in private cg_clif after verify_func.
if let Some(out) = std::env::var_os("ANKA_MOTOR_DIR") {
    let id = instance.def_id();
    let name = symbol_name.as_str();
    if id.is_local() && tcx.crate_name(id.krate).as_str() == "motor_pal"
        && matches!(name, "stdout_write" | "motor_exit" | "abort_internal")
    {
        let emit = || -> Result<(), String> {
            let binding = |key| match module.get_name(key) {
                Some(cranelift_module::FuncOrDataId::Func(fid)) => Ok(Some(fid.as_u32())),
                _ => Err("missing Motor binding"),
            };
            let item = tcx.item_name(id);
            let runtime = match name {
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
                    let mut names = Vec::new();
                    for bb in mir.basic_blocks.iter() {
                        if let rustc_middle::mir::TerminatorKind::Call { func, .. } = &bb.terminator().kind {
                            let (callee, _) = func.const_fn_def().ok_or("indirect write call")?;
                            names.push(tcx.item_name(callee).to_string());
                        }
                    }
                    if names != ["write", "map_err"] {return Err("unexpected write calls".into());}
                    binding("anka_motor_write")?
                }
                "motor_exit" => {
                    if item.as_str() != "exit" || fn_abi.args.len() != 1
                        || fn_abi.args[0].layout.ty != tcx.types.i32 || fn_abi.ret.layout.ty != tcx.types.never {
                        return Err("expected exit(i32) -> !".into());
                    }
                    binding("anka_motor_exit")?
                }
                _ => {
                    if item.as_str() != "abort_internal" || !fn_abi.args.is_empty() || fn_abi.ret.layout.ty != tcx.types.never {
                        return Err("expected abort_internal() -> !".into());
                    }
                    None
                }
            };
            let bytes = anka_vcode_probe::emit_motor(&func, name, runtime)?;
            let file = tcx.sess.source_map().lookup_source_file(tcx.def_span(id).lo());
            if file.src.as_ref().map(|s| s.as_str()) != Some(include_str!("motor_input.rs")) {
                return Err("unreviewed Motor source".into());
            }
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
