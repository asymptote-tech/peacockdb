//! The planner's tests at the component's own boundary: what it plans, what it refuses,
//! what it believes about NULLs, and the goldens every mode's plans are held to.
//!
//! `translator` and `memory_estimation` keep their own `tests` modules; these are the
//! cases that drive the planner through `plan` and the knobs, rather than a subcomponent
//! directly — but for the remap's, which hold it to the translator's second pass.

mod distinct_from_keys;
mod empty_scan;
mod join_capability;
mod join_projection_names;
mod join_refusals;
mod join_sort_barrier;
mod logical_nullability;
mod missing_null_count;
mod not_in;
mod null_key_filters;
mod optimized;
mod plan_goldens;
mod recipe_patterns;
mod remap;
mod rewire;
