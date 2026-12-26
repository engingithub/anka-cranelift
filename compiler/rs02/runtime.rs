    // These calls have no MIR declaration. Carry their exact signature
    // to Anka's object emitter alongside the generated CLIF.
    if matches!(&fx.tcx.sess.target.arch,
        rustc_target::spec::Arch::Other(n) if &**n == "anka64")
        && matches!(bin_op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div)
    {
        let ty = fx.bcx.func.dfg.value_type(lhs);
        let names = match ty {
            types::F16 => ["__addhf3", "__subhf3", "__mulhf3", "__divhf3"],
            types::F32 => ["__addsf3", "__subsf3", "__mulsf3", "__divsf3"],
            types::F64 => ["__adddf3", "__subdf3", "__muldf3", "__divdf3"],
            types::F128 => ["__addtf3", "__subtf3", "__multf3", "__divtf3"],
            _ => unreachable!(),
        };
        let name = names[match bin_op {
            BinOp::Add => 0, BinOp::Sub => 1, BinOp::Mul => 2, BinOp::Div => 3,
            _ => unreachable!(),
        }];
        fx.anka_fp.push((name, ty.bits(), 2));
        let value = fx.lib_call(name, vec![AbiParam::new(ty); 2], vec![AbiParam::new(ty)], &[lhs, rhs])[0];
        return CValue::by_val(value, in_lhs.layout());
    }
