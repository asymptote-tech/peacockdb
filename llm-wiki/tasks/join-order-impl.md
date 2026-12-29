# join-order Implementation Plan

**Goal:** `order` orders each join cluster over GpuNodes by DPhyp, orients and disassembles it,
rebuilds the tree with its carried ordinals, and guards and budgets the result; dark, every golden
unchanged with `order` off.

**Architecture:** a new subcomponent, `optimizer::order`, reads the cluster types and the finder
through `optimizer/mod.rs`. `optimizer::indexed` indexes the seed tree and `seed` reads a node's
hash and batches, `sets` prices DPhyp's sets, `solve` calls `peacockdb_dphyp::solve` and orients
(`orient`), `disassembly` turns a chosen tree back into GpuNodes by the planner's wiring, `rebuild`
copies the seed around each disassembled cluster, and `optimize` runs the guard and the planning
budget and records the facts. The pipeline sizes the seed without the budget's refusal and checks
the tree that will run.

**Tech Stack:** Rust (`peacockdb-core`, `peacockdb-dphyp` as a path dependency); the prototype's
stage O reference, compiled in; the build image through `scripts/build-test.sh`.

**Spec:** `llm-wiki/tasks/join-order.md`

## Global Constraints

- `order` stays off: `OptimizerKnobs::default()`, the CLI and the `opt` variant.
- Every golden stays byte for byte with `order` off.
- The optimizer never panics. An error before the main run falls back to the written tree.
- CPU only in this phase. The device cases compile and wait for a device.
- `llm-wiki/coding-style.md` holds: files under 1000 lines, functions under 150, the comment limits.

## Review Focus

1. Disassembly's names: a join's projection names the column it selects, as the prototype's
   lowering reads it. The plan text renders a renaming join's projection by its children's
   joined schema (`plan_text/node_text.rs`).
2. A residual's columns are read in the order the expression reads them, in disassembly and in a
   set's needed columns (`Residual::read_order`).
3. The budget over the guard: a dearer ordered tree runs where the budget refuses the written tree.
4. The carried ordinals through rebuild, so the observer's facts name the seed's loaders.

---

### Task 1: the seed, the sets and DPhyp

**Files:** `optimizer/order/{mod,seed,sets,solve}.rs`, `optimizer/mod.rs`,
`peacockdb-core/Cargo.toml`, `Cargo.lock`, `peacockdb-dphyp/Cargo.toml`.

- [x] Numbering and edges as the prototype's; `dphyp_edges` for the call.
- [x] Set estimates from one canonical split, and C_out over the needed columns.
- [x] A pricing error held through DPhyp; the budget order past 10,000 pairs; any other `Unsolved`
  is `PlanError::Invalid`.
- [x] Tests: `order/tests/join_order.rs`, `order/tests/engine.rs`.

### Task 2: orientation and step 3

**Files:** `optimizer/order/orient.rs`, `optimizer/cluster/rule_r.rs`, `optimizer/cluster/mod.rs`.

- [x] Bytes times one plus the other side's batches; one-row and non-inner builders.
- [x] Step 3 over the sets DPhyp asked, `Cluster::asked_by`, the slack.
- [x] Tests: `order/tests/join_order.rs`, `cluster/tests/asked.rs`.

### Task 3: disassembly and the rebuild

**Files:** `optimizer/order/{disassembly,rebuild}.rs`, `plan/wiring.rs`, `plan/mod.rs`,
`optimizer/cluster/assembly.rs`, `plan_text/node_text.rs`.

- [x] Per join its type, keys, residuals and projection; the wiring through `wired_join_as` and
  `mirrored`; the hash a node above reads; the root's schema and lane.
- [x] The rebuilt tree with the carried ordinals.
- [x] Tests: `order/tests/disassembly.rs`, `order/tests/one_row.rs`, `order/tests/conflicts.rs`,
  `order/tests/shapes.rs`, `plan_text/tests.rs`.

### Task 4: the guard, the budget and the facts

**Files:** `optimizer/order/optimize.rs`, `optimizer/log.rs`, `optimizer/filters/in_flight.rs`,
`planner/{mod,pipeline,memory_estimation}.rs`.

- [x] The guard over both plans; the planning counts and bounds; the facts held until nothing
  more can fail.
- [x] `estimate_unrefused`; the steps of "Sizes and the budget"; `refused plan=written`.
- [x] `estimated=` on the `build` fact; `InFlight::builds_only`.
- [x] Tests: `order/tests/engine.rs`, `planner/tests/optimized.rs`, `optimizer/tests/mod.rs`.

### Task 5: the harness and parity

**Files:** `test_support/{corpus_runs,corpus,corpus/dark,corpus_gpu,stage_f,stage_o,mod}.rs`,
`test_support/estimates/ordered.rs`, `tests/test_estimate_parity/order.rs`,
`src/tests/gpu_tests/order_cases.rs`.

- [x] The run functions moved to `corpus_runs.rs`; the O checks in the dark run.
- [x] The O text and the HyperLogLog cases in `test_estimate_parity`.
- [x] The 36 device cases, compiled.
- [x] The dark run at five modes; the planning bounds from its counts.

### Task 6: pages

- [x] `join-order-detail.md`, `artifacts/join-order/budget.md`, `build-test.md`, `architecture.md`,
  `optimizer-port-design.md`, `order-on.md`, `tasks.md`.
