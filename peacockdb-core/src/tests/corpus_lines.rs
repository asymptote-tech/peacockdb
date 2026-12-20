//! The corpus's lines declared in the crate's own test binary, so a test here reads a query's
//! line as the corpus binaries do: off the `CorpusDeclaration`s, never off the file's text.
//! Only this binary submits them here. A corpus binary submits its own, once each.

use crate::test_support::CorpusDeclaration;

macro_rules! corpus_query {
    ($dataset:ident, $sf:expr, $query:ident, $($cpu:ident)|+, $($gpu:ident)|+,
     $duck:ident $(($($duck_arg:tt)*))?, $cpu_oracle:ident $(($($cpu_arg:tt)*))?,
     $gpu_oracle:ident $(($($gpu_arg:tt)*))?, $validation:ident $(($($vmode:tt)*))?) => {
        inventory::submit! {
            CorpusDeclaration {
                dataset: stringify!($dataset),
                sf: stringify!($sf),
                query: stringify!($query),
                duckdb_oracle: stringify!($duck $(($($duck_arg)*))?),
                cpu_oracle: stringify!($cpu_oracle $(($($cpu_arg)*))?),
                gpu_oracle: stringify!($gpu_oracle $(($($gpu_arg)*))?),
                schema_validation: stringify!($validation),
            }
        }
    };
}

include!("../../tests/common/corpus_cases.inc");
