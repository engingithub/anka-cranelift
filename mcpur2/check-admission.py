"""Rebuild the pinned boot and check alternate Anka policies end to end."""
import os
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
config = root.parent / "anka/config"


def checked(*args, env=None):
    return subprocess.run(args, cwd=root, env=env, check=True, text=True,
                          stdout=subprocess.PIPE).stdout


def select(folder, filename, **changes):
    lines = (config / filename).read_text().splitlines()
    for i, line in enumerate(lines):
        key = line.partition("=")[0]
        if key in changes:
            lines[i] = f"{key}={changes.pop(key)}"
    assert not changes
    path = folder / filename
    path.write_text("\n".join(lines) + "\n")
    return str(path)


def main():
    env = os.environ.copy()
    for key in ["ANKA_COMPILER_RUN_CONFIG", "ANKA_LINKER_MEMORY_CONFIG"]:
        env.pop(key, None)
    cargo = ["cargo", "run", "--locked", "--offline", "--release"]
    build = [*cargo, "--example", "link_boot", "--", "--admission"]
    checked(*build, env=env)
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        env["ANKA_COMPILER_RUN_CONFIG"] = select(
            folder, "compiler-run.conf", application_output_bytes=786432,
            control_work=9000000, link_dispatches=3000000)
        env["ANKA_LINKER_MEMORY_CONFIG"] = select(
            folder, "linker-memory.conf", application_stack_bytes=32768,
            application_placement_base=131072)
        checked(*build, tmp, env=env)
        disk = folder / "admit.disk"
        raw = disk.read_bytes()
        assert int.from_bytes(raw[2672:2680], "little") == 3000000
        trace = checked(*cargo, "--manifest-path", "mcpur2/Cargo.toml", "--",
                        "--rom", "--admit", disk, "--budget", "200000",
                        folder / "admit.rom")
        # Use actual physical bus writes and the guest's stack register.
        for offset, value in [(96, 786432), (104, 786432), (120, 9000000)]:
            assert f"[{131072 + offset:#x}]={value:#x}" in trace
        assert f"R15={0x20000 + 8192 + 32768} " in trace
        assert "R0=42 -> User" in trace and trace.endswith("-> Halted\n")
        byte_disk = folder / "ba155.disk"
        assert byte_disk.read_bytes()[3072:6736] == (
            root.parent / "anka/scripts/fixtures/ba155-byte-sites.aom").read_bytes()
        byte_trace = checked(*cargo, "--manifest-path", "mcpur2/Cargo.toml", "--",
                             "--rom", "--ba155", byte_disk, "--budget", "300000",
                             folder / "ba155.rom")
        assert f"R15={0x20000 + 20480 + 32768} " in byte_trace
        assert "R0=255 -> User" in byte_trace and byte_trace.endswith("-> Halted\n")
        print("Reproduced default artifacts and booted alternate application profile")


if __name__ == "__main__":
    main()
