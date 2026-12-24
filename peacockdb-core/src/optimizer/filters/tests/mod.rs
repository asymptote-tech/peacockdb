//! The filter in flight's rules on hand-built plans. The candidates and their checks, the lift,
//! the ordered test and survival are each tested alone. So are the observer's answer and facts at
//! a `BuildDone`, and crafted footers.

mod candidates;
mod crafted;
mod in_flight;
mod lift;
mod run;
mod survival;
