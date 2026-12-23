# Self-hosted Anka64 on QEMU and the path to guest Rust

C03.14 and [C03.15](C03-integration.md#c0315--cc2-fixed-point-under-qemu) passed. Start C03.16 by identifying the remaining host operations between guest jobs. Keep `anka` as the architecture and compiler reference and `anka-cranelift` as the independent AOM producer. Paths below assume sibling checkouts.

The [Anka64 platform roadmap](Anka64-self-hosting.md) defines the proposed hardware boundary, SH01 through SH10 and the Rust bootstrap sequence. Use the [synchronization guide](sync-anka.md) when the Anka working tree changes.

## What exists

- Anka reports an exact CC2 fixed point for TC144. The reference is `anka/src/anka64/cc2_fixed_point.rs`. Its comparison includes linked bytes, code size, literal start and entry. Repeat it on the selected sources before comparing QEMU results.
- The QEMU benchmarks already run guest compiler and linker workloads. See `anka-qemu/bench/work.rs` and `docs/P2.2-compact-emission.md` in that repository. Their host driver passes files between jobs. They provide a starting point for the execution bridge.
- C03.13 generated three modules from host CLIF. A temporary QEMU relink with a current Anka bridge and guest linker returned 164 in all six orders. The previous installed build rejected AOM v6. [C03.14](C03-integration.md#c0314--reproducible-qemu-integration) replaced it with a verified regular build. The current protected manifest is v7. Track those versions separately.
- QEMU's development application mode delegates work to Anka's Rust runtime. Count which stages execute under QEMU, which instructions use Rust fallback and who selects each next job. A guest exit code alone cannot establish compiler self-hosting.

## C03.14 — Reproduce the current QEMU build

1. In a clean build directory, capture the Anka, QEMU integration and Cranelift source revisions, source digests including local changes, QEMU source release, tool versions, Cargo locks, features and compiler limits. Preserve existing working trees. Run the Anka frame-loader regressions in ordinary and `qemu-frames` configurations.
2. Audit the QEMU frame fixtures, loader adapter, linker build, application fixtures and documentation against the selected Anka tree. Regenerate fixtures with the matching producers. Keep the Anka parser authoritative. Exercise a corrupt manifest and an unsupported module version and require rejection before execution.
3. Rebuild the normal bridge, guest linker and emulator together. Run the existing native tests including protected frames, calls, faults and linked applications. Repeat from a fresh build with the same inputs.

From the parent of the three checkouts, the initial reproduction commands are

```sh
(cd anka-qemu && ANKA_SRC="$(cd ../anka && pwd)" ./build.sh)
(cd anka-cranelift && python3 scripts/check-c03.py --aom && python3 scripts/check-c03-qemu.py)
```

**Exit criterion.** Both clean builds pass the normal suites and all six permutations report guest exit 164 using the default paths. Compare module bytes, linker bytes and guest results across builds. Record any differences. Keep the independent host reference. Do not require exactly 91 steps or insert NOPs to stabilize traces.

## C03.15 — Rebuild the compiler under QEMU

**First prove the execution path.** Extend the existing QEMU guest-tool runner to support preprocessing, bootstrap compilation, protected linked compiler execution and linking. Start with the small two-file benchmark. Compare each output with the reference, then measure time, memory, instruction counts and Rust fallback by stage. Establish explicit resource limits before attempting the full compiler. Exercise a forced failure in each stage to detect silent substitution of reference outputs.

**Run the two generations.** Reuse the authority, source and publication rules of `witness_cc2_fixed_point`. Record the extended CC_B bootstrap and seed provenance separately. An externally provisioned seed establishes a seeded fixed point only. For a complete bootstrap claim, also execute and trace seed generation under QEMU.

| Step | Input | Required output |
|---|---|---|
| Seed | Extended CC_B and pinned tool sources | CC2_0, ankapp and ankald |
| Generation 1 | Guest ankapp on the immutable Stage-3 bundle, then CC2_0 | AOM_1 linked by guest ankald into sealed CC2_1 |
| Generation 2 | Fresh preprocessing of the same bundle, then the verified CC2_1 | AOM_2 linked by guest ankald into separately sealed CC2_2 |
| Independent check | Both linked compilers and the same-source Anka reference | Exact image and geometry comparison plus a compiled test program |

**Exit criterion.** Both effective sources match the original. Record both AOM files and prove generation 2 used the published CC2_1. Require exact linked bytes, code size, literal start and entry across generations and against the reference. Preserve distinct publication identities. Reject altered source, substituted seed, changed image bytes and changed entry. The host may schedule jobs, transport bytes and compare results. It may never compile, link or repair the candidate output. Report the bridge execution mode for every stage.

## C03.16 — Put the build under guest control

1. Audit guest process launch, source and artifact storage, quotas, error reporting and execution authority. Reuse existing Anka services. Identify any missing operation before extending the QEMU interface. Keep development input separate from enrolled boot.
2. Start one VM with a verified toolchain, immutable source bundle and guest build driver. Have the driver preprocess, compile two translation units, link, publish, launch and collect the child's result. Begin with the benchmark pair, then reproduce the C03.13 three-module computation from C. Require 164 and clean frame retirement for the latter.
3. Repeat the CC2 rebuild under that driver. Exercise a missing import, corrupted module and exhausted quota. Each must stop the build without launching stale output. Repeat from a fresh VM.

**Exit criterion.** After initial provisioning the host only observes and collects evidence. No host file handoff or stage selection occurs between jobs. Retain the guest job log, artifact identities and exit status. C03.16 permits the temporary Rust Fabric and kernel bridge. The standalone machine must pass the [bridge retirement test](Anka64-self-hosting.md#bridge-retirement-test). Track standalone kernel boot, persistent installation and enrolled restart separately. They require their own demonstrations.

## Parallel track — Compile the Rust OS and drivers

Fabric is hardware. Its Rust model belongs to the emulator. Cross-compile
the kernel code that issues Fabric requests.

Start host cross-compilation alongside the C bootstrap. Exercise real Anka
sources first. Then boot the cross-built system, supply guest Rust tools
and repeat the OS build from inside Anka64. The
[system roadmap](Anka64-self-hosting.md) defines the reboot and isolation tests.

| Stage | Work | Evidence to advance |
|---|---|---|
| Host Rust cross-compiler | Connect rustc_codegen_cranelift to direct protected AOM emission. Define the Anka64 target, ABI, data layout, calls, spills and relocations. | A real no_std Rust caller and C callee link with guest ankald and run under QEMU. Check cross-module results, pointer protection and compact code. |
| Runtime and build support | Bring up core, compiler builtins, allocation and required std services. Inventory rustc dependencies, target libraries, filesystem, process, threading, memory and backend loading needs. | Cross-built guest programs exercise the required services. Record remaining unsupported dependencies and resource budgets. |
| Guest rustc | Cross-build a pinned rustc and backend for Anka64. Package the matching sysroot and guest linker. | Inside QEMU, guest rustc compiles new Rust source into AOM and the guest links and runs it without host compilation. |
| Rust self-hosting | Use guest rustc to rebuild the compiler and repeat with the rebuilt compiler. | Record bootstrap lineage, reproducibility differences and regression results. A working guest compiler alone does not prove this stage. |

## Evidence for each milestone

Save a source and tool manifest, reproduction command, raw logs, pass and failure cases, artifact digests, per-stage execution mode and resource use. Record the first divergent stage and byte or geometry field on mismatch. Keep timing and NOP counts separate from correctness. If a stage needs host intervention, name the operation and keep that milestone open.
