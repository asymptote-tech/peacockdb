# fused-plan: choices the spec leaves open

The terms are those of the spec, [`fused-plan.md`](fused-plan.md). Each entry gives the choice, then
the reason. The code is in `scripts/fused_plan/`.

## Reading the trees

- **A path ends at the first node that keeps its rows.** These are aggregates, coalesce, the
  accumulating sort, merge-sorted and the build sides. `GpuSort` and `GpuLimit` work batch by batch.
  A later stream takes the kept rows on, so a build side above that node need not be complete.
- **A LeftSemi, LeftAnti or LeftMark join also ends a path.** It gives build rows alone, after its
  last probe row. A Left or Full join also gives rows at its end. The planner counts them with its
  probe output, because a tree has one total.
- **A coalesce counts once, as the build side that it makes.** The copy from its input batches to
  one batch is not in the peak, because the spec's list of parts does not have it.
- **Keys of RightSemi and RightAnti builds have widths in a list**, `KEY_WIDTHS`. A tree does not
  give the type of a key, and `session_bytes` needs it.
- **The loaded bytes of today's fused run come from its tree**, section `all`. Its `reads=` line has
  passes alone.

## Widths

- **The rows of a row group are 122,880, and the last one has the rest.** Every recorded scan
  agrees. The largest scan of a table gives its row count.
- **Columns that every scan reads together share their width equally.** Only their sum matters,
  because each union has all of them or none.
- **The low end is one set of widths per table**, the one with the fewest needed bytes. A different
  set for each pass would not add up.
- **The fit is the script's own non-negative least squares.** The build image has no scipy.

## Passes and memory

- **A chunk can skip row groups that no scan needs.** Only a change of the column set ends it.
- **Scans with no filter before their stop can share one copy of their columns, also after a join.**
  Without this, q18 of TPC-H holds 17.9 GB of joined lineitem rows.
- **A shared copy drops the columns that no remaining scan needs.** Otherwise one late scan keeps
  the widest columns to the end.
- **A pass that ends first frees what its scans read last, in every query.** Then the work that it
  made possible runs: held rows go on, aggregates are read, and semi joins give their rows.
- **That work counts in the peak.** It runs one query at a time, beside all that the others keep.
  Held rows go on in pieces of one chunk.
- **Held rows are free only after all that work.** This can only raise the peak.
- **A held scan goes on when all build sides on its path are complete.** It then needs no second
  stop.
- **The outputs in the peak are recorded bytes, also for a mask.** The spec defines them so, and the
  peak is then the one without masks.

- **A scan below a union has its branch's share of the nodes above it.** The share is the rows of the
  branch over those of the union. It holds for outputs, for held rows and for later work.
- **Nodes of weight 0 in `cost_model.conf` make no output.** They hand batches on without a copy.
- **A build side or a state counts whole from its first rows on.** A tree does not say what one branch
  adds to an aggregate. Each is counted once, whatever the number of branches.

## The planner

- **The search keeps the best 24 partial plans after each pass.** It tries three forms: hold every
  waiting scan, hold some, and prefer a low peak. It proves no plan best, except at the lower bound.
- **After loaded bytes and processing, the lower peak wins, and then the fewer held scans.** The
  spec has no rule for this tie.
- **A table below 1/256 of the budget is read as soon as all its scans are ready.** This shortens
  the search and costs no bytes.
- **A table with no ready scan is not read.** Another table always has a ready scan.
- **The query that leaves is chosen on the plan with the lowest peak found with no budget.** Step 3
  of the spec needs a plan, and at that point none fits.
- **The plan with no held rows has no budget.** It only shows what held rows save.

## Masks

- **A filter over a stored result can write a mask too.** The table of the spec names the reader,
  not the input.
- **An aggregate with grouping sets takes no mask.** It puts nulls into its keys itself.
- **A key that an outer join can fill with nulls counts as null**, even from the not-null list.
- **No mask when the filter kept 0 rows and a projection reads it.** The tree then gives no width
  for the projected rows.
- **The not-null list of TPC-DS has the columns that the specification marks so.** These are the
  primary keys and the business keys of the dimensions.

## The early drop

This is an addition to the spec. A pass reads only the row groups that some scan needs. The early
drop does the same for rows: it removes, in each chunk, the rows that no query needs. At sf40 it
applies nowhere. It is there for workloads where every query filters a table.

- **It is legal when every scan of the pass has a filter directly on its rows.** Held scans count
  too. It is a property of the pass, because another pass over the table can have other scans.
- **A pass with one scan makes no drop.** The filter of that scan already does the same.
- **The kept rows have two bounds, and the plan uses the upper one.** They are at least the largest
  filter output. They are at most the sum of the outputs, or the rows read if that is fewer.
- **It applies when the upper bound is below a half of the rows read**, the constant `DROP_BELOW`.
  The drop copies the kept rows of all columns. Below a half, the copy is less than half of the
  chunk. The value is a choice, not a measurement.
- **Its copy counts in processing and in the peak.** Processing weighs it as the output of a filter.
  The peak has the copy of each chunk. A filter keeps its rows evenly over the row groups that its
  scan reads, as for the outputs. A chunk copies no more than its rows.
- **Its gain is in the rows of masks.** A filter with a mask hands on at most the kept rows. Filters
  that copy gain nothing in the model, because their output stays the same.
- **The candidates at sf40 are `region` and `time_dim`.** Up to 4 of 5 rows and all 86,400 rows can
  stay.

## Smaller budgets

- **The report has three smaller budgets for TPC-DS.** 48 GiB is close to the peak of the plan. At
  40 GiB, the two chunk sizes show that smaller chunks bring back one pass per table.
- **A query can fit beside others and not alone.** Alone, its scans have fewer columns, so a chunk
  has more rows and larger outputs. At 30 GiB, q11 is such a query. The planner can thus leave out a
  query that a shared pass could run. At the budget of the spec, every query fits.

## The HTML page

- **One page has all benchmarks, where the spec asks for one page each.** One link then opens all,
  and a summary has the benchmarks side by side.
- **Links switch between the benchmarks, with no script.** The hash of the address names the one that
  shows, so `fused-plan.html#tpcds` opens TPC-DS. Without a hash, the first one shows.
- **The page takes a list.** One more data set is one more entry in `SF` and `TITLES`. The report is for
  these three benchmarks, and would need new prose.

## The checks

- **The checker shares the trees, the columns, the widths, the weights, the session bytes,
  `DROP_BELOW` and the text parser.**
  It works out everything else again, with a different algorithm for paths and memory.
- **The report refuses figures that its prose does not fit.** Examples are a table with M above 1,
  a second cluster, and an early drop that applies. Those need a reason in words. `run.py` writes the
  plans and the pages first, and then fails with that reason.
- **The harness of `scripts/calibration/tests/` is imported, not copied.**
- **The committed outputs count as code for the path filter of `pipeline.yml`.** Otherwise a change
  of the report alone would skip the test that compares it.

Run 50678184815 on `b532c0bd` is green. The step "Fused-plan script tests (Python)" runs 17 files in
35 s, and 174 tests pass. The job `gpu-tests` is skipped, because the change has no engine code.

## ClickBench

This is an addition to the spec, which asks for TPC-H and TPC-DS. The plan has the same rules.

- **The plan has 34 queries at sf10.** Of these, 33 have a section in `tp1_single`. q24
  has one only in `tp4_sized`, and its tree comes from there. The batches of its 4 lanes count together, and its time
  is in no share.
- **The sizes of hits come from its file, not from a fit.** Its row groups have different row counts,
  and its strings have another mean length in each. A fit is wrong by up to 20 %.
- **`measure_sizes.py` writes `clickbench.sf10.sizes.tsv`, 124 KB.** It has every row group and all 105
  columns, so nothing is left out. A value takes the width of its type, and a string its bytes and an
  offset of 4 bytes. A column that can be null takes one more bit per row.
- **The sizes agree with each recorded scan to a few bytes per batch.** The rest is the last offset of a
  string column and the rounding of the null bits. The engine counts offsets of 4 bytes, also for a
  string column of 9 GB.
- **No column counts as not null.** The parquet schema declares all 105 optional, and
  `testdata/clickbench/prepare.sql` adds no rule. The file has no null. With such a declaration, a
  mask could stand before a group-by.
- **The report has a bound for groups that repeat between chunks.** A recorded state comes from one
  batch. Each chunk can bring a group again, so a state takes at most its size times the chunks. A
  key, a `min` and a `max` are values of the input, and any other result has 8 bytes and a bit. So a
  state with a group per input row is a second bound, and the smaller one counts. A column that a
  query uses twice, as in `min(b)` and `max(b)`, counts twice. The engine folds states together
  while it runs, so the real size is below.
- **There is no fused run of ClickBench.** Its cells for today's fused run are empty.
- **The table of smaller budgets is in an appendix of the report.** The main text has three benchmarks
  in two pages.
