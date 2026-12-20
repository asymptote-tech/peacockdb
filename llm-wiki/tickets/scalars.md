
# Scalars tickets

Tickets related to scalars and functions. These tickets are tied to a milestone of full SQL functionality for MVP.

## Contents

- [#224 (int to date cast) the device cannot cast an integer to a date](#t224)
- [#211 (typed null in substr) a typed null argument to substr or round is read as 0 on the device](#t211)
- [#203 (number to text cast) the device cannot cast a number to text](#t203)
- [#223 (substr column args) `substr` with a column for its start or length is refused on the device](#t223)
- [#218 (text to date cast) the device cannot cast text to a date](#t218)
- [#222 (round column places) `round(x, places)` with a column for `places` is refused on the device](#t222)
- [#221 (round Float32 type) `round` over a `Float32` column answers `Float64` on the device](#t221)
- [#219 (ILIKE case-sensitive) `ILIKE` is case-sensitive on the device](#t219)
- [#200 (Date64 on the wire) a Date64 comes back as a type the wire cannot name](#t200)
- [#162 (refused expressions) expression forms the planner refuses](#t162)
- [#230 (GROUPING() key subset) GROUPING() over a subset or reordering of the rollup keys is refused on the device](#t230)
- [#288 (decimal division digits) a decimal division keeps four more digits and truncates, so later arithmetic prints wrong digits](#t288)
- [#255 (nested column panic) the planner panics on a Struct or Interval column instead of refusing it](#t255)
- [#292 (pre-1970 timestamp cast) a pre-1970 timestamp cast to a coarser unit answers differently on the cpu and the device](#t292)
- [#293 (LIKE backslash escape) a backslash in a LIKE pattern escapes on the cpu and is literal on the device](#t293)
- [#326 (length, regex, date_trunc) the device has no `character_length`, `regexp_replace` or `date_trunc`](#t326)

<a id="t224"></a>
### #224 (int to date cast) the device cannot cast an integer to a date

`CAST(i AS DATE)` over an integer column answers on the cpu and is refused on the device:
`Timestamps cannot be converted to numeric without converting it to a duration`.

Arrow reads the integer as days. The cast arm of `build_column` (`expr.cpp`) hands every
numeric-to-chrono cast to `cudf::cast`,
which routes none of them; an integer source needs a duration in days first, and the wire
carries no duration type to route it through. The mirror of #218, where the source is text. No
corpus query casts an integer to a date; `date-part-return-type`'s gtests met it building a
date from `n_nationkey` and made the date from literals instead. No pin yet.

<a id="t211"></a>
### #211 (typed null in substr) a typed null argument to substr or round is read as 0 on the device

`build_column_scalar_fn` (`expr.cpp`) reads a literal argument's `int_val()` for `substr`'s
start and `round`'s places without asking `is_null`, so `substr(s, NULL)` runs as `substr(s, 0)`
and `round(x, NULL)` as `round(x, 0)` where SQL answers NULL. The literal arms of `build_expr`
and `build_scalar` were made to share one reader of the flag by `tasks/typed-nulls.md`; these
two positional reads are outside them and were found on the way. Reachability through the
planner is unconfirmed — DataFusion may fold a null argument before serialization — so this has
no `bug_` pin yet; the C++ side is unguarded whatever the planner does. `date_part`'s field
argument refuses an empty string, so it is a refusal there, not a wrong answer.

<a id="t203"></a>
### #203 (number to text cast) the device cannot cast a number to text

`CAST(key AS VARCHAR)` in a select list answers on the cpu and is refused on the device:
"cast to STRING from a non-string type not supported in column path".

`build_column`'s cast arm (`expr.cpp`) refuses every cast whose target is `STRING` unless the
input is already a string. `cudf::cast` has no string target, so the arm needs
`cudf::strings::from_integers`, `from_floats`, `from_booleans` and the datetime converters,
chosen by the input's type.
The join path's string→string cast (#45, archived) is answered by an identity arm; a
non-string→string cast has no path anywhere.
Pinned by `bug_a_cast_to_text_is_refused_on_the_device` and
`bug_a_date_cast_to_text_is_refused_on_the_device` (`gpu_tests/exec_cases.rs`).

<a id="t223"></a>
### #223 (substr column args) `substr` with a column for its start or length is refused on the device

`substr(s, start, len)` with a column `start` or `len` answers on the cpu and is refused on the
device: `substr: position/length must be literals`.

The `substr` arm of `build_column_scalar_fn` (`expr.cpp`) reads both from literals, handing
`cudf::strings::slice_strings` two scalars; the per-row form is that function's column
overload. No corpus query reaches it. Seen by `date-part-return-type`'s neighbour survey; no pin
yet.

<a id="t218"></a>
### #218 (text to date cast) the device cannot cast text to a date

`CAST(d AS DATE)` over a `Utf8` column answers on the cpu and is refused on the device:
`cudf::cast` throws "Column type must be numeric or chrono or decimal32/64/128".

The cast arm of `build_column` (`expr.cpp`) hands every non-string target to `cudf::cast`,
which parses no strings; a text source needs `cudf::strings::to_timestamps` with the format
DataFusion accepts, or `to_integers`/`to_floats` for the numeric targets, chosen by the input's
type. The mirror of #203, where the target is the string. No corpus query casts text to a date.
Pinned by `bug_a_text_cast_to_date_is_refused_on_the_device` (`gpu_tests/exec_cases.rs`).

<a id="t222"></a>
### #222 (round column places) `round(x, places)` with a column for `places` is refused on the device

`round(x, n)` with a column `n` answers on the cpu and the device refuses it: `round: decimal
places must be a literal`.

DataFusion's signature takes `Int64` for the places, column or literal. The `round` arm of
`build_column_scalar_fn` (`expr.cpp`) reads `places` from a literal alone,
since `cudf::round` takes one scale for the whole column; a per-row scale is one `cudf::round`
per distinct value gathered back, or a refusal the planner makes at plan time so both engines
agree. No corpus query rounds by a column. Seen by `date-part-return-type`'s neighbour survey;
no pin yet.

<a id="t221"></a>
### #221 (round Float32 type) `round` over a `Float32` column answers `Float64` on the device

`round(x)` with `x: Float32` is `Float32` on the cpu — DataFusion's signature takes `Float32`
exactly and declares it — and `FLOAT64` on the device, so the sink refuses the column.

The `round` arm of `build_column_scalar_fn` (`expr.cpp`) casts every operand to `FLOAT64`
before `cudf::round`, whatever `return_type` the wire carries, and hands the double up. A
`Float32` operand is the one case where the declaration differs: a decimal or integer operand
arrives under a planner cast to `Float64`. The fix is a `cudf::cast` back to the wire's
`return_type` when it differs, as `date_part`'s arm does. No corpus query: tpcds q2, q54 and q78
round decimals. Pinned on `ENS-date-part-return-type` (PR #161) by
`bug_a_round_over_float32_answers_float64_on_the_device` (`gpu_tests/exec_cases.rs`).

<a id="t219"></a>
### #219 (ILIKE case-sensitive) `ILIKE` is case-sensitive on the device

`s ILIKE 'B%'` answers true for `beta` on the cpu and false on the device: the pattern is
matched as `LIKE 'B%'`.

The wire carries `case_insensitive` on every `LikeExprNode` (`expr_writer.rs`), and the LIKE
arm of `build_column` (`expr.cpp`) reads `negated` alone before calling `cudf::strings::like`,
which has no case-insensitive form. The fix is a `to_lower` on both the column and the pattern
when the flag is set, or `cudf::strings::contains_re` with the `IGNORE_CASE` flag. A wrong row
count under `WHERE … ILIKE`, and a wrong column in a select list; no corpus query writes
`ILIKE`. Pinned by `bug_ilike_is_case_sensitive_on_the_device` (`gpu_tests/exec_cases.rs`).

<a id="t200"></a>
### #200 (Date64 on the wire) a Date64 comes back as a type the wire cannot name

`fb_to_type_id` maps `Date64` to `TIMESTAMP_MILLISECONDS`, and `to_arrow_schema` maps that back to
`Timestamp(ms, None)`. So a column declared `Date64` is exported as a timestamp.

`gpu_plan.fbs` has no `Timestamp` in its `DataType` enum — `Date32` and `Date64` and nothing else in
that family — so the type the device hands back cannot be expressed on the wire at all. Nothing
casts it and nothing refuses it: a plan carrying a `Date64` at the sink dies at `concat_batches`
with `expected Date64 but found Timestamp(Millisecond, None)`.

No corpus column declares a `Date64`, so no cell is disabled against this and it was missed by a
rollout over sixty queries. A user reaching one gets the failure with no ticket to read.

The same gap seen from the other side: a query *producing* a `Timestamp` cannot be serialized, since
`convert_data_type` has no arm for it. That refusal has never been exercised, and whether it is clean
or a panic is unverified.

**Corpus query:** none — every corpus date is `Date32` (`o_orderdate`, `l_shipdate`, …), and
tpch q7, q8 and q9's `date_part` answers an integer, not a date. Simplest:
`select arrow_cast(o_orderdate, 'Date64') from orders limit 1;` (tpch) — speculative: whether our
planner accepts `arrow_cast` is unchecked.

<a id="t162"></a>
### #162 (refused expressions) expression forms the planner refuses
`TRY_CAST`, the regex match operator, an unrecognized binary operator, and an unrecognized
expression kind are each refused by name at translation.

Every one is a gap in `planner/translator/expr.rs` rather than a limit of the surface: the C++ has
`build_expr` cases for most of them, and what is missing is our mapping. They are refusals
because no corpus query carries one, so the cost of each is one arm and its test. `IN ()`
belongs to this family but does not parse, so it is reachable only from a constructor and is
covered as a unit test rather than by a query.

<a id="t230"></a>
### #230 (GROUPING() key subset) GROUPING() over a subset or reordering of the rollup keys is refused on the device

`grouping(k1)` over a `rollup (k1, k2)` plans on both engines and is refused on the device's
first call: `unsupported BinaryOp` or `unsupported scalar type`.

DataFusion 45's `ResolveGroupingFunction` turns the full key list into
`CAST(__grouping_id AS Int32)`, which the device runs at DataFusion's value. Any other argument
list becomes bit arithmetic: `__grouping_id & <unsigned literal>`, then a shift left or right. The
wire carries all five bitwise operators (`BinaryOp`) and the translator writes them, but
`expr.cpp` maps only AND, OR and XOR, on both the AST and the column path, and its scalar arm has
no unsigned literal. The cpu answers it. A refusal, not a wrong answer.

**Corpus queries:** none; q70 and q86 call `GROUPING()` but are window queries. Example, tpch:
`select l_returnflag, l_linestatus, grouping(l_returnflag) as g_flag, grouping(l_linestatus) as
g_status, sum(l_quantity) as qty from lineitem group by rollup (l_returnflag, l_linestatus) order
by g_flag, g_status, l_returnflag, l_linestatus;`.

**Fix proposed:** in `expr.cpp`: `UInt8`/`UInt16`/`UInt32`/`UInt64` arms in the scalar switch,
building `numeric_scalar<uintN_t>`, and `BitwiseShiftLeft`/`BitwiseShiftRight` mapped to
`cudf::binary_operator::SHIFT_LEFT`/`SHIFT_RIGHT` on the column path. The AST has no shift
operator, so a shift routes to the column path. Test:
the example query on both engines, and a gtest per operator.

<a id="t288"></a>
### #288 (decimal division digits) a decimal division keeps four more digits and truncates, so later arithmetic prints wrong digits

`Decimal(p1,s1) / Decimal(p2,s2)` answers scale `s1 + 4`, and the digits past it are cut, not
rounded. That is DataFusion's rule: arrow-rs `arrow-arith/src/numeric.rs`, unchanged from our
DataFusion 45 (arrow 54.2.1) to DataFusion main (55.1.0, arrow 60.0.0). Both our engines follow
it, since the plan's types are DataFusion's. The device rescales the numerator to land on the
declared scale (`cpp/src/expr.cpp`).

The quotient alone is within its scale. The error shows when later arithmetic moves the cut
digits up. tpcds q58's `ss_dev`, `ss_item_rev / ((ss+cs+ws)/3) * 100`:

- the quotient is `Decimal(…,6)`: `1.037192`, where the value is `1.0371926462…`;
- `* 100` keeps scale 6: `103.719200`. DuckDB answers `103.71926462…`.

q61 is the same shape (`51.823191` against `51.82319145`). q66 sums a quotient per row, so the
error adds up row by row.

**Other engines.** DataFusion's comment says it follows Postgres and MySQL. Neither truncates:

- MySQL: scale `s1 + div_precision_increment` (4 by default), rounded.
- Postgres: at least 16 significant digits, rounded.
- Spark: scale `max(6, s1 + p2 + 1)`; past precision 38 the scale is cut but kept at 6 or more;
  rounded half up. q58 under this rule is `Decimal(38,10)`, `103.71926462`, DuckDB's digits.
- DuckDB: a decimal division answers a `DOUBLE`.

Upstream: [apache/datafusion#7301](https://github.com/apache/datafusion/issues/7301) asks for a
Spark-compatible mode. It is open, and untouched since 2023-08. Comet's `spark-expr` crate has
Spark's division as a function of its own.

**Corpus queries:** `tpcds/q58` (`ss_dev`, `cs_dev`, `ws_dev`), `tpcds/q61` (its ratio) and
`tpcds/q66` (the twelve `*_per_sq_foot` columns). Their DuckDB comparison holds the named columns
to `rel(1e-5, …)` ([`oracle-cleanup`](../tasks/oracle-cleanup.md)); the largest gap is 1.0e-6
relative, on q58. This ticket replaces [#251](../archive/archived-tickets.md#t251).

**Fix proposed:** a division scale that rounds and keeps enough digits, Spark's or Postgres's. The
rule must be the same on the cpu and the device. DataFusion stays the cpu oracle, so the corpus
oracle has to move with it: either the oracle runs the same rule, or these queries compare
against DuckDB only. That choice comes before the code.

<a id="t255"></a>
### #255 (nested column panic) the planner panics on a Struct or Interval column instead of refusing it
`common::type_structural_size` has an arm per flat type and `panic!`s on everything else
(`common.rs:66`, "add a deterministic arm"). The planner's memory estimation calls it for every
field of every node's output schema (`logical_size_from_schema`, `common.rs:84`), so a query
carrying a `Struct` or an `Interval` column through any node aborts the process at plan time.
Three queries show it, each a `SELECT` a user can write:

    SELECT f_id, d_id FROM fact JOIN dim ON f_kstruct = d_kstruct
    SELECT d_id, d_kstruct FROM dim JOIN tiny ON d_k = t_k
    SELECT d_id, t.iv FROM dim LEFT JOIN (SELECT t_k, INTERVAL '1' DAY AS iv FROM tiny) t ON d_k = t_k

Not [#249](complete-coverage.md#t249), which is the wire writing an unnamed type as `Null`: this fires first, in the
planner, so the plan #249 describes is never built. Not [#245](joins.md#t245) either — that is the
shuffle's hasher, and the second query above has no nested key at all.

**The guard to delete when this closes:** the three queries' absence is asserted, not merely tolerated — `testdata/test_duckdb_result.py`'s `test_the_queries_that_panic_the_planner_are_not_in_the_tree` goes red the moment a `.sql` appears. So adding the files turns every Rust tier green and then fails in a Python test in the cost-report job. Delete that case in the same commit, and add the three registry rows, corpus lines and `duckdb-result.txt` sections the absence guard currently stands in for.

A panic is the wrong refusal in two ways. The engine's contract for a shape it cannot plan is
`PlanError`, which renders as a `refused:` line a reader can act on; and a panic cannot be
recorded, so these three queries cannot join the corpus at all — they take the whole plan golden
down with them rather than landing with a ticket on their row. The fix is an estimator that
refuses a type it has no deterministic width for, through the same `PlanError` path the rest of
the planner uses. A nested type's width cannot be derived from the parent row count (the panic's
own comment says so), so the arm wanted is a refusal, not a number.

**Corpus queries:** pbench's `struct-key-join`, `struct-through-join` and
`interval-through-join`, whose SQL is above. They are NOT in `testdata/pbench-queries/`: a query
file there is read by every plan-golden renderer, so one of these in the directory aborts all five
of pbench's plan goldens and the dataset cannot land at all. They arrive with the fix. pbench's
own task (`pbench.md`) could not land them — its Restriction forbids fixing what a query
shows — and recorded the hold in `pbench-detail.md`.

<a id="t292"></a>
### #292 (pre-1970 timestamp cast) a pre-1970 timestamp cast to a coarser unit answers differently on the cpu and the device
The cpu truncates toward zero, as arrow's cast divides the integer; the device floors, as cuDF's
cast does (`chrono::floor` in `cast_ops.cu`), and so does DuckDB. Only a time before 1970 with a
remainder in the coarser unit differs: `arrow_cast(ts, 'Timestamp(Second, None)')` over a stored
1969-12-31 23:59:59.5 is 1970-01-01 00:00:00 on the cpu and 1969-12-31 23:59:59 on the device and
in DuckDB.

**Corpus queries:** none differ; pbench's `timestamp-s-key-group` casts microseconds to seconds over
times after 1970. The prototype floors (`expressions.TimestampCast`).

<a id="t293"></a>
### #293 (LIKE backslash escape) a backslash in a LIKE pattern escapes on the cpu and is literal on the device
DataFusion's LIKE reads `\` as its default escape; `cudf::strings::like` is called with no escape
character (`expr.cpp`), so the device matches a backslash as itself, as DuckDB does. `s LIKE 'a\%'`
matches only `a%` on the cpu, and every value starting `a\` on the device.

**Corpus queries:** none; no corpus pattern holds a backslash. The prototype matches it literally
(`expressions.Like`).

<a id="t326"></a>
### #326 (length, regex, date_trunc) the device has no `character_length`, `regexp_replace` or `date_trunc`
The device's scalar functions are `date_part`, `substr`, `abs`, `round`, `lower`, `upper`, `concat`
and `coalesce` (`cpp/src/expr.cpp`). Any other function name throws "unsupported scalar function in
column path: <name>". The cpu answers all three through DataFusion.

**Corpus queries:** clickbench sf1 Q28 (`AVG(length("URL"))`), its five device cells off here. Q29
(`regexp_replace` as a group key, `AVG(length("Referer"))`) meets
[#264](complete-coverage.md#t264) first, and this ticket after it. The prototype lowers all three
(`expressions.CharacterLength`, `RegexpReplace`, `DateTrunc`).
