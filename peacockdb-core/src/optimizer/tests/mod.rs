//! The optimizer's own tests: the tree each switch keeps, `order`'s facts, the switches by name,
//! and the decision log's writer and reader held to each other. `Ordered::planted` is the tree a
//! test's stand-in for `optimize` returns.

pub(crate) mod toy;

use datafusion::common::JoinType;

use crate::executor::PlanIndex;
use crate::optimizer::{DecisionLog, Fact, LoaderOrdinals, Ordered, knobs_named, optimize};
use crate::plan::{GpuNode, PlanError};
use crate::planner::{self, OptimizerKnobs};
use crate::test_support::{MODES, data_dir_for};
use toy::{Toy, hash_join, ints, unload};

impl Ordered {
    /// `tree` as the optimizer's: its loads ranked as written, and not dearer.
    pub(crate) fn planted(tree: Box<dyn GpuNode>) -> Self {
        let index = PlanIndex::build(tree.as_ref()).expect("a planted tree indexes");
        let ordinals = LoaderOrdinals::written(&index);
        Ordered {
            tree,
            ordinals,
            dearer: false,
        }
    }
}

fn all_on() -> OptimizerKnobs {
    OptimizerKnobs {
        filters: true,
        order: true,
        probe_first: true,
        replan: true,
    }
}

/// With `order` off, whatever the other switches, the written tree is kept and the log holds its
/// header alone.
#[tokio::test]
async fn without_order_the_written_tree_is_kept() {
    let mode = &MODES[0];
    let ctx = crate::register_tables_for(
        crate::build_session_state(mode.target_partitions),
        &data_dir_for("tpch", "1"),
    )
    .await
    .expect("register the tables");
    let root = ctx
        .sql("select count(*) from lineitem join orders on l_orderkey = o_orderkey")
        .await
        .expect("DataFusion plans it")
        .create_physical_plan()
        .await
        .expect("a physical plan");
    let (written, _) = planner::plan(&root, mode.knobs()).expect("the written plan");
    let all_but_order = OptimizerKnobs {
        order: false,
        ..all_on()
    };
    for knobs in [OptimizerKnobs::default(), all_but_order] {
        let mut log = DecisionLog::new(knobs);
        let header = log.text();
        let tree = optimize(written.as_ref(), knobs, 1, None, &mut log).expect("no error");
        assert!(tree.is_none(), "{knobs:?}: a new tree");
        assert_eq!(log.text(), header, "{knobs:?}");
    }
}

/// `order` keeps the written tree of a join of two scans and records its one cluster kept, the
/// guard pricing both plans at 163: 10 estimated rows of two 8-byte columns and their validity
/// bits; and the budget: the written plan's estimator and one `equi_join` call, the whole set's.
#[test]
fn order_records_a_cluster_and_keeps_the_tree() {
    let toy = Toy::new(
        "order_records",
        vec![
            ("r", vec![("a", ints(0..10))], 10),
            ("s", vec![("b", ints(0..20))], 20),
        ],
        &[],
    );
    let join = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("r", &["a"]),
        toy.scan("s", &["b"]),
        None,
    );
    let written = unload(join);
    let knobs = OptimizerKnobs {
        order: true,
        ..OptimizerKnobs::default()
    };
    let mut log = DecisionLog::new(knobs);
    let tree = optimize(
        written.as_ref(),
        knobs,
        1,
        Some(toy.statistics(None)),
        &mut log,
    );
    assert!(tree.expect("no error").is_none(), "a new tree");
    assert_eq!(
        log.text(),
        "rules=order\nbudget footers=6 estimates=2\n\
         cluster id=MJ1 relations=0,1 lacks=- verdict=kept order=(0,1) pairs=1\n\
         guard verdict=ordered written=163 ordered=163\n"
    );
}

/// `order` reads the statistics, so it refuses to run without them.
#[test]
fn order_without_statistics_is_invalid() {
    let toy = Toy::new(
        "order_without",
        vec![("r", vec![("a", ints(0..4))], 4)],
        &[],
    );
    let written = unload(toy.scan("r", &["a"]));
    let knobs = OptimizerKnobs {
        order: true,
        ..OptimizerKnobs::default()
    };
    let mut log = DecisionLog::new(knobs);
    let refused = optimize(written.as_ref(), knobs, 1, None, &mut log);
    assert!(matches!(refused, Err(PlanError::Invalid(_))), "{refused:?}");
}

#[test]
fn the_header_names_the_switches_on_in_one_order() {
    assert_eq!(
        DecisionLog::new(OptimizerKnobs::default()).text(),
        "rules=none\n"
    );
    assert_eq!(
        DecisionLog::new(all_on()).text(),
        "rules=filters,order,probe_first,replan\n"
    );
    let order_alone = OptimizerKnobs {
        order: true,
        ..OptimizerKnobs::default()
    };
    assert_eq!(DecisionLog::new(order_alone).text(), "rules=order\n");
}

#[test]
fn switches_are_read_by_name() {
    assert_eq!(
        knobs_named("filters,order,probe_first,replan"),
        Ok(all_on())
    );
    assert_eq!(
        knobs_named("order"),
        Ok(OptimizerKnobs {
            order: true,
            ..OptimizerKnobs::default()
        })
    );
    for refused in ["", "order,", "order,,filters", "orders", "order,order"] {
        assert!(knobs_named(refused).is_err(), "{refused:?} was taken");
    }
}

/// Lines are ordered by kind, then by the scan's ordinal, then by their text — never by when
/// they were made, so a run-time line lands in one place on every backend.
#[test]
fn facts_are_ordered_by_kind_then_ordinal_then_text() {
    let mut log = DecisionLog::new(OptimizerKnobs::default());
    for (kind, fields) in [
        ("survivors", vec![("scan", "10"), ("groups", "3")]),
        ("fallback", vec![("error", "Invalid")]),
        ("survivors", vec![("scan", "2"), ("groups", "9")]),
        ("survivors", vec![("scan", "2"), ("groups", "1")]),
    ] {
        let mut fact = Fact::new(kind);
        for (key, value) in fields {
            fact = fact.with(key, value);
        }
        log.record(fact);
    }
    assert_eq!(
        log.text(),
        "rules=none\nfallback error=Invalid\nsurvivors scan=2 groups=1\n\
         survivors scan=2 groups=9\nsurvivors scan=10 groups=3\n"
    );
}

/// What the writer prints the reader reads back to the same facts, and a text the writer could
/// not have printed is refused by name.
#[test]
fn the_reader_reads_back_what_the_writer_wrote() {
    let mut log = DecisionLog::new(OptimizerKnobs {
        filters: true,
        ..OptimizerKnobs::default()
    });
    log.record_fallback(&PlanError::Unsupported("x".to_string()));
    log.record(
        Fact::new("survivors")
            .with("scan", "3")
            .with("groups", "12"),
    );
    let text = log.text();
    let read = DecisionLog::parse(&text).expect("the writer's own text");
    assert_eq!(read, log);
    assert_eq!(read.text(), text);
    assert_eq!(read.rules(), ["filters"]);
    for refused in [
        "",
        "survivors scan=3\n",
        "rules=bogus\n",
        "rules=none\nsurvivors scan\n",
        "rules=none\nsurvivors scan=3 scan\n",
        "rules=none\n\n",
    ] {
        assert!(DecisionLog::parse(refused).is_err(), "{refused:?} was read");
    }
}

/// An `asked` line names its cluster and one set of one table's columns in schema order. The
/// reader that `analyze --asked` uses gives the set back; a line without its table or columns is
/// refused.
#[test]
fn an_asked_line_reads_back_to_its_set() {
    let mut log = DecisionLog::new(OptimizerKnobs {
        order: true,
        ..OptimizerKnobs::default()
    });
    log.record(Fact::asked(4, "lineitem", &["l_partkey", "l_suppkey"]));
    let text = log.text();
    assert_eq!(
        text,
        "rules=order\nasked cluster=MJ4 table=lineitem columns=l_partkey,l_suppkey\n"
    );
    let read = DecisionLog::parse(&text).expect("the writer's own text");
    assert_eq!(read, log);
    let set = (
        "lineitem".to_string(),
        vec!["l_partkey".to_string(), "l_suppkey".to_string()],
    );
    assert_eq!(read.asked(), Ok(vec![set]));
    for refused in [
        "rules=order\nasked cluster=MJ1 table=t\n",
        "rules=order\nasked cluster=MJ1 columns=a,b\n",
        "rules=order\nasked cluster=MJ1 table=t columns=a\n",
    ] {
        let log = DecisionLog::parse(refused).expect("a log");
        assert!(log.asked().is_err(), "{refused:?} was read");
    }
}
