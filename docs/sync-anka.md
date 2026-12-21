# Keeping the Anka consumers in sync

The working tree in `~/git/cee/anka` is the source of truth. The synchronization command lives in `anka-cranelift` and drives both sibling projects. It does not pull, commit, edit Anka, change branches or install a background service.

## Daily use

Run these commands from `~/git/cee/anka-cranelift`. From `anka-qemu`, use `python3 -B ../anka-cranelift/scripts/sync_anka.py` with the same options.

| Command | Behavior |
|---|---|
| `python3 -B scripts/sync_anka.py` | Verify the current tree, skipping a previously successful build if inputs and products still match |
| `python3 -B scripts/sync_anka.py --status` | Report changes or an active or interrupted stage without starting a build. Exit 0 means current, 1 means refresh needed and 2 indicates a setup error |
| `python3 -B scripts/sync_anka.py --watch` | Keep a foreground process running and verify after two stable source scans. Stop with Ctrl-C |
| `python3 -B scripts/sync_anka.py --force` | Rerun the normal checks even if the receipt matches |
| `python3 -B scripts/sync_anka.py --full` | Include the release tests, exhaustive Cranelift sweep and two-generation CC2 witness |

For day-to-day work, start the watcher in a separate terminal. It checks content every 15 seconds by default. Use `--interval 60` to reduce scanning. Use `--watch --full` if every change needs the compiler fixed point. The full run can take many minutes. For a release candidate, use `--full --force` and keep all three working trees stable until it completes.

A watcher owns the build lock for its lifetime. Stop it before running a second synchronization or a separate build in the same output directories. The watcher checks once on startup and responds to source changes, including uncommitted edits, new files, branch switches and deletions. After a failed attempt it waits for a different input snapshot. To retry the same inputs after fixing a machine problem, stop the watcher and rerun the command. A one-shot invocation or status check also detects changed or missing generated products.

## What happens automatically

1. Hash the Anka sources, compiler and linker inputs, configurations, scripts, theories, vendored inputs and Cargo files. Hash the consumers' build inputs, tracked or untracked, and record the Rust and C compiler versions. Documentation-only changes and build directories are outside the source scan. Anka's Git revision is recorded for traceability. Working-tree content determines whether to rebuild.
2. Run the frame loader tests in release mode with default features and with `qemu-frames`. The test target directory is under `anka-cranelift/target`.
3. Run the normal `anka-qemu/build.sh` against the same Anka checkout. This regenerates the ISA description, decoder, diagnostic inputs, Rust bridge, guest ankald, linked fixtures and emulator. The build checks the reviewed ISA baseline and compares QEMU execution with Anka. It also checks profile boundaries on raw and linked guests. Then run the benchmark tests.
4. Run the Cranelift project tests and regenerate the protected AOM fixtures with the pinned Wasmtime source and private Anka copy. Run all six C03.13 link orders using the standard sibling QEMU and guest linker. Each must return 164.
5. Run the C03.15 two-file reference, strict and batched checks with failure injection. Full mode also runs the guest compiler fixed point, compares both generations against the reference and checks the application exit.
6. Recheck the inputs and record the verified product hashes only after all stages succeed. The normal mode never counts as full verification. A failed or interrupted run leaves a pending marker and cannot certify the outputs. Builds update generated files in place. There is no automatic binary rollback.

## Requirements and evidence

Use the existing sibling layout with `anka`, `anka-qemu`, `anka-cranelift` and `wasmtime` under the same parent. The Cranelift Cargo manifest uses `../anka`. A conflicting `ANKA_SRC` is rejected to avoid comparing different trees. Install the normal QEMU build tools and populate the Cargo cache for the offline guest-tool build. The watcher executes local build scripts, so use it with trusted checkouts.

The local record lives at `anka-cranelift/target/anka-sync/verified.json`. Timestamped directories contain the change list, individual stage logs and the receipt for a successful run. `pending.json` names the last unfinished stage. The CC2 log points to its separate evidence directory in `anka-qemu/build/point`. The same inputs can be rebuilt if a dependency cache or external build tool changed outside the scan. Use `--force` in that case.

## When a change needs engineering review

| Failure | First place to look |
|---|---|
| Frame loader rejects an image | Compare Anka's canonical parser and loader with the QEMU and Cranelift manifest emitters. AOM and protected frame versions evolve separately. |
| ISA diff | Review `anka-qemu/build/isa.tsv` against `baseline.tsv`. Update decoding, bridge behavior, fault cases and Cranelift lowering before accepting a new baseline. |
| API, policy or dependency mismatch | Read the failed Cargo or native build log, then update the specific consumer adapter, resource contract or reviewed lockfile. |
| Link or guest exit mismatch | Compare the generated modules, guest linker, symbol types, relocations, frame metadata and first differing instruction. |
| CC2 mismatch | Check preprocessing identity, stage order, image bytes, entry and literal boundary. Preserve both artifacts and the first differing byte. |

The command deliberately does not change instruction semantics, rewrite ABI versions, raise resource limits or replace expected results automatically. It incorporates compatible changes by rebuilding from the live source and stops at evidence of incompatibility. A passing run covers the selected suites. It does not establish full architectural equivalence or standalone OS self-hosting.

## Checking custom QEMU resource profiles

Synchronization clears inherited guest settings for reproducible default checks. It tracks the Rust profile reader and the short and long kernel test images alongside the emulator. The native build exercises nondefault settings in isolated processes, including a 135,005-step program and explicit scheduler exhaustion.

To check all six C03.13 link orders with your own settings, follow the [QEMU profile guide](https://github.com/engingithub/anka-qemu/blob/main/docs/run-profiles.md) to create the two example files. From the Cranelift checkout run

```bash
export ANKA_QEMU_CONFIG="$PWD/../anka-qemu/build/board.conf"
export ANKA_APPLICATION_RUN_CONFIG="$PWD/../anka-qemu/build/application.conf"
../anka-qemu/build/target/release/anka-linker --limits
python3 -B scripts/check-c03-qemu.py
```

The packager and QEMU inherit the same paths. Each order should return 164. Setting `max_modules=2` should reject this three-module workload before the VM starts. Restore the setting before rerunning. A custom run leaves the default sync receipt unchanged.
