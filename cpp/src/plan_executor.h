#pragma once

#include <cudf/column/column_view.hpp>
#include <cudf/table/table.hpp>
#include <cudf/table/table_view.hpp>
#include <cudf/utilities/span.hpp>

#include <cstdint>
#include <functional>
#include <memory>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace peacock {

/// A handle's table: one view per column, each kept alive by its own owner.
///
/// Two handles may view one column, so a scatter's partitions are row slices of one
/// partitioned table and copy nothing. A column is freed when the last handle viewing it
/// goes, and a slice pins its parent column rather than the whole table. Consumers read
/// `view()`; one that needs an owning column copies at that site and says why.
///
/// Never zero columns: a `table_view` of none reads as 0 rows whatever it held, which is
/// why the plan carries an explicit placeholder column instead. Every constructor refuses it.
struct TableResult {
  std::vector<std::shared_ptr<cudf::column const>> owners;  // owners[i] keeps columns[i]'s
                                                            // buffers alive; two entries may
                                                            // share one column
  std::vector<cudf::column_view> columns;  // a whole column of *owners[i], or a row slice
  std::vector<std::string> column_names;   // same length as columns

  cudf::table_view view() const { return cudf::table_view{columns}; }
  cudf::size_type num_rows() const { return columns.empty() ? 0 : columns.front().size(); }
  cudf::size_type num_columns() const { return static_cast<cudf::size_type>(columns.size()); }

  static TableResult owning(std::unique_ptr<cudf::table> table, std::vector<std::string> names);
  TableResult slice(cudf::size_type begin, cudf::size_type end) const;      // shares owners
  TableResult select(std::vector<cudf::size_type> const& ordinals) const;   // shares owners
  TableResult with(std::unique_ptr<cudf::column> column, std::string name) const;  // appends
  /// `owning`'s check over parts: for a table assembled from columns other handles own (a
  /// project's shared columns, a join's two sides). Refuses parts of different lengths, and
  /// no columns: every reader indexes owners, columns and names by one ordinal (#164).
  static TableResult of(std::vector<std::shared_ptr<cudf::column const>> owners,
                        std::vector<cudf::column_view> columns,
                        std::vector<std::string> column_names);

 private:
  // Only the constructors above make an empty one to fill, so no site builds around them.
  TableResult() = default;
};

/// Per-node actual costs returned across the FFI. The byte formula lives ONLY in
/// Rust (no CPU/GPU drift): Rust applies the schema+row-derived `ColAccum` overhead
/// and adds `varlen_content_bytes`, the one data-dependent term that only C++ can
/// measure on the resident table.
struct NodeStats {
  uint64_t rows = 0;
  /// Σ over var-length (string) output columns of content bytes
  /// (offsets[n]-offsets[0]); additive across columns, so one total suffices.
  uint64_t varlen_content_bytes = 0;
};

/// How per-node regions are measured. Off by default: measuring is not free.
enum class NodeTiming : int {
  Off = 0,
  /// CUDA events around the device work and the host clock around the whole call, with
  /// no sync inside the region. Device times are not known at region close and are read
  /// afterwards by `collect_node_regions`.
  Events = 1,
};

/// Set the timing mode (process-global; `Off` by default).
///
/// Opt-in because `Events`, though cheap, still allocates an event pair per region and
/// holds it until collection.
///
/// Neither mode removes every sync: `varlen_content_bytes` reads an offset back, so
/// a node with STRING outputs synchronizes regardless.
void set_node_timing(NodeTiming mode);

/// The current timing mode (see `set_node_timing`).
NodeTiming node_timing();

/// True unless the mode is `Off`.
bool node_timing_enabled();

/// Emit NVTX ranges around plan nodes and their output partitions
/// (process-global; off by default).
///
/// A separate switch from `set_node_timing` on purpose. The two answer different
/// questions — ranges say where a node's work is on a timeline, the modes say how long
/// it took — and a profiled run wants the first without the second: recording an event
/// pair is device work, and a capture would show it inside the node.
///
/// Ranges go in our own NVTX domain, so a capture keeps them apart from the ones
/// libcudf pushes from inside the calls they enclose.
void set_nvtx_ranges(bool on);

/// Whether ranges are being emitted (see `set_nvtx_ranges`).
bool nvtx_ranges();

/// Open a named range in peacockdb's NVTX domain that outlives the call, and close it.
///
/// For a benchmark harness naming the case it is about to run, so a capture holding
/// several cases can say which query each node range belongs to — seq numbering restarts
/// with every plan, so the names alone cannot. No-ops while ranges are off.
///
/// One level: a second push without a pop replaces the first rather than nesting under
/// it. Nothing in the engine calls either.
void push_harness_range(const char* name);
void pop_harness_range();

/// One timed region: which call it was, and what it cost.
///
/// Separate from `NodeStats` because the two have different consumers. The driver reads
/// stats on every call and needs two numbers; nothing on the execution path reads any of
/// these. Carrying them in the returned struct made a shipping query pay for them on
/// every output partition of every call.
struct NodeRegion {
  /// The node whose output this call handled. `execute_node` and
  /// `execute_scan_rowgroups` name it; for `slice_handle` and the export it is the node
  /// that produced the handle, which is the only seq either of those can be given.
  uint64_t seq = 0;
  uint64_t partition = 0;
  /// Calls already made against this seq when this one began; 0 for the first. Per call,
  /// so the partitions of one call share it.
  uint64_t call_index = 0;
  /// `steady_clock` across the whole call, this partition's region.
  uint64_t host_us = 0;
  /// Between the region's two CUDA events, read at collection.
  uint64_t device_us = 0;
};

/// What `NodeSession::key_summary` answers, laid out as `PeacockKeySummary` (which
/// gpu_executor.cpp asserts field by field).
struct KeySummary {
  uint64_t rows = 0;
  uint64_t null_count = 0;
  uint64_t distinct_count = 0;
  uint32_t has_range = 0;
  uint32_t value_bytes = 0;
  uint64_t min[2] = {0, 0};
  uint64_t max[2] = {0, 0};
  uint64_t values_written = 0;
};

/// The summary of `column`: cudf::distinct_count without NULLs, then cudf::minmax above `cap`
/// or cudf::distinct at `cap` or fewer, the answer copied to the host once. The values go to
/// `out_values` (`cap` values of two words each). The column is one `refuse_unread_key` passes.
KeySummary summarize_key(cudf::column_view const& column, uint64_t cap, uint64_t* out_values);

/// Throws, naming the type, for a column other than an integer, a timestamp or DECIMAL128.
void refuse_unread_key(cudf::column_view const& column);

/// Σ var-length content bytes over a table's columns (see `NodeStats`).
uint64_t varlen_content_bytes(const cudf::table_view& table);

/// The half-open row range `[offset, offset+length)` names in a table of `num_rows`,
/// with `length == UINT64_MAX` meaning to the end.
///
/// An offset at or past the end gives an empty range, and a range running past the end
/// clamps to it — neither throws, because the caller is a limit interval whose fetch
/// legitimately overruns the batch it straddles.
std::pair<cudf::size_type, cudf::size_type> clamp_row_range(uint64_t offset, uint64_t length,
                                                            cudf::size_type num_rows);

/// The two refusals a join call recovers from: an unknown join id, and a probe or a finish
/// after the finish. Its own type rather than `std::invalid_argument`, which cuDF throws from
/// inside a probe — mismatched key types are a `cudf::data_type_error`, and that derives from
/// `std::invalid_argument` — so sharing one would let a failure mid-work, with the lane's
/// batch already consumed, read as a refusal that started nothing. Everything else ends the
/// query, as `execute_node` does.
struct JoinRefusal : std::runtime_error {
  using std::runtime_error::runtime_error;
};

/// Node-by-node execution session: parses a plan once and drives ONE node at a
/// time given already-resident child inputs, keeping intermediates resident in a
/// handle registry. The only way a plan is executed.
///
/// Nodes are addressed by canonical POST-ORDER sequence (children left-to-right,
/// then the node) — the SAME order the Rust walk uses, so the caller's child
/// handles align with each node's inputs.
class NodeSession {
 public:
  /// Parse + verify the plan and index its nodes in post-order.
  NodeSession(const uint8_t* plan_bytes, uint64_t plan_len);
  ~NodeSession();
  NodeSession(const NodeSession&) = delete;
  NodeSession& operator=(const NodeSession&) = delete;

  /// Number of plan nodes (post-order positions 0..count-1).
  size_t node_count() const;

  /// Execute the node at post-order `seq`. Each child contributes a VECTOR of
  /// partition handles: `input_handles` is the flattened concatenation grouped by
  /// child, `input_child_counts[c]` = child c's partition count. Output handles go
  /// to `out_handles[0..*out_count]` (caller buffer of `out_cap`) and
  /// `out_stats[0..*out_count]` is filled PER PARTITION, so Rust can sum the
  /// ColAccum overhead per partition: Σ_p ColAccum(rows_p), NOT ColAccum(Σ rows).
  /// Input handles are CONSUMED.
  void execute_node(uint64_t seq, const uint64_t* input_handles, const uint64_t* input_child_counts,
                    size_t n_children, uint64_t* out_handles, size_t out_cap, size_t* out_count,
                    NodeStats* out_stats);

  /// Execute the `CudfScan` at post-order `seq` reading exactly `row_groups` rather
  /// than the list the node carries, and register its one output table. Throws naming
  /// the kind when `seq` is any other node — this entry point has no generic arm to
  /// fall back to. `out_stats` may be null.
  uint64_t execute_scan_rowgroups(uint64_t seq, cudf::host_span<const uint32_t> row_groups,
                                  NodeStats* out_stats);

  /// Rows `[offset, offset+length)` of `handle` copied into a new owning handle
  /// (`clamp_row_range` for the edges). The input handle is CONSUMED, as every
  /// operation on a resident table is.
  uint64_t slice_handle(uint64_t handle, uint64_t offset, uint64_t length);
  /// Build the session for the `CudfJoin` at post-order `seq` over `build` (0 = no build
  /// batch), CONSUMING it, and return the join id every later call names. A join lives
  /// until `join_release` or the end of the plan, and any lane may probe it (#140).
  uint64_t join_build(uint64_t seq, uint64_t build, NodeStats* out_stats);

  /// One probe batch, CONSUMED: exactly one output handle, possibly of zero rows, or 0 for
  /// the types that answer only at finish (LeftSemi, LeftAnti, LeftMark).
  uint64_t join_probe(uint64_t join, uint64_t probe, NodeStats* out_stats);

  /// Called once, after the last probe: one handle for the types that finish (Left, Full,
  /// LeftSemi, LeftAnti, LeftMark), 0 for the rest. A probe after it is refused.
  uint64_t join_finish(uint64_t join, NodeStats* out_stats);

  /// Release a join session (idempotent, as handle release is).
  void join_release(uint64_t join);

  /// Drain every region recorded since the last call, in execution order. Empty
  /// unless the mode was `NodeTiming::Events`.
  ///
  /// Separate from `execute_node` because the device half of the answer does not exist
  /// when a node returns, and from session destruction because that destroys the events.
  /// Call it after the root export. Collected regions are released, so a second call
  /// does not double-report.
  ///
  /// Throws on any CUDA error, having destroyed every event first: a region reported
  /// with a zero it did not measure is worse than a run that fails.
  std::vector<NodeRegion> collect_node_regions();

  /// How many regions are waiting, without draining any.
  size_t recorded_regions() const;

  /// Run `body` — the FFI's IPC export over a borrowed table — inside a region of the
  /// node that produced `handle`, so the export is a call like every other.
  ///
  /// A callback rather than the export itself: the arrow/IPC half lives in the FFI
  /// translation unit and the region machinery lives here, and this is the seam that
  /// keeps both where they are. `body` runs exactly once whatever the mode.
  void time_export(uint64_t handle, const std::function<void()>& body);

  /// The summary of column `column` of `handle` (`summarize_key`), inside a region of the
  /// node that produced the handle, as the export's. Reads the handle and keeps it. Throws,
  /// before the region opens, for an unknown handle, a column past the table's width and a
  /// column whose type `refuse_unread_key` refuses.
  KeySummary key_summary(uint64_t handle, uint64_t column, uint64_t cap, uint64_t* out_values);

  /// Register a table the caller built and return its handle — the operator harness's
  /// upload, and nothing on the production path. Test-only by contract, not by build.
  uint64_t adopt(TableResult result);

  /// Borrow the resident table behind `handle` (for materialization at root).
  const TableResult& table_for(uint64_t handle) const;

  /// Release a resident handle (idempotent — already-consumed handles are no-ops).
  void release(uint64_t handle);

  /// A new handle over the same owners as `handle`, which is NOT consumed: no device
  /// allocation, and the columns live until the last handle viewing them goes. The new
  /// handle's producer is the original's, so an export of either is the same node's.
  uint64_t duplicate_handle(uint64_t handle);

 private:
  struct Impl;
  std::unique_ptr<Impl> impl_;
};

}  // namespace peacock
