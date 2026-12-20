# The prototype's schedule against the engine's

Which scans have started at a `BuildDone` is the schedule's, so `filters-on` reads the
`.survivors.txt` of stages F and OF against the engine's schedule first. The prototype's
`PartitionedDriver` (`scripts/exec_model/engine/`) against the engine's driver
(`llm-wiki/architecture.md`, "The scheduling rule"):

**The same.** The runnable node of smallest height is picked, ties leftmost, and every lane of it
runs. A join holds its probe subtree from the start until every lane of it has left build, so a
scan of a probe region is unstarted at its `BuildDone` unless something outside the region reads
it. A source is always runnable; another node once a lane's inputs hold a batch or are finished.

**Different, each named:**
- The prototype runs trees: no DAG, no hold buffer, no concurrency cap, no shared source. The
  swap's refusal of a shared source is the engine's alone.
- The build gate (a join's lanes take their build only once every build lane has a batch or is
  done) is the prototype's under `Fidelity.ENGINE`; the engine's driver sets a lane's build as its
  batch arrives until its own gate lands. Before it, an empty build lane or a `GpuInterleave` whose
  lanes finish apart gives the engine no `BuildDone` where the prototype has one: tpch q2 at
  `tp4-sized`, and 18 plan lines of tpcds at each four-lane mode.
- A scan has started in the prototype once any lane of it has run (`AdaptiveDriver.started`); in
  the engine once its reader has an executor, made on its first call, which is the same step.
- Read-ahead (`prefetch`) is off in every stage's run; an observer refuses it, since a read ahead
  builds a scan's executor before a swap can reach it.

Over the committed stages the swap was refused for no scan (`started` and `outside the probe
region` appear in no `.survivors.txt`), so no survivor rests on a difference above.
