# mask_bench

The mask-join program. Before a device hash join, it drops probe rows in two ways and times each
**step** whole, with libcudf 25.02:

- `copy`: `cudf::apply_boolean_mask` over the probe table, `hash_join::inner_join` on the kept
  rows, and a gather of the probe and build payloads.
- `mask`: `cudf::bools_to_mask` makes the dropped rows' keys null, then the same join with
  `null_equality::UNEQUAL` on all rows, and the same gather.

Both variants probe a hash table built with `nullable_join::YES`, outside the step. Both start
from the same BOOL8 column, made outside the step. The variants' row counts and payload sums must
agree, or the run stops. The report of the committed run is
[`mask-join.md`](../../../llm-wiki/reports/mask-join.md).

## Build

`./build.sh` builds `build/mask_bench` and the host tests in the tree's cuDF 25.02 build image,
and runs the host tests. It needs no device. CI runs it.

## Run

On a GPU host with docker and the NVIDIA container toolkit, copy `run.sh` and
`build/mask_bench` in that layout, then run `./run.sh [flags]`. `./run.sh --help` lists the
flags. The defaults are the grid of the committed run, and need a pool of 70 GiB. `run.sh`
keeps stdout in `results/`, and stderr goes to the terminal only. Run it in tmux or under nohup.

## CSV columns

- `probe_rows`, `build_rows`: the rows of the two tables.
- `strings`: `on` when the probe payload has its string column.
- `selectivity`: the part of the probe rows that the step keeps.
- `variant`: `copy` or `mask`.
- `out_rows`: the rows of the join.
- `median_ms`, `min_ms`: of the timed runs of the step.
- `hash_build_ms`: the build of this variant's hash table, one sample.
- `step_peak_bytes`: the most memory that the step allocated above `resident_bytes`.
- `resident_bytes`: the memory allocated when the step started. That is the probe key, the
  whole payload, the uniform column, the BOOL8 column, the build table and both hash tables. The
  payload has its string column also in the blocks with `strings` `off`, when any block has it on.
