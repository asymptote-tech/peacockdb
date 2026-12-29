//! The committed statistics a corpus cell plans with: each dataset's exact sidecar and its
//! samples, opened once per test binary.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use crate::stats::{Samples, StatisticsCatalog};

use super::{data_dir_for, testdata_root};

/// The dataset's committed exact sidecar opened against its data, once per test binary and
/// shared by its threads.
pub(crate) fn committed_catalog(dataset: &str, sf: &str) -> &'static StatisticsCatalog {
    static CATALOGS: OnceLock<Mutex<HashMap<String, &'static StatisticsCatalog>>> = OnceLock::new();
    let name = format!("{dataset}.sf{sf}");
    let mut catalogs = CATALOGS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    catalogs.entry(name.clone()).or_insert_with(|| {
        let sidecar = testdata_root().join(format!("stats/{name}.json"));
        let catalog = StatisticsCatalog::open(&sidecar, &data_dir_for(dataset, sf))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        Box::leak(Box::new(catalog))
    })
}

/// The dataset's committed samples, once per test binary and shared by its threads.
pub(crate) fn committed_samples(dataset: &str, sf: &str) -> &'static Samples {
    static SAMPLES: OnceLock<Mutex<HashMap<String, &'static Samples>>> = OnceLock::new();
    let name = format!("{dataset}.sf{sf}");
    let mut opened = SAMPLES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    opened.entry(name.clone()).or_insert_with(|| {
        let samples = Samples::open_beside(&data_dir_for(dataset, sf))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        Box::leak(Box::new(samples))
    })
}
