# key-stats — the builds a key reader reads

`builds.tsv` gives the count of hash-join builds, per dataset and mode, whose key the
`KeyReader` reads. The counts apply to the corpus queries of tpch and tpcds at sf1, on the
written plan.

One row is one dataset at one mode. The columns:

- `queries`: the corpus queries whose CPU cell is on at the mode.
- `builds`: the hash joins with at least one build key column of a type that has a
  `KeySummary`.
- `keys`: those key columns. A column that is two keys of one join counts once.

The CPU cases `tests::key_stats::the_builds_of_<dataset>_at_<mode>_are_the_artifacts_counts`
make the counts. Each case plans every query and counts the build keys of the written plan. It
runs no query. `UPDATE_CANONICAL=1` writes the counts to this file.

The device cases in `tests::gpu_tests::key_stats_cases` run every query with an observer that
reads every build key. They compare their counts with this file. So a device run that reads no
build fails.
