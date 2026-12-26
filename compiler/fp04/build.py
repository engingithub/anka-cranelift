"""Build FP04 providers from the pinned compiler-builtins, outside its source tree."""
import hashlib
import re
import runpy
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
DIGESTS = {
    "add": "aa36b69981d51e3836f7dbe17eaff14489cc26977a27252a5ae16ae3c7d46a8e",
    "sub": "4f335dc758a5fc0a819caaa63d43e1f9796d84813cd908463546f3472d2b2bb8",
    "mul": "b599ccf9d24d630b7781e6d2075bfc0d0844042fb3bc3452e6498f6feda001f7",
    "div": "b37a7b8179f7e9b9ed19561ed5385ed582629999485ee2c787d31c5adf336a11",
}

PRELUDE = """#![no_std]
#![feature(f16, f128)]
#![allow(improper_ctypes_definitions, unused_imports, unused_parens)]
extern crate compiler_builtins as cb;
use cb::int;
mod float {
    pub use crate::cb::float::{Float, HalfRep};
"""


def division(text, bits):
    # Evaluate the pinned iteration schedule and error bound at compile time.
    # A counted loop avoids materializing Option<usize> for Range::next.
    for fn in ("get_iterations", "reciprocal_precision"):
        call = fn + "::<F>()"
        text = text.replace(call + ";", "const { " + call + " };", 1)
    # Inline next_guess at its concrete integer width. Full iterations
    # run only for binary32 on this 64-bit target.
    text, guess = text.split("/// Perform one iteration")
    body = guess.split("\n{\n", 1)[1].split("\n}", 1)[0]
    for kind, suffix, width in (("half", "_hw", bits // 2), ("full", "", bits)):
        text = text.replace(f"for _ in 0..{kind}_iterations {{",
                            f"let mut n = {kind}_iterations; while n != 0 {{ n = n - 1;")
        x, b = "x_uq0" + suffix, "b_uq1" + suffix
        if width == 128:
            # No full-width iteration here. Keep it impossible to select one.
            text = text.replace("let mut x_uq0 = if half_iterations > 0 {",
                                "const { assert!(get_iterations::<F>().0 > 0); }\n"
                                "let mut x_uq0 = {")
            start = text.index("} else {", text.index("let mut x_uq0 = {"))
            end = text.index("\n    };", start)
            text = (text[:start] + text[end:]).replace("half_iterations, full_iterations) = const",
                                                       "half_iterations, _) = const")
        else:
            inline = f"{{ type I = u{width}; let x_uq0 = {x}; let b_uq1 = {b};\n{body}\n}}"
            text = text.replace(f"next_guess({x}, {b})", inline)
    return text


def provider(source, op, bits, mode):
    name = f"__{op}{mode}3"
    text = source.split("intrinsics!")[0]
    header = PRELUDE
    if op == "sub":
        # Use the actual subtraction wrapper, including the sign-bit flip.
        add = f"__add{mode}3"
        header += f'pub mod add {{ unsafe extern "C" {{ pub fn {add}(a:f{bits}, b:f{bits})->f{bits}; }} }}\n'
        wrapper = source[source.index(f'pub extern "C" fn {name}'):].split("\n    }")[0]
        text += '#[unsafe(no_mangle)]\n' + wrapper.replace(" {\n", " { unsafe {\n", 1) + "\n}}"
    else:
        # Generate one C definition per object. Concrete primitive operations
        # avoid generic operator calls, caller locations and AddAssign borrows.
        signature = f'type F = f{bits};\n#[unsafe(no_mangle)]\npub extern "C" fn {name}(a:F,b:F)->F {{'
        text = re.sub(rf"fn {op}<F: Float>.*?\n\{{", signature, text, flags=re.S)
        if op == "div":
            text = division(text, bits)
        main, sep, utilities = text.partition("const fn get_iterations")
        word = f"u{bits}"
        main = main.replace("F::Int", word).replace("MinInt::ZERO", "0")
        main = re.sub(r"\b([a-z_0-9]+) (<<|>>|[-+|&])=\s+([^;]+);", r"\1 = \1 \2 (\3);", main)
        # Restore type inference formerly supplied by generic bounds.
        for expr in ("a_exponent" if op == "add" else "product_exponent",
                     "recip_precision", "max_exponent", "(max_exponent - 1)",
                     "(sticky as u32)", "(2 + 1)", "(4 + 1)"):
            main = main.replace(expr + ".cast()", f"({expr} as {word})")
        main = main.replace(".into()", f" as {word}")
        # FP01 specifies a canonical positive quiet NaN for arithmetic.
        main = re.sub(r"[ab]_(abs|rep) \| quiet_bit", "qnan_rep", main)
        if bits == 128 and op in ("mul", "div"):
            # Avoid the aggregate u256 ABI. The same high limb is needed
            # for the quotient estimate and the normalized product.
            header += (HERE / "widen.rs").read_text()
            main = re.sub(r"a_significand\s+\.widen_mul\(b_significand << exponent_bits\)\s+\.lo_hi\(\)",
                          "wide_product!(a_significand, b_significand << exponent_bits)", main)
            main = main.replace("x_uq0.widen_mul(a_significand << 1).hi()",
                                "wide_product!(x_uq0, a_significand << 1).1")
        text = main + sep + utilities
    return header + "mod " + op + " {\n" + text + "\n}}\n"


def build(work, out, plugin, rs):
    src = rs["TREE"] / "library/compiler-builtins/compiler-builtins/src"
    stage = work / "fp04"
    dest = out / "fp04"
    stage.mkdir()
    dest.mkdir()
    flags = [rs["STAGE1"], "-Zunstable-options", f"-Zcodegen-backend={plugin}",
             "--target", rs["TARGET"], "--edition=2024", "--crate-type=lib",
             "-Ccodegen-units=1", "-O", "--extern", f"core={out}/libcore.rmeta",
             "--cfg", "f16_enabled", "--cfg", "f128_enabled",
             f"--remap-path-prefix={work}=/fp04", f'--remap-path-prefix={rs["TREE"]}=/rust']
    subprocess.run([*flags, "--crate-name=compiler_builtins", "-Zalways-encode-mir",
                    "--emit=metadata", "--cfg", 'feature="compiler-builtins"',
                    "--cfg", 'feature="unstable-public-internals"', src / "lib.rs"],
                   cwd=stage, check=True)
    for op, digest in DIGESTS.items():
        raw = (src / f"float/{op}.rs").read_bytes()
        if hashlib.sha256(raw).hexdigest() != digest:
            raise ValueError(f"Review changed compiler-builtins float/{op}.rs")
        for bits, mode in [(16, "hf"), (32, "sf"), (64, "df"), (128, "tf")]:
            path = stage / f"{op}{bits}.rs"
            if op == "div" and bits == 16:
                path.write_text((HERE / "div16.rs").read_text())
            else:
                path.write_text(provider(raw.decode(), op, bits, mode))
            subprocess.run([*flags, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                            f"-Ldependency={out}", "-Zmir-opt-level=4", "-Zinline-mir=yes",
                            "-Zinline-mir-threshold=2000", "--emit=obj", path,
                            "-o", dest / f"__{op}{mode}3.aom"], cwd=stage, check=True)
    fused = out / "fused"
    fused.mkdir()
    archive = fused / "libfused.rlib"
    subprocess.run([*flags, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                    f"-Ldependency={out}", "-Zmir-opt-level=4", "-Zinline-mir=yes",
                    "-Zinline-mir-threshold=2000", "--emit=link", HERE / "fused.rs",
                    "-o", archive], cwd=stage, check=True)
    runpy.run_path(str(HERE.parent / "rs031/test.py"))["unpack"](archive, fused)
    vectors = runpy.run_path(str(HERE / "vectors.py"))["vectors"]
    (dest / "vectors.txt").write_text("".join(vectors()))
    print("PASS compiled 20 FP04 runtime providers", flush=True)
