//! Format 3: per table its fingerprint, per flat column its NDV, how it was counted and a string's
//! mean length, and its sets; tables by file stem, columns in footer order, one line per column.

use serde_json::{Map, Value};

use super::Method;
use super::count::TableCount;

pub(crate) const FORMAT: u64 = 3;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Sidecar {
    pub(crate) method: Method,
    pub(crate) tables: Vec<(String, TableEntry)>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TableEntry {
    pub(crate) fingerprint: Fingerprint,
    pub(crate) columns: Vec<(String, ColumnEntry)>,
    pub(crate) sets: Vec<SetEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fingerprint {
    pub(crate) rows: u64,
    pub(crate) statistics_sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ColumnEntry {
    pub(crate) ndv: u64,
    pub(crate) method: Method,
    pub(crate) avg_bytes: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SetEntry {
    pub(crate) columns: Vec<String>,
    pub(crate) ndv: u64,
    pub(crate) method: Method,
}

pub(crate) fn sidecar_of(method: Method, tables: &[(String, TableCount)]) -> Sidecar {
    Sidecar {
        method,
        tables: tables
            .iter()
            .map(|(name, count)| (name.clone(), count.entry()))
            .collect(),
    }
}

fn method_name(method: Method) -> &'static str {
    match method {
        Method::Exact => "exact",
        Method::Estimated => "hll",
    }
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).expect("a string serializes")
}

/// A mean length as `{:.3}` writes its binary value, trailing zeros dropped to one: what Python's
/// `round(x, 3)` prints.
pub(crate) fn mean_text(mean: f64) -> String {
    let text = format!("{mean:.3}");
    let trimmed = text.trim_end_matches('0');
    match trimmed.ends_with('.') {
        true => format!("{trimmed}0"),
        false => trimmed.to_string(),
    }
}

/// `{}` empty, else one item per line at `indent`, closed at the indent above it.
fn block(open: char, close: char, items: Vec<String>, indent: &str) -> String {
    match items.is_empty() {
        true => format!("{open}{close}"),
        false => format!(
            "{open}\n{}\n{}{close}",
            items.join(",\n"),
            &indent[..indent.len() - 2]
        ),
    }
}

pub(crate) fn text(sidecar: &Sidecar) -> String {
    let tables = sidecar
        .tables
        .iter()
        .map(|(name, entry)| format!("    {}: {}", quoted(name), table_text(entry)))
        .collect();
    format!(
        "{{\n  \"format\": {FORMAT},\n  \"method\": {},\n  \"tables\": {}\n}}\n",
        quoted(method_name(sidecar.method)),
        block('{', '}', tables, "    ")
    )
}

fn table_text(entry: &TableEntry) -> String {
    let fingerprint = format!(
        "{{\"rows\": {}, \"statistics_sha256\": {}}}",
        entry.fingerprint.rows,
        quoted(&entry.fingerprint.statistics_sha256)
    );
    let columns = entry
        .columns
        .iter()
        .map(|(name, column)| {
            let mean = column.avg_bytes.map_or(String::new(), |mean| {
                format!(", \"avg_bytes\": {}", mean_text(mean))
            });
            format!(
                "        {}: {{\"ndv\": {}, \"method\": {}{mean}}}",
                quoted(name),
                column.ndv,
                quoted(method_name(column.method))
            )
        })
        .collect();
    let mut items = vec![
        format!("      \"fingerprint\": {fingerprint}"),
        format!(
            "      \"columns\": {}",
            block('{', '}', columns, "        ")
        ),
    ];
    if !entry.sets.is_empty() {
        let sets = entry
            .sets
            .iter()
            .map(|set| {
                let columns: Vec<String> = set.columns.iter().map(|c| quoted(c)).collect();
                format!(
                    "        {{\"columns\": [{}], \"ndv\": {}, \"method\": {}}}",
                    columns.join(", "),
                    set.ndv,
                    quoted(method_name(set.method))
                )
            })
            .collect();
        items.push(format!(
            "      \"composite\": {}",
            block('[', ']', sets, "        ")
        ));
    }
    block('{', '}', items, "      ")
}

/// A format 3 text read back. Tables and columns come back ordered by name: the text's own order
/// is the footer's, which a reader has no use for.
pub(crate) fn parse(text: &str) -> Result<Sidecar, String> {
    let document: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    let format = document.get("format");
    if format.and_then(Value::as_u64) != Some(FORMAT) {
        let found = format.map_or("none".to_string(), Value::to_string);
        return Err(format!("format {found}, and this reader knows {FORMAT}"));
    }
    let tables = object(&document, "tables")?
        .iter()
        .map(|(name, table)| {
            Ok((
                name.clone(),
                table_entry(table).map_err(|e| format!("{name}: {e}"))?,
            ))
        })
        .collect::<Result<_, String>>()?;
    Ok(Sidecar {
        method: method(&document)?,
        tables,
    })
}

fn table_entry(table: &Value) -> Result<TableEntry, String> {
    let fingerprint = table
        .get("fingerprint")
        .ok_or_else(|| "no fingerprint".to_string())?;
    let columns = object(table, "columns")?
        .iter()
        .map(|(name, column)| {
            let avg_bytes = match column.get("avg_bytes") {
                None => None,
                Some(mean) => Some(mean.as_f64().ok_or_else(|| format!("{name}: avg_bytes"))?),
            };
            let entry = ColumnEntry {
                ndv: number(column, "ndv").map_err(|e| format!("{name}: {e}"))?,
                method: method(column).map_err(|e| format!("{name}: {e}"))?,
                avg_bytes,
            };
            Ok((name.clone(), entry))
        })
        .collect::<Result<_, String>>()?;
    let sets = match table.get("composite") {
        None => Vec::new(),
        Some(sets) => sets
            .as_array()
            .ok_or_else(|| "composite is no list".to_string())?
            .iter()
            .map(set_entry)
            .collect::<Result<_, String>>()?,
    };
    Ok(TableEntry {
        fingerprint: Fingerprint {
            rows: number(fingerprint, "rows")?,
            statistics_sha256: fingerprint
                .get("statistics_sha256")
                .and_then(Value::as_str)
                .ok_or_else(|| "no statistics_sha256".to_string())?
                .to_string(),
        },
        columns,
        sets,
    })
}

fn set_entry(set: &Value) -> Result<SetEntry, String> {
    let columns = set
        .get("columns")
        .and_then(Value::as_array)
        .and_then(|columns| {
            columns
                .iter()
                .map(|c| c.as_str().map(str::to_string))
                .collect()
        })
        .ok_or_else(|| format!("a set's columns: {set}"))?;
    Ok(SetEntry {
        columns,
        ndv: number(set, "ndv")?,
        method: method(set)?,
    })
}

fn object<'a>(value: &'a Value, key: &str) -> Result<&'a Map<String, Value>, String> {
    value
        .get(key)
        .and_then(Value::as_object)
        .ok_or_else(|| format!("no object {key}"))
}

fn number(value: &Value, key: &str) -> Result<u64, String> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("no count {key}"))
}

fn method(value: &Value) -> Result<Method, String> {
    match value.get("method").and_then(Value::as_str) {
        Some("exact") => Ok(Method::Exact),
        Some("hll") => Ok(Method::Estimated),
        other => Err(format!("method {other:?}, neither exact nor hll")),
    }
}
