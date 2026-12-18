//! A composite list, `testdata/stats/<bench>.composites`: one `table(col, col, …)` per line, the
//! columns as written, the lines sorted by table and then by the columns as a set.

use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CompositeList {
    sets: Vec<(String, Vec<String>)>,
}

/// What a line sorts by: its table, then its columns as a set.
fn key(table: &str, columns: &[String]) -> (String, Vec<String>) {
    let mut sorted = columns.to_vec();
    sorted.sort();
    (table.to_string(), sorted)
}

impl CompositeList {
    pub(crate) fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        if !text.is_empty() && !text.ends_with('\n') {
            return Err("the last line has no newline".to_string());
        }
        let mut sets: Vec<(String, Vec<String>)> = Vec::new();
        for line in text.lines() {
            let (table, columns) = line
                .strip_suffix(')')
                .and_then(|line| line.split_once('('))
                .ok_or_else(|| format!("`{line}` is not table(col, col, …)"))?;
            let columns: Vec<String> = columns.split(',').map(|c| c.trim().to_string()).collect();
            let (table, sorted) = key(table.trim(), &columns);
            let repeats = sorted.windows(2).any(|pair| pair[0] == pair[1]);
            if table.is_empty()
                || columns.len() < 2
                || repeats
                || columns.iter().any(String::is_empty)
            {
                return Err(format!(
                    "`{line}` is not a set of two or more columns of one table"
                ));
            }
            if let Some((last, last_columns)) = sets.last() {
                if key(last, last_columns) >= (table.clone(), sorted) {
                    return Err(format!("`{line}` is out of order, or repeats a set"));
                }
            }
            sets.push((table, columns));
        }
        Ok(Self { sets })
    }

    pub(crate) fn text(&self) -> String {
        self.sets
            .iter()
            .map(|(table, columns)| format!("{table}({})\n", columns.join(", ")))
            .collect()
    }

    pub(crate) fn tables(&self) -> impl Iterator<Item = &str> {
        self.sets.iter().map(|(table, _)| table.as_str())
    }

    pub(crate) fn sets_of(&self, table: &str) -> Vec<Vec<String>> {
        self.sets
            .iter()
            .filter(|(t, _)| t == table)
            .map(|(_, columns)| columns.clone())
            .collect()
    }

    /// Inserts the set where it sorts, unless a listed set has its columns; whether it did.
    pub(crate) fn insert(&mut self, table: &str, columns: &[&str]) -> bool {
        let columns: Vec<String> = columns.iter().map(|c| c.to_string()).collect();
        let wanted = key(table, &columns);
        match self.sets.binary_search_by(|(t, c)| key(t, c).cmp(&wanted)) {
            Ok(_) => false,
            Err(at) => {
                self.sets.insert(at, (table.to_string(), columns));
                true
            }
        }
    }
}
