// Raw FFI bindings to libpeacock_gpu.
//
// In rust-only mode none of these symbols are linked; callers must gate
// usage behind `#[cfg(not(feature = "rust-only"))]`.

#[cfg(not(feature = "rust-only"))]
pub mod raw {
    use std::ffi::c_char;

    #[repr(C)]
    pub struct PeacockExecutor {
        _opaque: [u8; 0],
    }

    /// Actual per-node costs (node-by-node interface). Rust applies the shared
    /// ColAccum overhead from rows+schema and adds `varlen_content_bytes`.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct PeacockNodeStats {
        pub rows: u64,
        /// Σ over var-length (string) output columns of content bytes; additive across
        /// columns, so one total suffices.
        pub varlen_content_bytes: u64,
    }

    /// What [`peacock_install_rmm_pool`] did — sizes are 0 unless `state` is
    /// [`PEACOCK_RMM_POOL_INSTALLED`], and both are the aligned-down request, which a
    /// pool reserves whole. Mirrors `PeacockRmmPoolInfo` in `cpp/include/peacock_gpu.h`.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct PeacockRmmPoolInfo {
        pub state: i32,
        /// 1 on an integrated part; reported, not an input to the size.
        pub integrated: i32,
        pub free_bytes: u64,
        pub initial_bytes: u64,
        pub maximum_bytes: u64,
    }

    /// The current device as [`peacock_device_info`] describes it. Mirrors
    /// `PeacockDeviceInfo` in `cpp/include/peacock_gpu.h`.
    #[repr(C)]
    pub struct PeacockDeviceInfo {
        /// `cudaDeviceProp::name`, NUL-terminated.
        pub name: [c_char; 256],
        /// `cudaRuntimeGetVersion`: `1000 * major + 10 * minor`.
        pub runtime: i32,
    }

    /// A pool is the current device resource.
    pub const PEACOCK_RMM_POOL_INSTALLED: i32 = 0;
    /// The pool could not be built: the default resource, NOT on purpose.
    pub const PEACOCK_RMM_POOL_UNAVAILABLE: i32 = 1;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    /// One timed region: which call it was, and what it cost. Mirrors
    /// `PeacockNodeRegion` in `cpp/include/peacock_gpu.h`.
    ///
    /// Separate from [`PeacockNodeStats`] because the two have different consumers. Stats
    /// come back on every call and the driver needs both numbers; nothing on the execution
    /// path reads any of these, so carrying them there made a shipping query pay per call.
    pub struct PeacockNodeRegion {
        /// The node whose output this call handled. `execute_node` and
        /// `execute_scan_rowgroups` name it; for `slice_handle` and
        /// [`peacock_result_from_handle`] it is the node that produced the handle.
        pub seq: u64,
        pub partition: u64,
        /// Calls already made against this seq in this session when this one began; 0 for
        /// the first. Per call, so the partitions of one call share it.
        pub call_index: u64,
        /// Host clock across the whole call, this partition's region.
        pub host_us: u64,
        /// Between the region's two CUDA events, read at collection.
        pub device_us: u64,
    }

    /// What the process's pinned host file cache is and has done. Mirrors
    /// `PeacockPinnedCacheStats` in `cpp/include/peacock_gpu.h`.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct PeacockPinnedCacheStats {
        /// One of `PEACOCK_PINNED_CACHE_ON`, `_OFF`, `_INTEGRATED`, `_NO_DEVICE`.
        pub state: i32,
        /// One of `PEACOCK_PINNED_CACHE_FROM_DEFAULT`, `_SESSION`, `_ENV`.
        pub source: i32,
        pub capacity_bytes: u64,
        pub resident_bytes: u64,
        pub files: u64,
        pub fills: u64,
        pub fill_bytes: u64,
        pub fill_us: u64,
        pub fallbacks: u64,
        pub evictions: u64,
        pub reloads: u64,
    }

    pub const PEACOCK_PINNED_CACHE_ON: i32 = 0;
    pub const PEACOCK_PINNED_CACHE_OFF: i32 = 1;
    pub const PEACOCK_PINNED_CACHE_INTEGRATED: i32 = 2;
    pub const PEACOCK_PINNED_CACHE_NO_DEVICE: i32 = 3;
    pub const PEACOCK_PINNED_CACHE_FROM_DEFAULT: i32 = 0;
    pub const PEACOCK_PINNED_CACHE_FROM_SESSION: i32 = 1;
    pub const PEACOCK_PINNED_CACHE_FROM_ENV: i32 = 2;
    /// Asks [`peacock_set_pinned_host_cache_bytes`] for the engine's default capacity.
    pub const PEACOCK_PINNED_CACHE_DEFAULT_BYTES: u64 = u64::MAX;

    /// What one [`peacock_pinned_cache_prefill`] read, and the total it checked against
    /// the limit. Mirrors `peacock_prefill_stats_t` in `cpp/include/peacock_gpu.h`.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct PeacockPrefillStats {
        /// Files read from disk; on `PEACOCK_PREFILL_IO`, the index of the failed path.
        pub files: u64,
        pub bytes: u64,
        pub us: u64,
        pub needed: u64,
        pub limit: u64,
    }

    pub const PEACOCK_PREFILL_OK: i32 = 0;
    pub const PEACOCK_PREFILL_DOES_NOT_FIT: i32 = 1;
    pub const PEACOCK_PREFILL_IO: i32 = 2;
    pub const PEACOCK_PREFILL_OFF: i32 = 3;
    pub const PEACOCK_PREFILL_BAD_ARGUMENT: i32 = -1;

    /// What [`peacock_key_summary`] answers about one column. Mirrors `PeacockKeySummary` in
    /// `cpp/include/peacock_gpu.h`: a value is `value_bytes` wide, low word first, 8 for every
    /// type but `DECIMAL128`, whose 16 hold its unscaled value.
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    pub struct PeacockKeySummary {
        pub rows: u64,
        pub null_count: u64,
        /// Distinct values over the non-NULL rows.
        pub distinct_count: u64,
        /// 0 when no row is non-NULL.
        pub has_range: u32,
        pub value_bytes: u32,
        pub min: [u64; 2],
        pub max: [u64; 2],
        /// `distinct_count` where it is at most the cap, else 0.
        pub values_written: u64,
    }

    /// The default, and the only mode a shipping query runs in.
    pub const PEACOCK_NODE_TIMING_OFF: i32 = 0;
    /// CUDA events around the device work and the host clock around the whole call, with
    /// no sync inside the region. Device times are read afterwards with
    /// [`peacock_executor_collect_node_regions`].
    pub const PEACOCK_NODE_TIMING_EVENTS: i32 = 1;

    #[link(name = "peacock_gpu")]
    unsafe extern "C" {
        pub fn peacock_gpu_version() -> *const c_char;

        /// Describe the current device: 0, or non-zero for a null `out_info` or no device.
        pub fn peacock_device_info(out_info: *mut PeacockDeviceInfo) -> i32;

        pub fn peacock_executor_create(
            gpu_memory_limit: u64,
            out_executor: *mut *mut PeacockExecutor,
        ) -> i32;

        pub fn peacock_executor_destroy(executor: *mut PeacockExecutor);

        pub fn peacock_result_free(result_bytes: *mut u8);
        pub fn peacock_last_error(executor: *mut PeacockExecutor) -> *const c_char;

        /// Install rmm's pooled device resource for the current device (process-global,
        /// idempotent, NOT installed by default). Must be called before any GPU work.
        ///
        /// Without it every cuDF intermediate the engine allocates is a
        /// `cudaMalloc`/`cudaFree` round trip. The C++ gtest binaries install the same
        /// pool from their `main()`; this exists so a Rust caller — which cannot include
        /// the C++ header they install it from — measures the engine under the same
        /// allocator rather than producing numbers that get compared with theirs anyway.
        ///
        /// `bytes` is the pool to reserve, chosen by the caller from what it measured,
        /// unless `PEACOCK_RMM_POOL_BYTES` overrides it. A request this host cannot meet
        /// is [`PEACOCK_RMM_POOL_UNAVAILABLE`] and never a smaller pool, since a pool of
        /// another size changes what every number taken over it means; so is a request
        /// under rmm's 256-byte granularity, which rmm would build and then fail into.
        ///
        /// Returns 0 unless `out_info` is null; NOT non-zero on
        /// [`PEACOCK_RMM_POOL_UNAVAILABLE`], which still leaves a runnable default
        /// resource. The caller decides whether that is fatal, and for anything being
        /// timed it is.
        pub fn peacock_install_rmm_pool(bytes: u64, out_info: *mut PeacockRmmPoolInfo) -> i32;

        /// Size the process's pinned host file cache: `bytes`, or the engine's default for
        /// [`PEACOCK_PINNED_CACHE_DEFAULT_BYTES`]. Process-wide, so the last set wins;
        /// shrinking evicts unleased files at once. `PEACOCK_PINNED_HOST_CACHE_BYTES` wins
        /// over every set. Fills `out` with the cache after the set. Returns 0; non-zero for
        /// a null `out`, and -1 when that variable is not a byte count (said on stderr).
        pub fn peacock_set_pinned_host_cache_bytes(
            bytes: u64,
            out: *mut PeacockPinnedCacheStats,
        ) -> i32;

        /// The cache's state and counters, with the same returns as the set.
        pub fn peacock_pinned_host_cache_stats(out: *mut PeacockPinnedCacheStats) -> i32;

        /// Make every named file resident in the process's cache, whole, from disk. A file
        /// resident and unchanged costs nothing, so a repeat reads nothing. Refuses before
        /// pinning anything when the total exceeds the limit (`PEACOCK_PREFILL_DOES_NOT_FIT`,
        /// `needed` and `limit` set). The executor only carries the error text: on
        /// `PEACOCK_PREFILL_IO`, `out.files` indexes the failed path and
        /// [`peacock_last_error`] reads `<path>: <reason>`. A null executor or `out`, or null
        /// `paths` with `n_paths > 0`, is `PEACOCK_PREFILL_BAD_ARGUMENT`.
        pub fn peacock_pinned_cache_prefill(
            executor: *mut PeacockExecutor,
            paths: *const *const c_char,
            n_paths: usize,
            out: *mut PeacockPrefillStats,
        ) -> i32;

        /// Select the per-node timing mode (process-global; [`PEACOCK_NODE_TIMING_OFF`]
        /// by default). Opt-in because the events mode is not free: it allocates a CUDA
        /// event pair per region and holds it until collection.
        ///
        /// Returns 0, or non-zero for a mode this build does not name, which leaves the
        /// mode as it was rather than measuring nothing without saying so.
        pub fn peacock_set_node_timing(mode: i32) -> i32;

        /// Emit NVTX ranges around plan nodes and their output partitions
        /// (process-global; off by default). A separate switch from
        /// [`peacock_set_node_timing`]: a profiling run wants the node boundaries
        /// without the event pairs, whose recording is device work a capture would
        /// show inside the node. Nonzero to emit.
        pub fn peacock_set_nvtx_ranges(on: i32);

        /// Open a named NVTX range in peacockdb's domain that spans until
        /// [`peacock_nvtx_pop_range`], and close it.
        ///
        /// For a benchmark harness naming the case it is about to run: a node range
        /// is `<seq>.<call_index> <kind>` and seq numbering restarts with every plan,
        /// so a capture of several queries cannot say from the names alone which one
        /// a call belongs to. A range around the case answers it by containment.
        ///
        /// No-ops while ranges are off, and nothing in the engine calls either.
        /// `name` is borrowed for the call; NVTX copies it.
        pub fn peacock_nvtx_push_range(name: *const c_char);

        /// Close the range [`peacock_nvtx_push_range`] opened. Idempotent.
        pub fn peacock_nvtx_pop_range();

        /// Drain the regions recorded since the last call, in execution order. Only
        /// [`PEACOCK_NODE_TIMING_EVENTS`] produces any. Call it after the root
        /// [`peacock_result_from_handle`] and before [`peacock_executor_end_plan`],
        /// which destroys the events.
        ///
        /// `out_count` is the number recorded, set in every case. A null `out` with
        /// `cap` 0 asks that count alone, and a `cap` below it fails; neither form
        /// drains, so a caller can ask, allocate and then take them.
        pub fn peacock_executor_collect_node_regions(
            executor: *mut PeacockExecutor,
            out: *mut PeacockNodeRegion,
            cap: u64,
            out_count: *mut u64,
        ) -> i32;

        // --- node-by-node execution (unified node-executor interface) ---
        pub fn peacock_executor_begin_plan(
            executor: *mut PeacockExecutor,
            plan_bytes: *const u8,
            plan_len: u64,
            out_node_count: *mut u64,
        ) -> i32;

        pub fn peacock_executor_execute_node(
            executor: *mut PeacockExecutor,
            seq: u64,
            input_handles: *const u64,
            input_child_counts: *const u64,
            n_children: u64,
            out_handles: *mut u64,
            out_cap: u64,
            out_count: *mut u64,
            out_stats: *mut PeacockNodeStats,
        ) -> i32;

        /// Execute the `CudfScan` at post-order `seq` reading exactly
        /// `row_groups[0..n)` rather than the list the node carries, storing its one
        /// output as a new resident handle — the loader's one call
        /// per batch. `n == 0` is refused rather than read as "every group", and a
        /// `seq` naming any other kind of node fails saying which.
        pub fn peacock_executor_execute_scan_rowgroups(
            executor: *mut PeacockExecutor,
            seq: u64,
            row_groups: *const u32,
            n: u64,
            out_handle: *mut u64,
            out_stats: *mut PeacockNodeStats,
        ) -> i32;

        /// Copy rows `[offset, offset+length)` of `handle` into a new resident handle,
        /// CONSUMING `handle`: C++ erases it, so the caller must not release it
        /// afterwards. Ranges clamp as on [`peacock_result_from_handle`]. Serves a
        /// mid-plan limit, whose kept rows feed further GPU work and so must stay
        /// resident rather than become a result.
        pub fn peacock_executor_slice_handle(
            executor: *mut PeacockExecutor,
            handle: u64,
            offset: u64,
            length: u64,
            out_handle: *mut u64,
        ) -> i32;

        /// Build join `seq`'s session over `build` (0 = no build batch for this lane),
        /// CONSUMING that handle, and write the join id to `out_join`. A `CudfJoin` is a
        /// plan leaf: `peacock_executor_execute_node` refuses it by name. The session
        /// lives until [`peacock_join_release`] or `peacock_executor_end_plan`, and any
        /// lane may probe it. A failure ends the query.
        pub fn peacock_join_build(
            executor: *mut PeacockExecutor,
            seq: u64,
            build: u64,
            out_join: *mut u64,
            out_stats: *mut PeacockNodeStats,
        ) -> i32;

        /// One probe batch, CONSUMED: exactly one output handle, possibly of zero rows,
        /// or `*out_handle == 0` for the types that answer only at finish (LeftSemi,
        /// LeftAnti, LeftMark). An unknown join id and a probe after finish leave the
        /// session standing; anything else ends the query.
        pub fn peacock_join_probe(
            executor: *mut PeacockExecutor,
            join: u64,
            probe: u64,
            out_handle: *mut u64,
            out_stats: *mut PeacockNodeStats,
        ) -> i32;

        /// Called once, after the last probe: one handle for the types that finish (Left,
        /// Full, LeftSemi, LeftAnti, LeftMark), `*out_handle == 0` for the rest.
        pub fn peacock_join_finish(
            executor: *mut PeacockExecutor,
            join: u64,
            out_handle: *mut u64,
            out_stats: *mut PeacockNodeStats,
        ) -> i32;

        /// Release a join session (idempotent, as [`peacock_handle_release`] is).
        pub fn peacock_join_release(executor: *mut PeacockExecutor, join: u64);

        /// Materialize rows `[offset, offset+length)` of a resident handle as an Arrow
        /// IPC stream; `length == u64::MAX` means to the end, which is what a caller
        /// wanting the whole table passes. A range naming no rows of a non-empty table
        /// exports nothing (`*out_ipc_len == 0`, nothing to free) and one running past
        /// the end clamps, because a limit's fetch legitimately overruns the batch it
        /// straddles. `decimal_precisions[i]` is the declared precision of column i, 0
        /// for none; scale is the column's. Null with `n_columns == 0` declares nothing,
        /// otherwise `n_columns` must be the table's column count. Does NOT release the
        /// handle.
        pub fn peacock_result_from_handle(
            executor: *mut PeacockExecutor,
            handle: u64,
            offset: u64,
            length: u64,
            decimal_precisions: *const i32,
            n_columns: u64,
            out_ipc: *mut *mut u8,
            out_ipc_len: *mut u64,
        ) -> i32;

        /// The schema alone, as an Arrow IPC stream carrying the schema message and no
        /// batch: what the device holds at a handle, without moving rows. Freed with
        /// [`peacock_result_free`]; does NOT release the handle. The harness's schema
        /// read (`test_support::device_schema`) is its caller.
        pub fn peacock_handle_schema(
            executor: *mut PeacockExecutor,
            handle: u64,
            out_ipc: *mut *mut u8,
            out_len: *mut u64,
        ) -> i32;

        /// The range, NULL count and distinct count of column `column` of `handle`, and its
        /// distinct non-NULL values, in no order, where there are `values_cap` or fewer.
        /// `out_values` has room for `2 * values_cap` words, the values one after another at
        /// `value_bytes` each. A refusal or a cuDF failure sets the last error and leaves the
        /// session standing. It does not release the handle.
        pub fn peacock_key_summary(
            executor: *mut PeacockExecutor,
            handle: u64,
            column: u64,
            values_cap: u64,
            out_values: *mut u64,
            out: *mut PeacockKeySummary,
        ) -> i32;

        pub fn peacock_handle_release(executor: *mut PeacockExecutor, handle: u64);

        /// A second handle over `handle`'s table, for a batch two consumers read: the
        /// columns are shared, nothing is allocated, `handle` is NOT consumed, and each
        /// handle is released on its own. The new one is charged to the original's
        /// producer. An unknown handle ends the query, as `slice_handle` does.
        pub fn peacock_handle_duplicate(
            executor: *mut PeacockExecutor,
            handle: u64,
            out_handle: *mut u64,
        ) -> i32;

        pub fn peacock_executor_end_plan(executor: *mut PeacockExecutor);

        // Conformance hook (stateless): GPU Spark-murmur3 partition ids for the
        // key columns of an Arrow C-Data struct array. `schema`/`array` are pointers
        // to arrow's FFI_ArrowSchema/FFI_ArrowArray (ABI-compatible with cuDF's
        // ArrowSchema/ArrowArray). Used by the live GPU↔CPU conformance test.
        pub fn peacock_spark_partition_ids(
            schema: *const std::ffi::c_void,
            array: *const std::ffi::c_void,
            key_cols: *const u32,
            num_keys: u64,
            num_partitions: u32,
            seed: u32,
            out_pids: *mut i32,
            out_cap: u64,
            out_n: *mut u64,
        ) -> i32;

        // Test-only: adopt an Arrow C-Data struct array (= one table) into the live
        // session and return its handle — the operator harness's upload. Needs
        // begin_plan first; no recipe names it and no production path calls it.
        pub fn peacock_handle_from_arrow(
            executor: *mut PeacockExecutor,
            schema: *const std::ffi::c_void,
            array: *const std::ffi::c_void,
            out_handle: *mut u64,
        ) -> i32;
    }
}

#[cfg(not(feature = "rust-only"))]
pub fn version() -> &'static str {
    let ptr = unsafe { raw::peacock_gpu_version() };
    let cstr = unsafe { std::ffi::CStr::from_ptr(ptr) };
    cstr.to_str().expect("version string is valid UTF-8")
}

#[cfg(feature = "rust-only")]
pub fn version() -> &'static str {
    "0.1.0-cpu"
}
