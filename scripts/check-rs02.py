"""Build the private RS02 backend and replay its AOM objects on two machines."""
import hashlib
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FILES = ROOT / "compiler/rs02"
RS = runpy.run_path(str(ROOT / "scripts/check-rs01.py"))
K2 = runpy.run_path(str(ROOT / "scripts/check-wait.py"))
run, edit = K2["run"], K2["edit"]


def append(path, code):
    with path.open("a") as stream:
        stream.write("\n" + code + "\n")


def backend(work, out, *, survey=False):
    cg = work / "cg"
    shutil.copytree(RS["TREE"] / "compiler/rustc_codegen_cranelift", cg)
    K2["prepare"](work)
    # Keep all Anka scalar casts in CLIF, including
    # i128, binary16 and binary128 which otherwise use runtime calls.
    point = "    let from_ty = fx.bcx.func.dfg.value_type(from);"
    edit(cg / "src/cast.rs", point, point + '''
    if from_ty.is_float() && matches!(&fx.tcx.sess.target.arch,
        rustc_target::spec::Arch::Other(n) if &**n == "anka64") {
        if to_ty.is_int() {
            return if to_signed {
                fx.bcx.ins().fcvt_to_sint_sat(to_ty, from)
            } else {
                fx.bcx.ins().fcvt_to_uint_sat(to_ty, from)
            };
        }
        if to_ty.is_float() {
            return match from_ty.bits().cmp(&to_ty.bits()) {
                std::cmp::Ordering::Less => fx.bcx.ins().fpromote(to_ty, from),
                std::cmp::Ordering::Greater => fx.bcx.ins().fdemote(to_ty, from),
                std::cmp::Ordering::Equal => from,
            };
        }
    }
    if from_ty.is_int() && to_ty.is_float() && matches!(&fx.tcx.sess.target.arch,
        rustc_target::spec::Arch::Other(n) if &**n == "anka64") {
        return if from_signed {
            fx.bcx.ins().fcvt_from_sint(to_ty, from)
        } else {
            fx.bcx.ins().fcvt_from_uint(to_ty, from)
        };
    }''')
    # Keep comparison operands in their original format on Anka64.
    num = cg / "src/num.rs"
    point = "    let (lhs, rhs) = if *in_lhs.layout().ty.kind() == ty::Float(FloatTy::F16) {"
    edit(num, point, '''    let anka_cmp = matches!(&fx.tcx.sess.target.arch,
        rustc_target::spec::Arch::Other(n) if &**n == "anka64")
        && matches!(bin_op, BinOp::Eq | BinOp::Lt | BinOp::Le | BinOp::Ne | BinOp::Ge | BinOp::Gt);
    let (lhs, rhs) = if !anka_cmp && *in_lhs.layout().ty.kind() == ty::Float(FloatTy::F16) {''')
    edit(num, "let val = codegen_f16_f128::fcmp(fx, fltcc, lhs, rhs);",
         "let val = if anka_cmp { fx.bcx.ins().fcmp(fltcc, lhs, rhs) } "
         "else { codegen_f16_f128::fcmp(fx, fltcc, lhs, rhs) };")
    point = "    let anka_cmp = matches!(&fx.tcx.sess.target.arch,"
    edit(num, point, (FILES / "runtime.rs").read_text() + point)
    point = "    let res = match intrinsic {\n"
    edit(cg / "src/intrinsics/mod.rs", point, point + '''        // Use the pinned intrinsic's C symbol and original precision.
        // FMA rounds once, even on targets without floating instructions.
        sym::fmaf16 | sym::fmaf32 | sym::fmaf64 | sym::fmaf128
        | sym::fmuladdf16 | sym::fmuladdf32 | sym::fmuladdf64 | sym::fmuladdf128
            if matches!(&fx.tcx.sess.target.arch,
                rustc_target::spec::Arch::Other(n) if &**n == "anka64") => {
            fx.anka_fp.push((name, clif_ty.bits(), args.len()));
            let result = fx.lib_call(name, vec![AbiParam::new(clif_ty); args.len()],
                vec![AbiParam::new(clif_ty)], args)[0];
            CValue::by_val(result, layout)
        }
''')
    wide = cg / "src/codegen_i128.rs"
    point = "            let args = [lhs.load_scalar(fx), rhs.load_scalar(fx)];"
    edit(wide, point, """            if matches!(&fx.tcx.sess.target.arch,
                rustc_target::spec::Arch::Other(n) if &**n == "anka64") {
                // Match the target C declaration before cg_clif interns the symbol.
                fx.anka_divrem.push(name);
                let result = fx.create_stack_slot(16, 16);
                let x = fx.create_stack_slot(16, 16);
                let y = fx.create_stack_slot(16, 16);
                let a = lhs.load_scalar(fx);
                let b = rhs.load_scalar(fx);
                x.store(fx, a, MemFlags::trusted());
                y.store(fx, b, MemFlags::trusted());
                let args = [result.get_addr(fx), x.get_addr(fx), y.get_addr(fx)];
                fx.lib_call(name, vec![
                    AbiParam::special(fx.pointer_type, ArgumentPurpose::StructReturn),
                    AbiParam::new(fx.pointer_type), AbiParam::new(fx.pointer_type)
                ], vec![], &args);
                return Some(CValue::by_val(result.load(fx, types::I128, MemFlags::trusted()), lhs.layout()));
            }
""" + point)
    point = "    let oflow_out_place = CPlace::new_stack_slot(fx, fx.layout_of(fx.tcx.types.i32));"
    edit(wide, point, '''    if matches!(&fx.tcx.sess.target.arch,
        rustc_target::spec::Arch::Other(n) if &**n == "anka64") {
        return Some(anka_mul_checked(fx, lhs, rhs, is_signed));
    }
''' + point)
    append(wide, 'include!("anka_checked_mul.rs");')
    shutil.copyfile(FILES / "checked_mul.rs", wide.parent / "anka_checked_mul.rs")
    base = cg / "src/base.rs"
    edit(base, '    include!("anka_hook.rs");', '')
    edit(base, '    func: Function,\n    clif_comments:',
         '    pub(crate) func: Function,\n    clif_comments:')
    # Preserve the allocation identity of b"" through array-to-slice
    # coercion. A dangling integer sentinel cannot supply authority.
    edit(cg / "src/constant.rs", "if alloc.inner().len() == 0 {",
         """if alloc.inner().len() == 0 && !matches!(*ty.kind(), ty::Ref(_, t, Mutability::Not)
                            if matches!(*t.kind(), ty::Array(elem, _) if elem == fx.tcx.types.u8)) {""")
    # Track named static provenance in the same per-function allocation map.
    edit(cg / "src/constant.rs", '                        if fx.clif_comments.enabled() {\n                            fx.add_comment(local_data_id, format!("{:?}", def_id));',
         '                        fx.constants_cx.anon_allocs.insert(alloc_id, data_id);\n                        if fx.clif_comments.enabled() {\n                            fx.add_comment(local_data_id, format!("{:?}", def_id));')
    # Keep the DataId -> rustc allocation map through CLIF finalization.
    edit(base, "    pub(crate) func: Function,", "    pub(crate) func: Function,\n"
         "    pub(crate) anka_allocs: Vec<(u32, rustc_middle::mir::interpret::AllocId)>,")
    edit(cg / "src/constant.rs", "    anon_allocs: FxHashMap<AllocId, DataId>,",
         "    pub(crate) anon_allocs: FxHashMap<AllocId, DataId>,")
    edit(base, "    fx.constants_cx.finalize(",
         "    let anka_allocs = fx.constants_cx.anon_allocs.iter()"
         ".map(|(id,data)|(data.as_u32(), *id)).collect();\n    fx.constants_cx.finalize(")
    edit(base, "CodegenedFunction { symbol_name, func_id, func,",
         "CodegenedFunction { anka_allocs, symbol_name, func_id, func,")
    # Capture imports synthesized by codegen_panic_inner, including those
    # with no MIR Call terminator. A compiler_builtins trap declares none.
    field = "    pub(crate) anka_panics: Vec<rustc_span::def_id::DefId>,\n"
    # Track generated calls by instruction. A matching link name alone
    # must never authorize an unrelated MIR declaration.
    abi = cg / "src/abi/mod.rs"
    point = "        let sig = Signature { params, returns, call_conv: self.target_config.default_call_conv };"
    edit(abi, point, """        // Match the C prototype before interning the intrinsic and any
        // explicit declaration of the same function in this module.
        let anka_compare = name == "memcmp" && matches!(&self.tcx.sess.target.arch,
            rustc_target::spec::Arch::Other(n) if &**n == "anka64");
        let returns = if anka_compare && returns == [AbiParam::new(types::I32)] {
            vec![AbiParam::new(types::I32).sext()]
        } else { returns };
""" + point)
    point = "        let call_inst = self.bcx.ins().call(func_ref, args);"
    edit(abi, point, point + '\n        if anka_compare { self.anka_memcmp.push(call_inst); }')
    field += "    pub(crate) anka_memcmp: Vec<cranelift_codegen::ir::Inst>,\n"
    field += "    pub(crate) anka_divrem: Vec<&'static str>,\n"
    field += "    pub(crate) anka_fp: Vec<(&'static str, u32, usize)>,\n"
    point = "    pub(crate) constants_cx: ConstantCx,"
    edit(cg / "src/common.rs", point, field + point)
    point = "        constants_cx: ConstantCx::new(),"
    edit(base, point, "        anka_memcmp: Vec::new(), anka_panics: Vec::new(), anka_fp: Vec::new(), anka_divrem: Vec::new(),\n" + point)
    point = "    pub(crate) anka_allocs:"
    edit(base, point, field + point)
    point = "    let func_id = fx.module.declare_function(symbol_name, Linkage::Import, &sig).unwrap();"
    edit(base, point, point + "\n    fx.anka_panics.push(def_id);")
    point = "    let anka_allocs ="
    edit(base, point, "    let anka_memcmp = std::mem::take(&mut fx.anka_memcmp); let anka_panics = std::mem::take(&mut fx.anka_panics); let anka_divrem = std::mem::take(&mut fx.anka_divrem); let anka_fp = std::mem::take(&mut fx.anka_fp);\n" + point)
    edit(base, "CodegenedFunction { anka_allocs,", "CodegenedFunction { anka_memcmp, anka_panics, anka_fp, anka_divrem, anka_allocs,")
    driver = cg / "src/driver/aot.rs"
    point = "    let cgus = tcx.collect_and_partition_mono_items(()).codegen_units;"
    edit(driver, point, '''    if matches!(&tcx.sess.target.arch,
        rustc_target::spec::Arch::Other(n) if &**n == "anka64") {
        return run_anka(tcx, target_cpu);
    }
''' + point)
    edit(cg / "src/lib.rs", "#![feature(rustc_private)]", "#![feature(rustc_private, char_internals)]")
    append(driver, 'include!("rs02.rs");')
    shutil.copyfile(FILES / "fold.rs", driver.parent / "anka_fold.rs")
    shutil.copyfile(FILES / "driver.rs", driver.parent / "rs02.rs")
    probe = work / "probe"
    isa = probe / "wasmtime/cranelift/codegen/src/isa/riscv64"
    append(isa / "anka.rs", '#[path="scalar.rs"] pub mod scalar;')
    shutil.copyfile(FILES / "scalar_lower.rs", isa / "scalar.rs")
    subprocess.run(["git", "apply", "--no-index", FILES / "borrow.patch"],
                   cwd=probe / "wasmtime", check=True)
    append(isa / "anka.rs", '#[path="vcode.rs"] pub mod borrow;')
    shutil.copyfile(FILES / "vcode.rs", isa / "vcode.rs")
    ref = probe / "src/reference"
    append(ref / "aom.rs", '#[path="borrow.rs"] pub mod borrow;')
    append(ref / "aom.rs", '#[cfg(test)] #[path="borrow_link.rs"] mod borrow_link;')
    shutil.copyfile(FILES / "borrow_lower.rs", ref / "borrow.rs")
    shutil.copyfile(FILES / "borrow_link.rs", ref / "borrow_link.rs")
    append(probe / "src/lib.rs", 'pub use guest::aom::borrow::emit_borrow;')
    append(ref / "aom.rs", '''#[path="rs02.rs"] pub mod rs02;
#[cfg(test)] #[path="rs02_link.rs"] mod rs02_link;''')
    shutil.copyfile(FILES / "emit.rs", ref / "rs02.rs")
    shutil.copyfile(FILES / "calls.rs", ref / "calls.rs")
    shutil.copyfile(FILES / "atomic.rs", ref / "atomic.rs")
    shutil.copyfile(FILES / "parts.rs", ref / "parts.rs")
    shutil.copyfile(FILES / "fallible.rs", ref / "fallible.rs")
    shutil.copyfile(FILES / "bytes.rs", ref / "bytes.rs")
    shutil.copyfile(FILES / "cstring.rs", ref / "cstring.rs")
    shutil.copyfile(FILES / "case.rs", ref / "case.rs")
    shutil.copyfile(FILES / "utf16.rs", ref / "utf16.rs")
    shutil.copyfile(FILES / "spill.rs", ref / "spill.rs")
    shutil.copyfile(FILES / "stack_state.rs", ref / "stack_state.rs")
    shutil.copyfile(FILES / "record.rs", ref / "record.rs")
    shutil.copyfile(FILES / "data.rs", ref / "data.rs")
    shutil.copyfile(FILES / "alu.rs", ref / "alu.rs")
    shutil.copyfile(FILES / "float.rs", ref / "float.rs")
    shutil.copyfile(FILES / "link.rs", ref / "rs02_link.rs")
    append(probe / "src/lib.rs", 'pub use guest::aom::rs02::{emit_rs02, emit_static, Data, LocalKeyCall, CopyElement, IterKind, Returns, Scalar, AllocOp, TryPlan, ByteOp, emit_error_source, CStringOp, Utf16Op, VecLayout, PartOp, SourceOp, WakeOp, emit_waker_static};')

    heap = ROOT / "compiler/rs03"
    append(ref / "aom.rs", '#[path="heap.rs"] pub mod heap;')
    append(ref / "aom.rs", '#[cfg(test)] #[path="heap_link.rs"] mod heap_link;')
    shutil.copyfile(heap / "lower.rs", ref / "heap.rs")
    shutil.copyfile(heap / "link.rs", ref / "heap_link.rs")
    append(probe / "src/lib.rs", 'pub use guest::aom::heap::emit_heap;')

    if survey:
        shutil.copyfile(FILES / "survey.rs", driver.parent / "survey.rs")
    host = RS["BUILD"] / "host/bin"
    sysroot = RS["STAGE1"].parents[2] / "stage0-sysroot"
    env = dict(os.environ, RUSTC=str(host / "rustc"), RUSTFLAGS=f"--sysroot={sysroot} -Awarnings")
    run([host / "cargo", "rustc", "--offline", "--locked", "--lib", "--",
         *(["--cfg", "anka_survey"] if survey else []),
         "-Cstrip=none", "-Zosx-rpath-install-name"], cg, env)
    plugin = out / "librustc_codegen_cranelift.dylib"
    shutil.copyfile(cg / "target/debug" / plugin.name, plugin)
    return plugin


def compile_cases(work, out, plugin):
    flags = [RS["STAGE1"], "-Zunstable-options", f"-Zcodegen-backend={plugin}",
             "--target", RS["TARGET"], "--edition=2024", "--crate-type=lib",
             f'--remap-path-prefix={RS["TREE"]}=/rustc/{RS["REV"]}',
             f"--remap-path-prefix={work}=/rs02"]
    library = RS["TREE"] / "library"
    metadata = [*flags, "-Zalways-encode-mir", "-O", "--emit=metadata"]
    core = ["--extern", "core=libcore.rmeta"]
    run([*metadata, "--crate-name=core", library / "core/src/lib.rs"], out)
    run([*metadata, "--crate-name=compiler_builtins", "--cfg", 'feature="compiler-builtins"',
         *core, library / "compiler-builtins/compiler-builtins/src/lib.rs"], out)
    print("PASS target core and compiler_builtins with MIR", flush=True)
    compile_objects(work, out, flags)


def compile_objects(work, out, flags):
    deps = ["--extern", "core=libcore.rmeta", "--extern", "compiler_builtins=libcompiler_builtins.rmeta"]
    obj = [*flags, "-Ccodegen-units=1", "--emit=obj"]
    for name in ("scalar", "consumer", "nonzero"):
        folder = out / name
        folder.mkdir()
        source = (FILES if name == "nonzero" else RS["ROOT"]) / f"{name}.rs"
        shutil.copyfile(source, folder / source.name)
        extra = [] if name == "scalar" else deps
        if name == "nonzero":
            extra = [*deps, "-O", "-Zmir-opt-level=4", "-Zinline-mir=yes"]
        run([*obj, *extra, folder / source.name, "-o", folder / "leaf.aom"], out,
            dict(os.environ, ANKA_RS02_CLIF=str(folder / "leaf.clif")))
    folder = out / "borrow"
    folder.mkdir()
    for name, output in [("read", "read"), ("borrow", "main")]:
        source = folder / f"{name}.rs"
        shutil.copyfile(FILES / source.name, source)
        run([*obj, *deps, source, "-o", folder / f"{output}.aom"], out,
            dict(os.environ, ANKA_RS02_CLIF=str(folder / f"{output}.clif")))

    def reject(body, reason, *options):
        src = work / "reject.rs"
        src.write_text(body)
        dest = work / "reject.aom"
        p = subprocess.run([*obj, *deps, *options, src, "-o", dest], cwd=out,
                           capture_output=True, text=True)
        if p.returncode != 1 or f"Anka64: {reason}" not in p.stderr or dest.exists():
            raise RuntimeError(f"expected clean rejection of {body}\n{p.stderr}")

    # Both calls have the same CLIF signature as the admitted borrow.
    caller = (folder / "borrow.rs").read_text()
    reject(caller.replace("read(value: &u64)", "read(value: *const u64)"),
           "unsupported borrow call")
    reject(caller.replace("let _ =", "let result =").replace("*borrowed", "result"),
           "unsupported shared borrow data flow")
    # The zero index becomes an explicit multiply and pointer addition
    # in direct object mode as well as in a library.
    array = work / "aggregate_ref.rs"
    array.write_text("#![no_std]\n#[unsafe(no_mangle)] pub fn aggregate_ref(x: &mut [u64; 1]) -> u64 { x[0] }\n")
    run([*obj, *deps, "-O", array, "-o", work / "aggregate_ref.aom"], out)
    # Forwarding a tuple preserves its tag. Replacing that field with
    # the neighboring integer must still fail without producing an object.
    aggregate = work / "aggregate.rs"
    aggregate.write_text("#![no_std]\n#[unsafe(no_mangle)] pub fn aggregate"
                         "(x: (u64,*const u8,u64)) -> (u64,*const u8,u64) { x }\n")
    run([*obj, *deps, "-O", aggregate, "-o", work / "aggregate.aom"], out)
    for body, reason in [
        ("fn aggregate_ref(_: &mut [*const u64; 1]) -> u64 { 0 }", "unsupported scalar ABI"),
        ("fn fake(x: &u64) -> u64 { x as *const u64 as u64 }", "scalar reference used as integer"),
        ("fn raw(p: *const u8) -> u64 { p as u64 }", "protected pointer used as integer"),
        ("fn aggregate(x: (u64,*const u8,u64)) -> (u64,*const u8,u64)"
         " { (x.0, x.0 as *const u8, x.2) }", "unprotected record field"),
        ("fn __adddf3(x: f64, y: f64) -> f64 { x + y }", "recursive import unsupported"),
    ]:
        reject("#![no_std]\n#[unsafe(no_mangle)] pub " + body + "\n", reason, "-O")
    print("PASS scalar and shared borrow AOM and seven negative controls", flush=True)


def check_borrow_faults(board, out):
    folder = out / "borrow"
    image = (folder / "user.bin").read_bytes()
    # Replace one instruction, retaining the exact linked layout. MOVI to the
    # cursor lane writes the same zero bits while destroying the pair tag.
    mutations = [
        ("argument", 28, 0x5a800000, 0x58400000, 64, "tag"),
        ("untagged", 12, 0x98180000, 0x59c00000, 20, "tag"),
        ("scalar_cell", 16, 0xb6800001, 0xb6800000, 20, "spill cell"),
        ("missing_save", 20, 0xa5a80000, 0x5b000000, 44, "spill tag"),
        ("misaligned", 44, 0xa2280000, 0xa2280001, 44, "spill cell"),
        ("missing_load", 44, 0xa2280000, 0x5a400000, 48, "tag"),
        ("scalar_read", 44, 0xa2280000, 0xaa280003, 44, "bounds"),
    ]
    reference = board["run"](folder / "user.bin", 0, d=73, payload=0, code_size=76)
    order = [int(line.split()[1]) for line in reference]
    rows = []
    for label, pc, original, bad, fault, reason in mutations:
        if int.from_bytes(image[pc:pc+4], "little") != original:
            raise RuntimeError(f"refresh {label} mutation site")
        path = folder / f"{label}.bin"
        path.write_bytes(image[:pc] + bad.to_bytes(4, "little") + image[pc+4:])
        steps = order.index(fault)
        board["run"](path, 0, d=73, payload=0, code_size=76,
                     failure=f"pc={fault} steps={steps} {reason}")
        rows.append(f"{path.name} {fault} {steps} {reason}\n")
    (folder / "faults.tsv").write_text("".join(rows))
    print(f"PASS standalone QEMU {len(rows)} borrow faults")


def execute(root, out):
    board = runpy.run_path(str(root.parent / "anka-qemu/qemu/check-standalone.py"))
    board["check_link"]()
    check_borrow_faults(board, out)
    maximum = 2**64 - 1
    cases = {
        "borrow": [(x, 0, x) for x in (0, 1, 73, 2**63, maximum)],
        "scalar": [(0, 42, 73), (1, 42, 42), (1, maximum, maximum)],
        "consumer": [(0, 0, 0), (1, 0, 42)],
        "nonzero": [(x, 0, x or 17) for x in (0, 1, 2**63, maximum)],
    }
    for name in ("cargo-1", "cargo-4"):
        if (out / name).is_dir():
            cases[name] = cases["borrow"]
    rows = []
    for name, inputs in cases.items():
        folder = out / name
        n = 4 * len((folder / "user.asm").read_text().splitlines())
        for index, (x, y, result) in enumerate(inputs):
            lines = board["run"](folder / "user.bin", 0, d=x, payload=y, code_size=n)
            pc = {"scalar": 36, "consumer": 24, "nonzero": 24}.get(name, 56)
            if lines[-1] != f"EXIT {pc} {len(lines)-1} {result} 0":
                raise RuntimeError(lines)
            trace = f"{name}/{index}.txt"
            (out / trace).write_text("\n".join(lines) + "\n")
            rows.append(f"{trace} {n} {x} {y} {result}\n")
    (out / "returns.tsv").write_text("".join(rows))
    print(f"PASS standalone QEMU {len(rows)} returns")
    return len(rows)


def check(work):
    RS["verify_core"]()
    version = RS["run"](work, "-Vv")
    if f'commit-hash: {RS["REV"]}' not in version.splitlines():
        raise SystemExit("Run bash scripts/build-rs01.sh first")
    out = work / "out"
    out.mkdir()
    (out / "rustc.txt").write_text(version + "\n")
    plugin = backend(work, out)
    print("PASS built stage-1 cg_clif plugin", flush=True)
    compile_cases(work, out, plugin)
    run(["cargo", "test", "--offline", "--locked", "--lib", "link_rs02"], work / "probe",
        dict(os.environ, ANKA_RS02_DIR=str(out)))
    count = execute(ROOT, out)
    machine = work / "machine"
    run(["cargo", "build", "--offline", "--locked", "--lib", "--target-dir", machine],
        ROOT / "mcpur2")
    run(["rustc", "--edition=2021", FILES / "compare.rs", "--extern",
         f"mcpur2={machine}/debug/libmcpur2.rlib", "-o", work / "compare"], work)
    print(run([work / "compare", out, str(count)], work).strip())
    hashes = "".join(f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.relative_to(out)}\n"
                     for p in sorted(out.rglob("*")) if p.is_file())
    (out / "SHA256SUMS").write_text(hashes)
    shutil.copytree(out, ROOT / "target/rs02", dirs_exist_ok=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="rs02-") as tmp:
        check(Path(tmp).resolve())
