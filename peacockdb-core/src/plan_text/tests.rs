use super::node_text::quoted;
use super::*;
use crate::plan::Batching;
use crate::planner::translate;

async fn rendered(sql: &str, target_partitions: usize) -> String {
    let data = crate::test_support::testdata_minimal_dir();
    let ctx = crate::register_tables_for(crate::build_session_state(target_partitions), &data)
        .await
        .expect("register the minimal tables");
    let plan = ctx
        .sql(sql)
        .await
        .expect("plan the query")
        .create_physical_plan()
        .await
        .expect("physical plan");
    let tree = translate(
        target_partitions,
        Batching::Sized {
            target_batch_bytes: 1 << 20,
        },
        &plan,
    )
    .expect("translate the plan");
    render_plan(tree.as_ref())
}

fn line_with<'a>(text: &'a str, node: &str) -> &'a str {
    text.lines()
        .find(|line| line.trim_start().starts_with(node))
        .unwrap_or_else(|| panic!("no {node} line in:\n{text}"))
}

#[tokio::test]
async fn every_column_reference_renders_name_at_ordinal() {
    let text = rendered("SELECT c_name FROM customer WHERE c_nationkey > 1", 1).await;
    // The ordinal is authoritative and the name is the declared schema's at that
    // position, so a name disagreeing with its ordinal is visible on the line.
    assert!(
        line_with(&text, "GpuFilter").contains("predicate=c_nationkey@1 > 1"),
        "{text}"
    );
    // The scan's projections carry the file ordinal each column came from.
    assert!(
        line_with(&text, "GpuLoadParquet").contains("projections=[c_name@1, c_nationkey@3]"),
        "{text}"
    );
}

#[tokio::test]
async fn the_layout_replaces_the_lane_count() {
    let text = rendered(
        "SELECT c_nationkey, count(*) FROM customer GROUP BY c_nationkey",
        4,
    )
    .await;
    // Lane count and batch layout on every node; a hash or an order only where one is
    // declared. Three of these four are properties a plan line has nowhere else to say.
    assert!(
        line_with(&text, "GpuLoadParquet").contains("lanes=4, batches=multiple"),
        "{text}"
    );
    assert!(
        line_with(&text, "GpuEmitPartitions")
            .contains("lanes=4, batches=multiple, hashed_on=[c_nationkey@0]"),
        "{text}"
    );
    assert!(
        line_with(&text, "GpuCoalesceAllBatches").contains("lanes=1, batches=single"),
        "{text}"
    );
}

#[tokio::test]
async fn every_node_carrying_a_fetch_prints_it() {
    let text = rendered(
        "SELECT c_name FROM customer ORDER BY c_name LIMIT 5 OFFSET 2",
        4,
    )
    .await;
    // A merge that turns 40 rows into 7 says so on its own line: the fetch rides the
    // merge, and a reader who found it only on the sort beneath would misread which
    // node truncates.
    assert!(line_with(&text, "GpuSort").contains("fetch=7"), "{text}");
    assert!(
        line_with(&text, "GpuMergeSortedPartitions").contains("fetch=7"),
        "{text}"
    );
    // The interval rides the boundary crossing, and prints there.
    assert!(
        line_with(&text, "GpuUnload").contains("skip=2, fetch=5"),
        "{text}"
    );
}

#[tokio::test]
async fn a_mid_plan_limit_prints_its_interval_on_its_own_node() {
    let text = rendered(
        "SELECT count(*) FROM (SELECT * FROM customer WHERE c_nationkey > 1 LIMIT 3) t",
        1,
    )
    .await;
    assert!(
        line_with(&text, "GpuLimit").contains("skip=0, fetch=3"),
        "{text}"
    );
}

#[test]
fn a_name_that_is_not_a_token_is_backquoted_and_an_ordinary_one_is_not() {
    assert_eq!(quoted("c_name"), "c_name");
    assert_eq!(
        quoted("sum(lineitem.l_quantity)"),
        "sum(lineitem.l_quantity)"
    );
    assert_eq!(quoted("order count"), "`order count`");
    assert_eq!(quoted("a,b"), "`a,b`");
    assert_eq!(quoted("x@1"), "`x@1`");
    assert_eq!(quoted("a`b"), "`a``b`");
    assert_eq!(quoted(""), "``");
}

#[tokio::test]
async fn a_spaced_column_name_prints_as_one_token_everywhere_it_appears() {
    // Both halves of `… as name` and the schema entry, which is where a reader
    // resolves an ordinal: unquoted, the name's own space reads as the separator.
    let text = rendered(
        "SELECT \"nat key\", count(*) FROM \
         (SELECT c_nationkey AS \"nat key\" FROM customer) t GROUP BY \"nat key\"",
        1,
    )
    .await;
    assert!(text.contains("as `nat key`"), "{text}");
    assert!(text.contains("schema=[`nat key`:"), "{text}");
    assert!(text.contains("group_by=[`nat key`@0]"), "{text}");
}

#[tokio::test]
async fn a_filter_that_projects_declares_and_prints_what_it_keeps() {
    // DataFusion's filter drops columns as well as rows. A node that declared its
    // child's schema here would emit an extra column and shift every ordinal above it.
    let text = rendered(
        "SELECT c_name FROM customer WHERE c_nationkey > 1 ORDER BY c_name",
        4,
    )
    .await;
    let filter = line_with(&text, "GpuFilter");
    assert!(filter.contains("projection=[c_name@0]"), "{text}");
    assert!(filter.contains("schema=[c_name:Utf8]"), "{text}");
}

#[tokio::test]
async fn the_declared_schema_prints_name_and_type_per_column() {
    let text = rendered("SELECT c_acctbal FROM customer", 1).await;
    // Precision and scale stay: an explicit cast's target is unreadable without the
    // state column's declared scale beside it.
    assert!(
        line_with(&text, "GpuLoadParquet").contains("schema=[c_acctbal:Decimal128(15,2)]"),
        "{text}"
    );
}

#[tokio::test]
async fn a_source_prints_the_partitioners_mapping_verbatim() {
    let text = rendered("SELECT c_name FROM customer", 4).await;
    // Partitions outermost, batches within them, row groups innermost — and a lane
    // the mapping left empty renders as one, because it is one.
    assert!(
        line_with(&text, "GpuLoadParquet").contains("partition_groups=[[[0]],[[1]],[],[]]"),
        "{text}"
    );
}

#[tokio::test]
async fn node_names_carry_no_exec_suffix() {
    let text = rendered("SELECT c_name FROM customer ORDER BY c_name", 4).await;
    assert!(!text.contains("Exec"), "{text}");
    assert!(text.contains("GpuMergeSortedPartitions"), "{text}");
}

#[tokio::test]
async fn an_aggregate_prints_its_aggregators_and_its_final_list() {
    let text = rendered("SELECT stddev(c_acctbal) FROM customer", 1).await;
    let merge = line_with(&text, "GpuAggregateBatches");
    // merge_m2 returns its three state columns together, and the line spells them out.
    assert!(merge.contains("merge_m2("), "{text}");
    assert!(
        merge.contains("$count, stddev(customer.c_acctbal)$mean, stddev(customer.c_acctbal)$m2]"),
        "{text}"
    );
    assert!(merge.contains("final=[CASE WHEN"), "{text}");
    // The init node runs the three Welford aggregators over raw rows.
    assert!(
        line_with(&text, "GpuAggregate:").contains("m2(c_acctbal@0)"),
        "{text}"
    );
}

#[tokio::test]
async fn a_join_prints_its_keys_and_its_projection_by_name() {
    let text = rendered(
        "SELECT c.c_name, s.s_name FROM customer c JOIN supplier s ON c.c_nationkey = s.s_nationkey",
        4,
    )
    .await;
    let join = line_with(&text, "GpuHashJoin");
    assert!(
        join.contains("on=[(s_nationkey@1, c_nationkey@1)]"),
        "{text}"
    );
    // A projection is ordinals into what the join emits, each named by the output
    // column it becomes rather than printed as a bare position.
    assert!(join.contains("projection=[s_name@0, c_name@2]"), "{text}");
}

#[tokio::test]
async fn a_mark_join_names_its_mark_in_its_projection() {
    // #237: a mark join emits the build side and the mark, so the ordinal past the
    // build side is the mark — naming it from the probe side printed a probe column.
    let text = rendered(
        "SELECT c_name FROM customer WHERE c_acctbal > 0 \
         OR EXISTS (SELECT 1 FROM supplier WHERE s_nationkey = c_nationkey)",
        1,
    )
    .await;
    let join = line_with(&text, "GpuHashJoin");
    assert!(join.contains("join_type=LeftMark"), "{text}");
    // The key is used by nothing above, so the join projects it away and keeps the mark.
    assert!(
        join.contains("projection=[c_name@0, c_acctbal@2, mark@3]"),
        "{text}"
    );
}

#[test]
fn a_join_whose_schema_renames_names_its_projection_by_the_columns_it_selects() {
    // A reordered cluster's root join takes the written root's names, so its output names are
    // not the names of the columns its ordinals select.
    use std::sync::Arc;

    use datafusion::arrow::datatypes::{DataType, Field, Schema as ArrowSchema};
    use datafusion::common::JoinType;

    use crate::plan::{GpuEmpty, GpuHashJoin, Schema};

    let int64 = |names: &[&str]| {
        let fields = names.iter().map(|n| Field::new(*n, DataType::Int64, false));
        Schema::new(Arc::new(ArrowSchema::new(fields.collect::<Vec<_>>())))
    };
    let join = GpuHashJoin::new(
        Box::new(GpuEmpty::new(int64(&["a"]))),
        Box::new(GpuEmpty::new(int64(&["b", "c"]))),
        JoinType::Inner,
        vec![(0, 0)],
        None,
        Vec::new(),
        false,
        Some(vec![2, 0]),
        int64(&["last", "first"]),
    );
    let text = render_plan(&join);
    assert!(text.contains("projection=[c@2, a@0]"), "{text}");
    assert!(text.contains("schema=[last:Int64, first:Int64]"), "{text}");
}

#[tokio::test]
async fn a_null_decimal_literal_prints_as_null() {
    // #236: `Display` spells a null decimal as its `None,p,s` triple.
    let text = rendered(
        "SELECT CASE WHEN c_nationkey = 0 THEN NULL ELSE c_acctbal END AS x FROM customer",
        1,
    )
    .await;
    let project = line_with(&text, "GpuProject");
    assert!(project.contains("THEN NULL ELSE"), "{text}");
    assert!(!text.contains("None,"), "{text}");
}

#[tokio::test]
async fn a_join_filter_resolves_each_reference_onto_the_side_it_came_from() {
    // The filter's ordinals index a table of its own, which appears on no line. Both
    // sides carry their key at ordinal 0 here, so a side mix-up changes the text — the
    // case that caught the same slip when the validator went red at T4.
    let text = rendered(
        "SELECT * FROM nation n, region r WHERE n.n_nationkey < r.r_regionkey",
        1,
    )
    .await;
    let join = line_with(&text, "GpuNestedLoopJoin");
    // region is the build side — DataFusion put the smaller table there and flipped
    // the predicate — and both sides' ordinal 0 is a different column, which is what
    // makes a mix-up visible.
    assert!(
        join.contains("filter=r_regionkey@build:0 > n_nationkey@probe:0"),
        "{text}"
    );
}

#[test]
fn a_buffer_prints_its_own_line() {
    use crate::plan::new_hold_buffer;
    use crate::tests::plans::{coalesce_all, filter, join, source, unload};
    let plan = unload(join(
        coalesce_all(source("b", 1)),
        Box::new(new_hold_buffer(filter(source("p", 1)))),
    ));
    let text = render_plan(plan.as_ref());
    let at = |prefix: &str| {
        text.lines()
            .position(|line| line.trim_start().starts_with(prefix))
            .unwrap_or_else(|| panic!("no line starts {prefix}:\n{text}"))
    };
    let (join_line, buffer_line, filter_line) = (
        at("GpuHashJoin"),
        at("GpuHoldBuffer: lanes=1"),
        at("GpuFilter"),
    );
    assert_eq!(
        (join_line + 3, buffer_line + 1),
        (buffer_line, filter_line),
        "{text}"
    );
}

// -- several roots -----------------------------------------------------------------

fn refs(roots: &[Box<dyn GpuNode>]) -> Vec<&dyn GpuNode> {
    roots.iter().map(|root| root.as_ref()).collect()
}

const FILTER_LINE: &str = "GpuFilter: predicate=k@0, lanes=1, batches=multiple, schema=[k:Int64]";
const S_LINE: &str = "GpuLoadParquet: table=s, projections=[k@0], partition_groups=[[[0]]], \
                      lanes=1, batches=multiple, schema=[k:Int64]";

#[test]
fn one_root_prints_no_header() {
    use crate::tests::plans::{filter, source, unload};
    let root = unload(filter(source("s", 1)));
    let expected = format!("GpuUnload\n  {FILTER_LINE}\n    {S_LINE}\n");
    assert_eq!(render_plans(&[root.as_ref()]), expected);
    assert_eq!(render_plan(root.as_ref()), expected);
}

#[test]
fn a_shared_node_prints_once_and_is_referenced_after() {
    use crate::tests::plans::{filter, shared, unload};
    let s = shared("s", 1);
    let roots = vec![
        unload(filter(Box::new(s.clone()))),
        unload(filter(Box::new(s.clone()))),
    ];
    assert_eq!(
        render_plans(&refs(&roots)),
        format!(
            "root 0:\n  GpuUnload\n    {FILTER_LINE}\n      @1 {S_LINE}\nroot 1:\n  GpuUnload\n    \
             {FILTER_LINE}\n      @1\n"
        )
    );
}

#[test]
fn a_buffered_reader_of_a_shared_node_prints_the_buffer_above_the_reference() {
    use crate::plan::new_hold_buffer;
    use crate::tests::plans::{coalesce_all, filter, join, shared, source, unload};
    let s = shared("s", 1);
    let roots = vec![
        unload(filter(Box::new(s.clone()))),
        unload(join(
            coalesce_all(source("b", 1)),
            Box::new(new_hold_buffer(Box::new(s.clone()))),
        )),
    ];
    let text = render_plans(&refs(&roots));
    let lines: Vec<&str> = text.lines().collect();
    let buffer = lines
        .iter()
        .position(|line| line.trim_start().starts_with("GpuHoldBuffer: lanes=1"))
        .unwrap_or_else(|| panic!("no buffer line:\n{text}"));
    let indent = |line: &str| line.len() - line.trim_start().len();
    assert_eq!(lines[buffer + 1].trim_start(), "@1", "{text}");
    assert_eq!(
        indent(lines[buffer + 1]),
        indent(lines[buffer]) + 2,
        "{text}"
    );
    assert_eq!(
        lines.len(),
        buffer + 2,
        "nothing follows the reference:\n{text}"
    );
}

#[test]
fn the_memory_section_prints_a_shared_node_once() {
    use crate::planner::estimate_roots;
    use crate::tests::plans::{filter, project, shared, unload};
    let s = shared("s", 1);
    let roots = vec![
        unload(filter(Box::new(s.clone()))),
        unload(project(Box::new(s.clone()))),
    ];
    let model = estimate_roots(&refs(&roots), 1 << 30).expect("estimate the plan");
    let text = render_plans_memory(&refs(&roots), &model);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[1], "root 0:", "{text}");
    assert!(
        lines[4].starts_with("      @1 GpuLoadParquet: estimated_max_resident_size="),
        "{text}"
    );
    assert!(lines[4].contains("target_batch_bytes="), "{text}");
    assert_eq!(lines[5], "root 1:", "{text}");
    assert_eq!(lines[8], "      @1", "{text}");
    assert_eq!(lines.len(), 9, "{text}");
}
