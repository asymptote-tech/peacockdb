//! The cases the engine adds. The admission of each `JoinType`, the cluster text, and the
//! `cluster` and `asked` facts. A name made a word in a fact, and the bound on relations. A
//! null-key filter under the join's merge.

use datafusion::common::JoinType;

use super::{Join, found, inner, not_null, only, rc, scan, scan_on};
use crate::optimizer::cluster::read::is_admitted_type;
use crate::optimizer::tests::toy::{empty, fields_of};
use crate::optimizer::{Clusters, DecisionLog, Fact, Lack};
use crate::plan::{GpuNode, JoinWiring, PlanError, shuffled, wired_join};
use crate::planner::OptimizerKnobs;

const JOIN_TYPES: [JoinType; 9] = [
    JoinType::Inner,
    JoinType::Left,
    JoinType::Right,
    JoinType::Full,
    JoinType::LeftSemi,
    JoinType::RightSemi,
    JoinType::LeftAnti,
    JoinType::RightAnti,
    JoinType::LeftMark,
];

#[test]
fn eight_join_types_are_admitted_and_a_mark_join_is_a_wall() {
    for join_type in JOIN_TYPES {
        let tree = Join::on(join_type, &[(0, 0)]).over(scan("a", &["k"]), scan("b", &["k"]));
        let admitted = join_type != JoinType::LeftMark;
        assert_eq!(is_admitted_type(join_type), admitted, "{join_type:?}");
        assert_eq!(
            found(tree.as_ref()).len(),
            usize::from(admitted),
            "{join_type:?}"
        );
    }
}

/// [empty] ⋈ ([a] mark join b): a relation of no load, and a name with spaces.
fn with_spaces() -> Box<dyn GpuNode> {
    let fields = fields_of(scan("e", &["k"]).as_ref());
    let mark = (Join::on(JoinType::LeftMark, &[(0, 0)]).projected(&[0]))
        .over(scan("a", &["k"]), scan("b", &["k"]));
    inner((0, 0), empty(fields), mark)
}

#[test]
fn the_cluster_text_prints_a_pin_a_relation_of_no_load_a_name_with_spaces_and_the_condition() {
    let tree = with_spaces();
    let mut found = crate::optimizer::clusters(tree.as_ref()).expect("the clusters");
    assert_eq!(
        found.text(),
        "cluster MJ1 written\n  relation - empty()\n  relation 0 [a] mark join b\n  \
         condition - -\n  order (- 0)\n"
    );
    found.clusters[0].lack = Some(Lack::Column {
        table: "b".to_string(),
        column: "k".to_string(),
    });
    found.clusters[0].condition = Some(true);
    assert!(found.text().starts_with("cluster MJ1 walled b.k\n"));
    assert!(found.text().contains("\n  condition sampled fired\n"));
    found.clusters[0].condition = Some(false);
    assert!(found.text().contains("\n  condition sampled held\n"));
}

#[test]
fn a_lacking_name_with_a_space_or_an_equals_sign_is_written_with_underscores() {
    let tree = with_spaces();
    let Clusters { mut clusters } = crate::optimizer::clusters(tree.as_ref()).expect("clusters");
    clusters[0].lack = Some(Lack::Column {
        table: "my t".to_string(),
        column: "a=b".to_string(),
    });
    let fact = Fact::cluster(&clusters[0]);
    let lacks = fact.fields.iter().find(|(key, _)| key == "lacks");
    assert_eq!(lacks.map(|(_, value)| value.as_str()), Some("my_t.a_b"));
    clusters[0].lack = Some(Lack::Set {
        table: "my t".to_string(),
        columns: vec!["a b".to_string(), "c=d".to_string()],
    });
    let fact = Fact::cluster(&clusters[0]);
    let lacks = fact.fields.iter().find(|(key, _)| key == "lacks");
    assert_eq!(
        lacks.map(|(_, value)| value.as_str()),
        Some("my_t(a_b,c_d)")
    );
}

#[test]
fn a_cluster_fact_and_an_asked_fact_read_back_and_a_set_lack_has_no_space() {
    let tree = with_spaces();
    let Clusters { mut clusters } = crate::optimizer::clusters(tree.as_ref()).expect("clusters");
    let knobs = OptimizerKnobs {
        order: true,
        ..OptimizerKnobs::default()
    };
    let mut log = DecisionLog::new(knobs);
    log.record(Fact::cluster(&clusters[0]));
    clusters[0].lack = Some(Lack::Set {
        table: "t".to_string(),
        columns: vec!["a".to_string(), "b".to_string()],
    });
    clusters[0].id = 2;
    log.record(Fact::cluster(&clusters[0]));
    log.record(Fact::asked(2, "t", &["a", "b"]));
    let text = log.text();
    assert_eq!(
        text,
        "rules=order\nasked cluster=MJ2 table=t columns=a,b\n\
         cluster id=MJ1 relations=-,0 lacks=-\ncluster id=MJ2 relations=-,0 lacks=t(a,b)\n"
    );
    let read = DecisionLog::parse(&text).expect("the writer's own text");
    assert_eq!(read, log);
}

/// A left-deep chain of inner joins over `relations` scans.
fn chain_of(relations: usize) -> Box<dyn GpuNode> {
    let mut tree = scan("t0", &["k"]);
    for n in 1..relations {
        tree = (Join::on(JoinType::Inner, &[(0, 0)]).projected(&[0]))
            .over(tree, scan(&format!("t{n}"), &["k"]));
    }
    tree
}

#[test]
fn a_cluster_of_sixty_four_relations_is_found() {
    let tree = chain_of(64);
    let found = crate::optimizer::clusters(tree.as_ref()).expect("64 relations fill the mask");
    assert_eq!(found.clusters.len(), 1);
    assert_eq!(found.clusters[0].relations.len(), 64);
}

#[test]
fn a_cluster_of_sixty_five_relations_is_unsupported() {
    let tree = chain_of(65);
    let refused = crate::optimizer::clusters(tree.as_ref());
    assert!(
        matches!(refused, Err(PlanError::Unsupported(_))),
        "{refused:?}"
    );
}

#[test]
fn a_null_key_shaped_filter_below_an_emit_under_the_join_s_merge_is_read_through() {
    // The sides are not co-partitioned, so the join merges its build: `unwire` keeps the filter
    // below the emit, and the finder's looser test reads through it.
    let build = shuffled(not_null(scan_on("t1", &["a"], 1, true), 0), vec![0], 4);
    let wiring = JoinWiring {
        join_type: JoinType::Inner,
        keys: vec![(0, 0)],
        residual: None,
        null_equals_null: false,
        projection: None,
    };
    let tree = wired_join(build, scan("t2", &["b"]), wiring).expect("wired");
    let cluster = only(tree.as_ref());
    assert_eq!(
        cluster.nullable_keys.iter().copied().collect::<Vec<_>>(),
        [rc(0, 0)]
    );
    let names: Vec<&str> = cluster.relations.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["t1", "t2"]);
}
