# The written stage against the engine: x and the named differences

The reference's written stage (`scripts/exec_model/testdata/reference/<bench>/written/`) is the
plan as written, run by the prototype under `Fidelity.ENGINE`. It is compared with the engine's
CPU run of the same plan (`testdata/goldens/<bench>.sf1/<mode>-mini.cpu.txt`) at the five modes
of tpch and tpcds.

## x

**x = 0.** Over the 650 written plans that ran (tpch 48 × 5, tpcds 82 × 5), every raw total of
`output_bytes`, overhead included, equals the engine's byte for byte. Seventeen tpcds queries are
refused by the planner and run on neither side: q12 q20 q27 q36 q44 q47 q49 q51 q53 q57 q63 q67
q70 q72 q86 q89 q98.

Node by node, the per-node equality the cost test holds (`test_reference_cost.py`) also holds
without exception. Every node's bytes less its batches' overhead are equal, every node's rows per
lane are equal, and so are the rows per lane of every `GpuEmitPartitions` at `tp4-single`,
`tp4-rowgroup` and `tp4-sized`. Because the raw totals are equal too, the batch boundaries
themselves coincide: not one batch is cut differently. As a check through the cost function, tpch
q1 at `tp4-sized` prices to 1,453,290,539 on both sides.

So a later stage's "at the most" comparison takes 2x = 0 as its tolerance against the written
stage, wherever the stage's plan keeps the written stage's batching.

## Named differences

None. Both `differences.txt` files list nothing.

The spec expected partial aggregates to differ at the row-group and sized modes, emitting per
batch. They do not: the prototype's aggregate-batches already emits per batch as the engine's
does.

## Two rules the equality rests on

`GpuUnload`'s plan line declares no schema, so the prototype prices the unload under its input's
schema.

A decimal hash key is hashed as the engine hashes it: the unscaled value, as a 128-bit integer.
The prototype holds the decimal as a float, which carries noise past the 15th digit (cents summed
in float64 give 380.6399999999994 for 380.64, up to 1.4e-14 relative). So it takes the decimal of
fewest places, up to the column's scale, within 1e-12 of the float, relative, and encodes that.
This matters at tpcds q75, whose key `sales_amt` is `Decimal128(31,15)`: its unscaled values pass
int64's range above 9223.

The rule's limit: a decimal key with 13 or more true significant digits cannot be told from float
noise. No corpus key has one. The decimal keys in the corpus are `Decimal128(15,2)` (tpch q2, q10,
q18), `Decimal128(38,4)` (tpch q15), `Decimal128(7,2)` (tpcds q24, q37, q82) and q75's
`Decimal128(31,15)`.

## Answers against DuckDB

Every written answer equals `duckdb-result.txt`: 650 of 650, none named. That includes tpch's six
fingerprint sections (q11, q16, anti-join, filter-project, left-join-reorder, semi-join), compared
as `fingerprint.rs` compares them. tpcds's one fingerprint section is q98's, which the planner
refuses.

The answer reader strips each cell on the right only, as the rendering pads it: a TPC-H comment
can begin with a space (tpch q2).

## The run

CPU, one 12-core, 14 GiB host, Python 3.13, pandas 3.0.6, pyarrow 25.0.1. Every section was made
by one code digest (`inputs.txt`'s `code=`), every query forced with `--query`:

- tpch, `--jobs 2`: 240 sections in 42 minutes of wall time, about 5,100 s of runs. q9 at
  `tp4-rowgroup` alone takes 1,203 s.
- tpcds, `--jobs 1`: 410 sections in 2 hours 5 minutes, about 7,300 s of runs. q24 at
  `tp4-rowgroup` takes 402 s.

The committed stage is 5.8 MB for tpch and 16 MB for tpcds.
