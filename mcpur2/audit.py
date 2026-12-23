"""Report source drift at the reviewed MCPUR-2 integration points, read only."""
import argparse
from pathlib import Path
import subprocess

BASE = "b1c0b0960b8675c2728938b4ea2dfa175a15183f"
ANKA = Path(__file__).resolve().parents[2] / "anka"

# The review includes children of the named Rust modules, even new files.
# This reference watch list is independent of the standalone build.
MODULES = {
    "CPU": "core desc isa state",
    "memory and authority": "fabric pointer_frames scoped_pointers calls static_storage",
    "host dispatch": "os",
    "construction policy": "compiler_run_config source_bundle structures",
}
GROUPS = {"crate": ["Cargo.toml", "Cargo.lock", "build.rs", "src/lib.rs", "src/anka64/mod.rs"]}
for group, modules in MODULES.items():
    GROUPS[group] = [f"src/anka64/{name}{suffix}"
                     for name in modules.split() for suffix in (".rs", "")]


def git(root, *args):
    return subprocess.check_output(["git", "-C", root, *args], text=True)


def changes(root, base):
    if git(root, "rev-parse", "--show-prefix").strip():
        raise ValueError("expected the Anka repository root")
    paths = [path for group in GROUPS.values() for path in group]
    # Compare final working bytes to the review, including committed and
    # unstaged edits. Disable rename detection so both owners see moves.
    changed = git(root, "diff", "--no-ext-diff", "--no-renames", "--name-only",
                  "-z", base, "--", *paths)
    added = git(root, "ls-files", "--others", "--exclude-standard", "-z", "--", *paths)
    files = set(changed.split("\0") + added.split("\0")) - {""}
    return [(group, file) for group, roots in GROUPS.items() for file in sorted(files)
            if any(file == path or file.startswith(path + "/") for path in roots)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--anka", type=Path, default=ANKA)
    root = parser.parse_args().anka
    try:
        head = git(root, "rev-parse", "HEAD").strip()
        drift = changes(root, BASE)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(f"need an Anka checkout containing {BASE}: {error}")
    print(f"MCPUR2.01 review {BASE}, working tree at {head}")
    for group, file in drift:
        print(f"Review {group}: {file}")
    if not drift:
        print("No changes in the reviewed paths")
    return int(bool(drift))


if __name__ == "__main__":
    raise SystemExit(main())
