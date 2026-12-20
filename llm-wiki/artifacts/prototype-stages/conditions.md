# q20's condition: the sampled LIKE against the wall

Under stage O (`tp1-single`) and OF (five modes) with no condition, tpch q20 is over its written
cost: 1.194 at `tp1-single`, 1.146 to 1.182 at the others. Its `part` build, `p_name LIKE
'forest%'`, is estimated at the default 0.2 of 200,000 rows, 40,000, and holds 2,127; the order
DPhyp builds on that estimate moves `part` to where it costs more. Two conditions were tried, each
over both benches at every stage's modes:

- **Condition 1, the sampled `LIKE`** (`rule_r.Condition.SAMPLED`): a `LIKE` on a base column is
  its share of the column's 1,024-value sample (`testdata/stats/<bench>.sf1.samples`). q20's
  `part` is estimated at 1,953 rows, and the order stays the written one.
- **Condition 3, the wall** (`rule_r.Condition.WALL`): a cluster keeps its written order where it
  moves when a marked relation's defaults are a tenth or ten times what they are.

At plan time over every plan golden, condition 1 changes the plans of two queries, tpch q20 at
five modes and q9 at three (`tp1-single`, `tp1-rowgroup`, `tp4-single`), and none of tpcds;
condition 3 changes five tpch queries and eight tpcds ones. Each changed query was run under OF
at the modes it changes, and under O at `tp1-single`, with and without the condition; a saving is
the written stage's cost less the run's, in engine bytes, and every answer was held to DuckDB's.

## q20 over written

| stage | mode | none | condition 1 | condition 3 |
|---|---|---|---|---|
| O | tp1-single | 1.194 | 1.000 | 1.000 |
| OF | tp1-single | 1.194 | 1.000 | 1.000 |
| OF | tp1-rowgroup | 1.182 | 1.000 | 1.000 |
| OF | tp4-single | 1.147 | 1.000 | 1.000 |
| OF | tp4-rowgroup | 1.146 | 1.000 | 1.000 |
| OF | tp4-sized | 1.147 | 1.000 | 1.000 |

## Condition 1, the sampled LIKE: what it gives up under OF, engine bytes summed over the modes where it changes the plan

| bench | query | modes it changes | saving without it | saving with it | given up | answer |
|---|---|---|---|---|---|---|
| tpch | q9 | 3 | 328,727,993 | 322,946,401 | 5,781,592 | DuckDB |
| tpch | q20 | 5 | -165,276,171 | 0 | -165,276,171 | DuckDB |

Given up by every query but q20: **5,781,592** engine bytes.

## Condition 3, the wall: what it gives up under OF, engine bytes summed over the modes where it changes the plan

| bench | query | modes it changes | saving without it | saving with it | given up | answer |
|---|---|---|---|---|---|---|
| tpch | q2 | 5 | 648,460,886 | 584,504,087 | 63,956,799 | DuckDB |
| tpch | q9 | 5 | 583,177,414 | 0 | 583,177,414 | DuckDB |
| tpch | q18 | 4 | 2,541,783,894 | 0 | 2,541,783,894 | DuckDB |
| tpch | q20 | 5 | -165,276,171 | 0 | -165,276,171 | DuckDB |
| tpch | q21 | 3 | 1,171,138,185 | 0 | 1,171,138,185 | DuckDB |
| tpcds | q4 | 5 | 22,065,692,616 | 22,045,464,080 | 20,228,536 | DuckDB |
| tpcds | q11 | 5 | 12,025,299,886 | 12,004,539,155 | 20,760,731 | DuckDB |
| tpcds | q23 | 5 | 8,756,633,568 | 8,457,242,633 | 299,390,935 | DuckDB |
| tpcds | q34 | 5 | 627,679,713 | 495,914,949 | 131,764,764 | DuckDB |
| tpcds | q64 | 5 | 5,729,120,977 | -70,236,372 | 5,799,357,349 | DuckDB |
| tpcds | q73 | 5 | 519,980,090 | 495,903,606 | 24,076,484 | DuckDB |
| tpcds | q74 | 5 | 6,167,542,530 | 6,134,212,500 | 33,330,030 | DuckDB |
| tpcds | q91 | 5 | 120,937,826 | 23,292,060 | 97,645,766 | DuckDB |

Given up by every query but q20: **10,786,610,887** engine bytes.

## The one chosen

Both bring q20 to its written cost under O and at every mode under OF. Condition 1 gives up
5,781,592 engine bytes of the other queries' saving, condition 3 10,786,610,887: it walls q9,
q18 and q21 whole, and tpcds q64, which it leaves 1.023 over written at `tp4-rowgroup`.
**Condition 1 is chosen**: the stages' estimates read the samples (`optimizer/stages.py`,
`CONDITION`), F's included, so the estimated rows its `.survivors.txt` prints are the sampled
ones too.
