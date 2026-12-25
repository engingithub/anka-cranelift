// Included after cg_clif verification for the single guest entry.
if let Some(out) = std::env::var_os("ANKA_GUEST_DIR") {
    let id = instance.def_id();
    if id.is_local() && tcx.crate_name(id.krate).as_str() == "guest" && symbol_name.as_str() == "guest" {
        let emit = || -> Result<(), String> {
            use rustc_middle::mir::{Const, ConstValue, Operand, Rvalue, StatementKind, interpret::Scalar};
            if !fn_abi.args.is_empty() || fn_abi.ret.layout.ty != tcx.types.never {
                return Err("expected guest() -> !".into());
            }
            let file = tcx.sess.source_map().lookup_source_file(tcx.def_span(id).lo());
            if file.src.as_ref().map(|s|s.as_str()) != Some(include_str!("guest_input.rs")) {
                return Err("unreviewed guest".into());
            }
            let mut messages = Vec::new();
            for stmt in &mir.basic_blocks[rustc_middle::mir::START_BLOCK].statements {
                if let StatementKind::Assign(pair) = &stmt.kind
                    && let Rvalue::Use(Operand::Constant(c)) = &pair.1
                    && let Const::Val(ConstValue::Scalar(Scalar::Ptr(ptr, _)), _) = c.const_
                {
                    let (prov, offset) = ptr.prov_and_relative_offset();
                    let alloc = tcx.global_alloc(prov.alloc_id()).unwrap_memory().inner();
                    if offset.bytes() != 0 || alloc.len() != 8 || !alloc.provenance().ptrs().is_empty() {
                        return Err("expected eight literal bytes".into());
                    }
                    messages.push(alloc.inspect_with_uninit_and_ptr_outside_interpreter(0..8));
                }
            }
            let [msg] = messages.as_slice() else { return Err("missing guest literal".into()) };
            let binding = |key| match module.get_name(key) {
                Some(cranelift_module::FuncOrDataId::Func(fid)) => Ok(fid.as_u32()),
                _ => Err(format!("missing PAL binding {key}")),
            };
            let bytes = anka_vcode_probe::emit_guest(&func, binding("anka_stdout_write")?,
                binding("anka_exit")?, (*msg).try_into().map_err(|_|"bad length")?)?;
            let dir = std::path::PathBuf::from(&out);
            std::fs::write(dir.join("guest.clif"),func.display().to_string()).map_err(|e|e.to_string())?;
            std::fs::write(dir.join("main.aom"), bytes).map_err(|e|e.to_string())
        };
        if let Err(e) = emit() { tcx.dcx().fatal(format!("Anka64 guest failed: {e}")); }
    }
}
