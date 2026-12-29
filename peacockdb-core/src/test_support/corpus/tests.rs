//! The cpu corpus helpers over strings and batches: no dataset, no run, no file.

use std::sync::Arc;

use datafusion::arrow::array::{Float64Array, Int32Array, RecordBatch};
use datafusion::arrow::datatypes::{DataType, Field, Schema};

use super::{
    CpuOracle, answers_meet, cpu_oracle_mode, line_row_order, physical_plan, plan_variant_at,
    result_matches, result_section_body, run_cpu, session_for, variant_answer_matches,
};
use crate::executor::ObserverCounts;
use crate::optimizer::{DecisionLog, Fact, Ordered};
use crate::plan_text::render_run;
use crate::planner::{self, OptimizerKnobs};
use crate::stats::FooterCache;
use crate::test_support::corpus_runs::{
    build_rows_of, in_flight_of, observed_nothing, ordering_statistics, run_logged, run_planned,
    run_switched,
};
use crate::test_support::dark::{bytes_within, dark_switches, rules_name_the_switches};
use crate::test_support::device_answer::{GpuResultMode, gpu_result_mode};
use crate::test_support::stage_o;
use crate::test_support::{
    AnswerOrder, CostModel, MODES, ORDER_ALONE, Regeneration, RowOrder, corpus_golden, fingerprint,
    mode_named, registry,
};

fn answer() -> Vec<RecordBatch> {
    let schema = Arc::new(Schema::new(vec![
        Field::new("k", DataType::Int32, false),
        Field::new("v", DataType::Float64, false),
    ]));
    vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Int32Array::from(vec![1, 2])),
                Arc::new(Float64Array::from(vec![0.5, 1.25])),
            ],
        )
        .expect("a batch"),
    ]
}

fn section(rows: &[&str]) -> String {
    let mut out = "mode=tp1-single\n+---+------+\n| k | v    |\n+---+------+\n".to_string();
    for row in rows {
        out.push_str(row);
        out.push('\n');
    }
    out + "+---+------+\n"
}

#[test]
fn the_cpu_helper_accepts_the_right_answer() {
    let right = section(&["| 1 | 0.5  |", "| 2 | 1.25 |"]);
    assert_eq!(
        result_matches(&right, &MODES[0], RowOrder::Sort, &answer()),
        Ok(())
    );
}

#[test]
fn the_cpu_helper_fails_on_a_wrong_row() {
    let wrong = section(&["| 1 | 0.5  |", "| 3 | 1.25 |"]);
    assert!(result_matches(&wrong, &MODES[0], RowOrder::Sort, &answer()).is_err());
}

#[test]
fn the_cpu_helper_fails_on_a_missing_row() {
    let short = section(&["| 1 | 0.5  |"]);
    assert!(result_matches(&short, &MODES[0], RowOrder::Sort, &answer()).is_err());
}

/// The cpu's section is exact text, so a digit anywhere is a different answer — there is no
/// tolerance here to be inside of. The device's `golden(…, approx_std)` is where one lives.
#[test]
fn the_cpu_helper_fails_on_a_digit() {
    let near = section(&["| 1 | 0.5  |", "| 2 | 1.2500000000001 |"]);
    assert!(result_matches(&near, &MODES[0], RowOrder::Sort, &answer()).is_err());
}

/// A section written at another mode is a section this mode cannot be held to, and the
/// author line is part of what is compared.
#[test]
fn the_cpu_helper_fails_on_a_section_another_mode_wrote() {
    let right = section(&["| 1 | 0.5  |", "| 2 | 1.25 |"]);
    assert!(result_matches(&right, &MODES[4], RowOrder::Sort, &answer()).is_err());
}

/// Every variant of both enums is named by some `corpus_query!` line, so one the corpus
/// does not use is deleted rather than carried. Read off the registry's copy of each line's
/// oracles, which `the_registry_carries_each_lines_oracles_and_schema_validation`
/// (`test_cpu_corpus.rs`) holds to the lines. `every_duckdb_oracle_is_named_by_some_line` is
/// the third of the three, over `DuckdbOracle`.
#[test]
fn every_oracle_variant_is_named_by_some_line() {
    let rows: Vec<_> = registry::load_csv()
        .into_iter()
        .filter(|row| row.cpu_oracle != "na")
        .collect();
    assert!(!rows.is_empty(), "the registry names no oracle");
    for variant in CpuOracle::ALL {
        assert!(
            rows.iter()
                .any(|row| cpu_oracle_mode(&row.cpu_oracle) == variant),
            "{variant:?} is named by no corpus_query! line — delete it rather than keep it"
        );
    }
    for variant in GpuResultMode::ALL {
        assert!(
            rows.iter()
                .any(|row| gpu_result_mode(&row.gpu_oracle) == variant),
            "{variant:?} is named by no corpus_query! line — delete it rather than keep it"
        );
    }
}

#[test]
fn the_cpu_oracle_grammar_decodes_through_stringifys_spacing() {
    assert_eq!(
        cpu_oracle_mode("data_fusion (sort, exact)"),
        CpuOracle::SortExact
    );
    assert_eq!(
        cpu_oracle_mode("data_fusion(sort,approx)"),
        CpuOracle::SortApprox
    );
    assert_eq!(cpu_oracle_mode("data_fusion_subset"), CpuOracle::Subset);
}

/// DataFusion's oracle runs live at one partition and its order is no answer, so `no_sort`
/// is refused there rather than read as `sort`.
#[test]
#[should_panic(expected = "data_fusion(sort, exact)|data_fusion(sort, approx)")]
fn data_fusion_refuses_no_sort() {
    cpu_oracle_mode("data_fusion(no_sort, exact)");
}

/// The authority's section under `no_sort` is the engine's order, text for text: the same rows
/// written the other way round is a moved section, which `sort` would not see.
#[test]
fn a_no_sort_section_holds_the_rows_in_the_engines_order() {
    let reversed = section(&["| 2 | 1.25 |", "| 1 | 0.5  |"]);
    let right = section(&["| 1 | 0.5  |", "| 2 | 1.25 |"]);
    assert_eq!(
        result_matches(&right, &MODES[0], RowOrder::NoSort, &answer()),
        Ok(())
    );
    assert!(result_matches(&reversed, &MODES[0], RowOrder::NoSort, &answer()).is_err());
}

/// A `duckdb_none` line compares no rows with DuckDB, so the row order its section is written
/// in is its golden's: under `golden(no_sort, exact)` the engine's, which the device is then
/// held to row for row. The DuckDB order wins where it compares, and `live_cpu` reads none.
#[test]
fn a_duckdb_none_line_with_a_no_sort_golden_writes_its_section_in_engine_order() {
    let batch = &answer()[0];
    let engine_order = [batch.slice(1, 1), batch.slice(0, 1)];
    let written = result_section_body(
        &engine_order,
        &MODES[0],
        line_row_order("duckdb_none", "golden(no_sort, exact)"),
    );
    let two = written.find("| 2 ").expect("row 2");
    let one = written.find("| 1 ").expect("row 1");
    assert!(two < one, "the engine's order, 2 then 1:\n{written}");
    assert_eq!(
        line_row_order("duckdb_none", "golden(sort, exact)"),
        RowOrder::Sort
    );
    assert_eq!(line_row_order("duckdb_none", "live_cpu"), RowOrder::Sort);
    assert_eq!(
        line_row_order("duckdb(no_sort, exact)", "live_cpu"),
        RowOrder::NoSort
    );
    assert_eq!(
        line_row_order("duckdb(sort, exact)", "golden(sort, exact)"),
        RowOrder::Sort
    );
}

// --- the opt cells -------------------------------------------------------------

/// `PCK_OPT_KNOBS` names switches; an unknown or empty one is refused, and so is the variable
/// beside a regeneration, since a dark run writes no golden.
#[test]
fn a_dark_run_takes_named_switches_and_refuses_the_rest() {
    let order = OptimizerKnobs {
        order: true,
        ..OptimizerKnobs::default()
    };
    assert_eq!(dark_switches(None, Regeneration::No), Ok(None));
    assert_eq!(
        dark_switches(Some("order"), Regeneration::No),
        Ok(Some(order))
    );
    for refused in ["", "orders", "order,", "filters,,order"] {
        assert!(
            dark_switches(Some(refused), Regeneration::No).is_err(),
            "{refused:?} was taken"
        );
    }
    for regeneration in [Regeneration::Whole, Regeneration::Sections] {
        let said = dark_switches(Some("order"), regeneration).expect_err("beside a regeneration");
        assert!(said.contains("UPDATE_CANONICAL"), "{said}");
    }
}

/// A dark run's log names the switches it was given, so knobs that never reached the planner
/// are red rather than a run of the written plan passing for one with the rules on.
#[test]
fn a_log_that_does_not_name_the_given_switches_is_red() {
    let order = OptimizerKnobs {
        order: true,
        ..OptimizerKnobs::default()
    };
    let log = DecisionLog::new(order).text();
    assert_eq!(rules_name_the_switches(&log, order), Ok(()));
    let off = DecisionLog::new(OptimizerKnobs::default()).text();
    let said = rules_name_the_switches(&off, order).expect_err("the switches never arrived");
    assert!(said.contains("rules=none"), "{said}");
}

/// A dark run whose optimizer fell back ran the written tree, so its log is red; a log of
/// `cluster` facts alone passes.
#[test]
fn a_dark_log_with_a_fallback_is_red() {
    let order = OptimizerKnobs {
        order: true,
        ..OptimizerKnobs::default()
    };
    let mut log = DecisionLog::new(order);
    log.record(
        Fact::new("cluster")
            .with("id", "MJ1")
            .with("relations", "0,1")
            .with("lacks", "-"),
    );
    assert_eq!(super::dark::no_fallback(&log.text()), Ok(()));
    log.record_fallback(&crate::plan::PlanError::Invalid("x".to_string()));
    let said = super::dark::no_fallback(&log.text()).expect_err("a fallback");
    assert!(said.contains("fallback error=Invalid"), "{said}");
}

/// A pinned cluster is found by its `lacks` field read by its key, past which the fact has fields;
/// a cluster with `lacks=-` and more fields is not pinned. The line carries the guard and budget.
#[test]
fn the_dark_line_names_a_pinned_cluster_by_its_lacks_field() {
    let log = "rules=order\n\
               cluster id=MJ1 relations=0,1 lacks=- verdict=reordered order=(1,0) pairs=1\n\
               cluster id=MJ2 relations=2,3 lacks=t(a,b) verdict=walled order=(2,3) pairs=1\n\
               guard verdict=ordered written=2 ordered=1\nbudget footers=1 estimates=3\n";
    let line = super::dark::line("tpch", "tp1-single", "q9", log);
    assert!(
        line.starts_with("dark tpch tp1-single q9 clusters=2 pinned=MJ2 "),
        "{line}"
    );
    assert!(
        line.ends_with(
            " [guard verdict=ordered written=2 ordered=1] \
                            [budget footers=1 estimates=3]"
        ),
        "{line}"
    );
}

/// A run with the order alone is observed by the builds alone: its log holds `build` facts with
/// their estimates, `scan` facts and `fired filters=0 pruned=0`. tpch q2's two clusters are
/// reordered, so the observer names the loads by their carried ordinals, and stage O's `build`,
/// `scan` and `fired` facts and cost hold the run.
#[tokio::test]
async fn a_run_with_the_order_alone_logs_its_builds_and_scans() {
    let mode = mode_named("tp1_single");
    let (dataset, sf, query) = ("tpch", "1", "q2");
    let what = format!("{dataset}/{query} with the order alone");
    let footers = FooterCache::new();
    let statistics = ordering_statistics(dataset, sf, ORDER_ALONE, &footers);
    let (ctx, tree, mut log, ordinals) =
        plan_variant_at(dataset, sf, query, mode, ORDER_ALONE, statistics).await;
    let estimated = build_rows_of(tree.as_ref(), statistics, &what);
    let observer = in_flight_of(
        tree.as_ref(),
        &footers,
        ORDER_ALONE,
        ordinals,
        estimated,
        &what,
    );
    let (run, observer) = run_switched(&ctx, tree, &what, &mut log, observer);
    assert!(observer.is_some(), "the order alone observes its run");
    let text = log.text();
    assert!(text.contains(" verdict=reordered "), "{text}");
    assert!(text.contains("\nfired filters=0 pruned=0\n"), "{text}");
    let cpu_text = render_run(run.tree.as_ref(), &run.report);
    let cost = CostModel::load().cost_text_from_cpu(&cpu_text, &what);
    stage_o::parity(dataset, query, &text, &cost)
        .unwrap_or_else(|said| panic!("{what}: parity with stage O — {said}"));
}

/// With `filters` and `order` both on, the filter in flight watches the ordered tree. Its eight
/// `build` facts on tpch q2 carry their estimates, and its one filter fires and leaves survivors.
#[tokio::test]
async fn a_run_with_filters_and_the_order_logs_estimated_builds() {
    let mode = mode_named("tp1_single");
    let (dataset, sf, query) = ("tpch", "1", "q2");
    let what = format!("{dataset}/{query} with filters and the order");
    let switches = OptimizerKnobs {
        filters: true,
        ..ORDER_ALONE
    };
    let footers = FooterCache::new();
    let statistics = ordering_statistics(dataset, sf, switches, &footers);
    let (ctx, tree, mut log, ordinals) =
        plan_variant_at(dataset, sf, query, mode, switches, statistics).await;
    let estimated = build_rows_of(tree.as_ref(), statistics, &what);
    let observer = in_flight_of(
        tree.as_ref(),
        &footers,
        switches,
        ordinals,
        estimated,
        &what,
    );
    let (_, observer) = run_switched(&ctx, tree, &what, &mut log, observer);
    assert!(
        observer.is_some(),
        "{what}: the filter in flight observes the run"
    );
    let text = log.text();
    assert!(text.starts_with("rules=filters,order\n"), "{text}");
    assert!(text.contains(" verdict=reordered "), "{text}");
    let builds: Vec<&str> = (text.lines())
        .filter(|line| line.starts_with("build "))
        .collect();
    assert_eq!(builds.len(), 8, "{text}");
    assert!(builds.iter().all(|b| b.contains(" estimated=")), "{text}");
    assert!(text.contains("\nfired filters=1 pruned=0\n"), "{text}");
    assert!(text.contains(" survivors="), "{text}");
}

fn cost(total: u64) -> String {
    format!("storage_read_bytes={total} # GpuLoadParquet, GpuEmpty\npeacockdb_cost={total}\n")
}

/// Bytes, opt over written: at most 1.10 of the written section's `peacockdb_cost`.
#[test]
fn the_bytes_rule_takes_1_10_and_refuses_1_11() {
    assert_eq!(bytes_within(&cost(110), &cost(100)), Ok(()));
    assert_eq!(bytes_within(&cost(90), &cost(100)), Ok(()));
    let said = bytes_within(&cost(111), &cost(100)).expect_err("1.11 of the written");
    assert!(said.contains("111") && said.contains("100"), "{said}");
}

/// The opt answer against the written section: a `no_sort` line by its keys, ties in either
/// order; a fingerprinted section by fingerprint.
#[test]
fn an_opt_answer_meets_the_written_section_by_the_answer_rule() {
    let engine_order = section(&["| 2 | 1.25 |", "| 1 | 0.5  |"]);
    let on_nothing = AnswerOrder::Keyed {
        keys: vec![],
        skip: 0,
        fetch: None,
    };
    let oracle = "golden(no_sort, exact)";
    assert_eq!(
        variant_answer_matches(&engine_order, oracle, &on_nothing, &answer()),
        Ok(())
    );
    let on_k = AnswerOrder::Keyed {
        keys: vec![0],
        skip: 0,
        fetch: None,
    };
    assert!(variant_answer_matches(&engine_order, oracle, &on_k, &answer()).is_err());

    let over_cap = format!("{}mode=tp4-sized\n", fingerprint::fingerprint_of(&answer()));
    assert_eq!(
        variant_answer_matches(&over_cap, "live_cpu", &AnswerOrder::Unordered, &answer()),
        Ok(())
    );
    let other = format!(
        "{}mode=tp4-sized\n",
        fingerprint::fingerprint_of(&[answer()[0].slice(0, 1)])
    );
    assert!(
        variant_answer_matches(&other, "live_cpu", &AnswerOrder::Unordered, &answer()).is_err()
    );
}

/// An unordered `LIMIT` on a `golden(sort, …)` line: a plan may take other rows, so a device or
/// cpu opt answer is held by its count, where the written cell's sorted text would refuse it.
#[test]
fn an_unordered_limit_on_a_sorted_line_meets_with_other_rows_of_its_count() {
    let written = section(&["| 7 | 3.5  |", "| 9 | 4.0  |"]);
    let oracle = "golden(sort, exact)";
    let limit = AnswerOrder::UnorderedLimit { skip: 0, fetch: 2 };
    assert_eq!(
        variant_answer_matches(&written, oracle, &limit, &answer()),
        Ok(())
    );
    assert!(variant_answer_matches(&written, oracle, &AnswerOrder::Unordered, &answer()).is_err());
    let short = [answer()[0].slice(0, 1)];
    assert!(variant_answer_matches(&written, oracle, &limit, &short).is_err());
}

/// The planted bad rule of design section 5.1: an optimizer that returns a dearer tree — tpch
/// left-join-fixed planned at four lanes, 2.4 times the bytes of its one-lane plan — is red
/// under a dark run's bytes rule against the committed written cost, and the written tree is
/// not.
#[tokio::test]
async fn a_planted_dearer_tree_is_red_under_the_bytes_rule() {
    let (single, four) = (mode_named("tp1_single"), mode_named("tp4_single"));
    let (dataset, sf, query) = ("tpch", "1", "left-join-fixed");
    let what = format!("{dataset}/{query} under a planted rule");
    let committed =
        corpus_golden::section_of(&corpus_golden::cost_golden(dataset, sf, single.name), query);
    let wide = session_for(dataset, sf, four.target_partitions).await;
    let (dearer, _) = planner::plan(
        &physical_plan(&wide, dataset, query, &what).await,
        four.knobs_for(dataset),
    )
    .expect("the four-lane plan");
    let ctx = session_for(dataset, sf, single.target_partitions).await;
    let root = physical_plan(&ctx, dataset, query, &what).await;
    let priced = |tree: Box<dyn crate::plan::GpuNode>| {
        let run = run_planned(&ctx, tree, &what);
        CostModel::load().cost_text_from_cpu(&render_run(run.tree.as_ref(), &run.report), &what)
    };
    let (planted, _, log, _) = planner::plan_with(
        &root,
        single.knobs_for(dataset),
        OptimizerKnobs::default(),
        move |_, _, _| Ok(Some(Ordered::planted(dearer))),
    )
    .expect("the planted tree is a plan");
    assert_eq!(log.text(), "rules=none\n");
    let said = bytes_within(&priced(planted), &committed).expect_err("a dearer tree");
    assert!(said.contains("1.10"), "{said}");
    let (written, _) = planner::plan(&root, single.knobs_for(dataset)).expect("the written plan");
    assert_eq!(bytes_within(&priced(written), &committed), Ok(()));
}

/// The log passes from planning into the run: an opt cell's run takes the log `plan_optimized`
/// returned, and a fact its observer records lands in the text the case writes at its place in
/// the line order, ahead of a planning fact of a later kind. Node 1 is the one under the unload,
/// whose batches go to the answer and are not offered to a hook.
#[tokio::test]
async fn a_run_time_fact_lands_in_the_log_at_its_place() {
    let mode = mode_named("tp1_single");
    let (dataset, sf, query) = ("tpch", "1", "q6");
    let what = format!("{dataset}/{query} under a planted observer");
    let ctx = session_for(dataset, sf, mode.target_partitions).await;
    let root = physical_plan(&ctx, dataset, query, &what).await;
    let (tree, _, mut log, _) = planner::plan_with(
        &root,
        mode.knobs_for(dataset),
        OptimizerKnobs::default(),
        |_, _, log| {
            log.record(Fact::new("order").with("scan", "2"));
            Ok(None)
        },
    )
    .expect("the written plan");
    let mut seen = false;
    let observe = |node: usize, _lane: usize, rows: usize| match (node, rows, seen) {
        (1, 1.., false) => {
            seen = true;
            vec![
                Fact::new("emitted")
                    .with("node", "1")
                    .with("rows", &rows.to_string()),
            ]
        }
        _ => Vec::new(),
    };
    let run = run_logged(&ctx, tree, &what, &mut log, observe);
    assert_eq!(run.batches.iter().map(|b| b.num_rows()).sum::<usize>(), 1);
    assert_eq!(
        log.text(),
        "rules=none\nemitted node=1 rows=1\norder scan=2\n"
    );
}

/// A corpus run asserts its report observed nothing. The same run's report with one count set
/// by hand is refused, naming the count.
#[tokio::test]
async fn a_report_that_observed_a_build_is_refused() {
    let mut run = run_cpu("tpch", "1", "q6", mode_named("tp1_single")).await;
    assert_eq!(observed_nothing(&run.report), Ok(()));
    for counts in [
        ObserverCounts {
            build_dones: 1,
            ..ObserverCounts::default()
        },
        ObserverCounts {
            prunes: 1,
            ..ObserverCounts::default()
        },
        ObserverCounts {
            row_groups_dropped: 2,
            ..ObserverCounts::default()
        },
    ] {
        run.report.observed = counts;
        let said = observed_nothing(&run.report).expect_err("a count is not zero");
        assert!(said.contains("observed its builds"), "{said}");
        assert!(said.contains(&format!("{counts:?}")), "{said}");
    }
}

/// `batches` with the first `Float64` cell of the first batch moved by `by`.
fn nudged(batches: &[RecordBatch], by: fn(f64) -> f64) -> Vec<RecordBatch> {
    let mut out = batches.to_vec();
    let first = &out[0];
    let at = first
        .schema()
        .fields()
        .iter()
        .position(|field| field.data_type() == &DataType::Float64)
        .expect("a Float64 column");
    let column = first
        .column(at)
        .as_any()
        .downcast_ref::<Float64Array>()
        .expect("a Float64 array");
    let mut values: Vec<Option<f64>> = column.iter().collect();
    values[0] = values[0].map(by);
    let mut columns = first.columns().to_vec();
    columns[at] = Arc::new(Float64Array::from(values));
    out[0] = RecordBatch::try_new(first.schema(), columns).expect("the nudged batch");
    out
}

/// q39's line declares `golden(no_sort, approx_std)`: an answer one place apart in the last
/// digit meets the written one, and one a millionth apart does not.
#[tokio::test]
async fn an_answer_is_held_by_the_class_its_line_declares() {
    let written = run_cpu("tpcds", "1", "q39", mode_named("tp1_single"))
        .await
        .batches;
    let last_place = nudged(&written, |x| f64::from_bits(x.to_bits() + 1));
    assert_eq!(
        answers_meet("tpcds", "1", "q39", &written, &last_place).await,
        Ok(())
    );
    let far = nudged(&written, |x| x + 1e-6);
    assert!(
        answers_meet("tpcds", "1", "q39", &written, &far)
            .await
            .is_err()
    );
}
