//! A variant's goldens beside the written ones: `<mode>-mini.<v>.<kind>.txt` against
//! `<mode>-mini.<kind>.txt`, a variant being an optimizer knob set the corpus runs (`opt`, and
//! later ones such as `order-on`).

#[cfg(test)]
mod tests;

/// The variant whose files carry no variant in their name: the plan as written.
pub(crate) const WRITTEN: &str = "written";

/// A corpus golden's name read back: `tp1-single-mini.opt.cost.txt` is mode `tp1-single`,
/// variant `opt`, kind `cost`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct GoldenName<'a> {
    pub(crate) mode: &'a str,
    pub(crate) variant: &'a str,
    pub(crate) kind: &'a str,
}

/// `None` for a file that is no per-mode corpus golden (`mini.result.txt`, a `duckdb_cost`).
pub(crate) fn golden_name(file: &str) -> Option<GoldenName<'_>> {
    let (stem, kind) = file.strip_suffix(".txt")?.rsplit_once('.')?;
    let (mode, tail) = stem.split_once("-mini")?;
    let variant = match tail {
        "" => WRITTEN,
        tail => tail.strip_prefix('.')?,
    };
    (!mode.is_empty() && !variant.is_empty() && !variant.contains('.')).then_some(GoldenName {
        mode,
        variant,
        kind,
    })
}
