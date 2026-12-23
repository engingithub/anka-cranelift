#!/usr/bin/env python3
"""Compile real Anka system code as a no_std library. Run checks on native builds."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]

# Keep upstream implementations in one place. Abort on missing/ambiguous boundaries.
def extract(source, pattern):
    matches = re.findall(pattern, source, re.MULTILINE | re.DOTALL)
    if len(matches) != 1:
        raise ValueError(f"Expected one Anka source match for {pattern}, got {len(matches)}")
    return matches[0]


def prepare(src, dest):
    (dest / "state").mkdir()
    for name in ("state.rs", "state/read_payload.rs"):
        source = (src / name).read_text()
        imports = "use alloc::vec::Vec;\n"
        if name == "state.rs":
            imports += "use alloc::string::String;\n"
        (dest / name).write_text(source.replace("std::", "core::") + "\n" + imports)

    app = (src / "os/application_run.rs").read_text()
    os_code = "\n".join(extract(app, rf"^pub\(crate\) const {key}\b[^;]*;")
                        for key in ("OUTPUT_BYTES", "IO_CHUNK"))
    os_code += "\n" + extract(app, r"^pub\(crate\) fn output_fits\(.*?^}")
    (dest / "output.rs").write_text(
        '#![no_std]\n' + os_code +
        '\n#[unsafe(no_mangle)]\npub extern "C" fn check_output(used: usize, count: u64) -> bool {\n'
        '    output_fits(used, count)\n}\n'
    )
    fabric = (src / "fabric/compiler_trace.rs").read_text()
    config = extract(fabric, r"^#\[derive\([^\n]+\]\npub\(crate\) struct CompilerTraceConfig\b.*?^}(?=\n\npub\(crate\) struct CompilerTraceStorage\b)")
    (dest / "lib.rs").write_text("""#![no_std]
extern crate alloc;
pub mod state;
use state::*;
""" + os_code + "\n" + config.replace("std::", "core::") + "\n" + CHECKS)


CHECKS = """
pub fn check() {
    assert!(output_fits(0, 4096));
    assert!(!output_fits(0, 4097));
    assert!(output_fits(65535, 1));
    assert!(!output_fits(65535, 2));
    assert!(output_fits(65536, 0));
    assert!(!output_fits(65537, 0));
    assert!(!output_fits(usize::MAX, u64::MAX));

    assert_eq!(Permissions::from_bits_checked(31), Some(Permissions(31)));
    assert!(Permissions::from_bits_checked(32).is_none());
    assert!(Permissions::from_bits_checked(1 << 63).is_none());
    let id = ObjectId(1);
    let cap = Capability64::new(id, Generation(2), 8, 16, Permissions::READ);
    assert!(cap.covers(id, 8, 16, Permissions::READ));
    assert!(cap.covers(id, 23, 1, Permissions::READ));
    assert!(!cap.covers(id, 7, 1, Permissions::READ));
    assert!(!cap.covers(id, 23, 2, Permissions::READ));
    assert!(!cap.covers(id, 8, 0, Permissions::READ));
    assert!(!cap.covers(id, u64::MAX, 2, Permissions::READ));
    assert!(!cap.covers(id, 8, u64::MAX, Permissions::READ));
    assert!(!cap.covers(ObjectId(2), 8, 1, Permissions::READ));
    assert!(!cap.covers(id, 8, 1, Permissions::WRITE));

    assert!(CompilerTraceConfig::new(4095).is_err());
    assert!(CompilerTraceConfig::new(262145).is_err());
    for n in [4096, 16384, 262144] {
        let config = CompilerTraceConfig::new(n).unwrap();
        assert_eq!(config.records(), n);
        let expected = n as u64 * (core::mem::size_of::<Transaction>() as u64 + 16)
            + 128 * core::mem::size_of::<FaultRecord>() as u64 + 8192;
        assert_eq!(config.storage_charge(), Some(expected));
    }
}
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--anka", type=Path, default=ROOT.parent / "anka")
    parser.add_argument("--target", help="compile only, using an installed Rust target")
    args = parser.parse_args()
    rustc = [os.environ.get("RUSTC", "rustc"), "--edition=2024", "-Cpanic=abort"]
    if backend := os.environ.get("CG_CLIF_BACKEND"):
        rustc.append(f"-Zcodegen-backend={backend}")
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        prepare(args.anka.resolve() / "src/anka64", work)
        target = ["--target", args.target] if args.target else []
        subprocess.run(rustc + target + ["--crate-type=lib", "--emit=obj", "output.rs"],
                       cwd=work, check=True)
        print(f"core-only OS object compiled for {args.target or 'host'}", flush=True)
        subprocess.run(rustc + target + ["--crate-name=system_probe", "--crate-type=rlib",
                       "-Adead_code", "lib.rs"], cwd=work, check=True)
        print(f"no_std + alloc library compiled for {args.target or 'host'}", flush=True)
        if not args.target:
            (work / "main.rs").write_text("fn main() { system_probe::check(); }\n")
            subprocess.run(rustc + ["main.rs", "--extern", "system_probe=libsystem_probe.rlib"],
                           cwd=work, check=True)
            subprocess.run([work / "main"], cwd=work, check=True)
            print("Host checks passed for output bounds, capabilities and trace charging")


if __name__ == "__main__":
    main()
