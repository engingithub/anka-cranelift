// Included in rustc_codegen_cranelift::base immediately after CLIF verification.
// This is an extra output for exactly one monomorphization. The host build
// continues normally. No target instruction is derived from the host object.
if let Some(dir) = std::env::var_os("ANKA_WAIT_DIR") {
    use rustc_middle::ty::layout::LayoutOf;
    let id = instance.def_id();
    let local_item = |def: rustc_hir::def_id::DefId, name: &str| {
        def.is_local()
            && tcx.crate_name(def.krate).as_str() == "anka"
            && tcx
                .def_path(def)
                .data
                .iter()
                .map(|p| p.data.get_opt_name())
                .eq(["anka64", "os", name].map(|n| Some(Symbol::intern(n))))
    };
    if tcx
        .def_key(id)
        .get_opt_name()
        .is_some_and(|name| name.as_str() == "encode_wait_result")
        && local_item(id, "encode_wait_result")
    {
        let check = || -> Result<(), String> {
            let [arg] = &fn_abi.args[..] else {
                return Err("expected one argument".into());
            };
            let ty::Ref(_, pointee, rustc_ast::Mutability::Not) = *arg.layout.ty.kind() else {
                return Err("expected a shared ProcessResult reference".into());
            };
            let ty::Adt(def, _) = *pointee.kind() else {
                return Err("expected enum".into());
            };
            let u64_ty = tcx.types.u64;
            let ty::Tuple(fields) = fn_abi.ret.layout.ty.kind() else {
                return Err("expected result pair".into());
            };
            if !def.is_enum()
                || !local_item(def.did(), "ProcessResult")
                || fields.len() != 2
                || fields.iter().any(|field| field != u64_ty)
            {
                return Err("unexpected wait ABI".into());
            }
            // Bind the input pair to the two-word Anka representation only after
            // checking the compiler's layout and discriminants. No host addresses cross.
            let cx = FullyMonomorphizedLayoutCx(tcx);
            let layout = cx.layout_of(pointee);
            if layout.size.bytes() != 16
                || layout.align.abi.bytes() != 8
                || def.variants().len() != 4
            {
                return Err("unsupported ProcessResult layout".into());
            }
            for (i, variant) in def.variants().iter_enumerated() {
                if variant.name.as_str()
                    != ["Exited", "SupervisorFault", "ProtectionFault", "Forced"][i.index()]
                    || def.discriminant_for_variant(tcx, i).val != i.index() as u128
                    || variant.fields.len() != usize::from(i.index() == 0)
                {
                    return Err("unexpected variant".into());
                }
                if i.index() == 0 {
                    let exited = layout.for_variant(&cx, i);
                    if exited.fields.offset(0).bytes() != 8 || exited.field(&cx, 0).ty != u64_ty
                    {
                        return Err("unexpected exit payload".into());
                    }
                }
            }
            let dir = std::path::PathBuf::from(dir);
            std::fs::write(
                dir.join("encode_wait_result.clif"),
                func.display().to_string(),
            )
            .map_err(|e| e.to_string())?;
            let bytes = anka_vcode_probe::emit_wait(&func)?;
            use std::io::Write;
            std::fs::File::create_new(dir.join("encode_wait_result.aom"))
                .and_then(|mut f| f.write_all(&bytes))
                .map_err(|e| e.to_string())
        };
        if let Err(e) = check() {
            tcx.dcx()
                .fatal(format!("Anka64 encode_wait_result failed: {e}"));
        }
    }
}
