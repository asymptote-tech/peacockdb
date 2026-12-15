//! Per-node timing armed for the body of one device case, here and in the executor's device
//! tests.

use crate::executor::{NodeTiming, set_node_timing};

/// Timing on for the body of one case, and off again however it ends. The switch is
/// process-global and every case in this binary shares the process, so a case that panics
/// with it on would measure every case after it.
pub(crate) struct Measuring;

impl Measuring {
    pub(crate) fn on() -> Self {
        set_node_timing(NodeTiming::Events);
        Self
    }
}

impl Drop for Measuring {
    fn drop(&mut self) {
        set_node_timing(NodeTiming::Off);
    }
}
