# Batches that read each column once: the design

This design says what to build so that a fused batch reads each column chunk once. The evidence and
the choices behind it are in the report, [`reports/batch-loading.md`](../reports/batch-loading.md).
[`query-fuser.md`](query-fuser.md) stays the reference for the fuser's hold rule, cap rule and fused
format. Paths are from the repository root, on commit 135cbe82; `core/` stands for
`peacockdb-core/src/`. Terms of the report keep their meaning here; the glossary lists them.

The design has five parts: the batch planner, the column cache, the load manager, memory and
failure, and the measurements. The **batch report** is a block of the benchmark's output for each
batch, with those measurements. Then the design gives the interfaces, where chain Q meets it, and
the **stages** in which it is built.

## 1. The batch planner

The **batch planner** is a pure function. It reads no file and touches no device.

Its input is one entry per query of the batch, in list order:

- the query's **working set**: the set of **chunks** that its scans read. A chunk is one (file,
  column, row group). The planner takes the working set from the query's planned tree. Each scan
  gives its file, its projected columns and its row groups after static pruning;
- the query's **peak**: the device memory that its execution needs beyond its reads. The input
  names the peak's source and its kind. At first the source is `peak_bytes` of the query's last
  recorded run, less its read bytes. `peak_bytes` is the peak of the driver's memory accountant
  (`core/executor/driver/accounting.rs`). Its kind is an underestimate: the accountant counts the
  buffers it tracks, not the reader's scratch or pool fragmentation. A later source is the pool's
  high-water mark per query; its kind is measured;
- the **byte limit**: the device memory that reads, cached chunks and execution share. At first it
  is the fuser's budget, the pool less 10 % (`core/prototypes/fuser/cap.rs:15-17`);
- the decoded width of each column and the row count of each row group, from the parquet footers;
- the cache's contents at the batch's start: the entries that earlier batches left;
- the read model: `a_file` per file and `b`, fitted as in the report's section 2.2.

Its output is a **step plan**: a list of **steps**, one query each, in run order. Each step gives:

- the reads before it: per file, the columns and row groups to read. These bring the chunks of the
  step's working set that the cache does not hold, with one read per file per step;
- the **evictions** before it: the cache entries to drop, so that the cache, the reads and the
  step's peak fit the byte limit;
- a **forecast**: the read time of each read and the cached bytes after the step. The read time
  comes from the model `a_file + b x bytes` of the report (section 2.2).

The planner works in three passes, as the report's simulator does:

1. Grouping splits the batch into groups. A group's working sets, together with its largest
   peak, fit the byte limit. Keep the cheapest of three methods, as in the report's section 2.3.
   The cost is the forecast load time.

   The greedy merge joins the pair of groups that saves the most load time, again and again. The
   two others split the list order, or an order that puts queries with shared files next to each
   other, into contiguous groups.
2. Order chains the groups so that each group shares the most read time with the group before
   it. Within a group, queries keep list order.
3. Reads and evictions walk the steps. Before a group's first step, read each file once over
   the union of the group's chunks that the cache does not hold. Before each read, evict the entry
   whose next use is furthest away (**eviction by next use**). The planner knows every next use,
   because it knows the whole step plan.

The planner is deterministic: the same input gives the same step plan.

## 2. The column cache

The **column cache** keeps decoded column chunks in device memory between steps, and between
batches, within the byte limit.

### 2.1 Where it lives and its unit

- The cache lives in the executor, beside the session of each plan. It has its own lifetime:
  `end_plan` (`cpp/src/gpu_executor.cpp:641-643`) frees the plan's session, not the cache. Its
  memory comes from the same rmm pool.
- A **cache entry** is the decoded output of one column of one read: one cuDF column over the
  read's row groups, after decimal widening (`cpp/src/operators/scan.cpp:160-172`). The cache keeps
  decimals as wide as the scan gives them.
- The unit of the cache is the chunk. An entry holds a set of chunks; the row counts per row group
  from the footer give each chunk's offset within the entry.

### 2.2 A hit

- A scan of a step asks the cache for (file, column, row groups). One entry can hold all of those
  row groups, contiguous. Then the hit is a **slice**: a column view at an offset and length, with
  no copy. The scan's consumer reads the view, as a reader of a `SharedSource` reads its projection
  today (`core/prototypes/fuser/fuse.rs:300-326`).
- When the row groups are not contiguous within one entry, the cache concatenates the slices. That
  is a copy; the batch report counts it as a **copied hit**.
- A scan that finds no entry reads, as today.

### 2.3 Charge and eviction

- The cache charges its entries to the driver's memory accountant. The budget that the cap rule
  and the hold rule see is the byte limit less the cached bytes (`core/prototypes/fuser/cap.rs`).
- Eviction follows the step plan's evictions. An entry goes as a whole: its bytes return to the
  pool only when the entry is freed. So the planner evicts entries, and an entry's next use is the
  earliest next use of its chunks.
- The report's simulator evicts single chunks. So its cache forecast is optimistic when a batch
  needs several groups. Section 5 puts the forecast beside the measurement.

### 2.4 The host tier

- The **host tier** keeps decoded entries in pinned host memory, beside the pinned host cache of
  compressed files (`cpp/src/peacock/pinned_host_cache.h`). A host-tier hit is one copy to the
  device. It skips the reader call, the decompression and the decode.
- The tier keeps only entries of **small reads**: reads that copy less than 10 MB of compressed
  bytes. On TPC-DS unfused, such reads took a median of 17.5 ms each (measured, report section
  6.3). A hit copies the entry's decoded bytes, and the copy time of such a hit is not yet measured.
  A large entry copies more bytes than its compressed file part, so the tier keeps no large entry.
- The tier pays when a small entry leaves the device cache and a later step needs it, or when a
  later batch needs it. Its stage comes last (section 8).

## 3. The load manager

The **load manager** runs the reads of the step plan.

- The load manager has its own host thread and its own CUDA stream. The
  stream is created non-blocking, so it does not wait for the legacy default stream that the
  executor uses (`cpp/src/node_session.cpp:179`). A step's first kernel waits on an event that
  the load stream records after the step's reads.
- The load manager reserves the bytes of its largest planned read, plus
  the reader's scratch for that read, within the byte limit. The planner counts this **read
  reserve** with the cache and the step's peak.
- **Prefetch** means that while step k runs, the load manager reads for step k+1. It starts a
  read only when the cache, the read reserve and step k's peak fit the byte limit. At first,
  prefetch reads every scan of the next step. Later, footer bounds decide which scans wait
  (section 7).
- The evictions before step k+1 run while step k runs. An eviction of an entry that step k uses
  waits for the event that step k's stream records at its end.
- An entry is freed on the stream that used it last. A free on another stream first waits on that
  stream's event, with `cudaStreamWaitEvent`. So the pool never gives a new read the memory of an
  entry that a kernel still reads.
- A cancel flag stops the load manager between reads. A read in flight is one cuDF call and cannot
  stop. The cancel waits for it, then frees its output under the rules above. A cancelled batch
  frees every entry that no later batch needs.

## 4. Memory, failure and the two times

### 4.1 Memory against the pool

- The planner keeps one invariant at every step: cached bytes, plus the read reserve, plus the
  step's peak, fit the byte limit.
- The peak is an underestimate at first. So the invariant can hold in the plan and fail on the
  device. The batch report gives the pool's high-water mark beside the planned bytes, and its
  largest free block, so that the margin is measured.

### 4.2 Failure

- In the benchmark, an out-of-memory error fails the run, as today. The benchmark never retries.
- In the product, a retry is a policy. On an out-of-memory error in a step, the executor frees
  every cache entry that the step does not use and runs the step once more. A second failure fails
  the query. The batch report counts each retry.

### 4.3 Oversubscription

- A query whose own working set and peak do not fit the byte limit is **oversized**. The planner
  gives it a step of its own, after evicting the whole cache. The step reads as today, and nothing
  of it stays in the cache.
- At sf40, one query alone needs at most 37.6 GiB on TPC-H and 48.2 GiB on TPC-DS, under the
  whole `peak_bytes` (report section 6.5). So no query is oversized at 62.1 GiB. sf100 is not
  known (report section 11).

### 4.4 The two times

- The **full-cache time** starts with the cache full: every entry that the step plan holds before
  its first step is in the cache. When the batch's distinct bytes and largest peak fit the byte
  limit, the cache holds the whole batch, and the load time is 0.
- The **empty-cache time** starts with no entry in the cache and with the pinned host cache full,
  as on master.
- The benchmark reports both times for each batch.

## 5. The batch report

For each batch, the batch report gives:

- decoded bytes, distinct bytes, re-reads, and the pool's high-water mark;
- per step: the forecast beside the measurement, for reads, read time and cached bytes;
- cache hits: count and bytes, slices and copied hits, and host-tier hits;
- the **hidden load time**, the read time that ran while a step executed, and the **exposed load
  time**, the rest;
- the full-cache time and the empty-cache time;
- the pool's largest free block, the reader's scratch per read, and the retries.

The hidden load time comes from the events of the load stream and of the executor. A read's time
that falls within a step's execution is hidden.

## 6. The interfaces

Master has these:

- one blocking FFI call per read, `GpuSource::read_next`
  (`core/executor/gpu_backend/source.rs:72-118`), to `execute_scan`
  (`cpp/src/operators/scan.cpp:73-175`);
- the plan's session, which `end_plan` frees (`cpp/src/gpu_executor.cpp:641-643`);
- the pinned host cache and its fill (`cpp/src/gpu_executor.cpp:241-266`);
- the fuser's `SharedSource` and the projection that copies nothing
  (`core/prototypes/fuser/fuse.rs`).

New, as a sketch. The C side:

```c
// One cache per executor; entries outlive plans.
peacock_status peacock_cache_open(peacock_executor*, uint64_t limit_bytes, peacock_cache** out);
// Reads on the load stream; one entry per column. `done` is an event the step's stream waits on.
peacock_status peacock_cache_read(peacock_cache*, const char* file, const int32_t* columns,
                                  size_t n_columns, const int32_t* row_groups, size_t n_groups,
                                  peacock_entry** out /* n_columns entries */,
                                  peacock_event** done);
peacock_status peacock_cache_evict(peacock_cache*, peacock_entry*);
peacock_status peacock_cache_stats(peacock_cache*, peacock_cache_stats* out);
```

A scan node gets an optional input: the entries and offsets of its chunks. With it, the scan
returns slices and reads nothing.

The Rust side:

```rust
pub struct QueryInput { pub name: String, pub working_set: Vec<ScanSet>, pub peak: Peak }
pub struct ScanSet { pub file: FileId, pub columns: Vec<u32>, pub row_groups: Vec<u32> }
pub struct Peak { pub bytes: u64, pub kind: PeakKind }
pub enum PeakKind { AccountantUnderestimate, PoolMeasured }
pub fn plan_batch(queries: &[QueryInput], shape: &Footers, cached: &CacheState,
                  model: &ReadModel, limit: u64) -> StepPlan;
pub struct StepPlan { pub steps: Vec<Step>, pub forecast: Forecast }
pub struct Step { pub query: usize, pub reads: Vec<ScanSet>, pub evictions: Vec<EntryId> }
pub struct LoadManager { /* thread, stream, reserve */ }
impl LoadManager {
    pub fn submit(&self, read: ScanSet) -> Ticket;
    pub fn wait(&self, ticket: Ticket) -> Result<Vec<EntryId>>;
    pub fn cancel(&self);
}
```

## 7. Where chain Q meets it

- Chain Q keeps fused plans, the fuser and its baseline on the written plan
  (`llm-wiki/tasks/optimizer-port-design.md`, sections 3.1 and 8). So stage 1, which runs each
  group as one fused plan, runs written plans.
- From stage 2 a step is one query, and this design chooses its plan. A **pre-run** runs part of a
  query's plan before the main run, to prune and order it (`optimizer-port-design.md`, section
  3.1). Chain Q's pre-runs and filters in flight run only through `optimizer::plan_and_run`, on
  the device session of chain Q's `gpu-session` change. Chain Q's `probe-first` change adds the
  pre-runs to it.
- Stages 2 and 3 run written plans. Stage 4 runs each step through `optimizer::plan_and_run`, so it
  starts after `gpu-session` and `probe-first`.
- Chain Q refuses a filter's cut on a shared source (`optimizer-port-design.md`, section 3.3). A
  read made once for a group is not cut by one step's filter either. So a group's reads stay
  whole, and chain Q's filters save less load time (report section 9).
- The planner takes working sets from planned trees, before their run. From stage 4, chain Q's
  planner gives the tree after its join order, and the working sets come from chain Q's plans.
- The peak of a query changes with its join order. A
  peak recorded under one plan does not hold for another. The planner reads the peak of the plan
  that runs, and marks a peak from another plan as such.
- Chain Q's filters in flight
  (`llm-wiki/tasks/optimizer-port-design.md`, section 3.3) run a build side first, then cut the
  probe side's row groups. The probe's working set is then known only after the build runs.

  At first, prefetch reads every scan of the next step, all row groups. Later, footer bounds decide
  which scans wait. A scan waits for a filter when, by its footer's bounds, the filter can cut its
  row groups. That starts after the engine's filters in flight are measured on the batch sets at
  sf40, in stage 4.

## 8. The stages

The batch report measures each stage. The expected gains are the report's, for the all batch at
62.1 GiB, as load time in ms. Ranges are [P low-P high]. A gain is simulated, a best case, or not
known before its stage runs. A stage starts after what its "starts after" cell names.

| stage | what it builds | starts after | expected load time, TPC-H | expected load time, TPC-DS | kind of gain |
|---|---|---|--:|--:|---|
| 1 | the batch planner; each group runs as one fused plan on the fuser prototype | nothing; written plans | 3,703 to 819 | 17,196 to [935-1,487] | simulated |
| 2 | the column cache and the batch report; the two times | stage 1 | 819 | [935-1,241]; 0 at full cache | simulated |
| 3 | the load manager and prefetch of every scan | stage 2 | at most hidden under execution | at most hidden under execution | best case |
| 4 | each step through `optimizer::plan_and_run`; footer bounds for prefetch | stage 3; chain Q's `gpu-session` and `probe-first` | not known | not known | none yet |
| 5 | the host tier for small reads | stage 3, when its batch report shows the need | not known | not known | none yet |

### Stage 1: grouping on the fuser prototype

- Build the batch planner in Rust, beside the fuser prototype (`core/prototypes/fuser/`). Each group
  runs as one fused plan. No C++ changes.
- Today's rules do not give the gain alone. The TPC-H all batch is one group at 62.1 GiB, and the
  fuser runs it at cap 1 with 38 re-reads (report section 6.4). So the fuser gets a group mode. In
  it, roots run one at a time in list order, and each shared read stays until its last reader
  ends. No hold decision is made, and nothing is read again. The planner keeps the group's shared
  reads and its largest peak within the byte limit.
- A CPU run checks three things. The planner's step plan on the committed sf40 trees equals the
  simulator's grouping result. The fuser in group mode, run on each group from the committed trees,
  makes no re-read. The answers of each group's plan equal the unfused answers at sf1.
- A device run checks the load time of each group and of the batch against the forecast. It also
  checks the pool's high-water mark against the planned bytes.

### Stage 2: the column cache and the batch report

- Build the cache in C++ with the interface of section 6, and the batch report. A group is now the
  chunks in the cache, and its steps run one query at a time. Groups share entries, so the step
  plan's evictions apply.
- A CPU run checks the planner's evictions against the simulator's cache result. It checks the
  invariant of section 4.1 at every step, no eviction of an entry in use, and the batch report's
  format.
- A device run checks: slices against copied hits, the full-cache and empty-cache times, and the
  pool's high-water mark against the planned bytes.

### Stage 3: the load manager

- Build the load manager's thread and stream, and prefetch of every scan of the next step.
- A CPU run checks the order of reads and the read reserve against the step plan. It checks that
  no eviction or free touches an entry in use, and that a cancel stops between reads.
- A device run checks: the hidden and exposed load time, and the execution time with and without
  prefetch. The difference measures how much the shared multiprocessors slow execution. Green
  contexts can split the SMs (report section 8.4). The CUDA driver API had them first. The results
  ran on CUDA 12.2, which is older than the runtime API for them.

### Stage 4: chain Q's plans and footer bounds for prefetch

- Starts after chain Q's `gpu-session` and `probe-first`. Each step runs through
  `optimizer::plan_and_run` on chain Q's session, so it gets chain Q's join order and filters in
  flight.
- Measure filters in flight on the batch sets at sf40. Then a scan whose row groups a filter can
  cut waits for the filter.
- A step that reads from the cache gets slices. A filter in flight cuts the step's slices, not the
  group's read, which stays one read for all its steps.
- A CPU run checks that each step's answers equal its written plan's answers at sf1. It also
  checks that each group still makes one read per file when its steps run through
  `optimizer::plan_and_run`.
- A CPU run checks: which scans wait, from the footers and the plans at sf1. A device run checks
  the load time saved against the overlap lost.

### Stage 5: the host tier

- Starts only when the batch report of stage 3 shows small reads that leave the device cache and
  come back. Build the host tier of section 2.4.
- A CPU run checks: which entries go to the host tier, from the step plan. A device run checks the
  read time that host-tier hits save.

## Glossary

- **batch planner**, **byte limit**, **chunk**, **eviction by next use**, **forecast**, **peak**,
  **step**, **step plan**, **working set**: section 1.
- **cache entry**, **column cache**, **copied hit**, **host tier**, **slice**, **small read**:
  section 2.
- **load manager**, **prefetch**, **read reserve**: section 3.
- **empty-cache time**, **full-cache time**, **oversized**: section 4.
- **batch report**: the introduction.
- **exposed load time**, **hidden load time**: section 5.
- **stages**: the introduction.
- From the report, [`reports/batch-loading.md`](../reports/batch-loading.md): **all batch**,
  **batch set**, **budget**, **cap**, **cap rule**, **chain Q**, **fused batch**, **hold rule**,
  **P high**, **P low**, **read**, **re-read**, **root**, **shared read**, **static pruning**.
- **pre-run**: section 7.
- **filters in flight**: [`optimizer-port-design.md`](../tasks/optimizer-port-design.md),
  section 3.3.
