#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// ---------------------------------------------------------------------------
// Versioning
// ---------------------------------------------------------------------------

/// Returns a null-terminated version string, e.g. "0.1.0".
/// The returned pointer is valid for the lifetime of the process.
const char* peacock_gpu_version(void);

/// The current device as a benchmark's provenance names it, read from the CUDA runtime.
typedef struct PeacockDeviceInfo {
  char name[256];   ///< cudaDeviceProp::name, NUL-terminated
  int32_t runtime;  ///< cudaRuntimeGetVersion, 1000 * major + 10 * minor
} PeacockDeviceInfo;

/// Describe the current device.
/// @return 0, or non-zero when out_info is NULL or the runtime has no device to describe;
///         out_info is then unspecified.
int peacock_device_info(PeacockDeviceInfo* out_info);

// ---------------------------------------------------------------------------
// Executor lifecycle
// ---------------------------------------------------------------------------

/// Opaque handle to a GPU executor instance.
typedef struct peacock_executor peacock_executor_t;

/// Create a GPU executor.
///
/// @param gpu_memory_limit  Maximum GPU memory (bytes) the executor may use.
///                          Pass 0 to use all available memory.
/// @param out_executor      Set to the newly created executor on success.
/// @return                  0 on success, non-zero on failure.
int peacock_executor_create(uint64_t gpu_memory_limit,
                            peacock_executor_t** out_executor);

/// Destroy a GPU executor and free associated resources.
void peacock_executor_destroy(peacock_executor_t* executor);

// ---------------------------------------------------------------------------
// Results and errors
// ---------------------------------------------------------------------------

/// Free a result buffer returned by peacock_result_from_handle().
void peacock_result_free(uint8_t* result_bytes);

/// Return the last error message set by a call on this executor, or an empty string.
/// The returned pointer is valid until the next call on this executor.
const char* peacock_last_error(peacock_executor_t* executor);

// ---------------------------------------------------------------------------
// Node-by-node execution (unified CPU/GPU node-executor interface)
//
// The Rust orchestrator drives ONE plan node at a time: load the plan once, then
// call peacock_executor_execute_node per node (canonical post-order) with the child
// output handles. Intermediates stay GPU-resident behind handles; Arrow IPC crosses
// the boundary at peacock_result_from_handle — once, at the root, for that walk, and
// once per unloaded batch for a driver using the three per-batch entry points below (a
// scan read per row-group subset, a sliced handle, a ranged export) — and, rows-free,
// at peacock_handle_schema.
// ---------------------------------------------------------------------------

/// Actual per-node costs. Rust applies the shared ColAccum overhead (validity +
/// fixed-width + var-length offset buffers, from rows+schema) and adds
/// varlen_content_bytes — keeping the byte-accounting formula single-sourced in Rust.
typedef struct PeacockNodeStats {
  uint64_t rows;
  /// Σ over var-length (string) output columns of content bytes; additive across
  /// columns, so one total suffices.
  uint64_t varlen_content_bytes;
} PeacockNodeStats;

/// What peacock_install_rmm_pool() did. Values, not a bitfield.
enum {
  /// A pool is the current device resource.
  PEACOCK_RMM_POOL_INSTALLED = 0,
  /// The pool could not be built: the default resource, NOT on purpose.
  PEACOCK_RMM_POOL_UNAVAILABLE = 1
};

/// Outcome of installing the pooled device allocator. The two pool sizes are 0 unless
/// `state` is PEACOCK_RMM_POOL_INSTALLED; `free_bytes` is filled either way, since a
/// failed reservation is diagnosed by the request against what the device had left.
/// initial_bytes == maximum_bytes == the aligned-down request: a budget is reserved
/// whole, so the pool never grows.
typedef struct PeacockRmmPoolInfo {
  int32_t state;       ///< one of PEACOCK_RMM_POOL_*
  int32_t integrated;  ///< 1 on an integrated part; reported, not a sizing input
  uint64_t free_bytes;
  uint64_t initial_bytes;
  uint64_t maximum_bytes;
} PeacockRmmPoolInfo;

/// Install rmm's pooled device resource for the current device (process-global,
/// idempotent, NOT installed by default). Call before any GPU work.
///
/// Without it every cuDF intermediate is a cudaMalloc/cudaFree round trip. The
/// C++ gtest binaries install the same pool from their main(); this entry point
/// exists so a Rust caller — which cannot include cpp/include/peacock/rmm_pool.hpp —
/// measures the engine under the same allocator instead of producing numbers that are
/// quietly compared with theirs.
///
/// The engine does not call this on its own behalf, so a shipping query is
/// unaffected; making it self-installing is llm-wiki/tickets.md #148. It does not
/// read `gpu_memory_limit` either — that is the same ticket.
///
/// @param bytes     The pool to reserve, unless PEACOCK_RMM_POOL_BYTES overrides it. A
///                  request this host cannot meet is UNAVAILABLE, never a smaller pool,
///                  because a pool of another size makes every number taken over it mean
///                  something else; so is one under rmm's 256-byte granularity, which rmm
///                  would build and then fail every allocation in.
/// @param out_info  Filled with what actually happened. Required.
/// @return 0 unless out_info is NULL — NOT non-zero on UNAVAILABLE, which still
///         leaves a runnable default resource. Whether that is fatal is the
///         caller's call, and for anything being timed it is: a time taken with a
///         pool and one taken without differ by more than noise.
int peacock_install_rmm_pool(uint64_t bytes, PeacockRmmPoolInfo* out_info);

// ---------------------------------------------------------------------------
// The pinned host file cache
//
// Whole parquet files kept in cudaHostAlloc'd memory, so a scan's copy to the device is a DMA
// from pinned pages. Process-wide, like the rmm pool: every executor in the process shares it.
// On by default on a discrete device; off on an integrated one and with no device.
// ---------------------------------------------------------------------------

enum {
  PEACOCK_PINNED_CACHE_ON = 0,
  /// pinned_host_cache_bytes is 0.
  PEACOCK_PINNED_CACHE_OFF = 1,
  /// The device reads pageable memory itself (pageableMemoryAccess), so nothing is pinned.
  PEACOCK_PINNED_CACHE_INTEGRATED = 2,
  /// No CUDA device, or the query for one failed.
  PEACOCK_PINNED_CACHE_NO_DEVICE = 3
};

/// Where the capacity came from. PEACOCK_PINNED_HOST_CACHE_BYTES wins over a set, a set over
/// the default.
enum {
  PEACOCK_PINNED_CACHE_FROM_DEFAULT = 0,
  PEACOCK_PINNED_CACHE_FROM_SESSION = 1,
  PEACOCK_PINNED_CACHE_FROM_ENV = 2
};

/// Asks peacock_set_pinned_host_cache_bytes for the engine's default: three quarters of the
/// smaller of host RAM and the cgroup memory limit.
#define PEACOCK_PINNED_CACHE_DEFAULT_BYTES UINT64_MAX

typedef struct PeacockPinnedCacheStats {
  int32_t state;   ///< one of PEACOCK_PINNED_CACHE_ON..._NO_DEVICE
  int32_t source;  ///< one of PEACOCK_PINNED_CACHE_FROM_*
  uint64_t capacity_bytes;
  uint64_t resident_bytes;              ///< every pinned buffer still allocated
  uint64_t files;                       ///< files resident now
  uint64_t fills, fill_bytes, fill_us;  ///< reads from disk into pinned memory, and their time
  uint64_t fallbacks;  ///< scans that read their path: the file did not fit or was refused
  uint64_t evictions, reloads;
} PeacockPinnedCacheStats;

/// Size the cache: `bytes`, or the default for PEACOCK_PINNED_CACHE_DEFAULT_BYTES. The last
/// set in the process wins, and shrinking evicts unleased files now. The session option
/// pinned_host_cache_bytes reaches the cache through here, before the first prefill or read.
/// @param out  Filled with the cache after the set. Required.
/// @return 0; non-zero when out is NULL, and -1 when PEACOCK_PINNED_HOST_CACHE_BYTES is not a
///         byte count (the reason on stderr).
int peacock_set_pinned_host_cache_bytes(uint64_t bytes, PeacockPinnedCacheStats* out);

/// The cache's state and counters. Returns as peacock_set_pinned_host_cache_bytes does.
int peacock_pinned_host_cache_stats(PeacockPinnedCacheStats* out);

enum {
  PEACOCK_PREFILL_OK = 0,
  PEACOCK_PREFILL_DOES_NOT_FIT = 1,
  PEACOCK_PREFILL_IO = 2,
  PEACOCK_PREFILL_OFF = 3,
  PEACOCK_PREFILL_BAD_ARGUMENT = -1
};

/// What one prefill read from disk, and the total it checked against the limit.
typedef struct {
  uint64_t files, bytes, us;
  uint64_t needed, limit;
} peacock_prefill_stats_t;

/// Make every named file resident in the cache, whole, from disk. A file resident and
/// unchanged costs nothing, so a repeat reads nothing (files = bytes = 0). Refuses before
/// pinning anything when the total exceeds the cache's limit (DOES_NOT_FIT, with needed and
/// limit set). The executor only carries the error: on PEACOCK_PREFILL_IO, out->files is the
/// index into paths of the file that failed and peacock_last_error(executor) reads
/// "<path>: <strerror>". OFF when the cache is off, integrated or without a device. A NULL
/// executor or out, or NULL paths with n_paths > 0, is BAD_ARGUMENT, and so is
/// PEACOCK_PINNED_HOST_CACHE_BYTES that is not a byte count (the reason in last_error).
int peacock_pinned_cache_prefill(peacock_executor_t* executor, const char* const* paths,
                                 size_t n_paths, peacock_prefill_stats_t* out);

/// Per-node timing modes for peacock_set_node_timing.
enum {
  /// The default, and the only mode a shipping query runs in.
  PEACOCK_NODE_TIMING_OFF = 0,
  /// CUDA events around the device work and the host clock around the whole call, with
  /// no sync inside the region. Device times do not exist when a node returns — read
  /// them with peacock_executor_collect_node_regions after the root export.
  PEACOCK_NODE_TIMING_EVENTS = 1
};

/// Select the per-node timing mode (process-global; off by default).
///
/// Opt-in because the events mode is not free: it allocates an event pair per region
/// and holds it until collection.
///
/// @param mode one of PEACOCK_NODE_TIMING_*.
/// @return 0, or non-zero for a mode this build does not name, which leaves the mode
///         as it was rather than measuring nothing without saying so.
int peacock_set_node_timing(int mode);

/// Emit NVTX ranges around plan nodes and their output partitions (process-global;
/// off by default). Independent of peacock_set_node_timing: a profiling run wants
/// the node boundaries without the event pairs, whose recording is device work a
/// capture would attribute to the node.
///
/// @param on nonzero to emit. Cheap but not free when on, and nothing reads the
///        ranges unless a profiler is attached.
void peacock_set_nvtx_ranges(int on);

/// Open a named NVTX range in peacockdb's domain that spans until
/// peacock_nvtx_pop_range, and close it.
///
/// For a benchmark harness to name the case it is about to run: a node range is named
/// `<seq>.<call_index> <kind>` and seq numbering restarts per plan, so only containment
/// says which query a call belongs to.
///
/// No-ops while peacock_set_nvtx_ranges is off, and nothing in the engine calls either.
/// One level: pushing twice without popping replaces rather than nests.
/// @param name borrowed for the duration of the call; NVTX copies it.
void peacock_nvtx_push_range(const char* name);
void peacock_nvtx_pop_range(void);

/// One timed region: which call it was, and what it cost.
///
/// Separate from PeacockNodeStats because the two have different consumers. Stats come
/// back on every call and the driver needs both numbers; nothing on the execution path
/// reads any of these, so carrying them there made a shipping query pay per call.
typedef struct PeacockNodeRegion {
  /// The node whose output this call handled. execute_node and execute_scan_rowgroups
  /// name it; for slice_handle and result_from_handle it is the node that produced the
  /// handle, which is the only seq either of those is given.
  uint64_t seq;
  uint64_t partition;
  /// Calls already made against this seq in this session when this one began; 0 for the
  /// first. Per call, so the partitions of one call share it.
  uint64_t call_index;
  /// Host clock across the whole call, this partition's region.
  uint64_t host_us;
  /// Between the region's two CUDA events, read at collection.
  uint64_t device_us;
} PeacockNodeRegion;

/// Drain the regions recorded since the last call, in execution order.
///
/// Only PEACOCK_NODE_TIMING_EVENTS produces any. Call it after the root
/// peacock_result_from_handle and before peacock_executor_end_plan, which destroys the
/// events. What is returned is released, so two calls do not double-report.
///
/// @param out       array of `cap` entries; NULL with `cap` 0 asks the count alone.
/// @param cap       below the recorded count the call fails, and neither form drains.
/// @param out_count regions recorded, set in every case.
/// @return 0 on success, non-zero on failure (see peacock_last_error).
int peacock_executor_collect_node_regions(peacock_executor_t* executor, PeacockNodeRegion* out,
                                          uint64_t cap, uint64_t* out_count);

/// Load a plan for node-by-node execution. Parses + verifies once and indexes
/// nodes in post-order. Replaces any previously loaded plan on this executor.
/// @param out_node_count  Set to the number of plan nodes (post-order 0..n-1).
/// @return 0 on success, non-zero on failure (see peacock_last_error).
int peacock_executor_begin_plan(peacock_executor_t* executor,
                                const uint8_t* plan_bytes, uint64_t plan_len,
                                uint64_t* out_node_count);

// Failure policy at the six doors below. The three that execute — execute_node,
// execute_scan_rowgroups, slice_handle — end the query once work has begun: the loaded plan
// goes, and every resident handle with it, which is what makes a release on the failure path
// a no-op and keeps a driver's holds equal to its releases. Their validation arms are the
// exception — a null out-param, no plan loaded, an empty row-group list — since those refuse
// before any work and leave the session as it was. The three that read —
// peacock_result_from_handle, peacock_handle_schema and peacock_key_summary — never end a
// query: they touch nothing.

/// Execute the node at post-order `seq` with already-resident child output handles,
/// storing each output partition as a new resident handle. A failure ends the query.
///
/// Each child contributes a VECTOR of partition handles: `input_handles` is the
/// flattened concatenation grouped by child, `input_child_counts[c]` is child c's
/// partition count, `n_children` the number of children. Output handles go to
/// `out_handles[0..*out_count]` (caller buffer of `out_cap`; the partition count is
/// bounded by target_partitions). `out_stats[0..*out_count]` is a caller array
/// filled PER PARTITION (parallel to out_handles) so Rust sums the ColAccum
/// overhead per partition: cost = Σ_p ColAccum(rows_p), NOT ColAccum(Σ rows).
/// @return 0 on success, non-zero on failure.
int peacock_executor_execute_node(peacock_executor_t* executor,
                                  uint64_t seq,
                                  const uint64_t* input_handles,
                                  const uint64_t* input_child_counts,
                                  uint64_t n_children,
                                  uint64_t* out_handles, uint64_t out_cap,
                                  uint64_t* out_count,
                                  PeacockNodeStats* out_stats);

/// Execute the CudfScan at post-order `seq` reading exactly `row_groups[0..n)` rather
/// than the list the plan node carries, and store its one output as a new resident
/// handle — one call per batch for the loader. `n == 0` is refused
/// rather than read as "every group"; `out_stats` may be NULL; a failure ends the query.
///
/// Every OTHER field of the node still applies per call, and `limit` is the one that does
/// not compose: each call sets it as the reader's row cap, so B calls answer B x limit
/// rows, which is why a limit-carrying source is planned as one lane and one batch.
/// @return 0 on success, non-zero on failure (a `seq` that is not a scan, an empty list,
///         a row group the file does not have).
int peacock_executor_execute_scan_rowgroups(peacock_executor_t* executor, uint64_t seq,
                                            const uint32_t* row_groups, uint64_t n,
                                            uint64_t* out_handle, PeacockNodeStats* out_stats);

/// Copy rows [offset, offset+length) of `handle` into a new resident handle, CONSUMING
/// `handle` as every operation on a resident table does. Range semantics as
/// peacock_result_from_handle. Serves a mid-plan limit, whose kept rows feed further
/// GPU work and so must stay a handle rather than become a result. A failure ends the
/// query.
/// @return 0 on success, non-zero on failure.
int peacock_executor_slice_handle(peacock_executor_t* executor, uint64_t handle, uint64_t offset,
                                  uint64_t length, uint64_t* out_handle);

/// Build the join session for the `CudfJoin` at post-order `seq` over `build` (0 = no build
/// batch for this lane), CONSUMING that handle, and write the join id to *out_join. A
/// `CudfJoin` is a plan leaf: it never goes through peacock_executor_execute_node, which
/// refuses it by name. The session holds the build table, the cuDF join object and the
/// build-matched column until peacock_join_release or peacock_executor_end_plan. Any lane
/// may probe it (#140). A failure ends the query.
/// @return 0 on success, non-zero on failure.
int peacock_join_build(peacock_executor_t* executor, uint64_t seq, uint64_t build,
                       uint64_t* out_join, PeacockNodeStats* out_stats);

/// One probe batch against a live session, CONSUMING `probe`: exactly one output handle,
/// possibly of zero rows, or *out_handle == 0 for LeftSemi, LeftAnti and LeftMark, which
/// answer only at finish. An unknown join id and a probe after finish leave the session
/// standing; anything else ends the query, as execute_node does.
/// @return 0 on success, non-zero on failure.
int peacock_join_probe(peacock_executor_t* executor, uint64_t join, uint64_t probe,
                       uint64_t* out_handle, PeacockNodeStats* out_stats);

/// Called once, after the last probe: one handle for the types that finish (Left, Full,
/// LeftSemi, LeftAnti, LeftMark), *out_handle == 0 for the rest. Failure policy as
/// peacock_join_probe.
/// @return 0 on success, non-zero on failure.
int peacock_join_finish(peacock_executor_t* executor, uint64_t join, uint64_t* out_handle,
                        PeacockNodeStats* out_stats);

/// Release a join session (idempotent, as peacock_handle_release is).
void peacock_join_release(peacock_executor_t* executor, uint64_t join);

/// Materialize rows [offset, offset+length) of a resident handle to an Arrow IPC stream
/// (called once per handle, at root). `length == UINT64_MAX` means to the end. An offset at
/// or past the end, and any other range naming no rows of a non-empty table, is an empty
/// result → *out_ipc_len==0 and nothing to free; a range running past the end clamps to it,
/// because a limit's fetch legitimately overruns the batch it straddles. An EMPTY table
/// still exports its schema, as whole-table callers have always received.
/// `decimal_precisions[i]` is column i's declared precision, 0 for none (undeclared exports
/// at 38); `n_columns` is the table's column count, or 0 to declare nothing; a precision on a
/// non-decimal fails. Caller frees *out_ipc with peacock_result_free(). Does NOT release the
/// handle, and a failure leaves the session standing. @return 0 on success, non-zero on failure.
int peacock_result_from_handle(peacock_executor_t* executor, uint64_t handle, uint64_t offset,
                               uint64_t length, const int32_t* decimal_precisions,
                               uint64_t n_columns, uint8_t** out_ipc, uint64_t* out_ipc_len);

/// The schema alone, as an Arrow IPC stream carrying the schema message and no batch:
/// for reading what the device holds at a handle without moving rows. Undeclared, so a
/// decimal reads as decimal128(38, s). Freed with peacock_result_free(); does NOT
/// release the handle, and a failure leaves the session standing.
/// @return 0 on success, non-zero on failure.
int peacock_handle_schema(peacock_executor_t* executor, uint64_t handle, uint8_t** out_ipc,
                          uint64_t* out_len);

/// What peacock_key_summary answers about one column of a resident table. A value is
/// `value_bytes` wide, low word first: 8 for every type but DECIMAL128, whose 16 hold its
/// unscaled value. An 8-byte value is the column's own sign- or zero-extended to 64 bits, so a
/// UINT64 above INT64_MAX is its bits, and the caller reads it by the type it declared.
typedef struct PeacockKeySummary {
  uint64_t rows;
  uint64_t null_count;
  uint64_t distinct_count;  ///< distinct values over the non-NULL rows
  uint32_t has_range;       ///< 0 when no row is non-NULL: min and max are then 0
  uint32_t value_bytes;
  uint64_t min[2];
  uint64_t max[2];
  uint64_t values_written;  ///< distinct_count where it is at most the cap, else 0
} PeacockKeySummary;

/// What column `column` of `handle` holds: the range, the NULL count, the distinct count and,
/// at `values_cap` or fewer, the distinct non-NULL values in no order. `out_values` holds
/// `2 * values_cap` words, each value `value_bytes` wide; it may be NULL with `values_cap` 0.
/// The answer comes to the host in one copy. A column that is not an integer, a timestamp or
/// DECIMAL128, a column past the table's width and an unknown handle are refused. A failure
/// sets the last error and leaves the session standing. The handle stays resident. Under node
/// timing the call is a region of the node that produced the handle.
/// @return 0 on success, non-zero on failure.
int peacock_key_summary(peacock_executor_t* executor, uint64_t handle, uint64_t column,
                        uint64_t values_cap, uint64_t* out_values, PeacockKeySummary* out);

/// Release a resident intermediate handle (idempotent).
void peacock_handle_release(peacock_executor_t* executor, uint64_t handle);

/// A second handle over `handle`'s table, written to *out_handle, for a batch two consumers
/// read: it shares the table's columns, so the call allocates nothing on the device, and
/// each handle is consumed or released on its own. Does NOT consume `handle`. Under node
/// timing the new handle is charged to the node that produced the original. An unknown
/// handle ends the query, as slice_handle does.
/// @return 0 on success, non-zero on failure.
int peacock_handle_duplicate(peacock_executor_t* executor, uint64_t handle, uint64_t* out_handle);

/// Drop the loaded plan and all remaining resident handles.
void peacock_executor_end_plan(peacock_executor_t* executor);

// ---------------------------------------------------------------------------
// Conformance hook (stateless; no executor needed). Computes the GPU
// Spark-murmur3 partition ids for `key_cols` of the Arrow table described by the
// C-Data Interface (`schema`/`array` are `ArrowSchema*`/`ArrowArray*`; a struct
// array = the table), so the live conformance test can assert the REAL GPU path
// == the REAL production CPU lane rule over the SAME bytes — the rule rather than a second
// copy of it, which was #201, and the rule rather than comet's raw output, which departs from
// it on three key types (peacock/partitioning.hpp). Writes up to `out_cap` ids
// into `out_pids` and sets `*out_n`.
/// @return 0 on success; non-zero on failure. There is no executor to hold the message, so
/// peacock_last_error(NULL) returns ""; the reason is printed to stderr.
int peacock_spark_partition_ids(const void* schema, const void* array,
                                const uint32_t* key_cols, uint64_t num_keys,
                                uint32_t num_partitions, uint32_t seed,
                                int32_t* out_pids, uint64_t out_cap, uint64_t* out_n);

// ---------------------------------------------------------------------------
// Test-only: adopt the Arrow C-Data struct array (`schema`/`array` as above; a
// struct array = one table) into the live session and return its handle, so a
// test can hand an executor a batch it wrote rather than one a scan read. Needs
// peacock_executor_begin_plan first: the handle registry is the session's. No
// recipe names this symbol and no production path calls it.
/// @return 0 on success; non-zero with the message in peacock_last_error.
int peacock_handle_from_arrow(peacock_executor_t* executor, const void* schema, const void* array,
                              uint64_t* out_handle);

#ifdef __cplusplus
} // extern "C"
#endif
