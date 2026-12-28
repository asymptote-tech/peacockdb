//! The comparison with stage O on hand-made sections: an estimate, a count and a cost each one
//! off is found.

use super::compare;

const SURVIVORS: &str = "\
== q2
build 0 keys=k estimated=9 rows=7 outside_started=no
  scan 1 unstarted untouched
";

const COSTS: &str = "\
== q2
planned peacockdb_cost=5 storage_read_bytes=1
optimized peacockdb_cost=3 storage_read_bytes=1
fired filters=0 pruned=0 reordered=1 walled=0 reverts=0
";

/// The engine's log of q2 and its cost text, both stage O's: a cost one off is found past every
/// other check.
const Q2: &str = "\
rules=order
build loaders=0 keys=k estimated=9 rows=7 outside_started=no
cluster id=MJ1 relations=0,1 lacks=- verdict=reordered order=(1,0) pairs=1
fired filters=0 pruned=0
guard verdict=ordered written=5 ordered=3
scan scan=1 build=0 started=no reached=no
";
const COST: &str = "peacockdb_cost=3\nstorage_read_bytes=1\n";

#[test]
fn an_estimate_one_off_is_found() {
    let log = Q2.replace("estimated=9", "estimated=10");
    let said = compare(SURVIVORS, COSTS, "q2", &log, COST).expect_err("an estimate differs");
    assert!(said.contains("differ from stage O's"), "{said}");
}

#[test]
fn a_reordered_count_that_differs_is_found() {
    let log = Q2.replace("verdict=reordered", "verdict=kept");
    let said = compare(SURVIVORS, COSTS, "q2", &log, COST).expect_err("a count differs");
    assert!(
        said.contains("reordered, walled and reverts (0, 0, 0)"),
        "{said}"
    );
}

#[test]
fn a_cost_one_byte_off_is_found() {
    let cost = COST.replace("peacockdb_cost=3", "peacockdb_cost=4");
    let said = compare(SURVIVORS, COSTS, "q2", Q2, &cost).expect_err("a cost differs");
    assert_eq!(said, "q2: the cost is 4, and stage O's is 3");
}
