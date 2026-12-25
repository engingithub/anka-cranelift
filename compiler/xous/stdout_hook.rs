// Private cg_clif hook, after verify_func. Only the audited Xous method
// can use the synchronous K3 specialization.
if let Some(out) = std::env::var_os("ANKA_STDOUT_DIR") {
    let id = instance.def_id();
    if id.is_local() && tcx.crate_name(id.krate).as_str() == "xous_stdout"
        && symbol_name == "stdout_write"
    {
        let emit = || -> Result<(), String> {
            let [receiver, buf] = &fn_abi.args[..] else { return Err("wrong arity".into()) };
            let ty::Ref(_, stdout, rustc_ast::Mutability::Mut) = *receiver.layout.ty.kind()
                else { return Err("expected mutable receiver".into()) };
            let ty::Adt(def, _) = *stdout.kind() else { return Err("expected Stdout".into()) };
            let ty::Ref(_, slice, rustc_ast::Mutability::Not) = *buf.layout.ty.kind()
                else { return Err("expected shared slice".into()) };
            if !def.did().is_local() || tcx.item_name(def.did()).as_str() != "Stdout"
                || !def.is_struct() || !def.non_enum_variant().fields.is_empty()
                || tcx.item_name(id).as_str() != "write"
                || !matches!(slice.kind(), ty::Slice(t) if *t == tcx.types.u8)
            {
                return Err("expected Stdout::write(&mut self, &[u8])".into());
            }
            let ty::Adt(result, args) = *fn_abi.ret.layout.ty.kind() else {
                return Err("missing Result".into());
            };
            if tcx.item_name(result.did()).as_str() != "Result" || args.type_at(0) != tcx.types.usize {
                return Err("wrong result".into());
            }
            let mut methods = Vec::new();
            for bb in mir.basic_blocks.iter() {
                if let rustc_middle::mir::TerminatorKind::Call { func, .. } = &bb.terminator().kind {
                    let (callee, _) = func.const_fn_def().ok_or("indirect call")?;
                    let name = tcx.item_name(callee).to_string();
                    if matches!(name.as_str(), "lend" | "log_server") &&
                        !(callee.is_local() && tcx.is_foreign_item(callee)) {
                        return Err("wrong service binding".into());
                    }
                    methods.push(name);
                }
            }
            if methods != ["log_server", "chunks", "into_iter", "next", "iter_mut", "zip",
                           "into_iter", "next", "into", "lend", "unwrap"] {
                return Err("changed Xous write calls".into());
            }
            let binding = |name| match module.get_name(name) {
                Some(cranelift_module::FuncOrDataId::Func(fid)) => Ok(fid.as_u32()),
                _ => Err("missing log service"),
            };
            let bytes = anka_vcode_probe::emit_stdout(&func, binding("log_server")?, binding("lend")?)?;
            // Guard the whole source, including the byte-copy loop and Result mapping.
            let file = tcx.sess.source_map().lookup_source_file(tcx.def_span(id).lo());
            if file.src.as_ref().map(|s| s.as_str()) != Some(include_str!("stdout_input.rs")) {
                return Err("unreviewed Xous source".into());
            }
            let dir = std::path::PathBuf::from(out);
            std::fs::write(dir.join("stdout_write.clif"), func.display().to_string()).map_err(|e|e.to_string())?;
            std::fs::write(dir.join("calls.txt"), methods.join("\n")).map_err(|e|e.to_string())?;
            use std::io::Write;
            std::fs::File::create_new(dir.join("stdout_write.aom"))
                .and_then(|mut file| file.write_all(&bytes)).map_err(|e| e.to_string())
        };
        if let Err(e) = emit() {
            tcx.dcx().fatal(format!("Anka64 stdout_write failed: {e}"));
        }
    }
}
